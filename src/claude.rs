//! How to start Claude Code with the gate in place.
//!
//! Hooks for one call run side by side, and any of them may replace the call's input. The last one
//! to finish wins, so another hook could change a command after a human approved it. Claude Code
//! has no way to list its hooks. We therefore load no settings, plugins, skills or agents from
//! files, which are the places another hook could come from.

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::time::timeout;

use crate::hook;
use crate::launch::{parse_version, reported_version, uses_flag};

/// The first version where `onFailure: "block"` exists on `PreSkillShellCommand` as well.
pub const MIN_VERSION: [u32; 3] = [2, 1, 332];
const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(20);
/// Flags that would replace our hooks, add others, switch them off, or move the session out of our reach.
const REFUSED_FLAGS: [&str; 14] = [
    "--settings",
    "--setting-sources",
    "--managed-settings",
    "--plugin-dir",
    "--plugin-url",
    "--agents",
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
    check_hooks_run().await?;
    let mut claude = Command::new("claude");
    claude
        // Brings back the project's CLAUDE.md, which comes with the settings sources we switch off.
        // It takes every argument up to the next flag, so it cannot come last.
        .arg("--add-dir")
        .arg(std::env::current_dir()?)
        .env("CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD", "1")
        .args(with_settings(&settings(wingseat, socket)))
        .args(personal_instructions(&args).into_iter().flatten())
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

/// Starts Claude Code just far enough to run its start-up hooks, without a model, to see that hooks
/// given the way we give them do run. A managed policy can switch them off.
pub async fn check_hooks_run() -> Result<()> {
    let proof = std::env::temp_dir().join(format!("wingseat-hooks-run-{:016x}", getrandom::u64()?));
    let hook = json!([{ "hooks": [{ "type": "command", "command": "/usr/bin/touch", "args": [proof] }] }]);
    let settings = json!({ "disableAllHooks": false, "hooks": { "SessionStart": hook } });
    let run = Command::new("claude")
        .args(with_settings(&settings))
        .arg("--init-only")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .status();
    timeout(PREFLIGHT_TIMEOUT, run).await.context("Claude Code took too long to start")??;
    std::fs::remove_file(&proof).context(
        "Claude Code did not run a test hook, so it would not run the approval hook either. \
         A managed policy may have switched hooks off",
    )
}

fn with_settings(settings: &Value) -> [String; 4] {
    ["--settings".into(), settings.to_string(), "--setting-sources".into(), String::new()]
}

/// Your own CLAUDE.md as text, unless `args` already add some. Adding ~/.claude as a directory would
/// also bring it in, but it lets the agent work in there, and Claude Code asks about it every time.
fn personal_instructions(args: &[String]) -> Option<[OsString; 2]> {
    const FLAG: &str = "--append-system-prompt-file";
    let file = Path::new(&std::env::var_os("HOME")?).join(".claude/CLAUDE.md");
    let is_taken = uses_flag(args, FLAG) || uses_flag(args, "--append-system-prompt");
    (!is_taken && file.is_file()).then(|| [FLAG.into(), file.into()])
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
