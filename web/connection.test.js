import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { Connection } from "./connection.js";

/** Every socket the page opened, newest last. */
let sockets;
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
  // There is no storage here, so touching any fails the test.
  Object.assign(globalThis, { WebSocket: FakeSocket, location: { host: "mac:1" } });
});

/** A page opened with this token. `log` collects what it was told. */
function open(token) {
  const log = [];
  const on = { open() {}, message() {}, lost: () => log.push("lost"), over: (why) => log.push(why) };
  new Connection(token, on).open();
  return log;
}

const hello = (canReturn) => ({ type: "hello", can_return: canReturn });
const welcome = (secret) => ({ type: "welcome", device: 1, secret });

/** A page that has paired and got a secret, and then lost its connection. */
function interrupted(t) {
  const log = open("t");
  sockets[0].say(hello(true));
  sockets[0].say(welcome("s"));
  sockets[0].onclose();
  t.mock.timers.tick(1000);
  return log;
}

test("nothing is sent before the host has spoken", (t) => {
  open("t");
  t.mock.timers.tick(2000);
  assert.deepEqual(sockets[0].sent, []);
  sockets[0].say(hello(true));
  assert.deepEqual(sockets[0].sent, [{ type: "pair", token: "t" }]);
});

test("a lost connection returns by itself", (t) => {
  const log = interrupted(t);
  assert.deepEqual(sockets[1].sent, []);
  sockets[1].say(hello(true));
  assert.deepEqual([log, sockets[1].sent], [["lost"], [{ type: "return", secret: "s" }]]);
});

test("a page without a link or a secret cannot connect", () => {
  assert.deepEqual([open(""), sockets.length], [["unknown"], 0]);
});

test("where others may listen, the secret is dropped and never sent", (t) => {
  const log = interrupted(t);
  sockets[1].say(hello(false));
  t.mock.timers.tick(60_000);
  assert.deepEqual([log, sockets.length, sockets[1].sent], [["lost", "unknown"], 2, []]);
});

test("a welcome without a secret takes the earlier one away", (t) => {
  const log = interrupted(t);
  sockets[1].say(hello(true));
  sockets[1].say(welcome(null));
  sockets[1].onclose();
  t.mock.timers.tick(60_000);
  assert.deepEqual([log, sockets.length], [["lost", "unknown"], 2]);
});

test("a forgotten device does not try again", (t) => {
  const log = open("t");
  sockets[0].say(hello(true));
  sockets[0].say(welcome("s"));
  sockets[0].say({ type: "refused", busy: false });
  t.mock.timers.tick(60_000);
  assert.deepEqual([log, sockets.length], [["unknown"], 1]);
});

test("a busy seat is asked for again, and a replaced tab stays away", (t) => {
  interrupted(t);
  sockets[1].say(hello(true));
  sockets[1].say({ type: "refused", busy: true });
  t.mock.timers.tick(1000);
  assert.equal(sockets.length, 3);
  sockets[2].say({ type: "replaced" });
  t.mock.timers.tick(60_000);
  assert.equal(sockets.length, 3);
});
