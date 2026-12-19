//! Perform [`Action`]s: config writes, worker requests, panel side effects.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Instant;

use ryter_core::config::{self, resolve_secret};
use ryter_core::ids::ConnectionId;
use ryter_core::sandbox::SandboxProfile;
use ryter_core::session::Session;
use ryter_core::{Config, HookSet, InboundHost, Permission, Provider};

use crate::action::{Action, PanelId};
use crate::activity::Verb;
use crate::chat::MessageKind;
use crate::panel::{self, Notice, PanelEnv};
use crate::theme::{ColorMode, Theme};
use crate::view::{ConnRow, View};
use ryter_app::Work;
use ryter_core::AgentEvent;

/// Loop-owned state the actions need besides the view.
pub struct Ctx {
    /// Request channel to the agent thread.
    pub work_tx: mpsc::Sender<Work>,
    /// Tries a chosen model, answering on the agent's event channel.
    pub checks: ryter_app::ModelChecks,
    /// Out-of-band notices produced by background threads.
    pub notice_tx: mpsc::Sender<Notice>,
    /// Shared cancel flag.
    pub cancel: Arc<ryter_core::Cancel>,
    /// Messages for the turn under way, shared with the agent (#131).
    pub steer: ryter_core::steer::Steer,
    /// The `/benchmark` run going, to stop it.
    pub bench: Option<ryter_bench::Cancel>,
    /// Its thread, waited for before the TUI quits: a paid build hat is
    /// never left running with nobody watching it.
    pub bench_thread: Option<std::thread::JoinHandle<()>>,
    /// `~/.ryter`.
    pub home: PathBuf,
    /// Project root.
    pub workspace: PathBuf,
    /// Trusted project.
    pub trusted: bool,
    /// Landlock profile in effect.
    pub sandbox: SandboxProfile,
    /// Live config (mutated by settings panels).
    pub cfg: Config,
    /// Inbound MCP host for TCP listeners started from `/mcp`.
    pub mcp_host: Arc<dyn InboundHost>,
    /// The stop of the last side question (`/btw`) sent.
    pub btw_stop: Option<ryter_app::BtwStop>,
    /// Pending permission reply.
    pub perm_reply: Option<mpsc::Sender<Permission>>,
    /// Pending `ask_user` reply.
    pub ask_reply: Option<mpsc::Sender<String>>,
    /// The plan popout's reply channel, while one is open.
    pub plan_reply: Option<mpsc::Sender<ryter_core::user_io::PlanAnswer>>,
    /// Mouse capture currently held. Released to let the terminal select
    /// text, since capture takes click-drag away from the user.
    pub mouse_grabbed: bool,
    /// Active theme.
    pub theme: Theme,
    /// Theme to restore on `/theme` cancel.
    pub theme_before_preview: Option<(String, Theme)>,
    /// Detected color mode.
    pub color_mode: ColorMode,
    /// Last `/doctor` report for `c` export.
    pub last_doctor: Option<ryter_core::DoctorReport>,
    /// Set when the loop should clear and repaint.
    pub want_redraw: bool,
    /// Set when the loop should exit.
    pub want_quit: bool,
    /// Quit once the running turn has ended: it was starting the product,
    /// and what a half-made start left behind is taken down first.
    pub quit_after_turn: bool,
    /// The worker's word on a stop asked for at quit: the loop exits once
    /// it says the product was stopped, and stays if it could not be.
    pub stop_reply: Option<mpsc::Receiver<std::result::Result<String, String>>>,
    /// A `$EDITOR` request to run with the terminal released: the file,
    /// and the line to start at.
    pub want_edit: Option<(PathBuf, Option<usize>)>,
    /// Bells the loop still has to ring: one per question opened while
    /// `[ui] bell` is on.
    pub bells: u32,
    /// Whether the terminal is in front, as its focus reports say (0.78.0):
    /// `None` until it has said, which counts as in front.
    pub focused: Option<bool>,
    /// The terminal, as notifications reach it: which sequence it takes
    /// and whether it runs inside tmux.
    pub term: crate::notify::Term,
    /// The screen as last drawn, kept while the mouse is captured: what a
    /// selection outside the conversation reads its text from.
    pub frame: Option<ratatui::buffer::Buffer>,
    /// Text the loop still has to put on the clipboard.
    pub clip: Option<String>,
}

impl Ctx {
    /// Panel construction context.
    pub fn env(&self) -> PanelEnv {
        PanelEnv {
            home: self.home.clone(),
            cwd: self.workspace.clone(),
            trusted: self.trusted,
            sandbox: self.sandbox,
        }
    }

    pub(super) fn send(&self, w: Work) {
        let _ = self.work_tx.send(w);
    }

    fn notice(&self, n: Notice) {
        let _ = self.notice_tx.send(n);
    }
}

/// `/effort`: sent to the worker, which answers with the choices now held
/// (the status says them); said in the words the window uses, with a line
/// when the model the next message goes to doesn't take that level.
fn set_effort(
    view: &mut View,
    cx: &mut Ctx,
    scope: ryter_core::llm::effort::Scope,
    choice: Option<String>,
) {
    view.system(ryter_app::effort::confirmation(scope, choice.as_deref()));
    let hat = view.mode;
    let connection = view.connection_of(hat).to_string();
    let model = view.model_of(hat).to_string();
    if let Some(note) =
        ryter_app::effort::fit_note(&cx.home, &cx.cfg, &connection, &model, choice.as_deref())
    {
        view.system(note);
    }
    cx.send(Work::SetEffort { scope, choice });
}

/// Run one action (recursing for `Many`).
pub fn perform(view: &mut View, cx: &mut Ctx, action: Action) {
    match action {
        Action::None => {}
        Action::Many(list) => {
            for a in list {
                perform(view, cx, a);
            }
        }
        // The product is being started this moment. Left now, a stack that
        // was half up would stay up with nothing recorded to stop it by:
        // the start is cancelled, which takes it down, and then Ryter
        // leaves.
        Action::Quit if view.busy && view.starting_product.is_some() => {
            if !cx.quit_after_turn {
                cx.quit_after_turn = true;
                cx.cancel.cancel();
                view.system("stopping what was being started, then leaving…");
            }
        }
        // A product Ryter started is still up: ask before leaving it.
        Action::Quit if view.product.is_some() && cx.stop_reply.is_none() => {
            let asking = view
                .panels
                .top()
                .is_some_and(|p| p.kind() == "stop-product");
            if !asking {
                view.panels.push(Box::new(crate::panel::modal::StopModal));
            }
        }
        Action::Quit => cx.want_quit = true,
        Action::QuitAnswer { stop: false } => cx.want_quit = true,
        Action::QuitAnswer { stop: true } => {
            // A turn still running holds the worker: end it first.
            if view.busy {
                cx.cancel.cancel();
            }
            let (tx, rx) = mpsc::channel();
            cx.stop_reply = Some(rx);
            view.system("stopping the project…");
            cx.send(Work::StopProduct { reply: Some(tx) });
        }
        Action::StopProduct if view.product.is_none() => {
            view.system("Ryter has not started this project: there is nothing of its to stop");
        }
        Action::StopProduct if view.busy => {
            view.warn("wait for this turn to end, or stop it with esc, then /stop");
        }
        Action::StopProduct => {
            view.system("stopping the project…");
            cx.send(Work::StopProduct { reply: None });
        }
        Action::Redraw => cx.want_redraw = true,
        // Capture gives us wheel scroll and card clicks but takes the
        // terminal's own click-drag selection away, and per-message copy is not
        // built yet — so without this there is no way to get text out of Ryter.
        Action::ToggleMouse => {
            use crossterm::ExecutableCommand;
            use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
            let mut out = std::io::stdout();
            cx.mouse_grabbed = !cx.mouse_grabbed;
            if cx.mouse_grabbed {
                let _ = out.execute(EnableMouseCapture);
                view.system("mouse grabbed — wheel scroll, card clicks and drag to copy active");
            } else {
                let _ = out.execute(DisableMouseCapture);
                view.selection = None;
                cx.frame = None;
                view.system("mouse released — select and copy with the terminal; ^g to grab");
            }
            cx.want_redraw = true;
        }
        Action::Submit(text) => cx.send(Work::Turn {
            text,
            // What the composer's tray held when the message went.
            attachments: std::mem::take(&mut view.outgoing),
            reply: None,
            inbound: None,
        }),
        Action::McpPrompt(call) => cx.send(Work::McpPrompt {
            call,
            attachments: std::mem::take(&mut view.outgoing),
        }),
        Action::Cancel => {
            if view.busy {
                cx.cancel.cancel();
                // Answer any open prompt, so nothing waits on it.
                if let Some(tx) = cx.perm_reply.take() {
                    let _ = tx.send(Permission::Deny(None));
                }
                cx.ask_reply = None;
                // Dropped unanswered, a plan is rejected.
                cx.plan_reply = None;
                while view.panels.has_modal() {
                    view.panels.pop();
                }
                panel::sync_composer(view);
                view.cancelling = true;
                view.activity.verb = Verb::Cancelling;
                view.system("cancelling…");
            }
        }
        Action::New => {
            cx.steer.clear();
            new_session(view, cx);
        }
        Action::Steer(text) => cx.steer.push(text),
        Action::DropSteer => cx.steer.clear(),
        Action::OpenPanel(id) => open_panel(view, cx, id),
        Action::Resume(id) => resume(view, cx, &id),
        Action::ResumeAt { id, query, nth } => {
            if id == view.session_id {
                view.panels.clear();
                panel::sync_composer(view);
            } else {
                resume(view, cx, &id);
            }
            // Opened (or open already): the word found, at its match. A
            // resume refused (a turn running) leaves the bar shut.
            if view.session_id == id {
                crate::find::open_at(view, &query, nth);
            }
        }
        Action::MarkSession {
            dir,
            label,
            pinned,
            archived,
        } => {
            let done = match (pinned, archived) {
                (Some(true), _) => "pinned",
                (Some(false), _) => "unpinned",
                (_, Some(true)) => "archived",
                _ => "brought back",
            };
            cx.send(Work::MarkSession {
                dir,
                title: None,
                pinned,
                archived,
            });
            view.flash(format!("{done} \u{201c}{label}\u{201d}"));
        }
        Action::ChangesSince { sha, turn } => changes_since(view, cx, sha, turn),
        a @ (Action::Rewind { .. } | Action::Fork { .. }) if view.busy => {
            let what = if matches!(a, Action::Fork { .. }) {
                "forking"
            } else {
                "rewinding"
            };
            view.warn(format!(
                "wait for the turn to finish before {what}, or stop it with esc"
            ));
        }
        a @ (Action::Rewind { .. }
        | Action::Fork { .. }
        | Action::Export { .. }
        | Action::ListTurns
        | Action::ListCheckpoints) => {
            if let Some(w) = rewind_work(&a) {
                cx.send(w);
            }
        }
        Action::DeleteSession(id) => delete_session(view, cx, &id),
        Action::CleanStorage(plan) => clean_storage(view, cx, &plan),
        Action::RenameSession(title) => {
            let title = title.trim().to_string();
            view.session_title = title.clone();
            view.system(format!("renamed · {title}"));
            cx.send(Work::Rename(title));
            cx.notice(Notice::SessionsChanged);
        }
        Action::SetMode(role) => set_mode(view, cx, role),
        Action::SetAuto => set_auto(view, cx),
        Action::SetModelReasoning { model, level } => {
            match &level {
                Some(l) => {
                    view.model_reasoning.insert(model.clone(), l.clone());
                }
                None => {
                    view.model_reasoning.remove(&model);
                }
            }
            cx.cfg.model_reasoning = view.model_reasoning.clone();
            // That model's row alone: a trusted project's levels are in
            // the map, never the user's to save (#249).
            if let Err(e) = config::save_model_reasoning_for(&cx.home, &model, level.as_deref()) {
                view.error(e.to_string());
            }
            cx.send(Work::SetModelReasoning(view.model_reasoning.clone()));
        }
        Action::CycleModelReasoning {
            connection,
            model,
            forward,
        } => {
            let level = ryter_app::effort::cycle(
                &cx.home,
                &cx.cfg,
                &connection,
                &model,
                view.model_reasoning.get(&model).map(String::as_str),
                forward,
            );
            perform(view, cx, Action::SetModelReasoning { model, level });
        }
        Action::SetEffort { scope, choice } => set_effort(view, cx, scope, choice),
        Action::SetContextWindow { model, window } => {
            let saved = ryter_app::overrides::save_window(
                &cx.home,
                Some(&cx.workspace),
                cx.trusted,
                &model,
                window,
            );
            let said = match window {
                Some(w) => format!("{model}: window {}", ryter_core::format_tokens(w)),
                None => format!("{model}: window back to what the lists say"),
            };
            overrides_saved(view, cx, saved, &said);
            if model == view.model {
                if let Some(w) = view.context_windows.get(&model).copied() {
                    view.ctx_window = Some(w);
                    view.ctx_window_assumed = false;
                }
            }
        }
        Action::SetPrice { model, price } => {
            let said = match &price {
                Some(p) => format!(
                    "{model}: ${} in · ${} out per M",
                    ryter_app::overrides::rate_text(p.input_per_million),
                    ryter_app::overrides::rate_text(p.output_per_million)
                ),
                None => format!("{model}: price back to what the lists say"),
            };
            let saved = ryter_app::overrides::save_price(
                &cx.home,
                Some(&cx.workspace),
                cx.trusted,
                &model,
                price,
            );
            overrides_saved(view, cx, saved, &said);
        }
        Action::SetCatalog(on) => {
            let saved =
                ryter_app::overrides::save_catalog(&cx.home, Some(&cx.workspace), cx.trusted, on);
            let said = if on {
                "price catalog on · pulled once a day from models.dev"
            } else {
                "price catalog off · the shipped tables and your prices only"
            };
            let ok = saved.is_ok();
            overrides_saved(view, cx, saved, said);
            if ok && on {
                ryter_app::overrides::pull_catalog(cx.home.clone(), cx.work_tx.clone());
            }
        }
        Action::EditMcpServer { was, edit } => {
            match ryter_app::overrides::edit_server(&mut view.mcp_servers, was.as_deref(), &edit) {
                Ok(name) => {
                    if let Some(w) = was.as_deref().filter(|w| *w != name) {
                        view.mcp_status.remove(w);
                    }
                    persist_mcp(view, cx);
                    // Every server is started again with what was saved:
                    // the edited one with its new command, env and timeout.
                    cx.send(Work::SetMcp {
                        servers: view.mcp_servers.clone(),
                    });
                    view.flash(if was.is_some() {
                        format!("saved {name} · reconnecting")
                    } else {
                        format!("added {name} · connecting")
                    });
                }
                Err(e) => view.error(e),
            }
        }
        Action::Undo { .. } | Action::Redo { .. } if view.busy => {
            view.warn("wait for this turn to end: it may still be changing files");
        }
        Action::Undo { force } => cx.send(Work::Undo { force }),
        Action::Redo { force } => cx.send(Work::Redo { force }),
        Action::Revert { base, path } => cx.send(Work::Revert { base, path }),
        Action::RevertHunk { base, path, hunk } => cx.send(Work::RevertHunk { base, path, hunk }),
        Action::StartBench {
            seats,
            level,
            sandbox,
        } => start_bench(view, cx, seats, level, sandbox),
        Action::CancelBench => match &cx.bench {
            Some(cancel) => {
                cancel.cancel();
                view.system("benchmark: stopping after the task in progress");
            }
            None => view.error("no benchmark run is going"),
        },
        Action::UpdateNow => update_now(view, cx),

        Action::DraftCommit(paths) => cx.send(Work::DraftCommit(paths)),
        Action::Commit {
            paths,
            message,
            anyway,
        } => cx.send(Work::Commit {
            paths,
            message,
            anyway,
        }),
        Action::SetReceipts(on) => {
            view.ui.receipts = on;
            cx.cfg.ui.receipts = on;
            if let Err(e) = config::save_settings(&cx.home, &cx.cfg) {
                view.error(e.to_string());
            }
        }
        Action::SetTools { mode } => {
            view.perm_mode = mode.as_str().into();
            if mode == ryter_core::ToolsMode::Yolo {
                view.system(
                    "yolo · every question is a yes, outside the project and the project's \
                     .env included · what is refused stays refused · /tools ask turns it off",
                );
            }
            cx.send(Work::SetTools { mode });
        }
        Action::SetTheme(name) => {
            if apply_theme(view, cx, &name) {
                cx.theme_before_preview = None;
                cx.cfg.ui.theme = name.clone();
                view.ui.theme = name;
                let _ = config::save_settings(&cx.home, &cx.cfg);
            }
        }
        Action::PreviewTheme(name) => {
            if cx.theme_before_preview.is_none() {
                cx.theme_before_preview = Some((view.theme_name.clone(), cx.theme));
            }
            apply_theme(view, cx, &name);
        }
        Action::RevertTheme => {
            if let Some((name, t)) = cx.theme_before_preview.take() {
                cx.theme = t;
                view.theme_name = name;
                view.theme_generation += 1;
            }
        }
        Action::Context => {
            // The ignore files' count, from the same code the window uses.
            view.ctx_ignored = Some(ryter_core::ryterignore::context_line(
                &cx.workspace,
                ryter_core::ryterignore::Ignores::from_config(&cx.cfg.ignore),
            ));
            cx.send(Work::Context);
        }
        Action::Compact => cx.send(Work::Compact),
        Action::Btw(question) => {
            // Between turns only: a line typed during a turn steers it.
            if view.busy {
                view.warn(ryter_app::wording::BTW_BUSY);
            } else {
                let mode = view.mode.as_str();
                let model = view.hat_model().to_string();
                view.panels.push(Box::new(crate::panel::btw::Btw::asking(
                    question.clone(),
                    mode,
                    &model,
                )));
                let stop = ryter_app::BtwStop::new();
                cx.btw_stop = Some(stop.clone());
                cx.send(Work::Btw { question, stop });
            }
        }
        // The side question's card closed while it was out. A turn sent
        // since waits behind it, and is not the one stopped.
        Action::BtwStop => {
            if let Some(stop) = cx.btw_stop.take() {
                stop.stop(&cx.cancel, view.busy);
            }
        }
        Action::UseConnection(name) => use_connection(view, cx, &name),
        Action::SetKey { name, key } => set_key(view, cx, &name, &key),
        Action::BeginSetKey(name) => {
            view.panels.clear();
            panel::sync_composer(view);
            view.composer.begin_secret(name.clone());
            view.system(format!(
                "paste the API key for {name} · Enter saves to the keyring · Esc cancels"
            ));
        }
        Action::TestConnection(name) => test_connection(view, cx, &name),
        Action::AddConnection { name, conn } => add_connection(view, cx, &name, conn),
        Action::SetSearch { provider, url } => set_search(view, cx, provider, url),
        Action::RemoveConnection(name) => remove_connection(view, cx, &name),
        Action::SetRouting {
            connection,
            routing,
        } => set_routing(view, cx, &connection, routing),
        Action::SetModel { connection, model } => set_model(view, cx, connection, model),
        Action::SetHatModel {
            role,
            connection,
            model,
        } => {
            if connection == view.connection && model == view.model {
                view.hats.remove(&role);
            } else {
                check_model(cx, connection.clone(), model.clone(), role.clone());
                view.hats.insert(
                    role.clone(),
                    ryter_core::RoleModel {
                        connection: Some(connection),
                        model: Some(model),
                    },
                );
            }
            save_hats(view, cx);
        }
        Action::ResetHatModel(role) => {
            view.hats.remove(&role);
            save_hats(view, cx);
        }
        Action::SaveMcp => {
            persist_mcp(view, cx);
            cx.send(Work::SetMcp {
                servers: view.mcp_servers.clone(),
            });
        }
        Action::McpListenTcp => {
            persist_mcp(view, cx);
            start_mcp_tcp(view, cx);
            cx.send(Work::SetMcp {
                servers: view.mcp_servers.clone(),
            });
        }
        Action::ReconnectMcp(name) => {
            view.flash(format!("reconnecting {name}…"));
            cx.send(Work::ReconnectMcp { name });
        }
        Action::McpRotateToken => {
            match ryter_app::host::rotate_token(&cx.home, ryter_app::host::DEFAULT_TOKEN) {
                Ok((_, all)) => {
                    view.mcp_tokens = all.into_iter().collect();
                    view.mcp_reveal = Some(ryter_app::host::DEFAULT_TOKEN.into());
                    view.system(
                        "new inbound token saved · clients with the old one are refused from the next start",
                    );
                }
                Err(e) => view.error(e),
            }
        }
        Action::CopyText(text) => {
            view.flash("copied");
            cx.clip = Some(text);
        }
        Action::WriteSkill { name, description } => {
            match ryter_core::write_skill(&cx.home, &name, &description) {
                Ok(path) => {
                    reload_catalog(view, cx);
                    view.system(format!(
                        "wrote {} · edit the body, then /{name}",
                        path.display()
                    ));
                }
                Err(e) => view.error(e.to_string()),
            }
        }
        Action::WriteCommand { name } => match ryter_core::write_command(&cx.home, &name, "") {
            Ok(path) => {
                reload_catalog(view, cx);
                view.system(format!(
                    "wrote {} · $ARGUMENTS is replaced on invoke",
                    path.display()
                ));
            }
            Err(e) => view.error(e.to_string()),
        },
        Action::RemoveCatalog(path) => match ryter_core::remove_catalog_entry(&cx.home, &path) {
            Ok(()) => {
                reload_catalog(view, cx);
                view.system(format!("removed {}", path.display()));
            }
            Err(e) => view.error(e.to_string()),
        },
        Action::EditCatalog(path) => cx.want_edit = Some((path, None)),
        Action::EditAt { path, line } => {
            if let Some(edit) = edit_request(view, &cx.workspace, &path, line) {
                cx.want_edit = Some(edit);
            }
        }
        Action::Clipboard(text) => cx.clip = Some(text),
        Action::SaveHooks => {
            // The user's hooks as the panel left them, the trusted
            // project's as they were loaded (#237): never saved, never
            // dropped from the list.
            view.hooks = config::with_project_hooks(&cx.cfg.hooks, view.hooks.clone());
            match config::save_hooks(&cx.home, &view.hooks) {
                Ok(()) => view.system(format!(
                    "hooks saved · {}",
                    HookSet::from_config(&view.hooks).summary()
                )),
                Err(e) => view.error(e.to_string()),
            }
            cx.cfg.hooks = view.hooks.clone();
            cx.send(Work::SetHooks {
                hooks: view.hooks.clone(),
            });
        }
        Action::SavePermissions => save_permissions(view, cx),
        Action::SaveSettings => save_settings(view, cx),
        Action::ListAllModels => cx.send(Work::ListAllModels),
        Action::ScoutPicked { connection, model } => {
            panel::on_notice(view, &panel::Notice::ScoutPicked { connection, model });
        }
        Action::CopySelection(sel) => {
            let text = cx
                .frame
                .as_ref()
                .map(|frame| sel.text(view, frame, cx.theme))
                .unwrap_or_default();
            if !text.trim().is_empty() {
                view.flash(crate::select::describe(&text));
                cx.clip = Some(text);
            }
        }
        Action::PermissionReply(p) => {
            if let Some(tx) = cx.perm_reply.take() {
                let _ = tx.send(p);
            }
            if view.activity.busy() {
                let now = view.now_ms;
                view.activity.note_reply(now);
            }
        }
        Action::PlanReply(answer) => {
            if let Some(tx) = cx.plan_reply.take() {
                let _ = tx.send(answer);
            }
            if view.activity.busy() {
                let now = view.now_ms;
                view.activity.note_reply(now);
            }
        }
        Action::AskUserReply(s) => {
            if let Some(tx) = cx.ask_reply.take() {
                let _ = tx.send(s);
            }
            if view.activity.busy() {
                let now = view.now_ms;
                view.activity.note_reply(now);
            }
        }
        Action::TrustProject(yes) => {
            if yes {
                match config::trust(&cx.workspace) {
                    Ok(()) => {
                        cx.trusted = true;
                        reload_catalog(view, cx);
                        view.system("trusted this project's .ryter/");
                    }
                    Err(e) => view.error(e.to_string()),
                }
            } else {
                view.system("left project untrusted · project skills and config are ignored");
            }
        }
        Action::ExportSpend => export_spend(view, cx),
        Action::SaveBugReport { transcript, folder } => {
            let saved = ryter_app::diag::save_report(&ryter_app::diag::Report {
                home: &cx.home,
                cwd: &cx.workspace,
                trusted: cx.trusted,
                sandbox: cx.sandbox,
                cfg: &cx.cfg,
                program: "tui",
                session_id: &view.session_id,
                transcript,
                folder: &folder,
            });
            match saved {
                Ok(saved) => {
                    let line = ryter_app::diag::saved_line(&saved);
                    view.last_export = Some(saved.path.display().to_string());
                    view.system(line.clone());
                    cx.notice(Notice::BugReport(Ok(line)));
                }
                Err(why) => {
                    view.error(why.clone());
                    cx.notice(Notice::BugReport(Err(why)));
                }
            }
        }
        Action::SaveDoctorReport => {
            let Some(report) = cx.last_doctor.clone() else {
                view.warn("run /doctor first");
                return;
            };
            let path = cx.home.join("doctor-report.txt");
            match std::fs::write(&path, report.render()) {
                Ok(()) => {
                    let shown = path.display().to_string();
                    view.last_export = Some(shown.clone());
                    cx.notice(Notice::Exported(shown));
                }
                Err(e) => view.error(format!("{}: {e}", path.display())),
            }
        }
    }
}

// -- panels ---------------------------------------------------------------------

fn open_panel(view: &mut View, cx: &mut Ctx, id: PanelId) {
    let env = cx.env();
    let then = panel::open(view, id, &env);
    panel::sync_composer(view);
    if then != Action::None {
        perform(view, cx, then);
    }
    match id {
        // Every keyed connection's models: the All hats seat lists them
        // as a hat's does.
        PanelId::Models | PanelId::Benchmark => cx.send(Work::ListAllModels),
        // The logs are the truth; replace the live running copy with them.
        PanelId::Spend | PanelId::SpendDrawer => {
            load_project_spend(view, &cx.home, &cx.workspace);
        }
        PanelId::Theme => {
            cx.theme_before_preview = Some((view.theme_name.clone(), cx.theme));
        }
        PanelId::Doctor => run_doctor(view, cx),
        // A local runtime's state: is it up, and what has it loaded.
        PanelId::Providers => probe_runtimes(view, cx),
        _ => {}
    }
}

fn run_doctor(view: &View, cx: &mut Ctx) {
    // The same report as the window's Doctor sheet and `ryter doctor`
    // (ryter-app's doctor). The active connection is reached on a thread
    // of its own: its row waits, and the rest are there at once.
    let connection = view.connection.clone();
    let report = ryter_app::doctor::report(&ryter_app::doctor::Opts {
        home: &cx.home,
        cwd: &cx.workspace,
        trusted: cx.trusted,
        sandbox: cx.sandbox,
        connection: &connection,
    });
    let rows = report
        .checks
        .iter()
        .map(|c| {
            let status = crate::panel::doctor::status_word(c.status);
            (c.name.clone(), status.to_string(), c.detail.clone())
        })
        .collect();
    cx.last_doctor = Some(report);
    cx.notice(Notice::Doctor(rows));
    let cfg = cx.cfg.clone();
    let tx = cx.notice_tx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(Notice::DoctorRow(ryter_core::doctor::reach(
            &cfg,
            &connection,
        )));
    });
}

// -- sessions -------------------------------------------------------------------

fn new_session(view: &mut View, cx: &mut Ctx) {
    view.panels.clear();
    panel::sync_composer(view);
    let dropped = view.reset_transcript();
    view.spend = None;
    view.spend_unknown = false;
    view.turn_spend_from = None;
    view.unpriced_calls = 0;
    view.spend_by_role.clear();
    view.spend_by_conn.clear();
    view.spend_records.clear();
    view.refresh_spend();
    view.ctx_tokens = Some(0);
    view.ctx_pct = Some(0);
    view.ctx_messages = None;
    view.ctx_breakdown.clear();
    view.ctx_parts.clear();
    view.session_title.clear();
    cx.send(Work::New);
    view.system("new session");
    view.say_queue_dropped(dropped);
}

fn resume(view: &mut View, cx: &mut Ctx, id: &str) {
    if view.busy {
        view.warn("cancel the running turn first");
        return;
    }
    // Only this project's (#247): `find` falls back to every project's.
    match Session::find_here(&cx.home, &cx.workspace, id) {
        Ok(s) => {
            view.panels.clear();
            panel::sync_composer(view);
            let dropped = fill_view_from_session(view, &s);
            cx.send(Work::Resume(view.session_id.clone()));
            view.system(format!(
                "resumed {} · {}",
                short_id(&s),
                if s.meta.title.is_empty() {
                    "untitled"
                } else {
                    s.meta.title.as_str()
                }
            ));
            view.say_queue_dropped(dropped);
        }
        Err(e) => view.error(e.to_string()),
    }
}

/// The worker's request for a rewind, a fork, an export or the lists
/// they pick from (0.73.0). Edit and resend puts the turn's text back in
/// the prompt, to be edited and sent as any message.
pub(crate) fn rewind_work(action: &Action) -> Option<Work> {
    Some(match action {
        Action::Rewind { turn, scope, force } => Work::Rewind {
            turn: *turn,
            scope: *scope,
            force: *force,
        },
        Action::Fork { id, upto } => Work::Fork {
            id: id.clone(),
            upto: *upto,
        },
        Action::Export { id, format } => Work::Export {
            id: id.clone(),
            format: *format,
            path: None,
        },
        Action::ListTurns => Work::ListTurns,
        Action::ListCheckpoints => Work::ListCheckpoints,
        _ => return None,
    })
}

/// `/changes` since a checkpoint: the open `/changes` takes the scope, or
/// one opens on it.
fn changes_since(view: &mut View, cx: &mut Ctx, sha: String, turn: Option<u64>) {
    if !view.panels.stack.iter().any(|p| p.kind() == "changes") {
        open_panel(view, cx, PanelId::Changes);
    }
    panel::on_notice(view, &Notice::ChangesSince { sha, turn });
}

fn delete_session(view: &mut View, cx: &mut Ctx, id: &str) {
    match Session::find(&cx.home, Some(&cx.workspace), id) {
        Ok(s) => {
            let short = short_id(&s);
            let current = s.meta.id.as_str() == view.session_id;
            match Session::remove(&s.dir) {
                Ok(()) => {
                    if current {
                        new_session(view, cx);
                    }
                    view.refresh_sessions_count();
                    view.system(format!("deleted session {short}"));
                    cx.notice(Notice::SessionsChanged);
                }
                Err(e) => view.error(e.to_string()),
            }
        }
        Err(e) => view.error(e.to_string()),
    }
}

fn clean_storage(view: &mut View, cx: &mut Ctx, plan: &ryter_core::storage::Plan) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let said = match ryter_core::storage::apply(&cx.home, plan, now) {
        Ok(done) => {
            view.refresh_sessions_count();
            view.system(format!("storage · {}", done.summary()));
            done.summary()
        }
        Err(e) => {
            view.error(format!("storage cleanup stopped: {e}"));
            format!("stopped: {e}")
        }
    };
    cx.notice(Notice::SessionsChanged);
    cx.notice(Notice::StorageCleaned(said));
}

/// Rebuild the transcript from a saved session (`/resume`, startup).
/// The hat note Ryter puts in front of a solo message is for the model; the
/// chat shows what the user typed.
fn strip_hat_note(content: &str) -> String {
    // And without the block naming the files it mentioned (#219).
    let content = ryter_core::mention::strip(content);
    match ryter_core::Role::note_rest(content) {
        Some(rest) => match rest.split_once("]\n\n") {
            Some((_, typed)) => typed.to_string(),
            None => content.to_string(),
        },
        None => content.to_string(),
    }
}

/// The hat a saved message's note names: `[hat: review — …]`.
fn hat_of_note(content: &str) -> Option<ryter_core::Role> {
    ryter_core::Role::note_rest(content)?
        .split([' ', ']'])
        .next()?
        .parse()
        .ok()
}

/// Returns how many queued messages the reset dropped, for the caller to
/// say once its own lines are in.
pub fn fill_view_from_session(view: &mut View, session: &Session) -> usize {
    let dropped = view.reset_transcript();
    view.auto = session.meta.auto;
    view.session_id = session.meta.id.to_string();
    view.session_title = session.meta.title.clone();
    // A session left in crew mode, before it was removed, opens in build.
    view.set_mode(
        session
            .meta
            .mode
            .map_or(ryter_core::Role::Build, ryter_core::Role::hat),
    );
    view.agent_hat = view.mode;
    let spend = ryter_app::saved::spend(&session.meta);
    view.spend = spend.usd;
    view.spend_unknown = spend.unknown;
    // No turn of this session has run here yet: the drawer's "this turn"
    // must not count from the session shown before it.
    view.turn_spend_from = None;
    // A session saved under a connection's old name (`spacexai`) keeps it
    // on disk and runs on the new one: the worker fetches, tags and prices
    // by the new name, and the view must ask by the same.
    view.connection = ryter_core::canonical_connection(&session.meta.connection).to_string();
    view.model = session.meta.model.clone();
    // The saved messages don't say which hat's model wrote each, so they
    // carry the one every hat uses.
    let model = view.model.clone();
    let log = ryter_app::saved::logged(&session.dir);
    fill_chat(view, &session.transcript, &model, &log);
    view.turn = view.turn.max(1);
    view.scroll.to_bottom();
    view.agent_hat = view.mode;
    // The chat was rebuilt through the live path, which counted its tool
    // calls again without their hats: the log has what really happened.
    view.rack = ryter_core::rack::Rack::from_log(&session.dir.join("events.jsonl"));
    view.spend_by_role.clear();
    view.spend_by_conn.clear();
    view.unpriced_calls = 0;
    // The review's rows are the log's, through the shared view.
    view.spend_records = session.spend_log().unwrap_or_default();
    view.refresh_spend();
    if let Ok(recs) = session.spend_log() {
        for r in recs {
            if r.incomplete && r.total_usd.is_some() {
                view.unpriced_calls += 1;
            }
            let role = r.role.to_string();
            match r.total_usd {
                Some(v) => {
                    *view.spend_by_role.entry(role).or_insert(0.0) += v;
                    *view.spend_by_conn.entry(r.connection).or_insert(0.0) += v;
                }
                None => view.unpriced_calls += 1,
            }
        }
    }
    dropped
}

/// Rebuild one conversation's chat from its saved messages, through the
/// same path a live turn takes, so a resumed session reads as it did.
/// How each tool call ended is read as the window reads it
/// ([`ryter_app::saved::calls`], with the session's event log), so a
/// resumed call failed, worked or never ran on both screens alike.
fn fill_chat(
    view: &mut View,
    messages: &[ryter_core::Message],
    model: &str,
    log: &[ryter_app::saved::Logged],
) {
    use ryter_app::saved::Outcome;
    let saved = ryter_app::saved::calls(messages, log);
    let ended: std::collections::HashMap<usize, Outcome> = saved
        .iter()
        .filter_map(|c| c.result.map(|r| (r, c.outcome)))
        .collect();
    // Steps whose whole output was saved say so again, as they did live:
    // each its own file, by the result's row, so a reused id never lends
    // one call's file to another.
    let kept: std::collections::HashMap<usize, (String, u64)> = saved
        .iter()
        .filter_map(|c| Some((c.result?, c.saved.clone()?)))
        .collect();
    // So do steps whose result had values masked.
    let masked: std::collections::HashMap<usize, usize> = saved
        .iter()
        .filter(|c| c.masked > 0)
        .filter_map(|c| Some((c.result?, c.masked)))
        .collect();
    for (i, m) in messages.iter().enumerate() {
        match m.role.as_str() {
            // What Ryter asked of the model (a review, the fixes):
            // said in a line, as it was when it happened. The brief itself
            // is for the model, and the user didn't type it.
            "user" if strip_hat_note(&m.content).starts_with("[Ryter] ") => {
                let asked = strip_hat_note(&m.content);
                let first = asked
                    .trim_start_matches("[Ryter] ")
                    .split(['.', ':'])
                    .next()
                    .unwrap_or("")
                    .trim();
                let mut said = String::from("Ryter · ");
                let mut chars = first.chars();
                if let Some(c) = chars.next() {
                    said.extend(c.to_lowercase());
                    said.push_str(chars.as_str());
                }
                view.turn += 1;
                view.system(said);
            }
            // A message sent while the turn ran (#131): in the turn it
            // steered, as typed.
            "user" if m.content.starts_with(ryter_core::steer::NOTE) => {
                let typed = m.content[ryter_core::steer::NOTE.len()..].trim_start();
                let typed = ryter_core::mention::strip(typed);
                view.push(MessageKind::User, typed.to_string()).meta.aside = true;
            }
            "user" if !m.content.trim().is_empty() || !m.parts.is_empty() => {
                view.turn += 1;
                // What follows was said in this hat: it is named in its
                // color, as it was when it happened.
                if let Some(hat) = hat_of_note(&m.content) {
                    view.agent_hat = hat;
                }
                let shown = view.push(MessageKind::User, strip_hat_note(&m.content));
                // The images and PDFs sent with it, as they were said live.
                shown.meta.media = m.parts.iter().map(|p| p.info().tag()).collect();
                // The compaction's extract is no turn of the user's: the
                // sessions' search leaves it out.
                shown.meta.aside = ryter_core::compact::is_extract(m);
            }
            "assistant" => {
                if !m.content.trim().is_empty() {
                    view.push(
                        MessageKind::Assistant {
                            model: model.to_string(),
                        },
                        m.content.clone(),
                    );
                }
                // Replay through the live path, so a resumed session reads
                // the same as it did.
                if let Some(calls) = &m.tool_calls {
                    for c in calls {
                        let args: serde_json::Value =
                            serde_json::from_str(&c.arguments).unwrap_or(serde_json::Value::Null);
                        crate::run::events::apply(
                            view,
                            AgentEvent::ToolCall {
                                turn: 0,
                                at: 0,
                                id: c.id.clone(),
                                name: c.name.clone(),
                                // The project's command isn't in the call,
                                // and the run file may have changed since.
                                summary: Some(
                                    if ryter_core::tools::is_project_verb(&c.name)
                                        && c.name != "test"
                                    {
                                        String::new()
                                    } else {
                                        ryter_core::tool_summary(&c.name, &args)
                                    },
                                ),
                                args,
                                role: view.mode,
                            },
                        );
                    }
                }
                // No result was saved for these: Ryter stopped before they
                // ran or came back, so they aren't left looking in flight.
                for c in saved
                    .iter()
                    .filter(|c| c.message == i && c.result.is_none())
                {
                    view.stop_tool(&c.id);
                }
            }
            "tool" => {
                if let Some(id) = &m.tool_call_id {
                    let outcome = ended
                        .get(&i)
                        .copied()
                        .unwrap_or_else(|| ryter_app::saved::outcome(&m.content, None));
                    if outcome == Outcome::Interrupted {
                        view.stop_tool(id);
                        continue;
                    }
                    // Live, these came just before the result.
                    if let Some(values) = masked.get(&i) {
                        crate::run::events::apply(
                            view,
                            AgentEvent::ToolMasked {
                                id: id.clone(),
                                values: *values,
                            },
                        );
                    }
                    if let Some((path, bytes)) = kept.get(&i) {
                        crate::run::events::apply(
                            view,
                            AgentEvent::ToolOutputSaved {
                                id: id.clone(),
                                path: path.clone(),
                                bytes: *bytes,
                            },
                        );
                    }
                    crate::run::events::apply(
                        view,
                        AgentEvent::ToolResult {
                            id: id.clone(),
                            output: m.content.clone(),
                            is_error: outcome == Outcome::Failed,
                            duration_ms: None,
                            diff: None,
                        },
                    );
                    // A tool's images, as they followed its result live.
                    if !m.parts.is_empty() {
                        crate::run::events::apply(
                            view,
                            AgentEvent::Media {
                                id: Some(id.clone()),
                                items: m.parts.iter().map(|p| p.info()).collect(),
                            },
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

// -- connections & models -------------------------------------------------------

fn route_from_view(view: &View) -> config::LastRoute {
    config::LastRoute {
        connection: view.connection.clone(),
        model: view.model.clone(),
        context_length: view.ctx_window,
        input_per_million: view.price_in,
        output_per_million: view.price_out,
    }
}

/// Price the header from the book for the current connection, the one
/// the worker charges with, when a list event asked for it (`reprice` on
/// the view): the session's connection answered, with the session's model
/// on the list or without it. The route is saved with that header, an
/// unknown price included.
pub(crate) fn reprice(view: &mut View, cfg: &Config, home: &Path) {
    if std::mem::take(&mut view.reprice) {
        let model = view.model.clone();
        apply_pricing(view, cfg, home, &model);
        // The route carries the header as it is, an unpriced model
        // included: a merge would keep the price the book has just lost.
        let _ = config::save_route(home, &route_from_view(view));
    }
}

/// The header's price for `model`: what the session's turns are charged
/// at, from the book built as the worker builds it (the shipped and pulled
/// tables with this connection's own list over them), so the two never
/// part. The picker's in-memory price for the pair is the fallback when
/// the book has none.
fn apply_pricing(view: &mut View, cfg: &Config, home: &Path, model: &str) {
    let mut book = ryter_app::book_for(cfg, home, &view.connection);
    if book.rates(model).is_none() {
        let key = (view.connection.clone(), model.to_string());
        if let Some(&(i, o)) = view.catalog_rates.get(&key) {
            book.ingest_model_info(&[ryter_core::ModelInfo {
                id: model.to_string(),
                context_length: None,
                input_per_million: Some(i),
                output_per_million: Some(o),
                cached_per_million: None,
                cache_write_per_million: None,
                connection: None,
                created: None,
                tools: None,
                images: None,
                runtime: None,
                reasoning: None,
            }]);
        }
    }
    view.price_label = book.format_model_rates(model);
    match book.rates(model) {
        Some(r) => {
            view.price_in = Some(r.input_per_million);
            view.price_out = Some(r.output_per_million);
        }
        None => {
            view.price_in = None;
            view.price_out = None;
        }
    }
}

fn use_connection(view: &mut View, cx: &mut Ctx, name: &str) {
    let Some(conn) = cx.cfg.connections.get(name).cloned() else {
        view.error(format!("unknown connection {name}"));
        return;
    };
    match resolve_secret(&cx.cfg, &ConnectionId::new(name)) {
        Ok(key) => {
            let model = conn
                .default_model
                .clone()
                .or_else(|| cx.cfg.all_hats.model.clone())
                .unwrap_or_else(|| "grok-4.6".into());
            view.connection = name.to_string();
            view.model = model.clone();
            view.has_key = true;
            view.ctx_window = Some(view.window_of(name, &model));
            apply_pricing(view, &cx.cfg, &cx.home, &model);
            let _ = config::save_route(&cx.home, &route_from_view(view));
            view.system(format!("using {name} · {model}"));
            cx.send(Work::Reconnect {
                name: name.to_string(),
                model,
                key,
            });
            cx.send(Work::ListModels);
        }
        Err(_) => perform(view, cx, Action::BeginSetKey(name.to_string())),
    }
}

fn set_key(view: &mut View, cx: &mut Ctx, name: &str, key: &str) {
    match config::store_secret_at(&cx.home, name, key) {
        // Say where it landed: a keyring failure used to be silent, leaving the
        // user to assume the key was not on disk in plaintext.
        Ok(store) => {
            if let Some(c) = view.connections.iter_mut().find(|c| c.name == name) {
                c.has_key = true;
            }
            view.system(format!("key saved for {name} in {store}"));
            // A search provider's key is not a connection's: nothing to
            // switch to, and this session's search reads the key now.
            if cx.cfg.search.key_name() == Some(name) {
                view.search.has_key = true;
                view.system("web_search is ready in this session");
                cx.send(Work::ReloadSearch);
            } else {
                use_connection(view, cx, name);
            }
        }
        Err(e) => view.error(e.to_string()),
    }
}

/// The model every hat runs on. With a connection that is not the
/// session's, the session moves there first: the All hats seat lists every
/// keyed connection, as a hat's seat does, and a model is run by the
/// connection its row came from.
fn set_model(view: &mut View, cx: &mut Ctx, connection: Option<String>, model: String) {
    let connection = connection.unwrap_or_else(|| view.connection.clone());
    if !cx.cfg.connections.contains_key(&connection) {
        view.error(format!("unknown connection {connection}"));
        return;
    }
    match resolve_secret(&cx.cfg, &ConnectionId::new(&connection)) {
        Ok(key) => {
            let moved = connection != view.connection;
            if moved {
                view.connection = connection.clone();
                view.has_key = true;
            }
            view.model = model.clone();
            // The row's own length: `window_for` knows a model by Ryter's
            // name for it, and OpenRouter's `x-ai/grok-4.7` is not that.
            view.ctx_window = Some(view.window_of(&connection, &model));
            apply_pricing(view, &cx.cfg, &cx.home, &model);
            let _ = config::save_route(&cx.home, &route_from_view(view));
            // The model for all hats is every hat's: the ones that had
            // their own follow it again, and the line says which.
            let own = view.hats_follow();
            if !own.is_empty() {
                save_hats(view, cx);
            }
            let on = if moved {
                format!(" · using {connection}")
            } else {
                String::new()
            };
            view.system(format!(
                "model · {model}{on}{}",
                crate::view::followed(&own)
            ));
            check_model(cx, connection.clone(), model.clone(), "all modes".into());
            cx.send(Work::Reconnect {
                name: connection,
                model,
                key,
            });
        }
        Err(_) => perform(view, cx, Action::BeginSetKey(connection)),
    }
}

/// `/benchmark`: the bench's tasks on `model`, in a thread, as `ryter bench`
/// runs them; each step comes back as a notice, the table lands under
/// `~/.ryter/bench/`, and the headline in the chat.
fn start_bench(
    view: &mut View,
    cx: &mut Ctx,
    seats: Vec<ryter_bench::Seat>,
    level: Option<ryter_bench::Level>,
    sandbox: String,
) {
    if view.bench_running {
        view.error("a benchmark run is already going; its result lands in the chat");
        return;
    }
    if let Err(why) = ryter_bench::guard_available() {
        view.error(format!("benchmark: {why}"));
        return;
    }
    if view.busy {
        view.error("wait for the turn to finish before a benchmark run");
        return;
    }
    if seats.is_empty() {
        view.error("pick a model to run the bench on");
        return;
    }
    for seat in &seats {
        if !cx.cfg.connections.contains_key(&seat.connection) {
            view.error(format!("unknown connection {}", seat.connection));
            return;
        }
        if !config::has_secret(&cx.cfg, &seat.connection) {
            view.error(format!("connection {} has no API key", seat.connection));
            return;
        }
    }
    let tasks = ryter_bench::select(&[], level);
    if tasks.is_empty() {
        view.error("no task at that level");
        return;
    }
    let binary = match ryter_bench::own_binary() {
        Ok(b) => b,
        Err(e) => {
            view.error(format!("benchmark: {e}"));
            return;
        }
    };
    let stamp = ryter_core::clock::stamp().replace([' ', ':'], "-");
    let dir = match ryter_bench::fresh_dir(
        &cx.home.join("bench"),
        &ryter_bench::folder(&stamp, &seats),
    ) {
        Ok(dir) => dir,
        Err(e) => {
            view.error(format!("benchmark: could not make the run's folder: {e}"));
            return;
        }
    };
    let cancel = ryter_bench::Cancel::default();
    let opts = ryter_bench::Options {
        binary,
        connection: seats[0].connection.clone(),
        model: seats[0].model.clone(),
        timeout: std::time::Duration::from_secs(600),
        sandbox,
        dir,
        cancel: cancel.clone(),
        // A session's own commands run under this process too, so what a
        // killed guard leaves behind cannot be told from them here.
        adopts_orphans: false,
    };
    let on = match seats.as_slice() {
        [one] => format!("{} ({})", one.model, one.connection),
        _ => format!("{} models", seats.len()),
    };
    view.system(format!(
        "benchmark: {} task{} on {on}, 600 s per task, sandbox {} · the run is in {}",
        tasks.len(),
        if tasks.len() == 1 { "" } else { "s" },
        opts.sandbox,
        opts.dir.display()
    ));
    if let Some(note) = ryter_bench::guard_note(&opts.sandbox) {
        view.system(format!("benchmark: {note}"));
    }
    view.bench_running = true;
    cx.bench = Some(cancel);
    let tx = cx.notice_tx.clone();
    cx.bench_thread = Some(std::thread::spawn(move || {
        let progress = tx.clone();
        let comparison = ryter_bench::run_models(&tasks, &seats, &opts, |p| {
            let _ = progress.send(Notice::Bench(p));
        });
        let _ = tx.send(Notice::BenchDone(Box::new(comparison)));
    }));
}

/// `/update`: what `ryter update` does, on a thread of its own. A turn can
/// run meanwhile: only the files on disk change, and this Ryter keeps
/// running the program it started with until it restarts.
fn update_now(view: &mut View, cx: &mut Ctx) {
    if view.updating {
        view.system("update: already checking");
        return;
    }
    view.updating = true;
    view.system("update: checking for a newer release");
    let tx = cx.notice_tx.clone();
    let window = cx.cfg.update.window;
    std::thread::spawn(move || {
        let said = ryter_core::update::run_now(window).map_err(|e| e.to_string());
        let _ = tx.send(Notice::Updated(said));
    });
}

/// One tiny request with a tool: catch a data policy, missing tools, or no
/// credits when the model is chosen, not on its first message. Tried on a
/// thread of its own (ryter-app, as the window's choice is tried), so it
/// answers with `AgentEvent::ModelChecked` even while a turn runs.
fn check_model(cx: &mut Ctx, connection: String, model: String, seat: String) {
    cx.checks.check(&cx.cfg, &seat, &connection, &model);
}

/// Switch hats: the hat the next message goes to, now. The agent takes
/// the switch when it is idle, so one made during a turn is held until
/// the turn ends: the mode working finishes on its own model, and the
/// screen marks it apart from the mode chosen.
fn set_mode(view: &mut View, cx: &mut Ctx, role: ryter_core::Role) {
    view.set_mode(role);
    let role = view.mode;
    view.hats_pending += 1;
    if std::mem::take(&mut view.auto) {
        view.system(format!("auto off · {role} mode"));
    }
    cx.send(Work::SetRole(role, false));
}

/// Auto mode on (#129): the next message starts in plan, and Ryter goes on
/// to build by itself.
fn set_auto(view: &mut View, cx: &mut Ctx) {
    if view.auto {
        return;
    }
    view.auto = true;
    view.set_mode(ryter_core::Role::Plan);
    view.hats_pending += 1;
    view.system(
        "auto · Ryter plans and builds on its own: it takes its own plan, keeps a todo list, \
         and stops when the list is done, on a question, or on Esc · Tab leaves it",
    );
    cx.send(Work::SetRole(ryter_core::Role::Plan, true));
}

/// Ask each local connection's runtime how it stands, each on a thread of
/// its own; the answers come as [`Notice::RuntimeState`]. Cloud
/// connections are never asked.
fn probe_runtimes(view: &mut View, cx: &mut Ctx) {
    for (name, conn) in &cx.cfg.connections {
        if !ryter_core::llm::runtime::may_be_local(conn) {
            continue;
        }
        let key = resolve_secret(&cx.cfg, &ConnectionId::new(name)).unwrap_or_default();
        view.runtime_states
            .entry(name.clone())
            .or_insert_with(|| "asking the runtime…".into());
        let (tx, conn, name) = (cx.notice_tx.clone(), conn.clone(), name.clone());
        std::thread::spawn(move || {
            if let Some(st) = ryter_core::llm::runtime::state_blocking(&conn, &key) {
                let _ = tx.send(Notice::RuntimeState {
                    name,
                    line: st.line,
                });
            }
        });
    }
}

fn test_connection(view: &mut View, cx: &mut Ctx, name: &str) {
    let Some(conn) = cx.cfg.connections.get(name).cloned() else {
        view.error(format!("unknown connection {name}"));
        return;
    };
    let Ok(key) = resolve_secret(&cx.cfg, &ConnectionId::new(name)) else {
        cx.notice(Notice::ConnTest {
            name: name.to_string(),
            result: Err("no key".into()),
        });
        return;
    };
    view.conn_tests.insert(name.to_string(), "testing…".into());
    if ryter_core::llm::runtime::may_be_local(&conn) {
        let (tx, conn, key, name) = (
            cx.notice_tx.clone(),
            conn.clone(),
            key.clone(),
            name.to_string(),
        );
        std::thread::spawn(move || {
            if let Some(st) = ryter_core::llm::runtime::state_blocking(&conn, &key) {
                let _ = tx.send(Notice::RuntimeState {
                    name,
                    line: st.line,
                });
            }
        });
    }
    let tx = cx.notice_tx.clone();
    let name = name.to_string();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let result = match rt {
            Ok(rt) => {
                let provider = ryter_core::http_provider(&conn, key);
                let started = Instant::now();
                rt.block_on(provider.list_models())
                    .map(|_| started.elapsed().as_millis() as u64)
                    .map_err(|e| e.to_string())
            }
            Err(e) => Err(e.to_string()),
        };
        let _ = tx.send(Notice::ConnTest { name, result });
    });
}

/// `/provider`'s web-search row: save the choice to settings.toml, tell the
/// session, and go straight to the key when Tavily has none yet.
fn set_search(view: &mut View, cx: &mut Ctx, provider: String, url: Option<String>) {
    // Saved first, applied after: a save that fails leaves the config, the
    // row and the session as they were, or a later unrelated save would
    // have written the unsaved choice.
    let mut cfg = cx.cfg.clone();
    cfg.search.provider = provider.clone();
    cfg.search.url = url.clone();
    if let Err(e) = config::save_settings(&cx.home, &cfg) {
        view.error(e.to_string());
        return;
    }
    cx.cfg.search = cfg.search;
    let has_key = config::has_search_key(&cx.cfg.search);
    view.search = crate::view::SearchRow {
        provider: provider.clone(),
        url: url.clone(),
        has_key,
    };
    cx.send(Work::SetSearch(cx.cfg.search.clone()));
    match provider.as_str() {
        "" => view.system("web search · off"),
        "searxng" => view.system(format!(
            "web search · SearXNG at {}",
            url.unwrap_or_else(|| "http://localhost:8080".into())
        )),
        _ => view.system(format!("web search · {provider}")),
    }
    if !view.web {
        view.system("web is off in /settings; turn it on for the plan mode to search");
    }
    if !has_key {
        perform(view, cx, Action::BeginSetKey(provider));
    }
}

fn add_connection(view: &mut View, cx: &mut Ctx, name: &str, conn: ryter_core::ConnectionConfig) {
    let mut user = config::load_user_connections(&cx.home);
    user.insert(name.to_string(), conn.clone());
    if let Err(e) = config::save_user_connections(&cx.home, &user) {
        view.error(e.to_string());
        return;
    }
    cx.cfg.connections.insert(name.to_string(), conn.clone());
    // The worker lists models and reconnects from its own copy of the
    // connections: told, or a connection added here is one it never heard
    // of, so `/models` waits on its list for good and using it fails.
    cx.send(Work::SetConnections(cx.cfg.connections.clone()));
    view.connections.retain(|c| c.name != name);
    view.connections.push(ConnRow {
        name: name.to_string(),
        kind: conn.kind.clone(),
        model: conn.default_model.clone().unwrap_or_default(),
        has_key: config::has_secret(&cx.cfg, name),
        openrouter: conn.is_openrouter(),
        routing: conn.routing.clone(),
    });
    view.connections.sort_by(|a, b| a.name.cmp(&b.name));
    view.system(format!("added connection {name}"));
    if !config::has_secret(&cx.cfg, name) {
        perform(view, cx, Action::BeginSetKey(name.to_string()));
    }
}

fn remove_connection(view: &mut View, cx: &mut Ctx, name: &str) {
    if !config::user_connection_names(&cx.home)
        .iter()
        .any(|n| n == name)
    {
        view.warn(format!(
            "{name} is defined in config.toml — remove it there"
        ));
        return;
    }
    if name == view.connection {
        view.warn("switch to another connection first");
        return;
    }
    let mut user = config::load_user_connections(&cx.home);
    user.remove(name);
    match config::save_user_connections(&cx.home, &user) {
        Ok(()) => {
            // Its routing rules go with it; a later connection of the same
            // name starts with none.
            let mut routing = config::load_routing(&cx.home);
            if routing.remove(name).is_some() {
                if let Err(e) = config::save_routing(&cx.home, &routing) {
                    view.error(e.to_string());
                }
            }
            cx.cfg.connections.remove(name);
            cx.send(Work::SetConnections(cx.cfg.connections.clone()));
            view.connections.retain(|c| c.name != name);
            view.system(format!("removed connection {name}"));
        }
        Err(e) => view.error(e.to_string()),
    }
}

/// `/provider`'s routing form: save the rules to routing.toml, lay them on
/// the connection here and in the worker, and say what they do.
fn set_routing(
    view: &mut View,
    cx: &mut Ctx,
    name: &str,
    routing: Option<Box<ryter_core::RoutingConfig>>,
) {
    // Saved first, applied after, as the web-search row does: a save that
    // fails leaves the connection and the worker as they were.
    // A clear is saved as an empty table, not as no entry: the file lays
    // over config.toml, and an absent name would let a table written there
    // come back on the next launch. The name goes only with the connection.
    let mut file = config::load_routing(&cx.home);
    file.insert(
        name.to_string(),
        routing.as_deref().cloned().unwrap_or_default(),
    );
    if let Err(e) = config::save_routing(&cx.home, &file) {
        view.error(e.to_string());
        return;
    }
    if let Some(c) = cx.cfg.connections.get_mut(name) {
        c.routing = routing.clone();
    }
    cx.send(Work::SetRouting {
        name: name.to_string(),
        routing: routing.clone(),
    });
    if let Some(row) = view.connections.iter_mut().find(|c| c.name == name) {
        row.routing = routing.clone();
    }
    match &routing {
        Some(r) => view.system(format!(
            "{name} · {} · saved to ~/.ryter/routing.toml",
            panel::routing::summary(r)
        )),
        None => view.system(format!(
            "{name} · host left to OpenRouter · saved to ~/.ryter/routing.toml"
        )),
    }
}

// -- hats -----------------------------------------------------------------------

/// Save each hat's own model, and tell the worker.
fn save_hats(view: &mut View, cx: &mut Ctx) {
    if let Err(e) = config::save_hats(&cx.home, &view.hats) {
        view.error(e.to_string());
    }
    cx.cfg.hats = view.hats.clone();
    cx.send(Work::SetHats {
        hats: view.hats.clone(),
    });
}

/// Save durable gate rules, and tell the worker.
fn save_permissions(view: &mut View, cx: &mut Ctx) {
    if let Err(e) = config::save_permissions(&cx.home, &view.permissions) {
        view.error(e.to_string());
        return;
    }
    cx.cfg.permissions = view.permissions.clone();
    cx.send(Work::SetPermissions {
        permissions: view.permissions.clone(),
    });
}

// -- settings / theme -----------------------------------------------------------

fn save_settings(view: &mut View, cx: &mut Ctx) {
    // Built on a copy: a value refused below leaves the running config
    // as it was, so what runs and what is saved never part.
    let mut cfg = cx.cfg.clone();
    if !view.rounds_from_flag {
        cfg.limits.rounds = view.rounds;
    }
    cfg.sandbox.profile = view.sandbox_profile.clone();
    cfg.mcp.inbound = view.mcp_inbound;
    cfg.features.web = view.web;
    let claude_was = cfg.features.claude;
    cfg.features.claude = view.claude;
    cfg.ui = view.ui.clone();
    cfg.update.mode = view.update_mode;
    cfg.update.window = view.update_window;
    cfg.tools_mode = view.perm_mode.clone();
    // The settings once config.toml-only are checked and saved by the
    // code the window saves them with, in one write with the rest.
    if let Err(e) = ryter_app::sidecar_settings::save(&cx.home, &mut cfg, &view.sidecar) {
        view.error(e);
        return;
    }
    cx.cfg = cfg;
    view.system("settings saved");
    view.sidecar = ryter_app::SidecarSettings::from_config(&cx.cfg);
    view.ui.colors = cx.cfg.ui.colors.clone();
    view.ui.notify = cx.cfg.ui.notify.clone();
    view.ui.notify_unfocused_only = cx.cfg.ui.notify_unfocused_only;
    // The tools row sets the live gate as `/tools` does, and is what the
    // next session starts with.
    if let Some(mode) = ryter_core::ToolsMode::parse(&view.perm_mode) {
        if mode == ryter_core::ToolsMode::Yolo {
            view.system(
                "yolo · every question is a yes, outside the project and the project's \
                 .env included · what is refused stays refused · /tools ask turns it off",
            );
        }
        cx.send(Work::SetTools { mode });
    }
    // Live `[ui]` knobs that do not need a restart.
    view.panel_visible = view.ui.panel;
    view.activity.mode = crate::activity::Mode::parse(&view.ui.reasoning);
    if view.ui.theme != view.theme_name {
        let name = view.ui.theme.clone();
        apply_theme(view, cx, &name);
    }
    let mode = ColorMode::detect(&view.ui.colors, |k| std::env::var(k).ok());
    if mode != cx.color_mode {
        cx.color_mode = mode;
        let name = view.theme_name.clone();
        apply_theme(view, cx, &name);
    }
    // Claude Code's skills come and go with the setting.
    if claude_was != view.claude {
        reload_catalog(view, cx);
    }
    send_live_settings(view, cx);
    cx.send(Work::SetSidecarSettings(Box::new(view.sidecar.clone())));
}

/// Send the worker the settings as the screen has them.
fn send_live_settings(view: &View, cx: &mut Ctx) {
    cx.send(Work::SetSettings(ryter_app::LiveSettings {
        rounds: view.rounds,
        web: view.web,
        claude: view.claude,
        open_pages: view.ui.open_pages,
    }));
}

/// Load and degrade a theme; bump the render generation. Returns success.
fn apply_theme(view: &mut View, cx: &mut Ctx, name: &str) -> bool {
    match Theme::load_named(&cx.home, name) {
        Ok(t) => {
            cx.theme = t.degrade(cx.color_mode);
            view.theme_name = name.to_string();
            view.theme_generation += 1;
            true
        }
        Err(e) => {
            view.error(e);
            false
        }
    }
}

// -- mcp ------------------------------------------------------------------------

/// After a window, price or catalog save: the view, the loop's config and
/// the worker take what is in effect now, and the header is priced again.
fn overrides_saved(
    view: &mut View,
    cx: &mut Ctx,
    saved: Result<ryter_app::overrides::Saved, String>,
    said: &str,
) {
    match saved {
        Ok(s) => {
            view.context_windows = s.now.context_windows.clone();
            view.pricing = s.now.pricing.clone();
            view.spend_catalog = s.now.catalog;
            s.now.apply(&mut cx.cfg);
            cx.send(Work::SetModelOverrides(s.now));
            view.reprice = true;
            match s.note {
                Some(n) => view.warn(format!("{said} · {n}")),
                None => view.system(format!("{said} · saved to ~/.ryter/models.toml")),
            }
        }
        Err(e) => view.error(e),
    }
}

fn persist_mcp(view: &mut View, cx: &mut Ctx) {
    cx.cfg.mcp.inbound = view.mcp_inbound;
    cx.cfg.mcp.bind = view.mcp_bind.clone();
    if let Some(p) = &view.mcp_listen {
        cx.cfg.mcp.socket = Some(p.clone());
    }
    // The user's servers as the panel left them, the trusted project's as
    // they were loaded: never saved, never dropped from the list.
    view.mcp_servers = config::with_project_servers(&cx.cfg.mcp_servers, view.mcp_servers.clone());
    cx.cfg.mcp_servers = view.mcp_servers.clone();
    if let Err(e) = config::save_mcp(&cx.home, &cx.cfg) {
        view.error(e.to_string());
    }
    let tokens: std::collections::BTreeMap<String, String> =
        view.mcp_tokens.iter().cloned().collect();
    if let Err(e) = config::save_mcp_tokens(&cx.home, &tokens) {
        view.error(e.to_string());
    }
}

fn start_mcp_tcp(view: &mut View, cx: &mut Ctx) {
    if view.mcp_tcp_listen.is_some() {
        return;
    }
    let Some(bind) = view.mcp_bind.clone() else {
        view.warn("set a TCP bind address first");
        return;
    };
    let tokens: Vec<String> = view.mcp_tokens.iter().map(|(_, t)| t.clone()).collect();
    if let Err(e) = ryter_app::host::listen_tcp(&bind, tokens, cx.mcp_host.clone()) {
        view.error(format!("MCP tcp: {e}"));
        return;
    }
    view.mcp_tcp_listen = Some(bind.clone());
    view.system(format!("MCP tcp listening on {bind}"));
}

// -- catalog --------------------------------------------------------------------

fn reload_catalog(view: &mut View, cx: &Ctx) {
    view.catalog = ryter_core::skill::load_catalog_with(
        &cx.home,
        Some(&cx.workspace),
        cx.trusted,
        cx.cfg.features.claude,
    );
}

// -- spend export ---------------------------------------------------------------

fn export_spend(view: &mut View, cx: &mut Ctx) {
    // Into `~/.ryter/exports/`, as a session's export goes (0.73.0), and
    // the chat says where.
    match ryter_app::spend_view::write_csv(&cx.home, &view.session_id, &view.spend_view) {
        Ok(path) => {
            let shown = path.display().to_string();
            view.system(ryter_app::spend_view::exported_line(&path));
            view.last_export = Some(shown.clone());
            cx.notice(Notice::Exported(shown));
        }
        Err(why) => view.error(format!("not exported: {why}")),
    }
}

fn short_id(s: &Session) -> String {
    s.meta.id.as_str().chars().take(8).collect()
}

/// `~`-relative display path for the header.
/// Read what the project has cost, and note its root when that isn't `cwd`:
/// a repository around the folder counts the other folders in it too.
pub fn load_project_spend(view: &mut View, home: &Path, cwd: &Path) {
    let Ok(p) = ryter_core::project::project_spend(home, cwd) else {
        return;
    };
    let here = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    view.project_root = (p.root != here).then(|| display_home_path(&p.root));
    view.project_spend = Some(p);
}

pub fn display_home_path(cwd: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        if let Ok(rel) = cwd.strip_prefix(&home) {
            if rel.as_os_str().is_empty() {
                return "~".into();
            }
            return format!("~/{}", rel.display());
        }
    }
    cwd.display().to_string()
}

/// A file to open in the editor, checked by the shared open check: its
/// real path and line, or `None` with the refusal said in the chat.
pub fn edit_request(
    view: &mut View,
    workspace: &std::path::Path,
    path: &std::path::Path,
    line: Option<usize>,
) -> Option<(PathBuf, Option<usize>)> {
    match ryter_app::open::check_open(workspace, path) {
        Ok(real) => Some((real, line)),
        Err(why) => {
            view.warn(why);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A secret, or a file outside the project, never reaches the editor:
    /// the chat says why. A project file does, at its line.
    #[test]
    fn the_editor_is_only_asked_for_a_project_file_that_is_not_secret() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join(".env"), "K=1\n").unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        assert!(edit_request(&mut v, dir.path(), std::path::Path::new(".env"), Some(1)).is_none());
        assert!(v.messages.last().unwrap().body.contains("secret"));
        assert!(
            edit_request(
                &mut v,
                dir.path(),
                std::path::Path::new("/etc/hostname"),
                None
            )
            .is_none()
        );
        assert!(
            v.messages
                .last()
                .unwrap()
                .body
                .contains("outside the project")
        );
        let got = edit_request(&mut v, dir.path(), std::path::Path::new("a.rs"), Some(3)).unwrap();
        assert_eq!(got.0, dir.path().canonicalize().unwrap().join("a.rs"));
        assert_eq!(got.1, Some(3));
    }

    /// #205: a resumed call reads as the log says it ended, as the window
    /// shows it: a tool's own failure (`read_file failed: …`, which reads
    /// as done by its text) failed, a call Ryter answered with a stand-in
    /// and one with no result saved stopped, never running.
    #[test]
    fn a_resumed_call_ends_as_it_did() {
        use crate::chat::ToolStatus;
        use ryter_app::saved::Logged;
        use ryter_core::AgentEvent;
        let looks_bad = "error: none found\n";
        let looks_fine = "all good";
        let missing = "read_file failed: No such file or directory (os error 2)";
        let tool = |id: &str, content: &str| ryter_core::Message {
            role: "tool".into(),
            content: content.into(),
            tool_call_id: Some(id.into()),
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        };
        let call = |id: &str, name: &str, args: &str| ryter_core::AssistantToolCall {
            id: id.into(),
            name: name.into(),
            arguments: args.into(),
        };
        let messages = [
            ryter_core::Message {
                role: "user".into(),
                content: "go".into(),
                tool_call_id: None,
                tool_calls: None,
                messages_blocks: None,
                reasoning_details: None,
                parts: Vec::new(),
            },
            ryter_core::Message {
                role: "assistant".into(),
                content: String::new(),
                tool_call_id: None,
                tool_calls: Some(vec![
                    call("a", "write", r#"{"path":"a.rs","content":"x"}"#),
                    call("b", "bash", r#"{"command":"ls"}"#),
                    call("c", "bash", r#"{"command":"pwd"}"#),
                    call("d", "bash", r#"{"command":"true"}"#),
                    call("e", "bash", r#"{"command":"grep x"}"#),
                    call("f", "bash", r#"{"command":"make"}"#),
                ]),
                messages_blocks: None,
                reasoning_details: None,
                parts: Vec::new(),
            },
            tool("a", missing),
            tool("b", ryter_core::session::CANCELLED),
            tool("c", ryter_core::session::UNANSWERED),
            tool("e", looks_bad),
            tool("f", looks_fine),
        ];
        // The log as the session writes it, read the way resume reads it.
        let dir = tempfile::TempDir::new().unwrap();
        let events: String = [
            ("a", missing, true),
            ("b", ryter_core::session::CANCELLED, true),
            ("e", looks_bad, false),
            ("f", looks_fine, true),
        ]
        .iter()
        .map(|(id, output, is_error)| {
            let line = serde_json::to_string(&AgentEvent::ToolResult {
                id: (*id).into(),
                output: (*output).into(),
                is_error: *is_error,
                duration_ms: Some(1),
                diff: None,
            })
            .unwrap();
            format!("{line}\n")
        })
        .collect();
        std::fs::write(dir.path().join(ryter_core::session::EVENTS_FILE), events).unwrap();
        let log = ryter_app::saved::logged(dir.path());
        assert_eq!(log.len(), 4);
        let status = |log: &[Logged]| {
            let mut v = View::new("c".into(), "m".into(), "/tmp".into());
            fill_chat(&mut v, &messages, "m", log);
            v.messages
                .iter()
                .filter_map(|m| match m.kind {
                    MessageKind::Tool { status, .. } => Some(status),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let stops = [ToolStatus::Error, ToolStatus::Stopped, ToolStatus::Stopped];
        // Where the log and the text disagree, the log wins: `error: …`
        // logged as done is done, plain text logged as an error failed.
        let mut want = stops.to_vec();
        want.extend([ToolStatus::Stopped, ToolStatus::Ok, ToolStatus::Error]);
        assert_eq!(status(&log), want);
        // Without the log, the stand-ins and the tool's failure read the
        // same from the text, and the disagreeing two the other way.
        let mut want = stops.to_vec();
        want.extend([ToolStatus::Stopped, ToolStatus::Error, ToolStatus::Ok]);
        assert_eq!(status(&[]), want);
    }

    /// A resumed session says the images it carried where they were said
    /// live: under the user's message, and under the tool's row.
    #[test]
    fn a_resumed_session_says_its_images() {
        let png = ryter_core::media::from_bytes("shot.png", ryter_core::media::SAMPLE_PNG).unwrap();
        let msg =
            |role: &str, content: &str, parts: Vec<ryter_core::media::Part>| ryter_core::Message {
                role: role.into(),
                content: content.into(),
                tool_call_id: (role == "tool").then(|| "c1".to_string()),
                tool_calls: None,
                messages_blocks: None,
                reasoning_details: None,
                parts,
            };
        let mut call = msg("assistant", "", Vec::new());
        call.tool_calls = Some(vec![ryter_core::AssistantToolCall {
            id: "c1".into(),
            name: "use_tool".into(),
            arguments: r#"{"server":"shots","tool":"take"}"#.into(),
        }]);
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        fill_chat(
            &mut v,
            &[
                msg("user", "what is wrong?", vec![png.clone()]),
                call,
                msg("tool", "taken", vec![png]),
            ],
            "m",
            &[],
        );
        let user = v
            .messages
            .iter()
            .find(|m| matches!(m.kind, MessageKind::User))
            .unwrap();
        assert_eq!(user.meta.media, ["[image: shot.png · 1 KB]"]);
        let row = v
            .messages
            .iter()
            .find(|m| m.meta.tool_id.as_deref() == Some("c1"))
            .unwrap();
        assert_eq!(row.meta.media, ["[image: shot.png · 1 KB]"]);
    }

    /// A resumed session shows a message sent mid-turn as it was typed,
    /// inside the turn it steered (#131).
    #[test]
    fn a_resumed_steer_reads_as_typed_in_its_turn() {
        let msg = |role: &str, content: String| ryter_core::Message {
            role: role.into(),
            content,
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        };
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        fill_chat(
            &mut v,
            &[
                msg("user", "update the client".into()),
                msg("assistant", "Reading it.".into()),
                msg("user", ryter_core::steer::as_sent("use the v2 endpoint")),
                msg("assistant", "Using v2.".into()),
            ],
            "m",
            &[],
        );
        let users: Vec<&str> = v
            .messages
            .iter()
            .filter(|m| matches!(m.kind, MessageKind::User))
            .map(|m| m.body.as_str())
            .collect();
        assert_eq!(users, ["update the client", "use the v2 endpoint"]);
        assert_eq!(v.turn, 1);
    }

    /// A hit from `/sessions` opens on the match it showed: the
    /// compaction's extract and a steering note are in the chat, and
    /// `Ctrl+F` finds words in them, but the sessions' search does not
    /// count them, so neither moves the match a hit names.
    #[test]
    fn a_hit_opens_on_its_own_match_past_the_extract_and_a_steer() {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let msg = |role: &str, content: String| ryter_core::Message {
            role: role.into(),
            content,
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        };
        let mut s =
            ryter_core::Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        for m in [
            msg(
                "user",
                "[compacted earlier context]\nThe user asked: move to postgres".into(),
            ),
            msg("user", "carry on".into()),
            msg("assistant", "Working on it.".into()),
            msg("user", ryter_core::steer::as_sent("keep postgres 16")),
            msg("assistant", "Postgres 16 it is.".into()),
            msg(
                "user",
                format!(
                    "see @notes.md\n\n{}\npostgres again",
                    ryter_core::mention::BLOCK_HEAD
                ),
            ),
            msg("assistant", "And postgres once more.".into()),
        ] {
            s.push_message(m).unwrap();
        }
        let hits = ryter_core::search::search(home.path(), cwd.path(), "postgres").unwrap();
        assert_eq!(hits.len(), 2, "{hits:?}");
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        fill_chat(&mut v, &s.transcript, "m", &[]);
        // Every match is the bar's: the extract's, the steer's and the
        // two answers' (the mention block is not shown).
        assert_eq!(crate::find::matches(&v, "postgres").len(), 4);
        for (nth, said) in [(0, "Postgres 16 it is."), (1, "And postgres once more.")] {
            crate::find::open_at(&mut v, "postgres", nth);
            let (id, _) = v.find.as_ref().unwrap().current.unwrap();
            let body = &v.messages.iter().find(|m| m.id == id).unwrap().body;
            assert_eq!(body, said, "hit {nth}");
        }
    }

    /// #220: a provider that sends no call ids gets `call_1` from Ryter
    /// every round. A resumed session's rows each name their own saved
    /// file, from the log's order, and a round that was not cut none.
    #[test]
    fn a_resumed_reused_id_keeps_each_rows_own_saved_output() {
        let msg = |role: &str, content: &str| ryter_core::Message {
            role: role.into(),
            content: content.into(),
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        };
        let call = |cmd: &str| {
            let mut m = msg("assistant", "");
            m.tool_calls = Some(vec![ryter_core::AssistantToolCall {
                id: "call_1".into(),
                name: "bash".into(),
                arguments: serde_json::json!({ "command": cmd }).to_string(),
            }]);
            m
        };
        let result = |content: &str| {
            let mut m = msg("tool", content);
            m.tool_call_id = Some("call_1".into());
            m
        };
        let messages = [
            msg("user", "run them"),
            call("seq 1 30000"),
            result("1\n… seq …"),
            call("cat big.log"),
            result("log\n… big …"),
            call("true"),
            result("[exit 0]"),
        ];
        let dir = tempfile::TempDir::new().unwrap();
        let saved = |path: &str, bytes: u64| AgentEvent::ToolOutputSaved {
            id: "call_1".into(),
            path: path.into(),
            bytes,
        };
        let done = |output: &str| AgentEvent::ToolResult {
            id: "call_1".into(),
            output: output.into(),
            is_error: false,
            duration_ms: Some(1),
            diff: None,
        };
        let events: String = [
            saved("/s/out/call_1.txt", 40_000),
            done("1\n… seq …"),
            saved("/s/out/call_1-2.txt", 50_000),
            done("log\n… big …"),
            // 0.80.0: the values masked in a result come back with it.
            AgentEvent::ToolMasked {
                id: "call_1".into(),
                values: 3,
            },
            done("[exit 0]"),
        ]
        .iter()
        .map(|e| format!("{}\n", serde_json::to_string(e).unwrap()))
        .collect();
        std::fs::write(dir.path().join(ryter_core::session::EVENTS_FILE), events).unwrap();
        let log = ryter_app::saved::logged(dir.path());
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        fill_chat(&mut v, &messages, "m", &log);
        let rows: Vec<Option<&str>> = v
            .messages
            .iter()
            .filter(|m| matches!(m.kind, MessageKind::Tool { .. }))
            .map(|m| m.meta.saved.as_ref().map(|(p, _)| p.as_str()))
            .collect();
        assert_eq!(
            rows,
            [Some("/s/out/call_1.txt"), Some("/s/out/call_1-2.txt"), None]
        );
        let masked: Vec<usize> = v
            .messages
            .iter()
            .filter(|m| matches!(m.kind, MessageKind::Tool { .. }))
            .map(|m| m.meta.masked)
            .collect();
        assert_eq!(masked, [0, 0, 3]);
    }

    /// The model picker shows a provider's price; the sidebar must use it
    /// when the built-in book doesn't know the model.
    #[test]
    fn the_sidebar_uses_the_catalog_price() {
        let mut v = View::new(
            "openrouter".into(),
            "vendor/new-model".into(),
            "/tmp".into(),
        );
        let cfg = Config::default();
        let home = tempfile::tempdir().unwrap();
        apply_pricing(&mut v, &cfg, home.path(), "vendor/new-model");
        assert_eq!(v.price_in, None, "unknown to the book and no catalog yet");
        // Another connection's price for the same id is not this one's.
        v.catalog_rates
            .insert(("spacexsi".into(), "vendor/new-model".into()), (9.0, 9.0));
        apply_pricing(&mut v, &cfg, home.path(), "vendor/new-model");
        assert_eq!(v.price_in, None, "priced on another connection only");
        v.catalog_rates.insert(
            ("openrouter".into(), "vendor/new-model".into()),
            (0.15, 0.6),
        );
        apply_pricing(&mut v, &cfg, home.path(), "vendor/new-model");
        assert_eq!(v.price_in, Some(0.15));
        assert_eq!(v.price_out, Some(0.6));
        assert!(!v.price_label.contains('?'), "{}", v.price_label);
    }

    /// A list from the session's connection without the session's model
    /// took its catalog price away: the header goes back to the book's,
    /// which has none for an id only the list knew.
    #[test]
    fn the_header_is_repriced_from_the_book() {
        let mut v = View::new("openrouter".into(), "vendor/gone".into(), "/tmp".into());
        let cfg = Config::default();
        let home = tempfile::tempdir().unwrap();
        v.catalog_rates
            .insert(("openrouter".into(), "vendor/gone".into()), (1.0, 2.0));
        apply_pricing(&mut v, &cfg, home.path(), "vendor/gone");
        assert_eq!((v.price_in, v.price_out), (Some(1.0), Some(2.0)));
        // Not asked: nothing moves.
        reprice(&mut v, &cfg, home.path());
        assert_eq!((v.price_in, v.price_out), (Some(1.0), Some(2.0)));
        // Asked, as the list event does once the rate is gone.
        v.catalog_rates.clear();
        v.reprice = true;
        reprice(&mut v, &cfg, home.path());
        assert!(!v.reprice);
        assert_eq!((v.price_in, v.price_out), (None, None));
        // The route carries the unpriced header: not a merge.
        let route = config::load_last_route(home.path()).unwrap();
        assert_eq!(route.model, "vendor/gone");
        assert_eq!(route.input_per_million, None);
    }

    /// The header is priced as the book charges: a list row with its own
    /// cache price is the book's rate for that id even where the shipped
    /// table knows it, so the header takes the row, not the table.
    #[test]
    fn the_header_is_priced_as_the_book_charges() {
        let mut v = View::new("openrouter".into(), "grok-4.6".into(), "/tmp".into());
        let cfg = Config::default();
        let home = tempfile::tempdir().unwrap();
        apply_pricing(&mut v, &cfg, home.path(), "grok-4.6");
        let shipped = v.price_in.expect("the shipped table knows grok-4.6");
        ryter_core::llm::model_cache::save(
            home.path(),
            "openrouter",
            &[ryter_core::ModelInfo {
                id: "grok-4.6".into(),
                context_length: None,
                input_per_million: Some(7.0),
                output_per_million: Some(8.0),
                cached_per_million: Some(1.0),
                cache_write_per_million: None,
                connection: None,
                created: None,
                tools: None,
                images: None,
                runtime: None,
                reasoning: None,
            }],
        );
        apply_pricing(&mut v, &cfg, home.path(), "grok-4.6");
        assert_ne!(shipped, 7.0);
        assert_eq!((v.price_in, v.price_out), (Some(7.0), Some(8.0)));
        let book = ryter_app::book_for(&cfg, home.path(), "openrouter");
        assert_eq!(
            book.rates("grok-4.6").map(|r| r.input_per_million),
            Some(7.0)
        );
    }
}
