// Reloading the page in a real browser: when it comes back by itself, and when it must not.
//
//   cargo build && npm --prefix bench install
//   node bench/reload.mjs                                 # a browser on this Mac: needs a new link
//   node bench/reload.mjs --view LINK --expect tab        # run on another device, over Tailscale
//   node bench/reload.mjs --view LINK --expect none       # run on another device, over the LAN
//
// For the last two, start `wingseat host --test-pattern --listen IP:PORT` on the Mac. With "tab",
// press Ctrl-\ there when the script says so. A crashed tab stands in for one that a phone discarded.

import assert from "node:assert/strict";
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
    view: { type: "string" },
    expect: { type: "string", default: "page" },
    chrome: { type: "string", default: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" },
  },
});
const NOTES = { tab: "comes back by itself", page: "on the Mac", none: "not encrypted" };
const KEY = "wingseat-way-back";
assert.ok(args.expect in NOTES, "--expect is tab, page or none");

async function startHost() {
  const socket = join(tmpdir(), `wingseat-reload-${process.pid}`, "agent.sock");
  const binary = fileURLToPath(new URL("../target/debug/wingseat", import.meta.url));
  const options = ["host", "--socket", socket, "--listen", "127.0.0.1:0", "--test-pattern"];
  const host = spawn(binary, options, { stdio: ["ignore", "pipe", "inherit"] });
  const lines = createInterface({ input: host.stdout })[Symbol.asyncIterator]();
  const nextLink = async () => (await lines.next()).value.replace(/.*(?=http:)/, "");
  return { host, nextLink, link: await nextLink() };
}

const { host, link, nextLink } = args.view ? { link: args.view } : await startHost();
const browser = await puppeteer.launch({ executablePath: args.chrome, headless: true });
const says = (page, text, timeout = 15_000) =>
  page.waitForFunction((text) => document.getElementById("state")?.textContent.includes(text), { timeout, polling: 50 }, text);
const stored = (page) => page.evaluate((key) => sessionStorage.getItem(key), KEY);
const isLive = (page) =>
  page.waitForFunction(() => /^\d+ ms$/.test(document.getElementById("latency").textContent), { timeout: 15_000, polling: 50 });

try {
  const [page] = await browser.pages();
  await page.goto(link);
  await says(page, "Watching");
  await page.click("#session");
  await page.waitForFunction((note) => document.getElementById("reload").textContent.includes(note), {}, NOTES[args.expect]);
  console.log(`ok  the page says what a reload does (${args.expect})`);

  if (args.expect === "tab") {
    const spent = await stored(page);
    assert.ok(spent);
    let last = spent;
    const times = [];
    for (let i = 0; i < 5; i++) {
      const start = performance.now();
      await page.reload();
      await says(page, "Watching");
      times.push(Math.round(performance.now() - start));
      await isLive(page);
      const next = await stored(page);
      assert.ok(next && next !== last, "every return brings a new secret");
      last = next;
    }
    console.log(`ok  5 reloads: watching again after ${times.join(", ")} ms, and each time a picture followed`);

    const cdp = await browser.target().createCDPSession();
    const { targetInfos } = await cdp.send("Target.getTargets");
    const { targetId } = targetInfos.find(({ type, url }) => type === "page" && url.startsWith("http"));
    const crashed = once(page, "error");
    const session = await page.createCDPSession();
    session.send("Page.crash").catch(() => {});
    await crashed;
    await session.send("Page.reload");
    const reborn = await (await browser.waitForTarget((target) => target._targetId === targetId)).page();
    await says(reborn, "Watching");
    assert.notEqual(await stored(reborn), last);
    console.log("ok  a tab whose process died came back");

    const thief = await browser.newPage();
    await thief.goto(new URL("/", link).href);
    await says(thief, "Not connected");
    assert.equal(await stored(thief), null, "another tab does not see it");
    await thief.evaluate((key, secret) => sessionStorage.setItem(key, secret), KEY, spent);
    await thief.reload();
    await says(thief, "Not connected");
    assert.equal(await stored(thief), null, "a refused secret is deleted");
    await says(reborn, "Watching");
    console.log("ok  a spent secret opens nothing, and the page that is watching stays");

    console.log("now press Ctrl-\\ in the host's terminal");
    await says(reborn, "Not connected", 60_000);
    assert.equal(await stored(reborn), null);
    await reborn.reload();
    await says(reborn, "Not connected");
    console.log("ok  the Mac took it back");
  } else {
    assert.equal(await page.evaluate(() => sessionStorage.length + localStorage.length), 0);
    await page.reload();
    await says(page, "Not connected");
    await says(page, "Tailscale");
    console.log("ok  nothing was stored, and a reload needs a new link");
    if (nextLink) {
      await page.goto(await nextLink());
      await says(page, "Watching");
      console.log("ok  the new link works in the same tab");
    }
  }
} finally {
  await browser.close();
  host?.kill();
}
