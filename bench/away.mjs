// A phone that loses its connection while a request waits, and comes back. In a pretend iPhone (headless
// Chrome), through a proxy that really cuts the connection, with the real hook.
//
//   cargo build && npm --prefix bench install
//   node bench/away.mjs [--shots DIR]
//   node bench/away.mjs --too-long     # stays away until the two minutes are over
//
// It does not show what iOS does to a page in the background.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { connect, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import puppeteer from "puppeteer-core";

const { values: args } = parseArgs({ options: { shots: { type: "string" }, "too-long": { type: "boolean" } } });
const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const WINGSEAT = fileURLToPath(new URL("../target/debug/wingseat", import.meta.url));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** The way between the phone and the Mac. While it is cut, connections stay open and nothing gets through, as without a network. */
class Network {
  #ends = new Set();
  /** What the phone sent into a cut, with where it would have gone. */
  lost = [];
  isCut = false;
  constructor(port) {
    this.server = createServer((phone) => {
      if (this.isCut) return phone.destroy();
      const mac = connect(port, "127.0.0.1");
      const own = `127.0.0.1:${this.server.address().port}`;
      phone.on("data", (chunk) => {
        // The host checks that the page came from its own address.
        const text = chunk.toString("latin1").replaceAll(own, `127.0.0.1:${port}`);
        const bytes = Buffer.from(text, "latin1");
        this.isCut ? this.lost.push([mac, bytes]) : mac.write(bytes);
      });
      mac.on("data", (chunk) => this.isCut || phone.write(chunk));
      for (const [end, other] of [[phone, mac], [mac, phone]]) {
        this.#ends.add(end);
        end.on("error", () => {});
        end.on("close", () => this.isCut || other.destroy());
      }
    });
  }
  /** Works again. What was on its way arrives late, on the old connection. */
  restore() {
    this.isCut = false;
    for (const [mac, bytes] of this.lost) mac.writable && mac.write(bytes);
    for (const end of this.#ends) if (end.destroyed) this.#ends.delete(end);
  }
}

const browser = await puppeteer.launch({ executablePath: CHROME, headless: true });
const hosts = [];

async function start(name) {
  const socket = join(tmpdir(), `wingseat-away-${process.pid}-${name}`, "agent.sock");
  const host = spawn(WINGSEAT, ["host", "--socket", socket, "--listen", "127.0.0.1:0", "--test-pattern"], { stdio: ["ignore", "pipe", "pipe"] });
  hosts.push(host);
  const links = [];
  createInterface({ input: host.stdout }).on("line", (line) => links.push(new URL(line.slice(line.indexOf("http://")))));
  const terminal = [];
  createInterface({ input: host.stderr }).on("line", (line) => terminal.push(line));
  while (!links.length) await sleep(20);
  const network = new Network(links[0].port);
  await once(network.server.listen(0, "127.0.0.1"), "listening");
  const context = await browser.createBrowserContext();
  const page = await context.newPage();
  await page.setViewport({ width: 393, height: 692, deviceScaleFactor: 3, isMobile: true, hasTouch: true });
  page.on("pageerror", (error) => {
    console.error("page error:", error.message);
    process.exitCode = 1;
  });
  const open = (link) => page.goto(`http://127.0.0.1:${network.server.address().port}/${link.hash}`);
  await open(links[0]);
  const says = (text, timeout = 20_000) =>
    page.waitForFunction((text) => document.getElementById("state").textContent.includes(text), { timeout, polling: 50 }, text);
  await says("Watching");
  const buttons = () => page.$$eval("#bar button", (all) => all.filter((one) => one.checkVisibility()).map((one) => ({ text: one.textContent, right: one.getBoundingClientRect().right })));
  /** The real hook. Resolves to its exit code and what it told the agent. */
  const hook = (command, tool = "Bash") => {
    const child = spawn(WINGSEAT, ["hook", "--socket", socket, "claude"]);
    child.stdin.end(JSON.stringify({ hook_event_name: "PreToolUse", tool_name: tool, tool_input: { command }, cwd: "/tmp/demo" }));
    const said = [];
    for (const stream of [child.stdout, child.stderr]) stream.on("data", (chunk) => said.push(chunk));
    const ended = once(child, "close").then(([code]) => ({ code, text: Buffer.concat(said).toString() }));
    return Object.assign(ended, { isWaiting: async () => (await Promise.race([ended, sleep(300)])) === undefined });
  };
  const allow = async (index = 0) => {
    const button = `article:nth-of-type(${index + 1}) .allow`;
    await page.waitForSelector(`${button}:not([disabled], .confirm)`);
    await page.tap(button);
    await page.waitForSelector(`${button}.confirm:not([disabled])`);
    await page.tap(button);
  };
  const shot = (name) => args.shots && page.screenshot({ path: join(args.shots, `away-${name}.png`) });
  const clocks = () => page.$$eval(".clock", (clocks) => clocks.map((clock) => clock.textContent));
  const heldLine = () => terminal.findLast((line) => line.includes("held until"));
  return { page, buttons, network, links, terminal, open, says, hook, allow, shot, clocks, heldLine };
}

const seconds = (clock) => Number(/in (\d+) s/.exec(clock)[1]);

async function comesBack() {
  const { network, page, says, hook, allow, shot, clocks, heldLine } = await start("back");
  const before = hook("rm before");
  await page.waitForSelector("article");
  await sleep(700);
  const [left] = await clocks();
  network.isCut = true;
  // The network is gone, but the page does not know yet.
  await allow();
  assert.ok(network.lost.length, "the Allow is on its way");
  await says("Reconnecting");
  assert.equal(await page.$("article"), null, "nothing can be answered without a connection");
  await shot("lost");
  await sleep(9000);
  assert.match(heldLine(), /^1 request is held until \d\d:\d\d:\d\d,/);
  const meanwhile = hook("rm meanwhile");
  const read = hook("", "Read");
  assert.ok((await before.isWaiting()) && (await meanwhile.isWaiting()) && (await read.isWaiting()));
  assert.match(heldLine(), /^[23] requests are held/);

  network.restore();
  await says("2 requests waited while you were away.");
  await page.waitForFunction(() => document.querySelectorAll("article").length === 2);
  await sleep(700);
  await shot("back");
  const [first, second] = await clocks();
  assert.match(first, /^Waited for you\. Denied automatically in \d+ s$/);
  assert.ok(seconds(first) < seconds(left) - 10 && seconds(first) < seconds(second), "the clock went on");
  assert.equal((await read).code, 0);
  assert.ok(await before.isWaiting(), "the Allow from before the cut arrived late, and counts for nothing");

  await allow(0);
  const { code, text } = await before;
  assert.ok(code === 0 && text.includes('"allow"'));
  assert.ok(await meanwhile.isWaiting(), "that was for one request only");
  await page.waitForFunction(() => document.querySelectorAll("article").length === 1);
  await page.tap(".deny");
  assert.equal((await meanwhile).code, 2);
  console.log("ok  back after 13 s without a network: both requests are there, and only a new Allow counts");
}

async function losesControl() {
  const { network, page, says, hook, shot, buttons } = await start("control");
  // This host grants no control, so that no test moves the real mouse. The page believes it does.
  await page.evaluate(() => {
    const { parse } = JSON;
    JSON.parse = (text) => {
      const value = parse(text);
      return value?.type === "status" ? { ...value, can_control: true } : value;
    };
  });
  await page.tap("#turn");
  await says("The agent is paused.");
  const waiting = hook("rm paused");
  network.isCut = true;
  await says("Reconnecting");
  await sleep(8000);
  network.restore();
  await says("The agent is paused.");
  await page.waitForFunction(() => document.querySelector(".clock")?.textContent.includes("On hold"));
  await shot("paused");
  assert.ok(await waiting.isWaiting());
  assert.equal(await page.$eval(".allow", (button) => button.disabled), true);
  const shown = await buttons();
  assert.deepEqual(shown.map(({ text }) => text), ["Stop", "Hand back (1 waiting)", "Take control"]);
  assert.ok(shown.every(({ right }) => right <= 393), "they fit");
  await page.tap("#turn");
  await page.waitForSelector(".allow:not([disabled])");
  await page.tap("#stop");
  await page.waitForFunction(() => document.getElementById("stop").textContent === "Tap again to end");
  await sleep(500);
  await page.tap("#stop");
  const { code, text } = await waiting;
  assert.ok(code === 2 && text.includes("stopped"), text);
  console.log("ok  a pause is still there after the interruption, and Stop denies at once");
}

async function reloads() {
  const { page, links, open, says, hook } = await start("reload");
  const waiting = hook("rm reload");
  await page.waitForSelector("article");
  await page.reload();
  await says("Not connected");
  assert.ok(await waiting.isWaiting());
  await open(links.at(-1));
  await says("Watching");
  const { code, text } = await waiting;
  assert.ok(code === 2 && text.includes("disconnected"), text);
  console.log("ok  a new link is a new device: what waited for the old one is denied");
}

async function tooLong() {
  const { network, page, says, hook } = await start("long");
  const started = performance.now();
  const before = hook("rm before");
  await page.waitForSelector("article");
  network.isCut = true;
  await sleep(100_000);
  const meanwhile = hook("rm meanwhile");
  assert.equal((await before).code, 2);
  const after = (performance.now() - started) / 1000;
  assert.ok(after > 119 && after < 122, `${after} s`);
  assert.match((await meanwhile).text, /Nobody answered in time/);
  const gone = (performance.now() - started) / 1000;
  assert.ok(gone > 127 && gone < 134, `${gone} s`);
  assert.match((await hook("rm late")).text, /No one is watching/);
  network.restore();
  await says("Watching");
  assert.equal(await page.$("article"), null);
  console.log(`ok  too long: denied ${after.toFixed(1)} s after the question, and everything ${gone.toFixed(1)} s after the start`);
}

try {
  await Promise.all(args["too-long"] ? [tooLong()] : [comesBack(), losesControl(), reloads()]);
} catch (error) {
  console.error(error);
  process.exitCode = 1;
}
await browser.close();
hosts.forEach((host) => host.kill());
process.exit();
