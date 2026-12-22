//! The host process: owns the gate and connects the viewer and agent channels to it.

use std::cell::Cell;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::time::timeout;

use crate::auth::{Authority, DeviceId, DeviceStatus, Devices, Pairing};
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
    pub(crate) devices: Devices,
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

/// One viewer at a time.
#[derive(Default)]
struct Seat {
    taken_by: Option<DeviceId>,
    /// The same device is back on a new connection, before we noticed that the old one is dead.
    wanted_back: bool,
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
    /// Runs until the viewer presses Stop. `on_link` receives each new pairing link; there is one
    /// at the start and one after every viewer that leaves.
    pub async fn run(config: Config, on_link: impl Fn(&str) + Send + Sync + 'static) -> Result<()> {
        Authority::private(config.listen)?;
        let http = TcpListener::bind(config.listen)
            .await
            .with_context(|| format!("listening on {}", config.listen))?;
        let agents = agent::listen(&config.socket).await?;
        let host = Arc::new(Self {
            gate: Mutex::new(Gate::new(config.patience)),
            changes: watch::Sender::new(0),
            stopped: watch::Sender::new(false),
            launchers: watch::Sender::default(),
            control: config.control.map(Mutex::new),
            seat: watch::Sender::default(),
            pairing: Pairing::default(),
            devices: Devices::default(),
            log: Log::open(&config.socket.with_file_name("actions.jsonl"))?,
            authority: Authority::private(http.local_addr()?)?,
            source: config.source,
        });

        let result = tokio::select! {
            result = viewer::serve(http, host.clone(), Arc::new(on_link)) => result,
            result = agent::serve(agents, host.clone()) => result,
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

    /// Takes the viewer's seat. A device replaces its own earlier connection, never another device's.
    pub(crate) async fn sit(&self, device: DeviceId) -> bool {
        let mut seat = self.seat.subscribe();
        loop {
            let mut found = None;
            self.seat.send_modify(|seat| {
                found = seat.taken_by;
                match found {
                    None => *seat = Seat { taken_by: Some(device), wanted_back: false },
                    Some(sitting) => seat.wanted_back |= sitting == device,
                }
            });
            match found {
                None => return true,
                Some(sitting) if sitting != device => return false,
                Some(_) => drop(seat.wait_for(|seat| seat.taken_by.is_none()).await),
            }
        }
    }

    pub(crate) fn watching(&self) -> Option<DeviceStatus> {
        let device = self.seat.borrow().taken_by?;
        self.devices.list().into_iter().find(|known| known.id == device)
    }

    pub(crate) fn stand_up(&self) {
        self.seat.send_replace(Seat::default());
    }

    pub(crate) async fn wanted_back(&self) {
        let _ = self.seat.subscribe().wait_for(|seat| seat.wanted_back).await;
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
