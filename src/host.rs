//! The host process: owns the gate and connects the viewer and agent channels to it.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::auth::{Authority, Pairing};
use crate::gate::Gate;
use crate::input::InputSink;
use crate::media::Source;
use crate::{agent, viewer};

const EXPIRY_TICK: Duration = Duration::from_millis(250);
/// Lets the last messages reach the viewer and the launcher before the process exits.
const FAREWELL: Duration = Duration::from_millis(500);

pub struct Config {
    pub listen: SocketAddr,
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
    pub(crate) control: Option<Mutex<Box<dyn InputSink>>>,
    pub(crate) pairing: Pairing,
    pub(crate) authority: Authority,
    pub(crate) source: Source,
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
            control: config.control.map(Mutex::new),
            pairing: Pairing::default(),
            authority: Authority::private(http.local_addr()?)?,
            source: config.source,
        });

        let result = tokio::select! {
            result = viewer::serve(http, host.clone(), Arc::new(on_link)) => result,
            result = agent::serve(agents, host.clone()) => result,
            () = host.expire_asks() => Ok(()),
            () = async { host.stopped().await; tokio::time::sleep(FAREWELL).await } => Ok(()),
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
