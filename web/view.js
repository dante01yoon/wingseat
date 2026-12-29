import { WHOLE, centre, cover, fit, follow, keepInView, nearestPoint, project, screenPoint } from "./pure.js";

/** The pointer stays this far from the edge of the page while there is more of the Mac to show. */
const MARGIN_PX = 48;
/** While typing, the whole Mac screen would be this wide. That makes 13 px text about 9 pt. */
const READABLE_PX = 1400;

/** Which part of the Mac is on the page, and where the pointer is. */
export class View {
  #stage;
  #video;
  #pointer;
  #view = WHOLE;
  /** @type {[number, number]} fractions of the Mac's screen */
  at = [0.5, 0.5];
  /** How wide the Mac's display is in points. A Retina one has more pixels. @type {number | undefined} */
  points;
  /** What to return to after typing. */
  #before = null;

  /** @param {HTMLElement} stage what the picture is clipped to @param {HTMLVideoElement} video @param {Element} pointer */
  constructor(stage, video, pointer) {
    this.#stage = stage;
    this.#video = video;
    this.#pointer = pointer;
    // While typing, the keyboard may just have taken its part of the page.
    const fitAgain = () =>
      this.#before ? this.startTyping() : this.#show(keepInView(this.#view, ...this.#sizes(), this.at, MARGIN_PX));
    new ResizeObserver(fitAgain).observe(stage);
    // Another display may have another shape.
    video.addEventListener("resize", fitAgain);
  }

  #sizes() {
    const box = { width: this.#stage.clientWidth || 1, height: this.#stage.clientHeight || 1 };
    return [box, fit(box, this.#size())];
  }

  #size() {
    return { width: this.#video.videoWidth || 16, height: this.#video.videoHeight || 9 };
  }

  #show(view) {
    this.#view = view;
    this.#video.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.scale})`;
    const { x, y } = project(view, this.#sizes()[1], this.at);
    this.#pointer.style.transform = `translate(${x}px, ${y}px)`;
  }

  /** @param {{x: number, y: number}} point on the page @returns {[number, number] | null} null beside the picture */
  find(point) {
    return screenPoint(this.#video.getBoundingClientRect(), this.#size(), point);
  }

  nearest(point) {
    return nearestPoint(this.#video.getBoundingClientRect(), this.#size(), point);
  }

  /** Points of the Mac for each px of the page. macOS scrolls by points. */
  get density() {
    const [, picture] = this.#sizes();
    return (this.points ?? this.#size().width) / (picture.width * this.#view.scale);
  }

  point(at) {
    this.at = at;
    this.#show(this.#view);
  }

  /** Moves the pointer by px of the page. The picture follows it. */
  push(dx, dy) {
    const [box, picture] = this.#sizes();
    const along = (at, moved, length) => Math.min(1, Math.max(0, at + moved / (length * this.#view.scale)));
    this.at = [along(this.at[0], dx, picture.width), along(this.at[1], dy, picture.height)];
    this.#show(keepInView(this.#view, box, picture, this.at, MARGIN_PX));
  }

  /** The picture follows the fingers. */
  look(from, to) {
    const { left, top } = this.#stage.getBoundingClientRect();
    const local = (points) => points.map(({ x, y }) => ({ x: x - left, y: y - top }));
    this.#show(follow(this.#view, ...this.#sizes(), local(from), local(to)));
  }

  whole() {
    this.#show(centre(...this.#sizes(), 1, this.at));
  }

  /** Fills the page, which on an upright phone shows about a third of the Mac at a usable size. */
  fill() {
    const sizes = this.#sizes();
    this.#show(centre(...sizes, cover(...sizes), this.at));
  }

  startTyping() {
    this.#before ??= this.#view.scale;
    const [box, picture] = this.#sizes();
    this.#show(centre(box, picture, Math.max(this.#before, READABLE_PX / picture.width), this.at));
  }

  stopTyping() {
    if (this.#before) this.#show(centre(...this.#sizes(), this.#before, this.at));
    this.#before = null;
  }
}
