//! The human's side: serves the page and speaks to the one paired browser over a WebSocket.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as Cx, Poll};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::connect_info::{ConnectInfo, Connected};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::serve::{IncomingStream, Listener};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::watch;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::auth::{Arrival, DeviceId, DeviceStatus, Seat, WayBack};
use crate::gate::{AskId, Gate, Status, ViewerId};
use crate::host::Host;
use crate::input::InputEvent;
use crate::log::Entry;
use crate::media::{HostTime, Session};

const PAIRING_TIMEOUT: Duration = Duration::from_secs(5);
/// The page pings every second. A phone that fell asleep or lost Wi-Fi must not look present.
const SILENCE_LIMIT: Duration = Duration::from_secs(10);
/// How long we try to tell a replaced connection, which is probably dead.
const LAST_WORD: Duration = Duration::from_millis(200);
const MAX_CONNECTIONS: usize = 64;
const MAX_MESSAGE: usize = 64 * 1024;
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
                   base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum FromViewer {
    Pair {
        token: String,
    },
    /// Instead of `Pair`, from a device that did that before.
    Return {
        secret: String,
    },
    Offer {
        sdp: String,
    },
    Ping {
        sent: f64,
    },
    Decide {
        id: AskId,
        allow: bool,
    },
    TakeOver,
    Input {
        event: InputEvent,
    },
    HandBack,
    /// Asks for `Session`.
    Session,
    Forget {
        device: DeviceId,
    },
    Stop,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ToViewer {
    /// Comes before the viewer's first message, so that a page never shows its secret on a connection
    /// that others may read.
    Hello {
        way_back: WayBack,
    },
    /// To an accepted viewer.
    Welcome {
        device: DeviceId,
        /// What to `Return` with, once. Where the page may keep it depends on the `WayBack`.
        secret: Option<String>,
    },
    /// The last message to a device that cannot return.
    Refused {
        /// Someone else is watching. Otherwise the device is unknown and needs a new link.
        busy: bool,
    },
    /// This device has connected again elsewhere.
    Replaced,
    Session {
        devices: Vec<DeviceStatus>,
        /// Newest first.
        actions: Vec<Entry>,
    },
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
    Stopping,
    /// `clean` means every launcher confirmed that its agent and its commands are gone.
    Stopped {
        clean: bool,
    },
}

type OnLink = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone)]
struct App {
    host: Arc<Host>,
    on_link: OnLink,
    /// Held while a link is made and printed, so that the last one printed is the one that works.
    printing: Arc<Mutex<()>>,
}

impl App {
    /// Ctrl-\ in the host's terminal, for the person at the Mac: no browser that paired so far may
    /// watch, answer or come back, and no link printed so far works. Reading keys instead would suspend
    /// a host in the background.
    async fn forget_on(&self, mut quit: Signal) -> Result<()> {
        while quit.recv().await.is_some() {
            let mut needs_link = false;
            self.host.revoke(|seat| {
                seat.forget_all();
                needs_link = self.host.pairing.retire() || !seat.is_taken();
            });
            eprintln!("All devices are forgotten. Only a new link lets one in.");
            // Otherwise someone is watching, and the new link comes when that connection has ended.
            if needs_link {
                self.show_link();
            }
        }
        Ok(())
    }

    fn show_link(&self) {
        let _printing = self.printing.lock().unwrap();
        // The token sits in the fragment, which browsers never send to a server.
        let link = format!("http://{}/#{}", self.host.authority, self.host.pairing.renew());
        (self.on_link)(&link);
    }
}

/// Accepts a limited number of connections at once and hangs up on the rest.
struct Limited {
    listener: TcpListener,
    free: Arc<Semaphore>,
}

impl Listener for Limited {
    type Io = Counted;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Counted, SocketAddr) {
        loop {
            let (stream, address) = Listener::accept(&mut self.listener).await;
            if let Ok(permit) = self.free.clone().try_acquire_owned() {
                return (Counted { stream, _permit: permit }, address);
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
}

#[derive(Clone, Copy)]
struct Peer(IpAddr);

impl Connected<IncomingStream<'_, Limited>> for Peer {
    fn connect_info(stream: IncomingStream<'_, Limited>) -> Self {
        Self(stream.remote_addr().ip())
    }
}

struct Counted {
    stream: TcpStream,
    _permit: OwnedSemaphorePermit,
}

impl AsyncRead for Counted {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Cx, buffer: &mut ReadBuf) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buffer)
    }
}

impl AsyncWrite for Counted {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Cx, bytes: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, bytes)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Cx) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Cx) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

pub async fn serve(listener: TcpListener, host: Arc<Host>, on_link: OnLink) -> Result<()> {
    let app = App { host, on_link, printing: Arc::default() };
    // Before the first link, because without this the key would end the host.
    let quit = signal(SignalKind::quit())?;
    app.show_link();
    let router = Router::new()
        .route("/", get(|| asset("text/html; charset=utf-8", include_str!("../web/index.html"))))
        .route("/style.css", get(|| asset("text/css", include_str!("../web/style.css"))))
        .route("/viewer.js", get(|| asset("text/javascript", include_str!("../web/viewer.js"))))
        .route("/pure.js", get(|| asset("text/javascript", include_str!("../web/pure.js"))))
        .route("/video.js", get(|| asset("text/javascript", include_str!("../web/video.js"))))
        .route("/input.js", get(|| asset("text/javascript", include_str!("../web/input.js"))))
        .route("/touch.js", get(|| asset("text/javascript", include_str!("../web/touch.js"))))
        .route("/cards.js", get(|| asset("text/javascript", include_str!("../web/cards.js"))))
        .route("/connection.js", get(|| asset("text/javascript", include_str!("../web/connection.js"))))
        .route("/ws", get(open_socket))
        .layer(middleware::from_fn_with_state(app.clone(), require_host))
        .with_state(app.clone());
    let listener = Limited { listener, free: Arc::new(Semaphore::new(MAX_CONNECTIONS)) };
    tokio::select! {
        result = axum::serve(listener, router.into_make_service_with_connect_info::<Peer>()) => Ok(result?),
        result = app.forget_on(quit) => result,
    }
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

async fn open_socket(
    State(app): State<App>,
    ConnectInfo(Peer(peer)): ConnectInfo<Peer>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !app.host.authority.allows_origin(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    upgrade.max_message_size(MAX_MESSAGE).on_upgrade(async move |mut socket| {
        if let Some(paired) = arrive(&mut socket, &app, peer, &headers).await {
            // Any error, including a malformed message, ends the viewer. Dropping `paired`
            // then denies whatever was waiting.
            if let Err(error) = attend(&mut socket, &paired).await {
                eprintln!("viewer disconnected: {error:#}");
            }
        }
    })
}

async fn arrive(socket: &mut WebSocket, app: &App, peer: IpAddr, headers: &HeaderMap) -> Option<Paired> {
    let host = &app.host;
    let way_back = host.authority.way_back(peer).await;
    let is_safe = way_back != WayBack::None;
    send(socket, &ToViewer::Hello { way_back }).await.ok()?;
    let first = timeout(PAIRING_TIMEOUT, socket.recv()).await.ok()??.ok()?;
    let admission = match parse(first).ok()? {
        FromViewer::Pair { token } => {
            let user_agent = headers.get(header::USER_AGENT).and_then(|value| value.to_str().ok());
            let admission = host.admit(|seat| match host.pairing.redeem(&token) {
                true => seat.pair(user_agent.unwrap_or_default(), peer, Instant::now()),
                false => Arrival::Unknown,
            });
            if admission == Err(Arrival::Unknown) {
                return None;
            }
            admission
        }
        FromViewer::Return { secret } => host.come_back(&secret, is_safe.then_some(peer)).await,
        _ => return None,
    };
    let viewer = match admission {
        Ok(viewer) => viewer,
        Err(refusal) => {
            let _ = send(socket, &ToViewer::Refused { busy: refusal == Arrival::Busy }).await;
            return None;
        }
    };
    let paired = Paired { app: app.clone(), viewer };
    let greeting = paired.greeting(is_safe);
    send(socket, &greeting).await.ok()?;
    matches!(greeting, ToViewer::Welcome { .. }).then_some(paired)
}

/// Exists exactly as long as a connection has the seat.
struct Paired {
    app: App,
    viewer: ViewerId,
}

impl Paired {
    /// A refusal if the device was forgotten since it got the seat.
    fn greeting(&self, is_safe: bool) -> ToViewer {
        self.app.host.seat(|seat| match seat.watching() {
            Some(device) => {
                ToViewer::Welcome { device: device.id, secret: seat.secret().filter(|_| is_safe) }
            }
            None => ToViewer::Refused { busy: false },
        })
    }
}

impl Drop for Paired {
    fn drop(&mut self) {
        let host = &self.app.host;
        host.as_viewer(self.viewer, Gate::viewer_lost);
        release_input(host);
        if !host.is_stopped() {
            self.app.show_link();
        }
        host.seat(|seat| seat.stand_up(Instant::now()));
    }
}

/// Runs until the viewer leaves, fails, or goes quiet. The silence timer is a future of its own, so
/// it also fires while a message to the viewer is stuck.
async fn attend(socket: &mut WebSocket, paired: &Paired) -> Result<()> {
    let host = &paired.app.host;
    let (heard, pings) = watch::channel(());
    let last_word = tokio::select! {
        // First, so that a forgotten device gets no other word in.
        biased;
        () = host.revoked() => ToViewer::Refused { busy: false },
        result = converse(socket, paired, &heard) => return result,
        () = silence(pings) => anyhow::bail!("no sign of life"),
        () = host.wanted_back() => ToViewer::Replaced,
    };
    let _ = timeout(LAST_WORD, send(socket, &last_word)).await;
    Ok(())
}

async fn silence(mut pings: watch::Receiver<()>) {
    while timeout(SILENCE_LIMIT, pings.changed()).await.is_ok_and(|ping| ping.is_ok()) {}
}

async fn converse(socket: &mut WebSocket, paired: &Paired, heard: &watch::Sender<()>) -> Result<()> {
    let (host, viewer) = (&*paired.app.host, paired.viewer);
    let mut changes = host.changes();
    // Its own task, so a slow WebSocket cannot stall frames. Dropping the set stops the capture.
    let mut video = JoinSet::new();
    changes.mark_changed();
    loop {
        tokio::select! {
            message = socket.recv() => {
                let message = message.context("closed")??;
                match parse(message)? {
                    FromViewer::Pair { .. } | FromViewer::Return { .. } => anyhow::bail!("already paired"),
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
                        heard.send_replace(());
                        // The page stores its new secret before it pings.
                        host.seat(Seat::confirm);
                        send(socket, &ToViewer::Pong { sent, host_us: HostTime::now().0 }).await?;
                    }
                    FromViewer::Decide { id, allow } => {
                        host.as_viewer(viewer, |gate| gate.decide(id, allow, Instant::now()));
                    }
                    FromViewer::TakeOver => host.as_viewer(viewer, |gate| gate.take_over(Instant::now())),
                    FromViewer::HandBack => {
                        release_input(host);
                        host.as_viewer(viewer, |gate| gate.hand_back(Instant::now()));
                    }
                    FromViewer::Input { event } => inject(host, viewer, event),
                    FromViewer::Session => send(socket, &session(host)).await?,
                    FromViewer::Forget { device } => {
                        host.revoke(|seat| seat.forget(device));
                        // If it was this one, `attend` ends the connection.
                        if host.watching().is_some() {
                            send(socket, &session(host)).await?;
                        }
                    }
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
            _ = host.stopped() => {
                send(socket, &ToViewer::Stopping).await?;
                return send(socket, &ToViewer::Stopped { clean: host.shutdown().await }).await;
            }
        }
    }
}

fn session(host: &Host) -> ToViewer {
    ToViewer::Session { devices: host.seat(|seat| seat.list(Instant::now())), actions: host.log.recent() }
}

/// Input needs both grants: control at the Mac, and the turn taken in the browser. Anything else
/// is dropped, because a few events can still be in flight right after handing back.
fn inject(host: &Host, viewer: ViewerId, event: InputEvent) {
    if let Some(control) = &host.control
        && host.has_the_turn(viewer)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::Log;
    use std::net::Ipv4Addr;

    const HOME: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    #[tokio::test]
    async fn a_device_forgotten_between_its_return_and_the_welcome_is_not_the_viewer() {
        let path = std::env::temp_dir().join(format!("wingseat-welcome-{}", std::process::id()));
        let host = Arc::new(Host::for_test(Log::open(&path).unwrap()));
        std::fs::remove_file(&path).unwrap();
        let app = App { host: host.clone(), on_link: Arc::new(|_| {}), printing: Arc::default() };
        let viewer = host.admit(|seat| seat.pair("iPhone", HOME, Instant::now())).unwrap();
        let secret = host.seat(|seat| seat.secret()).unwrap();
        drop(Paired { app: app.clone(), viewer });

        let viewer = host.come_back(&secret, Some(HOME)).await.unwrap();
        host.revoke(|seat| seat.forget_all());
        let paired = Paired { app: app.clone(), viewer };
        assert!(matches!(paired.greeting(true), ToViewer::Refused { busy: false }));
        assert!(host.status().is_none(), "the gate has no viewer");
        host.as_viewer(viewer, |_| panic!("it still acts as the viewer"));
        drop(paired);

        // The other order: the revoke comes first.
        assert_eq!(host.come_back(&secret, Some(HOME)).await, Err(Arrival::Unknown));
    }
}
