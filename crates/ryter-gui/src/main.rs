//! `ryter-gui`: Ryter in a window. The same session engine as the TUI
//! (`ryter-app`), drawn by a web view. Run it in a project folder, or give
//! the folder: `ryter-gui ~/code/pantry`.

#![forbid(unsafe_code)]

mod bridge;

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

/// `/undo`.
#[tauri::command]
fn undo(cmds: Cmds<'_>) {
    let _ = cmds.send(Cmd::Undo);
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
    let mut latest = false;
    let mut args = std::env::args_os().skip(1).filter(|a| {
        let c = a == "--continue" || a == "-c";
        latest |= c;
        !c
    });
    let mut dir = match args.next() {
        Some(a) if a == "--version" || a == "-V" => {
            println!("ryter-gui {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(a) if a == "--help" || a == "-h" => {
            println!(
                "ryter-gui [--continue] [PROJECT]\n\nRyter in a window, in PROJECT (the current folder by default).\n  -c, --continue  open the project's latest session"
            );
            return ExitCode::SUCCESS;
        }
        Some(a) => Some(std::path::PathBuf::from(a)),
        None => None,
    };

    let (tx, rx) = mpsc::channel::<Cmd>();
    let quit = tx.clone();
    let result = tauri::Builder::default()
        .manage(tx)
        .invoke_handler(tauri::generate_handler![
            hello,
            send,
            stop,
            new_session,
            resume,
            set_mode,
            answer,
            undo,
            set_model,
            trust
        ])
        .setup(move |app| {
            bridge::spawn(dir.take(), latest, app.handle().clone(), rx);
            on_signal(app.handle().clone());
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
