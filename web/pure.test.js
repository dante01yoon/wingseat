import assert from "node:assert/strict";
import { test } from "node:test";
import { Clock, describe, heading, percentile, reveal, screenPoint } from "./pure.js";

test("hidden and reordering characters become visible", () => {
  assert.equal(reveal("rm a\u202egnp.txt"), "rm a\\u{202e}gnp.txt");
  assert.equal(reveal("ls\u200b\r\x1b[2K\u3164"), "ls\\u{200b}\\u{d}\\u{1b}[2K\\u{3164}");
  assert.equal(reveal("한글 é 😀\n\tok"), "한글 é 😀\n\tok");
});

test("a plain command reads as itself, anything else shows every field", () => {
  assert.equal(describe({ command: "rm x", description: "List files" }), "rm x");
  assert.match(describe({ command: "rm x", dangerouslyDisableSandbox: true }), /dangerouslyDisableSandbox/);
  assert.match(describe({ file_path: "/a", content: "b" }), /"content": "b"/);
  assert.equal(describe(null), "null");
});

test("the heading names the agent, and says when it wants out of its sandbox", () => {
  assert.equal(heading({ vendor: "claude", purpose: "run", tool: "Ba\u200bsh" }), "Let Claude use Ba\\u{200b}sh?");
  assert.match(heading({ vendor: "codex", purpose: "escalate", tool: "Bash" }), /^Let Codex use Bash outside/);
});

test("pointer positions account for letterboxing and ignore the bars", () => {
  const video = { width: 3024, height: 1964 };
  const box = { left: 100, top: 50, width: 1512, height: 1182 }; // 100 px bars above and below
  assert.deepEqual(screenPoint(box, video, { x: 100, y: 150 }), [0, 0]);
  assert.deepEqual(screenPoint(box, video, { x: 856, y: 641 }), [0.5, 0.5]);
  assert.deepEqual(screenPoint(box, video, { x: 1612, y: 1132 }), [1, 1]);
  assert.equal(screenPoint(box, video, { x: 856, y: 149 }), null);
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
