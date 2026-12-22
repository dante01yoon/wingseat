//! How to start Codex with the gate in place.
//!
//! Codex lets a call through when its hook crashes, cannot start or times out, unless the hook says
//! `onFailure = "block"`. It also skips hooks nobody has trusted. So before each start we ask Codex
//! itself whether it will run our hooks, and run them that way.
//!
//! Hooks for one call run side by side, and any of them may replace the call's input. The last one
//! to finish wins, so another hook could change a command after a human approved it. We switch the
//! other hooks for these events off for this run.
//!
//! The answer is worth something only if Codex then starts the way we asked about. Arguments that
//! could change its directory, its configuration or its hooks are therefore refused, by letting
//! through only those we know.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;

use crate::hook;
use crate::launch::{parse_version, reported_version};

/// The version whose hook behaviour we tested. Older ones may show hooks less.
pub const MIN_VERSION: [u32; 3] = [0, 177, 4];
const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(20);
/// Codex's names for the two events, in its config and in its answers.
const EVENTS: [(&str, &str); 2] = [("PreToolUse", "preToolUse"), ("PermissionRequest", "permissionRequest")];
/// What Codex would do without asking our hooks. Hosted tools run at OpenAI, and the background agent
/// that tidies up memories skips the hooks of a session.
const NO_UNGATED_WORK: [&str; 3] =
    [r#"web_search="disabled""#, "features.image_generation=false", "features.memories=false"];

const ALLOWED_FLAGS: [&str; 5] = [
    "--dangerously-bypass-approvals-and-sandbox",
    "--ephemeral",
    "--json",
    "--no-alt-screen",
    "--skip-git-repo-check",
];
const ALLOWED_WITH_VALUE: [&str; 13] = [
    "-a",
    "--ask-for-approval",
    "--add-dir",
    "--color",
    "-i",
    "--image",
    "-m",
    "--model",
    "-o",
    "--output-last-message",
    "--output-schema",
    "-s",
    "--sandbox",
];

/// The user's arguments, once we know that they leave the gate alone.
#[derive(Debug, Default, PartialEq)]
struct Arguments {
    /// Values of `-c`, which Codex must see during the check as well.
    config: Vec<String>,
    /// `exec` and flags, in the order given.
    passed: Vec<String>,
    prompt: Option<String>,
}

pub async fn command(wingseat: &Path, socket: &Path, args: Vec<String>) -> Result<Command> {
    let Arguments { config, passed, prompt } = Arguments::parse(args)?;
    check_version().await?;
    let config = gated_config(wingseat, socket, config).await?;
    let mut codex = Command::new("codex");
    // A shared background server would run the agent outside our reach, without our config.
    codex.arg("--no-daemon").args(flags(&config)).args(passed);
    // Behind `--`, no prompt can be taken for a flag or a command.
    codex.args(prompt.iter().flat_map(|prompt| ["--", prompt]));
    Ok(codex)
}

impl Arguments {
    fn parse(args: Vec<String>) -> Result<Self> {
        let mut parsed = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let (flag, attached) = match arg.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
                _ => (arg.as_str(), None),
            };
            let mut value =
                || attached.clone().or_else(|| args.next()).context(format!("{flag} needs a value"));
            match flag {
                "-c" | "--config" => {
                    let entry = value()?;
                    ensure!(is_harmless(&entry), "Wingseat does not pass -c {entry} on to Codex");
                    parsed.config.push(entry);
                }
                _ if ALLOWED_WITH_VALUE.contains(&flag) => {
                    let value = value()?;
                    // Codex would take it for the next flag.
                    ensure!(!value.starts_with('-'), "{flag} needs a value, not {value}");
                    parsed.passed.extend([flag.to_string(), value]);
                }
                _ if ALLOWED_FLAGS.contains(&arg.as_str()) => parsed.passed.push(arg),
                "exec" if !parsed.passed.contains(&arg) && parsed.prompt.is_none() => parsed.passed.push(arg),
                "--" => parsed.set_prompt(args.next().context("-- needs a prompt")?)?,
                // `resume`, `review`, `login` and so on. Some start elsewhere, and we tested none.
                _ if arg.starts_with('-') || !arg.contains(char::is_whitespace) => bail!(
                    "Wingseat does not pass {arg:?} on to Codex, because it has not been checked against \
                     the approval gate. If it is your prompt, put -- in front of it"
                ),
                _ => parsed.set_prompt(arg)?,
            }
        }
        Ok(parsed)
    }

    fn set_prompt(&mut self, prompt: String) -> Result<()> {
        ensure!(self.prompt.replace(prompt).is_none(), "Codex takes one prompt. Put quotes around it");
        Ok(())
    }
}

/// Neither of these keys has a say in hooks, folders or profiles.
fn is_harmless(entry: &str) -> bool {
    let key = entry.split('=').next().unwrap_or_default();
    key == "model_reasoning_effort" || key.starts_with("mcp_servers.")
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

/// Config under which Codex has confirmed that it will run our hooks. Starts with the user's own.
///
/// Codex runs a hook only if its hash is trusted. We state the hash of our own two hooks for this
/// one run, so yours keep whatever trust they have, and then ask again to see that it took.
pub async fn gated_config(wingseat: &Path, socket: &Path, user: Vec<String>) -> Result<Vec<String>> {
    let command = hook_command(wingseat, socket)?;
    let with_policy = |policy: &str| {
        let (command, seconds) = (toml_string(&command), hook::TIMEOUT_SECS);
        let hooks = EVENTS.map(|(event, _)| {
            format!(
                r#"hooks.{event}=[{{hooks=[{{type="command",command={command},timeout={seconds},onFailure="{policy}"}}]}}]"#
            )
        });
        let fixed = NO_UNGATED_WORK.into_iter().chain(["features.hooks=true"]).map(String::from);
        user.iter().cloned().chain(fixed).chain(hooks).collect::<Vec<_>>()
    };
    let mut config = with_policy("block");
    let lenient = with_policy("continue");
    let (listed, lenient) = tokio::try_join!(hooks(&config), hooks(&lenient))?;
    let ours = our_hooks(&listed, &command)?;
    ensure_policy_counts(&ours, &our_hooks(&lenient, &command)?)?;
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

/// Codex does not list a hook's failure policy, but its hash covers it. If the hash is the same for
/// both policies, this Codex did not read ours, and a hook that fails would let the call through.
fn ensure_policy_counts(blocking: &[&Value], lenient: &[&Value]) -> Result<()> {
    let hash = |hook: &Value| {
        let hash = hook["currentHash"].as_str()?.strip_prefix("sha256:")?;
        (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| hash.to_owned())
    };
    let differ = |(a, b): (&&Value, &&Value)| hash(a).zip(hash(b)).is_some_and(|(a, b)| a != b);
    ensure!(
        blocking.len() == lenient.len() && blocking.iter().zip(lenient).all(differ),
        "this Codex ignores onFailure, so a hook that fails would let the action run"
    );
    Ok(())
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

/// Every folder above this one, as if the user trusted it. Codex asks for that after we have looked,
/// and then loads the project's hooks too.
fn trusting(directory: &Path) -> Result<String> {
    let folders = directory.ancestors().map(|folder| {
        let folder = folder.to_str().context("the current directory is not UTF-8")?;
        Ok(format!(r#"{}={{trust_level="trusted"}}"#, toml_string(folder)))
    });
    Ok(format!("projects={{{}}}", folders.collect::<Result<Vec<_>>>()?.join(",")))
}

/// Asks Codex which hooks it would load here, given this config.
async fn hooks(config: &[String]) -> Result<Vec<Value>> {
    let ask = async {
        let directory = std::env::current_dir()?;
        let mut server = Command::new("codex")
            .arg("app-server")
            .args(flags(config))
            .args(["-c", &trusting(&directory)?])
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
            json!({ "id": 2, "method": "hooks/list", "params": { "cwds": [directory] } }),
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
    Ok(format!("{} hook --socket {} codex", wingseat?, socket?))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Arguments> {
        Arguments::parse(args.iter().map(|arg| arg.to_string()).collect())
    }

    #[test]
    fn a_path_with_quotes_and_spaces_stays_one_word() {
        let command = hook_command(Path::new("/a b/it's/wingseat"), Path::new("/tmp/$x.sock")).unwrap();
        let script = format!("printf '%s|' {command}");
        let output = std::process::Command::new("/bin/sh").args(["-c", &script]).output().unwrap();
        assert_eq!(output.stdout, b"/a b/it's/wingseat|hook|--socket|/tmp/$x.sock|codex|");
    }

    #[test]
    fn a_codex_that_ignores_the_failure_policy_is_refused() {
        let hook = |digit: &str| json!({ "currentHash": format!("sha256:{}", digit.repeat(64)) });
        let check = |blocking: [&str; 2], lenient: [&str; 2]| {
            let [blocking, lenient] = [blocking, lenient].map(|hashes| hashes.map(hook));
            ensure_policy_counts(&blocking.each_ref(), &lenient.each_ref()).is_ok()
        };
        assert!(check(["a", "b"], ["c", "d"]));
        assert!(!check(["a", "b"], ["a", "d"]));
        assert!(!check(["a", "b"], ["c", "b"]));
    }

    #[test]
    fn a_missing_comparison_hash_is_not_evidence_of_failure_blocking() {
        let whole = json!({ "currentHash": format!("sha256:{}", "a".repeat(64)) });
        for hash in [json!(null), json!(1), json!(""), json!("b".repeat(64)), json!("sha256:b")] {
            let broken = json!({ "currentHash": hash });
            assert!(ensure_policy_counts(&[&whole], &[&broken]).is_err(), "{hash}");
            assert!(ensure_policy_counts(&[&broken], &[&whole]).is_err(), "{hash}");
        }
        assert!(ensure_policy_counts(&[&whole], &[&json!({})]).is_err());
        assert!(ensure_policy_counts(&[&whole], &[]).is_err());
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
    fn only_known_arguments_reach_codex() {
        for args in [
            &["exec", "--remote=ws://x", "say hi"][..],
            &["exec", "-c", "features.hooks=false", "say hi"],
            &["-chooks.PreToolUse=[]"],
            &["--config=features={hooks=false}"],
            &["-c", r#"projects."/".trust_level="trusted""#],
            &["-c", "mcp_servers={}"],
            &["--disable", "hooks"],
            &["-C", "/elsewhere"],
            &["-C/elsewhere"],
            &["--cd=/elsewhere"],
            &["-p", "work"],
            &["--profile=work"],
            &["--worktree"],
            &["exec", "--trust", "say hi"],
            &["exec", "--ignore-user-config", "say hi"],
            &["--dangerously-bypass-hook-trust"],
            &["resume", "--last"],
            &["exec", "resume"],
            &["exec", "exec"],
            &["app-server"],
            &["two", "words"],
            &["one prompt", "another prompt"],
            &["-m"],
            &["-m", "-C", "/else where"],
            &["--model=-C"],
            &["--"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn config_is_checked_too_and_a_prompt_stays_a_prompt() {
        let args = ["exec", "-c", "model_reasoning_effort=low", "--model=x", "explain --cd", "--json"];
        let expected = Arguments {
            config: vec!["model_reasoning_effort=low".into()],
            passed: ["exec", "--model", "x", "--json"].map(String::from).into(),
            prompt: Some("explain --cd".into()),
        };
        assert_eq!(parse(&args).unwrap(), expected);
        assert_eq!(parse(&["--", "resume"]).unwrap().prompt.unwrap(), "resume");
        assert_eq!(parse(&[]).unwrap(), Arguments::default());
    }

    #[test]
    fn the_check_covers_folders_the_user_may_trust_later() {
        let expected = r#"projects={"/a/b"={trust_level="trusted"},"/a"={trust_level="trusted"},"/"={trust_level="trusted"}}"#;
        assert_eq!(trusting(Path::new("/a/b")).unwrap(), expected);
    }
}
