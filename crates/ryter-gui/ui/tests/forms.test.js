// A form card's values, checked without a window:
//   node crates/ryter-gui/ui/tests/forms.test.js
// It prints "ok" and exits 0, or names what failed and exits 1. Node alone.
"use strict";
const assert = require("assert");
const path = require("path");
const { flagValue, startValue, formValues, fieldWords } = require(path.join(__dirname, "..", "forms.js"));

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

test("an untouched yes/no is unanswered, unless it must be answered or started with a value", () => {
  assert.strictEqual(flagValue(fields[2], false, false), null);
  assert.strictEqual(flagValue(fields[2], true, true), true);
  assert.strictEqual(flagValue(fields[2], false, true), false);
  assert.strictEqual(flagValue({ required: true, value: null }, false, false), false);
  assert.strictEqual(flagValue({ required: false, value: false }, false, false), false);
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

let failed = 0;
for (const [name, fn] of tests) {
  try { fn(); } catch (e) { failed++; console.error(`FAIL ${name}\n  ${e.message}`); }
}
if (failed) { console.error(`${failed} failed`); process.exit(1); }
console.log("ok");
