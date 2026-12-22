//! What the agent asked for and what became of it: one JSON object per line, only ever appended.
//!
//! The file is for looking back. The agent runs as the same user and could change it, so the page
//! shows this session's entries from memory instead.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions, Permissions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Mutex;
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::auth::DeviceStatus;
use crate::gate::{ToolCall, Vendor};

/// What the page can show.
const REMEMBERED: usize = 100;
const MAX_SUMMARY: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Waiting for the human.
    Asked,
    Allowed,
    Denied,
    /// The agent stopped waiting.
    Withdrawn,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    /// Milliseconds since 1970.
    at: u64,
    pub outcome: Outcome,
    #[serde(flatten)]
    action: Action,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    /// The device whose human decided.
    #[serde(skip_serializing_if = "Option::is_none")]
    device: Option<DeviceStatus>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Action {
    vendor: Vendor,
    tool: String,
    cwd: String,
    summary: String,
}

impl Action {
    pub fn of(call: &ToolCall) -> Self {
        let shorten = |text: &str| match text.char_indices().nth(MAX_SUMMARY) {
            Some((end, _)) => format!("{}…", &text[..end]),
            None => text.into(),
        };
        Self {
            vendor: call.vendor,
            tool: shorten(&call.tool),
            cwd: shorten(&call.cwd),
            summary: shorten(&summary(call)),
        }
    }
}

pub struct Log {
    file: Mutex<File>,
    recent: Mutex<VecDeque<Entry>>,
}

impl Log {
    pub fn open(path: &Path) -> Result<Self> {
        let open = || {
            let mut options = OpenOptions::new();
            options.append(true).create(true).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            let file = options.open(path)?;
            let found = file.metadata()?;
            // SAFETY: plain system call that cannot fail.
            ensure!(
                found.is_file() && found.uid() == unsafe { libc::geteuid() },
                "it is not a file of yours"
            );
            file.set_permissions(Permissions::from_mode(0o600))?;
            Ok(Self { file: Mutex::new(file), recent: Mutex::default() })
        };
        open().with_context(|| format!("opening the action log {}", path.display()))
    }

    pub fn write(
        &self,
        outcome: Outcome,
        action: &Action,
        reason: Option<&'static str>,
        device: Option<DeviceStatus>,
    ) -> Result<()> {
        let at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_millis() as u64;
        let entry = Entry { at, outcome, action: action.clone(), reason, device };
        let mut line = serde_json::to_vec(&entry)?;
        line.push(b'\n');
        // One write per line, so that lines from two hosts cannot mix.
        self.file.lock().unwrap().write_all(&line)?;
        // Only now, because the page must not show what the file does not have.
        let mut recent = self.recent.lock().unwrap();
        recent.truncate(REMEMBERED - 1);
        recent.push_front(entry);
        Ok(())
    }

    /// Makes every write wait until the guard is dropped.
    #[cfg(test)]
    pub fn hold(&self) -> std::sync::MutexGuard<'_, File> {
        self.file.lock().unwrap()
    }

    /// Newest first.
    pub fn recent(&self) -> Vec<Entry> {
        self.recent.lock().unwrap().iter().cloned().collect()
    }
}

/// Enough to recognise the call later. Commands, file contents and unknown arguments stay out,
/// because any of them can hold a secret and nothing tells reliably which part that would be.
fn summary(call: &ToolCall) -> String {
    let text = |name: &str| call.input.get(name).and_then(|value| value.as_str());
    match call.tool.as_str() {
        "Bash" => text("command").map(fingerprint),
        "apply_patch" => text("command").map(|patch| {
            let files = patch.lines().filter(|line| line.starts_with("*** ") && line.contains(" File: "));
            files.map(|line| line.trim_start_matches("*** ")).collect::<Vec<_>>().join(", ")
        }),
        _ => text("file_path").or(text("notebook_path")).map(String::from),
    }
    .unwrap_or_else(|| {
        let names = call.input.as_object().map(|fields| fields.keys().cloned().collect::<Vec<_>>());
        format!("arguments: {}", names.unwrap_or_default().join(", "))
    })
}

/// The program's name, and the start of what `printf %s COMMAND | shasum -a 256` prints. The hash
/// finds the command again in the agent's own history.
fn fingerprint(command: &str) -> String {
    let name = command.split_whitespace().next().unwrap_or_default();
    let is_plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c);
    // Not the end of a path either: `TOKEN=a/b deploy` looks like one.
    let name = if (1..=20).contains(&name.len()) && name.chars().all(is_plain) { name } else { "a command" };
    let hash = Sha256::digest(command);
    format!("{name}, sha256 {}", hash[..8].iter().map(|byte| format!("{byte:02x}")).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::Purpose;
    use serde_json::{Value, json};

    fn call(tool: &str, input: Value) -> ToolCall {
        ToolCall { vendor: Vendor::Claude, purpose: Purpose::Run, tool: tool.into(), input, cwd: "/".into() }
    }

    #[test]
    fn of_a_command_only_the_program_and_a_hash_are_logged() {
        assert_eq!(fingerprint("ls"), "ls, sha256 c7b68ac37f364473");
        for (command, name) in [
            ("rm -rf ./build", "rm"),
            ("/bin/rm -rf ./build", "a command"),
            ("TOKEN=fixture/syntheticword echo fixture", "a command"),
            ("TOKEN='synthetic second-word' echo fixture", "a command"),
            ("\"$SECRET\" x", "a command"),
            ("a1b2c3d4e5f6a7b8c9d0e1f2 x", "a command"),
            ("", "a command"),
        ] {
            let logged = fingerprint(command);
            assert_eq!(logged.split(", sha256 ").next(), Some(name), "{command}");
            assert_eq!(logged.len(), name.len() + ", sha256 ".len() + 16);
        }
        assert_ne!(fingerprint("rm a"), fingerprint("rm b"));
    }

    #[test]
    fn what_could_not_be_written_is_not_shown() {
        let file = File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
        let log = Log { file: Mutex::new(file), recent: Mutex::default() };
        assert!(log.write(Outcome::Allowed, &Action::of(&call("Bash", json!({}))), None, None).is_err());
        assert!(log.recent().is_empty());
    }

    #[test]
    fn contents_and_unknown_arguments_stay_out() {
        let logged = |tool, input| summary(&call(tool, input));
        assert_eq!(logged("Write", json!({ "file_path": "/a/.env", "content": "KEY=1" })), "/a/.env");
        assert_eq!(logged("mcp__mail__send", json!({ "to": "x", "body": "hi" })), "arguments: body, to");
        let patch = "*** Begin Patch\n*** Update File: a.rs\n+secret\n*** Delete File: b.rs\n*** End Patch";
        assert_eq!(
            logged("apply_patch", json!({ "command": patch })),
            "Update File: a.rs, Delete File: b.rs"
        );
        assert_eq!(logged("Bash", Value::Null), "arguments: ");
        let long = Action::of(&call("Write", json!({ "file_path": "é".repeat(999) })));
        assert_eq!(long.summary, format!("{}…", "é".repeat(MAX_SUMMARY)));
    }

    #[test]
    fn the_file_is_private_and_only_grows() {
        let path = std::env::temp_dir().join(format!("wingseat-log-{}", std::process::id()));
        std::fs::write(&path, "earlier\n").unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        let log = Log::open(&path).unwrap();
        let action = Action::of(&call("Bash", json!({ "command": "ls\nrm x" })));
        for _ in 0..REMEMBERED + 5 {
            log.write(Outcome::Denied, &action, Some("no"), None).unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("earlier\n"));
        assert_eq!(text.lines().count(), REMEMBERED + 6);
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(log.recent().len(), REMEMBERED);

        let link = path.with_extension("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(Log::open(&link).is_err(), "a link could lead anywhere");
        std::fs::remove_file(&link).unwrap();
        std::fs::remove_file(&path).unwrap();
    }
}
