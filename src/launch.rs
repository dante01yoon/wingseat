//! `wingseat claude`: runs Claude Code with the gate in place and stops it when told to.
//!
//! It runs in the user's own terminal, not as a child of the host. macOS attributes Screen
//! Recording and Accessibility to the app that started a process, so an agent started by the host
//! would inherit the host's right to see the screen and click on it.

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};
use tokio::time::timeout;

use crate::agent::{Reply, Request};

/// The first version where `onFailure: "block"` exists on `PreSkillShellCommand` as well.
const MIN_CLAUDE: [u32; 3] = [2, 1, 332];
/// Longer than any approval waits, because a human may hold the turn for a while.
const HOOK_TIMEOUT_SECS: u32 = 3600;
const GRACE: Duration = Duration::from_secs(2);
/// Flags that would replace our hooks, switch them off, or move the session out of our reach.
const REFUSED_FLAGS: [&str; 9] = [
    "--settings",
    "--bare",
    "--safe-mode",
    "--bg",
    "--background",
    "--cloud",
    "--remote",
    "--tmux",
    "--teleport",
];

pub async fn run(socket: &Path, args: Vec<String>) -> Result<ExitCode> {
    if let Some(flag) = refused_flag(&args) {
        bail!("{flag} would bypass the approval gate");
    }
    let version = Command::new("claude").arg("--version").output().await.context("running claude")?;
    let version = String::from_utf8_lossy(&version.stdout);
    ensure!(
        parse_version(&version).is_some_and(|found| found >= MIN_CLAUDE),
        "Claude Code 2.1.332 or later is required, found {:?}",
        version.trim()
    );

    let host = UnixStream::connect(socket)
        .await
        .context("no Wingseat host is running. Start one with `wingseat host`")?;
    let mut host = BufReader::new(host);
    let mut request = serde_json::to_vec(&Request::Supervise)?;
    request.push(b'\n');
    host.write_all(&request).await?;
    ensure!(matches!(next_reply(&mut host).await?, Reply::Supervising), "the host refused this session");

    let settings = settings(&std::env::current_exe()?, socket);
    let mut agent = Command::new("claude")
        .args(["--settings", &settings.to_string()])
        .args(args)
        .env_remove("CLAUDE_CODE_SIMPLE")
        .env_remove("CLAUDE_CODE_SAFE_MODE")
        .kill_on_drop(true)
        .spawn()?;

    // Ctrl-C goes to the whole terminal group. Claude Code decides what it means; we stay.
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

async fn next_reply(host: &mut BufReader<UnixStream>) -> Result<Reply> {
    let mut line = String::new();
    host.read_line(&mut line).await?;
    Ok(serde_json::from_str(&line)?)
}

fn settings(wingseat: &Path, socket: &Path) -> Value {
    let hook = json!([{
        "hooks": [{
            "type": "command",
            "command": wingseat,
            "args": ["hook", "--socket", socket],
            "timeout": HOOK_TIMEOUT_SECS,
            // Without this, a hook that cannot start, crashes or times out lets the call through.
            "onFailure": "block",
        }],
    }]);
    json!({
        // A project's settings may disable hooks. `--settings` outranks them.
        "disableAllHooks": false,
        "hooks": {
            "PreToolUse": hook,
            // Shell commands embedded in skills never reach PreToolUse.
            "PreSkillShellCommand": hook,
        },
    })
}

fn refused_flag(args: &[String]) -> Option<&str> {
    let name = |arg: &'_ String| arg.split('=').next().unwrap_or_default().to_owned();
    REFUSED_FLAGS.into_iter().find(|flag| args.iter().any(|arg| name(arg) == *flag))
}

fn parse_version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split_whitespace().next()?.splitn(3, '.').map(|part| part.parse().ok());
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

/// Claude Code gives each command its own process group, so the group is not enough.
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
    fn both_hooks_block_when_they_fail() {
        let settings = settings(Path::new("/bin/wingseat"), Path::new("/tmp/a.sock"));
        assert_eq!(settings["disableAllHooks"], false);
        for event in ["PreToolUse", "PreSkillShellCommand"] {
            let group = &settings["hooks"][event][0];
            assert!(group.get("matcher").is_none(), "no matcher means every tool");
            assert_eq!(group["hooks"][0]["onFailure"], "block");
            assert_eq!(group["hooks"][0]["args"], json!(["hook", "--socket", "/tmp/a.sock"]));
        }
    }

    #[test]
    fn flags_that_disable_the_gate_are_refused() {
        let refused =
            |args: &[&str]| refused_flag(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>()).is_some();
        assert!(refused(&["-p", "hi", "--bare"]));
        assert!(refused(&["--settings={}"]));
        assert!(!refused(&["-p", "explain --bare please", "--model", "haiku"]));
    }

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(parse_version("2.1.354 (Claude Code)"), Some([2, 1, 354]));
        assert!(parse_version("2.1.99 (Claude Code)").unwrap() < MIN_CLAUDE);
        assert_eq!(parse_version("nonsense"), None);
    }
}
