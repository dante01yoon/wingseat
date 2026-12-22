import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { Connection } from "./connection.js";

/** Every socket the page opened, newest last. */
let sockets;
/** What the tab stored. It survives a reload, which is another call of `open`. */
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
  t.mock.timers.enable({ apis: ["setTimeout", "setInterval"] });
  stored = new Map();
  const sessionStorage = {
    getItem: (key) => stored.get(key) ?? null,
    setItem: (key, value) => stored.set(key, value),
    removeItem: (key) => stored.delete(key),
  };
  Object.defineProperty(globalThis, "sessionStorage", { value: sessionStorage, configurable: true });
  Object.assign(globalThis, { WebSocket: FakeSocket, location: { host: "mac:1" } });
});

/** A page opened with this token. `log` collects what it was told. */
function open(token) {
  const log = [];
  const on = { open: () => connection.ping(), message() {}, lost: () => log.push("lost"), over: (why) => log.push(why) };
  const connection = new Connection(token, on);
  connection.open();
  return log;
}

const hello = (wayBack) => ({ type: "hello", way_back: wayBack });
const welcome = (secret) => ({ type: "welcome", device: 1, secret });

/** A page that has paired and got a secret, and then lost its connection. */
function interrupted(t) {
  const log = open("t");
  sockets[0].say(hello("page"));
  sockets[0].say(welcome("s"));
  sockets[0].onclose();
  t.mock.timers.tick(1000);
  return log;
}

test("nothing is sent before the host has spoken", (t) => {
  open("t");
  t.mock.timers.tick(2000);
  assert.deepEqual(sockets[0].sent, []);
  sockets[0].say(hello("page"));
  assert.deepEqual(sockets[0].sent, [{ type: "pair", token: "t" }]);
});

test("a lost connection returns by itself", (t) => {
  const log = interrupted(t);
  assert.deepEqual(sockets[1].sent, []);
  sockets[1].say(hello("page"));
  assert.deepEqual([log, sockets[1].sent], [["lost"], [{ type: "return", secret: "s" }]]);
});

test("a page without a link or a secret cannot connect", () => {
  assert.deepEqual([open(""), sockets.length], [["unknown"], 0]);
});

test("where others may listen, the secret is dropped and never sent", (t) => {
  const log = interrupted(t);
  sockets[1].say(hello("none"));
  t.mock.timers.tick(60_000);
  assert.deepEqual([log, sockets.length, sockets[1].sent], [["lost", "unknown"], 2, []]);
});

test("a welcome without a secret takes the earlier one away", (t) => {
  const log = interrupted(t);
  sockets[1].say(hello("page"));
  sockets[1].say(welcome(null));
  sockets[1].onclose();
  t.mock.timers.tick(60_000);
  assert.deepEqual([log, sockets.length], [["lost", "unknown"], 2]);
});

test("a forgotten device does not try again", (t) => {
  const log = open("t");
  sockets[0].say(hello("page"));
  sockets[0].say(welcome("s"));
  sockets[0].say({ type: "refused", busy: false });
  t.mock.timers.tick(60_000);
  assert.deepEqual([log, sockets.length], [["unknown"], 1]);
});

test("a busy seat is asked for again, and a replaced tab stays away", (t) => {
  interrupted(t);
  sockets[1].say(hello("page"));
  sockets[1].say({ type: "refused", busy: true });
  t.mock.timers.tick(1000);
  assert.equal(sockets.length, 3);
  sockets[2].say({ type: "replaced" });
  t.mock.timers.tick(60_000);
  assert.equal(sockets.length, 3);
});

/** The tab stored "s" while the page was open over Tailscale. */
function stores() {
  open("t");
  sockets[0].say(hello("tab"));
  sockets[0].say(welcome("s"));
  assert.deepEqual([...stored.values()], ["s"]);
}

test("after a reload the tab returns with what it stored, and stores the next secret before it speaks", () => {
  stores();
  open("");
  assert.deepEqual(sockets[1].sent, []);
  sockets[1].say(hello("tab"));
  assert.deepEqual(sockets[1].sent, [{ type: "return", secret: "s" }]);
  const storedAtPing = [];
  sockets[1].send = (text) => storedAtPing.push([JSON.parse(text).type, ...stored.values()]);
  sockets[1].say(welcome("next"));
  assert.deepEqual(storedAtPing, [["ping", "next"]]);
});

test("on the Mac itself and where others may listen, nothing is stored", () => {
  for (const [wayBack, secret] of [["page", "s"], ["none", null], ["something new", "s"]]) {
    const page = open("t");
    sockets.at(-1).say(hello(wayBack));
    sockets.at(-1).say(welcome(secret));
    assert.deepEqual([page, stored.size], [[], 0], wayBack);
  }
});

test("a stored secret is deleted and never sent once others may listen", () => {
  stores();
  const log = open("");
  sockets[1].say(hello("none"));
  assert.deepEqual([log, sockets[1].sent, stored.size], [["unknown"], [], 0]);
});

test("a stored secret leaves the tab at once if the browser turns out to be on the Mac, even without an answer", (t) => {
  stores();
  open("");
  sockets[1].say(hello("page"));
  assert.equal(stored.size, 0);
  sockets[1].onclose();
  t.mock.timers.tick(1000);
  sockets[2].say(hello("page"));
  assert.deepEqual([sockets[2].sent, stored.size], [[{ type: "return", secret: "s" }], 0], "only this page still has it");
  assert.deepEqual([open(""), sockets.length], [["unknown"], 3], "a reload does not");
});

test("a replaced tab stops, but can return after a reload if the other tab never got its secret", (t) => {
  stores();
  sockets[0].say({ type: "replaced" });
  t.mock.timers.tick(60_000);
  assert.equal(sockets.length, 1);
  open("");
  sockets[1].say(hello("tab"));
  assert.deepEqual(sockets[1].sent, [{ type: "return", secret: "s" }]);
});

test("a stored secret goes when the host refuses it", () => {
  stores();
  sockets[0].say({ type: "refused", busy: false });
  assert.equal(stored.size, 0);
  sockets = [];
  stores();
  open("");
  sockets[1].say(hello("tab"));
  sockets[1].say({ type: "refused", busy: false });
  assert.equal(stored.size, 0);
});

test("a new link is used before a stored secret", () => {
  stores();
  open("t2");
  sockets[1].say(hello("tab"));
  assert.deepEqual(sockets[1].sent, [{ type: "pair", token: "t2" }]);
});

test("a browser that stores nothing still pairs", () => {
  const blocked = { get: () => { throw new Error("blocked"); }, configurable: true };
  Object.defineProperty(globalThis, "sessionStorage", blocked);
  const log = open("t");
  sockets[0].say(hello("tab"));
  sockets[0].say(welcome("s"));
  assert.deepEqual(log, []);
});
