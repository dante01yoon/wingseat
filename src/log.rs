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

use crate::auth::DeviceStatus;
use crate::gate::{ToolCall, Vendor};

/// What the page can show.
const REMEMBERED: usize = 100;
const MAX_SUMMARY: usize = 200;
const HIDDEN: &str = "[hidden]";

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
    outcome: Outcome,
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
        let mut recent = self.recent.lock().unwrap();
        recent.truncate(REMEMBERED - 1);
        recent.push_front(entry);
        // One write per line, so that lines from two hosts cannot mix.
        Ok(self.file.lock().unwrap().write_all(&line)?)
    }

    /// Newest first.
    pub fn recent(&self) -> Vec<Entry> {
        self.recent.lock().unwrap().iter().cloned().collect()
    }
}

/// Enough to recognise the call later. File contents and unknown arguments stay out of the log, and
/// what looks like a secret in a command is hidden.
fn summary(call: &ToolCall) -> String {
    let text = |name: &str| call.input.get(name).and_then(|value| value.as_str());
    match call.tool.as_str() {
        "Bash" => text("command").map(hide_secrets),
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

/// Hides values that follow a telling name, credentials in URLs, and long random-looking strings.
/// A guess: a short password without a telling name in front of it stays visible.
fn hide_secrets(command: &str) -> String {
    let mut shown = String::new();
    let mut is_next_secret = false;
    // Quotes, spaces and shell punctuation separate words and are kept.
    let is_separator = |c: char| c.is_whitespace() || "'\"`;|&()<>{},$".contains(c);
    for piece in command.split_inclusive(is_separator) {
        let word = piece.trim_end_matches(is_separator);
        let after = &piece[word.len()..];
        // A colon or equals sign on its own belongs to the name before it, as in JSON.
        if word.is_empty() || [":", "="].contains(&word) {
            shown.push_str(piece);
            continue;
        }
        let was_named = std::mem::take(&mut is_next_secret);
        match word.split_once('=') {
            Some((name, value)) if names_a_secret(name) => {
                shown.push_str(&format!("{name}={}", if value.is_empty() { "" } else { HIDDEN }));
                is_next_secret = value.is_empty();
            }
            _ if names_a_secret(word) => {
                shown.push_str(word);
                is_next_secret = true;
            }
            _ if was_named => shown.push_str(HIDDEN),
            _ => shown.push_str(&hide_inside(word)),
        }
        shown.push_str(after);
    }
    shown
}

fn names_a_secret(word: &str) -> bool {
    const HINTS: [&str; 10] = [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "apikey",
        "accesskey",
        "privatekey",
        "credential",
        "authorization",
    ];
    // A file called secrets.txt is not a secret, and hiding what follows it would not help.
    if word.contains(['.', '/']) {
        return false;
    }
    let name: String = word.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    HINTS.iter().any(|hint| name.contains(hint))
        || ["bearer", "basic", "user", "u", "pass", "pwd"].contains(&name.as_str())
            && (word.starts_with(['-', 'B', 'b']) || word.ends_with(':') || word == word.to_uppercase())
}

fn hide_inside(word: &str) -> String {
    if let Some((scheme, rest)) = word.split_once("://")
        && let Some((_, host)) = rest.split_once('@')
    {
        return format!("{scheme}://{HIDDEN}@{host}");
    }
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    word.split_inclusive(|c| !is_part(c))
        .map(|piece| {
            let part = piece.trim_end_matches(|c| !is_part(c));
            let has = |kind: fn(&char) -> bool| part.chars().any(|c| kind(&c));
            let is_random = part.len() >= 20 && has(char::is_ascii_digit) && has(char::is_ascii_alphabetic);
            if is_random { piece.replace(part, HIDDEN) } else { piece.into() }
        })
        .collect()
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
    fn commands_are_logged_without_what_looks_like_a_secret() {
        for (command, logged) in [
            ("rm -rf ./build && git commit -m 'two words'", "rm -rf ./build && git commit -m 'two words'"),
            ("API_TOKEN=abc deploy --force", "API_TOKEN=[hidden] deploy --force"),
            ("export PGPASSWORD='a b'", "export PGPASSWORD='[hidden] b'"),
            ("login --password hunter2 now", "login --password [hidden] now"),
            ("curl -H 'Authorization: Bearer abc' x.org", "curl -H 'Authorization: Bearer [hidden]' x.org"),
            ("curl -H 'X-Api-Key: abc' x.org", "curl -H 'X-Api-Key: [hidden]' x.org"),
            ("curl -u me:pw https://x.org", "curl -u [hidden] https://x.org"),
            (r#"curl -d '{"password": "pw"}' x.org"#, r#"curl -d '{"password": "[hidden]"}' x.org"#),
            ("git clone https://me:pw@x.org/r", "git clone https://[hidden]@x.org/r"),
            ("echo sk-ant-api03-AbCdEfGhIjKlMnOp > k", "echo [hidden] > k"),
            ("cat secrets.txt notes.txt", "cat secrets.txt notes.txt"),
        ] {
            assert_eq!(hide_secrets(command), logged);
        }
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
        let long = Action::of(&call("Bash", json!({ "command": "é".repeat(999) })));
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
