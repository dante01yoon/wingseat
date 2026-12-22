//! How to start Codex with the gate in place.
//!
//! Codex lets a call through when its hook crashes, cannot start, times out, or blocks without a
//! reason, and skips hooks nobody has trusted. So the hook runs inside a shell that turns every
//! failure into a block, and before each start we ask Codex itself whether it will run the hook.
//!
//! Hooks for one call run side by side, and any of them may replace the call's input. The last one
//! to finish wins, so another hook could change a command after a human approved it. We switch the
//! other hooks for these events off for this run.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;

use crate::hook;
use crate::launch::{parse_version, reported_version, uses_flag};

/// The version whose hook behaviour we tested. Older ones may show hooks less.
pub const MIN_VERSION: [u32; 3] = [0, 177, 4];
const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(20);
/// Codex's names for the two events, in its config and in its answers.
const EVENTS: [(&str, &str); 2] = [("PreToolUse", "preToolUse"), ("PermissionRequest", "permissionRequest")];
/// Runs its arguments. Whatever goes wrong with them, down to a missing file, becomes a block.
const OR_BLOCK: &str = r#""$0" "$@" || { echo "The action was not approved." >&2; exit 2; }"#;
/// Hosted tools run at OpenAI and never reach a hook.
const NO_HOSTED_TOOLS: [&str; 2] = [r#"web_search="disabled""#, "features.image_generation=false"];

/// Flags that would replace our hooks, run hooks nobody reviewed, or move the session out of reach.
const REFUSED_FLAGS: [&str; 7] =
    ["--remote", "--cloud", "--env", "--search", "--enable", "--disable", "--dangerously-bypass-hook-trust"];
/// Commands that work on sessions we did not start, or that we have not tested.
const REFUSED_COMMANDS: [&str; 11] = [
    "agents",
    "app",
    "app-server",
    "cloud",
    "debug",
    "exec-server",
    "mcp-server",
    "queue",
    "remote-control",
    "review",
    "sandbox",
];
/// `-c` keys that would undo ours.
const REFUSED_CONFIG: [&str; 3] = ["hooks", "features", "web_search"];

pub async fn command(wingseat: &Path, socket: &Path, args: Vec<String>) -> Result<Command> {
    if let Some(refused) = refused(&args) {
        bail!("{refused} would bypass the approval gate");
    }
    check_version().await?;
    let config = gated_config(wingseat, socket).await?;
    let mut codex = Command::new("codex");
    // A shared background server would run the agent outside our reach, without our config.
    codex.arg("--no-daemon").args(flags(&config)).args(args);
    Ok(codex)
}

/// The installed version, if it is new enough.
pub async fn check_version() -> Result<String> {
    let version = reported_version("codex").await.context("running codex")?;
    let found = version.split_whitespace().last().and_then(parse_version);
    ensure!(
        found.is_some_and(|found| found >= MIN_VERSION),
        "Codex CLI 0.177.4 or later is required, found {version:?}"
    );
    Ok(version)
}

/// Config under which Codex has confirmed that it will run our hooks.
///
/// Codex runs a hook only if its hash is trusted. We state the hash of our own two hooks for this
/// one run, so yours keep whatever trust they have, and then ask again to see that it took.
pub async fn gated_config(wingseat: &Path, socket: &Path) -> Result<Vec<String>> {
    let command = hook_command(wingseat, socket)?;
    let mut config: Vec<String> = NO_HOSTED_TOOLS.map(String::from).into();
    config.push("features.hooks=true".into());
    for (event, _) in EVENTS {
        let (command, seconds) = (toml_string(&command), hook::TIMEOUT_SECS);
        config.push(format!(
            r#"hooks.{event}=[{{hooks=[{{type="command",command={command},timeout={seconds}}}]}}]"#
        ));
    }
    let listed = hooks(&config).await?;
    let ours = our_hooks(&listed, &command)?;
    let states = listed
        .iter()
        .filter(|hook| can_change_a_call(hook))
        .map(|hook| {
            let [key, hash] = ["key", "currentHash"].map(|field| hook[field].as_str().map(toml_string));
            let (key, hash) = key.zip(hash).context("Codex described a hook without a key or hash")?;
            Ok(match ours.contains(&hook) {
                true => format!("{key}={{trusted_hash={hash},enabled=true}}"),
                false => format!("{key}={{enabled=false}}"),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    config.push(format!("hooks.state={{{}}}", states.join(",")));
    ensure_only_ours_run(&hooks(&config).await?, &command)?;
    Ok(config)
}

fn ensure_only_ours_run(listed: &[Value], command: &str) -> Result<()> {
    let ours = our_hooks(listed, command)?;
    for hook in listed.iter().filter(|hook| can_change_a_call(hook)) {
        let runs = hook["enabled"] != false && hook["trustStatus"] != "untrusted";
        if ours.contains(&hook) {
            ensure!(
                hook["enabled"] == true && hook["trustStatus"] == "trusted",
                "Codex would skip the approval hook: {hook}"
            );
        } else {
            ensure!(!runs, "another hook could change a call after you approve it: {hook}");
        }
    }
    Ok(())
}

fn can_change_a_call(hook: &Value) -> bool {
    EVENTS.iter().any(|(_, event)| hook["eventName"] == *event)
}

/// Our hook for each event, exactly as we wrote it.
fn our_hooks<'a>(listed: &'a [Value], command: &str) -> Result<Vec<&'a Value>> {
    let find = |event: &str| {
        listed.iter().find(|hook| {
            hook["eventName"] == event
                && hook["source"] == "sessionFlags"
                && hook["command"] == command
                && hook["matcher"].is_null()
                && hook["async"] != true
        })
    };
    EVENTS
        .iter()
        .map(|(_, event)| {
            find(event).with_context(|| {
                format!(
                    "Codex does not load the {event} approval hook. A managed configuration may forbid it"
                )
            })
        })
        .collect()
}

/// Asks Codex which hooks it has loaded, given this config.
async fn hooks(config: &[String]) -> Result<Vec<Value>> {
    let ask = async {
        let mut server = Command::new("codex")
            .arg("app-server")
            .args(flags(config))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdin = server.stdin.take().context("no stdin")?;
        let requests = [
            json!({ "id": 1, "method": "initialize",
                "params": { "clientInfo": { "name": "wingseat", "version": env!("CARGO_PKG_VERSION") } } }),
            json!({ "method": "initialized" }),
            json!({ "id": 2, "method": "hooks/list", "params": { "cwds": [std::env::current_dir()?] } }),
        ];
        for request in requests {
            stdin.write_all(format!("{request}\n").as_bytes()).await?;
        }
        let mut lines = BufReader::new(server.stdout.take().context("no stdout")?).lines();
        while let Some(line) = lines.next_line().await? {
            let mut message: Value = serde_json::from_str(&line)?;
            if message["id"] == 2 {
                let hooks = message["result"]["data"][0]["hooks"].take();
                return serde_json::from_value(hooks).with_context(|| format!("unexpected answer {message}"));
            }
        }
        bail!("Codex ended without an answer")
    };
    timeout(PREFLIGHT_TIMEOUT, ask)
        .await
        .context("Codex took too long")?
        .context("asking Codex for its hooks")
}

fn hook_command(wingseat: &Path, socket: &Path) -> Result<String> {
    let [wingseat, socket] =
        [wingseat, socket].map(|path| path.to_str().map(shell_quoted).context("a path is not UTF-8"));
    Ok(format!("/bin/sh -c {} {} hook --socket {} codex", shell_quoted(OR_BLOCK), wingseat?, socket?))
}

fn shell_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// JSON's escapes are a subset of those in a TOML basic string.
fn toml_string(text: &str) -> String {
    Value::from(text).to_string()
}

fn flags(config: &[String]) -> impl Iterator<Item = &str> {
    config.iter().flat_map(|entry| ["-c", entry])
}

fn refused(args: &[String]) -> Option<String> {
    let flag = REFUSED_FLAGS.into_iter().find(|flag| uses_flag(args, flag));
    let command = REFUSED_COMMANDS.into_iter().find(|command| args.iter().any(|arg| arg == command));
    let config = args.iter().enumerate().find_map(|(index, arg)| {
        let value = match arg.strip_prefix("--config").or_else(|| arg.strip_prefix("-c"))? {
            "" => args.get(index + 1)?,
            attached => attached,
        };
        REFUSED_CONFIG.iter().any(|key| value.contains(key)).then(|| format!("-c {value}"))
    });
    flag.or(command).map(String::from).or(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the hook command as Codex would, with a stand-in for the Wingseat binary.
    fn run_hook(script: Option<&str>) -> std::process::Output {
        use std::os::unix::fs::PermissionsExt;
        let directory =
            std::env::temp_dir().join(format!("wingseat it's a test {}", getrandom::u64().unwrap()));
        std::fs::create_dir(&directory).unwrap();
        let binary = directory.join("wingseat");
        if let Some(script) = script {
            std::fs::write(&binary, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&binary, PermissionsExt::from_mode(0o700)).unwrap();
        }
        let command = hook_command(&binary, Path::new("/tmp/a b.sock")).unwrap();
        let output = std::process::Command::new("/bin/sh").args(["-c", &command]).output().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
        output
    }

    #[test]
    fn every_way_the_hook_can_fail_is_a_block_with_a_reason() {
        for script in [None, Some("exit 1"), Some("exit 2"), Some("kill -ABRT $$"), Some("kill -KILL $$")] {
            let output = run_hook(script);
            assert_eq!(output.status.code(), Some(2), "{script:?}");
            assert!(!output.stderr.is_empty(), "{script:?}: Codex ignores a block without a reason");
        }
        let output = run_hook(Some(r#"echo "$@""#));
        assert!(output.status.success());
        assert_eq!(output.stdout, b"hook --socket /tmp/a b.sock codex\n");
    }

    #[test]
    fn a_hook_codex_changed_or_dropped_is_not_ours() {
        let hook = |event: &str| {
            json!({ "eventName": event, "source": "sessionFlags", "command": "x", "matcher": null,
                "async": false })
        };
        let both = [hook("preToolUse"), hook("permissionRequest")];
        assert_eq!(our_hooks(&both, "x").unwrap().len(), 2);
        assert!(our_hooks(&both[..1], "x").is_err());
        assert!(our_hooks(&both, "y").is_err());
        for (field, value) in [("matcher", json!("Bash")), ("async", json!(true)), ("source", json!("user"))]
        {
            let mut changed = both.clone();
            changed[0][field] = value;
            assert!(our_hooks(&changed, "x").is_err(), "{field}");
        }
    }

    #[test]
    fn we_start_only_if_no_other_hook_can_change_a_call() {
        let hook = |event: &str, command: &str, enabled: bool, trust: &str| {
            json!({ "eventName": event, "source": "sessionFlags", "command": command, "matcher": null,
                "enabled": enabled, "trustStatus": trust })
        };
        let ours =
            [hook("preToolUse", "x", true, "trusted"), hook("permissionRequest", "x", true, "trusted")];
        let with = |other: Value| ensure_only_ours_run(&[&ours[..], &[other]].concat(), "x").is_ok();
        assert!(with(hook("preToolUse", "y", false, "trusted")));
        assert!(with(hook("postToolUse", "y", true, "trusted")), "it sees the call too late to change it");
        assert!(!with(hook("preToolUse", "y", true, "trusted")));
        assert!(!with(hook("permissionRequest", "y", true, "managed")));
        for broken in [hook("preToolUse", "x", false, "trusted"), hook("preToolUse", "x", true, "modified")] {
            assert!(ensure_only_ours_run(&[broken, ours[1].clone()], "x").is_err());
        }
    }

    #[test]
    fn arguments_that_undo_the_gate_are_refused() {
        let refused =
            |args: &[&str]| refused(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>()).is_some();
        for args in [
            &["exec", "--remote=ws://x", "hi"][..],
            &["exec", "-c", "features.hooks=false", "hi"],
            &["-chooks.PreToolUse=[]"],
            &["--config=features={hooks=false}"],
            &["--disable", "hooks"],
            &["app-server"],
        ] {
            assert!(refused(args), "{args:?}");
        }
        assert!(!refused(&["exec", "-c", "model_reasoning_effort=low", "-m", "x", "explain hooks"]));
    }
}
