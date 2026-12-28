//! The human's side: serves the page and speaks to the one paired browser over a WebSocket.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as Cx, Poll};
use std::time::Duration;
use std::{fmt, io};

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

use crate::auth::{Arrival, DeviceId, DeviceStatus, WayBack};
use crate::awake::Awake;
use crate::gate::{Question, Status};
use crate::host::{Hands, Host, Picture, ViewerId, Viewing};
use crate::input::InputEvent;
use crate::log::Entry;
use crate::media::{Display, DisplayId, HostTime, Session, Source};

const PAIRING_TIMEOUT: Duration = Duration::from_secs(5);
/// The page pings every second. A phone that fell asleep or lost Wi-Fi must not look present.
const SILENCE_LIMIT: Duration = Duration::from_secs(10);
/// How long we try to tell a replaced connection, which is probably dead.
const LAST_WORD: Duration = Duration::from_millis(200);
/// Longer than it takes to start a capture.
const BETWEEN_CAPTURES: Duration = Duration::from_secs(10);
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
    /// Asks for a picture, in place of the one before.
    Offer {
        sdp: String,
        /// The page counts them from 1.
        picture: u32,
        /// The main one if there is no such display.
        display: Option<DisplayId>,
    },
    Ping {
        sent: f64,
    },
    Decide {
        id: Question,
        allow: bool,
    },
    TakeOver,
    Input {
        event: InputEvent,
        /// The one that was on the page.
        picture: Option<u32>,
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
        /// The Mac grants control.
        can_control: bool,
        #[serde(flatten)]
        hands: Hands,
        /// The main one first. Empty if there is nothing to choose.
        displays: Vec<Display>,
    },
    Answer {
        sdp: String,
        picture: u32,
        display: Option<Display>,
    },
    /// `host_us` is on the clock the video's RTP timestamps use.
    Pong {
        sent: f64,
        host_us: u64,
    },
    VideoFailed {
        reason: String,
        picture: u32,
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
            self.host.forget_all();
            eprintln!("All devices are forgotten. Only a new link lets one in.");
            self.show_link();
        }
        Ok(())
    }

    /// Unless someone has the seat. Then this is called again when they leave it.
    fn show_link(&self) {
        let _printing = self.printing.lock().unwrap();
        if !self.host.is_stopped()
            && let Some(token) = self.host.new_token()
        {
            // The token sits in the fragment, which browsers never send to a server.
            (self.on_link)(&format!("http://{}/#{token}", self.host.authority));
        }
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
        .route("/typing.js", get(|| asset("text/javascript", include_str!("../web/typing.js"))))
        .route("/view.js", get(|| asset("text/javascript", include_str!("../web/view.js"))))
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
        if let Some(mut paired) = arrive(&mut socket, &app, peer, &headers).await {
            // Any error ends the viewer. Dropping `paired` then frees the seat.
            if let Err(error) = attend(&mut socket, &paired).await {
                // This was not the network, so nothing is held for whoever sent it.
                paired.may_return &= !error.is::<Malformed>();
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
            let admission = host.pair(&token, user_agent.unwrap_or_default(), peer);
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
    let paired = Paired { app: app.clone(), viewer, may_return: is_safe };
    let greeting = paired.greeting();
    send(socket, &greeting).await.ok()?;
    matches!(greeting, ToViewer::Welcome { .. }).then_some(paired)
}

/// Exists exactly as long as a connection has the seat.
struct Paired {
    app: App,
    viewer: ViewerId,
    /// It has a secret to come back with, so what waits is held for it after this connection.
    may_return: bool,
}

impl Paired {
    /// A refusal if the device was forgotten since it got the seat.
    fn greeting(&self) -> ToViewer {
        match self.app.host.seated() {
            Some((device, secret)) => ToViewer::Welcome { device, secret: self.may_return.then_some(secret) },
            None => ToViewer::Refused { busy: false },
        }
    }
}

impl Drop for Paired {
    fn drop(&mut self) {
        self.app.host.leave(self.may_return);
        self.app.show_link();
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
    let mut latest = 0;
    changes.mark_changed();
    loop {
        tokio::select! {
            message = socket.recv() => {
                let message = message.context("closed")??;
                match parse(message)? {
                    FromViewer::Pair { .. } | FromViewer::Return { .. } => return Err(Malformed.into()),
                    FromViewer::Offer { sdp, picture, display } => {
                        latest = picture;
                        host.as_viewer(viewer, |viewing| viewing.show(None));
                        if !video.is_empty() {
                            keep_display_on(host.source);
                        }
                        // Without waiting for the old one. If macOS is slow to start its capture, approvals and
                        // Stop would wait too.
                        video = JoinSet::new();
                        let display = host.source.choose(display);
                        let accepted =
                            Session::accept(&sdp, host.authority.ip(), host.source, display).await;
                        let reply = match accepted {
                            Ok((answer, session)) => {
                                let start = |viewing: &mut Viewing| {
                                    viewing.show(Some(Picture { number: picture, display }));
                                    video.spawn(stream(&paired.app.host, viewer, session));
                                };
                                // That took a moment, and the picture is for the viewer only.
                                if host.as_viewer(viewer, start).is_none() {
                                    continue;
                                }
                                ToViewer::Answer { sdp: answer, picture, display }
                            }
                            Err(error) => ToViewer::VideoFailed { reason: format!("{error:#}"), picture },
                        };
                        send(socket, &reply).await?;
                    }
                    FromViewer::Ping { sent } => {
                        heard.send_replace(());
                        // The page stores its new secret before it pings.
                        host.as_viewer(viewer, |viewing| viewing.confirm());
                        send(socket, &ToViewer::Pong { sent, host_us: HostTime::now().0 }).await?;
                    }
                    FromViewer::Decide { id, allow } => {
                        host.as_viewer(viewer, |viewing| viewing.decide(id, allow));
                    }
                    FromViewer::TakeOver => drop(host.as_viewer(viewer, |viewing| viewing.take_over())),
                    FromViewer::HandBack => drop(host.as_viewer(viewer, |viewing| viewing.hand_back())),
                    FromViewer::Input { event, picture } => {
                        host.as_viewer(viewer, |viewing| viewing.input(event, picture));
                    }
                    FromViewer::Stop => drop(host.as_viewer(viewer, |viewing| viewing.stop())),
                    FromViewer::Session => {
                        let actions = host.log.recent();
                        if let Some(devices) = host.as_viewer(viewer, |viewing| viewing.devices()) {
                            send(socket, &ToViewer::Session { devices, actions }).await?;
                        }
                    }
                    // If it was this very device, `attend` ends the connection.
                    FromViewer::Forget { device } => {
                        let actions = host.log.recent();
                        let left = |viewing: &mut Viewing| viewing.forget(device).then(|| viewing.devices());
                        if let Some(devices) = host.as_viewer(viewer, left).flatten() {
                            send(socket, &ToViewer::Session { devices, actions }).await?;
                        }
                    }
                }
            }
            _ = changes.changed() => {
                if let Some((status, hands)) = host.status(viewer) {
                    let (can_control, displays) = (host.can_control, host.source.displays());
                    send(socket, &ToViewer::Status { status, can_control, hands, displays }).await?;
                }
            }
            Some(ended) = video.join_next() => {
                let Err(error) = ended?;
                // The page may ask for another display now.
                keep_display_on(host.source);
                send(socket, &ToViewer::VideoFailed { reason: format!("{error:#}"), picture: latest }).await?;
            }
            _ = host.stopped() => {
                send(socket, &ToViewer::Stopping).await?;
                return send(socket, &ToViewer::Stopped { clean: host.shutdown().await }).await;
            }
        }
    }
}

/// From one capture to the next. A display that only the old one kept on could turn off in between.
fn keep_display_on(source: Source) {
    if matches!(source, Source::Screen) {
        let awake = Awake::display();
        tokio::spawn(async move {
            tokio::time::sleep(BETWEEN_CAPTURES).await;
            drop(awake);
        });
    }
}

/// The video for this viewer, and only for as long as it is the viewer.
pub(crate) fn stream(
    host: &Arc<Host>,
    viewer: ViewerId,
    session: Session,
) -> impl Future<Output = Result<Infallible>> + Send + 'static {
    let host = host.clone();
    session.run(move || host.is_present(viewer))
}

/// The viewer sent something that our page never would.
#[derive(Debug)]
struct Malformed;

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("malformed message")
    }
}

impl std::error::Error for Malformed {}

fn parse(message: Message) -> Result<FromViewer> {
    match message {
        Message::Text(text) => serde_json::from_str(&text).context(Malformed),
        Message::Close(_) => anyhow::bail!("closed"),
        _ => Err(Malformed.into()),
    }
}

async fn send(socket: &mut WebSocket, message: &ToViewer) -> Result<()> {
    Ok(socket.send(Message::Text(serde_json::to_string(message)?.into())).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    const HOME: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    fn app(name: &str) -> App {
        let host = Arc::new(Host::for_test(name, None));
        App { host, on_link: Arc::new(|_| {}), printing: Arc::default() }
    }

    fn pair(app: &App) -> Paired {
        let token = app.host.new_token().expect("the seat is free");
        let viewer = app.host.pair(&token, "iPhone", HOME).unwrap();
        Paired { app: app.clone(), viewer, may_return: true }
    }

    #[tokio::test]
    async fn a_device_forgotten_between_its_return_and_the_welcome_is_not_the_viewer() {
        let app = app("welcome");
        let host = &app.host;
        let paired = pair(&app);
        let (_, secret) = host.seated().unwrap();
        drop(paired);

        let viewer = host.come_back(&secret, Some(HOME)).await.unwrap();
        let paired = Paired { app: app.clone(), viewer, may_return: true };
        host.forget_all();
        assert!(matches!(paired.greeting(), ToViewer::Refused { busy: false }));
        assert!(host.status(viewer).is_none(), "the gate has no viewer");
        assert_eq!(host.as_viewer(viewer, |viewing| viewing.stop()), None);
        drop(paired);

        // The other order: the revoke comes first.
        assert_eq!(host.come_back(&secret, Some(HOME)).await, Err(Arrival::Unknown));
    }

    /// Someone who is quicker than the terminal uses each link while it is being printed.
    #[test]
    fn a_link_works_from_the_moment_it_is_shown() {
        let mut app = app("link");
        let (host, results) = (app.host.clone(), Arc::new(Mutex::new(Vec::new())));
        app.on_link = Arc::new({
            let results = results.clone();
            move |link| {
                let (_, token) = link.split_once('#').unwrap();
                results.lock().unwrap().push(host.pair(token, "iPad", HOME).is_ok());
            }
        });
        let paired = pair(&app);
        app.host.forget_all();
        app.show_link();
        assert!(results.lock().unwrap().is_empty(), "the revoked viewer still has the seat");
        drop(paired);
        assert_eq!(*results.lock().unwrap(), [true]);
    }
}
