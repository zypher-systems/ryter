//! The diagnostic log: `~/.ryter/logs/ryter.log`, off until the user picks
//! a level (`/settings` → log level, or Settings > Doctor in the window).
//!
//! Each line is scrubbed ([`Scrubber`]) and kept to one line. The file
//! rotates at [`MAX_BYTES`], keeping [`FILES`] files in all (`ryter.log`,
//! then `ryter.1.log` … oldest last), so it never grows past about 10 MB.
//! What is logged is what happened, never what was said: callers pass a
//! turn's number, a tool's name, an error, not a message's text.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::Scrubber;

/// The levels, quietest first, as both screens list them.
pub const LEVELS: [&str; 5] = ["off", "error", "warn", "info", "debug"];

/// A file rotates once it would pass this many bytes.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Files kept, the one being written included.
pub const FILES: usize = 5;

/// The longest line written; the rest is cut.
const MAX_LINE: usize = 2_000;

/// How much is written. Each level includes the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Level {
    /// Nothing (the default).
    #[default]
    Off,
    /// Errors: a call that failed, a crash.
    Error,
    /// And warnings: a tool that failed, a window error.
    Warn,
    /// And what happened: a session started, a turn ended.
    Info,
    /// And each call and tool by name.
    Debug,
}

impl Level {
    /// From a word in [`LEVELS`], any case; `None` when it is none.
    pub fn parse(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "" => Some(Self::Off),
            "error" => Some(Self::Error),
            "warn" | "warning" => Some(Self::Warn),
            "info" => Some(Self::Info),
            "debug" => Some(Self::Debug),
            _ => None,
        }
    }

    /// The word for it, as [`LEVELS`] has it.
    pub fn as_str(self) -> &'static str {
        LEVELS[self as usize]
    }

    fn tag(self) -> &'static str {
        match self {
            Self::Off => "OFF  ",
            Self::Error => "ERROR",
            Self::Warn => "WARN ",
            Self::Info => "INFO ",
            Self::Debug => "DEBUG",
        }
    }
}

/// `dir/ryter.log`, the file being written.
pub fn current_path(dir: &Path) -> PathBuf {
    dir.join("ryter.log")
}

/// `dir/ryter.<n>.log`, the `n`th older file (`0` is the current one).
pub fn rotated_path(dir: &Path, n: usize) -> PathBuf {
    if n == 0 {
        current_path(dir)
    } else {
        dir.join(format!("ryter.{n}.log"))
    }
}

/// The log files in `dir`, newest first.
pub fn files(dir: &Path) -> Vec<PathBuf> {
    (0..FILES)
        .map(|n| rotated_path(dir, n))
        .filter(|p| p.is_file())
        .collect()
}

/// One log: where it goes, how much is written, and what is scrubbed.
#[derive(Debug, Clone)]
pub struct Log {
    dir: PathBuf,
    level: Level,
    max_bytes: u64,
    files: usize,
    scrub: Scrubber,
    /// `tui`, `window`, `cli`: which program wrote a line.
    program: String,
}

impl Log {
    /// A log in `dir` at `level`, rotating at [`MAX_BYTES`] over [`FILES`].
    pub fn new(dir: &Path, level: Level, scrub: Scrubber, program: &str) -> Self {
        Self {
            dir: dir.to_path_buf(),
            level,
            max_bytes: MAX_BYTES,
            files: FILES,
            scrub,
            program: program.to_string(),
        }
    }

    /// The same, rotating at `max_bytes` over `files` (tests).
    pub fn with_rotation(mut self, max_bytes: u64, files: usize) -> Self {
        self.max_bytes = max_bytes.max(1);
        self.files = files.max(1);
        self
    }

    /// What is written.
    pub fn level(&self) -> Level {
        self.level
    }

    /// Write more or less from now.
    pub fn set_level(&mut self, level: Level) {
        self.level = level;
    }

    /// Know these keys too, to take them out.
    pub fn add_secrets(&mut self, secrets: Vec<String>) {
        self.scrub.add(secrets);
    }

    /// Know these passwords too, however short ([`Scrubber::add_exact`]).
    pub fn add_exact_secrets(&mut self, passwords: Vec<String>) {
        self.scrub.add_exact(passwords);
    }

    /// The scrubber the log writes through.
    pub fn scrubber(&self) -> &Scrubber {
        &self.scrub
    }

    /// The folder the files are in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The line [`Self::write`] would write for `text`, stamped `at`.
    pub fn line(&self, at: u64, level: Level, area: &str, text: &str) -> String {
        let one: String = self
            .scrub
            .scrub(text)
            .replace("\r\n", " ⏎ ")
            .replace(['\n', '\r'], " ⏎ ");
        let one = if one.chars().count() > MAX_LINE {
            let mut cut: String = one.chars().take(MAX_LINE).collect();
            cut.push('…');
            cut
        } else {
            one
        };
        format!(
            "{} {} {} {} [{area}] {one}\n",
            super::utc_stamp(at),
            level.tag(),
            self.program,
            std::process::id()
        )
    }

    /// Write `text` at `level` under `area` (`turn`, `tool`, `window`…),
    /// when the log's level takes it. Rotates first when the line would
    /// take the file past its size.
    pub fn write(&self, level: Level, area: &str, text: &str) -> io::Result<()> {
        if level == Level::Off || level > self.level {
            return Ok(());
        }
        let line = self.line(super::now_secs(), level, area, text);
        fs::create_dir_all(&self.dir)?;
        let path = current_path(&self.dir);
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if size > 0 && size + line.len() as u64 > self.max_bytes {
            self.rotate();
        }
        let mut f = open_private(&path)?;
        f.write_all(line.as_bytes())
    }

    /// `ryter.log` becomes `ryter.1.log`, and each older one moves down;
    /// the oldest past [`FILES`] goes.
    fn rotate(&self) {
        let last = self.files.saturating_sub(1);
        if last == 0 {
            let _ = fs::remove_file(current_path(&self.dir));
            return;
        }
        let _ = fs::remove_file(rotated_path(&self.dir, last));
        for n in (0..last).rev() {
            let from = rotated_path(&self.dir, n);
            if from.is_file() {
                let _ = fs::rename(&from, rotated_path(&self.dir, n + 1));
            }
        }
    }
}

/// Open `path` to append, readable by its owner alone where that can be
/// said.
fn open_private(path: &Path) -> io::Result<fs::File> {
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

/// The process's log: none until [`init`].
static GLOBAL: Mutex<Option<Log>> = Mutex::new(None);

fn global() -> std::sync::MutexGuard<'static, Option<Log>> {
    GLOBAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Start the process's log in `home`'s `logs` folder at `level`, writing
/// through `scrub` (which knows the user's keys and passwords). A second
/// call replaces the first.
pub fn init(home: &Path, level: Level, scrub: Scrubber, program: &str) {
    // A log written before 0.68.0 was readable by others: the owner's now.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in files(&super::logs_dir(home)) {
            let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o600));
        }
    }
    *global() = Some(Log::new(&super::logs_dir(home), level, scrub, program));
}

/// The process's level from now on: what a screen's setting changes.
pub fn set_level(level: Level) {
    if let Some(l) = global().as_mut() {
        l.set_level(level);
    }
}

/// The process's level; [`Level::Off`] before [`init`].
pub fn level() -> Level {
    global().as_ref().map_or(Level::Off, Log::level)
}

/// Know these keys too (a key added in a screen).
pub fn add_secrets(secrets: Vec<String>) {
    if let Some(l) = global().as_mut() {
        l.add_secrets(secrets);
    }
}

/// Know these passwords too, however short: a proxy's, when the settings
/// change it ([`crate::net::configure`]).
pub fn add_exact_secrets(passwords: Vec<String>) {
    if passwords.is_empty() {
        return;
    }
    if let Some(l) = global().as_mut() {
        l.add_exact_secrets(passwords);
    }
}

/// The scrubber the process's log writes through: its keys too.
pub fn scrubber() -> Scrubber {
    global()
        .as_ref()
        .map(|l| l.scrubber().clone())
        .unwrap_or_default()
}

/// [`scrubber`], or the shapes alone when another thread holds the log:
/// for the crash hook.
pub fn scrubber_nowait() -> Scrubber {
    match GLOBAL.try_lock() {
        Ok(g) => g.as_ref().map(|l| l.scrubber().clone()).unwrap_or_default(),
        Err(std::sync::TryLockError::Poisoned(e)) => e
            .into_inner()
            .as_ref()
            .map(|l| l.scrubber().clone())
            .unwrap_or_default(),
        Err(std::sync::TryLockError::WouldBlock) => Scrubber::default(),
    }
}

/// Write to the process's log. A write that fails is dropped: the log
/// never stops Ryter.
pub fn write(level: Level, area: &str, text: &str) {
    if let Some(l) = global().as_ref() {
        let _ = l.write(level, area, text);
    }
}

/// [`write`], unless another write holds the log: for the crash hook, which
/// may run on a thread that panicked inside a write.
pub fn write_nowait(level: Level, area: &str, text: &str) {
    let held = match GLOBAL.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    if let Some(l) = held.as_ref() {
        let _ = l.write(level, area, text);
    }
}

/// [`write`] at [`Level::Error`].
pub fn error(area: &str, text: &str) {
    write(Level::Error, area, text);
}

/// [`write`] at [`Level::Warn`].
pub fn warn(area: &str, text: &str) {
    write(Level::Warn, area, text);
}

/// [`write`] at [`Level::Info`].
pub fn info(area: &str, text: &str) {
    write(Level::Info, area, text);
}

/// [`write`] at [`Level::Debug`].
pub fn debug(area: &str, text: &str) {
    write(Level::Debug, area, text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_read_and_order() {
        for (i, w) in LEVELS.iter().enumerate() {
            let l = Level::parse(w).unwrap();
            assert_eq!(l.as_str(), *w);
            assert_eq!(l as usize, i);
        }
        assert_eq!(Level::parse("WARNING"), Some(Level::Warn));
        assert_eq!(Level::parse("loud"), None);
        assert!(Level::Error < Level::Debug);
        assert_eq!(Level::default(), Level::Off);
    }

    #[test]
    fn off_writes_nothing_and_a_level_takes_what_is_at_or_under_it() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        let mut log = Log::new(&logs, Level::Off, Scrubber::default(), "test");
        log.write(Level::Error, "x", "dropped").unwrap();
        assert!(!logs.exists(), "off makes no folder");
        log.set_level(Level::Warn);
        log.write(Level::Error, "x", "an error").unwrap();
        log.write(Level::Warn, "x", "a warning").unwrap();
        log.write(Level::Info, "x", "too chatty").unwrap();
        let text = fs::read_to_string(current_path(&logs)).unwrap();
        assert!(text.contains("ERROR test") && text.contains("[x] an error"));
        assert!(text.contains("WARN "));
        assert!(!text.contains("too chatty"));
        assert_eq!(text.lines().count(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(current_path(&logs))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "the owner's alone");
        }
    }

    #[test]
    fn lines_are_scrubbed_and_kept_to_one_line() {
        let dir = tempfile::tempdir().unwrap();
        let log = Log::new(
            dir.path(),
            Level::Debug,
            Scrubber::new(["users-own-secret-key"]),
            "test",
        );
        log.write(
            Level::Error,
            "call",
            "401 for users-own-secret-key\nAuthorization: Bearer abcdefghijkl\nsk-ant-api03-zzzzzzzzzzzzzzzzzzzz",
        )
        .unwrap();
        let text = fs::read_to_string(current_path(dir.path())).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(!text.contains("users-own-secret-key"));
        assert!(!text.contains("abcdefghijkl"));
        assert!(!text.contains("sk-ant-api03"));
        assert!(text.contains("401 for [redacted] ⏎ Authorization: Bearer [redacted]"));
        // A long line is cut.
        let long = "x".repeat(10_000);
        let l = log.line(0, Level::Info, "a", &long);
        assert!(l.chars().count() < 2_200);
        assert!(l.starts_with("1970-01-01T00:00:00Z INFO  test "));
    }

    #[test]
    fn the_log_rotates_and_keeps_so_many_files() {
        let dir = tempfile::tempdir().unwrap();
        let log = Log::new(dir.path(), Level::Info, Scrubber::default(), "t").with_rotation(300, 3);
        for i in 0..40 {
            log.write(Level::Info, "n", &format!("line number {i:03}"))
                .unwrap();
        }
        let kept = files(dir.path());
        assert_eq!(
            kept,
            vec![
                rotated_path(dir.path(), 0),
                rotated_path(dir.path(), 1),
                rotated_path(dir.path(), 2)
            ]
        );
        assert!(!rotated_path(dir.path(), 3).exists(), "the oldest went");
        for p in &kept {
            assert!(fs::metadata(p).unwrap().len() <= 300, "{}", p.display());
        }
        // The newest line is in the current file, older ones further down.
        let now = fs::read_to_string(&kept[0]).unwrap();
        assert!(now.contains("line number 039"));
        let older = fs::read_to_string(&kept[2]).unwrap();
        let first_kept: u32 = older
            .lines()
            .next()
            .and_then(|l| l.rsplit(' ').next())
            .and_then(|n| n.parse().ok())
            .unwrap();
        assert!(first_kept > 0, "the first lines rotated away");
    }
}
