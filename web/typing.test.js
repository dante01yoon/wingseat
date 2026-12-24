import assert from "node:assert/strict";
import { test } from "node:test";
import { difference, keyFor, Modifiers, Typing } from "./typing.js";

/** A field like the browser's, and what the page sends to the Mac. `mac` applies it to a text. */
function desk(t) {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const field = Object.assign(new EventTarget(), {
    value: "",
    focus: () => (globalThis.document.activeElement = field),
  });
  const spare = { focus: () => (globalThis.document.activeElement = spare) };
  globalThis.document = { activeElement: field };
  const sent = [];
  const modifiers = new Modifiers((event) => sent.push(event), () => {});
  const typing = new Typing(field, spare, modifiers, () => {});
  const raise = (type, more) => field.dispatchEvent(Object.assign(new Event(type), more));
  return {
    field, typing, modifiers, sent,
    /** In steps, so that a timer set by a timer runs too. */
    wait(ms) {
      for (let i = 0; i < ms; i += 25) t.mock.timers.tick(25);
    },
    insert(text) {
      field.value += text;
      raise("input");
    },
    remove() {
      field.value = [...field.value].slice(0, -1).join("");
      raise("input");
    },
    /** iOS 26.5 with a Korean keyboard, as recorded: no composition events; a syllable that changes is deleted and typed again. */
    retype(...texts) {
      for (const text of texts) {
        this.remove();
        this.insert(text);
        this.wait(100);
      }
    },
    raise,
    keys: () => sent.filter(({ down }) => down !== false).map(({ code, text }) => text ?? code),
    mac(text = "") {
      for (const { kind, code, down, text: typed } of sent.splice(0)) {
        if (kind === "text") text += typed;
        else if (code === "Backspace" && down) text = [...text].slice(0, -1).join("");
      }
      return text;
    },
  };
}

test("Hangul from an iPhone arrives whole, without corrections while typing fast", (t) => {
  const it = desk(t);
  it.insert("ㅎ");
  it.wait(100);
  it.retype("하", "한", "하나");
  it.insert(" ");
  it.wait(100);
  assert.deepEqual(it.keys(), ["하", "나 "]);
  assert.equal(it.mac(), "하나 ");
});

test("slow Hangul is sent after a pause and corrected afterwards", (t) => {
  const it = desk(t);
  it.insert("ㄷ");
  it.wait(1000);
  for (const text of ["다", "달", "닭", "달기"]) {
    it.retype(text);
    it.wait(1000);
  }
  assert.equal(it.mac(), "달기");
});

test("deleting inside a syllable takes one letter of it", (t) => {
  const it = desk(t);
  it.insert("하나");
  it.wait(1000);
  // Recorded: the delete key on "하나" deletes both and types "한".
  it.remove();
  it.remove();
  it.insert("한");
  it.wait(1000);
  assert.equal(it.mac(), "한");
  it.remove();
  it.insert("하");
  it.wait(1000);
  assert.equal(it.mac("한"), "하");
});

test("composition events, as other browsers send them, give the same text once", (t) => {
  const it = desk(t);
  it.raise("compositionstart");
  it.insert("ㅎ");
  it.retype("하", "한");
  assert.equal(it.mac(), "");
  it.raise("compositionend");
  it.wait(1000);
  assert.equal(it.mac(), "한");
});

test("autocorrect, emoji, paste and dictation are differences like any other", (t) => {
  const it = desk(t);
  it.insert("teh");
  it.wait(100);
  it.field.value = " the 👨‍👩‍👧";
  it.raise("input");
  it.wait(100);
  assert.deepEqual(it.keys(), ["teh", "Backspace", "Backspace", "he 👨‍👩‍👧"]);
  it.sent.length = 0;
  it.field.value = " the ";
  it.raise("input");
  it.wait(100);
  assert.deepEqual(it.keys(), ["Backspace"], "one key for one emoji");
  it.sent.length = 0;
  it.insert("둘째 줄\n끝.");
  it.wait(100);
  assert.deepEqual(it.keys(), ["둘째 줄\n끝."]);
});

test("the delete key works in an empty field, again and again", (t) => {
  const it = desk(t);
  for (let i = 0; i < 3; i++) {
    it.remove();
    it.wait(100);
  }
  assert.deepEqual(it.keys(), ["Backspace", "Backspace", "Backspace"]);
});

test("what is unfinished is typed before the Mac's cursor moves, and the field starts again", (t) => {
  const it = desk(t);
  let left = 0;
  const { focus } = it.field;
  it.field.focus = () => (left++, focus());
  it.insert("하");
  it.wait(100);
  it.typing.press("Tab");
  assert.deepEqual(it.keys(), ["하", "Tab"]);
  assert.equal(it.field.value, " ");
  assert.equal(left, 1, "the focus moves, which makes iOS forget the syllable");
});

test("Command turns the next character into a key, also a Korean one, and only that", (t) => {
  const it = desk(t);
  it.modifiers.toggle("MetaLeft");
  it.insert("ㅊ");
  it.wait(100);
  assert.deepEqual(it.sent.map(({ code, down }) => `${code} ${down}`), [
    "MetaLeft true", "KeyC true", "KeyC false", "MetaLeft false",
  ]);
  it.sent.length = 0;
  it.insert("c");
  it.wait(100);
  assert.deepEqual(it.keys(), ["c"]);
  assert.deepEqual([keyFor("ㅃ"), keyFor("v"), keyFor("1"), keyFor("한")], ["KeyQ", "KeyV", "Digit1", undefined]);
});

test("a modifier is held from the press of a button to its release", () => {
  const sent = [];
  const modifiers = new Modifiers((event) => sent.push(event), () => {});
  modifiers.toggle("ShiftLeft");
  modifiers.toggle("AltLeft");
  modifiers.toggle("AltLeft");
  for (const event of [{ kind: "scroll" }, { kind: "button", down: true }, { kind: "move" }, { kind: "button", down: false }, { kind: "move" }])
    modifiers.send(event);
  assert.deepEqual(sent.map(({ kind, code, down }) => `${code ?? kind} ${down ?? ""}`.trim()), [
    "scroll", "ShiftLeft true", "button true", "move", "button false", "ShiftLeft false", "move",
  ]);
});

test("the difference is counted in what a person sees as characters", () => {
  assert.deepEqual(difference("abc", "abd!"), { deletes: 1, insert: "d!" });
  assert.deepEqual(difference("👍🏽", ""), { deletes: 1, insert: "" });
  assert.deepEqual(difference("", "a\nb"), { deletes: 0, insert: "a\nb" });
});

test("text that replaces the whole field keeps the space it starts with", (t) => {
  const it = desk(t);
  it.insert("abc");
  it.wait(100);
  Object.assign(it.field, { selectionStart: 0, selectionEnd: it.field.value.length });
  it.raise("beforeinput");
  it.field.value = " xyz";
  it.raise("input");
  it.wait(100);
  assert.equal(it.mac(), " xyz");
  Object.assign(it.field, { selectionStart: 5, selectionEnd: 5 });
  it.raise("beforeinput");
  it.insert("!");
  it.wait(100);
  assert.deepEqual(it.keys(), ["!"]);
});

test("undo after selecting everything types no extra space", (t) => {
  const it = desk(t);
  it.insert("abcd");
  it.wait(100);
  Object.assign(it.field, { selectionStart: 0, selectionEnd: it.field.value.length });
  it.raise("beforeinput", { inputType: "historyUndo" });
  it.field.value = " abc";
  it.raise("input");
  it.wait(100);
  assert.equal(it.mac(), "abc");
});
