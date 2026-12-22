// The page on a phone: approving by touch, gestures, typing, and coming back after an interruption.
//
//   cargo build && npm --prefix bench install && node bench/phone.mjs [--shots DIR]
//
// Chrome pretends to be an iPhone. The host is view-only, so nothing reaches this Mac's mouse or
// keyboard: the script reads what the page would send. Not a substitute for a real phone.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createConnection } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import puppeteer from "puppeteer-core";

const { values: args } = parseArgs({ options: { shots: { type: "string" } } });
const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const WINGSEAT = fileURLToPath(new URL("../target/debug/wingseat", import.meta.url));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const socket = join(tmpdir(), `wingseat-phone-${process.pid}`, "agent.sock");
const host = spawn(WINGSEAT, ["host", "--socket", socket, "--listen", "127.0.0.1:0", "--test-pattern"], {
  stdio: ["ignore", "pipe", "inherit"],
});
const [line] = await once(createInterface({ input: host.stdout }), "line");
const browser = await puppeteer.launch({ executablePath: CHROME, headless: true });
const shot = (page, name) => args.shots && page.screenshot({ path: join(args.shots, `phone-${name}.png`) });

/** Asks like a hook does. Resolves to the host's reply. */
async function ask(command) {
  const agent = createConnection(socket);
  const hook = { hook_event_name: "PreToolUse", tool_name: "Bash", tool_input: { command, description: "Clean up" }, cwd: "/tmp/demo" };
  agent.write(`${JSON.stringify({ type: "ask", vendor: "claude", hook })}\n`);
  const [reply] = await once(createInterface({ input: agent }), "line");
  return JSON.parse(reply).type;
}

try {
  const page = await browser.newPage();
  await page.setViewport({ width: 393, height: 852, deviceScaleFactor: 3, isMobile: true, hasTouch: true });
  page.on("pageerror", (error) => {
    console.error("page error:", error.message);
    process.exitCode = 1;
  });
  // Lets the page believe it has control, and keeps what it would send to the Mac.
  await page.evaluateOnNewDocument(() => {
    window.sent = [];
    const { send } = WebSocket.prototype;
    WebSocket.prototype.send = function (text) {
      const message = JSON.parse(text);
      message.type === "input" ? window.sent.push(message.event) : send.call(this, text);
    };
    const { parse } = JSON;
    JSON.parse = (...input) => {
      const value = parse(...input);
      return value?.type === "status" ? { ...value, can_control: true } : value;
    };
  });
  await page.goto(line.slice(line.indexOf("http://")));
  const says = (text) => page.waitForFunction((text) => document.getElementById("state").textContent.includes(text), { timeout: 15_000 }, text);
  await says("Watching");
  const sent = () => page.evaluate(() => window.sent.splice(0));
  const allow = () => page.$eval(".allow", (button) => ({ text: button.textContent, disabled: button.disabled }));

  // A long command, whose dangerous part is at the end and partly hidden.
  const command = `${Array.from({ length: 60 }, (_, i) => `echo step ${i + 1}`).join("\n")}\nrm -rf \u202e~/work\u200b`;
  let reply = ask(command);
  await page.waitForSelector("article");
  await sleep(800);
  await shot(page, "long-command");
  assert.deepEqual(await allow(), { text: "Read to the end", disabled: true });
  assert.deepEqual(await page.$$eval("mark", (marks) => marks.map((mark) => mark.textContent)), ["U+202E", "U+200B"]);
  await page.$eval(".text", (box) => box.scrollTo(0, box.scrollHeight));
  await page.waitForSelector(".allow:not([disabled])");
  const size = await page.$eval(".allow", (button) => button.getBoundingClientRect().height);
  assert.ok(size >= 44, `the button is ${size} px high`);

  // One tap, or a double tap, does not allow. A second, separate one does.
  await page.tap(".allow");
  await page.tap(".allow");
  await sleep(700);
  assert.deepEqual(await allow(), { text: "Tap again to allow", disabled: false });
  await shot(page, "confirm");
  assert.equal(await Promise.race([reply, "waiting"]), "waiting");
  await sleep(5000);
  assert.equal((await allow()).text, "Allow once", "a single tap is forgotten");
  await page.tap(".allow");
  await page.waitForSelector(".allow.confirm:not([disabled])");
  await page.tap(".allow");
  assert.equal(await reply, "allow");
  console.log("ok  a long command has to be read, and takes two taps");

  // The network goes away for longer than the page waits, and comes back.
  reply = ask("rm b");
  await page.waitForSelector("article");
  host.kill("SIGSTOP");
  await says("Reconnecting");
  assert.equal(await page.$("article"), null);
  await shot(page, "reconnecting");
  host.kill("SIGCONT");
  await says("Watching");
  assert.equal(await reply, "deny");
  await page.waitForFunction(() => /^\d+ ms$/.test(document.getElementById("latency").textContent), { timeout: 15_000 });
  console.log("ok  the page comes back by itself, and what was waiting is denied");

  // Gestures. The picture is 393 px wide and letterboxed; its middle is the middle of the stage.
  await page.tap("#turn");
  await page.waitForSelector("body.driving");
  await shot(page, "driving");
  const middle = await page.$eval("#stage", (stage) => {
    const { x, y, width, height } = stage.getBoundingClientRect();
    return { x: x + width / 2, y: y + height / 2 };
  });
  const cdp = await page.createCDPSession();
  /** Each step is where the fingers are, relative to the middle. */
  const touch = async (steps, holdMs = 0) => {
    const points = (step) => step.map(([x, y], id) => ({ x: middle.x + x, y: middle.y + y, id }));
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: points(steps[0]) });
    await sleep(holdMs);
    for (const step of steps.slice(1)) await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: points(step) });
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  };
  const summary = (events) => events.map(({ kind, button, down, clicks }) => [kind, button, down, clicks].filter((x) => x !== undefined).join(" "));

  await touch([[[0, 0]]]);
  await touch([[[0, 0]]]);
  const taps = await sent();
  assert.deepEqual(summary(taps), ["button left true 1", "button left false 1", "button left true 2", "button left false 2"]);
  assert.ok(Math.hypot(taps[0].at[0] - 0.5, taps[0].at[1] - 0.5) < 0.01, "a tap lands where the finger is");

  await touch([[[0, 0]], [[0, -20]], [[0, -40]]]);
  const scrolls = await sent();
  assert.ok(scrolls.length && scrolls.every(({ kind, dy }) => kind === "scroll" && dy > 0), "swiping up scrolls down");

  await touch([[[0, 0]], [[30, 0]], [[60, 0]]], 600);
  const drag = summary(await sent());
  assert.deepEqual([drag[0], drag.at(-1)], ["button left true 1", "button left false 1"]);
  assert.ok(drag.includes("move"));

  await touch([[[0, 0]]], 600);
  assert.deepEqual(summary(await sent()), ["button right true 1", "button right false 1"]);

  await touch([[[-20, 0], [20, 0]], [[-40, 0], [40, 0]], [[-80, 0], [80, 0]]]);
  assert.deepEqual(await sent(), [], "zooming touches nothing on the Mac");
  assert.match(await page.$eval("#screen", (video) => video.style.transform), /scale\(4\)/);
  await shot(page, "zoomed");
  await sleep(400);
  await touch([[[40, 0]]]);
  const [zoomed] = await sent();
  assert.ok(Math.abs(zoomed.at[0] - (0.5 + 40 / 393 / 4)) < 0.01, "a tap lands right when zoomed in");
  console.log("ok  tap, double tap, scroll, drag, right click, zoom");

  await page.tap("#keyboard");
  assert.equal(await page.evaluate(() => document.activeElement.id), "typing");
  // This is how phone keyboards deliver text: without physical keys.
  await cdp.send("Input.insertText", { text: "안녕 hi" });
  await page.keyboard.press("Backspace");
  await page.keyboard.press("Enter");
  await cdp.send("Input.imeSetComposition", { text: "하", selectionStart: 1, selectionEnd: 1 });
  await cdp.send("Input.imeSetComposition", { text: "한", selectionStart: 1, selectionEnd: 1 });
  await cdp.send("Input.insertText", { text: "한" });
  await page.tap("[data-key=Tab]");
  assert.deepEqual((await sent()).filter(({ down }) => down !== false).map(({ text, code }) => text ?? code),
    ["안녕 hi", "Backspace", "Enter", "한", "Tab"]);
  console.log("ok  typing, deleting, composing Korean, special keys");

  await page.tap("#turn");
  await says("Watching");
  await page.tap("#session");
  await page.waitForSelector("#devices li");
  await sleep(200);
  await shot(page, "session");
  await page.tap("#devices button");
  await says("Not connected");
  assert.equal(await ask("rm c"), "deny");
  console.log("ok  a forgotten device is out at once");
} finally {
  await browser.close();
  host.kill("SIGCONT");
  host.kill();
}
