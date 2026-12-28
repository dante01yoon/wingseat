//! `wingseat hook`: what an agent runs before each tool call.
//!
//! Exit code 2 with a reason on stderr blocks the call, for both vendors. We also ask them to block
//! when the hook fails in any other way, but every path here that is not a clear answer from the
//! host ends in [`block`], so that the agent learns why.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use crate::agent::{HookInput, PERMISSION_REQUEST, Reply, Request};
use crate::gate::Vendor;

const BLOCK: u8 = 2;
/// How long the agent lets the hook run. Longer than any approval waits, because a human may hold
/// the turn for a while.
pub const TIMEOUT_SECS: u32 = 3600;
/// We give up first, because only we can say why.
pub const GIVE_UP: Duration = Duration::from_secs(TIMEOUT_SECS as u64 - 60);
/// Codex can type into a running command without telling its hooks. An approved command therefore
/// gets an empty standard input, or approving `python3` would approve whatever is typed later.
/// This does not stop a command that opens `/dev/tty` itself.
const WITHOUT_STDIN: &str = "exec </dev/null || exit 1\n";

pub fn run(socket: &Path, vendor: Vendor) -> ExitCode {
    match consult(socket, vendor, std::io::stdin().lock()) {
        Ok(output) => {
            print!("{output}");
            ExitCode::SUCCESS
        }
        Err(error) => block(&format!("{error:#}")),
    }
}

fn block(reason: &str) -> ExitCode {
    eprintln!("Blocked by Wingseat. {reason}");
    ExitCode::from(BLOCK)
}

/// What to print to let the call go on. Everything else is an error.
fn consult(socket: &Path, vendor: Vendor, stdin: impl Read) -> Result<String> {
    let hook: HookInput = serde_json::from_reader(stdin).context("unreadable hook input")?;
    ensure_place_is_known(&hook)?;
    let allowed = allow(vendor, &hook)?;
    match ask(socket, vendor, hook).context("Wingseat could not get an approval")? {
        Reply::Allow => Ok(allowed),
        Reply::Pass => Ok(String::new()),
        Reply::Deny { reason } => bail!(reason),
        other => bail!("Wingseat sent an unexpected reply: {other:?}"),
    }
}

/// A command means something only together with the directory it runs in.
fn ensure_place_is_known(hook: &HookInput) -> Result<()> {
    ensure!(!hook.tool_target_is_remote, "It would run on another machine, in a directory we are not told");
    ensure!(Path::new(&hook.cwd).is_absolute(), "The agent did not say in which directory it would run");
    Ok(())
}

fn ask(socket: &Path, vendor: Vendor, hook: HookInput) -> Result<Reply> {
    let mut host = UnixStream::connect(socket).context("the host is not running")?;
    host.set_read_timeout(Some(GIVE_UP))?;
    let mut request = serde_json::to_vec(&Request::Ask { vendor, hook })?;
    request.push(b'\n');
    host.write_all(&request)?;

    let mut line = String::new();
    BufReader::new(host).read_line(&mut line).context("no answer")?;
    serde_json::from_str(&line).context("the host went away without answering")
}

fn allow(vendor: Vendor, hook: &HookInput) -> Result<String> {
    let answer = |output: Value| json!({ "hookSpecificOutput": output }).to_string();
    if hook.hook_event_name == PERMISSION_REQUEST {
        return Ok(answer(json!({
            "hookEventName": PERMISSION_REQUEST,
            "decision": { "behavior": "allow" },
        })));
    }
    // To Codex, an allow that changes nothing is a mistake, and the call is blocked. No objection is
    // an empty answer.
    if vendor == Vendor::Codex && hook.tool_name != "Bash" {
        return Ok(String::new());
    }
    let mut output = json!({
        "hookEventName": "PreToolUse",
        "permissionDecision": "allow",
        "permissionDecisionReason": "Allowed by a human in Wingseat",
    });
    if vendor == Vendor::Codex {
        let command = hook.tool_input["command"].as_str().context("a shell call without a command")?;
        output["updatedInput"] = json!({ "command": format!("{WITHOUT_STDIN}{command}") });
    }
    Ok(answer(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(vendor: Vendor, event: &str, tool: &str, input: Value) -> Result<Value> {
        let hook = HookInput {
            hook_event_name: event.into(),
            tool_name: tool.into(),
            tool_input: input,
            cwd: "/".into(),
            tool_target_is_remote: false,
        };
        let output = allow(vendor, &hook)?;
        // Nothing at all means no objection.
        let output: Value = if output.is_empty() { json!({}) } else { serde_json::from_str(&output)? };
        Ok(output["hookSpecificOutput"].clone())
    }

    #[test]
    fn only_an_approved_codex_shell_command_loses_its_stdin() {
        let input = json!({ "command": "python3" });
        let codex = allowed(Vendor::Codex, "PreToolUse", "Bash", input.clone()).unwrap();
        assert_eq!(codex["updatedInput"]["command"], "exec </dev/null || exit 1\npython3");
        let claude = allowed(Vendor::Claude, "PreToolUse", "Bash", input.clone()).unwrap();
        assert!(claude.get("updatedInput").is_none());
        let patch = allowed(Vendor::Codex, "PreToolUse", "apply_patch", input).unwrap();
        assert!(patch.is_null(), "Codex rejects an allow without updatedInput");
        assert!(allowed(Vendor::Codex, "PreToolUse", "Bash", json!({ "command": ["ls"] })).is_err());
    }

    #[test]
    fn a_permission_request_is_answered_in_its_own_shape() {
        let output = allowed(Vendor::Codex, "PermissionRequest", "Bash", json!({ "command": "ls" })).unwrap();
        assert_eq!(
            output,
            json!({ "hookEventName": "PermissionRequest", "decision": { "behavior": "allow" } })
        );
    }

    #[test]
    fn a_call_without_a_known_directory_is_refused() {
        let known = |place: Value| {
            let mut hook = json!({ "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {} });
            hook.as_object_mut().unwrap().extend(place.as_object().unwrap().clone());
            serde_json::from_value(hook).is_ok_and(|hook| ensure_place_is_known(&hook).is_ok())
        };
        assert!(known(json!({ "cwd": "/work" })));
        assert!(known(json!({ "cwd": "/work", "tool_target_is_remote": false })));
        for place in [
            json!({}),
            json!({ "cwd": "" }),
            json!({ "cwd": "work" }),
            json!({ "cwd": "/work", "tool_target_is_remote": true }),
            json!({ "cwd": "/work", "tool_target_is_remote": "yes" }),
        ] {
            assert!(!known(place.clone()), "{place}");
        }
    }
}
