// Choosing a project: the start screen when the window opens outside one
// (the applications menu starts it in the home folder), and "Open project"
// in the palette. A chosen project opens in a window of its own.
"use strict";

const CH = { close: false, input: null };

function chooserBody(close) {
  CH.close = close;
  const input = el("input", { type: "text", placeholder: "~/code/my-project", "aria-label": "Folder", spellcheck: "false" });
  CH.input = input;
  const list = el("div", { class: "proj-list", role: "list" }, el("div", { class: "empty" }, "Looking for your projects…"));
  input.addEventListener("keydown", (e) => { if (e.key === "Enter" && !composing(e)) { e.preventDefault(); openProject(input.value); } });
  invoke("projects").then((v) => {
    const rows = v.projects || [];
    list.replaceChildren(...(rows.length ? rows.map((p) =>
      el("button", { type: "button", class: "proj", title: p.dir, onclick: () => openProject(p.dir) },
        el("span", { class: "proj-name" }, p.name),
        el("span", { class: "proj-path" }, p.display),
        el("span", { class: "proj-meta" }, `${ago(p.updated_ms)} · ${p.sessions} session${p.sessions === 1 ? "" : "s"}`)))
      : [el("div", { class: "empty" }, "No projects yet. Open a folder below to start your first.")]));
  }).catch((e) => list.replaceChildren(el("div", { class: "empty" }, String(e))));
  return el("div", { class: "chooser-body" },
    el("div", { class: "label" }, "Recent projects"),
    list,
    el("div", { class: "label" }, "Open a folder"),
    el("div", { class: "proj-open" },
      input,
      el("button", { type: "button", class: "btn", onclick: () => call("choose_folder") }, "Browse…"),
      el("button", { type: "button", class: "btn btn-yes", onclick: () => openProject(input.value) }, "Open")));
}

function openProject(dir) {
  if (!dir || !dir.trim()) { toast("Give a folder, or choose one with Browse."); return; }
  invoke("open_project", { dir, close: CH.close })
    .then((d) => { if (!CH.close) { closeSheet(); toast("Opening " + d + " in a new window"); } })
    .catch((e) => toast(String(e)));
}

// The start screen: no session, just the projects.
function showChooser() {
  $("app").classList.add("choosing");
  $("project").textContent = "Choose a project";
  $("project").title = "";
  $("banner").hidden = true;
  ensureInner().replaceChildren(
    el("div", { class: "chooser" },
      el("h1", {}, "Open a project"),
      el("div", { class: "chooser-sub" }, "Ryter works in one project folder at a time. Pick up a recent one, or open a folder: each project opens in its own window."),
      chooserBody(true)));
  setTimeout(() => CH.input && CH.input.focus(), 30);
}

// "Open project" from the palette: another project, in a new window.
function openProjectSheet() {
  showSheet("dialog", el("div", { class: "sheet narrow", role: "dialog", "aria-label": "Open a project" },
    sheetHead("Open a project", "in a new window"),
    el("div", { class: "dialog-body" }, chooserBody(false))));
  setTimeout(() => CH.input && CH.input.focus(), 30);
}

listen("folder_chosen", (e) => { if (e.payload) openProject(e.payload); });
