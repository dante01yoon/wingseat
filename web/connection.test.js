import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { Connection } from "./connection.js";

/** Every socket the page opened, newest last. */
let sockets;
let stored;
class FakeSocket {
  static OPEN = 1;
  readyState = 1;
  sent = [];
  constructor() {
    sockets.push(this);
  }
  send = (text) => this.sent.push(JSON.parse(text));
  close() {}
  say = (message) => this.onmessage({ data: JSON.stringify(message) });
}

beforeEach((t) => {
  sockets = [];
  stored = new Map();
  t.mock.timers.enable({ apis: ["setTimeout", "setInterval"] });
  Object.assign(globalThis, {
    WebSocket: FakeSocket,
    location: { host: "mac:1" },
    sessionStorage: { getItem: (k) => stored.get(k) ?? null, setItem: (k, v) => stored.set(k, v), removeItem: (k) => stored.delete(k) },
  });
});

/** A page opened with this token. `log` collects what it was told. */
function open(token) {
  const log = [];
  const on = { open() {}, message() {}, lost: () => log.push("lost"), over: (why) => log.push(why) };
  new Connection(token, on).open();
  sockets.at(-1)?.onopen();
  return log;
}

const welcome = (keep, secret = "s") => ({ type: "welcome", device: 1, keep, secret });

test("a reload comes back only where the secret may be stored", () => {
  open("t");
  assert.deepEqual(sockets[0].sent, [{ type: "pair", token: "t" }]);
  sockets[0].say(welcome("while_open"));
  assert.deepEqual(open(""), ["unknown"]);

  open("t");
  sockets.at(-1).say(welcome("across_reloads"));
  open("");
  assert.deepEqual(sockets.at(-1).sent, [{ type: "return", secret: "s" }]);
});

test("a lost connection returns by itself, or ends where there is no way back", (t) => {
  const log = open("t");
  sockets[0].say(welcome("while_open"));
  sockets[0].onclose();
  t.mock.timers.tick(1000);
  sockets[1].onopen();
  assert.deepEqual([log, sockets[1].sent], [["lost"], [{ type: "return", secret: "s" }]]);

  const lan = open("t");
  sockets.at(-1).say(welcome("nowhere", null));
  sockets.at(-1).onclose();
  assert.deepEqual(lan, ["unknown"]);
});

test("a forgotten device does not try again", (t) => {
  const log = open("t");
  sockets[0].say(welcome("across_reloads"));
  sockets[0].say({ type: "refused", busy: false });
  t.mock.timers.tick(60_000);
  assert.deepEqual([log, sockets.length, stored.size], [["unknown"], 1, 0]);
});

test("a busy seat is asked for again, and a replaced tab stays away", (t) => {
  open("t");
  sockets[0].say(welcome("while_open"));
  sockets[0].onclose();
  t.mock.timers.tick(1000);
  sockets[1].say({ type: "refused", busy: true });
  t.mock.timers.tick(1000);
  assert.equal(sockets.length, 3);
  sockets[2].say({ type: "replaced" });
  t.mock.timers.tick(60_000);
  assert.equal(sockets.length, 3);
});
