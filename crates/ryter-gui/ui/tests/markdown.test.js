// The window's markdown parser, checked without a window:
//   node crates/ryter-gui/ui/tests/markdown.test.js
// It prints "ok" and exits 0, or names what failed and exits 1. No test
// runner, no packages: node alone. The cargo tests don't run it (they
// may not count on node being installed).
"use strict";
const assert = require("assert");
const path = require("path");
const md = require(path.join(__dirname, "..", "markdown.js"));

const tests = [];
const test = (name, fn) => tests.push([name, fn]);
const text = (runs) => runs.map((r) => r.text).join("");

test("the 0.69.0 reply: h2, quote, table with backticks, link, rust block", () => {
  const b = md.parseBlocks("## Plan\n\n> keep it *small*\n\n| a | `b` |\n|:--|--:|\n| `x | y |\n\nSee [docs](https://example.com).\n\n```rust\nfn main() {}\n```\n");
  assert.deepStrictEqual(b.map((x) => x.type), ["heading", "quote", "table", "para", "code"]);
  assert.strictEqual(b[0].level, 2);
  assert.strictEqual(b[1].blocks[0].type, "para");
  assert.ok(b[1].blocks[0].runs.some((r) => r.italic && r.text === "small"));
  const t = b[2];
  assert.deepStrictEqual(t.align, ["left", "right"]);
  assert.strictEqual(t.header[1][0].code, true);
  // #186: the unmatched backtick stays in its cell and the row keeps both cells.
  assert.strictEqual(t.rows[0].length, 2);
  assert.strictEqual(text(t.rows[0][0]), "`x");
  assert.strictEqual(text(t.rows[0][1]), "y");
  const link = b[3].runs.find((r) => r.url);
  assert.strictEqual(link.text, "docs");
  assert.strictEqual(link.url, "https://example.com");
  assert.strictEqual(b[4].lang, "rust");
  assert.deepStrictEqual(b[4].lines, ["fn main() {}"]);
  assert.strictEqual(b[4].closed, true);
});

test("escaped pipes are cell text, alignment reads every form", () => {
  const b = md.parseBlocks("| p | q | r |\n|---|:-:|--:|\n| a \\| b | `c\\|d` | e |\n");
  assert.deepStrictEqual(b[0].align, ["left", "center", "right"]);
  assert.strictEqual(text(b[0].rows[0][0]), "a | b");
  assert.strictEqual(b[0].rows[0][1][0].code, true);
  assert.strictEqual(b[0].rows[0][1][0].text, "c|d");
  assert.strictEqual(text(b[0].rows[0][2]), "e");
});

test("inline: bold, italic, strike, code, autolink, bare url, escapes, snake_case", () => {
  const r = md.parseInline("**b** *i* ~~s~~ `c` <https://a.b> https://x.y/z. \\*lit\\* snake_case_name");
  assert.ok(r.find((x) => x.bold && x.text === "b"));
  assert.ok(r.find((x) => x.italic && x.text === "i"));
  assert.ok(r.find((x) => x.strike && x.text === "s"));
  assert.ok(r.find((x) => x.code && x.text === "c"));
  assert.ok(r.find((x) => x.url === "https://a.b"));
  assert.ok(r.find((x) => x.url === "https://x.y/z"), "the full stop is the sentence's");
  assert.ok(text(r).includes("*lit*"));
  assert.ok(text(r).includes("snake_case_name"));
  // A double-backtick span holds a single backtick.
  assert.strictEqual(md.parseInline("``a ` b``")[0].text, "a ` b");
  // An unmatched backtick is a backtick.
  assert.strictEqual(text(md.parseInline("it's `open")), "it's `open");
});

test("headings, rules, nested lists, ordered numbers, indented code", () => {
  const b = md.parseBlocks("# One\n###### Six\n####### seven\n\n---\n\n- a\n  - b\n    - c\n- d\n\n3. three\n4. four\n");
  assert.strictEqual(b[0].level, 1);
  assert.strictEqual(b[1].level, 6);
  assert.strictEqual(b[2].type, "para");
  assert.strictEqual(b[3].type, "rule");
  const list = b[4];
  assert.strictEqual(list.ordered, false);
  assert.strictEqual(list.items.length, 2);
  assert.strictEqual(list.items[0].blocks[1].type, "list");
  assert.strictEqual(list.items[0].blocks[1].items[0].blocks[1].type, "list");
  assert.strictEqual(b[5].ordered, true);
  assert.deepStrictEqual(b[5].items.map((i) => i.number), [3, 4]);
  const c = md.parseBlocks("text\n\n    indented\n    code\n");
  assert.strictEqual(c[1].type, "code");
  assert.deepStrictEqual(c[1].lines, ["indented", "code"]);
});

test("an unclosed fence mid-stream is code, not closed", () => {
  const b = md.parseBlocks("text\n\n```py\nprint(1)\n");
  assert.strictEqual(b[1].type, "code");
  assert.strictEqual(b[1].closed, false);
  assert.strictEqual(md.codeBlocks(b).length, 1);
});

test("paths: a folder in plain text, a file name in a code span, never a URL", () => {
  assert.ok(md.looksLikePath("src/main.rs", true));
  assert.ok(md.looksLikePath("./crates/a/b.toml:12", true));
  assert.ok(md.looksLikePath("src/a.rs:10-20", true));
  assert.ok(md.looksLikePath("Cargo.toml", false));
  assert.ok(!md.looksLikePath("Cargo.toml", true));
  assert.ok(!md.looksLikePath("e.g.", false));
  assert.ok(!md.looksLikePath("https://x.y/a.rs", false));
  assert.ok(!md.looksLikePath("a b.rs", false));
  const parts = md.splitPaths("Look at src/lib.rs:4, then (docs/guide.md).");
  assert.deepStrictEqual(parts.filter((p) => p.path).map((p) => p.path), ["src/lib.rs:4", "docs/guide.md"]);
  assert.strictEqual(parts.map((p) => p.text).join(""), "Look at src/lib.rs:4, then (docs/guide.md).");
});

let failed = 0;
for (const [name, fn] of tests) {
  try { fn(); } catch (e) { failed++; console.error("FAIL " + name + "\n  " + (e && e.message)); }
}
if (failed) { console.error(failed + " of " + tests.length + " failed"); process.exit(1); }
console.log("ok: " + tests.length + " markdown checks");
