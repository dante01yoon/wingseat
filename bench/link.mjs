// Taps and picture over a slow link that this script simulates. Nothing about the Mac's own network
// changes, and no input goes to its mouse: the taps go to bench/ios/Target.swift alone.
//
//   CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true cargo build --release --target-dir target/bench
//   npm --prefix bench install
//   node bench/link.mjs [--rate 3] [--delay 80] [--queue 250] [--loss 0] [--jitter 0] [--taps 100] [--still]
//
// --rate   Mbit/s in each direction, for all packets together. 0 is no limit
// --delay  ms in each direction, so a round trip takes twice that
// --queue  ms that a packet may wait for the ones before it. The link drops what would wait longer
// --loss   percent of the video's packets that are lost on top of that
// --slides  a new picture every 2 s and none in between, as from a screen that stands still. Reports how
//          soon it is shown and how much of its detail is there before the next, instead of taps
// --jitter  up to this many ms, about 8 times a second, in which nothing arrives. Then all of it does at
//          once, as over Wi-Fi
// --echo IP:PORT  sends the video's packets to another machine and back on top of that, over the real network.
//          There, run:  node -e 'const s = require("dgram").createSocket("udp4"); s.on("message", (m, f) => s.send(m, f.port, f.address)); s.bind(47800)'
// --drop-to R  Mbit/s from halfway on. --still  the plain test pattern instead of grainy video
// --binary PATH  another build to measure. --check  fails if the bar in docs/ROADMAP.md is missed
//
// The page's TCP goes through the same link and queue. TCP bytes are never dropped, but the link
// stops reading them while its queue is full, so a loss that TCP would have to repair is missing.
//
// The clocks of the page, the host and the target are compared directly, not through the link.

import { execFileSync, spawn } from "node:child_process";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import { mkdirSync } from "node:fs";
import { connect, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import puppeteer from "puppeteer-core";
import { percentile } from "../web/pure.js";

const file = (path) => fileURLToPath(new URL(path, import.meta.url));
const text = (value) => ({ type: "string", default: value });
const flag = { type: "boolean", default: false };
const { values: args } = parseArgs({
  options: {
    rate: text("3"), delay: text("80"), queue: text("250"), loss: text("0"), jitter: text("0"), taps: text("100"), "drop-to": { type: "string" }, echo: { type: "string" },
    still: flag, slides: flag, check: flag, binary: text(file("../target/bench/release/wingseat")),
    chrome: text("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
  },
});
const HOME = "127.0.0.1";
const TAP_EVERY_MS = 350;
const PICTURE_WITHIN_MS = 20_000;
const SLIDE_MS = 2000;
const SETTLE_MS = 8000;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** What the page shows of each slide: when it was drawn, by its timecode, and how much detail it has. */
const watchSlides = (page, count, slideMs) =>
  page.evaluate(async (ms) => {
    const video = document.getElementById("screen");
    const canvas = Object.assign(document.createElement("canvas"), { width: 1920, height: 1080 });
    const context = canvas.getContext("2d", { willReadFrequently: true });
    const samples = [];
    const end = performance.now() + ms;
    while (performance.now() < end) {
      context.drawImage(video, 0, 0);
      const at = performance.now();
      const code = context.getImageData(0, 12, 48 * 24, 1).data;
      let drawn = 0;
      for (let bit = 0; bit < 48; bit++) drawn = drawn * 2 + (code[(bit * 24 + 12) * 4] > 128 ? 1 : 0);
      const { data } = context.getImageData(1000, 500, 400, 400);
      let detail = 0;
      for (let i = 4; i < data.length; i += 4) detail += Math.abs(data[i] - data[i - 4]);
      samples.push({ at, drawn: drawn / 1000, detail: detail / 160_000 });
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    return samples;
  }, count * slideMs);

/** One direction of the link: a queue in front of a wire. */
class Wire {
  rate = Number(args.rate);
  dropped = 0;
  #freeAt = 0;
  #travelling = [];
  #timer = null;
  #nextStall = 0;
  #openAt = 0;

  /** How long a packet would wait now, in ms. */
  get wait() {
    return Math.max(0, this.#freeAt - performance.now());
  }

  /** @param {number} bytes with headers @param {() => void} arrive */
  send(bytes, arrive) {
    const now = performance.now();
    this.#freeAt = Math.max(now, this.#freeAt) + (this.rate && (bytes * 8) / (this.rate * 1000));
    this.#travelling.push({ at: this.#freeAt + Number(args.delay), arrive });
    this.#timer ??= setTimeout(this.#deliver, this.#travelling[0].at - now);
  }

  sendOrDrop(bytes, arrive) {
    if (this.wait > Number(args.queue) || Math.random() * 100 < Number(args.loss)) this.dropped++;
    else this.send(bytes, arrive);
  }

  /** Holds everything back for a moment, again and again. */
  #stall() {
    const now = performance.now();
    if (now < this.#nextStall) return;
    this.#nextStall = now + Math.random() * 250;
    this.#openAt = now + Math.random() * Number(args.jitter);
  }

  #deliver = () => {
    this.#stall();
    if (performance.now() < this.#openAt) {
      this.#timer = setTimeout(this.#deliver, this.#openAt - performance.now());
      return;
    }
    while (this.#travelling[0]?.at <= performance.now()) this.#travelling.shift().arrive();
    const next = this.#travelling[0];
    this.#timer = next ? setTimeout(this.#deliver, Math.max(0, next.at - performance.now())) : null;
  };
}
const [up, down] = [new Wire(), new Wire()];
const UDP_HEADERS = 28;
const tcpBytes = (length) => length + 52 * Math.ceil(length / 1448);

async function forwardTcp(port) {
  const server = createServer({ noDelay: true }, (page) => {
    const host = connect({ port, host: HOME, noDelay: true });
    const pass = (from, to, wire) => {
      from.on("data", (data) => {
        wire.send(tcpBytes(data.length), () => to.writable && to.write(data));
        if (wire.wait <= Number(args.queue)) return;
        from.pause();
        setTimeout(() => from.resume(), Math.max(0, wire.wait - Number(args.queue)));
      });
      from.on("close", () => wire.send(52, () => to.destroy()));
      from.on("error", () => {});
    };
    pass(page, host, up);
    pass(host, page, down);
  });
  server.listen(0, HOME);
  await once(server, "listening");
  return server.address().port;
}

/** What sends a packet around by way of the other machine, if there is one. */
async function detour(deliver) {
  if (!args.echo) return deliver;
  const [address, port] = args.echo.split(":");
  const socket = createSocket("udp4").on("message", deliver);
  socket.bind(0);
  await once(socket, "listening");
  return (data) => socket.send(data, Number(port), address);
}

/** @returns {Promise<number>} where the page finds the host's video socket */
async function forwardUdp(port) {
  const [near, far] = [createSocket("udp4"), createSocket("udp4")];
  let page;
  const [toHost, toPage] = [await detour((data) => far.send(data, port, HOME)), await detour((data) => near.send(data, page, HOME))];
  near.on("message", (data, from) => {
    page = from.port;
    up.sendOrDrop(data.length + UDP_HEADERS, () => toHost(data));
  });
  far.on("message", (data) => down.sendOrDrop(data.length + UDP_HEADERS, () => toPage(data)));
  for (const socket of [near, far]) {
    socket.on("error", () => {});
    socket.bind(0, HOME);
    await once(socket, "listening");
  }
  return near.address().port;
}

const children = [];
process.on("exit", () => children.forEach((child) => child.kill("SIGKILL")));
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));
const start = (command, options, input) => {
  const child = spawn(command, options, { stdio: [input, "pipe", "inherit"] });
  children.push(child);
  return child;
};

mkdirSync(file("../target/link"), { recursive: true });
const TARGET = file(`../target/link/target-${process.pid}`);
execFileSync("xcrun", ["swiftc", "-swift-version", "5", file("ios/Target.swift"), "-o", TARGET], { stdio: "inherit" });
const target = start(TARGET, [], "pipe");
const targetSays = createInterface({ input: target.stdout })[Symbol.asyncIterator]();
const mac = async (command = "state") => {
  target.stdin.write(`${command}\n`);
  return JSON.parse((await targetSays.next()).value);
};
const socket = join(tmpdir(), `wingseat-link-${process.pid}`, "agent.sock");
const host = start(args.binary, ["host", "--socket", socket, "--listen", `${HOME}:0`, ...(args.still ? ["--test-pattern"] : ["--busy-pattern", args.slides ? SLIDE_MS : 16]), "--control-only", target.pid], "ignore");
const [line] = await once(createInterface({ input: host.stdout }), "line");
const link = new URL(line.slice(line.indexOf("http://")));

const browser = await puppeteer.launch({
  executablePath: args.chrome,
  headless: true,
  // The host answers only to its own address, so the page has to believe that it is there.
  args: [`--host-resolver-rules=MAP ${link.host} ${HOME}:${await forwardTcp(Number(link.port))}`],
});
/** Of one core, since the last call. The host draws the pattern too. */
let cpu = { at: 0, used: 0 };
const cpuPercent = () => {
  const time = execFileSync("ps", ["-o", "time=", "-p", host.pid], { encoding: "utf8" }).trim();
  const now = { at: performance.now(), used: time.split(/[-:]/).reduce((sum, part) => sum * 60 + Number(part), 0) };
  const percent = ((now.used - cpu.used) / (now.at - cpu.at)) * 100_000;
  cpu = now;
  return Number(percent.toFixed(1));
};
let missed = false;
try {
  const page = await browser.newPage();
  await page.setViewport({ width: 1280, height: 720 });
  page.on("pageerror", (error) => console.error("page error:", error.message));
  await page.exposeFunction("forwardUdp", forwardUdp);
  await page.evaluateOnNewDocument(() => {
    window.RTCPeerConnection = class extends RTCPeerConnection {
      constructor(...options) {
        super(...options);
        window.peer = this;
      }
      async setRemoteDescription({ type, sdp }) {
        const [, before, port] = sdp.match(/^(a=candidate:\S+ \d+ udp \d+ \S+ )(\d+)/im);
        const there = await window.forwardUdp(Number(port));
        return super.setRemoteDescription({ type, sdp: sdp.replaceAll(`${before}${port}`, `${before}${there}`) });
      }
    };
    window.taps = [];
    addEventListener("mousedown", ({ target }) => target.id === "screen" && window.taps.push(performance.now()), true);
  });
  const openedAt = performance.now();
  await page.goto(link.href);
  await page.waitForFunction(() => document.getElementById("screen").videoWidth > 0, { timeout: PICTURE_WITHIN_MS, polling: 20 }).catch(() => {
    throw new Error(`no picture within ${PICTURE_WITHIN_MS / 1000} s`);
  });
  const firstPictureMs = Math.round(performance.now() - openedAt);

  // The quickest of many questions says what another clock showed, to within half its round trip.
  const compare = async (ask) => {
    let best = { trip: Infinity };
    for (let i = 0; i < 50; i++) {
      const asked = performance.now();
      const answer = await ask();
      const trip = performance.now() - asked;
      if (trip < best.trip) best = { trip, offset: answer - asked - trip / 2 };
    }
    return best;
  };
  const pageClock = await compare(() => page.evaluate(() => performance.now()));
  const hostClock = await compare(async () => (await mac()).now / 1000);
  const toHost = hostClock.offset - pageClock.offset;

  if (args.slides) {
    await sleep(SETTLE_MS);
    cpuPercent();
    const samples = await watchSlides(page, 20, SLIDE_MS);
    const slides = [...Map.groupBy(samples, ({ drawn }) => drawn).values()].slice(1, -1);
    const middle = (values) => Number(percentile(values, 0.5).toFixed(1));
    const shownAfter = slides.map(([{ at, drawn }]) => at + toHost - drawn);
    console.log(JSON.stringify({
      link: `${args.rate} Mbit/s, ${args.delay} ms each way`, slidesShown: `${slides.length} of about 18`,
      shownAfterMs: { p50: middle(shownAfter), max: Number(Math.max(...shownAfter).toFixed(1)) },
      hostCpuPercentOfOneCore: cpuPercent(),
      detail: { atFirst: middle(slides.map((slide) => slide[0].detail)), atTheEnd: middle(slides.map((slide) => slide.at(-1).detail)), least: Number(Math.min(...slides.map((slide) => slide.at(-1).detail)).toFixed(1)) },
    }, null, 2));
    process.exit();
  }

  await page.evaluate(() => {
    window.frames = [];
    const screen = document.getElementById("screen");
    const collect = (_, { expectedDisplayTime, rtpTimestamp }) => {
      window.frames.push([expectedDisplayTime, rtpTimestamp]);
      screen.requestVideoFrameCallback(collect);
    };
    screen.requestVideoFrameCallback(collect);
    window.received = async () => {
      const video = [...(await window.peer.getStats()).values()].find(({ type }) => type === "inbound-rtp");
      return { at: performance.now(), bytes: video.bytesReceived, waited: video.jitterBufferDelay, emitted: video.jitterBufferEmittedCount, keyframes: video.keyFramesDecoded, received: video.framesReceived, decoded: video.framesDecoded, dropped: video.framesDropped, freezes: video.freezeCount };
    };
  });
  await page.waitForSelector("#turn:not([hidden])");
  await page.click("#turn");
  await page.waitForSelector("body.driving");
  await sleep(SETTLE_MS);
  await mac("forget");
  await page.evaluate(() => (window.taps.length = window.frames.length = 0));
  const before = await page.evaluate(() => window.received());
  const droppedBefore = down.dropped;
  cpuPercent();

  const { x, y } = await page.$eval("#screen", (video) => {
    const { left, top, width, height } = video.getBoundingClientRect();
    return { x: left + width / 2, y: top + height / 2 };
  });
  const rounds = Number(args.taps);
  for (let i = 0; i < rounds; i++) {
    if (args["drop-to"] && i === rounds >> 1) up.rate = down.rate = Number(args["drop-to"]);
    await page.mouse.click(x, y);
    await sleep(TAP_EVERY_MS * (0.5 + Math.random()));
  }
  const after = await page.evaluate(() => window.received());
  const cpuUsed = cpuPercent();
  // A late one is late, not lost.
  await sleep(3000);
  const { taps, frames } = await page.evaluate(() => ({ taps: window.taps, frames: window.frames }));
  const arrived = (await mac()).log.filter(({ kind }) => kind === "left down").map(({ at }) => at / 1000);
  if (arrived.length !== taps.length) throw new Error(`${taps.length} taps, and ${arrived.length} arrived`);

  const wrap = 2 ** 32;
  const shown = frames.map(([at, rtp]) => {
    const age = ((((at + toHost) * 90 - rtp) % wrap) + wrap) % wrap;
    return { at, age: (age > wrap / 2 ? age - wrap : age) / 90 };
  });
  const acted = taps.map((at, i) => arrived[i] - (at + toHost));
  // The first picture taken after the Mac had the tap: the first that could show what it did.
  const seen = taps.map((at, i) => (shown.find((frame) => frame.at + toHost - frame.age >= arrived[i])?.at ?? Infinity) - at);
  const during = shown.filter(({ at }) => at <= after.at);
  // The last one may not have ended yet.
  const gaps = during.map(({ at }, i) => (during[i + 1]?.at ?? after.at) - at);
  const summary = (values) => {
    const at = (fraction) => (values.length && Number.isFinite(percentile(values, fraction)) ? Math.round(percentile(values, fraction)) : "never");
    return { p50: at(0.5), p95: at(0.95), max: at(1) };
  };
  const seconds = (after.at - before.at) / 1000;
  const result = {
    link: `${args.rate}${args["drop-to"] ? ` then ${args["drop-to"]}` : ""} Mbit/s, ${args.delay} ms each way, queue ${args.queue} ms, loss ${args.loss} %, jitter ${args.jitter} ms`,
    picture: args.still ? "test pattern" : "grainy video",
    taps: taps.length,
    tapActedOnMs: summary(acted),
    tapSeenMs: summary(seen),
    pictureAgeMs: summary(during.map(({ age }) => age)),
    ofThatInTheBrowsersBufferMs: Math.round(((after.waited - before.waited) / (after.emitted - before.emitted)) * 1000),
    betweenPicturesMs: summary(gaps),
    fps: Number((during.length / seconds).toFixed(1)),
    framesPerSecond: Object.fromEntries(["received", "decoded", "dropped"].map((key) => [key, Number(((after[key] - before[key]) / seconds).toFixed(1))])),
    freezes: after.freezes - before.freezes,
    megabitsPerSecond: Number((((after.bytes - before.bytes) * 8) / 1e6 / seconds).toFixed(2)),
    keyframes: after.keyframes - before.keyframes,
    packetsDropped: down.dropped - droppedBefore,
    firstPictureMs,
    hostCpuPercentOfOneCore: cpuUsed,
    clockErrorMs: Number(((pageClock.trip + hostClock.trip) / 2).toFixed(1)),
  };
  console.log(JSON.stringify(result, null, 2));
  missed = !(result.tapActedOnMs.p95 <= 300 && result.betweenPicturesMs.max <= 1000);
} finally {
  await browser.close();
}
if (args.check && missed) console.error("the bar is missed");
process.exit(args.check && missed ? 1 : 0);
