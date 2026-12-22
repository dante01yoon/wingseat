//! `wingseat claude` and `wingseat codex`: run an agent with the gate in place and stop it when told
//! to.
//!
//! It runs in the user's own terminal, not as a child of the host. macOS attributes Screen
//! Recording and Accessibility to the app that started a process, so an agent started by the host
//! would inherit the host's right to see the screen and click on it.

use std::io::{IsTerminal, Write};
use std::mem::MaybeUninit;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::signal::unix::{SignalKind, signal};

use crate::agent::{Reply, Request};
use crate::gate::Vendor;
use crate::process::Family;
use crate::{claude, codex};

/// Short, because a process whose parent ends between two looks cannot be told from a stranger.
const LOOK: Duration = Duration::from_millis(200);

/// Main screen, visible cursor, no mouse reports, no bracketed paste, plain keys.
const LEAVE_FULL_SCREEN: &str = "\x1b[?1049l\x1b[?25h\x1b[?1000l\x1b[?1006l\x1b[?2004l\x1b[<u";

pub async fn run(socket: &Path, vendor: Vendor, args: Vec<String>) -> Result<ExitCode> {
    let wingseat = std::env::current_exe()?;
    let mut agent = match vendor {
        Vendor::Claude => claude::command(&wingseat, socket, args).await?,
        Vendor::Codex => codex::command(&wingseat, socket, args).await?,
    };

    let host = UnixStream::connect(socket)
        .await
        .context("no Wingseat host is running. Start one with `wingseat host`")?;
    let mut host = BufReader::new(host);
    tell(&mut host, &Request::Supervise).await?;
    ensure!(matches!(next_reply(&mut host).await?, Reply::Supervising), "the host refused this session");

    let _terminal = Terminal::remember();
    let mut agent = agent.kill_on_drop(true).spawn()?;
    let mut family = Family::of(&agent)?;
    let mut look = tokio::time::interval(LOOK);

    // Ctrl-C goes to the whole terminal group. The agent decides what it means; we stay.
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    loop {
        tokio::select! {
            status = agent.wait() => {
                // It ended by itself, so what it left running may be meant to stay.
                let _ = tell(&mut host, &Request::Ended { left: warn_of(family.outlast().await) }).await;
                return Ok(ExitCode::from(status?.code().unwrap_or(1) as u8));
            }
            reply = next_reply(&mut host) => {
                // Losing the host also means losing Stop, so the agent does not outlive it.
                eprintln!("wingseat: {}", match reply {
                    Ok(Reply::Stop) => "stopped from the viewer",
                    _ => "the host is gone, stopping the agent",
                });
                break;
            }
            _ = look.tick() => family.look(),
            _ = interrupt.recv() => {}
            _ = terminate.recv() => break,
            _ = hangup.recv() => break,
        }
    }
    let left = warn_of(family.end(&mut agent).await?);
    // The host may be gone, which is one of the reasons to be here.
    let _ = tell(&mut host, &Request::Ended { left }).await;
    Ok(ExitCode::FAILURE)
}

fn warn_of(left: usize) -> usize {
    if left > 0 {
        eprintln!("wingseat: {left} processes that the agent may have started are still running");
    }
    left
}

/// Puts the terminal back as it was. An agent we had to kill leaves it in raw mode, and `codex` is a
/// script whose real process is one of the children we kill first.
struct Terminal(libc::termios);

impl Terminal {
    fn remember() -> Option<Self> {
        let mut saved = MaybeUninit::uninit();
        // SAFETY: tcgetattr fills the struct whenever it returns 0, and only then do we read it.
        (unsafe { libc::tcgetattr(libc::STDIN_FILENO, saved.as_mut_ptr()) } == 0)
            .then(|| Self(unsafe { saved.assume_init() }))
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // SAFETY: plain system call with settings the system gave us.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.0) };
        if std::io::stdout().is_terminal() {
            print!("{LEAVE_FULL_SCREEN}");
            let _ = std::io::stdout().flush();
        }
    }
}

async fn tell(host: &mut BufReader<UnixStream>, request: &Request) -> Result<()> {
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    Ok(host.write_all(&line).await?)
}

async fn next_reply(host: &mut BufReader<UnixStream>) -> Result<Reply> {
    let mut line = String::new();
    host.read_line(&mut line).await?;
    Ok(serde_json::from_str(&line)?)
}

/// Whether `args` contain `flag`, alone or as `--flag=value`.
pub fn uses_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg.split('=').next() == Some(flag))
}

pub async fn reported_version(program: &str) -> Result<String> {
    let output = Command::new(program).arg("--version").output().await?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

pub fn parse_version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.splitn(3, '.').map(|part| part.parse().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_are_found_with_and_without_a_value_but_not_inside_a_prompt() {
        let uses =
            |args: &[&str]| uses_flag(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), "--bare");
        assert!(uses(&["-p", "hi", "--bare"]));
        assert!(uses(&["--bare={}"]));
        assert!(!uses(&["-p", "explain --bare please"]));
    }

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(parse_version("2.1.354"), Some([2, 1, 354]));
        assert!(parse_version("2.1.99") < parse_version("2.1.332"));
        assert_eq!(parse_version("nonsense"), None);
    }
}
