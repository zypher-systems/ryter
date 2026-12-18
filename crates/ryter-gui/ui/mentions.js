// @-mentions in the window (#219): the list of project files under the
// message box while an `@` word is typed, and the chips a sent message
// shows for the files it named. The files and their order come from the
// session (ryter_core::mention), as the TUI's list does; what the model is
// told, and any read, happen in Rust when the message is sent. An MCP
// server's resources come first once the query names a server or has a
// `:` (0.79.0): `@docs:file:///guide.md` is read from the docs server.
"use strict";

const M = {
  typing: null,   // { start, end, attach, query } under the caret, or null
  files: [],      // the resources, then the files, that match it, best first
  resources: 0,   // how many of M.files are MCP resources (`server:uri`)
  filesFor: null, // the query M.files answers: until it is M.typing's, no key completes from them
  reading: false, // the session is walking the project: the list may change
  pick: 0,        // the highlighted row
  closed: null,   // where the mention starts whose list Esc closed
  hint: "",
  resourceHint: "", // the hint for resources, when any are listed
};

// The mention the caret is in, while its path is being typed: a word that
// starts with `@` at the start or after whitespace, and holds no `#` yet.
// As ryter_core::mention::typing_at.
function mentionTyping(text, caret) {
  let start = caret;
  while (start > 0 && !/\s/.test(text[start - 1])) start--;
  const typed = text.slice(start, caret);
  if (!typed.startsWith("@")) return null;
  let rest = typed.slice(1);
  const attach = rest.startsWith("+");
  if (attach) rest = rest.slice(1);
  if (/[#@]/.test(rest)) return null;
  let end = caret;
  while (end < text.length && !/\s/.test(text[end])) end++;
  return { start, end, attach, query: rest };
}

// Every mention in a message, as ryter_core::mention::parse reads them.
const TRAILING = /[.,;:!?)\]}"'`]+$/;
function parseMentions(text) {
  const out = [];
  const re = /@/g;
  let m;
  while ((m = re.exec(text))) {
    const at = m.index;
    const before = at > 0 ? text[at - 1] : "";
    if (before && !/[\s(\[{"']/.test(before)) continue;
    const rest = text.slice(at + 1);
    const len = rest.search(/\s/);
    let word = (len < 0 ? rest : rest.slice(0, len)).replace(TRAILING, "");
    const attach = word.startsWith("+");
    if (attach) word = word.slice(1);
    let path = word, lines = null;
    const hash = word.indexOf("#L");
    if (hash >= 0) {
      path = word.slice(0, hash);
      const r = /^(\d+)(?:-L?(\d+))?$/.exec(word.slice(hash + 2));
      if (!r || +r[1] < 1 || (r[2] !== undefined && +r[2] < +r[1])) continue;
      lines = r[2] !== undefined && r[2] !== r[1] ? `lines ${r[1]}-${r[2]}` : `line ${r[1]}`;
    }
    if (!path || path.includes("@")) continue;
    out.push({ start: at, end: at + 1 + (attach ? 1 : 0) + word.length, path, lines, attach });
  }
  return out;
}

// A sent message's text with each mention drawn as a chip. Text stays text.
function withMentions(text) {
  const ms = parseMentions(text);
  if (!ms.length) return text;
  const out = [];
  let last = 0;
  for (const m of ms) {
    if (m.start > last) out.push(text.slice(last, m.start));
    const label = m.path + (m.lines ? ` (${m.lines})` : "");
    out.push(el("span", {
      class: "mention-chip" + (m.attach ? " attach" : ""),
      title: m.attach ? `${label}: named, with its contents when the gate lets it be read` : `${label}: named for the model`,
    }, m.attach ? "+ " : "@", label));
    last = m.end;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

function mentionMenu() { return $("mention-menu"); }

function mentionClose() {
  const menu = mentionMenu();
  if (M.typing) M.closed = M.typing.start;
  M.typing = null;
  M.files = [];
  menu.hidden = true;
  menu.replaceChildren();
}

function mentionRefresh() {
  const input = $("input");
  const t = input.selectionStart === input.selectionEnd
    ? mentionTyping(input.value, input.selectionStart)
    : null;
  if (!t) { M.closed = null; M.typing = null; mentionMenu().hidden = true; return; }
  if (M.closed === t.start) return;
  M.closed = null;
  const same = M.typing && M.typing.start === t.start && M.typing.query === t.query;
  M.typing = t;
  if (!same) {
    call("mentions", { query: t.query });
    // An open list says it is looking rather than offer the last query's
    // files to the arrows and Tab.
    if (!mentionMenu().hidden) mentionDraw();
  }
}

function mentionDraw() {
  const menu = mentionMenu();
  if (!M.typing) { menu.hidden = true; return; }
  const fresh = M.filesFor === M.typing.query;
  const empty = !fresh ? "looking…"
    : M.reading ? "reading the project's files…"
    : `no file matches "${M.typing.query}"`;
  const rows = fresh && M.files.length
    ? M.files.slice(0, 8).map((f, i) => el("button", {
        type: "button",
        class: "menu-item" + (i < M.resources ? " mention-res" : "") + (i === M.pick ? " cur" : ""),
        onmousedown: (e) => { e.preventDefault(); M.pick = i; mentionComplete(); },
      }, "@" + f))
    : [el("div", { class: "mention-empty" }, empty)];
  menu.replaceChildren(...rows,
    el("div", { class: "mention-hint" }, "tab/enter complete · esc close", el("br"), M.hint,
      fresh && M.resourceHint ? [el("br"), M.resourceHint] : null));
  menu.hidden = false;
}

function mentionComplete() {
  const input = $("input");
  const t = M.typing;
  if (!t) return;
  // Files for an older query are not this mention's: wait for its own.
  if (M.filesFor !== t.query) return;
  const path = M.files[M.pick];
  if (path === undefined) { mentionClose(); return; }
  const mention = "@" + (t.attach ? "+" : "") + path + " ";
  const rest = input.value.slice(t.end).replace(/^ +/, "");
  input.value = input.value.slice(0, t.start) + mention + rest;
  const caret = t.start + mention.length;
  input.setSelectionRange(caret, caret);
  M.typing = null;
  mentionMenu().hidden = true;
  if (typeof grow === "function") grow();
  input.focus();
}

function mentionWire() {
  const input = $("input");
  input.addEventListener("input", mentionRefresh);
  input.addEventListener("click", mentionRefresh);
  input.addEventListener("keyup", (e) => {
    if (e.key === "ArrowLeft" || e.key === "ArrowRight" || e.key === "Home" || e.key === "End") mentionRefresh();
  });
  input.addEventListener("blur", () => { mentionMenu().hidden = true; M.typing = null; });
  // Taken before the message box's own keys (Enter sends, Tab changes the
  // mode, Esc stops the turn) while the list is open.
  $("composer").addEventListener("keydown", (e) => {
    if (e.target !== input || !M.typing || mentionMenu().hidden || composing(e)) return;
    const n = M.filesFor === M.typing.query ? Math.min(M.files.length, 8) : 0;
    let done = true;
    if (e.key === "ArrowDown" && n) M.pick = (M.pick + 1) % n;
    else if (e.key === "ArrowUp" && n) M.pick = (M.pick + n - 1) % n;
    else if ((e.key === "Tab" || e.key === "Enter") && !e.shiftKey) mentionComplete();
    else if (e.key === "Escape") mentionClose();
    else done = false;
    if (!done) return;
    e.preventDefault();
    e.stopPropagation();
    e.stopImmediatePropagation();
    if (M.typing) mentionDraw();
  }, true);
  listen("mentions", (e) => {
    const p = e.payload;
    if (!M.typing || p.query !== M.typing.query) return;
    // A list sent again when a walk ends keeps the highlighted row.
    const again = M.filesFor === p.query;
    const resources = p.resources || [];
    M.files = resources.concat(p.files || []);
    M.resources = resources.length;
    M.filesFor = p.query;
    M.reading = !!p.reading;
    M.hint = p.hint || "";
    M.resourceHint = p.resource_hint || "";
    M.pick = again ? Math.min(M.pick, Math.max(M.files.length, 1) - 1) : 0;
    mentionDraw();
  });
}

mentionWire();
