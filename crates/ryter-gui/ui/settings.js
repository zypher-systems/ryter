// The settings sheet: connections and keys, models, the session's settings,
// permissions, hooks, MCP, skills and commands, rules, doctor, storage and
// the window's look. It shows what the session sends ("settings") and asks
// for one change at a time; saving is the session's, through the same calls
// the TUI makes.
"use strict";

const ST = { bug: { transcript: false, folder: "", result: null, saving: false }, ruleDraft: null, updating: false, snap: null, section: "connections", tests: {}, runtimes: {}, doctor: null, storage: null, token: null, file: null, routing: null, bench: { running: false, log: [], seats: new Set(), level: "standard", sandbox: "workspace" } };

function act(change) { return call("settings", { action: change }); }

// Update now: one at a time; the button says it's running until the bridge
// says it ended, and what it did comes as a notice.
// Returns whether it started one.
function updateNow() {
  if (ST.updating) { toast("An update is already running."); return false; }
  ST.updating = true;
  paintUpdate();
  act({ do: "update_now" });
  return true;
}
function updateWords() {
  return ST.updating
    ? ["Updating…", "Checking for a newer release and installing it."]
    : ["Update now", "What ryter update does. Restart Ryter to use a new release."];
}
// The button alone is repainted, so choices not yet saved stay as they are.
function paintUpdate() {
  const b = $("update-now"), n = $("update-now-note");
  const [label, note] = updateWords();
  if (b) { b.disabled = ST.updating; b.textContent = label; }
  if (n) n.textContent = note;
}

// Settings > Permissions with a pattern in the add-rule field, from a
// permission card's "Make this a rule…".
function openRuleDraft(pattern) {
  ST.ruleDraft = pattern;
  openSettings("permissions");
}

function openSettings(section) {
  if (section) ST.section = section;
  act({ do: "get" });
  act({ do: "list_models" });
  // A local runtime: up or not, and what it has loaded (TUI: /provider).
  act({ do: "runtime_states" });
  drawSettings();
}

const SECTIONS = [
  ["connections", "Connections"], ["models", "Models"], ["session", "Session"],
  ["permissions", "Permissions"], ["hooks", "Hooks"], ["mcp", "MCP"],
  ["skills", "Skills & commands"], ["rules", "Rules"], ["doctor", "Doctor"],
  ["storage", "Storage"], ["benchmark", "Benchmark"], ["appearance", "Appearance"],
];

function field(label, input, note) {
  return el("label", { class: "field" }, el("span", { class: "field-label" }, label), input, note ? el("span", { class: "field-note" }, note) : null);
}
function select(options, value, onchange) {
  const s = el("select", { onchange: (e) => onchange(e.target.value) },
    options.map(([v, l]) => el("option", { value: v, selected: String(v) === String(value) ? true : null }, l)));
  return s;
}
function toggle(checked, onchange) {
  const i = el("input", { type: "checkbox", class: "switch" });
  i.checked = !!checked;
  i.addEventListener("change", () => onchange(i.checked));
  return i;
}
function text(value, placeholder, extra) {
  return el("input", { type: "text", value: value || "", placeholder: placeholder || "", ...(extra || {}) });
}
// [ui] session_titles (0.76.0): the row's name, its choices and each
// one's note are ryter-app's, the words the TUI's /settings row shows.
function titlesRow(s, sc) {
  const t = s.session_titles || { row: "session titles", options: [] };
  const noteOf = (v) => (t.options.find((o) => o.value === v) || {}).note || "";
  const note = el("span", { class: "field-note" }, noteOf(sc.session_titles));
  const pick = select(t.options.map((o) => [o.value, o.value]), sc.session_titles, (v) => { sc.session_titles = v; note.textContent = noteOf(v); });
  return el("label", { class: "field" }, el("span", { class: "field-label" }, t.row[0].toUpperCase() + t.row.slice(1)), pick, note);
}
// The prompt cache's rows (0.77.0), as /settings has them: the TTL, and
// keeping it warm, off until it is turned on. Each note is the shared one
// (ryter-app's sidecar_settings), and follows the choice.
function cacheRows(s, sc) {
  const c = s.cache || {};
  const cap = (w) => (w ? w[0].toUpperCase() + w.slice(1) : "");
  const ttlNote = el("span", { class: "field-note" }, (c.ttl_notes || {})[sc.cache_ttl] || "");
  const ttl = select((c.ttls || ["5m", "1h"]).map((t) => [t, t]), sc.cache_ttl || "5m", (v) => { sc.cache_ttl = v; ttlNote.textContent = (c.ttl_notes || {})[v] || ""; });
  const warmNote = el("span", { class: "field-note" }, sc.keep_warm ? c.keep_warm_on : c.keep_warm_off);
  const warm = toggle(sc.keep_warm, (b) => { sc.keep_warm = b; warmNote.textContent = b ? c.keep_warm_on : c.keep_warm_off; });
  return [
    el("label", { class: "field" }, el("span", { class: "field-label" }, cap(c.ttl_row || "cache TTL")), ttl, ttlNote),
    el("label", { class: "field" }, el("span", { class: "field-label" }, cap(c.keep_warm_row || "keep cache warm")), warm, warmNote),
  ];
}
// Desktop notifications (0.78.0), as /settings has them: off until they
// are turned on, and only while the window isn't in front unless that is
// off. The rows' names and notes are ryter-app's (notify), the TUI's words.
function notifyRows(s, sc) {
  const n = s.notify || { row: "notify", levels: ["off", "question", "question+done"], level_notes: {}, unfocused_row: "only when unfocused" };
  const cap = (w) => (w ? w[0].toUpperCase() + w.slice(1) : "");
  const levelNote = el("span", { class: "field-note" }, (n.level_notes || {})[sc.notify] || "");
  const level = select(n.levels.map((l) => [l, l]), sc.notify || "off", (v) => { sc.notify = v; levelNote.textContent = (n.level_notes || {})[v] || ""; });
  const onlyNote = el("span", { class: "field-note" }, sc.notify_unfocused_only ? n.unfocused_on : n.unfocused_off);
  const only = toggle(sc.notify_unfocused_only, (b) => { sc.notify_unfocused_only = b; onlyNote.textContent = b ? n.unfocused_on : n.unfocused_off; });
  return [
    el("label", { class: "field" }, el("span", { class: "field-label" }, cap(n.row)), level, levelNote),
    el("label", { class: "field" }, el("span", { class: "field-label" }, cap(n.unfocused_row)), only, onlyNote),
  ];
}
// Masking secret values (0.80.0), as /settings has it: on unless it is
// turned off. The row's name and notes are ryter-app's (sidecar_settings).
function redactRows(s, sc) {
  const r = s.redact || { row: "mask secret values" };
  const cap = (w) => (w ? w[0].toUpperCase() + w.slice(1) : "");
  const note = el("span", { class: "field-note" }, sc.redact ? r.on : r.off);
  const on = toggle(sc.redact, (b) => { sc.redact = b; note.textContent = b ? r.on : r.off; });
  return [el("label", { class: "field" }, el("span", { class: "field-label" }, cap(r.row)), on, note)];
}
// How much saved output a session keeps (0.80.0), as /settings has it: a
// gigabyte unless it is changed; 0 saves none. The row's name and notes are
// ryter-app's (sidecar_settings).
function savedOutputRow(s, sc) {
  const o = s.saved_output || { row: "saved output (MB)", max: 1048576 };
  const cap = (w) => (w ? w[0].toUpperCase() + w.slice(1) : "");
  const note = el("span", { class: "field-note" }, sc.saved_output_mb > 0 ? o.on : o.off);
  const input = text(String(sc.saved_output_mb), "", { type: "number", min: "0", max: String(o.max), step: "256", onchange: (e) => {
    sc.saved_output_mb = Math.min(o.max, Math.max(0, parseInt(e.target.value || "0", 10)));
    note.textContent = sc.saved_output_mb > 0 ? o.on : o.off;
  } });
  return el("label", { class: "field" }, el("span", { class: "field-label" }, cap(o.row)), input, note);
}
function h(title, sub) { return el("div", { class: "set-h" }, el("h3", {}, title), sub ? el("p", { class: "muted" }, sub) : null); }

function drawSettings() {
  const nav = el("nav", { class: "set-nav" }, SECTIONS.map(([k, label]) =>
    el("button", { type: "button", class: "set-nav-item" + (ST.section === k ? " on" : ""), onclick: () => {
      if (k !== ST.section) ST.ruleDraft = null;
      ST.section = k;
      if (k === "doctor") act({ do: "doctor" });
      if (k === "storage") act({ do: "storage" });
      drawSettings();
    } }, label)));
  const body = el("div", { class: "set-body" });
  const s = ST.snap;
  if (!s && !["appearance"].includes(ST.section)) body.append(el("div", { class: "muted" }, "Reading the settings…"));
  else {
    const draw = DRAW[ST.section];
    try { body.append(...[].concat(draw(s)).filter((x) => x !== null && x !== undefined && x !== false)); } catch (e) { body.append(el("div", { class: "sys err" }, "This part didn't draw: " + e)); }
  }
  const sheet = el("div", { class: "sheet", role: "dialog", "aria-label": "Settings" },
    sheetHead("Settings", "Saved to ~/.ryter, the same files the TUI uses"),
    el("div", { class: "sheet-body set-wrap" }, nav, body));
  showSheet("settings", sheet);
}

function redraw() { if (P.open === "settings") drawSettings(); }

// An MCP server's state, as the engine words it: up, connecting, down.
function mcpChip(st) {
  if (!st) return el("span", { class: "tag" }, "not connected");
  const cls = { up: "good", down: "bad", connecting: "warn" }[st.state] || "";
  return el("span", { class: "tag " + cls, title: st.text }, st.state === "down" ? "down" : st.text);
}
// `2/3 up`, as the TUI's rail says it; null when no server is on.
function mcpSummary(m) {
  const on = Object.entries(m.servers || {}).filter(([, c]) => c.enabled !== false).map(([n]) => n);
  if (!on.length) return null;
  const up = (m.status || []).filter((x) => x.state === "up" && on.includes(x.name)).length;
  return `${up}/${on.length} up`;
}
// The clipboard, or a hidden selection where the webview refuses it.
function copyText(t) {
  const fallback = () => {
    const a = el("textarea", { class: "offscreen", readonly: true, "aria-hidden": "true" });
    a.value = t;
    document.body.append(a);
    a.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch (_) { ok = false; }
    a.remove();
    toast(ok ? "Copied." : "The clipboard didn't answer: select the text and copy it.");
  };
  if (navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(t).then(() => toast("Copied."), fallback);
  else fallback();
}

// Settings > Doctor's log level and bug report, in the words the TUI's
// /settings and /doctor use (ryter-app's diag). Nothing is sent.
function diagParts(s) {
  const g = s.diag, b = ST.bug;
  const folder = text(b.folder, g.default_folder, { "aria-label": "Folder", oninput: (e) => { b.folder = e.target.value; } });
  const r = b.result;
  return [
    h("Log", g.log_note),
    field("Log level", select(g.levels.map((l) => [l, l]), s.sidecar.log_level || "off", (v) => act({ do: "save_settings", sidecar: { log_level: v } })), "Written to " + g.logs),
    h(g.save, g.about),
    el("div", { class: "toggles" },
      field(g.transcript, toggle(b.transcript, (on) => { b.transcript = on; }), g.transcript_note)),
    field("Folder", folder, "Empty: " + g.default_folder),
    el("div", { class: "row" },
      el("button", { type: "button", class: "btn btn-sm", disabled: b.saving || null, onclick: () => {
        b.saving = true; b.result = null; redraw();
        act({ do: "bug_report", transcript: b.transcript, folder: b.folder.trim() });
      } }, b.saving ? "Saving…" : g.save)),
    r ? el("div", { class: r.ok ? "muted" : "sys err" }, (r.ok ? "✓ " : "✗ ") + r.text) : null,
  ];
}

// A company network's CA file and proxy, for every request Ryter makes:
// the TUI's /settings → network rows, saved by the same code. Empty is none
// set; the save checks the file and the address, and Doctor says what's in
// use.
function networkRows(sc) {
  const n = { ca_file: sc.ca_file || "", proxy: sc.proxy || "", no_proxy: sc.no_proxy || "" };
  const save = () => act({ do: "save_settings", sidecar: { ...n } });
  const input = (k, ph) => text(n[k], ph, { oninput: (e) => { n[k] = e.target.value; }, onkeydown: (e) => { if (e.key === "Enter" && !composing(e)) { e.preventDefault(); save(); } } });
  return [
    h("Network", "Empty proxy: HTTPS_PROXY's · none: no proxy. For every request Ryter makes; Doctor shows what's in use."),
    el("div", { class: "grid2" },
      field("CA file", input("ca_file", "~/corp-ca.pem"), "Extra roots to trust (PEM), beside the bundled ones and the system's"),
      field("Proxy", input("proxy", "http://proxy.corp:3128, or none")),
      field("No proxy", input("no_proxy", "localhost, .corp.example"), "Hosts that go direct; replaces NO_PROXY")),
    el("div", { class: "row" },
      el("button", { type: "button", class: "btn btn-sm", onclick: save }, "Save"),
      el("button", { type: "button", class: "btn btn-sm", onclick: () => { ST.doctor = null; openSettings("doctor"); act({ do: "doctor" }); } }, "Check in Doctor")),
  ];
}

const DRAW = {
  connections(s) {
    const rows = s.connections.map((c) => {
      const t = ST.tests[c.name];
      const keyIn = el("input", { type: "password", placeholder: c.has_key ? "Replace the key" : "Paste the API key", autocomplete: "off" });
      const saveKey = () => { const k = keyIn.value; keyIn.value = ""; if (k.trim()) act({ do: "set_key", name: c.name, key: k }); };
      keyIn.addEventListener("keydown", (e) => { if (e.key === "Enter" && !composing(e)) { e.preventDefault(); saveKey(); } });
      return el("div", { class: "conn" + (c.active ? " active" : "") },
        el("div", { class: "conn-top" },
          el("span", { class: "conn-name" }, c.name), el("span", { class: "tag" }, c.kind),
          c.active ? el("span", { class: "tag tag-on" }, "in use") : null,
          el("span", { class: "conn-key " + (c.has_key ? "good" : "warn") }, c.has_key ? "key set" : "no key"),
          el("span", { class: "sheet-fill" }),
          c.active ? null : el("button", { type: "button", class: "btn btn-sm", disabled: !c.has_key || null, onclick: () => act({ do: "use_connection", name: c.name }) }, "Use"),
          el("button", { type: "button", class: "btn btn-sm", onclick: () => { ST.tests[c.name] = { pending: true }; redraw(); act({ do: "test_connection", name: c.name }); } }, "Test"),
          c.openrouter ? el("button", { type: "button", class: "btn btn-sm", title: "Which hosts serve this connection's models", onclick: () => { ST.routing = c.name; ST.section = "routing"; drawSettings(); } }, "Routing…") : null,
          c.removable && !c.active ? el("button", { type: "button", class: "btn btn-sm btn-no", onclick: () => confirmDialog("Remove " + c.name + "?", "It goes from ~/.ryter/connections.toml, with its routing rules. Its key stays where it is.", "Remove", true, () => { act({ do: "remove_connection", name: c.name }); setTimeout(() => openSettings("connections"), 300); }) }, "Remove") : null),
        el("div", { class: "conn-sub muted" }, (c.model || "no default model") + " · " + (c.base_url || "")),
        c.local ? el("div", { class: "conn-sub " + (!ST.runtimes[c.name] ? "muted" : ST.runtimes[c.name].reachable ? "good" : "bad") }, ST.runtimes[c.name] ? ST.runtimes[c.name].line : "asking the runtime…") : null,
        t ? el("div", { class: "conn-sub " + (t.pending ? "muted" : t.ok ? "good" : "bad") }, t.pending ? "testing…" : t.ok ? `answered in ${t.ms} ms · ${t.models} models` : `failed: ${t.error}`) : null,
        el("div", { class: "row" }, keyIn, el("button", { type: "button", class: "btn btn-sm", onclick: saveKey }, "Save key")));
    });
    const add = { name: "", kind: "openai_compat", base_url: "", env_key: "", model: "" };
    const kinds = [["openai_compat", "OpenAI-compatible"], ["openrouter", "OpenRouter"], ["anthropic", "Anthropic"], ["openai", "OpenAI"], ["spacexsi", "SpaceXSI"], ["ollama", "Ollama (local)"], ["lmstudio", "LM Studio (local)"], ["llamacpp", "llama.cpp (local)"]];
    const sp = s.search;
    const spKey = el("input", { type: "password", placeholder: sp.has_key ? "Replace the key" : "Tavily's API key", autocomplete: "off" });
    return [
      h("Connections", "Where Ryter's models come from. Keys are kept in ~/.ryter/keys (0600), or the system keychain on macOS."),
      ...rows,
      h("Add a connection"),
      el("div", { class: "grid2" },
        field("Name", text("", "my-provider", { oninput: (e) => { add.name = e.target.value; } })),
        field("Kind", select(kinds, add.kind, (v) => { add.kind = v; })),
        field("Address", text("", "https://api.example.com/v1", { oninput: (e) => { add.base_url = e.target.value; } }), "Empty: the kind's own"),
        field("Default model", text("", "", { oninput: (e) => { add.model = e.target.value; } })),
        field("Key variable", text("", "MY_PROVIDER_API_KEY", { oninput: (e) => { add.env_key = e.target.value; } }), "Optional: an environment variable that holds the key")),
      el("div", { class: "row" }, el("button", { type: "button", class: "btn btn-yes", onclick: () => { act({ do: "add_connection", ...add }); } }, "Add")),
      h("Web search", "For plan mode's web_search: Tavily (a key) or your own SearXNG."),
      el("div", { class: "grid2" },
        field("Provider", select([["", "Off"], ["tavily", "Tavily"], ["searxng", "SearXNG"]], sp.provider, (v) => act({ do: "set_search", provider: v, url: sp.url }))),
        sp.provider === "searxng" ? field("SearXNG address", text(sp.url, "http://localhost:8080", { onchange: (e) => act({ do: "set_search", provider: "searxng", url: e.target.value }) })) : null,
        sp.provider === "tavily" ? field("Tavily key", el("div", { class: "row" }, spKey, el("button", { type: "button", class: "btn btn-sm", onclick: () => { const k = spKey.value; spKey.value = ""; if (k.trim()) act({ do: "set_key", name: "tavily", key: k }); } }, sp.has_key ? "Replace" : "Save")), sp.has_key ? "Key set" : "No key yet") : null),
      ...networkRows(s.sidecar),
    ];
  },

  models(s) {
    const keyed = new Set(s.connections.filter((c) => c.has_key).map((c) => c.name));
    const options = S.models.filter((m) => keyed.has(m.connection)).map((m) => [m.connection + "\u0000" + m.id, m.connection + " · " + m.id]);
    const all = s.active.connection + "\u0000" + s.active.model;
    if (!options.some(([v]) => v === all)) options.unshift([all, s.active.connection + " · " + s.active.model]);
    const split = (v) => { const [connection, model] = v.split("\u0000"); return { connection, model }; };
    const levels = [["", "auto"], ["low", "low"], ["medium", "medium"], ["high", "high"], ["default", "the model's own"]];
    const modeRow = (role) => {
      const own = s.hats[role];
      const value = own && own.model ? (own.connection || s.active.connection) + "\u0000" + own.model : "";
      // A mode's own model the lists don't carry (one typed below) still
      // shows as chosen.
      const mine = value && !options.some(([v]) => v === value) ? [[value, (own.connection || s.active.connection) + " · " + own.model]] : [];
      return field(role[0].toUpperCase() + role.slice(1) + " mode", select([["", "the model every mode uses"], ...mine, ...options], value, (v) => act(v ? { do: "set_mode_model", role, ...split(v) } : { do: "set_mode_model", role })));
    };
    // An id the lists don't carry, for every mode or for one, as the TUI's
    // /models takes one typed on any seat: tried when chosen.
    const typedRow = () => {
      const conns = s.connections.filter((c) => c.has_key).map((c) => [c.name, c.name]);
      let seat = "", conn = s.active.connection;
      const id = text("", "x-ai/grok-4.7:nitro", { "aria-label": "Model id" });
      const err = el("span", { class: "field-note bad" });
      const use = () => {
        const typed = typedModelId(id.value);
        if (typed.error) { err.textContent = typed.error[0].toUpperCase() + typed.error.slice(1) + "."; return; }
        const model = typed.id;
        err.textContent = "";
        act(seat ? { do: "set_mode_model", role: seat, connection: conn, model } : { do: "set_model_all", connection: conn, model });
      };
      id.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); use(); } });
      return el("div", { class: "row" },
        field("Use a model id for", select([["", "every mode"], ...s.modes.map((m) => [m, m[0].toUpperCase() + m.slice(1) + " mode"])], seat, (v) => { seat = v; })),
        field("On", select(conns.length ? conns : [[conn, conn]], conn, (v) => { conn = v; })),
        field("Model id", id, "Not in the list? Type it; it's tried when chosen."),
        el("button", { type: "button", class: "btn", onclick: use }, "Use"),
        err);
    };
    const models = [...new Set([s.active.model, ...Object.values(s.hats).map((m) => m.model).filter(Boolean)])];
    // A model's own window and price, saved to ~/.ryter/models.toml as the
    // TUI's /models (→ on a row) saves them; config.toml is left as it is.
    const ov = s.overrides || { context_windows: {}, pricing: {}, catalog: true };
    const listed = (id) => S.models.find((m) => m.id === id) || {};
    const rate = (v) => (v === null || v === undefined ? "" : String(v));
    const overrideRow = (id) => {
      const l = listed(id), p = ov.pricing[id] || {};
      const f = {
        window: text(ov.context_windows[id] ? String(ov.context_windows[id]) : "", l.context_length ? String(l.context_length) + (l.runtime ? " (" + l.runtime.note + ")" : " (listed)") : "e.g. 128k", { "aria-label": id + " context window" }),
        input: text(rate(p.input_per_million), l.input_per_million != null && l.input_per_million >= 0 ? "$" + l.input_per_million + " listed" : "input", { "aria-label": id + " input price" }),
        output: text(rate(p.output_per_million), l.output_per_million != null && l.output_per_million >= 0 ? "$" + l.output_per_million + " listed" : "output", { "aria-label": id + " output price" }),
        cached: text(rate(p.cached_per_million), "cached (optional)", { "aria-label": id + " cached input price" }),
        cache_write: text(rate(p.cache_write_per_million), "cache write (optional)", { "aria-label": id + " cache write price" }),
      };
      const own = ov.context_windows[id] || ov.pricing[id];
      return el("div", { class: "conn" },
        el("div", { class: "conn-top" }, el("span", { class: "conn-name mono" }, id), own ? el("span", { class: "tag tag-on" }, "yours") : null),
        // What the local runtime runs it at, as the TUI's /models says it.
        l.runtime && l.context_length ? el("div", { class: "conn-sub muted" }, ctxLabel(l.context_length) + " ctx (" + l.runtime.note + ")" + (ov.context_windows[id] ? " · yours wins" : "")) : null,
        el("div", { class: "grid2" },
          field("Context window (tokens)", f.window, "Empty: what the model's list says"),
          field("Input $ per M", f.input), field("Output $ per M", f.output),
          field("Cached input $ per M", f.cached), field("Cache write $ per M", f.cache_write)),
        el("div", { class: "row" },
          el("button", { type: "button", class: "btn btn-sm", onclick: () => {
            act({ do: "set_window", model: id, window: f.window.value });
            act({ do: "set_price", model: id, input: f.input.value, output: f.output.value, cached: f.cached.value, cache_write: f.cache_write.value });
          } }, "Save"),
          own ? el("button", { type: "button", class: "btn btn-sm btn-no", onclick: () => {
            act({ do: "set_window", model: id, window: "" });
            act({ do: "set_price", model: id });
          } }, "Clear") : null));
    };
    const ownIds = [...new Set([...models, ...Object.keys(ov.context_windows), ...Object.keys(ov.pricing)])];
    ST.overrideIds = ST.overrideIds || [];
    const extraIds = ST.overrideIds.filter((x) => !ownIds.includes(x));
    const another = text("", "another model id", { "aria-label": "Another model id" });
    // An id it refuses says why, as the "Use a model id" row does.
    const anotherErr = el("span", { class: "field-note bad" });
    const addAnother = () => {
      const typed = typedModelId(another.value);
      if (typed.error) { anotherErr.textContent = typed.error[0].toUpperCase() + typed.error.slice(1) + "."; return; }
      anotherErr.textContent = "";
      ST.overrideIds.push(typed.id);
      redraw();
    };
    another.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); addAnother(); } });
    return [
      h("Models", options.length > 1 ? "From your keyed connections' model lists." : "The model lists are on their way; this fills in as they come."),
      field("Every mode", select(options, all, (v) => act({ do: "set_model_all", ...split(v) })), "Choosing one here makes each mode follow it again."),
      ...s.modes.map(modeRow),
      typedRow(),
      h("Reasoning by mode", "How hard each mode's model thinks, whatever model it is: auto is plan high, build medium; off sends nothing. A level set for a model below wins."),
      ...s.modes.map((mode) => field(mode[0].toUpperCase() + mode.slice(1) + " mode", select(effortOptions(s), s.sidecar.reasoning_effort[mode] || "auto", (v) => act({ do: "save_settings", sidecar: { reasoning_effort: { [mode]: v } } })))),
      h("Reasoning", "How hard a model thinks, where it can be told."),
      ...models.map((m) => field(m, select(levels, s.reasoning[m] || "", (v) => act({ do: "set_reasoning", model: m, level: v || null })))),
      h("Windows and prices", "Your own context window and price for a model, where its list is wrong or silent. Saved to ~/.ryter/models.toml."),
      ...ownIds.concat(extraIds).map(overrideRow),
      el("div", { class: "row" }, another, el("button", { type: "button", class: "btn btn-sm", onclick: addAnother }, "Add a model"), anotherErr),
      field("Price catalog", toggle(ov.catalog, (b) => act({ do: "set_catalog", on: b })), "Pull the public price catalog (models.dev) once a day, so a model the shipped tables don't know is still priced"),
    ];
  },

  session(s) {
    const v = { ...s.settings };
    const sc = { ...s.sidecar };
    const save = () => act({ do: "save_settings", ...v, sidecar: sc });
    // The scout's model, from the keyed connections' lists as Models has
    // them; the first row is the calling mode's.
    const keyed = new Set(s.connections.filter((c) => c.has_key).map((c) => c.name));
    // A scout on a connection alone (its default model) is a row of its
    // own, so the first row can still be chosen to clear it.
    const scoutNow = sc.scout_model || sc.scout_connection ? (sc.scout_connection || "") + "\u0000" + (sc.scout_model || "") : "";
    const scoutOpts = S.models.filter((m) => keyed.has(m.connection)).map((m) => [m.connection + "\u0000" + m.id, m.connection + " · " + m.id]);
    if (scoutNow && !scoutOpts.some(([x]) => x === scoutNow)) scoutOpts.unshift([scoutNow, (sc.scout_connection || "the calling mode's connection") + " · " + (sc.scout_model || "its default model")]);
    const pickScout = (x) => {
      const [connection, model] = x ? x.split("\u0000") : ["", ""];
      sc.scout_connection = connection || null; sc.scout_model = model || null;
    };
    return [
      h("Session", "Saved to ~/.ryter/settings.toml."),
      el("div", { class: "grid2" },
        field("Rounds a message may use", text(String(v.rounds), "", { type: "number", min: "0", onchange: (e) => { v.rounds = Math.max(0, parseInt(e.target.value || "0", 10)); } }), "0 lifts the cap"),
        field("Tools mode", select(((S.wording && S.wording.tools) || [{ value: "ask", short: "asks when risky" }, { value: "always", short: "yes in the project" }, { value: "yolo", short: "yes to every ask" }]).map((w) => [w.value, `${w.value}: ${w.short}`]), v.tools_mode, (x) => { v.tools_mode = x; })),
        field("Start in", select([["auto", "Auto"], ["plan", "Plan"], ["build", "Build"], ["last", "The mode last used"]], v.start_mode, (x) => { v.start_mode = x; })),
        field("Sandbox", select([["off", "Off"], ["workspace", "Workspace"], ["read-only", "Read-only"]], v.sandbox, (x) => { v.sandbox = x; }), "Linux's Landlock, and no Unix sockets where the system allows (Docker over tcp:// only); takes effect at the next start"),
        field("Check rounds", text(String(sc.check_rounds), "", { type: "number", min: "0", onchange: (e) => { sc.check_rounds = Math.max(0, parseInt(e.target.value || "0", 10)); } }), "Rounds a build turn goes on while the project's check fails; 0 ends it on the model's word"),
        field("Project map", text(String(sc.map_chars), "", { type: "number", min: "0", step: "1000", onchange: (e) => { sc.map_chars = Math.max(0, parseInt(e.target.value || "0", 10)); } }), "Characters at most, put before the model at a session's start; 0 leaves it out"),
        titlesRow(s, sc),
        savedOutputRow(s, sc)),
      h("Prompt cache", "Saved to ~/.ryter/settings.toml."),
      el("div", { class: "grid2" }, ...cacheRows(s, sc)),
      h("Notifications", "Saved to ~/.ryter/settings.toml, the same rows as /settings in the terminal."),
      el("div", { class: "grid2" }, ...notifyRows(s, sc)),
      h("Secret values", "Saved to ~/.ryter/settings.toml, the same row as /settings in the terminal."),
      el("div", { class: "grid2" }, ...redactRows(s, sc)),
      h("Scout", "The reader plan mode sends questions to, with the read tools alone. A cheap model does."),
      el("div", { class: "grid2" },
        field("Model", select([["", "The calling mode's model"], ...scoutOpts], scoutNow, pickScout)),
        field("Rounds a question", text(String(sc.scout_rounds), "", { type: "number", min: "1", onchange: (e) => { sc.scout_rounds = Math.max(1, parseInt(e.target.value || "1", 10)); } }), "It answers with what it has when they run out")),
      // The TUI's /settings → browser row: empty, the first on PATH.
      h("Browser", "The headless Chromium view_page runs to see the product's page. Ryter ships none: empty, the first of chromium, chromium-browser, google-chrome or google-chrome-stable on PATH."),
      el("div", { class: "grid2" },
        field("Path", text(sc.browser || "", "/usr/bin/chromium", { oninput: (e) => { sc.browser = e.target.value; } }), "Asked about once per project before it first runs")),
      el("div", { class: "toggles" },
        field("Web tools (search and fetch)", toggle(v.web, (b) => { v.web = b; })),
        field("Claude Code's rules and skills", toggle(v.claude, (b) => { v.claude = b; })),
        field("Open pages the model shows", toggle(v.open_pages, (b) => { v.open_pages = b; })),
        field("Receipts on commits", toggle(v.receipts, (b) => { v.receipts = b; })),
        field("Inbound MCP (other agents can prompt this session)", toggle(v.mcp_inbound, (b) => { v.mcp_inbound = b; }))),
      // Not a security boundary, in the words /settings and /context use.
      h("Ignore files", s.ignore_about ? s.ignore_about[0].toUpperCase() + s.ignore_about.slice(1) + "." : null),
      el("div", { class: "toggles" },
        field(".ryterignore", toggle(sc.ryterignore, (b) => { sc.ryterignore = b; }), "Gitignore syntax, at the project's top or in any folder"),
        field(".aiderignore and .cursorignore too", toggle(sc.other_ignores, (b) => { sc.other_ignores = b; }))),
      h("Updates", "Ryter updates the TUI and the window together, from signed releases."),
      el("div", { class: "grid2" },
        field("At launch", select([["install", "Install at launch"], ["notify", "Say when one is out"], ["off", "Don't check"]], v.update, (x) => { v.update = x; })),
        field("Add the window", select([["auto", "When you update the TUI, on a desktop"], ["never", "Never"]], v.update_window, (x) => { v.update_window = x; }), "A window already installed is updated either way")),
      el("div", { class: "row" },
        el("button", { type: "button", class: "btn", id: "update-now", disabled: ST.updating || null, onclick: updateNow }, updateWords()[0]),
        el("span", { class: "muted", id: "update-now-note" }, updateWords()[1])),
      el("div", { class: "row" }, el("button", { type: "button", class: "btn btn-yes", onclick: save }, "Save settings")),
    ];
  },

  permissions(s) {
    const p = { edit: s.permissions.edit || null, bash: { ...(s.permissions.bash || {}) } };
    const answers = [["allow", "allow"], ["ask", "ask"], ["deny", "deny"]];
    const save = () => act({ do: "permissions", permissions: p });
    // A card's "Make this a rule…" leaves its draft here (ryter-app's
    // rule_draft, the TUI's `r`): the field opens with it, to check, and
    // it stays until it's added or another section is opened.
    const draft = ST.ruleDraft;
    const pat = text(draft || "", "cargo test*"); let ans = "allow";
    if (draft) setTimeout(() => { if (document.body.contains(pat)) { pat.focus(); pat.select(); } }, 0);
    return [
      h("Permissions", "Durable answers the gate gives before it asks. What it refuses stays refused."),
      draft ? el("p", { class: "field-note" }, "From the card: check the pattern (a * matches anything), choose the answer, then Add. The card waits for its own answer.") : null,
      field("Edits in the project", select([["", "the gate decides"], ...answers], p.edit || "", (v) => { p.edit = v || null; save(); })),
      h("Commands"),
      el("div", { class: "table" }, Object.entries(p.bash).map(([k, a]) => el("div", { class: "tr" },
        el("span", { class: "mono grow" }, k),
        select(answers, a, (v) => { p.bash[k] = v; save(); }),
        el("button", { type: "button", class: "btn btn-sm btn-no", onclick: () => { delete p.bash[k]; save(); } }, "Remove"))),
        Object.keys(p.bash).length ? null : el("div", { class: "muted" }, "No command rules.")),
      el("div", { class: "row" }, pat, select(answers, ans, (v) => { ans = v; }), el("button", { type: "button", class: "btn btn-sm", onclick: () => { const k = pat.value.trim(); if (k) { ST.ruleDraft = null; p.bash[k] = ans; save(); } } }, "Add")),
    ];
  },

  hooks(s) {
    const hooks = s.hooks.map((x) => ({ ...x }));
    // A trusted project's hooks, in the TUI's words (ryter-app).
    const pw = (S.wording && S.wording.project_hook) || { tag: "project", about: "", kept: "That hook is the project's: change or remove it in the project's .ryter/config.toml." };
    const save = () => act({ do: "hooks", hooks });
    // Every event the engine listens for, in the words /hooks uses: the
    // list comes from the bridge, not from here.
    const events = (s.hook_events || []).map(([name, about]) => [name, name + " · " + about]);
    const limit = s.hook_timeout || { default: 5, max: 600, fault: "" };
    const add = { event: events.length ? events[0][0] : "PreToolUse", kind: "command", target: "", matcher: "", timeout: "" };
    // A hook runs a command or POSTs to a URL, as the TUI's /hooks offers;
    // the bridge checks it as the TUI does before it's saved.
    const target = text("", "./scripts/check.sh", { oninput: (e) => { add.target = e.target.value; err.textContent = ""; } });
    const label = el("span", { class: "field-label" }, "Command");
    const note = el("span", { class: "field-note" }, "Gets the event as JSON on stdin; exit 2 refuses it.");
    const err = el("span", { class: "field-note bad" }, "");
    const kind = (k) => {
      add.kind = k;
      label.textContent = k === "url" ? "URL" : "Command";
      target.placeholder = k === "url" ? "https://hooks.example/ryter" : "./scripts/check.sh";
      note.textContent = k === "url" ? "Gets the event as JSON in a POST; 401, 403 or 409 refuses it." : "Gets the event as JSON on stdin; exit 2 refuses it.";
      err.textContent = "";
    };
    // Read as ryter_core::hooks::parse_timeout reads the TUI's field:
    // empty is the default, otherwise whole seconds from 1 to the most.
    const timeoutOf = (typed) => {
      const t = typed.trim().replace(/s$/, "").trim();
      if (!t) return { ok: true, secs: null };
      if (!/^\d+$/.test(t)) return { ok: false };
      const n = Number(t);
      return n >= 1 && n <= limit.max ? { ok: true, secs: n } : { ok: false };
    };
    const addHook = () => {
      const t = add.target.trim();
      if (!t) { err.textContent = add.kind === "url" ? "A URL is needed." : "A command is needed."; return; }
      if (add.kind === "url" && !/^https?:\/\/\S+$/.test(t)) { err.textContent = "A URL hook needs an http:// or https:// address."; return; }
      const time = timeoutOf(add.timeout);
      if (!time.ok) { err.textContent = limit.fault.charAt(0).toUpperCase() + limit.fault.slice(1) + "."; return; }
      // An http(s):// address is a URL hook whichever is chosen, as the
      // TUI's /hooks reads one (ryter_core::hooks::hook_from_target).
      const hook = add.kind === "url" || /^https?:\/\//.test(t)
        ? { event: add.event, url: t, command: null, matcher: add.matcher.trim() || null }
        : { event: add.event, command: t, url: null, matcher: add.matcher.trim() || null };
      if (time.secs !== null) hook.timeout_secs = time.secs;
      hooks.push(hook);
      save();
    };
    return [
      h("Hooks", "Commands or URLs Ryter calls around tool calls, each message, a turn's end, a card waiting for you, compaction, and a session's start and end. A PreToolUse hook that exits 2, or whose URL answers 401, 403 or 409, refuses the call. A project's hooks can't approve what the gate asks."),
      el("div", { class: "table" }, hooks.map((x, i) => el("div", { class: "tr" },
        el("span", { class: "tag" }, x.event), x.url ? el("span", { class: "tag" }, "url") : null,
        x.project ? el("span", { class: "tag", title: pw.about }, pw.tag) : null,
        el("span", { class: "mono grow" }, x.command || x.url || ""),
        x.matcher ? el("span", { class: "muted" }, "on " + x.matcher) : null,
        el("span", { class: "muted" }, (x.timeout_secs || limit.default) + "s"),
        // A project's hook is its .ryter/config.toml's: Remove refuses it
        // in the TUI's words, as /hooks refuses `d` on one (#237).
        el("button", { type: "button", class: "btn btn-sm btn-no", onclick: () => {
          if (x.project) { toast(pw.kept); return; }
          hooks.splice(i, 1); save();
        } }, "Remove"))),
        hooks.length ? null : el("div", { class: "muted" }, "No hooks.")),
      el("div", { class: "grid2" },
        field("Event", select(events, add.event, (v) => { add.event = v; })),
        field("Calls", select([["command", "A command"], ["url", "A URL"]], add.kind, kind)),
        el("label", { class: "field" }, label, target, note, err),
        field("Only for tools", text("", "bash, write", { oninput: (e) => { add.matcher = e.target.value; } }), "Optional; PreToolUse and PostToolUse"),
        field("Timeout", text("", String(limit.default), { oninput: (e) => { add.timeout = e.target.value; err.textContent = ""; } }), "Seconds it may take before it is stopped; empty is " + limit.default)),
      el("div", { class: "row" }, el("button", { type: "button", class: "btn btn-sm", onclick: addHook }, "Add hook")),
    ];
  },

  mcp(s) {
    const m = s.mcp;
    const servers = JSON.parse(JSON.stringify(m.servers || {}));
    const save = (inbound) => act({ do: "mcp", servers, inbound });
    // A trusted project's servers, in the TUI's words (ryter-app).
    const pj = (S.wording && S.wording.project_server) || { tag: "project", about: "", kept: "That server is the project's: change or remove it in the project's .ryter/config.toml." };
    // The add and edit form. Env values never come back from the session:
    // a saved one shows as dots and is kept (sent as null) unless retyped.
    const ed = ST.mcpEdit || { was: null, name: "", command: "", args: "", env: [], timeout: "" };
    const startEdit = (name, c) => {
      ST.mcpEdit = { was: name, name, command: c.command, args: (m.args_text || {})[name] ?? (c.args || []).join(" "), env: Object.keys(c.env || {}).map((k) => ({ key: k, value: "", saved: true })), timeout: c.timeout_secs ? String(c.timeout_secs) : "" };
      redraw();
    };
    // A value typed but not saved yet survives a redraw as the field's
    // property, never as an attribute in the page.
    const secretIn = (x) => {
      const i = el("input", { type: "password", autocomplete: "off", "aria-label": "Value of " + (x.key || "the variable"), placeholder: x.saved ? "•••••••• saved; type to replace" : "value", oninput: (e) => { x.value = e.target.value; } });
      i.value = x.value;
      return i;
    };
    const states = Object.fromEntries((m.status || []).map((x) => [x.name, x]));
    const summary = mcpSummary(m);
    const tok = m.default_token || "default";
    const shown = ST.token && ST.token.name === tok ? ST.token.token : null;
    const bind = { on: !!m.bind, addr: m.bind || m.default_bind || "127.0.0.1:8765" };
    const bindIn = text(bind.addr, m.default_bind || "127.0.0.1:8765", { class: "mono", "aria-label": "TCP address", oninput: (e) => { bind.addr = e.target.value; } });
    const setBind = () => act({ do: "mcp_bind", bind: bind.on ? bind.addr.trim() : null });
    bindIn.addEventListener("change", () => { if (bind.on) setBind(); });
    // A field of buttons: a <label> would press the first one when its words are clicked.
    const group = (label, body, note) => el("div", { class: "field", role: "group", "aria-label": label }, el("span", { class: "field-label" }, label), body, note ? el("span", { class: "field-note" }, note) : null);
    return [
      h("MCP servers", "Tools from other programs, offered to the model." + (summary ? " " + summary + "." : "")),
      el("div", { class: "table" }, Object.entries(servers).map(([name, c]) => {
        const st = c.enabled === false ? { state: "disabled", text: "disabled" } : states[name];
        // A trusted project's server is its .ryter/config.toml's: tagged,
        // and its toggle, Edit and Remove refuse it in the TUI's words, as
        // /mcp does. Reconnect still works.
        const kept = () => { toast(pj.kept); redraw(); };
        return el("div", { class: "tr" },
          toggle(c.enabled !== false, (b) => { if (c.project) { kept(); return; } c.enabled = b; save(); }),
          el("span", { class: "conn-name" }, name),
          c.project ? el("span", { class: "tag", title: pj.about }, pj.tag) : null,
          el("span", { class: "mono grow" }, [c.command, ...(c.args || [])].join(" ")),
          mcpChip(st),
          el("button", { type: "button", class: "btn btn-sm", disabled: c.enabled === false || null, title: "Stop it and start it again, listing its tools afresh", onclick: () => act({ do: "mcp_reconnect", name }) }, "Reconnect"),
          el("button", { type: "button", class: "btn btn-sm", title: "Change its command, arguments, env or timeout; saving reconnects it", onclick: () => { if (c.project) { kept(); return; } startEdit(name, c); } }, "Edit"),
          el("button", { type: "button", class: "btn btn-sm btn-no", onclick: () => { if (c.project) { kept(); return; } delete servers[name]; save(); } }, "Remove"));
      }),
        Object.keys(servers).length ? null : el("div", { class: "muted" }, "No servers.")),
      ...Object.entries(servers).filter(([name, c]) => c.enabled !== false && states[name] && states[name].state === "down")
        .map(([name]) => el("div", { class: "conn-sub bad" }, name + ": " + states[name].reason)),
      h(ed.was ? "Edit " + ed.was : "Add a server"),
      el("div", { class: "grid2" },
        field("Name", text(ed.name, "github", { oninput: (e) => { ed.name = e.target.value; } })),
        field("Command", text(ed.command, "npx", { oninput: (e) => { ed.command = e.target.value; } })),
        field("Arguments", text(ed.args, "-y @modelcontextprotocol/server-github", { title: "Separated by spaces; put one that has spaces in \"quotes\"", oninput: (e) => { ed.args = e.target.value; } })),
        field("Timeout (seconds)", text(ed.timeout, "120", { type: "number", min: "1", oninput: (e) => { ed.timeout = e.target.value; } }), "How long a tool call may run")),
      group("Environment", el("div", { class: "table" },
        ed.env.map((x, i) => el("div", { class: "tr" },
          text(x.key, "GITHUB_TOKEN", { class: "mono", "aria-label": "Variable name", oninput: (e) => { x.key = e.target.value; } }),
          secretIn(x),
          el("button", { type: "button", class: "btn btn-sm btn-no", onclick: () => { ed.env.splice(i, 1); ST.mcpEdit = ed; redraw(); } }, "Remove"))),
        el("div", { class: "row" }, el("button", { type: "button", class: "btn btn-sm", onclick: () => { ed.env.push({ key: "", value: "", saved: false }); ST.mcpEdit = ed; redraw(); } }, "Add a variable"))),
        "Passed to the server only; keys aren't passed on otherwise. A value isn't shown again once saved."),
      el("div", { class: "row" },
        el("button", { type: "button", class: "btn btn-sm btn-yes", onclick: () => {
          if (!ed.name.trim() || !ed.command.trim()) { toast("A server needs a name and a command."); return; }
          const env = {};
          for (const x of ed.env) {
            const k = x.key.trim();
            if (!k) continue;
            // null keeps the saved value; a new variable needs one.
            env[k] = x.value !== "" ? x.value : (x.saved ? null : "");
          }
          const old = ed.was ? servers[ed.was] : null;
          // The arguments go as typed: the session splits them, keeping "quoted" ones whole.
          act({ do: "mcp_edit", was: ed.was, timeout: ed.timeout, args: ed.args, server: { name: ed.name.trim(), command: ed.command.trim(), enabled: old ? old.enabled !== false : true, env } });
          ST.mcpEdit = null;
        } }, ed.was ? "Save and reconnect" : "Add server"),
        ed.was ? el("button", { type: "button", class: "btn btn-sm", onclick: () => { ST.mcpEdit = null; redraw(); } }, "Cancel") : null),
      h("Inbound", "Other agents prompting this session, over " + (m.socket || "a local socket") + (m.listening ? " and TCP " + m.listening : "") + "."),
      field("Inbound MCP", toggle(m.inbound, (b) => save(b)), "Takes effect at the next start"),
      group("TCP", el("div", { class: "row" },
        toggle(bind.on, (b) => { bind.on = b; setBind(); }), bindIn),
        m.listening ? "Listening on " + m.listening + (m.bind !== m.listening ? "; the change takes effect at the next start" : "")
          : bind.on ? (m.inbound ? "Saved; not listening yet" : "Saved, but Inbound MCP is off, so TCP won't listen at the next start") : "Off. Clients need a token to connect over TCP"),
      group("Token", el("div", { class: "row" },
        el("span", { class: "mono grow" }, shown || (m.tokens.includes(tok) ? "••••••••" : "none yet")),
        m.tokens.includes(tok) && !shown ? el("button", { type: "button", class: "btn btn-sm", onclick: () => act({ do: "mcp_token_reveal", name: tok }) }, "Reveal") : null,
        shown ? el("button", { type: "button", class: "btn btn-sm", onclick: () => { ST.token = null; redraw(); } }, "Hide") : null,
        shown ? el("button", { type: "button", class: "btn btn-sm", onclick: () => copyText(shown) }, "Copy") : null,
        el("button", { type: "button", class: "btn btn-sm", onclick: () => m.tokens.includes(tok)
          ? confirmDialog("Rotate the token?", "Clients using the old one are refused from the next start.", "Rotate", false, () => act({ do: "mcp_token", name: tok }))
          : act({ do: "mcp_token", name: tok }) }, m.tokens.includes(tok) ? "Rotate" : "Make one")),
        "The bearer token “" + tok + "” for TCP clients"),
      group("Stdio command", el("div", { class: "row" }, el("span", { class: "card-cmd grow" }, m.stdio), el("button", { type: "button", class: "btn btn-sm", onclick: () => copyText(m.stdio) }, "Copy"))),
      group("mcp.json", el("div", { class: "row" }, el("span", { class: "card-cmd grow" }, m.snippet), el("button", { type: "button", class: "btn btn-sm", onclick: () => copyText(m.snippet) }, "Copy")), "For Cursor, Claude and other MCP clients"),
      el("div", { class: "muted" }, "Client tokens: " + (m.tokens.length ? m.tokens.join(", ") : "none")),
      ST.token && ST.token.name !== tok ? el("div", { class: "card" }, el("div", { class: "card-note" }, `Token “${ST.token.name}”. It's shown once: copy it now.`), el("div", { class: "card-cmd" }, ST.token.token)) : null,
      el("div", { class: "row" }, el("button", { type: "button", class: "btn btn-sm", onclick: () => promptDialog("A new client token", "A name for the client", "default", "Make it", (name) => act({ do: "mcp_token", name })) }, "New client token")),
    ];
  },

  skills(s) {
    return [
      h("Skills & commands", "Skills the model can load, and your own slash commands."),
      el("div", { class: "table" }, s.skills.flatMap((k) => [el("div", { class: "tr" },
        el("span", { class: "tag" }, k.kind), el("span", { class: "conn-name" }, "/" + k.name),
        el("span", { class: "muted grow" }, k.description || ""),
        k.runs ? el("button", { type: "button", class: "btn btn-sm", title: "Send /" + k.name + " as your next message", onclick: () => runFromList(k) }, "Run") : null,
        k.own ? el("button", { type: "button", class: "btn btn-sm", onclick: () => act({ do: "catalog_open", path: k.path }) }, "Edit") : el("span", { class: "muted small" }, "built in or Claude Code's"),
        k.own ? el("button", { type: "button", class: "btn btn-sm btn-no", onclick: () => confirmDialog("Remove /" + k.name + "?", k.path, "Remove", true, () => { act({ do: "catalog_remove", path: k.path }); }) }, "Remove") : null),
        // Its front matter, as the TUI's /skills shows the highlighted one.
        (k.front || []).length ? el("div", { class: "muted small front" }, k.front.map(([key, v]) => key + ": " + v).join(" · ")) : null])),
      el("div", { class: "row" },
        el("button", { type: "button", class: "btn btn-sm", onclick: () => promptDialog("A new skill", "Its name (letters, digits, -)", "", "Next", (name) => promptDialog("A new skill", "What it's for, in a line", "", "Make it", (description) => act({ do: "skill_new", name, description }))) }, "New skill"),
        el("button", { type: "button", class: "btn btn-sm", onclick: () => promptDialog("A new command", "Its name: /name runs it", "", "Make it", (name) => act({ do: "command_new", name })) }, "New command")),
    ];
  },

  rules(s) {
    const g = el("textarea", { class: "commit-msg rules", readonly: s.rules.global_writable ? null : true });
    g.value = s.rules.global;
    const p = el("textarea", { class: "commit-msg rules" });
    p.value = s.rules.project;
    return [
      h("Your rules", "Read at the start of every message, in every project. " + s.rules.global_where),
      g,
      s.rules.global_writable ? el("div", { class: "row" }, el("button", { type: "button", class: "btn btn-sm", onclick: () => act({ do: "rules_save", scope: "global", text: g.value }) }, "Save")) : el("div", { class: "muted" }, "This is Claude Code's file: Ryter reads it and doesn't write it."),
      h("This project's rules", s.rules.project_where),
      p,
      el("div", { class: "row" },
        el("button", { type: "button", class: "btn btn-sm", onclick: () => act({ do: "rules_save", scope: "project", text: p.value }) }, "Save"),
        // No RYTER.md or AGENTS.md yet: the model drafts one with /init, as
        // in the TUI, and writes it only once you say yes.
        s.rules_missing ? el("button", { type: "button", class: "btn btn-sm", title: "Runs /init: the model reads the project and drafts the file; it asks before writing it", onclick: () => { closeSheet(); runSlash("/init"); } }, "Draft one") : null),
    ];
  },

  doctor(s) {
    const d = ST.doctor;
    const mark = { pass: "✓", ok: "✓", warn: "!", fail: "✗", info: "·", pending: "…" };
    const checks = !d ? [h("Doctor"), el("div", { class: "muted" }, "Checking…")] : [
      h("Doctor", d.failed ? "Something failed: see the ✗ rows." : "Environment, keys, sandbox and provider checks."),
      el("div", { class: "table" }, d.checks.map((c) => el("div", { class: "tr" },
        el("span", { class: "check-mark " + c.status }, mark[c.status] || "·"), el("span", { class: "conn-name" }, c.name), el("span", { class: "muted grow" }, c.detail)))),
      el("div", { class: "row" }, el("button", { type: "button", class: "btn btn-sm", onclick: () => { ST.doctor = null; redraw(); act({ do: "doctor" }); } }, "Run again")),
    ];
    return checks.concat(s && s.diag ? diagParts(s) : []);
  },

  storage() {
    const st = ST.storage;
    if (!st) return [h("Storage"), el("div", { class: "muted" }, "Reading…")];
    if (st.error) return [h("Storage"), el("div", { class: "sys err" }, st.error)];
    return [
      h("Storage", `This project: ${st.sessions} sessions, ${st.session_bytes}` + (st.checkpoints != null ? `; ${st.checkpoints} checkpoints${st.checkpoint_bytes ? ", " + st.checkpoint_bytes : ""}` : "") + `. Every project: ${st.all_sessions} sessions, ${st.all_bytes}.`),
      st.saved_output ? el("div", { class: "muted" }, `Saved output: ${st.saved_output}. Settings → Session sets how much a session keeps.`) : null,
      el("div", { class: "table" }, st.plans.map((p) => el("div", { class: "tr" },
        el("span", { class: "grow" }, p.label), el("span", { class: "muted" }, p.empty ? "nothing" : `${p.sessions} sessions · ${p.checkpoints} checkpoints · ${p.copies} copies · ${p.bytes}`),
        el("button", { type: "button", class: "btn btn-sm btn-no", disabled: p.empty || null, onclick: () => confirmDialog("Clean up?", p.label + ": " + `${p.sessions} sessions, ${p.checkpoints} checkpoints and ${p.copies} copies go (${p.bytes}). The open session stays.`, "Clean up", true, () => act({ do: "storage_clean", cleanup: p.key, days: p.days })) }, "Clean up")))),
    ];
  },

  routing(s) {
    const c = s.connections.find((x) => x.name === ST.routing);
    if (!c) return [h("Routing"), el("div", { class: "muted" }, "That connection is gone.")];
    const r = JSON.parse(JSON.stringify(c.routing || {}));
    // An unset field is OpenRouter's default: it leaves the table.
    const unset = (k) => { r[k] = undefined; };
    const list = (k) => (r[k] || []).join(", ");
    const setList = (k, v) => { const a = v.split(",").map((x) => x.trim()).filter(Boolean); if (a.length) r[k] = a; else unset(k); };
    const tri = (k) => select([["", "OpenRouter's default"], ["true", "yes"], ["false", "no"]], r[k] === undefined || r[k] === null ? "" : String(r[k]), (v) => { if (v === "") unset(k); else r[k] = v === "true"; });
    const num = (v) => { const n = parseFloat(v); return Number.isFinite(n) ? n : null; };
    const sortVal = typeof r.sort === "string" ? r.sort : r.sort && r.sort.by ? r.sort.by : "";
    const mp = r.max_price || {};
    const median = (k) => typeof r[k] === "number" ? String(r[k]) : r[k] && r[k].p50 != null ? String(r[k].p50) : "";
    const price = (k, v) => {
      const n = num(v);
      const m = { ...(r.max_price || {}) };
      if (n === null) m[k] = undefined; else m[k] = n;
      r.max_price = Object.values(m).some((x) => x != null) ? m : undefined;
    };
    // undefined drops out of the JSON sent; the session reads what's left.
    const save = () => act({ do: "set_routing", name: c.name, routing: JSON.parse(JSON.stringify(r)) });
    return [
      el("div", { class: "row" }, el("button", { type: "button", class: "btn btn-sm", onclick: () => { ST.section = "connections"; drawSettings(); } }, "← Connections")),
      h("Routing · " + c.name, "Which of OpenRouter's hosts serve this connection's models. Saved to ~/.ryter/routing.toml; an empty field is OpenRouter's default."),
      el("div", { class: "grid2" },
        field("Order by", select([["", "OpenRouter's load balancing"], ["price", "price"], ["throughput", "throughput"], ["latency", "latency"]], sortVal, (v) => { if (v) r.sort = v; else unset("sort"); })),
        field("Try these hosts first", text(list("order"), "baseten, wafer", { onchange: (e) => setList("order", e.target.value) }), "OpenRouter's host slugs, comma-separated"),
        field("Fall back to other hosts", tri("allow_fallbacks")),
        field("Only these hosts", text(list("only"), "", { onchange: (e) => setList("only", e.target.value) })),
        field("Never these hosts", text(list("ignore"), "", { onchange: (e) => setList("ignore", e.target.value) })),
        field("Quantizations allowed", text(list("quantizations"), "fp8, bf16", { onchange: (e) => setList("quantizations", e.target.value) }), "Empty allows any"),
        field("Hosts that keep prompts", select([["", "OpenRouter's default (allow)"], ["allow", "allow"], ["deny", "deny"]], r.data_collection || "", (v) => { if (v) r.data_collection = v; else unset("data_collection"); })),
        field("Zero data retention only", tri("zdr")),
        field("Hosts that take every parameter", tri("require_parameters")),
        field("Tokens per second, at least (median)", text(median("preferred_min_throughput"), "", { onchange: (e) => { const n = num(e.target.value); if (n === null) unset("preferred_min_throughput"); else r.preferred_min_throughput = n; } }), "A preference, not a bar"),
        field("Seconds to the first token, at most (median)", text(median("preferred_max_latency"), "", { onchange: (e) => { const n = num(e.target.value); if (n === null) unset("preferred_max_latency"); else r.preferred_max_latency = n; } }), "A preference, not a bar"),
        field("Most per million prompt tokens ($)", text(mp.prompt != null ? String(mp.prompt) : "", "", { onchange: (e) => price("prompt", e.target.value) }), "A bar: a dearer request fails"),
        field("Most per million completion tokens ($)", text(mp.completion != null ? String(mp.completion) : "", "", { onchange: (e) => price("completion", e.target.value) }))),
      el("div", { class: "row" },
        el("button", { type: "button", class: "btn btn-yes", onclick: save }, "Save routing"),
        el("button", { type: "button", class: "btn btn-no", onclick: () => confirmDialog("Clear every rule?", "OpenRouter chooses the host again for " + c.name + ".", "Clear", true, () => act({ do: "set_routing", name: c.name, routing: null })) }, "Clear every rule")),
    ];
  },

  benchmark(s) {
    const b = ST.bench;
    const keyed = new Set(s.connections.filter((c) => c.has_key).map((c) => c.name));
    const listed = S.models.filter((m) => keyed.has(m.connection));
    const known = [{ connection: s.active.connection, id: s.active.model }]
      .concat(s.connections.filter((c) => c.has_key && c.model).map((c) => ({ connection: c.name, id: c.model })));
    const models = listed.concat(known.filter((k) => !listed.some((m) => m.connection === k.connection && m.id === k.id)))
      .filter((m, i, all) => all.findIndex((x) => x.connection === m.connection && x.id === m.id) === i);
    const key = (m) => m.connection + "\u0000" + m.id;
    const picks = el("div", { class: "table bench-picks" }, models.length
      ? models.slice(0, 300).map((m) => {
        const box = el("input", { type: "checkbox" });
        box.checked = b.seats.has(key(m));
        box.addEventListener("change", () => { if (box.checked) b.seats.add(key(m)); else b.seats.delete(key(m)); });
        return el("label", { class: "tr" }, box, el("span", { class: "mono grow" }, m.connection + " · " + m.id),
          m.input_per_million != null ? el("span", { class: "muted small" }, `$${(+m.input_per_million).toFixed(2)} / $${(+(m.output_per_million ?? 0)).toFixed(2)}`) : null);
      })
      : el("div", { class: "muted" }, "The model lists are on their way."));
    const start = () => {
      const seats = [...b.seats].map((k) => { const [connection, model] = k.split("\u0000"); return { connection, model }; });
      if (!seats.length) { toast("Pick at least one model."); return; }
      b.log = []; b.done = null;
      act({ do: "bench_start", seats, level: b.level, sandbox: b.sandbox });
    };
    return [
      h("Benchmark", "The bench's tasks run in build mode on the models you pick, scored by hidden tests: tasks solved per dollar. It runs the ryter binary beside this window. A task may take up to 10 minutes, and the calls are charged to your keys."),
      el("div", { class: "grid2" },
        field("Level", select([["standard", "Standard"], ["hard", "Hard"], ["", "Every task"]], b.level, (v) => { b.level = v; })),
        field("Sandbox for the tasks", select([["workspace", "Workspace (Linux's Landlock)"], ["off", "Off"]], b.sandbox, (v) => { b.sandbox = v; }), "Off when Ryter's home is under /tmp, which the sandbox can't isolate")),
      picks,
      el("div", { class: "row" },
        b.running ? el("button", { type: "button", class: "btn btn-no", onclick: () => act({ do: "bench_cancel" }) }, "Stop the run")
          : el("button", { type: "button", class: "btn btn-yes", onclick: start }, "Run the bench")),
      b.done ? el("div", { class: "card" }, el("div", { class: "card-title" }, el("span", { class: "card-tag" }, "result"), el("span", {}, b.done.headline)), el("div", { class: "card-note mono" }, b.done.dir + "/RESULTS.md"), b.done.stopped ? el("div", { class: "card-note warn" }, "Stopped: " + b.done.stopped) : null) : null,
      b.log.length ? el("pre", { class: "tool-out bench-log" }, b.log.slice(-60).join("\n")) : null,
    ];
  },

  appearance(s) {
    const cur = themePref();
    return [
      h("Appearance", "The window's look, kept in this window."),
      field("Theme", select([["system", "Follow the system"], ["dark", "Dark"], ["light", "Light"]], cur, (v) => { setThemePref(v); redraw(); })),
      // [ui] colors is how many colors the terminal draws: the window
      // always has them all, so it is set here for the TUI, from the same
      // settings.toml.
      s ? field("Terminal colors (the TUI's)", select((s.colors || []).map((c) => [c, COLOR_WORDS[c] || c]), s.sidecar.colors, (v) => act({ do: "save_settings", sidecar: { colors: v } })), "[ui] colors, as /settings sets it. NO_COLOR still wins.") : null,
    ];
  },
};

// What each of [ui] colors' values means.
const COLOR_WORDS = { auto: "Auto: as the terminal says", truecolor: "Truecolor", "256": "256 colors", "16": "16 colors", mono: "No color" };

// The reasoning efforts a mode takes, in the TUI's words.
function effortOptions(s) {
  const words = { auto: "auto (the mode's own)", off: "off (the model decides)" };
  return (s.efforts || ["auto", "low", "medium", "high", "off"]).map((e) => [e, words[e] || e]);
}

// ── the window's theme ────────────────────────────────────────────────────

function themePref() { try { return localStorage.getItem("ryter-theme") || "system"; } catch (_) { return "system"; } }
function setThemePref(v) {
  try { localStorage.setItem("ryter-theme", v); } catch (_) { /* the choice lasts this window only */ }
  applyTheme(v);
}
function applyTheme(v) {
  const light = v === "light" || (v === "system" && window.matchMedia && window.matchMedia("(prefers-color-scheme: light)").matches);
  document.documentElement.dataset.theme = light ? "light" : "dark";
}
applyTheme(themePref());
if (window.matchMedia) window.matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => applyTheme(themePref()));

// Run a skill or command from the list, as the TUI's /skills runs one on
// Enter: asked for its arguments first when it takes some.
function runFromList(k) {
  const go = (args) => { closeSheet(); runSlash("/" + k.name + (args.trim() ? " " + args.trim() : "")); };
  if (!k.takes_arguments) { go(""); return; }
  const label = k.name === "rules" ? "What to remember" : "Arguments" + (k.arguments ? " " + k.arguments : "");
  promptDialog("Run /" + k.name, label, "", "Run", go);
}

// ── a file editor, for your skills and commands ───────────────────────────

function drawFile(f) {
  const area = el("textarea", { class: "commit-msg file-edit", spellcheck: "false" });
  area.value = f.text;
  showSheet("file", el("div", { class: "sheet", role: "dialog", "aria-label": f.name },
    sheetHead(f.name, f.path),
    el("div", { class: "sheet-body pad-body" }, area),
    el("div", { class: "sheet-foot" }, el("span", { class: "sheet-fill" }),
      el("button", { type: "button", class: "btn", onclick: () => openSettings("skills") }, "Back"),
      el("button", { type: "button", class: "btn btn-yes", onclick: () => { act({ do: "catalog_save", path: f.path, text: area.value }); openSettings("skills"); } }, "Save"))));
  setTimeout(() => area.focus(), 20);
}

// ── wiring ────────────────────────────────────────────────────────────────

listen("settings", (e) => {
  if (e.payload.token_shown) { ST.token = e.payload.token_shown; redraw(); return; }
  ST.snap = e.payload;
  // Your windows, for the model menu (app.js), which they win in.
  if (e.payload.overrides) {
    S.contextWindows = e.payload.overrides.context_windows || {};
    if (!$("model-menu").hidden && S.redrawModels) S.redrawModels();
  }
  if (e.payload.settings && typeof e.payload.settings.updating === "boolean") ST.updating = e.payload.settings.updating;
  redraw();
});
listen("update_now", (e) => { ST.updating = !!e.payload.running; paintUpdate(); });
listen("settings_test", (e) => { ST.tests[e.payload.name] = e.payload; redraw(); });
listen("settings_runtime", (e) => { ST.runtimes[e.payload.name] = e.payload; redraw(); });
listen("doctor", (e) => { ST.doctor = e.payload; redraw(); });
listen("storage", (e) => { ST.storage = e.payload; redraw(); });
listen("bug_report", (e) => { ST.bug.saving = false; ST.bug.result = e.payload; redraw(); });
listen("settings_file", (e) => drawFile(e.payload));
listen("bench", (e) => {
  const p = e.payload, b = ST.bench;
  const line = {
    start: () => { b.running = true; return `${p.tasks} tasks · sandbox ${p.sandbox} · ${p.dir}` + (p.note ? "\n" + p.note : ""); },
    model: () => `── ${p.model} (${p.connection}), ${p.index + 1} of ${p.total}`,
    task: () => `${p.index + 1}/${p.total} ${p.name}`,
    activity: () => `   ${p.what}`,
    spent: () => null,
    scoring: () => `   scoring ${p.name}`,
    finished: () => `   ${p.solved === true ? "✓ solved" : p.solved === false ? "✗ not solved" : "· unscored"} · ${p.usd != null ? "$" + p.usd.toFixed(3) : "$?.??"} · ${Math.round(p.seconds)}s${p.error ? " · " + p.error : ""}`,
    stopped: () => `stopped: ${p.why}`,
    done: () => { b.running = false; b.done = p; return p.headline; },
  }[p.step];
  const t = line ? line() : null;
  if (t) b.log.push(t);
  if (P.open === "settings" && ST.section === "benchmark") redraw();
  if (p.step === "done") toast("Benchmark: " + p.headline);
});

listen("notice", (e) => {
  // Switching connections here changes the model the chip shows.
  if (e.payload.model) { S.connection = e.payload.model.connection; S.model = e.payload.model.model; drawModel(); }
});
listen("agent", (e) => {
  if (e.payload.kind === "models_listed" && P.open === "settings" && ST.section === "models") redraw();
  if (e.payload.kind === "mcp_status" && ST.snap) {
    ST.snap.mcp.status = e.payload.servers || [];
    if (P.open === "settings" && ST.section === "mcp") redraw();
  }
});
$("settings-btn").addEventListener("click", () => openSettings());
