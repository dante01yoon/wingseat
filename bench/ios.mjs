// Real Mobile Safari against the real host, end to end, without a phone and without a window.
//
//   cargo build && node bench/ios.mjs [--only NAME] [--shots DIR]
//
// Needs Xcode with an iOS Simulator runtime, and Accessibility for the app it is started from. It
// makes a simulator of its own and deletes it at the end. XCTest puts the fingers on the glass and on
// the on-screen keyboard. On the Mac, the host sends its events to bench/ios/Target.swift alone, by
// process, so the real mouse, keyboard and clipboard stay with whoever is using this Mac.
//
// Not covered: how a hand feels about it, posting events to the whole Mac (bench/input.mjs), the real
// screen as the picture, and a real phone's network.

import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { gain } from "../web/pure.js";

const { values: args } = parseArgs({ options: { only: { type: "string" }, shots: { type: "string" } } });
const file = (path) => fileURLToPath(new URL(path, import.meta.url));
const WINGSEAT = file("../target/debug/wingseat");
const BUILD = file("../target/ios");
const SCREEN = { width: 1920, height: 1080 };
const LIMIT_MS = 15 * 60_000;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const simctl = (...args) => execFileSync("xcrun", ["simctl", ...args], { encoding: "utf8", timeout: 120_000, stdio: ["ignore", "pipe", "pipe"] });

const children = [];
let device;
let isClean = false;
function cleanUp() {
  if (isClean) return;
  isClean = true;
  for (const child of children) child.kill("SIGKILL");
  if (!device) return;
  spawnSync("xcrun", ["simctl", "shutdown", device]);
  spawnSync("xcrun", ["simctl", "delete", device]);
}
process.on("exit", cleanUp);
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(signal, () => process.exit(1));
setTimeout(() => (console.error(`not done after ${LIMIT_MS / 60_000} minutes`), process.exit(1)), LIMIT_MS).unref();
const start = (command, options, stdio, env) => {
  const child = spawn(command, options, { stdio, env: { ...process.env, ...env } });
  children.push(child);
  return child;
};

// ---- what is needed

const missing = (what) => (console.error(`bench/ios.mjs needs ${what}`), process.exit(2));
if (spawnSync("xcodebuild", ["-version"]).status !== 0) missing("Xcode. The command line tools alone have no simulator");
const { runtimes } = JSON.parse(simctl("list", "runtimes", "--json"));
const runtime = runtimes.filter(({ platform, isAvailable }) => platform === "iOS" && isAvailable).at(-1);
if (!runtime) missing("an iOS Simulator runtime: Xcode > Settings > Components. It does not download one");
// The newest, because the places of the keyboard's globe and of Safari's tip below are those of its size.
const age = ({ name }) => Number(/^iPhone (\d+) Pro$/.exec(name)?.[1] ?? 0);
const model = runtime.supportedDeviceTypes.toSorted((a, b) => age(a) - age(b)).at(-1);
if (!model || age(model) < 17) missing("an iPhone 17 Pro simulator or newer");

mkdirSync(BUILD, { recursive: true });
const TARGET = join(BUILD, "target");
execFileSync("xcrun", ["swiftc", "-swift-version", "5", file("ios/Target.swift"), "-o", TARGET], { stdio: "inherit" });
const project = ["-project", file("ios/Hand.xcodeproj"), "-scheme", "Hand", "-derivedDataPath", BUILD];
const built = spawnSync("xcodebuild", ["build-for-testing", ...project, "-destination", "generic/platform=iOS Simulator"], { encoding: "utf8" });
if (built.status !== 0) missing(`a test that builds:\n${built.stdout.slice(-2000)}`);

// ---- the Mac: the target app and the host

const target = start(TARGET, [], ["pipe", "pipe", "ignore"]);
const targetSays = createInterface({ input: target.stdout })[Symbol.asyncIterator]();
/** Asks the target app. "reset" and "empty" also change it. */
const mac = async (command = "state") => {
  target.stdin.write(`${command}\n`);
  return JSON.parse((await targetSays.next()).value);
};
const socket = join(tmpdir(), `wingseat-ios-${process.pid}`, "agent.sock");
mkdirSync(dirname(socket), { mode: 0o700 });
const displays = join(dirname(socket), "displays");
/** Its number, left, top, width and height. The target app fills the first one. */
const [MAIN, LEFT] = [[1, 0, 0, SCREEN.width, SCREEN.height], [2, -1512, -200, 1512, 982]];
const plug = (...all) => writeFileSync(displays, all.map((numbers) => numbers.join(" ")).join("\n"));
plug(MAIN);
const host = start(WINGSEAT, ["host", "--socket", socket, "--listen", "127.0.0.1:0", "--pattern-displays", displays, "--control-only", target.pid], ["ignore", "pipe", "ignore"]);
let link;
createInterface({ input: host.stdout }).on("line", (line) => (link = new URL(line.slice(line.indexOf("http://")))));
const DENIED = "Blocked by Wingseat. The human denied this action.";
/** Runs the real hook process. "ran", or why not. */
const hook = (command, tool = "Bash") => {
  const child = start(WINGSEAT, ["hook", "--socket", socket, "claude"], ["pipe", "ignore", "pipe"]);
  let why = "";
  child.stderr.on("data", (chunk) => (why += chunk));
  child.stdin.end(JSON.stringify({ hook_event_name: "PreToolUse", tool_name: tool, tool_input: { command }, cwd: "/tmp/demo" }));
  return once(child, "close").then(([code]) => (code === 0 ? "ran" : code === 2 ? why.trim() : `exit ${code}`));
};

// ---- the phone

// Left by a run that was killed.
for (const [name, id] of simctl("list", "devices").matchAll(/wingseat-ios-(\d+) \(([0-9A-F-]+)\)/g).map(([, pid, id]) => [pid, id]))
  if (spawnSync("kill", ["-0", name]).status !== 0) spawnSync("xcrun", ["simctl", "delete", id]);
device = simctl("create", `wingseat-ios-${process.pid}`, model.identifier, runtime.identifier).trim();
// The first time takes one to three minutes.
const boot = () => {
  simctl("boot", device);
  const { status } = spawnSync("xcrun", ["simctl", "bootstatus", device], { stdio: "ignore", timeout: 5 * 60_000 });
  if (status !== 0) throw new Error("the simulator did not start within 5 minutes");
};
boot();
const set = (...values) => simctl("spawn", device, "defaults", "write", ...values);
set("-g", "AppleLanguages", "-array", "en-US");
set("-g", "AppleLocale", "en_US");
set("-g", "AppleKeyboardsExpanded", "-int", "1");
set("-g", "AppleKeyboards", "-array", "ko_KR@sw=Korean;hw=Automatic", "en_US@sw=QWERTY;hw=Automatic");
set("com.apple.keyboard.preferences", "DidShowContinuousPathIntroduction", "-bool", "true");
// It reads them when it starts.
simctl("shutdown", device);
boot();

// The test in the simulator asks for a command, and brings the answer with its next question.
let give, answered;
const commands = createServer(async (question, reply) => {
  let body = "";
  for await (const chunk of question) body += chunk;
  answered?.(JSON.parse(body)[0]);
  give = (command) => reply.end(JSON.stringify(command));
}).listen(0, "127.0.0.1");
await once(commands, "listening");
const ready = new Promise((resolve) => (answered = resolve));
const products = join(BUILD, "Build/Products");
const run = join(products, readdirSync(products).find((name) => name.endsWith(".xctestrun")));
const test = start("xcodebuild", ["test-without-building", "-xctestrun", run, "-destination", `id=${device}`, "-resultBundlePath", join(BUILD, `${process.pid}.xcresult`)],
  ["ignore", "pipe", "ignore"], { TEST_RUNNER_BENCH: `http://127.0.0.1:${commands.address().port}` });
let testLog = "";
test.stdout.on("data", (chunk) => (testLog = (testLog + chunk).slice(-8000)));
const testDied = once(test, "exit").then(() => { throw new Error(`the test in the simulator ended:\n${testLog.split("\n").filter((line) => /error:|crash|Failing|Encountered/.test(line)).join("\n") || testLog.slice(-1500)}`); });
testDied.catch(() => {});
const within = (ms, what, promise) =>
  Promise.race([promise, testDied, sleep(ms).then(() => { throw new Error(`${what} took more than ${ms / 1000} s. XCTest was at:\n${testLog.trim().split("\n").slice(-4).join("\n")}`); })]);
await within(120_000, "starting the test in the simulator", ready);

const tell = (what, values) => {
  const answer = new Promise((resolve) => (answered = resolve));
  give({ do: what, with: values });
  return within(30_000, `${what} ${JSON.stringify(values)?.slice(0, 80)}`, answer);
};
const quote = (label) => JSON.stringify(label);
const find = (label) => tell("find", `label == ${quote(label)}`);
const until = async (what, check, ms = 10_000) => {
  for (const end = Date.now() + ms; ; await sleep(100)) {
    const value = await check();
    if (value) return value;
    if (Date.now() > end) throw new Error(`waited ${ms / 1000} s for ${what}`);
  }
};
const shows = (text, ms) => until(`"${text}"`, () => tell("find", `label CONTAINS ${quote(text)}`), ms);
const centre = ({ x, y, width, height }) => [x + width / 2, y + height / 2];

/** One finger, straight from one place to another. */
const slide = (from, to, { ms = 300, hold = 0 } = {}) => [[0, ...from], ...(hold ? [[hold, ...from]] : []), [hold + ms / 1000, ...to]];
const rest = (place, seconds = 0.06) => [[0, ...place], [seconds, ...place]];
/** Each argument is a stroke: a list of fingers that touch together. */
const touch = (...strokes) => tell("touch", strokes);
const tap = (place) => touch([rest(place)]);
const press = async (label) => tap(centre((await find(label)) ?? assert.fail(`no "${label}" on the page`)));
const shot = (name) => args.shots && simctl("io", device, "screenshot", join(args.shots, `ios-${name}.png`));

// ---- what a person does with it

const plus = ([x, y], [dx, dy]) => [x + dx, y + dy];
const minus = ([x, y], [dx, dy]) => [x - dx, y - dy];
const middle = ([x, y, width, height]) => [x + width / 2, y + height / 2];
const isIn = ([x, y, width, height], { x: atX, y: atY }) => atX >= x && atX <= x + width && atY >= y && atY <= y + height;
/** Somewhere on the picture that is there in every layout. */
let palm = [200, 300];

/** Slides until the pointer is there, like someone who watches it. */
async function aim(goal, near = 2) {
  let scale = 0.6;
  for (let tries = 0; tries < 15; tries++) {
    const from = (await mac()).cursor;
    const left = minus(goal, from);
    const far = Math.hypot(...left);
    if (far <= near) return;
    // How far a finger has to go in 0.3 s for that, with the page's own acceleration.
    const wanted = Math.min(far * scale, 320);
    let [low, high] = [0, 140];
    for (let i = 0; i < 20; i++) {
      const half = (low + high) / 2;
      if (half * gain(half / 300) < wanted) low = half;
      else high = half;
    }
    const reach = Math.max(high, 2.5);
    await touch([slide(palm, plus(palm, left.map((d) => (d / far) * reach)))]);
    await sleep(60);
    const went = Math.hypot(...minus((await mac()).cursor, from));
    if (went > 5) scale = Math.min(1.2, Math.max(0.2, (reach * gain(reach / 300)) / went));
  }
  assert.fail(`the pointer does not get to ${goal}`);
}

/** Where a place on the Mac is on the glass. Found by tapping twice, so only for touch mode. */
async function look() {
  const seen = [];
  for (const place of [plus(palm, [-60, -60]), plus(palm, [60, 60])]) {
    await tap(place);
    await sleep(450);
    seen.push([place, (await mac()).log.at(-1)]);
  }
  const [[a, macA], [b, macB]] = seen;
  const scale = (b[0] - a[0]) / (macB.x - macA.x);
  return { scale, show: ([x, y]) => [a[0] + (x - macA.x) * scale, a[1] + (y - macA.y) * scale] };
}
/** Moves the picture with two fingers until the places can be touched. */
async function bring(...goals) {
  for (let tries = 0; tries < 6; tries++) {
    const { show } = await look();
    const seen = goals.map(show);
    if (seen.every(([x, y]) => x > 15 && x < 387 && y > 125 && y < 640)) return show;
    const way = minus(palm, [0, 1].map((axis) => seen.reduce((sum, place) => sum + place[axis], 0) / seen.length));
    const step = way.map((d) => Math.max(-150, Math.min(150, d)));
    const from = minus(palm, step.map((d) => d / 2));
    await touch([-30, 30].map((dx) => slide(plus(from, [dx, 0]), plus(plus(from, step), [dx, 0]), { ms: 400 })));
    await sleep(300);
  }
  assert.fail(`the picture does not get to ${goals.join(" and ")}`);
}

/** The two ways of pointing, as the same five things a person wants. */
const hands = {
  pointer: {
    async click(at) { await aim(at); await tap(palm); },
    async double(at) { await aim(at); await touch([rest(palm)], [rest(palm)]); },
    async right(at) { await aim(at); await touch([rest(palm), rest(plus(palm, [70, 0]))]); },
    async drag(from, to) {
      await aim(from);
      // Tap and slide, and see where it is. A drag has to be one stroke, so the way is worked out first.
      const { scale } = await this.measure();
      await aim(from);
      const way = minus(to, from).map((d) => d * scale);
      const far = Math.hypot(...way);
      const ms = Math.max(700, far * 5);
      let [low, high] = [0, 170];
      for (let i = 0; i < 20; i++) { const half = (low + high) / 2; half * gain(half / ms) < far ? (low = half) : (high = half); }
      const start = minus(palm, way.map((d) => ((d / far) * high) / 2));
      await touch([rest(start)], [slide(start, plus(start, way.map((d) => (d / far) * high)), { ms })]);
    },
    async measure() {
      const before = (await mac()).cursor;
      await touch([slide(palm, plus(palm, [60, 0]), { ms: 600 })]);
      await sleep(60);
      return { scale: (60 * gain(0.1)) / Math.abs((await mac()).cursor[0] - before[0]) };
    },
    async scroll(at) { await aim(at, 20); await touch([-30, 30].map((dx) => slide(plus(palm, [dx, 60]), plus(palm, [dx, -60])))); },
  },
  touch: {
    async click(at) { const show = await bring(at); await mac("forget"); await tap(show(at)); },
    async double(at) { const show = await bring(at); await sleep(400); await mac("forget"); const place = show(at); await touch([rest(place)], [rest(place)]); },
    async right(at) { const show = await bring(at); await mac("forget"); await touch([rest(show(at), 0.7)]); },
    async drag(from, to) {
      const show = await bring(from, to);
      await touch([slide(show(from), show(to), { hold: 0.6, ms: 900 })]);
    },
    async scroll(at) { const show = await bring(at); await mac("forget"); await touch([slide(plus(show(at), [0, 60]), plus(show(at), [0, -60]))]); },
  },
};

// ---- the on-screen keyboard

const INITIAL = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
const VOWEL = ["ㅏ", "ㅐ", "ㅑ", "ㅒ", "ㅓ", "ㅔ", "ㅕ", "ㅖ", "ㅗ", "ㅗㅏ", "ㅗㅐ", "ㅗㅣ", "ㅛ", "ㅜ", "ㅜㅓ", "ㅜㅔ", "ㅜㅣ", "ㅠ", "ㅡ", "ㅡㅣ", "ㅣ"];
const FINAL = ["", "ㄱ", "ㄲ", "ㄱㅅ", "ㄴ", "ㄴㅈ", "ㄴㅎ", "ㄷ", "ㄹ", "ㄹㄱ", "ㄹㅁ", "ㄹㅂ", "ㄹㅅ", "ㄹㅌ", "ㄹㅍ", "ㄹㅎ", "ㅁ", "ㅂ", "ㅂㅅ", "ㅅ", "ㅆ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ"];
const SHIFTED = { ㄲ: "ㄱ", ㄸ: "ㄷ", ㅃ: "ㅂ", ㅆ: "ㅅ", ㅉ: "ㅈ", ㅒ: "ㅐ", ㅖ: "ㅔ" };
const taps = (character) => {
  const code = character.codePointAt(0) - 0xac00;
  if (code >= 0 && code < 11172) return [INITIAL[Math.floor(code / 588)], ...VOWEL[Math.floor((code % 588) / 28)], ...FINAL[code % 28]];
  return [character];
};
/** It is below the keyboard and does not call itself a key. */
const GLOBE = [42, 840];
const planes = {};
let plane;
/** The keys that show now, by label. The layout is read once and then known. */
async function readKeys() {
  const keys = Object.fromEntries((await tell("keys")).flatMap(({ label, id, x, y }) => [[id || label, [x, y]], [label, [x, y]]]));
  plane = keys["ㅁ"] ? "korean" : keys.a || keys.A ? "latin" : keys["1"] ? "numbers" : "emoji";
  planes[plane] = { ...planes[plane], ...keys };
  assert.ok(keys.delete, "a keyboard is open");
}
async function turnTo(wanted) {
  for (let tries = 0; plane !== wanted; tries++) {
    assert.ok(tries < 4, `the ${wanted} keyboard`);
    const old = plane;
    const isAside = plane === "numbers" || wanted === "numbers";
    await tap(isAside ? planes[plane].more : GLOBE);
    // A second tap while the first is still at work would turn it back.
    await until("another keyboard", async () => { await sleep(300); await readKeys(); return plane !== old; }, 3000).catch(() => {});
  }
}
async function type(text) {
  let strokes = [];
  const flush = async () => { if (strokes.length) await touch(...strokes); strokes = []; };
  for (const key of Array.from(text).flatMap(taps)) {
    const wanted = key === " " ? plane : /[0-9]/.test(key) ? "numbers" : /[a-zA-Z]/.test(key) ? "latin" : "korean";
    if (wanted !== plane) { await flush(); await turnTo(wanted); }
    const plain = SHIFTED[key] ?? key.toLowerCase();
    if (plain !== key) strokes.push([rest(planes[plane].shift)]);
    strokes.push([rest(planes[plane][key === " " ? "space" : plain] ?? assert.fail(`no key ${plain}`))]);
    // iOS once went back to letters after the first digit by itself.
    if (plane === "numbers") { await flush(); await readKeys(); }
  }
  await flush();
}
const erase = (times) => touch(...Array.from({ length: times }, () => [rest(planes[plane].delete)]));

// ---- the scenarios

async function closeKeyboard() {
  if (!(await find("Done"))) return;
  await press("Done");
  await sleep(800);
}
const isDriving = async () => Boolean(await tell("find", 'label BEGINSWITH "Hand back"'));
async function watch() {
  await closeKeyboard();
  if (await isDriving()) await tap(centre(await tell("find", 'label BEGINSWITH "Hand back"')));
  if (await find("Deny")) await press("Deny");
  await shows("Watching");
}
let isDirect = false;
async function drive(hand = "pointer") {
  await closeKeyboard();
  if (!(await isDriving())) await press("Take control");
  await shows("You have control");
  if (isDirect !== (hand === "touch")) {
    await press("Touch");
    isDirect = !isDirect;
  }
  await mac("reset");
}
async function openLink() {
  await tell("rotate", "up");
  await tell("open", String(link));
  await shows("Watching");
  isDirect = false;
}
const settled = async (check, what) => until(what, async () => { const now = await mac(); return check(now) && now; }, 4000)
  .catch(async (error) => { const { letters, places, ...now } = await mac(); throw new Error(`${error.message}. The Mac has ${JSON.stringify(now)}`); });
const clicks = ({ log }) => log.map(({ kind, clicks }) => `${kind} ${clicks}`);
const one = (name, times = 1) => [`${name} down ${times}`, `${name} up ${times}`];
const letter = async (index) => (await mac()).letters[index];
const SECOND = "Second line to copy";

const scenarios = [];
const scenario = (name, act) => scenarios.push({ name, act });

for (const [name, hand] of Object.entries(hands)) {
  scenario(`${name}: click a menu item`, async () => {
    await drive(name);
    const { item } = (await mac()).places;
    await hand.click(middle(item));
    await sleep(700);
    const now = await mac();
    assert.deepEqual(clicks(now), one("left"), "one tap is one click");
    assert.ok(isIn(item, now.log[0]));
  });
  scenario(`${name}: the caret into a word`, async () => {
    await drive(name);
    const [x, y, , height] = await letter(12);
    await hand.click([x, y + height / 2]);
    await settled(({ selection }) => String(selection) === "12,0", "the caret after bro");
  });
  scenario(`${name}: double click`, async () => {
    await drive(name);
    await hand.double(middle(await letter(12)));
    const now = await settled(({ selection }) => String(selection) === "10,5", "the word selected");
    assert.deepEqual(clicks(now), [...one("left"), ...one("left", 2)]);
  });
  scenario(`${name}: right click`, async () => {
    await drive(name);
    await hand.right(middle((await mac()).places.blank));
    await sleep(500);
    assert.deepEqual(clicks(await mac()), one("right"));
  });
  scenario(`${name}: select a line, copy, paste`, async () => {
    await drive(name);
    const [first, last] = [await letter(44), await letter(44 + SECOND.length - 1)];
    await hand.drag([first[0] + 1, first[1] + first[3] / 2], [last[0] + 30, last[1] + last[3] / 2]);
    await settled(({ selection }) => String(selection) === `44,${SECOND.length}`, "the line selected");
    await press("Command");
    await sleep(200);
    await shot(`${name}-command`);
    await press("Copy");
    await settled(({ clipboard }) => clipboard === SECOND, "the copy");
    const [x, y, , height] = await letter(64);
    await hand.click([x + 400, y + height * 1.5]);
    await settled(({ selection }) => selection[0] === 75, "the caret in the empty line");
    await press("Command");
    await sleep(200);
    await press("Paste");
    await settled(({ text }) => text.endsWith(`Third line\n${SECOND}`), "the paste");
  });
  scenario(`${name}: scroll`, async () => {
    await drive(name);
    await hand.scroll(middle((await mac()).places.rows));
    await sleep(1500);
    const now = await mac();
    assert.ok(now.scrolled > 100, `scrolled down by ${now.scrolled}`);
    assert.deepEqual(clicks(now), [], "and clicked nothing");
  });
  scenario(`${name}: drag a file into a folder`, async () => {
    await drive(name);
    const { file, folder } = (await mac()).places;
    await hand.drag(middle(file), middle(folder));
    await settled(({ dropped }) => dropped, "the file in the folder");
  });
}

scenario("typing Korean, English and digits", async () => {
  await drive();
  await mac("empty");
  await hands.pointer.click([300, 200]);
  await press("Type");
  await sleep(1200);
  await readKeys();
  const own = palm;
  palm = [200, 220];
  let text = "";
  try {
    for (const line of ["안녕하세요 단테입니다", "값진 닭볶음탕 괜찮아", "한글 English 123"]) {
      await type(line);
      text += line;
      await settled((now) => now.text === text, `"${line}"`);
      if (line.endsWith("123")) continue;
      await tap(planes[plane].Return);
      text += "\n";
    }
    await shot("typing");
    await erase(3);
    await settled((now) => now.text === text.slice(0, -3), "123 deleted");

    // Inside a syllable, at once and after a pause in which it went to the Mac.
    for (const pause of [0, 1500]) {
      await mac("empty");
      await tap(palm);
      await type("한글");
      await sleep(pause);
      await erase(1);
      await settled((now) => now.text === "한그", "a letter less");
      await type("ㅁ");
      await settled((now) => now.text === "한금", "another letter in its place");
      await erase(3);
      await settled((now) => now.text === "한", "one syllable left");
    }
    // The caret moves away from an open syllable. The next letter belongs to the new place.
    await mac("empty");
    await tap(palm);
    await type("가나");
    await press("Left");
    await type("다");
    await settled((now) => now.text === "가다나", "a syllable put between two others");
    // A shortcut while the keyboard is Korean.
    await press("Command");
    await type("ㅁ");
    await settled((now) => now.selection[1] === 3, "all selected with ⌘ㅁ");
  } finally {
    palm = own;
    await closeKeyboard();
  }
});

/** Taps Stop where it is. The first tap must pause the agent, so that even reading waits. */
async function tapStop() {
  await press("Stop");
  await shows("Tap again to end", 2000);
  const read = hook("", "Read");
  assert.equal(await Promise.race([read, sleep(700).then(() => "waiting")]), "waiting", "Stop pauses the agent");
  return { read };
}
const stopForgets = () => until("Stop to forget the first tap", () => find("Stop"), 7000);

scenario("rotate", async () => {
  await drive();
  const upright = palm;
  try {
    await tell("rotate", "side");
    await sleep(1500);
    palm = [350, 200];
    await shot("sideways");
    const { item } = (await mac()).places;
    await hands.pointer.click(middle(item));
    await sleep(700);
    assert.deepEqual(clicks(await mac()), one("left"));
    // The shortcuts are more than fit beside the picture.
    await press("Command");
    const place = centre(await find("Undo"));
    await touch([slide(place, plus(place, [0, -110]))]);
    await sleep(800);
    await shot("sideways-command");
    await tapStop();
    await stopForgets();
    await touch([slide(place, plus(place, [0, 110]))]);
    await sleep(800);
    await press("Command");
    await press("Type");
    await sleep(1500);
    await shot("sideways-typing");
    await readKeys();
    await mac("empty");
    await type("가로");
    await settled((now) => now.text === "가로", "typing sideways");
    await tapStop();
    await stopForgets();
    await closeKeyboard();
  } finally {
    palm = upright;
    await tell("rotate", "up");
    await sleep(1500);
  }
  assert.ok(await isDriving(), "still in control");
  const { item } = (await mac("reset")).places;
  await hands.pointer.click(middle(item));
  await settled((now) => clicks(now).length === 2, "a click after turning back");
});

scenario("approval: read, two taps, deny", async () => {
  await watch();
  const long = Array.from({ length: 60 }, (_, i) => `echo step ${i + 1}`).join("\n");
  let answer = hook(long);
  await shows("Let Claude use Bash");
  await sleep(800);
  await press("Allow once").catch(() => {});
  await sleep(800);
  await shot("card");
  await press("Allow once").catch(() => {});
  assert.equal(await Promise.race([answer, sleep(500).then(() => "waiting")]), "waiting", "nothing is allowed unread");
  const text = plus(centre(await find("Let Claude use Bash?")), [0, 110]);
  const readOn = () => touch([slide([text[0], text[1] + 60], [text[0], text[1] - 90], { ms: 200 })]);
  for (let i = 0; i < 12 && !(await find("Allow once")); i++) {
    await readOn();
    await sleep(700);
  }
  // One swipe too many must not make the page bounce, because a card that moves cannot be allowed.
  await readOn();
  await sleep(800);
  await press("Allow once");
  await shows("Tap again to allow", 2000);
  await sleep(600);
  assert.equal(await Promise.race([answer, sleep(200).then(() => "waiting")]), "waiting", "one tap allows nothing");
  await press("Tap again to allow");
  assert.equal(await answer, "ran");

  answer = hook("rm x");
  await shows("Let Claude use Bash");
  await press("Deny");
  assert.equal(await answer, DENIED);
});

scenario("Stop pauses, and the pause can be undone", async () => {
  await watch();
  const { read } = await tapStop();
  await shows("You have control");
  await stopForgets();
  await watch();
  assert.equal(await read, "ran");
  assert.equal(host.exitCode, null);
});

scenario("Stop works over the open Session", async () => {
  await watch();
  await press("Session");
  await shows("Paired devices");
  await sleep(500);
  await shot("session");
  const { read } = await tapStop();
  await press("Close");
  await sleep(500);
  await watch();
  assert.ok(await find("Stop"), "handing back forgets the first tap");
  assert.equal(await read, "ran");
  assert.equal(host.exitCode, null);
});

scenario("choose another display, lose it, and click on each", async () => {
  await drive();
  const tapsAt = async () => {
    await mac("forget");
    await tap(palm);
    await sleep(700);
    return mac();
  };
  assert.equal(await find("Display to watch"), null, "one display, no choice");
  plug(MAIN, LEFT);
  await shows("Display to watch");
  await shot("displays");
  await press("Display to watch");
  await sleep(1000);
  await shot("displays-open");
  await press("2: 1512 × 982");
  await picture();
  await aim([-756, 291], 3);
  const [press2] = (await tapsAt()).log;
  assert.ok(Math.hypot(press2.x + 756, press2.y - 291) < 5, `on the display to the left: ${press2.x}, ${press2.y}`);
  plug(MAIN);
  await until("no choice again", async () => !(await find("Display to watch")));
  await picture();
  await aim([960, 540], 3);
  const [press1] = (await tapsAt()).log;
  assert.ok(Math.hypot(press1.x - 960, press1.y - 540) < 5, `on the main display: ${press1.x}, ${press1.y}`);
});

/** Stops the page's process, as iOS does with a page nobody sees. The simulator lets it run on. */
function freeze(isFrozen) {
  const rows = [...execFileSync("ps", ["-axo", "pid=,ppid=,command="], { encoding: "utf8", maxBuffer: 2 ** 26 }).matchAll(/^ *(\d+) +(\d+) (.*)$/gm)];
  const [, simulator] = rows.find(([, , , command]) => command.startsWith("launchd_sim") && command.includes(device));
  const pages = rows.filter(([, , parent, command]) => parent === simulator && command.includes("/com.apple.WebKit.WebContent"));
  assert.ok(pages.length, "Safari has a page process");
  for (const [, pid] of pages) process.kill(Number(pid), isFrozen ? "SIGSTOP" : "SIGCONT");
}

const picture = () => until("a live picture", () => tell("find", 'label MATCHES "[0-9]+ ms"'), 15_000);
scenario("the app goes to the background and returns", async () => {
  await watch();
  for (const seconds of [3, 12]) {
    await tell("home");
    freeze(true);
    await sleep(seconds * 1000);
    const waiting = seconds > 10 && hook("rm y");
    freeze(false);
    await tell("back");
    if (waiting) {
      await shows("1 request waited while you were away", 15_000);
      await press("Deny");
      assert.equal(await waiting, DENIED);
    }
    await shows("Watching", 15_000);
    await picture();
  }
});

async function reload() {
  await watch();
  const old = String(link);
  await press("refresh");
  await shows("Not connected");
  await until("a new link", () => String(link) !== old);
}
scenario("reload on the Mac needs a new link", async () => {
  await reload();
  await openLink();
});

/** Added to the page for the timing only: denies each card as soon as it has been drawn. */
const DENY = `
new MutationObserver(() => {
  const card = document.querySelector("article:not([data-seen])");
  if (!card) return;
  card.dataset.seen = "";
  requestAnimationFrame(() => setTimeout(() => card.querySelector(".deny").click()));
}).observe(document.getElementById("asks"), { childList: true });`;
const ROUNDS = 100;

scenario(`${ROUNDS} requests, from the hook to the card and back`, async () => {
  await reload();
  const real = link;
  const headers = (given) => ({ ...given, host: real.host, ...(given.origin && { origin: real.origin }) });
  const between = createServer((question, reply) => {
    request(new URL(question.url, real), { headers: headers(question.headers) }, (answer) => {
      const isScript = question.url === "/viewer.js";
      const { "content-length": length, ...rest } = answer.headers;
      reply.writeHead(answer.statusCode, isScript ? rest : answer.headers);
      answer.on("data", (chunk) => reply.write(chunk)).on("end", () => reply.end(isScript ? DENY : undefined));
    }).end();
  });
  between.on("upgrade", (question, page) => {
    const up = connect(real.port, real.hostname, () => {
      const lines = Object.entries(headers(question.headers)).map(([name, value]) => `${name}: ${value}\r\n`);
      up.write(`GET ${question.url} HTTP/1.1\r\n${lines.join("")}\r\n`);
      up.pipe(page).pipe(up);
    });
    for (const end of [up, page]) end.on("error", () => {});
  });
  await once(between.listen(0, "127.0.0.1"), "listening");
  await tell("open", `http://127.0.0.1:${between.address().port}/${real.hash}`);
  await shows("Watching");
  const times = [];
  for (let i = 0; i < ROUNDS; i++) {
    const started = performance.now();
    assert.equal(await hook("rm x"), DENIED);
    times.push(performance.now() - started);
  }
  times.sort((a, b) => a - b);
  const at = (part) => `${Math.round(times[Math.ceil(ROUNDS * part) - 1])} ms`;
  console.log(`      p50 ${at(0.5)}, p95 ${at(0.95)}, slowest ${at(1)}`);
  await reload();
  between.close();
  await openLink();
});

scenario("the phone is locked and unlocked", async () => {
  await watch();
  await tell("lock");
  freeze(true);
  await sleep(12_000);
  const waiting = hook("rm z");
  await shot("locked");
  freeze(false);
  // A page on a dark screen still answers questions, so only a touch that does something tells.
  for (let tries = 0; ; tries++) {
    await tell("lock");
    await sleep(1000);
    await touch([slide([200, 868], [200, 300], { ms: 200 })]);
    await sleep(1000);
    await tell("back");
    await shows("1 request waited while you were away", 15_000);
    await press("Deny");
    if (await Promise.race([waiting, sleep(3000)])) break;
    assert.ok(tries < 3, "the screen is on and unlocked");
  }
  assert.equal(await waiting, DENIED);
  await shows("Watching");
  await picture();
});

scenario("Stop twice ends the session", async () => {
  await watch();
  const answer = hook("rm w");
  await shows("Let Claude use Bash");
  await press("Stop");
  await shows("Tap again to end");
  await press("Tap again to end");
  await shows("Session stopped");
  assert.match(await answer, /stopped/i);
  await until("the host's end", () => host.exitCode !== null);
});

// ---- run them

let failed = 0;
await openLink();
// Safari's first run covers the page with a tip, which takes the first touch.
await sleep(2500);
await tap([200, 200]);
for (const { name, act } of scenarios) {
  if (args.only && !new RegExp(args.only).test(name)) continue;
  const started = Date.now();
  try {
    await act();
    console.log(`ok    ${name}  (${((Date.now() - started) / 1000).toFixed(1)} s)`);
  } catch (error) {
    failed++;
    if (test.exitCode !== null) args.only = "^$";
    console.log(`FAIL  ${name}\n      ${error.stack?.split("\n").slice(0, 7).join("\n      ")}`);
    await shot(`failed-${name.replaceAll(/\W+/g, "-")}`);
  }
}
process.exit(failed ? 1 : 0);
