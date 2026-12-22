// Logic without a DOM, tested by web/pure.test.js.

/**
 * Shows characters that would otherwise hide or reorder text, so an approval cannot look like
 * something it is not. Newlines and tabs stay as they are.
 * @param {string} text
 */
export const reveal = (text) =>
  text.replace(/[^\P{C}\n\t]|[\u2028\u2029\u115f\u1160\u3164\uffa0]/gu, (c) => `\\u{${c.codePointAt(0).toString(16)}}`);

/**
 * What the human is asked to approve. A lone command reads best as itself, without the agent's own
 * `description` of it, which is a claim and not part of what runs. Otherwise every field is shown,
 * because a field we left out is a field nobody approved.
 * @param {unknown} input
 */
export function describe(input) {
  const { command, description, ...rest } = Object(input);
  const isPlainCommand = typeof command === "string" && Object.keys(rest).length === 0;
  return reveal(isPlainCommand ? command : JSON.stringify(input, null, 2));
}

const VENDORS = { claude: "Claude", codex: "Codex" };

/** @param {{vendor: string, purpose: string, tool: string}} ask */
export const heading = ({ vendor, purpose, tool }) =>
  purpose === "escalate"
    ? `Let ${VENDORS[vendor]} use ${reveal(tool)} outside its own sandbox?`
    : `Let ${VENDORS[vendor]} use ${reveal(tool)}?`;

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
