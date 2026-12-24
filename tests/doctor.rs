//! `wingseat doctor` with a Mac we made up.

#[allow(dead_code, reason = "shared with tests/safety.rs, which uses all of it")]
mod common;

use std::os::unix::fs::PermissionsExt;

use common::*;

#[test]
fn doctor_prints_the_command_that_listens_on_the_tailscale_address() {
    let socket = fresh_socket();
    let programs = socket.parent().unwrap();
    std::fs::create_dir(programs).unwrap();
    let tailscale = programs.join("tailscale");
    std::fs::write(&tailscale, "#!/bin/sh\n[ \"$*\" = 'ip -4' ] && echo 100.101.102.103\n").unwrap();
    std::fs::set_permissions(&tailscale, PermissionsExt::from_mode(0o700)).unwrap();

    // Without Claude Code and Codex, so that they are not started.
    let mut doctor = std::process::Command::new(WINGSEAT);
    let output = doctor.args(["doctor", "--socket"]).arg(&socket).env("PATH", programs).output().unwrap();
    let report = String::from_utf8(output.stdout).unwrap();
    assert!(report.contains("run: wingseat host --listen 100.101.102.103:7878\n"), "{report}");
    assert!(!socket.exists(), "it starts nothing");
}
