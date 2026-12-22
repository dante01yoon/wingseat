import { screenPoint } from "./pure.js";

const BUTTONS = ["left", "middle", "right"];
const LINE_PX = 16;

/**
 * Sends mouse, scroll and keyboard while `isDriving()` is true.
 * @param {HTMLVideoElement} video
 * @param {() => boolean} isDriving
 * @param {(event: object) => void} send
 */
export function forwardInput(video, isDriving, send) {
  const held = new Set();

  const point = ({ clientX: x, clientY: y }) =>
    screenPoint(video.getBoundingClientRect(), { width: video.videoWidth, height: video.videoHeight }, { x, y });

  const onVideo = (type, handler) =>
    video.addEventListener(
      type,
      (event) => {
        if (!isDriving()) return;
        event.preventDefault();
        const at = point(event);
        if (at) handler(event, at);
      },
      { passive: false },
    );

  const button = (down) => (event, at) => {
    const name = BUTTONS[event.button];
    if (name) send({ kind: "button", at, button: name, down, clicks: Math.max(1, event.detail) });
  };
  // Mouse events, not pointer events: only they count clicks, and browsers also raise them for taps.
  onVideo("mousemove", (_, at) => send({ kind: "move", at }));
  onVideo("mousedown", button(true));
  onVideo("mouseup", button(false));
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
    // Keys typed on a focused button belong to that button.
    if (!isDriving() || !event.code || event.target instanceof HTMLButtonElement) return;
    event.preventDefault();
    key(event.code, down);
    // macOS browsers never report the release of a key let go while Command is down.
    if (!down && event.key === "Meta") releaseAll();
  };
  addEventListener("keydown", onKey(true));
  addEventListener("keyup", onKey(false));
  addEventListener("blur", () => (isDriving() ? releaseAll() : held.clear()));
}
