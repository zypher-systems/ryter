// Markdown to the TUI's contract (ryter-tui's chat/markdown.rs, `R-MD-*`),
// as data: headings, paragraphs, fenced and indented code, nested lists,
// block quotes, thematic breaks and GFM tables; bold, italic, code spans,
// strikethrough, links, autolinks and escapes. The parse is a port of the
// TUI's, line for line, so a reply reads the same in both screens.
//
// Pure: no DOM, no Tauri. app.js draws the blocks as elements with text
// nodes. `node crates/ryter-gui/ui/tests/markdown.test.js` checks it.
"use strict";

// ── blocks ────────────────────────────────────────────────────────────────

function mdIndentOf(line) {
  let n = 0;
  while (n < line.length && line[n] === " ") n++;
  return n;
}
const mdBlank = (line) => line.trim() === "";

function mdFenceOpen(line) {
  if (mdIndentOf(line) > 3) return null;
  const t = line.trimStart();
  const ch = t[0];
  if (ch !== "`" && ch !== "~") return null;
  let n = 0;
  while (n < t.length && t[n] === ch) n++;
  if (n < 3) return null;
  const info = t.slice(n).trim();
  if (ch === "`" && info.includes("`")) return null;
  const lang = info.split(/\s+/)[0] || null;
  return { ch, n, lang };
}

function mdFenceClose(line, ch, n) {
  if (mdIndentOf(line) > 3) return false;
  const t = line.trim();
  return t.length > 0 && [...t].every((c) => c === ch) && t.length >= n;
}

function mdHeading(line) {
  if (mdIndentOf(line) > 3) return null;
  const t = line.trimStart();
  let n = 0;
  while (n < t.length && t[n] === "#") n++;
  if (n < 1 || n > 6) return null;
  const rest = t.slice(n);
  if (rest && !rest.startsWith(" ")) return null;
  const body = rest.trim().replace(/#+$/, "").trim();
  return { level: n, body };
}

function mdIsRule(line) {
  if (mdIndentOf(line) > 3) return false;
  const t = line.replace(/\s/g, "");
  return t.length >= 3 && (/^-+$/.test(t) || /^\*+$/.test(t) || /^_+$/.test(t));
}

// { mind, cind, ordered, number } for a list item's line, or null.
function mdListMarker(line) {
  const ind = mdIndentOf(line);
  const t = line.slice(ind);
  for (const m of ["- ", "* ", "+ ", "• "]) {
    if (t.startsWith(m)) {
      const rest = t.slice(m.length);
      const extra = Math.min(mdIndentOf(rest), 3);
      return { mind: ind, cind: ind + m.length + extra, ordered: false, number: null };
    }
  }
  if (t === "-" || t === "*" || t === "+") return { mind: ind, cind: ind + 2, ordered: false, number: null };
  const d = /^\d{1,9}/.exec(t);
  if (d) {
    const after = t.slice(d[0].length);
    if (after.startsWith(". ") || after.startsWith(") ")) {
      const extra = Math.min(mdIndentOf(after.slice(2)), 3);
      return { mind: ind, cind: ind + d[0].length + 2 + extra, ordered: true, number: parseInt(d[0], 10) };
    }
  }
  return null;
}

const mdIsQuote = (line) => mdIndentOf(line) <= 3 && line.trimStart().startsWith(">");
function mdStripQuote(line) {
  let t = line.trimStart();
  if (t.startsWith(">")) t = t.slice(1);
  return t.startsWith(" ") ? t.slice(1) : t;
}

function mdIsTableSep(line) {
  const t = line.trim();
  if (!t.includes("-") || (!t.includes("|") && !t.includes(":"))) return false;
  const body = t.replace(/^\|+/, "").replace(/\|+$/, "");
  return body.length > 0 && body.split("|").every((c) => {
    c = c.trim();
    return c.length > 0 && /^[-:]+$/.test(c) && c.includes("-");
  });
}

// One table row's cells. `\|` is a pipe in the cell; every other pipe
// ends one. A backtick never changes where a cell ends, so an unmatched
// one cannot swallow the rest of the row (#186).
function mdSplitCells(line) {
  let t = line.trim();
  if (t.startsWith("|")) t = t.slice(1);
  if (t.endsWith("|") && !t.endsWith("\\|")) t = t.slice(0, -1);
  const cells = [];
  let cur = "";
  for (let i = 0; i < t.length; i++) {
    const c = t[i];
    if (c === "\\" && t[i + 1] === "|") { cur += "|"; i++; }
    else if (c === "|") { cells.push(cur.trim()); cur = ""; }
    else cur += c;
  }
  cells.push(cur.trim());
  return cells;
}

function mdStartsBlock(line) {
  return mdFenceOpen(line) !== null || mdHeading(line) !== null || mdIsRule(line) || mdIsQuote(line) || mdListMarker(line) !== null;
}

function mdAlign(cell) {
  const l = cell.startsWith(":"), r = cell.endsWith(":");
  return l && r ? "center" : r ? "right" : "left";
}

function mdParseLines(lines, depth) {
  const out = [];
  let i = 0, afterBlank = true;
  while (i < lines.length) {
    const line = lines[i];
    if (mdBlank(line)) { i++; afterBlank = true; continue; }
    const fence = mdFenceOpen(line);
    if (fence) {
      const body = [];
      let j = i + 1, closed = false;
      while (j < lines.length) {
        if (mdFenceClose(lines[j], fence.ch, fence.n)) { closed = true; j++; break; }
        body.push(lines[j]);
        j++;
      }
      out.push({ type: "code", lang: fence.lang, lines: body, closed });
      i = j; afterBlank = false; continue;
    }
    const h = mdHeading(line);
    if (h) {
      out.push({ type: "heading", level: h.level, runs: parseInline(h.body) });
      i++; afterBlank = false; continue;
    }
    if (mdIsRule(line) && !mdListMarker(line)) {
      out.push({ type: "rule" });
      i++; afterBlank = false; continue;
    }
    if (mdIsQuote(line)) {
      const inner = [];
      let j = i;
      while (j < lines.length && mdIsQuote(lines[j])) { inner.push(mdStripQuote(lines[j])); j++; }
      out.push({ type: "quote", blocks: mdParseLines(inner, depth) });
      i = j; afterBlank = false; continue;
    }
    if (line.includes("|") && i + 1 < lines.length && mdIsTableSep(lines[i + 1])) {
      const header = mdSplitCells(line).map(parseInline);
      const align = mdSplitCells(lines[i + 1]).map(mdAlign);
      const rows = [];
      let j = i + 2;
      while (j < lines.length && !mdBlank(lines[j]) && lines[j].includes("|")) {
        rows.push(mdSplitCells(lines[j]).map(parseInline));
        j++;
      }
      out.push({ type: "table", align, header, rows });
      i = j; afterBlank = false; continue;
    }
    const lm = mdListMarker(line);
    if (lm && (depth < 4 || lm.mind === 0)) {
      const [block, next] = mdParseList(lines, i, lm.ordered, depth);
      out.push(block);
      i = next; afterBlank = false; continue;
    }
    if (afterBlank && mdIndentOf(line) >= 4) {
      const body = [];
      let j = i;
      while (j < lines.length && (mdBlank(lines[j]) || mdIndentOf(lines[j]) >= 4)) {
        body.push(mdBlank(lines[j]) ? "" : lines[j].slice(4));
        j++;
      }
      while (body.length && body[body.length - 1] === "") body.pop();
      out.push({ type: "code", lang: null, lines: body, closed: true });
      i = j; afterBlank = false; continue;
    }
    // A paragraph: until a blank line or a block opens.
    const para = [line.trim()];
    let j = i + 1;
    while (j < lines.length && !mdBlank(lines[j]) && !mdStartsBlock(lines[j])) {
      if (lines[j].includes("|") && j + 1 < lines.length && mdIsTableSep(lines[j + 1])) break;
      para.push(lines[j].trim());
      j++;
    }
    out.push({ type: "para", runs: parseInline(para.join(" ")) });
    i = j; afterBlank = false;
  }
  return out;
}

function mdParseList(lines, start, ordered, depth) {
  const items = [];
  let i = start;
  const base = mdListMarker(lines[start]).mind;
  while (i < lines.length) {
    const m = mdListMarker(lines[i]);
    if (!m || m.ordered !== ordered || m.mind !== base) break;
    const body = [lines[i].slice(Math.min(m.cind, lines[i].length))];
    let j = i + 1;
    while (j < lines.length) {
      const l = lines[j];
      if (mdBlank(l)) {
        // A blank line stays in the item only when more indented text follows.
        const next = j + 1 < lines.length ? lines[j + 1] : "";
        if (!mdBlank(next) && mdIndentOf(next) >= Math.min(Math.max(m.cind, 1), 2) && mdIndentOf(next) > m.mind) {
          body.push(""); j++; continue;
        }
        break;
      }
      const ind = mdIndentOf(l);
      const nested = mdListMarker(l) !== null && ind > m.mind;
      if (ind >= m.cind || nested) { body.push(l.slice(Math.min(ind, m.cind))); j++; continue; }
      break;
    }
    items.push({ number: m.number, blocks: mdParseLines(body, depth + 1) });
    i = j;
    // Blank lines between sibling items.
    while (i < lines.length && mdBlank(lines[i])) {
      const n = i + 1 < lines.length ? mdListMarker(lines[i + 1]) : null;
      if (n && n.mind === base && n.ordered === ordered) i++;
      else break;
    }
  }
  return [{ type: "list", ordered, items }, i];
}

// The blocks of a reply.
function parseBlocks(text) {
  return mdParseLines(String(text).split("\n").map((l) => l.replace(/\r$/, "")), 0);
}

// ── inline ────────────────────────────────────────────────────────────────

function mdRun(text, f) {
  return { text, bold: !!f.bold, italic: !!f.italic, code: !!f.code, strike: !!f.strike, url: f.url || null };
}

// The next run of exactly `n` `ch` at or after `from`, or -1.
function mdFindRun(chars, from, ch, n) {
  let i = from;
  while (i < chars.length) {
    if (chars[i] === ch) {
      let k = 0;
      while (i + k < chars.length && chars[i + k] === ch) k++;
      if (k === n) return i;
      i += k;
    } else i++;
  }
  return -1;
}

// Underscore emphasis only at word boundaries (`snake_case` stays literal).
function mdBoundary(chars, i, n) {
  const word = (c) => c !== undefined && /[\p{L}\p{N}]/u.test(c);
  return !(word(chars[i - 1]) && word(chars[i + n]));
}

function mdStartsAt(chars, i, pat) {
  for (let k = 0; k < pat.length; k++) if (chars[i + k] !== pat[k]) return false;
  return true;
}

function mdParseLink(chars, start) {
  let depth = 0, close = -1;
  for (let i = start; i < chars.length; i++) {
    if (chars[i] === "[") depth++;
    else if (chars[i] === "]") { depth--; if (depth === 0) { close = i; break; } }
  }
  if (close < 0 || chars[close + 1] !== "(") return null;
  let end = -1;
  for (let i = close + 2; i < chars.length; i++) if (chars[i] === ")") { end = i; break; }
  if (end < 0) return null;
  const label = chars.slice(start + 1, close).join("");
  const url = (chars.slice(close + 2, end).join("").trim().split(/\s+/)[0]) || "";
  return { label, url, end: end + 1 };
}

// A line's inline markdown as flat runs: { text, bold, italic, code,
// strike, url }.
function parseInline(text) {
  const chars = Array.from(String(text));
  const runs = [];
  let buf = "", bold = false, italic = false, strike = false, i = 0;
  const flush = () => { if (buf) runs.push(mdRun(buf, { bold, italic, strike })); buf = ""; };
  while (i < chars.length) {
    const c = chars[i];
    // Escapes.
    if (c === "\\" && i + 1 < chars.length && /^[!-/:-@[-`{-~]$/.test(chars[i + 1])) {
      buf += chars[i + 1]; i += 2; continue;
    }
    // A code span: closed by a backtick run of the same length. One that
    // never closes is plain text, as the TUI reads it.
    if (c === "`") {
      let n = 0;
      while (chars[i + n] === "`") n++;
      const end = mdFindRun(chars, i + n, "`", n);
      if (end >= 0) {
        flush();
        runs.push(mdRun(chars.slice(i + n, end).join("").trim(), { code: true }));
        i = end + n; continue;
      }
    }
    // [text](url)
    if (c === "[") {
      const link = mdParseLink(chars, i);
      if (link) {
        flush();
        for (const r of parseInline(link.label)) {
          r.url = link.url;
          r.bold = r.bold || bold;
          r.italic = r.italic || italic;
          runs.push(r);
        }
        i = link.end; continue;
      }
    }
    // <http://…>
    if (c === "<") {
      let end = -1;
      for (let k = i + 1; k < chars.length; k++) if (chars[k] === ">") { end = k; break; }
      if (end >= 0) {
        const inner = chars.slice(i + 1, end).join("");
        if (inner.startsWith("http://") || inner.startsWith("https://")) {
          flush();
          runs.push(mdRun(inner, { url: inner }));
          i = end + 1; continue;
        }
      }
    }
    // A bare URL.
    if (c === "h" && (mdStartsAt(chars, i, "http://") || mdStartsAt(chars, i, "https://"))) {
      let end = i;
      while (end < chars.length && !/\s/.test(chars[end]) && chars[end] !== "<" && chars[end] !== ">") end++;
      while (end > i && ".,);:!?".includes(chars[end - 1])) end--;
      const url = chars.slice(i, end).join("");
      flush();
      runs.push(mdRun(url, { url }));
      i = end; continue;
    }
    // ~~strike~~
    if (c === "~" && chars[i + 1] === "~") {
      if (strike || mdFindRun(chars, i + 2, "~", 2) >= 0) { flush(); strike = !strike; i += 2; continue; }
    }
    // **bold** and __bold__
    if ((c === "*" || c === "_") && chars[i + 1] === c) {
      const closes = bold || mdFindRun(chars, i + 2, c, 2) >= 0;
      if (closes && (c === "*" || mdBoundary(chars, i, 2))) { flush(); bold = !bold; i += 2; continue; }
    }
    // *italic* and _italic_
    if (c === "*" || c === "_") {
      const closes = italic || mdFindRun(chars, i + 1, c, 1) >= 0;
      const ok = c === "_" ? mdBoundary(chars, i, 1) : true;
      const notSpaceAfter = italic || (i + 1 < chars.length && !/\s/.test(chars[i + 1]));
      if (closes && ok && notSpaceAfter) { flush(); italic = !italic; i += 1; continue; }
    }
    buf += c; i++;
  }
  flush();
  return runs;
}

// ── paths ─────────────────────────────────────────────────────────────────

// Whether a word names a file the viewer could show: `src/main.rs`,
// `./a.toml:12`, `Cargo.toml` (in a code span). A URL is not a path.
// `bare`: a word of plain text, which must have a folder in it, so a
// sentence's `e.g.` or `v1.2` is left as words.
function looksLikePath(word, bare) {
  const w = String(word);
  if (!w || w.length > 300 || /\s/.test(w) || /^[a-z][a-z0-9+.-]*:\/\//i.test(w)) return false;
  const m = /^((?:~|\.{1,2})?\/?(?:[\w.@+-]+\/)*)([\w@+-][\w.@+-]*\.[A-Za-z][A-Za-z0-9]{0,9})(:\d+(?:[-:]\d+)?)?$/.exec(w);
  if (!m) return false;
  if (bare && !m[1].includes("/")) return false;
  return true;
}

// A plain-text run's words, the paths in it marked: [{ text, path }].
function splitPaths(text) {
  const out = [];
  let last = 0;
  for (const m of String(text).matchAll(/\S+/g)) {
    // Trailing punctuation is the sentence's, not the path's.
    const word = m[0].replace(/^[("'`]+/, "").replace(/[)"'`.,;:!?]+$/, "");
    const at = m.index + m[0].indexOf(word);
    if (word && looksLikePath(word, true)) {
      if (at > last) out.push({ text: text.slice(last, at), path: null });
      out.push({ text: word, path: word });
      last = at + word.length;
    }
  }
  if (last < text.length) out.push({ text: text.slice(last), path: null });
  return out;
}

// What a reply's code blocks hold, in order, for "copy" and highlighting.
function codeBlocks(blocks) {
  const out = [];
  const walk = (bs) => {
    for (const b of bs) {
      if (b.type === "code") out.push(b);
      else if (b.type === "quote") walk(b.blocks);
      else if (b.type === "list") for (const it of b.items) walk(it.blocks);
    }
  };
  walk(blocks);
  return out;
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = { parseBlocks, parseInline, looksLikePath, splitPaths, codeBlocks, mdSplitCells };
}
