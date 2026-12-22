//! `wingseat hook`: what an agent runs before each tool call.
//!
//! Exit code 2 with a reason on stderr blocks the call, for both vendors. They let the call through
//! on any other failure, and Codex does so even for exit code 2 if stderr is empty. So every path
//! that is not a clear answer from the host must end in [`block`].

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::agent::{HookInput, PERMISSION_REQUEST, Reply, Request};
use crate::gate::Vendor;

const BLOCK: u8 = 2;
/// How long the agent lets the hook run. Longer than any approval waits, because a human may hold
/// the turn for a while.
pub const TIMEOUT_SECS: u32 = 3600;
/// We give up first, because Codex lets a call through when its hook times out.
const GIVE_UP: Duration = Duration::from_secs(TIMEOUT_SECS as u64 - 60);
/// Codex can type into a running command without telling its hooks. An approved command therefore
/// gets no input, or approving `python3` would approve whatever is typed into it later.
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
    let allowed = allow(vendor, &hook)?;
    match ask(socket, vendor, hook).context("Wingseat could not get an approval")? {
        Reply::Allow => Ok(allowed.to_string()),
        Reply::Pass => Ok(String::new()),
        Reply::Deny { reason } => bail!(reason),
        other => bail!("Wingseat sent an unexpected reply: {other:?}"),
    }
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

fn allow(vendor: Vendor, hook: &HookInput) -> Result<Value> {
    if hook.hook_event_name == PERMISSION_REQUEST {
        return Ok(json!({ "hookSpecificOutput": {
            "hookEventName": PERMISSION_REQUEST,
            "decision": { "behavior": "allow" },
        }}));
    }
    let mut output = json!({
        "hookEventName": "PreToolUse",
        "permissionDecision": "allow",
        "permissionDecisionReason": "Allowed by a human in Wingseat",
    });
    if vendor == Vendor::Codex && hook.tool_name == "Bash" {
        let command = hook.tool_input["command"].as_str().context("a shell call without a command")?;
        output["updatedInput"] = json!({ "command": format!("{WITHOUT_STDIN}{command}") });
    }
    Ok(json!({ "hookSpecificOutput": output }))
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
        };
        allow(vendor, &hook).map(|output| output["hookSpecificOutput"].clone())
    }

    #[test]
    fn only_an_approved_codex_shell_command_loses_its_stdin() {
        let input = json!({ "command": "python3" });
        let codex = allowed(Vendor::Codex, "PreToolUse", "Bash", input.clone()).unwrap();
        assert_eq!(codex["updatedInput"]["command"], "exec </dev/null || exit 1\npython3");
        let claude = allowed(Vendor::Claude, "PreToolUse", "Bash", input.clone()).unwrap();
        assert!(claude.get("updatedInput").is_none());
        let patch = allowed(Vendor::Codex, "PreToolUse", "apply_patch", input).unwrap();
        assert!(patch.get("updatedInput").is_none());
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
}
