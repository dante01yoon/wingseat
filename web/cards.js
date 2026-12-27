import { heading, reveal } from "./pure.js";

/** A new request must be on screen this long before Allow works, so a tap meant for something else cannot hit it. */
const ARM_MS = 600;
/** After the first tap on Allow, wait this long for a second one that is not part of the same movement. */
const AGAIN_MS = 500;
const CONFIRM_MS = 5000;

/** Sets text that came from the agent. */
export function show(element, text) {
  element.replaceChildren(
    ...reveal(text).map((part) => ("text" in part ? part.text : Object.assign(document.createElement("mark"), { textContent: part.hidden }))),
  );
}

const count = (n, noun) => `${n.toLocaleString("en")} ${noun}${n === 1 ? "" : "s"}`;

/**
 * One request. Allow needs three things: the card has been there for a moment, everything in it has
 * been scrolled into view, and two separate taps.
 */
export class Card {
  element;
  #allow;
  #unread;
  #isArmed = false;
  #arming;
  #place;
  #isHeld = false;
  #wasAway;
  /** Set between the first tap and the second. */
  #confirm = null;
  #isPausing = false;
  #expires = 0;

  /**
   * @param {HTMLTemplateElement} template
   * @param {object} ask
   * @param {(allow: boolean) => void} decide
   */
  constructor(template, ask, decide) {
    this.#wasAway = ask.was_held ? "Waited for you. " : "";
    this.element = template.content.firstElementChild.cloneNode(true);
    const part = (selector) => this.element.querySelector(selector);
    show(part("h2"), heading(ask));
    show(part(".text"), ask.text);
    show(part(".details"), ask.details.map(([name, value]) => `${name}: ${value}`).join("\n"));
    show(part(".where"), `in ${ask.cwd}`);
    part(".size").textContent = `${count(ask.text.split("\n").length, "line")}, ${count([...ask.text].length, "character")}`;
    part(".deny").onclick = () => decide(false);
    this.#allow = part(".allow");
    this.#allow.onclick = () => {
      if (this.isInPlace()) this.#confirm ? decide(true) : this.#askAgain();
    };
    this.#unread = new Set([part(".text"), part(".details")]);
    for (const box of this.#unread) box.onscroll = () => this.#look();
    this.settle();
  }

  /** Whether Allow is where it was, whatever could have moved it. If not, the card has to settle again. */
  isInPlace() {
    const { x, y, width, height } = this.#allow.getBoundingClientRect();
    const { offsetLeft, offsetTop, scale } = visualViewport;
    const place = [x, y, width, height, offsetLeft, offsetTop, scale].join();
    if (place === this.#place) return true;
    this.#place = place;
    this.settle();
    return false;
  }

  /** The card has just appeared or moved. A tap that was on its way must not hit Allow. */
  settle() {
    clearTimeout(this.#arming);
    this.#isArmed = false;
    this.#arming = setTimeout(() => {
      this.#isArmed = true;
      this.#look();
    }, ARM_MS);
    this.#forgetTap();
  }

  /** @param {boolean} isHeld the human has the turn, so nothing can be allowed */
  update(expires, isHeld) {
    this.#expires = expires;
    if (isHeld !== this.#isHeld) this.settle();
    this.#isHeld = isHeld;
    this.#draw();
    this.tick();
  }

  tick() {
    const seconds = Math.max(0, Math.ceil((this.#expires - performance.now()) / 1000));
    this.element.querySelector(".clock").textContent = this.#wasAway + (this.#isHeld
      ? "On hold. The clock restarts when you hand back."
      : `Denied automatically in ${seconds} s`);
    this.#look();
  }

  #look() {
    for (const box of this.#unread) {
      const isShown = box.clientHeight > 0 || !box.textContent;
      if (isShown && box.scrollTop + box.clientHeight >= box.scrollHeight - 4) this.#unread.delete(box);
    }
    this.#draw();
  }

  #askAgain() {
    this.#isPausing = true;
    this.#confirm = setTimeout(() => this.#forgetTap(), CONFIRM_MS);
    setTimeout(() => {
      this.#isPausing = false;
      this.#draw();
    }, AGAIN_MS);
    this.#draw();
  }

  #forgetTap() {
    clearTimeout(this.#confirm);
    this.#confirm = null;
    this.#draw();
  }

  #draw() {
    const isUnread = this.#unread.size > 0;
    this.#allow.disabled = !this.#isArmed || isUnread || this.#isHeld || this.#isPausing;
    this.#allow.classList.toggle("confirm", this.#confirm !== null);
    this.#allow.textContent = this.#confirm ? "Tap again to allow" : isUnread && this.#isArmed ? "Read to the end" : "Allow once";
  }
}
