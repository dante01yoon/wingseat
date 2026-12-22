import assert from "node:assert/strict";
import { test } from "node:test";
import { forwardInput } from "./input.js";

class Button {}

/** Runs `act` against a page whose events are raised by calling `raise`. Returns what was sent. */
function record(act) {
  const handlers = new Map();
  const listen = (type, handler) => handlers.set(type, handler);
  const previous = [globalThis.addEventListener, globalThis.HTMLButtonElement];
  Object.assign(globalThis, { addEventListener: listen, HTMLButtonElement: Button });
  const sent = [];
  try {
    const video = {
      videoWidth: 1600, videoHeight: 900, addEventListener: listen,
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 100, height: 100 }),
    };
    forwardInput(video, () => true, (event) => sent.push(event));
    act((type, event) => handlers.get(type)({ preventDefault() {}, target: {}, ...event }));
  } finally {
    [globalThis.addEventListener, globalThis.HTMLButtonElement] = previous;
  }
  return sent;
}

test("a held key is released even after focus moved to a button", () => {
  const sent = record((raise) => {
    raise("keydown", { code: "KeyA", key: "a" });
    raise("keyup", { code: "KeyA", key: "a", target: new Button() });
    raise("keydown", { code: "Enter", key: "Enter", target: new Button() });
    raise("keyup", { code: "Enter", key: "Enter", target: new Button() });
  });
  assert.deepEqual(sent, [{ kind: "key", code: "KeyA", down: true }, { kind: "key", code: "KeyA", down: false }]);
});

test("a held mouse button is released beside the picture, at its edge", () => {
  const sent = record((raise) => {
    raise("mousedown", { button: 0, detail: 1, clientX: 50, clientY: 50 });
    raise("mouseup", { button: 0, detail: 1, clientX: 50, clientY: 0 });
    raise("mouseup", { button: 0, detail: 1, clientX: 50, clientY: 0 });
  });
  assert.deepEqual(sent.map(({ down, at }) => [down, at]), [[true, [0.5, 0.5]], [false, [0.5, 0]]]);
});
