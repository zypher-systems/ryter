// The user's bubbles matched to the session's turns, checked without a
// window:
//   node crates/ryter-gui/ui/tests/turns.test.js
// It prints "ok" and exits 0, or names what failed and exits 1. Node alone.
"use strict";
const assert = require("assert");
const path = require("path");
const { matchTurns } = require(path.join(__dirname, "..", "turns.js"));

const tests = [];
const test = (name, fn) => tests.push([name, fn]);
const turn = (number, text, rewindable = true) => ({ number, text, rewindable, message: rewindable ? number : null, checkpoint: null });
const nums = (out) => out.map((t) => (t && t.number) || t);

test("each bubble is its turn", () => {
  const out = matchTurns(["one", "two", "three"], [turn(1, "one"), turn(2, "two"), turn(3, "three")]);
  assert.deepStrictEqual(nums(out), [1, 2, 3]);
});

test("a message that never became a turn gets nothing; the rest still match", () => {
  const out = matchTurns(["one", "refused", "two"], [turn(1, "one"), turn(2, "two")]);
  assert.deepStrictEqual(nums(out), [1, null, 2]);
});

test("a running turn's bubble, not numbered yet, gets nothing", () => {
  const out = matchTurns(["one", "two", "now"], [turn(1, "one"), turn(2, "two")]);
  assert.deepStrictEqual(nums(out), [1, 2, null]);
});

test("turns before a compaction show as compacted", () => {
  const turns = [turn(1, "one", false), turn(2, "two", false), turn(3, "three"), turn(4, "four")];
  const out = matchTurns(["one", "two", "three", "four"], turns);
  assert.deepStrictEqual(nums(out), ["compacted", "compacted", 3, 4]);
  // A resumed session shows the extract where the folded turns were.
  const resumed = matchTurns(["[compacted earlier context] …", "three", "four"], turns);
  assert.deepStrictEqual(nums(resumed), ["compacted", 3, 4]);
});

test("with no compaction, older bubbles are no turn", () => {
  const out = matchTurns(["gone", "one"], [turn(1, "one")]);
  assert.deepStrictEqual(nums(out), [null, 1]);
});

test("a command's bubble takes its turn; whitespace is not a difference", () => {
  const out = matchTurns(["/tidy x", "  two\n"], [turn(1, "# Skill: tidy\nx"), turn(2, "two")]);
  assert.deepStrictEqual(nums(out), [1, 2]);
});

test("after a rewind to turn 2 only turn 1 is left", () => {
  const out = matchTurns(["one"], [turn(1, "one")]);
  assert.deepStrictEqual(nums(out), [1]);
  assert.deepStrictEqual(matchTurns([], [turn(1, "one")]), []);
  assert.deepStrictEqual(nums(matchTurns(["one"], [])), [null]);
});

let failed = 0;
for (const [name, fn] of tests) {
  try { fn(); } catch (e) { failed++; console.error("FAIL " + name + "\n  " + (e && e.message)); }
}
if (failed) { console.error(failed + " failed"); process.exit(1); }
console.log("ok");
