//! Choosing a project: the start screen when the window opens outside one
//! (from the applications menu, which starts it in the home folder), and
//! "Open project" in the palette. A project opens in a window of its own:
//! this program again, given the folder.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// The event a chosen folder comes back on: its path, or null if the
/// dialog was cancelled.
pub const FOLDER_EVENT: &str = "folder_chosen";

/// Whether the window should open on the chooser: no folder was given and
/// it was started somewhere that isn't a project (the home folder, `/`, or
/// a folder that's gone).
pub fn wants_chooser(dir: Option<&Path>, cwd: Option<&Path>, home: Option<&Path>) -> bool {
    if dir.is_some() {
        return false;
    }
    match cwd {
        None => true,
        Some(c) => c == Path::new("/") || home.is_some_and(|h| c == h),
    }
}

/// The projects with saved sessions, newest first, for the chooser.
pub fn recent(ryter_home: &Path, home: Option<&Path>) -> Value {
    let rows: Vec<Value> = ryter_core::session::Session::projects(ryter_home)
        .into_iter()
        .filter(|p| home.is_none_or(|h| p.dir != h) && p.dir != Path::new("/"))
        .take(30)
        .map(|p| {
            json!({
                "dir": p.dir.to_string_lossy(),
                "display": display(&p.dir, home),
                "name": p.dir.file_name().map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.dir.display().to_string()),
                "updated_ms": p.updated_ms,
                "sessions": p.sessions,
            })
        })
        .collect();
    json!({ "projects": rows, "home": home.map(|h| h.to_string_lossy().into_owned()) })
}

/// `~` for the home folder.
fn display(p: &Path, home: Option<&Path>) -> String {
    match home {
        Some(h) if p.starts_with(h) && p != h => {
            format!("~/{}", p.strip_prefix(h).unwrap_or(p).display())
        }
        _ => p.display().to_string(),
    }
}

/// The folder `typed` names: `~` is the home folder, and it must exist.
pub fn resolve(typed: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let t = typed.trim();
    if t.is_empty() {
        return Err("Give a folder.".into());
    }
    let p = match (t.strip_prefix('~'), home) {
        (Some(rest), Some(h)) if rest.is_empty() || rest.starts_with('/') => {
            h.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(t),
    };
    if !p.is_absolute() {
        return Err(format!("{t} isn't a full path: start it with / or ~/"));
    }
    match p.canonicalize() {
        Ok(c) if c.is_dir() => Ok(c),
        Ok(_) => Err(format!("{t} isn't a folder")),
        Err(e) => Err(format!("{t}: {e}")),
    }
}

/// Open `dir` in a new window: this program, started on its own, given the
/// folder. Its output goes nowhere; it outlives this window.
pub fn open_window(dir: &Path) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().map_err(|e| format!("can't find ryter-gui: {e}"))?;
    let mut cmd = Command::new(installed_path(exe));
    cmd.arg(dir)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // A debug build's test door is this window's alone: passed on, the
        // new window would run the same script, and open another.
        .env_remove("RYTER_GUI_DRIVE");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("couldn't open a window for {}: {e}", dir.display()))
}

/// The program's path on disk. Once an update has renamed a new copy over
/// the running one, Linux names the running file `… (deleted)`; the new
/// window starts the copy now at that path, the updated one.
fn installed_path(exe: PathBuf) -> PathBuf {
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(live) => PathBuf::from(live),
        None => exe,
    }
}

/// GTK's folder dialog over `window`. The answer comes back as
/// [`FOLDER_EVENT`]. Runs on the main thread, where Tauri runs a plain
/// command.
#[cfg(target_os = "linux")]
pub fn choose_folder(window: &tauri::WebviewWindow, start: Option<&Path>) -> Result<(), String> {
    use gtk::prelude::*;
    use tauri::Emitter;
    let parent = window.gtk_window().map_err(|e| e.to_string())?;
    let dialog = gtk::FileChooserNative::new(
        Some("Open a project"),
        Some(&parent),
        gtk::FileChooserAction::SelectFolder,
        Some("Open"),
        Some("Cancel"),
    );
    dialog.set_modal(true);
    if let Some(s) = start {
        let _ = dialog.set_current_folder(s);
    }
    // The dialog lives until it answers: this holds the one reference,
    // and the answer lets it go. Dropped at the end of this function, it
    // would close before anyone saw it.
    let held = std::rc::Rc::new(std::cell::RefCell::new(Some(dialog.clone())));
    let window = window.clone();
    dialog.connect_response(move |d, response| {
        let chosen = (response == gtk::ResponseType::Accept)
            .then(|| d.filename())
            .flatten()
            .map(|p| p.to_string_lossy().into_owned());
        let _ = window.emit(FOLDER_EVENT, chosen);
        d.destroy();
        held.borrow_mut().take();
    });
    dialog.show();
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn choose_folder(_window: &tauri::WebviewWindow, _start: Option<&Path>) -> Result<(), String> {
    Err("There's no folder dialog here yet: type the folder's path.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chooser_opens_outside_a_project() {
        let home = Path::new("/home/me");
        let w = |dir: Option<&str>, cwd: Option<&str>| {
            wants_chooser(dir.map(Path::new), cwd.map(Path::new), Some(home))
        };
        assert!(w(None, Some("/home/me")), "the menu starts it at home");
        assert!(w(None, Some("/")));
        assert!(w(None, None), "a folder that's gone");
        assert!(!w(None, Some("/home/me/code/app")), "run in a project");
        assert!(!w(Some("/home/me"), Some("/home/me")), "a folder was given");
    }

    #[test]
    fn a_replaced_program_starts_its_new_copy() {
        assert_eq!(
            installed_path("/home/me/.local/bin/ryter-gui (deleted)".into()),
            PathBuf::from("/home/me/.local/bin/ryter-gui")
        );
        assert_eq!(
            installed_path("/home/me/.local/bin/ryter-gui".into()),
            PathBuf::from("/home/me/.local/bin/ryter-gui")
        );
    }

    #[test]
    fn a_typed_folder_is_resolved() {
        let home = tempfile::TempDir::new().unwrap();
        let h = home.path().canonicalize().unwrap();
        std::fs::create_dir(h.join("app")).unwrap();
        std::fs::write(h.join("file"), "").unwrap();
        assert_eq!(resolve("~/app", Some(&h)).unwrap(), h.join("app"));
        assert_eq!(resolve(" ~ ", Some(&h)).unwrap(), h);
        assert_eq!(
            resolve(&h.join("app").to_string_lossy(), Some(&h)).unwrap(),
            h.join("app")
        );
        assert!(resolve("app", Some(&h)).unwrap_err().contains("full path"));
        assert!(
            resolve("~/file", Some(&h))
                .unwrap_err()
                .contains("isn't a folder")
        );
        assert!(resolve("~/nope", Some(&h)).is_err());
        assert!(resolve("", Some(&h)).is_err());
        assert!(
            resolve("~other/x", Some(&h)).is_err(),
            "another user's ~ isn't expanded"
        );
    }

    #[test]
    fn recent_projects_leave_out_the_home_folder() {
        let ryter = tempfile::TempDir::new().unwrap();
        let home = tempfile::TempDir::new().unwrap();
        let h = home.path().to_path_buf();
        let app = h.join("app");
        std::fs::create_dir(&app).unwrap();
        ryter_core::session::Session::create(ryter.path(), &h, "c".into(), "m".into()).unwrap();
        ryter_core::session::Session::create(ryter.path(), &app, "c".into(), "m".into()).unwrap();
        let v = recent(ryter.path(), Some(&h));
        let rows = v["projects"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["display"], "~/app");
        assert_eq!(rows[0]["name"], "app");
        assert_eq!(rows[0]["sessions"], 1);
    }
}
