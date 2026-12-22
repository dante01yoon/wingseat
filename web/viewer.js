import { Card, show } from "./cards.js";
import { Connection } from "./connection.js";
import { forwardInput } from "./input.js";
import { percentile, reloadNote } from "./pure.js";
import { forwardTouch, forwardTyping } from "./touch.js";
import { ScreenVideo } from "./video.js";

const LATENCY_WINDOW = 120;

const $ = (id) => document.getElementById(id);
const [state, latency, turn, stop, session, screen, asks, typing, details] =
  ["state", "latency", "turn", "stop", "session", "screen", "asks", "typing", "details"].map($);

let status = null;
let device = null;
let isOver = false;
/** @type {ScreenVideo | null} */
let video = null;
/** Why there is no live picture, if there is none. @type {string | null} */
let pictureLost = null;
/** @type {Map<number, Card>} */
const cards = new Map();

// The token works once. Take it out of the address bar and this tab's history entry.
const token = location.hash.slice(1);
history.replaceState(null, "", location.pathname);
// A newer link opened in this tab only changes the fragment, which does not load the page again.
addEventListener("hashchange", () => location.reload());

const isDriving = () => status?.turn === "human" && status.can_control;

const connection = new Connection(token, {
  async open() {
    video = new ScreenVideo(screen, (isLive) => showPictureLost(isLive ? null : "connection interrupted"));
    // A quick burst finds a fast round trip for the clock.
    for (let i = 0; i < 10; i++) setTimeout(connection.ping, i * 50);
    connection.send("offer", { sdp: await video.offer() });
  },
  message: (message) => handlers[message.type](message),
  lost(isBusy) {
    clear();
    state.textContent = isBusy ? "Another device is watching. Waiting for it to leave…" : "Connection lost. Waiting actions are denied. Reconnecting…";
    showPictureLost("reconnecting");
  },
  over: (why) =>
    end(why === "replaced" ? "This session continues in another tab. If it does not, reload this one." : "Not connected, so nothing gets approved. Open the newest link printed on the Mac. A page comes back after a reload only if it was opened on another device over Tailscale."),
});

const handlers = {
  welcome: (message) => (device = message.device),
  status: render,
  answer: ({ sdp }) => video.accept(sdp),
  pong: (message) => video.syncClock(message),
  video_failed: ({ reason }) => showPictureLost(reason),
  session: showSession,
  stopping: () => (state.textContent = "Stopping the agent…"),
  stopped({ clean }) {
    connection.close();
    end(clean ? "Session stopped." : "No more actions are allowed, but some of the agent's processes may still be running. Check the Mac.");
  },
};

/** Approvals go on without a picture, but a frozen one must not pass for a live one. */
function showPictureLost(reason) {
  if (isOver) return;
  pictureLost = reason;
  screen.classList.toggle("lost", reason !== null);
  latency.textContent = reason === null ? "" : `No live picture: ${reason}`;
}

/** Nothing that needs a connection stays on the page. */
function clear() {
  status = null;
  video?.close();
  video = null;
  cards.clear();
  asks.replaceChildren();
  details.close();
  turn.hidden = stop.hidden = session.hidden = true;
  document.body.classList.remove("human", "driving");
}

/** The first reason wins. */
function end(reason) {
  if (isOver) return;
  clear();
  showPictureLost("");
  isOver = true;
  latency.textContent = "";
  state.textContent = reason;
}

function render(next) {
  status = next;
  const isHuman = status.turn === "human";
  document.body.classList.toggle("human", isHuman);
  document.body.classList.toggle("driving", isDriving());
  state.textContent = isHuman
    ? status.can_control ? "You have control. The agent is paused." : "The agent is paused."
    : status.asks.length ? "The agent is waiting for you." : "Watching. The agent may act.";
  turn.textContent = isHuman ? "Hand back to agent" : status.can_control ? "Take control" : "Pause agent";
  turn.hidden = stop.hidden = session.hidden = false;
  renderAsks(isHuman);
  if (details.open) connection.send("session");
}

/** Cards are kept across updates so that focus, scroll position and a first tap survive. */
function renderAsks(isHuman) {
  const waiting = new Set(status.asks.map((ask) => ask.id));
  for (const [id, card] of cards) {
    if (waiting.has(id)) continue;
    card.element.remove();
    cards.delete(id);
  }
  for (const ask of status.asks) {
    if (!cards.has(ask.id)) {
      const card = new Card($("ask"), ask, (allow) => connection.send("decide", { id: ask.id, allow }));
      cards.set(ask.id, card);
      asks.append(card.element);
    }
    cards.get(ask.id).update(performance.now() + ask.expires_in_ms, isHuman);
  }
}
setInterval(() => cards.forEach((card) => card.tick()), 1000);

const OUTCOMES = { asked: "Asked", allowed: "Allowed", denied: "Denied", withdrawn: "Withdrawn" };

function showSession({ devices, actions }) {
  $("reload").textContent = reloadNote(connection.wayBack);
  $("actions").replaceChildren(
    ...actions.map(({ at, outcome, tool, summary, reason, device }) => {
      const item = document.createElement("li");
      const what = document.createElement("code");
      show(what, `${tool}: ${summary}`);
      const by = device ? ` by ${device.name} ${device.id}` : "";
      item.append(`${new Date(at).toLocaleTimeString()} ${OUTCOMES[outcome]}${by} `, what);
      if (reason && !device) item.append(` ${reason}`);
      item.className = outcome;
      return item;
    }),
  );
  $("devices").replaceChildren(
    ...devices.map(({ id, name }) => {
      const item = document.createElement("li");
      const forget = Object.assign(document.createElement("button"), { type: "button", textContent: "Forget" });
      forget.onclick = () => connection.send("forget", { device: id });
      item.append(`${name} ${id}${id === device ? " (this one)" : ""}`, forget);
      return item;
    }),
  );
}

turn.onclick = () => {
  connection.send(status?.turn === "human" ? "hand_back" : "take_over");
  turn.blur();
};
stop.onclick = () => connection.send("stop");
session.onclick = () => {
  connection.send("session");
  details.showModal();
};

const sendInput = (event) => connection.send("input", { event });
forwardInput(screen, isDriving, sendInput);
forwardTouch($("stage"), screen, isDriving, sendInput);
const press = forwardTyping(typing, sendInput);
$("keyboard").onclick = () => typing.focus();
for (const key of document.querySelectorAll("[data-key]")) {
  // Keeps the on-screen keyboard open.
  key.onpointerdown = (event) => event.preventDefault();
  key.onclick = () => press(key.dataset.key);
}
// iOS lays its keyboard over the page instead of making the page smaller.
visualViewport?.addEventListener("resize", () => {
  document.body.style.height = visualViewport.scale === 1 ? `${visualViewport.height}px` : "";
});

const ages = [];
screen.addEventListener("frameshown", ({ detail }) => {
  ages.push(detail.ageMs);
  if (ages.length > LATENCY_WINDOW) ages.shift();
});
setInterval(() => {
  if (!isOver && pictureLost === null && ages.length) latency.textContent = `${Math.round(percentile(ages, 0.5))} ms`;
}, 1000);

connection.open();
