// The window's panels: the command palette, Changes, Commit, Context, and the
// small menus (a session's, the tools mode). They ask the session for things
// and draw what it sends back; app.js holds the conversation.
"use strict";

// ── an overlay: one sheet at a time ───────────────────────────────────────

const P = {
  open: null,        // "palette" | "changes" | "commit" | "context" | "spend" | "saved" | "prompt_file" | "file_view" | "rewind" | "dialog"
  changes: null,     // the last changes_view payload
  pick: 0,           // the file shown in Changes
  scope: "turn",      // "turn" | "uncommitted" | "since:<N>" | "checkpoint:<sha>"
  histOpen: false,   // the Changes sheet's undo history is unfolded
  commit: null,      // { files, chosen:Set, receipts, receipt, drafting, committing }
  ctx: null,         // the last context event
  spend: null,       // the last spend_view payload
  spendKey: "mode",  // the Spend sheet's grouping
  spendExported: null, // { path } or { error } from its CSV export
  product: null,
  redrawPalette: null, // the open palette's redraw, for your commands arriving
  onClose: null,     // run once when the open sheet closes (the side question stops)
  btw: null,         // the side question out: { question, show(ev), wait(line) }
};

function closeSheet() {
  const done = P.onClose;
  P.onClose = null;
  if (done) done();
  const o = $("overlay");
  o.hidden = true;
  o.replaceChildren();
  P.open = null;
  $("input").focus();
}

function showSheet(kind, sheet) {
  const o = $("overlay");
  P.open = kind;
  o.replaceChildren(sheet);
  o.hidden = false;
}

$("overlay").addEventListener("mousedown", (e) => { if (e.target === $("overlay")) closeSheet(); });

function sheetHead(title, sub, ...right) {
  return el("div", { class: "sheet-head" },
    el("span", { class: "sheet-title" }, title),
    sub ? el("span", { class: "sheet-sub" }, sub) : null,
    el("span", { class: "sheet-fill" }),
    ...right,
    el("button", { type: "button", class: "ibtn", title: "Close (Esc)", "aria-label": "Close", onclick: closeSheet },
      el("span", { "aria-hidden": "true" }, "✕")));
}

// A question with buttons: `ok` runs on the first.
function confirmDialog(title, text, okLabel, danger, ok) {
  const go = el("button", { type: "button", class: "btn " + (danger ? "btn-danger" : "btn-yes"), onclick: () => { closeSheet(); ok(); } }, okLabel);
  showSheet("dialog", el("div", { class: "sheet narrow", role: "dialog", "aria-label": title },
    sheetHead(title),
    el("div", { class: "dialog-body" }, text),
    el("div", { class: "sheet-foot" }, el("span", { class: "sheet-fill" }),
      el("button", { type: "button", class: "btn", onclick: closeSheet }, "Cancel"), go)));
  go.focus();
}

function promptDialog(title, label, value, okLabel, ok) {
  const input = el("input", { type: "text", value: value || "", "aria-label": label });
  const go = () => { const v = input.value.trim(); if (!v) return; closeSheet(); ok(v); };
  input.addEventListener("keydown", (e) => { if (e.key === "Enter" && !composing(e)) { e.preventDefault(); go(); } });
  showSheet("dialog", el("div", { class: "sheet narrow", role: "dialog", "aria-label": title },
    sheetHead(title),
    el("div", { class: "dialog-body" }, el("span", { class: "sheet-sub" }, label), input),
    el("div", { class: "sheet-foot" }, el("span", { class: "sheet-fill" }),
      el("button", { type: "button", class: "btn", onclick: closeSheet }, "Cancel"),
      el("button", { type: "button", class: "btn btn-yes", onclick: go }, okLabel))));
  setTimeout(() => { input.focus(); input.select(); }, 20);
}

// A small menu beside `anchor`.
function popMenu(anchor, items) {
  document.querySelectorAll(".pop").forEach((p) => p.remove());
  const r = anchor.getBoundingClientRect();
  const pop = el("div", { class: "pop", role: "menu" },
    items.map((it) => it.note
      ? el("div", { class: "note" }, it.note)
      : el("button", { type: "button", role: "menuitem", class: it.danger ? "danger" : null, onclick: () => { pop.remove(); it.run(); } }, it.label)));
  pop.style.left = Math.min(r.left, window.innerWidth - 220) + "px";
  pop.style.top = (r.bottom + 4) + "px";
  pop.style.position = "fixed";
  document.body.append(pop);
  // Near the window's foot (the composer's chips), it opens upwards.
  const h = pop.getBoundingClientRect().height;
  if (r.bottom + 4 + h > window.innerHeight && r.top - 4 - h >= 0) pop.style.top = (r.top - 4 - h) + "px";
  setTimeout(() => document.addEventListener("mousedown", function off(e) {
    if (!pop.contains(e.target)) { pop.remove(); document.removeEventListener("mousedown", off); }
  }), 0);
}

// ── sessions: rename, pin, archive, fork, export and delete ───────────────

// Any row's menu (0.76.0: rename, pin and archive on every row, not only
// the session on now). Pin keeps a session out of every /storage cleanup;
// archive moves it under Archived, still searched, nothing deleted.
// Neither counts as a use, so the row keeps its place by age.
function sessionMenu(row, anchor) {
  const current = row.id === S.sessionId;
  const items = [];
  if (!current) items.push({ label: "Open", run: () => resume(row.id) });
  items.push({ label: "Rename…", run: () => current ? renameSession() : renameRow(row) });
  items.push({ label: row.pinned ? "Unpin" : "Pin", run: () => call("mark_session", { id: row.id, pinned: !row.pinned }) });
  items.push({ label: row.archived ? "Unarchive" : "Archive", run: () => call("mark_session", { id: row.id, archived: !row.archived }) });
  items.push({ label: "Fork", run: () => forkSession(row.id) });
  items.push({ label: "Export…", run: () => exportSession(row.id) });
  items.push({ label: "Delete…", danger: true, run: () => confirmDialog(
    "Delete this session?",
    `“${row.title || "untitled"}” and its ${row.messages} message${row.messages === 1 ? "" : "s"} go. This can't be undone.`,
    "Delete", true, () => call("delete_session", { id: row.id })) });
  popMenu(anchor, items);
}

// ── rewind, edit and resend, fork, export (0.73.0) ────────────────────────
// The session does each (ryter-core's rewind, through the worker); the
// words are the TUI's (init.rewind). Nothing is deleted: a rewound
// conversation's tail is kept beside the session, and /redo brings files
// back.

const oneLine = (text, n) => {
  const t = String(text || "").replace(/\s+/g, " ").trim();
  return t.length > (n || 90) ? t.slice(0, (n || 90) - 1) + "…" : t;
};

function notWhileBusy() {
  if (!S.busy) return false;
  toast("A turn is running: stop it first.");
  return true;
}

// "Edit and resend": the conversation and the files go back to before the
// turn, after a confirm that names the prompt cache, and its words come
// back in the box to edit and send.
function editResend(t) {
  if (notWhileBusy()) return;
  const w = rewindWords();
  confirmDialog(`Edit and resend turn ${t.number}?`,
    `“${oneLine(t.text)}” and everything after it go back, the conversation and the files, and the message comes back in the box to edit. Nothing is deleted: the cut part is kept beside the session. ${w.cache}`,
    "Rewind and edit", false, () => {
      S.editTurn = t.number;
      call("rewind", { turn: t.number, scope: "both" });
    });
}

// "Rewind to here": the three-way choice, in the TUI's words and order.
function rewindTo(t) {
  if (notWhileBusy()) return;
  if (!t.rewindable) { toast(`Turn ${t.number} was folded into a compaction: it can't be rewound to.`); return; }
  const w = rewindWords();
  const choices = w.choices.map((c, i) => el("button", {
    type: "button", class: "btn" + (i === 0 ? " btn-yes" : ""),
    onclick: () => { closeSheet(); call("rewind", { turn: t.number, scope: c.value }); },
  }, c.label));
  showSheet("dialog", el("div", { class: "sheet narrow", role: "dialog", "aria-label": "Rewind" },
    sheetHead(`Rewind to turn ${t.number}`),
    el("div", { class: "dialog-body" },
      el("div", { class: "rewind-quote" }, "“" + oneLine(t.text, 200) + "”"),
      el("div", {}, "Back to just before this message. Nothing is deleted: the conversation's cut part is kept beside the session, and /redo brings the files back."),
      el("div", { class: "muted" }, w.cache)),
    el("div", { class: "sheet-foot" }, el("span", { class: "sheet-fill" }),
      el("button", { type: "button", class: "btn", onclick: closeSheet }, "Cancel"), ...choices)));
  choices[0].focus();
}

// "Fork from here": a new session with the conversation before this turn,
// opened as the session; this one stays as it is.
function forkFrom(t) {
  if (notWhileBusy()) return;
  call("fork", { upto: t.number });
}

// The session menu's Fork: the whole conversation of that session.
function forkSession(id) {
  if (notWhileBusy()) return;
  call("fork", { id });
}

// Export, as Markdown to read or JSON with the raw messages, to
// ~/.ryter/exports; the chat says where it went.
function exportSession(id) {
  const w = rewindWords();
  const go = (format) => { closeSheet(); call("export", { id, format }); };
  const md = el("button", { type: "button", class: "btn btn-yes", onclick: () => go("md") }, "Markdown (.md)");
  showSheet("dialog", el("div", { class: "sheet narrow", role: "dialog", "aria-label": "Export the session" },
    sheetHead("Export the session"),
    el("div", { class: "dialog-body" },
      el("div", {}, "A copy goes to ~/.ryter/exports, readable only by you: Markdown reads as a transcript, JSON holds the raw messages."),
      w.export_warning ? el("div", { class: "muted" }, w.export_warning) : null),
    el("div", { class: "sheet-foot" }, el("span", { class: "sheet-fill" }),
      el("button", { type: "button", class: "btn", onclick: closeSheet }, "Cancel"),
      el("button", { type: "button", class: "btn", onclick: () => go("json") }, "JSON (.json)"), md)));
  md.focus();
}

// The rewind picker (/rewind): every turn, newest first; those folded into
// a compaction greyed, as "compacted".
function openRewind() {
  call("rewind_lists");
  drawRewindPicker();
}

function drawRewindPicker() {
  const w = rewindWords();
  const rows = [...(S.turns || [])].reverse();
  const body = el("div", { class: "sheet-body turn-list" });
  if (!rows.length) body.append(el("div", { class: "dialog-body muted" }, "No turns yet: rewind goes back to before a message you sent."));
  for (const t of rows) {
    body.append(el("button", {
      type: "button", class: "turn-row" + (t.rewindable ? "" : " folded"), disabled: !t.rewindable,
      title: t.rewindable ? t.text : "Folded into a compaction: only its words are left, so it can't be rewound to",
      onclick: () => rewindTo(t),
    },
    el("span", { class: "turn-n" }, String(t.number)),
    el("span", { class: "turn-text" }, oneLine(t.text) || "(files only)"),
    t.rewindable ? null : el("span", { class: "turn-tag" }, w.compacted)));
  }
  showSheet("rewind", el("div", { class: "sheet", role: "dialog", "aria-label": "Rewind" },
    sheetHead("Rewind", "to before one of your messages"),
    body,
    el("div", { class: "sheet-foot" }, el("span", { class: "sheet-sub" }, w.cache), el("span", { class: "sheet-fill" }))));
}

// A row that isn't the session on now: the session changes it in its
// folder, and the list shows it.
function renameRow(row) {
  promptDialog("Rename the session", "Its title, in the list", row.title, "Rename",
    (title) => call("mark_session", { id: row.id, title }));
}

function renameSession() {
  promptDialog("Rename the session", "Its title, in the list and the title bar", $("session-title").textContent, "Rename",
    (title) => { $("session-title").textContent = title; call("rename", { title }); });
}

// ── tools mode ────────────────────────────────────────────────────────────

// The words are ryter-app's (init.wording.tools), the same the TUI's /tools
// shows: what each mode answers, and what still asks or stays refused.
function toolsWords(mode) {
  const all = (S.wording && S.wording.tools) || [];
  return all.find((t) => t.value === mode) || all[0] || { value: mode, short: mode, prose: "" };
}

function toolsMenu(anchor) {
  const all = (S.wording && S.wording.tools) || [];
  popMenu(anchor, [
    { note: "How build mode asks, this session (/tools)" },
    ...all.map((t) => ({
      label: (S.toolsMode === t.value ? "● " : "○ ") + t.value[0].toUpperCase() + t.value.slice(1) + ": " + t.prose,
      run: () => setTools(t.value),
    })),
  ]);
}

function setTools(mode) {
  S.toolsMode = mode;
  $("tools-mode").textContent = toolsWords(mode).short;
  call("set_tools", { mode });
}

// ── a running product ─────────────────────────────────────────────────────

function showProduct(ev) {
  P.product = ev.running ? ev : null;
  $("product-sec").hidden = !ev.running;
  if (ev.running) $("product-text").textContent = ev.address || "started " + (ev.at || "");
}

// ── a saved output ────────────────────────────────────────────────────────

// A call's whole output, saved because it was too long for the model: the
// session reads the file (only one in its own out/ folder) and sends its
// text. Read only; the TUI's pager shows the same.
function openSavedOutput(path) {
  call("saved_output", { path });
}

function drawSavedOutput(v) {
  const title = (S.wording && S.wording.saved_output_title) || "full output";
  const body = el("div", { class: "sheet-body" });
  if (v.error) body.append(el("div", { class: "dialog-body muted" }, "Can't show it: " + v.error));
  else body.append(el("pre", { class: "saved-out" }, v.text || "(empty)"));
  const kb = v.bytes != null ? ` · ${Math.ceil(v.bytes / 1024)} KB` : "";
  showSheet("saved", el("div", { class: "sheet", role: "dialog", "aria-label": title },
    sheetHead(title[0].toUpperCase() + title.slice(1), (v.name || "") + kb),
    body,
    el("div", { class: "sheet-foot" },
      el("span", { class: "sheet-sub", title: v.path || "" }, "Read only. The model reads this file by range with read_file."),
      el("span", { class: "sheet-fill" }))));
}

// ── Changes ───────────────────────────────────────────────────────────────

function openChanges(scope) {
  P.scope = scope || (S.checkpoint ? "turn" : "uncommitted");
  P.pick = 0;
  call("changes_view", { scope: P.scope });
  // The turns and the undo history, fresh, for the scope picker.
  call("rewind_lists");
}

// The checkpoint a `checkpoint:<sha>` scope names, from the undo history.
function scopeCheckpoint() {
  const sha = P.scope.startsWith("checkpoint:") ? P.scope.slice(11) : null;
  return sha ? (S.checkpoints || []).find((c) => c.sha === sha) : null;
}

// What the scope compares with, said after "how it was".
function scopeWhen() {
  if (P.scope === "turn") return "before the last build turn";
  if (P.scope === "uncommitted") return "at the last commit";
  if (P.scope.startsWith("since:")) return `when turn ${P.scope.slice(6)} began`;
  const c = scopeCheckpoint();
  return c && c.turn ? `at the checkpoint of turn ${c.turn}` : "at that checkpoint";
}

function scopeSaid() {
  if (P.scope === "turn") return "Compared with the checkpoint taken before the last build turn.";
  if (P.scope === "uncommitted") return "Compared with the last commit.";
  if (P.scope.startsWith("since:")) return `Compared with the files as turn ${P.scope.slice(6)} found them.`;
  const c = scopeCheckpoint();
  return c && c.turn ? `Compared with the checkpoint taken in turn ${c.turn}: “${oneLine(c.prompt, 60)}”.` : "Compared with that checkpoint.";
}

// "Since turn N": the turns a build turn has changed files since.
function sincePicker() {
  const since = (S.turns || []).filter((t) => t.rewindable && t.checkpoint).reverse();
  const pick = el("select", { class: "scope-pick", "aria-label": "Changes since a turn", title: "What changed since a turn of yours began",
    onchange: (e) => { if (e.target.value) openChanges(e.target.value); } },
  el("option", { value: "" }, since.length ? "Since turn…" : "Since turn… (none yet)"),
  since.map((t) => el("option", { value: "since:" + t.number, selected: P.scope === "since:" + t.number }, `turn ${t.number} · ${oneLine(t.text, 40)}`)));
  pick.disabled = !since.length;
  return pick;
}

// The undo history: each checkpoint with its turn, what that turn asked,
// how many files it changed and when; a click shows the diff since it.
function undoHistory() {
  const cps = S.checkpoints || [];
  const open = P.histOpen || P.scope.startsWith("checkpoint:");
  const hist = el("details", { class: "undo-hist", open },
    el("summary", {}, `Undo history · ${cps.length}`),
    cps.length
      ? el("div", { class: "hist-list" }, cps.map((c) => el("button", {
        type: "button", class: "hist-row" + (P.scope === "checkpoint:" + c.sha ? " on" : ""), title: c.prompt || "",
        onclick: () => openChanges("checkpoint:" + c.sha),
      },
      el("span", { class: "hist-turn" }, c.turn ? `turn ${c.turn}` : "earlier"),
      el("span", { class: "hist-prompt" }, oneLine(c.prompt, 70) || "(no prompt kept)"),
      el("span", { class: "hist-n" }, `${c.files.length} file${c.files.length === 1 ? "" : "s"}`),
      el("span", { class: "hist-at" }, c.at ? ago(Number(c.at)) : ""))))
      : el("div", { class: "empty pad" }, "No checkpoints yet: a build turn that changes files takes one."));
  hist.addEventListener("toggle", () => { P.histOpen = hist.open; });
  return hist;
}

const STATUS_MARK = { added: "A", modified: "M", deleted: "D", renamed: "R", untracked: "?" };

function drawChangesView(v) {
  P.changes = v;
  if (v.scope) P.scope = v.scope;
  const seg = el("div", { class: "seg" },
    el("button", { type: "button", class: "seg-btn" + (P.scope === "turn" ? " on-plain" : ""), onclick: () => openChanges("turn") }, "Last build turn"),
    el("button", { type: "button", class: "seg-btn" + (P.scope === "uncommitted" ? " on-plain" : ""), onclick: () => openChanges("uncommitted") }, "Uncommitted"),
    sincePicker());
  const body = el("div", { class: "sheet-body" });
  body.append(undoHistory());
  const files = v.files || [];
  if (v.error) body.append(el("div", { class: "dialog-body muted" }, v.error));
  else if (!files.length) body.append(el("div", { class: "dialog-body muted" }, P.scope === "turn" ? "The last build turn changed nothing that's still changed." : P.scope === "uncommitted" ? "Nothing uncommitted." : "Nothing changed since then that's still changed."));
  else {
    if (P.pick >= files.length) P.pick = files.length - 1;
    const list = el("div", { class: "filelist" }, files.map((f, i) =>
      el("button", { type: "button", class: "fileitem" + (i === P.pick ? " on" : ""), title: f.path, onclick: () => { P.pick = i; drawChangesView(P.changes); } },
        el("span", { class: "st" }, STATUS_MARK[f.status] || "·"),
        el("span", { class: "p" }, cutPath(f.path)),
        f.binary ? el("span", { class: "n muted" }, "bin") : el("span", { class: "n" }, el("span", { class: "plus" }, "+" + f.added), " ", el("span", { class: "minus" }, "−" + f.removed)))));
    if (v.more) list.append(el("div", { class: "empty pad" }, `and ${v.more} more`));
    const f = files[P.pick];
    const pane = el("div", { class: "diffpane" });
    pane.append(el("div", { class: "hunk-head" },
      el("span", {}, f.path + " · " + f.status),
      el("button", { type: "button", class: "btn btn-sm btn-no", title: "Put the whole file back as it was",
        onclick: () => confirmDialog("Put this file back?", `${f.path} goes back to how it was ${scopeWhen()}. /undo can reverse it while a model is connected.`, "Put it back", true,
          () => call("revert", { base: v.base, path: f.path, hunk: null })) }, "Revert file")));
    if (f.diff) {
      (f.diff.hunks || []).forEach((h, i) => {
        const one = { ...f.diff, hunks: [h], elided: 0 };
        pane.append(el("div", { class: "hunk-head" },
          el("span", {}, `change ${i + 1} of ${f.diff.hunks.length}`),
          f.hunks_revertable ? el("button", { type: "button", class: "btn btn-sm", onclick: () => call("revert", { base: v.base, path: f.path, hunk: i }) }, "Put back this change") : null));
        const d = diffView(one);
        d.querySelector(".diff-head").remove();
        pane.append(d);
      });
    } else if (f.text) {
      pane.append(el("pre", { class: "rawdiff" }, f.text));
    } else {
      pane.append(el("div", { class: "muted" }, f.binary ? "A binary file: no line view." : "No line changes to show."));
    }
    body.append(el("div", { class: "split2" }, list, pane));
  }
  const total = files.reduce((a, f) => [a[0] + (f.added || 0), a[1] + (f.removed || 0)], [0, 0]);
  const sheet = el("div", { class: "sheet", role: "dialog", "aria-label": "Changes" },
    sheetHead("Changes", files.length ? `${files.length} file${files.length === 1 ? "" : "s"} · +${total[0]} −${total[1]}` : "", seg),
    body,
    el("div", { class: "sheet-foot" },
      el("span", { class: "sheet-sub" }, scopeSaid()),
      el("span", { class: "sheet-fill" }),
      el("button", { type: "button", class: "btn btn-yes", onclick: () => { closeSheet(); openCommit(); } }, "Commit…")));
  showSheet("changes", sheet);
}

// ── Commit ────────────────────────────────────────────────────────────────

function openCommit() {
  if (S.busy) { toast("Wait for the turn to finish before committing."); return; }
  call("commit_open");
}

function drawCommit(v) {
  const c = P.commit;
  const chosen = () => c.files.filter((f) => c.chosen.has(f.path)).map((f) => f.path);
  // While a commit is out or held, the files and message are the ones the
  // secret check read: they can't change under "Commit anyway".
  const locked = c.committing || !!c.held;
  const msg = el("textarea", { class: "commit-msg", placeholder: c.drafting ? "Drafting a message…" : "The commit message", "aria-label": "Commit message", disabled: locked || null });
  msg.value = c.message || "";
  msg.addEventListener("input", () => { c.message = msg.value; });
  const receiptBox = el("input", { type: "checkbox" });
  receiptBox.checked = c.receipts;
  receiptBox.disabled = locked;
  receiptBox.addEventListener("change", () => { c.receipts = receiptBox.checked; });
  const list = el("div", { class: "filelist" }, c.files.map((f) => {
    const box = el("input", { type: "checkbox", "aria-label": f.path, disabled: locked || null });
    box.checked = c.chosen.has(f.path);
    box.addEventListener("change", () => { if (box.checked) c.chosen.add(f.path); else c.chosen.delete(f.path); });
    return el("label", { class: "fileitem", title: f.path }, box,
      el("span", { class: "st" }, STATUS_MARK[f.status] || "·"),
      el("span", { class: "p" }, cutPath(f.path)),
      f.binary ? null : el("span", { class: "n" }, el("span", { class: "plus" }, "+" + f.added), " ", el("span", { class: "minus" }, "−" + f.removed)));
  }));
  // The pre-commit secret check (0.80.0) held it: the TUI's words, from
  // ryter-app, with "Commit anyway" and "Back".
  const hw = (S.wording && S.wording.commit_held) || { note: "", anyway: "Commit anyway", back: "Back" };
  // "Commit anyway" sends exactly the commit the check held (its files,
  // message and receipt), never what the sheet shows by then.
  const send = (anyway) => {
    const sent = anyway && c.held ? c.held.sent : { paths: chosen(), message: c.message, receipt: c.receipts };
    if (!sent.paths.length) { toast("Choose at least one file."); return; }
    if (!sent.message || !sent.message.trim()) { toast("Write a message first, or draft one."); return; }
    c.committing = true; c.held = null; c.sent = sent; drawCommit();
    call("commit", { paths: sent.paths, message: sent.message, receipt: sent.receipt, anyway });
  };
  const held = c.held ? el("div", { class: "commit-held", role: "alert" },
    el("div", { class: "commit-held-head" }, c.held.head),
    el("ul", { class: "commit-held-rows" }, c.held.rows.map((r) => el("li", {}, r))),
    hw.note ? el("div", { class: "muted" }, hw.note) : null,
    el("div", { class: "row" },
      el("button", { type: "button", class: "btn btn-sm", onclick: () => { c.held = null; drawCommit(); } }, hw.back),
      el("button", { type: "button", class: "btn btn-sm btn-no", onclick: () => send(true) }, hw.anyway))) : null;
  const right = el("div", { class: "diffpane" },
    msg,
    el("label", { class: "check-row" }, receiptBox, el("span", {}, "Add the receipt to the message")),
    el("div", { class: "receipt-line receipt-preview" }, "Ryter: " + c.receipt),
    held,
    c.error ? el("div", { class: "sys err" }, c.error) : null);
  const draft = el("button", { type: "button", class: "btn", disabled: c.drafting || locked || null, onclick: () => {
    const paths = chosen();
    if (!paths.length) { toast("Choose at least one file."); return; }
    c.drafting = true; c.error = null; drawCommit();
    call("draft_commit", { paths });
  } }, c.drafting ? "Drafting…" : "Draft a message");
  const go = el("button", { type: "button", class: "btn btn-yes", disabled: (c.committing || c.held) ? true : null, onclick: () => send(false) },
    c.committing ? "Committing…" : `Commit ${chosen().length} file${chosen().length === 1 ? "" : "s"}`);
  showSheet("commit", el("div", { class: "sheet", role: "dialog", "aria-label": "Commit" },
    sheetHead("Commit", `${c.files.length} file${c.files.length === 1 ? "" : "s"} changed since the last commit`),
    el("div", { class: "sheet-body" }, el("div", { class: "split2" }, list, right)),
    el("div", { class: "sheet-foot" }, el("span", { class: "sheet-fill" }), draft, go)));
}

// ── Context ───────────────────────────────────────────────────────────────

function openContext() {
  P.wantContext = true;
  call("context");
}

function drawContextSheet(ev) {
  const rows = (ev.breakdown || []).slice().sort((a, b) => b[1] - a[1]);
  // What the system prompt holds, part by part, as the TUI's /context
  // lists it: a part with a file opens it in a read-only viewer.
  const parts = ev.parts || [];
  const head = (S.wording && S.wording.context_parts_head) || "what the prompt holds";
  const partRows = parts.length ? el("div", { class: "ctx-parts" },
    el("div", { class: "ctx-parts-head" }, head[0].toUpperCase() + head.slice(1)),
    el("div", { class: "ctx-rows ctx-rows3" },
      parts.flatMap((p) => [
        el("span", {}, p.name),
        p.file
          ? el("button", { type: "button", class: "linkish ctx-file", title: p.file, onclick: () => call("prompt_file", { file: p.file }) }, p.where || p.path || p.file)
          : el("span", { class: "v left" }, p.where || ""),
        el("span", { class: "v" }, "~" + kTokens(p.tokens)),
      ]))) : null;
  showSheet("context", el("div", { class: "sheet narrow", role: "dialog", "aria-label": "Context" },
    sheetHead("Context", `${kTokens(ev.tokens)} of ${kTokens(ev.window)}${ev.window_assumed ? " (assumed: the model's list didn't say)" : ""} · ${ev.pct}%`),
    el("div", { class: "sheet-body" },
      el("div", { class: "ctx-rows" },
        el("span", {}, "Messages"), el("span", { class: "v" }, ev.messages),
        rows.flatMap(([k, v]) => [el("span", {}, k), el("span", { class: "v" }, "~" + kTokens(v))])),
      partRows,
      // How many paths .ryterignore leaves out, as the TUI's /context says it.
      ev.ignored ? el("div", { class: "muted small" }, ev.ignored) : null,
      // The session's last cache miss and why (0.75.0), in the words of
      // the TUI's /context and `ryter spend`.
      ev.cache_miss ? el("div", { class: "muted small ctx-miss" }, ev.cache_miss) : null),
    el("div", { class: "sheet-foot" },
      el("span", { class: "sheet-sub" }, "Compacting keeps what was said and drops the bulk of old tool output."),
      el("span", { class: "sheet-fill" }),
      // The TUI's /context points to /models for the same thing.
      ev.window_assumed ? el("button", { type: "button", class: "btn", title: "Set this model's window in Settings > Models", onclick: () => { closeSheet(); openSettings("models"); } }, "Set the window") : null,
      el("button", { type: "button", class: "btn", disabled: S.busy || null, onclick: () => { closeSheet(); call("compact"); } }, "Compact now"))));
}

// ── Spend ─────────────────────────────────────────────────────────────────

// The Spend sheet (0.75.0): what this session spent, grouped the ways the
// TUI's /spend and `ryter spend --json` group it, from the same shared view
// and in the same words. A review only: it says what was spent, how fast
// and how well the cache held, and nothing else.
function openSpend() {
  P.wantSpend = true;
  P.spendExported = null;
  call("spend");
}

function spendTable(cols, g) {
  const head = el("tr", {}, el("th", {}, ""), cols.map((c) => el("th", {}, c)));
  const line = (r, sub) => el("tr", { class: sub ? "sub" : null },
    el("td", { class: "name", title: r.name }, sub ? "└ " + r.name : r.name),
    r.cells.map((c) => el("td", {}, c)));
  const body = [];
  for (const r of g.rows) {
    body.push(line(r, false));
    for (const s of r.sub || []) body.push(line(s, true));
  }
  return el("table", { class: "spend-table" }, el("thead", {}, head), el("tbody", {}, body));
}

// Where an open Spend sheet is: how far its body is scrolled and which of
// its controls has focus. A call's spend redraws the sheet while a turn
// runs, and the redraw puts both back, so a long table read mid-turn
// stays where it was.
function spendPlace() {
  if (P.open !== "spend") return null;
  const o = $("overlay");
  const body = o.querySelector(".spend-body");
  const f = document.activeElement;
  return {
    top: body ? body.scrollTop : 0,
    left: body ? body.scrollLeft : 0,
    focus: f && o.contains(f) && f.dataset ? f.dataset.place || null : null,
  };
}

function restoreSpendPlace(place) {
  if (!place) return;
  const o = $("overlay");
  const body = o.querySelector(".spend-body");
  if (body) { body.scrollTop = place.top; body.scrollLeft = place.left; }
  if (place.focus) {
    const f = [...o.querySelectorAll("[data-place]")].find((x) => x.dataset.place === place.focus);
    if (f) f.focus({ preventScroll: true });
  }
}

function drawSpendSheet(v, newTab) {
  if (v.error) {
    showSheet("spend", el("div", { class: "sheet narrow", role: "dialog", "aria-label": "Spend" },
      sheetHead("Spend"),
      el("div", { class: "dialog-body muted" }, "Can't read this session's spend: " + v.error)));
    return;
  }
  const groupings = v.groupings || [];
  if (!groupings.some((g) => g.key === P.spendKey)) P.spendKey = "mode";
  const g = groupings.find((x) => x.key === P.spendKey) || { rows: [] };
  const tabs = el("div", { class: "seg spend-tabs", role: "tablist", "aria-label": "Group by" },
    groupings.map((x) => el("button", {
      type: "button", role: "tab", class: "seg-btn" + (x.key === P.spendKey ? " on-plain" : ""), "data-place": "tab:" + x.key,
      "aria-selected": x.key === P.spendKey ? "true" : "false",
      onclick: () => { P.spendKey = x.key; drawSpendSheet(v, true); },
    }, x.title.replace(/^by /, ""))));
  const body = el("div", { class: "sheet-body pad-body spend-body" },
    v.line ? el("div", { class: "spend-line" }, v.line) : null,
    v.miss ? el("div", { class: "muted small" }, v.miss) : null,
    v.unpriced ? el("div", { class: "muted small" }, v.unpriced) : null,
    tabs,
    g.rows.length ? spendTable(v.columns || [], g) : el("div", { class: "muted spend-none" }, v.nothing),
    v.estimated ? el("div", { class: "muted small" }, v.estimate_note) : null);
  const ex = P.spendExported;
  const where = ex && ex.path
    ? [el("span", { class: "sheet-sub spend-where", title: ex.path }, "wrote " + ex.path),
      el("button", { type: "button", class: "btn btn-sm", "data-place": "copy", onclick: () => copyText(ex.path) }, "Copy")]
    : ex && ex.error ? [el("span", { class: "sheet-sub" }, ex.error)]
    : [el("span", { class: "sheet-sub" }, "CSV of every grouping, to ~/.ryter/exports")];
  // A tab picked starts its table at the top; a call's redraw keeps it.
  const place = spendPlace();
  if (place && newTab) { place.top = 0; place.left = 0; }
  showSheet("spend", el("div", { class: "sheet", role: "dialog", "aria-label": "Spend" },
    sheetHead("Spend", `${v.total} · ${v.calls} call${v.calls === 1 ? "" : "s"}`),
    body,
    el("div", { class: "sheet-foot" }, ...where, el("span", { class: "sheet-fill" }),
      el("button", { type: "button", class: "btn", "data-place": "export", disabled: v.calls ? null : true, onclick: () => call("spend_export") }, "Export CSV"))));
  restoreSpendPlace(place);
}

// A file the prompt holds, opened from the Context sheet: read only, as the
// TUI's /context opens it. The session reads only a file the last context
// event named.
function drawPromptFile(v) {
  const title = (S.wording && S.wording.prompt_file_title) || "prompt file";
  const body = el("div", { class: "sheet-body" });
  if (v.error) body.append(el("div", { class: "dialog-body muted" }, "Can't show it: " + v.error));
  else body.append(el("pre", { class: "saved-out" }, v.text || "(empty)"));
  showSheet("prompt_file", el("div", { class: "sheet", role: "dialog", "aria-label": title },
    sheetHead(title[0].toUpperCase() + title.slice(1), v.path || v.file || ""),
    body,
    el("div", { class: "sheet-foot" },
      el("span", { class: "sheet-sub", title: v.file || "" }, (S.wording && S.wording.prompt_file_note) || "Read only."),
      el("span", { class: "sheet-fill" }),
      v.error || !v.file ? null : el("button", { type: "button", class: "btn", title: "Open it in your editor ($VISUAL), or with the system's opener",
        onclick: () => call("open_in_editor", { path: v.file, line: null }) }, "Open in editor"),
      el("button", { type: "button", class: "btn", onclick: openContext }, "Back to Context"))));
}

// ── a file a reply or a tool row names ────────────────────────────────────

// The read-only viewer: the file's text, highlighted by the TUI's
// highlighter, the named line marked and scrolled to; "Open in editor"
// hands it to $VISUAL (an editor with a window of its own) or the system's
// opener. What it may open is ryter-app's open check, as the TUI's.
function drawFileView(v) {
  const body = el("div", { class: "sheet-body" });
  let mark = null;
  if (v.error) body.append(el("div", { class: "dialog-body muted" }, v.error));
  else {
    const rows = v.rows || [];
    const width = String(rows.length).length;
    const lines = rows.map((row, i) => {
      const n = i + 1;
      const line = el("div", { class: "fv-line" + (n === v.line ? " on" : "") },
        el("span", { class: "ln" }, String(n).padStart(width, " ")),
        el("span", { class: "fv-text" }, row.map(([text, slot]) => (slot === "code" ? text : el("span", { class: "syn-" + slot }, text)))));
      if (n === v.line) mark = line;
      return line;
    });
    body.append(el("div", { class: "file-view" }, lines));
    if (v.cut) body.append(el("div", { class: "muted small fv-cut" }, "Only the start of the file is shown (512 KB or 20,000 lines)."));
    if (v.skipped) body.prepend(el("div", { class: "muted small fv-cut" }, "Too long to colour: shown plain."));
  }
  const sub = v.error ? "" : (v.lang ? v.lang + " · " : "") + `${(v.rows || []).length} lines`;
  showSheet("file_view", el("div", { class: "sheet", role: "dialog", "aria-label": "View " + (v.path || "") },
    sheetHead(v.path || "file", sub),
    body,
    el("div", { class: "sheet-foot" },
      el("span", { class: "sheet-sub", title: v.real || "" }, "Read only."),
      el("span", { class: "sheet-fill" }),
      v.error ? null : el("button", { type: "button", class: "btn", title: "Open it in your editor ($VISUAL), or with the system's opener",
        onclick: () => call("open_in_editor", { path: v.path, line: v.line || null }) }, "Open in editor"))));
  if (mark) mark.scrollIntoView({ block: "center" });
}

// ── the command palette ───────────────────────────────────────────────────

// The TUI's commands, by name, each doing in the window what it does there.
// Those whose panel isn't in the window yet say so and point to the TUI.
function commands() {
  const tui = (why) => Object.assign(
    () => toast(why + " is in the TUI for now: run `ryter` in this project. Both use the same ~/.ryter."),
    { tui: true });
  return [
    ["Session", "new", "Start a fresh session", "Ctrl+N", () => $("new-session").click()],
    ["Session", "sessions", "Browse and resume sessions (the list on the left)", null, () => { const f = document.querySelector(".sess"); if (f) f.focus(); }],
    ["Session", "rename", "Set the session title", null, renameSession],
    ["Session", "delete", "Delete this session", null, () => {
      const row = (S.sessionRows || []).find((r) => r.id === S.sessionId);
      if (!row) { toast("This session has no messages yet: nothing to delete."); return; }
      sessionMenu(row, $("session-title"));
    }],
    ["Session", "open", "Open another project, in a new window", null, openProjectSheet],
    ["Session", "undo", "Put back what the last build turn changed", null, () => call("undo")],
    ["Session", "redo", "Reverse the last /undo", null, () => call("redo")],
    ["Session", "rewind", "Go back to before one of your messages: conversation, files or both", null, openRewind],
    ["Session", "fork", "A new session with this conversation; this one stays as it is", null, () => forkSession(null)],
    ["Session", "export", "Save this session as Markdown or JSON in ~/.ryter/exports", null, (rest) => (rest ? call("export", { format: rest }) : exportSession(null))],
    ["Session", "changes", "What changed, file by file, with diffs; put back a file or one change", null, () => openChanges()],
    ["Session", "commit", "Commit your changes with a drafted message and a receipt", null, openCommit],
    ["Session", "cancel", "Stop the in-flight turn", "Esc", () => call("stop")],
    // `/attach <path>` reads a file from the project; `/attach` alone opens
    // the file dialog. Pasting or dropping one does the same.
    ["Session", "attach", "Attach an image or PDF to the next message", null, (rest) => (rest ? call("attach_path", { path: rest }) : call("choose_files"))],
    ["Session", "stop", "Stop the product Ryter started", null, () => call("stop_product")],
    ["Session", "storage", "What sessions and checkpoints take up, and a cleanup", null, () => openSettings("storage")],
    ["Modes", "plan", "Plan mode: read and propose, change nothing", "Tab", () => setMode("plan", false)],
    ["Modes", "build", "Build mode: make changes in your files", "Tab", () => setMode("build", false)],
    ["Modes", "auto", "Auto mode: plan and build on its own", "Tab", () => setMode("plan", true)],
    // `/model <id>` sets every mode to it, as the TUI's: the rest of the
    // line whole, so an id with spaces in it is one id. `/models` alone
    // opens Settings > Models.
    ["Model", "models", "One model for every mode, or one each; reasoning. /model <id> sets the model", null, (rest) => (rest ? call("set_model", { connection: S.connection, model: rest }) : openSettings("models"))],
    ["Model", "provider", "Switch or add a connection, set API keys", null, () => openSettings("connections")],
    // `/effort <level> [session]` sets it as typed; `/effort` alone opens
    // the effort chip's menu (0.77.0).
    ["Model", "effort", "Reasoning effort for the next message, or the session", null, (rest) => (rest ? call("effort", { args: rest }) : $("effort-chip").click())],
    ["Model", "benchmark", "Tasks solved per dollar on the models you pick", null, () => openSettings("benchmark")],
    ["Context", "context", "Window use and what fills it", null, openContext],
    ["Context", "spend", "Spend by mode, connection, model, tool, turn and day; speed and cache hits", null, openSpend],
    ["Context", "btw", (S.wording && S.wording.btw && S.wording.btw.summary) || "Ask a side question on this conversation", null, openBtw],
    ["Context", "compact", (S.wording && S.wording.compact) || "Keep recent turns, extract the rest", null, () => call("compact")],
    ["Config", "tools", "How build mode asks this session: ask, always, yolo", null, () => toolsMenu($("tools-mode"))],
    ["Config", "settings", "Rounds, sandbox, inbound MCP, web, updates", null, () => openSettings("session")],
    ["Config", "theme", "The window's theme: dark, light, or the system's", null, () => openSettings("appearance")],
    ["Config", "permissions", "Durable allow/ask/deny rules", null, () => openSettings("permissions")],
    ["Extensions", "mcp", "MCP servers, inbound, client tokens", null, () => openSettings("mcp")],
    ["Extensions", "skills", "Skills and your commands", null, () => openSettings("skills")],
    // `/rules <what to remember>` gives it to the model with the rules
    // skill, as in the TUI; `/rules` alone opens the rules.
    ["Extensions", "rules", "Your rules for every project and this one", null, (rest) => (rest ? call("send", { text: "/rules " + rest }) : openSettings("rules"))],
    ["Extensions", "hooks", "Lifecycle hooks", null, () => openSettings("hooks")],
    ["Help", "doctor", "Environment, keys, sandbox and provider checks", null, () => { openSettings("doctor"); act({ do: "doctor" }); }],
    ["Help", "update", "Install a newer release of Ryter now, as ryter update does", null, () => { if (updateNow()) toast("Checking for a newer release…"); }],
    ["Help", "help", "Keys and commands", null, showHelp],
  ].map(([group, name, desc, key, run]) => ({ group, name, desc, key, run, tui: !!run.tui }));
}

// The TUI's aliases for the commands the window has.
const ALIASES = { "?": "help", budget: "spend", resume: "sessions", cleanup: "storage", model: "models", providers: "provider", connections: "provider", bench: "benchmark", diff: "changes" };

// Your commands and user-invocable skills, as the palette lists them: the
// rows the TUI's palette has (ryter-app's slash::entries), each sent to the
// session as "/name args". Then the prompts of the MCP servers that are up
// (slash::mcp_entries, 0.79.0): `/mcp__github__review 12` is sent the same
// way, and the session gets its text from the server.
function userCommands() {
  return (S.slash || []).map((e) => ({
    group: e.kind === "skill" ? "Skills" : e.kind === "mcp prompt" ? "MCP prompts" : "Your commands",
    name: e.name,
    desc: (e.description || "") + (e.arguments ? (e.description ? " · " : "") + e.arguments : "") + (e.shadowed ? " (shadowed)" : ""),
    key: null,
    user: true,
    run: (args) => runSlash("/" + e.name + (args ? " " + args : "")),
  }));
}

// A slash line, typed or picked. The window's own command runs here; any
// other command name goes to the session, which reads it as the TUI does
// (ryter-app's slash): your command or skill is sent and shown, a removed
// or unknown one is said. False for a line that is no command
// (`/etc/hosts is wrong`), which is a message.
function runSlash(text) {
  const m = text.match(/^\/(\S+)\s*([\s\S]*)$/);
  if (!m) return false;
  const word = m[1].toLowerCase(), rest = m[2].trim();
  if (!/^[a-z][a-z0-9_-]*$/.test(word) && word !== "?") return false;
  const name = ALIASES[word] || word;
  const own = commands().find((c) => c.name === name);
  if (own) { own.run(rest); return true; }
  call("send", { text });
  return true;
}

// /btw: a side question on the conversation, answered by the mode's own
// model with read tools only, as the TUI's card. The answer is shown here
// and never enters the conversation. Between turns only: while one runs, a
// line steers it. Closing the popover while the question is out stops it.
function openBtw(rest) {
  const w = (S.wording && S.wording.btw) || {};
  if (S.busy) { toast(w.busy || "/btw is asked between turns."); return; }
  const input = el("input", { type: "text", placeholder: "A side question on this conversation", "aria-label": "Side question" });
  input.value = rest || "";
  const out = el("div", { class: "btw-answer" });
  const foot = el("div", { class: "card-note btw-foot" });
  const askBtn = el("button", { type: "button", class: "btn btn-yes" }, "Ask");
  const ask = () => {
    const q = input.value.trim();
    if (!q) { toast(w.empty || "/btw needs a question"); return; }
    if (S.busy) { toast(w.busy || "/btw is asked between turns."); return; }
    if (P.btw && P.btw.question) return;
    P.btw.question = q;
    askBtn.disabled = true;
    input.disabled = true;
    out.replaceChildren();
    foot.textContent = "";
    call("btw", { question: q });
  };
  P.btw = {
    question: null,
    wait: (line) => { foot.textContent = line; },
    show: (ev) => {
      P.btw.question = null;
      askBtn.disabled = false;
      input.disabled = false;
      out.replaceChildren(ev.answer ? markdown(ev.answer) : el("div", { class: "card-note err" }, "No answer: " + (ev.error || "the model said nothing")));
      if (ev.answer && ev.error) out.append(el("div", { class: "card-note" }, "(" + ev.error + ")"));
      foot.textContent = ev.footer || "";
      input.select();
    },
  };
  P.onClose = () => {
    if (P.btw && P.btw.question) call("btw_stop");
    P.btw = null;
  };
  askBtn.addEventListener("click", ask);
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !composing(e) && !e.repeat) { e.preventDefault(); ask(); }
  });
  showSheet("btw", el("div", { class: "sheet narrow", role: "dialog", "aria-label": "Side question" },
    sheetHead("btw", "a side question · not in the conversation"),
    el("div", { class: "dialog-body" },
      el("div", { class: "btw-ask" }, input, askBtn),
      out, foot)));
  input.focus();
  if (input.value.trim()) ask();
}

// A side question's events: the line while it is out, then its answer.
function btwEvent(ev) {
  if (!P.btw || P.btw.question !== ev.question) return;
  if (ev.kind === "btw_waiting") P.btw.wait(ev.line || "");
  else P.btw.show(ev);
}

function showHelp() {
  const keys = [
    ["Enter", "send (Shift+Enter: a new line); while a turn runs, steer it"], ["Alt+Enter", "while a turn runs: send when it is done (Queue); × on a queued message takes it off"], ["Tab", "plan → build → auto, with the box empty"],
    ["Esc", "close a panel; drop the newest queued message, one per press; then stop the turn"], ["Ctrl+K", "every command"], ["Ctrl+N", "a new session"],
    ["Ctrl+V", "paste an image into the message (or drop a file on the window; /attach)"], ["Backspace", "with the box empty, take the last attached file out"],
    ["Enter / Shift+Enter / N", "answer a permission, plan or run card: yes / yes for the session / no"],
  ];
  showSheet("dialog", el("div", { class: "sheet narrow", role: "dialog", "aria-label": "Help" },
    sheetHead("Keys"),
    el("div", { class: "ctx-rows" }, keys.flatMap(([k, v]) => [el("span", { class: "mono" }, k), el("span", { class: "v left" }, v)]))));
}

function openPalette() {
  let all = commands().concat(userCommands());
  let pick = 0;
  const input = el("input", { type: "text", placeholder: "Type a command, then its arguments", "aria-label": "Command" });
  const list = el("div", { class: "pal-list", role: "listbox" });
  let shown = [];
  // What follows the name is the command's arguments: `tidy src/a.rs`.
  const typed = () => {
    const raw = input.value.trim().replace(/^\//, "");
    const word = raw.split(/\s+/)[0] || "";
    return { q: word.toLowerCase(), args: raw.slice(word.length).trim() };
  };
  const draw = () => {
    const { q, args } = typed();
    shown = all.filter((c) => !q || c.name.toLowerCase().includes(q) || (!args && c.desc.toLowerCase().includes(q)));
    if (pick >= shown.length) pick = Math.max(0, shown.length - 1);
    list.replaceChildren();
    let group = null;
    shown.forEach((c, i) => {
      if (c.group !== group && !q) { group = c.group; list.append(el("div", { class: "pal-group" }, group)); }
      list.append(el("button", { type: "button", role: "option", class: "pal-item" + (c.tui ? " tui" : "") + (i === pick ? " on" : ""), title: c.tui ? "In the TUI for now" : null, onmousemove: () => { if (pick !== i) { pick = i; draw(); } }, onclick: () => run(c) },
        el("span", { class: "n" }, "/" + c.name), el("span", { class: "d" }, c.desc), c.key ? el("span", { class: "k" }, c.key) : null));
    });
    const on = list.querySelector(".pal-item.on");
    if (on) on.scrollIntoView({ block: "nearest" });
  };
  const run = (c) => { const { args } = typed(); closeSheet(); c.run(args); };
  // No row matches: the line goes to the session all the same, so a removed
  // name (`review`) gets its hint and a stray one is said to be unknown, as
  // in the message box and the TUI. A line that is no command is a message.
  const runTyped = () => {
    const raw = input.value.trim().replace(/^\//, "");
    if (!raw) return;
    closeSheet();
    const text = "/" + raw;
    if (runSlash(text)) return;
    call("send", { text });
  };
  // The list again when your commands come back from the session.
  P.redrawPalette = () => { all = commands().concat(userCommands()); draw(); };
  call("slash_list");
  input.addEventListener("input", () => { pick = 0; draw(); });
  input.addEventListener("keydown", (e) => {
    // The IME's own keys (its candidates, its Enter) are not the list's.
    if (composing(e)) return;
    if (e.key === "ArrowDown") { e.preventDefault(); pick = Math.min(shown.length - 1, pick + 1); draw(); }
    else if (e.key === "ArrowUp") { e.preventDefault(); pick = Math.max(0, pick - 1); draw(); }
    else if (e.key === "Enter") { e.preventDefault(); if (shown[pick]) run(shown[pick]); else runTyped(); }
  });
  showSheet("palette", el("div", { class: "sheet palette", role: "dialog", "aria-label": "Commands" }, input, list));
  draw();
  setTimeout(() => input.focus(), 10);
}

// ── wiring ────────────────────────────────────────────────────────────────

$("palette-btn").addEventListener("click", openPalette);
$("changes-btn").addEventListener("click", () => openChanges());
$("rail-review").addEventListener("click", () => openChanges());
$("rail-commit").addEventListener("click", openCommit);
$("rail-context").addEventListener("click", openContext);
$("spend").addEventListener("click", openSpend);
$("tools-mode").addEventListener("click", (e) => toolsMenu(e.currentTarget));
$("product-stop").addEventListener("click", () => call("stop_product"));

document.addEventListener("keydown", (e) => {
  // The chooser has no session: no palette.
  if ($("app").classList.contains("choosing")) return;
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") { e.preventDefault(); if (P.open === "palette") closeSheet(); else openPalette(); return; }
  if (e.key === "Escape" && P.open) { e.preventDefault(); e.stopImmediatePropagation(); closeSheet(); }
  // `/` in an empty box opens the palette, as typing a command in the TUI.
  if (e.key === "/" && document.activeElement === $("input") && !$("input").value && !P.open) { e.preventDefault(); openPalette(); }
}, true);

// Closing with a product Ryter started still running: stop it, leave it,
// or stay. The TUI asks the same before it quits.
listen("confirm_close", () => {
  const win = tauri.window.getCurrentWindow();
  const leave = () => { closeSheet(); win.destroy(); };
  showSheet("dialog", el("div", { class: "sheet narrow", role: "dialog", "aria-label": "Close Ryter?" },
    sheetHead("The project is still running"),
    el("div", { class: "dialog-body" }, "Ryter started it" + (P.product && P.product.address ? " at " + P.product.address : "") + ". Stop it with the project's own stop command before closing, or leave it running? A later session can still stop it."),
    el("div", { class: "sheet-foot" }, el("span", { class: "sheet-fill" }),
      el("button", { type: "button", class: "btn", onclick: closeSheet }, "Cancel"),
      el("button", { type: "button", class: "btn", onclick: leave }, "Leave it running"),
      el("button", { type: "button", class: "btn btn-yes", onclick: () => { call("stop_product"); setTimeout(leave, 1500); } }, "Stop it and close"))));
});
listen("changes_view", (e) => drawChangesView(e.payload));
listen("saved_output", (e) => drawSavedOutput(e.payload));
listen("prompt_file", (e) => drawPromptFile(e.payload));
listen("spend_view", (e) => {
  P.spend = e.payload;
  if (P.wantSpend || P.open === "spend") { P.wantSpend = false; drawSpendSheet(e.payload); }
});
listen("spend_exported", (e) => {
  P.spendExported = e.payload;
  if (P.open === "spend" && P.spend) drawSpendSheet(P.spend);
});
listen("file_view", (e) => {
  if (e.payload.target !== fileViewWanted) return;
  drawFileView(e.payload);
});
listen("commit_view", (e) => {
  const v = e.payload;
  if (!v.files.length) { toast("Nothing to commit: the files match the last commit."); return; }
  P.commit = { files: v.files, chosen: new Set(v.files.map((f) => f.path)), receipts: v.receipts, receipt: v.receipt, message: "", drafting: true, committing: false, error: null, held: null };
  drawCommit();
  call("draft_commit", { paths: v.files.map((f) => f.path) });
});
listen("agent", (e) => {
  const ev = e.payload;
  switch (ev.kind) {
    case "product": showProduct(ev); break;
    case "commit_draft":
      if (P.commit) {
        P.commit.drafting = false;
        if (ev.message) P.commit.message = ev.message;
        P.commit.error = ev.error ? "Couldn't draft one: " + ev.error : null;
        if (P.open === "commit") drawCommit();
      }
      break;
    // On the open sheet the hold is a question; with the sheet closed
    // (P.commit outlives it) the chat says nothing was committed, as the
    // TUI does.
    case "commit_held":
      if (P.commit) P.commit.committing = false;
      if (P.open === "commit" && P.commit && P.commit.sent) {
        P.commit.held = { head: ev.head || "", rows: ev.rows || [], sent: P.commit.sent };
        drawCommit();
      } else {
        const nothing = (S.wording && S.wording.commit_held && S.wording.commit_held.nothing) || "Nothing was committed.";
        sys([ev.head || ""].concat(ev.rows || [], [nothing]).join("\n"), "err");
      }
      break;
    case "committed":
      if (ev.summary) {
        sys("committed " + ev.summary);
        if (P.open === "commit") closeSheet();
        P.commit = null;
      } else if (P.commit) {
        P.commit.committing = false;
        P.commit.error = "The commit didn't go through: " + (ev.error || "unknown error");
        if (P.open === "commit") drawCommit();
      }
      break;
    case "reverted":
      if (P.open === "changes") { call("changes_view", { scope: P.scope }); call("rewind_lists"); }
      break;
    // The lists the rewind picker and the Changes sheet's scopes are drawn
    // from (app.js keeps them in S).
    // This listener can run before app.js's: the lists are set here too.
    case "turns":
      S.turns = ev.items || [];
      if (P.open === "rewind") drawRewindPicker();
      if (P.open === "changes" && P.changes) drawChangesView(P.changes);
      break;
    case "checkpoints":
      S.checkpoints = ev.items || [];
      if (P.open === "changes" && P.changes) drawChangesView(P.changes);
      break;
    // A call's spend while the Spend sheet is open: its rows again.
    case "spend":
      if (P.open === "spend") call("spend");
      break;
    case "context":
      P.ctx = ev;
      if (P.wantContext) { P.wantContext = false; drawContextSheet(ev); }
      break;
    default: break;
  }
});
