// How fast a question reaches the page, and how fast "Take control" pauses the agent.
//
//   cargo build --release && npm --prefix bench install
//   node bench/approval.mjs [--rounds 200]                      # viewer on this Mac
//   node bench/approval.mjs --listen 100.x.y.z                  # prints a link and waits
//   node approval.mjs --view LINK                               # run this on the other device
//
// Every number is a round trip on one clock, so it is an upper bound and needs no clock sync:
//   ask     start of the real hook process, to its exit after the page drew the card and denied it
//   pause   click in the page, to the page drawing the answer. The gate closes before it answers

import { spawn } from "node:child_process";
import { once } from "node:events";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import puppeteer from "puppeteer-core";

const { values: args } = parseArgs({
  options: {
    rounds: { type: "string", default: "200" },
    listen: { type: "string" },
    view: { type: "string" },
    chrome: { type: "string", default: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" },
  },
});
const rounds = Number(args.rounds);
const summary = (values) => {
  const sorted = values.toSorted((a, b) => a - b);
  const at = (fraction) => Number(sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * fraction))].toFixed(1));
  return { n: values.length, p50: at(0.5), p95: at(0.95), max: at(1) };
};

/** Opens the page, measures pausing, then denies every card as soon as it has been drawn. */
async function view(link) {
  const browser = await puppeteer.launch({ executablePath: args.chrome, headless: true });
  const page = await browser.newPage();
  await page.setViewport({ width: 393, height: 852, deviceScaleFactor: 3, isMobile: true, hasTouch: true });
  await page.goto(link);
  await page.waitForFunction(() => /^\d+ ms$/.test(document.getElementById("latency").textContent));
  const pauses = await page.evaluate(async (rounds) => {
    const drawn = () => new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve)));
    const turnIs = (isHuman) =>
      new Promise((resolve) => {
        const check = () => document.body.classList.contains("human") === isHuman && (observer.disconnect(), resolve());
        const observer = new MutationObserver(check);
        observer.observe(document.body, { attributes: true });
        check();
      });
    const times = [];
    for (let i = 0; i < rounds; i++) {
      const start = performance.now();
      document.getElementById("turn").click();
      await turnIs(true);
      await drawn();
      times.push(performance.now() - start);
      document.getElementById("turn").click();
      await turnIs(false);
    }
    const deny = async () => {
      const card = document.querySelector("article:not([data-seen])");
      if (!card) return;
      card.dataset.seen = "";
      await drawn();
      card.querySelector(".deny").click();
    };
    new MutationObserver(deny).observe(document.getElementById("asks"), { childList: true });
    document.title = "ready";
    return times;
  }, rounds);
  console.log(JSON.stringify({ pauseMs: summary(pauses) }));
  return { browser, page };
}

if (args.view) {
  const { browser, page } = await view(args.view);
  await page.waitForFunction(() => document.getElementById("state").textContent.includes("lost"), { timeout: 0 });
  await browser.close();
} else {
  const socket = join(tmpdir(), `wingseat-approval-${process.pid}`, "agent.sock");
  const binary = fileURLToPath(new URL("../target/release/wingseat", import.meta.url));
  const host = spawn(binary, ["host", "--socket", socket, "--listen", `${args.listen ?? "127.0.0.1"}:0`, "--test-pattern"], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  const [line] = await once(createInterface({ input: host.stdout }), "line");
  const link = line.slice(line.indexOf("http://"));
  /** @returns {Promise<{ms: number, code: number}>} */
  const ask = async () => {
    const start = performance.now();
    const hook = spawn(binary, ["hook", "--socket", socket, "claude"], { stdio: ["pipe", "ignore", "pipe"] });
    hook.stdin.end(JSON.stringify({ hook_event_name: "PreToolUse", tool_name: "Bash", tool_input: { command: "rm x" }, cwd: "/" }));
    const [code] = await once(hook, "exit");
    return { ms: performance.now() - start, code };
  };
  let viewer;
  if (args.listen) {
    console.log(link);
    // Denied at once while nobody watches or nobody answers yet. Wait for a slower "no".
    await once(process.stdin.resume(), "data");
  } else {
    viewer = await view(link);
  }
  const results = [];
  for (let i = 0; i < rounds; i++) results.push(await ask());
  console.log(JSON.stringify({ askMs: summary(results.map(({ ms }) => ms)), ranAfterDeny: results.filter(({ code }) => code !== 2).length }));
  await viewer?.browser.close();
  host.kill();
  process.exit();
}
