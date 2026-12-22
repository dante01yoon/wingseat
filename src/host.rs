//! The host process: owns the gate and connects the viewer and agent channels to it.

use std::cell::Cell;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;
use tokio::time::timeout;

use crate::auth::{Arrival, Authority, DeviceStatus, Pairing, Seat};
use crate::gate::Gate;
use crate::input::InputSink;
use crate::log::Log;
use crate::media::Source;
use crate::{agent, viewer};

const EXPIRY_TICK: Duration = Duration::from_millis(250);
/// Longer than a launcher takes to insist.
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(6);
/// Lets the last messages reach the viewer and the launcher before the process exits.
const FAREWELL: Duration = Duration::from_millis(500);

pub struct Config {
    pub listen: SocketAddr,
    /// The action log is kept next to it.
    pub socket: PathBuf,
    /// How long an approval waits before it is denied.
    pub patience: Duration,
    pub source: Source,
    /// `None` is view-only: there is then nothing in the process that could inject input.
    pub control: Option<Box<dyn InputSink>>,
}

pub struct Host {
    gate: Mutex<Gate>,
    /// Bumped whenever the gate may have changed. Readers take a fresh snapshot.
    changes: watch::Sender<u64>,
    stopped: watch::Sender<bool>,
    launchers: watch::Sender<Launchers>,
    pub(crate) control: Option<Mutex<Box<dyn InputSink>>>,
    seat: watch::Sender<Seat>,
    pub(crate) pairing: Pairing,
    pub(crate) log: Log,
    pub(crate) authority: Authority,
    pub(crate) source: Source,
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
            gate: Mutex::new(Gate::new(patience)),
            changes: watch::Sender::new(0),
            stopped: watch::Sender::new(false),
            launchers: watch::Sender::default(),
            control: control.map(Mutex::new),
            seat: watch::Sender::default(),
            pairing: Pairing::default(),
            log,
            authority: Authority::private(address)?,
            source,
        })
    }

    /// A host without its servers.
    #[cfg(test)]
    pub(crate) fn for_test(log: Log) -> Self {
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        Self::new(Duration::from_secs(60), None, log, address, Source::TestPattern).unwrap()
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
            result = host.forget_on_quit() => result,
            () = host.expire_asks() => Ok(()),
            () = async { host.shutdown().await; tokio::time::sleep(FAREWELL).await } => Ok(()),
        };
        let _ = std::fs::remove_file(&config.socket);
        result
    }

    /// The only way to touch the gate. Whoever watches [`changes`](Self::changes) is told.
    pub(crate) fn gate<T>(&self, action: impl FnOnce(&mut Gate) -> T) -> T {
        let result = action(&mut self.gate.lock().unwrap());
        self.changes.send_modify(|version| *version += 1);
        result
    }

    pub(crate) fn status(&self) -> Option<crate::gate::Status> {
        self.gate.lock().unwrap().status(Instant::now())
    }

    pub(crate) fn is_humans_turn(&self) -> bool {
        self.gate.lock().unwrap().is_humans_turn()
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// The only way to change the seat: under its lock, and waking whoever waits for it.
    pub(crate) fn seat<T>(&self, action: impl FnOnce(&mut Seat) -> T) -> T {
        let mut result = None;
        self.seat.send_modify(|seat| result = Some(action(seat)));
        result.expect("send_modify calls its argument")
    }

    /// Lets a known device sit down. It replaces its own earlier connection, never another device's.
    /// Its secret is checked anew at the moment it gets the seat.
    pub(crate) async fn come_back(&self, secret: &str, from: Option<IpAddr>) -> Arrival {
        let mut seat = self.seat.subscribe();
        loop {
            match self.seat(|seat| seat.come_back(secret, from, Instant::now())) {
                Arrival::Wait => drop(seat.wait_for(|seat| !seat.is_taken()).await),
                arrival => return arrival,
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

    /// Forgets devices. If the viewer is one of them, what is waiting is denied here, before its
    /// connection has noticed.
    pub(crate) fn revoke(&self, forget: impl FnOnce(&mut Seat)) {
        self.seat(forget);
        if self.seat.borrow().is_revoked() {
            self.gate(Gate::viewer_lost);
        }
    }

    /// Ctrl-\ in the host's terminal. Reading keys instead would suspend a host in the background.
    async fn forget_on_quit(&self) -> Result<()> {
        let mut quit = signal(SignalKind::quit())?;
        while quit.recv().await.is_some() {
            self.revoke(Seat::forget_all);
            eprintln!("All devices are forgotten. Only a new link lets one in.");
        }
        Ok(())
    }

    /// Denies whatever is waiting, tells the launcher to stop the agent, and ends the host.
    pub(crate) fn stop(&self) {
        self.gate(Gate::stop);
        self.stopped.send_replace(true);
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
        Launcher { host: self, clean: Cell::new(false) }
    }

    async fn expire_asks(&self) {
        let mut tick = tokio::time::interval(EXPIRY_TICK);
        loop {
            tick.tick().await;
            if self.gate.lock().unwrap().expire(Instant::now()) {
                self.changes.send_modify(|version| *version += 1);
            }
        }
    }
}
