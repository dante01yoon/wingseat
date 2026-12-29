// Someone uses the Mac's own mouse while the agent runs: how fast it is paused, and whether Wingseat's own
// input ever does the same.
//
//   cargo build --release && npm --prefix bench install && node bench/local.mjs
//
// Needs Accessibility and moves the cursor to the middle of the screen, so it refuses to run unless the
// Mac has been idle for a minute. No script can move the hardware. Instead another process posts events
// where macOS takes in those of the hardware (the HID event tap), which changes the same counters.
//
//   node bench/local.mjs --by-hand
//
// Posts nothing. Use the mouse, with a short rest now and then: each first event after a rest is measured.

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import puppeteer from "puppeteer-core";

const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const WINGSEAT = process.env.WINGSEAT ?? fileURLToPath(new URL("../target/release/wingseat", import.meta.url));
const BY_HAND = process.argv.includes("--by-hand");
const ROUNDS = 60;
const OWN_ROUNDS = 100;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const idle = execFileSync("ioreg", ["-c", "IOHIDSystem", "-r", "-d", "1"], { encoding: "utf8" });
const idleSeconds = Number(idle.match(/"HIDIdleTime" = (\d+)/)[1]) / 1e9;
if (!BY_HAND && idleSeconds < 60) {
  console.error(`someone used this Mac ${Math.round(idleSeconds)} s ago; not touching the mouse`);
  process.exit(3);
}

const socket = join(tmpdir(), `wingseat-local-${process.pid}`, "agent.sock");
const options = ["host", "--socket", socket, "--listen", "127.0.0.1:0", "--test-pattern", "--control", "--pause-on-local-input"];
const host = spawn(WINGSEAT, options, { stdio: ["ignore", "pipe", "ignore"] });
const [line] = await once(createInterface({ input: host.stdout }), "line");
const browser = await puppeteer.launch({ executablePath: CHROME, headless: true });

/** Moves the mouse to where it is already, at uneven intervals, and says when. */
const SOMEONE = `
ObjC.import("CoreGraphics"); ObjC.import("Foundation");
const out = $.NSFileHandle.fileHandleWithStandardOutput;
for (let i = 0; i < ${ROUNDS}; i++) {
  delay(0.2 + Math.random() * 0.1);
  const at = $.CGEventGetLocation($.CGEventCreate($()));
  const event = $.CGEventCreateMouseEvent($(), $.kCGEventMouseMoved, at, 0);
  const now = Date.now();
  $.CGEventPost($.kCGHIDEventTap, event);
  out.writeData($(now + "\\n").dataUsingEncoding($.NSUTF8StringEncoding));
}`;

/** Says "rest" when nobody used the Mac for a moment, then when somebody did again. Sees counts, not events. */
const WATCH = `
ObjC.import("CoreGraphics"); ObjC.import("Foundation");
const out = $.NSFileHandle.fileHandleWithStandardOutput;
const say = (text) => out.writeData($(text + "\\n").dataUsingEncoding($.NSUTF8StringEncoding));
const types = [1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27];
const count = () => types.reduce((sum, type) => sum + $.CGEventSourceCounterForEventType(1, type), 0);
const end = Date.now() + 120000;
let uses = count(), last = Date.now(), said = 0;
for (let rounds = 0; rounds < ${ROUNDS} && Date.now() < end; delay(0.001)) {
  const now = Date.now(), seen = count();
  if (seen !== uses) {
    if (said && now - said > 100) { say(now); rounds++; }
    [uses, last, said] = [seen, now, 0];
  } else if (!said && now - last > 300) { say("rest"); said = now; }
}`;

let failed = false;
try {
  const page = await browser.newPage();
  // Keeps the page's own socket, to send without its buttons.
  await page.evaluateOnNewDocument(() => {
    const { send } = WebSocket.prototype;
    WebSocket.prototype.send = function (text) {
      const { type, picture } = JSON.parse(text);
      if (type === "offer") window.picture = picture;
      window.say = (...messages) => messages.forEach((message) => send.call(this, JSON.stringify(message)));
      send.call(this, text);
    };
  });
  await page.goto(line.slice(line.indexOf("http://")));
  await page.waitForFunction(() => document.getElementById("state").textContent.match(/Watching|used the Mac/));
  // Without a picture the Mac takes no clicks.
  await page.waitForFunction(() => /^\d+ ms$/.test(document.getElementById("latency").textContent));
  await page.evaluate(() => {
    window.turns = [];
    let was = "agent";
    const { parse } = JSON;
    JSON.parse = (text) => {
      const value = parse(text);
      if (value?.type === "status" && value.turn !== was) window.turns.push({ at: Date.now(), turn: (was = value.turn), isLocal: value.is_local });
      return value;
    };
  });
  const turns = () => page.evaluate(() => window.turns.splice(0));

  // Its own input, and the end of its turn right behind it. If the input counted, the pause would follow.
  let own = 0;
  for (let i = 0; i < OWN_ROUNDS && !BY_HAND; i++) {
    await page.evaluate((i) => {
      const at = [0.5, 0.5 + (i % 2) / 1000];
      const input = (event) => ({ type: "input", picture: window.picture, event });
      const key = (down) => input({ kind: "key", code: "ShiftLeft", down });
      window.say({ type: "take_over" }, input({ kind: "move", at }), key(true), key(false), input({ kind: "scroll", at, dx: 0, dy: 0 }), { type: "hand_back" });
    }, i);
    await sleep(60);
    const seen = await turns();
    if (seen.some(({ isLocal }) => isLocal)) own++;
    if (seen.at(-1)?.turn === "human") await page.evaluate(() => window.say({ type: "hand_back" }));
  }
  if (!BY_HAND) console.log(`its own input paused the agent in ${own} of ${OWN_ROUNDS} rounds`);
  failed ||= own > 0;

  const someone = spawn("osascript", ["-l", "JavaScript", "-e", BY_HAND ? WATCH : SOMEONE], { stdio: ["ignore", "pipe", "inherit"] });
  const times = [];
  for await (const posted of createInterface({ input: someone.stdout })) {
    if (posted === "rest") {
      await page.evaluate(() => window.say({ type: "hand_back" }));
      await sleep(30);
      await turns();
      continue;
    }
    await sleep(120);
    const pause = (await turns()).find(({ isLocal }) => isLocal);
    times.push(pause ? pause.at - Number(posted) : Infinity);
    if (!BY_HAND) await page.evaluate(() => window.say({ type: "hand_back" }));
  }
  if (!BY_HAND) assert.equal(times.length, ROUNDS);
  assert(times.length, "nobody used this Mac");
  times.sort((a, b) => a - b);
  const at = (part) => times[Math.ceil(times.length * part) - 1];
  console.log(`from the event to the page knowing that the agent is held, ${times.length} times: p50 ${at(0.5)} ms, p95 ${at(0.95)} ms, slowest ${at(1)} ms`);
  failed ||= at(0.95) > 100;
} finally {
  await browser.close();
  host.kill();
}
process.exitCode = failed ? 1 : 0;
