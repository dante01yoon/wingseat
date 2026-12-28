//! What macOS itself says about who keeps this Mac awake. Other programs do too, so only the lines of
//! our own process count.

#[allow(dead_code, reason = "shared with tests/safety.rs, which uses all of it")]
mod common;

use std::process::Stdio;
use std::time::Duration;

use common::*;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout};

const SYSTEM: &str = "PreventUserIdleSystemSleep";

async fn held_by(pid: u32) -> Vec<String> {
    let output = Command::new("/usr/bin/pmset").args(["-g", "assertions"]).output().await.unwrap();
    let list = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(list.contains("Listed by owning process"), "{list}");
    let owner = format!("pid {pid}(");
    let ours = list.lines().filter(|line| line.trim_start().starts_with(&owner));
    // pid 1(name): [0x1] 00:00:00 Kind named: "why"
    ours.map(|line| line.split(" named: ").next().unwrap().rsplit(' ').next().unwrap().into()).collect()
}

async fn until_held(pid: u32, wanted: &[&str]) {
    let mut held = held_by(pid).await;
    for _ in 0..50 {
        if held == wanted {
            return;
        }
        sleep(Duration::from_millis(100)).await;
        held = held_by(pid).await;
    }
    panic!("process {pid} holds {held:?}, not {wanted:?}");
}

/// A process that is connected like `wingseat claude` is while its agent runs.
async fn launcher(socket: &std::path::Path) -> Child {
    let mut launcher = Command::new("/usr/bin/nc")
        .arg("-U")
        .arg(socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    launcher.stdin.as_mut().unwrap().write_all(b"{\"type\":\"supervise\"}\n").await.unwrap();
    let mut reply = String::new();
    let mut lines = BufReader::new(launcher.stdout.as_mut().unwrap());
    timeout(Duration::from_secs(5), lines.read_line(&mut reply)).await.unwrap().unwrap();
    assert!(reply.contains("supervising"), "{reply}");
    launcher
}

#[tokio::test]
async fn the_mac_stays_awake_exactly_while_an_agent_is_connected() {
    let (host, mut lines, socket) = host_process("127.0.0.1:0").await;
    let host = host.id().unwrap();
    let _viewer = Viewer::pair(&next_link(&mut lines).await).await;
    until_held(host, &[]).await;

    let mut ends = launcher(&socket).await;
    until_held(host, &[SYSTEM]).await;
    let mut crashes = launcher(&socket).await;
    until_held(host, &[SYSTEM, SYSTEM]).await;

    ends.stdin.take().unwrap().write_all(b"{\"type\":\"ended\",\"left\":0}\n").await.unwrap();
    until_held(host, &[SYSTEM]).await;
    crashes.kill().await.unwrap(); // SIGKILL
    until_held(host, &[]).await;
}

#[tokio::test]
async fn a_killed_host_does_not_keep_the_mac_awake() {
    let (mut host, _lines, socket) = host_process("127.0.0.1:0").await;
    let pid = host.id().unwrap();
    while !socket.exists() {
        sleep(Duration::from_millis(20)).await;
    }
    let _launcher = launcher(&socket).await;
    until_held(pid, &[SYSTEM]).await;
    host.kill().await.unwrap(); // SIGKILL
    until_held(pid, &[]).await;
}

/// Ctrl-Z suspends the launcher, so it cannot let go of anything itself.
#[tokio::test]
async fn stop_lets_the_mac_sleep_even_if_the_launcher_is_suspended() {
    let (mut host, mut lines, socket) = host_process("127.0.0.1:0").await;
    let pid = host.id().unwrap();
    let mut viewer = Viewer::pair(&next_link(&mut lines).await).await;
    let launcher = launcher(&socket).await;
    let launcher_pid = launcher.id().unwrap();
    // SAFETY: plain system call on a child that has not been waited for.
    assert_eq!(unsafe { libc::kill(launcher_pid as i32, libc::SIGSTOP) }, 0);
    until_held(pid, &[SYSTEM]).await;

    viewer.send(json!({ "type": "stop" })).await;
    timeout(Duration::from_secs(10), host.wait()).await.expect("the host ends").unwrap();
    until_held(pid, &[]).await;
    assert_eq!(held_by(launcher_pid).await, Vec::<String>::new());
}
