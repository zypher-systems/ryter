// Ctrl+F's matching in the window, checked without a window:
//   node crates/ryter-gui/ui/tests/find.test.js
// It prints "ok" and exits 0, or names what failed and exits 1. Node alone.
"use strict";
const assert = require("assert");
const path = require("path");
const { findIn } = require(path.join(__dirname, "..", "find.js"));

const tests = [];
const test = (name, fn) => tests.push([name, fn]);
const cut = (text, q) => findIn(text, q).map(([s, e]) => text.slice(s, e));

test("case-insensitive, every match in order", () => {
  assert.deepStrictEqual(findIn("Fix the login, then fix LOGIN again", "login"), [[8, 13], [24, 29]]);
  assert.deepStrictEqual(cut("Fix the login, then fix LOGIN again", "LoGiN"), ["login", "LOGIN"]);
});

test("a blank query finds nothing", () => {
  assert.deepStrictEqual(findIn("anything", ""), []);
  assert.deepStrictEqual(findIn("anything", "   "), []);
  assert.deepStrictEqual(findIn("", "a"), []);
});

test("matches don't overlap", () => {
  assert.deepStrictEqual(findIn("aaaa", "aa"), [[0, 2], [2, 4]]);
  assert.deepStrictEqual(findIn("aaa", "aa"), [[0, 2]]);
});

test("the query's own spaces at the ends are not looked for", () => {
  assert.deepStrictEqual(cut("a word here", " word "), ["word"]);
});

test("positions are the string's own, past letters outside the BMP", () => {
  const t = "🦀 crab 🦀 Crab";
  assert.deepStrictEqual(cut(t, "crab"), ["crab", "Crab"]);
  assert.deepStrictEqual(findIn(t, "🦀"), [[0, 2], [8, 10]]);
});

test("a letter whose lower case is longer is still covered whole", () => {
  // "İ" lowers to "i̇" (two units): a match ending in it takes all of it.
  const t = "İstanbul and istanbul";
  const got = cut(t, "i̇stanbul");
  assert.deepStrictEqual(got, ["İstanbul"]);
  assert.deepStrictEqual(cut("Ärger ärger", "ÄRGER"), ["Ärger", "ärger"]);
});

let failed = 0;
for (const [name, fn] of tests) {
  try { fn(); } catch (e) { failed++; console.error("FAIL " + name + "\n  " + e.message); }
}
if (failed) process.exit(1);
console.log("ok");
