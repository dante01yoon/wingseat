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
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};
use tokio::time::timeout;

use crate::agent::{Reply, Request};
use crate::gate::Vendor;
use crate::{claude, codex};

/// Main screen, visible cursor, no mouse reports, no bracketed paste, plain keys.
const LEAVE_FULL_SCREEN: &str = "\x1b[?1049l\x1b[?25h\x1b[?1000l\x1b[?1006l\x1b[?2004l\x1b[<u";
const GRACE: Duration = Duration::from_secs(2);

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
    let mut request = serde_json::to_vec(&Request::Supervise)?;
    request.push(b'\n');
    host.write_all(&request).await?;
    ensure!(matches!(next_reply(&mut host).await?, Reply::Supervising), "the host refused this session");

    let _terminal = Terminal::remember();
    let mut agent = agent.kill_on_drop(true).spawn()?;

    // Ctrl-C goes to the whole terminal group. The agent decides what it means; we stay.
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    loop {
        tokio::select! {
            status = agent.wait() => {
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
            _ = interrupt.recv() => {}
            _ = terminate.recv() => break,
            _ = hangup.recv() => break,
        }
    }
    stop(&mut agent).await?;
    Ok(ExitCode::FAILURE)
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

/// Kills whatever the agent is running, then asks the agent itself to exit so it can restore the
/// terminal, and insists after a grace period.
async fn stop(agent: &mut Child) -> Result<()> {
    let Some(pid) = agent.id() else { return Ok(()) };
    for child in descendants(pid).await? {
        send_signal(child, libc::SIGKILL);
    }
    send_signal(pid, libc::SIGTERM);
    if timeout(GRACE, agent.wait()).await.is_err() {
        agent.kill().await?;
    }
    Ok(())
}

fn send_signal(pid: u32, signal: i32) {
    // SAFETY: plain system call. The process may already be gone, which is fine.
    unsafe { libc::kill(pid as i32, signal) };
}

/// Agents give each command its own process group, so the group is not enough.
async fn descendants(root: u32) -> Result<Vec<u32>> {
    let table = Command::new("/bin/ps").args(["-axo", "pid=,ppid="]).output().await?;
    let table = String::from_utf8_lossy(&table.stdout);
    let rows: Vec<(u32, u32)> = table
        .lines()
        .filter_map(|row| {
            let mut columns = row.split_whitespace().map(|column| column.parse().ok());
            Some((columns.next()??, columns.next()??))
        })
        .collect();
    let mut family = vec![root];
    let mut next = 0;
    while let Some(&parent) = family.get(next) {
        family.extend(rows.iter().filter(|row| row.1 == parent).map(|row| row.0));
        next += 1;
    }
    Ok(family.split_off(1))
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
