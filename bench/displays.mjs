// Several displays, for real: macOS captures them, and the mouse clicks on them.
//
//   cargo build && npm --prefix bench install && node bench/displays.mjs --take-this-mac [--shots DIR]
//
// Adds two displays that do not exist, covers every display with a window, and takes the mouse. So it is
// for a Mac that nobody uses, such as GitHub's: the "displays" job in ci.yml runs it. Needs Screen Recording
// and Accessibility.

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import puppeteer from "puppeteer-core";

const { values: args } = parseArgs({ options: { "take-this-mac": { type: "boolean" }, shots: { type: "string" } } });
if (!args["take-this-mac"]) {
  console.error("This takes the mouse and changes the displays. If nobody uses this Mac: --take-this-mac");
  process.exit(2);
}
const file = (path) => fileURLToPath(new URL(path, import.meta.url));
const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const WINGSEAT = file("../target/debug/wingseat");
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const until = async (what, check, ms = 10_000) => {
  for (const end = Date.now() + ms; ; await sleep(20)) {
    const value = await check();
    if (value) return value;
    if (Date.now() > end) throw new Error(`waited ${ms / 1000} s for ${what}`);
  }
};

const folder = mkdtempSync(join(tmpdir(), "wingseat-displays-"));
const TOOL = join(folder, "displays");
execFileSync("clang", ["-fobjc-arc", "-framework", "Cocoa", file("displays/Displays.m"), "-o", TOOL], { stdio: "inherit" });
const tool = spawn(TOOL, { stdio: ["pipe", "pipe", "inherit"] });
const answers = createInterface({ input: tool.stdout })[Symbol.asyncIterator]();
const mac = async (command = "state") => {
  tool.stdin.write(`${command}\n`);
  const { problem, ...state } = JSON.parse((await answers.next()).value);
  assert.equal(problem, undefined, command);
  return state;
};
const socket = join(folder, "agent.sock");
const browser = await puppeteer.launch({ executablePath: CHROME, headless: true });
let host, page;
/** Starts Wingseat and opens its page. */
const start = async () => {
  host = spawn(WINGSEAT, ["host", "--socket", socket, "--listen", "127.0.0.1:0", "--control"], { stdio: ["ignore", "pipe", "inherit"] });
  const [line] = await once(createInterface({ input: host.stdout }), "line");
  page = await browser.newPage();
  page.on("pageerror", (error) => {
    console.error("page error:", error.message);
    process.exitCode = 1;
  });
  await page.setViewport({ width: 1280, height: 800 });
  await page.goto(line.slice(line.indexOf("http://")));
};

try {
  await sleep(1000);
  await start();
  const text = (id) => page.$eval(`#${id}`, (element) => element.textContent);
  /** The colour of the picture: which display it shows. Not in the middle, where macOS puts its own questions. */
  let pixel;
  const color = async () => {
    pixel = await page.evaluate(() => {
      const video = document.getElementById("screen");
      if (!video.videoWidth) return null;
      const context = Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d");
      context.drawImage(video, video.videoWidth * 0.2, video.videoHeight * 0.75, 1, 1, 0, 0, 1, 1);
      return [...context.getImageData(0, 0, 1, 1).data].slice(0, 3);
    });
    if (!pixel) return null;
    const [most, name] = [[pixel[0], "main"], [pixel[1], "left"], [pixel[2], "above"]].toSorted(([a], [b]) => b - a)[0];
    return most > 100 && Math.min(...pixel) < 90 ? name : null;
  };
  const shows = (name) =>
    until(`the picture of ${name}`, async () => /^\d+ ms$/.test(await text("latency")) && (await color()) === name, 20_000).catch(async (error) => {
      await shot("failed");
      throw new Error(`${error.message}. The page says "${await text("latency")}" and shows ${await color()}, ${pixel}. The Mac has ${JSON.stringify(await mac())}`);
    });
  const names = () => page.$$eval("#displays option", (options) => options.map(({ value, textContent }) => ({ value, name: textContent })));
  const shot = (name) => args.shots && page.screenshot({ path: join(args.shots, `displays-${name}.png`) });
  /** Where a place on a display, as fractions, is on the page. */
  const place = (x, y) =>
    page.evaluate((x, y) => {
      const video = document.getElementById("screen");
      const box = video.getBoundingClientRect();
      const scale = Math.min(box.width / video.videoWidth, box.height / video.videoHeight);
      const [width, height] = [video.videoWidth * scale, video.videoHeight * scale];
      return { at: [box.x + (box.width - width) / 2 + x * width, box.y + (box.height - height) / 2 + y * height], video: [video.videoWidth, video.videoHeight] };
    }, x, y);

  await shows("main");
  assert.equal(await page.$eval("#displays", (select) => select.checkVisibility()), false);
  console.log("ok  one display: no choice");
  await page.click("#turn");
  await page.waitForSelector("body.driving");

  // Left of the main display and a bit higher, as on a Mac with Retina. Then one above it, without.
  await mac("add left 1512 982 2 -1512 -200");
  const { displays } = await mac("add above 1600 900 1 100 -900");
  console.log(JSON.stringify(displays));
  assert.deepEqual(displays.map(({ scale }) => scale).toSorted(), [1, 1, 2]);
  assert.ok(displays.some(({ x }) => x < 0) && displays.some(({ y }) => y < 0));
  await until("three displays to choose from", async () => (await names()).length === 3);
  console.log(`ok  plugged in while watching: ${(await names()).map(({ name }) => name).join(" | ")}`);

  const options = await names();
  /** The page's name has the size, and here no two sizes are the same. */
  const valueOf = (name) => {
    const { width, height } = displays.find((display) => display.name === name);
    return options.find((option) => option.name.includes(`${width} × ${height}`)).value;
  };
  const choose = (name) => page.select("#displays", valueOf(name));
  const checkClicks = async (name, now = displays) => {
    const { x: left, y: top, width, height, scale } = now.find((display) => display.name === name);
    const errors = [];
    // Not the edges themselves: macOS has corners that do things.
    for (const [x, y] of [[0.5, 0.75], [0.02, 0.1], [0.98, 0.1], [0.02, 0.95], [0.98, 0.95]]) {
      await mac("forget");
      const { at, video } = await place(x, y);
      assert.ok(Math.abs(video[0] / video[1] - width / height) < 0.01, `the picture has the shape of ${name}`);
      await page.mouse.click(...at);
      const { events } = await until(`a click on ${name} at ${[x, y]}`, async () => ((await mac()).events.length >= 2 ? mac() : null), 3000);
      assert.deepEqual(events.map(({ kind, wall }) => `${kind} ${wall}`), [`down ${name}`, `up ${name}`]);
      errors.push(Math.hypot(events[0].x - left - x * width, events[0].y - top - y * height));
    }
    // A pixel of the page is this many points.
    const { at: [from] } = await place(0, 0), { at: [to] } = await place(1, 0);
    const limit = width / (to - from) + 1;
    const worst = Math.max(...errors);
    assert.ok(worst <= limit, `${name}: ${worst} points beside it`);
    console.log(`ok  5 clicks on "${name}" at ${left},${top}, ${width}x${height} @${scale}x, at most ${worst.toFixed(1)} points beside it (a pixel of the page is ${(limit - 1).toFixed(1)})`);
  };
  /** Slides one finger up by this many px of the page, and lets it rest, or the content would glide on. */
  const swipe = async ([x, y], distance) => {
    const cdp = await page.createCDPSession();
    const finger = (type, up) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x, y: y - up }] });
    await finger("touchStart", 0);
    for (let up = 10; up <= distance; up += 10) {
      await finger("touchMove", up);
      await sleep(16);
    }
    await sleep(200);
    await finger("touchEnd");
  };
  /** How many points the content of a display moved. */
  const scrolledBy = async (name, act) => {
    const { [name]: before } = (await mac()).scrolled;
    await act();
    let last = before;
    return until(`${name} to scroll and stop`, async () => {
      await sleep(300);
      const { [name]: now } = (await mac()).scrolled;
      const hasStopped = now !== before && now === last;
      last = now;
      return hasStopped && now - before;
    });
  };
  const wrong = [];
  /** A swipe takes the content along with the finger. A wheel moves it as many points as the browser's own page would move px. */
  const checkScrolls = async (name, now = displays) => {
    const { width, height, scale } = now.find((display) => display.name === name);
    const { at, video } = await place(0.5, 0.75);
    const { at: [from] } = await place(0, 0), { at: [to] } = await place(1, 0);
    const shown = (to - from) / width;
    const swiped = await scrolledBy(name, () => swipe(at, 300));
    await page.mouse.move(...at);
    const wheeled = await scrolledBy(name, () => page.mouse.wheel({ deltaY: 300 }));
    const onPage = swiped * shown;
    // H.264 allows for no more than 3840, see src/media/capture.rs.
    const pixels = Math.min(width * scale, 3840);
    const isRight = Math.abs(onPage - 300) <= 2 && Math.abs(wheeled - 300) <= 1 && video[0] === pixels;
    if (!isRight) wrong.push(`${name} ${width}x${height} @${scale}x`);
    console.log(`${isRight ? "ok " : "BAD"} scrolls on "${name}", ${width}x${height} @${scale}x, video ${video.join("x")}: a swipe of 300 px moved the content ${swiped} points, which are ${onPage.toFixed(1)} px of the page. A wheel by 300 moved it ${wheeled} points`);
  };
  // Swipes scroll in Touch mode. The mouse does the same in both.
  const useTouch = () => page.$eval("#direct", (button) => button.click());
  await useTouch();
  const times = [];
  for (const name of ["left", "above", "main", "left"]) {
    const started = Date.now();
    await choose(name);
    await shows(name);
    times.push(Date.now() - started);
    await checkClicks(name);
    await checkScrolls(name);
    await shot(name);
  }
  console.log(`    ${times.join(", ")} ms to the picture of another display`);

  // A button is held on one display while another one is chosen, and the hand moves on.
  await mac("forget");
  const { at } = await place(0.5, 0.75);
  await page.mouse.move(...at);
  await page.mouse.down();
  await page.mouse.move(at[0] + 20, at[1]);
  await until("the drag", async () => (await mac()).events.some(({ kind }) => kind === "drag"));
  // What keeps the display on must not be let go in between.
  const assertions = () => execFileSync("pmset", ["-g", "assertions"], { encoding: "utf8" }).split("\n").some((line) => line.includes(`pid ${host.pid}(`) && line.includes("PreventUserIdleDisplaySleep"));
  assert.ok(assertions());
  await choose("above");
  for (let i = 0; i < 10; i++) {
    await page.mouse.move(at[0] + 30 + i, at[1]);
    assert.ok(assertions(), "the displays stay on during the change");
  }
  await page.mouse.up();
  await shows("above");
  const { events } = await mac();
  assert.deepEqual([...new Set(events.map(({ wall }) => wall))], ["left"], "nothing of it lands on the new display");
  assert.equal(events.at(-1).kind, "up", "and the button is not held any more");
  console.log("ok  a drag ends where it was, and the displays stay on");

  // The display that is watched goes away, while a request waits.
  await page.click("#turn");
  const hook = spawn(WINGSEAT, ["hook", "--socket", socket, "claude"], { stdio: ["pipe", "ignore", "ignore"] });
  hook.stdin.end(JSON.stringify({ hook_event_name: "PreToolUse", tool_name: "Bash", tool_input: { command: "rm x" }, cwd: "/tmp" }));
  await page.waitForSelector("article");
  const denied = once(hook, "close");
  await Promise.all([mac("remove above"), page.click(".deny")]);
  assert.equal((await denied)[0], 2);
  await shows("main");
  await until("two displays to choose from", async () => (await names()).length === 2);
  await page.click("#turn");
  await page.waitForSelector("body.driving");
  await checkClicks("main", (await mac()).displays);
  console.log("ok  unplugged while watched: the request was denied, and the main display is back");

  // Other resolutions. The video of the second one is smaller than the display.
  await choose("left");
  await shows("left");
  for (const [width, height] of [[1280, 800], [2048, 1152]]) {
    const resized = await mac(`size left ${width} ${height} 2`);
    assert.equal(resized.displays.find(({ name }) => name === "left").width, width);
    await until("the new size", async () => (await names()).some(({ name }) => name.includes(`${width} × ${height}`)));
    await shows("left");
    await checkClicks("left", resized.displays);
    await checkScrolls("left", resized.displays);
    console.log(`ok  another resolution while watched: ${width}x${height}`);
  }

  // As on a MacBook, whose own display is there before Wingseat is.
  for (const [width, height] of [[1512, 982], [2048, 1152]]) {
    const { displays: now } = await mac(`size left ${width} ${height} 2`);
    const ended = once(host, "close");
    host.kill();
    await ended;
    await page.close();
    await start();
    await shows("main");
    await page.click("#turn");
    await page.waitForSelector("body.driving");
    await useTouch();
    const { value } = (await names()).find(({ name }) => name.includes(`${width} × ${height}`));
    await page.select("#displays", value);
    await shows("left");
    await checkClicks("left", now);
    await checkScrolls("left", now);
    console.log(`ok  a display that was there first: ${width}x${height}`);
  }
  // Only now, so that one run measures them all.
  assert.deepEqual(wrong, [], "scrolled too far or not far enough, or a picture without all of its pixels");
} finally {
  await browser.close();
  host.kill();
  tool.kill();
}
