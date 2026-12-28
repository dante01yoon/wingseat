// Capture-to-display latency, bitrate and host CPU, through the real page in Chrome.
//
//   cargo build --release && npm --prefix bench install
//   node bench/latency.mjs [--screen] [--headless] [--seconds 20] [--runs 1] [--shot file.png]
//
// --screen captures the real display instead of the test pattern. A small animated window is opened
// so there is something to capture; nothing captured is saved. --shot is for the test pattern only.
// --link URL measures against a host that is already running, for example on another machine. Copy this
// file and web/pure.js there, with the same folders, and start the host with --listen and its LAN address.
//
// Some Macs draw even an empty headless page at 10 to 25 Hz, and "fps" cannot be more. "framesPerSecond" says
// what arrived and was decoded.
//
// Without --headless it opens one window with a temporary profile, and closes it at the end. A run
// counts only if that window was in view all the time: a locked, sleeping or covered one fails.

import { execFileSync, spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import puppeteer from "puppeteer-core";
import { percentile } from "../web/pure.js";

const { values: args } = parseArgs({
  options: {
    screen: { type: "boolean", default: false },
    headless: { type: "boolean", default: false },
    seconds: { type: "string", default: "20" },
    runs: { type: "string", default: "1" },
    shot: { type: "string" },
    link: { type: "string" },
    chrome: { type: "string", default: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" },
  },
});
if (args.shot && (args.screen || args.link)) throw new Error("--shot would save a real screen");

const WARM_UP_MS = 3000;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** @returns {Promise<{link: string, pid?: number, stop(): void}>} */
async function startHost() {
  if (args.link) return { link: args.link, stop() {} };
  const socket = join(tmpdir(), `wingseat-bench-${process.pid}`, "agent.sock");
  const binary = new URL("../target/release/wingseat", import.meta.url).pathname;
  const source = args.screen ? [] : ["--test-pattern"];
  const options = ["host", "--socket", socket, "--listen", "127.0.0.1:0", ...source];
  const child = spawn(decodeURI(binary), options, { stdio: ["ignore", "pipe", "inherit"] });
  for await (const line of createInterface({ input: child.stdout })) {
    return { link: line.slice(line.indexOf("http://")), pid: child.pid, stop: () => child.kill() };
  }
  throw new Error("the host did not start");
}

/** CPU seconds used so far, from ps's [[dd-]hh:]mm:ss.cc. */
const cpuSeconds = (pid) =>
  execFileSync("ps", ["-o", "time=", "-p", pid], { encoding: "utf8" })
    .trim()
    .split(/[-:]/)
    .reduce((total, part) => total * 60 + Number(part), 0);

/** macOS keeps drawing windows behind the lock screen, where nobody sees them. */
function assertUnlocked() {
  if (args.headless || process.platform !== "darwin") return;
  const registry = execFileSync("ioreg", ["-n", "Root", "-d1"], { encoding: "utf8" });
  if (!registry.includes('"IOConsoleLocked" = No')) throw new Error("the screen is locked");
}

assertUnlocked();
const host = await startHost();
const browser = await puppeteer.launch({
  executablePath: args.chrome,
  headless: args.headless,
  defaultViewport: args.headless ? { width: 1280, height: 720 } : null,
  args: ["--window-size=960,620", "--window-position=0,60"],
  // Puppeteer's default would call a covered window visible.
  ignoreDefaultArgs: ["--disable-backgrounding-occluded-windows"],
});
try {
  const [page] = await browser.pages();
  // The page keeps its peer connection to itself, so catch it on the way in to read the bitrate.
  await page.evaluateOnNewDocument(() => {
    window.RTCPeerConnection = class extends RTCPeerConnection {
      constructor(...options) {
        super(...options);
        window.peer = this;
      }
    };
  });
  if (args.screen) {
    // Something that changes on every frame, or ScreenCaptureKit has nothing to deliver.
    await page.evaluateOnNewDocument(() => {
      addEventListener("DOMContentLoaded", () => {
        const dot = document.createElement("canvas");
        Object.assign(dot, { width: 60, height: 20 });
        dot.style = "position:fixed;left:0;bottom:0;z-index:9";
        document.body.append(dot);
        const context = dot.getContext("2d");
        const paint = (now) => {
          context.fillStyle = `hsl(${now % 360} 80% 50%)`;
          context.fillRect(0, 0, 60, 20);
          requestAnimationFrame(paint);
        };
        requestAnimationFrame(paint);
      });
    });
  }
  page.on("pageerror", (error) => console.error("page error:", error.message));
  const isVisible = () => page.evaluate(() => document.visibilityState === "visible");
  if (!(await isVisible())) console.error(`bring the window of process ${browser.process().pid} to the front`);
  // Not waitForFunction, which waits for a frame that a covered window never draws.
  for (let waited = 0; !(await isVisible()); waited += 200) {
    if (waited >= 20_000) throw new Error("the window is covered or on another desktop");
    await sleep(200);
  }
  await page.goto(host.link);
  await page.waitForFunction(() => /^\d+ ms$/.test(document.getElementById("latency").textContent), { timeout: 15_000, polling: 200 });
  await sleep(WARM_UP_MS);

  for (let run = 0; run < Number(args.runs); run++) {
    const cpuBefore = host.pid && cpuSeconds(host.pid);
    const result = await page.evaluate(async (ms) => {
      const video = document.getElementById("screen");
      let wasHidden = document.visibilityState !== "visible";
      const watch = () => (wasHidden ||= document.visibilityState !== "visible");
      document.addEventListener("visibilitychange", watch);
      const frames = [];
      const shownAt = [];
      let clockErrorMs;
      const collect = ({ detail }) => {
        frames.push(detail.ageMs);
        shownAt.push(performance.now());
        clockErrorMs = detail.clockErrorMs;
      };
      const { videoWidth, videoHeight } = video;
      const stats = async () => [...(await window.peer.getStats()).values()].find((stat) => stat.type === "inbound-rtp");
      const statsBefore = await stats();
      const before = video.getVideoPlaybackQuality();
      video.addEventListener("frameshown", collect);
      await new Promise((resolve) => setTimeout(resolve, ms));
      video.removeEventListener("frameshown", collect);
      document.removeEventListener("visibilitychange", watch);
      const after = video.getVideoPlaybackQuality();
      const statsAfter = await stats();
      const since = (key) => statsAfter[key] - statsBefore[key];
      const megabits = (since("bytesReceived") * 8) / 1e6;
      return {
        frames, shownAt, clockErrorMs, megabits, videoWidth, videoHeight, wasHidden,
        received: since("framesReceived"), decoded: since("framesDecoded"), unshown: since("framesDropped"), freezes: since("freezeCount"),
        bufferMs: (since("jitterBufferDelay") / since("jitterBufferEmittedCount")) * 1000,
        dropped: after.droppedVideoFrames - before.droppedVideoFrames,
        displayHz: await new Promise((resolve) => {
          const times = [];
          const step = (now) => (times.push(now) < 61 ? requestAnimationFrame(step) : resolve(60_000 / (times[60] - times[0])));
          requestAnimationFrame(step);
          setTimeout(resolve, 5000, 0);
        }),
      };
    }, args.seconds * 1000);
    const cpuAfter = host.pid && cpuSeconds(host.pid);

    assertUnlocked();
    if (result.wasHidden) throw new Error("the window was covered or hidden, so this run does not count");

    const at = (fraction) => Number(percentile(result.frames, fraction).toFixed(1));
    console.log(
      JSON.stringify({
        source: args.link ? "remote" : args.screen ? "screen" : "test pattern",
        browser: `${await browser.version()}${args.headless ? " headless" : ""}`,
        resolution: `${result.videoWidth}x${result.videoHeight}`,
        frames: result.frames.length,
        fps: Number((result.frames.length / args.seconds).toFixed(1)),
        framesPerSecond: Object.fromEntries(["received", "decoded", "unshown"].map((key) => [key, Number((result[key] / args.seconds).toFixed(1))])),
        freezes: result.freezes,
        browsersBufferMs: Number(result.bufferMs.toFixed(1)),
        longestPauseMs: Math.round(Math.max(...result.shownAt.slice(1).map((at, i) => at - result.shownAt[i]))),
        viewerRefreshHz: Math.round(result.displayHz),
        latencyMs: { min: at(0), p50: at(0.5), p95: at(0.95), max: at(1) },
        clockErrorMs: Number(result.clockErrorMs.toFixed(2)),
        dropped: result.dropped,
        megabitsPerSecond: Number((result.megabits / args.seconds).toFixed(2)),
        hostCpuPercentOfOneCore: host.pid && Number((((cpuAfter - cpuBefore) / args.seconds) * 100).toFixed(1)),
      }, null, 2),
    );
  }
  if (args.shot) await page.screenshot({ path: args.shot });
} finally {
  await browser.close();
  host.stop();
}
