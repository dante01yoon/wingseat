import assert from "node:assert/strict";
import { test } from "node:test";
import { View } from "./view.js";

/** A page 756 px wide that shows all of the Mac. */
function show(videoWidth, videoHeight, points) {
  globalThis.ResizeObserver ??= class { observe() {} };
  const stage = { clientWidth: 756, clientHeight: 491 };
  const view = new View(stage, { videoWidth, videoHeight, style: {}, addEventListener() {} }, { style: {} });
  view.points = points;
  return view;
}

test("a finger scrolls by points, however many pixels the video has for each", () => {
  assert.equal(show(1512, 982, 1512).density, 2, "not Retina");
  assert.equal(show(3024, 1964, 1512).density, 2, "Retina");
  // Whole pixels, so the shape of a smaller video is not quite the display's.
  assert.ok(Math.abs(show(3840, 2494, 3024).density - 4) < 0.001, "Retina, and the video is smaller than the display");
});

test("without a display, as with the test pattern, the video's pixels count", () => {
  assert.equal(show(1512, 982, undefined).density, 2);
});
