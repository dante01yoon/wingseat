//! One test per safety promise, end to end: the action is blocked unless a paired human allowed it.

mod common;

use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Error, Message};

#[tokio::test]
async fn allow_lets_exactly_one_action_through() {
    let mut host = TestHost::start(PATIENT, None).await;
    let mut viewer = host.pair().await;
    let first = hook(&host.socket, "Bash").await;
    let id = viewer.waiting_ask().await;
    viewer.send(json!({ "type": "decide", "id": id, "allow": true })).await;
    assert_allowed(first).await;

    // The same command again is a new question, and an old answer does not fit it.
    let second = hook(&host.socket, "Bash").await;
    let next = viewer.status(|s| s["asks"][0]["id"].as_u64().is_some_and(|next| next != id)).await;
    viewer.send(json!({ "type": "decide", "id": id, "allow": true })).await;
    viewer.send(json!({ "type": "decide", "id": next["asks"][0]["id"], "allow": false })).await;
    assert_blocked(second, "denied").await;
}

#[tokio::test]
async fn codex_goes_through_the_same_gate() {
    let mut host = TestHost::start(PATIENT, None).await;
    let mut viewer = host.pair().await;
    let command = hook_of("codex", "PreToolUse", &host.socket, "Bash").await;
    let status = viewer.status(|s| !s["asks"].as_array().unwrap().is_empty()).await;
    assert_eq!(status["asks"][0]["vendor"], "codex");
    viewer.send(json!({ "type": "decide", "id": status["asks"][0]["id"], "allow": true })).await;
    let allowed = assert_allowed(command).await;
    assert_eq!(allowed["updatedInput"]["command"], "exec </dev/null || exit 1\nrm important.txt");

    let patch = hook_of("codex", "PreToolUse", &host.socket, "apply_patch").await;
    let id = viewer.waiting_ask().await;
    viewer.send(json!({ "type": "decide", "id": id, "allow": false })).await;
    assert_blocked(patch, "denied").await;

    // Leaving the sandbox is a question of its own, even for a call that was just allowed.
    let escalation = hook_of("codex", "PermissionRequest", &host.socket, "Bash").await;
    let status = viewer.status(|s| s["asks"][0]["purpose"] == "escalate").await;
    viewer.send(json!({ "type": "decide", "id": status["asks"][0]["id"], "allow": true })).await;
    let output = finish(escalation).await;
    let decision: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(decision["hookSpecificOutput"]["decision"]["behavior"], "allow");
}

#[tokio::test]
async fn timeout_blocks() {
    let mut host = TestHost::start(Duration::from_millis(300), None).await;
    let mut viewer = host.pair().await;
    let hook = hook(&host.socket, "Bash").await;
    viewer.waiting_ask().await;
    assert_blocked(hook, "Nobody answered in time").await;
}

#[tokio::test]
async fn nobody_watching_blocks() {
    let mut host = TestHost::start(PATIENT, None).await;
    host.link().await;
    assert_blocked(hook(&host.socket, "Bash").await, "No one is watching").await;
}

/// The device may come back, but not for longer than an answer may take.
#[tokio::test]
async fn viewer_disconnect_blocks() {
    let mut host = TestHost::start(Duration::from_secs(2), None).await;
    let mut viewer = host.pair().await;
    let mut before = hook(&host.socket, "Bash").await;
    viewer.waiting_ask().await;
    drop(viewer);
    host.link().await;
    assert_waits(&mut before).await;
    let meanwhile = hook(&host.socket, "Bash").await;
    let routine = hook(&host.socket, "Read").await;
    for hook in [before, meanwhile, routine] {
        assert_blocked(hook, "Nobody answered in time").await;
    }
    assert_blocked(hook(&host.socket, "Bash").await, "No one is watching").await;
}

/// A phone that lost its network does not close the connection. It just goes quiet.
#[tokio::test]
async fn silent_viewer_counts_as_disconnected() {
    let mut host = TestHost::start(PATIENT, None).await;
    let mut viewer = host.pair().await;
    let mut waiting = hook(&host.socket, "Bash").await;
    let id = viewer.waiting_ask().await;
    let link = host.link_after_silence().await;
    assert_waits(&mut waiting).await;
    let _ = viewer.try_send(json!({ "type": "decide", "id": id, "allow": true })).await;
    assert_waits(&mut waiting).await;

    // Another device is not the one that was asked.
    let mut other = link.connect_properly().await;
    other.send(json!({ "type": "pair", "token": link.token })).await;
    assert_eq!(other.status(|_| true).await["asks"], json!([]));
    assert_blocked(waiting, "viewer disconnected").await;
}

#[tokio::test]
async fn host_crash_blocks() {
    let (mut host, mut lines, socket) = host_process("127.0.0.1:0").await;
    let link = next_link(&mut lines).await;
    let mut viewer = Viewer::pair(&link).await;
    let waiting = hook(&socket, "Bash").await;
    viewer.waiting_ask().await;

    // Nor does it matter whether the viewer is there or away.
    drop(viewer);
    next_link(&mut lines).await;
    let meanwhile = hook(&socket, "Bash").await;
    let mut terminal = BufReader::new(host.stderr.take().unwrap()).lines();
    for expected in ["1 request is held until ", "2 requests are held until "] {
        let line = loop {
            let line = timeout(Duration::from_secs(5), terminal.next_line()).await.expect("a line");
            let line = line.unwrap().unwrap();
            if line.contains("held") {
                break line;
            }
        };
        let time = line.strip_prefix(expected).unwrap_or_else(|| panic!("{line}")).split(',').next().unwrap();
        assert_eq!(time.split(':').filter(|part| part.len() == 2).count(), 3, "{line}");
    }

    host.kill().await.unwrap(); // SIGKILL
    assert_blocked(waiting, "went away without answering").await;
    assert_blocked(meanwhile, "went away without answering").await;
    assert!(socket.exists(), "a crash leaves the socket file behind");
    assert_blocked(hook(&socket, "Bash").await, "host is not running").await;
}

#[tokio::test]
async fn malformed_viewer_messages_end_the_viewer_and_block() {
    let not_messages = [
        Message::text("{"),
        Message::text(r#"{"type":"approve_everything"}"#),
        Message::text(r#"{"type":"decide","id":1}"#),
        Message::text(r#"{"type":"decide","id":1,"allow":"yes"}"#),
        Message::text(r#"{"type":"decide","id":1,"allow":true,"extra":1}"#),
        Message::binary(vec![0u8; 8]),
    ];
    for message in not_messages {
        let mut host = TestHost::start(PATIENT, None).await;
        let mut viewer = host.pair().await;
        let hook = hook(&host.socket, "Bash").await;
        assert_eq!(viewer.waiting_ask().await, 1);
        viewer.send_raw(message).await;
        assert_blocked(hook, "viewer disconnected").await;
    }
}

/// The host does not read it, so to the host the connection just broke.
#[tokio::test]
async fn a_message_that_is_too_large_allows_nothing() {
    let mut host = TestHost::start(PATIENT, None).await;
    let mut viewer = host.pair().await;
    let mut waiting = hook(&host.socket, "Bash").await;
    let allow = json!({ "type": "decide", "id": viewer.waiting_ask().await, "allow": true }).to_string();
    viewer.send_raw(Message::text(allow + &" ".repeat(65 * 1024))).await;
    let link = host.link().await;
    assert_waits(&mut waiting).await;
    Viewer::pair(&link).await;
    assert_blocked(waiting, "viewer disconnected").await;
}

#[tokio::test]
async fn malformed_agent_messages_block() {
    const NO_VENDOR: &str = r#"{"type":"ask","hook":{"hook_event_name":"PreToolUse","tool_name":"Read","tool_input":{},"cwd":"/"}}"#;
    let mut host = TestHost::start(PATIENT, None).await;
    let _viewer = host.pair().await;
    for line in ["", "null", "{", r#"{"type":"ask","vendor":"claude"}"#, NO_VENDOR] {
        assert_eq!(agent_line(&host.socket, line).await.0["type"], "deny", "{line}");
    }
    for stdin in ["", "not json", r#"{"tool_name":"Read"}"#] {
        assert_blocked(hook_with_stdin("claude", &host.socket, stdin).await, "unreadable hook input").await;
    }
}

#[tokio::test]
async fn malformed_host_replies_block() {
    for reply in [
        "",
        "\n",
        "allow\n",
        "{\"type\":\"allow\"",
        "{\"type\":\"supervising\"}\n",
        "{\"verdict\":\"allow\"}\n",
    ] {
        let socket = fresh_socket();
        let listener = wingseat::agent::listen(&socket).await.unwrap();
        let hook = hook(&socket, "Bash").await;
        let (mut stream, _) = listener.accept().await.unwrap();
        BufReader::new(&mut stream).read_line(&mut String::new()).await.unwrap();
        stream.write_all(reply.as_bytes()).await.unwrap();
        drop(stream);
        assert_blocked(hook, "Wingseat").await;
    }
}

/// Losing the picture is not losing the viewer, but the viewer has to know.
#[tokio::test]
async fn a_failed_picture_is_reported_and_approvals_go_on() {
    let mut host = TestHost::start(PATIENT, None).await;
    let mut viewer = host.pair().await;
    viewer.send(json!({ "type": "offer", "sdp": "v=0", "picture": 1, "display": null })).await;
    let failure = viewer.next().await.unwrap();
    assert_eq!(failure["type"], "video_failed");
    assert!(failure["reason"].as_str().unwrap().contains("H.264"));

    let hook = hook(&host.socket, "Bash").await;
    let id = viewer.waiting_ask().await;
    viewer.send(json!({ "type": "decide", "id": id, "allow": true })).await;
    assert_allowed(hook).await;
}

#[tokio::test]
async fn a_known_device_comes_back_to_what_waits_and_only_a_new_allow_counts() {
    let mut host = TestHost::start(PATIENT, None).await;
    let link = host.link().await;
    let mut viewer = link.connect_properly().await;
    let welcome = viewer.hello(json!({ "type": "pair", "token": link.token })).await.unwrap();
    assert_eq!(welcome["type"], "welcome");
    let back = json!({ "type": "return", "secret": welcome["secret"] });
    let mut waiting = hook(&host.socket, "Bash").await;
    let id = viewer.waiting_ask().await;
    let old_allow = json!({ "type": "decide", "id": id, "allow": true });

    // The phone lost its network. Its old connection still looks alive to the host.
    let mut again = link.connect_properly().await;
    assert_eq!(again.hello(back.clone()).await.unwrap()["device"], welcome["device"]);
    let _ = viewer.try_send(old_allow.clone()).await;
    let status = again.status(|_| true).await;
    let ask = &status["asks"][0];
    assert_eq!((&status["turn"], &ask["was_held"]), (&json!("agent"), &json!(true)));
    assert!(ask["expires_in_ms"].as_u64().unwrap() < PATIENT.as_millis() as u64, "its clock went on");
    again.send(old_allow.clone()).await;
    again.settle().await;
    assert_waits(&mut waiting).await;
    let next_id = ask["id"].as_u64().unwrap();
    assert_ne!(next_id, id);

    // A wrong secret is good for nothing, and the viewer who is here does not notice.
    for secret in ["", "A", &"A".repeat(43), &link.token] {
        let mut intruder = link.connect_properly().await;
        let refusal = intruder.hello(json!({ "type": "return", "secret": secret })).await.unwrap();
        assert_eq!(refusal, json!({ "type": "refused", "busy": false }));
        assert_eq!(intruder.next().await, None);
    }
    again.send(json!({ "type": "decide", "id": next_id, "allow": true })).await;
    assert_allowed(waiting).await;
    let mut next = hook(&host.socket, "Bash").await;
    again.waiting_ask().await;
    for id in [id, next_id] {
        again.send(json!({ "type": "decide", "id": id, "allow": true })).await;
    }
    again.settle().await;
    assert_waits(&mut next).await;

    // Forgetting this very device ends the connection and the way back.
    again.send(json!({ "type": "forget", "device": welcome["device"] })).await;
    while let Some(message) = again.next().await {
        assert_ne!(message["type"], "session");
    }
    assert_blocked(next, "viewer disconnected").await;
    let mut refused = link.connect_properly().await;
    assert_eq!(refused.hello(back).await.unwrap()["type"], "refused");
    assert_blocked(hook(&host.socket, "Bash").await, "No one is watching").await;
}

#[tokio::test]
async fn a_secret_works_once() {
    let mut host = TestHost::start(PATIENT, None).await;
    let link = host.link().await;
    let mut viewer = link.connect_properly().await;
    let first = viewer.hello(json!({ "type": "pair", "token": link.token })).await.unwrap()["secret"].clone();
    drop(viewer);
    let stale = host.link().await;
    let (mut viewer, welcome) = Viewer::back(&link, &first).await;
    assert_eq!(welcome["type"], "welcome");
    assert_ne!(welcome["secret"], first);
    viewer.settle().await; // Its ping shows that it has the next one.

    // Nor is the link from the gap good for anything now.
    let mut intruder = link.connect_properly().await;
    assert_eq!(intruder.hello(json!({ "type": "pair", "token": stale.token })).await, None);
    let (_, replayed) = Viewer::back(&link, &first).await;
    assert_eq!(replayed, json!({ "type": "refused", "busy": false }));
    viewer.settle().await;
    let waiting = hook(&host.socket, "Bash").await;
    let id = viewer.waiting_ask().await;
    viewer.send(json!({ "type": "decide", "id": id, "allow": true })).await;
    assert_allowed(waiting).await;
}

/// Neither a foreign page nor one served by another port of this Mac gets as far as showing a secret.
#[tokio::test]
async fn a_secret_from_a_foreign_origin_does_not_count() {
    let mut host = TestHost::start(PATIENT, None).await;
    let link = host.link().await;
    let mut viewer = link.connect_properly().await;
    let secret =
        viewer.hello(json!({ "type": "pair", "token": link.token })).await.unwrap()["secret"].clone();
    drop(viewer);
    host.link().await;
    for origin in [None, Some("http://evil.example"), Some("http://127.0.0.1:1"), Some("null")] {
        assert!(link.connect(&link.address, origin).await.is_err(), "{origin:?}");
    }
    assert_eq!(Viewer::back(&link, &secret).await.1["type"], "welcome", "the owner is not locked out");
}

#[tokio::test]
async fn the_mac_takes_back_every_device() {
    let (host, mut lines, socket) = host_process("127.0.0.1:0").await;
    let quit = || assert_eq!(unsafe { libc::kill(host.id().unwrap() as i32, libc::SIGQUIT) }, 0);
    let link = next_link(&mut lines).await;
    let mut away = link.connect_properly().await;
    let away_secret =
        away.hello(json!({ "type": "pair", "token": link.token })).await.unwrap()["secret"].clone();
    drop(away);
    let link = next_link(&mut lines).await;
    let mut viewer = link.connect_properly().await;
    let secret =
        viewer.hello(json!({ "type": "pair", "token": link.token })).await.unwrap()["secret"].clone();
    let waiting = hook(&socket, "Bash").await;
    viewer.waiting_ask().await;

    quit();
    assert_blocked(waiting, "viewer disconnected").await;
    assert_eq!(viewer.until("refused").await["busy"], false);
    assert_eq!(viewer.next().await, None);
    for secret in [&secret, &away_secret] {
        assert_eq!(Viewer::back(&link, secret).await.1, json!({ "type": "refused", "busy": false }));
    }
    assert_blocked(hook(&socket, "Bash").await, "No one is watching").await;
    // The host goes on, and only its new link lets someone in.
    Viewer::pair(&next_link(&mut lines).await).await;
}

/// The real key in a real terminal, while nobody watches.
#[tokio::test]
async fn ctrl_backslash_also_replaces_an_unused_link() {
    let mut terminal = Command::new("/usr/bin/script")
        .args(["-q", "/dev/null", WINGSEAT, "host", "--socket"])
        .arg(fresh_socket())
        .args(["--listen", "127.0.0.1:0", "--test-pattern"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut keyboard = terminal.stdin.take().unwrap();
    let mut screen = BufReader::new(terminal.stdout.take().unwrap()).lines();
    let old = next_link(&mut screen).await;
    keyboard.write_all(b"\x1c").await.unwrap();
    let new = loop {
        let line = timeout(Duration::from_secs(5), screen.next_line()).await.expect("a new link");
        let line = line.unwrap().expect("the host goes on");
        if line.contains("http://") {
            break Link::parse(&line);
        }
    };
    assert_eq!(new.address, old.address, "it is the same host");
    let mut intruder = old.connect_properly().await;
    assert_eq!(intruder.hello(json!({ "type": "pair", "token": old.token })).await, None);
    Viewer::pair(&new).await;
}

/// A duplicated tab asks to come back and dies before the welcome. The first tab has already left the
/// seat for it.
#[tokio::test]
async fn a_replacement_that_dies_does_not_lock_the_device_out() {
    let mut host = TestHost::start(PATIENT, None).await;
    let link = host.link().await;
    let mut first = link.connect_properly().await;
    let secret = first.hello(json!({ "type": "pair", "token": link.token })).await.unwrap()["secret"].clone();
    first.settle().await;
    let mut waiting = hook(&host.socket, "Bash").await;
    first.waiting_ask().await;

    let mut copy = link.connect_properly().await;
    copy.send(json!({ "type": "return", "secret": secret })).await;
    drop(copy);
    first.until("replaced").await;
    assert_waits(&mut waiting).await;

    let (mut first, welcome) = Viewer::back(&link, &secret).await;
    assert_eq!(welcome["type"], "welcome");
    let id = first.waiting_ask().await;
    first.send(json!({ "type": "decide", "id": id, "allow": true })).await;
    assert_allowed(waiting).await;
}

#[tokio::test]
async fn a_restarted_host_knows_no_device() {
    let (mut host, mut lines, _) = host_process("127.0.0.1:0").await;
    let link = next_link(&mut lines).await;
    let mut viewer = link.connect_properly().await;
    let secret =
        viewer.hello(json!({ "type": "pair", "token": link.token })).await.unwrap()["secret"].clone();
    host.kill().await.unwrap();
    // The same address, so for the browser it is the same site with the same storage.
    let (_host, mut lines, _) = host_process(&link.address).await;
    assert_eq!(next_link(&mut lines).await.address, link.address);
    assert_eq!(Viewer::back(&link, &secret).await.1, json!({ "type": "refused", "busy": false }));
}

#[tokio::test]
async fn every_question_and_its_outcome_are_logged_with_the_device_that_decided() {
    let mut host = TestHost::start(PATIENT, None).await;
    assert_blocked(hook(&host.socket, "Bash").await, "No one is watching").await;
    let mut viewer = host.pair().await;
    let first = hook(&host.socket, "Bash").await;
    let id = viewer.waiting_ask().await;
    viewer.send(json!({ "type": "decide", "id": id, "allow": true })).await;
    assert_allowed(first).await;
    let mut second = hook(&host.socket, "Bash").await;
    viewer.waiting_ask().await;
    second.kill().await.unwrap();
    viewer.status(|status| status["asks"] == json!([])).await;

    let file = host.socket.with_file_name("actions.jsonl");
    let lines: Vec<Value> = std::fs::read_to_string(&file)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let outcomes: Vec<_> = lines.iter().map(|line| line["outcome"].as_str().unwrap()).collect();
    assert_eq!(outcomes, ["denied", "asked", "allowed", "asked", "withdrawn"]);
    assert_eq!(lines[2]["device"]["id"], 1);
    assert!(lines[0]["device"].is_null(), "nobody decided that");
    let summary = lines[2]["summary"].as_str().unwrap();
    assert!(summary.starts_with("rm, sha256 ") && !summary.contains("important"), "{summary}");

    viewer.send(json!({ "type": "session" })).await;
    let mut shown = viewer.until("session").await["actions"].as_array().unwrap().clone();
    shown.reverse();
    assert_eq!(shown, lines);
}

#[tokio::test]
async fn one_device_cannot_push_another_out_but_can_have_it_forgotten() {
    let mut host = TestHost::start(PATIENT, None).await;
    let link = host.link().await;
    let mut first = link.connect_properly().await;
    let phone = first.hello(json!({ "type": "pair", "token": link.token })).await.unwrap();
    drop(first);
    let mut second = Viewer::pair(&host.link().await).await;

    let back = json!({ "type": "return", "secret": phone["secret"] });
    let mut first = link.connect_properly().await;
    assert_eq!(first.hello(back.clone()).await.unwrap(), json!({ "type": "refused", "busy": true }));

    second.send(json!({ "type": "session" })).await;
    let listed = second.until("session").await;
    assert_eq!(listed["devices"].as_array().unwrap().len(), 2);
    assert!(!listed.to_string().contains(phone["secret"].as_str().unwrap()));
    second.send(json!({ "type": "forget", "device": phone["device"] })).await;
    assert_eq!(second.until("session").await["devices"].as_array().unwrap().len(), 1);
    let mut first = link.connect_properly().await;
    assert_eq!(first.hello(back).await.unwrap(), json!({ "type": "refused", "busy": false }));
}

/// Everything the agent can reach, asked for everything it could try.
#[tokio::test]
async fn the_agent_cannot_obtain_the_credential_or_approve() {
    let mut host = TestHost::start(PATIENT, None).await;
    let link = host.link().await;
    for path in
        ["/", "/viewer.js", "/pure.js", "/video.js", "/input.js", "/style.css", "/ws", "/token", "/../x"]
    {
        let response = link.get(path, &link.address).await;
        assert!(!response.contains(&link.token), "{path} leaks the token");
        assert!(!response.to_lowercase().contains("set-cookie"), "{path} sets a cookie");
    }

    let mut viewer = Viewer::pair(&link).await;
    let hook = hook(&host.socket, "Bash").await;
    let id = viewer.waiting_ask().await;
    let pair = json!({ "type": "pair", "token": link.token });
    let decide = json!({ "type": "decide", "id": id, "allow": true });

    // The agent socket does not know the viewer's words.
    for message in [&pair, &decide, &json!({ "type": "status" }), &json!({ "type": "hand_back" })] {
        let (reply, _) = agent_line(&host.socket, &message.to_string()).await;
        assert_eq!(reply["type"], "deny");
        assert!(!reply.to_string().contains(&link.token));
    }
    // On the viewer's socket, a used token, a wrong one, or none at all gets nowhere.
    for first in [&pair, &json!({ "type": "pair", "token": "" }), &decide] {
        let mut intruder = link.connect_properly().await;
        intruder.send(first.clone()).await;
        assert_eq!(intruder.next().await, None);
    }

    // After all that the action is still waiting for the real viewer.
    viewer.send(json!({ "type": "decide", "id": id, "allow": false })).await;
    assert_blocked(hook, "denied").await;
}

#[tokio::test]
async fn foreign_origins_and_hosts_are_refused() {
    let mut host = TestHost::start(PATIENT, None).await;
    let link = host.link().await;
    let own = format!("http://{}", link.address);
    let port = link.address.split_once(':').unwrap().1;
    let rebound = format!("evil.example:{port}");
    let attempts = [
        (link.address.as_str(), Some("http://evil.example")),
        (link.address.as_str(), Some("http://127.0.0.1:3000")),
        (link.address.as_str(), None),
        (rebound.as_str(), Some(own.as_str())),
        (rebound.as_str(), Some(&*format!("http://{rebound}"))),
    ];
    for (host, origin) in attempts {
        match link.connect(host, origin).await {
            Err(Error::Http(response)) => assert_eq!(response.status(), 403, "{host} {origin:?}"),
            other => panic!("{host} {origin:?} was not refused: {:?}", other.is_ok()),
        }
    }
    assert!(link.get("/", &rebound).await.starts_with("HTTP/1.1 403"));
    assert!(link.get("/", &link.address).await.starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn input_needs_the_grant_at_the_mac_and_the_turn_in_the_browser() {
    let click = json!({ "type": "input", "picture": 1, "event": {
        "kind": "button", "at": [0.5, 0.5], "button": "left", "down": true, "clicks": 1 } });

    let recorder = Recorder::default();
    let mut host = TestHost::start(PATIENT, Some(recorder.clone())).await;
    let mut viewer = host.pair().await;
    viewer.show(1, None).await;
    recorder.take();
    viewer.send(click.clone()).await;
    viewer.settle().await;
    assert!(recorder.take().is_empty(), "the agent has the turn");

    viewer.send(json!({ "type": "take_over" })).await;
    viewer.send(click.clone()).await;
    viewer.settle().await;
    assert_eq!(recorder.take().len(), 1);

    viewer.send(json!({ "type": "hand_back" })).await;
    viewer.send(click.clone()).await;
    viewer.settle().await;
    assert_eq!(recorder.take(), ["release"]);

    viewer.send(json!({ "type": "take_over" })).await;
    viewer.settle().await;
    drop(viewer);
    host.link().await;
    assert_eq!(recorder.take(), ["release"], "a lost viewer leaves nothing held down");

    let mut view_only = TestHost::start(PATIENT, None).await;
    let mut viewer = view_only.pair().await;
    viewer.send(json!({ "type": "take_over" })).await;
    let status = viewer.status(|status| status["turn"] == "human").await;
    assert_eq!(status["can_control"], false);
}

#[tokio::test]
async fn the_humans_turn_pauses_the_agent() {
    let mut host = TestHost::start(PATIENT, None).await;
    let mut viewer = host.pair().await;
    viewer.send(json!({ "type": "take_over" })).await;
    let mut read = hook(&host.socket, "Read").await;
    let held = viewer.waiting_ask().await;
    viewer.send(json!({ "type": "decide", "id": held, "allow": true })).await;
    viewer.settle().await;
    assert!(read.try_wait().unwrap().is_none(), "even a routine call waits");

    viewer.send(json!({ "type": "hand_back" })).await;
    let output = read.wait_with_output().await.unwrap();
    assert_eq!((output.status.code(), output.stdout.len()), (Some(0), 0), "passes without an opinion");
}

#[tokio::test]
async fn using_the_mac_itself_pauses_the_agent_until_the_viewer_hands_back() {
    static USES: AtomicU32 = AtomicU32::new(7);
    let touch = || USES.fetch_add(1, Ordering::Relaxed);
    let recorder = Recorder::default();
    let uses = Some((|| USES.load(Ordering::Relaxed)) as fn() -> u32);
    let mut host = TestHost::start_on(PATIENT, Some(recorder.clone()), uses).await;
    let link = host.link().await;
    touch();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut viewer = Viewer::pair(&link).await;
    viewer.send(json!({ "type": "hand_back" })).await; // Changes nothing, but brings a status.
    let status = viewer.status(|_| true).await;
    assert_eq!((&status["turn"], &status["is_local"]), (&json!("agent"), &json!(false)), "it was before");

    viewer.show(1, None).await;
    recorder.take();
    let mut risky = hook(&host.socket, "Bash").await;
    let id = viewer.waiting_ask().await;
    touch();
    let status = viewer.status(|status| status["turn"] == "human").await;
    assert_eq!((&status["is_local"], &status["has_control"]), (&json!(true), &json!(false)));
    let mut read = hook(&host.socket, "Read").await;
    viewer.send(json!({ "type": "decide", "id": id, "allow": true })).await;
    let click = json!({ "type": "input", "picture": 1, "event": {
        "kind": "button", "at": [0.5, 0.5], "button": "left", "down": true, "clicks": 1 } });
    viewer.send(click).await;
    viewer.settle().await;
    assert_waits(&mut risky).await;
    assert_waits(&mut read).await;
    assert!(recorder.take().is_empty(), "the pause does not give the viewer the mouse");

    viewer.send(json!({ "type": "hand_back" })).await;
    assert_eq!(finish(read).await.status.code(), Some(0));
    assert_waits(&mut risky).await;
    viewer.send(json!({ "type": "decide", "id": id, "allow": true })).await;
    assert_allowed(risky).await;

    // Someone who took over from the phone keeps the mouse.
    viewer.settle().await;
    viewer.send(json!({ "type": "take_over" })).await;
    viewer.status(|status| status["has_control"] == true).await;
    touch();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let next = hook(&host.socket, "Read").await; // Brings a status.
    let status = viewer.status(|status| status["asks"].as_array().unwrap().len() == 1).await;
    assert_eq!((&status["is_local"], &status["has_control"]), (&json!(false), &json!(true)));
    drop(next);
}

#[tokio::test]
async fn stop_blocks_everything_and_ends_the_host() {
    let mut host = TestHost::start(PATIENT, None).await;
    let mut viewer = host.pair().await;
    let (reply, mut launcher) = agent_line(&host.socket, r#"{"type":"supervise"}"#).await;
    assert_eq!(reply["type"], "supervising");
    let waiting = hook(&host.socket, "Bash").await;
    viewer.waiting_ask().await;

    viewer.send(json!({ "type": "stop" })).await;
    assert_eq!(read_line(&mut launcher).await["type"], "stop");
    assert_blocked(waiting, "stopped this session").await;
    (&mut host.task).await.unwrap().unwrap();
    assert!(host.no_more_links(), "a stopped host does not invite another viewer");
    assert_blocked(hook(&host.socket, "Read").await, "host is not running").await;
}

#[tokio::test]
async fn a_file_at_the_socket_path_is_not_ours_to_replace() {
    let path = fresh_socket();
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "someone's file").unwrap();
    assert!(wingseat::agent::listen(&path).await.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"someone's file");

    // A socket nobody listens on any more is what a crashed host leaves behind.
    std::fs::remove_file(&path).unwrap();
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    // Another test may be starting a process right now, which holds every open socket for a moment.
    let mut replaced = wingseat::agent::listen(&path).await;
    for _ in 0..50 {
        if replaced.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        replaced = wingseat::agent::listen(&path).await;
    }
    replaced.unwrap();
}

/// Only pings say that somebody is there. Other messages may come from a script that lost its page.
#[tokio::test]
async fn only_pings_keep_a_viewer() {
    let mut host = TestHost::start(PATIENT, None).await;
    let mut viewer = host.pair().await;
    let waiting = hook(&host.socket, "Bash").await;
    viewer.waiting_ask().await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    viewer.send(json!({ "type": "hand_back" })).await;
    let link = host.link().await; // Within 5 more seconds, because ten count from the last ping.
    Viewer::pair(&link).await;
    assert_blocked(waiting, "viewer disconnected").await;
}

/// The host is stuck writing to a viewer that stopped reading. Its asks must still be denied.
#[tokio::test]
async fn a_viewer_that_stops_reading_is_lost_too() {
    let mut host = TestHost::start(PATIENT, None).await;
    let mut viewer = host.pair().await;
    let input = |bytes| {
        json!({ "hook_event_name": "PreToolUse", "cwd": "/", "tool_name": "Write",
            "tool_input": { "content": "x".repeat(bytes) } })
        .to_string()
    };
    let large = hook_with_stdin("claude", &host.socket, &input(900_000)).await;
    viewer.waiting_ask().await;
    // Every change sends everything again, which soon fills the buffers in between.
    for turn in ["take_over", "hand_back"].repeat(20) {
        viewer.send(json!({ "type": turn })).await;
    }
    Viewer::pair(&host.link_after_silence().await).await;
    assert_blocked(large, "viewer disconnected").await;
}

#[tokio::test]
async fn too_many_agent_connections_are_hung_up_on() {
    let mut host = TestHost::start(PATIENT, None).await;
    host.link().await;
    let mut held = Vec::new();
    for _ in 0..wingseat::agent::MAX_CONNECTIONS {
        let (reply, connection) = agent_line(&host.socket, r#"{"type":"supervise"}"#).await;
        assert_eq!(reply["type"], "supervising");
        held.push(connection);
    }
    assert_blocked(hook(&host.socket, "Read").await, "could not get an approval").await;
}

#[tokio::test]
async fn stop_says_whether_the_agent_is_really_gone() {
    for (last_word, clean) in [
        (Some(r#"{"type":"ended","left":0}"#), true),
        (Some(r#"{"type":"ended","left":2}"#), false),
        (None, false),
    ] {
        let mut host = TestHost::start(PATIENT, None).await;
        let mut viewer = host.pair().await;
        let (_, mut launcher) = agent_line(&host.socket, r#"{"type":"supervise"}"#).await;
        viewer.send(json!({ "type": "stop" })).await;
        assert_eq!(read_line(&mut launcher).await["type"], "stop");
        if let Some(last_word) = last_word {
            launcher.write_all(format!("{last_word}\n").as_bytes()).await.unwrap();
        }
        drop(launcher);
        assert_eq!(viewer.until("stopped").await["clean"], clean, "{last_word:?}");
    }
}

/// Ctrl-Z suspends the launcher together with the agent.
#[tokio::test]
async fn a_launcher_that_does_not_answer_makes_stop_unconfirmed() {
    let mut host = TestHost::start(PATIENT, None).await;
    let mut viewer = host.pair().await;
    let (_, _suspended) = agent_line(&host.socket, r#"{"type":"supervise"}"#).await;
    viewer.send(json!({ "type": "stop" })).await;
    assert_eq!(viewer.until("stopped").await["clean"], false);
}
