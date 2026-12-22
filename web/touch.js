import { WHOLE, follow, nearestPoint, screenPoint } from "./pure.js";

const HOLD_MS = 450;
const MOVED_PX = 10;
const DOUBLE_TAP_MS = 350;
const DOUBLE_TAP_PX = 30;

/**
 * Fingers on the picture.
 *
 *   two fingers     zoom and move the picture, at any time
 *   one finger      with control: tap to click, swipe to scroll, hold and move to drag, hold and
 *                   let go to right-click. Otherwise it moves a zoomed picture.
 *
 * @param {HTMLElement} stage what the picture is clipped to
 * @param {HTMLVideoElement} video
 * @param {() => boolean} isDriving
 * @param {(event: object) => void} send
 */
export function forwardTouch(stage, video, isDriving, send) {
  const fingers = new Map();
  /** What the fingers are doing: pressing, holding, scrolling, dragging, viewing or nothing. */
  let mode = "nothing";
  let start, timer;
  let view = WHOLE;
  let lastTap = { time: -Infinity, count: 0 };

  const size = () => ({ width: video.videoWidth, height: video.videoHeight });
  const onScreen = (where, point) => where(video.getBoundingClientRect(), size(), point);
  const button = (name, down, point, clicks = 1) =>
    send({ kind: "button", at: onScreen(nearestPoint, point), button: name, down, clicks });

  const look = (from, to) => {
    const box = stage.getBoundingClientRect();
    const local = (points) => points.map(({ x, y }) => ({ x: x - box.left, y: y - box.top }));
    view = follow(view, box, local(from), local(to));
    video.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.scale})`;
  };

  const interrupt = () => {
    clearTimeout(timer);
    if (mode === "dragging") button("left", false, [...fingers.values()][0]);
    mode = "nothing";
  };

  const tap = (point, time) => {
    const isAgain = time - lastTap.time < DOUBLE_TAP_MS && Math.hypot(point.x - lastTap.x, point.y - lastTap.y) < DOUBLE_TAP_PX;
    lastTap = { ...point, time, count: isAgain ? lastTap.count + 1 : 1 };
    button("left", true, point, lastTap.count);
    button("left", false, point, lastTap.count);
  };

  stage.addEventListener("pointerdown", (event) => {
    if (event.pointerType !== "touch") return;
    // Also keeps the browser from turning this touch into mouse events.
    event.preventDefault();
    const point = { x: event.clientX, y: event.clientY };
    interrupt();
    fingers.set(event.pointerId, point);
    stage.setPointerCapture(event.pointerId);
    if (fingers.size === 2) mode = "viewing";
    if (fingers.size !== 1) return;
    start = point;
    if (!isDriving()) return void (mode = "viewing");
    if (!onScreen(screenPoint, point)) return;
    mode = "pressing";
    timer = setTimeout(() => {
      mode = "holding";
      navigator.vibrate?.(10);
    }, HOLD_MS);
  });

  stage.addEventListener("pointermove", (event) => {
    const before = fingers.get(event.pointerId);
    if (!before) return;
    const from = [...fingers.values()];
    const point = { x: event.clientX, y: event.clientY };
    fingers.set(event.pointerId, point);
    if (mode === "viewing") return look(from, [...fingers.values()]);
    const hasMoved = Math.hypot(point.x - start.x, point.y - start.y) > MOVED_PX;
    if (mode === "pressing" && hasMoved) {
      clearTimeout(timer);
      mode = "scrolling";
    }
    if (mode === "holding" && hasMoved) {
      mode = "dragging";
      button("left", true, start);
    }
    if (mode === "dragging") send({ kind: "move", at: onScreen(nearestPoint, point) });
    if (mode === "scrolling") {
      // The Mac's content follows the finger, however large the picture is shown.
      const { width, height } = video.getBoundingClientRect();
      const scale = Math.max(video.videoWidth / width, video.videoHeight / height);
      const [dx, dy] = [before.x - point.x, before.y - point.y].map((moved) => Math.round(moved * scale));
      send({ kind: "scroll", at: onScreen(nearestPoint, start), dx, dy });
    }
  });

  const lift = (event) => {
    if (!fingers.has(event.pointerId)) return;
    const was = mode;
    interrupt();
    const point = fingers.get(event.pointerId);
    fingers.delete(event.pointerId);
    if (event.type === "pointercancel" || !isDriving()) return;
    if (was === "pressing") tap(point, event.timeStamp);
    if (was === "holding") {
      button("right", true, point);
      button("right", false, point);
    }
  };
  stage.addEventListener("pointerup", lift);
  stage.addEventListener("pointercancel", lift);
}

/** The field is never empty, or the browser would not report the delete key. */
const FILLER = " ";

/**
 * Sends what an on-screen keyboard types into a field. Such keyboards report text, not keys.
 * @param {HTMLTextAreaElement} field
 * @param {(event: object) => void} send
 */
export function forwardTyping(field, send) {
  const press = (code) => [true, false].forEach((down) => send({ kind: "key", code, down }));
  const type = (text) => text && send({ kind: "text", text });
  field.value = FILLER;
  field.addEventListener("beforeinput", ({ inputType, data, dataTransfer, isComposing }) => {
    if (isComposing) return;
    if (inputType === "insertLineBreak" || inputType === "insertParagraph") press("Enter");
    else if (inputType.startsWith("delete")) press("Backspace");
    else if (inputType !== "insertCompositionText") type(data ?? dataTransfer?.getData("text/plain"));
  });
  field.addEventListener("compositionend", ({ data }) => type(data));
  field.addEventListener("input", ({ isComposing }) => {
    if (!field.value && !isComposing) field.value = FILLER;
  });
  field.addEventListener("blur", () => (field.value = FILLER));
  return press;
}
