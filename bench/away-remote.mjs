// A browser on another device that is frozen while requests wait, and then goes on. Over the real network.
//
//   cargo build --release && npm --prefix bench install
//   node bench/away-remote.mjs --listen 100.x.y.z [--rounds 20]     # on the Mac: prints a link, then asks
//   node bench/away-remote.mjs --view LINK [--rounds 20]            # on the other Mac, with bench/node_modules
//
// Each round asks once before the browser freezes and once while it is frozen. Then the first request
// gets an Allow and the second a Deny. After the rounds it stays away for longer than two minutes.
// Freezing stops every process of the browser, so its connections stay open and silent. iOS may do more.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const { values: args } = parseArgs({
  options: { listen: { type: "string" }, view: { type: "string" }, rounds: { type: "string", default: "20" } },
});
const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const rounds = Number(args.rounds);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function ask() {
  const binary = fileURLToPath(new URL("../target/release/wingseat", import.meta.url));
  const socket = join(tmpdir(), `wingseat-away-${process.pid}`, "agent.sock");
  const host = spawn(binary, ["host", "--socket", socket, "--listen", `${args.listen}:0`, "--test-pattern"], { stdio: ["ignore", "pipe", "inherit"] });
  createInterface({ input: host.stdout }).on("line", (line) => line.includes("http://") && console.log(line));
  const hook = (command) => {
    const child = spawn(binary, ["hook", "--socket", socket, "claude"]);
    child.stdin.end(JSON.stringify({ hook_event_name: "PreToolUse", tool_name: "Bash", tool_input: { command }, cwd: "/tmp/demo" }));
    const started = performance.now();
    const said = [];
    for (const stream of [child.stdout, child.stderr]) stream.on("data", (chunk) => said.push(chunk));
    return once(child, "close").then(([code]) => ({ code, text: Buffer.concat(said).toString(), after: (performance.now() - started) / 1000 }));
  };
  const watched = async (command) => {
    for (;;) {
      const answer = hook(command);
      // Wrapped, or the caller would wait for the answer itself.
      if ((await Promise.race([answer, sleep(400)])) === undefined) return { answer };
      await sleep(400);
    }
  };
  try {
    for (let round = 1; round <= rounds; round++) {
      const { answer: before } = await watched(`rm before-${round}`);
      await sleep(14_000);
      const [first, second] = await Promise.all([before, hook(`rm meanwhile-${round}`)]);
      const isRight = first.code === 0 && first.text.includes('"allow"') && second.code === 2;
      if (!isRight) process.exitCode = 1;
      console.log(`${isRight ? "ok " : "BAD"} ${round}: ${first.code} after ${first.after.toFixed(1)} s, ${second.code} after ${second.after.toFixed(1)} s ${isRight ? "" : first.text + second.text}`);
      // The page has to be seen empty in between.
      await sleep(3000);
    }
    const { answer } = await watched("rm too-long");
    const { code, after } = await answer;
    assert.ok(code === 2 && after > 119 && after < 122, `${code} after ${after} s`);
    console.log(`ok  too long: denied after ${after.toFixed(1)} s`);
  } finally {
    host.kill();
  }
}

async function view() {
  const { default: puppeteer } = await import("puppeteer-core");
  const browser = await puppeteer.launch({ executablePath: CHROME, headless: true, protocolTimeout: 300_000 });
  const signal = (name) => process.kill(-browser.process().pid, name);
  try {
    const [page] = await browser.pages();
    await page.setViewport({ width: 393, height: 692, deviceScaleFactor: 3, isMobile: true, hasTouch: true });
    await page.goto(args.view);
    const shows = (count) => page.waitForFunction((count) => document.querySelectorAll("article").length === count, { timeout: 60_000, polling: 50 }, count);
    const times = [];
    for (let round = 1; round <= rounds; round++) {
      await shows(1);
      await sleep(500 + Math.random() * 2000);
      const away = 18_000 + Math.random() * 72_000;
      signal("SIGSTOP");
      await sleep(away);
      signal("SIGCONT");
      const back = performance.now();
      await shows(2);
      times.push(performance.now() - back);
      console.log(`ok  ${round}: both there ${(times.at(-1) / 1000).toFixed(1)} s after ${(away / 1000).toFixed(0)} s away`);
      const allow = "article:first-of-type .allow";
      await page.waitForSelector(`${allow}:not([disabled], .confirm)`);
      await page.tap(allow);
      await page.waitForSelector(`${allow}.confirm:not([disabled])`);
      await page.tap(allow);
      await shows(1);
      await page.tap(".deny");
      await shows(0);
    }
    await shows(1);
    signal("SIGSTOP");
    await sleep(140_000);
    signal("SIGCONT");
    await page.waitForFunction(() => document.getElementById("state").textContent.includes("Watching"), { timeout: 60_000, polling: 50 });
    assert.equal(await page.$("article"), null, "what waited for too long is gone");
    times.sort((a, b) => a - b);
    console.log(`ok  too long: nothing is left to allow. Back after ${times.map((ms) => (ms / 1000).toFixed(1)).join(" ")} s`);
  } finally {
    signal("SIGCONT");
    await browser.close();
  }
}

await (args.view ? view() : ask());
process.exit();
