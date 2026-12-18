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

test("a turn with no bubble (inbound MCP) is skipped; a command's bubble takes only its own", () => {
  // Turn 1 `/tidy src`, turn 2 another agent's prompt, turn 3 typed.
  const turns = [turn(1, "# Skill: tidy\n\nTidy.\n\nArguments: src"), turn(2, "from another agent"), turn(3, "fix tests")];
  const out = matchTurns(["/tidy src", "fix tests"], turns);
  assert.deepStrictEqual(nums(out), [1, 3]);
  // Plain bubbles older than the bubble-less turn keep their actions.
  const plain = matchTurns(["one", "three"], [turn(1, "one"), turn(2, "inbound"), turn(3, "three")]);
  assert.deepStrictEqual(nums(plain), [1, 3]);
});

test("a command's bubble never takes another turn", () => {
  // A command sent while no key was set never became a turn.
  const out = matchTurns(["one", "/tidy x", "two"], [turn(1, "one"), turn(2, "two")]);
  assert.deepStrictEqual(nums(out), [1, null, 2]);
  const other = matchTurns(["/tidy x"], [turn(1, "# Skill: review\n\nLook.")]);
  assert.deepStrictEqual(nums(other), [null]);
});

test("a message that never ran, with the words of an older turn, takes nothing from it", () => {
  const out = matchTurns(["yes", "go on", "yes"], [turn(1, "yes"), turn(2, "go on")]);
  assert.deepStrictEqual(nums(out), [1, 2, null]);
});

test("a compaction and a bubble-less turn together", () => {
  const turns = [turn(1, "one", false), turn(2, "two"), turn(3, "inbound"), turn(4, "four")];
  const out = matchTurns(["one", "two", "four"], turns);
  assert.deepStrictEqual(nums(out), ["compacted", 2, 4]);
});

let failed = 0;
for (const [name, fn] of tests) {
  try { fn(); } catch (e) { failed++; console.error("FAIL " + name + "\n  " + (e && e.message)); }
}
if (failed) { console.error(failed + " failed"); process.exit(1); }
console.log("ok");
