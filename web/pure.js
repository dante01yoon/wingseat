// Logic without a DOM, tested by web/pure.test.js.

/** Everything that is not an ordinary space, tab or line break but shows as nothing, as a space, or by moving other text. */
const HIDDEN = /(?![ \n\t])[\p{C}\p{Z}\p{Default_Ignorable_Code_Point}\u2800]/gu;

/**
 * Splits text so that hidden characters can be drawn as marks, which no text can imitate.
 * @param {string} text
 * @returns {({text: string} | {hidden: string})[]} `hidden` is a name such as U+200B
 */
export function reveal(text) {
  const parts = [];
  let end = 0;
  for (const { 0: found, index } of text.matchAll(HIDDEN)) {
    if (index > end) parts.push({ text: text.slice(end, index) });
    parts.push({ hidden: `U+${found.codePointAt(0).toString(16).toUpperCase().padStart(4, "0")}` });
    end = index + found.length;
  }
  if (end < text.length) parts.push({ text: text.slice(end) });
  return parts;
}

const RELOAD_NOTES = {
  tab: "This page comes back by itself after a reload, because the browser stores a secret for it. Do not open it on the Mac through a proxy on another device: the agent could read that secret.",
  page: "This browser is on the Mac, where the agent could read what it stores. So this page stores nothing, and after a reload you need a new link.",
  none: "This connection is not encrypted, so others on the network could copy a way back. After a reload or an interruption you need a new link. Over Tailscale you do not.",
  blocked: "This browser does not let the page store anything. After a reload you need a new link.",
};

/** What a reload does to this page, and why. @param {string} wayBack */
export const reloadNote = (wayBack) => RELOAD_NOTES[wayBack] ?? RELOAD_NOTES.none;

/** What to do if this tab was replaced by one that then died. @param {string} wayBack */
export const replacedNote = (wayBack) =>
  `This session continues in another tab. If it does not, ${wayBack === "tab" ? "reload this one" : "open the newest link printed on the Mac"}.`;

const VENDORS = { claude: "Claude", codex: "Codex" };

/** @param {{vendor: string, purpose: string, tool: string}} ask */
export const heading = ({ vendor, purpose, tool }) =>
  purpose === "escalate"
    ? `Let ${VENDORS[vendor]} use ${tool} outside its own sandbox?`
    : `Let ${VENDORS[vendor]} use ${tool}?`;

/**
 * Where a pointer is on the Mac's screen, as fractions of its width and height. The video is
 * letterboxed inside its element (`object-fit: contain`). Null on the black bars.
 * @param {{left: number, top: number, width: number, height: number}} box
 * @param {{width: number, height: number}} video
 * @param {{x: number, y: number}} pointer
 * @returns {[number, number] | null}
 */
export function screenPoint(box, video, pointer) {
  const scale = Math.min(box.width / video.width, box.height / video.height);
  const [width, height] = [video.width * scale, video.height * scale];
  const x = (pointer.x - box.left - (box.width - width) / 2) / width;
  const y = (pointer.y - box.top - (box.height - height) / 2) / height;
  return x >= 0 && x <= 1 && y >= 0 && y <= 1 ? [x, y] : null;
}

/** The nearest point that is on the Mac's screen, for a release that happened beside it. */
export function nearestPoint(box, video, { x, y }) {
  const scale = Math.min(box.width / video.width, box.height / video.height);
  const along = (at, start, length, shown) => Math.min(1, Math.max(0, (at - start - (length - shown) / 2) / shown));
  return [
    along(x, box.left, box.width, video.width * scale),
    along(y, box.top, box.height, video.height * scale),
  ];
}

/** How long to believe in a connection that has gone quiet. */
export class Patience {
  static LIMIT_MS = 4000;
  /** Checks come once a second. A longer gap means that this device slept, not that the host is gone. */
  static SLEPT_MS = 2500;
  #heard;
  #checked;

  constructor(now) {
    this.#heard = this.#checked = now;
  }

  heard(now) {
    this.#heard = now;
  }

  lasts(now) {
    if (now - this.#checked > Patience.SLEPT_MS) this.#heard = now;
    this.#checked = now;
    return now - this.#heard < Patience.LIMIT_MS;
  }
}

/** The part of the picture in view. At scale 1 all of it is. */
export const WHOLE = { scale: 1, x: 0, y: 0 };
const MAX_ZOOM = 8;

/**
 * Moves and zooms the picture so that it follows the fingers, without leaving gaps at the edges.
 * Positions are relative to the picture's place on the page.
 * @param {{scale: number, x: number, y: number}} view
 * @param {{width: number, height: number}} box
 * @param {{x: number, y: number}[]} from one or two fingers
 * @param {{x: number, y: number}[]} to the same fingers now
 */
export function follow(view, box, from, to) {
  const middle = (points) => ({
    x: points.reduce((sum, { x }) => sum + x, 0) / points.length,
    y: points.reduce((sum, { y }) => sum + y, 0) / points.length,
  });
  const spread = ([a, b]) => (b ? Math.max(1, Math.hypot(a.x - b.x, a.y - b.y)) : 1);
  const [start, end] = [middle(from), middle(to)];
  const scale = Math.min(MAX_ZOOM, Math.max(1, (view.scale * spread(to)) / spread(from)));
  const place = (at, was, offset, length) =>
    Math.min(0, Math.max(length * (1 - scale), at - ((was - offset) * scale) / view.scale));
  return { scale, x: place(end.x, start.x, view.x, box.width), y: place(end.y, start.y, view.y, box.height) };
}

/** Estimates how far the Mac's clock is ahead of ours, trusting the fastest round trip. */
export class Clock {
  #best = Infinity;
  #offsetMs = 0;

  /** @param {number} sentMs @param {number} hostUs @param {number} receivedMs */
  sample(sentMs, hostUs, receivedMs) {
    const roundTrip = receivedMs - sentMs;
    if (roundTrip > this.#best) return;
    this.#best = roundTrip;
    this.#offsetMs = hostUs / 1000 - (sentMs + receivedMs) / 2;
  }

  /** The true offset is within this many ms of the estimate. */
  get errorMs() {
    return this.#best / 2;
  }

  /**
   * Age of a frame when shown. The host uses its capture clock, at 90 kHz, as the RTP timestamp.
   * @param {number} shownMs @param {number} rtpTimestamp
   */
  ageMs(shownMs, rtpTimestamp) {
    const shown = (shownMs + this.#offsetMs) * 90;
    // RTP timestamps wrap at 32 bits. Take the difference nearest zero.
    const ticks = (((shown - rtpTimestamp) % 2 ** 32) + 2 ** 32) % 2 ** 32;
    return (ticks > 2 ** 31 ? ticks - 2 ** 32 : ticks) / 90;
  }
}

/** @param {number[]} values @param {number} fraction */
export const percentile = (values, fraction) =>
  values.toSorted((a, b) => a - b)[Math.min(values.length - 1, Math.floor(values.length * fraction))];
