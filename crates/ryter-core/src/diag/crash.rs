//! When Ryter panics: put the terminal back (the TUI), write a crash file
//! to `~/.ryter/logs/crash-<time>.txt` and say where it is.
//!
//! A crash file holds the panic's message, where it happened, the
//! backtrace, the version and the OS. Never the transcript: it is written
//! without the session, and the message goes through the log's scrubber.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::Scrubber;

/// Crash files kept; the oldest past this go when one is written.
pub const KEEP: usize = 20;

/// What a crash file says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crash {
    /// The panic's message.
    pub message: String,
    /// `file:line:column`, where known.
    pub location: Option<String>,
    /// The thread that panicked.
    pub thread: String,
    /// The backtrace, as Rust prints it.
    pub backtrace: String,
    /// `tui`, `window`, `cli`.
    pub program: String,
    /// Seconds since the Unix epoch.
    pub at: u64,
}

impl Crash {
    /// The crash file's text, scrubbed.
    pub fn text(&self, scrub: &Scrubber) -> String {
        format!(
            "Ryter crashed\n\
             \n\
             version:  {}\n\
             program:  {}\n\
             os:       {}\n\
             time:     {}\n\
             thread:   {}\n\
             location: {}\n\
             \n\
             message:\n{}\n\
             \n\
             backtrace:\n{}\n\
             \n\
             No transcript or message text is in this file. It stays on this \
             machine: Ryter sends nothing.\n",
            crate::VERSION,
            self.program,
            super::platform(),
            super::utc_stamp(self.at),
            self.thread,
            self.location.as_deref().unwrap_or("unknown"),
            scrub.scrub(&self.message),
            scrub.scrub(&self.backtrace),
        )
    }
}

/// The crash files in `dir`, newest first.
pub fn files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".txt"))
        })
        .collect();
    out.sort();
    out.reverse();
    out
}

/// Write `crash` to `dir/crash-<time>.txt` (a second in the same second
/// gets `-2`, `-3`…), keeping the newest [`KEEP`]. Returns its path.
pub fn write(dir: &Path, crash: &Crash, scrub: &Scrubber) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let stamp = super::file_stamp(crash.at);
    let mut path = dir.join(format!("crash-{stamp}.txt"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("crash-{stamp}-{n}.txt"));
        n += 1;
    }
    let mut o = fs::OpenOptions::new();
    o.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    io::Write::write_all(&mut o.open(&path)?, crash.text(scrub).as_bytes())?;
    for old in files(dir).into_iter().skip(KEEP) {
        let _ = fs::remove_file(old);
    }
    Ok(path)
}

/// What the TUI runs to put the terminal back before a crash is told.
pub type Restore = fn();

/// Where crash files go, and which program writes them: set once by
/// [`install`].
static HOME: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

/// The terminal's restore while the TUI holds the screen.
static RESTORE: Mutex<Option<Restore>> = Mutex::new(None);

/// A crash is being written: a panic inside the hook falls through.
static IN_HOOK: AtomicBool = AtomicBool::new(false);

/// Install the panic hook for `program`, writing to `home`'s logs folder.
/// Installed once; a later call changes the folder and the program.
pub fn install(home: &Path, program: &str) {
    *HOME.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((super::logs_dir(home), program.to_string()));
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if IN_HOOK.swap(true, Ordering::SeqCst) {
                previous(info);
                return;
            }
            let message = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "(no message)".into());
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
            let thread = std::thread::current();
            let main = thread.name() == Some("main");
            let crash = Crash {
                message,
                location,
                thread: thread.name().unwrap_or("unnamed").to_string(),
                backtrace: std::backtrace::Backtrace::force_capture().to_string(),
                program: String::new(),
                at: super::now_secs(),
            };
            let (path, held_screen) = on_panic(crash, main);
            // With the TUI's screen still up, a worker's panic is not
            // printed over it: the crash file has it.
            if !held_screen {
                previous(info);
            }
            if let Some(p) = path {
                if !held_screen {
                    eprintln!("Ryter crashed. What happened is in {}", p.display());
                }
            }
            IN_HOOK.store(false, Ordering::SeqCst);
        }));
    });
}

/// Set (or clear) what puts the terminal back: the TUI sets it while it
/// holds the screen.
pub fn set_restore(restore: Option<Restore>) {
    *RESTORE.lock().unwrap_or_else(|e| e.into_inner()) = restore;
}

/// The hook's work, apart from reading the panic: put the terminal back
/// when the main thread panicked, write the crash file and log it. Returns
/// the file, and whether the TUI still holds the screen (a worker's panic).
pub fn on_panic(mut crash: Crash, main: bool) -> (Option<PathBuf>, bool) {
    let restore = *RESTORE.lock().unwrap_or_else(|e| e.into_inner());
    let held_screen = restore.is_some() && !main;
    if main {
        if let Some(r) = restore {
            r();
        }
    }
    let home = HOME.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some((dir, program)) = home else {
        return (None, held_screen);
    };
    crash.program = program;
    let scrub = super::log::scrubber_nowait();
    let path = write(&dir, &crash, &scrub).ok();
    super::log::write_nowait(
        super::Level::Error,
        "crash",
        &format!(
            "panicked at {}: {} · {}",
            crash.location.as_deref().unwrap_or("unknown"),
            crash.message,
            path.as_ref()
                .map_or("no crash file".into(), |p| p.display().to_string())
        ),
    );
    (path, held_screen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crash(at: u64) -> Crash {
        Crash {
            message: "index out of bounds; key sk-ant-api03-aaaaaaaaaaaaaaaaaaaa".into(),
            location: Some("crates/x/src/lib.rs:10:5".into()),
            thread: "main".into(),
            backtrace: "   0: ryter::main\n   1: std::rt::lang_start".into(),
            program: "tui".into(),
            at,
        }
    }

    #[test]
    fn a_crash_file_says_what_and_where_and_no_secret() {
        let dir = tempfile::tempdir().unwrap();
        let scrub = Scrubber::new(["my-key-from-the-keyring"]);
        let mut c = crash(1_790_878_805);
        c.message.push_str(" my-key-from-the-keyring");
        let p = write(dir.path(), &c, &scrub).unwrap();
        assert_eq!(
            p.file_name().unwrap().to_str().unwrap(),
            "crash-20261001-182005.txt"
        );
        let text = fs::read_to_string(&p).unwrap();
        for want in [
            "Ryter crashed",
            crate::VERSION,
            std::env::consts::OS,
            "crates/x/src/lib.rs:10:5",
            "index out of bounds",
            "ryter::main",
            "program:  tui",
            "2026-10-01T18:20:05Z",
        ] {
            assert!(text.contains(want), "{want}: {text}");
        }
        assert!(!text.contains("sk-ant-api03"));
        assert!(!text.contains("my-key-from-the-keyring"));
        // A second crash in the same second gets a file of its own.
        let q = write(dir.path(), &c, &scrub).unwrap();
        assert_ne!(p, q);
        assert_eq!(files(dir.path()).len(), 2);
    }

    #[test]
    fn only_so_many_crash_files_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(KEEP as u64 + 5) {
            write(dir.path(), &crash(1_000_000 + i), &Scrubber::default()).unwrap();
        }
        let kept = files(dir.path());
        assert_eq!(kept.len(), KEEP);
        assert!(
            kept[0]
                .to_str()
                .unwrap()
                .contains(&super::super::file_stamp(1_000_000 + KEEP as u64 + 4)),
            "the newest stay"
        );
    }

    /// The hook's writer, driven as the hook drives it (the test process
    /// does not panic): the terminal's restore runs for the main thread
    /// only, and the crash file lands in the home's logs folder.
    #[test]
    fn the_hooks_writer_restores_and_writes() {
        static RESTORED: AtomicBool = AtomicBool::new(false);
        fn restore() {
            RESTORED.store(true, Ordering::SeqCst);
        }
        let home = tempfile::tempdir().unwrap();
        *HOME.lock().unwrap() = Some((super::super::logs_dir(home.path()), "tui".into()));
        set_restore(Some(restore));
        let (path, held) = on_panic(crash(5), false);
        assert!(held, "a worker's panic leaves the screen to the TUI");
        assert!(!RESTORED.load(Ordering::SeqCst));
        assert!(path.unwrap().starts_with(home.path().join("logs")));
        let (path, held) = on_panic(crash(6), true);
        assert!(!held);
        assert!(
            RESTORED.load(Ordering::SeqCst),
            "the main thread's panic puts it back"
        );
        let text = fs::read_to_string(path.unwrap()).unwrap();
        assert!(text.contains("program:  tui"));
        set_restore(None);
        *HOME.lock().unwrap() = None;
    }
}
