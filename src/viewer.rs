//! The human's side: serves the page and speaks to the one paired browser over a WebSocket.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio::time::{Instant as Deadline, sleep_until, timeout};

use crate::gate::{AskId, Status};
use crate::host::Host;
use crate::input::InputEvent;
use crate::media::{HostTime, Session};

const PAIRING_TIMEOUT: Duration = Duration::from_secs(5);
/// The page pings every second. A phone that fell asleep or lost Wi-Fi must not look present.
const SILENCE_LIMIT: Duration = Duration::from_secs(10);
const MAX_MESSAGE: usize = 64 * 1024;
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
                   base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum FromViewer {
    Pair { token: String },
    Offer { sdp: String },
    Ping { sent: f64 },
    Decide { id: AskId, allow: bool },
    TakeOver,
    Input { event: InputEvent },
    HandBack,
    Stop,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ToViewer {
    Status {
        #[serde(flatten)]
        status: Status,
        can_control: bool,
    },
    Answer {
        sdp: String,
    },
    /// `host_us` is on the clock the video's RTP timestamps use.
    Pong {
        sent: f64,
        host_us: u64,
    },
    VideoFailed {
        reason: String,
    },
    Stopped,
}

type OnLink = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone)]
struct App {
    host: Arc<Host>,
    on_link: OnLink,
}

impl App {
    fn show_link(&self) {
        // The token sits in the fragment, which browsers never send to a server.
        let link = format!("http://{}/#{}", self.host.authority, self.host.pairing.renew());
        (self.on_link)(&link);
    }
}

pub async fn serve(listener: TcpListener, host: Arc<Host>, on_link: OnLink) -> Result<()> {
    let app = App { host, on_link };
    app.show_link();
    let router = Router::new()
        .route("/", get(|| asset("text/html; charset=utf-8", include_str!("../web/index.html"))))
        .route("/style.css", get(|| asset("text/css", include_str!("../web/style.css"))))
        .route("/viewer.js", get(|| asset("text/javascript", include_str!("../web/viewer.js"))))
        .route("/pure.js", get(|| asset("text/javascript", include_str!("../web/pure.js"))))
        .route("/video.js", get(|| asset("text/javascript", include_str!("../web/video.js"))))
        .route("/input.js", get(|| asset("text/javascript", include_str!("../web/input.js"))))
        .route("/ws", get(open_socket))
        .layer(middleware::from_fn_with_state(app.clone(), require_host))
        .with_state(app);
    Ok(axum::serve(listener, router).await?)
}

async fn asset(content_type: &'static str, body: &'static str) -> impl IntoResponse {
    let headers = [
        (header::CONTENT_TYPE, content_type),
        (header::CONTENT_SECURITY_POLICY, CSP),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    (headers, body)
}

async fn require_host(State(app): State<App>, request: Request, next: Next) -> Response {
    if app.host.authority.allows_host(request.headers()) {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    }
}

async fn open_socket(State(app): State<App>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    if !app.host.authority.allows_origin(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    upgrade.max_message_size(MAX_MESSAGE).on_upgrade(async move |mut socket| {
        if let Some(_paired) = pair(&mut socket, &app).await {
            // Any error, including a malformed message, ends the viewer. Dropping `_paired`
            // then denies whatever was waiting.
            if let Err(error) = attend(&mut socket, &app.host).await {
                eprintln!("viewer disconnected: {error:#}");
            }
        }
    })
}

async fn pair(socket: &mut WebSocket, app: &App) -> Option<Paired> {
    let first = timeout(PAIRING_TIMEOUT, socket.recv()).await.ok()??.ok()?;
    let FromViewer::Pair { token } = parse(first).ok()? else { return None };
    app.host.pairing.redeem(&token).then(|| Paired::new(app))
}

/// Exists exactly as long as a viewer is present.
struct Paired(App);

impl Paired {
    fn new(app: &App) -> Self {
        app.host.gate(|gate| gate.viewer_paired());
        Self(app.clone())
    }
}

impl Drop for Paired {
    fn drop(&mut self) {
        let host = &self.0.host;
        host.gate(|gate| gate.viewer_lost());
        release_input(host);
        if !host.is_stopped() {
            self.0.show_link();
        }
    }
}

async fn attend(socket: &mut WebSocket, host: &Host) -> Result<()> {
    let mut changes = host.changes();
    // Its own task, so a slow WebSocket cannot stall frames. Dropping the set stops the capture.
    let mut video = JoinSet::new();
    let mut silent_at = Deadline::now() + SILENCE_LIMIT;
    changes.mark_changed();
    loop {
        tokio::select! {
            message = socket.recv() => {
                let message = message.context("closed")??;
                silent_at = Deadline::now() + SILENCE_LIMIT;
                match parse(message)? {
                    FromViewer::Pair { .. } => anyhow::bail!("already paired"),
                    FromViewer::Offer { sdp } => {
                        video.shutdown().await;
                        let reply = match Session::accept(&sdp, host.authority.ip(), host.source).await {
                            Ok((answer, session)) => {
                                video.spawn(session.run());
                                ToViewer::Answer { sdp: answer }
                            }
                            Err(error) => ToViewer::VideoFailed { reason: format!("{error:#}") },
                        };
                        send(socket, &reply).await?;
                    }
                    FromViewer::Ping { sent } => {
                        send(socket, &ToViewer::Pong { sent, host_us: HostTime::now().0 }).await?;
                    }
                    FromViewer::Decide { id, allow } => {
                        host.gate(|gate| gate.decide(id, allow, Instant::now()));
                    }
                    FromViewer::TakeOver => host.gate(|gate| gate.take_over()),
                    FromViewer::HandBack => {
                        release_input(host);
                        host.gate(|gate| gate.hand_back(Instant::now()));
                    }
                    FromViewer::Input { event } => inject(host, event),
                    FromViewer::Stop => host.stop(),
                }
            }
            _ = changes.changed() => {
                if let Some(status) = host.status() {
                    send(socket, &ToViewer::Status { status, can_control: host.control.is_some() }).await?;
                }
            }
            Some(ended) = video.join_next() => {
                let Err(error) = ended?;
                send(socket, &ToViewer::VideoFailed { reason: format!("{error:#}") }).await?;
            }
            _ = host.stopped() => return send(socket, &ToViewer::Stopped).await,
            _ = sleep_until(silent_at) => anyhow::bail!("no sign of life"),
        }
    }
}

/// Input needs both grants: control at the Mac, and the turn taken in the browser. Anything else
/// is dropped, because a few events can still be in flight right after handing back.
fn inject(host: &Host, event: InputEvent) {
    if let Some(control) = &host.control
        && host.is_humans_turn()
    {
        control.lock().unwrap().send(event);
    }
}

fn release_input(host: &Host) {
    if let Some(control) = &host.control {
        control.lock().unwrap().release_all();
    }
}

fn parse(message: Message) -> Result<FromViewer> {
    match message {
        Message::Text(text) => serde_json::from_str(&text).context("malformed message"),
        Message::Close(_) => anyhow::bail!("closed"),
        _ => anyhow::bail!("unexpected frame type"),
    }
}

async fn send(socket: &mut WebSocket, message: &ToViewer) -> Result<()> {
    Ok(socket.send(Message::Text(serde_json::to_string(message)?.into())).await?)
}
