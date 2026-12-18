// Ctrl+F in the conversation (0.76.0): a strip above the chat finds a word
// in what was said, marks each match, and Enter and Shift+Enter jump from
// one to the next, as the TUI's find bar does with n and N. It looks where
// ryter-core's search looks: your messages and the model's replies, not
// tool rows. A match is marked by wrapping its own text node in a <mark>:
// the words stay text nodes, nothing is set as HTML.
//
// findIn is pure, so node can check it without a window
// (tests/find.test.js).
"use strict";

// Every case-insensitive match of `query` in `text`, in order and not
// overlapping, as [start, end) pairs in the string's own (UTF-16) indices.
// A letter whose lower case is longer (İ) is matched as its lower case, and
// the pair still covers the whole letter. A blank query finds nothing.
function findIn(text, query) {
  const q = String(query || "").trim().toLowerCase();
  const t = String(text || "");
  if (!q) return [];
  let low = "";
  const starts = [];
  const ends = [];
  for (let i = 0; i < t.length;) {
    const cp = t.codePointAt(i);
    const len = cp > 0xffff ? 2 : 1;
    const lc = t.slice(i, i + len).toLowerCase();
    for (let k = 0; k < lc.length; k++) { starts.push(i); ends.push(i + len); }
    low += lc;
    i += len;
  }
  const out = [];
  for (let at = low.indexOf(q); at !== -1; at = low.indexOf(q, at + q.length)) {
    const s = starts[at];
    const e = ends[at + q.length - 1];
    // Two matches inside one letter's lower case would overlap: the first wins.
    if (out.length && s < out[out.length - 1][1]) continue;
    out.push([s, e]);
  }
  return out;
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = { findIn };
}

// ── the strip (the window only) ───────────────────────────────────────────

if (typeof document !== "undefined") {
  const F = { query: "", marks: [], at: -1, timer: null };

  // Where it looks: the messages' own words, as the search does.
  const FIND_IN = "#convo .msg-user .msg-body, #convo .msg-assistant .msg-body";

  const findClear = () => {
    for (const m of F.marks) {
      const p = m.parentNode;
      if (!p) continue;
      p.replaceChild(document.createTextNode(m.textContent), m);
      p.normalize();
    }
    F.marks = [];
    F.at = -1;
  };

  const findCount = () => {
    const n = F.marks.length;
    $("find-count").textContent = !F.query ? "" : n ? `${F.at + 1} of ${n}` : "No matches";
    $("find-strip").classList.toggle("none", !!F.query && !n);
    $("find-prev").disabled = $("find-next").disabled = n === 0;
  };

  const findShow = () => {
    F.marks.forEach((m, i) => m.classList.toggle("current", i === F.at));
    // After the chat's own scroll to its end (a session just drawn
    // scrolls there on the next frame), or it would win.
    const m = F.marks[F.at];
    if (m) requestAnimationFrame(() => { if (m.isConnected) m.scrollIntoView({ block: "center" }); });
    findCount();
  };

  // Mark every match of `query`; the one shown first is the first below
  // the top of the chat as it stands (`first`: the first of all).
  const findRun = (query, first) => {
    findClear();
    F.query = String(query || "").trim();
    if (!F.query) { findCount(); return; }
    for (const root of document.querySelectorAll(FIND_IN)) {
      const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      const nodes = [];
      for (let n = walk.nextNode(); n; n = walk.nextNode()) nodes.push(n);
      for (const node of nodes) {
        const found = findIn(node.data, F.query);
        let cur = node;
        let done = 0;
        for (const [s, e] of found) {
          const hit = cur.splitText(s - done);
          cur = hit.splitText(e - s);
          done = e;
          const mark = el("mark", { class: "find-hit" });
          hit.parentNode.replaceChild(mark, hit);
          mark.append(hit);
          F.marks.push(mark);
        }
      }
    }
    F.at = 0;
    if (!first && F.marks.length) {
      const top = $("convo").getBoundingClientRect().top;
      const below = F.marks.findIndex((m) => m.getBoundingClientRect().top >= top);
      if (below > 0) F.at = below;
    }
    findShow();
  };

  // The next match (`step` 1) or the one before (-1), round the end. The
  // reply streaming now redraws itself: marks it took away are dropped.
  const findGo = (step) => {
    const q = $("find-input").value.trim();
    if (q !== F.query) { findRun(q); return; }
    const before = F.marks[F.at];
    F.marks = F.marks.filter((m) => m.isConnected);
    const n = F.marks.length;
    if (!n) { F.at = -1; findCount(); return; }
    const was = before ? F.marks.indexOf(before) : -1;
    F.at = was === -1 ? 0 : (was + step + n) % n;
    findShow();
  };

  // Open the strip, with `query` in it when given (a sessions-filter hit
  // opens it on the words it found), and take the keys.
  window.openFind = (query, pick) => {
    const strip = $("find-strip");
    const input = $("find-input");
    strip.hidden = false;
    if (query !== undefined && query !== null) input.value = query;
    findRun(input.value, query !== undefined && query !== null);
    if (pick && F.marks.length) {
      const i = F.marks.findIndex(pick);
      if (i > 0) { F.at = i; findShow(); }
    }
    input.focus();
    input.select();
  };

  window.closeFind = () => {
    clearTimeout(F.timer);
    findClear();
    F.query = "";
    $("find-strip").hidden = true;
    $("find-count").textContent = "";
    $("input").focus();
  };

  // The conversation was drawn again (a session opened, a rewind): what
  // was marked is gone, so the strip, if open, looks again.
  window.findAgain = () => {
    if ($("find-strip").hidden) return;
    F.marks = [];
    findRun($("find-input").value, true);
  };

  const input = $("find-input");
  input.addEventListener("input", () => {
    clearTimeout(F.timer);
    F.timer = setTimeout(() => findRun(input.value), 120);
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !composing(e)) {
      e.preventDefault();
      clearTimeout(F.timer);
      findGo(e.shiftKey ? -1 : 1);
    } else if (e.key === "Escape") {
      // The strip's own: Esc here never stops a turn.
      e.preventDefault();
      e.stopPropagation();
      window.closeFind();
    }
  });
  $("find-next").addEventListener("click", () => findGo(1));
  $("find-prev").addEventListener("click", () => findGo(-1));
  $("find-close").addEventListener("click", () => window.closeFind());
  document.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "f") {
      // Not over a sheet, and not on the project chooser.
      if (P.open || $("app").classList.contains("choosing")) return;
      e.preventDefault();
      window.openFind();
    }
  });
}
