//! `ryter-gui`: Ryter in a window. The same session engine as the TUI
//! (`ryter-app`), drawn by a web view. Run it in a project folder, or give
//! the folder: `ryter-gui ~/code/pantry`.

#![forbid(unsafe_code)]

mod attach;
mod bridge;
mod notify;
mod projects;

use std::process::ExitCode;
use std::sync::mpsc;

use bridge::Cmd;

type Cmds<'a> = tauri::State<'a, mpsc::Sender<Cmd>>;

/// The page loaded: send it the picture.
#[tauri::command]
fn hello(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Hello);
}

/// A message: a new turn, or a steer for the running one.
#[tauri::command]
fn send(text: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Send(text));
}

/// A message held until the turn under way is done (*Queue*, Alt+Enter).
#[tauri::command]
fn queue(text: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Queue(text));
}

/// Take a queued message off the queue: `index` 0 is the oldest, and
/// `text` is what the chip showed.
#[tauri::command]
fn unqueue(index: usize, text: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Unqueue { index, text });
}

/// `Esc`: drop the newest queued message, or with none waiting stop the
/// running turn.
#[tauri::command]
fn escape(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Escape);
}

/// The palette's rows for your commands and skills.
#[tauri::command]
fn slash_list(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::SlashList);
}

/// The project files for an `@` mention being typed: they come back as a
/// `mentions` event.
#[tauri::command]
fn mentions(query: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Mentions(query));
}

/// Stop the running turn.
#[tauri::command]
fn stop(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Stop);
}

/// Start a new session.
#[tauri::command]
fn new_session(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::NewSession);
}

/// Open a saved session.
#[tauri::command]
fn resume(id: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Resume(id));
}

/// Plan or build, and auto.
#[tauri::command]
fn set_mode(mode: String, auto: bool, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::SetMode { mode, auto });
}

/// Answer a card.
#[tauri::command]
fn answer(id: u64, answer: serde_json::Value, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Answer { id, answer });
}

/// `/undo`, or `/undo force` from the Force button on a refusal.
#[tauri::command]
fn undo(force: Option<bool>, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Undo {
        force: force.unwrap_or(false),
    });
}

/// Run on another model.
#[tauri::command]
fn set_model(connection: String, model: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Model { connection, model });
}

/// Trust the project's `.ryter/` settings.
#[tauri::command]
fn trust(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Trust);
}

/// Set the session's title.
#[tauri::command]
fn rename(title: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Rename(title));
}

/// Delete a saved session.
#[tauri::command]
fn delete_session(id: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::DeleteSession(id));
}

/// Look for words in what was said in this project's sessions.
#[tauri::command]
fn search_sessions(query: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::SearchSessions(query));
}

/// Rename, pin or archive any session in the list.
#[tauri::command]
fn mark_session(
    id: String,
    title: Option<String>,
    pinned: Option<bool>,
    archived: Option<bool>,
    cmds: Cmds<'_>,
) {
    let _ = cmds.send(Cmd::MarkSession {
        id,
        title,
        pinned,
        archived,
    });
}

/// `/redo`, or `/redo force`.
#[tauri::command]
fn redo(force: Option<bool>, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Redo {
        force: force.unwrap_or(false),
    });
}

/// Rewind to the start of turn `turn` (0.73.0): `scope` is `both`,
/// `conversation` or `files`; `force` from the Force button on a refusal.
#[tauri::command]
fn rewind(turn: u64, scope: String, force: Option<bool>, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Rewind {
        turn,
        scope,
        force: force.unwrap_or(false),
    });
}

/// Fork a session (this one with no `id`) before turn `upto` (the whole
/// conversation with none), and go on in the fork.
#[tauri::command]
fn fork(id: Option<String>, upto: Option<u64>, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Fork { id, upto });
}

/// Export a session (this one with no `id`) as `md` or `json`.
#[tauri::command]
fn export(id: Option<String>, format: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Export { id, format });
}

/// The session's turns and checkpoints, again.
#[tauri::command]
fn rewind_lists(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::RewindLists);
}

/// `/compact`.
#[tauri::command]
fn compact(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Compact);
}

/// `/btw <question>`.
#[tauri::command]
fn btw(question: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Btw(question));
}

/// The side question's popover closed while it was out.
#[tauri::command]
fn btw_stop(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::BtwStop);
}

/// `/context`.
#[tauri::command]
fn context(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Context);
}

/// `/spend`, or the spend chip: the Spend sheet.
#[tauri::command]
fn spend(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Spend);
}

/// The Spend sheet's Export CSV, to `~/.ryter/exports`.
#[tauri::command]
fn spend_export(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::SpendExport);
}

/// `/tools`: ask, always or yolo.
#[tauri::command]
fn set_tools(mode: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::SetTools(mode));
}

/// The effort chip (0.77.0): its menu, for the mode's model.
#[tauri::command]
fn effort_menu(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::EffortMenu);
}

/// `/effort <level> [session]`, typed or picked from the effort chip.
#[tauri::command]
fn effort(args: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Effort(args));
}

/// `/stop`: stop the product Ryter started.
#[tauri::command]
fn stop_product(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::StopProduct);
}

/// `/changes`: `turn` or `uncommitted`.
#[tauri::command]
fn changes_view(scope: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::ChangesView(scope));
}

/// A tool output saved whole: the read-only viewer's text.
#[tauri::command]
fn saved_output(path: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::SavedOutput(path));
}

/// A file the system prompt holds, from the Context sheet: the read-only
/// viewer's text.
#[tauri::command]
fn prompt_file(file: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::PromptFile(file));
}

/// A code block's highlighted runs (the TUI's highlighter), no session
/// needed. Off the main thread: the first block loads the syntaxes.
#[tauri::command]
async fn highlight(lang: Option<String>, hint: Option<String>, code: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        bridge::highlight_view(lang.as_deref(), hint.as_deref(), &code)
    })
    .await
    .unwrap_or(serde_json::Value::Null)
}

/// A link from a reply: checked, then given to the system's browser. The
/// window itself never goes to it.
/// Off the main thread: the opener may take a moment to answer.
#[tauri::command]
async fn open_link(url: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || bridge::open_link(&url, &ryter_core::page::open))
        .await
        .map_err(|e| e.to_string())?
}

/// A file a reply or a tool row names, for the read-only viewer.
#[tauri::command]
fn view_file(path: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::ViewFile(path));
}

/// Open a file in the user's editor (or with the system's opener).
#[tauri::command]
fn open_in_editor(path: String, line: Option<u32>, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::OpenInEditor { path, line });
}

/// Put a file back, or one change of it.
#[tauri::command]
fn revert(base: String, path: String, hunk: Option<usize>, cmds: Cmds<'_>) {
    let _ = cmds.send(match hunk {
        Some(hunk) => Cmd::RevertHunk { base, path, hunk },
        None => Cmd::Revert { base, path },
    });
}

/// `/commit`: open the panel.
#[tauri::command]
fn commit_open(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::CommitOpen);
}

/// Draft a commit message for these files.
#[tauri::command]
fn draft_commit(paths: Vec<String>, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::DraftCommit(paths));
}

/// Commit these files; `anyway` past the pre-commit secret check, once
/// the user saw what it found and chose "Commit anyway".
#[tauri::command]
fn commit(
    paths: Vec<String>,
    message: String,
    receipt: bool,
    anyway: Option<bool>,
    cmds: Cmds<'_>,
) {
    let _ = cmds.send(Cmd::Commit {
        paths,
        message,
        receipt,
        anyway: anyway.unwrap_or(false),
    });
}

/// A pasted file's bytes, sent as the request's raw body (no base64, no
/// JSON array): the session reads what they are from the bytes themselves.
#[tauri::command]
fn attach_bytes(request: tauri::ipc::Request<'_>, cmds: Cmds<'_>) -> Result<(), String> {
    match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => {
            // Over every limit: refused here, not copied to the session.
            if let Some(why) = pasted_too_big(bytes) {
                return Err(why);
            }
            let _ = cmds.send(Cmd::AttachBytes(bytes.clone()));
            Ok(())
        }
        tauri::ipc::InvokeBody::Json(_) => Err("a pasted file comes as its bytes".into()),
    }
}

/// Why a pasted file's bytes are refused before the session sees them:
/// over the most a PDF or an image is sent at, by their kind.
fn pasted_too_big(bytes: &[u8]) -> Option<String> {
    use ryter_core::media;
    let size = bytes.len() as u64;
    let pdf = media::sniff(bytes) == Some("application/pdf");
    let cap = if pdf {
        media::PDF_MAX_BYTES
    } else {
        media::IMAGE_MAX_BYTES
    };
    (size > cap).then(|| media::too_big("the pasted file", size, pdf))
}

/// Ctrl+V where the page could read no image: the system clipboard's.
#[tauri::command]
fn paste_image(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::PasteImage);
}

/// `/attach <path>`: a file from the project, read by the session.
#[tauri::command]
fn attach_path(path: String, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::AttachTyped(path));
}

/// A chip's ×.
#[tauri::command]
fn remove_attachment(id: u32, cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::RemoveAttachment(id));
}

/// Attach…: the file dialog; what is chosen goes to the tray.
#[tauri::command]
fn choose_files(window: tauri::WebviewWindow, cmds: Cmds<'_>) -> Result<(), String> {
    let tx = cmds.inner().clone();
    attach::choose_files(&window, move |paths| {
        let _ = tx.send(Cmd::AttachPaths(paths));
    })
}

/// Debug builds only: `RYTER_GUI_DRIVE=<file.js>` runs that script in the
/// page once it has loaded, so a test can press the window's buttons where
/// no input can be sent (a headless compositor). A release build has no such
/// door.
#[cfg(debug_assertions)]
fn drive(app: tauri::AppHandle) {
    use tauri::Manager;
    let Some(path) = std::env::var_os("RYTER_GUI_DRIVE") else {
        return;
    };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(2500));
        let Ok(js) = std::fs::read_to_string(&path) else {
            eprintln!(
                "ryter-gui: RYTER_GUI_DRIVE: can't read {}",
                path.to_string_lossy()
            );
            return;
        };
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.eval(&js);
        }
    });
}

/// The projects with saved sessions, for the chooser.
#[tauri::command]
async fn projects() -> serde_json::Value {
    // Every session's meta.json is read: off the main thread, where a plain
    // command would run and hold the window still.
    tauri::async_runtime::spawn_blocking(|| {
        projects::recent(&ryter_core::config::home_dir(), home().as_deref())
    })
    .await
    .unwrap_or_else(|_| serde_json::json!({ "projects": [] }))
}

/// The folder dialog; the answer comes back as `folder_chosen`.
#[tauri::command]
fn choose_folder(window: tauri::WebviewWindow) -> Result<(), String> {
    projects::choose_folder(&window, home().as_deref())
}

/// Open a project in a window of its own. `close`: this window was only
/// the chooser, so it goes.
#[tauri::command]
fn open_project(dir: String, close: bool, app: tauri::AppHandle) -> Result<String, String> {
    let dir = projects::resolve(&dir, home().as_deref())?;
    projects::open_window(&dir)?;
    if close {
        app.exit(0);
    }
    Ok(dir.display().to_string())
}

/// The user's home folder.
fn home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(std::path::PathBuf::from)
        .and_then(|h| h.canonicalize().ok())
}

/// An error the page's scripts hit (`window.onerror`, an unhandled
/// rejection), for the diagnostic log. Written only when a level is set.
#[tauri::command]
fn page_error(text: String) {
    ryter_app::diag::page_error(&text);
}

/// The settings sheet: read it (`{"do": "get"}`) or change one thing.
#[tauri::command]
fn settings(action: serde_json::Value, cmds: Cmds<'_>, app: tauri::AppHandle) {
    // The session's thread is gone (it panicked: the window stays open).
    if let Err(mpsc::SendError(Cmd::Settings(action))) = cmds.send(Cmd::Settings(action)) {
        bridge::settings_without_session(app, action);
    }
}

/// Ctrl+C in the terminal, or a `kill`, closes the window the way its
/// close button does: the session saves its route and the inbound socket
/// is removed. Left behind, the next window would find it and not listen.
fn on_signal(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        rt.block_on(async {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let (Ok(mut term), Ok(mut int)) = (
                    signal(SignalKind::terminate()),
                    signal(SignalKind::interrupt()),
                ) else {
                    return;
                };
                tokio::select! {
                    _ = term.recv() => {}
                    _ = int.recv() => {}
                }
            }
            #[cfg(not(unix))]
            let _ = tokio::signal::ctrl_c().await;
        });
        app.exit(0);
    });
}

const HELP: &str = "ryter-gui [--continue | --resume ID] [PROJECT]

Ryter in a window, in PROJECT (the current folder by default).
  -c, --continue   open the project's latest session
  --resume ID      open session ID (or a unique start of it); it must be
                   one of PROJECT's, or a new session opens and says so
  -V, --version    print the version
  -h, --help       print this";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Launch {
    Version,
    Help,
    Open {
        dir: Option<std::path::PathBuf>,
        open: bridge::Open,
    },
}

/// Read the command line (the program's name left out). The flags may come
/// before or after the folder; the first other word is the folder.
fn parse_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Launch, String> {
    let mut latest = false;
    let mut resume: Option<String> = None;
    let mut dir = None;
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        let text = a.to_str();
        match text {
            Some("--continue" | "-c") => latest = true,
            Some("--resume") => {
                let id = args
                    .next()
                    .and_then(|v| v.into_string().ok())
                    .filter(|v| !v.trim().is_empty() && !v.starts_with('-'))
                    .ok_or("--resume needs a session id")?;
                resume = Some(id);
            }
            Some(t) if t.starts_with("--resume=") => {
                let id = &t["--resume=".len()..];
                if id.trim().is_empty() {
                    return Err("--resume needs a session id".into());
                }
                resume = Some(id.to_string());
            }
            // Only as the first word, as before.
            Some("--version" | "-V") if dir.is_none() => return Ok(Launch::Version),
            Some("--help" | "-h") if dir.is_none() => return Ok(Launch::Help),
            _ if dir.is_none() => dir = Some(std::path::PathBuf::from(a)),
            _ => {}
        }
    }
    let open = match (latest, resume) {
        (true, Some(_)) => {
            return Err("--continue and --resume each name a session: give one".into());
        }
        (_, Some(id)) => bridge::Open::Id(id),
        (true, None) => bridge::Open::Latest,
        (false, None) => bridge::Open::New,
    };
    Ok(Launch::Open { dir, open })
}

fn main() -> ExitCode {
    // sudo runs the askpass link for a root command the user approved:
    // `~/.ryter/bin/ryter-askpass`, which is `current_exe()` by another
    // name, so this binary too. It opens no window.
    #[cfg(unix)]
    if std::env::args_os()
        .next()
        .and_then(|a| {
            std::path::Path::new(&a)
                .file_name()
                .map(|n| n == ryter_core::sudo::HELPER_NAME)
        })
        .unwrap_or(false)
    {
        return ExitCode::from(ryter_core::sudo::helper_main() as u8);
    }
    // A panic writes a crash file to ~/.ryter/logs.
    ryter_core::diag::crash::install(&ryter_core::config::home_dir(), "window");
    let (mut dir, open) = match parse_args(std::env::args_os().skip(1)) {
        Ok(Launch::Version) => {
            println!("ryter-gui {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(Launch::Help) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(Launch::Open { dir, open }) => (dir, open),
        Err(e) => {
            eprintln!("ryter-gui: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };

    // Started outside a project (the applications menu starts it in the
    // home folder): open on the chooser, not a session in the home folder.
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|c| c.canonicalize().ok());
    let choose = projects::wants_chooser(dir.as_deref(), cwd.as_deref(), home().as_deref());
    if choose && matches!(open, bridge::Open::Id(_)) {
        eprintln!(
            "ryter-gui: --resume opens a session of a project: give the project's folder \
             (`ryter-gui --resume <id> PROJECT`), or start it there"
        );
        return ExitCode::from(2);
    }

    let (tx, rx) = mpsc::channel::<Cmd>();
    let quit = tx.clone();
    let result = tauri::Builder::default()
        .manage(tx)
        .invoke_handler(tauri::generate_handler![
            hello,
            send,
            queue,
            unqueue,
            escape,
            slash_list,
            mentions,
            stop,
            new_session,
            resume,
            set_mode,
            answer,
            undo,
            set_model,
            trust,
            rename,
            delete_session,
            search_sessions,
            mark_session,
            redo,
            rewind,
            fork,
            export,
            rewind_lists,
            compact,
            btw,
            btw_stop,
            context,
            spend,
            spend_export,
            set_tools,
            effort_menu,
            effort,
            stop_product,
            changes_view,
            saved_output,
            prompt_file,
            highlight,
            open_link,
            view_file,
            open_in_editor,
            revert,
            commit_open,
            draft_commit,
            commit,
            settings,
            page_error,
            projects,
            choose_folder,
            open_project,
            attach_bytes,
            paste_image,
            attach_path,
            remove_attachment,
            choose_files
        ])
        // With a product Ryter started still running, closing asks first,
        // as the TUI asks before it quits: the page offers to stop it.
        .on_window_event(|window, event| {
            // A file dropped on the window goes beside the box. Tauri hands
            // over its path (the page never sees it); the session reads it.
            if let tauri::WindowEvent::DragDrop(drag) = event {
                use tauri::{Emitter, Manager};
                // Over comes with every move of the mouse: Enter says it.
                let hover = match drag {
                    tauri::DragDropEvent::Over { .. } => return,
                    tauri::DragDropEvent::Enter { .. } => true,
                    tauri::DragDropEvent::Drop { paths, .. } => {
                        if !paths.is_empty() {
                            let cmds = window.state::<mpsc::Sender<Cmd>>();
                            let _ = cmds.send(Cmd::AttachPaths(paths.clone()));
                        }
                        false
                    }
                    _ => false,
                };
                let _ = window.emit(bridge::DROP_HOVER_EVENT, hover);
            }
            // Back in front: the attention a notification asked for is
            // moot (`[ui] notify`).
            if let tauri::WindowEvent::Focused(true) = event {
                let _ = window.request_user_attention(None);
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if bridge::PRODUCT_RUNNING.load(std::sync::atomic::Ordering::SeqCst) {
                    use tauri::Emitter;
                    api.prevent_close();
                    let _ = window.emit("confirm_close", ());
                }
            }
        })
        .setup(move |app| {
            bridge::spawn(dir.take(), open.clone(), choose, app.handle().clone(), rx);
            on_signal(app.handle().clone());
            #[cfg(debug_assertions)]
            drive(app.handle().clone());
            Ok(())
        })
        .build(tauri::generate_context!());
    let app = match result {
        Ok(a) => a,
        Err(e) => {
            eprintln!("ryter-gui: {e}");
            return ExitCode::FAILURE;
        }
    };
    app.run(move |_, event| {
        if let tauri::RunEvent::Exit = event {
            let _ = quit.send(Cmd::Quit);
            // Give the session a moment to save the route and stop the
            // worker.
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    });
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use bridge::Open;
    use std::path::PathBuf;

    fn parse(args: &[&str]) -> Result<Launch, String> {
        parse_args(args.iter().map(std::ffi::OsString::from))
    }

    fn opens(dir: Option<&str>, open: Open) -> Result<Launch, String> {
        Ok(Launch::Open {
            dir: dir.map(PathBuf::from),
            open,
        })
    }

    #[test]
    fn the_command_line_names_the_folder_and_the_session() {
        assert_eq!(parse(&[]), opens(None, Open::New));
        assert_eq!(parse(&["~/p"]), opens(Some("~/p"), Open::New));
        assert_eq!(parse(&["-c"]), opens(None, Open::Latest));
        assert_eq!(parse(&["p", "--continue"]), opens(Some("p"), Open::Latest));
        assert_eq!(
            parse(&["--resume", "0193abcd"]),
            opens(None, Open::Id("0193abcd".into()))
        );
        assert_eq!(
            parse(&["p", "--resume", "0193abcd"]),
            opens(Some("p"), Open::Id("0193abcd".into()))
        );
        assert_eq!(
            parse(&["--resume=0193abcd", "p"]),
            opens(Some("p"), Open::Id("0193abcd".into()))
        );
        assert_eq!(parse(&["--version"]), Ok(Launch::Version));
        assert_eq!(parse(&["-h"]), Ok(Launch::Help));
        // A resume without its id, or with --continue, is refused.
        assert!(parse(&["--resume"]).is_err());
        assert!(parse(&["--resume", "-c"]).is_err());
        assert!(parse(&["--resume="]).is_err());
        assert!(parse(&["-c", "--resume", "0193"]).is_err());
    }

    /// A paste over its kind's limit is refused before it is copied to the
    /// session, said in the session's own words.
    #[test]
    fn a_pasted_file_over_its_limit_is_refused_at_once() {
        use ryter_core::media;
        assert_eq!(pasted_too_big(media::SAMPLE_PNG), None);
        let mut png = media::SAMPLE_PNG.to_vec();
        png.resize(media::IMAGE_MAX_BYTES as usize + 1, 0);
        let why = pasted_too_big(&png).unwrap();
        assert!(why.contains("an image is sent up to"), "{why}");
        // A PDF has its own, larger limit.
        let mut pdf = b"%PDF-1.4\n".to_vec();
        pdf.resize(media::IMAGE_MAX_BYTES as usize + 1, b' ');
        assert_eq!(pasted_too_big(&pdf), None);
        pdf.resize(media::PDF_MAX_BYTES as usize + 1, b' ');
        assert!(
            pasted_too_big(&pdf)
                .unwrap()
                .contains("a PDF is sent up to")
        );
    }
}
