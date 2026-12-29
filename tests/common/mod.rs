//! A host, a scripted viewer and the real `wingseat hook` binary.

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::{TcpStream, UnixStream};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use wingseat::host::{Config, Host};
use wingseat::input::{InputEvent, InputSink};
use wingseat::media::{Display, Source};

pub const WINGSEAT: &str = env!("CARGO_BIN_EXE_wingseat");
pub const PATIENT: Duration = Duration::from_secs(60);
const SOON: Duration = Duration::from_secs(5);

/// What reached the mouse and keyboard, had they been real.
#[derive(Clone, Default)]
pub struct Recorder(pub Arc<Mutex<Vec<String>>>);

impl InputSink for Recorder {
    fn send(&mut self, event: InputEvent, on: Option<Display>, _: &dyn Fn() -> bool) {
        self.0.lock().unwrap().push(format!("{event:?} on {:?}", on.map(|display| display.id)));
    }
    fn release_all(&mut self) {
        self.0.lock().unwrap().push("release".into());
    }
}

impl Recorder {
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

pub struct TestHost {
    pub socket: PathBuf,
    pub task: JoinHandle<anyhow::Result<()>>,
    links: mpsc::UnboundedReceiver<String>,
}

impl TestHost {
    pub async fn start(patience: Duration, control: Option<Recorder>) -> Self {
        Self::start_on(patience, control, None).await
    }

    /// On a Mac that somebody may use, as this number says.
    pub async fn start_on(
        patience: Duration,
        control: Option<Recorder>,
        local_uses: Option<fn() -> u32>,
    ) -> Self {
        Self::start_with(patience, control, local_uses, Source::TestPattern).await
    }

    pub async fn start_with(
        patience: Duration,
        control: Option<Recorder>,
        local_uses: Option<fn() -> u32>,
        source: Source,
    ) -> Self {
        let socket = fresh_socket();
        let (tx, links) = mpsc::unbounded_channel();
        let config = Config {
            listen: "127.0.0.1:0".parse().unwrap(),
            socket: socket.clone(),
            patience,
            source,
            control: control.map(|recorder| Box::new(recorder) as Box<dyn InputSink>),
            local_uses,
        };
        let task = tokio::spawn(Host::run(config, move |link| drop(tx.send(link.to_owned()))));
        Self { socket, task, links }
    }

    pub async fn link(&mut self) -> Link {
        let link = timeout(SOON, self.links.recv()).await.expect("a pairing link").unwrap();
        Link::parse(&link)
    }

    /// The one that comes when a viewer has said nothing for ten seconds.
    pub async fn link_after_silence(&mut self) -> Link {
        tokio::time::sleep(Duration::from_secs(7)).await;
        self.link().await
    }

    pub fn no_more_links(&mut self) -> bool {
        self.links.try_recv().is_err()
    }

    pub async fn pair(&mut self) -> Viewer {
        let link = self.link().await;
        Viewer::pair(&link).await
    }
}

#[derive(Debug, Clone)]
pub struct Link {
    pub address: String,
    pub token: String,
}

impl Link {
    pub fn parse(text: &str) -> Self {
        let (_, link) = text.split_once("http://").expect("a link");
        let (address, token) = link.trim().split_once("/#").expect("a token in the fragment");
        Self { address: address.into(), token: token.into() }
    }

    pub async fn connect(&self, host: &str, origin: Option<&str>) -> Result<Viewer, tungstenite::Error> {
        let mut request = format!("ws://{}/ws", self.address).into_client_request().unwrap();
        request.headers_mut().insert("host", host.parse().unwrap());
        if let Some(origin) = origin {
            request.headers_mut().insert("origin", origin.parse().unwrap());
        }
        tokio_tungstenite::connect_async(request).await.map(|(socket, _)| Viewer { socket })
    }

    pub async fn connect_properly(&self) -> Viewer {
        let mut viewer =
            self.connect(&self.address, Some(&format!("http://{}", self.address))).await.unwrap();
        assert_eq!(viewer.next().await, Some(json!({ "type": "hello", "way_back": "page" })));
        viewer
    }

    /// The raw response to a GET, headers included.
    pub async fn get(&self, path: &str, host: &str) -> String {
        let mut stream = TcpStream::connect(&self.address).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }
}

pub struct Viewer {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl Viewer {
    pub async fn pair(link: &Link) -> Self {
        let mut viewer = link.connect_properly().await;
        viewer.send(json!({ "type": "pair", "token": link.token })).await;
        viewer.status(|_| true).await;
        viewer
    }

    /// Comes back with a secret and returns the welcome, which has the next one.
    pub async fn back(link: &Link, secret: &Value) -> (Self, Value) {
        let mut viewer = link.connect_properly().await;
        let answer = viewer.hello(json!({ "type": "return", "secret": secret })).await.unwrap();
        (viewer, answer)
    }

    /// Sends the first message and returns the answer.
    pub async fn hello(&mut self, message: Value) -> Option<Value> {
        self.send(message).await;
        self.next().await
    }

    pub async fn until(&mut self, kind: &str) -> Value {
        loop {
            let message = self.next().await.expect("still connected");
            if message["type"] == kind {
                return message;
            }
        }
    }

    pub async fn send(&mut self, message: Value) {
        self.send_raw(Message::text(message.to_string())).await;
    }

    /// The host may have hung up already.
    pub async fn try_send(&mut self, message: Value) -> Result<(), tungstenite::Error> {
        self.socket.send(Message::text(message.to_string())).await
    }

    pub async fn send_raw(&mut self, message: Message) {
        self.socket.send(message).await.unwrap();
    }

    /// The next message, or `None` once the host has closed the connection.
    pub async fn next(&mut self) -> Option<Value> {
        match timeout(Duration::from_secs(15), self.socket.next()).await.expect("a message or a close") {
            Some(Ok(Message::Text(text))) => Some(serde_json::from_str(&text).unwrap()),
            _ => None,
        }
    }

    /// Waits for a status that satisfies `wanted`.
    pub async fn status(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self.next().await.expect("still connected");
            if message["type"] == "status" && wanted(&message) {
                return message;
            }
        }
    }

    /// Asks for a picture and returns the answer. No video follows, because nobody connects to it.
    pub async fn show(&mut self, picture: u32, display: Option<u32>) -> Value {
        let mut rtc = str0m::Rtc::new(std::time::Instant::now());
        let mut sdp = rtc.sdp_api();
        sdp.add_media(str0m::media::MediaKind::Video, str0m::media::Direction::RecvOnly, None, None, None);
        let (offer, _) = sdp.apply().unwrap();
        let sdp = offer.to_sdp_string();
        self.send(json!({ "type": "offer", "sdp": sdp, "picture": picture, "display": display })).await;
        self.until("answer").await
    }

    /// Waits until exactly one action is waiting and returns its id.
    pub async fn waiting_ask(&mut self) -> u64 {
        let status = self.status(|status| status["asks"].as_array().unwrap().len() == 1).await;
        status["asks"][0]["id"].as_u64().unwrap()
    }

    /// Everything sent before this has been handled once it returns.
    pub async fn settle(&mut self) {
        self.send(json!({ "type": "ping", "sent": 1.0 })).await;
        while self.next().await.expect("still connected")["type"] != "pong" {}
    }
}

/// `wingseat host` as a process of its own, and the lines it prints.
pub async fn host_process(listen: &str) -> (Child, Lines<BufReader<ChildStdout>>, PathBuf) {
    let socket = fresh_socket();
    let mut host = Command::new(WINGSEAT)
        .args(["host", "--socket"])
        .arg(&socket)
        .args(["--listen", listen, "--test-pattern"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let lines = BufReader::new(host.stdout.take().unwrap()).lines();
    (host, lines, socket)
}

pub async fn next_link(lines: &mut Lines<BufReader<ChildStdout>>) -> Link {
    Link::parse(&timeout(SOON, lines.next_line()).await.expect("a pairing link").unwrap().unwrap())
}

/// Every test starts here.
pub fn fresh_socket() -> PathBuf {
    // macOS checks a new binary when it first runs, one binary after another. After a build that can
    // take longer than the tests wait, so let it happen before anything is timed.
    static CHECKED: Once = Once::new();
    CHECKED.call_once(|| {
        assert!(std::process::Command::new(WINGSEAT).arg("--help").output().unwrap().status.success())
    });
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = format!("wingseat-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    std::env::temp_dir().join(name).join("agent.sock")
}

/// Starts the real hook the way Claude Code does, about to run `tool`.
pub async fn hook(socket: &Path, tool: &str) -> Child {
    hook_of("claude", "PreToolUse", socket, tool).await
}

pub async fn hook_of(vendor: &str, event: &str, socket: &Path, tool: &str) -> Child {
    let input = json!({
        "session_id": "s", "hook_event_name": event, "cwd": "/tmp", "permission_mode": "bypassPermissions",
        "tool_name": tool, "tool_input": { "command": "rm important.txt" },
    });
    hook_with_stdin(vendor, socket, &input.to_string()).await
}

pub async fn hook_with_stdin(vendor: &str, socket: &Path, stdin: &str) -> Child {
    let mut child = Command::new(WINGSEAT)
        .args(["hook", "--socket"])
        .arg(socket)
        .arg(vendor)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).await.unwrap();
    child
}

/// Nothing has answered this hook yet.
pub async fn assert_waits(hook: &mut Child) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(hook.try_wait().unwrap().is_none(), "it waits");
}

/// Exit code 2 with a reason is the one way to be sure neither agent runs the tool.
pub async fn assert_blocked(hook: Child, reason: &str) {
    let output = finish(hook).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains(reason), "expected {reason:?} in {stderr:?}");
    assert!(output.stdout.is_empty());
}

pub async fn assert_allowed(hook: Child) -> Value {
    let output = finish(hook).await;
    assert_eq!(output.status.code(), Some(0));
    let decision: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(decision["hookSpecificOutput"]["permissionDecision"], "allow");
    assert_eq!(decision["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    decision["hookSpecificOutput"].clone()
}

pub async fn finish(hook: Child) -> Output {
    timeout(Duration::from_secs(15), hook.wait_with_output()).await.expect("the hook finishes").unwrap()
}

/// Sends one raw line on the agent socket and returns the first line that comes back.
pub async fn agent_line(socket: &Path, line: &str) -> (Value, BufReader<UnixStream>) {
    let mut stream = BufReader::new(UnixStream::connect(socket).await.unwrap());
    stream.write_all(format!("{line}\n").as_bytes()).await.unwrap();
    let reply = read_line(&mut stream).await;
    (reply, stream)
}

pub async fn read_line(stream: &mut BufReader<UnixStream>) -> Value {
    let mut reply = String::new();
    timeout(SOON, stream.read_line(&mut reply)).await.expect("a reply").unwrap();
    serde_json::from_str(&reply).unwrap()
}
