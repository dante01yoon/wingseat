import assert from "node:assert/strict";
import { test } from "node:test";
import { centre, Clock, cover, displayNames, fit, follow, gain, heading, heldNote, isUnchanged, keepInView, nearestPoint, Patience, percentile, project, replacedNote, reveal, screenPoint, WHOLE } from "./pure.js";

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

test("a silent host is given up on, but a device that slept first listens again", () => {
  const patience = new Patience(0);
  for (const now of [1000, 2000, 3000]) assert.ok(patience.lasts(now));
  assert.ok(!patience.lasts(4000));
  patience.heard(4100);
  assert.ok(patience.lasts(5000));
  assert.ok(patience.lasts(60_000), "just woke up");
  for (const now of [61_000, 62_000, 63_000]) assert.ok(patience.lasts(now));
  assert.ok(!patience.lasts(64_000));
});

test("the picture follows the fingers and never leaves a gap", () => {
  const box = { width: 400, height: 200 };
  const all = { x: 0, y: 0, ...box };
  const [a, b] = [{ x: 150, y: 100 }, { x: 250, y: 100 }];
  const zoomed = follow(WHOLE, box, all, [a, b], [{ x: 100, y: 100 }, { x: 300, y: 100 }]);
  assert.deepEqual(zoomed, { scale: 2, x: -200, y: -100 });
  assert.deepEqual(follow(zoomed, box, all, [a], [{ x: 170, y: 90 }]), { scale: 2, x: -180, y: -110 }, "one finger moves it");
  assert.deepEqual(follow(zoomed, box, all, [a], [{ x: 9999, y: 9999 }]), { scale: 2, x: 0, y: 0 }, "up to the edge");
  assert.equal(follow(zoomed, box, all, [a, b], [a, a]).scale, 1, "never smaller than the page");
  assert.equal(follow(WHOLE, box, all, [a, a], [a, b]).scale, 8);
});

test("on a tall phone the picture fills the space, without bars, and keeps a point in view", () => {
  const box = { width: 393, height: 600 };
  const picture = fit(box, { width: 1920, height: 1080 });
  assert.equal(picture.width, 393);
  const scale = cover(box, picture);
  assert.ok(Math.abs(scale * picture.height - 600) < 1e-9);
  for (const at of [[0, 0], [0.5, 0.5], [1, 1]]) {
    const view = centre(box, picture, scale, at);
    const [start, end] = [project(view, picture, [0, 0]), project(view, picture, [1, 1])];
    assert.ok(start.x <= 1e-9 && start.y <= 1e-9 && end.x >= 393 - 1e-9 && end.y >= 600 - 1e-9, `no gap around ${at}`);
    const moved = project(keepInView(view, box, picture, [0.5, 0.5], 40), picture, [0.5, 0.5]);
    assert.ok(moved.x >= 40 && moved.x <= 353 && moved.y >= 40 && moved.y <= 560);
  }
  assert.deepEqual(keepInView(WHOLE, box, picture, [0, 0], 40), WHOLE, "a picture that fits stays centred");
});

test("a slow finger moves the pointer less than itself, a fast one more", () => {
  assert.ok(gain(0) < 1 && gain(0.1) < 1);
  assert.ok(gain(1) > 2 && gain(100) <= 4);
});

test("a replaced page suggests a reload only where a reload works", () => {
  assert.match(replacedNote("tab"), /reload this one/);
  for (const wayBack of ["page", "none", "blocked", undefined]) {
    assert.match(replacedNote(wayBack), /newest link/);
    assert.doesNotMatch(replacedNote(wayBack), /reload/);
  }
});

test("what waited while the phone was away is counted", () => {
  const [held, fresh] = [{ was_held: true }, { was_held: false }];
  assert.deepEqual(
    [[], [fresh], [held, fresh], [held, held]].map(heldNote),
    [null, null, "1 request waited while you were away.", "2 requests waited while you were away."],
  );
});

test("displays are named in order, with what tells them apart", () => {
  const displays = [
    { id: 5, is_built_in: true, width: 1512, height: 982 },
    { id: 9, is_built_in: false, width: 1920, height: 1080 },
  ];
  assert.deepEqual(displayNames(displays), ["1: main, built-in, 1512 × 982", "2: 1920 × 1080"]);
});

test("a picture ends with its display, or with the display's size", () => {
  const display = { id: 9, width: 1920, height: 1080 };
  assert.ok(isUnchanged(display, [{ id: 5, width: 1512, height: 982 }, { ...display }]));
  assert.ok(!isUnchanged(display, [{ id: 5, width: 1920, height: 1080 }]));
  assert.ok(!isUnchanged(display, [{ ...display, width: 1080, height: 1920 }]));
  assert.ok(!isUnchanged(display, []));
});
