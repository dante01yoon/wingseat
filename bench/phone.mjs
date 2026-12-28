// The page on a phone: approving by touch, gestures, typing, and coming back after an interruption.
//
//   cargo build && npm --prefix bench install && node bench/phone.mjs [--shots DIR]
//
// Chrome pretends to be an iPhone. The host is view-only, so nothing reaches this Mac's mouse or
// keyboard: the script reads what the page would send. Not a substitute for a real phone.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, writeFileSync } from "node:fs";
import { createConnection } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import puppeteer from "puppeteer-core";

const { values: args } = parseArgs({ options: { shots: { type: "string" } } });
const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const WINGSEAT = fileURLToPath(new URL("../target/debug/wingseat", import.meta.url));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** What Safari leaves of a 393x852 iPhone for the page, going by the iOS 26.5 Simulator. The last one is an estimate for a single tab. */
const PHONE = 393 * 852;
const UPRIGHT = { width: 393, height: 692 };
const UPRIGHT_TYPING = { width: 393, height: 391 };
const SIDEWAYS = { width: 750, height: 292 };
const SIDEWAYS_TYPING = { width: 750, height: 75 };

const socket = join(tmpdir(), `wingseat-phone-${process.pid}`, "agent.sock");
mkdirSync(dirname(socket), { mode: 0o700 });
/** What is plugged in: a number, and where it is in points. */
const displays = join(dirname(socket), "displays");
const plug = (...lines) => writeFileSync(displays, lines.join("\n"));
const [MAIN, LEFT] = ["1 0 0 1920 1080", "2 -1512 -200 1512 982"];
plug(MAIN);
const host = spawn(WINGSEAT, ["host", "--socket", socket, "--listen", "127.0.0.1:0", "--pattern-displays", displays], {
  stdio: ["ignore", "pipe", "inherit"],
});
const [line] = await once(createInterface({ input: host.stdout }), "line");
const browser = await puppeteer.launch({ executablePath: CHROME, headless: true });
const shot = (page, name) => args.shots && page.screenshot({ path: join(args.shots, `phone-${name}.png`) });

/** Asks like a hook does. Resolves to the host's reply. */
async function ask(command, tool = "Bash") {
  const agent = createConnection(socket);
  const hook = { hook_event_name: "PreToolUse", tool_name: tool, tool_input: { command, description: "Clean up" }, cwd: "/tmp/demo" };
  agent.write(`${JSON.stringify({ type: "ask", vendor: "claude", hook })}\n`);
  const [reply] = await once(createInterface({ input: agent }), "line");
  return JSON.parse(reply).type;
}

try {
  const page = await browser.newPage();
  await page.setViewport({ ...UPRIGHT, deviceScaleFactor: 3, isMobile: true, hasTouch: true });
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
      if (message.type === "offer") window.offered = message;
      if (message.type !== "input") return send.call(this, text);
      window.meantFor = message.picture;
      window.sent.push(message.event);
    };
    const { parse } = JSON;
    JSON.parse = (...input) => {
      const value = parse(...input);
      return value?.type === "status" ? { ...value, can_control: true, has_control: value.turn === "human" } : value;
    };
  });
  await page.goto(line.slice(line.indexOf("http://")));
  const says = (text) => page.waitForFunction((text) => document.getElementById("state").textContent.includes(text), { timeout: 15_000 }, text);
  await says("Watching");
  const sent = () => page.evaluate(() => window.sent.splice(0));
  const allow = () => page.$eval(".allow", (button) => ({ text: button.textContent, disabled: button.disabled }));

  /** What of the phone's screen the Mac's picture takes, black bars left out. */
  const share = (phone) =>
    page.evaluate((phone) => {
      const video = document.getElementById("screen");
      const [stage, box] = [document.getElementById("stage"), video].map((element) => element.getBoundingClientRect());
      const scale = Math.min(box.width / video.videoWidth, box.height / video.videoHeight);
      const [width, height] = [video.videoWidth * scale, video.videoHeight * scale];
      const [left, top] = [box.x + (box.width - width) / 2, box.y + (box.height - height) / 2];
      const along = (from, to, low, high) => Math.max(0, Math.min(to, high) - Math.max(from, low));
      return (along(left, left + width, stage.left, stage.right) * along(top, top + height, stage.top, stage.bottom)) / phone;
    }, phone);
  /** Every button in view is large enough for a finger, on the page, and on no other one. */
  const checkButtons = async (where) => {
    const { boxes, page: size } = await page.evaluate(() => ({
      // Not innerWidth: that grows with what sticks out.
      page: { width: document.documentElement.clientWidth },
      boxes: [...document.querySelectorAll("header :is(button, select), #bar button, article button")].filter((b) => b.checkVisibility()).map((b) => {
        const { x, y, width, height } = b.getBoundingClientRect();
        return { name: b.id === "displays" ? "the choice of the display" : b.textContent, x, y, width, height, isInStrip: Boolean(b.closest("#keys")) };
      }),
    }));
    assert.ok(boxes.length, where);
    for (const b of boxes) {
      assert.ok(b.width >= 44 && b.height >= 44, `${where}: ${b.name} is ${b.width}x${b.height}`);
      assert.ok(b.isInStrip || (b.x >= 0 && b.x + b.width <= size.width + 0.5), `${where}: ${b.name} is beside the page`);
    }
    for (const [i, a] of boxes.entries())
      for (const b of boxes.slice(i + 1))
        if (!a.isInStrip && !b.isInStrip)
          assert.ok(a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y, `${where}: ${a.name} is over ${b.name}`);
  };
  const resize = async (width, height) => {
    await page.setViewport({ width, height, deviceScaleFactor: 3, isMobile: true, hasTouch: true });
    await sleep(200);
  };

  const isWaiting = async (reply) => (await Promise.race([reply, sleep(300).then(() => "waiting")])) === "waiting";
  /** Taps Stop where it is, without scrolling to it, and checks that the agent is paused. A request it made is in the result. */
  const tapStop = async (where) => {
    const place = await page.$eval("#stop", (stop) => {
      const { x, y, width, height } = stop.getBoundingClientRect();
      const middle = [x + width / 2, y + height / 2];
      return stop.contains(document.elementFromPoint(...middle)) && middle;
    });
    assert.ok(place, `${where}: Stop can be tapped`);
    await page.touchscreen.tap(...place);
    await page.waitForFunction(() => document.getElementById("stop").textContent === "Tap again to end");
    const read = ask("", "Read");
    assert.ok(await isWaiting(read), `${where}: Stop pauses the agent`);
    return { read };
  };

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

  await checkButtons("a request");
  // If the page changes its shape, a tap that is on its way must not hit Allow.
  await page.tap(".allow");
  await sleep(700);
  assert.equal((await allow()).text, "Tap again to allow");
  await resize(UPRIGHT.width, UPRIGHT.height - 60);
  assert.equal((await allow()).disabled, true, "just after the page moved");
  await resize(UPRIGHT.width, UPRIGHT.height);
  await sleep(700);
  assert.deepEqual(await allow(), { text: "Allow once", disabled: false }, "the first tap is forgotten");

  // One tap, or a double tap, does not allow. A second, separate one does.
  await page.tap(".allow");
  await page.tap(".allow");
  await sleep(700);
  assert.deepEqual(await allow(), { text: "Tap again to allow", disabled: false });
  await page.$eval(".text", (box) => box.scrollTo(0, 0));
  await sleep(100);
  assert.deepEqual(await allow(), { text: "Tap again to allow", disabled: false }, "reading on inside the card changes nothing");
  await shot(page, "confirm");
  assert.equal(await Promise.race([reply, "waiting"]), "waiting");
  await sleep(5000);
  assert.equal((await allow()).text, "Allow once", "a single tap is forgotten");
  await page.tap(".allow");
  await page.waitForSelector(".allow.confirm:not([disabled])");
  await page.tap(".allow");
  assert.equal(await reply, "allow");
  console.log("ok  a long command has to be read, and takes two taps");

  // Whatever moves the card, the first tap is forgotten.
  const replies = [ask("rm 1")];
  const armFirst = async () => {
    await page.waitForSelector(".allow:not([disabled], .confirm)");
    await page.tap(".allow");
    await page.waitForSelector(".allow.confirm:not([disabled])");
  };
  await armFirst();
  replies.push(ask("rm 2"));
  await page.waitForSelector("article + article");
  await page.evaluate(() => new Promise(requestAnimationFrame));
  assert.deepEqual(await allow(), { text: "Allow once", disabled: true }, "another request moved the card");
  replies.push(ask("rm 3"), ask("rm 4"));
  await page.waitForFunction(() => document.querySelectorAll("article").length === 4);
  await armFirst();
  await page.evaluate(() => {
    document.getElementById("asks").scrollBy(0, 30);
    document.querySelector(".allow").click();
  });
  assert.ok(await isWaiting(replies[0]), "a tap just after scrolling allows nothing");
  assert.equal((await allow()).text, "Allow once");
  await page.$$eval(".deny", (buttons) => buttons.forEach((button) => button.click()));
  assert.deepEqual(await Promise.all(replies), Array(4).fill("deny"));
  console.log("ok  a card that moved needs both taps again");

  // The labels of Allow differ in length. That must not count as a move.
  await page.setViewport({ width: 240, height: 500, deviceScaleFactor: 3, isMobile: true, hasTouch: true });
  reply = ask("rm narrow");
  await page.waitForSelector("article");
  await armFirst();
  await sleep(700);
  await page.tap(".allow");
  assert.equal(await reply, "allow");
  await page.setViewport({ ...UPRIGHT, deviceScaleFactor: 3, isMobile: true, hasTouch: true });
  console.log("ok  two taps also allow on a narrow screen");

  // The network goes away for longer than the page waits, and comes back.
  reply = ask("rm b");
  await page.waitForSelector("article");
  host.kill("SIGSTOP");
  await says("Reconnecting");
  assert.equal(await page.$("article"), null);
  await shot(page, "reconnecting");
  host.kill("SIGCONT");
  await says("1 request waited while you were away.");
  await page.tap(".deny");
  assert.equal(await reply, "deny");
  await page.waitForFunction(() => /^\d+ ms$/.test(document.getElementById("latency").textContent), { timeout: 15_000 });
  console.log("ok  the page comes back by itself, and so does what was waiting");

  // Taking control while something waits: it is on hold and out of the way. Nothing can be allowed.
  reply = ask("rm d");
  await page.waitForSelector("article");
  await page.tap("#turn");
  await page.waitForSelector("body.driving");
  await page.waitForFunction(() => document.getElementById("turn").textContent.includes("(1 waiting)"));
  assert.equal(await page.$eval("article", (card) => card.checkVisibility()), false);
  await checkButtons("one waits");
  await page.tap("#turn");
  await page.waitForSelector("body:not(.driving) article");
  assert.equal((await allow()).disabled, true, "just after the card came back");
  await sleep(700);
  await page.tap(".deny");
  assert.equal(await reply, "deny");
  console.log("ok  a request that waits comes back unarmed");

  // Stop works although the page has not heard yet that the last tap handed back.
  await page.tap("#turn");
  await page.waitForSelector("body.driving");
  await page.evaluate(() => ["turn", "stop"].forEach((id) => document.getElementById(id).click()));
  const read = ask("", "Read");
  assert.ok(await isWaiting(read), "paused");
  await page.waitForSelector("body.driving");
  await page.tap("#turn");
  assert.equal(await page.$eval("#stop", (button) => button.textContent), "Stop", "handing back forgets the first tap");
  assert.notEqual(await read, "deny");
  await says("Watching");
  await page.tap("#session");
  await page.waitForSelector("dialog[open] #devices li");
  const paused = await tapStop("Session");
  await page.tap("#close");
  await page.tap("#turn");
  await paused.read;
  await says("Watching");
  console.log("ok  Stop right after Hand back, and over the open Session");

  // Stop. One tap only pauses.
  await page.tap("#stop");
  await page.tap("#stop");
  await page.waitForSelector("body.human");
  await sleep(600);
  assert.equal(await page.$eval("#stop", (button) => button.textContent), "Tap again to end");
  await sleep(4800);
  assert.equal(await page.$eval("#stop", (button) => button.textContent), "Stop");
  assert.equal(host.exitCode, null);
  console.log("ok  one tap on Stop, or a double tap, only pauses");

  // Gestures.
  await page.waitForSelector("body.driving");
  await sleep(200);
  await checkButtons("upright");
  const upright = await share(PHONE);
  await shot(page, "driving");
  const cdp = await page.createCDPSession();
  /** Each step is where the fingers are, relative to the middle of the picture's place. */
  const touch = async (steps, { hold = 0, pace = 16 } = {}) => {
    const middle = await page.$eval("#stage", (stage) => {
      const { x, y, width, height } = stage.getBoundingClientRect();
      return { x: x + width / 2, y: y + height / 2 };
    });
    const points = (step) => step.map(([x, y], id) => ({ x: middle.x + x, y: middle.y + y, id }));
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: points(steps[0]) });
    await sleep(hold);
    for (const step of steps.slice(1)) {
      await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: points(step) });
      await sleep(pace);
    }
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  };
  const summary = (events) => events.map(({ kind, button, down, clicks }) => [kind, button, down, clicks].filter((x) => x !== undefined).join(" "));
  const click = (name, clicks) => [`button ${name} true ${clicks}`, `button ${name} false ${clicks}`];
  const pointer = () => page.evaluate(() => {
    const [tip, stage] = ["pointer", "stage"].map((id) => document.getElementById(id).getBoundingClientRect());
    return { x: tip.x + 1 - stage.x, y: tip.y + 1 - stage.y, width: stage.width, height: stage.height };
  });

  // The pointer: it moves with the finger, wherever that is, and a tap anywhere clicks at it.
  await sent();
  await touch([[[0, 0]], [[-10, 0]], [[-20, 0]], [[-30, 0]]]);
  const moves = await sent();
  const there = moves.at(-1).at;
  assert.ok(moves.every(({ kind }) => kind === "move") && there[0] < 0.5 && Math.abs(there[1] - 0.5) < 0.001);
  await touch([[[90, 80]]]);
  const taps = await sent();
  assert.deepEqual(summary(taps), click("left", 1));
  assert.deepEqual(taps[0].at, there, "the click is where the pointer is, not the finger");
  await sleep(500);
  await touch([[[0, 0]]]);
  await touch([[[0, 0]]]);
  assert.deepEqual(summary(await sent()), [...click("left", 1), ...click("left", 2)]);
  await sleep(500);

  // A tap that rolls a little still clicks where the pointer was.
  await touch([[[0, 0]], [[3, 2]]]);
  const rolled = (await sent()).filter(({ kind }) => kind === "button");
  assert.deepEqual([rolled.length, rolled[0].at], [2, there]);
  await sleep(500);

  // Tap, then slide: a drag. It ends when the finger lifts.
  await touch([[[0, 0]]]);
  await touch([[[0, 0]], [[20, 0]], [[40, 0]]]);
  const drag = summary(await sent());
  assert.deepEqual([drag.slice(0, 3), drag.at(-1)], [[...click("left", 1), "button left true 1"], "button left false 1"]);
  assert.ok(drag.includes("move"));
  await sleep(500);

  // It can reach every edge of the Mac, stays in view, and takes the picture along.
  for (const [dx, dy, x, y] of [[-150, 0, 0, null], [150, 0, 1, null], [0, -150, null, 0], [0, 150, null, 1]]) {
    for (let i = 0; i < 8; i++) await touch([[[0, 0]], [[dx / 3, dy / 3]], [[(dx * 2) / 3, (dy * 2) / 3]], [[dx, dy]]]);
    const { at } = (await sent()).at(-1);
    assert.ok((x === null || at[0] === x) && (y === null || at[1] === y), `the edge at ${[dx, dy]}`);
    const tip = await pointer();
    assert.ok(tip.x >= 0 && tip.x <= tip.width && tip.y >= 0 && tip.y <= tip.height, "the pointer is in view");
  }

  // Two fingers scroll, and it runs out after they let go. A touch stops it, and clicks nothing.
  await touch([[[-20, 60], [20, 60]], [[-20, 30], [20, 30]], [[-20, 0], [20, 0]], [[-20, -30], [20, -30]]]);
  assert.ok((await sent()).every(({ kind, dy }) => kind === "scroll" && dy > 0), "swiping up scrolls down");
  await sleep(100);
  await touch([[[0, 0]]]);
  const glide = await sent();
  assert.ok(glide.length > 1 && glide.every(({ kind, dy }) => kind === "scroll" && dy > 0), "it glides, and the touch is no click");
  await sleep(200);
  assert.deepEqual(await sent(), [], "it has stopped");

  await touch([[[-20, 0], [20, 0]]]);
  assert.deepEqual(summary(await sent()), click("right", 1));

  await touch([[[-20, 0], [20, 0]], [[-30, 0], [30, 0]], [[-40, 0], [40, 0]], [[-60, 0], [60, 0]]]);
  assert.deepEqual(await sent(), [], "zooming touches nothing on the Mac");
  await shot(page, "zoomed");
  console.log("ok  pointer: move, tap, double tap, drag, edges, scroll, right click, zoom");

  // The other way, one tap away.
  await sleep(400);
  await page.tap("#direct");
  const showsAt = ([x, y]) => page.evaluate(([x, y]) => {
    const [video, stage] = ["screen", "stage"].map((id) => document.getElementById(id));
    const [box, place] = [video, stage].map((element) => element.getBoundingClientRect());
    const scale = Math.min(box.width / video.videoWidth, box.height / video.videoHeight);
    const [width, height] = [video.videoWidth * scale, video.videoHeight * scale];
    return [box.x + (box.width - width) / 2 + x * width - place.x - place.width / 2, box.y + (box.height - height) / 2 + y * height - place.y - place.height / 2];
  }, [x, y]);
  await touch([[[50, 30]]]);
  const direct = await sent();
  assert.deepEqual(summary(direct), click("left", 1));
  const [x, y] = await showsAt(direct[0].at);
  assert.ok(Math.hypot(x - 50, y - 30) < 1, "a tap lands where the finger is, also when zoomed in");
  await touch([[[0, 0]], [[0, -20]], [[0, -40]]]);
  assert.ok((await sent()).every(({ kind, dy }) => kind === "scroll" && dy > 0));
  await sleep(1500);
  await sent();
  await touch([[[0, 0]], [[30, 0]], [[60, 0]]], { hold: 600 });
  const held = summary(await sent());
  assert.deepEqual([held[0], held.at(-1)], ["button left true 1", "button left false 1"]);
  await touch([[[0, 0]]], { hold: 600 });
  assert.deepEqual(summary(await sent()), click("right", 1));
  await page.tap("#direct");
  console.log("ok  touch: tap, scroll, drag, right click");

  // The gesture ends with everything that may keep the fingers from being heard.
  await page.evaluate(() => addEventListener("pointerdown", ({ pointerId }) => (window.finger = pointerId), true));
  const causes = {
    "another mode": () => document.getElementById("direct").click(),
    "a page without focus": () => dispatchEvent(new Event("blur")),
    "a lost capture": () => document.getElementById("stage").releasePointerCapture(window.finger),
  };
  const { x: stageX, y: stageY } = await page.$eval("#stage", (stage) => stage.getBoundingClientRect().toJSON());
  const point = (x) => ({ touchPoints: [{ x: stageX + x, y: stageY + 200, id: 0 }] });
  for (const [cause, act] of Object.entries(causes)) {
    await sleep(400);
    await touch([[[0, 0]]]);
    await page.evaluate(() => document.querySelector("[data-hold=ShiftLeft]").click());
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", ...point(100) });
    for (const x of [110, 120]) await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", ...point(x) });
    assert.deepEqual(summary((await sent()).filter(({ down }) => down)).slice(-1), ["button left true 1"], cause);
    await page.evaluate(act);
    for (const x of [130, 140]) await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", ...point(x) });
    const ended = (await sent()).map(({ kind, code, button, down }) => `${code ?? button ?? kind} ${down}`);
    assert.deepEqual(ended.filter((event) => !event.startsWith("move")), ["left false", "ShiftLeft false"], cause);
    assert.ok(!ended.at(-1).startsWith("move"), `${cause}: the finger does nothing any more`);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    assert.deepEqual(await sent(), [], cause);
    if (cause === "another mode") await page.tap("#direct");
  }
  await touch([[[-20, 60], [20, 60]], [[-20, 30], [20, 30]], [[-20, 0], [20, 0]], [[-20, -30], [20, -30]]]);
  await page.evaluate(() => (document.getElementById("direct").click(), window.sent.splice(0)));
  await sleep(200);
  assert.deepEqual(await sent(), [], "it does not glide on in another mode");
  await page.tap("#direct");
  console.log("ok  a gesture ends with a change of mode, the focus and the capture");

  // Another display is plugged in, chosen, and unplugged.
  const picker = () => page.$eval("#displays", (select) => ({ isShown: select.checkVisibility(), value: select.value, names: [...select.options].map((option) => option.textContent) }));
  const isLive = () => page.waitForFunction(() => /^\d+ ms$/.test(document.getElementById("latency").textContent), { timeout: 15_000 });
  const meantFor = () => page.evaluate(() => window.meantFor);
  await checkButtons("one display");
  assert.equal((await picker()).isShown, false, "there is nothing to choose with one display");
  plug(MAIN, LEFT);
  await page.waitForSelector("#displays:not([hidden])");
  assert.deepEqual(await picker(), { isShown: true, value: "1", names: ["1: main, 1920 × 1080", "2: 1512 × 982"] });
  await checkButtons("two displays");
  await shot(page, "displays");
  assert.ok(await page.$("::-p-aria([name='Display to watch'][role='combobox'])"), "a screen reader finds it");
  await touch([[[0, 0]]]);
  const first = await meantFor();
  await sleep(500);
  await sent();
  // While something is dragged.
  await touch([[[0, 0]]]);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", ...point(100) });
  for (const x of [110, 120]) await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", ...point(x) });
  await sent();
  await page.select("#displays", "2");
  assert.deepEqual([summary(await sent()), await meantFor()], [["button left false 1"], first], "the drag ends on the old display");
  assert.equal(await page.evaluate(() => document.activeElement.id === "displays"), false, "the next keys go to the Mac");
  await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", ...point(130) });
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  assert.deepEqual(await sent(), []);
  await isLive();
  await touch([[[0, 0]]]);
  assert.deepEqual([await meantFor(), await page.evaluate(() => window.offered.display)], [first + 1, 2]);
  await sleep(500);
  // A real mouse lets go while there is no picture. A place that is not one would end the connection.
  await sent();
  const { x: overX, y: overY } = await page.evaluate(() => {
    const { x, y, width, height } = document.getElementById("stage").getBoundingClientRect();
    return { x: x + width / 2, y: y + height / 2 };
  });
  await page.mouse.move(overX, overY);
  await page.mouse.down();
  await page.evaluate(() => {
    const [select, video] = ["displays", "screen"].map((id) => document.getElementById(id));
    video.addEventListener("emptied", () => {
      window.sizeAtRelease = video.videoWidth;
      dispatchEvent(new MouseEvent("mouseup", { button: 0, clientX: 100, clientY: 100 }));
    }, { once: true });
    select.value = "1";
    select.dispatchEvent(new Event("change"));
  });
  await isLive();
  assert.equal(await page.evaluate(() => window.sizeAtRelease), 0);
  await page.mouse.up();
  const places = (await sent()).filter(({ kind }) => kind === "button");
  assert.deepEqual(summary(places), click("left", 1));
  assert.ok(places.every(({ at }) => at.every(Number.isFinite)), JSON.stringify(places));
  // A list that was closed without a choice does not keep the keys.
  await page.focus("#displays");
  await page.mouse.click(overX, overY);
  assert.notEqual(await page.evaluate(() => document.activeElement.id), "displays");
  // The reason why there is no picture may be long.
  await page.evaluate(() => {
    document.body.classList.add("lost", "failed");
    document.getElementById("latency").textContent = "No live picture: cannot capture the screen: it was not found. Allow it under System Settings > Privacy & Security > Screen Recording";
  });
  await checkButtons("a long reason");
  await shot(page, "displays-failed");
  await page.evaluate(() => document.body.classList.remove("failed"));
  await checkButtons("a long reason that does not last");
  await shot(page, "displays-lost");
  await page.evaluate(() => document.body.classList.remove("lost"));
  await isLive();
  // By keyboard. What it types there is not for the Mac.
  await sent();
  await page.focus("#displays");
  await page.keyboard.press("Digit1");
  assert.deepEqual(await sent(), []);
  await page.evaluate(() => document.activeElement.blur());
  if ((await picker()).value !== "2") await page.select("#displays", "2");
  await isLive();
  await resize(SIDEWAYS.width, SIDEWAYS.height);
  await checkButtons("two displays, sideways");
  assert.ok((await picker()).isShown);
  assert.ok((await share(PHONE)) > 0.45, "the picture stays large");
  await shot(page, "displays-sideways");
  await resize(UPRIGHT.width, UPRIGHT.height);
  // Unplugged, while a request waits.
  await page.tap("#turn");
  reply = ask("rm unplugged");
  await page.waitForSelector("article");
  plug(MAIN);
  await page.waitForSelector("#displays[hidden]");
  await page.tap(".deny");
  assert.equal(await reply, "deny");
  await isLive();
  assert.equal((await picker()).value, "1", "the main one is back");
  await page.tap("#turn");
  await page.waitForSelector("body.driving");
  await sleep(300);
  await sent();
  console.log("ok  choosing a display, by touch and by keyboard, and losing it");

  // Typing. The phone's keyboard takes the lower half.
  await page.tap("#keyboard");
  assert.equal(await page.evaluate(() => document.activeElement.id), "typing");
  await resize(UPRIGHT_TYPING.width, UPRIGHT_TYPING.height);
  await checkButtons("upright, typing");
  const typing = await share(PHONE);
  const tip = await pointer();
  assert.ok(tip.y > 40 && tip.y < tip.height - 40 && tip.x > 20 && tip.x < tip.width - 20, "the place where one types is in view");
  // This is how phone keyboards deliver text: without physical keys.
  await cdp.send("Input.insertText", { text: "안녕 hi" });
  await sleep(100);
  await shot(page, "typing");
  await page.keyboard.press("Backspace");
  await page.keyboard.press("Enter");
  await sleep(100);
  await cdp.send("Input.imeSetComposition", { text: "하", selectionStart: 1, selectionEnd: 1 });
  await cdp.send("Input.imeSetComposition", { text: "한", selectionStart: 1, selectionEnd: 1 });
  await cdp.send("Input.insertText", { text: "한" });
  await page.tap("[data-key=Escape]");
  const typed = await sent();
  assert.deepEqual(typed.filter(({ down }) => down !== false).map(({ text, code }) => text ?? code), ["안녕 hi", "Backspace", "\n", "한", "Escape"]);
  await cdp.send("Input.insertText", { text: "abc" });
  await sleep(100);
  await page.$eval("#typing", (field) => field.select());
  await cdp.send("Input.insertText", { text: " xyz" });
  await sleep(100);
  assert.deepEqual((await sent()).filter(({ down }) => down !== false).map(({ text, code }) => text ?? code), ["abc", "Backspace", "Backspace", "Backspace", " xyz"]);
  await page.tap("[data-key=Escape]");
  await sent();

  await page.tap("[data-hold=MetaLeft]");
  await checkButtons("command");
  await shot(page, "command");
  await page.tap("[data-key=KeyC]");
  assert.deepEqual((await sent()).map(({ code, down }) => `${code} ${down}`), ["MetaLeft true", "KeyC true", "KeyC false", "MetaLeft false"]);
  assert.equal(await page.evaluate(() => document.activeElement.id), "typing", "the keyboard stays open");
  await page.tap("[data-hold=ShiftLeft]");
  await touch([[[0, -40]]]);
  assert.deepEqual((await sent()).map(({ code, button, down }) => `${code ?? button} ${down}`), ["ShiftLeft true", "left true", "left false", "ShiftLeft false"]);
  console.log("ok  typing, deleting, composing Korean, special keys, copy, a click with Shift");

  await page.$eval("#typing", (field) => field.blur());
  await resize(SIDEWAYS.width, SIDEWAYS.height);
  await checkButtons("sideways");
  const sideways = await share(PHONE);
  await shot(page, "sideways");
  await page.tap("[data-hold=MetaLeft]");
  await page.$eval("#bar", (bar) => bar.scrollTo(0, bar.scrollHeight));
  await shot(page, "sideways-command");
  await tapStop("sideways with ⌘");
  await page.$eval("#bar", (bar) => bar.scrollTo(0, 0));
  await page.tap("[data-hold=MetaLeft]");
  await page.tap("#keyboard");
  await resize(SIDEWAYS_TYPING.width, SIDEWAYS_TYPING.height);
  const strip = await share(PHONE);
  await shot(page, "sideways-typing");
  await page.waitForFunction(() => document.getElementById("stop").textContent === "Stop");
  await tapStop("sideways, typing");
  await page.$eval("#typing", (field) => field.blur());
  await resize(UPRIGHT.width, UPRIGHT.height);
  const percent = (value) => `${(value * 100).toFixed(1)} %`;
  console.log(`    the picture takes ${percent(upright)} of the phone upright, ${percent(typing)} with the keyboard, ${percent(sideways)} sideways, ${percent(strip)} with the keyboard`);
  assert.ok(typing > 0.37 && upright > 0.6 && sideways > 0.45, "the picture is large");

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
