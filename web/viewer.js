import { forwardInput } from "./input.js";
import { heading, percentile, reveal } from "./pure.js";
import { ScreenVideo } from "./video.js";

const PING_MS = 1000;
/** A new request must be on screen this long before Allow works, so a tap meant for something else cannot hit it. */
const ARM_MS = 600;
const LATENCY_WINDOW = 120;

const $ = (id) => document.getElementById(id);
const [state, latency, turn, stop, screen, asks] = ["state", "latency", "turn", "stop", "screen", "asks"].map($);

let status = null;
let ended = false;
/** Why there is no live picture, if there is none. @type {string | null} */
let pictureLost = null;

// The token works once. Take it out of the address bar and this tab's history entry.
const token = location.hash.slice(1);
history.replaceState(null, "", location.pathname);

const socket = new WebSocket(`ws://${location.host}/ws`);
const send = (type, fields) => socket.readyState === WebSocket.OPEN && socket.send(JSON.stringify({ type, ...fields }));
const video = new ScreenVideo(screen, (isLive) => showPictureLost(isLive ? null : "connection interrupted"));
const isDriving = () => status?.turn === "human" && status.can_control;

const ping = () => send("ping", { sent: performance.now() });

socket.onopen = async () => {
  send("pair", { token });
  send("offer", { sdp: await video.offer() });
  // A quick burst finds a fast round trip for the clock; then one a second proves we are here.
  for (let i = 0; i < 10; i++) setTimeout(ping, i * 50);
  setInterval(ping, PING_MS);
};

const handlers = {
  status: render,
  answer: ({ sdp }) => video.accept(sdp),
  pong: (message) => video.syncClock(message),
  video_failed: ({ reason }) => showPictureLost(reason),
  stopping: () => (state.textContent = "Stopping the agent…"),
  stopped: ({ clean }) =>
    end(clean ? "Session stopped." : "No more actions are allowed, but some of the agent's processes may still be running. Check the Mac."),
};
socket.onmessage = ({ data }) => {
  const message = JSON.parse(data);
  handlers[message.type](message);
};
socket.onclose = () =>
  end(status ? "Disconnected. Waiting actions were denied. Open the new link printed on the Mac." : "Not paired. Open the link printed on the Mac.");

/** Approvals go on without a picture, but a frozen one must not pass for a live one. */
function showPictureLost(reason) {
  if (ended) return;
  pictureLost = reason;
  screen.classList.toggle("lost", reason !== null);
  latency.textContent = reason === null ? "" : `No live picture: ${reason}`;
}

/** The first reason wins. */
function end(reason) {
  if (ended) return;
  ended = true;
  state.textContent = reason;
  latency.textContent = "";
  status = null;
  video.close();
  asks.replaceChildren();
  turn.hidden = stop.hidden = true;
  document.body.classList.remove("human", "driving");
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
  turn.hidden = stop.hidden = false;
  renderAsks(isHuman);
}

/** Cards are kept across updates so that focus, scroll and the arming delay survive. */
function renderAsks(isHuman) {
  const cards = new Map([...asks.children].map((card) => [Number(card.dataset.id), card]));
  for (const ask of status.asks) {
    const card = cards.get(ask.id) ?? addCard(ask);
    cards.delete(ask.id);
    card.dataset.expires = performance.now() + ask.expires_in_ms;
    card.querySelector(".allow").disabled = isHuman || !card.dataset.armed;
  }
  cards.forEach((card) => card.remove());
  tick();
}

/** Sets text that came from the agent. */
function show(element, text) {
  element.replaceChildren(
    ...reveal(text).map((part) => ("text" in part ? part.text : Object.assign(document.createElement("mark"), { textContent: part.hidden }))),
  );
}

function addCard(ask) {
  const card = $("ask").content.firstElementChild.cloneNode(true);
  card.dataset.id = ask.id;
  show(card.querySelector("h2"), heading(ask));
  show(card.querySelector("pre"), ask.text);
  show(card.querySelector(".details"), ask.details.map(([name, value]) => `${name}: ${value}`).join("\n"));
  show(card.querySelector(".where"), `in ${ask.cwd}`);
  card.querySelector(".allow").onclick = () => send("decide", { id: ask.id, allow: true });
  card.querySelector(".deny").onclick = () => send("decide", { id: ask.id, allow: false });
  setTimeout(() => {
    card.dataset.armed = "true";
    card.querySelector(".allow").disabled = status?.turn !== "agent";
  }, ARM_MS);
  asks.append(card);
  return card;
}

function tick() {
  for (const card of asks.children) {
    const seconds = Math.max(0, Math.ceil((card.dataset.expires - performance.now()) / 1000));
    card.querySelector(".clock").textContent =
      status?.turn === "human" ? "On hold. The clock restarts when you hand back." : `Denied automatically in ${seconds} s`;
  }
}
setInterval(tick, 1000);

turn.onclick = () => {
  send(status?.turn === "human" ? "hand_back" : "take_over");
  turn.blur();
};
stop.onclick = () => send("stop");
forwardInput(screen, isDriving, (event) => send("input", { event }));

const ages = [];
screen.addEventListener("frameshown", ({ detail }) => {
  ages.push(detail.ageMs);
  if (ages.length > LATENCY_WINDOW) ages.shift();
});
setInterval(() => {
  if (!ended && pictureLost === null && ages.length) latency.textContent = `${Math.round(percentile(ages, 0.5))} ms`;
}, 1000);
