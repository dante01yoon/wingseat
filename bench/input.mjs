// Real mouse, scroll and keyboard events, from the page to a window this script opens.
//
//   cargo build --release && npm --prefix bench install && node bench/input.mjs [--pause-on-local-input]
//
// Moves the real cursor for about two seconds. Refuses to run unless the Mac has been idle for a
// minute, and sends a click or key only after its own window has shown it is the one that gets it.

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import puppeteer from "puppeteer-core";

const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const IDLE_SECONDS = 60;

const idle = execFileSync("ioreg", ["-c", "IOHIDSystem", "-r", "-d", "1"], { encoding: "utf8" });
const idleSeconds = Number(idle.match(/"HIDIdleTime" = (\d+)/)[1]) / 1e9;
if (idleSeconds < IDLE_SECONDS) {
  console.error(`someone used this Mac ${Math.round(idleSeconds)} s ago; not touching the mouse`);
  process.exit(3);
}

const socket = join(tmpdir(), `wingseat-input-${process.pid}`, "agent.sock");
const binary = decodeURI(new URL("../target/release/wingseat", import.meta.url).pathname);
const options = ["host", "--socket", socket, "--listen", "127.0.0.1:0", "--test-pattern", "--control", ...process.argv.slice(2)];
const host = spawn(binary, options, { stdio: ["ignore", "pipe", "inherit"] });
const [line] = await once(createInterface({ input: host.stdout }), "line");

/** The events that macOS counts as the hardware's, if ours must not be among them. */
const counted = () =>
  process.argv.includes("--pause-on-local-input") &&
  Number(execFileSync("osascript", ["-l", "JavaScript", "-e", `ObjC.import("CoreGraphics");
    [1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27].reduce((sum, kind) => sum + $.CGEventSourceCounterForEventType(1, kind), 0)`], { encoding: "utf8" }));

const target = await puppeteer.launch({
  executablePath: CHROME, headless: false, defaultViewport: null,
  args: ["--window-size=600,500", "--window-position=300,200"],
});
const viewer = await puppeteer.launch({ executablePath: CHROME, headless: true });
try {
  const [window] = await target.pages();
  await window.evaluate(() => {
    document.title = "Wingseat input test";
    document.body.innerHTML = '<textarea style="position:fixed;inset:0;width:100%;height:100%"></textarea>';
    window.seen = [];
    for (const type of ["mousemove", "mousedown", "mouseup", "dblclick", "wheel", "keydown"])
      addEventListener(type, ({ screenX, screenY, buttons, deltaY, code, key }) =>
        window.seen.push({ type, x: screenX, y: screenY, buttons, deltaY, code, key }), true);
  });
  await window.bringToFront();
  const seen = async (wanted) =>
    (await window.waitForFunction(
      (type, fields) => window.seen.find((e) => e.type === type && Object.entries(fields).every(([k, v]) => e[k] === v)),
      { timeout: 2000 }, wanted.type, wanted)).jsonValue();

  const page = await viewer.newPage();
  await page.setViewport({ width: 1280, height: 720, hasTouch: true });
  await page.goto(line.slice(line.indexOf("http://")));
  await page.waitForFunction(() => document.getElementById("latency").textContent);
  await page.click("#turn");
  await page.waitForSelector("body.driving");

  const before = counted();
  // From a point on the Mac's screen to where the viewer shows it, letterboxing included.
  const { width, height } = await window.evaluate(() => ({ width: screen.width, height: screen.height }));
  const box = await page.$eval("#screen", (v) => v.getBoundingClientRect().toJSON());
  const scale = Math.min(box.width / width, box.height / height);
  const show = (x, y) => [
    box.x + (box.width - width * scale) / 2 + x * scale,
    box.y + (box.height - height * scale) / 2 + y * scale,
  ];
  const [x, y] = [600, 480];
  await page.mouse.move(...show(x, y));
  const moved = await seen({ type: "mousemove" });
  const error = Math.hypot(moved.x - x, moved.y - y);
  assert.ok(error <= 1.5, `the cursor landed ${error} points away`);

  await page.mouse.click(...show(x, y), { count: 2 });
  await seen({ type: "dblclick" });
  await page.mouse.down();
  await page.mouse.move(...show(x + 40, y));
  await seen({ type: "mousemove", buttons: 1 });
  await page.mouse.up();
  await page.mouse.wheel({ deltaY: 30 });
  const { deltaY } = await seen({ type: "wheel" });
  assert.ok(deltaY > 0, "scrolling down scrolls down");

  assert.ok(await window.evaluate(() => document.hasFocus()), "the test window has the keyboard");
  await page.keyboard.press("KeyW");
  await page.keyboard.down("ShiftLeft");
  await page.keyboard.press("Digit1");
  await page.keyboard.up("ShiftLeft");
  await seen({ type: "keydown", code: "KeyW" });
  const shifted = await seen({ type: "keydown", code: "Digit1" });
  assert.equal(shifted.key, "!");
  // From an on-screen keyboard: text without keys.
  await page.focus("#typing");
  await (await page.createCDPSession()).send("Input.insertText", { text: "안녕 👋" });
  await window.waitForFunction(() => document.querySelector("textarea").value.includes("안녕 👋"), { timeout: 2000 });
  assert.equal(counted(), before, "our own input is not counted, unless someone just used this Mac");
  console.log(JSON.stringify({ display: `${width}x${height}`, cursorErrorPoints: Number(error.toFixed(2)), deltaY }));
} finally {
  await Promise.all([target.close(), viewer.close()]);
  host.kill();
}
