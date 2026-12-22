import { nearestPoint, screenPoint } from "./pure.js";

const BUTTONS = ["left", "middle", "right"];
const LINE_PX = 16;

/**
 * Sends mouse, scroll and keyboard while `isDriving()` is true.
 * @param {HTMLVideoElement} video
 * @param {() => boolean} isDriving
 * @param {(event: object) => void} send
 */
export function forwardInput(video, isDriving, send) {
  // What we pressed on the Mac. Its release must always get through, wherever it happens.
  const held = new Set();
  const buttons = new Set();

  const locate = (where, { clientX: x, clientY: y }) =>
    where(video.getBoundingClientRect(), { width: video.videoWidth, height: video.videoHeight }, { x, y });

  const onVideo = (type, handler) =>
    video.addEventListener(
      type,
      (event) => {
        if (!isDriving()) return;
        event.preventDefault();
        const at = locate(screenPoint, event);
        if (at) handler(event, at);
      },
      { passive: false },
    );

  const button = (event, at, down) => {
    const name = BUTTONS[event.button];
    if (!name) return;
    down ? buttons.add(name) : buttons.delete(name);
    send({ kind: "button", at, button: name, down, clicks: Math.max(1, event.detail) });
  };
  // Mouse events, not pointer events: only they count clicks, and browsers also raise them for taps.
  onVideo("mousemove", (_, at) => send({ kind: "move", at }));
  onVideo("mousedown", (event, at) => button(event, at, true));
  addEventListener("mouseup", (event) => {
    if (buttons.has(BUTTONS[event.button])) button(event, locate(nearestPoint, event), false);
  });
  onVideo("contextmenu", () => {});
  onVideo("wheel", ({ deltaX, deltaY, deltaMode }, at) => {
    const unit = deltaMode === WheelEvent.DOM_DELTA_LINE ? LINE_PX : 1;
    send({ kind: "scroll", at, dx: Math.round(deltaX * unit), dy: Math.round(deltaY * unit) });
  });

  const key = (code, down) => {
    down ? held.add(code) : held.delete(code);
    send({ kind: "key", code, down });
  };
  const releaseAll = () => held.forEach((code) => key(code, false));

  const onKey = (down) => (event) => {
    // Keys typed on a focused button belong to that button. web/touch.js reads the text field.
    const isOurs = down ? !event.target.closest?.("button, textarea, dialog") : held.has(event.code);
    if (!isDriving() || !event.code || !isOurs) return;
    event.preventDefault();
    key(event.code, down);
    // macOS browsers never report the release of a key let go while Command is down.
    if (!down && event.key === "Meta") releaseAll();
  };
  addEventListener("keydown", onKey(true));
  addEventListener("keyup", onKey(false));
  addEventListener("blur", () => (isDriving() ? releaseAll() : held.clear()));
}
