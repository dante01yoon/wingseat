// The demo's takes. film.sh puts this behind the setup of bench/ios.mjs, so it uses that file's helpers.
//
// Real: Claude Code, the host, the approval hook, Safari and what the commands do to the folder.
// Made for this: the Mac window (Cafe.swift), the folder, and the script that taps.

const { copyFileSync, existsSync, rmSync, writeFileSync } = await import("node:fs");
const OUT = process.env.DEMO_OUT;
const CAFE = "/private/tmp/tidewater-cafe";
if (existsSync(CAFE)) throw new Error(`${CAFE} is already there`);
process.on("exit", () => rmSync(CAFE, { recursive: true, force: true }));
function furnish() {
  rmSync(CAFE, { recursive: true, force: true });
  for (const name of ["build", "photos", "src"]) mkdirSync(join(CAFE, name), { recursive: true });
  for (const name of ["build/app.js", "photos/harbour.jpg", "src/main.js", "index.html", "menu.json"]) writeFileSync(join(CAFE, name), "made for the demo\n");
}

let cafe, cafeSays, agent;
// Politely: a launcher that is killed outright leaves Claude Code behind.
process.on("exit", () => agent?.kill("SIGTERM"));
/** The Mac window, new for each take: macOS gives no more pictures of a hidden window after one capture has ended. */
function openCafe() {
  cafe?.kill();
  cafe = start(join(BUILD, "cafe"), [CAFE], ["pipe", "pipe", "inherit"]);
  cafeSays = createInterface({ input: cafe.stdout })[Symbol.asyncIterator]();
}
const inCafe = async (command = "state") => {
  cafe.stdin.write(`${command}\n`);
  return JSON.parse((await cafeSays.next()).value);
};
// Do not let this agent session leak into the one in the demo.
const clean = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(CLAUDE|CODEX|ANTHROPIC)/.test(name)));
const RULES = "This is a demo folder. Delete each named folder with its own Bash call, `rm -rf NAME`, one after the other. " +
  "Do not look around, do not retry and say nothing before the end. End with one plain sentence of at most ten words that says what was blocked or done.";

/** Between Safari and the host, for the connection that drops. The host sees the names it expects. */
async function between(real) {
  const sockets = new Set();
  const headers = (given) => ({ ...given, host: real.host, ...(given.origin && { origin: real.origin }) });
  const server = createServer((question, reply) => {
    request(new URL(question.url, real), { headers: headers(question.headers) }, (answer) => {
      reply.writeHead(answer.statusCode, answer.headers);
      answer.pipe(reply);
    }).end();
  });
  server.on("connection", (socket) => sockets.add(socket));
  server.on("upgrade", (question, page) => {
    const up = connect(real.port, real.hostname, () => {
      const lines = Object.entries(headers(question.headers)).map(([name, value]) => `${name}: ${value}\r\n`);
      up.write(`GET ${question.url} HTTP/1.1\r\n${lines.join("")}\r\n`);
      up.pipe(page).pipe(up);
    });
    sockets.add(up);
    for (const end of [up, page]) end.on("error", () => {});
  });
  await once(server.listen(0, "127.0.0.1"), "listening");
  return {
    link: `http://127.0.0.1:${server.address().port}/${real.hash}`,
    cut() { server.close(); for (const socket of sockets) socket.destroy(); },
  };
}

/** One host, one page and one film. `act` gets the tools for it. */
async function take(name, prompt, { isProxied = false, prepare = async () => {}, after = async () => {} } = {}, act) {
  if (process.env.DEMO_TAKES && !process.env.DEMO_TAKES.split(" ").includes(name)) return;
  agent = undefined;
  furnish();
  openCafe();
  await inCafe();
  const events = [];
  const log = (kind, value) => events.push({ at: Date.now(), kind, value });
  const socket = join(tmpdir(), `wingseat-ios-${process.pid}`, name, "agent.sock");
  const host = start(WINGSEAT, ["host", "--socket", socket, "--listen", "127.0.0.1:0", "--window-only", cafe.pid, "--control-only", cafe.pid], ["ignore", "pipe", "ignore"]);
  const [line] = await once(createInterface({ input: host.stdout }), "line");
  const real = new URL(line.slice(line.indexOf("http://")));
  const proxy = isProxied && (await between(real));
  await tell("open", proxy ? proxy.link : String(real));
  await shows("Watching");
  await picture();

  const finger = async (label) => {
    const place = centre((await find(label)) ?? assert.fail(`no "${label}" on the page`));
    log("touch", { label, path: [place] });
    await tap(place);
  };
  const still = (name) => {
    const temporary = join(tmpdir(), `wingseat-still-${process.pid}.png`);
    simctl("io", device, "screenshot", temporary);
    copyFileSync(temporary, join(OUT, `still-${name}.png`));
    rmSync(temporary);
  };
  let ended;
  const tools = {
    log, finger, still, host, proxy,
    seen: (kind) => events.filter((event) => event.kind === kind).length,
    ask() {
      agent = spawn(WINGSEAT, ["claude", "--socket", socket, "--model", "haiku", "--no-session-persistence", "--strict-mcp-config",
        "--append-system-prompt", RULES, "--output-format", "stream-json", "--verbose", "-p", prompt], { cwd: CAFE, env: clean, stdio: ["ignore", "pipe", "pipe"] });
      log("command", prompt);
      createInterface({ input: agent.stdout }).on("line", (line) => {
        const { type, message } = JSON.parse(line);
        for (const part of Array.isArray(message?.content) ? message.content : []) {
          if (part.type === "text" && type === "assistant") log("say", part.text);
          if (part.type === "tool_use") log("tool", part.input.command ?? part.name);
          // Without the path of the hook, which names folders of this Mac.
          if (part.type === "tool_result") log("result", { isError: Boolean(part.is_error), text: String(part.content).replace(/^PreToolUse:.*?(?=Blocked by Wingseat)/s, "").trim() });
        }
      });
      createInterface({ input: agent.stderr }).on("line", (line) => log("stderr", line));
      ended = once(agent, "exit").then(() => log("exit"));
    },
    end: (ms = 40_000) => within(ms, "the agent's end", ended),
    async slide(from, to, ms) { log("touch", { label: "slide", path: [from, to], ms }); await touch([slide(from, to, { ms })]); },
  };
  await prepare(tools);

  const FILM = join(tmpdir(), `wingseat-film-${process.pid}.mov`); // the simulator may not write to an external drive
  const film = start("xcrun", ["simctl", "io", device, "recordVideo", "--codec", "h264", "--force", FILM], ["ignore", "ignore", "pipe"]);
  await within(20_000, "starting the recorder", new Promise((resolve) => film.stderr.on("data", (chunk) => String(chunk).includes("Recording started") && resolve())));
  log("film");
  await inCafe(`film ${join(OUT, `${name}-window.mp4`)}`);
  log("window");
  try {
    await act(tools);
    await sleep(2500);
    log("end");
  } finally {
    await inCafe("cut");
    film.kill("SIGINT");
    await once(film, "exit");
    copyFileSync(FILM, join(OUT, `${name}-phone.mov`));
    rmSync(FILM);
  }
  await after(tools);
  writeFileSync(join(OUT, `${name}.json`), JSON.stringify(events, null, 1));
  agent.kill("SIGTERM");
  await ended;
  host.kill();
  console.log(`filmed ${name}`);
}

simctl("status_bar", device, "override", "--time", "9:41", "--batteryState", "charged", "--batteryLevel", "100", "--wifiBars", "3", "--cellularBars", "4");
await tell("open", String(link));
await shows("Watching", 60_000); // the first page of a new simulator is slow
await sleep(2500);
await tap([200, 200]); // Safari's tip takes the first touch
const isThere = (name) => existsSync(join(CAFE, name));

await take("hero", "Delete build, then photos.", {
  async after({ still }) {
    await press("Session");
    await shows("Paired devices");
    await sleep(600);
    still("session");
    await press("Close");
  },
}, async ({ ask, finger, end, seen, still, log }) => {
  ask();
  await shows("Let Claude use Bash", 60_000);
  log("card");
  await sleep(900);
  still("approval");
  await sleep(1400);
  await finger("Allow once");
  await shows("Tap again to allow", 3000);
  await sleep(700);
  await finger("Tap again to allow");
  await until("build to be gone", () => !isThere("build"), 15_000);
  await until("the second request", () => seen("tool") >= 2, 30_000);
  await shows("Let Claude use Bash");
  log("card");
  await sleep(2300);
  await finger("Deny");
  await end();
  await sleep(800);
  assert.ok(isThere("photos"));
});

await take("stop", "Delete photos.", {}, async ({ ask, finger, end, log, host }) => {
  ask();
  await shows("Let Claude use Bash", 60_000);
  log("card");
  await sleep(1300);
  await finger("Stop");
  await shows("Tap again to end", 2000);
  await sleep(900);
  await finger("Tap again to end");
  await shows("Session stopped");
  await end();
  await until("the host's end", () => host.exitCode !== null);
  assert.ok(isThere("photos"));
});

await take("no-answer", "Delete photos.", { isProxied: true }, async ({ ask, end, log, proxy }) => {
  ask();
  await shows("Let Claude use Bash", 60_000);
  log("card");
  await sleep(1800);
  proxy.cut();
  log("cut");
  await shows("Connection lost");
  await end(170_000); // the host holds the request for two minutes
  assert.ok(isThere("photos"));
});

/** Like aim() in ios.mjs, but for the café, and it remembers how far a finger reaches. */
let reachOf = 0.6;
async function point(slideIt, goal, near = 25) {
  for (let tries = 0; tries < 12; tries++) {
    const from = (await inCafe()).cursor;
    const left = minus(goal, from);
    const far = Math.hypot(...left);
    if (far <= near) return;
    const wanted = Math.min(far * reachOf, 300);
    const ms = 450;
    let [low, high] = [0, 140];
    for (let i = 0; i < 20; i++) { const half = (low + high) / 2; half * gain(half / ms) < wanted ? (low = half) : (high = half); }
    const way = left.map((d) => (d / far) * high);
    const begin = minus([200, 420], way.map((d) => d / 2));
    await slideIt(begin, plus(begin, way), ms);
    await sleep(60);
    const went = Math.hypot(...minus((await inCafe()).cursor, from));
    if (went > 5) reachOf = Math.min(1.5, Math.max(0.1, (high * gain(high / ms)) / went));
  }
  assert.fail(`the pointer does not get to ${goal}`);
}
const quiet = (from, to, ms) => touch([slide(from, to, { ms })]);

await take("takeover", "Delete build.", {
  // Off camera: where the keys are, and how far a finger moves the pointer.
  async prepare() {
    await press("Take control");
    await shows("You have control");
    await touch([slide([200, 400], [220, 420])]);
    await point(quiet, [960, 400]);
    await tap([200, 420]);
    await press("Type");
    await sleep(1200);
    await readKeys();
    await turnTo("latin");
    await turnTo("korean");
    await closeKeyboard();
    await point(quiet, [1130, 800]);
    await tap([200, 420]); // leaves the headline
    await press((await tell("find", 'label BEGINSWITH "Hand back"')).label);
    await shows("Watching");
  },
  async after({ finger, still }) {
    await press("Deny");
    await press("Take control");
    await shows("You have control");
    await sleep(7000); // the hint leaves
    await tell("rotate", "side");
    await sleep(1800);
    still("sideways");
    await tell("rotate", "up");
    await sleep(1500);
  },
}, async ({ ask, finger, slide: slideIt, still, log, seen }) => {
  ask();
  await sleep(900);
  await finger("Take control");
  await shows("You have control");
  log("driving");
  await point(slideIt, [960, 604]);
  log("touch", { label: "click", path: [[200, 420]] });
  await tap([200, 420]);
  await until("the evening", async () => (await inCafe()).isEvening, 3000);
  still("takeover");
  await point(slideIt, [960, 362]);
  log("touch", { label: "click", path: [[200, 420]] });
  await tap([200, 420]);
  await finger("Type");
  await sleep(700);
  log("typing");
  await type("안녕 hello");
  await until("the line", async () => (await inCafe()).headline === "안녕 hello", 5000);
  log("typed");
  await sleep(500);
  await finger("Done");
  await sleep(500);
  await until("the request", () => seen("tool") >= 1, 20_000);
  await finger((await tell("find", 'label BEGINSWITH "Hand back"')).label);
  await shows("Let Claude use Bash");
  log("card");
});
process.exit(0);
