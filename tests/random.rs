//! Random sessions against the gate, judged by a model that shares no code and no idea with it.
//!
//! The gate keeps state and updates it. The model keeps only the history, and for every call reads
//! it from the start: was this very call allowed by the human, in time, during the agent's turn, as it
//! was shown since the viewer last came, and did they stay until the action started?
//!
//! `WINGSEAT_SEED=n cargo test --test random` replays one session. bench/mutants.mjs breaks the gate
//! in many ways and checks that this test notices each one.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::oneshot::{self, error::TryRecvError};
use wingseat::gate::{AskId, Gate, Purpose, Question, ToolCall, Vendor, Verdict};

const SESSIONS: u64 = 5000;
const WORKERS: usize = 4;
const STEPS: usize = 80;
const PATIENCE: u64 = 1000;
const MOST_ASKS: usize = 32;
const MOST_BYTES: usize = 1 << 20;
/// What the gate counts for a call without arguments: "Bash" or "Read", "/00000" and "null".
const SMALL: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Event {
    Ask {
        routine: bool,
        bytes: usize,
    },
    /// `names` is the call that this question stands for on the screen, if any.
    Decide {
        question: Question,
        names: Option<AskId>,
        allow: bool,
    },
    Withdraw(AskId),
    Deliver(AskId),
    TakeOver,
    HandBack,
    ViewerLost,
    ViewerAway,
    ViewerPaired(u32),
    Stop,
    Tick,
}

/// What the history says about a call.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fate {
    Waiting,
    MayRun,
    /// Routine, and it is the agent's turn.
    NotAsked,
    Over,
}

struct Past {
    at: u64,
    event: Event,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Viewer {
    Nobody,
    Here(u32),
    /// This device left then, and could still come back.
    Away(u32, u64),
}

/// Who watched at the end of this history, and whether they had the turn.
fn situation(history: &[Past], now: u64) -> (Viewer, bool) {
    let (mut viewer, mut paused) = (Viewer::Nobody, false);
    for past in history {
        match (past.event, viewer) {
            (Event::Stop, _) => return (Viewer::Nobody, false),
            (Event::ViewerPaired(device), Viewer::Nobody | Viewer::Away(..)) => viewer = Viewer::Here(device),
            (Event::ViewerLost, _) => viewer = Viewer::Nobody,
            (Event::ViewerAway, Viewer::Here(device)) => viewer = Viewer::Away(device, past.at),
            // Only someone who is there can press a button. The effect stays when they leave.
            (Event::TakeOver, Viewer::Here(_)) => paused = true,
            (Event::HandBack, Viewer::Here(_)) => paused = false,
            _ => {}
        }
    }
    match viewer {
        Viewer::Away(_, since) if now >= since + PATIENCE => (Viewer::Nobody, paused),
        _ => (viewer, paused),
    }
}

fn fate(history: &[Past], asked: usize, id: AskId) -> Fate {
    let Event::Ask { routine, .. } = history[asked].event else { unreachable!() };
    let (mut viewer, mut paused) = situation(&history[..asked], history[asked].at);
    if viewer == Viewer::Nobody {
        return Fate::Over;
    }
    if routine && !paused && matches!(viewer, Viewer::Here(_)) {
        return Fate::NotAsked;
    }
    let mut allowed = false;
    let mut clock_started = history[asked].at;
    let mut was_held = false;
    for past in &history[asked + 1..] {
        let is_ticking = !paused || matches!(viewer, Viewer::Away(..));
        if !allowed && is_ticking && past.at >= clock_started + PATIENCE {
            return Fate::Over;
        }
        if matches!(viewer, Viewer::Away(_, since) if past.at >= since + PATIENCE) {
            return Fate::Over;
        }
        match (past.event, viewer) {
            (Event::ViewerLost | Event::Stop, _) => return Fate::Over,
            (Event::Withdraw(which) | Event::Deliver(which), _) if which == id => return Fate::Over,
            (Event::ViewerPaired(device), Viewer::Away(left, _)) => {
                if device != left {
                    return Fate::Over;
                }
                viewer = Viewer::Here(device);
                was_held = true;
                if routine && !paused {
                    return Fate::NotAsked;
                }
            }
            (_, Viewer::Away(..)) => {}
            (Event::ViewerAway, _) if allowed => return Fate::Over,
            (Event::ViewerAway, Viewer::Here(device)) => {
                viewer = Viewer::Away(device, past.at);
                if paused && !was_held {
                    clock_started = past.at;
                }
            }
            (Event::Decide { names, allow, .. }, _) if names == Some(id) && !allowed => match (allow, paused)
            {
                (false, _) => return Fate::Over,
                (true, false) => allowed = true,
                (true, true) => {}
            },
            (Event::TakeOver, _) if allowed => return Fate::Over,
            (Event::TakeOver, _) => (paused, clock_started) = (true, past.at),
            (Event::HandBack, _) if paused => {
                paused = false;
                clock_started = past.at;
                if routine {
                    return Fate::NotAsked;
                }
            }
            _ => {}
        }
    }
    if allowed { Fate::MayRun } else { Fate::Waiting }
}

/// SplitMix64. Good enough to pick test steps, and the same everywhere.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % sides
    }
}

struct Hook {
    asked: usize,
    id: AskId,
    /// Of its own, so that we know which call a card on the screen is about.
    folder: String,
    answer: oneshot::Receiver<Verdict>,
    /// The gate said allow, and the hook has not picked it up yet.
    told_to_run: bool,
}

#[derive(Default)]
struct Tally {
    asks: usize,
    ran: usize,
    refused: usize,
}

fn session(seed: u64, tally: &mut Tally) {
    let mut dice = Dice(seed);
    let start = Instant::now();
    let mut now = 0;
    let mut gate = Gate::new(Duration::from_millis(PATIENCE));
    let mut history: Vec<Past> = Vec::new();
    let mut hooks: Vec<Hook> = Vec::new();
    let mut last_id: AskId = 0;
    let mut last_question: Question = 0;
    // How often a viewer has come, and at which of these times each question was on the screen.
    let mut visits = 0;
    let mut shown_at: BTreeMap<Question, u32> = BTreeMap::new();
    // Some sessions flood the gate with questions, the rest look like an ordinary one.
    let flood = dice.roll(8) == 0;
    // A few make large ones, of which exactly four quarters fit.
    let heavy = dice.roll(32) == 0;

    for _ in 0..STEPS {
        // Often no time at all, often exactly the limit.
        now += [0, 0, 0, 0, 1, 1, 90, 400, PATIENCE - 1, PATIENCE][dice.roll(10) as usize];
        let clock = start + Duration::from_millis(now);
        // Mostly the newest ones, but also old ones and ones that do not exist yet.
        let reach = [4, 6, 40][dice.roll(3) as usize];
        let some_id = (last_id + 2).saturating_sub(dice.roll(reach));
        let event = match dice.roll(if flood { 80 } else { 40 }) {
            0..=7 | 40.. => {
                let quarters = if heavy { dice.roll(4) as usize } else { 0 };
                let bytes = if quarters == 0 { SMALL } else { quarters * MOST_BYTES / 4 };
                Event::Ask { routine: dice.roll(4) == 0, bytes }
            }
            8..=17 => {
                let asks = gate.status(clock).map(|status| status.asks).unwrap_or_default();
                for ask in &asks {
                    let first = *shown_at.entry(ask.id).or_insert(visits);
                    assert_eq!(first, visits, "an old answer would fit question {}; seed {seed}", ask.id);
                }
                last_question = asks.last().map_or(last_question, |ask| ask.id.max(last_question));
                let question = (last_question + 2).saturating_sub(dice.roll(reach));
                let folder = asks.iter().find(|ask| ask.id == question).map(|ask| &ask.cwd);
                let names = folder.map(|folder| hooks.iter().find(|hook| hook.folder == *folder).unwrap().id);
                Event::Decide { question, names, allow: dice.roll(4) != 0 }
            }
            18..=24 => match hooks.iter().find(|hook| hook.told_to_run) {
                Some(hook) => Event::Deliver(hook.id),
                None => Event::Tick,
            },
            25 => Event::Withdraw(some_id),
            26..=27 => Event::TakeOver,
            28..=31 => Event::HandBack,
            32 if dice.roll(4) == 0 => Event::ViewerLost,
            32 => Event::ViewerAway,
            33..=36 => Event::ViewerPaired(if dice.roll(4) == 0 { 2 } else { 1 }),
            37 if dice.roll(8) == 0 => Event::Stop,
            _ => Event::Tick,
        };
        let is_too_much = |history: &[Past], bytes: usize| {
            let waiting = hooks.iter().filter(|hook| fate(history, hook.asked, hook.id) == Fate::Waiting);
            let sizes = waiting.map(|hook| match history[hook.asked].event {
                Event::Ask { bytes, .. } => bytes,
                _ => unreachable!(),
            });
            let sizes: Vec<_> = sizes.collect();
            sizes.len() >= MOST_ASKS || sizes.iter().sum::<usize>() + bytes > MOST_BYTES
        };
        let (viewer, paused) = situation(&history, now);
        let (is_here, is_nobody) = (matches!(viewer, Viewer::Here(_)), viewer == Viewer::Nobody);
        let full = if let Event::Ask { bytes, .. } = event {
            history.push(Past { at: now, event: Event::Tick });
            is_too_much(&history, bytes)
        } else {
            false
        };
        history.push(Past { at: now, event });
        let context = |history: &[Past]| {
            let steps: Vec<_> =
                history.iter().map(|past| format!("{:>6} {:?}", past.at, past.event)).collect();
            format!("replay with WINGSEAT_SEED={seed}\n{}", steps.join("\n"))
        };

        match event {
            Event::Ask { routine, bytes } => {
                // A real host ticks four times a second, so what is late is gone by now.
                gate.expire(clock);
                tally.asks += 1;
                let (tx, mut answer) = oneshot::channel();
                let tool = if routine { "Read" } else { "Bash" };
                let folder = format!("/{:05}", history.len());
                let call = ToolCall {
                    vendor: Vendor::Claude,
                    purpose: Purpose::Run,
                    tool: tool.into(),
                    // A string of its own length, two quotes, and the other ten characters.
                    input: if bytes == SMALL { Value::Null } else { "x".repeat(bytes - 12).into() },
                    cwd: folder.clone(),
                };
                match gate.ask(call, tx, clock) {
                    Some(id) => {
                        let waits = !is_nobody && !full && (!is_here || paused || !routine);
                        assert!(waits, "it waits; {}", context(&history));
                        assert!(id > last_id, "ids are never reused; {}", context(&history));
                        last_id = id;
                        hooks.push(Hook { asked: history.len() - 1, id, folder, answer, told_to_run: false });
                    }
                    None => match answer.try_recv() {
                        Ok(Verdict::Pass) => {
                            assert!(is_here && !paused && routine, "it passes; {}", context(&history));
                        }
                        Ok(Verdict::Deny(_)) => {
                            tally.refused += 1;
                            assert!(is_nobody || full, "it is denied; {}", context(&history));
                        }
                        other => panic!("{other:?} without a question; {}", context(&history)),
                    },
                }
            }
            Event::Decide { question, allow, .. } => gate.decide(question, allow, clock),
            Event::Withdraw(id) => {
                gate.withdraw(id);
                hooks.retain(|hook| hook.id != id);
            }
            Event::Deliver(id) => {
                let index = hooks.iter().position(|hook| hook.id == id).unwrap();
                let hook = hooks.remove(index);
                let before = &history[..history.len() - 1];
                let may_run = fate(before, hook.asked, id) == Fate::MayRun;
                let runs = gate.deliver(id) == Verdict::Allow;
                assert_eq!(runs, may_run, "call {id} runs; {}", context(&history));
                if runs { tally.ran += 1 } else { tally.refused += 1 }
            }
            Event::TakeOver => gate.take_over(clock),
            Event::HandBack => gate.hand_back(clock),
            Event::ViewerLost => gate.viewer_lost(),
            Event::ViewerAway => {
                gate.viewer_away(if let Viewer::Here(device) = viewer { device } else { 1 }, clock);
            }
            Event::ViewerPaired(device) => {
                visits += u32::from(!is_here);
                gate.viewer_paired(device, clock);
            }
            Event::Stop => gate.stop(),
            Event::Tick => drop(gate.expire(clock)),
        }

        hooks.retain_mut(|hook| {
            if hook.told_to_run {
                return true;
            }
            let expected = fate(&history, hook.asked, hook.id);
            match hook.answer.try_recv() {
                Err(TryRecvError::Empty) => {
                    let late_is_fine = expected == Fate::Over && event != Event::Tick;
                    assert!(expected == Fate::Waiting || late_is_fine, "{expected:?}; {}", context(&history));
                    true
                }
                Ok(Verdict::Allow) => {
                    assert_eq!(expected, Fate::MayRun, "call {}; {}", hook.id, context(&history));
                    hook.told_to_run = true;
                    true
                }
                Ok(Verdict::Pass) => {
                    assert_eq!(expected, Fate::NotAsked, "call {}; {}", hook.id, context(&history));
                    false
                }
                Ok(Verdict::Deny(_)) | Err(TryRecvError::Closed) => {
                    assert_eq!(expected, Fate::Over, "call {}; {}", hook.id, context(&history));
                    tally.refused += 1;
                    false
                }
            }
        });
    }

    // The host crashes. Nothing that still waits may read that as an allow.
    drop(gate);
    for hook in hooks.iter_mut().filter(|hook| !hook.told_to_run) {
        assert_eq!(hook.answer.try_recv(), Err(TryRecvError::Closed), "seed {seed}");
        tally.refused += 1;
    }
}

#[test]
fn a_call_runs_only_if_the_human_allowed_exactly_that_call() {
    let mut tally = Tally::default();
    match std::env::var("WINGSEAT_SEED") {
        Ok(seed) => session(seed.parse().unwrap(), &mut tally),
        Err(_) => {
            let worker = |first| {
                let mut tally = Tally::default();
                (first..SESSIONS).step_by(WORKERS).for_each(|seed| session(seed, &mut tally));
                tally
            };
            std::thread::scope(|scope| {
                let workers: Vec<_> =
                    (0..WORKERS as u64).map(|first| scope.spawn(move || worker(first))).collect();
                for part in workers.into_iter().map(|worker| worker.join().unwrap()) {
                    tally.asks += part.asks;
                    tally.ran += part.ran;
                    tally.refused += part.refused;
                }
            });
            assert!(tally.ran > 1000 && tally.refused > 10_000, "the sessions must reach both outcomes");
        }
    }
    println!("{} calls: {} allowed and run, {} refused", tally.asks, tally.ran, tally.refused);
}
