//! The agent's side of the gate: a Unix socket that can ask, wait and be stopped. Nothing else.
//!
//! The protocol is one JSON line per message. No message approves, pairs, or reads viewer state,
//! so a process holding this socket gains nothing beyond asking. That matters because the agent
//! runs as the same user and can always open it.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::time::timeout;

use crate::auth::DeviceStatus;
use crate::gate::{Purpose, ToolCall, Vendor, Verdict};
use crate::host::Host;
use crate::log::{Action, Outcome};

const MAX_REQUEST: u64 = 1024 * 1024;
/// Codex raises this when a call needs more than its sandbox allows.
pub const PERMISSION_REQUEST: &str = "PermissionRequest";
/// Hooks and launchers at once. More are hung up on, which a hook takes as a denial.
pub const MAX_CONNECTIONS: usize = 64;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Ask {
        vendor: Vendor,
        hook: HookInput,
    },
    /// Sent by the launcher, which keeps the connection open to learn when to stop the agent.
    Supervise,
    /// The launcher's last word: how many of the agent's processes it could not end.
    Ended {
        left: usize,
    },
}

/// The fields we use from the JSON an agent gives its hook. Both vendors use these names.
#[derive(Debug, Serialize, Deserialize)]
pub struct HookInput {
    pub hook_event_name: String,
    pub tool_name: String,
    pub tool_input: Value,
    /// Where the call runs. Codex puts a command's own `workdir` here.
    pub cwd: String,
    /// Only Codex says this. `cwd` is then a directory on this Mac and not where the command runs.
    #[serde(default)]
    pub tool_target_is_remote: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Allow,
    Pass,
    Deny { reason: String },
    Supervising,
    Stop,
}

impl From<Verdict> for Reply {
    fn from(verdict: Verdict) -> Self {
        match verdict {
            Verdict::Allow => Self::Allow,
            Verdict::Pass => Self::Pass,
            Verdict::Deny(reason) => Self::Deny { reason: reason.into() },
        }
    }
}

pub fn default_socket() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(Path::new(&home).join(".wingseat/agent.sock"))
}

/// Binds the socket, taking over the path only if no live host answers on it.
pub async fn listen(path: &Path) -> Result<UnixListener> {
    let directory = path.parent().context("the socket path has no directory")?;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(directory)?;
    if let Ok(found) = fs::symlink_metadata(path) {
        // SAFETY: plain system call that cannot fail.
        let is_ours = found.uid() == unsafe { libc::geteuid() };
        ensure!(found.file_type().is_socket() && is_ours, "{} is not a socket of yours", path.display());
        match UnixStream::connect(path).await {
            // Only this error says that nobody is listening any more.
            Err(error) if error.kind() == ErrorKind::ConnectionRefused => fs::remove_file(path)?,
            _ => bail!("another wingseat host is already running on {}", path.display()),
        }
    }
    let listener = UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub async fn serve(listener: UnixListener, host: Arc<Host>) -> Result<()> {
    let free = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (stream, _) = listener.accept().await?;
        let Ok(permit) = free.clone().try_acquire_owned() else { continue };
        let host = host.clone();
        tokio::spawn(async move {
            let _permit = permit;
            // An error here means the other end went away; the ask, if any, is withdrawn.
            let _ = handle(stream, &host).await;
        });
    }
}

async fn handle(stream: UnixStream, host: &Host) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader.take(MAX_REQUEST));
    let mut line = String::new();
    timeout(REQUEST_TIMEOUT, reader.read_line(&mut line)).await??;

    let reply = match serde_json::from_str(&line) {
        Err(_) => Reply::Deny { reason: "Wingseat could not understand the request.".into() },
        // `ask` ends with the gate's final check. From then on the action counts as started: a Stop
        // that comes between that check and our reply is too late.
        Ok(Request::Ask { vendor, hook }) => tokio::select! {
            verdict = ask(host, vendor, hook) => verdict.into(),
            _ = hung_up(&mut reader) => return Ok(()),
        },
        Ok(Request::Supervise) => {
            let launcher = host.launcher();
            send(&mut writer, &Reply::Supervising).await?;
            let mut last_word = String::new();
            tokio::select! {
                _ = host.stopped() => {
                    send(&mut writer, &Reply::Stop).await?;
                    reader.read_line(&mut last_word).await?;
                }
                read = reader.read_line(&mut last_word) => drop(read?),
            }
            if let Ok(Request::Ended { left }) = serde_json::from_str(&last_word) {
                launcher.ended(left);
            }
            return Ok(());
        }
        Ok(Request::Ended { .. }) => Reply::Deny { reason: "Nothing was started here.".into() },
    };
    send(&mut writer, &reply).await
}

async fn ask(host: &Host, vendor: Vendor, hook: HookInput) -> Verdict {
    let purpose = match hook.hook_event_name.as_str() {
        PERMISSION_REQUEST => Purpose::Escalate,
        _ => Purpose::Run,
    };
    let call = ToolCall { vendor, purpose, tool: hook.tool_name, input: hook.tool_input, cwd: hook.cwd };
    let action = Action::of(&call);
    let (tx, rx) = oneshot::channel();
    let id = host.gate(|gate| gate.ask(call, tx, Instant::now()));
    let mut waiting = id.map(|id| Waiting { host, id, action: &action, is_answered: false });
    if waiting.is_some() && host.log.write(Outcome::Asked, &action, None, None).is_err() {
        return NOT_LOGGED;
    }
    let verdict = rx.await.unwrap_or(DROPPED);
    if let Some(waiting) = &mut waiting {
        waiting.is_answered = true;
    }
    let device = host.watching().filter(|_| verdict.is_the_humans());
    if log(host, &action, verdict, device).is_err() {
        return NOT_LOGGED;
    }
    if verdict != Verdict::Allow {
        return verdict;
    }
    // Writing took time, and the human may have thought better of it.
    let latest = id.map_or(DROPPED, |id| host.gate(|gate| gate.deliver(id)));
    if latest != verdict {
        // It does not run either way, so a log that fails now changes nothing.
        let _ = log(host, &action, latest, None);
    }
    latest
}

fn log(host: &Host, action: &Action, verdict: Verdict, device: Option<DeviceStatus>) -> Result<()> {
    match verdict {
        Verdict::Pass => Ok(()),
        Verdict::Allow => host.log.write(Outcome::Allowed, action, None, device),
        Verdict::Deny(reason) => host.log.write(Outcome::Denied, action, Some(reason), device),
    }
}

const DROPPED: Verdict = Verdict::Deny("Wingseat dropped the request.");
/// Nothing runs without a trace.
const NOT_LOGGED: Verdict = Verdict::Deny("Wingseat could not write its action log.");

/// Takes the ask off the viewer's screen when the hook stops waiting, for whatever reason.
struct Waiting<'a> {
    host: &'a Host,
    id: u64,
    action: &'a Action,
    is_answered: bool,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if !self.is_answered {
            let _ = self.host.log.write(Outcome::Withdrawn, self.action, None, None);
        }
        self.host.gate(|gate| gate.withdraw(self.id));
    }
}

/// Clients send one line and then only listen, so any further read means they are done.
async fn hung_up(reader: &mut (impl AsyncReadExt + Unpin)) {
    let _ = reader.read_u8().await;
}

async fn send(writer: &mut (impl AsyncWriteExt + Unpin), reply: &Reply) -> Result<()> {
    let mut line = serde_json::to_vec(reply)?;
    line.push(b'\n');
    Ok(writer.write_all(&line).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::Log;

    #[tokio::test(flavor = "multi_thread")]
    async fn an_allow_that_is_revoked_while_it_is_logged_does_not_run() {
        let path = std::env::temp_dir().join(format!("wingseat-revoked-{}", std::process::id()));
        let host = Arc::new(Host::for_test(Log::open(&path).unwrap()));
        fs::remove_file(&path).unwrap();
        host.gate(|gate| gate.viewer_paired());
        let hook = HookInput {
            hook_event_name: "PreToolUse".into(),
            tool_name: "Bash".into(),
            tool_input: serde_json::json!({ "command": "ls" }),
            cwd: "/".into(),
            tool_target_is_remote: false,
        };
        let asking = tokio::spawn({
            let host = host.clone();
            async move { ask(&host, Vendor::Claude, hook).await }
        });
        while host.log.recent().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let held = host.log.hold();
        host.gate(|gate| gate.decide(1, true, Instant::now()));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!asking.is_finished(), "it is writing to the log");
        host.gate(|gate| gate.take_over(Instant::now()));
        drop(held);
        assert!(matches!(asking.await.unwrap(), Verdict::Deny(_)));
        let outcomes: Vec<_> = host.log.recent().iter().map(|entry| entry.outcome).collect();
        assert_eq!(outcomes, [Outcome::Denied, Outcome::Allowed, Outcome::Asked]);
    }
}
