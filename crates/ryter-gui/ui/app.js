// Ryter's window. It draws what the session sends (the worker's events,
// as the session log writes them) and asks the session for things through
// commands; the gate, the agent and every decision stay in Rust. Everything
// shown is set as text, never as HTML.
"use strict";

const tauri = window.__TAURI__;
const invoke = tauri.core.invoke;
const listen = tauri.event.listen;

// ── small DOM helpers ─────────────────────────────────────────────────────

// A path for a box that cuts it from the left (`direction: rtl` in the
// CSS). The marks keep it left to right inside: without them a leading or
// trailing dot takes the box's direction and moves to the other end
// (`.ryter/plan.md` drawn as `ryter/plan.md.`).
function cutPath(path) {
  return "\u200E" + path + "\u200E";
}

function el(tag, attrs, ...kids) {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === null || v === undefined || v === false) continue;
    if (k === "class") n.className = v;
    else if (k.startsWith("on")) n.addEventListener(k.slice(2), v);
    else n.setAttribute(k, v === true ? "" : v);
  }
  for (const k of kids.flat()) {
    if (k === null || k === undefined || k === false) continue;
    n.append(k instanceof Node ? k : document.createTextNode(String(k)));
  }
  return n;
}
const $ = (id) => document.getElementById(id);

// An Enter that ends an IME composition picks the composed text: it sends
// and answers nothing. WebKitGTK reports such a key as keyCode 229 and does
// not always set isComposing.
const composing = (e) => e.isComposing || e.keyCode === 229;

function call(cmd, args) {
  return invoke(cmd, args || {}).catch((e) => toast(String(e)));
}

let toastTimer = null;
function toast(text) {
  const t = $("toast");
  t.textContent = text;
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, 6000);
}

// ── markdown ──────────────────────────────────────────────────────────────
// markdown.js parses to the TUI's contract; this draws the blocks. Every
// piece of the model's text is a text node: nothing is set as HTML.

// A link: an anchor with no address on it, so the window can never go to it. A
// click asks the session to check it and hand it to the system's browser.
function linkNode(url, kids) {
  const go = (e) => { e.preventDefault(); e.stopPropagation(); openLink(url); };
  return el("a", { class: "md-link", role: "link", tabindex: "0", title: url, onclick: go,
    onkeydown: (e) => { if (e.key === "Enter") go(e); } }, kids);
}
function openLink(url) {
  invoke("open_link", { url }).catch((e) => toast(String(e)));
}

// A path a reply names: a click opens the read-only viewer.
function pathNode(tag, path, kids, cls) {
  const go = (e) => { e.preventDefault(); e.stopPropagation(); viewFile(path); };
  return el(tag, { class: "md-path" + (cls ? " " + cls : ""), role: "link", tabindex: "0", title: "View " + path, onclick: go,
    onkeydown: (e) => { if (e.key === "Enter") go(e); } }, kids);
}
// The file the viewer last asked for: an answer for an earlier click that
// arrives after it is dropped.
let fileViewWanted = null;
function viewFile(path) { fileViewWanted = path; call("view_file", { path }); }

function runNodes(runs) {
  const out = [];
  for (const r of runs) {
    let kids;
    if (r.code) kids = [!r.url && looksLikePath(r.text, false) ? pathNode("code", r.text, r.text) : el("code", {}, r.text)];
    else if (r.url) kids = [r.text];
    else kids = splitPaths(r.text).map((p) => (p.path ? pathNode("span", p.path, p.text) : p.text));
    let n = kids;
    if (r.strike) n = [el("s", {}, n)];
    if (r.italic) n = [el("em", {}, n)];
    if (r.bold) n = [el("strong", {}, n)];
    if (r.url) n = [linkNode(r.url, n)];
    out.push(...n);
  }
  return out;
}

// Highlighted runs for a code block, from the session's highlighter (the
// TUI's), kept by block so a streaming reply asks once per block.
const HL = { done: new Map(), asked: new Map() };
function paintCode(node, lang, code) {
  const key = (lang || "") + "\u0000" + code;
  const fill = (v) => {
    if (!v || !Array.isArray(v.rows)) return;
    const kids = [];
    v.rows.forEach((row, i) => {
      if (i) kids.push("\n");
      for (const [text, slot] of row) kids.push(slot === "code" ? text : el("span", { class: "syn-" + slot }, text));
    });
    node.replaceChildren(...kids);
  };
  if (HL.done.has(key)) return fill(HL.done.get(key));
  let asked = HL.asked.get(key);
  if (!asked) {
    asked = invoke("highlight", { lang: lang || null, hint: null, code }).then((v) => {
      HL.asked.delete(key);
      HL.done.set(key, v);
      // Kept to the newest blocks: a long session's code is not all held.
      if (HL.done.size > 300) HL.done.delete(HL.done.keys().next().value);
      return v;
    }, () => { HL.asked.delete(key); return null; });
    HL.asked.set(key, asked);
  }
  asked.then((v) => { if (node.isConnected) fill(v); });
}

function copyButton(what, text) {
  return el("button", { type: "button", class: "copy-btn", title: "Copy " + what, "aria-label": "Copy " + what,
    onclick: (e) => { e.stopPropagation(); copyText(typeof text === "function" ? text() : text); } }, "Copy");
}

function codeNode(b) {
  const text = b.lines.join("\n");
  const code = el("code", {}, text);
  // A block still streaming is drawn plain; it is highlighted once closed.
  if (b.closed) paintCode(code, b.lang, text);
  return el("div", { class: "codeblock" },
    el("div", { class: "code-head" }, el("span", { class: "code-lang" }, b.lang || ""), copyButton("the block", text)),
    el("pre", {}, code));
}

function blockNodes(blocks) {
  return blocks.map((b) => {
    switch (b.type) {
      case "heading": return el("h" + b.level, { class: "md-h" }, runNodes(b.runs));
      case "para": return el("p", {}, runNodes(b.runs));
      case "code": return codeNode(b);
      case "quote": return el("blockquote", {}, blockNodes(b.blocks));
      case "rule": return el("hr");
      case "list": {
        const first = b.ordered && b.items[0] && b.items[0].number;
        return el(b.ordered ? "ol" : "ul", { start: first && first !== 1 ? String(first) : null },
          b.items.map((it) => el("li", {}, blockNodes(it.blocks))));
      }
      case "table": {
        const cell = (tag, runs, k) => el(tag, { class: b.align[k] && b.align[k] !== "left" ? "al-" + b.align[k] : null }, runNodes(runs));
        const width = b.header.length;
        return el("div", { class: "md-table" }, el("table", {},
          el("thead", {}, el("tr", {}, b.header.map((c, k) => cell("th", c, k)))),
          el("tbody", {}, b.rows.map((row) => {
            // A short row is filled out, a long one cut, to the header's width.
            const cells = row.slice(0, width);
            while (cells.length < width) cells.push([]);
            return el("tr", {}, cells.map((c, k) => cell("td", c, k)));
          }))));
      }
      default: return null;
    }
  });
}

function markdown(src) {
  return el("div", { class: "md" }, blockNodes(parseBlocks(src || "")));
}

const usd = (v) => "$" + (v < 0.01 && v > 0 ? v.toFixed(3) : v.toFixed(2));
const secs = (ms) => (ms < 1000 ? (ms / 1000).toFixed(1) : ms < 60000 ? (ms / 1000).toFixed(1) : Math.round(ms / 1000)) + "s";
function kTokens(n) { return n >= 1000 ? Math.round(n / 1000) + "k" : String(n); }
function ago(ms) {
  if (!ms) return "";
  const s = (Date.now() - ms) / 1000;
  if (s < 60) return "just now";
  if (s < 3600) return Math.round(s / 60) + " min ago";
  if (s < 86400) return Math.round(s / 3600) + " h ago";
  return new Date(ms).toLocaleDateString();
}

// ── state ─────────────────────────────────────────────────────────────────

const S = {
  init: null,
  mode: "build",
  auto: false,
  busy: false,
  model: "",
  connection: "",
  spend: 0,
  spendUnknown: false,
  turnTools: 0,
  turnStart: 0,
  models: [],          // ModelsListed rows
  modelsNote: null,    // ModelsNote: where the list stands
  modelSort: "list",   // the model menu's sort
  sessionId: "",
  cards: new Map(),    // id → { card, node }
  tools: new Map(),    // tool id → { node, stat, body, live, name }
  assistant: null,     // the reply streaming now: { node, text, body }
  reasoning: null,     // { node, pre, text }
  checkpoint: false,
  slash: [],           // your commands and skills, for the palette (ryter-app's slash::entries)
  attached: [],        // the tray beside the box: { id, chip, label, kind, thumb }
  queued: [],          // messages waiting their turn: { text, line }, oldest first
  turns: [],           // the session's turns (0.73.0): { number, message, text, rewindable, checkpoint }, oldest first
  checkpoints: [],     // its checkpoints, newest first: { sha, turn, prompt, at, files }
  editTurn: null,      // the turn an "Edit and resend" rewinds: its words come back in the box
  rewind: null,        // rewind, fork and export in the TUI's words (init.rewind)
};

const convo = () => $("convo-inner");

function ensureInner() {
  let inner = $("convo-inner");
  if (!inner) {
    inner = el("div", { class: "convo-inner", id: "convo-inner" });
    $("convo").replaceChildren(inner);
  }
  return inner;
}

function atBottom() {
  const c = $("convo");
  return c.scrollHeight - c.scrollTop - c.clientHeight < 80;
}
function push(node) {
  const stick = atBottom();
  ensureInner().append(node);
  const w = $("welcome");
  if (w) { w.remove(); if (S.noKey && S.bannerInit) drawBanner(S.bannerInit); }
  if (stick) scrollDown();
  return node;
}
function scrollDown() {
  const c = $("convo");
  requestAnimationFrame(() => { c.scrollTop = c.scrollHeight; });
}

function welcome() {
  ensureInner().replaceChildren(
    el("div", { class: "welcome", id: "welcome" },
      el("h1", {}, "What are we building?"),
      el("div", {}, "Describe a change, ask a question, or pick up a session on the left."),
    ),
  );
  welcomeKey();
}

// With no key yet, the empty conversation's one action is adding one.
function welcomeKey() {
  const w = $("welcome");
  if (!w || !S.noKey || w.querySelector(".btn")) return;
  w.querySelector("div").textContent = "Ryter needs a model to talk to. Add an API key for one of your connections to start.";
  w.append(el("button", { type: "button", class: "btn btn-yes welcome-act", onclick: () => openSettings("connections") }, "Add an API key"));
}

function clearConvo() {
  S.tools.clear();
  S.edits = [];
  S.cards.clear();
  S.assistant = null;
  S.reasoning = null;
  welcome();
}

// ── the frame ─────────────────────────────────────────────────────────────

function drawMode() {
  const app = $("app");
  app.classList.toggle("plan", S.mode === "plan");
  $("seg-plan").classList.toggle("on", S.mode === "plan");
  $("seg-build").classList.toggle("on", S.mode === "build");
  $("seg-auto").classList.toggle("on", S.auto);
  $("auto-glyph").textContent = S.auto ? "◆" : "◇";
  $("rail-auto-glyph").textContent = S.auto ? "◆" : "◇";
  $("rail-plan").classList.toggle("on", S.mode === "plan");
  $("rail-build").classList.toggle("on", S.mode === "build");
  $("rail-auto").classList.toggle("on", S.auto);
  $("input").placeholder = S.busy
    ? "Type to steer this turn: it's read at the next round"
    : S.mode === "plan" ? "What should we work out?" : "What should change?";
  drawModel();
}

function drawBusy() {
  $("stop-btn").hidden = !S.busy;
  $("queue-btn").hidden = !S.busy;
  $("send-btn").textContent = S.busy ? "Steer" : "Send";
  $("send-btn").classList.toggle("btn-steer", S.busy);
  const asking = S.cards.size > 0;
  $("app").classList.toggle("asking", S.busy && asking);
  $("hint").textContent = S.busy ? (asking ? "waiting on you" : "working…") : "";
  $("undo-btn").disabled = S.busy || !S.checkpoint;
  drawMode();
}

// The model `mode` runs on: its own where it has one, otherwise the
// session's (the bridge's `mode_models`, as the TUI's `model_of`).
function seatOf(mode) {
  const m = S.modeModels && S.modeModels[mode];
  return m && m.model ? m : { connection: S.connection, model: S.model };
}

// Who is answering: the model of the mode the agent is in while a turn
// runs (a mode chosen during it is for the next message), else the mode on.
function answering() {
  return seatOf(S.busy ? S.agentMode : S.mode).model || "model";
}

function drawModel() {
  const chip = $("model-chip");
  const seat = seatOf(S.mode);
  chip.textContent = seat.model || "no model";
  chip.title = `${seat.connection} · ${seat.model} (choose another: every mode follows it)`;
}

// The effort chip (0.77.0): what /effort chose, in the status row's words
// (ryter-app's effort::status), or auto: the mode's and the model's.
function drawEffort() {
  const chip = $("effort-chip");
  const e = S.effort || {};
  chip.textContent = e.status || "effort auto";
  chip.classList.toggle("on", !!e.status);
  chip.title = (e.status ? e.status + " · " : "") + "Reasoning effort for the next message, or the session (/effort)";
}

// The chip's menu, from the session (`effort_menu`): auto, each level the
// mode's model takes, then the model's own, for the next message or the
// rest of the session. Each pick is /effort's words.
function effortMenu(m) {
  const state = m.state || {};
  const word = (c) => c.choice || "auto";
  const rows = (scope, now) => m.choices.map((c) => ({
    label: ((now || null) === (c.choice || null) ? "● " : "○ ") + c.label,
    run: () => call("effort", { args: word(c) + (scope === "session" ? " session" : "") }),
  }));
  popMenu($("effort-chip"), [
    { note: "Effort · " + m.model },
    { note: "For the next message" },
    ...rows("next", state.next),
    { note: "For the rest of the session" },
    ...rows("session", state.session),
  ]);
}

// What the session had cost when it was shown: its saved total on resume
// and at startup, nothing for a new one. Spend events add to it.
function setSpend(sp) {
  S.spend = (sp && sp.usd) || 0;
  S.spendUnknown = !!(sp && sp.unknown);
}

function drawSpend() {
  $("spend").textContent = usd(S.spend) + (S.spendUnknown ? "+" : "");
  $("spend").title = (S.spendUnknown
    ? "What this session has cost; some calls had no price, so it is at least this"
    : "What this session has cost") + " · click for the Spend sheet";
}

// The sessions list (0.76.0): pinned ones first, a page of them at a time
// (Show more), the archived ones under their own disclosure at the bottom.
// The filter box above it narrows the titles; a word no title has is
// looked for in what was said (ryter-core's Session::search, through the
// bridge), each hit with the words around it.
const PAGE = 50;
const SL = { shown: PAGE, archivedShown: PAGE, archivedOpen: false, filter: "", search: null, timer: null };

// A new list (a delete, a new turn, a pin, an archive) can change what a
// search finds, so the last answer is dropped and, if the box still needs
// one, asked for again.
function drawSessions(rows) {
  S.sessionRows = rows || [];
  SL.search = null;
  drawSessionList();
  const q = SL.filter.trim();
  if (wantsSearch(q)) askSearch(q, 0);
}

// Words no title has: those are looked for in what was said.
function wantsSearch(q) {
  const lq = q.toLowerCase();
  return !!q && !(S.sessionRows || []).some((r) => (r.title || "").toLowerCase().includes(lq));
}

function askSearch(q, wait) {
  clearTimeout(SL.timer);
  SL.timer = setTimeout(() => call("search_sessions", { query: q }), wait);
}

function sessRow(r) {
  const more = el("button", { type: "button", class: "ibtn sess-more", title: "Rename, pin, archive or delete", "aria-label": "Session actions" }, "⋯");
  more.addEventListener("click", (e) => { e.stopPropagation(); sessionMenu(r, more); });
  return el("div", { class: "sess-row" },
    el("button", {
      type: "button", class: "sess", "data-id": r.id, "aria-current": r.id === S.sessionId ? "true" : null,
      title: r.title, onclick: () => resume(r.id),
    },
    el("span", { class: "sess-title" }, r.title || "untitled"),
    el("span", { class: "sess-meta" },
      r.pinned ? el("span", { class: "sess-pin", title: "Pinned: no /storage cleanup removes it" }, "pinned · ") : null,
      `${ago(r.updated_ms)} · ${r.messages} message${r.messages === 1 ? "" : "s"}`)),
    more);
}

// `rows` a page at a time: `shown` of them, then Show more.
function pageOf(rows, shown, more) {
  const out = rows.slice(0, shown).map(sessRow);
  if (rows.length > shown) {
    const left = rows.length - shown;
    out.push(el("button", { type: "button", class: "sess-more-rows", onclick: more },
      `Show more (${left} more)`));
  }
  return out;
}

function drawSessionList() {
  const list = $("session-list");
  const rows = S.sessionRows || [];
  list.replaceChildren();
  const q = SL.filter.trim();
  if (q) {
    const lq = q.toLowerCase();
    const titled = rows.filter((r) => (r.title || "").toLowerCase().includes(lq));
    if (titled.length) {
      list.append(...titled.map(sessRow));
      return;
    }
    drawHits(list, q);
    return;
  }
  if (!rows.length) {
    list.append(el("div", { class: "empty" }, "No earlier sessions here."));
    return;
  }
  const live = rows.filter((r) => !r.archived);
  const gone = rows.filter((r) => r.archived);
  if (!live.length) list.append(el("div", { class: "empty" }, "No sessions outside the archive."));
  list.append(...pageOf(live, SL.shown, () => { SL.shown += PAGE; drawSessionList(); }));
  if (gone.length) {
    const box = el("details", { class: "sess-archived", open: SL.archivedOpen ? true : null },
      el("summary", { title: "Archived sessions: still searched, and nothing in them is deleted" }, `Archived · ${gone.length}`),
      ...pageOf(gone, SL.archivedShown, () => { SL.archivedShown += PAGE; drawSessionList(); }));
    box.addEventListener("toggle", () => { SL.archivedOpen = box.open; });
    list.append(box);
  }
  markSession();
}

// No title has the words: what was said, a session at a time, with up to
// three of its hits; a click opens the session with Ctrl+F on the words.
function drawHits(list, q) {
  const r = SL.search;
  if (!r || r.query !== q) {
    list.append(el("div", { class: "sess-note" }, "No title has it. Looking in what was said…"));
    return;
  }
  if (r.error) { list.append(el("div", { class: "sess-note" }, r.error)); return; }
  if (!r.hits.length) { list.append(el("div", { class: "sess-note" }, "Nothing said in this project's sessions has it.")); return; }
  list.append(el("div", { class: "sess-note" }, "No title has it. Found in what was said:"));
  const groups = new Map();
  for (const h of r.hits) {
    if (!groups.has(h.session)) groups.set(h.session, []);
    groups.get(h.session).push(h);
  }
  for (const [id, hits] of groups) {
    const row = (S.sessionRows || []).find((x) => x.id === id) || {
      id, title: hits[0].title, messages: 0, updated_ms: hits[0].updated_ms, pinned: hits[0].pinned, archived: hits[0].archived,
    };
    const g = el("div", { class: "hit-group" }, sessRow(row));
    for (const h of hits.slice(0, 3)) {
      g.append(el("button", { type: "button", class: "hit", title: "Open it and find the words (Ctrl+F)", onclick: () => openHit(h) },
        el("span", { class: "hit-snip" }, h.before, el("mark", {}, h.matched), h.after),
        el("span", { class: "hit-where" }, (h.role === "user" ? "you" : "the model") + (h.turn ? `, turn ${h.turn}` : "") + (h.archived ? " · archived" : ""))));
    }
    if (hits.length > 3) g.append(el("div", { class: "sess-note" }, `and ${hits.length - 3} more in this session`));
    list.append(g);
  }
}

// A hit: its session, with the find strip on the words, at the match the
// hit shows where the page can tell which one it is.
function openHit(h) {
  const q = SL.search ? SL.search.query : SL.filter.trim();
  const words = (h.matched + h.after).replace(/…$/, "").replace(/\s+/g, " ").trim().slice(0, 40).toLowerCase();
  const pick = (m) => {
    const body = m.closest(".msg-body");
    const msg = m.closest(".msg");
    if (!body || !msg) return false;
    if (msg.classList.contains("msg-user") !== (h.role === "user")) return false;
    return body.textContent.replace(/\s+/g, " ").toLowerCase().includes(words);
  };
  if (h.session === S.sessionId) { openFind(q, pick); return; }
  if (S.busy) { toast("A turn is running: stop it first."); return; }
  // Gone since the search: no find is left waiting for a session that
  // never opens.
  if (!(S.sessionRows || []).some((x) => x.id === h.session)) { toast("That session is gone."); return; }
  S.pendingFind = { q, pick };
  resume(h.session);
}

function wireSessionFilter() {
  const f = $("sess-filter");
  f.addEventListener("input", () => {
    SL.filter = f.value;
    drawSessionList();
    clearTimeout(SL.timer);
    const q = f.value.trim();
    if (!wantsSearch(q)) return;
    // The answer kept is for the list as it is now: drawSessions drops it
    // whenever the list changes.
    if (SL.search && SL.search.query === q) return;
    askSearch(q, 200);
  });
  f.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && f.value) {
      e.preventDefault(); e.stopPropagation();
      f.value = ""; SL.filter = ""; drawSessionList();
    }
  });
}

function onSearch(r) {
  // An answer to words no longer in the box is dropped.
  if (!r || r.query !== SL.filter.trim()) return;
  SL.search = r;
  drawSessionList();
}

// The row of the session on now. The list and the session event come in
// either order (the bridge sends the list first), so the session event
// marks the rows again rather than wait for a list drawn after it.
function markSession() {
  for (const b of document.querySelectorAll("#session-list .sess")) {
    if (b.dataset.id === S.sessionId) b.setAttribute("aria-current", "true");
    else b.removeAttribute("aria-current");
  }
}

function drawChanges(files) {
  const ul = $("changes");
  ul.replaceChildren();
  if (files === null || files === undefined) {
    $("changes-count").textContent = "—";
    $("changes-btn-count").textContent = "—";
    ul.append(el("li", { class: "empty" }, "Not a git repository."));
    return;
  }
  $("changes-count").textContent = files.length;
  $("changes-btn-count").textContent = files.length;
  if (!files.length) { ul.append(el("li", { class: "empty" }, "Nothing uncommitted.")); return; }
  for (const f of files.slice(0, 40)) {
    ul.append(el("li", { title: `${f.path} (${f.status})` },
      el("span", { class: "path" }, cutPath(f.path)),
      f.binary ? el("span", { class: "n" }, "binary")
        : el("span", { class: "n" }, el("span", { class: "plus" }, "+" + f.added), " ", el("span", { class: "minus" }, "−" + f.removed))));
  }
  if (files.length > 40) ul.append(el("li", { class: "empty" }, `and ${files.length - 40} more`));
}

function drawTodos(items) {
  const sec = $("todo-sec");
  if (!items || !items.length) { sec.hidden = true; return; }
  sec.hidden = false;
  const done = items.filter((t) => t.status === "completed").length;
  $("todo-count").textContent = `${done} of ${items.length}`;
  const ul = $("todo");
  ul.replaceChildren();
  for (const t of items) {
    const box = t.status === "completed" ? "✓" : t.status === "in_progress" ? "▸" : "○";
    ul.append(el("li", { class: t.status }, el("span", { class: "box" }, box), el("span", {}, t.content)));
  }
}

function drawContext(tokens, windowSize, pct, assumed) {
  $("rail-btn-pct").textContent = pct + "%";
  $("ctx-fill").style.width = Math.min(100, pct) + "%";
  $("ctx-text").textContent = `${kTokens(tokens)} of ${kTokens(windowSize)}${assumed ? " (assumed)" : ""}`;
  $("ctx-pct").textContent = pct + "%";
}

function drawBanner(init) {
  const b = $("banner");
  b.replaceChildren();
  const lines = [];
  if (init.trust_needed) {
    b.append(el("span", {}, "This project has its own .ryter/ settings. Ryter isn't reading them until you trust it."),
      el("button", { type: "button", class: "btn", onclick: () => call("trust") }, "Trust this project"));
    b.hidden = false;
    return;
  }
  for (const w of init.warnings || []) lines.push(w);
  S.noKey = lines.some((l) => l.startsWith("No API key"));
  S.bannerInit = init;
  welcomeKey();
  // With the empty conversation already asking for the key, the banner
  // would only say it twice; it comes back once there's a conversation.
  if (S.noKey && lines.length === 1 && $("welcome")) { b.hidden = true; return; }
  if (!lines.length) { b.hidden = true; return; }
  b.append(el("span", {}, lines.join(" ")));
  if (lines.some((l) => l.startsWith("No API key"))) {
    b.append(el("button", { type: "button", class: "btn", onclick: () => openSettings("connections") }, "Add a key"));
  }
  b.hidden = false;
}

// ── the conversation ──────────────────────────────────────────────────────

function userMsg(text, steer, media) {
  const node = el("div", { class: "msg msg-user" + (steer ? " steer" : "") },
    // Its turn's actions (rewind, edit, fork) once the session has numbered
    // it: `markTurns`.
    el("div", { class: "msg-head" }, el("span", { class: "msg-who" }, "you"), el("span", { class: "turn-acts" }), copyButton("the message", text)),
    // The files it named with `@` as chips (mentions.js). Only images
    // went: no empty bubble above them.
    text ? el("div", { class: "msg-body" }, typeof withMentions === "function" ? withMentions(text) : text) : null,
    media && media.length ? mediaRow(media) : null,
    steer ? el("div", { class: "steer-note" }, "sent while it works: read at the next round") : null);
  node.dataset.text = text || "";
  push(node);
}

// ── turns: rewind, edit and resend, fork (0.73.0) ─────────────────────────
// The session numbers the user's turns (ryter-core's rewind::turns) and
// sends the list after every turn; turns.js matches the bubbles to it.
// Each dialog quotes the turn's own words, so a rewind always says what it
// goes back to.

function rewindWords() {
  return S.rewind || {
    cache: "A rewind loses the prompt cache: the next message is read in full, at the full price.",
    choices: [{ value: "both", label: "Conversation and files" }, { value: "conversation", label: "Conversation only" }, { value: "files", label: "Files only" }],
    compacted: "compacted",
    fork_no_checkpoints: "",
    export_warning: "",
  };
}

function markTurns() {
  const bubbles = [...document.querySelectorAll("#convo-inner .msg-user:not(.steer)")];
  const found = matchTurns(bubbles.map((b) => b.dataset.text || ""), S.turns);
  bubbles.forEach((b, i) => turnActs(b, found[i]));
}

function turnActs(node, t) {
  const box = node.querySelector(".turn-acts");
  if (!box) return;
  delete node.dataset.turn;
  if (t === "compacted") {
    box.replaceChildren(el("span", { class: "turn-compacted", title: "Folded into a compaction: only its words are left, so it can't be rewound to, edited or forked from" }, rewindWords().compacted));
    return;
  }
  if (!t) { box.replaceChildren(); return; }
  node.dataset.turn = String(t.number);
  const act = (label, title, run) => el("button", { type: "button", class: "turn-btn", title, onclick: (e) => { e.stopPropagation(); run(t); } }, label);
  box.replaceChildren(
    act("Edit and resend", `Rewind to before turn ${t.number}, conversation and files, and put this message back in the box to edit`, editResend),
    act("Rewind to here", `Go back to before turn ${t.number}: the conversation, the files, or both`, rewindTo),
    act("Fork from here", `A new session with the conversation before turn ${t.number}; this one stays as it is`, forkFrom));
}

function onRewound(ev) {
  staleForce();
  if (ev.done) {
    sys(ev.message);
    if (S.editTurn === ev.turn) {
      const input = $("input");
      input.value = ev.text || "";
      grow();
      input.focus();
      input.setSelectionRange(input.value.length, input.value.length);
    }
    S.editTurn = null;
    scrollDown();
    return;
  }
  // Refused over the user's own edits: Force goes ahead, as /undo force.
  if (ev.clash && ev.clash.length) {
    const btn = el("button", { class: "btn force", title: "Rewind anyway, over your edits to these files" }, "Force rewind");
    btn.addEventListener("click", () => {
      if (btn.disabled) return;
      btn.disabled = true;
      S.force = null;
      call("rewind", { turn: ev.turn, scope: ev.scope, force: true });
    });
    S.force = btn;
    push(el("div", { class: "sys warn" }, el("span", {}, ev.message), " ", btn));
    return;
  }
  S.editTurn = null;
  sys(ev.message, "warn");
}

// Where an export went, with the path to copy, and what it may hold.
function onExported(ev) {
  if (!ev.path) { sys(ev.line, "err"); return; }
  push(el("div", { class: "sys" }, el("span", {}, ev.line), " ", copyButton("the path", ev.path)));
  if (ev.warning) sys(ev.warning, "warn");
  toast(ev.line);
  scrollDown();
}

// ── images and PDFs (0.70.0) ──────────────────────────────────────────────
// The session reads, sniffs and sizes every file (ryter-app's attach); the
// page only draws what it is sent. A thumbnail is a `data:` image, which
// the CSP's img-src allows.

// The thumbnails of a message's or a tool result's files: an image opens
// whole in a sheet; a PDF is its label.
function mediaRow(items, cls) {
  return el("div", { class: "media" + (cls ? " " + cls : "") }, items.map((m) => m.url
    ? el("button", { type: "button", title: m.label, "aria-label": "Show " + m.label, onclick: () => showImage(m) },
      el("img", { src: m.url, alt: m.label }))
    : el("span", { class: "media-pdf", title: m.label }, (m.kind === "pdf" ? "PDF · " : "") + m.label + (m.pages ? ` · ${m.pages} p` : ""))));
}

function showImage(m) {
  showSheet("dialog", el("div", { class: "sheet", role: "dialog", "aria-label": m.label },
    sheetHead(m.label),
    el("div", { class: "image-view" }, el("img", { src: m.url, alt: m.label }))));
}

// The tray beside the box: a chip for each file, with its ×. `restore`:
// the words of a message a model refused for its images, put back in an
// empty box with them.
function drawTray(v) {
  S.attached = (v && v.items) || [];
  const tray = $("attach-tray");
  tray.replaceChildren(...S.attached.map((a) => el("span", { class: "att", title: a.label },
    a.thumb ? el("img", { src: a.thumb, alt: "" }) : el("span", { class: "att-pdf" }, "PDF"),
    el("span", { class: "att-name" }, a.chip),
    el("button", { type: "button", class: "att-x", title: "Remove " + a.chip, "aria-label": "Remove " + a.chip,
      onclick: () => call("remove_attachment", { id: a.id }) }, "×"))));
  tray.hidden = !S.attached.length;
  if (v && v.restore && !$("input").value) { $("input").value = v.restore; grow(); }
}

// The media event: a message's or a tool result's files, as thumbnails.
// `id` none: the user's own, under their newest message.
function onMedia(ev) {
  const items = ev.thumbs || [];
  if (!items.length) return;
  if (ev.id == null) {
    const mine = ensureInner().querySelectorAll(".msg-user");
    const last = mine[mine.length - 1];
    if (!last || last.querySelector(".media")) return;
    const note = last.querySelector(".steer-note");
    last.insertBefore(mediaRow(items), note);
    return;
  }
  toolMedia(ev.id, items);
}

function toolMedia(id, items) {
  const t = S.tools.get(id);
  if (!t || !items || !items.length) return;
  t.media.replaceChildren(mediaRow(items));
  t.media.hidden = false;
}

// Ctrl+V of an image: its bytes go to the session as they are (the
// request's raw body), which checks what they are. With nothing the page
// can read (no file, no text), the session reads the system clipboard.
function onPaste(e) {
  const dt = e.clipboardData;
  if (!dt) return;
  const files = Array.from(dt.items || []).filter((i) => i.kind === "file" && (/^image\//.test(i.type) || i.type === "application/pdf"));
  if (files.length) {
    e.preventDefault();
    for (const f of files) {
      const file = f.getAsFile();
      if (file) file.arrayBuffer().then((b) => invoke("attach_bytes", new Uint8Array(b))).catch((err) => toast(String(err)));
    }
    return;
  }
  const words = Array.from(dt.types || []).some((t) => t.startsWith("text/"));
  if (!words) { e.preventDefault(); call("paste_image"); }
}

function assistantStart() {
  const body = el("div", { class: "msg-body" });
  const cur = el("span", { class: "cursor" });
  const live = { node: null, body, text: "", cur };
  const node = el("div", { class: "msg msg-assistant" },
    el("div", { class: "msg-head" }, el("span", { class: "msg-who" }, answering()), copyButton("the reply", () => live.text)), body);
  live.node = node;
  body.append(cur);
  push(node);
  S.assistant = live;
}

function assistantAppend(text) {
  if (!S.assistant) assistantStart();
  S.assistant.text += text;
  const stick = atBottom();
  S.assistant.body.replaceChildren(markdown(S.assistant.text), S.assistant.cur);
  if (stick) scrollDown();
}

function assistantEnd() {
  if (S.assistant) {
    S.assistant.cur.remove();
    if (!S.assistant.text.trim()) S.assistant.node.remove();
  }
  S.assistant = null;
}

function assistantMsg(text) {
  push(el("div", { class: "msg msg-assistant" },
    el("div", { class: "msg-head" }, el("span", { class: "msg-who" }, S.model || "model"), copyButton("the reply", text)),
    el("div", { class: "msg-body" }, markdown(text))));
}

function reasoningAppend(text) {
  if (!S.reasoning) {
    const pre = el("pre", {});
    const node = el("details", { class: "thinking" }, el("summary", {}, "thinking…"), pre);
    push(node);
    S.reasoning = { node, pre, text: "" };
  }
  S.reasoning.text += text;
  S.reasoning.pre.textContent = S.reasoning.text;
}
function reasoningEnd() {
  if (S.reasoning) S.reasoning.node.querySelector("summary").textContent = "thought";
  S.reasoning = null;
}

const VERBS = { read: "read", write: "write", edit: "edit", edits: "edit", patch: "patch", search_replace: "edit", bash: "run", run_project: "run", grep: "search", glob: "find", list: "list", ls: "list", scout: "scout", web_search: "search", web_fetch: "fetch", todo_write: "todo", check_package: "check", test: "test", build: "build", check: "check", lint: "lint", format: "format", ask_user: "ask", view_terminal_app: "viewed", view_page: "viewed" };
function verbOf(name) { return VERBS[name] || name; }

// The core's line for a call starts with its verb (`read src/lib.rs`,
// `run cargo test`): the verb goes in its column, the rest beside it.
function splitSummary(name, summary) {
  const s = (summary || "").trim();
  if (!s) return [verbOf(name), name];
  const sp = s.indexOf(" ");
  return sp < 0 ? [s, ""] : [s.slice(0, sp), s.slice(sp + 1)];
}

// `open`: the file the call works on ({ path, line }, ryter-app's
// tool_target): its name on the row opens the read-only viewer.
function toolRow(id, name, summary, done, open) {
  let [verb, what] = name === "bash" && summary && !summary.startsWith("bash ")
    ? ["run", summary] : splitSummary(name, summary);
  verb = VERBS[verb] || verb;
  const stat = el("span", { class: "tool-stat" }, done ? "" : [el("span", { class: "spinner" }), el("span", { class: "wait" }, "waiting on you")]);
  const whatNode = open && open.path
    ? pathNode("span", open.path + (open.line ? ":" + open.line : ""), what, "tool-what")
    : el("span", { class: "tool-what", title: summary || name }, what);
  const body = el("div", { class: "tool-body" });
  const live = el("div", { class: "tool-live" });
  live.hidden = true;
  // The whole output, saved because it was too long for the model: a
  // link under the row opens it (see savedOutput).
  const saved = el("div", { class: "tool-saved" });
  saved.hidden = true;
  // Secret values masked in what came back (`2 values masked`, 0.80.0).
  const masked = el("div", { class: "tool-masked" });
  masked.hidden = true;
  // The images the call returned (read_file on a PNG, an MCP tool's).
  const media = el("div", { class: "tool-media" });
  media.hidden = true;
  const node = el("details", { class: "tool", "data-tool": name },
    el("summary", {}, el("span", { class: "tool-verb" }, verb), whatNode, stat),
    body);
  const wrap = el("div", {}, node, live, saved, masked, media);
  push(wrap);
  S.tools.set(id, { node, stat, body, live, saved, masked, media, name, what: whatNode });
  return S.tools.get(id);
}

function diffView(d) {
  const box = el("div", { class: "diff" },
    el("div", { class: "diff-head" }, el("span", {}, pathNode("span", d.path, d.path), d.created ? " (new)" : ""),
      el("span", {}, el("span", { class: "diff-add" }, "+" + d.added), " ", el("span", { class: "diff-del" }, "−" + d.removed))));
  (d.hunks || []).forEach((h, i) => {
    if (i > 0) box.append(el("div", { class: "diff-gap" }, "⋯"));
    for (const l of h.lines || []) {
      const kind = l.kind === "added" || l.kind === "add" ? "add" : l.kind === "removed" || l.kind === "del" || l.kind === "remove" ? "del" : "ctx";
      const sign = kind === "add" ? "+" : kind === "del" ? "−" : " ";
      const ln = kind === "del" ? l.old : l.new ?? l.old;
      box.append(el("div", { class: "diff-line " + kind }, el("span", { class: "ln" }, ln ?? ""), el("span", {}, sign), el("span", {}, l.text)));
    }
  });
  if (d.elided) box.append(el("div", { class: "diff-gap" }, `${d.elided} more lines not shown`));
  return box;
}

function toolResult(ev) {
  const t = S.tools.get(ev.id);
  if (!t) return;
  t.live.hidden = true;
  t.stat.className = "tool-stat " + (ev.is_error ? "err" : "ok");
  const parts = [];
  if (ev.diff) parts.push(`+${ev.diff.added} −${ev.diff.removed}`);
  // The core's words for what came back (a fetch's part of the page,
  // `chars 24000–48000 of 95000`), as the TUI puts them on its row.
  if (ev.note) parts.push(ev.note);
  if (ev.duration_ms != null && ev.duration_ms >= 100) parts.push(secs(ev.duration_ms));
  t.stat.replaceChildren((ev.is_error ? "✗ " : "✓ ") + parts.join(" · "));
  t.body.replaceChildren();
  if (t.name === "todo_write" && ev.output && !ev.is_error) {
    // "todo list saved: 2 of 3 done; now: …" → "2 of 3 done; now: …"
    t.what.textContent = ev.output.replace(/^todo list saved:\s*/, "");
    t.what.title = t.what.textContent;
  }
  if (ev.diff) {
    t.body.append(diffView(ev.diff));
    // An edit is shown open while the turn runs, as the TUI shows its
    // lines; the turn's end folds it to its row (see foldEdits).
    t.node.open = true;
    (S.edits || (S.edits = [])).push(t);
  }
  if (ev.screen != null) {
    // The screen a view read (view_terminal_app), as it stood: a monospace
    // block the size of the terminal, shown open as the TUI shows it.
    t.body.append(el("pre", { class: "tool-screen" }, ev.screen));
    t.node.open = true;
  } else if (ev.output && (!ev.diff || ev.is_error)) {
    const out = ev.output.length > 20000 ? ev.output.slice(0, 20000) + "\n… cut" : ev.output;
    t.body.append(el("pre", { class: "tool-out" }, out));
    if (ev.is_error) t.node.open = true;
  }
  t.node.classList.toggle("opens", t.body.childNodes.length > 0);
}

// A call's whole output was saved (it was too long for the model): its
// row says so in the TUI's words (`full output saved (48 KB)`), as a link
// to the read-only viewer (panels.js, openSavedOutput).
function savedOutput(ev) {
  const t = S.tools.get(ev.id);
  if (!t || !ev.path) return;
  t.saved.replaceChildren(el("button", { type: "button", class: "linkish", title: ev.path,
    onclick: () => openSavedOutput(ev.path) }, ev.line || "full output saved"));
  t.saved.hidden = false;
}

// Secret values in a call's result were masked before anything saw it:
// its row says how many, in the TUI's words (`2 values masked`).
function maskedValues(ev) {
  const t = S.tools.get(ev.id);
  if (!t || !ev.line) return;
  t.masked.textContent = ev.line;
  t.masked.hidden = false;
}

// A finished turn: its edits fold to their rows (file and counts), so
// the reply reads first; a click opens one again.
function foldEdits() {
  // Kept as a list, not looked up by call id: ids may repeat across rounds.
  for (const t of S.edits || []) if (t.stat.classList.contains("ok")) t.node.open = false;
  S.edits = [];
}

function sys(text, level) {
  push(el("div", { class: "sys" + (level ? " " + level : "") }, text));
}

// An /undo or /redo refused over the user's own edits: the message, and a
// Force button that does what the TUI's `/undo force` does. Only the newest
// refusal can be forced: anything that changes the files or the checkpoints
// after it turns its button off.
function forceOffer(ev) {
  staleForce();
  const verb = ev.redo ? "redo" : "undo";
  // A forced undo keeps the user's version for Redo; a forced redo keeps
  // nothing of it, so its button promises nothing back.
  const btn = el("button", { class: "btn force", title: ev.redo ? "Redo anyway, over your edits: they aren't kept" : "Undo anyway, over your edits; Redo brings your version back" }, ev.redo ? "Force redo" : "Force undo");
  btn.addEventListener("click", () => {
    if (btn.disabled) return;
    btn.disabled = true;
    S.force = null;
    call(verb, { force: true });
  });
  S.force = btn;
  // The message is the TUI's, which names a typed `/undo force`; the window
  // has the button instead. The same files, in the TUI's short list.
  const p = ev.paths || [];
  const files = p.length === 1 ? p[0] : p.length === 2 ? `${p[0]} and ${p[1]}` : `${p[0]}, ${p[1]} and ${p.length - 2} more files`;
  const text = ev.redo
    ? `not redone: you changed ${files} since the undo. Force redoes it anyway, and your edits to them are lost.`
    : `not undone: you changed ${files} since that turn, and undoing it would lose your edits. Force undoes it anyway (Redo brings your version back); Changes shows the diff.`;
  push(el("div", { class: "sys warn" }, el("span", {}, p.length ? text : ev.message), " ", btn));
}

function staleForce() {
  if (S.force) { S.force.disabled = true; S.force = null; }
}

function receipt(ev) {
  const parts = [`${ev.tools} tool${ev.tools === 1 ? "" : "s"}`, secs(ev.duration_ms)];
  // A stopped turn still ends with its count, but no tick: it didn't finish.
  const mark = S.stopped ? el("span", {}, "■") : el("span", { class: "ok" }, "✓");
  S.stopped = false;
  push(el("div", { class: "receipt" }, mark, parts.join(" · ")));
}

// ── cards ─────────────────────────────────────────────────────────────────

function answer(id, value) {
  call("answer", { id, answer: value });
}

function card(c) {
  if (S.cards.has(c.id)) return;
  let node;
  // A yes waits for the card's end to have been on screen, where the TUI's
  // does (`readFirst`); a no never does.
  const yes = (value) => () => { const e = S.cards.get(c.id); if (e && readFirst(e)) return; answer(c.id, value); };
  const btn = (label, cls, value, key) =>
    el("button", { type: "button", class: "btn " + cls, onclick: cls === "btn-yes" ? yes(value) : () => answer(c.id, value) }, label, key ? el("span", { class: "kbd" }, key) : null);
  if (c.kind === "permission") {
    const title = (c.label || c.tool) + (c.reads_only ? " · only reads" : "") + (c.strict && c.label ? " · asked every time" : "");
    const risk = c.risk ? c.risk : c.strict
      ? "can't be undone: only Yes runs it"
      : c.no_undo ? "can change things · no checkpoint here, so /undo can't put it back" : "can change things · /undo covers the project's files";
    // A no with a reason, as the TUI's `n` then a line: the model reads
    // the reason verbatim. Enter sends it (empty is a plain no); Esc is a
    // plain no, as on the card.
    const dw = (S.wording && S.wording.deny_reason) || { label: "why?", hint: "(Enter to skip)", button: "No, and say why…" };
    const why = el("input", { type: "text", class: "card-why", placeholder: dw.label + " " + dw.hint, "aria-label": dw.label });
    why.hidden = true;
    why.addEventListener("keydown", (e) => {
      if (e.key !== "Enter" || composing(e) || e.repeat) return;
      e.preventDefault();
      const r = why.value.trim();
      answer(c.id, r ? { deny: r } : "deny");
    });
    const sayWhy = el("button", { type: "button", class: "btn btn-no card-say-why", onclick: () => {
      if (why.hidden) { why.hidden = false; why.focus(); return; }
      const r = why.value.trim();
      answer(c.id, r ? { deny: r } : "deny");
    } }, dw.button);
    node = el("div", { class: "card" + (c.strict ? " strict" : "") },
      el("div", { class: "card-title" }, el("span", { class: "card-tag" }, "allow?"), el("span", {}, title)),
      c.asks ? el("div", { class: "card-note" }, "This command asks: " + c.asks) : null,
      el("div", { class: "card-cmd" }, c.summary),
      c.preview ? diffView(c.preview) : null,
      el("div", { class: "card-note" }, c.reads_only ? "It changes nothing." : risk),
      why,
      el("div", { class: "card-actions" },
        btn("Yes", "btn-yes", "allow", "Enter"),
        btn("No", "btn-no", "deny", "N"),
        sayWhy,
        c.scope && !c.strict
          ? el("button", { type: "button", class: "linkish card-always", onclick: yes("always") },
            "Yes, " + c.scope + " this session", el("span", { class: "kbd" }, "⇧Enter"))
          : null,
        // A durable rule from this card, as the TUI's `r`: Settings >
        // Permissions opens with the bridge's draft (ryter-app's) to check
        // and add. The card stays for its own answer.
        c.rule
          ? el("button", { type: "button", class: "linkish card-rule", title: "Add a permission rule for commands like this one", onclick: () => openRuleDraft(c.rule) }, "Make this a rule…")
          : null));
  } else if (c.kind === "plan" || c.kind === "run") {
    const adjust = el("textarea", { rows: 2, placeholder: "What should change in it?" });
    adjust.hidden = true;
    const body = c.kind === "plan"
      ? el("div", { class: "plan-body" }, markdown(c.plan))
      : el("div", { class: "run-rows" }, (c.rows || []).flatMap(([k, v]) => [el("span", { class: "k" }, k), el("span", {}, v)]));
    // An empty change would reach the session as a rejection: the TUI asks
    // for the change instead, and so does this.
    const change = el("button", { type: "button", class: "btn", onclick: () => {
      if (adjust.hidden || !adjust.value.trim()) { adjust.hidden = false; adjust.focus(); return; }
      answer(c.id, { adjust: adjust.value });
    } }, "Change it");
    node = el("div", { class: "card" },
      el("div", { class: "card-title" }, el("span", { class: "card-tag" }, c.kind === "plan" ? "plan" : "how it runs"), el("span", {}, c.title || "Run this project like this?")),
      c.note ? el("div", { class: "card-note" }, c.note) : null,
      body, adjust,
      el("div", { class: "card-actions" }, btn(c.kind === "plan" ? "Approve" : "Allow", "btn-yes", "approve", "Enter"), change, btn("Reject", "btn-no", "reject", "N")));
  } else if (c.kind === "question") {
    const input = el("input", { type: "text", placeholder: "Your answer" });
    const opts = (c.options || []).map((o) => btn(o, "", o));
    node = el("div", { class: "card" },
      el("div", { class: "card-title" }, el("span", { class: "card-tag" }, c.title || "question"), el("span", {}, "")),
      el("div", { class: "md" }, markdown(c.question)),
      opts.length ? el("div", { class: "card-actions" }, opts) : null,
      el("div", { class: "card-actions" }, input, el("button", { type: "button", class: "btn btn-yes", onclick: () => answer(c.id, input.value) }, "Answer")));
    input.addEventListener("keydown", (e) => { if (e.key === "Enter" && !composing(e)) { e.preventDefault(); answer(c.id, input.value); } });
  } else if (c.kind === "form") {
    node = formCard(c);
  } else if (c.kind === "password") {
    const pw = el("input", { type: "password", placeholder: "Password", autocomplete: "off" });
    // Kept for 5 minutes unless unticked, as the TUI's card does.
    const keep = el("input", { type: "checkbox" });
    keep.checked = !S.wording || S.wording.sudo_remember !== false;
    const send = () => { const v = pw.value; pw.value = ""; answer(c.id, { secret: v, remember: keep.checked }); };
    node = el("div", { class: "card strict" },
      el("div", { class: "card-title" }, el("span", { class: "card-tag" }, "sudo asks · your password"), el("span", {}, "as root · /undo can't reach it")),
      el("div", { class: "card-note" }, (c.again ? "That wasn't accepted. " : "") + (c.prompt || "")),
      pw,
      el("label", { class: "check" }, keep, "Keep it for 5 minutes"),
      el("div", { class: "card-note" }, "It goes to sudo only. The model never sees it, and it isn't saved."),
      el("div", { class: "card-actions" }, el("button", { type: "button", class: "btn btn-yes", onclick: send }, "Send"), btn("Cancel", "btn-no", null)));
    pw.addEventListener("keydown", (e) => { if (e.key === "Enter" && !composing(e)) { e.preventDefault(); send(); } });
  }
  if (!node) return;
  node.setAttribute("role", "alertdialog");
  node.setAttribute("aria-label", cardLabel(c));
  node.tabIndex = -1;
  // What has to be read to its end before a yes: a run file's rows, or a
  // change this card is the only view of. `read` stays once it was.
  const scroller = c.kind === "run" ? node.querySelector(".run-rows")
    : c.kind === "permission" && c.whole ? node.querySelector(".diff") : null;
  const entry = { card: c, node, row: waitingRow(c), shown: performance.now(), scroller, read: false, from: null };
  if (scroller) {
    scroller.addEventListener("scroll", () => { if (atEnd(scroller)) entry.read = true; });
    // ↓ PgDn and the rest move through it while the card has the keys,
    // as the TUI's do; the hint names them.
    node.addEventListener("keydown", (e) => {
      if (e.target !== node) return;
      const page = Math.max(40, scroller.clientHeight - 24);
      const by = { ArrowDown: 40, ArrowUp: -40, PageDown: page, PageUp: -page, End: scroller.scrollHeight, Home: -scroller.scrollHeight }[e.key];
      if (by == null) return;
      e.preventDefault();
      scroller.scrollBy({ top: by });
    });
  }
  S.cards.set(c.id, entry);
  push(node);
  scrollDown();
  drawBusy();
  // The card takes the keys, as the TUI's does, when nothing else has them:
  // not from a sheet, a menu or the chooser over it (Enter and N would
  // answer a card that can't be seen), and not from a field with something
  // typed in it. sudo's password card takes them from a typed field too, as
  // it did before cards took focus.
  if (covered()) return;
  const a = document.activeElement;
  const under = a && a.closest ? a.closest(".card") : null;
  const free = !a || a === document.body || (a.id === "input" && !a.value) || !!under;
  if (!free && c.kind !== "password") return;
  // Where the keys go back to once it's answered: where they were, or,
  // taken from another card, where that one took them from.
  const prev = under ? [...S.cards.values()].find((e) => e.node === under) : null;
  entry.from = prev ? prev.from : a && a !== document.body ? a : null;
  focusCard(node);
}

// A form (0.79.0): an MCP server asks for some values during a call, or the
// model's ask_user names fields. The fields, their words and the buttons
// are ryter-app's (FormState::card), as the TUI's card has them: a choice
// is a list, a yes/no a tick box (a list when it is needed and has no
// starting value), a number and the rest a line.
// Send goes with the values (forms.js); the session checks them, and a
// wrong one keeps the card open with a line saying why (`card_warn`).
// Decline says no to giving them; Cancel (and Esc) closes it unanswered.
function formCard(c) {
  const fields = c.fields || [];
  const read = [];
  const rows = fields.map((f, i) => {
    const id = `form-${c.id}-${i}`;
    let control;
    if (f.kind === "choice") {
      const options = (f.options || []).map((o, j) => el("option", { value: o }, (f.labels || [])[j] || o));
      control = el("select", { id }, el("option", { value: "" }, "—"), options);
      control.value = startValue(f);
      read.push(() => control.value);
    } else if (f.kind === "boolean" && flagAsList(f)) {
      control = el("select", { id }, el("option", { value: "" }, "—"), el("option", { value: "yes" }, "Yes"), el("option", { value: "no" }, "No"));
      read.push(() => listFlag(control.value));
    } else if (f.kind === "boolean") {
      control = el("input", { id, type: "checkbox" });
      control.checked = startValue(f);
      let touched = false;
      control.addEventListener("change", () => { touched = true; });
      read.push(() => flagValue(f, control.checked, touched));
    } else if (f.kind === "integer" || f.kind === "number") {
      // A line, not type=number: a number box reads "" for text it can't
      // parse ("1,5", "12abc"), which would drop the field unsaid. As
      // typed, the session's check refuses it with "is not a number".
      control = el("input", { id, type: "text", inputmode: f.kind === "integer" ? "numeric" : "decimal" });
      control.value = startValue(f);
      read.push(() => control.value);
    } else {
      control = el("input", { id, type: "text" });
      control.value = startValue(f);
      read.push(() => control.value);
    }
    control.classList.add("form-control");
    const title = f.title || f.name;
    const words = el("span", { class: "field-note" }, fieldWords(f));
    const about = f.description ? el("span", { class: "field-note" }, f.description) : null;
    return control.type === "checkbox"
      ? el("div", { class: "field form-field" }, el("label", { class: "check" }, control, title), words, about)
      : el("div", { class: "field form-field" }, el("label", { for: id, class: "field-label" }, title), control, words, about);
  });
  const send = () => answer(c.id, { values: formValues(fields, read.map((r) => r())) });
  const node = el("div", { class: "card form-card" },
    el("div", { class: "card-title" }, el("span", { class: "card-tag" }, c.title || "question"), el("span", {}, "")),
    c.message ? el("div", { class: "md" }, markdown(c.message)) : null,
    rows,
    el("div", { class: "card-note card-warn", role: "status", hidden: true }),
    el("div", { class: "card-actions" },
      el("button", { type: "button", class: "btn btn-yes", onclick: send }, c.send || "Send", el("span", { class: "kbd" }, "Enter")),
      el("button", { type: "button", class: "btn btn-no", onclick: () => answer(c.id, "decline") }, c.decline || "Decline"),
      el("button", { type: "button", class: "btn", onclick: () => answer(c.id, "cancel") }, c.cancel || "Cancel", el("span", { class: "kbd" }, "Esc"))));
  // Enter in a line or a number box sends, as the question card's does.
  node.addEventListener("keydown", (e) => {
    const t = e.target;
    if (e.key !== "Enter" || composing(e) || e.repeat || !(t.tagName === "SELECT" || (t.tagName === "INPUT" && t.type !== "checkbox"))) return;
    e.preventDefault();
    send();
  });
  return node;
}

// The session refused a form's values: the card says why, and stays.
function cardWarn(p) {
  const e = S.cards.get(p.id);
  if (!e) return;
  const note = e.node.querySelector(".card-warn");
  if (!note) return;
  note.textContent = p.message || "";
  note.hidden = !p.message;
}

// Something is open over the conversation: a sheet (the palette, Settings,
// a dialog), the model menu, a small menu, or the project chooser. A card
// under it neither takes the keys nor answers them.
function covered() {
  return !$("overlay").hidden || !$("model-menu").hidden || !!document.querySelector(".pop")
    || $("app").classList.contains("choosing");
}

function atEnd(sc) {
  return sc.scrollTop + sc.clientHeight >= sc.scrollHeight - 2;
}

// The TUI's words when a yes comes before the end was on screen: a run
// file's commands run without another question (panel/plan.rs), and a
// change the card is the only view of is agreed to whole (panel/modal.rs).
const READ_FIRST = {
  run: "there is more below: scroll to the end (↓) first",
  permission: "There's more of this change below: read to its end (↓ PgDn), then ⏎",
};

// Whether a yes to this card has to wait: if its end hasn't been on screen,
// move it a page on and say why, instead of answering.
function readFirst(entry) {
  const sc = entry.scroller;
  if (!sc || entry.read) return false;
  if (atEnd(sc)) { entry.read = true; return false; }
  sc.scrollBy({ top: Math.max(40, sc.clientHeight - 24) });
  let note = entry.node.querySelector(".card-nudge");
  if (!note) {
    note = el("div", { class: "card-note card-nudge", role: "status" });
    entry.node.querySelector(".card-actions").before(note);
  }
  note.textContent = READ_FIRST[entry.card.kind];
  return true;
}

// A card's own field takes the keys where it has one (an answer, sudo's
// password); otherwise the card does, for Enter and N.
function focusCard(node) {
  const field = node.querySelector(".form-control") || node.querySelector("input:not([type=checkbox])");
  (field || node).focus({ preventScroll: true });
}

function cardLabel(c) {
  switch (c.kind) {
    case "permission": return "Allow " + c.tool + "?";
    case "plan": return "Plan: " + (c.title || "approve it?");
    case "run": return c.title || "Run this project like this?";
    case "question": return c.title || "Question";
    case "form": return c.title || "Question";
    case "password": return "sudo asks for your password";
    default: return "Ryter asks";
  }
}

// The tool row a card is about: the newest unfinished call of its tool. It
// says "waiting on you" while the card is open; other running rows spin on.
// A form is the model's ask_user (titled "question") or a server's, asked
// during its tool's call through use_tool.
const CARD_TOOL = { password: "bash", question: "ask_user", plan: "present_plan", run: "propose_run" };
function waitingRow(c) {
  const tool = c.kind === "permission" ? c.tool
    : c.kind === "form" ? (c.title === "question" ? "ask_user" : "use_tool")
    : CARD_TOOL[c.kind];
  const rows = [...document.querySelectorAll(".tool")].filter((n) => n.dataset.tool === tool && n.querySelector(".spinner"));
  const row = rows[rows.length - 1] || null;
  if (row) row.classList.add("waiting");
  return row;
}

function cardDone(id) {
  const c = S.cards.get(id);
  if (!c) return;
  const had = c.node.contains(document.activeElement);
  c.node.remove(); if (c.row) c.row.classList.remove("waiting"); S.cards.delete(id); drawBusy();
  // The keys go back where they were before the card took them: to the
  // card still open under it, else to where they came from (the message
  // box when that's gone).
  if (had) {
    const next = [...S.cards.values()].pop();
    if (next) focusCard(next.node);
    else if (c.from && c.from.isConnected) c.from.focus();
    else $("input").focus();
  }
}

// The cards Enter and N answer, and what each key says to them.
const CARD_KEYS = {
  permission: { yes: "allow", no: "deny" },
  plan: { yes: "approve", no: "reject" },
  run: { yes: "approve", no: "reject" },
};

// The TUI's ENTER_GUARD_MS: a key in the first half second of a card was
// meant for something else (sending a message, say), not the card.
const CARD_GUARD_MS = 500;

// The TUI's ENTER_REPEAT_MS: an Enter this soon after the one before is the
// same key still held, where the browser doesn't say so (a key held from
// before the window had focus, or a system that sends no repeat flag).
const ENTER_REPEAT_MS = 200;

// When the last Enter went down, anywhere in the window: the message box's
// send included, since this capture handler sees every key before the box
// does.
let lastEnter = -Infinity;

// Esc on a focused card answers no to it, as the TUI's Esc does on a
// permission card (deny) and a plan or run (reject); Esc in a plan's change
// field closes the field, as the TUI's leaves its adjust pane. Esc on a
// form, or in one of its fields, cancels it (0.79.0). Anywhere
// else Esc keeps its meaning (stop the turn). Returns whether it took Esc.
function cardEscape(e) {
  // An open rail takes Esc first, as it does from everything else.
  if ($("app").classList.contains("rail-open")) return false;
  const a = document.activeElement;
  const node = a && a.closest ? a.closest(".card") : null;
  if (!node) return false;
  const entry = [...S.cards.values()].find((c) => c.node === node);
  const form = entry && entry.card.kind === "form";
  if (!entry || (!CARD_KEYS[entry.card.kind] && !form)) return false;
  e.preventDefault();
  e.stopImmediatePropagation();
  // A held Esc is the one that was stopping the turn, not an answer.
  if (e.repeat) return true;
  if (a.tagName === "TEXTAREA") {
    a.value = "";
    a.hidden = true;
    node.focus({ preventScroll: true });
    return true;
  }
  answer(entry.card.id, form ? "cancel" : CARD_KEYS[entry.card.kind].no);
  return true;
}

// Enter, Shift+Enter and N answer the newest permission, plan or run card,
// when the message box is empty: the TUI's keys. A card's own field (the
// change to a plan) takes its keys as typing, and a focused button its
// Enter as a click.
document.addEventListener("keydown", (e) => {
  // Every Enter is noted before anything can turn it away, so the next one
  // is measured from it.
  const now = performance.now();
  let held = false;
  if (e.key === "Enter") {
    held = e.repeat || now - lastEnter < ENTER_REPEAT_MS;
    lastEnter = now;
  }
  if (composing(e)) return;
  // A sheet or menu over the conversation has the keys: its Enter and N
  // are not answers to a card it hides.
  if (covered()) return;
  if (e.key === "Escape" && cardEscape(e)) return;
  const t = e.target;
  if (t && (t.tagName === "INPUT" || t.tagName === "SELECT" || (t.tagName === "TEXTAREA" && (t.id !== "input" || t.value)))) return;
  if (e.key === "Enter" && t && t.tagName === "BUTTON" && t.closest(".card")) return;
  const open = [...S.cards.values()].filter((c) => CARD_KEYS[c.card.kind]);
  const top = open[open.length - 1];
  if (!top) return;
  const keys = CARD_KEYS[top.card.kind];
  const yes = e.key === "Enter" && !e.shiftKey;
  const always = e.key === "Enter" && e.shiftKey && top.card.kind === "permission" && top.card.scope && !top.card.strict;
  // Ctrl+N is a new session, not a no.
  const no = (e.key === "n" || e.key === "N") && !e.ctrlKey && !e.metaKey && !e.altKey;
  if (!yes && !always && !no) return;
  e.preventDefault();
  // A held key, or one pressed as the card appeared, is no answer: the
  // TUI's guards, where a browser says a held key outright and where it
  // doesn't (an Enter hard on the heels of the last).
  if (e.repeat || held || now - top.shown < CARD_GUARD_MS) return;
  if (!no && readFirst(top)) return;
  answer(top.card.id, always ? "always" : yes ? keys.yes : keys.no);
}, true);

// ── events from the session ───────────────────────────────────────────────

function onAgent(ev) {
  switch (ev.kind) {
    case "token": reasoningEnd(); assistantAppend(ev.text); break;
    case "reasoning": reasoningAppend(ev.text); break;
    case "tool_call": {
      reasoningEnd(); assistantEnd();
      S.turnTools++;
      toolRow(ev.id, ev.name, ev.summary || ev.name, false, ev.open);
      break;
    }
    case "tool_live": {
      const t = S.tools.get(ev.id);
      if (t) { t.live.hidden = false; t.live.textContent = (ev.tail || []).join("\n"); }
      break;
    }
    case "tool_result": toolResult(ev); break;
    case "tool_output_saved": savedOutput(ev); break;
    case "tool_masked": maskedValues(ev); break;
    case "media": onMedia(ev); break;
    case "turn_started": staleForce();
      S.busy = true; S.turnTools = 0; S.turnStart = Date.now();
      S.agentMode = ev.role === "plan" ? "plan" : "build";
      drawBusy();
      break;
    case "turn_finished":
      reasoningEnd(); assistantEnd();
      foldEdits();
      receipt(ev);
      S.busy = false; drawBusy();
      break;
    case "cancelled":
      reasoningEnd(); assistantEnd();
      foldEdits();
      S.stopped = true;
      sys(ev.line || "stopped");
      S.busy = false; drawBusy();
      break;
    case "error":
      // Only a turn's own failure ends it (ev.turn); another piece of
      // work failing (a stop of the product) is said, and the turn runs
      // on, or its message still waits to start.
      if (!ev.turn) { sys(ev.message, "err"); break; }
      reasoningEnd(); assistantEnd();
      foldEdits();
      sys(ev.message, "err");
      S.busy = false; drawBusy();
      break;
    case "notice": staleForce(); sys(ev.message); break;
    case "undo_refused": forceOffer(ev); break;
    case "rewound": onRewound(ev); break;
    // The fork is the session now: its conversation came as history, and
    // its session event mustn't clear it.
    case "forked": S.resuming = true; break;
    case "exported": onExported(ev); break;
    case "turns": S.turns = ev.items || []; markTurns(); break;
    case "effort": S.effort = { next: ev.next, session: ev.session, status: ev.status }; drawEffort(); break;
    case "checkpoints": S.checkpoints = ev.items || []; break;
    case "spend":
      if (ev.total_usd == null) S.spendUnknown = true; else S.spend += ev.total_usd;
      if (ev.incomplete) S.spendUnknown = true;
      drawSpend();
      break;
    case "context": drawContext(ev.tokens, ev.window, ev.pct, ev.window_assumed); break;
    case "btw": case "btw_waiting": btwEvent(ev); break;
    case "compacted": sys(`compacted: ${kTokens(ev.before)} → ${kTokens(ev.after)} tokens`); break;
    case "todos": drawTodos(ev.items); break;
    case "hat_set": case "mode_changed":
      S.mode = ev.role === "plan" ? "plan" : "build";
      S.agentMode = S.mode;
      drawMode();
      if (ev.kind === "mode_changed") sys(`now in ${S.mode} mode`);
      break;
    case "steered": break;
    case "checkpoint": staleForce(); S.checkpoint = !!ev.sha; drawBusy(); break;
    case "session": staleForce();
      if (S.sessionId && ev.id !== S.sessionId && !S.resuming) clearConvo();
      S.resuming = false;
      S.sessionId = ev.id;
      markSession();
      $("session-title").textContent = ev.title || "";
      break;
    case "models_listed": {
      const covered = new Set(ev.covered || []);
      S.models = S.models.filter((m) => !covered.has(m.connection)).concat(ev.models || []);
      if (!$("model-menu").hidden && S.redrawModels) S.redrawModels();
      break;
    }
    // Where the model list stands (from the cache, still downloading, or
    // why it didn't come): the TUI's /models says it in its status.
    case "models_note":
      S.modelsNote = ev.note || null;
      if (!$("model-menu").hidden && S.redrawModels) S.redrawModels();
      break;
    // A model chosen here or in Settings was tried (ryter-app, as the
    // TUI's choice is): one the account can't use says so now.
    case "model_checked":
      if (ev.error) sys(ev.line || `${ev.seat} · ${ev.model} · can't use: ${ev.error}`, "err");
      break;
    case "planned": sys(ev.approved ? "plan approved" : "plan rejected"); break;
    case "reverted": staleForce(); sys(ev.error ? `couldn't put back ${ev.path}: ${ev.error}` : `put back ${ev.path}`, ev.error ? "err" : null); break;
    case "product":
      if (ev.running) sys(`running${ev.address ? " at " + ev.address : ""}`);
      break;
    default: break;
  }
}

function onInit(init) {
  if (init.chooser) { showChooser(); return; }
  if (init.error) {
    $("convo").replaceChildren(el("div", { class: "fatal" }, el("h2", {}, "Ryter couldn't start here"), el("div", {}, init.error)));
    return;
  }
  S.init = init;
  S.mode = init.mode === "plan" ? "plan" : "build";
  S.auto = !!init.auto;
  S.busy = !!init.busy;
  S.model = init.model;
  S.connection = init.connection;
  S.modeModels = init.models || null;
  S.agentMode = S.mode;
  S.sessionId = init.session.id;
  setSpend(init.spend);
  $("project").textContent = init.project;
  $("project").title = init.cwd;
  if (init.branch) { $("branch").hidden = false; $("branch-name").textContent = init.branch; }
  $("session-title").textContent = init.session.title || "";
  S.toolsMode = init.tools_mode || "ask";
  S.checkpoint = !!init.checkpoint;
  S.wording = init.wording || S.wording;
  S.contextWindows = init.context_windows || {};
  S.slash = init.slash || [];
  S.rewind = init.rewind || null;
  S.turns = [];
  drawTray(init.attachments);
  drawQueue(init.queue);
  $("tools-mode").textContent = toolsWords(S.toolsMode).short;
  drawBanner(init);
  S.effort = init.effort || null;
  drawModel(); drawEffort(); drawSpend(); drawBusy();
  drawSessions(init.sessions);
  drawChanges(init.changes);
  clearConvo();
  showHistory(init.history || []);
}

function showHistory(items, line) {
  for (const it of items) {
    if (it.kind === "user") userMsg(it.text, it.steer, it.media);
    else if (it.kind === "assistant") assistantMsg(it.text);
    else if (it.kind === "system") sys(it.text);
    else if (it.kind === "tool") {
      const t = toolRow(it.id, it.name, it.summary, true, it.open);
      if (it.outcome === "ok" || it.outcome === "failed") {
        // Drawn as a live result is: ✓ or ✗, with what it returned. A
        // failure stays folded to its row, or a long session read back
        // would open every one; a click opens it.
        toolResult({ id: it.id, is_error: it.outcome === "failed", output: it.output, note: it.note, screen: it.screen });
        if (it.saved) savedOutput({ id: it.id, path: it.saved.path, line: it.saved.line });
        if (it.masked) maskedValues({ id: it.id, line: it.masked });
        toolMedia(it.id, it.media);
        t.node.open = false;
      } else {
        // It never ran, or never came back: the turn stopped first. Not
        // running and not failed, as the TUI's resumed row says it.
        t.stat.className = "tool-stat";
        t.stat.textContent = "– not run";
        t.stat.title = it.output || "The session stopped before this call returned";
      }
    }
  }
  // `line`: the session's own ("— forked —"), none (""), or the usual.
  const end = line === undefined || line === null ? "— resumed —" : line;
  if (items.length && end) sys(end);
  scrollDown();
}

// ── actions ───────────────────────────────────────────────────────────────

function send() {
  const input = $("input");
  const text = input.value.trim();
  const files = S.attached.length > 0;
  if (!text && !files) return;
  // A steer is words only: with no words there is nothing to send now, and
  // the files wait beside the box (the session says so too).
  if (!text && S.busy) { toast("Images and PDFs go with a new message, not into a running turn: they wait beside the box until it ends, or stop it (Esc)."); return; }
  input.value = "";
  grow();
  // A command: the window's own run here; your commands and skills go to
  // the session, which shows the line once it is sent ("sent").
  if (text.startsWith("/") && runSlash(text)) return;
  // A steer's words go now; the files stay in the tray for the next message.
  if (files && S.busy) toast("Your words went to the running turn; the images and PDFs wait for your next message.");
  // The session shows it ("sent") once it goes: now, into the running turn,
  // or, when messages wait or a turn has yet to close, after them (the
  // queue's rules are ryter-app's, the TUI's).
  call("send", { text });
}

// Queue (Alt+Enter): the message waits for the turn under way to end, then
// goes as a turn of its own, after any already waiting; with none under
// way it goes now. A command goes as Enter sends it, as in the TUI.
function queueMsg() {
  const input = $("input");
  const text = input.value.trim();
  if (!text || text.startsWith("/")) { send(); return; }
  input.value = "";
  grow();
  // The files go with it if it is sent now; if it is held, they wait in
  // the tray, and the session says so (it knows which).
  call("queue", { text });
}

// The messages waiting their turn, oldest first, as removable chips above
// the box: numbered, on one line each, the whole message on hover.
function drawQueue(items) {
  S.queued = items || [];
  const list = $("queue-list");
  list.replaceChildren(...S.queued.map((q, i) => el("div", { class: "qchip", role: "listitem", title: q.text },
    el("span", { class: "qnum" }, String(i + 1)),
    el("span", { class: "qtext" }, q.line),
    el("button", { type: "button", class: "att-x", title: "Don't send this one", "aria-label": `Remove queued message ${i + 1}`,
      onclick: () => call("unqueue", { index: i, text: q.text }) }, "×"))));
  list.hidden = !S.queued.length;
}

function setMode(mode, auto) {
  S.mode = mode; S.auto = auto;
  drawMode();
  call("set_mode", { mode, auto });
}

function resume(id) {
  if (S.busy) { toast("A turn is running: stop it first."); return; }
  if (id === S.sessionId) return;
  S.resuming = true;
  call("resume", { id });
}

function grow() {
  const i = $("input");
  i.style.height = "auto";
  i.style.height = Math.min(220, i.scrollHeight) + "px";
}

// A context window as the TUI's /models writes it (format_tokens): 200k,
// 1M, 1.5M.
function ctxLabel(n) {
  if (n == null) return "?";
  if (n >= 1e6) return (n % 1e6 === 0 ? n / 1e6 : (n / 1e6).toFixed(1)) + "M";
  if (n >= 1e3) return (n % 1e3 === 0 ? n / 1e3 : (n / 1e3).toFixed(1)) + "k";
  return String(n);
}

// A model's window in the model menu, as the TUI's /models shows it: your
// own (models.toml or [context_windows]) wins and carries no mark, as it
// wins for the session; a local runtime's is marked "live", its line saying
// where it came from; else what the list says. `cell` is the column,
// `line` the tooltip's words (none for a plain listed window).
function menuWindow(m) {
  const own = S.contextWindows && S.contextWindows[m.id];
  if (own > 0) return { cell: ctxLabel(own), line: ctxLabel(own) + " ctx (yours)" };
  if (m.runtime && m.context_length != null) {
    return {
      cell: ctxLabel(m.context_length) + " " + ((S.wording && S.wording.runtime_mark) || "live"),
      line: ctxLabel(m.context_length) + " ctx (" + m.runtime.note + ")",
    };
  }
  return { cell: ctxLabel(m.context_length), line: "" };
}

// A price per million as the TUI's picker shows it: a router's -1 is
// "varies", none is "?".
function perM(v) {
  if (v == null) return "?";
  if (v < 0) return "varies";
  return "$" + String(+(+v).toFixed(2));
}

// The model menu's rows in the order chosen, as the TUI's `s` sorts
// /models: the list's own order, by name, by context (largest first) or
// by input price (cheapest first; unknown and "varies" last).
const MODEL_SORTS = [["list", "list order"], ["name", "name"], ["context", "context"], ["price", "price"]];
function sortModels(rows, by) {
  const v = rows.slice();
  const known = (p) => (p == null || p < 0 ? Infinity : +p);
  if (by === "name") v.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  else if (by === "context") v.sort((a, b) => (b.context_length || 0) - (a.context_length || 0));
  else if (by === "price") v.sort((a, b) => known(a.input_per_million) - known(b.input_per_million));
  return v;
}

// The model chip's menu: a filter, the list's note, a row to use an id the
// list doesn't carry, and every listed model with its context and prices.
// Only the rows in view are drawn, so an OpenRouter list of 500 or more
// scrolls as one of 20 does.
const MENU_ROW = 26;
function openModels() {
  const menu = $("model-menu");
  if (!menu.hidden) { menu.hidden = true; return; }
  S.modelSort = S.modelSort || "list";
  const filter = el("input", { type: "search", placeholder: "Filter models, or type a model id", "aria-label": "Filter models" });
  const sortSel = el("select", { "aria-label": "Sort models", title: "Sort, as s does in the TUI's /models" },
    MODEL_SORTS.map(([v, l]) => el("option", { value: v, selected: v === S.modelSort ? true : null }, "sort: " + l)));
  const note = el("div", { class: "menu-note" });
  const typed = el("button", { type: "button", class: "menu-item menu-typed" });
  const head = el("div", { class: "menu-cols" }, el("span", {}, "model"), el("span", {}, "context"), el("span", {}, "in / out per M"));
  const scroller = el("div", { class: "menu-scroll" });
  const spacer = el("div", { class: "menu-spacer" });
  scroller.append(spacer);
  let flat = [];
  // The keyboard's place, as the TUI's /models cursor: an index into the
  // listed models (`picks`), or picks.length for the typed-id row under
  // them. Focus stays in the filter, so the rows, which are redrawn as the
  // list scrolls, never hold it: ↑↓ move the cursor and Enter takes it.
  let picks = [];
  let cur = 0;
  const choose = (connection, id) => {
    menu.hidden = true;
    const seat = seatOf(S.mode);
    if (id === seat.model && connection === seat.connection) return;
    // Every mode follows the model chosen here, as the TUI's /model.
    // The chip changes when the bridge says so (`models`): it can refuse
    // (a turn running, no key), and a guess here would then name a model
    // no mode runs on.
    call("set_model", { connection, model: id });
  };
  // A typed id that no row is: offered on the session's connection, as the
  // TUI's /models offers one on All modes.
  // Spaces inside an id are its own (typedModelId, forms.js).
  const typedId = () => {
    const t = typedModelId(filter.value).id;
    if (!t) return null;
    return S.models.some((m) => m.id === t) ? null : t;
  };
  // The places the cursor can stand: every listed row, then the typed row.
  const places = () => picks.length + (typedId() ? 1 : 0);
  const onTyped = () => !!typedId() && cur === picks.length;
  const paintTyped = () => {
    const t = typedId();
    // A filter refused as an id (a pasted zero-width space, a control
    // character, too long) says why, as the TUI's pickers do.
    const why = t ? null : typedIdRefusal(filter.value);
    typed.replaceChildren(t
      ? el("span", {}, "Use model id “" + t + "” on " + S.connection)
      : el("span", { class: "muted" }, why || "Use model id… type it in the filter"));
    typed.classList.toggle("cur", onTyped());
    typed.onclick = () => { const id = typedId(); if (id) choose(S.connection, id); else filter.focus(); };
  };
  // A click on a row must not take focus from the filter.
  const keepFocus = (e) => e.preventDefault();
  const paintRows = () => {
    const top = scroller.scrollTop, h = scroller.clientHeight || 300;
    const from = Math.max(0, Math.floor(top / MENU_ROW) - 6);
    const to = Math.min(flat.length, Math.ceil((top + h) / MENU_ROW) + 6);
    const seat = seatOf(S.mode);
    const at = onTyped() ? -1 : picks[cur];
    const nodes = [];
    for (let i = from; i < to; i++) {
      const r = flat[i];
      // Placed through the style object: the page's CSP refuses inline
      // style attributes.
      const place = (n) => { n.style.top = i * MENU_ROW + "px"; return n; };
      if (r.group) { nodes.push(place(el("div", { class: "menu-group menu-abs" }, r.group))); continue; }
      const m = r.m, g = r.g;
      const price = m.input_per_million != null || m.output_per_million != null ? perM(m.input_per_million) + " / " + perM(m.output_per_million) : "?";
      const ctx = menuWindow(m);
      nodes.push(place(el("button", {
        type: "button", tabindex: "-1",
        class: "menu-item menu-abs" + (m.id === seat.model && g === seat.connection ? " on" : "") + (i === at ? " cur" : "") + (m.tools === false ? " dim" : ""),
        title: g + " · " + m.id + (m.tools === false ? " · can't call tools" : "") + (ctx.line ? " · " + ctx.line : ""),
        onmousedown: keepFocus,
        onclick: () => choose(g, m.id),
      }, el("span", { class: "mid" }, m.id), el("span", { class: "ctx" }, ctx.cell), el("span", { class: "price" }, price))));
    }
    spacer.replaceChildren(...nodes);
    typed.classList.toggle("cur", onTyped());
  };
  // Scroll the cursor's row into view, then draw what's in view.
  const showCursor = () => {
    if (!onTyped() && picks.length) {
      const y = picks[cur] * MENU_ROW, h = scroller.clientHeight || 300;
      if (y < scroller.scrollTop) scroller.scrollTop = Math.max(0, y - MENU_ROW);
      else if (y + MENU_ROW > scroller.scrollTop + h) scroller.scrollTop = y + MENU_ROW - h;
    }
    paintRows();
  };
  // `keep` names the model the cursor stays on when the list is redrawn
  // under it (a refresh, a new note); otherwise it goes to the first row.
  const draw = (keep) => {
    const q = filter.value.toLowerCase().trim();
    note.textContent = S.modelsNote || "";
    note.hidden = !S.modelsNote;
    const rows = sortModels(S.models.filter((m) => !q || (m.id || "").toLowerCase().includes(q) || (m.connection || "").toLowerCase().includes(q)), S.modelSort);
    flat = [];
    const groups = new Map();
    for (const m of rows) { const g = m.connection || S.connection; if (!groups.has(g)) groups.set(g, []); groups.get(g).push(m); }
    for (const [g, ms] of groups) {
      flat.push({ group: g + " · " + ms.length });
      for (const m of ms) flat.push({ m, g });
    }
    picks = [];
    flat.forEach((r, i) => { if (r.m) picks.push(i); });
    const kept = keep ? picks.findIndex((i) => flat[i].m.id === keep.id && flat[i].g === keep.g) : -1;
    cur = kept >= 0 ? kept : 0;
    paintTyped();
    spacer.style.height = flat.length * MENU_ROW + "px";
    if (!rows.length) {
      spacer.style.height = "";
      spacer.replaceChildren(el("div", { class: "empty pad" }, S.models.length ? "No model matches." : "The model list hasn't come yet."));
      return;
    }
    scroller.scrollTop = Math.min(scroller.scrollTop, Math.max(0, flat.length * MENU_ROW - scroller.clientHeight));
    showCursor();
  };
  // The model the cursor is on, to keep it there across a redraw.
  const atCursor = () => (!onTyped() && picks.length ? { id: flat[picks[cur]].m.id, g: flat[picks[cur]].g } : null);
  let frame = 0;
  scroller.addEventListener("scroll", () => { if (!frame) frame = requestAnimationFrame(() => { frame = 0; paintRows(); }); });
  filter.addEventListener("input", () => { scroller.scrollTop = 0; draw(); });
  filter.addEventListener("keydown", (e) => {
    if (composing(e)) return;
    const n = places();
    const page = Math.max(1, Math.floor((scroller.clientHeight || 300) / MENU_ROW) - 1);
    const move = (to) => { e.preventDefault(); if (!n) return; cur = Math.max(0, Math.min(n - 1, to)); paintTyped(); showCursor(); };
    if (e.key === "ArrowDown") move(cur + 1);
    else if (e.key === "ArrowUp") move(cur - 1);
    else if (e.key === "PageDown") move(cur + page);
    else if (e.key === "PageUp") move(cur - page);
    else if (e.key === "Enter") {
      // The row under the cursor, as the TUI's Enter: the typed id only
      // when the cursor is on its row, which it is when nothing is listed.
      e.preventDefault();
      if (onTyped()) choose(S.connection, typedId());
      else if (picks.length) { const r = flat[picks[Math.min(cur, picks.length - 1)]]; choose(r.g, r.m.id); }
    }
  });
  sortSel.addEventListener("change", () => { S.modelSort = sortSel.value; scroller.scrollTop = 0; draw(atCursor()); });
  menu.replaceChildren(el("div", { class: "menu-top" }, filter, sortSel), note, head, scroller, typed);
  S.redrawModels = () => draw(atCursor());
  menu.hidden = false;
  // Open on the model in use, as the TUI's picker does.
  const seat = seatOf(S.mode);
  draw({ id: seat.model, g: seat.connection });
  filter.focus();
}

function wire() {
  wireSessionFilter();
  const win = tauri.window.getCurrentWindow();
  // The window never goes anywhere: an anchor the page didn't make (none
  // should exist) is held.
  document.addEventListener("click", (e) => { if (e.target.closest && e.target.closest("a[href]")) e.preventDefault(); }, true);
  $("win-min").addEventListener("click", () => win.minimize());
  $("win-max").addEventListener("click", () => win.toggleMaximize());
  // A narrow window has no room for the rail and the sessions at once: this
  // button swaps the sessions for the rail; it, the rail's × or Esc swaps back.
  const rail = (open) => { $("app").classList.toggle("rail-open", open); $("rail-btn").setAttribute("aria-expanded", String(open)); };
  $("rail-btn").addEventListener("click", (e) => { e.stopPropagation(); rail(!$("app").classList.contains("rail-open")); });
  $("rail-close").addEventListener("click", () => rail(false));
  // Only an open rail takes Esc, and then nothing else does: the handler
  // below would otherwise also stop a running turn.
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && $("app").classList.contains("rail-open")) { rail(false); e.stopImmediatePropagation(); }
  });
  $("win-close").addEventListener("click", () => win.close());
  document.querySelector(".titlebar").addEventListener("dblclick", (e) => {
    if (e.target.closest("button")) return;
    win.toggleMaximize();
  });

  $("composer").addEventListener("submit", (e) => { e.preventDefault(); send(); });
  const input = $("input");
  input.addEventListener("input", grow);
  input.addEventListener("keydown", (e) => {
    // Alt+Enter holds the message for after the turn (the Queue button).
    if (e.key === "Enter" && e.altKey && !composing(e)) { e.preventDefault(); queueMsg(); return; }
    if (e.key === "Enter" && !e.shiftKey && !composing(e)) { e.preventDefault(); send(); }
    // Backspace in an empty box takes the last file out, as in the TUI.
    if (e.key === "Backspace" && !input.value && S.attached.length && !composing(e)) {
      e.preventDefault();
      call("remove_attachment", { id: S.attached[S.attached.length - 1].id });
    }
  });
  input.addEventListener("paste", onPaste);
  $("attach-btn").addEventListener("click", () => call("choose_files"));
  $("stop-btn").addEventListener("click", () => call("stop"));
  $("queue-btn").addEventListener("click", () => { queueMsg(); $("input").focus(); });
  $("new-session").addEventListener("click", () => {
    if (S.busy) { toast("A turn is running: stop it first."); return; }
    call("new_session");
  });
  $("undo-btn").addEventListener("click", () => call("undo"));
  $("seg-plan").addEventListener("click", () => setMode("plan", S.auto));
  $("seg-build").addEventListener("click", () => setMode("build", S.auto));
  $("seg-auto").addEventListener("click", () => setMode(S.auto ? S.mode : "plan", !S.auto));
  $("model-chip").addEventListener("click", openModels);
  $("effort-chip").addEventListener("click", () => call("effort_menu"));
  document.addEventListener("click", (e) => {
    if (!e.target.closest(".model-wrap")) $("model-menu").hidden = true;
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      if (!$("model-menu").hidden) { $("model-menu").hidden = true; return; }
      // As in the TUI: the newest queued message goes first, one per
      // press, then the turn stops (Stop stops it at once).
      if (S.busy || S.queued.length) call("escape");
    }
    if (e.key === "Tab" && document.activeElement === input && !input.value) {
      // Tab goes plan, build, auto, as in the TUI.
      e.preventDefault();
      if (S.auto) setMode("plan", false);
      else if (S.mode === "plan") setMode("build", false);
      else setMode("plan", true);
    }
    if ((e.ctrlKey || e.metaKey) && e.key === "n") { e.preventDefault(); $("new-session").click(); }
  });
}

// A script error says so on screen, rather than leaving a part of the
// window quietly undrawn, and goes to the diagnostic log (written only when
// a log level is set; it stays in ~/.ryter/logs). Sent with invoke itself,
// not call(): a failed send must not raise another error.
function logPageError(text) {
  try { invoke("page_error", { text: String(text).slice(0, 2000) }).catch(() => {}); } catch (_) { /* the bridge isn't there */ }
}
window.addEventListener("error", (e) => {
  toast("Window error: " + e.message);
  logPageError(`${e.message} at ${e.filename || "?"}:${e.lineno || 0}:${e.colno || 0}`);
});
window.addEventListener("unhandledrejection", (e) => {
  const why = e.reason && e.reason.message || e.reason;
  toast("Window error: " + why);
  logPageError("unhandled rejection: " + why + (e.reason && e.reason.stack ? " · " + e.reason.stack : ""));
});

async function main() {
  wire();
  welcome();
  await listen("init", (e) => onInit(e.payload));
  await listen("agent", (e) => onAgent(e.payload));
  await listen("ask", (e) => card(e.payload));
  await listen("ask_done", (e) => cardDone(e.payload.id));
  await listen("changes", (e) => drawChanges(e.payload));
  await listen("sessions", (e) => drawSessions(e.payload));
  await listen("session_search", (e) => onSearch(e.payload));
  await listen("history", (e) => {
    clearConvo();
    S.mode = e.payload.mode === "plan" ? "plan" : "build";
    S.auto = !!e.payload.auto;
    setSpend(e.payload.spend); drawSpend();
    drawMode();
    // Numbered again once the session sends its turns.
    S.turns = [];
    showHistory(e.payload.items || [], e.payload.line);
    // A sessions-filter hit opened this session: Ctrl+F on its words.
    if (S.pendingFind) { const f = S.pendingFind; S.pendingFind = null; openFind(f.q, f.pick); }
    else if (typeof findAgain === "function") findAgain();
  });
  await listen("notice", (e) => toast(e.payload.text));
  await listen("attachments", (e) => drawTray(e.payload));
  await listen("queue", (e) => drawQueue(e.payload));
  // A file dragged over the window: the box says it takes it.
  await listen("drop_hover", (e) => $("composer-box").classList.toggle("dropping", !!e.payload));
  // A message went (typed, a command or skill's line, or the next queued
  // one): the session says so as it hands it over, so a message held on
  // the queue shows when it goes, not when it was typed.
  await listen("sent", (e) => { userMsg(e.payload.text, e.payload.steer); scrollDown(); });
  // A line in the chat: what the TUI says as a system or warning line.
  await listen("effort_menu", (e) => effortMenu(e.payload));
  await listen("card_warn", (e) => cardWarn(e.payload));
  await listen("say", (e) => { sys(e.payload.text, e.payload.level); scrollDown(); });
  await listen("slash", (e) => { S.slash = e.payload || []; if (P.open === "palette" && P.redrawPalette) P.redrawPalette(); });
  await listen("models", (e) => {
    S.modeModels = e.payload;
    if (e.payload.all) { S.model = e.payload.all.model; S.connection = e.payload.all.connection; }
    drawModel();
  });
  call("hello");
  $("input").focus();
}

main();
