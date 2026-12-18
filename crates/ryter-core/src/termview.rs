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
//! and how long to wait. The keys reach the program unjudged, so the user
//! approves the tool once per project before its first run (kept in
//! `~/.ryter/terminal-approved.toml`, outside the project, beside the
//! start command and the sandbox profile it was for), and a key script in
//! the usual shapes of a shell escape (a `!`, `:sh`, `:term`, Ctrl+Z…) is
//! refused before anything starts. That check is not a wall: the sandbox
//! profile is what holds a program that reaches a shell some other way.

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
     the keys are sent unjudged: the usual shell escapes (:!, :sh) are refused, not every way \
     to a shell, so the sandbox is what holds it · /undo can't take back what they do · asked \
     once for this project and this sandbox";

/// What the approval card asks, the same on both screens: the command,
/// and the sandbox it is held to.
pub fn card_summary(command: &str, sandbox: crate::sandbox::SandboxProfile) -> String {
    format!(
        "type keys into `{}` · sandbox: {}",
        one_line(command),
        sandbox_words(sandbox)
    )
}

/// The sandbox a view runs under, in words for the card and the result.
pub fn sandbox_words(sandbox: crate::sandbox::SandboxProfile) -> String {
    use crate::sandbox::SandboxProfile;
    match sandbox {
        SandboxProfile::Off => "off (the program runs with your own access to this machine)".into(),
        p => format!("the `{p}` profile"),
    }
}

/// The result as the model reads it, with the sandbox the run was held to
/// on its second line.
pub fn with_sandbox(text: String, sandbox: crate::sandbox::SandboxProfile) -> String {
    let line = format!("Sandbox: {}.\n", sandbox_words(sandbox));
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

/// One project's yes: the start command and the sandbox profile the card
/// named when the user said it.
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
/// `root`, with this start command, under this sandbox profile. A yes
/// given under one profile is not a yes under another: the card named it.
pub fn approved(
    home: &Path,
    root: &Path,
    command: &str,
    sandbox: crate::sandbox::SandboxProfile,
) -> bool {
    let path = approvals_path(home);
    let key = crate::run::key(root);
    let want = Approval {
        command: command.to_string(),
        sandbox: sandbox.as_str().to_string(),
    };
    crate::outside::run(move || {
        approvals_here(&path)
            .ok()
            .and_then(|all| all.get(&key).cloned())
            .is_some_and(|a| a == want)
    })
}

/// Record that the user approved `view_terminal_app` for the project at
/// `root`, with this start command, under this sandbox profile.
pub fn approve(
    home: &Path,
    root: &Path,
    command: &str,
    sandbox: crate::sandbox::SandboxProfile,
) -> crate::error::Result<()> {
    let path = approvals_path(home);
    let key = crate::run::key(root);
    let yes = Approval {
        command: command.to_string(),
        sandbox: sandbox.as_str().to_string(),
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

/// The ex commands a `!` may follow as a force (`:q!`, `:w!`), when
/// nothing comes after it but Enter or the end.
const FORCES: &[&str] = &[
    "q", "qa", "qall", "quit", "quita", "quitall", "wq", "wqa", "wqall", "x", "xa", "xall", "xit",
    "exi", "exit", "w", "write", "e", "edit",
];

/// Ex commands that reach a shell, run code, or run commands from a file
/// or another program: each as its full name and the shortest form vim
/// takes, so `:sh`, `:she`, `:shel` and `:shell` are all `shell`, and a
/// longer word (`:shx`, `:sort`) is not.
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
    // expression or a key runs: refused whole, since a mapping can spell its
    // command with `<Left>` and `<End>`, and `:let` can build one from parts.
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
    ("abbreviate", "ab"),
    ("iabbrev", "ia"),
    ("cabbrev", "ca"),
    ("noreabbrev", "norea"),
    ("inoreabbrev", "inorea"),
    ("cnoreabbrev", "cnorea"),
    ("menu", "me"),
    ("noremenu", "noreme"),
    ("amenu", "am"),
    ("anoremenu", "an"),
    ("nmenu", "nme"),
    ("nnoremenu", "nnoreme"),
    ("imenu", "ime"),
    ("inoremenu", "inoreme"),
    ("cmenu", "cme"),
    ("cnoremenu", "cnoreme"),
    ("vmenu", "vme"),
    ("vnoremenu", "vnoreme"),
];

/// Ex commands whose rest is another command, judged in turn:
/// `:silent sh`, `:windo sh`.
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
    // Calls by name, and evaluation of a string: `call('system', …)`,
    // `function('system')(…)`, `eval('sys'.'tem(…)')`.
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

/// Ex commands that set options: an option's value may name a program or
/// an expression (`keywordprg` for `K`, `equalprg` for `=`, `formatprg` for
/// `gq`, `foldexpr`…), so only a plain switch (`:set nu`) passes.
const EX_SET: &[(&str, &str)] = &[("set", "se"), ("setlocal", "setl"), ("setglobal", "setg")];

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
/// line range, and what follows it.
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
        return after.contains(['=', ':']);
    }
    if names(EX_HOLDING, &word) {
        // Every word of the rest, and the one after a `Q`, as a command's
        // name: the rest's commands sit after a pattern.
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
                let word_start = i == 0 || !b[i - 1].is_ascii_alphanumeric();
                let word_end =
                    end == b.len() || !(b[end].is_ascii_alphanumeric() || b[end] == b'_');
                let quoted = i > 0 && matches!(b[i - 1], b'\'' | b'"');
                word_start && word_end && (quoted || low[end..].trim_start().starts_with('('))
            })
        })
}

/// Whether `line` (lowercase) holds a `!` other than the force of `:q!`,
/// `:wq!`, `:w!` and their kin at its end.
fn bangs(line: &str) -> bool {
    line.char_indices().any(|(i, c)| {
        if c != '!' {
            return false;
        }
        let before = &line[..i];
        let at_end = i + 1 == line.len();
        let forced = before.rfind(':').is_some_and(|c| {
            let word = before[c + 1..].trim_start();
            FORCES.contains(&word)
        });
        !(at_end && forced)
    })
}

/// Whether `text` writes Ctrl+Z out as `c-z` or `^z` (lowercase), as a
/// token of its own: not inside a word (`arc-z`).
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

/// What a refused key script holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Suspend,
    Bang,
    Ex,
    Code,
    /// A key that edits a command line in a way the check can't follow.
    Unread,
    /// A way to run keys or commands kept elsewhere: a register (`@`), the
    /// command-line window (`q:`), the expression register (`"=`, Ctrl+R).
    Register,
    /// A `|` outside a vim command line: a pager's pipe to a shell.
    Pipe,
}

/// One thing typed: a character, a key, or an escape sequence written out
/// as text (`\x1b[D`), which a program may read as a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ev {
    Char(char),
    Key(Key),
    Sequence,
}

fn events(steps: &[Step]) -> Vec<Ev> {
    let mut out = Vec::new();
    for s in steps {
        match s {
            Step::Text(t) => {
                let mut chars = t.chars().peekable();
                while let Some(c) = chars.next() {
                    out.push(match c {
                        '\r' | '\n' => Ev::Key(Key::Enter),
                        '\x1b' if matches!(chars.peek(), Some('[' | 'O')) => Ev::Sequence,
                        '\x1b' => Ev::Key(Key::Esc),
                        '\x7f' => Ev::Key(Key::Backspace),
                        '\t' => Ev::Key(Key::Tab),
                        c if (c as u32) < 0x20 => Ev::Key(Key::Ctrl(c as u8)),
                        c => Ev::Char(c),
                    });
                }
            }
            Step::Key(k) => out.push(Ev::Key(*k)),
            Step::Wait(_) => {}
        }
    }
    out
}

/// What a line editor does with a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Left,
    Right,
    Home,
    End,
    /// Backspace: the character before the cursor.
    Back,
    /// Delete: the character under the cursor.
    Forward,
    /// Ctrl+W: the word before the cursor.
    Word,
    /// Ctrl+U: all before the cursor.
    KillBefore,
    /// Ctrl+K: all from the cursor.
    KillAfter,
    /// Enter, Esc, Ctrl+C: the line ends.
    Finish,
    /// A key the model doesn't follow: history, completion, and the rest.
    Unknown,
}

/// Which line editor a command line is read as. Both are read, and the
/// script is refused if either refuses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keymap {
    /// Vim's: `:` and `Q` open a prompt, which Home and Ctrl+U don't
    /// reach; Ctrl+B and Ctrl+E go to its ends.
    Vim,
    /// Readline's (a shell's, a REPL's): Ctrl+A/E/B/F move, Ctrl+K and
    /// Ctrl+D delete.
    Readline,
}

fn act(map: Keymap, key: Key, empty: bool) -> Act {
    match key {
        Key::Enter | Key::Esc => Act::Finish,
        // CR, LF, Ctrl+C, Ctrl+Z (refused on its own).
        Key::Ctrl(0x0d | 0x0a | 0x03 | 0x1a) => Act::Finish,
        Key::Left => Act::Left,
        Key::Right => Act::Right,
        Key::Home => Act::Home,
        Key::End => Act::End,
        Key::Backspace | Key::Ctrl(0x08) => Act::Back,
        Key::Delete => Act::Forward,
        Key::Ctrl(0x17) => Act::Word,
        Key::Ctrl(0x15) => Act::KillBefore,
        Key::Ctrl(0x05) => Act::End,
        Key::Ctrl(b) => match (map, b) {
            (Keymap::Vim, 0x02) => Act::Home,
            (Keymap::Readline, 0x01) => Act::Home,
            (Keymap::Readline, 0x02) => Act::Left,
            (Keymap::Readline, 0x06) => Act::Right,
            (Keymap::Readline, 0x0b) => Act::KillAfter,
            (Keymap::Readline, 0x04) if empty => Act::Finish,
            (Keymap::Readline, 0x04) => Act::Forward,
            _ => Act::Unknown,
        },
        Key::Up | Key::Down | Key::Tab | Key::BackTab | Key::PageUp | Key::PageDown | Key::F(_) => {
            Act::Unknown
        }
    }
}

/// A line's prompt, as vim reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prompt {
    None,
    /// `:` opened a command line, wherever in a line it was typed.
    Colon,
    /// Ex mode, after `Q` or `gQ`: every line after is a command too.
    Ex,
}

/// Characters that, typed anywhere before a readline key that rearranges
/// text (history, completion, Ctrl+T, Ctrl+Y, Meta keys), could have been
/// put together into a call the check never sees.
const CALL_MARKS: &[char] = &['(', ')', '\'', '"', '`', ';'];

/// A line as one keymap's editor holds it.
struct Line {
    map: Keymap,
    prompt: Prompt,
    buf: Vec<char>,
    cur: usize,
    /// Ex mode was entered: each new line is a command.
    ex_mode: bool,
    /// The line is, or was, a command line (or held a `!`).
    command: bool,
    /// Readline: a key the model doesn't follow touched this line.
    scrambled: bool,
    /// Readline: one of [`CALL_MARKS`] was typed at some point, in any line
    /// (history and the kill ring carry text across lines).
    marked: bool,
}

impl Line {
    fn new(map: Keymap) -> Self {
        Self {
            map,
            prompt: Prompt::None,
            buf: Vec::new(),
            cur: 0,
            ex_mode: false,
            command: false,
            scrambled: false,
            marked: false,
        }
    }

    fn text(&self) -> String {
        self.buf.iter().collect()
    }

    fn is_command(&self) -> bool {
        let text = self.text();
        let t = text.trim_start();
        let opened = match self.prompt {
            Prompt::Colon | Prompt::Ex => true,
            Prompt::None => {
                self.map == Keymap::Readline
                    && (t.starts_with(':') || t.starts_with('Q') || t.starts_with("gQ"))
            }
        };
        opened || text.contains('!')
    }

    fn judge(&self, fuel: &mut Fuel) -> Option<Shape> {
        if self.scrambled && self.marked {
            return Some(Shape::Unread);
        }
        let text = self.text();
        let low = text.to_ascii_lowercase();
        let whole = match self.prompt {
            Prompt::None => low,
            _ => format!(":{low}"),
        };
        if bangs(&whole) {
            return Some(Shape::Bang);
        }
        let ex = match self.prompt {
            Prompt::None => line_runs_code(&text, fuel),
            Prompt::Colon | Prompt::Ex => ex_runs_code(&text, fuel),
        };
        if ex {
            return Some(Shape::Ex);
        }
        calls_code(&text).then_some(Shape::Code)
    }

    /// The line ends: judged, then a new one begins.
    fn finish(&mut self, fuel: &mut Fuel) -> Option<Shape> {
        let found = self.judge(fuel);
        if self.map == Keymap::Readline {
            let text = self.text();
            let t = text.trim_start();
            if t.starts_with('Q') || t.starts_with("gQ") {
                self.ex_mode = true;
            }
        }
        self.buf.clear();
        self.cur = 0;
        self.command = false;
        self.scrambled = false;
        self.prompt = if self.ex_mode {
            Prompt::Ex
        } else {
            Prompt::None
        };
        if self.prompt == Prompt::Ex {
            self.command = true;
        }
        found
    }

    /// A readline key the model doesn't follow: refused on a command line,
    /// otherwise the line is held as scrambled.
    fn scramble(&mut self) -> Result<(), Shape> {
        if self.command || self.is_command() {
            return Err(Shape::Unread);
        }
        self.scrambled = true;
        Ok(())
    }

    /// Type `c`. `Err` refuses the script.
    fn insert(&mut self, c: char) -> Result<(), Shape> {
        if CALL_MARKS.contains(&c) {
            self.marked = true;
        }
        if self.map == Keymap::Vim && self.prompt == Prompt::None {
            match c {
                // A `:` opens a command line wherever it's typed (`x: sh`
                // runs `:sh` after `x`), and `Q` (or `gQ`) Ex mode.
                ':' => {
                    self.prompt = Prompt::Colon;
                    self.buf.clear();
                    self.cur = 0;
                    return Ok(());
                }
                'Q' => {
                    self.prompt = Prompt::Ex;
                    self.ex_mode = true;
                    self.buf.clear();
                    self.cur = 0;
                    return Ok(());
                }
                // less's `|` pipes to a shell command.
                '|' => return Err(Shape::Pipe),
                _ => {}
            }
        }
        self.buf.insert(self.cur, c);
        self.cur += 1;
        Ok(())
    }

    /// Ctrl+W: the spaces before the cursor, then a word (vim: letters and
    /// digits, or a run of other marks; readline: up to a space).
    fn delete_word(&mut self) {
        let mut start = self.cur;
        while start > 0 && self.buf[start - 1].is_whitespace() {
            start -= 1;
        }
        let keyword = |c: char| c.is_alphanumeric() || c == '_';
        if start > 0 {
            let first = self.buf[start - 1];
            while start > 0 {
                let c = self.buf[start - 1];
                let same = match self.map {
                    Keymap::Vim if keyword(first) => keyword(c),
                    Keymap::Vim => !keyword(c) && !c.is_whitespace(),
                    Keymap::Readline => !c.is_whitespace(),
                };
                if !same {
                    break;
                }
                start -= 1;
            }
        }
        self.buf.drain(start..self.cur);
        self.cur = start;
    }

    /// Apply a key. `Err` refuses the script; `Ok(true)` when the line's
    /// text changed other than by typing at its end, so the state is
    /// judged now.
    fn key(&mut self, key: Key, fuel: &mut Fuel) -> Result<bool, Shape> {
        let a = act(self.map, key, self.buf.is_empty());
        let len = self.buf.len();
        match a {
            Act::Finish => return self.finish(fuel).map_or(Ok(false), Err),
            Act::Unknown if self.map == Keymap::Readline => self.scramble()?,
            Act::Unknown if self.command || self.is_command() => return Err(Shape::Unread),
            Act::Unknown => return self.finish(fuel).map_or(Ok(false), Err),
            Act::Left => self.cur = self.cur.saturating_sub(1),
            Act::Right => self.cur = (self.cur + 1).min(len),
            Act::Home => self.cur = 0,
            Act::End => self.cur = len,
            Act::Back if self.buf.is_empty() => {
                // Vim leaves a `:` line emptied; Ex mode and the rest stay.
                if self.prompt == Prompt::Colon {
                    return self.finish(fuel).map_or(Ok(false), Err);
                }
            }
            Act::Back => {
                if self.cur > 0 {
                    self.cur -= 1;
                    self.buf.remove(self.cur);
                }
            }
            Act::Forward => {
                if self.cur < len {
                    self.buf.remove(self.cur);
                } else if self.map == Keymap::Vim && self.cur > 0 {
                    // Vim's Delete at the end takes the one before.
                    self.cur -= 1;
                    self.buf.remove(self.cur);
                }
            }
            Act::Word => self.delete_word(),
            Act::KillBefore => {
                self.buf.drain(..self.cur);
                self.cur = 0;
            }
            Act::KillAfter => self.buf.truncate(self.cur),
        }
        Ok(true)
    }
}

/// Read the script as one keymap's line editor would, judging each line
/// as it ends and each state an edit leaves.
fn read_as(map: Keymap, evs: &[Ev], fuel: &mut Fuel) -> Option<Shape> {
    let mut line = Line::new(map);
    let mut i = 0;
    while i < evs.len() {
        let ev = evs[i];
        i += 1;
        let step = match ev {
            Ev::Char(c) => {
                let at_end = line.cur == line.buf.len();
                line.insert(c).map(|()| !at_end)
            }
            // Readline reads Esc and the character after it as one Meta key
            // (Meta-b moves back a word, Meta-t swaps two): not followed.
            // Before a `:` it is vim's Esc, which ends the line.
            Ev::Key(Key::Esc)
                if map == Keymap::Readline
                    && matches!(evs.get(i), Some(Ev::Char(c)) if *c != ':') =>
            {
                i += 1;
                line.scramble().map(|()| true)
            }
            Ev::Key(k) => line.key(k, fuel),
            Ev::Sequence if line.command || line.is_command() => Err(Shape::Unread),
            Ev::Sequence if map == Keymap::Readline => line.scramble().map(|()| true),
            Ev::Sequence => line.finish(fuel).map_or(Ok(false), Err),
        };
        let judge_now = match step {
            Ok(edited) => edited,
            Err(shape) => return Some(shape),
        };
        if line.is_command() {
            line.command = true;
        }
        if judge_now || (line.scrambled && line.marked) {
            if let Some(shape) = line.judge(fuel) {
                return Some(shape);
            }
        }
    }
    line.judge(fuel)
}

/// Whether the script runs keys or commands kept elsewhere, or evaluates
/// an expression from a key: `@` (a register's keys, `:@`), `q:` (the
/// command-line window, whose lines run as commands), `"=` and Ctrl+R
/// (the expression register, in normal mode, insert mode and a command
/// line).
fn uses_register(evs: &[Ev]) -> bool {
    evs.iter()
        .any(|e| matches!(e, Ev::Char('@') | Ev::Key(Key::Ctrl(0x12))))
        || evs.windows(2).any(|w| {
            matches!(
                w,
                [Ev::Char('q'), Ev::Char(':')] | [Ev::Char('"'), Ev::Char('=')]
            )
        })
}

/// Whether the script holds a backtick (vim expands `` `cmd` `` in a file
/// name through a shell; irb, perl and shells run it) or vim's `\=` (an
/// expression in `:s`'s replacement).
fn evaluates(evs: &[Ev]) -> bool {
    evs.contains(&Ev::Char('`'))
        || evs
            .windows(2)
            .any(|w| matches!(w, [Ev::Char('\\'), Ev::Char('=')]))
}

/// Why a key script is refused as a shell escape, or `None`.
///
/// The keys are read as a line editor would hold them, twice: as vim's
/// command line (`:` and `Q`/`gQ` open a prompt, wherever in a line they
/// are typed) and as readline's (a shell's, a REPL's), so `:h{Left}s` is
/// read as `:sh`. Enter, a typed CR or LF, Esc and Ctrl+C end a line;
/// waits are left out. Each line is judged as it ends, and each state an
/// edit (a move, a delete) leaves. Within a command line (one opened by
/// `:`, a line in Ex mode, or one holding a `!`), a key the editor model
/// can't follow (history, `{Tab}` completion, function keys…) refuses the
/// script. In readline, such a key (or a Meta key, Ctrl+T, Ctrl+Y) on any
/// line refuses it once a `(`, a quote or a `;` has been typed anywhere,
/// since history, completion and the kill ring can put a call together.
/// The plain concatenation of the typed text is judged as well.
///
/// Refused: a `!` anywhere but the force of `:q!`, `:wq!`, `:w!` and their
/// kin at a line's end (a pager's or a REPL's shell, vim's `:!`, `:r !`,
/// `:w !`, `!!` filters); a `|` outside a vim command line (less's pipe);
/// an ex command that runs a shell or code, or keeps one to run later
/// ([`EX_CODE`], word by word, with vim's short forms, after any range:
/// `:sh`, `:.+0lua`, `:/x/ter`, `:let`, `:map`, `:au`…), alone, after `|`,
/// behind a modifier (`:silent`, `:windo`…), in `:norm`'s keys, or anywhere
/// in a `:g`; nvim's `:=`; `:set` with a value (an option may name a
/// program); `@`, `q:`, `"=` and Ctrl+R (registers and expressions); a
/// backtick and `\=`; a call of `system(` and its kin, by name in quotes
/// too (`call('system', …)`); and Ctrl+Z (suspend), as `{Ctrl+Z}`, the
/// byte, or `C-z`/`^Z` standing alone.
///
/// This catches the usual shapes, not every way a program offers to a
/// shell (a REPL's language, a file manager's own command line); the
/// sandbox profile is what holds a program that finds one.
pub fn shell_escape(steps: &[Step]) -> Option<String> {
    let evs = events(steps);
    let flat: String = evs
        .iter()
        .filter_map(|e| match e {
            Ev::Char(c) => Some(*c),
            _ => None,
        })
        .collect();
    let texts: String = evs
        .iter()
        .map(|e| match e {
            Ev::Char(c) => c.to_ascii_lowercase(),
            _ => '\n',
        })
        .collect();
    let mut fuel = Fuel(100_000);
    let shape = if evs.contains(&Ev::Key(Key::Ctrl(0x1a)))
        || suspend_spelled(&texts)
        || suspend_spelled(&flat.to_ascii_lowercase())
    {
        Some(Shape::Suspend)
    } else if uses_register(&evs) {
        Some(Shape::Register)
    } else if evaluates(&evs) {
        Some(Shape::Code)
    } else {
        read_as(Keymap::Vim, &evs, &mut fuel)
            .or_else(|| read_as(Keymap::Readline, &evs, &mut fuel))
            .or_else(|| line_runs_code(&flat, &mut fuel).then_some(Shape::Ex))
            .or_else(|| calls_code(&flat).then_some(Shape::Code))
    };
    shape.map(refusal)
}

fn refusal(shape: Shape) -> String {
    const LOOK: &str = "Send only keys that look: move, open, switch, quit (`:q!` is fine).";
    match shape {
        Shape::Bang => format!(
            "refused: an exclamation mark can't be typed by view_terminal_app; it is a shell \
             escape in pagers and REPLs (and vim's `:!`), so nothing ran. Only the force at the \
             end of `:q!`, `:wq!`, `:w!` and their kin goes through. {LOOK}"
        ),
        Shape::Pipe => format!(
            "refused: a `|` can't be typed by view_terminal_app outside a vim command line; it \
             is a shell escape in pagers (less's `|` pipes to a shell command), so nothing ran. \
             {LOOK}"
        ),
        Shape::Unread => format!(
            "refused: keys that edit a command line can't be checked for a shell escape \
             ({{Up}}/{{Down}} history, {{Tab}} completion, Ctrl+V, function keys…, and in a \
             REPL, those or Ctrl+T, Ctrl+Y or a Meta key once a `(`, a quote or a `;` was \
             typed), and view_terminal_app sends keys unjudged, so nothing ran. Type a command \
             line out whole; {{Left}}, {{Right}}, {{Home}}, {{End}}, {{Backspace}} and \
             {{Delete}} are read. {LOOK}"
        ),
        Shape::Suspend | Shape::Ex | Shape::Code | Shape::Register => {
            let what = match shape {
                Shape::Suspend => "Ctrl+Z (suspend)",
                Shape::Ex => {
                    "an ex command that runs a shell or code or keeps one to run later (`:sh`, \
                     `:term`, `:so`, `:make`, `:exe`, `:call`, `:py`, `:lua`, `:let`, `:map`, \
                     `:au`, `:set` with a value…, also after a range or `|`, or inside `:norm`, \
                     `:windo`, `:g`)"
                }
                Shape::Register => {
                    "a register or an expression typed as keys (`@`, `q:`, `\"=`, Ctrl+R), \
                     which runs keys or commands the check can't see"
                }
                _ => {
                    "a call that runs a shell or code (`system(`, `execute(`, `call('system'`, \
                     `eval(`, `popen(`…, a backtick or `\\=`)"
                }
            };
            format!(
                "refused: these keys hold {what}, the shape of a shell escape, and \
                 view_terminal_app sends keys unjudged, so nothing ran. {LOOK}"
            )
        }
    }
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
/// terminal of the asked size, and read its screen.
#[cfg(unix)]
pub fn view(
    command: &str,
    root: &std::path::Path,
    req: &Request,
    cancel: &crate::cancel::Cancel,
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
    for var in crate::tools::shell::removed_env() {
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

    /// A key script shaped like a shell escape is refused before anything
    /// runs; keys that only look go through.
    #[test]
    fn shell_escapes_in_the_keys_are_refused() {
        for keys in [
            ":!sh{Enter}",
            "{Esc}:!rm -rf .{Enter}",
            ":{wait 100}!id{Enter}",
            ":SH{Enter}",
            ":shell{Enter}",
            ":term{Enter}",
            "!ls{Enter}",
            "  !ls",
            "{Ctrl+Z}",
            "{ctrl-z}",
            "C-z",
            "^Z",
            "a\u{1a}",
            // The adversarial check's spellings.
            ": !id{Enter}",
            ":r !id{Enter}",
            ":w !sh{Enter}",
            ":silent !id{Enter}",
            ":exe '!id'{Enter}",
            ":execute \"norm j\"{Enter}",
            ":call system('id'){Enter}",
            "Q!sh{Enter}",
            "Qsh{Enter}",
            "gQ{wait 100}shell{Enter}",
            "j!sh{Enter}",
            "x{Backspace}!sh{Enter}",
            "j!!sh{Enter}",
            "q\r!sh\r",
            "a!b",
            ": sh{Enter}",
            ":  term{Enter}",
            ":silent sh{Enter}",
            ":vert ter{Enter}",
            ":1,2py3 import os{Enter}",
            ":lua os.execute('id'){Enter}",
            ":q! sh{Enter}",
            ":q!sh{Enter}",
            ":%!sort{Enter}",
            "i=system(\"id\"){Esc}",
            // Edit keys inside a command line are followed, not read as
            // line breaks.
            ":h{Left}s{Enter}",
            ":te{Left}{Left}rm{Enter}",
            ":shx{Backspace}{Enter}",
            ":xsh{Home}{Delete}{Enter}",
            ":sh{Home}{Delete}{Delete}{End}sh{Enter}",
            ":{Home}sh{Enter}",
            ":foo sh{Ctrl+W}{Ctrl+U}sh{Enter}",
            ":foo{Ctrl+U}sh{Enter}",
            ":s{Ctrl+B}{End}h{Enter}",
            ":xh{Left}{Ctrl+H}s{Enter}",
            "jj:{Home}sh{Enter}",
            "x:sh{Enter}",
            ":h\x1b[Ds{Enter}",
            // Keys the model can't follow, inside a command line.
            ":{Up}{Enter}",
            ":s{Tab}{Enter}",
            ":{Ctrl+R}a{Enter}",
            ":{Ctrl+V}x{Enter}",
            ":{F1}",
            "Q{Down}{Enter}",
            "Q{Enter}{Up}{Enter}",
            "x:{Up}{Enter}",
            // Ex mode stays on for the lines after it.
            "Q{Enter}sh{Enter}",
            // Chaining and commands that hold commands.
            ":au VimLeave * sh{Enter}",
            ":autocmd BufEnter * silent! sh{Enter}",
            ":let x=1|sh{Enter}",
            ":p|sh{Enter}",
            ":echo 1 | terminal{Enter}",
            ":so evil.vim{Enter}",
            ":source evil.vim{Enter}",
            ":ru evil.vim{Enter}",
            ":make{Enter}",
            ":mak{Enter}",
            ":norm :sh{Enter}",
            ":normal Qsh{Enter}",
            ":windo sh{Enter}",
            ":bufdo terminal{Enter}",
            ":keepjumps sh{Enter}",
            ":verbose sh{Enter}",
            ":nnoremap x :sh<CR>{Enter}",
            ":map x :shell<CR>{Enter}",
            ":imap x <C-O>:py3 1<CR>{Enter}",
            ":command X sh{Enter}",
            ":g/x/sh{Enter}",
            ":let x = execute('sh'){Enter}",
            ":she{Enter}",
            ":shel{Enter}",
            ":pyth import os{Enter}",
            ":python3 import os{Enter}",
            ":pyx 1{Enter}",
            ":st{Enter}",
            "os.system ('id'){Enter}",
            // The second adversarial check's: registers, the command-line
            // window and :let building a command.
            "iter touch m6{Esc}I:{Esc}\"ayy@a",
            "q:iter touch m7{Enter}",
            ":let @a=':te'.'r touch m12'.nr2char(13){Enter}@a",
            ":let x=1{Enter}",
            "qaq@a",
            ":@a{Enter}",
            ":*{Enter}",
            // A `:` or `Q` mid-line, a space after it.
            "ix{Esc}x: ter touch m9{Enter}",
            "jgQ ter touch m8{Enter}",
            "jQ sh{Enter}",
            "Note: ship it{Tab}next",
            // Ranges that hide the command word.
            ":.+0lua io.popen('touch m1'){Enter}",
            ":.+0ter{Enter}",
            ":/x/ter{Enter}",
            ":?x?ter{Enter}",
            ":'ater{Enter}",
            ":'<,'>py3 1{Enter}",
            ":\\/ter{Enter}",
            ":-1sh{Enter}",
            // Calls by indirection, and the places that evaluate.
            ":echo call('system',['touch m2']){Enter}",
            "i{Ctrl+R}=call('system',['touch m13']){Enter}{Esc}",
            ":echo win_execute(win_getid(),'sh'){Enter}",
            ":echo eval('sys'.'tem(\"id\")'){Enter}",
            ":echo function(\"system\")('id'){Enter}",
            ":s/x/\\=call('system',['id'])/{Enter}",
            "\"=call('system',['id']){Enter}p",
            "{Ctrl+R}",
            // Backticks, nvim's :=, options that name a program, mappings.
            ":e `touch m3`{Enter}",
            ":=io.popen('touch m4'):read('a'){Enter}",
            "im5{Esc}:set kp=touch{Enter}K",
            "iecho hi > m14{Esc}:set ep=sh{Enter}gg=G",
            ":setl fp=sh{Enter}",
            ":se formatprg:sh{Enter}",
            ":nn x :r<Left>te<End> touch m15<CR>{Enter}x",
            ":inoreabbrev x y{Enter}",
            // Readline keys that put a call together.
            "import os{Enter}os.syste{Tab}'touch m11'){Enter}",
            "import os{Enter}('touch m16'){Ctrl+U}os.system{Ctrl+Y}{Enter}",
            "import os{Enter}os.sysetm('touch m17'){Left}{Left}{Left}{Left}{Left}{Left}{Left}{Left}{Left}{Left}{Left}{Left}{Left}{Left}{Left}{Ctrl+T}{Enter}",
            "import os{Enter}os.ystem('id')\x1bb\x1bbs{Enter}",
            "print('a'){Enter}{Up}{Enter}",
            "os.ystem('id')\x1b[D{Enter}",
            "__import__('os').popen('touch m18').read(){Enter}",
            "require('child_process').execSync('id'){Enter}",
            "import subprocess{Enter}",
            "`id`{Enter}",
            // A pager's pipe.
            "|.touch m10{Enter}",
            "G|$cat{Enter}",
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
            "http://localhost:8080{Enter}",
            "quit{Enter}",
            ":set number{Enter}",
            // A `:` mid-line is read as a command line; prose with no
            // command word after it passes.
            "Note: ship it",
            "see: docs",
            "TODO: later",
            // Command words are whole words.
            ":sort{Enter}",
            ":shx",
            ":settings{Enter}",
            ":pedit x{Enter}",
            ":help shell{Enter}",
            "arc-z",
            "abc^zed",
            "mysystem(1)",
            // Edits in a command line are followed.
            ":wq{Left}{Right}{Enter}",
            ":sx{Backspace}et nu{Enter}",
            ":wq{Home}{Right}{Right}{Right}!{Enter}",
            ":qa{Home}{Delete}{Enter}",
            // Outside a command line a key the model doesn't follow ends
            // the line, as before.
            "j{Up}{Down}{Tab}{Enter}",
            "hello{Tab}world{F2}",
            "John{Tab}Smith{Tab}{Enter}",
            "src/main.rs{Tab}{Enter}",
            "print(1){Enter}",
            "ifoo('a'){Esc}:wq{Enter}",
            // Ranges and plain switches.
            ":/foo{Enter}",
            ":.,$s/a/b/g{Enter}",
            ":'a{Enter}",
            ":set nowrap{Enter}",
            ":echo 'callback'{Enter}",
            ":set list|set nu{Enter}",
        ] {
            assert!(
                Request::from_args(&json!({ "keys": keys })).is_ok(),
                "{keys}"
            );
        }
    }

    /// Each refusal says what it refused, in words the model can act on;
    /// a script built to nest deep is refused, and quickly.
    #[test]
    fn a_refusal_says_why() {
        let why = |keys: &str| Request::from_args(&json!({ "keys": keys })).unwrap_err();
        assert!(
            why("!ls").contains(
                "an exclamation mark can't be typed by view_terminal_app; it is a shell escape \
                 in pagers and REPLs"
            ),
            "{}",
            why("!ls")
        );
        assert!(
            why(":{Up}{Enter}")
                .starts_with("refused: keys that edit a command line can't be checked"),
            "{}",
            why(":{Up}{Enter}")
        );
        assert!(why(":sh{Enter}").contains("an ex command that runs a shell or code"));
        assert!(why("{Ctrl+Z}").contains("Ctrl+Z (suspend)"));
        assert!(why("system('id')").contains("`system(`"));
        assert!(why("q:").contains("a register or an expression typed as keys"));
        assert!(why("|x").contains("is a shell escape in pagers"));
        assert!(why("os.syste{Tab}('id')").contains(
            "in a \
             REPL"
        ));
        let deep = ":norm :norm :".repeat(130);
        let started = std::time::Instant::now();
        let _ = Request::from_args(&json!({ "keys": deep }));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// The yes is kept outside the project, for the project and its start
    /// command: another project, or another command, asks again.
    #[test]
    fn an_approval_is_the_projects_and_its_start_commands() {
        use crate::sandbox::SandboxProfile::{Off, Workspace};
        let home = tempfile::tempdir().unwrap();
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        assert!(!approved(home.path(), a.path(), "cargo run", Workspace));
        approve(home.path(), a.path(), "cargo run", Workspace).unwrap();
        assert!(approved(home.path(), a.path(), "cargo run", Workspace));
        assert!(!approved(home.path(), b.path(), "cargo run", Workspace));
        assert!(!approved(home.path(), a.path(), "sh", Workspace));
        // The card named the sandbox: a yes under `workspace` is not one
        // with the sandbox off.
        assert!(!approved(home.path(), a.path(), "cargo run", Off));
        assert!(home.path().join("terminal-approved.toml").exists());
        assert!(!a.path().join(".ryter").exists());
        // An entry in an older shape is no yes, and the next one replaces it.
        let file = home.path().join("terminal-approved.toml");
        let key = crate::run::key(b.path());
        let old = format!(
            "{}\n{} = \"cargo run\"\n",
            std::fs::read_to_string(&file).unwrap(),
            toml::Value::String(key)
        );
        std::fs::write(&file, old).unwrap();
        assert!(approved(home.path(), a.path(), "cargo run", Workspace));
        assert!(!approved(home.path(), b.path(), "cargo run", Off));
        approve(home.path(), b.path(), "cargo run", Off).unwrap();
        assert!(approved(home.path(), b.path(), "cargo run", Off));
        assert!(approved(home.path(), a.path(), "cargo run", Workspace));
    }

    /// The result's second line names the sandbox, and says so plainly
    /// when it is off.
    #[test]
    fn the_result_names_the_sandbox() {
        use crate::sandbox::SandboxProfile;
        let off = with_sandbox("Screen 80×24 of `x`.\nrest".into(), SandboxProfile::Off);
        assert_eq!(
            off.lines().nth(1),
            Some("Sandbox: off (the program runs with your own access to this machine).")
        );
        assert!(off.starts_with("Screen 80×24") && off.ends_with("rest"));
        let ws = with_sandbox("Screen\n".into(), SandboxProfile::Workspace);
        assert!(ws.contains("Sandbox: the `workspace` profile."), "{ws}");
        assert!(card_summary("sh app.sh", SandboxProfile::Off).contains("sandbox: off"));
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
