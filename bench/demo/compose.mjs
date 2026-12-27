// compose.mjs TAKES OUT [NAME...]: puts what film.sh filmed side by side, with captions.
// Writes OUT/NAME.mp4 and OUT/NAME.gif. Every change of speed is labelled in the picture.

import { execFile } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import puppeteer from "puppeteer-core";

const [takes, out, ...wanted] = process.argv.slice(2).map((path, i) => (i < 2 ? resolve(path) : path));
const FPS = 30;
/** How long the ring of a tap is shown, in seconds. */
const TOUCH = 0.35;
const ffmpeg = (...args) => promisify(execFile)("ffmpeg", ["-v", "error", "-y", ...args]);

/** For each take: where it starts, what it says from when on, and what runs faster, 2.5 times unless it says so. */
const PLANS = {
  hero: ({ nth }) => ({
    from: nth("card", 0) - 1.8,
    captions: [[0, "Claude Code wants to delete a folder."], [nth("card", 0), "It has to ask you first."], [nth("Allow once", 0), "Two taps to allow."], [nth("result", 0), "Allowed. It ran once."],
      [nth("card", 1), "The next one asks again."], [nth("Deny", 0), "Denied. It never runs."]],
  }),
  takeover: ({ nth }) => ({
    from: nth("command", 0),
    fast: [[nth("Type", 0) + 0.3, nth("typed", 0) - 0.2]],
    captions: [[0, "Need to step in?"], [nth("Take control", 0), "Take control. The agent waits."], [nth("click", 0), "Click."], [nth("click", 1), "Type, in any language."],
      [nth("Hand back", 0), "Hand back. Its request is still waiting for you."]],
  }),
  stop: ({ nth }) => ({
    from: nth("card", 0) - 1,
    captions: [[0, "Something looks wrong?"], [nth("Stop", 0), "One tap pauses the agent."], [nth("Tap again to end", 0), "A second one ends it."]],
  }),
  "no-answer": ({ nth }) => ({
    from: nth("card", 0) - 2.2,
    fast: [[nth("cut", 0) + 2.4, nth("result", 0) - 0.6, 60]],
    captions: [[0, "Claude Code asks to delete a folder."], [nth("cut", 0), "Your phone loses the connection."], [nth("cut", 0) + 1.8, "The request waits two minutes for it."],
      [nth("result", 0), "No answer means no."]],
  }),
};

const browser = await puppeteer.launch({ executablePath: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", headless: true });

async function compose(name) {
  const events = JSON.parse(readFileSync(join(takes, `${name}.json`), "utf8"));
  const zero = events.find(({ kind }) => kind === "film").at;
  for (const event of events) event.t = (event.at - zero) / 1000;
  const nth = (what, n) => events.filter(({ kind, value }) => kind === what || (kind === "touch" && value.label.startsWith(what)))[n]?.t ?? assertFail(`${name}: no ${what} ${n}`);
  const plan = PLANS[name]({ nth });
  const end = nth("end", 0);

  // Pieces of the take, each with its speed.
  const pieces = [];
  let from = plan.from;
  for (const [a, b, speed = 2.5] of plan.fast ?? []) { pieces.push({ from, to: a, speed: 1 }, { from: a, to: b, speed }); from = b; }
  pieces.push({ from, to: end, speed: 1 });
  const length = pieces.reduce((sum, { from, to, speed }) => sum + (to - from) / speed, 0);
  const locate = (t) => {
    for (const piece of pieces) {
      const lasts = (piece.to - piece.from) / piece.speed;
      if (t < lasts) return { at: piece.from + t * piece.speed, speed: piece.speed };
      t -= lasts;
    }
    return { at: end, speed: 1 };
  };

  const back = ({ at }) => {
    const past = events.filter(({ t }) => t <= at);
    const lines = [];
    for (const { kind, value, t } of past) {
      if (kind === "command") lines.push({ kind: "prompt", text: value });
      if (kind === "tool") lines.push({ kind: "tool", text: value, state: "waits" });
      // Once the finger is off the glass, not while it is still on its way.
      if (kind === "touch" && value.label === "Tap again to allow" && at > t + TOUCH) lines.at(-1).state = "allowed";
      if (kind === "result") lines.findLast(({ kind }) => kind === "tool").state = value.isError ? "blocked" : "done";
      if (kind === "say") lines.push({ kind: "say", text: value });
      if (kind === "stderr" && value.includes("stopped from the viewer")) lines.push({ kind: "ended", text: "ended" });
    }
    return { lines, caption: plan.captions.findLast(([t], i) => i === 0 || t <= at)[1] };
  };
  const top = ({ at, speed }) => {
    const label = speed > 1 ? `${speed}× speed` : "";
    for (const { kind, value, t } of events) {
      const lasts = (value?.ms ?? 0) / 1000;
      if (kind !== "touch" || at < t || at > t + lasts + TOUCH) continue;
      const part = lasts ? Math.min(1, (at - t) / lasts) : 0;
      const [a, b = a] = value.path;
      return { label, ring: a.map((x, i) => Math.round((x + (b[i] - x) * part) * 10) / 10) };
    }
    return { label };
  };

  const work = mkdtempSync(join(tmpdir(), "wingseat-compose-"));
  const page = await browser.newPage();
  await page.setViewport({ width: 1600, height: 1600 });
  await page.goto(new URL("frame.html", import.meta.url).href);
  /** One picture for each state, and a list for ffmpeg of how long each stays. */
  const layer = async (name, of) => {
    const list = [];
    let last;
    for (let frame = 0; frame < Math.round(length * FPS); frame++) {
      const now = of(locate(frame / FPS));
      if (JSON.stringify(now) === last) { list.at(-1).frames++; continue; }
      last = JSON.stringify(now);
      const path = join(work, `${name}-${list.length}.png`);
      await page.evaluate((name, now) => window.draw(name, now), name, now);
      await page.screenshot({ path, omitBackground: true });
      list.push({ path, frames: 1 });
    }
    const file = join(work, `${name}.txt`);
    writeFileSync(file, `${list.map(({ path, frames }) => `file '${path}'\nduration ${frames / FPS}`).join("\n")}\nfile '${list.at(-1).path}'\n`);
    return file;
  };
  const [under, over] = [await layer("back", back), await layer("top", top)];
  await page.close();

  const film = (input, shift, size, result) => [
    ...pieces.map(({ from, to, speed }, i) => `[${input}:v]fps=${FPS},tpad=stop_mode=clone:stop=-1,trim=${Math.max(0, from - shift)}:${to - shift},setpts=(PTS-STARTPTS)/${speed},fps=${FPS}[${result}${i}]`),
    `${pieces.map((_, i) => `[${result}${i}]`).join("")}concat=n=${pieces.length}:v=1,scale=${size}:flags=lanczos,setsar=1[${result}]`,
  ];
  const filter = [
    ...film(0, 0, "700:1522", "phone"),
    ...film(1, nth("window", 0), "740:416", "window"),
    `[2:v]fps=${FPS}[back]`, `[3:v]fps=${FPS}[top]`,
    "[back][phone]overlay=844:39:eof_action=repeat[a]", "[a][window]overlay=56:470:eof_action=repeat[b]", "[b][top]overlay=0:0,format=yuv420p[out]",
  ].join(";");
  const mp4 = join(out, `${name}.mp4`);
  await ffmpeg("-i", join(takes, `${name}-phone.mov`), "-i", join(takes, `${name}-window.mp4`), "-f", "concat", "-safe", "0", "-i", under, "-f", "concat", "-safe", "0", "-i", over,
    "-filter_complex", filter, "-map", "[out]", "-t", String(length), "-c:v", "libx264", "-crf", "18", "-movflags", "+faststart", mp4);
  // The red of Stop covers too little to get a colour of its own, so the palette is made from frames with a patch of it.
  await ffmpeg("-i", mp4, "-vf", "fps=12,scale=800:-1:flags=lanczos,split[a][b];[a]drawbox=0:0:120:120:0xff9a96:fill,drawbox=120:0:120:120:0xd9534f:fill,palettegen=max_colors=240[p];[b][p]paletteuse=dither=none:diff_mode=rectangle", join(out, `${name}.gif`));
  rmSync(work, { recursive: true });
  console.log(`${name}: ${length.toFixed(1)} s${pieces.filter(({ speed }) => speed > 1).map(({ from, to, speed }) => `, of which ${((to - from) / speed).toFixed(1)} s at ${speed}x`).join("")}`);
}
function assertFail(why) { throw new Error(why); }

mkdirSync(out, { recursive: true });
try {
  await Promise.all((wanted.length ? wanted : Object.keys(PLANS)).map(compose));
} finally {
  await browser.close();
}
