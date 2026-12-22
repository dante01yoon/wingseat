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
