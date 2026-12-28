import { Card, show } from "./cards.js";
import { Connection } from "./connection.js";
import { forwardInput } from "./input.js";
import { heldNote, percentile, reloadNote, replacedNote } from "./pure.js";
import { forwardTouch } from "./touch.js";
import { Modifiers, Typing } from "./typing.js";
import { ScreenVideo } from "./video.js";
import { View } from "./view.js";

const LATENCY_WINDOW = 120;
/** The second tap on Stop must not be part of the first, and must come before the first is forgotten. */
const STOP_AGAIN_MS = 400;
const STOP_FORGET_MS = 5000;
const HINT_MS = 6000;

const $ = (id) => document.getElementById(id);
const [state, latency, turn, stop, session, screen, asks, details, direct, hint, again] =
  ["state", "latency", "turn", "stop", "session", "screen", "asks", "details", "direct", "hint", "again"].map($);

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

const isDriving = () => status?.has_control ?? false;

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
    state.textContent = isBusy ? "Another device is watching. Waiting for it to leave…" : "Connection lost. Requests wait two minutes at most. Reconnecting…";
    showPictureLost("reconnecting");
  },
  over: (why) =>
    end(why === "replaced" ? replacedNote(connection.wayBack) : "Not connected, so nothing gets approved. Open the newest link printed on the Mac. A page comes back after a reload only if it was opened on another device over Tailscale."),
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
  document.body.classList.toggle("lost", reason !== null);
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
  turn.hidden = again.hidden = stop.hidden = session.hidden = true;
  document.body.classList.remove("human");
  showDriving();
  forgetStop();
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
  showDriving();
  state.textContent = isHuman
    ? isDriving() ? "You have control, agent paused." : status.is_local ? "Someone used the Mac, agent paused." : "The agent is paused."
    : status.asks.length ? heldNote(status.asks) ?? "The agent is waiting for you." : "Watching. The agent may act.";
  const waiting = isHuman && status.asks.length ? ` (${status.asks.length} waiting)` : "";
  turn.textContent = isHuman ? `Hand back${waiting}` : status.can_control ? "Take control" : "Pause agent";
  // After an interruption the agent is still paused, but the mouse is not ours any more.
  again.hidden = !isHuman || !status.can_control || isDriving();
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
  if (!isWatchingPlaces) watchPlaces();
}
setInterval(() => cards.forEach((card) => card.tick()), 1000);
let isWatchingPlaces = false;
/** In every frame, for as long as there are cards. */
function watchPlaces() {
  cards.forEach((card) => card.isInPlace());
  isWatchingPlaces = cards.size > 0;
  if (isWatchingPlaces) requestAnimationFrame(watchPlaces);
}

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
  const isHuman = status?.turn === "human";
  connection.send(isHuman ? "hand_back" : "take_over");
  // The next tap on Stop has to pause the agent again.
  if (isHuman) forgetStop();
  turn.blur();
};

again.onclick = () => {
  connection.send("take_over");
  again.blur();
};

/** When Stop was first tapped, if a second tap would end the session. */
let stopTapped = null;
let stopTimer;
function forgetStop() {
  clearTimeout(stopTimer);
  stopTapped = null;
  stop.textContent = "Stop";
  stop.classList.remove("confirm");
}
/** The first tap pauses the agent, which is quick and can be undone. The second ends everything. */
stop.onclick = ({ timeStamp }) => {
  if (stopTapped !== null) {
    if (timeStamp - stopTapped > STOP_AGAIN_MS) connection.send("stop");
    return;
  }
  // Also if the agent seems paused: a tap on Hand back may be on its way.
  connection.send("take_over");
  stopTapped = timeStamp;
  stop.textContent = "Tap again to end";
  stop.classList.add("confirm");
  stopTimer = setTimeout(forgetStop, STOP_FORGET_MS);
};
session.onclick = () => {
  connection.send("session");
  details.showModal();
  // Nothing outside an open dialog can be tapped.
  $("close").after(stop);
};
details.onclose = () => $("bar").prepend(stop);

const sendInput = (event) => connection.send("input", { event });
forwardInput(screen, isDriving, sendInput);

const view = new View($("stage"), screen, $("pointer"));
const modifiers = new Modifiers(sendInput, (armed) => {
  $("keys").classList.toggle("command", armed.has("MetaLeft"));
  for (const key of document.querySelectorAll("[data-hold]")) key.ariaPressed = armed.has(key.dataset.hold);
});
const typing = new Typing($("typing"), $("spare"), modifiers, (isOpen) => {
  document.body.classList.toggle("typing", isOpen);
  isOpen ? view.startTyping() : view.stopTyping();
});
const hand = forwardTouch($("stage"), view, isDriving, (event) => {
  // A click may move the Mac's text cursor.
  if (event.down) typing.renew();
  modifiers.send(event);
});

let hintTimer;
function showHint(text) {
  clearTimeout(hintTimer);
  hint.textContent = text;
  hint.hidden = !text;
  if (text) hintTimer = setTimeout(() => showHint(""), HINT_MS);
}
const showHand = () =>
  showHint(hand.isDirect
    ? "Tap to click there. Swipe to scroll. Hold, then slide to drag."
    : "Slide anywhere to move the pointer, tap to click. Two fingers scroll.");

/** Follows a change of `isDriving()`. */
function showDriving() {
  const was = document.body.classList.contains("driving");
  if (was === isDriving()) return;
  document.body.classList.toggle("driving", !was);
  if (was) {
    hand.stop();
    modifiers.clear();
    $("typing").blur();
    view.whole();
    showHint("");
  } else if (matchMedia("(any-pointer: coarse)").matches) {
    view.fill();
    showHand();
  }
}

direct.onclick = () => {
  hand.stop();
  hand.isDirect = !hand.isDirect;
  direct.ariaPressed = hand.isDirect;
  showHand();
};
$("keyboard").onclick = () => $("typing").focus({ preventScroll: true });
for (const key of document.querySelectorAll("#keys button")) {
  // Keeps the on-screen keyboard open.
  key.onpointerdown = key.onmousedown = (event) => event.preventDefault();
  key.onclick = () => {
    if (!key.dataset.hold) return typing.press(key.dataset.key);
    // Or iOS joins the letter of a shortcut to the syllable before it.
    typing.renew();
    modifiers.toggle(key.dataset.hold);
  };
}
// iOS lays its keyboard over the page instead of making the page smaller.
visualViewport?.addEventListener("resize", () => {
  document.body.style.height = visualViewport.scale === 1 ? `${visualViewport.height}px` : "";
  scrollTo(0, 0);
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
