//! `view_terminal_app` (0.71.0): the product's approved start command, run
//! in a terminal Ryter owns, read back as the plain text of its screen.
//!
//! The program gets a pseudo-terminal of the size asked for (80×24 by
//! default) as its own session, so it draws as it would for a person.
//! Ryter waits for the screen to settle, sends the scripted keys, waits
//! again, and reads the screen through a terminal emulator (`vt100`). Then
//! it stops the program and everything it started (its process group).
//!
//! It is not a shell: the only command it runs is the run file's `start`,
//! which the user approved. What the model chooses is the size, the keys,
//! and how long to wait. The keys reach the program unjudged, so the
//! sandbox is the wall: in plan mode the program runs under the read-only
//! Landlock profile whatever the user's own setting, and can't write into
//! the project itself ([`plan_hold`]). Landlock doesn't hold a Unix
//! socket's connect, so the sandbox also refuses the program a Unix socket
//! (a seccomp filter, [`crate::sandbox::socket_filter`]): a service of the
//! user's already running outside it (systemd --user over D-Bus, a tmux
//! server, an ssh or gpg agent, Docker's socket) can't be asked to act for
//! it. One listening on the network (Docker on `tcp://`, a local HTTP API)
//! still can, and the card and the result say so. Where this system can't
//! put the filter on, the files are held and the sockets aren't
//! ([`Hold::ReadOnlyFiles`]), and the card and the result say that. The
//! view also starts without the variables that point at those services
//! ([`SERVICE_ENV`], a speed bump). Where no sandbox is available it runs only on
//! a yes that says so. The user approves the tool once per project before
//! its first run (kept in `~/.ryter/terminal-approved.toml`, outside the
//! project, beside the start command and what held it), and a key script
//! in the obvious shapes of a shell escape (`:!`, `:sh`, Ctrl+Z…) is
//! refused before anything starts ([`shell_escape`]): a speed bump, not
//! the wall. Where no sandbox is available the key check is the only
//! barrier, so a broader one applies too ([`shell_escape_strict`]), and the
//! card and the result say so: still not a wall. A project in scratch space
//! (`/tmp`, `/var/tmp`) is writable under every profile, so it counts as
//! one no sandbox holds ([`IN_SCRATCH`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

/// Columns when the call names none.
pub const DEFAULT_COLS: u16 = 80;
/// Rows when the call names none.
pub const DEFAULT_ROWS: u16 = 24;
/// The smallest and largest screens a call may ask for.
const COLS: (u16, u16) = (20, 300);
const ROWS: (u16, u16) = (5, 100);
/// The most cells a screen may have, rows cut to fit: at three bytes a
/// cell (box drawing) its rows still come in under the tool result's cap.
pub const MAX_CELLS: u32 = 8_000;
/// How long the screen must go unchanged to count as settled.
pub const DEFAULT_SETTLE: Duration = Duration::from_millis(500);
const SETTLE_MS: (u64, u64) = (100, 10_000);
/// How long the whole view may take, from start to snapshot.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const TIMEOUT_SECS: (u64, u64) = (1, 120);
/// The longest one `{wait …}` in the keys may be.
const MAX_WAIT_MS: u64 = 10_000;
/// The longest key script a call may send.
const MAX_KEYS: usize = 2_000;
/// The pause after each key, so a program that reads a lone Esc (or an Esc
/// then a letter, as Alt+letter) sees what a person's typing would give it.
const KEY_GAP: Duration = Duration::from_millis(50);
/// How long a program asked to stop is given before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(3);

/// The first line of the marker the screen's text starts after, and the
/// line it ends before: the model reads the rows between them, and both
/// screens find them there.
pub const SCREEN_START: &str = "──── screen ────";
pub const SCREEN_END: &str = "──── end of screen ────";

/// The note the approval card carries, in both screens.
pub const CARD_NOTE: &str = "runs the approved start command and types the model's keys into it · \
     the key check is a speed bump (:!, :sh, Ctrl+Z…), not a wall: the read-only sandbox is \
     what stops a program that reaches a shell writing into the project, and a product that \
     must write there won't run in plan mode · where this system can, the sandbox also shuts \
     Unix sockets (the card says whether), so the program can't open a Unix socket to ask a \
     service of yours that is already running (systemd --user, tmux, an ssh or gpg agent, \
     Docker's socket) to do it; one on the network (Docker on tcp://, a local HTTP API) it \
     still can · asked once for this project and this sandbox";

/// The variables that point a program at a service of the user's running
/// outside the sandbox: the view starts without them. The sandbox's socket
/// filter is what keeps the program from a Unix socket; these are a speed
/// bump for where it can't be put on ([`Hold::ReadOnlyFiles`]), and for a
/// service on the network (`DOCKER_HOST=tcp://…`), which it doesn't stop.
pub const SERVICE_ENV: &[&str] = &[
    "DBUS_SESSION_BUS_ADDRESS",
    "DBUS_SYSTEM_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "GPG_AGENT_INFO",
    "TMUX",
    "TMUX_PANE",
    "STY",
    "ZELLIJ",
    "ZELLIJ_SESSION_NAME",
    "NVIM",
    "NVIM_LISTEN_ADDRESS",
    "KITTY_LISTEN_ON",
    "WEZTERM_UNIX_SOCKET",
    "HC_TERMINAL_SOCKET",
    "DOCKER_HOST",
    "CONTAINER_HOST",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
];

/// What a plan-mode view runs under. The sandbox is the wall, not the key
/// check: where Landlock can hold it the product runs under the read-only
/// profile, whatever the user's own setting; where it can't, nothing holds
/// it, and the user's yes says so (a yes given with a sandbox never counts
/// for none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// The read-only profile ([`crate::sandbox::SandboxProfile::ReadOnly`]):
    /// the project can be read, not changed, and no Unix socket opened.
    ReadOnly,
    /// The read-only profile's files without its socket filter: this
    /// system can't put a seccomp filter on, so a service of the user's
    /// on a Unix socket can still be asked. Kept apart in the approval
    /// file: a yes given with the whole sandbox is not a yes for this.
    ReadOnlyFiles,
    /// No sandbox can be put on here (not Linux, an old kernel, Landlock
    /// turned off): the program runs with the user's full access.
    Unavailable,
}

impl Hold {
    /// As the approval file keeps it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::ReadOnlyFiles => "read-only-files",
            Self::Unavailable => "unavailable",
        }
    }

    /// In words for the card and the result, the same on both screens.
    pub fn words(self) -> &'static str {
        match self {
            Self::ReadOnly => {
                "read-only sandbox: the program can't write into the project itself, or open \
                 a Unix socket to ask a service of yours (systemd --user, tmux, an agent, \
                 Docker's socket); one on the network (Docker on tcp://, a local HTTP API) \
                 it still can"
            }
            Self::ReadOnlyFiles => {
                "read-only sandbox, files only: the program can't write into the project \
                 itself, but this system can't shut its Unix sockets, so a service of yours \
                 it reaches (systemd --user, tmux, an agent, Docker) can"
            }
            Self::Unavailable => {
                "no sandbox is available here: the program runs with your full access; a \
                 broader key check applies, but it isn't a wall"
            }
        }
    }
}

/// What a view in plan mode runs under: the read-only profile where
/// Landlock is `available`, whatever the user's own setting (`read-only`
/// stays it; `workspace` and `off` become it for the view), its files
/// alone ([`Hold::ReadOnlyFiles`]) where the socket filter isn't
/// (`sockets`), and [`Hold::Unavailable`] where Landlock isn't, or where
/// the project is in scratch space (`scratch`: `/tmp`, `/var/tmp`), which
/// every profile leaves writable, so no sandbox can keep the program out
/// of it.
pub fn plan_hold(
    user: crate::sandbox::SandboxProfile,
    available: bool,
    sockets: bool,
    scratch: bool,
) -> Hold {
    use crate::sandbox::SandboxProfile;
    match (available && !scratch, user) {
        (false, _) => Hold::Unavailable,
        (true, SandboxProfile::ReadOnly | SandboxProfile::Workspace | SandboxProfile::Off) => {
            if sockets {
                Hold::ReadOnly
            } else {
                Hold::ReadOnlyFiles
            }
        }
    }
}

impl Hold {
    /// Whether the read-only profile's files hold the program.
    pub fn sandboxed(self) -> bool {
        matches!(self, Self::ReadOnly | Self::ReadOnlyFiles)
    }
}

#[cfg(test)]
thread_local! {
    /// Whether Landlock is available, as a test says: tests must not
    /// depend on the machine's kernel.
    pub static TEST_LANDLOCK: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Whether the project is in scratch space, as a test says: tests must
    /// not depend on where this machine puts its temporary folders.
    pub static TEST_SCRATCH: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the project at `root` is in scratch space, which no sandbox can
/// hold ([`crate::sandbox::in_scratch`]).
pub fn scratch_here(root: &Path) -> bool {
    #[cfg(test)]
    if let Some(v) = TEST_SCRATCH.with(std::cell::Cell::get) {
        return v;
    }
    crate::sandbox::in_scratch(root)
}

/// Why no sandbox holds the program, when it's the project's place and not
/// the machine: said on the card and in the result, the same on both
/// screens.
pub const IN_SCRATCH: &str = "the project is in /tmp (or /var/tmp), where no sandbox can hold \
     it: scratch space is writable under every profile";

/// Whether this machine can shut a sandboxed program's Unix sockets
/// ([`crate::sandbox::socket_filter`]).
pub fn sockets_here() -> bool {
    crate::sandbox::socket_filter()
}

/// Whether this machine can put a Landlock profile on a program.
pub fn landlock_here() -> bool {
    #[cfg(test)]
    if let Some(v) = TEST_LANDLOCK.with(std::cell::Cell::get) {
        return v;
    }
    crate::sandbox::probe() == "available"
}

/// What the approval card asks, the same on both screens: the command,
/// and what holds it, with [`IN_SCRATCH`] when the project is in scratch
/// space (`scratch`) and so nothing does.
pub fn card_summary(command: &str, hold: Hold, scratch: bool) -> String {
    let mut card = format!("type keys into `{}` · {}", one_line(command), hold.words());
    if scratch && hold == Hold::Unavailable {
        card.push_str(" · ");
        card.push_str(IN_SCRATCH);
    }
    card
}

/// What a headless run says, to the model and on stderr, when no sandbox
/// would hold the program and nobody gave a yes for that: `--always-approve`
/// and `--yolo` are no yes for it, so nothing ran.
pub fn no_sandbox_headless(command: &str, scratch: bool) -> String {
    let why = if scratch {
        IN_SCRATCH
    } else {
        "no sandbox is available here"
    };
    format!(
        "view_terminal_app did not run `{}`: {why}, so the program would run with the user's \
         full access, and only a yes given for exactly that, in the TUI or the window, lets it \
         run. --always-approve and --yolo don't. Carry on without it, or tell the user what you \
         wanted to see.",
        one_line(command)
    )
}

/// Said in the result when the program exited before its screen was read
/// under the read-only sandbox: that may be why.
pub const EARLY_EXIT: &str = "In plan mode writing into the project is refused: a program that \
     must write there as it runs (a build, a cache, a lock file, a database) stops, and can't be \
     looked at in plan mode.";

/// The result as the model reads it, with what held the run on its second
/// line, [`IN_SCRATCH`] after it when the project is in scratch space
/// (`scratch`), and [`EARLY_EXIT`] when the program exited early under the
/// read-only sandbox.
pub fn with_sandbox(text: String, hold: Hold, scratch: bool, ended: &Ended) -> String {
    let mut line = format!("Sandbox: {}.\n", hold.words());
    if scratch && hold == Hold::Unavailable {
        let mut why = IN_SCRATCH.to_string();
        why[..1].make_ascii_uppercase();
        line.push_str(&format!("{why}.\n"));
    }
    if hold.sandboxed() && matches!(ended, Ended::Exited(code) if *code != Some(0)) {
        line.push_str(EARLY_EXIT);
        line.push('\n');
    }
    match text.find('\n') {
        Some(i) => format!("{}{line}{}", &text[..=i], &text[i + 1..]),
        None => format!("{text}\n{line}"),
    }
}

// ---------------------------------------------------------------------------
// The user's yes, kept per project
// ---------------------------------------------------------------------------

fn approvals_path(home: &Path) -> PathBuf {
    home.join("terminal-approved.toml")
}

/// One project's yes: the start command and what the card said held it
/// ([`Hold::as_str`]) when the user said it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Approval {
    command: String,
    sandbox: String,
}

/// The file's entries. One that isn't an [`Approval`] (an older shape,
/// a hand edit) counts as no yes, and is replaced on the next.
fn approvals_here(path: &Path) -> crate::error::Result<BTreeMap<String, Approval>> {
    let bad = |e: String| crate::error::Error::Io(format!("{}: {e}", path.display()));
    match std::fs::read_to_string(path) {
        Ok(t) => {
            let all: BTreeMap<String, toml::Value> =
                toml::from_str(&t).map_err(|e| bad(e.message().to_string()))?;
            Ok(all
                .into_iter()
                .filter_map(|(k, v)| v.try_into().ok().map(|a| (k, a)))
                .collect())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(bad(e.to_string())),
    }
}

/// Whether the user approved `view_terminal_app` for the project at
/// `root`, with this start command, held as `hold`. A yes given with the
/// read-only sandbox is not a yes with none: the card named it.
pub fn approved(home: &Path, root: &Path, command: &str, hold: Hold) -> bool {
    let path = approvals_path(home);
    let key = crate::run::key(root);
    let want = Approval {
        command: command.to_string(),
        sandbox: hold.as_str().to_string(),
    };
    crate::outside::run(move || {
        approvals_here(&path)
            .ok()
            .and_then(|all| all.get(&key).cloned())
            .is_some_and(|a| a == want)
    })
}

/// Record that the user approved `view_terminal_app` for the project at
/// `root`, with this start command, held as `hold`.
pub fn approve(home: &Path, root: &Path, command: &str, hold: Hold) -> crate::error::Result<()> {
    let path = approvals_path(home);
    let key = crate::run::key(root);
    let yes = Approval {
        command: command.to_string(),
        sandbox: hold.as_str().to_string(),
    };
    let home = home.to_path_buf();
    crate::outside::run(move || {
        let mut all = approvals_here(&path)?;
        all.insert(key, yes);
        let out = toml::to_string(&all).map_err(|e| crate::error::Error::Io(e.to_string()))?;
        std::fs::create_dir_all(&home).map_err(|e| crate::error::Error::Io(e.to_string()))?;
        std::fs::write(&path, out)
            .map_err(|e| crate::error::Error::Io(format!("{}: {e}", path.display())))
    })
}

/// The words a refusal names the shape by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// `:!`, `: !`, or a `!` at a line's start.
    Bang,
    /// `:sh`, `:shell`, `:ter`, `:terminal` (and the forms between).
    Shell,
    /// Ctrl+Z: suspend, back to the shell that started it.
    Suspend,
    /// `system(`.
    System,
}

/// Whether `word` names vim's `:shell` or `:terminal`, in any of the
/// short forms vim takes (`:sh` to `:shell`, `:ter` to `:terminal`).
fn shell_word(word: &str) -> bool {
    (word.len() >= 2 && "shell".starts_with(word))
        || (word.len() >= 3 && "terminal".starts_with(word))
}

/// What follows a `:` on one line, read for `!` and the shell words.
fn after_colon(rest: &str) -> Option<Shape> {
    let rest = rest.trim_start_matches([' ', '\t']);
    if rest.starts_with('!') {
        return Some(Shape::Bang);
    }
    let word: String = rest
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .collect();
    shell_word(&word).then_some(Shape::Shell)
}

/// `system(` as a word of its own: `os.system(` is it, `mysystem(` is not.
fn calls_system(line: &str) -> bool {
    line.match_indices("system").any(|(i, w)| {
        let before = line[..i].chars().next_back();
        let after = line[i + w.len()..].trim_start_matches([' ', '\t']);
        !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') && after.starts_with('(')
    })
}

/// Ctrl+Z written as a key in text: `C-z`, `^Z`, standing alone.
fn suspend_spelled(text: &str) -> bool {
    let b = text.as_bytes();
    ["c-z", "^z"].iter().any(|t| {
        text.match_indices(t).any(|(i, _)| {
            let end = i + t.len();
            (i == 0 || !b[i - 1].is_ascii_alphanumeric())
                && (end == b.len() || !b[end].is_ascii_alphanumeric())
        })
    })
}

/// A key script in the obvious shapes of a shell escape, refused before
/// anything runs: `:!` and `: !`, a `!` at the start of a line, `:sh`,
/// `:shell`, `:ter`, `:terminal` as whole words after a `:`, Ctrl+Z (as
/// `{Ctrl+Z}`, the byte, or `C-z`/`^Z` standing alone), and `system(`.
/// `None`: the keys go to the program.
///
/// This is a speed bump, not a wall: it reads the text as typed, line by
/// line (a named key or a newline ends a line, a wait does not), and a
/// program has other ways to a shell than these. In plan mode the program
/// runs in the read-only sandbox, and that is what holds a program that
/// reaches a shell: it can't write into the project itself, or open a Unix
/// socket to ask a service of the user's to (a service on the network is
/// outside the sandbox: see [`SERVICE_ENV`]).
pub fn shell_escape(steps: &[Step]) -> Option<String> {
    let mut text = String::new();
    for step in steps {
        match step {
            Step::Text(t) => text.push_str(&t.to_ascii_lowercase()),
            Step::Key(Key::Ctrl(0x1a)) => return Some(refusal(Shape::Suspend)),
            Step::Key(_) => text.push('\n'),
            Step::Wait(_) => {}
        }
    }
    if text.contains('\u{1a}') || suspend_spelled(&text) {
        return Some(refusal(Shape::Suspend));
    }
    for line in text.split(['\n', '\r']) {
        if line.trim_start().starts_with('!') {
            return Some(refusal(Shape::Bang));
        }
        if let Some(shape) = line
            .match_indices(':')
            .find_map(|(i, _)| after_colon(&line[i + 1..]))
        {
            return Some(refusal(shape));
        }
        if calls_system(line) {
            return Some(refusal(Shape::System));
        }
    }
    None
}

fn refusal(shape: Shape) -> String {
    let what = match shape {
        Shape::Bang => "a `!` after a `:` or at the start of a line",
        Shape::Shell => "`:sh` or `:terminal`",
        Shape::Suspend => "Ctrl+Z (suspend)",
        Shape::System => "`system(`",
    };
    format!(
        "refused: these keys hold {what}, the shape of a shell escape, so nothing ran. Send \
         only keys that look: move, open, switch, quit (`:q!` is fine)."
    )
}

// ---------------------------------------------------------------------------
// The broader key check, where no sandbox holds the program
// ---------------------------------------------------------------------------

/// What refuses a key script before anything runs, held as `hold`: the
/// light check ([`shell_escape`]) always, and where no sandbox is available
/// ([`Hold::Unavailable`]) the broader one ([`shell_escape_strict`]) too,
/// since then nothing else stands between the keys and the user's files.
/// Neither is a wall. `None`: the keys go to the program.
pub fn keys_refused(steps: &[Step], hold: Hold) -> Option<String> {
    shell_escape(steps).or_else(|| match hold {
        Hold::ReadOnly | Hold::ReadOnlyFiles => None,
        Hold::Unavailable => shell_escape_strict(steps),
    })
}

/// The ex commands a `!` may follow as a force (`:q!`, `:w!`), when
/// nothing comes after it but Enter or the end.
const FORCES: &[&str] = &[
    "q", "qa", "qall", "quit", "quita", "quitall", "wq", "wqa", "wqall", "x", "xa", "xall", "xit",
    "exi", "exit", "w", "write", "e", "edit",
];

/// Ex commands that reach a shell, run code, or run commands from a file
/// or another program: each as its full name and the shortest form vim
/// takes, so `:sh`, `:she`, `:shel` and `:shell` are all `shell`, and a
/// longer word (`:shx`, `:sort`) or a shorter one (`:te`) is not.
const EX_CODE: &[(&str, &str)] = &[
    ("shell", "sh"),
    ("terminal", "ter"),
    ("execute", "exe"),
    ("call", "cal"),
    ("python", "py"),
    ("py3", "py3"),
    ("python3", "python3"),
    ("pyx", "pyx"),
    ("pythonx", "pythonx"),
    ("pydo", "pyd"),
    ("py3do", "py3d"),
    ("pyxdo", "pyxd"),
    ("pyfile", "pyf"),
    ("py3file", "py3f"),
    ("pyxfile", "pyxf"),
    ("lua", "lua"),
    ("luado", "luad"),
    ("luafile", "luaf"),
    ("perl", "pe"),
    ("perldo", "perld"),
    ("ruby", "rub"),
    ("rubydo", "rubyd"),
    ("rubyfile", "rubyf"),
    ("tcl", "tc"),
    ("tcldo", "tcld"),
    ("tclfile", "tclf"),
    ("mzscheme", "mz"),
    ("mzfile", "mzf"),
    ("source", "so"),
    ("runtime", "ru"),
    ("make", "mak"),
    ("lmake", "lmak"),
    ("grep", "gr"),
    ("grepadd", "grepa"),
    ("lgrep", "lgr"),
    ("lgrepadd", "lgrepa"),
    ("cscope", "cs"),
    ("lcscope", "lcs"),
    ("scscope", "scs"),
    ("diffpatch", "diffp"),
    ("hardcopy", "ha"),
    ("stop", "st"),
    ("suspend", "sus"),
    // Commands that keep a command or keys to run later, or set what an
    // expression or a key runs.
    ("autocmd", "au"),
    ("command", "com"),
    ("let", "let"),
    ("const", "cons"),
    ("map", "map"),
    ("nmap", "nm"),
    ("vmap", "vm"),
    ("xmap", "xm"),
    ("smap", "smap"),
    ("omap", "om"),
    ("imap", "im"),
    ("lmap", "lm"),
    ("cmap", "cm"),
    ("tmap", "tma"),
    ("noremap", "no"),
    ("nnoremap", "nn"),
    ("vnoremap", "vn"),
    ("xnoremap", "xn"),
    ("snoremap", "snor"),
    ("onoremap", "ono"),
    ("inoremap", "ino"),
    ("lnoremap", "ln"),
    ("cnoremap", "cno"),
    ("tnoremap", "tno"),
];

/// Ex commands whose rest is another command, judged in turn:
/// `:silent sh`, `:vert ter`, `:windo sh`.
const EX_MODIFIERS: &[(&str, &str)] = &[
    ("silent", "sil"),
    ("unsilent", "uns"),
    ("vertical", "vert"),
    ("horizontal", "hor"),
    ("tab", "tab"),
    ("botright", "bo"),
    ("topleft", "to"),
    ("aboveleft", "abo"),
    ("belowright", "bel"),
    ("leftabove", "lefta"),
    ("rightbelow", "rightb"),
    ("keepalt", "keepa"),
    ("keepjumps", "keepj"),
    ("keepmarks", "kee"),
    ("keeppatterns", "keepp"),
    ("lockmarks", "loc"),
    ("noautocmd", "noa"),
    ("noswapfile", "nos"),
    ("hide", "hid"),
    ("verbose", "verb"),
    ("confirm", "conf"),
    ("browse", "bro"),
    ("sandbox", "san"),
    ("legacy", "leg"),
    ("vim9cmd", "vim9"),
    ("debug", "deb"),
    ("windo", "windo"),
    ("bufdo", "bufdo"),
    ("tabdo", "tabd"),
    ("argdo", "argdo"),
    ("cdo", "cdo"),
    ("ldo", "ld"),
    ("cfdo", "cfd"),
    ("lfdo", "lfdo"),
];

/// Ex commands that run other commands named somewhere in their rest (a
/// `:g` pattern's): every word of the rest is judged as a command's name.
const EX_HOLDING: &[(&str, &str)] = &[("global", "g"), ("vglobal", "v"), ("filter", "filt")];

/// Ex commands that set options: an option's value may name a program or
/// an expression (`keywordprg`, `equalprg`, `foldexpr`…), so only a plain
/// switch (`:set number`) passes.
const EX_SET: &[(&str, &str)] = &[("set", "se"), ("setlocal", "setl"), ("setglobal", "setg")];

/// Functions that run a shell or code, in vim script and most REPLs.
const CODE_FUNCS: &[&str] = &[
    "system",
    "systemlist",
    "execute",
    "libcall",
    "libcallnr",
    "job_start",
    "jobstart",
    "term_start",
    "termopen",
    "pyeval",
    "py3eval",
    "pyxeval",
    "luaeval",
    "perleval",
    "rubyeval",
    "mzeval",
    "call",
    "function",
    "funcref",
    "eval",
    "exec",
    "execfile",
    "popen",
    "spawn",
    "spawnsync",
    "execsync",
    "execfilesync",
    "__import__",
];

/// Names that reach a shell wherever they're written.
const CODE_WORDS: &[&str] = &["child_process", "subprocess"];

/// Whether `word` (lowercase) names one of `table`'s commands: a prefix of
/// its full name no shorter than its shortest form.
fn names(table: &[(&str, &str)], word: &str) -> bool {
    table
        .iter()
        .any(|(full, min)| full.starts_with(word) && word.starts_with(min))
}

/// What follows a line range at the start of `text` (`:1,5`, `:%`,
/// `:.,$`, `:.+1`, `:'a,'b`, `:'<,'>`, `:/pat/`, `:?pat?`, `:\/`), and the
/// spaces and colons around it.
fn skip_range(text: &str) -> &str {
    let mut rest = text;
    loop {
        let t = rest.trim_start_matches(|c: char| {
            c.is_whitespace() || c.is_ascii_digit() || ":,.;$%+-".contains(c)
        });
        let mut chars = t.chars();
        rest = match chars.next() {
            // A mark: the quote and one character.
            Some('\'') => {
                chars.next();
                chars.as_str()
            }
            // A pattern, to its closing mark (or the end).
            Some(close @ ('/' | '?')) => {
                let body = chars.as_str();
                let mut end = body.len();
                let mut escaped = false;
                for (i, c) in body.char_indices() {
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == close {
                        end = i + 1;
                        break;
                    }
                }
                &body[end..]
            }
            Some('\\') if matches!(chars.next(), Some('/' | '?' | '&')) => chars.as_str(),
            _ => return t,
        };
    }
}

/// The command word at the start of `text`, after spaces, colons and a
/// line range, lowercase, and what follows it.
fn ex_word(text: &str) -> (String, &str) {
    let rest = skip_range(text);
    let len = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    (rest[..len].to_ascii_lowercase(), &rest[len..])
}

/// What the check may still spend on commands nested in commands, so a
/// script built to nest deep is refused rather than read for long.
struct Fuel(u32);

impl Fuel {
    fn burn(&mut self) -> bool {
        self.0 = self.0.saturating_sub(1);
        self.0 > 0
    }
}

/// Whether the ex command text `text` (what follows a `:`, or a line in Ex
/// mode) runs a shell or code: each command of it, split at `|`.
fn ex_runs_code(text: &str, fuel: &mut Fuel) -> bool {
    text.split('|').any(|seg| ex_one(seg, fuel))
}

fn ex_one(seg: &str, fuel: &mut Fuel) -> bool {
    if !fuel.burn() {
        return true;
    }
    let (word, after) = ex_word(seg);
    if word.is_empty() {
        // nvim's `:=` evaluates Lua; `:*` and `:@` run a register.
        return after.trim_start().starts_with(['=', '*', '@']);
    }
    if names(EX_CODE, &word) {
        return true;
    }
    let after_bang = after.trim_start_matches('!');
    if names(EX_MODIFIERS, &word) {
        return ex_one(after_bang, fuel);
    }
    if names(&[("normal", "norm")], &word) {
        return line_runs_code(after_bang.trim_start(), fuel);
    }
    if names(EX_SET, &word) {
        return after.contains(['=', ':', '^', '+', '-']);
    }
    if names(EX_HOLDING, &word) {
        let bytes = after.as_bytes();
        return (0..after.len()).any(|i| {
            let starts = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            (starts || bytes[i - 1] == b'Q')
                && after.is_char_boundary(i)
                && ex_one(&after[i..], fuel)
        });
    }
    false
}

/// Whether a line of typed text runs a shell or code: as an ex command
/// after any `:` in it, or after any `Q` (Ex mode, `gQ` too). A `:` or `Q`
/// in the middle of a line opens a command line as well (`x: sh`), so a
/// word after one is read as a command's name.
fn line_runs_code(line: &str, fuel: &mut Fuel) -> bool {
    line.char_indices()
        .any(|(i, c)| (c == ':' || c == 'Q') && ex_runs_code(&line[i + 1..], fuel))
}

/// Whether `text` calls one of [`CODE_FUNCS`] (the name, not inside a
/// longer word, then `(`, spaces allowed between), names one in quotes
/// (`call('system', …)`), or holds one of [`CODE_WORDS`].
fn calls_code(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    let b = low.as_bytes();
    CODE_WORDS.iter().any(|w| low.contains(w))
        || CODE_FUNCS.iter().any(|f| {
            low.match_indices(f).any(|(i, _)| {
                let end = i + f.len();
                let word_start = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
                let word_end =
                    end == b.len() || !(b[end].is_ascii_alphanumeric() || b[end] == b'_');
                let quoted = i > 0 && matches!(b[i - 1], b'\'' | b'"');
                word_start && word_end && (quoted || low[end..].trim_start().starts_with('('))
            })
        })
}

/// Whether `line` holds a `!` other than the force of `:q!`, `:wq!`,
/// `:w!`, `:x!`, `:e!` and their kin at its end.
fn bangs(line: &str) -> bool {
    line.char_indices().any(|(i, c)| {
        if c != '!' {
            return false;
        }
        let before = &line[..i];
        let at_end = i + 1 == line.len();
        let forced = before.rfind(':').is_some_and(|c| {
            let word = before[c + 1..].trim_start().to_ascii_lowercase();
            FORCES.contains(&word.as_str())
        });
        !(at_end && forced)
    })
}

/// Stands in the strict check's text for a key that moves or edits within
/// a line (Tab, the arrows, Backspace, Ctrl and a letter…): a command line
/// edited with one isn't the text as typed, so it isn't read.
const EDITED: char = '\u{1}';

/// What the broader check refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Strict {
    Bang,
    Ex,
    Code,
    Register,
    Backtick,
    Pipe,
    Unread,
}

/// The broader key check, for a program no sandbox holds
/// ([`Hold::Unavailable`]): on top of [`shell_escape`]'s shapes it refuses
/// any `!` but the force at the end of `:q!`, `:wq!`, `:x!`, `:w!`, `:e!`
/// (so `:%!sort`, `:r !cmd`, `:w !cmd`, `!!sh`); ex commands that reach a
/// shell or run code, after a range, a modifier (`:silent sh`, `:vert
/// ter`) or a `|`, as whole words (`:exe`, `:call`, `:py`, `:lua`, `:perl`,
/// `:ruby`, `:tcl`, `:mz`, `:so`, `:ru`, `:make`…), and `:set` with a
/// value; Ex mode's lines (`Q`, `gQ`) read the same way; backticks; any
/// `|` (a pager's pipe to a command: `|sh` in less, man, git log); `@`,
/// `"=`, `q:` and Ctrl+R; calls that run code (`eval(`, `exec(`…); and a
/// command line edited with keys it can't follow (Tab, arrows, Backspace,
/// Ctrl and a letter after a `:`).
///
/// Still not a wall: a program has other ways to a shell than vim's.
pub fn shell_escape_strict(steps: &[Step]) -> Option<String> {
    let mut text = String::new();
    for step in steps {
        match step {
            Step::Text(t) => {
                for c in t.chars() {
                    match c {
                        '\u{12}' => return Some(strict_refusal(Strict::Register)),
                        '\n' | '\r' | '\u{3}' => text.push('\n'),
                        '\t' => text.push(EDITED),
                        c if c.is_control() => text.push(EDITED),
                        c => text.push(c),
                    }
                }
            }
            Step::Key(Key::Ctrl(0x12)) => return Some(strict_refusal(Strict::Register)),
            Step::Key(Key::Enter | Key::Esc | Key::Ctrl(0x03 | 0x0a | 0x0d)) => text.push('\n'),
            Step::Key(_) => text.push(EDITED),
            Step::Wait(_) => {}
        }
    }
    if text.contains('`') {
        return Some(strict_refusal(Strict::Backtick));
    }
    // A pager (less, man, git log) pipes to a command at a `|`: `|sh`, or
    // `|.` and a command after a mark. Any `|` is refused, the ex chains'
    // too, at the cost of an innocent one.
    if text.contains('|') {
        return Some(strict_refusal(Strict::Pipe));
    }
    let low = text.to_ascii_lowercase();
    if text.contains('@') || low.contains("\"=") || low.contains("q:") {
        return Some(strict_refusal(Strict::Register));
    }
    if calls_code(&text) {
        return Some(strict_refusal(Strict::Code));
    }
    let mut fuel = Fuel(256);
    // After a `Q` (Ex mode), every line is an ex command.
    let mut ex_mode = false;
    for line in text.split('\n') {
        if bangs(line) {
            return Some(strict_refusal(Strict::Bang));
        }
        if (ex_mode && ex_runs_code(line, &mut fuel)) || line_runs_code(line, &mut fuel) {
            return Some(strict_refusal(Strict::Ex));
        }
        let opened = if ex_mode {
            Some(0)
        } else {
            line.find([':', 'Q'])
        };
        if opened.is_some_and(|i| line[i..].contains(EDITED)) {
            return Some(strict_refusal(Strict::Unread));
        }
        ex_mode |= line.contains('Q');
    }
    None
}

fn strict_refusal(shape: Strict) -> String {
    let what = match shape {
        Strict::Bang => {
            "a `!` other than the force at the end of `:q!`, `:wq!`, `:x!`, `:w!`, `:e!`"
        }
        Strict::Ex => {
            "an ex command that reaches a shell or runs code (`:sh`, `:ter`, `:exe`, `:call`, \
             `:py`, `:lua`, `:so`, `:make`, `:set` with a value…, or the same in Ex mode)"
        }
        Strict::Code => "a call that runs code (`eval(`, `exec(`, `call(`…)",
        Strict::Register => "a register or the expression register (`@`, `\"=`, `q:`, Ctrl+R)",
        Strict::Backtick => "a backtick",
        Strict::Pipe => "a `|` (a pager's pipe to a command: `|sh` in less, man, git log)",
        Strict::Unread => {
            "a command line edited with keys the check can't follow (Tab, an arrow, Backspace, \
             Ctrl and a letter after a `:`)"
        }
    };
    format!(
        "refused: no sandbox is available here, so a broader key check applies, and these keys \
         hold {what}, the shape of a shell escape, so nothing ran. Send only keys that look: \
         move, open, switch, quit (`:q!` is fine)."
    )
}

/// A key the script names in braces: `{Enter}`, `{Ctrl+C}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Tab,
    BackTab,
    Esc,
    Backspace,
    Delete,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    PageUp,
    PageDown,
    /// F1 to F12.
    F(u8),
    /// Ctrl and a letter, as the byte it sends.
    Ctrl(u8),
}

impl Key {
    /// The bytes a terminal sends for it. Arrows, Home and End follow the
    /// program's own choice of cursor-key mode, as a real terminal's do.
    fn bytes(self, app_cursor: bool) -> Vec<u8> {
        let cursor = |c: u8| {
            if app_cursor {
                vec![0x1b, b'O', c]
            } else {
                vec![0x1b, b'[', c]
            }
        };
        match self {
            Self::Enter => b"\r".to_vec(),
            Self::Tab => b"\t".to_vec(),
            Self::BackTab => b"\x1b[Z".to_vec(),
            Self::Esc => b"\x1b".to_vec(),
            Self::Backspace => b"\x7f".to_vec(),
            Self::Delete => b"\x1b[3~".to_vec(),
            Self::Up => cursor(b'A'),
            Self::Down => cursor(b'B'),
            Self::Right => cursor(b'C'),
            Self::Left => cursor(b'D'),
            Self::Home => cursor(b'H'),
            Self::End => cursor(b'F'),
            Self::PageUp => b"\x1b[5~".to_vec(),
            Self::PageDown => b"\x1b[6~".to_vec(),
            Self::F(n @ 1..=4) => vec![0x1b, b'O', b'P' + (n - 1)],
            Self::F(n) => {
                let code = match n {
                    5 => 15,
                    6 => 17,
                    7 => 18,
                    8 => 19,
                    9 => 20,
                    10 => 21,
                    11 => 23,
                    _ => 24,
                };
                format!("\x1b[{code}~").into_bytes()
            }
            Self::Ctrl(b) => vec![b],
        }
    }

    fn named(name: &str) -> Option<Self> {
        let low = name.trim().to_ascii_lowercase();
        if let Some(rest) = low
            .strip_prefix("ctrl+")
            .or_else(|| low.strip_prefix("ctrl-"))
        {
            let mut chars = rest.chars();
            return match (chars.next(), chars.next()) {
                (Some(c @ 'a'..='z'), None) => Some(Self::Ctrl(c as u8 & 0x1f)),
                _ => None,
            };
        }
        if let Some(n) = low.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
            return (1..=12).contains(&n).then_some(Self::F(n));
        }
        Some(match low.as_str() {
            "enter" | "return" => Self::Enter,
            "tab" => Self::Tab,
            "shift+tab" | "backtab" => Self::BackTab,
            "esc" | "escape" => Self::Esc,
            "backspace" => Self::Backspace,
            "delete" | "del" => Self::Delete,
            "up" => Self::Up,
            "down" => Self::Down,
            "right" => Self::Right,
            "left" => Self::Left,
            "home" => Self::Home,
            "end" => Self::End,
            "pageup" | "pgup" => Self::PageUp,
            "pagedown" | "pgdn" => Self::PageDown,
            _ => return None,
        })
    }
}

/// One step of a key script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Text typed as it is.
    Text(String),
    /// A named key.
    Key(Key),
    /// A pause, the screen read all the while.
    Wait(Duration),
}

/// The key syntax, for the tool's description and the guide.
pub const KEY_SYNTAX: &str = "Text is typed as it is. Keys go in braces: {Enter}, {Tab}, \
     {Shift+Tab}, {Esc}, {Backspace}, {Delete}, {Up}, {Down}, {Left}, {Right}, {Home}, {End}, \
     {PageUp}, {PageDown}, {F1}…{F12}, {Ctrl+C} (Ctrl and any letter), and {wait 500} to \
     pause that many milliseconds (at most 10000). {{ types a brace.";

/// Read a key script: `q{Down}{Down}{Enter}{wait 300}x`.
pub fn parse_keys(script: &str) -> Result<Vec<Step>, String> {
    if script.chars().count() > MAX_KEYS {
        return Err(format!("`keys` is longer than {MAX_KEYS} characters"));
    }
    let mut steps = Vec::new();
    let mut text = String::new();
    let mut chars = script.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '{' {
            text.push(c);
            continue;
        }
        if chars.peek() == Some(&'{') {
            chars.next();
            text.push('{');
            continue;
        }
        let mut name = String::new();
        let mut closed = false;
        for c in chars.by_ref() {
            if c == '}' {
                closed = true;
                break;
            }
            name.push(c);
        }
        if !closed {
            return Err(format!(
                "`{{{name}` is not closed: a key goes in braces, as {{Enter}}; {{{{ types a brace"
            ));
        }
        if !text.is_empty() {
            steps.push(Step::Text(std::mem::take(&mut text)));
        }
        let low = name.trim().to_ascii_lowercase();
        if let Some(n) = low.strip_prefix("wait") {
            let n = n.trim().trim_end_matches("ms").trim();
            let ms: u64 = n
                .parse()
                .map_err(|_| format!("`{{{name}}}`: a wait is {{wait 500}}, in milliseconds"))?;
            if ms > MAX_WAIT_MS {
                return Err(format!(
                    "`{{{name}}}`: one wait is at most {MAX_WAIT_MS} milliseconds"
                ));
            }
            steps.push(Step::Wait(Duration::from_millis(ms)));
            continue;
        }
        match Key::named(&name) {
            Some(k) => steps.push(Step::Key(k)),
            None => {
                return Err(format!(
                    "`{{{name}}}` is not a key Ryter knows. {KEY_SYNTAX}"
                ));
            }
        }
    }
    if !text.is_empty() {
        steps.push(Step::Text(text));
    }
    Ok(steps)
}

/// What a call asks for, read from its arguments and held to the limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub cols: u16,
    pub rows: u16,
    /// The script as the model wrote it, for the result's first line.
    pub keys_text: String,
    pub keys: Vec<Step>,
    /// Text the screen must show before the keys go.
    pub wait_for: Option<String>,
    pub settle: Duration,
    pub timeout: Duration,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            cols: DEFAULT_COLS,
            rows: DEFAULT_ROWS,
            keys_text: String::new(),
            keys: Vec::new(),
            wait_for: None,
            settle: DEFAULT_SETTLE,
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

/// The size a call asks for, in the words both screens put on its row:
/// `screen 80×24`.
pub fn size_words(args: &Value) -> String {
    let (cols, rows) = size_of(args);
    format!("screen {cols}×{rows}")
}

fn size_of(args: &Value) -> (u16, u16) {
    let num = |key: &str, default: u16, (lo, hi): (u16, u16)| {
        args.get(key).and_then(Value::as_u64).map_or(default, |n| {
            u16::try_from(n.clamp(u64::from(lo), u64::from(hi))).unwrap_or(hi)
        })
    };
    let cols = num("cols", DEFAULT_COLS, COLS);
    let rows = num("rows", DEFAULT_ROWS, ROWS);
    // A wide screen gets fewer rows, so the whole of it fits a result.
    let most = u16::try_from(MAX_CELLS / u32::from(cols)).unwrap_or(ROWS.1);
    (cols, rows.min(most).max(ROWS.0))
}

/// Text from the model on one line, as written: a newline or another
/// control character in it shows as its escape.
fn one_line(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

impl Request {
    /// Read the call's arguments. `Err` is what the model is told.
    pub fn from_args(args: &Value) -> Result<Self, String> {
        if args.get("command").is_some() {
            return Err(
                "view_terminal_app takes no command: it runs the `start` command of the \
                 approved `.ryter/run.toml`, and nothing else"
                    .into(),
            );
        }
        let (cols, rows) = size_of(args);
        let keys_text = args
            .get("keys")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let keys = parse_keys(&keys_text)?;
        if let Some(why) = shell_escape(&keys) {
            return Err(why);
        }
        let wait_for = args
            .get("wait_for")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let settle = args
            .get("settle_ms")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_SETTLE, |ms| {
                Duration::from_millis(ms.clamp(SETTLE_MS.0, SETTLE_MS.1))
            });
        let timeout = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_TIMEOUT, |s| {
                Duration::from_secs(s.clamp(TIMEOUT_SECS.0, TIMEOUT_SECS.1))
            });
        Ok(Self {
            cols,
            rows,
            keys_text,
            keys,
            wait_for,
            settle,
            timeout,
        })
    }
}

/// How the program stood when the screen was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// Still running: the screen had settled, and Ryter stopped it.
    Settled,
    /// Still running and still drawing when the time ran out; Ryter
    /// stopped it.
    TimedOut,
    /// It exited by itself first, with this code (none: a signal).
    Exited(Option<i32>),
}

/// The screen as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub cols: u16,
    pub rows: u16,
    /// Each row's text, trailing spaces trimmed; trailing blank rows kept
    /// out.
    pub lines: Vec<String>,
    /// Row and column, from 1; `None` when the program hid the cursor.
    pub cursor: Option<(u16, u16)>,
    pub ended: Ended,
    /// Whether every key was sent: not when the program exited or the
    /// time ran out first.
    pub keys_sent: bool,
    /// `wait_for` was asked and never showed.
    pub missed: Option<String>,
    pub took: Duration,
}

impl Snapshot {
    /// The result as the model reads it.
    pub fn text(&self, command: &str, req: &Request) -> String {
        let mut out = format!("Screen {}×{} of `{command}`", self.cols, self.rows);
        if req.keys_text.is_empty() {
            out.push_str(", with no keys sent.\n");
        } else {
            out.push_str(&format!(
                ", after the keys `{}`.\n",
                one_line(&req.keys_text)
            ));
        }
        out.push_str(&match self.ended {
            Ended::Settled => format!(
                "It settled (nothing drawn for {}ms) after {:.1}s, and Ryter stopped the \
                 program.\n",
                req.settle.as_millis(),
                self.took.as_secs_f64()
            ),
            Ended::TimedOut => match &self.missed {
                Some(missed) => format!(
                    "It never showed `{missed}` in the {}s; this is how it stood. Ryter \
                     stopped the program.\n",
                    req.timeout.as_secs()
                ),
                None => format!(
                    "It was still changing when the {}s ran out; this is how it stood. Ryter \
                     stopped the program.\n",
                    req.timeout.as_secs()
                ),
            },
            Ended::Exited(code) => format!(
                "The program exited ({}) before the screen was read; this is its last \
                 screen.\n",
                code.map_or("killed by a signal".to_string(), |c| format!("code {c}"))
            ),
        });
        if !self.keys_sent && !req.keys.is_empty() {
            out.push_str(if self.missed.is_some() {
                "The keys were not sent.\n"
            } else {
                "Not every key was sent: it ended first.\n"
            });
        }
        match self.cursor {
            Some((r, c)) => out.push_str(&format!("Cursor at row {r}, column {c}.\n")),
            None => out.push_str("The cursor is hidden.\n"),
        }
        // Rows past the budget are left out whole, and the model told,
        // rather than the result being cut through its middle.
        // Room for the markers and the line saying rows were left out.
        let budget = crate::tools::MAX_TOOL_OUTPUT_BYTES
            .saturating_sub(out.len() + SCREEN_START.len() + SCREEN_END.len() + 200);
        let mut used = 0;
        let fit = self
            .lines
            .iter()
            .take_while(|l| {
                used += l.len() + 1;
                used <= budget
            })
            .count();
        if fit < self.lines.len() {
            out.push_str(&format!(
                "The screen is too large to send whole: its last {} rows are left out. Ask \
                 again with fewer cols or rows to see them.\n",
                self.lines.len() - fit
            ));
        }
        out.push_str(SCREEN_START);
        out.push('\n');
        for l in &self.lines[..fit] {
            out.push_str(l);
            out.push('\n');
        }
        out.push_str(SCREEN_END);
        out
    }
}

/// The screen's rows in a `view_terminal_app` result, for the screens to
/// draw as a block: `None` when the output holds none (a refusal).
pub fn screen_of(output: &str) -> Option<String> {
    let (_, rest) = output.split_once(&format!("{SCREEN_START}\n"))?;
    let end = rest.rfind(SCREEN_END)?;
    Some(rest[..end].trim_end_matches('\n').to_string())
}

/// What a result says beside its row, the same words on both screens:
/// `settled`, `still changing`, `not ready`, `exited 1`.
pub fn result_note(output: &str) -> Option<String> {
    // The state line, found by its words: never past the screen's rows,
    // which are the program's text.
    let head = output.split(SCREEN_START).next()?;
    let line = head.lines().find(|l| {
        [
            "It settled",
            "It was still changing",
            "It never showed",
            "The program exited (",
        ]
        .iter()
        .any(|p| l.starts_with(p))
    })?;
    if line.starts_with("It settled") {
        Some("settled".into())
    } else if line.starts_with("It was still changing") {
        Some("still changing".into())
    } else if line.starts_with("It never showed") {
        Some("not ready".into())
    } else {
        let rest = line.strip_prefix("The program exited (")?;
        let code = rest.split(')').next()?;
        Some(match code.strip_prefix("code ") {
            Some(c) => format!("exited {c}"),
            None => "killed".into(),
        })
    }
}

/// Why a view didn't come to a screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    /// Esc while it ran; the program was stopped.
    Cancelled,
    /// What the model is told.
    Why(String),
}

/// Answers a program's questions to its terminal, as a real one would: a
/// program that asks where its cursor is (and many do, as they start)
/// would otherwise wait for an answer that never comes.
#[derive(Default)]
struct Replies(Vec<u8>);

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (i1, c) {
            // Device status: "OK".
            (None, 'n') if first == 5 => self.0.extend_from_slice(b"\x1b[0n"),
            // Where the cursor is.
            (None, 'n') if first == 6 => {
                let (r, col) = screen.cursor_position();
                self.0
                    .extend_from_slice(format!("\x1b[{};{}R", r + 1, col + 1).as_bytes());
            }
            // What terminal this is: a VT100 with advanced video.
            (None, 'c') => self.0.extend_from_slice(b"\x1b[?1;2c"),
            (Some(b'>'), 'c') => self.0.extend_from_slice(b"\x1b[>0;0;0c"),
            _ => {}
        }
    }
}

/// Run `command` (the run file's `start`) under `bash -c` in `root`, in a
/// terminal of the asked size, and read its screen. It starts without
/// [`SERVICE_ENV`].
#[cfg(unix)]
pub fn view(
    command: &str,
    root: &std::path::Path,
    req: &Request,
    cancel: &crate::cancel::Cancel,
) -> Result<Snapshot, Failed> {
    view_with(command, root, req, cancel, &[])
}

/// [`view`], with `given` set before what is removed: a test stands in for
/// what Ryter's own environment holds without changing it.
#[cfg(unix)]
fn view_with(
    command: &str,
    root: &std::path::Path,
    req: &Request,
    cancel: &crate::cancel::Cancel,
    given: &[(&str, &str)],
) -> Result<Snapshot, Failed> {
    use std::io::Write;

    let (pty, pts) = pty_process::blocking::open()
        .map_err(|e| Failed::Why(format!("Ryter could not open a terminal for it: {e}")))?;
    pty.resize(pty_process::Size::new(req.rows, req.cols))
        .map_err(|e| Failed::Why(format!("Ryter could not size its terminal: {e}")))?;
    let mut cmd = pty_process::blocking::Command::new("bash")
        .arg("-c")
        .arg(command)
        .current_dir(root)
        .envs(crate::tools::shell::non_interactive_env().iter().copied())
        .env("TERM", "xterm-256color")
        .env("COLUMNS", req.cols.to_string())
        .env("LINES", req.rows.to_string());
    for (var, value) in given {
        cmd = cmd.env(var, value);
    }
    for var in crate::tools::shell::removed_env() {
        cmd = cmd.env_remove(var);
    }
    for var in SERVICE_ENV {
        cmd = cmd.env_remove(var);
    }
    let mut child = cmd
        .spawn(pts)
        .map_err(|e| Failed::Why(format!("`{command}` could not start: {e}")))?;
    // Its own session, so its process group is its pid.
    let pgid = child.id();
    cancel.register_pgid(pgid);
    let mut term = Term {
        pty,
        parser: vt100::Parser::new_with_callbacks(
            std::num::NonZeroU16::new(req.rows).unwrap_or(std::num::NonZeroU16::MIN),
            std::num::NonZeroU16::new(req.cols).unwrap_or(std::num::NonZeroU16::MIN),
            0,
            Replies::default(),
        ),
        last: Instant::now(),
        closed: false,
    };
    let began = Instant::now();
    let deadline = began + req.timeout;
    let mut exited: Option<Option<i32>> = None;
    let mut keys_sent = req.keys.is_empty();
    let mut missed = None;
    let mut timed_out = false;

    // Until it has drawn and gone quiet (and shows `wait_for`, if asked).
    let ready = |t: &Term| {
        req.wait_for
            .as_deref()
            .is_none_or(|w| t.parser.screen().contents().contains(w))
    };
    let outcome = (|| {
        if !term.settle(req.settle, deadline, &mut child, &mut exited, cancel, ready)? {
            timed_out = exited.is_none();
            if let (Some(w), true) = (&req.wait_for, !ready(&term)) {
                missed = Some(w.clone());
            }
            return Ok(());
        }
        for step in &req.keys {
            if exited.is_some() || Instant::now() >= deadline {
                // Cut short by the clock: the screen was read mid-script,
                // never settled after the keys sent.
                timed_out = exited.is_none();
                return Ok(());
            }
            match step {
                Step::Wait(d) => {
                    term.pump_until(
                        (Instant::now() + *d).min(deadline),
                        &mut child,
                        &mut exited,
                        cancel,
                    )?;
                    continue;
                }
                Step::Text(t) => {
                    let _ = term.pty.write_all(t.as_bytes());
                }
                Step::Key(k) => {
                    let app = term.parser.screen().application_cursor();
                    let _ = term.pty.write_all(&k.bytes(app));
                }
            }
            term.pump_until(
                (Instant::now() + KEY_GAP).min(deadline),
                &mut child,
                &mut exited,
                cancel,
            )?;
        }
        keys_sent = true;
        if !req.keys.is_empty()
            && !term.settle(
                req.settle,
                deadline,
                &mut child,
                &mut exited,
                cancel,
                |_| true,
            )?
        {
            timed_out = exited.is_none();
        }
        Ok(())
    })();
    let snapshot = Snapshot {
        cols: req.cols,
        rows: req.rows,
        lines: lines_of(term.parser.screen()),
        cursor: (!term.parser.screen().hide_cursor()).then(|| {
            let (r, c) = term.parser.screen().cursor_position();
            (r + 1, c + 1)
        }),
        ended: match exited {
            Some(code) => Ended::Exited(code),
            None if timed_out => Ended::TimedOut,
            None => Ended::Settled,
        },
        keys_sent: keys_sent && missed.is_none(),
        missed,
        took: began.elapsed(),
    };
    stop(&mut child, pgid);
    cancel.unregister_pgid(pgid);
    drop(term);
    outcome.map(|()| snapshot)
}

#[cfg(not(unix))]
pub fn view(
    _command: &str,
    _root: &std::path::Path,
    _req: &Request,
    _cancel: &crate::cancel::Cancel,
) -> Result<Snapshot, Failed> {
    Err(Failed::Why(
        "view_terminal_app needs a Unix terminal (Linux, macOS or WSL)".into(),
    ))
}

/// Each row's text, trailing spaces trimmed, with the blank rows at the
/// bottom left out.
fn lines_of(screen: &vt100::Screen) -> Vec<String> {
    let (_, cols) = screen.size();
    let mut lines: Vec<String> = screen
        .rows(0, cols.get())
        .map(|r| r.trim_end().to_string())
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

#[cfg(unix)]
struct Term {
    pty: pty_process::blocking::Pty,
    parser: vt100::Parser<Replies>,
    /// When the screen last changed.
    last: Instant,
    /// Nothing more can come: every end of its terminal is closed.
    closed: bool,
}

#[cfg(unix)]
impl Term {
    /// Read what the program draws until `until`, answering its questions.
    fn pump_until(
        &mut self,
        until: Instant,
        child: &mut std::process::Child,
        exited: &mut Option<Option<i32>>,
        cancel: &crate::cancel::Cancel,
    ) -> Result<(), Failed> {
        use std::io::{Read, Write};
        let mut buf = [0u8; 16 * 1024];
        loop {
            if cancel.is_cancelled() {
                return Err(Failed::Cancelled);
            }
            if exited.is_none() {
                if let Ok(Some(status)) = child.try_wait() {
                    *exited = Some(status.code());
                }
            }
            let now = Instant::now();
            // Once it has exited, what it wrote last is read out, and then
            // nothing more is waited for.
            if self.closed || (exited.is_some() && now >= until) {
                return Ok(());
            }
            if now >= until {
                return Ok(());
            }
            let left = (until - now).min(Duration::from_millis(50));
            let ts = rustix::event::Timespec {
                tv_sec: 0,
                tv_nsec: i64::from(u32::try_from(left.as_nanos()).unwrap_or(50_000_000)) as _,
            };
            let mut fds = [rustix::event::PollFd::new(
                &self.pty,
                rustix::event::PollFlags::IN,
            )];
            match rustix::event::poll(&mut fds, Some(&ts)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => {
                    if exited.is_some() {
                        return Ok(());
                    }
                    continue;
                }
                Ok(_) => {}
                Err(_) => {
                    self.closed = true;
                    return Ok(());
                }
            }
            match self.pty.read(&mut buf) {
                Ok(0) | Err(_) => self.closed = true,
                Ok(n) => {
                    self.parser.process(&buf[..n]);
                    self.last = Instant::now();
                    let replies = std::mem::take(&mut self.parser.callbacks_mut().0);
                    if !replies.is_empty() {
                        let _ = self.pty.write_all(&replies);
                    }
                }
            }
        }
    }

    /// Read until nothing has been drawn for `quiet` and `ready` holds.
    /// `false`: the time ran out, or the program ended, first.
    fn settle(
        &mut self,
        quiet: Duration,
        deadline: Instant,
        child: &mut std::process::Child,
        exited: &mut Option<Option<i32>>,
        cancel: &crate::cancel::Cancel,
        ready: impl Fn(&Self) -> bool,
    ) -> Result<bool, Failed> {
        self.last = Instant::now();
        loop {
            let now = Instant::now();
            if exited.is_some() {
                // What it wrote last is read out, then nothing more is
                // waited for.
                if !self.closed {
                    self.pump_until(now + Duration::from_millis(100), child, exited, cancel)?;
                }
                return Ok(false);
            }
            if self.last + quiet <= now && ready(self) {
                return Ok(true);
            }
            if now >= deadline {
                return Ok(false);
            }
            if self.closed {
                // Its terminal is shut: it is exiting, or has let go of
                // the screen. Nothing more will be drawn either way.
                if cancel.is_cancelled() {
                    return Err(Failed::Cancelled);
                }
                if let Ok(Some(status)) = child.try_wait() {
                    *exited = Some(status.code());
                }
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let until = (self.last + quiet).max(now + Duration::from_millis(20));
            self.pump_until(until.min(deadline), child, exited, cancel)?;
        }
    }
}

/// Stop the program and everything in its process group: asked first,
/// then killed.
#[cfg(unix)]
fn stop(child: &mut std::process::Child, pgid: u32) {
    use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
    let Some(pid) = i32::try_from(pgid).ok().and_then(Pid::from_raw) else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };
    let _ = kill_process_group(pid, Signal::TERM);
    let asked = Instant::now();
    loop {
        let gone = matches!(child.try_wait(), Ok(Some(_)));
        if gone && test_kill_process_group(pid).is_err() {
            return;
        }
        if asked.elapsed() > STOP_GRACE {
            let _ = kill_process_group(pid, Signal::KILL);
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;

    /// A key script in the obvious shapes of a shell escape is refused
    /// before anything runs; keys that only look go through. The check is
    /// a speed bump with few false refusals: the sandbox is the wall.
    #[test]
    fn shell_escapes_in_the_keys_are_refused() {
        for keys in [
            ":!sh{Enter}",
            "{Esc}:!rm -rf .{Enter}",
            ":{wait 100}!id{Enter}",
            ": !id{Enter}",
            "x:  !id",
            "!ls{Enter}",
            "  !ls",
            "q{Enter}!sh{Enter}",
            "q\r!sh\r",
            "{Esc}!ls",
            ":sh{Enter}",
            ":SH{Enter}",
            ":she{Enter}",
            ":shell{Enter}",
            ": sh{Enter}",
            "x:sh{Enter}",
            ":ter{Enter}",
            ":term{Enter}",
            ":terminal{Enter}",
            ":TERMINAL bash{Enter}",
            "{Ctrl+Z}",
            "{ctrl-z}",
            "C-z",
            "^Z",
            "a\u{1a}",
            "system('id')",
            "os.system('id'){Enter}",
            ":call system ('id'){Enter}",
            "i=SYSTEM(\"id\"){Esc}",
        ] {
            let err = Request::from_args(&json!({ "keys": keys })).unwrap_err();
            assert!(
                err.starts_with("refused:") && err.contains("shell escape"),
                "{keys}: {err}"
            );
        }
        for keys in [
            "j{Down}{Enter}",
            "q",
            ":q{Enter}",
            "{Ctrl+C}",
            ":wq",
            ":q!{Enter}",
            "{Esc}:qa!",
            "jj:wq!{Enter}",
            ":e!{Enter}",
            "{Esc}dd",
            "http://localhost:8080{Enter}",
            "quit{Enter}",
            ":set number{Enter}",
            "Note: ship it",
            "see: docs",
            "print(\"Hello!\"){Enter}",
            "Hello!{Enter}",
            "a!b",
            ":sort{Enter}",
            ":shx",
            ":settings{Enter}",
            ":help shell{Enter}",
            ":te{Enter}",
            "arc-z",
            "abc^zed",
            "mysystem(1)",
            "system{Enter}",
            "j{Up}{Down}{Tab}{Enter}",
            "hello{Tab}world{F2}",
        ] {
            assert!(
                Request::from_args(&json!({ "keys": keys })).is_ok(),
                "{keys}"
            );
        }
    }

    /// Each refusal says what it refused, in words the model can act on.
    #[test]
    fn a_refusal_says_why() {
        let why = |keys: &str| Request::from_args(&json!({ "keys": keys })).unwrap_err();
        assert!(why("!ls").contains("a `!` after a `:` or at the start of a line"));
        assert!(why(":!ls").contains("a `!` after a `:` or at the start of a line"));
        assert!(why(":sh{Enter}").contains("`:sh` or `:terminal`"));
        assert!(why("{Ctrl+Z}").contains("Ctrl+Z (suspend)"));
        assert!(why("system('id')").contains("`system(`"));
        assert!(why("!ls").contains("`:q!` is fine"));
    }

    /// In plan mode the program runs under the read-only profile whatever
    /// the user's own setting, and where Landlock is not available, under
    /// nothing (which only a yes for that state lets run).
    #[test]
    fn plan_mode_holds_the_program_read_only() {
        use crate::sandbox::SandboxProfile::{Off, ReadOnly, Workspace};
        for user in [Off, Workspace, ReadOnly] {
            assert_eq!(plan_hold(user, true, true, false), Hold::ReadOnly, "{user}");
            assert_eq!(
                plan_hold(user, false, true, false),
                Hold::Unavailable,
                "{user}"
            );
            // Without the socket filter the files still hold: the hold is
            // partial, not refused.
            assert_eq!(
                plan_hold(user, true, false, false),
                Hold::ReadOnlyFiles,
                "{user}"
            );
            assert_eq!(plan_hold(user, false, false, false), Hold::Unavailable);
            // A project in scratch space is writable under every profile:
            // no sandbox holds it, Landlock or not.
            for sockets in [true, false] {
                assert_eq!(plan_hold(user, true, sockets, true), Hold::Unavailable);
                assert_eq!(plan_hold(user, false, sockets, true), Hold::Unavailable);
            }
        }
        TEST_SCRATCH.with(|c| c.set(Some(true)));
        assert!(scratch_here(Path::new("/srv/project")));
        TEST_SCRATCH.with(|c| c.set(Some(false)));
        assert!(!scratch_here(Path::new("/tmp/project")));
        TEST_SCRATCH.with(|c| c.set(None));
        TEST_LANDLOCK.with(|c| c.set(Some(false)));
        assert!(!landlock_here());
        TEST_LANDLOCK.with(|c| c.set(Some(true)));
        assert!(landlock_here());
        TEST_LANDLOCK.with(|c| c.set(None));
    }

    /// The yes is kept outside the project, for the project, its start
    /// command and what held it: another project, another command, or no
    /// sandbox where there was one, asks again.
    #[test]
    fn an_approval_is_the_projects_and_its_start_commands() {
        use Hold::{ReadOnly, Unavailable};
        let home = tempfile::tempdir().unwrap();
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        assert!(!approved(home.path(), a.path(), "cargo run", ReadOnly));
        approve(home.path(), a.path(), "cargo run", ReadOnly).unwrap();
        assert!(approved(home.path(), a.path(), "cargo run", ReadOnly));
        assert!(!approved(home.path(), b.path(), "cargo run", ReadOnly));
        assert!(!approved(home.path(), a.path(), "sh", ReadOnly));
        // The card named the sandbox: a yes with the read-only sandbox is
        // not one with no sandbox at all, nor with its files alone.
        assert!(!approved(home.path(), a.path(), "cargo run", Unavailable));
        assert!(!approved(
            home.path(),
            a.path(),
            "cargo run",
            Hold::ReadOnlyFiles
        ));
        assert!(home.path().join("terminal-approved.toml").exists());
        assert!(!a.path().join(".ryter").exists());
        // An entry in an older shape (a path's command alone, or a yes
        // kept under a profile's name) is no yes, and the next replaces it.
        let file = home.path().join("terminal-approved.toml");
        let key = toml::Value::String(crate::run::key(b.path()));
        let old = format!(
            "{}\n{key} = \"cargo run\"\n",
            std::fs::read_to_string(&file).unwrap(),
        );
        std::fs::write(&file, old).unwrap();
        assert!(approved(home.path(), a.path(), "cargo run", ReadOnly));
        assert!(!approved(home.path(), b.path(), "cargo run", Unavailable));
        approve(home.path(), b.path(), "cargo run", Unavailable).unwrap();
        assert!(approved(home.path(), b.path(), "cargo run", Unavailable));
        assert!(!approved(home.path(), b.path(), "cargo run", ReadOnly));
        assert!(approved(home.path(), a.path(), "cargo run", ReadOnly));
        let profile = format!("{key} = {{ command = \"cargo run\", sandbox = \"workspace\" }}\n");
        std::fs::write(&file, profile).unwrap();
        assert!(!approved(home.path(), b.path(), "cargo run", ReadOnly));
        assert!(!approved(home.path(), b.path(), "cargo run", Unavailable));
    }

    /// The result's second line says what held the program, and plainly
    /// when nothing did; an early exit under the read-only sandbox says
    /// that writing into the project is refused.
    #[test]
    fn the_result_names_the_sandbox() {
        let settled = Ended::Settled;
        let none = with_sandbox(
            "Screen 80×24 of `x`.\nrest".into(),
            Hold::Unavailable,
            false,
            &settled,
        );
        assert_eq!(
            none.lines().nth(1),
            Some(
                "Sandbox: no sandbox is available here: the program runs with your full access; \
                 a broader key check applies, but it isn't a wall."
            )
        );
        assert!(none.starts_with("Screen 80×24") && none.ends_with("rest"));
        let ro = with_sandbox("Screen\nrest".into(), Hold::ReadOnly, false, &settled);
        assert_eq!(
            ro.lines().nth(1),
            Some(
                "Sandbox: read-only sandbox: the program can't write into the project itself, \
                 or open a Unix socket to ask a service of yours (systemd --user, tmux, an \
                 agent, Docker's socket); one on the network (Docker on tcp://, a local HTTP \
                 API) it still can."
            )
        );
        assert!(!ro.contains(EARLY_EXIT));
        // Where the socket filter can't be put on, the hold is partial,
        // and the result says the services are still reached.
        let files = with_sandbox(
            "Screen\nrest".into(),
            Hold::ReadOnlyFiles,
            false,
            &Ended::Exited(Some(1)),
        );
        assert_eq!(
            files.lines().nth(1),
            Some(
                "Sandbox: read-only sandbox, files only: the program can't write into the \
                 project itself, but this system can't shut its Unix sockets, so a service of \
                 yours it reaches (systemd --user, tmux, an agent, Docker) can."
            )
        );
        assert_eq!(files.lines().nth(2), Some(EARLY_EXIT));
        let failed = with_sandbox(
            "Screen\nrest".into(),
            Hold::ReadOnly,
            false,
            &Ended::Exited(Some(1)),
        );
        assert_eq!(failed.lines().nth(2), Some(EARLY_EXIT));
        assert!(failed.contains("writing into the project is refused"));
        let clean = with_sandbox(
            "Screen\nrest".into(),
            Hold::ReadOnly,
            false,
            &Ended::Exited(Some(0)),
        );
        assert!(!clean.contains(EARLY_EXIT));
        let elsewhere = with_sandbox(
            "Screen\nrest".into(),
            Hold::Unavailable,
            false,
            &Ended::Exited(Some(1)),
        );
        assert!(!elsewhere.contains(EARLY_EXIT));
        assert!(!elsewhere.contains("/tmp"));
        // A project in scratch space: the reason on its own line.
        let tmp = with_sandbox("Screen\nrest".into(), Hold::Unavailable, true, &settled);
        assert_eq!(
            tmp.lines().nth(2),
            Some(
                "The project is in /tmp (or /var/tmp), where no sandbox can hold it: scratch \
                 space is writable under every profile."
            )
        );
        assert!(
            card_summary("sh app.sh", Hold::Unavailable, true).ends_with(
                "isn't a wall · the project is in /tmp (or /var/tmp), where no sandbox can hold \
                 it: scratch space is writable under every profile"
            )
        );
        assert!(!card_summary("sh app.sh", Hold::Unavailable, false).contains("/tmp"));
        assert!(
            card_summary("sh app.sh", Hold::ReadOnly, false)
                .contains("read-only sandbox: the program can't write into the project itself")
        );
        assert!(
            card_summary("sh app.sh", Hold::Unavailable, false)
                .contains("no sandbox is available here: the program runs with your full access")
        );
        assert!(
            card_summary("sh app.sh", Hold::Unavailable, false)
                .contains("a broader key check applies, but it isn't a wall")
        );
        assert!(!card_summary("sh app.sh", Hold::ReadOnly, false).contains("broader"));
    }

    /// The check a call's keys get, held as this machine holds the
    /// program: Landlock as the test says.
    fn checked(keys: &str, landlock: bool) -> Option<String> {
        TEST_LANDLOCK.with(|c| c.set(Some(landlock)));
        let hold = plan_hold(
            crate::sandbox::SandboxProfile::Off,
            landlock_here(),
            true,
            false,
        );
        TEST_LANDLOCK.with(|c| c.set(None));
        keys_refused(&parse_keys(keys).unwrap(), hold)
    }

    /// Where no sandbox is available the key check is the only barrier,
    /// so a broader one applies: filters and reads through a command, any
    /// `!` but a force, modifiers, code-running ex commands (after a range
    /// or a `|` too), Ex mode, backticks, any `|` (a pager's pipe),
    /// registers and Ctrl+R. Where the
    /// read-only sandbox holds the program the check stays a speed bump.
    #[test]
    fn with_no_sandbox_a_broader_key_check_applies() {
        let broad = [
            ":%!sort{Enter}",
            ":r !id{Enter}",
            ":r!id{Enter}",
            ":w !sh{Enter}",
            ":w!sh{Enter}",
            "j!!sh{Enter}",
            "!!sh",
            "Hello!{Enter}",
            ":silent sh{Enter}",
            ":sil! sh{Enter}",
            ":vert ter{Enter}",
            ":vertical terminal{Enter}",
            ":q! sh{Enter}",
            ":exe \"x\"{Enter}",
            ":execute 'x'{Enter}",
            ":call Foo(){Enter}",
            ":py print(1){Enter}",
            ":py3 x{Enter}",
            ":pyx x{Enter}",
            ":python x{Enter}",
            ":lua x{Enter}",
            ":perl x{Enter}",
            ":ruby x{Enter}",
            ":tcl x{Enter}",
            ":mz x{Enter}",
            ":so x.vim{Enter}",
            ":source x.vim{Enter}",
            ":ru x.vim{Enter}",
            ":runtime x.vim{Enter}",
            ":make{Enter}",
            ":1,5py3 x{Enter}",
            ":%lua x{Enter}",
            ":'<,'>py x{Enter}",
            ":set nu | sh{Enter}",
            ":set nu|call Foo(){Enter}",
            ":echo 1 | so x{Enter}",
            ":set shell=/bin/sh{Enter}",
            "Q!sh{Enter}",
            "gQshell{Enter}",
            "Q{Enter}sh{Enter}",
            "Q{Enter}visual{Enter}py x{Enter}",
            "i`id`{Esc}",
            "@q",
            "{Ctrl+R}=",
            "i\u{12}=x",
            "\"=x{Enter}p",
            "q:",
            ":h{Left}s{Enter}",
            ":te{Tab}{Enter}",
            ":s{Backspace}sh{Enter}",
            "|sh{Enter}",
            "|.touch m{Enter}",
            "G|$cat{Enter}",
        ];
        for keys in broad {
            let err = checked(keys, false).unwrap_or_else(|| panic!("{keys} passed"));
            assert!(
                err.starts_with("refused:") && err.contains("shell escape"),
                "{keys}: {err}"
            );
        }
        // Under the read-only sandbox the light check stays light: what
        // only the broader check refuses passes there.
        for keys in [
            ":%!sort{Enter}",
            ":r !id{Enter}",
            ":w !sh{Enter}",
            "j!!sh{Enter}",
            "Hello!{Enter}",
            ":silent sh{Enter}",
            ":vert ter{Enter}",
            ":exe \"x\"{Enter}",
            ":py3 x{Enter}",
            ":so x.vim{Enter}",
            ":make{Enter}",
            "Q{Enter}sh{Enter}",
            "i`id`{Esc}",
            "@q",
            "{Ctrl+R}=",
            ":h{Left}s{Enter}",
            "|sh{Enter}",
        ] {
            assert_eq!(checked(keys, true), None, "{keys}");
            assert!(checked(keys, false).is_some(), "{keys}");
        }
        // The broader refusal says so.
        assert!(
            checked("|sh{Enter}", false)
                .unwrap()
                .contains("a pager's pipe to a command")
        );
        assert!(
            checked(":%!sort{Enter}", false)
                .unwrap()
                .contains("no sandbox is available here, so a broader key check applies")
        );
        // Light refusals hold under both.
        for keys in [":!sh{Enter}", ":sh{Enter}", "{Ctrl+Z}", "system('id')"] {
            assert!(checked(keys, true).is_some(), "{keys}");
            assert!(checked(keys, false).is_some(), "{keys}");
        }
        // Ordinary keys pass under both.
        for keys in [
            "",
            "j{Down}{Enter}",
            "q",
            ":q{Enter}",
            "{Ctrl+C}",
            ":wq",
            ":q!{Enter}",
            "{Esc}:qa!",
            "jj:wq!{Enter}",
            ":x!{Enter}",
            ":w!{Enter}",
            ":e!{Enter}",
            "{Esc}dd",
            ":te{Enter}",
            ":sort{Enter}",
            ":set number{Enter}",
            ":set nonumber{Enter}",
            "Note: ship it",
            "see: docs",
            "http://localhost:8080{Enter}",
            "quit{Enter}",
            "/needle{Enter}n",
            ":help shell{Enter}",
            "{Down}{Down}:q{Enter}",
            "j{Up}{Down}{Tab}{Enter}",
            "hello{Tab}world{F2}",
            "{PageDown}gg",
        ] {
            assert_eq!(checked(keys, true), None, "{keys}");
            assert_eq!(checked(keys, false), None, "{keys}");
        }
    }

    /// Where Landlock holds, a product started under the read-only profile
    /// (as plan mode starts it) can't write into the project. Skipped
    /// where this kernel can't enforce Landlock.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_product_in_plan_mode_cant_write_into_the_project() {
        use crate::sandbox::SandboxProfile;
        use crate::sandbox::tests::{fixture_scope, outside_scratch};
        let ws = outside_scratch();
        let home = outside_scratch();
        let notes = home.path().join("sessions/project/s1/notes");
        let scope = fixture_scope(SandboxProfile::ReadOnly, home.path());
        if let Err(e) = scope.check(ws.path(), &notes) {
            let message = e.to_string();
            assert!(message.contains("Landlock is unavailable"), "{message}");
            eprintln!("kernel cannot enforce Landlock: {message}");
            return;
        }
        std::fs::write(
            ws.path().join("app.sh"),
            "if touch wrote 2>/dev/null; then echo WROTE; else echo REFUSED; fi; sleep 30\n",
        )
        .unwrap();
        let req = Request::from_args(&json!({"settle_ms": 200, "wait_for": "ED"})).unwrap();
        let cancel = crate::cancel::Cancel::new();
        let root = ws.path().to_path_buf();
        let snap = scope
            .run(ws.path(), &notes, || {
                Ok(view("sh app.sh", &root, &req, &cancel))
            })
            .unwrap()
            .unwrap();
        assert_eq!(snap.lines, vec!["REFUSED"], "{snap:?}");
        assert!(!ws.path().join("wrote").exists());
    }

    /// The view starts without the variables that point at a service of
    /// the user's running outside the sandbox (a speed bump), and the card
    /// and the result say what the sandbox does about such a service: no
    /// Unix socket to reach one, the network still open, and, where the
    /// socket filter can't be put on, that one can still be asked.
    #[cfg(unix)]
    #[test]
    fn the_view_starts_without_the_users_services() {
        let ws = tempfile::tempdir().unwrap();
        let mut given: Vec<(&str, &str)> = SERVICE_ENV.iter().map(|v| (*v, "set")).collect();
        given.push(("RYTER_TEST_KEPT", "kept"));
        let mut script = String::from("for v in");
        for var in SERVICE_ENV {
            script.push(' ');
            script.push_str(var);
        }
        script.push_str(
            "; do eval \"[ -n \\\"\\${$v+x}\\\" ] && echo LEFT $v\"; done; \
             echo \"$RYTER_TEST_KEPT\"; echo DONE; sleep 30\n",
        );
        std::fs::write(ws.path().join("app.sh"), script).unwrap();
        let req = Request::from_args(&json!({"settle_ms": 200, "wait_for": "DONE"})).unwrap();
        let cancel = crate::cancel::Cancel::new();
        let snap = view_with("sh app.sh", ws.path(), &req, &cancel, &given).unwrap();
        assert_eq!(snap.lines, vec!["kept", "DONE"], "{snap:?}");
        for service in ["systemd --user", "tmux", "Docker"] {
            assert!(CARD_NOTE.contains(service), "{service}");
            assert!(Hold::ReadOnly.words().contains(service), "{service}");
            assert!(Hold::ReadOnlyFiles.words().contains(service), "{service}");
        }
        for said in [CARD_NOTE, Hold::ReadOnly.words()] {
            assert!(said.contains("open a Unix socket"), "{said}");
            assert!(said.contains("tcp://"), "{said}");
        }
        assert!(
            Hold::ReadOnlyFiles
                .words()
                .contains("can't shut its Unix sockets")
        );
    }

    #[test]
    fn keys_read_text_keys_and_waits() {
        let steps = parse_keys("ab{Enter}{ctrl+c}{wait 200}{{x}{Down}{F5}").unwrap();
        assert_eq!(
            steps,
            vec![
                Step::Text("ab".into()),
                Step::Key(Key::Enter),
                Step::Key(Key::Ctrl(3)),
                Step::Wait(Duration::from_millis(200)),
                Step::Text("{x}".into()),
                Step::Key(Key::Down),
                Step::Key(Key::F(5)),
            ]
        );
        assert_eq!(Key::Down.bytes(false), b"\x1b[B");
        assert_eq!(Key::Down.bytes(true), b"\x1bOB");
        assert_eq!(Key::F(5).bytes(false), b"\x1b[15~");
        assert!(parse_keys("{Hyper}").unwrap_err().contains("not a key"));
        assert!(parse_keys("{Enter").unwrap_err().contains("not closed"));
        assert!(parse_keys("{wait 99999}").unwrap_err().contains("at most"));
    }

    #[test]
    fn a_call_names_no_command() {
        let err = Request::from_args(&json!({"command": "rm -rf /"})).unwrap_err();
        assert!(err.contains("takes no command"), "{err}");
        let r = Request::from_args(&json!({"cols": 1000, "rows": 1})).unwrap();
        assert_eq!((r.cols, r.rows), (300, 5));
        // The widest screen gets the rows that fit the result, no more.
        let r = Request::from_args(&json!({"cols": 300, "rows": 100})).unwrap();
        assert_eq!((r.cols, r.rows), (300, 26));
        assert!(u32::from(r.cols) * u32::from(r.rows) <= MAX_CELLS);
        let r = Request::from_args(&json!({"cols": 80, "rows": 100})).unwrap();
        assert_eq!((r.cols, r.rows), (80, 100));
        assert_eq!(size_words(&json!({})), "screen 80×24");
        assert_eq!(
            size_words(&json!({"cols": 100, "rows": 30})),
            "screen 100×30"
        );
    }

    /// A product that draws a coloured screen and answers a key: read
    /// back as the exact text a person would see.
    #[test]
    fn a_fake_product_is_read_back_exactly() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("app.sh"),
            r#"printf '\033[2J\033[H\033[1;31mTodo\033[0m list\r\n'
printf '\033[3;5H\033[44m[ ] milk \033[0m'
stty -echo
read k
printf '\033[5;1Hpressed %s' "$k"
sleep 30
"#,
        )
        .unwrap();
        let req =
            Request::from_args(&json!({"keys": "x{Enter}", "settle_ms": 300, "wait_for": "milk"}))
                .unwrap();
        let cancel = crate::cancel::Cancel::new();
        let snap = view("sh app.sh", dir.path(), &req, &cancel).unwrap();
        assert_eq!(
            snap.lines,
            vec!["Todo list", "", "    [ ] milk", "", "pressed x"],
            "{snap:?}"
        );
        assert_eq!(snap.ended, Ended::Settled);
        assert!(snap.keys_sent);
        let text = snap.text("sh app.sh", &req);
        assert!(text.starts_with("Screen 80×24 of `sh app.sh`, after the keys `x{Enter}`.\n"));
        assert_eq!(
            screen_of(&text).unwrap(),
            "Todo list\n\n    [ ] milk\n\npressed x"
        );
        assert_eq!(result_note(&text).as_deref(), Some("settled"));
    }

    /// A program that never settles is read when the time runs out, and
    /// it and what it started in the background are stopped.
    #[test]
    fn the_time_running_out_stops_the_whole_group() {
        use rustix::process::{Pid, test_kill_process};
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("app.sh"),
            "sleep 300 &\necho $! > bg.pid\nn=0; while :; do n=$((n+1)); printf 'tick %s\\r' $n; sleep 0.05; done\n",
        )
        .unwrap();
        let req = Request::from_args(&json!({"timeout_secs": 1, "settle_ms": 500})).unwrap();
        let cancel = crate::cancel::Cancel::new();
        let began = Instant::now();
        let snap = view("sh app.sh", dir.path(), &req, &cancel).unwrap();
        assert!(began.elapsed() < Duration::from_secs(8));
        assert_eq!(snap.ended, Ended::TimedOut);
        assert!(snap.lines[0].starts_with("tick "), "{snap:?}");
        let text = snap.text("sh app.sh", &req);
        assert_eq!(result_note(&text).as_deref(), Some("still changing"));
        let bg: i32 = std::fs::read_to_string(dir.path().join("bg.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let pid = Pid::from_raw(bg).unwrap();
        let gone = (0..100).any(|_| {
            let dead = test_kill_process(pid).is_err();
            if !dead {
                std::thread::sleep(Duration::from_millis(20));
            }
            dead
        });
        assert!(gone, "the background sleep {bg} outlived the view");
    }

    /// A program that asks its terminal where the cursor is, or what it
    /// is, gets the answer a real terminal gives.
    #[test]
    fn the_terminal_answers_its_questions() {
        let mut p = vt100::Parser::new_with_callbacks(
            std::num::NonZeroU16::new(24).unwrap(),
            std::num::NonZeroU16::new(80).unwrap(),
            0,
            Replies::default(),
        );
        p.process(b"abc\x1b[6n\x1b[c");
        assert_eq!(p.callbacks().0, b"\x1b[1;4R\x1b[?1;2c");
    }

    /// Text that never shows holds the keys back, and the result says so.
    #[test]
    fn wait_for_that_never_shows_sends_no_keys() {
        let dir = tempfile::TempDir::new().unwrap();
        let req = Request::from_args(&json!({"keys": "q", "wait_for": "Ready", "timeout_secs": 1}))
            .unwrap();
        let cancel = crate::cancel::Cancel::new();
        let snap = view("printf 'Loading'; sleep 30", dir.path(), &req, &cancel).unwrap();
        assert_eq!(snap.lines, vec!["Loading"]);
        assert_eq!(snap.ended, Ended::TimedOut);
        assert_eq!(snap.missed.as_deref(), Some("Ready"));
        let text = snap.text("x", &req);
        assert!(
            text.contains("It never showed `Ready` in the 1s;")
                && text.contains("The keys were not sent."),
            "{text}"
        );
        assert_eq!(result_note(&text).as_deref(), Some("not ready"));
    }

    #[test]
    fn a_program_that_exits_is_read_as_it_left_the_screen() {
        let dir = tempfile::TempDir::new().unwrap();
        let req = Request::from_args(&json!({"keys": "{Enter}"})).unwrap();
        let cancel = crate::cancel::Cancel::new();
        let snap = view("printf 'bye\\n'; exit 3", dir.path(), &req, &cancel).unwrap();
        assert_eq!(snap.lines, vec!["bye"]);
        assert_eq!(snap.ended, Ended::Exited(Some(3)));
        let text = snap.text("x", &req);
        assert_eq!(result_note(&text).as_deref(), Some("exited 3"));
        assert!(text.contains("Not every key was sent"), "{text}");
    }

    /// The largest screen, every cell a three-byte box character, still
    /// comes back whole under the tool result's cap; one past any budget
    /// leaves its last rows out and says so, never cut in the middle.
    #[test]
    fn the_largest_screen_fits_the_result() {
        let req = Request::from_args(&json!({"cols": 300, "rows": 100, "keys": "x"})).unwrap();
        let full = Snapshot {
            cols: req.cols,
            rows: req.rows,
            lines: vec!["│".repeat(usize::from(req.cols)); usize::from(req.rows)],
            cursor: None,
            ended: Ended::Settled,
            keys_sent: true,
            missed: None,
            took: Duration::from_secs(1),
        };
        let text = full.text("sh app.sh", &req);
        assert!(
            text.len() <= crate::tools::MAX_TOOL_OUTPUT_BYTES,
            "{}",
            text.len()
        );
        assert_eq!(
            screen_of(&text).unwrap().lines().count(),
            usize::from(req.rows)
        );
        let huge = Snapshot {
            lines: vec!["│".repeat(300); 100],
            ..full
        };
        let text = huge.text("sh app.sh", &req);
        assert!(
            text.len() <= crate::tools::MAX_TOOL_OUTPUT_BYTES,
            "{}",
            text.len()
        );
        assert!(text.contains("too large to send whole"), "{text}");
        let rows = screen_of(&text).unwrap();
        assert!(rows.lines().all(|l| l == "│".repeat(300)));
        assert_eq!(result_note(&text).as_deref(), Some("settled"));
    }

    /// Keys with a newline in them stay on the header's one line, and the
    /// note beside the row is still found.
    #[test]
    fn keys_with_a_newline_keep_the_note() {
        let req = Request::from_args(&json!({"keys": "milk\n"})).unwrap();
        let snap = Snapshot {
            cols: 80,
            rows: 24,
            lines: vec!["It settled, says the product".into()],
            cursor: Some((1, 1)),
            ended: Ended::TimedOut,
            keys_sent: true,
            missed: None,
            took: Duration::from_secs(1),
        };
        let text = snap.text("sh app.sh", &req);
        assert!(
            text.lines()
                .next()
                .unwrap()
                .ends_with("after the keys `milk\\n`."),
            "{text}"
        );
        assert_eq!(result_note(&text).as_deref(), Some("still changing"));
    }

    /// The time running out partway through the keys is said as such,
    /// not as a screen that settled after them.
    #[test]
    fn the_time_running_out_mid_keys_is_not_settled() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("app.sh"),
            "printf 'ready\\r\\n'; sleep 30\n",
        )
        .unwrap();
        let req = Request::from_args(&json!({
            "keys": "{wait 3000}x", "timeout_secs": 1, "settle_ms": 100
        }))
        .unwrap();
        let snap = view("sh app.sh", dir.path(), &req, &crate::cancel::Cancel::new()).unwrap();
        assert_eq!(snap.ended, Ended::TimedOut);
        assert!(!snap.keys_sent);
        let text = snap.text("sh app.sh", &req);
        assert_eq!(result_note(&text).as_deref(), Some("still changing"));
        assert!(text.contains("Not every key was sent"), "{text}");
    }
}
