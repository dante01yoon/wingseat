import { gain, middle } from "./pure.js";

const HOLD_MS = 450;
/** A finger that stays longer than this was resting, not tapping. */
const TAP_MS = 400;
const AGAIN_MS = 350;
const DOUBLE_TAP_PX = 30;
const MOVED_PX = { touch: 10, pointer: 2 };
/** A quick tap may roll this far. The pointer goes back to where it was. */
const ROLL_MS = 180;
const ROLL_PX = 8;
const PINCH_PX = 16;
/** How scrolling runs out after the fingers let go. */
const GLIDE_MS = 325;
const GLIDE_END = 0.03;
/** The speed of a finger is measured over this long. */
const SPEED_MS = 60;

const distance = (a, b) => Math.hypot(a.x - b.x, a.y - b.y);

/**
 * Fingers on the picture. Without control they only move and zoom it.
 *
 *   pointer     like the trackpad of a MacBook: slide to move the pointer, tap to click, tap and
 *               slide to drag, two fingers to scroll, two-finger tap to right-click, pinch to zoom
 *   touch       tap to click there, swipe to scroll, hold and slide to drag, hold and let go to
 *               right-click, two fingers to move and zoom the picture
 *
 * @param {HTMLElement} stage
 * @param {import("./view.js").View} view
 * @param {() => boolean} isDriving
 * @param {(event: object) => void} send
 * @returns {{isDirect: boolean, stop(): void}} `isDirect` chooses touch. `stop` ends the gesture, whatever the fingers still do
 */
export function forwardTouch(stage, view, isDriving, send) {
  const hand = {
    isDirect: false,
    stop() {
      stop();
      fingers.clear();
    },
  };
  /** @type {Map<number, {x: number, y: number}>} */
  const fingers = new Map();
  /** pressing, holding, moving, dragging, scrolling, viewing, pair (two fingers, not clear yet) or nothing */
  let mode = "nothing";
  let start = { x: 0, y: 0, time: 0, at: view.at, isAgain: false };
  let pair = [];
  let timer, glide;
  let lastTap = { time: -Infinity, x: 0, y: 0, count: 0 };
  /** Where the fingers' middle has been lately. */
  let trail = [];
  let rest = { x: 0, y: 0 };

  const button = (name, down, clicks = 1) => send({ kind: "button", at: view.at, button: name, down, clicks });
  const click = (name, clicks) => [true, false].forEach((down) => button(name, down, clicks));

  const scroll = (dx, dy) => {
    // The Mac's content follows the finger, however large the picture is shown.
    const [x, y] = [rest.x + dx * view.density, rest.y + dy * view.density];
    const whole = { x: Math.round(x), y: Math.round(y) };
    rest = { x: x - whole.x, y: y - whole.y };
    if (whole.x || whole.y) send({ kind: "scroll", at: view.at, dx: whole.x, dy: whole.y });
  };

  /** What the fingers did before it was clear counts too, or a quick swipe would lose half its way. */
  const startScrolling = (from, to) => {
    mode = "scrolling";
    scroll(from.x - to.x, from.y - to.y);
  };

  const track = (point, time) => {
    trail = [...trail.filter((old) => time - old.time <= SPEED_MS), { ...point, time }];
  };
  /** In px per ms. */
  const speed = () => {
    const [first, last] = [trail[0], trail.at(-1)];
    const passed = Math.max(8, last.time - first.time);
    return { x: (last.x - first.x) / passed, y: (last.y - first.y) / passed };
  };

  const letGlide = (now) => {
    // Fingers that rested before they let go mean to stop here.
    if (now - trail.at(-1).time > SPEED_MS) return;
    let { x, y } = speed();
    let last = performance.now();
    const step = (time) => {
      const passed = Math.max(0, time - last);
      last = time;
      const left = Math.exp(-passed / GLIDE_MS);
      [x, y] = [x * left, y * left];
      glide = 0;
      if (!isDriving() || Math.hypot(x, y) < GLIDE_END) return;
      scroll(-x * passed, -y * passed);
      glide = requestAnimationFrame(step);
    };
    glide = requestAnimationFrame(step);
  };

  /** Ends what is going on. A held button must not stay down. */
  function stop() {
    clearTimeout(timer);
    cancelAnimationFrame(glide);
    glide = 0;
    if (mode === "dragging") button("left", false);
    mode = "nothing";
    stage.classList.remove("dragging");
  }

  const drag = () => {
    mode = "dragging";
    stage.classList.add("dragging");
    button("left", true);
  };

  // Or the browser turns a tap into mouse events too, and the Mac gets a second click. iOS does that
  // even if `pointerdown` is cancelled.
  stage.addEventListener("touchstart", (event) => event.preventDefault(), { passive: false });
  stage.addEventListener("pointerdown", (event) => {
    if (event.pointerType !== "touch") return;
    event.preventDefault();
    const point = { x: event.clientX, y: event.clientY };
    const wasGliding = Boolean(glide);
    stop();
    fingers.set(event.pointerId, point);
    stage.setPointerCapture(event.pointerId);
    rest = { x: 0, y: 0 };
    trail = [{ ...middle([...fingers.values()]), time: event.timeStamp }];
    if (fingers.size === 2) {
      pair = [...fingers.values()];
      mode = isDriving() && !hand.isDirect ? "pair" : "viewing";
    }
    if (fingers.size !== 1) return;
    start = { ...point, time: event.timeStamp, at: view.at, isAgain: event.timeStamp - lastTap.time < AGAIN_MS };
    if (!isDriving()) return void (mode = "viewing");
    // This touch only stopped the scrolling.
    if (wasGliding) return;
    if (hand.isDirect && !view.find(point)) return;
    mode = "pressing";
    if (hand.isDirect)
      timer = setTimeout(() => {
        mode = "holding";
        view.point(view.nearest(start));
        stage.classList.add("dragging");
      }, HOLD_MS);
  });

  stage.addEventListener("pointermove", (event) => {
    const before = fingers.get(event.pointerId);
    if (!before) return;
    const from = [...fingers.values()];
    const point = { x: event.clientX, y: event.clientY };
    fingers.set(event.pointerId, point);
    const now = [...fingers.values()];
    track(middle(now), event.timeStamp);
    if (mode === "viewing") return view.look(from, now);
    if (mode === "pair") {
      const [middleMoved, spread] = [distance(middle(pair), middle(now)), Math.abs(distance(...pair) - distance(...now))];
      if (spread > PINCH_PX) mode = "viewing";
      else if (middleMoved > MOVED_PX.touch) startScrolling(middle(pair), middle(now));
      return;
    }
    const hasMoved = distance(point, start) > MOVED_PX[hand.isDirect ? "touch" : "pointer"];
    if (mode === "pressing" && hasMoved) {
      clearTimeout(timer);
      if (hand.isDirect) {
        view.point(view.nearest(start));
        return startScrolling(start, point);
      } else if (start.isAgain) drag();
      else mode = "moving";
    } else if (mode === "holding" && hasMoved) drag();

    const [dx, dy] = [(point.x - before.x) / now.length, (point.y - before.y) / now.length];
    if (mode === "scrolling") {
      scroll(-dx, -dy);
    } else if (mode === "moving" || mode === "dragging") {
      if (hand.isDirect) view.point(view.nearest(point));
      else {
        const { x, y } = speed();
        const faster = gain(Math.hypot(x, y));
        view.push(dx * faster, dy * faster);
      }
      send({ kind: "move", at: view.at });
    }
  });

  const lift = (event) => {
    const point = fingers.get(event.pointerId);
    if (!point) return;
    fingers.delete(event.pointerId);
    // The other finger ended it already. What glides goes on.
    if (mode === "nothing") return;
    const was = mode;
    stop();
    if (event.type !== "pointerup" || !isDriving()) return;
    const took = event.timeStamp - start.time;
    if (was === "scrolling") return letGlide(event.timeStamp);
    if (was === "pair") return took < TAP_MS ? click("right", 1) : undefined;
    if (was === "holding") return click("right", 1);
    if (hand.isDirect) {
      if (was !== "pressing") return;
      view.point(view.nearest(point));
    } else {
      const isRoll = was === "moving" && took < ROLL_MS && distance(point, start) < ROLL_PX;
      if (isRoll) {
        view.point(start.at);
        send({ kind: "move", at: view.at });
      } else if (was !== "pressing" || took > TAP_MS) return;
    }
    const isAgain = start.time - lastTap.time < AGAIN_MS && (!hand.isDirect || distance(point, lastTap) < DOUBLE_TAP_PX);
    lastTap = { ...point, time: event.timeStamp, count: isAgain ? lastTap.count + 1 : 1 };
    click("left", lastTap.count);
  };
  stage.addEventListener("pointerup", lift);
  stage.addEventListener("pointercancel", lift);
  // It also follows every pointerup, which has done everything by then.
  stage.addEventListener("lostpointercapture", lift);
  addEventListener("blur", hand.stop);
  return hand;
}
