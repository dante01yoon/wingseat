// Breaks the gate, and then the checks on who may act, in one way at a time. A test must notice each.
// Works on a copy in target/mutants. Run: node bench/mutants.mjs
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const copy = `${root}target/mutants/`;

/** For the random test of the gate: what goes wrong, the correct code, the broken code. */
const GATE = [
  ["an answer goes to the oldest call", "asks.extract_if(.., |_, ask| ask.question == question).next()", "{ let _ = question; asks.pop_first() }"],
  ["deny means allow", "ask.answer(if allow { Verdict::Allow } else { REFUSED })", "ask.answer(Verdict::Allow)"],
  ["a late allow counts", "pub fn decide(&mut self, question: Question, allow: bool, now: Instant) {\n        self.expire(now);", "pub fn decide(&mut self, question: Question, allow: bool, _: Instant) {"],
  ["the limit is one tick late", "ask.deadline <= now", "ask.deadline < now"],
  ["asks never expire", "ask.deadline <= now", "false && ask.deadline <= now"],
  ["taking over revives a late ask", "pub fn pause(&mut self, now: Instant) {\n        self.expire(now);", "pub fn pause(&mut self, now: Instant) {\n        let _ = now;"],
  ["allow works while the human has the turn", "if allow && *turn == Turn::Human", "if false && *turn == Turn::Human"],
  ["asks expire while the human has the turn", "(State::Watched { turn: Turn::Agent, asks, .. }", "(State::Watched { asks, .. }"],
  ["the clock does not restart on hand back", "for ask in asks.values_mut() {\n            ask.deadline = now + self.patience;", "for ask in asks.values_mut() {\n            let _ = (&ask, now);"],
  ["taking over keeps an undelivered allow", "allowed.clear();", "let _ = allowed;"],
  ["delivery does not check", "if allowed.remove(&id) {", "if allowed.remove(&id) || true {"],
  ["withdrawing forgets nothing", "asks.remove(&id);\n                allowed.remove(&id);", "let _ = (asks, allowed, id);"],
  ["routine tools pass while the human has the turn", "State::Watched { turn: Turn::Agent, .. } if is_routine", "State::Watched { .. } if is_routine"],
  ["hand back lets every call pass", "        pass_routine(asks);\n", "        asks.extract_if(.., |_, _| true).for_each(|(_, ask)| ask.answer(Verdict::Pass));\n"],
  ["a lost viewer is ignored", "self.end(State::Unwatched { next_turn: turn }, VIEWER_LOST);", ""],
  ["a lost viewer allows what waits", "self.end(State::Unwatched { next_turn: turn }, VIEWER_LOST)", "self.end(State::Unwatched { next_turn: turn }, Verdict::Allow)"],
  ["a pause ends with the viewer", "State::Unwatched { next_turn: turn }, VIEWER_LOST", "State::Unwatched { next_turn: { let _ = turn; Turn::Agent } }, VIEWER_LOST"],
  ["pairing revives a stopped session", "State::Watched { .. } | State::Stopped => return,", "State::Stopped => (Turn::Agent, BTreeMap::new()),\n            State::Watched { .. } => return,"],
  ["stop pauses instead", "self.end(State::Stopped, STOPPED);", "self.end(State::Unwatched { next_turn: Turn::Agent }, STOPPED);"],
  ["ids are reused", "self.next_id += 1;\n                asks.insert", "self.next_id = asks.len() as AskId + 2;\n                asks.insert"],
  ["asks have no limit", "if asks.len() >= MAX_ASKS", "if false && asks.len() >= MAX_ASKS"],
  ["asks have no size limit", "+ bytes > MAX_WAITING_BYTES", "+ bytes > usize::MAX"],
  ["the size limit is a quarter", "const MAX_WAITING_BYTES: usize = 1024 * 1024;", "const MAX_WAITING_BYTES: usize = 256 * 1024;"],
  ["the size limit is one byte less", "+ bytes > MAX_WAITING_BYTES", "+ bytes >= MAX_WAITING_BYTES"],
  ["everything is routine", "call.purpose == Purpose::Run &&", "call.purpose == Purpose::Run ||"],
  ["an answer from before the interruption counts", "(self.next_id, true);", "(ask.question, true);"],
  ["each absence gives a parked ask more time", ".filter(|ask| !ask.was_held)", ""],
  ["another device gets what waits", "if away != device", "if false && away != device"],
  ["asks do not expire while the viewer is away", "| State::Away { asks, .. }) =", ") ="],
  ["an absence has no limit", "&& *until <= now", "&& false && *until <= now"],
  ["the limit of an absence is one tick late", "&& *until <= now", "&& *until < now"],
  ["coming back too late still counts", "now: Instant) {\n        self.expire(now);\n        if matches!", "now: Instant) {\n        let _ = now;\n        if matches!"],
  ["an undelivered allow survives the absence", "allowed: BTreeSet::new() };\n    }", "allowed: (1..self.next_id).collect() };\n    }"],
  ["a revoke forgets those who are away", "if let State::Watched { turn, .. } | State::Away { turn, .. } = self.state", "if let State::Watched { turn, .. } = self.state"],
  ["routine tools pass while the viewer is away", "State::Watched { turn: Turn::Agent, .. } if is_routine", "State::Watched { turn: Turn::Agent, .. } | State::Away { turn: Turn::Agent, .. } if is_routine"],
  ["coming back lets every call pass", "pass_routine(&mut asks);", "asks.extract_if(.., |_, _| true).for_each(|(_, ask)| ask.answer(Verdict::Pass));"],
  ["coming back ends a pause", "State::Away { turn, asks, .. } => (*turn,", "State::Away { turn, asks, .. } => ({ let _ = turn; Turn::Agent },"],
  ["without a viewer everything passes", "State::Unwatched { .. } => ask.answer(NO_VIEWER)", "State::Unwatched { .. } => ask.answer(Verdict::Pass)"],
];

/** For the unit tests, in src/host.rs: whose connection it is. */
const HOST = [
  ["nobody checks who acts", "if !self.is_present(viewer) {", "if false && !self.is_present(viewer) {"],
  ["any connection is the viewer", "&& self.present.load(Ordering::SeqCst) == viewer", "&& (viewer, true).1"],
  ["a pending revoke does not count", "!self.is_revoking() && self.present", "self.present"],
  ["an allow is delivered while a revoke is pending", "if self.is_revoking() {", "if false && self.is_revoking() {"],
  ["the next viewer gets the old number", "reins.latest += 1;", "reins.latest = 1;"],
  ["the status is for anyone", "self.is_present(viewer).then(", "(viewer, true).1.then("],
  ["input needs no turn", "&& self.gate.is_humans_turn() && self.driver", "&& self.driver"],
  ["keys stay down", "&mut reins.control\n        {\n            control.release_all();", "&mut reins.control\n        {\n            let _ = control;"],
  ["a drag goes on in the next picture", "&mut self.reins.control {\n            control.release_all();", "&mut self.reins.control {\n            let _ = control;"],
  ["a click for an earlier picture counts", ".filter(|shown| picture == Some(shown.number))", ".filter(|_| (picture, true).1)"],
  ["a display that is gone takes clicks", "self.host.source.place(shown.display)", "shown.display"],
  ["the next viewer clicks on the picture of the one before", "                reins.picture = None;\n", ""],
  ["forgetting everyone leaves the viewer in charge", "self.lose_viewer(reins);\n            self.pending", "let _ = reins;\n            self.pending"],
  ["forgetting itself leaves the viewer in charge", "self.host.lose_viewer(self.reins);", ""],
  ["control survives the connection", "&& self.driver == Driver::Viewer(viewer)", "&& (viewer, true).1"],
  ["a viewer that may return stays in charge", "Instant::now());\n                self.present.store(NOBODY, Ordering::SeqCst);", "Instant::now());"],
  ["what waits is held for a device that cannot return", "if may_return && let", "if (may_return || true) && let"],
  ["a link is shown while the seat is taken", "(!seat.is_taken()).then(", "(seat.is_taken() || true).then("],
  ["a taken seat costs a token", "if !seat.is_taken() && self", "if self"],
  ["a revoke waits for the paste", "self.request_revoke();\n        self.complete_revoke(Seat::forget_all);", "self.complete_revoke(|seat| { self.request_revoke(); seat.forget_all() });"],
  ["a paste does not notice the revoke", "&|| self.host.is_present(self.viewer)", "&|| true"],
  ["a lost viewer stays present", "gate.viewer_lost();\n        self.present.store(NOBODY, Ordering::SeqCst);", "gate.viewer_lost();"],
  ["leaving ends a pending revoke", "gate.viewer_lost();\n        self.present.store(NOBODY, Ordering::SeqCst);", "gate.viewer_lost();\n        self.present.store(NOBODY, Ordering::SeqCst);\n        self.pending_revokes.store(0, Ordering::SeqCst);"],
  ["one revoke ends all pending ones", "self.pending_revokes.fetch_sub(1, Ordering::SeqCst);", "self.pending_revokes.store(0, Ordering::SeqCst);"],
];

/** The same, in src/media/session.rs. */
const VIDEO = [["the video outlives the viewer", "Output::Transmit(_) if !is_allowed()", "Output::Transmit(_) if false && !is_allowed()"]];

const RUNS = [
  ["src/gate.rs", ["--test", "random"], GATE],
  ["src/host.rs", ["--lib"], HOST],
  ["src/media/session.rs", ["--lib"], VIDEO],
];

const files = execFileSync("git", ["ls-files", "-co", "--exclude-standard"], { cwd: root, encoding: "utf8" });
rmSync(copy, { recursive: true, force: true });
for (const file of files.trim().split("\n")) cpSync(root + file, copy + file);

const test = (which) =>
  spawnSync("cargo", ["test", "--offline", ...which], {
    cwd: copy,
    encoding: "utf8",
    env: { ...process.env, CARGO_TARGET_DIR: `${root}target` },
  });

for (const [file, , mutants] of RUNS)
  for (const [name, correct] of mutants)
    if (readFileSync(root + file, "utf8").split(correct).length !== 2)
      throw new Error(`"${name}" must match ${file} exactly once`);

let survivors = 0;
for (const [file, which, mutants] of RUNS) {
  const clean = test(which);
  if (clean.status !== 0) throw new Error(`the test fails without a mutation\n${clean.stdout}${clean.stderr}`);
  const original = readFileSync(copy + file, "utf8");
  for (const [name, correct, broken] of mutants) {
    writeFileSync(copy + file, original.replace(correct, () => broken));
    const { status, stdout, stderr } = test(which);
    if (stderr.includes("could not compile")) throw new Error(`"${name}" does not compile\n${stderr}`);
    const by = /WINGSEAT_SEED=\d+|seed \d+/.exec(stdout + stderr)?.[0] ?? /^test (\S+) \.\.\. FAILED/m.exec(stdout)?.[1];
    if (status === 0) survivors++;
    console.log(status === 0 ? `SURVIVED  ${name}` : `caught    ${name}  (${by ?? "no seed"})`);
  }
  writeFileSync(copy + file, original);
}
rmSync(copy, { recursive: true, force: true });
const total = RUNS.flatMap(([, , mutants]) => mutants).length;
console.log(`${total - survivors} of ${total} caught`);
process.exit(survivors ? 1 : 0);
