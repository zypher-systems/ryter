// A form card's values, checked without a window:
//   node crates/ryter-gui/ui/tests/forms.test.js
// It prints "ok" and exits 0, or names what failed and exits 1. Node alone.
"use strict";
const assert = require("assert");
const path = require("path");
const { flagValue, flagAsList, listFlag, startValue, formValues, fieldWords, typedModelId, typedIdRefusal, MODEL_ID_MAX, FORMAT_CHARS, WHITE_SPACE } = require(path.join(__dirname, "..", "forms.js"));

const tests = [];
const test = (name, fn) => tests.push([name, fn]);

// As ryter-app's FormState::card draws them.
const fields = [
  { name: "colour", kind: "choice", options: ["red", "green"], labels: ["Red", "Green"], required: true, value: null, words: "one of the choices" },
  { name: "count", kind: "integer", required: false, value: "2", words: "a whole number from 1 to 5" },
  { name: "sure", kind: "boolean", required: false, value: null, words: "yes or no" },
  { name: "note", kind: "text", required: false, value: "", words: "text" },
];

test("each control starts at the card's value", () => {
  assert.deepStrictEqual(fields.map(startValue), ["", "2", false, ""]);
  assert.strictEqual(startValue({ kind: "boolean", value: true }), true);
  assert.strictEqual(startValue({ kind: "choice", value: "green" }), "green");
});

test("an untouched yes/no is unanswered, unless it started with a value", () => {
  assert.strictEqual(flagValue(fields[2], false, false), null);
  assert.strictEqual(flagValue(fields[2], true, true), true);
  assert.strictEqual(flagValue(fields[2], false, true), false);
  // A needed one never answered is not a "no": it is left out, and the
  // session's check says it needs an answer, as the TUI's card does.
  assert.strictEqual(flagValue({ required: true, value: null }, false, false), null);
  assert.deepStrictEqual(formValues([{ name: "confirm" }], [flagValue({ required: true, value: null }, false, false)]), {});
  assert.strictEqual(flagValue({ required: false, value: false }, false, false), false);
});

test("a needed yes/no with no start is a list, and its — is unanswered", () => {
  assert.strictEqual(flagAsList({ required: true, value: null }), true);
  assert.strictEqual(flagAsList({ required: true, value: false }), false);
  assert.strictEqual(flagAsList({ required: false, value: null }), false);
  assert.strictEqual(listFlag("yes"), true);
  assert.strictEqual(listFlag("no"), false);
  assert.strictEqual(listFlag(""), null);
});

test("a number goes as typed, so text that isn't one reaches the check", () => {
  assert.deepStrictEqual(formValues(fields, ["", "1,5", null, ""]), { count: "1,5" });
});

test("empty fields are left out; the rest go as shown", () => {
  assert.deepStrictEqual(formValues(fields, ["green", "3", null, "  "]), { colour: "green", count: "3" });
  assert.deepStrictEqual(formValues(fields, ["", "", true, "hi"]), { sure: true, note: "hi" });
  assert.deepStrictEqual(formValues(fields, ["", "", false, ""]), { sure: false });
});

test("a needed field says so", () => {
  assert.strictEqual(fieldWords(fields[0]), "one of the choices · needed");
  assert.strictEqual(fieldWords(fields[1]), "a whole number from 1 to 5");
});

// #250: as ryter-app's typed_model_id.
test("a typed model id keeps its spaces, trimmed at the ends only", () => {
  assert.deepStrictEqual(typedModelId("  Qwen 3 8B Instruct "), { id: "Qwen 3 8B Instruct" });
  assert.deepStrictEqual(typedModelId("lmstudio-community/Meta Llama 3.1  8B"), { id: "lmstudio-community/Meta Llama 3.1  8B" });
  assert.deepStrictEqual(typedModelId("x-ai/grok-4.7:nitro"), { id: "x-ai/grok-4.7:nitro" });
  assert.deepStrictEqual(typedModelId("   "), { error: "type a model id" });
  assert.deepStrictEqual(typedModelId("two\twords"), { error: "a model id is printable characters only" });
  assert.ok(typedModelId("x".repeat(MODEL_ID_MAX)).id);
  assert.ok(typedModelId("x".repeat(MODEL_ID_MAX + 1)).error.includes("at most 200"));
});

// #253: format characters refused, and the ends trimmed as Rust's str::trim.
test("a typed model id refuses format characters and trims as ryter-app", () => {
  const printable = { error: "a model id is printable characters only" };
  for (const c of ["\u200B", "\u202E", "\u00AD", "\uFEFF", "\u{E0041}", "\u061C"]) {
    assert.deepStrictEqual(typedModelId("gpt" + c + "5"), printable, c.codePointAt(0).toString(16));
    assert.deepStrictEqual(typedModelId(c + "gpt-5"), printable, c.codePointAt(0).toString(16));
    assert.deepStrictEqual(typedModelId("gpt-5" + c), printable, c.codePointAt(0).toString(16));
  }
  // U+0085 is White_Space: trimmed at the ends, a control inside.
  assert.deepStrictEqual(typedModelId("\u0085gpt-5\u0085"), { id: "gpt-5" });
  assert.deepStrictEqual(typedModelId("gpt\u00855"), printable);
  assert.deepStrictEqual(typedModelId("Qwen 3 8B\u00A0"), { id: "Qwen 3 8B" });
  assert.deepStrictEqual(typedModelId(" Qwen 3 8B "), { id: "Qwen 3 8B" });
});

// As ryter-app's typed_id_refusal: the model menu says why a filter gets
// no "Use model id" row, and says nothing while it is blank or an id.
test("a refused filter says why", () => {
  assert.strictEqual(typedIdRefusal(""), null);
  assert.strictEqual(typedIdRefusal("   "), null);
  assert.strictEqual(typedIdRefusal("gpt"), null);
  assert.strictEqual(typedIdRefusal("Qwen 3 8B"), null);
  assert.strictEqual(typedIdRefusal("openai/gpt-5\u200B"), "can't use the filter as a model id: a model id is printable characters only");
  // U+FEFF isn't White_Space to Rust: not blank, so refused, as there.
  assert.strictEqual(typedIdRefusal("\uFEFF"), "can't use the filter as a model id: a model id is printable characters only");
  assert.ok(typedIdRefusal("x".repeat(MODEL_ID_MAX + 1)).includes("at most 200"));
});

// The tables match Unicode as Node knows it, so they match ryter-app's.
test("the format and white-space tables are Unicode's", () => {
  const inR = (ranges, n) => ranges.some(([lo, hi]) => n >= lo && n <= hi);
  for (let n = 0; n <= 0x10FFFF; n++) {
    if (n >= 0xD800 && n <= 0xDFFF) continue;
    const ch = String.fromCodePoint(n);
    assert.strictEqual(inR(FORMAT_CHARS, n), /\p{Cf}/u.test(ch), "Cf " + n.toString(16));
    assert.strictEqual(inR(WHITE_SPACE, n), /\p{White_Space}/u.test(ch), "White_Space " + n.toString(16));
  }
});

let failed = 0;
for (const [name, fn] of tests) {
  try { fn(); } catch (e) { failed++; console.error(`FAIL ${name}\n  ${e.message}`); }
}
if (failed) { console.error(`${failed} failed`); process.exit(1); }
console.log("ok");
