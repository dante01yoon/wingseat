import assert from "node:assert/strict";
import { test } from "node:test";
import { Clock, heading, nearestPoint, percentile, reveal, screenPoint } from "./pure.js";

test("hidden and reordering characters become marks that text cannot imitate", () => {
  assert.deepEqual(reveal("rm a\u202egnp.txt"), [{ text: "rm a" }, { hidden: "U+202E" }, { text: "gnp.txt" }]);
  assert.deepEqual(reveal("\r\x1b[2K\u3164"), [
    { hidden: "U+000D" }, { hidden: "U+001B" }, { text: "[2K" }, { hidden: "U+3164" },
  ]);
  assert.deepEqual(reveal("한글 é 😀\n\tok"), [{ text: "한글 é 😀\n\tok" }]);
  assert.notDeepEqual(reveal("a\u200bb"), reveal("aU+200Bb"));
  for (const blank of ["\u00a0", "\u2003", "\u2800", "\ufe0f", "\u034f", "\u{e0041}", "\ud800"])
    assert.ok("hidden" in reveal(blank)[0], blank.codePointAt(0).toString(16));
});

test("the heading names the agent, and says when it wants out of its sandbox", () => {
  assert.equal(heading({ vendor: "claude", purpose: "run", tool: "Bash" }), "Let Claude use Bash?");
  assert.match(heading({ vendor: "codex", purpose: "escalate", tool: "Bash" }), /^Let Codex use Bash outside/);
});

test("pointer positions account for letterboxing and ignore the bars", () => {
  const video = { width: 3024, height: 1964 };
  const box = { left: 100, top: 50, width: 1512, height: 1182 }; // 100 px bars above and below
  assert.deepEqual(screenPoint(box, video, { x: 100, y: 150 }), [0, 0]);
  assert.deepEqual(screenPoint(box, video, { x: 856, y: 641 }), [0.5, 0.5]);
  assert.deepEqual(screenPoint(box, video, { x: 1612, y: 1132 }), [1, 1]);
  assert.equal(screenPoint(box, video, { x: 856, y: 149 }), null);
  assert.deepEqual(nearestPoint(box, video, { x: 856, y: 149 }), [0.5, 0]);
  assert.deepEqual(nearestPoint(box, video, { x: 9999, y: 641 }), [1, 0.5]);
});

test("frame age survives clock offset, slow pings and RTP wraparound", () => {
  const clock = new Clock();
  const hostMs = (localMs) => localMs + 5_000_000;
  clock.sample(100, hostMs(101) * 1000, 102);
  clock.sample(200, hostMs(290) * 1000, 300); // asymmetric and slow: ignored
  assert.equal(clock.errorMs, 1);

  for (const capturedMs of [1000, 2 ** 32 / 90 - 5_000_000 - 10]) {
    const rtp = Math.round(hostMs(capturedMs) * 90) % 2 ** 32;
    assert.ok(Math.abs(clock.ageMs(capturedMs + 25, rtp) - 25) < 0.02);
  }
});

test("percentile picks an actual sample", () => {
  assert.equal(percentile([5, 1, 3], 0.5), 3);
  assert.equal(percentile([5, 1, 3], 1), 5);
});
