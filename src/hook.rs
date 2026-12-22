//! `wingseat hook`: what Claude Code runs before each tool call.
//!
//! Exit code 2 blocks the call. Claude Code lets the call through on any other failure, so every
//! path that is not a clear answer from the host must end in 2.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result};
use serde_json::json;

use crate::agent::{HookInput, Reply, Request};

const BLOCK: u8 = 2;

pub fn run(socket: &Path) -> ExitCode {
    match consult(socket, std::io::stdin().lock()) {
        Ok(Reply::Allow) => {
            let decision = json!({ "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "allow",
                "permissionDecisionReason": "Allowed by a human in Wingseat",
            }});
            println!("{decision}");
            ExitCode::SUCCESS
        }
        Ok(Reply::Pass) => ExitCode::SUCCESS,
        Ok(Reply::Deny { reason }) => block(&reason),
        Ok(other) => block(&format!("Wingseat sent an unexpected reply: {other:?}")),
        Err(error) => block(&format!("Wingseat could not get an approval: {error:#}")),
    }
}

fn block(reason: &str) -> ExitCode {
    eprintln!("{reason}");
    ExitCode::from(BLOCK)
}

fn consult(socket: &Path, stdin: impl Read) -> Result<Reply> {
    let hook: HookInput = serde_json::from_reader(stdin).context("unreadable hook input")?;
    let mut host = UnixStream::connect(socket).context("the host is not running")?;
    let mut request = serde_json::to_vec(&Request::Ask { hook })?;
    request.push(b'\n');
    host.write_all(&request)?;

    let mut line = String::new();
    BufReader::new(host).read_line(&mut line)?;
    serde_json::from_str(&line).context("the host went away without answering")
}
