//! How to start Claude Code with the gate in place.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::process::Command;

use crate::hook;
use crate::launch::{parse_version, reported_version, uses_flag};

/// The first version where `onFailure: "block"` exists on `PreSkillShellCommand` as well.
pub const MIN_VERSION: [u32; 3] = [2, 1, 332];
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

pub async fn command(wingseat: &Path, socket: &Path, args: Vec<String>) -> Result<Command> {
    if let Some(flag) = REFUSED_FLAGS.into_iter().find(|flag| uses_flag(&args, flag)) {
        bail!("{flag} would bypass the approval gate");
    }
    check_version().await?;
    let mut claude = Command::new("claude");
    claude
        .args(["--settings", &settings(wingseat, socket).to_string()])
        .args(args)
        .env_remove("CLAUDE_CODE_SIMPLE")
        .env_remove("CLAUDE_CODE_SAFE_MODE");
    Ok(claude)
}

/// The installed version, if it is new enough.
pub async fn check_version() -> Result<String> {
    let version = reported_version("claude").await.context("running claude")?;
    let found = version.split_whitespace().next().and_then(parse_version);
    ensure!(
        found.is_some_and(|found| found >= MIN_VERSION),
        "Claude Code 2.1.332 or later is required, found {version:?}"
    );
    Ok(version)
}

fn settings(wingseat: &Path, socket: &Path) -> Value {
    let hook = json!([{
        "hooks": [{
            "type": "command",
            "command": wingseat,
            "args": ["hook", "--socket", socket, "claude"],
            "timeout": hook::TIMEOUT_SECS,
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
            assert_eq!(group["hooks"][0]["args"], json!(["hook", "--socket", "/tmp/a.sock", "claude"]));
        }
    }
}
