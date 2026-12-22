//! The approval gate: every safety decision, with no I/O and no clock of its own.
//!
//! An ask holds the only sender for its verdict. Whatever drops an ask (viewer lost, session
//! stopped, host crashed) closes that channel, and the agent side reads a closed channel as a
//! denial. Failing closed is therefore the default. Only [`Gate::decide`] can produce an allow, and
//! only [`Gate::deliver`] can hand it over.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::card::Card;

/// Whose agent is asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Vendor {
    Claude,
    Codex,
}

impl Vendor {
    /// Tools that only read or plan. Every other tool, including any we have never heard of, asks.
    /// Codex reads files with shell commands, so it has fewer of these and asks more often.
    fn routine_tools(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &["Read", "Glob", "Grep", "TodoWrite"],
            Self::Codex => &["view_image", "clockcurr_time", "clocksleep", "get_goal", "list_agent_models"],
        }
    }
}

/// What an agent wants to do with a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Run,
    /// Codex wants more than its own sandbox or rules give this call.
    Escalate,
}

/// What one viewer can be asked at a time. All of it is sent to the page on every change.
const MAX_ASKS: usize = 32;
const MAX_WAITING_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A human allowed this one call.
    Allow,
    /// Not ours to judge. The agent's own permission rules still apply.
    Pass,
    Deny(&'static str),
}

impl Verdict {
    /// Whether somebody pressed a button for this, rather than a clock or a lost connection.
    pub fn is_the_humans(&self) -> bool {
        matches!(self, Self::Allow) || *self == REFUSED
    }
}

pub const NO_VIEWER: Verdict =
    Verdict::Deny("No one is watching this session, so the action was not approved.");
const REFUSED: Verdict = Verdict::Deny("The human denied this action.");
const TIMED_OUT: Verdict = Verdict::Deny("Nobody answered in time, so the action was not approved.");
const VIEWER_LOST: Verdict = Verdict::Deny("The viewer disconnected, so the action was not approved.");
const TOO_MANY: Verdict = Verdict::Deny("Too much is waiting for approval already.");
const TOO_LATE: Verdict = Verdict::Deny("The approval was withdrawn before the action started.");
const STOPPED: Verdict = Verdict::Deny("The human stopped this session.");

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub vendor: Vendor,
    pub purpose: Purpose,
    pub tool: String,
    pub input: Value,
    pub cwd: String,
}

pub type AskId = u64;

/// One stay of one viewer. A connection that has been replaced or revoked holds an old one.
pub type ViewerId = u64;

/// Who may act right now. One value, so "the human is typing while the agent runs" cannot exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Turn {
    Agent,
    Human,
}

enum State {
    /// Everything is denied. A pause outlives the viewer, who may only have lost the network.
    Unwatched {
        next_turn: Turn,
    },
    /// Asks live in here because without a viewer there is nobody to answer them.
    Watched {
        turn: Turn,
        asks: BTreeMap<AskId, Ask>,
        /// Allowed, but not yet handed to the hook. Taking over or stopping still revokes these.
        allowed: BTreeSet<AskId>,
    },
    Stopped,
}

struct Ask {
    call: ToolCall,
    bytes: usize,
    deadline: Instant,
    verdict: oneshot::Sender<Verdict>,
}

impl Ask {
    fn answer(self, verdict: Verdict) {
        // The hook may have hung up already. Then nothing is waiting to run.
        let _ = self.verdict.send(verdict);
    }
}

pub struct Gate {
    state: State,
    next_id: AskId,
    /// The present or latest viewer. Never reused.
    viewer: ViewerId,
    patience: Duration,
}

/// What the viewer sees.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub turn: Turn,
    pub asks: Vec<AskStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AskStatus {
    pub id: AskId,
    pub vendor: Vendor,
    pub purpose: Purpose,
    pub tool: String,
    pub cwd: String,
    #[serde(flatten)]
    pub card: Card,
    pub expires_in_ms: u64,
}

impl Gate {
    /// `patience` is how long an ask waits for a human before it is denied.
    pub fn new(patience: Duration) -> Self {
        Self { state: State::Unwatched { next_turn: Turn::Agent }, next_id: 1, viewer: 0, patience }
    }

    /// An agent wants to run a tool. Returns the id of the ask if it has to wait.
    pub fn ask(&mut self, call: ToolCall, verdict: oneshot::Sender<Verdict>, now: Instant) -> Option<AskId> {
        let bytes = call.tool.len() + call.cwd.len() + call.input.to_string().len();
        let ask = Ask { call, bytes, deadline: now + self.patience, verdict };
        match &mut self.state {
            State::Unwatched { .. } => ask.answer(NO_VIEWER),
            State::Stopped => ask.answer(STOPPED),
            State::Watched { turn: Turn::Agent, .. } if is_routine(&ask.call) => ask.answer(Verdict::Pass),
            State::Watched { asks, .. }
                if asks.len() >= MAX_ASKS
                    || asks.values().map(|ask| ask.bytes).sum::<usize>() + bytes > MAX_WAITING_BYTES =>
            {
                ask.answer(TOO_MANY)
            }
            State::Watched { asks, .. } => {
                let id = self.next_id;
                self.next_id += 1;
                asks.insert(id, ask);
                return Some(id);
            }
        }
        None
    }

    /// The agent gave up waiting.
    pub fn withdraw(&mut self, id: AskId) {
        if let State::Watched { asks, allowed, .. } = &mut self.state {
            asks.remove(&id);
            allowed.remove(&id);
        }
    }

    /// Call this right before giving the hook its allow. The answer may have crossed with a
    /// takeover, a stop or a lost viewer, and then it is no longer an allow.
    pub fn deliver(&mut self, id: AskId) -> Verdict {
        match &mut self.state {
            State::Watched { allowed, .. } => {
                if allowed.remove(&id) {
                    Verdict::Allow
                } else {
                    TOO_LATE
                }
            }
            State::Unwatched { .. } => TOO_LATE,
            State::Stopped => STOPPED,
        }
    }

    /// The human answered. An allow counts once it is [delivered](Self::deliver). Stale ids are
    /// ignored, and nothing is allowed while the agent is paused.
    pub fn decide(&mut self, id: AskId, allow: bool, now: Instant) {
        self.expire(now);
        let State::Watched { turn, asks, allowed } = &mut self.state else { return };
        if allow && *turn == Turn::Human {
            return;
        }
        if let Some(ask) = asks.remove(&id) {
            if allow {
                allowed.insert(id);
            }
            ask.answer(if allow { Verdict::Allow } else { REFUSED });
        }
    }

    /// Denies every ask nobody answered in time. While the human has the turn asks are parked, not
    /// ignored, so their clock restarts in [`hand_back`](Self::hand_back). Returns whether any expired.
    pub fn expire(&mut self, now: Instant) -> bool {
        let State::Watched { turn: Turn::Agent, asks, .. } = &mut self.state else { return false };
        let before = asks.len();
        for (_, ask) in asks.extract_if(.., |_, ask| ask.deadline <= now) {
            ask.answer(TIMED_OUT);
        }
        asks.len() < before
    }

    /// Returns who the viewer is from now on.
    pub fn viewer_paired(&mut self) -> ViewerId {
        if let State::Unwatched { next_turn: turn } = self.state {
            self.viewer += 1;
            self.state = State::Watched { turn, asks: BTreeMap::new(), allowed: BTreeSet::new() };
        }
        self.viewer
    }

    pub fn is_watched_by(&self, viewer: ViewerId) -> bool {
        matches!(self.state, State::Watched { .. }) && self.viewer == viewer
    }

    pub fn viewer_lost(&mut self) {
        if let State::Watched { turn, .. } = self.state {
            self.end(State::Unwatched { next_turn: turn }, VIEWER_LOST);
        }
    }

    /// Terminal: nothing leaves [`State::Stopped`].
    pub fn stop(&mut self) {
        self.end(State::Stopped, STOPPED);
    }

    /// Pauses the agent: from here every tool call waits, routine ones too. Revives no late ask.
    pub fn take_over(&mut self, now: Instant) {
        self.expire(now);
        if let State::Watched { turn, allowed, .. } = &mut self.state {
            *turn = Turn::Human;
            allowed.clear();
        }
    }

    pub fn hand_back(&mut self, now: Instant) {
        let State::Watched { turn, asks, .. } = &mut self.state else { return };
        if *turn == Turn::Agent {
            return;
        }
        *turn = Turn::Agent;
        for (_, ask) in asks.extract_if(.., |_, ask| is_routine(&ask.call)) {
            ask.answer(Verdict::Pass);
        }
        for ask in asks.values_mut() {
            ask.deadline = now + self.patience;
        }
    }

    pub fn is_humans_turn(&self) -> bool {
        matches!(self.state, State::Watched { turn: Turn::Human, .. })
    }

    /// `None` when there is no viewer to show it to.
    pub fn status(&self, now: Instant) -> Option<Status> {
        let State::Watched { turn, asks, .. } = &self.state else { return None };
        let asks = asks.iter().map(|(&id, ask)| AskStatus {
            id,
            vendor: ask.call.vendor,
            purpose: ask.call.purpose,
            tool: ask.call.tool.clone(),
            cwd: ask.call.cwd.clone(),
            card: Card::of(&ask.call),
            expires_in_ms: ask.deadline.saturating_duration_since(now).as_millis() as u64,
        });
        Some(Status { turn: *turn, asks: asks.collect() })
    }

    fn end(&mut self, next: State, verdict: Verdict) {
        if let State::Watched { asks, .. } = std::mem::replace(&mut self.state, next) {
            for ask in asks.into_values() {
                ask.answer(verdict);
            }
        }
    }
}

fn is_routine(call: &ToolCall) -> bool {
    call.purpose == Purpose::Run && call.vendor.routine_tools().contains(&call.tool.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot::error::TryRecvError;

    const PATIENCE: Duration = Duration::from_secs(120);

    struct Bench {
        gate: Gate,
        now: Instant,
    }

    impl Bench {
        fn watched() -> Self {
            let mut gate = Gate::new(PATIENCE);
            gate.viewer_paired();
            Self { gate, now: Instant::now() }
        }

        fn ask(&mut self, tool: &str) -> (Option<AskId>, oneshot::Receiver<Verdict>) {
            self.ask_as(Vendor::Claude, Purpose::Run, tool)
        }

        fn ask_as(
            &mut self,
            vendor: Vendor,
            purpose: Purpose,
            tool: &str,
        ) -> (Option<AskId>, oneshot::Receiver<Verdict>) {
            let (tx, rx) = oneshot::channel();
            let call = ToolCall { vendor, purpose, tool: tool.into(), input: Value::Null, cwd: "/".into() };
            (self.gate.ask(call, tx, self.now), rx)
        }

        fn risky(&mut self) -> (AskId, oneshot::Receiver<Verdict>) {
            let (id, rx) = self.ask("Bash");
            (id.expect("a risky call waits"), rx)
        }
    }

    fn is_waiting(rx: &mut oneshot::Receiver<Verdict>) -> bool {
        rx.try_recv() == Err(TryRecvError::Empty)
    }

    #[test]
    fn allow_and_deny_reach_only_the_ask_they_name() {
        let mut b = Bench::watched();
        let (first, mut first_rx) = b.risky();
        let (second, mut second_rx) = b.risky();
        b.gate.decide(second, false, b.now);
        assert!(is_waiting(&mut first_rx));
        assert_eq!(second_rx.try_recv(), Ok(REFUSED));
        b.gate.decide(first, true, b.now);
        assert_eq!(first_rx.try_recv(), Ok(Verdict::Allow));
    }

    #[test]
    fn unknown_tools_wait_and_reads_pass() {
        let mut b = Bench::watched();
        assert_eq!(b.ask("Read").1.try_recv(), Ok(Verdict::Pass));
        assert!(b.ask("mcp__anything__at_all").0.is_some());
        assert!(b.ask("read").0.is_some(), "names are matched exactly");
        assert!(b.ask_as(Vendor::Codex, Purpose::Run, "Read").0.is_some(), "Codex has no such tool");
        assert_eq!(b.ask_as(Vendor::Codex, Purpose::Run, "view_image").1.try_recv(), Ok(Verdict::Pass));
        assert!(b.ask_as(Vendor::Codex, Purpose::Escalate, "view_image").0.is_some());
    }

    #[test]
    fn silence_is_a_denial_and_a_late_allow_changes_nothing() {
        let mut b = Bench::watched();
        let (_, mut ticked) = b.risky();
        b.now += PATIENCE;
        b.gate.expire(b.now);
        assert_eq!(ticked.try_recv(), Ok(TIMED_OUT));

        // Even if the expiry tick has not run yet.
        let (id, mut late) = b.risky();
        b.gate.decide(id, true, b.now + PATIENCE);
        assert_eq!(late.try_recv(), Ok(TIMED_OUT));
    }

    #[test]
    fn without_a_viewer_everything_is_denied() {
        let mut b = Bench { gate: Gate::new(PATIENCE), now: Instant::now() };
        assert_eq!(b.ask("Bash").1.try_recv(), Ok(NO_VIEWER));
        assert_eq!(b.ask("Read").1.try_recv(), Ok(NO_VIEWER));
    }

    #[test]
    fn losing_the_viewer_denies_and_the_next_viewer_cannot_revive_the_ask() {
        let mut b = Bench::watched();
        let (id, mut rx) = b.risky();
        b.gate.viewer_lost();
        assert_eq!(rx.try_recv(), Ok(VIEWER_LOST));
        b.gate.viewer_paired();
        let (fresh, mut fresh_rx) = b.risky();
        assert_ne!(id, fresh);
        b.gate.decide(id, true, b.now);
        assert!(is_waiting(&mut fresh_rx));
    }

    #[test]
    fn a_pause_outlives_a_lost_viewer() {
        let mut b = Bench::watched();
        b.gate.take_over(b.now);
        b.gate.viewer_lost();
        assert_eq!(b.ask("Read").1.try_recv(), Ok(NO_VIEWER));
        b.gate.viewer_paired();
        assert!(b.ask("Read").0.is_some(), "still paused");
    }

    #[test]
    fn dropping_the_gate_never_reads_as_allow() {
        let mut b = Bench::watched();
        let (_, mut rx) = b.risky();
        drop(b);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
    }

    #[test]
    fn the_humans_turn_holds_every_call_and_blocks_allow() {
        let mut b = Bench::watched();
        let (risky, mut risky_rx) = b.risky();
        b.gate.take_over(b.now);
        let (_, mut read_rx) = b.ask("Read");
        b.gate.decide(risky, true, b.now);
        b.gate.expire(b.now + PATIENCE * 2);
        assert!(is_waiting(&mut risky_rx) && is_waiting(&mut read_rx));

        b.now += PATIENCE * 2;
        b.gate.hand_back(b.now);
        assert_eq!(read_rx.try_recv(), Ok(Verdict::Pass));
        assert!(is_waiting(&mut risky_rx), "the clock restarts on hand back");
        b.gate.decide(risky, true, b.now);
        assert_eq!(risky_rx.try_recv(), Ok(Verdict::Allow));
    }

    #[test]
    fn deny_works_during_the_humans_turn() {
        let mut b = Bench::watched();
        let (id, mut rx) = b.risky();
        b.gate.take_over(b.now);
        b.gate.decide(id, false, b.now);
        assert_eq!(rx.try_recv(), Ok(REFUSED));
    }

    #[test]
    fn an_allow_that_was_not_delivered_yet_can_still_be_revoked() {
        type Change = fn(&mut Gate);
        let revoking: [Change; 4] = [
            |gate| gate.take_over(Instant::now()),
            Gate::stop,
            Gate::viewer_lost,
            |gate| {
                gate.viewer_lost();
                gate.viewer_paired();
            },
        ];
        for change in revoking {
            let mut b = Bench::watched();
            let (id, _rx) = b.risky();
            b.gate.decide(id, true, b.now);
            change(&mut b.gate);
            b.gate.hand_back(b.now);
            assert!(matches!(b.gate.deliver(id), Verdict::Deny(_)));
        }
        let mut b = Bench::watched();
        let (id, _rx) = b.risky();
        assert_eq!(b.gate.deliver(id), TOO_LATE, "nobody allowed it");
        b.gate.decide(id, true, b.now);
        assert_eq!(b.gate.deliver(id), Verdict::Allow);
        assert_eq!(b.gate.deliver(id), TOO_LATE, "once");
    }

    #[test]
    fn more_than_a_human_can_be_asked_is_denied() {
        let mut b = Bench::watched();
        let mut waiting: Vec<_> = (0..MAX_ASKS).map(|_| b.risky()).collect();
        assert_eq!(b.ask("Bash").1.try_recv(), Ok(TOO_MANY));
        assert!(waiting.iter_mut().all(|(_, rx)| is_waiting(rx)));

        let mut b = Bench::watched();
        let mut ask = |bytes: usize| {
            let (tx, rx) = oneshot::channel();
            let input = "x".repeat(bytes).into();
            let (vendor, purpose) = (Vendor::Claude, Purpose::Run);
            let call = ToolCall { vendor, purpose, tool: "Write".into(), input, cwd: "/".into() };
            (b.gate.ask(call, tx, b.now), rx)
        };
        let _first = ask(MAX_WAITING_BYTES / 2);
        assert_eq!(ask(MAX_WAITING_BYTES / 2).1.try_recv(), Ok(TOO_MANY));
        assert!(ask(100).0.is_some());
    }

    #[test]
    fn stop_denies_and_is_final() {
        let mut b = Bench::watched();
        let (_, mut rx) = b.risky();
        b.gate.stop();
        assert_eq!(rx.try_recv(), Ok(STOPPED));
        b.gate.viewer_lost();
        b.gate.viewer_paired();
        assert_eq!(b.ask("Read").1.try_recv(), Ok(STOPPED));
        assert_eq!(b.gate.status(b.now), None);
    }
}
