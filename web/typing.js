/** The field is never empty, or the browser would not report the delete key. */
const FILLER = " ";
/** iOS replaces a Hangul syllable by deleting it and typing the new one. This is long enough to see both. */
const SETTLE_MS = 25;
/** A Hangul syllable goes to the Mac when the next one starts, or after this pause. */
const SYLLABLE_MS = 600;
const HANGUL_END = /[\u1100-\u11ff\u3130-\u318f\uac00-\ud7a3]$/u;

const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });
const letters = (text) => Array.from(graphemes.segment(text), ({ segment }) => segment);

/**
 * What turns one text into the other: delete keys at the end, then new text.
 * @param {string} before @param {string} after
 */
export function difference(before, after) {
  const [old, next] = [letters(before), letters(after)];
  let same = 0;
  while (same < old.length && old[same] === next[same]) same++;
  return { deletes: old.length - same, insert: next.slice(same).join("") };
}

const HANGUL = "ㅂㅈㄷㄱㅅㅛㅕㅑㅐㅔㅁㄴㅇㄹㅎㅗㅓㅏㅣㅋㅌㅊㅍㅠㅜㅡㅃㅉㄸㄲㅆㅒㅖ";
const LATIN = "QWERTYUIOPASDFGHJKLZXCVBNMQWERTOP";
const SIGNS = { " ": "Space", "-": "Minus", "=": "Equal", "+": "Equal", "[": "BracketLeft", "]": "BracketRight", ";": "Semicolon", "'": "Quote", ",": "Comma", ".": "Period", "/": "Slash", "\\": "Backslash", "`": "Backquote", "\n": "Enter" };

/** The key that types a character, also while the phone's keyboard is Korean. For shortcuts. @returns {string | undefined} */
export function keyFor(character) {
  const latin = HANGUL.includes(character) ? LATIN[HANGUL.indexOf(character)] : character.toUpperCase();
  if (/^[A-Z]$/.test(latin)) return `Key${latin}`;
  if (/^[0-9]$/.test(latin)) return `Digit${latin}`;
  return SIGNS[character];
}

/**
 * Command, Option, Control and Shift for one key or click. A phone cannot hold a key down.
 */
export class Modifiers {
  #armed = new Set();
  #held = [];
  #send;
  #onChange;

  /** @param {(event: object) => void} send @param {(armed: Set<string>) => void} onChange */
  constructor(send, onChange) {
    this.#send = send;
    this.#onChange = onChange;
  }

  get isShortcut() {
    return [...this.#armed].some((code) => code !== "ShiftLeft");
  }

  toggle(code) {
    if (!this.#armed.delete(code)) this.#armed.add(code);
    this.#onChange(this.#armed);
  }

  clear() {
    this.#armed.clear();
    this.#held = [];
    this.#onChange(this.#armed);
  }

  /** Sends an event with the armed modifiers around it, from a press to its release. */
  send = (event) => {
    if (event.down && this.#armed.size && !this.#held.length) {
      this.#held = [...this.#armed];
      for (const code of this.#held) this.#send({ kind: "key", code, down: true });
    }
    this.#send(event);
    if (event.down !== false || !this.#held.length) return;
    for (const code of this.#held.toReversed()) this.#send({ kind: "key", code, down: false });
    this.clear();
  };
}

/**
 * Types on the Mac what an on-screen keyboard writes into a field. Keyboards differ in how they
 * report text, and iOS reports no composition for Hangul. So the events only say that something
 * changed, and the field itself says what.
 */
export class Typing {
  #field;
  #spare;
  #modifiers;
  /** What this field has typed on the Mac since it was last empty. */
  #sent = "";
  /** An edit replaced the filler too, so a space at the start is the user's. */
  #isFillerGone = false;
  #isComposing = false;
  #isRenewing = false;
  #timer;

  /**
   * @param {HTMLTextAreaElement} field
   * @param {HTMLElement} spare another field, to take the focus for a moment
   * @param {Modifiers} modifiers
   * @param {(isOpen: boolean) => void} onOpen
   */
  constructor(field, spare, modifiers, onOpen) {
    this.#field = field;
    this.#spare = spare;
    this.#modifiers = modifiers;
    this.#write("");
    field.addEventListener("beforeinput", ({ inputType }) => {
      // Undo brings the filler back.
      if (inputType?.startsWith("history")) this.#isFillerGone = false;
      else if (field.selectionStart === 0 && field.selectionEnd > 0) this.#isFillerGone = true;
    });
    field.addEventListener("compositionstart", () => (this.#isComposing = true));
    field.addEventListener("compositionend", () => {
      this.#isComposing = false;
      this.#later(SETTLE_MS);
    });
    field.addEventListener("input", () => this.#later(SETTLE_MS));
    field.addEventListener("focus", () => !this.#isRenewing && onOpen(true));
    field.addEventListener("blur", () => {
      if (this.#isRenewing) return;
      this.flush();
      this.#empty();
      onOpen(false);
    });
  }

  press = (code) => {
    this.renew();
    this.#key(code);
  };

  /** Sends all that is written. */
  flush() {
    this.#isComposing = false;
    this.#sync(true);
  }

  /**
   * Starts again with an empty field, because the Mac's cursor may go elsewhere now. iOS remembers an
   * unfinished syllable even when the field changes, and would delete a character at the new place to
   * finish it. It forgets when the focus moves.
   */
  renew() {
    if (this.#field.value === FILLER && !this.#sent) return;
    this.flush();
    this.#empty();
    if (document.activeElement !== this.#field) return;
    this.#isRenewing = true;
    this.#spare.focus({ preventScroll: true });
    this.#field.focus({ preventScroll: true });
    this.#isRenewing = false;
  }

  #write(text) {
    this.#field.value = FILLER + text;
    this.#isFillerGone = false;
  }

  #empty() {
    clearTimeout(this.#timer);
    this.#write("");
    this.#sent = "";
  }

  #later(ms) {
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => this.#sync(ms === SYLLABLE_MS), ms);
  }

  #key(code) {
    for (const down of [true, false]) this.#modifiers.send({ kind: "key", code, down });
  }

  #sync(isFinal) {
    clearTimeout(this.#timer);
    if (this.#isComposing) return;
    const { value } = this.#field;
    const isPastStart = this.#isFillerGone || !value.startsWith(FILLER);
    const text = isPastStart ? value : value.slice(FILLER.length);
    if (this.#modifiers.isShortcut && text !== this.#sent) return this.#shortcut(text);

    // The last syllable may still change. Holding it back means fewer corrections on the Mac.
    const isOpen = !isFinal && HANGUL_END.test(text) && text !== this.#sent;
    const settled = isOpen ? text.slice(0, -1) : text;
    const { deletes, insert } = difference(this.#sent, settled);
    // Only a syllable that was already sent is changing: wait, and correct it once.
    if (isOpen && !insert && deletes === 1 && this.#sent.length === text.length) return this.#later(SYLLABLE_MS);
    for (let i = 0; i < deletes; i++) this.#key("Backspace");
    if (insert) this.#modifiers.send({ kind: "text", text: insert });
    this.#sent = settled;

    if (isPastStart) {
      if (!deletes && !text) this.#key("Backspace");
      this.#write(text);
    }
    if (isOpen) this.#later(SYLLABLE_MS);
    else if (text.endsWith("\n")) this.#empty();
  }

  /** The new character is a key, not text. */
  #shortcut(text) {
    const { deletes, insert } = difference(this.#sent, text);
    const code = insert ? keyFor(letters(insert)[0]) : deletes ? "Backspace" : undefined;
    this.#write(this.#sent);
    if (code) this.#key(code);
    else this.#modifiers.clear();
    this.renew();
  }
}
