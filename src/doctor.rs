//! `wingseat doctor`: what is missing or risky on this Mac, and how to fix it. Changes nothing.

use std::fmt::Write;
use std::path::Path;
use std::process::ExitCode;

use anyhow::Result;
use objc2_core_graphics::CGPreflightScreenCaptureAccess;
use tokio::net::UnixStream;
use tokio::process::Command;

use crate::input::Injector;
use crate::{claude, codex};

const SETTINGS: &str = "open 'x-apple.systempreferences:com.apple.preference.security?Privacy_";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Good,
    /// Worth knowing. Nothing has to change.
    Note,
    Bad,
}

#[derive(Debug)]
struct Finding {
    mark: Mark,
    what: String,
    fix: Option<String>,
}

fn good(what: impl Into<String>) -> Finding {
    Finding { mark: Mark::Good, what: what.into(), fix: None }
}

fn note(what: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding { mark: Mark::Note, what: what.into(), fix: Some(fix.into()) }
}

fn bad(what: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding { mark: Mark::Bad, what: what.into(), fix: Some(fix.into()) }
}

pub async fn run(socket: &Path) -> Result<ExitCode> {
    let wingseat = std::env::current_exe()?;
    let terminal = Terminal {
        app: std::env::var("__CFBundleIdentifier").or(std::env::var("TERM_PROGRAM")).ok(),
        sees_screen: CGPreflightScreenCaptureAccess(),
        can_click: Injector::is_permitted(),
        is_tmux: std::env::var_os("TMUX").is_some(),
    };
    let (claude, codex, network, host) =
        tokio::join!(claude_health(), codex_health(&wingseat, socket), network(), host(socket));

    let name = terminal.app.as_deref().unwrap_or("unknown");
    let sections = [
        (format!("If you start the host from this terminal app ({name})"), terminal.for_the_host()),
        (format!("If you start the agent from this terminal app ({name})"), terminal.for_the_agent()),
        ("Agents".into(), vec![claude, codex]),
        ("Host".into(), vec![host, network]),
    ];
    let mut report = String::new();
    for (title, findings) in &sections {
        writeln!(report, "{title}")?;
        for Finding { mark, what, fix } in findings {
            let sign = match mark {
                Mark::Good => "ok  ",
                Mark::Note => "note",
                Mark::Bad => "FIX ",
            };
            writeln!(report, "  {sign}  {what}")?;
            for line in fix.iter().flat_map(|fix| fix.lines()) {
                writeln!(report, "        {line}")?;
            }
        }
        writeln!(report)?;
    }
    print!("{report}");
    // This terminal cannot suit both the host and the agent, so only an agent that does not work counts.
    let has_agent = sections[2].1.iter().any(|agent| agent.mark == Mark::Good);
    Ok(if has_agent { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// macOS gives these permissions to an app and to everything started from it.
struct Terminal {
    app: Option<String>,
    sees_screen: bool,
    can_click: bool,
    is_tmux: bool,
}

impl Terminal {
    fn for_the_host(&self) -> Vec<Finding> {
        let mut findings = vec![match self.sees_screen {
            true => good("Screen Recording is allowed"),
            false => bad(
                "Screen Recording is not allowed, so there would be no picture",
                format!(
                    "Run: {SETTINGS}ScreenCapture'\nTurn it on for this app, then quit and reopen the app."
                ),
            ),
        }];
        findings.push(match self.can_click {
            true => good("Accessibility is allowed, so --control works"),
            false => note(
                "Accessibility is not allowed. You need it only for --control",
                format!(
                    "Run: {SETTINGS}Accessibility'\nTurn it on for this app, then quit and reopen the app."
                ),
            ),
        });
        if self.is_tmux {
            findings.push(bad(
                "This is tmux. Any of your processes can read the pairing link from it",
                "Start the host in a window without tmux.",
            ));
        }
        findings
    }

    fn for_the_agent(&self) -> Vec<Finding> {
        let risks = [
            (self.sees_screen, "see the screen, including a pairing link", "ScreenCapture"),
            (self.can_click, "click Allow in a browser on this Mac", "Accessibility"),
        ];
        let found: Vec<_> = risks
            .into_iter()
            .filter(|(is_granted, ..)| *is_granted)
            .map(|(_, risk, pane)| {
                bad(
                    format!("A command you allow could {risk}"),
                    format!("Start the agent from another terminal app. Or run: {SETTINGS}{pane}'\nand turn this app off there."),
                )
            })
            .collect();
        if found.is_empty() { vec![good("It can neither see the screen nor click")] } else { found }
    }
}

async fn claude_health() -> Finding {
    match claude::check_version().await {
        Err(error) => bad(
            format!("Claude Code: {error:#}"),
            "Only if you want to use it, run: npm install -g @anthropic-ai/claude-code@latest",
        ),
        Ok(version) => match claude::check_hooks_run().await {
            Ok(()) => good(format!("Claude Code {version}. It ran a test hook")),
            Err(error) => bad(
                format!("Claude Code {version}: {error:#}"),
                "Look for disableAllHooks or allowManagedHooksOnly in\n\
                 /Library/Application Support/ClaudeCode/managed-settings.json, or ask who manages this Mac.",
            ),
        },
    }
}

async fn codex_health(wingseat: &Path, socket: &Path) -> Finding {
    match codex::check_version().await {
        Err(error) => bad(
            format!("Codex: {error:#}"),
            "Only if you want to use it, run: npm install -g @openai/codex@latest",
        ),
        Ok(version) => match codex::gated_config(wingseat, socket, Vec::new()).await {
            Ok(_) => {
                good(format!("Codex {version}. It confirmed that it would run the approval hook, alone"))
            }
            Err(error) => bad(
                format!("Codex {version}: {error:#}"),
                "Look at the hooks in ~/.codex/config.toml, in this project's .codex/config.toml and in\n\
                 /etc/codex/requirements.toml.",
            ),
        },
    }
}

async fn host(socket: &Path) -> Finding {
    match UnixStream::connect(socket).await {
        Ok(_) => good(format!("Running on {}", socket.display())),
        Err(_) => note("Not running", "Run: wingseat host"),
    }
}

async fn network() -> Finding {
    let output = Command::new("tailscale").args(["ip", "-4"]).output().await;
    let address = output
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok()?.trim().parse::<std::net::Ipv4Addr>().ok());
    match address {
        Some(ip) => note("Tailscale is on", format!("For a phone, run: wingseat host --listen {ip}:7878")),
        None => note(
            "Tailscale was not found. Without it only a browser on this Mac is protected on the way",
            "For a phone, set up https://tailscale.com/download on both devices.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_host_needs_is_what_the_agent_must_not_have() {
        let marks = |sees_screen, can_click, is_tmux| {
            let terminal = Terminal { app: None, sees_screen, can_click, is_tmux };
            [terminal.for_the_host(), terminal.for_the_agent()]
                .map(|findings| findings.iter().map(|finding| finding.mark).collect::<Vec<_>>())
        };
        use Mark::*;
        assert_eq!(marks(true, true, false), [vec![Good, Good], vec![Bad, Bad]]);
        assert_eq!(marks(false, false, false), [vec![Bad, Note], vec![Good]]);
        assert_eq!(marks(true, false, true), [vec![Good, Note, Bad], vec![Bad]]);
    }
}
