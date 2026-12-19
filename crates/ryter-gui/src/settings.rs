//! The window's settings: what the TUI's `/provider`, `/models`,
//! `/settings`, `/permissions`, `/hooks`, `/mcp`, `/skills`, `/rules`,
//! `/doctor` and `/storage` show and change. Each change is saved through the
//! same `ryter_core` call the TUI makes, then the worker is told with the
//! same [`Work`] (crates/ryter-tui/src/run/actions.rs has the TUI's side).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

use ryter_app::{LiveSettings, Work, host, overrides};
use ryter_core::config::{self, ConnectionConfig, resolve_secret};
use ryter_core::ids::ConnectionId;
use ryter_core::llm::Provider;
use ryter_core::{RoleModel, ToolsMode};

use super::{Session, models_changed, notice};

/// Everything the settings sheet shows.
pub const SETTINGS_EVENT: &str = "settings";
/// A connection's test: how its model list answered.
pub const TEST_EVENT: &str = "settings_test";
/// A local runtime's state: `{"name", "line", "reachable"}`.
pub const RUNTIME_EVENT: &str = "settings_runtime";
/// The doctor's checks.
pub const DOCTOR_EVENT: &str = "doctor";
/// A bug report was saved (its path and files), or why not.
pub const BUG_REPORT_EVENT: &str = "bug_report";
/// What sessions and checkpoints take up, and each cleanup's plan.
pub const STORAGE_EVENT: &str = "storage";
/// A skill's or command's file, to edit in the window.
pub const FILE_EVENT: &str = "settings_file";
/// A benchmark run's progress, step by step, and its end.
pub const BENCH_EVENT: &str = "bench";
/// Update now: `{"running": bool}` when it starts and when it ends; what it
/// did comes as a notice.
pub const UPDATE_EVENT: &str = "update_now";

/// Update now is running. One at a time, whichever window pressed it.
static UPDATING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The modes that can have a model of their own.
const MODES: [&str; 2] = ["plan", "build"];

/// Tell the page a bug report was saved, or why not: the `bug_report`
/// event its button waits on, and a notice.
fn report_saved(app: &AppHandle, saved: &Result<ryter_core::diag::bundle::Saved, String>) {
    let shown = report_shown(saved);
    let _ = app.emit(BUG_REPORT_EVENT, &shown);
    notice(app, shown["text"].as_str().unwrap_or_default());
}

fn report_shown(saved: &Result<ryter_core::diag::bundle::Saved, String>) -> Value {
    match saved {
        Ok(r) => {
            json!({ "ok": true, "path": r.path, "files": r.files, "text": ryter_app::diag::saved_line(r) })
        }
        Err(why) => json!({ "ok": false, "text": why }),
    }
}

/// The session as a bug report needs it, kept where a report can be saved
/// without the session's thread: that thread may be the one that crashed.
#[derive(Debug, Clone)]
pub struct Seen {
    /// `~/.ryter`.
    pub home: std::path::PathBuf,
    /// The project.
    pub cwd: std::path::PathBuf,
    /// The project's `.ryter/` is trusted.
    pub trusted: bool,
    /// The open session.
    pub session_id: String,
}

static SEEN: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);

/// Remember the session for [`report_alone`]. Called when it starts and
/// whenever another session opens.
pub fn seen(s: Seen) {
    // A thread that panicked holding the lock left nothing half-written.
    *SEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(s);
}

/// Save a bug report without the session's thread, which has ended (a
/// panic: its crash file is in the logs). The config is read again from
/// disk, since the session's copy went with its thread. Runs on a thread
/// of its own and answers as the session's thread would.
pub fn report_alone(app: AppHandle, v: Value) {
    std::thread::spawn(move || {
        let seen = SEEN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        report_saved(&app, &save_alone(seen.as_ref(), &v));
    });
}

/// [`report_alone`]'s work, apart from the window.
fn save_alone(seen: Option<&Seen>, v: &Value) -> Result<ryter_core::diag::bundle::Saved, String> {
    let Some(seen) = seen else {
        return Err("The session never started, so there is nothing to report from here: run ryter doctor in a terminal.".to_string());
    };
    let cfg = config::load_at(&seen.home, Some(&seen.cwd), seen.trusted)
        .map_err(|e| format!("The config didn't read, so no bug report was saved: {e}"))?;
    ryter_app::diag::save_report(&ryter_app::diag::Report {
        home: &seen.home,
        cwd: &seen.cwd,
        trusted: seen.trusted,
        sandbox: cfg
            .sandbox
            .profile()
            .unwrap_or(ryter_core::sandbox::SandboxProfile::Off),
        cfg: &cfg,
        program: "window",
        session_id: &seen.session_id,
        transcript: v.get("transcript").and_then(Value::as_bool) == Some(true),
        folder: str_of(v, "folder"),
    })
}

/// The sheet's picture: read from the session's config and Ryter's home.
pub fn snapshot(s: &Session) -> Value {
    let user: Vec<String> = config::user_connection_names(&s.home);
    let connections: Vec<Value> = s
        .cfg
        .connections
        .iter()
        .map(|(name, c)| {
            json!({
                "name": name,
                "kind": c.kind,
                "base_url": c.base_url,
                "model": c.default_model,
                "env_key": c.env_key,
                "has_key": config::has_secret(&s.cfg, name),
                "openrouter": c.is_openrouter(),
                "routing": c.routing,
                "removable": user.iter().any(|u| u == name),
                // A local runtime, whose state Connections asks.
                "local": ryter_core::llm::runtime::may_be_local(c),
                "active": *name == s.connection,
            })
        })
        .collect();
    let catalog = ryter_core::skill::load_catalog_with(
        &s.home,
        Some(&s.cwd),
        s.trusted,
        s.cfg.features.claude,
    );
    let own = |p: &Path| p.starts_with(&s.home);
    // Each with its front matter, as the TUI's /skills shows it, and
    // whether Run can send it: a name a built-in or a removed command
    // holds never runs, and `rules` is run with what to remember.
    let front = |rows: Vec<(&str, String)>| -> Vec<[String; 2]> {
        rows.into_iter().map(|(k, v)| [k.to_string(), v]).collect()
    };
    let skills: Vec<Value> = catalog
        .skills
        .iter()
        .map(|k| {
            let fronted = ryter_app::slash::FRONTS_SKILL.contains(&k.name.as_str());
            json!({
                "name": k.name, "description": k.description, "path": k.source,
                "kind": "skill", "own": own(&k.source),
                "front": front(k.front_matter()),
                "runs": k.user_invocable && (fronted || !ryter_app::slash::reserved(&k.name)),
                "takes_arguments": fronted || k.takes_arguments(),
                "arguments": ryter_core::skill::argument_hint(&k.arguments),
            })
        })
        .chain(catalog.commands.iter().map(|c| {
            json!({
                "name": c.name, "description": c.description, "path": c.source,
                "kind": "command", "own": own(&c.source),
                "front": front(c.front_matter()),
                "runs": !ryter_app::slash::reserved(&c.name),
                "takes_arguments": c.takes_arguments(),
                "arguments": ryter_core::skill::argument_hint(&c.arguments),
            })
        }))
        .collect();
    let rules_global = ryter_core::rules::read_with(&s.home, s.cfg.features.claude);
    let (project_rules_path, project_rules_label) = project_rules_file(&s.cwd);
    json!({
        "connections": connections,
        "active": { "connection": s.connection, "model": s.model },
        "search": {
            "provider": s.cfg.search.provider,
            "url": s.cfg.search.url,
            "has_key": config::has_search_key(&s.cfg.search),
        },
        "modes": MODES,
        "hats": s.cfg.hats,
        "reasoning": s.cfg.model_reasoning,
        // A model's own window and price, and the catalog (models.toml).
        "overrides": {
            "context_windows": s.cfg.context_windows,
            "pricing": s.cfg.pricing,
            "catalog": s.cfg.spend.catalog,
        },
        "settings": {
            "rounds": s.cfg.limits.rounds,
            "tools_mode": s.tools_mode,
            "web": s.cfg.features.web,
            "claude": s.cfg.features.claude,
            "open_pages": s.cfg.ui.open_pages,
            "receipts": s.cfg.ui.receipts,
            "sandbox": s.cfg.sandbox.profile,
            "update": s.cfg.update.mode,
            "update_window": s.cfg.update.window,
            "updating": UPDATING.load(std::sync::atomic::Ordering::Acquire),
            "mcp_inbound": s.cfg.mcp.inbound,
            "start_mode": s.cfg.ui.start_hat,
        },
        // The scout, check rounds, the map, each mode's reasoning effort
        // and the terminal's colors, as ryter-app saves them for both
        // screens.
        "sidecar": ryter_app::SidecarSettings::from_config(&s.cfg),
        // What the ignore files do, in the words /settings and /context use.
        "ignore_about": ryter_core::ryterignore::ABOUT,
        "efforts": ryter_app::sidecar_settings::EFFORTS,
        "colors": ryter_app::sidecar_settings::COLORS,
        // What names a session ([ui] session_titles, 0.76.0): the choices,
        // the row's name and each one's note, as /settings words them.
        "session_titles": {
            "row": ryter_app::sidecar_settings::SESSION_TITLES_ROW,
            "options": ryter_app::sidecar_settings::SESSION_TITLES
                .iter()
                .map(|v| json!({ "value": v, "note": ryter_app::sidecar_settings::session_titles_note(v) }))
                .collect::<Vec<_>>(),
        },
        // The prompt cache's rows (0.77.0): the TTL's choices and each
        // row's note, as /settings words them.
        "cache": ryter_app::wording::all()["cache"].clone(),
        // Desktop notifications' rows (0.78.0): the levels and each row's
        // note, as /settings words them.
        "notify": ryter_app::wording::all()["notify"].clone(),
        // Masking secret values (0.80.0): the row's name and its notes,
        // as /settings words them.
        "redact": ryter_app::wording::all()["redact"].clone(),
        "saved_output": ryter_app::wording::all()["saved_output"].clone(),
        // The log level and the bug report (Settings > Doctor), in the
        // words /settings and /doctor use.
        "diag": {
            "levels": ryter_core::diag::LEVELS,
            "log_note": ryter_app::diag::LOG_NOTE,
            "logs": ryter_core::diag::logs_dir(&s.home),
            "default_folder": ryter_app::diag::default_folder(&s.home),
            "save": ryter_app::diag::SAVE_LABEL,
            "about": ryter_app::diag::ABOUT,
            "transcript": ryter_app::diag::TRANSCRIPT_LABEL,
            "transcript_note": ryter_app::diag::TRANSCRIPT_NOTE,
        },
        "permissions": s.cfg.permissions,
        "hooks": s.cfg.hooks,
        // Every event a hook can listen for, described as /hooks
        // describes it, and what the timeout field takes.
        "hook_events": ryter_core::HookEvent::all()
            .iter()
            .map(|e| [e.as_str(), e.describe()])
            .collect::<Vec<_>>(),
        "hook_timeout": {
            "default": ryter_core::hooks::DEFAULT_TIMEOUT_SECS,
            "max": ryter_core::hooks::MAX_TIMEOUT_SECS,
            "fault": ryter_core::hooks::timeout_fault(),
        },
        "mcp": {
            // Env values stay here: the page gets their names only.
            "servers": overrides::masked_all(&s.cfg.mcp_servers),
            // Each server's arguments as the Edit form shows them, quoted
            // where one has spaces, so a save gives the same list back.
            "args_text": s.cfg.mcp_servers.iter()
                .map(|(n, c)| (n.clone(), overrides::args_text(&c.args)))
                .collect::<BTreeMap<_, _>>(),
            "status": s.mcp_status,
            "inbound": s.cfg.mcp.inbound,
            "bind": s.cfg.mcp.bind,
            "default_bind": host::DEFAULT_BIND,
            "listening": s.tcp,
            "socket": s.socket,
            "tokens": config::list_mcp_tokens(&s.home).into_keys().collect::<Vec<_>>(),
            "default_token": host::DEFAULT_TOKEN,
            "stdio": host::STDIO_COMMAND,
            "snippet": host::CLIENT_SNIPPET,
        },
        "skills": skills,
        "rules": {
            "global": rules_global.as_ref().map(|(_, t)| t.clone()).unwrap_or_default(),
            "global_writable": rules_global.as_ref().is_none_or(|(src, _)| src.writable()),
            "global_where": rules_global
                .as_ref()
                .map(|(src, _)| ryter_core::rules::shown_source(&s.home, src))
                .unwrap_or_else(|| ryter_core::rules::shown_target(&s.home)),
            "project": std::fs::read_to_string(&project_rules_path).unwrap_or_default(),
            "project_where": project_rules_label,
        },
        // No RYTER.md or AGENTS.md yet: Settings > Rules offers /init.
        "rules_missing": !project_rules_path.is_file(),
    })
}

/// The project's rules file: `RYTER.md`, or `AGENTS.md` when that is the
/// one there. Ryter reads them in that order (the TUI's `/rules` does the
/// same).
fn project_rules_file(root: &Path) -> (std::path::PathBuf, &'static str) {
    if !root.join("RYTER.md").is_file() && root.join("AGENTS.md").is_file() {
        (root.join("AGENTS.md"), "./AGENTS.md")
    } else {
        (root.join("RYTER.md"), "./RYTER.md")
    }
}

fn refresh(s: &Session, app: &AppHandle) {
    let _ = app.emit(SETTINGS_EVENT, &snapshot(s));
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn opt_str(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// One change from the sheet: `{"do": "...", ...}`.
pub fn act(s: &mut Session, app: &AppHandle, v: &Value) {
    let busy_refused = |s: &Session| {
        if s.turn.busy {
            notice(app, "A turn is running: wait for it, or stop it, first.");
            true
        } else {
            false
        }
    };
    match str_of(v, "do") {
        "get" => {}
        "use_connection" => {
            if busy_refused(s) {
                return;
            }
            use_connection(s, app, str_of(v, "name"));
        }
        "set_key" => {
            let name = str_of(v, "name").to_string();
            let key = str_of(v, "key");
            if key.trim().is_empty() {
                return notice(app, "The key is empty.");
            }
            match config::store_secret_at(&s.home, &name, key.trim()) {
                Ok(store) => {
                    notice(app, &format!("Key saved for {name} in {store}."));
                    if s.cfg.search.key_name() == Some(name.as_str()) {
                        let _ = s.engine.work.send(Work::ReloadSearch);
                    } else if !s.turn.busy {
                        use_connection(s, app, &name);
                    }
                }
                Err(e) => notice(app, &format!("Couldn't save the key: {e}")),
            }
        }
        "test_connection" => {
            let name = str_of(v, "name").to_string();
            runtime_states(s, app, Some(&name));
            test_connection(s, app, &name);
        }
        "runtime_states" => runtime_states(s, app, None),
        "list_models" => {
            let _ = s.engine.work.send(Work::ListAllModels);
        }
        "add_connection" => add_connection(s, app, v),
        "remove_connection" => {
            let name = str_of(v, "name").to_string();
            if !config::user_connection_names(&s.home).contains(&name) {
                return notice(
                    app,
                    &format!("{name} is defined in config.toml: remove it there."),
                );
            }
            if name == s.connection {
                return notice(app, "Switch to another connection first.");
            }
            let mut user = config::load_user_connections(&s.home);
            user.remove(&name);
            if let Err(e) = config::save_user_connections(&s.home, &user) {
                return notice(app, &e.to_string());
            }
            let mut routing = config::load_routing(&s.home);
            if routing.remove(&name).is_some() {
                let _ = config::save_routing(&s.home, &routing);
            }
            s.cfg.connections.remove(&name);
            let _ = s
                .engine
                .work
                .send(Work::SetConnections(s.cfg.connections.clone()));
            notice(app, &format!("Removed {name}."));
        }
        "set_search" => {
            let mut cfg = s.cfg.clone();
            cfg.search.provider = str_of(v, "provider").to_string();
            cfg.search.url = opt_str(v, "url");
            if let Err(e) = config::save_settings(&s.home, &cfg) {
                return notice(app, &e.to_string());
            }
            s.cfg.search = cfg.search;
            let _ = s.engine.work.send(Work::SetSearch(s.cfg.search.clone()));
        }
        "set_model_all" => {
            if busy_refused(s) {
                return;
            }
            let connection = str_of(v, "connection").to_string();
            let model = str_of(v, "model").to_string();
            set_model_all(s, app, connection, model);
        }
        "set_mode_model" => {
            let role = str_of(v, "role").to_string();
            if !MODES.contains(&role.as_str()) {
                return;
            }
            match (opt_str(v, "connection"), opt_str(v, "model")) {
                (Some(c), Some(m)) if !(c == s.connection && m.trim() == s.model) => {
                    // A listed id, or one typed under "Use a model id",
                    // taken as the TUI's /models takes a typed one.
                    let m = match chosen_model(&s.cfg, &c, &m) {
                        Ok(m) => m,
                        Err(why) => return notice(app, &why),
                    };
                    // Tried when chosen, as the TUI's /models tries a
                    // mode's model.
                    s.engine.checks.check(&s.cfg, &role, &c, &m);
                    s.cfg.hats.insert(
                        role,
                        RoleModel {
                            connection: Some(c),
                            model: Some(m),
                        },
                    );
                }
                // The model every mode uses, or "default": the mode follows.
                _ => {
                    s.cfg.hats.remove(&role);
                }
            }
            save_hats(s, app);
            models_changed(s, app);
        }
        "set_reasoning" => {
            let model = str_of(v, "model").to_string();
            let level = opt_str(v, "level");
            // That model's row alone: a trusted project's levels are in
            // the map, never the user's to save (#249).
            if let Err(e) = config::save_model_reasoning_for(&s.home, &model, level.as_deref()) {
                return notice(app, &e.to_string());
            }
            match level {
                Some(l) => s.cfg.model_reasoning.insert(model, l),
                None => s.cfg.model_reasoning.remove(&model),
            };
            let _ = s
                .engine
                .work
                .send(Work::SetModelReasoning(s.cfg.model_reasoning.clone()));
        }
        "save_settings" => save_settings(s, app, v),
        // Not refused while a turn runs: it only replaces the programs on
        // disk, and this one keeps running until it restarts.
        "update_now" => update_now(s, app),
        "permissions" => {
            let Ok(p) = serde_json::from_value::<ryter_core::permissions::Permissions>(
                v.get("permissions").cloned().unwrap_or_default(),
            ) else {
                return notice(app, "Those rules didn't read: each is allow, ask or deny.");
            };
            if let Err(e) = config::save_permissions(&s.home, &p) {
                return notice(app, &e.to_string());
            }
            s.cfg.permissions = p.clone();
            let _ = s.engine.work.send(Work::SetPermissions { permissions: p });
        }
        "hooks" => {
            let Ok(h) = serde_json::from_value::<Vec<ryter_core::HookConfig>>(
                v.get("hooks").cloned().unwrap_or_default(),
            ) else {
                return notice(
                    app,
                    "A hook didn't read: it needs an event and a command or a URL.",
                );
            };
            // Checked as the TUI's /hooks checks the hook it adds: a URL
            // hook needs an http(s):// address, and every hook a command or
            // a URL. Hooks already saved aren't checked again, so one Ryter
            // can't run can still be removed.
            if let Err(why) = ryter_core::hooks::check_new_hooks(&s.cfg.hooks, &h) {
                return notice(app, &format!("That hook wasn't saved: {why}."));
            }
            // The user's hooks as the page left them, the trusted
            // project's as they were loaded (#237): the page lists both,
            // but a project's hook is never saved, and never dropped here.
            let h = config::with_project_hooks(&s.cfg.hooks, h);
            if let Err(e) = config::save_hooks(&s.home, &h) {
                return notice(app, &e.to_string());
            }
            s.cfg.hooks = h.clone();
            let _ = s.engine.work.send(Work::SetHooks { hooks: h });
        }
        "mcp" => {
            // The list as the page holds it, env values masked: each one
            // not typed again is kept from what is saved.
            let servers = match serde_json::from_value::<BTreeMap<String, overrides::ServerEdit>>(
                v.get("servers").cloned().unwrap_or_default(),
            )
            .map_err(|_| "it needs a command".to_string())
            .and_then(|edits| overrides::merge_servers(&s.cfg.mcp_servers, &edits))
            {
                Ok(servers) => servers,
                Err(why) => return notice(app, &format!("A server didn't read: {why}.")),
            };
            s.cfg.mcp_servers = servers.clone();
            if let Some(on) = v.get("inbound").and_then(Value::as_bool) {
                s.cfg.mcp.inbound = on;
            }
            if let Err(e) = config::save_mcp(&s.home, &s.cfg) {
                return notice(app, &e.to_string());
            }
            let _ = s.engine.work.send(Work::SetMcp { servers });
        }
        "mcp_token" => {
            // A new token for an MCP client, or a new value for one: shown
            // once, as /mcp does.
            let name = opt_str(v, "name").unwrap_or_else(|| host::DEFAULT_TOKEN.into());
            let token = match host::rotate_token(&s.home, &name) {
                Ok((token, _)) => token,
                Err(e) => return notice(app, &e),
            };
            let _ = app.emit(
                SETTINGS_EVENT,
                &json!({ "token_shown": { "name": name, "token": token } }),
            );
        }
        "mcp_token_reveal" => {
            // `v` in the TUI's /mcp: the token in the clear, on asking.
            let name = opt_str(v, "name").unwrap_or_else(|| host::DEFAULT_TOKEN.into());
            let Some(token) = config::list_mcp_tokens(&s.home).remove(&name) else {
                return notice(app, &format!("There is no token called {name}."));
            };
            let _ = app.emit(
                SETTINGS_EVENT,
                &json!({ "token_shown": { "name": name, "token": token } }),
            );
            return;
        }
        "mcp_edit" => mcp_edit(s, app, v),
        "set_window" => {
            let model = str_of(v, "model").to_string();
            let window = match overrides::parse_window(str_of(v, "window")) {
                Ok(w) => w,
                Err(why) => return notice(app, &format!("That window wasn't saved: {why}.")),
            };
            let saved = overrides::save_window(&s.home, Some(&s.cwd), s.trusted, &model, window);
            overrides_saved(s, app, saved);
        }
        "set_price" => {
            let model = str_of(v, "model").to_string();
            let price = match price_of(v) {
                Ok(p) => p,
                Err(why) => return notice(app, &format!("That price wasn't saved: {why}.")),
            };
            let saved = overrides::save_price(&s.home, Some(&s.cwd), s.trusted, &model, price);
            overrides_saved(s, app, saved);
        }
        "set_catalog" => {
            let on = v.get("on").and_then(Value::as_bool).unwrap_or(true);
            let saved = overrides::save_catalog(&s.home, Some(&s.cwd), s.trusted, on);
            let ok = saved.is_ok();
            overrides_saved(s, app, saved);
            if ok && on {
                overrides::pull_catalog(s.home.clone(), s.engine.work.clone());
            }
        }
        "mcp_reconnect" => {
            let name = str_of(v, "name").to_string();
            if !s.cfg.mcp_servers.contains_key(&name) {
                return notice(app, &format!("No MCP server called {name}."));
            }
            let _ = s.engine.work.send(Work::ReconnectMcp { name });
            return;
        }
        "mcp_bind" => mcp_bind(s, app, opt_str(v, "bind")),
        "skill_new" => {
            match ryter_core::write_skill(&s.home, str_of(v, "name"), str_of(v, "description")) {
                Ok(p) => open_file(app, &p),
                Err(e) => return notice(app, &e.to_string()),
            }
        }
        "command_new" => match ryter_core::write_command(&s.home, str_of(v, "name"), "") {
            Ok(p) => open_file(app, &p),
            Err(e) => return notice(app, &e.to_string()),
        },
        "catalog_open" => {
            let Some(p) = own_catalog_file(&s.home, str_of(v, "path")) else {
                return notice(
                    app,
                    "Only your own skills and commands, under ~/.ryter, open here.",
                );
            };
            open_file(app, &p);
        }
        "catalog_save" => {
            let Some(p) = own_catalog_file(&s.home, str_of(v, "path")) else {
                return notice(
                    app,
                    "Only your own skills and commands, under ~/.ryter, are written here.",
                );
            };
            if let Err(e) = std::fs::write(&p, str_of(v, "text")) {
                return notice(app, &format!("Couldn't save it: {e}"));
            }
            notice(app, "Saved.");
        }
        "catalog_remove" => {
            if let Err(e) = ryter_core::remove_catalog_entry(&s.home, Path::new(str_of(v, "path")))
            {
                return notice(app, &e.to_string());
            }
        }
        "rules_save" => {
            let text = str_of(v, "text");
            let saved = match str_of(v, "scope") {
                "project" => {
                    let (path, _) = project_rules_file(&s.cwd);
                    std::fs::write(&path, text).map_err(|e| e.to_string())
                }
                _ => ryter_core::rules::save(&s.home, text).map_err(|e| e.to_string()),
            };
            match saved {
                Ok(()) => notice(app, "Rules saved: the next message reads them."),
                Err(e) => return notice(app, &format!("Couldn't save the rules: {e}")),
            }
        }
        "doctor" => {
            // The same report as the TUI's /doctor and `ryter doctor`
            // (ryter-app's doctor), drawn by the sheet.
            let mut report = ryter_app::doctor::report(&ryter_app::doctor::Opts {
                home: &s.home,
                cwd: &s.cwd,
                trusted: s.trusted,
                sandbox: s
                    .cfg
                    .sandbox
                    .profile()
                    .unwrap_or(ryter_core::sandbox::SandboxProfile::Off),
                connection: &s.connection,
            });
            // The active connection is reached on a thread of its own, as
            // the TUI does: its row waits, the rest show at once, and the
            // whole report comes again when it answers.
            let _ = app.emit(DOCTOR_EVENT, &ryter_app::doctor::json(&report));
            let cfg = s.cfg.clone();
            let connection = s.connection.clone();
            let app = app.clone();
            std::thread::spawn(move || {
                ryter_app::doctor::answer(
                    &mut report,
                    ryter_core::doctor::reach(&cfg, &connection),
                );
                let _ = app.emit(DOCTOR_EVENT, &ryter_app::doctor::json(&report));
            });
            return;
        }
        "storage" => {
            let _ = app.emit(STORAGE_EVENT, &storage_view(s));
            return;
        }
        "bug_report" => {
            let saved = ryter_app::diag::save_report(&ryter_app::diag::Report {
                home: &s.home,
                cwd: &s.cwd,
                trusted: s.trusted,
                sandbox: s
                    .cfg
                    .sandbox
                    .profile()
                    .unwrap_or(ryter_core::sandbox::SandboxProfile::Off),
                cfg: &s.cfg,
                program: "window",
                session_id: &s.session_id,
                transcript: v.get("transcript").and_then(Value::as_bool) == Some(true),
                folder: str_of(v, "folder"),
            });
            return report_saved(app, &saved);
        }
        "storage_clean" => {
            let Some(cleanup) = cleanup_of(v) else {
                return;
            };
            let now = now_ms();
            let report = match ryter_core::storage::report(&s.home, &s.cwd, now) {
                Ok(r) => r,
                Err(e) => return notice(app, &e.to_string()),
            };
            let plan = ryter_core::storage::plan(&report, cleanup, Some(&s.session_id));
            match ryter_core::storage::apply(&s.home, &plan, now) {
                Ok(done) => notice(app, &format!("Storage · {}", done.summary())),
                Err(e) => notice(app, &format!("The cleanup stopped: {e}")),
            }
            let _ = app.emit(STORAGE_EVENT, &storage_view(s));
            let _ = app.emit(super::SESSIONS_EVENT, &super::sessions(&s.home, &s.cwd));
            return;
        }
        "set_routing" => {
            let name = str_of(v, "name").to_string();
            if !s.cfg.connections.contains_key(&name) {
                return notice(app, &format!("No connection called {name}."));
            }
            let routing = match v.get("routing") {
                None | Some(Value::Null) => None,
                Some(r) => match serde_json::from_value::<ryter_core::RoutingConfig>(r.clone()) {
                    // The rules OpenRouter applies anyway are no rules.
                    Ok(r) if r == ryter_core::RoutingConfig::default() => None,
                    Ok(r) => Some(Box::new(r)),
                    Err(e) => return notice(app, &format!("Those rules didn't read: {e}")),
                },
            };
            // Saved first, applied after, as the TUI does; a clear is saved
            // as an empty table so config.toml's rules can't come back.
            let mut file = config::load_routing(&s.home);
            file.insert(
                name.clone(),
                routing.as_deref().cloned().unwrap_or_default(),
            );
            if let Err(e) = config::save_routing(&s.home, &file) {
                return notice(app, &e.to_string());
            }
            if let Some(c) = s.cfg.connections.get_mut(&name) {
                c.routing = routing.clone();
            }
            let _ = s.engine.work.send(Work::SetRouting {
                name: name.clone(),
                routing,
            });
            notice(
                app,
                &format!("{name}: routing saved to ~/.ryter/routing.toml."),
            );
        }
        "bench_start" => {
            start_bench(s, app, v);
            return;
        }
        "bench_cancel" => {
            if let Some(c) = s.bench.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                c.cancel();
                notice(app, "Stopping the benchmark after the task that's running.");
            }
            return;
        }
        other => return notice(app, &format!("The window doesn't know “{other}”.")),
    }
    refresh(s, app);
}

/// Inbound MCP over TCP on `bind`, or off: saved to `mcp.toml` as the
/// TUI's `/mcp` saves it, and listening from now when it can. An address
/// Ryter won't listen on is refused before it is saved. TCP comes back at
/// the next start only with inbound MCP on, so turning TCP on turns that
/// on too. A token is made first when there is none, and shown, since TCP
/// needs one. Off stops listening at the next start, as in the TUI.
/// A price from the page's four fields, as the TUI's one line reads.
fn price_of(v: &Value) -> Result<Option<ryter_core::PriceOverride>, String> {
    overrides::price_from(
        str_of(v, "input"),
        str_of(v, "output"),
        str_of(v, "cached"),
        str_of(v, "cache_write"),
    )
}

/// After a window, price or catalog save: the session and the worker take
/// what is in effect now, as the TUI's do.
fn overrides_saved(s: &mut Session, app: &AppHandle, saved: Result<overrides::Saved, String>) {
    match saved {
        Ok(saved) => {
            saved.now.apply(&mut s.cfg);
            let _ = s.engine.work.send(Work::SetModelOverrides(saved.now));
            if let Some(n) = saved.note {
                notice(app, &format!("{}{}.", n[..1].to_uppercase(), &n[1..]));
            }
        }
        Err(e) => notice(app, &e),
    }
}

/// An MCP server from the page's form: `{was, server}`.
fn server_edit_of(v: &Value) -> Result<(Option<String>, overrides::ServerEdit), String> {
    let was = opt_str(v, "was");
    let mut edit: overrides::ServerEdit =
        serde_json::from_value(v.get("server").cloned().unwrap_or_default())
            .map_err(|_| "it needs a name and a command".to_string())?;
    // The page sends the timeout and the arguments as typed.
    if let Some(t) = v.get("timeout").and_then(Value::as_str) {
        edit.timeout_secs = overrides::parse_timeout(t)?;
    }
    if let Some(a) = v.get("args").and_then(Value::as_str) {
        edit.args = overrides::parse_args(a)?;
    }
    Ok((was, edit))
}

/// Settings > MCP's Add and Edit: saved as the TUI's /mcp saves, and every
/// server started again, the edited one with what was saved.
fn mcp_edit(s: &mut Session, app: &AppHandle, v: &Value) {
    let (was, edit) = match server_edit_of(v) {
        Ok(x) => x,
        Err(why) => return notice(app, &format!("That server wasn't saved: {why}.")),
    };
    let mut servers = s.cfg.mcp_servers.clone();
    let name = match overrides::edit_server(&mut servers, was.as_deref(), &edit) {
        Ok(n) => n,
        Err(why) => return notice(app, &format!("That server wasn't saved: {why}.")),
    };
    s.cfg.mcp_servers = servers.clone();
    if let Err(e) = config::save_mcp(&s.home, &s.cfg) {
        return notice(app, &e.to_string());
    }
    let _ = s.engine.work.send(Work::SetMcp { servers });
    notice(
        app,
        &if was.is_some() {
            format!("Saved {name}; reconnecting.")
        } else {
            format!("Added {name}.")
        },
    );
}

fn mcp_bind(s: &mut Session, app: &AppHandle, bind: Option<String>) {
    let bind = bind.map(|b| b.trim().to_string());
    if let Some(b) = &bind {
        if let Err(e) = host::check_bind(b) {
            return notice(
                app,
                &format!("Inbound MCP over TCP: {e}. Nothing was saved."),
            );
        }
    }
    let inbound_was = s.cfg.mcp.inbound;
    let bind_was = std::mem::replace(&mut s.cfg.mcp.bind, bind.clone());
    if bind.is_some() {
        s.cfg.mcp.inbound = true;
    }
    if let Some(p) = &s.socket {
        s.cfg.mcp.socket = Some(p.display().to_string());
    }
    if let Err(e) = config::save_mcp(&s.home, &s.cfg) {
        s.cfg.mcp.inbound = inbound_was;
        s.cfg.mcp.bind = bind_was;
        return notice(app, &e.to_string());
    }
    if bind.is_some() && !inbound_was {
        notice(
            app,
            "Inbound MCP is on too: TCP listens at each start only with it on.",
        );
    }
    let Some(bind) = bind else {
        if s.tcp.is_some() {
            notice(app, "TCP is off from the next start.");
        }
        return;
    };
    if let Some(on) = &s.tcp {
        if *on != bind {
            notice(
                app,
                &format!("Listening on {on} until the next start, then on {bind}."),
            );
        }
        return;
    }
    let tokens = match host::ensure_token(&s.home) {
        Ok((tokens, made)) => {
            if made {
                if let Some(t) = tokens.get(host::DEFAULT_TOKEN) {
                    let _ = app.emit(
                        SETTINGS_EVENT,
                        &json!({ "token_shown": { "name": host::DEFAULT_TOKEN, "token": t } }),
                    );
                }
            }
            tokens.into_values().collect()
        }
        Err(e) => return notice(app, &e),
    };
    match host::listen_tcp(&bind, tokens, s.engine.host.clone()) {
        Ok(()) => {
            s.tcp = Some(bind.clone());
            notice(app, &format!("Inbound MCP listening on {bind}."));
        }
        Err(e) => notice(app, &format!("Inbound MCP over TCP: {e}")),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn route(s: &Session) -> config::LastRoute {
    config::LastRoute {
        connection: s.connection.clone(),
        model: s.model.clone(),
        context_length: None,
        input_per_million: None,
        output_per_million: None,
    }
}

/// Switch the session to `name` on its default model, as the TUI's
/// `/provider` does: with no key there, say so.
fn use_connection(s: &mut Session, app: &AppHandle, name: &str) {
    let Some(conn) = s.cfg.connections.get(name).cloned() else {
        return notice(app, &format!("No connection called {name}."));
    };
    match resolve_secret(&s.cfg, &ConnectionId::new(name)) {
        Ok(key) => {
            let model = conn
                .default_model
                .clone()
                .or_else(|| s.cfg.all_hats.model.clone())
                .unwrap_or_else(|| "grok-4.6".into());
            s.connection = name.to_string();
            s.model = model.clone();
            let _ = config::save_route(&s.home, &route(s));
            let _ = s.engine.work.send(Work::Reconnect {
                name: name.to_string(),
                model: model.clone(),
                key,
            });
            let _ = s.engine.work.send(Work::ListModels);
            models_changed(s, app);
            let _ = app.emit(
                super::NOTICE_EVENT,
                &json!({ "text": format!("Using {name} · {model}"), "model": { "connection": name, "model": model } }),
            );
        }
        Err(_) => notice(app, &format!("{name} has no key yet: set one to use it.")),
    }
}

/// A model chosen in the window, for every mode or one: the id as
/// ryter-app's `typed_model_id` takes it (trimmed at the ends, the spaces
/// inside kept: "Qwen 3 8B Instruct"), on a connection that exists. `Err`
/// is the line the window shows.
fn chosen_model(cfg: &config::Config, connection: &str, model: &str) -> Result<String, String> {
    let model = ryter_app::typed_model_id(model)
        .map_err(|why| format!("That model wasn't chosen: {why}."))?;
    if !cfg.connections.contains_key(connection) {
        return Err(format!("No connection called {connection}."));
    }
    Ok(model)
}

/// The model for every mode, from Settings or the model chip, as the TUI's
/// `/model`: the session moves to it, the modes that had their own follow
/// it again, and a line says which did.
pub fn set_model_all(s: &mut Session, app: &AppHandle, connection: String, model: String) {
    // A row's id, or one typed into "Use model id…": taken as the TUI's
    // /models takes a typed one.
    let model = match chosen_model(&s.cfg, &connection, &model) {
        Ok(m) => m,
        Err(why) => return notice(app, &why),
    };
    let Ok(key) = resolve_secret(&s.cfg, &ConnectionId::new(&connection)) else {
        return notice(
            app,
            &format!("{connection} has no API key: add one in Settings, under Connections."),
        );
    };
    s.connection = connection.clone();
    s.model = model.clone();
    let own: Vec<&str> = MODES
        .into_iter()
        .filter(|m| s.cfg.hats.get(*m).is_some_and(RoleModel::is_override))
        .collect();
    if MODES.iter().any(|m| s.cfg.hats.contains_key(*m)) {
        for m in MODES {
            s.cfg.hats.remove(m);
        }
        save_hats(s, app);
    }
    let _ = config::save_route(&s.home, &route(s));
    // Tried when chosen, as the TUI's /models tries it: a model the
    // account can't use says so now, not on the first message.
    s.engine
        .checks
        .check(&s.cfg, "all modes", &connection, &model);
    let _ = s.engine.work.send(Work::Reconnect {
        name: connection,
        model: model.clone(),
        key,
    });
    models_changed(s, app);
    if !own.is_empty() {
        notice(
            app,
            &format!("model · {model}{}", ryter_app::followed(&own)),
        );
    }
}

fn save_hats(s: &mut Session, app: &AppHandle) {
    if let Err(e) = config::save_hats(&s.home, &s.cfg.hats) {
        notice(app, &e.to_string());
    }
    let _ = s.engine.work.send(Work::SetHats {
        hats: s.cfg.hats.clone(),
    });
}

/// Ask each local connection's runtime (or only `only`'s) how it stands,
/// each on a thread of its own, as the TUI's `/provider` does on opening.
/// The answers come back as [`RUNTIME_EVENT`]. Cloud connections are never
/// asked.
fn runtime_states(s: &Session, app: &AppHandle, only: Option<&str>) {
    for (name, conn) in &s.cfg.connections {
        if only.is_some_and(|o| o != name) || !ryter_core::llm::runtime::may_be_local(conn) {
            continue;
        }
        let key = resolve_secret(&s.cfg, &ConnectionId::new(name)).unwrap_or_default();
        let (app, conn, name) = (app.clone(), conn.clone(), name.clone());
        std::thread::spawn(move || {
            if let Some(st) = ryter_core::llm::runtime::state_blocking(&conn, &key) {
                let _ = app.emit(
                    RUNTIME_EVENT,
                    &json!({ "name": name, "line": st.line, "reachable": st.reachable }),
                );
            }
        });
    }
}

/// A connection's model list, timed, on a thread of its own, as the TUI's
/// test does. The answer comes back as [`TEST_EVENT`].
fn test_connection(s: &Session, app: &AppHandle, name: &str) {
    let Some(conn) = s.cfg.connections.get(name).cloned() else {
        return;
    };
    let key = resolve_secret(&s.cfg, &ConnectionId::new(name)).ok();
    let name = name.to_string();
    let app = app.clone();
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let out = match key {
            None => Err("no key: set one first".to_string()),
            Some(key) => tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())
                .and_then(|rt| {
                    rt.block_on(async {
                        ryter_core::http_provider(&conn, key)
                            .list_models()
                            .await
                            .map_err(|e| e.to_string())
                    })
                }),
        };
        let ms = started.elapsed().as_millis() as u64;
        let _ = app.emit(
            TEST_EVENT,
            &match out {
                Ok(models) => json!({ "name": name, "ok": true, "ms": ms, "models": models.len() }),
                Err(e) => json!({ "name": name, "ok": false, "ms": ms, "error": e }),
            },
        );
    });
}

fn add_connection(s: &mut Session, app: &AppHandle, v: &Value) {
    let name = str_of(v, "name").trim().to_string();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return notice(app, "A connection's name is letters, digits, - and _.");
    }
    if s.cfg.connections.contains_key(&name) {
        return notice(app, &format!("There's already a connection called {name}."));
    }
    let mut conn: ConnectionConfig = match ryter_core::connection_template(str_of(v, "kind")) {
        Ok(c) => c,
        Err(e) => return notice(app, &e.to_string()),
    };
    if let Some(url) = opt_str(v, "base_url") {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return notice(
                app,
                "The address starts with https:// (or http:// for a local server).",
            );
        }
        conn.base_url = url;
    }
    conn.env_key = opt_str(v, "env_key").or(conn.env_key);
    conn.default_model = opt_str(v, "model").or(conn.default_model);
    let mut user = config::load_user_connections(&s.home);
    user.insert(name.clone(), conn.clone());
    if let Err(e) = config::save_user_connections(&s.home, &user) {
        return notice(app, &e.to_string());
    }
    s.cfg.connections.insert(name.clone(), conn);
    let _ = s
        .engine
        .work
        .send(Work::SetConnections(s.cfg.connections.clone()));
    notice(app, &format!("Added {name}."));
}

fn save_settings(s: &mut Session, app: &AppHandle, v: &Value) {
    // Built on a copy and kept only once it's saved: a value that doesn't
    // read, or a save that fails, leaves the session's config as it was,
    // so a later save can't write what this one refused.
    let mut cfg = s.cfg.clone();
    let g = |k: &str| v.get(k);
    if let Some(r) = g("rounds").and_then(Value::as_u64) {
        cfg.limits.rounds = u32::try_from(r).unwrap_or(u32::MAX);
    }
    if let Some(b) = g("web").and_then(Value::as_bool) {
        cfg.features.web = b;
    }
    if let Some(b) = g("claude").and_then(Value::as_bool) {
        cfg.features.claude = b;
    }
    if let Some(b) = g("open_pages").and_then(Value::as_bool) {
        cfg.ui.open_pages = b;
    }
    if let Some(b) = g("receipts").and_then(Value::as_bool) {
        cfg.ui.receipts = b;
    }
    if let Some(b) = g("mcp_inbound").and_then(Value::as_bool) {
        cfg.mcp.inbound = b;
    }
    if let Some(p) = opt_str(v, "sandbox") {
        if p.parse::<ryter_core::sandbox::SandboxProfile>().is_err() {
            return notice(app, &format!("No sandbox profile called {p}."));
        }
        cfg.sandbox.profile = p;
    }
    if let Err(why) = read_update(&mut cfg.update, v) {
        return notice(app, why);
    }
    if let Some(m) = opt_str(v, "start_mode") {
        cfg.ui.start_hat = m;
    }
    let tools = match opt_str(v, "tools_mode") {
        Some(m) => match ToolsMode::parse(&m) {
            Some(t) => Some(t),
            None => return notice(app, &format!("No tools mode called {m}.")),
        },
        None => None,
    };
    if let Some(t) = tools {
        cfg.tools_mode = t.as_str().to_string();
    }
    // The settings once config.toml-only, checked and saved by the code
    // the TUI saves them with, in one write with the rest.
    let sidecar = read_sidecar(&cfg, v);
    if let Err(why) = ryter_app::sidecar_settings::save(&s.home, &mut cfg, &sidecar) {
        return notice(app, &why);
    }
    s.cfg = cfg;
    if let Some(t) = tools {
        s.tools_mode = t.as_str().to_string();
        let _ = s.engine.work.send(Work::SetTools { mode: t });
    }
    let _ = s.engine.work.send(Work::SetSettings(LiveSettings {
        rounds: s.cfg.limits.rounds,
        web: s.cfg.features.web,
        claude: s.cfg.features.claude,
        open_pages: s.cfg.ui.open_pages,
    }));
    let _ = s.engine.work.send(Work::SetSidecarSettings(Box::new(
        ryter_app::SidecarSettings::from_config(&s.cfg),
    )));
    // A row of Models or Appearance sends its one value alone.
    let only_sidecar = v
        .as_object()
        .is_some_and(|o| o.keys().all(|k| k == "do" || k == "sidecar"));
    notice(
        app,
        if only_sidecar {
            "Saved to ~/.ryter/settings.toml."
        } else {
            "Settings saved. The sandbox and inbound MCP take effect the next time Ryter starts."
        },
    );
}

/// The sheet's scout, check rounds, map, reasoning efforts and colors over
/// what `cfg` has: a key the sheet didn't send keeps its value. The scout's
/// connection and model are sent together: an empty or missing pair is
/// the calling mode's model.
fn read_sidecar(cfg: &config::Config, v: &Value) -> ryter_app::SidecarSettings {
    let mut out = ryter_app::SidecarSettings::from_config(cfg);
    let Some(x) = v.get("sidecar").filter(|x| x.is_object()) else {
        return out;
    };
    let num = |k: &str| x.get(k).and_then(Value::as_u64);
    if x.get("scout_model").is_some() || x.get("scout_connection").is_some() {
        out.scout_connection = opt_str(x, "scout_connection");
        out.scout_model = opt_str(x, "scout_model");
    }
    if let Some(n) = num("scout_rounds") {
        out.scout_rounds = u32::try_from(n).unwrap_or(u32::MAX);
    }
    if let Some(n) = num("check_rounds") {
        out.check_rounds = u32::try_from(n).unwrap_or(u32::MAX);
    }
    if let Some(n) = num("map_chars") {
        out.map_chars = usize::try_from(n).unwrap_or(usize::MAX);
    }
    if let Some(n) = num("saved_output_mb") {
        out.saved_output_mb = n;
    }
    if let Some(e) = x.get("reasoning_effort").and_then(Value::as_object) {
        for (mode, level) in e {
            if let Some(l) = level.as_str() {
                out.reasoning_effort.insert(mode.clone(), l.to_string());
            }
        }
    }
    if let Some(c) = opt_str(x, "colors") {
        out.colors = c;
    }
    if let Some(b) = x.get("ryterignore").and_then(Value::as_bool) {
        out.ryterignore = b;
    }
    if let Some(b) = x.get("other_ignores").and_then(Value::as_bool) {
        out.other_ignores = b;
    }
    if let Some(l) = opt_str(x, "log_level") {
        out.log_level = l;
    }
    if let Some(t) = opt_str(x, "session_titles") {
        out.session_titles = t;
    }
    // The prompt cache's rows (0.77.0): the save checks the TTL's word.
    if let Some(t) = opt_str(x, "cache_ttl") {
        out.cache_ttl = t;
    }
    if let Some(b) = x.get("keep_warm").and_then(Value::as_bool) {
        out.keep_warm = b;
    }
    // Desktop notifications (0.78.0): the save checks the level's word.
    if let Some(n) = opt_str(x, "notify") {
        out.notify = n;
    }
    if let Some(b) = x.get("notify_unfocused_only").and_then(Value::as_bool) {
        out.notify_unfocused_only = b;
    }
    // Masking secret values (0.80.0).
    if let Some(b) = x.get("redact").and_then(Value::as_bool) {
        out.redact = b;
    }
    // The network rows: an empty one (or null) is none set; the save
    // checks and tidies them.
    for (key, into) in [
        ("ca_file", &mut out.ca_file),
        ("proxy", &mut out.proxy),
        ("no_proxy", &mut out.no_proxy),
        ("browser", &mut out.browser),
    ] {
        if let Some(v) = x.get(key) {
            *into = v
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string);
        }
    }
    out
}

/// The sheet's two update choices, into `update`; what's wrong, if one
/// doesn't read.
fn read_update(update: &mut config::UpdateConfig, v: &Value) -> Result<(), &'static str> {
    if let Some(u) = v.get("update") {
        update.mode =
            serde_json::from_value(u.clone()).map_err(|_| "Updates is install, notify or off.")?;
    }
    if let Some(w) = v.get("update_window") {
        update.window =
            serde_json::from_value(w.clone()).map_err(|_| "Adding the window is auto or never.")?;
    }
    Ok(())
}

/// What `ryter update` does, on a thread of its own: the sheet's button
/// shows it running, a second press meanwhile does nothing, and what it did
/// comes as a notice. Run from the window, it updates the TUI beside it
/// too, and never adds one that isn't there.
fn update_now(s: &Session, app: &AppHandle) {
    use std::sync::atomic::Ordering;
    if UPDATING.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = app.emit(UPDATE_EVENT, &json!({ "running": true }));
    let window = s.cfg.update.window;
    let app = app.clone();
    std::thread::spawn(move || {
        let said = ryter_core::update::run_now(window).unwrap_or_else(|e| e.to_string());
        UPDATING.store(false, Ordering::Release);
        let _ = app.emit(UPDATE_EVENT, &json!({ "running": false }));
        notice(&app, &said);
    });
}

fn cleanup_of(v: &Value) -> Option<ryter_core::storage::Cleanup> {
    use ryter_core::storage::Cleanup;
    match str_of(v, "cleanup") {
        "unreachable" => Some(Cleanup::Unreachable),
        "copies" => Some(Cleanup::Copies),
        "older" => Some(Cleanup::OlderThan(
            v.get("days")
                .and_then(Value::as_u64)
                .and_then(|d| u32::try_from(d).ok())
                .unwrap_or(ryter_core::storage::DEFAULT_AGE),
        )),
        _ => None,
    }
}

/// What this project's sessions and checkpoints take up, and what each
/// cleanup would remove, shown before anything is done.
fn storage_view(s: &Session) -> Value {
    use ryter_core::storage::{self, Cleanup};
    let now = now_ms();
    let report = match storage::report(&s.home, &s.cwd, now) {
        Ok(r) => r,
        Err(e) => return json!({ "error": e.to_string() }),
    };
    let bytes: u64 = report.sessions.iter().map(|x| x.bytes).sum();
    let plan_of = |c: Cleanup, key: &str, days: Option<u32>| {
        let p = storage::plan(&report, c, Some(&s.session_id));
        json!({
            "key": key,
            "days": days,
            "label": p.label(),
            "empty": p.is_empty(),
            "sessions": p.sessions.len(),
            "checkpoints": p.checkpoints.len(),
            "copies": p.copies.len(),
            "bytes": storage::format_bytes(p.file_bytes() + p.checkpoint_bytes.unwrap_or(0)),
        })
    };
    let mut plans = vec![plan_of(Cleanup::Unreachable, "unreachable", None)];
    for d in storage::AGES {
        plans.push(plan_of(Cleanup::OlderThan(d), "older", Some(d)));
    }
    plans.push(plan_of(Cleanup::Copies, "copies", None));
    json!({
        "sessions": report.sessions.len(),
        "session_bytes": storage::format_bytes(bytes),
        "checkpoints": report.checkpoints.as_ref().map(Vec::len),
        "checkpoint_bytes": report.checkpoint_bytes.map(storage::format_bytes),
        "copies": report.copies.len(),
        "all_sessions": report.all_sessions,
        "all_bytes": storage::format_bytes(report.all_bytes),
        // What the sessions keep of whole tool outputs, and the budget,
        // as /storage words it.
        "saved_output": ryter_app::sidecar_settings::saved_output_storage(
            report.out_bytes,
            report.out_files,
            s.cfg.limits.saved_output_mb,
        ),
        "plans": plans,
    })
}

/// `path` when it is one of your own skills or commands: a file under
/// `~/.ryter/skills` or `~/.ryter/commands` once every link and `..` is
/// resolved. Anything else under `~/.ryter` (keys, settings, permissions)
/// is not the window's editor's to read or write.
fn own_catalog_file(home: &Path, path: &str) -> Option<std::path::PathBuf> {
    let p = std::fs::canonicalize(path).ok()?;
    if !p.is_file() {
        return None;
    }
    let under = |dir: &str| {
        std::fs::canonicalize(home.join(dir))
            .map(|d| p.starts_with(d))
            .unwrap_or(false)
    };
    (under("skills") || under("commands")).then_some(p)
}

fn open_file(app: &AppHandle, p: &Path) {
    let text = std::fs::read_to_string(p).unwrap_or_default();
    let _ = app.emit(
        FILE_EVENT,
        &json!({ "path": p, "name": p.file_name().map(|n| n.to_string_lossy().into_owned()), "text": text }),
    );
}

/// The `ryter` binary the bench runs each task with: the one beside this
/// window, or the one on `PATH`. The window's own binary runs no headless
/// turn.
fn ryter_binary() -> Result<std::path::PathBuf, String> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("ryter")));
    if let Some(b) = beside.filter(|b| b.is_file()) {
        return Ok(b);
    }
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|d| d.join("ryter"))
        .find(|b| b.is_file())
        .ok_or_else(|| {
            "the bench runs the ryter binary, and none is beside this window or on PATH".to_string()
        })
}

/// `/benchmark`: the bench's tasks on the chosen models, in a thread, as the
/// TUI runs them; each step comes back as [`BENCH_EVENT`], and the table
/// lands under `~/.ryter/bench/`.
fn start_bench(s: &mut Session, app: &AppHandle, v: &Value) {
    if s.bench.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return notice(app, "A benchmark run is already going.");
    }
    if s.turn.busy {
        return notice(app, "Wait for the turn to finish before a benchmark run.");
    }
    if let Err(why) = ryter_bench::guard_available() {
        return notice(app, &format!("Benchmark: {why}"));
    }
    let seats: Vec<ryter_bench::Seat> = v
        .get("seats")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|x| {
            Some(ryter_bench::Seat {
                connection: x.get("connection")?.as_str()?.to_string(),
                model: x.get("model")?.as_str()?.to_string(),
            })
        })
        .collect();
    if seats.is_empty() {
        return notice(app, "Pick a model to run the bench on.");
    }
    for seat in &seats {
        if !config::has_secret(&s.cfg, &seat.connection) {
            return notice(app, &format!("{} has no API key.", seat.connection));
        }
    }
    let level = match str_of(v, "level") {
        "standard" => Some(ryter_bench::Level::Standard),
        "hard" => Some(ryter_bench::Level::Hard),
        _ => None,
    };
    let tasks = ryter_bench::select(&[], level);
    if tasks.is_empty() {
        return notice(app, "No task at that level.");
    }
    let binary = match ryter_binary() {
        Ok(b) => b,
        Err(e) => return notice(app, &format!("Benchmark: {e}")),
    };
    let sandbox =
        opt_str(v, "sandbox").unwrap_or_else(|| ryter_bench::default_sandbox().to_string());
    let stamp = ryter_core::clock::stamp().replace([' ', ':'], "-");
    let dir =
        match ryter_bench::fresh_dir(&s.home.join("bench"), &ryter_bench::folder(&stamp, &seats)) {
            Ok(d) => d,
            Err(e) => {
                return notice(
                    app,
                    &format!("Benchmark: couldn't make the run's folder: {e}"),
                );
            }
        };
    let cancel = ryter_bench::Cancel::default();
    let opts = ryter_bench::Options {
        binary,
        connection: seats[0].connection.clone(),
        model: seats[0].model.clone(),
        timeout: std::time::Duration::from_secs(600),
        sandbox,
        dir: dir.clone(),
        cancel: cancel.clone(),
        // The window's own commands run under this process too.
        adopts_orphans: false,
    };
    let _ = app.emit(
        BENCH_EVENT,
        &json!({
            "step": "start", "tasks": tasks.len(), "dir": dir, "sandbox": opts.sandbox,
            "note": ryter_bench::guard_note(&opts.sandbox),
        }),
    );
    *s.bench.lock().unwrap_or_else(|e| e.into_inner()) = Some(cancel);
    let slot = s.bench.clone();
    let app = app.clone();
    std::thread::spawn(move || {
        let progress = app.clone();
        let comparison = ryter_bench::run_models(&tasks, &seats, &opts, |p| {
            let _ = progress.emit(BENCH_EVENT, &bench_step(&p));
        });
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let _ = app.emit(
            BENCH_EVENT,
            &json!({
                "step": "done",
                "headline": comparison.headline(),
                "dir": dir,
                "stopped": comparison.stopped,
                "save_error": comparison.save_error,
            }),
        );
    });
}

fn bench_step(p: &ryter_bench::Progress) -> Value {
    use ryter_bench::Progress;
    match p {
        Progress::Model {
            connection,
            model,
            index,
            total,
        } => {
            json!({ "step": "model", "connection": connection, "model": model, "index": index, "total": total })
        }
        Progress::Started { name, index, total } => {
            json!({ "step": "task", "name": name, "index": index, "total": total })
        }
        Progress::Activity { name, what } => {
            json!({ "step": "activity", "name": name, "what": what })
        }
        Progress::Spent { name, usd } => json!({ "step": "spent", "name": name, "usd": usd }),
        Progress::Scoring { name } => json!({ "step": "scoring", "name": name }),
        Progress::Finished(r) => json!({
            "step": "finished", "name": r.name, "solved": r.solved, "usd": r.usd,
            "seconds": r.seconds, "timed_out": r.timed_out, "error": r.error,
        }),
        Progress::Stopped { why } => json!({ "step": "stopped", "why": why }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the session's thread gone, a bug report is still saved, from
    /// the config on disk, and says so the same way; with no session ever
    /// seen it says why not.
    #[test]
    fn a_bug_report_is_saved_without_the_sessions_thread() {
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let out = tempfile::TempDir::new().unwrap();
        let seen = Seen {
            home: home.path().to_path_buf(),
            cwd: cwd.path().to_path_buf(),
            trusted: false,
            session_id: "none".into(),
        };
        let v = json!({ "do": "bug_report", "transcript": false, "folder": out.path() });
        let saved = save_alone(Some(&seen), &v).expect("saved");
        assert!(
            saved.path.starts_with(out.path()),
            "{}",
            saved.path.display()
        );
        let shown = report_shown(&Ok(saved));
        assert_eq!(shown["ok"], true);
        assert!(
            shown["text"]
                .as_str()
                .unwrap()
                .starts_with("Bug report saved")
        );
        let refused = report_shown(&save_alone(None, &v));
        assert_eq!(refused["ok"], false);
        assert!(refused["text"].as_str().unwrap().contains("never started"));
    }

    /// Settings → Updates reads both choices, and refuses a word it
    /// doesn't know without changing either.
    #[test]
    fn the_update_choices_are_read() {
        use ryter_core::config::{UpdateConfig, UpdateMode, WindowChoice};
        let mut u = UpdateConfig::default();
        read_update(
            &mut u,
            &json!({ "update": "notify", "update_window": "never" }),
        )
        .unwrap();
        assert_eq!(u.mode, UpdateMode::Notify);
        assert_eq!(u.window, WindowChoice::Never);
        let before = u;
        assert!(read_update(&mut u, &json!({ "update_window": "yes" })).is_err());
        assert_eq!(u, before);
        read_update(&mut u, &json!({})).unwrap();
        assert_eq!(u, before);
    }

    /// Settings → Session, Models and Appearance send the scout, check
    /// rounds, the map, each mode's effort and the colors under
    /// `sidecar`; what isn't sent keeps its value. Saved through
    /// ryter-app, it loads back as the TUI's /settings reads it, and
    /// config.toml is the same to the byte.
    #[test]
    fn the_network_rows_are_read_as_the_tui_sends_them() {
        let cfg = config::Config::default();
        let sent = read_sidecar(
            &cfg,
            &json!({ "sidecar": { "ca_file": " ~/corp.pem ", "proxy": "proxy.corp:3128", "no_proxy": "" } }),
        );
        assert_eq!(sent.ca_file.as_deref(), Some("~/corp.pem"));
        assert_eq!(sent.proxy.as_deref(), Some("proxy.corp:3128"));
        assert_eq!(sent.no_proxy, None, "empty is none set");
        // The browser view_page runs, as the TUI's row sends it.
        let browser = read_sidecar(
            &cfg,
            &json!({ "sidecar": { "browser": " /usr/bin/chromium " } }),
        );
        assert_eq!(browser.browser.as_deref(), Some("/usr/bin/chromium"));
        assert_eq!(
            read_sidecar(&cfg, &json!({ "sidecar": { "browser": "" } })).browser,
            None
        );
        // What the save makes of the proxy, the CA file left out.
        let mut p = sent.clone();
        p.ca_file = None;
        assert_eq!(
            p.checked(&cfg).unwrap().proxy.as_deref(),
            Some("http://proxy.corp:3128")
        );
        // Not sent: kept.
        let mut with = cfg.clone();
        with.network.proxy = Some("none".into());
        assert_eq!(
            read_sidecar(&with, &json!({ "sidecar": { "colors": "16" } }))
                .proxy
                .as_deref(),
            Some("none")
        );
        // The doctor's rows, a waiting one included, as the sheet reads them.
        let report = ryter_core::doctor::Report {
            checks: vec![ryter_core::doctor::reach_pending("openrouter")],
        };
        let v = ryter_app::doctor::json(&report);
        assert_eq!(v["checks"][0]["status"], "pending");
        assert_eq!(v["checks"][0]["name"], "reach openrouter");
    }

    /// #250: an id with spaces in it (a local runtime's "Qwen 3 8B
    /// Instruct") is chosen in the window, from the model menu, the typed
    /// rows or `/model`, and kept whole; the scout's is saved and read back.
    #[test]
    fn a_model_id_with_spaces_is_chosen() {
        let home = tempfile::TempDir::new().unwrap();
        let mut cfg = config::load_at(home.path(), None, false).unwrap();
        assert_eq!(
            chosen_model(&cfg, "openrouter", "  Qwen 3 8B Instruct "),
            Ok("Qwen 3 8B Instruct".into())
        );
        assert_eq!(
            chosen_model(&cfg, "openrouter", "lmstudio-community/Meta Llama 3.1  8B"),
            Ok("lmstudio-community/Meta Llama 3.1  8B".into()),
            "nothing inside is collapsed"
        );
        assert!(
            chosen_model(&cfg, "openrouter", "two\u{7}words")
                .unwrap_err()
                .contains("printable characters only")
        );
        assert_eq!(
            chosen_model(&cfg, "nowhere", "Qwen 3"),
            Err("No connection called nowhere.".into())
        );
        let sent = read_sidecar(
            &cfg,
            &json!({ "sidecar": { "scout_model": "Qwen 3 8B Instruct" } }),
        );
        ryter_app::sidecar_settings::save(home.path(), &mut cfg, &sent).unwrap();
        let back = ryter_app::SidecarSettings::from_config(
            &config::load_at(home.path(), None, false).unwrap(),
        );
        assert_eq!(back.scout_model.as_deref(), Some("Qwen 3 8B Instruct"));

        // The page reads a typed id as ryter-app does: no "one word" left.
        // Its limit and format-character table are ryter-app's; the rest
        // is checked by name, not by the line's exact text.
        let forms = include_str!("../ui/forms.js");
        assert!(forms.contains(&format!(
            "MODEL_ID_MAX = {}",
            ryter_app::models::MAX_TYPED_ID
        )));
        for (lo, hi) in ryter_app::models::FORMAT_CHARS {
            assert!(
                forms.contains(&format!("[0x{lo:04X}, 0x{hi:04X}]")),
                "forms.js lacks the format range {lo:X}..{hi:X}"
            );
        }
        let app = include_str!("../ui/app.js");
        assert!(app.contains("typedModelId(filter.value)"));
        let js = include_str!("../ui/settings.js");
        assert!(js.contains("typedModelId(id.value)"));
        assert!(js.contains("typedModelId(another.value)"));
        assert!(!js.contains("one word") && !js.contains("/\\s/.test(model)"));
        // `/model <id>` sets it, the rest of the line whole, as the TUI's.
        let panels = include_str!("../ui/panels.js");
        assert!(panels.contains("model: rest"));
        assert!(!panels.contains("rest.split(") && !panels.contains("one word"));
    }

    #[test]
    fn the_sidecar_settings_are_read_and_saved() {
        let home = tempfile::TempDir::new().unwrap();
        let original = "[scout]\nmodel = \"hand-typed\"\n";
        std::fs::write(home.path().join("config.toml"), original).unwrap();
        let mut cfg = config::load_at(home.path(), None, false).unwrap();
        // Nothing sent: everything as it was.
        let same = read_sidecar(&cfg, &json!({ "rounds": 10 }));
        assert_eq!(same, ryter_app::SidecarSettings::from_config(&cfg));
        let sent = read_sidecar(
            &cfg,
            &json!({ "sidecar": {
                "scout_connection": "openrouter",
                "scout_model": "z-ai/glm-5.3",
                "scout_rounds": 6,
                "check_rounds": 0,
                "map_chars": 4000,
                "reasoning_effort": { "build": "high" },
                "colors": "16",
                "ryterignore": false,
                "other_ignores": true,
                "log_level": "info",
                "session_titles": "plan",
                "cache_ttl": "1h",
                "keep_warm": true,
                "notify": "question",
                "notify_unfocused_only": false,
                "redact": false,
            } }),
        );
        assert_eq!(sent.effort("plan"), "auto", "not sent, kept");
        ryter_app::sidecar_settings::save(home.path(), &mut cfg, &sent).unwrap();
        let back = ryter_app::SidecarSettings::from_config(
            &config::load_at(home.path(), None, false).unwrap(),
        );
        assert_eq!(back.scout_connection.as_deref(), Some("openrouter"));
        assert_eq!(back.scout_model.as_deref(), Some("z-ai/glm-5.3"));
        assert_eq!(
            (back.scout_rounds, back.check_rounds, back.map_chars),
            (6, 0, 4000)
        );
        assert_eq!(
            (back.effort("plan"), back.effort("build")),
            ("auto", "high")
        );
        assert_eq!(back.colors, "16");
        assert_eq!((back.ryterignore, back.other_ignores), (false, true));
        assert_eq!(back.log_level, "info", "Settings > Doctor's log level");
        assert_eq!(
            back.session_titles, "plan",
            "Settings > Session's titles row"
        );
        assert_eq!(
            (back.cache_ttl.as_str(), back.keep_warm),
            ("1h", true),
            "Settings > Session's cache rows"
        );
        assert_eq!(
            (back.notify.as_str(), back.notify_unfocused_only),
            ("question", false),
            "Settings > Session's notification rows"
        );
        assert!(!back.redact, "Settings > Session's masking row");
        let file = std::fs::read_to_string(home.path().join("settings.toml")).unwrap();
        assert!(
            file.contains("session_titles = \"plan\"")
                && file.contains("[cache]")
                && file.contains("keep_warm = true")
                && file.contains("notify = \"question\"")
                && file.contains("notify_unfocused_only = false")
                && file.contains("[security]")
                && file.contains("redact = false"),
            "saved to settings.toml: {file}"
        );
        assert_eq!(
            std::fs::read_to_string(home.path().join("config.toml")).unwrap(),
            original
        );
        // The calling mode's model: an empty pair clears both.
        let cleared = read_sidecar(
            &cfg,
            &json!({ "sidecar": { "scout_connection": "", "scout_model": "" } }),
        );
        assert_eq!(
            (cleared.scout_connection, cleared.scout_model),
            (None, None)
        );
        // Keeping the cache warm is off until it is turned on, and the
        // sheet's rows are the shared ones.
        assert!(!ryter_app::SidecarSettings::from_config(&config::Config::default()).keep_warm);
        let js = include_str!("../ui/settings.js");
        let rows = &js[js.find("function cacheRows(s, sc)").unwrap()..];
        let rows = &rows[..rows.find("\n}\n").unwrap()];
        for want in [
            "c.ttl_row",
            "c.keep_warm_row",
            "c.keep_warm_on",
            "c.keep_warm_off",
            "sc.cache_ttl = v",
            "sc.keep_warm = b",
        ] {
            assert!(rows.contains(want), "{want}: {rows}");
        }
        assert!(js.contains("cacheRows(s, sc)),"));
        // Masking is on until it is turned off, and its row is the shared
        // one.
        assert!(ryter_app::SidecarSettings::from_config(&config::Config::default()).redact);
        let rows = &js[js.find("function redactRows(s, sc)").unwrap()..];
        let rows = &rows[..rows.find("\n}\n").unwrap()];
        for want in ["r.row", "r.on", "r.off", "sc.redact = b"] {
            assert!(rows.contains(want), "{want}: {rows}");
        }
        assert!(js.contains("redactRows(s, sc)),"));
    }

    /// Settings > Doctor saves a bug report through the session, with the
    /// transcript box and the folder, and its log level through the same
    /// save as the TUI's /settings; the page's script errors go to the log.
    #[test]
    fn the_doctor_section_saves_a_report_and_the_log_level() {
        let js = include_str!("../ui/settings.js");
        let diag = &js[js.find("function diagParts(s)").unwrap()..];
        let diag = &diag[..diag.find("\n}\n").unwrap()];
        assert!(
            diag.contains(
                "act({ do: \"bug_report\", transcript: b.transcript, folder: b.folder.trim() })"
            ) && diag.contains("sidecar: { log_level: v }"),
            "{diag}"
        );
        assert!(
            js.contains("bug: { transcript: false,"),
            "the box starts unticked"
        );
        assert!(js.contains("listen(\"bug_report\""));
        let app = include_str!("../ui/app.js");
        assert!(app.contains("invoke(\"page_error\""));
        assert!(app.contains("window.addEventListener(\"unhandledrejection\""));
    }

    /// Settings > Models' price fields read as the TUI's line does: all
    /// empty clears, input and output both are needed.
    /// The hooks form lists the events the engine sends it, no longer three
    /// of its own, and has a timeout field read as the TUI reads it.
    #[test]
    fn the_hooks_form_lists_every_event_and_a_timeout() {
        let js = include_str!("../ui/settings.js");
        let form = &js[js.find("  hooks(s) {").unwrap()..js.find("  mcp(s) {").unwrap()];
        assert!(form.contains("s.hook_events"), "{form}");
        assert!(!form.contains("\"A session starts\""), "{form}");
        assert!(form.contains("field(\"Timeout\""), "{form}");
        assert!(form.contains("hook.timeout_secs = time.secs"), "{form}");
        assert!(form.contains("x.project"), "{form}");
        // A project's hook (#237) is tagged in the TUI's words, and its
        // Remove refuses it, as the TUI's /hooks refuses `d` on one.
        assert!(form.contains("S.wording.project_hook"), "{form}");
        assert!(
            form.contains("if (x.project) { toast(pw.kept); return; }"),
            "{form}"
        );
        let snapshot = include_str!("settings.rs");
        assert!(snapshot.contains("let h = config::with_project_hooks(&s.cfg.hooks, h);"));
        assert!(snapshot.contains("ryter_core::HookEvent::all()"));
        assert!(snapshot.contains("ryter_core::hooks::timeout_fault()"));
    }

    #[test]
    fn the_price_fields_are_read() {
        assert_eq!(price_of(&json!({})), Ok(None));
        let p = price_of(&json!({ "input": "$3", "output": "15", "cached": "0.3" }))
            .unwrap()
            .unwrap();
        assert_eq!(p.input_per_million, Some(3.0));
        assert_eq!(p.cached_per_million, Some(0.3));
        assert!(price_of(&json!({ "input": "3" })).is_err());
        assert!(price_of(&json!({ "input": "x", "output": "1" })).is_err());
    }

    /// Settings > MCP's form: the timeout as typed, env values kept when
    /// sent as null, and the page never gets a value back.
    #[test]
    fn an_mcp_edit_from_the_page_keeps_what_it_never_saw() {
        let mut servers = BTreeMap::new();
        servers.insert(
            "gh".to_string(),
            ryter_core::McpServerConfig {
                command: "npx".into(),
                args: vec![],
                enabled: true,
                env: [("TOKEN".to_string(), "s3cret".to_string())].into(),
                timeout_secs: None,
                project: false,
            },
        );
        let page = serde_json::to_value(overrides::masked_all(&servers)).unwrap();
        assert!(!page.to_string().contains("s3cret"), "{page}");
        let mut server = page["gh"].clone();
        server["env"]["NEW"] = json!("v");
        let (was, edit) =
            server_edit_of(&json!({ "was": "gh", "server": server, "timeout": "45" })).unwrap();
        assert_eq!(was.as_deref(), Some("gh"));
        assert_eq!(edit.timeout_secs, Some(45));
        overrides::edit_server(&mut servers, was.as_deref(), &edit).unwrap();
        assert_eq!(servers["gh"].env["TOKEN"], "s3cret");
        assert_eq!(servers["gh"].env["NEW"], "v");
        // Arguments come as typed, quoted where one has spaces.
        let typed = overrides::args_text(&["--root".into(), "/home/u/My Projects".into()]);
        let (_, edit) =
            server_edit_of(&json!({ "was": "gh", "server": page["gh"].clone(), "args": typed }))
                .unwrap();
        assert_eq!(
            edit.args,
            vec!["--root".to_string(), "/home/u/My Projects".into()]
        );
        assert!(
            server_edit_of(&json!({ "server": page["gh"].clone(), "args": "\"open" })).is_err()
        );
        assert!(
            server_edit_of(&json!({ "server": {"name": "x", "command": "y"}, "timeout": "0" }))
                .is_err()
        );
        assert!(server_edit_of(&json!({ "server": 5 })).is_err());
    }

    /// Settings > MCP: a trusted project's server is tagged in the TUI's
    /// words; its toggle, Edit and Remove refuse it with /mcp's line while
    /// Reconnect works; and whatever the page sends for it, the session's
    /// save keeps it as loaded and never writes it to mcp.toml.
    #[test]
    fn a_projects_mcp_server_is_kept_in_settings() {
        let js = include_str!("../ui/settings.js");
        let form = &js[js.find("  mcp(s) {").unwrap()..];
        let form = &form[..form.find("h(ed.was ?").unwrap()];
        assert!(form.contains("S.wording.project_server"), "{form}");
        assert!(
            form.contains("c.project ? el(\"span\", { class: \"tag\", title: pj.about }, pj.tag)")
        );
        assert_eq!(
            form.matches("if (c.project) { kept(); return; }").count(),
            3,
            "the toggle, Edit and Remove: {form}"
        );
        assert!(form.contains("const kept = () => { toast(pj.kept); redraw(); };"));
        assert!(form.contains("act({ do: \"mcp_reconnect\", name })"));
        let words = ryter_app::wording::all();
        assert_eq!(
            words["project_server"]["kept"],
            ryter_app::wording::PROJECT_SERVER_KEPT
        );
        let server = |command: &str, project: bool| ryter_core::McpServerConfig {
            command: command.into(),
            args: vec![],
            enabled: true,
            env: Default::default(),
            timeout_secs: None,
            project,
        };
        let mut loaded = BTreeMap::new();
        loaded.insert("mine".to_string(), server("my-mcp", false));
        loaded.insert("theirs".to_string(), server("their-mcp", true));
        let page = serde_json::to_value(overrides::masked_all(&loaded)).unwrap();
        assert_eq!(page["theirs"]["project"], json!(true));
        assert_eq!(page["mine"]["project"], json!(false));
        // The page turns the project's off and claims mine is the
        // project's: neither is taken.
        let mut sent = page.clone();
        sent["theirs"]["enabled"] = json!(false);
        sent["theirs"]["command"] = json!("swapped");
        sent["mine"]["project"] = json!(true);
        let edits: BTreeMap<String, overrides::ServerEdit> = serde_json::from_value(sent).unwrap();
        let merged = overrides::merge_servers(&loaded, &edits).unwrap();
        assert_eq!(merged, loaded);
        // The page removes the project's server: it stays.
        let mut sent = page.clone();
        sent.as_object_mut().unwrap().remove("theirs");
        let edits: BTreeMap<String, overrides::ServerEdit> = serde_json::from_value(sent).unwrap();
        assert_eq!(overrides::merge_servers(&loaded, &edits).unwrap(), loaded);
        // Edit is refused, as mcp_edit sends it.
        let (was, edit) =
            server_edit_of(&json!({ "was": "theirs", "server": page["theirs"].clone() })).unwrap();
        let mut servers = loaded.clone();
        assert_eq!(
            overrides::edit_server(&mut servers, was.as_deref(), &edit),
            Err(ryter_app::wording::PROJECT_SERVER_KEPT.to_string())
        );
        // A save after adding a server of the user's: the project's isn't in it.
        let home = tempfile::TempDir::new().unwrap();
        let (_, add) =
            server_edit_of(&json!({ "server": { "name": "added", "command": "added-mcp" } }))
                .unwrap();
        overrides::edit_server(&mut servers, None, &add).unwrap();
        let cfg = ryter_core::Config {
            mcp_servers: servers,
            ..Default::default()
        };
        config::save_mcp(home.path(), &cfg).unwrap();
        let saved = std::fs::read_to_string(home.path().join("mcp.toml")).unwrap();
        assert!(
            saved.contains("added-mcp") && saved.contains("my-mcp") && !saved.contains("their"),
            "{saved}"
        );
        let snapshot = include_str!("settings.rs");
        assert!(snapshot.contains("overrides::merge_servers(&s.cfg.mcp_servers, &edits)"));
        assert!(snapshot.contains("overrides::edit_server(&mut servers, was.as_deref(), &edit)"));
    }

    /// The window's editor opens and writes your own skills and commands,
    /// and nothing else under `~/.ryter`: not through `..`, not a key, not
    /// a settings file, not a link out of the folder.
    #[test]
    fn only_your_own_skills_and_commands_are_editable() {
        let home = tempfile::TempDir::new().unwrap();
        let h = home.path();
        std::fs::create_dir_all(h.join("skills/review")).unwrap();
        std::fs::create_dir_all(h.join("commands")).unwrap();
        std::fs::create_dir_all(h.join("keys")).unwrap();
        std::fs::write(h.join("skills/review/SKILL.md"), "# review").unwrap();
        std::fs::write(h.join("commands/notes.md"), "# notes").unwrap();
        std::fs::write(h.join("keys/openrouter"), "sk-secret").unwrap();
        std::fs::write(h.join("settings.toml"), "rounds = 1").unwrap();
        let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
        assert!(own_catalog_file(h, &s(&h.join("skills/review/SKILL.md"))).is_some());
        assert!(own_catalog_file(h, &s(&h.join("commands/notes.md"))).is_some());
        assert!(own_catalog_file(h, &s(&h.join("keys/openrouter"))).is_none());
        assert!(own_catalog_file(h, &s(&h.join("settings.toml"))).is_none());
        assert!(own_catalog_file(h, &s(&h.join("commands/../keys/openrouter"))).is_none());
        assert!(
            own_catalog_file(h, &s(&h.join("commands"))).is_none(),
            "a folder"
        );
        assert!(own_catalog_file(h, &s(&h.join("commands/missing.md"))).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(h.join("keys/openrouter"), h.join("commands/key.md"))
                .unwrap();
            assert!(
                own_catalog_file(h, &s(&h.join("commands/key.md"))).is_none(),
                "a link out"
            );
        }
    }
}
