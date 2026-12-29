use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use wingseat::gate::Vendor;
use wingseat::host::{Config, Host};
use wingseat::input::{Injector, InputSink, uses_of_this_mac};
use wingseat::media::{self, Source};
use wingseat::{agent, doctor, hook, launch, qr};

const USAGE: &str = "\
Watch the AI agent working on your Mac from any browser, approve what matters, take over any time.

  wingseat host [--listen IP:PORT] [--control] [--pause-on-local-input] [--test-pattern]
      Show this Mac's screen and answer approvals. Prints a single-use link for the viewer,
      and a QR code of it if you listen on a LAN or Tailscale address.
      --listen         a loopback, LAN or Tailscale address (default 127.0.0.1:7878)
      --control        let the viewer use the mouse and keyboard (default: view-only)
      --pause-on-local-input
                       pause the agent when someone uses this Mac's own mouse or keyboard, until the
                       viewer hands back (default: only the viewer can pause)
      --test-pattern   stream a synthetic picture instead of the screen
      Ctrl-\\ in its terminal forgets every paired device and ends the viewer's connection.

  wingseat claude [ARGS...]
  wingseat codex [ARGS...]
      Run Claude Code or Codex with every risky action waiting for the viewer. Use another terminal.
      This Mac does not fall asleep by itself meanwhile. Closing a laptop's lid still puts it to sleep.

  wingseat doctor
      Check permissions, agents and hooks, and say how to fix what is wrong. Changes nothing.

All take --socket PATH before other options to use a socket other than ~/.wingseat/agent.sock.";

const DEFAULT_LISTEN: &str = "127.0.0.1:7878";
/// The page and the README say two minutes.
const PATIENCE: Duration = Duration::from_secs(120);
// If an agent gave up on the hook first, it would be up to the agent what happens then.
const _: () = assert!(PATIENCE.as_secs() < hook::GIVE_UP.as_secs());

fn main() -> Result<ExitCode> {
    let mut args = std::env::args().skip(1).peekable();
    let command = args.next();
    // Only for the host itself, see src/media/display.rs.
    if command.as_deref() == Some("display-scale") {
        let id = args.next().context("display-scale needs a display")?.parse()?;
        println!("{}", media::scale(id).context("no such display")?);
        return Ok(ExitCode::SUCCESS);
    }
    let socket = match args.next_if(|arg| arg == "--socket") {
        Some(_) => PathBuf::from(args.next().context("--socket needs a path")?),
        None => agent::default_socket()?,
    };
    let args: Vec<String> = args.collect();
    match command.as_deref() {
        // The agent waits for this one on every tool call, so it skips the async runtime.
        Some("hook") => Ok(hook::run(&socket, vendor(args.first())?)),
        Some("host") => serve(host_config(args, socket)?),
        Some("claude" | "codex") => {
            tokio::runtime::Runtime::new()?.block_on(launch::run(&socket, vendor(command.as_ref())?, args))
        }
        Some("doctor") => {
            ensure!(args.is_empty(), "doctor takes no options\n\n{USAGE}");
            tokio::runtime::Runtime::new()?.block_on(doctor::run(&socket))
        }
        Some("--help" | "-h") => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        _ => bail!("expected a command\n\n{USAGE}"),
    }
}

fn vendor(name: Option<&String>) -> Result<Vendor> {
    match name.map(String::as_str) {
        Some("claude") => Ok(Vendor::Claude),
        Some("codex") => Ok(Vendor::Codex),
        other => bail!("expected claude or codex, not {other:?}"),
    }
}

fn host_config(args: Vec<String>, socket: PathBuf) -> Result<Config> {
    let mut listen: SocketAddr = DEFAULT_LISTEN.parse()?;
    let mut source = Source::Screen;
    let mut control: Option<Box<dyn InputSink>> = None;
    let (mut takes_control, mut local_uses) = (false, None);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => listen = args.next().context("--listen needs IP:PORT")?.parse()?,
            "--test-pattern" => source = Source::TestPattern,
            "--control" => takes_control = true,
            "--pause-on-local-input" => local_uses = Some(uses_of_this_mac as fn() -> u32),
            #[cfg(debug_assertions)]
            "--busy-pattern" => {
                let every = args.next().context("--busy-pattern needs milliseconds")?.parse()?;
                source = Source::BusyPattern(Duration::from_millis(every));
            }
            #[cfg(debug_assertions)]
            "--pattern-displays" => {
                let file = args.next().context("--pattern-displays needs a file")?;
                PATTERN_DISPLAYS.get_or_init(|| file.into());
                source = Source::PatternOn(pattern_displays);
            }
            #[cfg(debug_assertions)]
            "--window-only" => {
                source = Source::WindowOf(args.next().context("--window-only needs a process id")?.parse()?);
            }
            #[cfg(debug_assertions)]
            "--control-only" => {
                let process = args.next().context("--control-only needs a process id")?.parse()?;
                control = Some(Box::new(permitted(|| Injector::only_to(process))?));
            }
            _ => bail!("unknown option {arg}\n\n{USAGE}"),
        }
    }
    if takes_control && control.is_none() {
        // The viewer's input must not count as someone's at the Mac.
        let injector = if local_uses.is_some() { Injector::uncounted } else { Injector::system };
        control = Some(Box::new(permitted(injector)?));
    }
    Ok(Config { listen, socket, patience: PATIENCE, source, control, local_uses })
}

#[cfg(debug_assertions)]
static PATTERN_DISPLAYS: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// One line for each: its number, left, top, width and height. A bench rewrites the file to plug a display
/// in or out.
#[cfg(debug_assertions)]
fn pattern_displays() -> Vec<wingseat::media::Display> {
    let text = PATTERN_DISPLAYS.get().and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default();
    let display = |line: &str| {
        let numbers: Vec<f64> = line.split_whitespace().map_while(|number| number.parse().ok()).collect();
        let [id, left, top, width, height] = numbers[..] else { return None };
        let origin = (left, top);
        Some(wingseat::media::Display { id: id as u32, is_built_in: false, width, height, origin })
    };
    text.lines().filter_map(display).collect()
}

fn permitted(injector: impl FnOnce() -> Injector) -> Result<Injector> {
    ensure!(
        Injector::is_permitted(),
        "--control needs System Settings > Privacy & Security > Accessibility \
         for the app you start Wingseat from"
    );
    Ok(injector())
}

fn serve(config: Config) -> Result<ExitCode> {
    let runtime = tokio::runtime::Runtime::new()?;
    // No other device could open a link to this Mac's own loopback address.
    let is_for_others = !config.listen.ip().is_loopback();
    let result = runtime.block_on(Host::run(config, move |link| {
        println!("Open once in the viewer's browser: {link}");
        if is_for_others && let Some(code) = qr::for_this_terminal(link) {
            print!("{code}");
        }
    }));
    // Do not wait for media threads; the process ends here.
    runtime.shutdown_background();
    result.map(|()| ExitCode::SUCCESS)
}
