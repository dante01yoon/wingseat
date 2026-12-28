//! The host process: owns the gate and connects the viewer and agent channels to it.

use std::cell::Cell;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
use tokio::time::timeout;

use crate::auth::{Arrival, Authority, DeviceId, DeviceStatus, Pairing, Seat};
use crate::awake::Awake;
use crate::gate::{AskId, Gate, Question, Status, ToolCall, Verdict};
use crate::input::{InputEvent, InputSink};
use crate::log::Log;
use crate::media::{Display, Source};
use crate::{agent, viewer};

const EXPIRY_TICK: Duration = Duration::from_millis(250);
/// How often we look whether someone uses the Mac itself.
const LOOK_TICK: Duration = Duration::from_millis(20);
/// How often we look whether a display came, went or changed.
const DISPLAYS_TICK: Duration = Duration::from_secs(1);
/// Longer than a launcher takes to insist.
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(6);
/// Lets the last messages reach the viewer and the launcher before the process exits.
const FAREWELL: Duration = Duration::from_millis(500);

pub struct Config {
    pub listen: SocketAddr,
    /// The action log is kept next to it.
    pub socket: PathBuf,
    /// How long an approval waits before it is denied, and how long a viewer may be away before nothing
    /// waits for it any more.
    pub patience: Duration,
    pub source: Source,
    /// `None` is view-only: there is then nothing in the process that could inject input.
    pub control: Option<Box<dyn InputSink>>,
    /// Pauses the agent when this number changes. See [`uses_of_this_mac`](crate::input::uses_of_this_mac).
    pub local_uses: Option<fn() -> u32>,
}

/// One stay of one viewer, numbered from 1. A connection that has been replaced or revoked holds an old
/// one.
pub(crate) type ViewerId = u64;
const NOBODY: ViewerId = 0;

pub struct Host {
    reins: Mutex<Reins>,
    /// Who watches. Written only under the locks.
    present: AtomicU64,
    /// How many times Ctrl-\ was pressed and has not taken effect yet. Raised before waiting for the
    /// locks, which a long paste can hold. Only [`forget_all`](Self::forget_all) writes it.
    pending_revokes: AtomicUsize,
    /// Bumped whenever the gate may have changed. Readers take a fresh snapshot.
    changes: watch::Sender<u64>,
    stopped: watch::Sender<bool>,
    launchers: watch::Sender<Launchers>,
    pub(crate) can_control: bool,
    seat: watch::Sender<Seat>,
    pairing: Pairing,
    pub(crate) log: Log,
    pub(crate) authority: Authority,
    pub(crate) source: Source,
}

/// What may run, and what reaches the mouse and keyboard. One value under one lock, so that nobody
/// loses their turn between the check and the event.
struct Reins {
    gate: Gate,
    control: Option<Box<dyn InputSink>>,
    /// The latest viewer. Never reused.
    latest: ViewerId,
    /// Who took the turn last. A viewer that comes back finds the pause, but has to take control again.
    driver: Driver,
    /// What the viewer's clicks are meant for.
    picture: Option<Picture>,
}

/// One picture of the screen, from the viewer's request for it to the next one.
#[derive(Clone, Copy)]
pub(crate) struct Picture {
    /// The page counts them. Input for an earlier one must not land on this one.
    pub(crate) number: u32,
    pub(crate) display: Option<Display>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Driver {
    Viewer(ViewerId),
    /// Someone at the Mac itself.
    Local,
}

/// Whose hands the human's turn is in.
#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct Hands {
    /// This viewer has the mouse and keyboard.
    has_control: bool,
    /// The agent is paused because someone used the Mac itself.
    is_local: bool,
}

impl Reins {
    fn has_control(&self, viewer: ViewerId) -> bool {
        self.control.is_some() && self.gate.is_humans_turn() && self.driver == Driver::Viewer(viewer)
    }

    fn hands(&self, viewer: ViewerId) -> Hands {
        let is_local = self.gate.is_humans_turn() && self.driver == Driver::Local;
        Hands { has_control: self.has_control(viewer), is_local }
    }
}

/// What the present viewer may do. [`Host::as_viewer`] is the only source, and it holds the locks that
/// revoking needs. Nothing here may wait.
pub(crate) struct Viewing<'a> {
    host: &'a Host,
    viewer: ViewerId,
    seat: &'a mut Seat,
    reins: &'a mut Reins,
    has_changed: bool,
}

impl Viewing<'_> {
    fn gate(&mut self) -> &mut Gate {
        self.has_changed = true;
        &mut self.reins.gate
    }

    pub(crate) fn decide(&mut self, question: Question, allow: bool) {
        self.gate().decide(question, allow, Instant::now());
    }

    pub(crate) fn take_over(&mut self) {
        self.gate().take_over(Instant::now());
        self.reins.driver = Driver::Viewer(self.viewer);
    }

    pub(crate) fn hand_back(&mut self) {
        self.gate().hand_back(Instant::now());
    }

    /// Input needs both grants: control at the Mac, and the turn taken over this connection. Anything
    /// else is dropped, because a few events can still be in flight right after handing back. The same goes
    /// for a position on any other picture than the present one, or on a display that has changed since.
    pub(crate) fn input(&mut self, event: InputEvent, picture: Option<u32>) {
        if !self.reins.has_control(self.viewer) {
            return;
        }
        let shown = self.reins.picture.filter(|shown| picture == Some(shown.number));
        let on =
            shown.filter(|_| event.at().is_some()).and_then(|shown| self.host.source.place(shown.display));
        if event.at().is_some() && on.is_none() {
            return;
        }
        if let Some(control) = &mut self.reins.control {
            control.send(event, on, &|| self.host.is_present(self.viewer));
        }
    }

    /// Lets go of all keys and buttons first, where the old picture was.
    pub(crate) fn show(&mut self, picture: Option<Picture>) {
        if let Some(control) = &mut self.reins.control {
            control.release_all();
        }
        self.reins.picture = picture;
    }

    /// Denies whatever is waiting, tells the launcher to stop the agent, and ends the host.
    pub(crate) fn stop(&mut self) {
        self.gate().stop();
        self.host.stopped.send_replace(true);
    }

    /// The device has its new secret.
    pub(crate) fn confirm(&mut self) {
        self.seat.confirm();
    }

    pub(crate) fn devices(&mut self) -> Vec<DeviceStatus> {
        self.seat.list(Instant::now())
    }

    /// Returns whether the viewer is still one afterwards.
    pub(crate) fn forget(&mut self, device: DeviceId) -> bool {
        self.seat.forget(device);
        if self.seat.is_revoked() {
            self.host.lose_viewer(self.reins);
        }
        self.has_changed = true;
        !self.seat.is_revoked()
    }
}

#[derive(Default)]
struct Launchers {
    running: usize,
    /// A launcher went away without confirming that its agent is gone. Stays set.
    unclean: bool,
}

/// One connected launcher, for as long as it is connected.
pub(crate) struct Launcher<'a> {
    host: &'a Host,
    clean: Cell<bool>,
    /// Held here and not by the launcher, because a suspended launcher outlives Stop.
    _awake: Awake,
}

impl Launcher<'_> {
    pub(crate) fn ended(&self, left: usize) {
        self.clean.set(left == 0);
    }
}

impl Drop for Launcher<'_> {
    fn drop(&mut self) {
        self.host.launchers.send_modify(|launchers| {
            launchers.running -= 1;
            launchers.unclean |= !self.clean.get();
        });
    }
}

impl Host {
    fn new(
        patience: Duration,
        control: Option<Box<dyn InputSink>>,
        log: Log,
        address: SocketAddr,
        source: Source,
    ) -> Result<Self> {
        Ok(Self {
            changes: watch::Sender::new(0),
            stopped: watch::Sender::new(false),
            launchers: watch::Sender::default(),
            can_control: control.is_some(),
            present: AtomicU64::new(NOBODY),
            pending_revokes: AtomicUsize::new(0),
            reins: Mutex::new(Reins {
                gate: Gate::new(patience),
                control,
                latest: NOBODY,
                driver: Driver::Local,
                picture: None,
            }),
            seat: watch::Sender::default(),
            pairing: Pairing::default(),
            log,
            authority: Authority::private(address)?,
            source,
        })
    }

    /// A host without its servers.
    #[cfg(test)]
    pub(crate) fn for_test(name: &str, control: Option<Box<dyn InputSink>>) -> Self {
        Self::for_test_on(Source::TestPattern, name, control)
    }

    #[cfg(test)]
    fn for_test_on(source: Source, name: &str, control: Option<Box<dyn InputSink>>) -> Self {
        let path = std::env::temp_dir().join(format!("wingseat-{name}-{}", std::process::id()));
        let log = Log::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        Self::new(Duration::from_secs(60), control, log, address, source).unwrap()
    }

    /// Runs until the viewer presses Stop. `on_link` receives each new pairing link; there is one
    /// at the start and one after every viewer that leaves.
    pub async fn run(config: Config, on_link: impl Fn(&str) + Send + Sync + 'static) -> Result<()> {
        Authority::private(config.listen)?;
        let http = TcpListener::bind(config.listen)
            .await
            .with_context(|| format!("listening on {}", config.listen))?;
        let agents = agent::listen(&config.socket).await?;
        let log = Log::open(&config.socket.with_file_name("actions.jsonl"))?;
        let host = Self::new(config.patience, config.control, log, http.local_addr()?, config.source)?;
        let host = Arc::new(host);

        let result = tokio::select! {
            result = viewer::serve(http, host.clone(), Arc::new(on_link)) => result,
            result = agent::serve(agents, host.clone()) => result,
            () = host.expire_asks() => Ok(()),
            () = host.pause_on_local_use(config.local_uses) => Ok(()),
            () = host.watch_displays() => Ok(()),
            () = async { host.shutdown().await; tokio::time::sleep(FAREWELL).await } => Ok(()),
        };
        let _ = std::fs::remove_file(&config.socket);
        result
    }

    /// The only way to change anything about the reins. Whoever has lost the turn by the end has let go of
    /// all keys, before anyone else can press one.
    fn reins<T>(&self, action: impl FnOnce(&mut Reins) -> T) -> T {
        let mut reins = self.reins.lock().unwrap();
        let was_humans = reins.gate.is_humans_turn();
        // A revocation that waits for this lock counts already, so nothing that waits is allowed.
        if self.is_revoking() {
            reins.gate.viewer_lost();
        }
        let result = action(&mut reins);
        if was_humans
            && !reins.gate.is_humans_turn()
            && let Some(control) = &mut reins.control
        {
            control.release_all();
        }
        result
    }

    /// Who watches and what may run change together here, so that nobody can act in between. The
    /// seat's lock always comes first.
    fn seat_and_reins<T>(&self, action: impl FnOnce(&mut Seat, &mut Reins) -> T) -> T {
        let mut result = None;
        self.seat.send_modify(|seat| result = Some(self.reins(|reins| action(seat, reins))));
        self.changed();
        result.expect("send_modify calls its argument")
    }

    /// Tells whoever watches [`changes`](Self::changes).
    fn changed(&self) {
        self.changes.send_modify(|version| *version += 1);
    }

    /// The only way for a connection to have any effect. `None` if it is not the viewer any more.
    pub(crate) fn as_viewer<T>(&self, viewer: ViewerId, act: impl FnOnce(&mut Viewing) -> T) -> Option<T> {
        let mut result = None;
        let has_changed = self.seat.send_if_modified(|seat| {
            self.reins(|reins| {
                if !self.is_present(viewer) {
                    return false;
                }
                let mut viewing = Viewing { host: self, viewer, seat, reins, has_changed: false };
                result = Some(act(&mut viewing));
                viewing.has_changed
            })
        });
        if has_changed {
            self.changed();
        }
        result
    }

    /// For the agent. It can ask, give up, and collect an answer.
    pub(crate) fn ask(&self, call: ToolCall, verdict: oneshot::Sender<Verdict>) -> Option<AskId> {
        let (id, held) =
            self.reins(|reins| (reins.gate.ask(call, verdict, Instant::now()), reins.gate.held()));
        self.changed();
        if id.is_some() {
            say_held(held);
        }
        id
    }

    pub(crate) fn withdraw(&self, id: AskId) {
        self.reins(|reins| reins.gate.withdraw(id));
        self.changed();
    }

    pub(crate) fn deliver(&self, id: AskId) -> Verdict {
        self.reins(|reins| reins.gate.deliver(id))
    }

    /// `None` if it is not the viewer any more.
    pub(crate) fn status(&self, viewer: ViewerId) -> Option<(Status, Hands)> {
        let reins = self.reins.lock().unwrap();
        let status = self.is_present(viewer).then(|| reins.gate.status(Instant::now())).flatten()?;
        Some((status, reins.hands(viewer)))
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// The only way to become the viewer. `sit` says whether this browser gets the seat.
    fn admit(&self, sit: impl FnOnce(&mut Seat) -> Arrival) -> Result<ViewerId, Arrival> {
        self.seat_and_reins(|seat, reins| match sit(seat) {
            Arrival::Seated(device) => {
                self.pairing.retire();
                reins.gate.viewer_paired(device, Instant::now());
                reins.latest += 1;
                reins.picture = None;
                self.present.store(reins.latest, Ordering::SeqCst);
                Ok(reins.latest)
            }
            refusal => Err(refusal),
        })
    }

    /// Admits a new device. The token is spent only if the seat is free.
    pub(crate) fn pair(&self, token: &str, user_agent: &str, from: IpAddr) -> Result<ViewerId, Arrival> {
        self.admit(|seat| {
            if !seat.is_taken() && self.pairing.redeem(token) {
                seat.pair(user_agent, from, Instant::now())
            } else {
                Arrival::Unknown
            }
        })
    }

    /// Replaces the token. `None` if someone has the seat: the next one is due when they leave.
    pub(crate) fn new_token(&self) -> Option<String> {
        let mut token = None;
        self.seat.send_if_modified(|seat| {
            token = (!seat.is_taken()).then(|| self.pairing.renew());
            false
        });
        token
    }

    /// Forgets every device and voids the unused link. Once it returns, nothing that a viewer allowed
    /// before can pass the gate's last check, no connection from before has any effect, and a device
    /// that was just coming back is not the viewer.
    ///
    /// Someone may be holding the locks for a long paste. The rest of it is dropped.
    pub(crate) fn forget_all(&self) {
        self.request_revoke();
        self.complete_revoke(Seat::forget_all);
    }

    /// From here on nobody has any authority, whoever leaves or arrives meanwhile.
    fn request_revoke(&self) {
        self.pending_revokes.fetch_add(1, Ordering::SeqCst);
    }

    fn complete_revoke(&self, forget: impl FnOnce(&mut Seat)) {
        self.seat_and_reins(|seat, reins| {
            forget(seat);
            self.pairing.retire();
            self.lose_viewer(reins);
            self.pending_revokes.fetch_sub(1, Ordering::SeqCst);
        });
    }

    fn is_revoking(&self) -> bool {
        self.pending_revokes.load(Ordering::SeqCst) > 0
    }

    fn lose_viewer(&self, reins: &mut Reins) {
        reins.gate.viewer_lost();
        self.present.store(NOBODY, Ordering::SeqCst);
    }

    /// The one check of whether this viewer may do or see anything. It needs no lock. For a yes that has
    /// to last, use [`as_viewer`](Self::as_viewer).
    pub(crate) fn is_present(&self, viewer: ViewerId) -> bool {
        // In this order: once a revocation is no longer pending, `present` already shows its effect.
        !self.is_revoking() && self.present.load(Ordering::SeqCst) == viewer
    }

    /// Frees the seat. Only for the connection that has it, once. If the device may come back, what waits
    /// is held for it.
    pub(crate) fn leave(&self, may_return: bool) {
        let held = self.seat_and_reins(|seat, reins| {
            if may_return && let Some(device) = seat.watching() {
                reins.gate.viewer_away(device.id, Instant::now());
                self.present.store(NOBODY, Ordering::SeqCst);
            } else {
                self.lose_viewer(reins);
            }
            let is_back = seat.is_wanted_back();
            seat.stand_up(Instant::now());
            reins.gate.held().filter(|_| !is_back)
        });
        say_held(held);
    }

    /// The device in the seat and what it can come back with. `None` if it was forgotten since it sat
    /// down.
    pub(crate) fn seated(&self) -> Option<(DeviceId, String)> {
        let seat = self.seat.borrow();
        seat.watching().map(|device| device.id).zip(seat.secret())
    }

    /// Admits a known device. It replaces its own earlier connection, never another device's. Its
    /// secret is checked anew at the moment it gets the seat.
    pub(crate) async fn come_back(&self, secret: &str, from: Option<IpAddr>) -> Result<ViewerId, Arrival> {
        let mut seat = self.seat.subscribe();
        loop {
            match self.admit(|seat| seat.come_back(secret, from, Instant::now())) {
                Err(Arrival::Wait) => drop(seat.wait_for(|seat| !seat.is_taken()).await),
                result => return result,
            }
        }
    }

    pub(crate) fn watching(&self) -> Option<DeviceStatus> {
        self.seat.borrow().watching()
    }

    pub(crate) async fn wanted_back(&self) {
        let _ = self.seat.subscribe().wait_for(Seat::is_wanted_back).await;
    }

    pub(crate) async fn revoked(&self) {
        let _ = self.seat.subscribe().wait_for(Seat::is_revoked).await;
    }

    pub(crate) fn is_stopped(&self) -> bool {
        *self.stopped.borrow()
    }

    pub(crate) async fn stopped(&self) {
        let _ = self.stopped.subscribe().wait_for(|stopped| *stopped).await;
    }

    /// Resolves once every launcher has ended its agent, or has had long enough. The answer is
    /// whether all of them confirmed that nothing is left.
    pub(crate) async fn shutdown(&self) -> bool {
        self.stopped().await;
        let mut launchers = self.launchers.subscribe();
        let all_ended = timeout(SHUTDOWN_LIMIT, launchers.wait_for(|launchers| launchers.running == 0)).await;
        all_ended.is_ok_and(|launchers| launchers.is_ok_and(|launchers| !launchers.unclean))
    }

    pub(crate) fn launcher(&self) -> Launcher<'_> {
        self.launchers.send_modify(|launchers| launchers.running += 1);
        Launcher { host: self, clean: Cell::new(false), _awake: Awake::system() }
    }

    async fn expire_asks(&self) {
        let mut tick = tokio::time::interval(EXPIRY_TICK);
        loop {
            tick.tick().await;
            if self.reins(|reins| reins.gate.expire(Instant::now())) {
                self.changed();
            }
        }
    }

    /// The status brings the new list, and the page asks for another picture if it needs one.
    async fn watch_displays(&self) {
        let mut tick = tokio::time::interval(DISPLAYS_TICK);
        let mut before = self.source.displays();
        loop {
            tick.tick().await;
            let now = self.source.displays();
            if now != before {
                before = now;
                self.changed();
            }
        }
    }

    /// Someone at the Mac has the turn as soon as they touch it, and only the viewer hands it back. While
    /// nobody watches there is nothing to pause.
    async fn pause_on_local_use(&self, uses: Option<fn() -> u32>) {
        let Some(uses) = uses else { return std::future::pending().await };
        let mut tick = tokio::time::interval(LOOK_TICK);
        let mut before = uses();
        loop {
            tick.tick().await;
            let now = uses();
            if now == std::mem::replace(&mut before, now) {
                continue;
            }
            let is_new = self.reins(|reins| {
                let is_new = reins.gate.is_agents_turn();
                if is_new {
                    reins.gate.pause(Instant::now());
                    reins.driver = Driver::Local;
                }
                is_new
            });
            if is_new {
                self.changed();
                eprintln!("Someone used this Mac. The agent is paused until the viewer hands back.");
            }
        }
    }
}

/// For the person at the Mac. Says nothing of what is asked, because the agent chose those words.
fn say_held(held: Option<(usize, Instant)>) {
    let Some((count, until)) = held else { return };
    let what = if count == 1 { "1 request is".into() } else { format!("{count} requests are") };
    let until = clock_time(SystemTime::now() + until.saturating_duration_since(Instant::now()));
    eprintln!(
        "{what} held until {until}, in case the paired device comes back. Without an answer, that is a no."
    );
}

/// As a clock on this Mac shows it.
fn clock_time(at: SystemTime) -> String {
    let seconds = at.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs() as libc::time_t;
    // SAFETY: `tm` is plain data, for which zeros are valid, and both pointers live through the call.
    let time = unsafe {
        let mut time: libc::tm = std::mem::zeroed();
        libc::localtime_r(&seconds, &mut time);
        time
    };
    format!("{:02}:{:02}:{:02}", time.tm_hour, time.tm_min, time.tm_sec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::{Purpose, Turn, Vendor};
    use crate::input::Injector;
    use objc2_core_graphics::{CGEvent, CGEventField};
    use std::sync::OnceLock;

    const HOME: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    fn pair(host: &Host) -> ViewerId {
        host.pair(&host.new_token().expect("the seat is free"), "iPhone", HOME).unwrap()
    }

    fn ask(host: &Host) -> (AskId, oneshot::Receiver<Verdict>) {
        let (tx, rx) = oneshot::channel();
        let call = ToolCall {
            vendor: Vendor::Claude,
            purpose: Purpose::Run,
            tool: "Bash".into(),
            input: "rm x".into(),
            cwd: "/".into(),
        };
        (host.ask(call, tx).expect("someone watches"), rx)
    }

    /// A Mac on which Ctrl-\ is pressed at the worst moment: when an event has been checked and is on
    /// its way. It wins if the locks let it.
    #[derive(Clone, Default)]
    struct Unlucky {
        host: Arc<OnceLock<Arc<Host>>>,
        seen: Arc<Mutex<Vec<&'static str>>>,
    }

    impl InputSink for Unlucky {
        fn send(&mut self, _: InputEvent, _: Option<Display>, _: &dyn Fn() -> bool) {
            let host = self.host.get().unwrap();
            let is_open = host.reins.try_lock().is_ok();
            if is_open {
                host.forget_all();
            }
            self.seen.lock().unwrap().push(if is_open { "input after the revoke" } else { "input" });
        }
        fn release_all(&mut self) {
            self.seen.lock().unwrap().push("release");
        }
    }

    impl Unlucky {
        fn mac(name: &str) -> (Arc<Host>, Self) {
            let sink = Self::default();
            let host = Arc::new(Host::for_test(name, Some(Box::new(sink.clone()))));
            assert!(sink.host.set(host.clone()).is_ok());
            (host, sink)
        }
        fn seen(&self) -> Vec<&'static str> {
            std::mem::take(&mut self.seen.lock().unwrap())
        }
    }

    const KEY: fn(&mut Viewing) = |viewing| viewing.input(InputEvent::Text { text: "x".into() }, None);

    #[test]
    fn input_in_flight_does_not_outlive_the_revoke() {
        let (host, mac) = Unlucky::mac("input");
        let viewer = pair(&host);
        host.as_viewer(viewer, KEY);
        assert!(mac.seen().is_empty(), "it is the agent's turn");
        host.as_viewer(viewer, |viewing| viewing.take_over());
        host.as_viewer(viewer, KEY);
        assert_eq!(mac.seen(), ["input"], "the revoke cannot come between check and effect");
        host.forget_all();
        assert_eq!(mac.seen(), ["release"], "no key stays down");
        assert_eq!(host.as_viewer(viewer, KEY), None);
        assert!(mac.seen().is_empty());
    }

    /// Ctrl-\ comes from another thread at the fifth event of a paste of 2,000.
    #[test]
    fn a_long_paste_does_not_hold_up_the_revoke() {
        let shared = Arc::new(OnceLock::<Arc<Host>>::new());
        let (tx, typed) = std::sync::mpsc::channel();
        let (revoking, revoked) = std::sync::mpsc::channel();
        let (mac, mut count) = (shared.clone(), 0);
        let post = move |event: &CGEvent| {
            let key = CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode);
            tx.send((key, CGEvent::r#type(Some(event)))).unwrap();
            count += 1;
            if count == 5 {
                let host = mac.get().unwrap().clone();
                let revoke = std::thread::spawn({
                    let host = host.clone();
                    move || host.forget_all()
                });
                // The signal comes at once, or not before the paste has ended.
                let limit = Instant::now() + Duration::from_secs(2);
                while host.is_present(1) && Instant::now() < limit {
                    std::thread::yield_now();
                }
                assert!(!revoke.is_finished(), "the locks are held here");
                revoking.send(revoke).unwrap();
            }
        };
        let sink = Injector::new(post);
        let host = Arc::new(Host::for_test("paste", Some(Box::new(sink))));
        assert!(shared.set(host.clone()).is_ok());
        let viewer = pair(&host);
        assert_eq!(viewer, 1);
        host.as_viewer(viewer, |viewing| {
            viewing.take_over();
            viewing.input(InputEvent::Key { code: "ShiftLeft".into(), down: true }, None);
            viewing.input(InputEvent::Text { text: "x".repeat(20_000) }, None);
        });
        revoked.recv().unwrap().join().unwrap();
        let events: Vec<_> = typed.try_iter().collect();
        assert_eq!(events.len(), 6, "Shift, two pieces, and Shift let go");
        const SHIFT: i64 = 56;
        assert_eq!((events[0].0, events[5].0), (SHIFT, SHIFT));
        assert!(host.as_viewer(viewer, |_| ()).is_none());

        host.leave(true);
        let next = pair(&host);
        host.as_viewer(next, |viewing| viewing.take_over());
        host.as_viewer(next, KEY);
        assert_eq!(typed.try_iter().count(), 2, "the next viewer can type");
    }

    #[tokio::test]
    async fn leaving_and_coming_back_does_not_get_around_a_pending_revoke() {
        let (host, mac) = Unlucky::mac("pending-return");
        let old = pair(&host);
        host.as_viewer(old, |viewing| viewing.take_over());
        let (_, secret) = host.seated().unwrap();
        host.request_revoke();
        host.leave(true);
        let back = host.come_back(&secret, Some(HOME)).await.unwrap();
        assert!(!host.is_present(back) && host.status(back).is_none());
        assert_eq!(host.as_viewer(back, KEY), None);
        host.complete_revoke(Seat::forget_all);
        assert!(!host.is_present(back));
        host.leave(true);
        assert_eq!(host.come_back(&secret, Some(HOME)).await, Err(Arrival::Unknown));
        assert!(mac.seen().iter().all(|seen| *seen == "release"));
        assert!(host.is_present(pair(&host)), "and then it is over");
    }

    #[test]
    fn stop_and_a_click_do_nothing_while_a_revoke_is_pending() {
        let (host, mac) = Unlucky::mac("pending-stop");
        let viewer = pair(&host);
        host.as_viewer(viewer, |viewing| viewing.take_over());
        let (device, _) = host.seated().unwrap();
        host.request_revoke();
        assert_eq!(host.as_viewer(viewer, KEY), None);
        assert_eq!(host.as_viewer(viewer, |viewing| viewing.stop()), None);
        assert_eq!(host.as_viewer(viewer, |viewing| viewing.forget(device)), None);
        assert!(!host.is_stopped() && host.status(viewer).is_none());
        assert_eq!(mac.seen(), ["release"]);
    }

    #[test]
    fn an_allow_does_not_pass_the_last_check_while_a_revoke_is_pending() {
        let host = Host::for_test("pending-allow", None);
        let viewer = pair(&host);
        let (id, _verdict) = ask(&host);
        host.as_viewer(viewer, |viewing| viewing.decide(id, true));
        host.request_revoke();
        assert!(matches!(host.deliver(id), Verdict::Deny(_)));
    }

    /// With a second press of Ctrl-\ that the first one does not finish.
    #[test]
    fn whoever_pairs_while_a_revoke_is_pending_may_do_nothing() {
        let host = Host::for_test("pending-pair", None);
        host.request_revoke();
        host.request_revoke();
        let first = pair(&host);
        assert!(!host.is_present(first));
        assert_eq!(host.as_viewer(first, |viewing| viewing.stop()), None);
        host.complete_revoke(Seat::forget_all);
        host.leave(true);

        let second = pair(&host);
        assert!(!host.is_present(second), "one more is pending");
        assert!(host.status(second).is_none());
        host.complete_revoke(Seat::forget_all);
        host.leave(true);
        assert!(!host.is_stopped() && host.is_present(pair(&host)));
    }

    #[test]
    fn handing_back_lets_go_and_drops_what_comes_after() {
        let (host, mac) = Unlucky::mac("hand-back");
        let viewer = pair(&host);
        host.as_viewer(viewer, |viewing| viewing.take_over());
        host.as_viewer(viewer, KEY);
        host.as_viewer(viewer, |viewing| viewing.hand_back());
        host.as_viewer(viewer, KEY);
        assert_eq!(mac.seen(), ["input", "release"]);
        host.as_viewer(viewer, |viewing| viewing.take_over());
        host.as_viewer(viewer, |viewing| viewing.stop());
        assert_eq!(mac.seen(), ["release"]);
    }

    #[test]
    fn a_viewer_that_forgets_itself_has_let_go() {
        let (host, mac) = Unlucky::mac("itself");
        let viewer = pair(&host);
        let (device, _) = host.seated().unwrap();
        host.as_viewer(viewer, |viewing| viewing.take_over());
        assert_eq!(host.as_viewer(viewer, |viewing| viewing.forget(device)), Some(false));
        assert_eq!(host.as_viewer(viewer, KEY), None);
        assert_eq!(mac.seen(), ["release"]);
    }

    #[tokio::test]
    async fn a_device_that_comes_back_finds_the_pause_but_has_to_take_control_again() {
        let (host, mac) = Unlucky::mac("again");
        let viewer = pair(&host);
        host.as_viewer(viewer, |viewing| viewing.take_over());
        assert!(host.status(viewer).unwrap().1.has_control);
        let (_, secret) = host.seated().unwrap();
        host.leave(true);
        let back = host.come_back(&secret, Some(HOME)).await.unwrap();
        let (status, hands) = host.status(back).unwrap();
        assert_eq!((status.turn, hands.has_control), (Turn::Human, false));
        host.as_viewer(back, KEY);
        assert_eq!(mac.seen(), ["release"]);
        host.as_viewer(back, |viewing| viewing.take_over());
        host.as_viewer(back, KEY);
        assert_eq!(mac.seen(), ["input"]);
    }

    #[test]
    fn a_device_that_cannot_come_back_leaves_nothing_waiting() {
        let host = Host::for_test("no-way-back", None);
        pair(&host);
        let (_, mut verdict) = ask(&host);
        host.leave(false);
        assert!(matches!(verdict.try_recv(), Ok(Verdict::Deny(_))));
    }

    /// Ctrl-\ is pressed, and waits for the locks while the phone leaves, or after it has left.
    #[test]
    fn nothing_is_held_for_a_device_that_is_being_forgotten() {
        for is_pending in [true, false] {
            let host = Host::for_test("held-revoke", None);
            pair(&host);
            let (_, mut verdict) = ask(&host);
            if is_pending {
                host.request_revoke();
                host.leave(true);
            } else {
                host.leave(true);
                assert!(verdict.try_recv().is_err(), "it is held");
                host.forget_all();
            }
            assert!(matches!(verdict.try_recv(), Ok(Verdict::Deny(_))));
        }
    }

    #[test]
    fn a_viewer_that_left_has_let_go() {
        let (host, mac) = Unlucky::mac("left");
        let viewer = pair(&host);
        host.as_viewer(viewer, |viewing| viewing.take_over());
        host.leave(true);
        assert_eq!(host.as_viewer(viewer, KEY), None);
        assert_eq!(mac.seen(), ["release"]);
    }

    #[test]
    fn a_connection_from_before_neither_acts_for_the_next_viewer_nor_lets_go_of_its_keys() {
        let (host, mac) = Unlucky::mac("successor");
        let old = pair(&host);
        host.as_viewer(old, |viewing| viewing.take_over());
        host.forget_all();
        host.leave(true);
        let new = pair(&host);
        host.as_viewer(new, |viewing| viewing.take_over());
        host.as_viewer(new, KEY);
        assert_eq!(mac.seen(), ["release", "input"], "the old keys are up");
        let late: [fn(&mut Viewing); 7] = [
            KEY,
            |viewing| viewing.stop(),
            |viewing| viewing.hand_back(),
            |viewing| viewing.take_over(),
            |viewing| viewing.decide(1, false),
            |viewing| {
                viewing.forget(2);
            },
            |viewing| viewing.confirm(),
        ];
        for act in late {
            assert_eq!(host.as_viewer(old, act), None);
        }
        assert!(host.status(old).is_none());
        assert!(mac.seen().is_empty() && !host.is_stopped());
        assert!(host.as_viewer(new, |viewing| viewing.devices().len() == 1).unwrap());
    }

    /// No link is valid while someone has the seat, but should one ever be, it survives.
    #[test]
    fn a_token_is_not_spent_while_the_seat_is_taken() {
        let host = Host::for_test("busy", None);
        pair(&host);
        assert_eq!(host.new_token(), None);
        let token = host.pairing.renew();
        assert!(host.pair(&token, "iPad", HOME).is_err());
        host.leave(true);
        assert!(host.pair(&token, "iPad", HOME).is_ok());
    }

    #[test]
    fn a_stop_in_flight_does_not_outlive_the_revoke() {
        let host = Host::for_test("stop", None);
        let viewer = pair(&host);
        host.forget_all();
        assert_eq!(host.as_viewer(viewer, |viewing| viewing.stop()), None);
        assert!(!host.is_stopped());
        host.leave(true);
        assert_eq!(host.as_viewer(pair(&host), |viewing| viewing.stop()), Some(()));
        assert!(host.is_stopped());
    }

    /// The hook has its allow and is about to have it delivered.
    #[test]
    fn an_allow_does_not_pass_the_last_check_after_the_revoke() {
        let host = Host::for_test("allow", None);
        let viewer = pair(&host);
        let (id, _answer) = ask(&host);
        host.as_viewer(viewer, |viewing| viewing.decide(id, true));
        host.request_revoke();
        host.complete_revoke(|seat| {
            seat.forget_all();
            assert!(host.reins.try_lock().is_err(), "a delivery could slip in here");
        });
        assert!(matches!(host.deliver(id), Verdict::Deny(_)));
    }

    /// What a viewer's clicks become on a Mac whose displays change.
    #[cfg(debug_assertions)]
    mod displays {
        use super::*;
        use crate::input::Button;

        const MAIN: Display =
            Display { id: 1, is_built_in: true, width: 1512.0, height: 982.0, origin: (0.0, 0.0) };
        const LEFT: Display =
            Display { id: 2, is_built_in: false, width: 1920.0, height: 1080.0, origin: (-1920.0, -100.0) };

        fn mac(
            name: &str,
            displays: fn() -> Vec<Display>,
        ) -> (Host, ViewerId, impl Fn() -> Vec<(u32, f64, f64)>) {
            let (tx, posted) = std::sync::mpsc::channel();
            let post = move |event: &CGEvent| {
                let at = CGEvent::location(Some(event));
                tx.send((CGEvent::r#type(Some(event)).0, at.x, at.y)).unwrap();
            };
            let sink = Box::new(Injector::new(post));
            let host = Host::for_test_on(Source::PatternOn(displays), name, Some(sink));
            let viewer = pair(&host);
            host.as_viewer(viewer, |viewing| viewing.take_over());
            (host, viewer, move || posted.try_iter().collect())
        }

        fn show(host: &Host, viewer: ViewerId, number: u32, display: Display) {
            let picture = Picture { number, display: Some(display) };
            host.as_viewer(viewer, |viewing| viewing.show(Some(picture))).unwrap();
        }

        fn press(host: &Host, viewer: ViewerId, picture: Option<u32>) {
            let at = (0.5, 0.5).try_into().unwrap();
            let event = InputEvent::Button { at, button: Button::Left, down: true, clicks: 1 };
            host.as_viewer(viewer, |viewing| viewing.input(event, picture)).unwrap();
        }

        const DOWN: u32 = 1;
        const UP: u32 = 2;

        #[test]
        fn a_drag_ends_on_the_display_where_it_was_and_nothing_late_lands_on_the_next() {
            let (host, viewer, posted) = mac("switch", || vec![MAIN, LEFT]);
            press(&host, viewer, None);
            assert_eq!(posted(), [], "no picture, no place");
            show(&host, viewer, 1, MAIN);
            press(&host, viewer, Some(1));
            show(&host, viewer, 2, LEFT);
            assert_eq!(posted(), [(DOWN, 756.0, 491.0), (UP, 756.0, 491.0)]);
            press(&host, viewer, Some(1));
            press(&host, viewer, None);
            assert_eq!(posted(), []);
            press(&host, viewer, Some(2));
            assert_eq!(posted(), [(DOWN, -960.0, 440.0)]);
        }

        #[test]
        fn a_click_follows_a_display_that_was_moved_but_not_one_that_changed_its_size_or_is_gone() {
            static LEFT_NOW: Mutex<Option<Display>> = Mutex::new(Some(LEFT));
            let set = |display| *LEFT_NOW.lock().unwrap() = display;
            let (host, viewer, posted) =
                mac("unplug", || [Some(MAIN), *LEFT_NOW.lock().unwrap()].into_iter().flatten().collect());
            show(&host, viewer, 1, LEFT);
            set(Some(Display { origin: (1512.0, 0.0), ..LEFT }));
            press(&host, viewer, Some(1));
            assert_eq!(posted(), [(DOWN, 2472.0, 540.0)]);
            for other in [
                None,
                Some(Display { width: 1080.0, height: 1920.0, ..LEFT }),
                Some(Display { id: 3, ..LEFT }),
            ] {
                set(other);
                press(&host, viewer, Some(1));
                assert_eq!(posted(), [], "{other:?}");
            }
        }

        /// Both pages count from 1.
        #[test]
        fn the_next_viewer_does_not_click_on_the_picture_of_the_one_before() {
            let (host, viewer, posted) = mac("next", || vec![MAIN]);
            show(&host, viewer, 1, MAIN);
            host.leave(true);
            let next = pair(&host);
            host.as_viewer(next, |viewing| viewing.take_over());
            press(&host, next, Some(1));
            assert_eq!(posted(), []);
        }
    }
}
