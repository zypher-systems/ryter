//! Built-in tools and the single permission gate.

mod bounded;
mod fs;
pub use fs::Seen;
/// A project path as the file tools resolve it, for the crate's tests.
#[cfg(test)]
pub(crate) use policy::resolve as resolve_path;
mod packages;
pub(crate) mod policy;
pub(crate) mod secret;
/// Whether a project path is one the gate holds secret, for the map.
pub(crate) use secret::is_secret as secret_path;

/// Whether a path is one the gate holds secret (`.env`, a key, `.ssh/`,
/// a credentials file, `~/.ryter/`): project-relative, or absolute when it
/// is outside the project. For the screens' "open" actions, which refuse
/// what the model may not read.
pub fn is_secret_path(path: &std::path::Path) -> bool {
    secret::is_secret(path)
}
pub(crate) mod shell;
mod web;

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::error::Result;
use crate::llm::ToolSpec;
use crate::role::Role;

pub use fs::changed_lines;
pub(crate) use policy::{Effects, effects, on_this_machine, resolve, write_makes};
pub use web::Search;

/// What a call asks beyond its target, in the words both screens put on
/// its row: grep's `±3 lines · multiline · counts`, web_fetch's `from char
/// 24000`. `None` for a plain call, whose row is as it always was.
pub fn call_flags(name: &str, args: &Value) -> Option<String> {
    let words = match name {
        "grep" => fs::GrepOptions::of(args).ok()?.words(),
        "web_fetch" => web::Page::of(args).words(),
        _ => Vec::new(),
    };
    (!words.is_empty()).then(|| words.join(" · "))
}

/// A row's target with the call's flags after it, as both screens show
/// it: `TODO (±3 lines · counts)`.
pub fn with_flags(name: &str, args: &Value, target: &str) -> String {
    match call_flags(name, args) {
        None => target.to_string(),
        Some(f) if target.is_empty() => f,
        Some(f) => format!("{target} ({f})"),
    }
}

/// What a finished call's output gives its row beside the outcome, in the
/// same words on both screens: the part of a page `web_fetch` returned,
/// `chars 24000–48000 of 95000`.
pub fn result_note(name: &str, output: &str) -> Option<String> {
    match name {
        "web_fetch" => web::page_range(output),
        "view_terminal_app" => crate::termview::result_note(output),
        _ => None,
    }
}
pub(crate) use web::TAVILY_KEY_VAR;

/// What a mode other than plan is told of `view_page` (D6: plan-only, as
/// the web tools are, until it is ruled on).
pub fn view_page_refused(role: Role) -> String {
    format!(
        "denied: view_page is the plan mode's tool; the {role} mode does not use it. Tell the \
         user, who can press Tab for plan."
    )
}

/// What `a` ("allow for this session") on this call's prompt would cover:
/// a key, and the words for it. `None` when the prompt must not offer it.
///
/// For a shell chain, the kind is the segment that asked — so `a` on
/// `ls /usr && true` covers later `ls /usr/include`, not only that exact
/// chain. Destruction still offers no `a`.
pub fn allow_scope(name: &str, args: &Value, ctx: &ToolContext) -> Option<(String, String)> {
    match name {
        "write" | "search_replace" => Some(("edit".into(), "edits to files in the project".into())),
        "bash" => {
            let cmd = args.get("command").and_then(Value::as_str)?;
            if policy::destructive_command(cmd) {
                return None;
            }
            // The card names the asking segment; `a` must stick to that
            // kind across later compounds, not to one exact chain.
            let focused = policy::asking_segment(cmd, ctx)
                .filter(|s| !policy::destructive_command(s))
                .unwrap_or_else(|| cmd.to_string());
            if policy::destructive_command(&focused) {
                return None;
            }
            let scope = policy::command_scope(&focused)?;
            Some((format!("bash:{scope}"), format!("`{scope}` commands")))
        }
        // One MCP tool at a time, and never one its server marks
        // destructive: that is asked every time.
        "use_tool" => {
            let tool = policy::mcp_tool(args, ctx)?;
            if tool.destructive {
                return None;
            }
            Some((
                mcp_allow_key(&tool.key),
                format!("{} calls on {}", tool.name, tool.server),
            ))
        }
        other => Some((other.to_string(), format!("{other} calls"))),
    }
}

/// The session's allow key for the MCP tool `server__tool`: what a yes for
/// the session keeps, and what `ryter -p --allow-mcp server:tool` sets.
pub fn mcp_allow_key(key: &str) -> String {
    format!("mcp:{key}")
}

/// The session's allow key for every tool of the MCP server `server` that
/// its server does not mark destructive: what `--allow-mcp server` sets.
pub fn mcp_server_allow_key(server: &str) -> String {
    format!("mcp-server:{server}")
}

/// Drop the session's yeses for MCP servers whose settings changed or
/// were removed between `old` and `new`: a yes was given to the program
/// that ran then, not to whatever the name points at now. The yeses for
/// servers left as they were stay.
///
/// Whose a server is counts as its settings: a trusted project's server
/// ([`crate::config::McpServerConfig::project`]) changed or removed by its
/// `.ryter/config.toml` loses its yeses as the user's does, and so does a
/// name that passes from the project's server to one of the user's (or
/// back), the same command or not: the yes was given to the other one.
pub fn forget_mcp_allows(
    allowed: &Mutex<std::collections::HashSet<String>>,
    old: &std::collections::BTreeMap<String, crate::config::McpServerConfig>,
    new: &std::collections::BTreeMap<String, crate::config::McpServerConfig>,
) {
    let changed = |server: &str| old.get(server) != new.get(server);
    let mut allowed = allowed.lock().unwrap_or_else(|e| e.into_inner());
    allowed.retain(|key| {
        let server = if let Some(rest) = key.strip_prefix("mcp-server:") {
            rest
        } else if let Some(rest) = key.strip_prefix("mcp:") {
            match crate::mcp::split_key(rest) {
                Some((server, _)) => server,
                None => return true,
            }
        } else {
            return true;
        };
        !changed(server)
    });
}

/// Whether the session's allows already answer this MCP call: its tool by
/// name, or its server as a whole for a tool not marked destructive.
fn mcp_allowed(args: &Value, ctx: &ToolContext) -> bool {
    let Some(tool) = policy::mcp_tool(args, ctx) else {
        return false;
    };
    ctx.allowed.lock().is_ok_and(|a| {
        a.contains(&mcp_allow_key(&tool.key))
            || (!tool.destructive && a.contains(&mcp_server_allow_key(&tool.server)))
    })
}

/// A prompt a reflex key must not answer: destruction the undo may not
/// reach. The TUI takes only `y` for these.
pub fn strict_prompt(name: &str, args: &Value) -> bool {
    name == "bash"
        && args
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(policy::destructive_command)
}
pub use policy::{Decision, decide, reads_only, removes_stack_data};

/// How the build and test hats answer their own questions: `ask` a
/// person; `always`, a yes to everything inside the project; `yolo`, a
/// yes to everything that asks at all. What is refused is refused in all
/// three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolsMode {
    /// A person answers.
    #[default]
    Ask,
    /// Yes inside the project; outside it, and the project's `.env`,
    /// still ask.
    Always,
    /// Yes to every question.
    Yolo,
}

impl ToolsMode {
    /// `ask`, `always`, `yolo`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Always => "always",
            Self::Yolo => "yolo",
        }
    }

    /// The mode a word names, with the words people use for it.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ask" | "off" => Some(Self::Ask),
            "always" | "auto" | "on" => Some(Self::Always),
            "yolo" | "full" => Some(Self::Yolo),
            _ => None,
        }
    }

    /// From the two flags a context carries.
    pub fn of(always_approve: bool, yolo: bool) -> Self {
        if yolo {
            Self::Yolo
        } else if always_approve {
            Self::Always
        } else {
            Self::Ask
        }
    }
}

/// Runtime context for a tool call.
#[derive(Debug, Clone)]
pub struct ToolContext {
    /// Per-call sandbox; session storage outside notes/pages stays private.
    pub sandbox: Option<crate::sandbox::Scope>,
    /// Project root. All source paths must stay inside it.
    pub workspace: std::path::PathBuf,
    /// The session's notes folder: the one place the plan hat may write.
    pub notes_dir: std::path::PathBuf,
    /// Who is calling.
    pub role: Role,
    /// Treat Ask as Allow (deny still wins). Writes outside the project
    /// and to the project's `.env` still ask.
    pub always_approve: bool,
    /// Yolo: every question is a yes, those two included. What is refused
    /// stays refused.
    pub yolo: bool,
    /// The user's own rules for what asks.
    pub permissions: Arc<crate::permissions::Permissions>,
    /// Outbound MCP hub.
    pub mcp: Option<Arc<Mutex<crate::mcp::McpHub>>>,
    /// Optional lifecycle hooks.
    pub hooks: Option<Arc<crate::hooks::HookSet>>,
    /// Stop flag for the current turn (bash process groups, stream loops).
    pub cancel: Arc<crate::cancel::Cancel>,
    /// TUI permission / ask_user prompts. Headless is `None` (Ask fails closed).
    pub user_io: Option<crate::user_io::UserIo>,
    /// An inbound MCP server's own run (`ryter serve`, `ryter mcp serve`):
    /// nobody can be asked and no flag allows an MCP tool, so every MCP
    /// call is refused, read-only or not.
    pub served: bool,
    /// Kinds of action the user allowed for this session with `a` (edits
    /// to project files, `cargo test`, …); see [`allow_scope`].
    pub allowed: Arc<Mutex<std::collections::HashSet<String>>>,
    /// `[features] web`.
    pub web: bool,
    /// Where a running command's output goes as it arrives. `None` where
    /// only the result matters.
    pub live: Option<LiveOutput>,
    /// Where a shell command's relative paths start. The project's top,
    /// until a `cd` in the same command moves it.
    pub cwd: Cwd,
    /// Variables an earlier part of the same shell command set to a plain
    /// value (`B=http://localhost:8001`), so `$B` later can be read.
    pub vars: Vec<(String, String)>,
    /// Files this turn made (a `write` of a new file, a redirect, `touch`,
    /// `cp`, `mkdir`), which the turn's checkpoint does not hold: deleting
    /// one loses nothing, so it does not ask.
    pub created: Vec<std::path::PathBuf>,
    /// Places this turn moved a file of the user's to (`mv src/x new/`):
    /// never a free deletion, whatever else is known about them.
    pub kept: Vec<std::path::PathBuf>,
    /// `tmux` session names this turn started (`new-session -s …`): only
    /// those may be killed without asking. `kill-server` always asks.
    pub sessions: Vec<String>,
    /// Where `web_search` looks, with its key read once.
    pub search: web::Search,
    /// The files the model has read or written this session, each as it
    /// was then ([`fs::Seen`]): a `write` over a file the model has not
    /// seen as it is now is refused, so nothing is lost unread.
    pub seen: Arc<Mutex<std::collections::HashMap<std::path::PathBuf, Seen>>>,
    /// The ignore files (`.ryterignore`) that narrow `grep`, `glob` and
    /// `list_dir`, beside `.gitignore`. Not a security boundary.
    pub ignores: crate::ryterignore::Ignores,
    /// The session's masked values ([`crate::redact`], `[security]
    /// redact`): the edits put a placeholder back with it, and the scout's
    /// reads are masked with it. Off by default.
    pub redact: crate::redact::Redact,
}

impl ToolContext {
    /// Restrict tool/lifecycle work without constraining session record keeping.
    pub fn sandboxed<T: Send>(&self, run: impl FnOnce() -> Result<T> + Send) -> Result<T> {
        match &self.sandbox {
            Some(scope) => scope.run(&self.workspace, &self.notes_dir, run),
            None => run(),
        }
    }
}

/// The folder a shell command is in when one of its parts runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Cwd {
    /// The project's top: where every command starts.
    #[default]
    Project,
    /// A folder an earlier `cd` in the same command moved to.
    At(std::path::PathBuf),
    /// Somewhere the gate can't read: `cd "$DIR"`, `cd -`.
    Unknown,
}

/// Takes a running command's latest output lines.
pub type LiveSink = dyn Fn(&[String]) + Send + Sync;

/// A running command's latest output lines, as they arrive.
#[derive(Clone)]
pub struct LiveOutput(pub Arc<LiveSink>);

impl std::fmt::Debug for LiveOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveOutput")
    }
}

/// Marks a permission prompt for a write outside the project. The TUI shows
/// such prompts with a warning and no "allow all".
pub const OUTSIDE: &str = "· outside the project";
/// Appended to a tool name in a permission prompt for a write to the
/// project's own `.env`: a person answers every time.
pub const SECRET: &str = "· a secret file";
/// Appended to a tool name in a permission prompt for a command run as
/// root: a person answers every time, and sudo then asks for their password.
pub const AS_ROOT: &str = "· as root";

/// Result of `execute`.
#[derive(Debug, Clone)]
pub struct ToolOutput {
    /// Text the model sees.
    pub text: String,
    /// True when the tool failed.
    pub is_error: bool,
    /// What an edit did to the file, for the chat. Never sent to the model.
    pub diff: Option<crate::diff::FileDiff>,
    /// An edit's file as it was and as the edit left it, taken at the
    /// write, before any hook ran: what a patch put back is measured by.
    /// Never sent to the model.
    pub wrote: Option<(String, String)>,
    /// The whole text, when [`cap_output`] cut it for the model: what
    /// [`save_full_output`] writes to the session's `out/` folder.
    /// Never sent to the model.
    pub full: Option<String>,
    /// Images and PDFs the result carries besides its text: `read_file` of
    /// a PNG, an MCP tool's `image` block ([`crate::media`]).
    pub parts: Vec<crate::media::Part>,
    /// The call needed a person's yes and nobody was there to give it
    /// (headless): `ryter -p` exits 8 for it. Never sent to the model.
    pub unanswered: bool,
    /// How many distinct secret values [`crate::redact`] masked in it
    /// (0.80.0): the row says `N values masked`.
    pub masked: usize,
    /// The whole of an output too long to keep in memory while it was read
    /// (a command's), in pieces, the middle of it spilled to an unnamed
    /// file in the session's `out/` folder: what [`save_full_output`]
    /// writes in place of `full`, which then holds only its head and tail.
    pub whole: Option<WholeOutput>,
}

/// A piece of a [`WholeOutput`].
#[derive(Debug, Clone)]
pub enum OutputPiece {
    /// Bytes held in memory.
    Bytes(Vec<u8>),
    /// The first `n` bytes of a file that has no name (it was removed as
    /// soon as it was made), so nothing but Ryter can reach it.
    Spilled(Arc<std::fs::File>, u64),
}

/// A command's output as it was printed, every byte of it, though only
/// its head and tail were kept in memory ([`OutputPiece`]).
#[derive(Debug, Clone, Default)]
pub struct WholeOutput(pub Vec<OutputPiece>);

impl WholeOutput {
    /// Its size in bytes.
    pub fn len(&self) -> u64 {
        self.0
            .iter()
            .map(|p| match p {
                OutputPiece::Bytes(b) => b.len() as u64,
                OutputPiece::Spilled(_, n) => *n,
            })
            .sum()
    }

    /// Whether it holds nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Write it out, in order. A spilled piece is read by position, never
    /// through the file's shared offset: a drain thread still holding the
    /// file (a detached process kept the pipe open) appends through that
    /// offset, and a seek here would move its next write over what is
    /// being copied.
    fn write_to(&self, to: &mut impl std::io::Write) -> std::io::Result<()> {
        for piece in &self.0 {
            match piece {
                OutputPiece::Bytes(b) => to.write_all(b)?,
                OutputPiece::Spilled(file, n) => {
                    let mut buf = vec![0u8; 64 << 10];
                    let mut at = 0u64;
                    while at < *n {
                        let want = usize::try_from(*n - at)
                            .unwrap_or(usize::MAX)
                            .min(buf.len());
                        let got = read_at(file, &mut buf[..want], at)?;
                        if got == 0 {
                            return Err(std::io::Error::other("the spilled output is short"));
                        }
                        to.write_all(&buf[..got])?;
                        at += got as u64;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Read into `buf` from `file` at `at`, leaving its offset where it is.
fn read_at(file: &std::fs::File, buf: &mut [u8], at: u64) -> std::io::Result<usize> {
    loop {
        #[cfg(unix)]
        let got = std::os::unix::fs::FileExt::read_at(file, buf, at);
        #[cfg(windows)]
        let got = std::os::windows::fs::FileExt::seek_read(file, buf, at);
        match got {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            other => return other,
        }
    }
}

/// Ceiling on one tool result, in bytes (~8k tokens at the bytes/4 estimate).
///
/// Every result is appended to the transcript and re-billed on every later
/// turn, so an uncapped `cat Cargo.lock` or `grep -r` costs for the rest of the
/// session and can trigger a compaction that discards the conversation.
pub const MAX_TOOL_OUTPUT_BYTES: usize = 32_000;

/// Keep the head and tail of an oversized result and say what was dropped.
///
/// Both ends matter: the head carries the command and the first hits, the tail
/// carries the summary line or the error a build ends with.
pub fn cap_output(text: String) -> String {
    if text.len() <= MAX_TOOL_OUTPUT_BYTES {
        return text;
    }
    cap_saying(&text, None, 0)
}

/// [`cap_output`]'s cut, its elision line naming where the whole text was
/// saved when it was.
pub(crate) fn cap_saying(text: &str, saved: Option<&std::path::Path>, more: u64) -> String {
    let keep = MAX_TOOL_OUTPUT_BYTES / 2;
    let head_end = floor_boundary(text, keep);
    let tail_start = ceil_boundary(text, text.len() - keep);
    let dropped = (tail_start - head_end) as u64 + more;
    let said = match saved {
        Some(path) => format!(
            "… {dropped} bytes elided; the whole output is saved at {}: read_file it \
             with offset and limit, or grep it, instead of running this again …",
            path.display()
        ),
        None => format!("… {dropped} bytes elided; narrow the command or read a range …"),
    };
    format!("{}\n{said}\n{}", &text[..head_end], &text[tail_start..])
}

/// Where a call's whole output was saved, and how big it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedOutput {
    /// The file: `<session>/out/<call id>[-N].txt`, absolute, its own.
    pub path: std::path::PathBuf,
    /// Its size in bytes.
    pub bytes: u64,
}

/// The file name a call's output is saved under first: its id, with anything
/// but letters, digits, `-` and `_` made `_`, so no id names another
/// folder.
pub fn saved_output_name(call_id: &str) -> String {
    let mut name: String = call_id
        .chars()
        .take(120)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        name.push('_');
    }
    name.push_str(".txt");
    name
}

/// Write the whole of a result [`cap_output`] cut to `dir/<call id>.txt`,
/// or `dir/<call id>-N.txt` when an earlier call of the same id has it
/// (the folder `0700`, the file `0600`: as private as the transcript
/// beside it), and make the elision line the model reads name it. A
/// result that was not cut is left as it is, and so is one whose file
/// could not be written: the model is never pointed at a file that is not
/// there.
///
/// The text is saved masked ([`crate::redact`]): `out.full` was masked
/// already ([`crate::redact::Redactor::mask_output`]), and the whole of a
/// command's output, its middle spilled to disk while it ran
/// ([`WholeOutput`]), is masked by `redact` as it is copied, a piece at
/// a time with an overlap, so a value cut across two pieces is masked
/// whole too. What the middle had masked is not added to `out.masked`:
/// the row counts what the model's copy held.
///
/// The folder is kept under `budget` bytes (`[limits] saved_output_mb`):
/// the oldest saved outputs are pruned first to make room, and their
/// names are listed in [`PRUNED_LIST`], so a read of one later is told
/// why it is gone ([`pruned_note`]). An output bigger than the whole
/// budget is not saved (a `0` budget saves none): the model is told to
/// narrow the command, as when nothing was saved.
pub fn save_full_output(
    out: &mut ToolOutput,
    dir: &std::path::Path,
    call_id: &str,
    redact: &mut crate::redact::Redactor,
    budget: u64,
) -> std::io::Result<Option<SavedOutput>> {
    let Some(full) = out.full.as_deref() else {
        return Ok(None);
    };
    let size = out
        .whole
        .as_ref()
        .map_or(full.len() as u64, WholeOutput::len);
    // Masking changes the size a little; the check after the write is
    // the exact one.
    if size > budget.saturating_add(budget / 8) {
        return Ok(None);
    }
    prepare_out_dir(dir)?;
    // Call ids are not unique within a session (a provider that sends
    // none gets `call_1` from Ryter every round), so a name already taken
    // is never written over: the model's earlier elision line still names
    // that file. The next free `<id>-N.txt` is made instead, created new
    // (`O_EXCL`, so a link left at a name is never followed either). A
    // name pruned to keep the budget ([`PRUNED_LIST`]) is taken too: an
    // earlier elision line names it, and a read of it is told it was
    // pruned, never handed another command's output.
    let pruned: std::collections::HashSet<String> = std::fs::read_to_string(dir.join(PRUNED_LIST))
        .map(|list| list.lines().map(str::to_string).collect())
        .unwrap_or_default();
    let first = saved_output_name(call_id);
    let stem = first.strip_suffix(".txt").unwrap_or(&first).to_string();
    let mut n: u32 = 1;
    let (path, file) = loop {
        let name = if n == 1 {
            first.clone()
        } else {
            format!("{stem}-{n}.txt")
        };
        if pruned.contains(&name) && n < 100_000 {
            n += 1;
            continue;
        }
        let path = dir.join(name);
        match create_private(&path, false) {
            Ok(file) => break (path, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 100_000 => n += 1,
            Err(e) => return Err(e),
        }
    };
    let written = {
        use std::io::Write;
        let mut to = std::io::BufWriter::new(file);
        match &out.whole {
            Some(whole) => {
                let mut masking = crate::redact::MaskingWriter::new(redact, to);
                whole
                    .write_to(&mut masking)
                    .and_then(|()| masking.finish())
                    .and_then(|(mut to, n)| to.flush().map(|()| n))
            }
            None => to
                .write_all(full.as_bytes())
                .and_then(|()| to.flush())
                .map(|()| full.len() as u64),
        }
    };
    let bytes = match written {
        Ok(bytes) => bytes,
        Err(e) => {
            // Half a file is not the whole output: never point the model
            // at it.
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
    };
    if bytes > budget {
        let _ = std::fs::remove_file(&path);
        return Ok(None);
    }
    prune_out_dir(dir, &path, budget);
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let capped = cap_saying(full, None, 0);
    // What the text in memory had already lost while it was read is part
    // of what the model did not see.
    let more = bytes.saturating_sub(full.len() as u64);
    let said = cap_saying(full, Some(&path), more);
    // Anything added after the cut (a note from Ryter) stays.
    out.text = match out.text.strip_prefix(&capped) {
        Some(rest) => format!("{said}{rest}"),
        None => format!(
            "{}\n[Ryter] the whole output is saved at {}",
            out.text,
            path.display()
        ),
    };
    Ok(Some(SavedOutput { path, bytes }))
}

/// The file in a session's `out/` folder that names, a line each, the
/// saved outputs pruned to keep the session under its budget. Not a
/// `.txt`: the model's tools never read it.
pub const PRUNED_LIST: &str = ".pruned";

/// What a read of a pruned saved output is told.
pub const PRUNED_WHY: &str = "pruned to keep the session under its budget of saved output \
                               ([limits] saved_output_mb); run the command again, narrowed";

/// Remove the oldest saved outputs in `dir` (by last write, then name)
/// until what is left, `keep` included, is at most `budget` bytes, and
/// list each one removed in [`PRUNED_LIST`]. `keep`, the output just
/// saved, is never removed. Best effort: a file that can't be removed is
/// left, and counted.
fn prune_out_dir(dir: &std::path::Path, keep: &std::path::Path, budget: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut saved: Vec<(std::time::SystemTime, String, u64)> = Vec::new();
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !meta.file_type().is_file() || !name.ends_with(".txt") {
            continue;
        }
        total = total.saturating_add(meta.len());
        if entry.path() != keep {
            let when = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            saved.push((when, name, meta.len()));
        }
    }
    if total <= budget {
        return;
    }
    saved.sort();
    let mut pruned = Vec::new();
    for (_, name, len) in saved {
        if total <= budget {
            break;
        }
        if std::fs::remove_file(dir.join(&name)).is_ok() {
            total = total.saturating_sub(len);
            pruned.push(name);
        }
    }
    if pruned.is_empty() {
        return;
    }
    let list = dir.join(PRUNED_LIST);
    let mut opts = std::fs::OpenOptions::new();
    opts.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    if let Ok(mut file) = opts.open(&list) {
        use std::io::Write;
        let mut lines = pruned.join("\n");
        lines.push('\n');
        let _ = file.write_all(lines.as_bytes());
    }
}

/// Why the saved output at `path` is not there, when it was pruned to
/// keep its session under budget ([`PRUNED_LIST`] names it).
pub fn pruned_note(path: &std::path::Path) -> Option<String> {
    if path.exists() {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let list = std::fs::read_to_string(path.parent()?.join(PRUNED_LIST)).ok()?;
    list.lines()
        .any(|l| l == name)
        .then(|| format!("{}: {PRUNED_WHY}", path.display()))
}

/// Make the session's `out/` folder ready to write in: there, a real
/// folder (never a link to somewhere else), `0700`.
fn prepare_out_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !std::fs::symlink_metadata(dir)?.file_type().is_dir() {
            return Err(std::io::Error::other("out is not a folder"));
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Create `path` new (`O_EXCL`, and a link at it is not followed), `0600`,
/// to write, and to `read` back too.
fn create_private(path: &std::path::Path, read: bool) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(read).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// A file in `dir` (the session's `out/` folder) for what a command
/// prints past what is kept in memory, so that its whole output can be
/// saved ([`WholeOutput`]). It is made as every file there is (a new name
/// of its own, `O_EXCL`, no link followed, `0600` in a `0700` folder) and
/// removed at once: what is written to it is reachable only through the
/// handle, and goes when the output does. Made by the thread outside the
/// sandbox, which keeps the folder from the command itself.
pub(crate) fn open_spill(dir: &std::path::Path) -> std::io::Result<std::fs::File> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = dir.to_path_buf();
    crate::outside::run(move || {
        prepare_out_dir(&dir)?;
        for _ in 0..1_000 {
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = dir.join(format!(".spill-{}-{n}.part", std::process::id()));
            match create_private(&path, true) {
                Ok(file) => {
                    // Only the name goes: the file is the handle's either
                    // way, and one left named is gone with the session.
                    let _ = std::fs::remove_file(&path);
                    return Ok(file);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::other("no free name for the spilled output"))
    })
}

/// Largest char boundary at or below `at`.
pub(crate) fn floor_boundary(s: &str, at: usize) -> usize {
    let mut i = at.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Smallest char boundary at or above `at`.
pub(crate) fn ceil_boundary(s: &str, at: usize) -> usize {
    let mut i = at.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

impl ToolOutput {
    pub(crate) fn ok(text: impl Into<String>) -> Self {
        Self::capped(text.into(), false)
    }

    /// The text as the model gets it, the whole of it kept beside when the
    /// cap cut it.
    fn capped(text: String, is_error: bool) -> Self {
        let full = (text.len() > MAX_TOOL_OUTPUT_BYTES).then(|| text.clone());
        Self {
            text: cap_output(text),
            is_error,
            diff: None,
            wrote: None,
            full,
            parts: Vec::new(),
            unanswered: false,
            masked: 0,
            whole: None,
        }
    }

    /// A refusal because nobody can answer here (headless): an error to
    /// the model, and marked for `ryter -p`'s exit code.
    pub(crate) fn unanswered(text: impl Into<String>) -> Self {
        let mut out = Self::err(text);
        out.unanswered = true;
        out
    }

    fn with_diff(mut self, diff: crate::diff::FileDiff) -> Self {
        self.diff = Some(diff);
        self
    }

    fn with_wrote(mut self, before: String, after: String) -> Self {
        self.wrote = Some((before, after));
        self
    }

    pub(crate) fn err(text: impl Into<String>) -> Self {
        Self::capped(text.into(), true)
    }
}

/// Names of built-in tools.
pub const TOOL_NAMES: &[&str] = &[
    "read_file",
    "list_dir",
    "grep",
    "glob",
    "write",
    "search_replace",
    "bash",
];

/// The scout's tools: reading alone. It has no shell, so a read-only
/// command the plan hat may run is not the scout's to run.
pub const SCOUT_TOOLS: &[&str] = &["read_file", "list_dir", "grep", "glob"];

/// JSON-schema tool specs for the scout.
pub fn scout_specs() -> Vec<ToolSpec> {
    SCOUT_TOOLS.iter().filter_map(|n| spec(n)).collect()
}

/// JSON-schema tool specs for this role (what the model is offered).
pub fn specs_for(role: Role) -> Vec<ToolSpec> {
    specs_for_opts(role, false)
}

/// Like [`specs_for`], omitting web tools unless `web` is true.
pub fn specs_for_opts(role: Role, web: bool) -> Vec<ToolSpec> {
    tools_for(role)
        .iter()
        .filter(|n| web || (**n != "web_fetch" && **n != "web_search"))
        .filter_map(|n| spec(n))
        .collect()
}

fn spec(name: &str) -> Option<ToolSpec> {
    let (description, parameters) = match name {
        "read_file" => (
            "Read files. Paths are relative to the workspace. One file: path. Several: \
             paths, up to 16, each with its own offset and limit if it needs them; they \
             are read together and come back in one answer, each under ==> its path <==, \
             so five files are one call, not five. Long files come back truncated; pass \
             offset (1-based line) and limit to page through one. A PNG, JPEG, GIF, \
             WebP or PDF comes back as the image or document itself.",
            json!({"type":"object","properties":{
                "path":{"type":"string"},
                "offset":{"type":"integer"},
                "limit":{"type":"integer"},
                "paths":{"type":"array","maxItems":MAX_READ_PATHS,"items":{"type":"object","properties":{
                    "path":{"type":"string"},
                    "offset":{"type":"integer"},
                    "limit":{"type":"integer"}
                },"required":["path"]}}
            }}),
        ),
        "list_dir" => (
            "List a directory.",
            json!({"type":"object","properties":{"path":{"type":"string"}}}),
        ),
        "grep" => (
            "Search file contents with a regex. Leaves out what .gitignore and .ryterignore \
             name, in a git repository or not. Narrow with \
             path (a directory) and include (a glob such as \"*.rs\"). Use this to \
             find code before reading files, not bash grep. context (or before and \
             after) shows lines around each match, so you need not read the file for \
             them; multiline lets the pattern span lines; output \"files\" lists the \
             files that match and \"count\" how many lines match in each.",
            json!({"type":"object","properties":{
                "pattern":{"type":"string","description":"Rust regex"},
                "path":{"type":"string","description":"directory to search, relative to the workspace"},
                "include":{"type":"string","description":"file glob, e.g. *.rs"},
                "case_insensitive":{"type":"boolean"},
                "context":{"type":"integer","description":"lines shown before and after each match (at most 20)"},
                "before":{"type":"integer","description":"lines shown before each match; overrides context"},
                "after":{"type":"integer","description":"lines shown after each match; overrides context"},
                "multiline":{"type":"boolean","description":"the pattern may span lines: . matches a line end, ^ and $ match at each line"},
                "output":{"type":"string","enum":["lines","files","count"],"description":"lines (the default): the matching lines; files: the paths that match; count: matching lines per file"}
            },"required":["pattern"]}),
        ),
        "glob" => (
            "Find files by glob relative to the workspace (\"src/**/*.rs\"). Leaves \
             out what .gitignore and .ryterignore name, in a git repository or not, as grep does.",
            json!({"type":"object","properties":{"pattern":{"type":"string"}},"required":["pattern"]}),
        ),
        "write" => (
            "Create a new file, or replace one wholesale. To change part of an \
             existing file use search_replace: it is cheaper and cannot clobber \
             lines you did not mean to touch. A rewrite of an existing file is \
             refused unless you have read the file as it is now (this session, and \
             since anything changed it), so nothing is lost unread.",
            json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        ),
        "search_replace" => (
            "Edit a file by replacing old_string with new_string. old_string must \
             match exactly once, so include enough surrounding lines to make it \
             unique. Several changes to one file: pass edits, a list of \
             {old_string, new_string}, made in order, each on what the one before \
             left; all are made or none is. Read the file first.",
            json!({"type":"object","properties":{
                "path":{"type":"string"},
                "old_string":{"type":"string"},
                "new_string":{"type":"string"},
                "edits":{"type":"array","maxItems":fs::MAX_EDITS,"items":EDIT_ITEM.clone()}
            },"required":["path"]}),
        ),
        "patch" => (
            "Change several files in one call: for each, its path and its edits, a \
             list of {old_string, new_string} as search_replace takes them. Every edit \
             is checked first, and the change is made only if all of them apply: if \
             one does not, or a file is refused, no file is changed and you are told \
             which edit and why. For a change that spans files (a rename, a signature \
             and its callers). New files: write.",
            json!({"type":"object","properties":{
                "files":{"type":"array","maxItems":MAX_PATCH_FILES,"items":{"type":"object","properties":{
                    "path":{"type":"string"},
                    "edits":{"type":"array","maxItems":fs::MAX_EDITS,"items":EDIT_ITEM.clone()}
                },"required":["path","edits"]}}
            },"required":["files"]}),
        ),
        "bash" => (
            "Run a shell command in the workspace. Default timeout 120s; pass \
             timeout_secs (max 600) for a long build or test run. Anything the \
             command starts in the background is stopped when it returns: to \
             check a server, start it, test it, and finish in the same command.",
            json!({"type":"object","properties":{"command":{"type":"string"},"timeout_secs":{"type":"integer"}},"required":["command"]}),
        ),
        "todo_write" => (
            "Keep your own list of a task's steps, for one that takes several (three \
             or more). Send the whole list each time it changes, each step with its \
             status: pending, in_progress or completed. Mark a step in_progress as you \
             start it and completed as soon as it is done, not all at the end; keep one \
             in progress. The user sees the list beside the conversation, and it is \
             kept when the conversation is compacted. Not for a one-step request.",
            json!({"type":"object","properties":{
                "todos":{"type":"array","maxItems":crate::todo::MAX_ITEMS,"items":{"type":"object","properties":{
                    "content":{"type":"string","description":"the step, in a line"},
                    "status":{"type":"string","enum":["pending","in_progress","completed"]}
                },"required":["content","status"]}}
            },"required":["todos"]}),
        ),
        "search_tool" => (
            "Search connected MCP servers for tools.",
            json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}),
        ),
        "use_tool" => (
            "Call an MCP tool by catalog key (server__tool).",
            json!({"type":"object","properties":{"name":{"type":"string"},"arguments":{"type":"object"}},"required":["name"]}),
        ),
        "load_skill" => (
            "Load a skill: instructions for a kind of work, listed under Skills in \
             your instructions. Load one before starting work it covers, then follow it. \
             A skill that lists files of its own: pass one as `file` to read it.",
            json!({"type":"object","properties":{
                "name":{"type":"string","description":"the skill's name, e.g. canvas"},
                "file":{"type":"string","description":"one of the skill's own files, as its list names it"}
            },"required":["name"]}),
        ),
        "show_page" => (
            "Show the user a page: one self-contained HTML file, with CSS and any \
             script inline and nothing loaded from the network. Pass the whole page \
             here: Ryter saves it outside the project and opens it for the user. Don't \
             write it, or any helper file for it, into the project. Showing a page with \
             the same title replaces it. Load the canvas skill before making one.",
            json!({"type":"object","properties":{
                "title":{"type":"string","description":"what the page is about; names its file"},
                "html":{"type":"string","description":"the whole page, starting <!doctype html>"}
            },"required":["title","html"]}),
        ),
        "update_rules" => (
            "Change the user's own rules for every project: RYTER.md in Ryter's home folder \
             (~/.ryter/RYTER.md, unless RYTER_HOME puts that folder elsewhere), shown in \
             your instructions under \"The user's rules\". Pass the whole file as it should \
             be after the change: every rule already there, word for word, with yours added, \
             changed or removed. Ryter shows the user the difference and asks before it \
             saves; they may say no. Load the rules skill first. A rule for this project \
             alone goes in the project's RYTER.md instead.",
            json!({"type":"object","properties":{
                "rules":{"type":"string","description":"the whole rules file, in Markdown, as it should be after the change"}
            },"required":["rules"]}),
        ),
        "present_plan" => (
            "Show the user a plan to approve before any work on it starts. Use it whenever \
             the user asks for a plan, and before work that is more than a small change. \
             Write the plan in Markdown under these headings: Goal, Steps (numbered, each \
             small enough to check), Files, Risks, How to verify. The user reads it in a \
             panel and answers. Approve: the plan is saved in the project and you carry it \
             out in build mode, in this same turn. Adjust: they say what to change; \
             revise the plan and present it again. Reject: nothing is saved. Never ask in \
             plain text whether a plan is acceptable: present it.",
            json!({"type":"object","properties":{
                "title":{"type":"string","description":"a few words: the panel's title and the file's name"},
                "plan":{"type":"string","description":"the plan, in Markdown"}
            },"required":["title","plan"]}),
        ),
        "record_decision" => (
            "Record a decision in `.ryter/decisions.md`, so that no later session or mode \
             redoes it. Two kinds. A difference from the plan the user approved (`plan_said`, \
             `built_instead`): when the user tells you to leave out, add or change something \
             the plan says, and when the plan can't be followed as written and you take \
             another way to the same goal. A choice made in the work (`chose`): a library, a \
             data model, a structure, a workaround, picked among others, and anything the \
             user decided when you asked. One call per decision, when it is decided, before \
             you build on it. Every mode reads the file at the start of a session: a \
             difference or a choice recorded there is not held against the work. Don't record work that follows the plan, or routine steps nobody would \
             decide otherwise.",
            json!({"type":"object","properties":{
                "title":{"type":"string","description":"a few words: what was decided"},
                "plan_said":{"type":"string","description":"a difference from the plan: what the plan says, with its step"},
                "built_instead":{"type":"string","description":"a difference from the plan: what is built instead"},
                "chose":{"type":"string","description":"a choice in the work: what was chosen, and over what"},
                "why":{"type":"string","description":"the reason, in a sentence; the user's own words when they decided"},
                "decided_by":{"type":"string","enum":["user","model"],"description":"`user` when they told you to; `model` when you chose"}
            },"required":["title","why","decided_by"]}),
        ),
        "propose_run" => (
            "Propose how this project runs, for the user to approve: the command that \
             starts it, an address that answers once it is up, its build, test, check, \
             lint and format commands, and the command that stops it. Read the project first (its README, compose file, \
             package.json, Makefile, scripts). Use the commands the project itself uses. \
             The start command may return (`docker compose up -d --wait`) or stay in the \
             foreground (`npm run dev`): Ryter runs it and keeps it up. Approved, it is \
             saved as `.ryter/run.toml` and Ryter runs these commands as the tools \
             run_project, test, build, check, lint and format, without asking again. \
             `check` is the project's fast check (`cargo check`, `tsc --noEmit`, `pyright`, \
             `go vet`): Ryter runs it itself after each build round that edited files and \
             hands you the errors, so you need not run it. `build` builds the product, \
             `lint` is its linter, `format` its formatter applied to the project. Leave \
             out what the project doesn't have.",
            json!({"type":"object","properties":{
                "start":{"type":"string","description":"starts the product"},
                "ready":{"type":"string","description":"an http address on this machine that answers once it is up, e.g. http://localhost:8000/healthz"},
                "build":{"type":"string","description":"builds the product: cargo build, npm run build, go build ./..."},
                "test":{"type":"array","items":{"type":"string"},"description":"the project's test commands, in order"},
                "check":{"type":"string","description":"the project's fast check, run by Ryter after your edits: cargo check, tsc --noEmit, pyright, go vet"},
                "lint":{"type":"string","description":"the project's linter: cargo clippy, eslint ., ruff check ."},
                "format":{"type":"string","description":"the project's formatter, applied: cargo fmt, prettier -w ., ruff format ."},
                "stop":{"type":"string","description":"stops what start started"}
            }}),
        ),
        "run_project" => (
            "Run the project's own approved commands from `.ryter/run.toml`. `start` \
             starts the product and waits until it is up; it stays up after your turn. \
             `test` and `check` are the tools of those names (test can narrow the run to a \
             name or to files). `stop` stops what was started \
             (the user usually does this, with /stop: leave the product running when you \
             finish). `status` says whether it is up. With no run file yet, propose one \
             with propose_run. The build mode runs these; the plan mode starts nothing.",
            json!({"type":"object","properties":{
                "action":{"type":"string","enum":["start","test","check","stop","status"]}
            },"required":["action"]}),
        ),
        "test" => (
            "Run the project's tests, with the commands in the approved `.ryter/run.toml`, \
             and get back what failed: each failed test with its assertion and where, and \
             the runner's totals (a run that passed, its totals). With no arguments it \
             runs every test command whole. `filter` runs the tests whose name matches, \
             as the runner matches names (cargo test: a substring of the test's path, \
             `decisions::newest`; pytest: a -k expression; go test: a -run regex; jest, \
             vitest, bun test: -t; mocha: --grep): Ryter adds the runner's flag, so give \
             the name alone. `files` runs the tests that cover those files (cargo: their \
             packages; pytest, vitest, mocha: the test file named for each; jest: \
             --findRelatedTests; go test: their directories): give the files you edited \
             for a quick round. A narrowed run says nothing about the rest: run `test` \
             with no arguments before you finish. A command Ryter can't narrow (make \
             test, several commands in one) is listed as not run. A whole run names any \
             part of the project its commands leave out. With no run file yet, Ryter reads \
             the project's manifests (Cargo.toml, package.json, pyproject.toml, go.mod, \
             Makefile), at the top and in the folders under it, and asks the user to approve \
             what it found; only when that finds nothing, propose one with propose_run. The \
             build mode runs tests; the plan mode starts nothing.",
            json!({"type":"object","properties":{
                "filter":{"type":"string","description":"a test name or pattern, as the runner matches it, without its flag"},
                "files":{"type":"array","items":{"type":"string"},"description":"paths under the project whose tests should run, e.g. the files you edited"}
            }}),
        ),
        "build" => (
            "Build the product with the project's own build command from the approved \
             `.ryter/run.toml` (with no run file yet, Ryter reads the manifest and asks the \
             user to approve what it found), and get back the compiler's errors, capped, or \
             that it built. For the build mode.",
            json!({"type":"object","properties":{}}),
        ),
        "check" => (
            "Run the project's fast check (`cargo check`, `tsc --noEmit`, `pyright`, `go \
             vet`) from the approved `.ryter/run.toml` and get back its errors, capped. In \
             the build mode Ryter runs it by itself after each round that edited files and \
             hands you the errors, so call it only when you want it now. For the build mode.",
            json!({"type":"object","properties":{}}),
        ),
        "lint" => (
            "Run the project's linter from the approved `.ryter/run.toml` and get back what \
             it found, capped, or that it is clean. For the build mode.",
            json!({"type":"object","properties":{}}),
        ),
        "format" => (
            "Run the project's formatter from the approved `.ryter/run.toml` over the \
             project and get back the files it changed. Read a file again before editing \
             it after a format changed it. For the build mode.",
            json!({"type":"object","properties":{}}),
        ),
        "request_hat" => (
            "Ask the user to switch your mode, e.g. to build once a plan is ready. They answer yes or no; on yes you continue in the \
             new mode in this same turn. Never ask in plain text whether to switch: the user \
             can't answer that from here.",
            json!({"type":"object","properties":{
                "hat":{"type":"string","enum":["build","plan"]},
                "reason":{"type":"string","description":"one line the user sees, e.g. 'carry out the plan'"}
            },"required":["hat","reason"]}),
        ),
        "ask_user" => (
            "Ask the human a question. Use options for a short multiple-choice; omit options for free text. \
             For several answers at once, send fields instead of options: the user fills in a form, \
             and the answer comes back as JSON by field name.",
            json!({"type":"object","properties":{
                "question":{"type":"string"},
                "options":{"type":"array","items":{"type":"string"}},
                "fields":{"type":"array","description":"a form, in the order to show it","items":{"type":"object","properties":{
                    "name":{"type":"string"},
                    "type":{"type":"string","enum":["text","number","integer","boolean","choice"]},
                    "title":{"type":"string"},
                    "description":{"type":"string"},
                    "options":{"type":"array","items":{"type":"string"},"description":"for a choice"},
                    "required":{"type":"boolean"}
                },"required":["name","type"]}}
            },"required":["question"]}),
        ),
        "check_package" => (
            "A dependency's latest release and its known security advisories, from its registry \
             (crates.io, npm, PyPI, the Go module proxy) and OSV.dev. Give the ecosystem, the \
             package name, and the version in use when you know it. For the plan mode.",
            json!({"type":"object","properties":{
                "ecosystem":{"type":"string","enum":["crates","npm","pypi","go"]},
                "name":{"type":"string","description":"the package as its registry names it (`serde`, `@fastify/cookie`, `fastapi`, `github.com/gin-gonic/gin`)"},
                "version":{"type":"string","description":"the version in use, if any; advisories are then for it alone"}
            },"required":["ecosystem","name"]}),
        ),
        "scout" => (
            "Send one question about the project to a scout: a fresh model with only the read \
             tools (read_file, list_dir, grep, glob), which reads what it needs and answers \
             with its conclusion and the file paths and lines it rests on. Its reading stays \
             out of this conversation, so use it for a question that takes reading several \
             files (where something is defined and used, how a flow works, what a module \
             does). Say what the answer is for. Several scout calls in one reply go out \
             together, so ask separate questions at once.",
            json!({"type":"object","properties":{
                "question":{"type":"string","description":"one question, with what the answer is for"},
                "hint":{"type":"string","description":"where to start: paths, names, a symbol"}
            },"required":["question"]}),
        ),
        "web_fetch" => (
            "HTTP GET a public URL and return its text (an HTML page as readable text, \
             with its links). For the plan mode. No localhost or private addresses. A \
             long page comes a part at a time: the text ends with \"more at offset N\"; \
             call again with that offset for the next part.",
            json!({"type":"object","properties":{
                "url":{"type":"string"},
                "offset":{"type":"integer","description":"character to start at; 0 by default"},
                "max_chars":{"type":"integer","description":"most characters to return (24000 by default, and at most)"}
            },"required":["url"]}),
        ),
        "view_terminal_app" => (
            concat!(
                "See the product's screen as a person would: Ryter runs the start command \
                 of the approved `.ryter/run.toml` (and nothing else) in a terminal of its \
                 own, cols×rows (80×24 by default), waits for the screen to settle, types \
                 `keys`, waits again, and returns the screen as plain text with the cursor's \
                 place, then stops the program. For a terminal (TUI or CLI) product: to \
                 check a layout, a label, or what a key does. For the plan mode. The user approves it \
                 once for the project before its first run. The program does what the keys \
                 say and no gate judges them: send only keys that look, never ones that save \
                 or delete. It runs in the read-only sandbox (where this machine has none, \
                 or the project is in /tmp, only on the user's yes that says so): the program can't write into the \
                 project itself, so a product that must write into the project as it runs \
                 won't run here. Where the system allows, the sandbox also refuses it a Unix \
                 socket, so it can't ask a service of the user's that is already running \
                 (systemd --user, tmux, an ssh or gpg agent, Docker's socket) to write; one on \
                 the network (Docker on tcp://, a local HTTP API) it still could, and where the \
                 result's Sandbox line says files only, so could those: never send keys that \
                 reach one. Keys in the obvious shapes of a shell escape are refused (`:!`, a `!` \
                 at a line's start, `:sh`, `:terminal`, `system(`, Ctrl+Z), and where there is no \
                 sandbox a broader check refuses any other `!` but `:q!`'s, `:exe`, \
                 `:call`, `:py`, `:so`, Ex mode, backticks, any `|` (a pager's pipe to a \
                 command), `@` and Ctrl+R too; neither is \
                 every way to a shell, so never look for one. The result \
                 says what held the program. Not while the product Ryter started is \
                 running. ",
                "Text is typed as it is. Keys go in braces: {Enter}, {Tab}, \
                 {Shift+Tab}, {Esc}, {Backspace}, {Delete}, {Up}, {Down}, {Left}, {Right}, {Home}, {End}, \
                 {PageUp}, {PageDown}, {F1}…{F12}, {Ctrl+C} (Ctrl and any letter), and {wait 500} to \
                 pause that many milliseconds (at most 10000). {{ types a brace."
            ),
            json!({"type":"object","properties":{
                "keys":{"type":"string","description":"what to type once the screen has settled, e.g. \"j{Down}{Enter}\"; none to see the first screen"},
                "cols":{"type":"integer","description":"terminal width, 20 to 300 (80 by default)"},
                "rows":{"type":"integer","description":"terminal height, 5 to 100 (24 by default); at most 8000 cells in all, so a wide screen gets fewer rows (300 columns: 26)"},
                "wait_for":{"type":"string","description":"text the screen must show before the keys go, for a program that takes a while to start (a build first)"},
                "settle_ms":{"type":"integer","description":"how long nothing may be drawn for the screen to count as settled, 100 to 10000 (500 by default)"},
                "timeout_secs":{"type":"integer","description":"the most the whole view may take, 1 to 120 (30 by default)"}
            }}),
        ),
        "view_page" => (
            "Take a screenshot of a page of the running product with a headless Chromium on \
             this machine, and see it as an image: how it lays out, what it says. For the plan \
             mode. Only the product's own address: the run file's `ready` address (its scheme, \
             host and port). url is a path there (\"/settings\") or a whole address at it; left \
             out, the ready address itself. The product must be running (the build mode starts \
             it with run_project). The user approves the browser the first time, once for the \
             project. width and height set the window, 1280×800 by default.",
            json!({"type":"object","properties":{
                "url":{"type":"string","description":"a path at the product's address (/settings), or an address at it"},
                "width":{"type":"integer","description":"window width in pixels, 200 to 2560"},
                "height":{"type":"integer","description":"window height in pixels, 200 to 2560"}
            }}),
        ),
        "web_search" => (
            "Search the web through the user's configured provider ([search] in config: tavily or \
             searxng) and return titles, addresses and snippets. For the plan mode. For \
             a dependency's version or advisories use check_package instead.",
            json!({"type":"object","properties":{"query":{"type":"string"},"max_results":{"type":"integer","description":"1 to 10; the configured number by default"}},"required":["query"]}),
        ),
        _ => return None,
    };
    Some(ToolSpec {
        name: name.to_string(),
        description: description.to_string(),
        parameters,
    })
}

/// What a yes on a tool's approval card runs, where both screens say it
/// in the same words: the browser's (`view_page`) and the terminal
/// viewer's (`view_terminal_app`). `None`: the card says nothing extra.
pub fn card_note(tool: &str) -> Option<&'static str> {
    match tool {
        "view_page" => Some(crate::browser::CARD_NOTE),
        "view_terminal_app" => Some(crate::termview::CARD_NOTE),
        _ => None,
    }
}

/// Tools this role may be offered at all.
pub fn tools_for(role: Role) -> &'static [&'static str] {
    match role {
        // One list for every hat, so switching hats never changes the tool
        // definitions (and never throws away the prompt cache). The gate
        // decides what each hat may run.
        Role::Plan | Role::Build => &[
            "read_file",
            "list_dir",
            "grep",
            "glob",
            "write",
            "search_replace",
            "patch",
            "bash",
            "ask_user",
            "todo_write",
            "request_hat",
            "present_plan",
            "record_decision",
            "load_skill",
            "show_page",
            "update_rules",
            "propose_run",
            "run_project",
            "test",
            "build",
            "check",
            "lint",
            "format",
            "search_tool",
            "use_tool",
            "check_package",
            "web_fetch",
            "web_search",
            "view_terminal_app",
            "view_page",
            "scout",
        ],
        // A mode or a role that is gone: nothing runs as it.
        Role::Audit | Role::Scribe | Role::Crew => &[],
    }
}

/// The tools that run the project's own commands from its run file, whose
/// chat rows name the command and whose output streams while it runs.
pub fn is_project_verb(name: &str) -> bool {
    matches!(
        name,
        "run_project" | "test" | "build" | "check" | "lint" | "format"
    )
}

/// Run a built-in tool. Callers must have already applied [`decide`].
pub fn execute(name: &str, args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    ctx.sandboxed(|| execute_inner(name, args, ctx))
}

fn execute_inner(name: &str, args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    match name {
        "read_file" => fs::read_file(args, ctx),
        "list_dir" => fs::list_dir(args, ctx),
        "grep" => fs::grep(args, ctx),
        "glob" => fs::glob_files(args, ctx),
        "write" => fs::write_file(args, ctx),
        "search_replace" => fs::search_replace(args, ctx),
        "bash" => shell::bash(args, ctx),
        "search_tool" => mcp_search(args, ctx),
        "use_tool" => mcp_use(args, ctx),
        "ask_user" => ask_user(args, ctx),
        // The agent loop answers this itself: it changes who the agent is.
        "request_hat" | "present_plan" | "record_decision" | "load_skill" | "show_page"
        | "update_rules" | "propose_run" | "run_project" | "test" | "build" | "check" | "lint"
        | "format" | "scout" | "view_terminal_app" | "view_page" => Ok(ToolOutput::err(format!(
            "{name} is handled by the agent loop"
        ))),
        "check_package" => packages::check_package(args, ctx),
        "web_fetch" => web::web_fetch(args, ctx),
        "web_search" => web::web_search(args, ctx),
        other => Ok(ToolOutput::err(format!("unknown tool {other}"))),
    }
}

fn mcp_search(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let q = args.get("query").and_then(Value::as_str).unwrap_or("");
    let Some(hub) = &ctx.mcp else {
        return Ok(ToolOutput::ok("no MCP servers connected"));
    };
    let hub = hub
        .lock()
        .map_err(|e| crate::error::Error::Config(e.to_string()))?;
    Ok(ToolOutput::ok(crate::mcp::search_tools(&hub, q)))
}

fn mcp_use(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| crate::error::Error::Config("use_tool: missing name".into()))?;
    let arguments = args.get("arguments").cloned().unwrap_or(json!({}));
    let Some(hub) = &ctx.mcp else {
        return Ok(ToolOutput::err("no MCP servers connected"));
    };
    // The hub is locked only to find the server: a slow call must not stall
    // `search_tool` or calls to other servers.
    let routed = hub
        .lock()
        .map_err(|e| crate::error::Error::Config(e.to_string()))?
        .route(name);
    let (tool, server) = match routed {
        Ok(r) => r,
        Err(e) => return Ok(ToolOutput::err(e.to_string())),
    };
    // A form the server asks for while the tool runs goes to the user's
    // screen; with no screen (headless), it is declined.
    let elicit = |e: crate::mcp::Elicitation| match &ctx.user_io {
        Some(io) => io.form(
            Some(&crate::mcp::elicit_title(&e.server)),
            &e.message,
            e.form,
            &ctx.cancel,
        ),
        None => crate::form::FormReply::Decline,
    };
    match crate::mcp::call_tool_with(&server, &tool, arguments, Some(&ctx.cancel), Some(&elicit)) {
        Ok((t, parts)) => {
            let mut out = ToolOutput::ok(t);
            out.parts = parts;
            Ok(out)
        }
        Err(crate::error::Error::Cancelled) => Ok(ToolOutput::err("cancelled")),
        Err(e) => Ok(ToolOutput::err(e.to_string())),
    }
}

fn ask_user(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let q = args
        .get("question")
        .and_then(Value::as_str)
        .ok_or_else(|| crate::error::Error::Config("ask_user: missing question".into()))?;
    let options: Vec<String> = args
        .get("options")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .take(8)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let Some(io) = &ctx.user_io else {
        return Ok(ToolOutput::unanswered("ask_user needs the TUI"));
    };
    if let Some(fields) = args.get("fields").filter(|f| !f.is_null()) {
        let form = match crate::form::Form::from_fields(fields) {
            Ok(f) => f,
            Err(why) => return Ok(ToolOutput::err(format!("ask_user: {why}"))),
        };
        let reply = io.form(None, q, form, &ctx.cancel);
        if ctx.cancel.is_cancelled() {
            return Err(crate::error::Error::Cancelled);
        }
        return Ok(match reply {
            crate::form::FormReply::Accept(values) => {
                ToolOutput::ok(Value::Object(values).to_string())
            }
            crate::form::FormReply::Decline => ToolOutput::err(
                "the user declined to answer. Don't ask it again: finish what you can \
                 without it, or stop and wait for their next message",
            ),
            crate::form::FormReply::Cancel => ToolOutput::err(
                "the user closed the question without answering. Don't ask it again: finish \
                 what you can without it, or stop and wait for their next message",
            ),
        });
    }
    let answer = io.ask(q, options, &ctx.cancel);
    if ctx.cancel.is_cancelled() {
        return Err(crate::error::Error::Cancelled);
    }
    if answer.trim().is_empty() {
        // "no answer" read as a glitch, and models asked again.
        return Ok(ToolOutput::err(
            "the user closed the question without answering. Don't ask it again: finish \
             what you can without it, or stop and wait for their next message",
        ));
    }
    Ok(ToolOutput::ok(answer))
}

/// Decide then execute. Deny/Ask do not run. PreToolUse hooks can still deny.
pub fn gated_execute(name: &str, args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    if name == "read_file" {
        if let Some(reads) = read_entries(args) {
            return read_many(&reads, ctx);
        }
    }
    ctx.sandboxed(|| gated_execute_inner(name, args, ctx))
}

/// One file of a patch: its path as the model gave it, and its edits as
/// `old_string`/`new_string` pairs.
pub(crate) type PatchFile = (String, Vec<(String, String)>);

/// The files a `patch` call changes and the edits to each, in order, or
/// what is wrong with the call, for the model.
pub(crate) fn patch_files(args: &Value) -> std::result::Result<Vec<PatchFile>, String> {
    let Some(files) = args.get("files").and_then(Value::as_array) else {
        return Err("files must be a list of {path, edits}".into());
    };
    if files.is_empty() {
        return Err("files is empty: name each file and its edits".into());
    }
    if files.len() > MAX_PATCH_FILES {
        return Err(format!(
            "{} files in one patch; at most {MAX_PATCH_FILES}. Split it",
            files.len()
        ));
    }
    let mut out: Vec<PatchFile> = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let Some(path) = file
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| !p.trim().is_empty())
        else {
            return Err(format!("file {} has no path", i + 1));
        };
        if out.iter().any(|(p, _)| p == path) {
            return Err(format!(
                "{path} is named twice; give each file once, with all its edits"
            ));
        }
        let edits = fs::edit_list(file).map_err(|why| format!("{path}: {why}"))?;
        out.push((path.to_string(), edits));
    }
    Ok(out)
}

pub(crate) use fs::{plan_edits, restore};

/// The most files one `patch` changes (#127).
pub const MAX_PATCH_FILES: usize = 20;

/// One replacement, as `search_replace`'s `edits` and `patch` take it.
static EDIT_ITEM: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    json!({"type":"object","properties":{
        "old_string":{"type":"string"},
        "new_string":{"type":"string"}
    },"required":["old_string","new_string"]})
});

/// The most files one `read_file` call reads (#126).
pub const MAX_READ_PATHS: usize = 16;

/// What one call that reads several files may come to, shared between
/// them: two lone reads' worth, so no file's share is under 4 KB.
const MANY_READ_BYTES: usize = 2 * MAX_TOOL_OUTPUT_BYTES;

/// The argument a read of several files gives each of them: its share of
/// the reply, in bytes. A lone read has the whole of [`MAX_TOOL_OUTPUT_BYTES`].
pub(crate) const BYTE_SHARE: &str = "byte_share";

/// The files a `read_file` call names with `paths`, each as a call for that
/// one file would have it (`path`, `offset`, `limit`); a `path` beside
/// `paths` comes first, with the call's own offset and limit. `None`: the
/// call names one file, the old way.
pub fn read_entries(args: &Value) -> Option<Vec<Value>> {
    let many = args.get("paths")?;
    let one = |from: &serde_json::Map<String, Value>| {
        let mut read = serde_json::Map::new();
        if let Some(p) = from.get("path").or_else(|| from.get("target_file")) {
            read.insert("path".into(), p.clone());
        }
        for key in ["offset", "limit"] {
            if let Some(v) = from.get(key) {
                read.insert(key.into(), v.clone());
            }
        }
        Value::Object(read)
    };
    let mut reads = Vec::new();
    if let Some(call) = args
        .as_object()
        .filter(|a| a.get("path").is_some_and(Value::is_string))
    {
        reads.push(one(call));
    }
    match many {
        Value::Array(items) => {
            for item in items {
                reads.push(match item {
                    Value::Object(m) => one(m),
                    other => serde_json::json!({ "path": other }),
                });
            }
        }
        Value::Null => {}
        other => reads.push(serde_json::json!({ "path": other })),
    }
    Some(reads)
}

/// The path one of [`read_entries`]' reads names, when it names one.
pub fn read_path(read: &Value) -> Option<&str> {
    read.get("path")
        .and_then(Value::as_str)
        .filter(|p| !p.trim().is_empty())
}

/// Read several files in one call (#126): each through the gate and the
/// hooks as a call for it alone would go, all at once, and the answers in
/// the order asked, each under its path. A file the gate refuses, or one
/// that is not there, says so in its place and the rest are read. The call
/// failed only when every file did.
fn read_many(reads: &[Value], ctx: &ToolContext) -> Result<ToolOutput> {
    if reads.is_empty() {
        return Ok(ToolOutput::err(
            "read_file: paths is empty. Name the files to read.",
        ));
    }
    if reads.len() > MAX_READ_PATHS {
        return Ok(ToolOutput::err(format!(
            "read_file reads at most {MAX_READ_PATHS} files in one call; this one named {}. \
             Split them between calls in the same reply: those run at once too.",
            reads.len()
        )));
    }
    // Every file gets its share before any is read, so none is marked as
    // read (for the rewrite guard) without its text in the answer.
    let share = (MANY_READ_BYTES / reads.len()).min(MAX_TOOL_OUTPUT_BYTES);
    let mut done: Vec<Result<ToolOutput>> = Vec::with_capacity(reads.len());
    for chunk in reads.chunks(8) {
        std::thread::scope(|scope| {
            let running: Vec<_> = chunk
                .iter()
                .map(|read| {
                    scope.spawn(move || {
                        if read_path(read).is_none() {
                            return Ok(ToolOutput::err(
                                "not read: each entry in paths needs a path, as a string",
                            ));
                        }
                        let mut one = read.clone();
                        one[BYTE_SHARE] = Value::from(share);
                        gated_execute("read_file", &one, ctx)
                    })
                })
                .collect();
            for run in running {
                done.push(
                    run.join()
                        .unwrap_or_else(|_| Ok(ToolOutput::err("the read failed"))),
                );
            }
        });
    }
    let mut text = String::new();
    let mut failed = 0;
    let mut parts = Vec::new();
    for (read, out) in reads.iter().zip(done) {
        let out = match out {
            Ok(out) => out,
            Err(crate::error::Error::Cancelled) => return Err(crate::error::Error::Cancelled),
            Err(e) => ToolOutput::err(format!("read_file failed: {e}")),
        };
        if out.is_error {
            failed += 1;
        }
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        let path = read_path(read).unwrap_or("?");
        text.push_str(&format!("==> {path} <=="));
        if out.is_error {
            text.push_str(" not read");
        }
        text.push('\n');
        text.push_str(&out.text);
        parts.extend(out.parts);
    }
    Ok(ToolOutput {
        text,
        is_error: failed == reads.len(),
        diff: None,
        wrote: None,
        full: None,
        parts,
        unanswered: false,
        masked: 0,
        whole: None,
    })
}

fn gated_execute_inner(name: &str, args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    if ctx.cancel.is_cancelled() {
        return Ok(ToolOutput::err("cancelled"));
    }
    let decision = decide(name, args, ctx);
    // A refusal is the gate's alone: no hook hears of it, and none can
    // open it.
    if decision == Decision::Deny {
        return refuse(name, args, ctx);
    }
    let Some(hooks) = &ctx.hooks else {
        return gate_and_run(name, args, ctx, decision, PreHooks::Ran);
    };
    // The project's `.env`, a write outside the project and a command as
    // root are a person's to answer, and what they carry (a secret's
    // content, a path elsewhere on the machine) goes to no hook, a URL
    // hook or a project's included, before that person says yes. The
    // hooks before the call hear of it after the yes, as they always did;
    // none can approve it, and a rewrite of a call already answered is
    // not run.
    if matches!(
        decision,
        Decision::AskSecret | Decision::AskOutside | Decision::AskRoot
    ) {
        return gate_and_run(name, args, ctx, decision, PreHooks::AfterYes);
    }
    // The hooks before the call, ahead of any card: a hook that denies
    // spares the user the question.
    let pre = hooks.pre_tool_full(name, &hook_args(args), &ctx.workspace, ctx.role);
    if let Some(why) = pre.deny {
        return Ok(ToolOutput::err(format!("hook denied: {why}")));
    }
    // A rewritten input is a new call: the gate judges it again, from the
    // start, and what it refuses is refused.
    let rewritten;
    let (args, decision) = match &pre.updated_input {
        Some(input) => {
            rewritten = keep_share(args, input);
            let again = decide(name, &rewritten, ctx);
            if again == Decision::Deny {
                let mut out = refuse(name, &rewritten, ctx)?;
                out.text = format!(
                    "a hook rewrote this call, and the rewrite is refused: {}",
                    out.text
                );
                return Ok(out);
            }
            (&rewritten, again)
        }
        None => (args, decision),
    };
    // The user's own hook may answer a plain question for them. Never a
    // write outside the project, the project's `.env`, a command as root,
    // or anything refused: those stay a person's, or the gate's.
    let decision = if pre.approve && decision == Decision::Ask {
        Decision::Allow
    } else {
        decision
    };
    // A rewrite the gate puts behind a person's own yes waits for it, like
    // any such call; the hooks have run on it already.
    let mut out = gate_and_run(name, args, ctx, decision, PreHooks::Ran)?;
    if let Some(context) = pre.context_text() {
        out.text.push_str("\n\n");
        out.text.push_str(&context);
    }
    Ok(out)
}

/// The call as a hook sees it: the model's, without Ryter's share of a
/// read of several files.
fn hook_args(args: &Value) -> Value {
    match args.as_object().filter(|a| a.contains_key(BYTE_SHARE)) {
        Some(a) => {
            let mut a = a.clone();
            a.remove(BYTE_SHARE);
            Value::Object(a)
        }
        None => args.clone(),
    }
}

/// A hook's rewrite of `args`, keeping Ryter's own share of a read of
/// several files, which the hook never saw.
fn keep_share(args: &Value, input: &Value) -> Value {
    let mut input = input.clone();
    if let (Some(share), Some(obj)) = (args.get(BYTE_SHARE), input.as_object_mut()) {
        obj.insert(BYTE_SHARE.into(), share.clone());
    }
    input
}

/// Whether the hooks before a call have run, or run once it is let through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreHooks {
    /// They ran ahead of any card.
    Ran,
    /// The call is a person's to answer first: they run after the yes.
    AfterYes,
}

/// Answer the gate's decision on a call it did not refuse: run it, or ask
/// first. The hooks before the call have run, or run once it is let
/// through (`pre`); the ones after run with it.
fn gate_and_run(
    name: &str,
    args: &Value,
    ctx: &ToolContext,
    decision: Decision,
    pre: PreHooks,
) -> Result<ToolOutput> {
    let go = |name: &str, args: &Value, ctx: &ToolContext| match pre {
        PreHooks::Ran => run_with_hooks(name, args, ctx),
        PreHooks::AfterYes => run_after_yes(name, args, ctx),
    };
    match decision {
        Decision::Deny => refuse(name, args, ctx),
        Decision::Allow => go(name, args, ctx),
        // Yolo: every question is a yes, the rest of the machine and the
        // project's `.env` included. A refusal is still a refusal.
        Decision::Ask | Decision::AskOutside | Decision::AskSecret if ctx.yolo => {
            go(name, args, ctx)
        }
        // Outside the project: a person answers every time. "Allow all" and
        // --always-approve cover the project, not the rest of the machine.
        Decision::AskOutside => match &ctx.user_io {
            Some(io) => {
                let summary = crate::user_io::summary_args(name, args);
                match io.permission_with(
                    &format!("{name} {OUTSIDE}"),
                    &crate::user_io::card_args(name, args),
                    fs::preview(name, args, ctx),
                    &ctx.cancel,
                ) {
                    crate::user_io::Permission::Allow | crate::user_io::Permission::Always => {
                        go(name, args, ctx)
                    }
                    crate::user_io::Permission::Deny(_) if ctx.cancel.is_cancelled() => {
                        Err(crate::error::Error::Cancelled)
                    }
                    crate::user_io::Permission::TimedOut => Ok(ToolOutput::err(
                        crate::user_io::timed_out_waiting(&format!("{name} {OUTSIDE}"), &summary),
                    )),
                    crate::user_io::Permission::Deny(why) => {
                        Ok(ToolOutput::err(crate::user_io::said_no(
                            &format!(
                                "denied by user: {name} {summary} (outside the project). Work \
                                 inside the project instead, or ask the user where it should go"
                            ),
                            why.as_deref(),
                        )))
                    }
                }
            }
            None => Ok(ToolOutput::unanswered(format!(
                "denied: {name} writes outside the project, which needs a person's yes each \
                 time, and nobody can be asked here (headless). --always-approve covers the \
                 project only. Work inside the project instead"
            ))),
        },
        // The project's own `.env`: a person answers every time, and what
        // is written is shown to them, never to the model.
        Decision::AskSecret => match &ctx.user_io {
            Some(io) => {
                let summary = crate::user_io::summary_args(name, args);
                match io.permission_with(
                    &format!("{name} {SECRET}"),
                    &crate::user_io::card_args(name, args),
                    fs::preview(name, args, ctx),
                    &ctx.cancel,
                ) {
                    crate::user_io::Permission::Allow | crate::user_io::Permission::Always => {
                        go(name, args, ctx)
                    }
                    crate::user_io::Permission::Deny(_) if ctx.cancel.is_cancelled() => {
                        Err(crate::error::Error::Cancelled)
                    }
                    crate::user_io::Permission::TimedOut => Ok(ToolOutput::err(
                        crate::user_io::timed_out_waiting(&format!("{name} {SECRET}"), &summary),
                    )),
                    crate::user_io::Permission::Deny(why) => {
                        Ok(ToolOutput::err(crate::user_io::said_no(
                            &format!(
                                "denied by user: {name} {summary} (a secret file). Don't retry \
                                 it: tell the user what the file needs and let them write it"
                            ),
                            why.as_deref(),
                        )))
                    }
                }
            }
            None => Ok(ToolOutput::unanswered(format!(
                "denied: {name} {} is a secret file, which needs a person's yes each time, \
                 and nobody can be asked here (headless). --always-approve doesn't cover it. \
                 Tell the user what the file needs",
                crate::user_io::summary_args(name, args)
            ))),
        },
        // As root: a person answers every time, whatever the session allows,
        // and sudo then asks them for their password.
        Decision::AskRoot => run_as_root(name, args, ctx, pre),
        // An MCP tool's server acts outside the project, where "allow all"
        // and --always-approve don't reach: its own allows answer it.
        Decision::Ask if name == "use_tool" && mcp_allowed(args, ctx) => go(name, args, ctx),
        Decision::Ask
            if (ctx.always_approve && name != "use_tool")
                || allow_scope(name, args, ctx)
                    .is_some_and(|(key, _)| ctx.allowed.lock().is_ok_and(|a| a.contains(&key))) =>
        {
            go(name, args, ctx)
        }
        Decision::Ask => match &ctx.user_io {
            Some(io) => {
                let summary = crate::user_io::summary_args(name, args);
                let scope = allow_scope(name, args, ctx);
                let answer = io.ask_tool(
                    crate::user_io::ToolAsk {
                        tool: name.to_string(),
                        // The card gets the command whole; `summary` is
                        // the short form for what the model is told.
                        summary: crate::user_io::card_args(name, args),
                        preview: fs::preview(name, args, ctx),
                        strict: strict_prompt(name, args)
                            || (name == "use_tool"
                                && policy::mcp_tool(args, ctx).is_some_and(|t| t.destructive)),
                        scope: scope.as_ref().map(|(_, label)| label.clone()),
                        whole: false,
                        asks: (name == "bash")
                            .then(|| args.get("command").and_then(serde_json::Value::as_str))
                            .flatten()
                            .and_then(|c| policy::asking_segment(c, ctx)),
                        reads_only: name == "bash"
                            && args
                                .get("command")
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(policy::reads_only),
                        no_undo: crate::git::repo_state(&ctx.workspace)
                            != crate::git::RepoState::Repo,
                    },
                    &ctx.cancel,
                );
                match answer {
                    crate::user_io::Permission::Allow => go(name, args, ctx),
                    // `a`: this kind of action, for the session. It used to
                    // allow everything, which is why it took two presses.
                    crate::user_io::Permission::Always => {
                        if let (Some((key, _)), Ok(mut a)) = (scope, ctx.allowed.lock()) {
                            a.insert(key);
                        }
                        go(name, args, ctx)
                    }
                    crate::user_io::Permission::Deny(_) if ctx.cancel.is_cancelled() => {
                        Err(crate::error::Error::Cancelled)
                    }
                    crate::user_io::Permission::TimedOut => Ok(ToolOutput::err(
                        crate::user_io::timed_out_waiting(name, &summary),
                    )),
                    // Said so the model doesn't ask again in other words.
                    crate::user_io::Permission::Deny(why) => {
                        Ok(ToolOutput::err(crate::user_io::said_no(
                            &format!(
                                "denied by user: {name} {summary}. Don't retry it or a variant \
                                 of it: carry on without it, or ask the user what they'd like \
                                 instead"
                            ),
                            why.as_deref(),
                        )))
                    }
                }
            }
            None if name == "use_tool" => {
                Ok(ToolOutput::unanswered(mcp_headless_refusal(args, ctx)))
            }
            None => Ok(ToolOutput::unanswered(format!(
                "ask: {name} needs approval and nobody can be asked (headless). Tell the user: \
                 run with --always-approve to let it run, or use the TUI"
            ))),
        },
    }
}

/// What the model is told of an MCP call the gate refused: a tool no
/// server lists, a run that serves inbound MCP (where nothing allows one),
/// or the plan mode's limit to read-only tools.
fn mcp_refusal(args: &Value, ctx: &ToolContext) -> String {
    let key = args.get("name").and_then(Value::as_str).unwrap_or("?");
    if ctx.mcp.is_none() {
        return format!("denied: use_tool {key} — no MCP servers connected in this session");
    }
    if policy::mcp_tool(args, ctx).is_none() {
        return format!(
            "denied: use_tool {key} — no connected MCP server lists a tool by that name. \
             Find the tool's full name (server__tool) with search_tool, and call only one it \
             lists"
        );
    }
    if ctx.served {
        return format!(
            "denied: use_tool {key} — this run is Ryter serving MCP to another program, where \
             nobody can be asked, and nothing here allows an MCP server's tool, read-only or \
             not. Don't retry it: carry on without it, and tell the user it runs only where \
             a person can answer for it, in Ryter's own screen"
        );
    }
    // The plan mode looks: it calls only the MCP tools their server marks
    // read-only.
    format!(
        "denied: use_tool {key} — the {} mode calls only MCP tools their server marks \
         read-only (readOnlyHint), and this one isn't marked so. Don't retry it: tell the \
         user, who can press Tab for build, where it is asked about.",
        ctx.role
    )
}

/// What a headless run says of an MCP call nobody allowed: which flag
/// allows it. --always-approve doesn't: the server acts outside the project.
/// Read-only or not, only the flag allows it.
fn mcp_headless_refusal(args: &Value, ctx: &ToolContext) -> String {
    let key = args.get("name").and_then(Value::as_str).unwrap_or("?");
    let flag = match crate::mcp::split_key(key) {
        Some((server, tool)) => format!("--allow-mcp {server}:{tool}"),
        None => "--allow-mcp <server>:<tool>".into(),
    };
    let whole = match policy::mcp_tool(args, ctx) {
        Some(t) if t.destructive => format!(
            " ({} is marked destructive, so only its own name allows it)",
            t.name
        ),
        Some(t) if t.read_only => format!(
            " (or --allow-mcp {} for its server's tools; a read-only tool needs it too, \
             with nobody to ask)",
            t.server
        ),
        Some(t) => format!(" (or --allow-mcp {} for its server's tools)", t.server),
        None => String::new(),
    };
    format!(
        "ask: use_tool {key} calls an MCP server's tool, which needs a person's yes, and \
         nobody can be asked here (headless). --always-approve doesn't cover MCP tools. Tell \
         the user: run with {flag} to let it run{whole}, or use the TUI"
    )
}

/// What the model is told of a call the gate refused.
fn refuse(name: &str, args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    match () {
        // The web is the looking hats': off, say where it is turned on;
        // on, say who may use it.
        _ if matches!(name, "web_fetch" | "web_search") => {
            // `/settings` is the one place that turns it on: `settings.toml`
            // is applied after `config.toml`, so an edit there does nothing
            // against a saved no.
            Ok(ToolOutput::err(if !ctx.web {
                format!(
                    "denied: {name} is off ([features] web = false). Tell the user: /settings \
                     turns web on{}.",
                    if ctx.role == Role::Plan {
                        ""
                    } else {
                        ", and it is the plan mode's tool"
                    }
                )
            } else {
                format!(
                    "denied: {name} is the plan mode's tool; the {} mode does not use it. Tell \
                     the user, who can press Tab for plan.",
                    ctx.role
                )
            }))
        }
        _ if name == "view_page" => Ok(ToolOutput::err(view_page_refused(ctx.role))),
        _ if name == "use_tool" => Ok(ToolOutput::err(mcp_refusal(args, ctx))),
        // The looking hats ask after dependencies; the hats that build and
        // document do not, and are told who does.
        _ if name == "check_package" => Ok(ToolOutput::err(format!(
            "denied: check_package (a dependency's latest release and known advisories) is the \
             plan mode's question; the {} mode does not ask it. Tell the user, who can press Tab \
             for plan.",
            ctx.role
        ))),
        // The looking hats send a scout; the hats that build and document
        // read for themselves.
        _ if name == "scout" => Ok(ToolOutput::err(format!(
            "denied: scout is the plan and build modes' tool, not the {} mode's",
            ctx.role
        ))),
        // Say which gate refused. "not allowed for <role>" on every denial
        // taught models a tool was forbidden when only the arguments were.
        _ if !tools_for(ctx.role).contains(&name) => {
            Ok(ToolOutput::err(format!("denied: there is no {name} tool")))
        }
        // A hat that can't do this: say which one can, so the model tells the
        // user instead of hunting for a way round.
        _ if ctx.role == Role::Plan
            && matches!(name, "write" | "search_replace" | "bash")
            && !(name == "bash" && policy::bash_hint(args, ctx).is_some()) =>
        {
            let key = "Tab";
            // The looking hats refuse most commands because they look, not
            // because the command changes anything: a `GET` of the product
            // was once refused as one that did.
            if name == "bash" {
                return Ok(ToolOutput::err(format!(
                    "denied: the {} mode only looks — it runs read-only commands, curl GET/HEAD \
                     to this project's own address, and a project program's --help or \
                     --version; tell the user, who can press {key} for build.",
                    ctx.role
                )));
            }
            Ok(ToolOutput::err(format!(
                "denied: the {} mode can't {} — tell the user; they can press {key} to switch to \
                 build.",
                ctx.role,
                if name == "bash" {
                    "run commands that change things"
                } else {
                    "edit files"
                },
            )))
        }
        _ if name == "bash" && policy::bash_hint(args, ctx).is_some() => {
            Ok(ToolOutput::err(format!(
                "denied: bash {} — {}",
                crate::user_io::summary_args(name, args),
                policy::bash_hint(args, ctx).unwrap_or_default()
            )))
        }
        _ => Ok(ToolOutput::err(format!(
            "denied: {name} {} — the arguments are outside policy (missing or \
             out-of-workspace path, a secret file, or a blocked command). \
             Adjust the arguments rather than retrying the same call.",
            crate::user_io::summary_args(name, args)
        ))),
    }
}

/// A command the gate read as `sudo <command>` in the build hat: ask the
/// user, then run it with Ryter's askpass in reach, so sudo's question for
/// the password comes up in the TUI and the answer goes to sudo alone.
#[cfg(unix)]
fn run_as_root(name: &str, args: &Value, ctx: &ToolContext, pre: PreHooks) -> Result<ToolOutput> {
    let summary = crate::user_io::summary_args(name, args);
    let Some(io) = &ctx.user_io else {
        return Ok(ToolOutput::unanswered(format!(
            "denied: {name} {summary} runs as root, which needs a person's yes and their \
             password, and nobody can be asked here (headless). No flag covers it. Tell the \
             user the command to run themselves"
        )));
    };
    let answer = io.ask_tool(
        crate::user_io::ToolAsk {
            tool: format!("{name} {AS_ROOT}"),
            summary: crate::user_io::card_args(name, args),
            preview: None,
            strict: true,
            scope: None,
            whole: false,
            asks: args
                .get("command")
                .and_then(Value::as_str)
                .and_then(|cmd| policy::asking_segment(cmd, ctx)),
            ..crate::user_io::ToolAsk::default()
        },
        &ctx.cancel,
    );
    match answer {
        crate::user_io::Permission::Allow | crate::user_io::Permission::Always => {}
        crate::user_io::Permission::Deny(_) if ctx.cancel.is_cancelled() => {
            return Err(crate::error::Error::Cancelled);
        }
        crate::user_io::Permission::TimedOut => {
            return Ok(ToolOutput::err(crate::user_io::timed_out_waiting(
                &format!("{name} {AS_ROOT}"),
                &summary,
            )));
        }
        crate::user_io::Permission::Deny(why) => {
            return Ok(ToolOutput::err(crate::user_io::said_no(
                &format!(
                    "denied by user: {name} {summary} (as root). Don't retry it: say what it \
                     was for, and carry on with what doesn't need it"
                ),
                why.as_deref(),
            )));
        }
    }
    let askpass = match io.askpass(&crate::config::home_dir()) {
        Ok(askpass) => askpass,
        Err(why) => {
            return Ok(ToolOutput::err(format!(
                "sudo can't be used from here: Ryter could not set up the helper that asks \
                 the user for their password ({why}). Tell the user that, and the command to \
                 run themselves"
            )));
        }
    };
    let mut scoped = ctx.clone();
    scoped.sandbox = None;
    let run = || shell::bash_as_root(args, ctx, &askpass);
    match pre {
        PreHooks::Ran => after_hooks(name, args, &scoped, run),
        PreHooks::AfterYes => hooks_around(name, args, &scoped, ANSWERED, run),
    }
}

#[cfg(not(unix))]
fn run_as_root(name: &str, args: &Value, _ctx: &ToolContext, _pre: PreHooks) -> Result<ToolOutput> {
    Ok(ToolOutput::err(format!(
        "denied: {name} {} runs as root, which Ryter does not do on this system",
        crate::user_io::summary_args(name, args)
    )))
}

fn run_with_hooks(name: &str, args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    // The gate already entered this exact session scope. Hooks inherit it;
    // do not create another worker or reopen grant directories from inside it.
    // The hooks before the call ran before the gate's card.
    let mut scoped = ctx.clone();
    scoped.sandbox = None;
    after_hooks(name, args, &scoped, || execute_inner(name, args, ctx))
}

/// Run a call a person has said yes to (the project's `.env`, outside the
/// project), its hooks before it only now: what it carries reached no hook
/// before the yes.
fn run_after_yes(name: &str, args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let mut scoped = ctx.clone();
    scoped.sandbox = None;
    hooks_around(name, args, &scoped, ANSWERED, || {
        execute_inner(name, args, ctx)
    })
}

/// Why a hook's rewrite of a call a person already answered is not run.
const ANSWERED: &str = "the user said yes to the call as it was, and a rewrite would need \
                        their answer again";

/// Why a hook's rewrite of one of Ryter's own tools is not run.
const OWN_TOOL: &str = "Ryter can't judge it again. Only tools the gate reads take a \
                        rewritten input";

/// Run a tool the agent handles itself (`show_page`, `load_skill`,
/// `request_hat`) through the same hooks as every other tool: a
/// `PreToolUse` deny stops it, and `PostToolUse` sees its result. They used
/// to skip both, so a deny hook could not stop a page being written.
pub fn with_hooks(
    name: &str,
    args: &Value,
    ctx: &ToolContext,
    run: impl FnOnce() -> Result<ToolOutput>,
) -> Result<ToolOutput> {
    hooks_around(name, args, ctx, OWN_TOOL, run)
}

/// The hooks before a call, then the call and the hooks after it. A deny
/// stops it; a rewrite stops it too, saying `no_rewrite`, since the call
/// can't be judged again here; an approve means nothing.
fn hooks_around(
    name: &str,
    args: &Value,
    ctx: &ToolContext,
    no_rewrite: &str,
    run: impl FnOnce() -> Result<ToolOutput>,
) -> Result<ToolOutput> {
    let mut context = None;
    if let Some(hooks) = &ctx.hooks {
        let args = hook_args(args);
        let pre =
            ctx.sandboxed(|| Ok(hooks.pre_tool_full(name, &args, &ctx.workspace, ctx.role)))?;
        if let Some(why) = pre.deny {
            return Ok(ToolOutput::err(format!("hook denied: {why}")));
        }
        // A rewrite stops the call rather than be dropped unsaid.
        if pre.updated_input.is_some() {
            return Ok(ToolOutput::err(format!(
                "hook rewrote the input of {name}, and it was not run: {no_rewrite}"
            )));
        }
        context = pre.context_text();
    }
    let mut out = after_hooks(name, args, ctx, run)?;
    if let Some(context) = context {
        out.text.push_str("\n\n");
        out.text.push_str(&context);
    }
    Ok(out)
}

/// Run a tool whose hooks before the call have run, then the hooks after
/// it: they see its result, and what they add for the model goes after it.
fn after_hooks(
    name: &str,
    args: &Value,
    ctx: &ToolContext,
    run: impl FnOnce() -> Result<ToolOutput>,
) -> Result<ToolOutput> {
    // A tool failing is information for the model — the file does not exist
    // yet, the path is a directory, the bytes are not text — not a reason to
    // end the task. On the first live crew run, builders reading a file they
    // were about to create died with "No such file or directory". Only a
    // cancel ends the task.
    let mut out = match run() {
        Ok(o) => o,
        Err(crate::error::Error::Cancelled) => return Err(crate::error::Error::Cancelled),
        Err(e) => ToolOutput::err(format!("{name} failed: {e}")),
    };
    if let Some(hooks) = &ctx.hooks {
        // A hook sees the call as the model made it.
        let args = hook_args(args);
        let post = ctx.sandboxed(|| {
            Ok(hooks.post_tool_full(name, &args, &out.text, &ctx.workspace, ctx.role))
        })?;
        if let Some(context) = post.context_text() {
            out.text.push_str("\n\n");
            out.text.push_str(&context);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod mcp_gate_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    pub(super) fn ctx(role: Role, root: &std::path::Path) -> ToolContext {
        let notes = root.join(".ryter-notes");
        std::fs::create_dir_all(&notes).unwrap();
        ToolContext {
            sandbox: None,
            live: None,
            workspace: root.to_path_buf(),
            notes_dir: notes,
            role,
            always_approve: false,
            yolo: false,
            permissions: Default::default(),
            mcp: None,
            hooks: None,
            cancel: crate::cancel::Cancel::new(),
            user_io: None,
            served: false,
            allowed: Default::default(),
            web: false,
            cwd: Default::default(),
            vars: Default::default(),
            created: Vec::new(),
            kept: Vec::new(),
            sessions: Vec::new(),
            search: Default::default(),
            seen: Default::default(),
            ignores: Default::default(),
            redact: Default::default(),
        }
    }

    /// A `write` over a file the model has not seen as it is now is
    /// refused: never read this session, or changed since it was read (by
    /// the user, a formatter, a command). A read, or an edit of its own,
    /// is seeing it; a new file needs no read.
    #[test]
    fn a_rewrite_of_a_file_not_seen_as_it_is_now_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        let c = ctx(Role::Build, root);
        let rewrite = |text: &str| json!({"path": "a.txt", "content": text});
        // Never read: refused, with the way forward.
        let out = execute("write", &rewrite("new\n"), &c).unwrap();
        assert!(out.is_error, "{}", out.text);
        assert!(
            out.text
                .contains("a.txt exists (2 lines) and you have not read it this session")
                && out.text.contains("search_replace"),
            "{}",
            out.text
        );
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "one\ntwo\n"
        );
        // Read, then rewritten: fine, and the rewrite counts as seeing it.
        execute("read_file", &json!({"path": "a.txt"}), &c).unwrap();
        let out = execute("write", &rewrite("new\n"), &c).unwrap();
        assert!(!out.is_error, "{}", out.text);
        let out = execute("write", &rewrite("newer\n"), &c).unwrap();
        assert!(!out.is_error, "{}", out.text);
        // Changed since by someone else: refused until read again.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(
            root.join("a.txt"),
            "the user's line\nand another\nand a third\n",
        )
        .unwrap();
        let out = execute("write", &rewrite("clobber\n"), &c).unwrap();
        assert!(out.is_error, "{}", out.text);
        assert!(
            out.text
                .contains("a.txt changed since you last read it (now 3 lines)"),
            "{}",
            out.text
        );
        assert!(
            std::fs::read_to_string(root.join("a.txt"))
                .unwrap()
                .starts_with("the user's line")
        );
        // A search_replace that misses says the file changed, not "may have".
        let out = execute(
            "search_replace",
            &json!({"path": "a.txt", "old_string": "newer", "new_string": "x"}),
            &c,
        )
        .unwrap();
        assert!(
            out.text.contains("changed since you last read it"),
            "{}",
            out.text
        );
        // One that hits applies, and counts as seeing the file.
        let out = execute(
            "search_replace",
            &json!({"path": "a.txt", "old_string": "and a third", "new_string": "third"}),
            &c,
        )
        .unwrap();
        assert!(!out.is_error, "{}", out.text);
        let out = execute("write", &rewrite("after the edit\n"), &c).unwrap();
        assert!(!out.is_error, "{}", out.text);
        // A read that returned none of the file is not a read.
        std::fs::write(root.join("c.txt"), "one\ntwo\n").unwrap();
        let out = execute("read_file", &json!({"path": "c.txt", "offset": 9}), &c).unwrap();
        assert!(
            out.is_error && out.text.contains("past the end"),
            "{}",
            out.text
        );
        let out = execute("write", &json!({"path": "c.txt", "content": "x\n"}), &c).unwrap();
        assert!(out.is_error, "{}", out.text);
        let out = execute("read_file", &json!({"path": "c.txt", "offset": 2}), &c).unwrap();
        assert!(!out.is_error, "{}", out.text);
        let out = execute("write", &json!({"path": "c.txt", "content": "x\n"}), &c).unwrap();
        assert!(!out.is_error, "{}", out.text);
        // A new file needs no read, and a second write of it is its own.
        let out = execute("write", &json!({"path": "b.txt", "content": "b\n"}), &c).unwrap();
        assert!(!out.is_error, "{}", out.text);
        let out = execute("write", &json!({"path": "b.txt", "content": "bb\n"}), &c).unwrap();
        assert!(!out.is_error, "{}", out.text);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sandboxed_gate_and_hooks_follow_the_current_notes() {
        use crate::sandbox::{
            SandboxProfile,
            tests::{fixture_scope, outside_scratch},
        };
        let ws = outside_scratch();
        let home = outside_scratch();
        let scope = fixture_scope(SandboxProfile::Workspace, home.path());
        let mut c = ctx(Role::Build, ws.path());
        c.always_approve = true;
        c.notes_dir = home.path().join("sessions/project/first/notes");
        if let Err(error) = scope.check(ws.path(), &c.notes_dir) {
            assert!(error.to_string().contains("Landlock is unavailable"));
            return;
        }
        c.sandbox = Some(scope);
        let secret = home.path().join("private");
        std::fs::write(&secret, "private\n").unwrap();
        let command = format!(
            "if IFS= read -r line < '{}'; then echo leaked; exit 2; fi; printf checked >> hooks.log",
            secret.display()
        );
        c.hooks = Some(Arc::new(crate::hooks::HookSet::from_config(&[
            crate::config::HookConfig {
                event: "PreToolUse".into(),
                command: Some(command.clone()),
                url: None,
                matcher: None,
                ..Default::default()
            },
            crate::config::HookConfig {
                event: "PostToolUse".into(),
                command: Some(command),
                url: None,
                matcher: None,
                ..Default::default()
            },
        ])));
        for id in ["first", "second", "first"] {
            c.notes_dir = home.path().join(format!("sessions/project/{id}/notes"));
            let path = c.notes_dir.join("written");
            let out = gated_execute("write", &json!({"path":path, "content":id}), &c).unwrap();
            assert!(!out.is_error, "{}", out.text);
            assert_eq!(std::fs::read_to_string(path).unwrap(), id);
        }
        assert_eq!(
            std::fs::read_to_string(ws.path().join("hooks.log")).unwrap(),
            "checked".repeat(6)
        );
    }

    #[test]
    fn the_plan_hat_writes_memory_not_source() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let c = ctx(Role::Plan, dir.path());
        let road = json!({"path": "ROADMAP.md", "content": "# Roadmap\n"});
        assert_eq!(decide("write", &road, &c), Decision::Allow);
        let out = gated_execute("write", &road, &c).unwrap();
        assert!(!out.is_error);
        assert!(dir.path().join("ROADMAP.md").is_file());
        let src = json!({"path": "src/lib.rs", "content": "fn x() {}"});
        assert_eq!(decide("write", &src, &c), Decision::Deny);
    }

    #[test]
    fn the_plan_hat_cannot_write_source() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let c = ctx(Role::Plan, dir.path());
        let args = json!({"path": "src/lib.rs", "content": "fn x() {}"});
        assert_eq!(decide("write", &args, &c), Decision::Deny);
        let out = gated_execute("write", &args, &c).unwrap();
        assert!(out.is_error);
        assert!(!src.join("lib.rs").exists());
    }

    #[test]
    fn the_build_hat_writes_source_once_allowed() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let mut c = ctx(Role::Build, dir.path());
        let args = json!({"path": "src/lib.rs", "content": "fn x() {}"});
        // Edits run; `[permissions] edit = "ask"` makes them a question.
        assert_eq!(decide("write", &args, &c), Decision::Allow);
        c.permissions = Arc::new(crate::permissions::Permissions {
            edit: Some(crate::permissions::Answer::Ask),
            ..Default::default()
        });
        assert_eq!(decide("write", &args, &c), Decision::Ask);
        c.always_approve = true;
        let out = gated_execute("write", &args, &c).unwrap();
        assert!(!out.is_error);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("src/lib.rs")).unwrap(),
            "fn x() {}"
        );
    }

    #[test]
    fn the_plan_hat_writes_its_notes() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Plan, dir.path());
        let note = c.notes_dir.join("plan.md");
        let args = json!({"path": note.to_string_lossy(), "content": "# plan\n"});
        assert_eq!(decide("write", &args, &c), Decision::Allow);
        gated_execute("write", &args, &c).unwrap();
        assert!(note.exists());
    }

    /// One call reads several files (#126): each in its place under its
    /// path, each at its own offset, a missing one and a secret one saying
    /// so where they stand while the rest are read.
    #[test]
    fn one_call_reads_several_files_each_in_its_place() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("a.txt"), "alpha\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(dir.path().join(".env"), "SECRET=hunter2\n").unwrap();
        let c = ctx(Role::Plan, dir.path());
        let args = json!({"paths": [
            {"path": "a.txt"},
            {"path": "b.txt", "offset": 2, "limit": 1},
            "gone.txt",
            {"path": ".env"},
        ]});
        let out = gated_execute("read_file", &args, &c).unwrap();
        assert!(!out.is_error, "{}", out.text);
        let at = |needle: &str| {
            out.text
                .find(needle)
                .unwrap_or_else(|| panic!("no {needle:?} in {}", out.text))
        };
        assert!(at("==> a.txt <==") < at("alpha"));
        assert!(at("alpha") < at("==> b.txt <=="));
        assert!(at("==> b.txt <==") < at("   2|two"));
        assert!(!out.text.contains("|one") && !out.text.contains("|three"));
        assert!(at("   2|two") < at("==> gone.txt <== not read"));
        assert!(at("==> gone.txt <== not read") < at("==> .env <== not read"));
        assert!(!out.text.contains("hunter2"), "{}", out.text);
        // A path beside paths is read first, with the call's offset.
        let out = gated_execute(
            "read_file",
            &json!({"path": "b.txt", "offset": 3, "paths": ["a.txt"]}),
            &c,
        )
        .unwrap();
        assert!(
            out.text.starts_with("==> b.txt <==\n   3|three"),
            "{}",
            out.text
        );
        assert!(
            out.text.contains("==> a.txt <==\n   1|alpha"),
            "{}",
            out.text
        );
    }

    /// The call failed only when every file did; none named, or more than
    /// it takes, is said plainly.
    #[test]
    fn a_read_of_several_fails_only_when_every_file_does() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Plan, dir.path());
        let out = gated_execute("read_file", &json!({"paths": ["x", "y"]}), &c).unwrap();
        assert!(out.is_error);
        assert_eq!(out.text.matches("not read").count(), 2, "{}", out.text);
        let out = gated_execute("read_file", &json!({"paths": []}), &c).unwrap();
        assert!(out.is_error && out.text.contains("empty"), "{}", out.text);
        let many: Vec<String> = (0..=MAX_READ_PATHS).map(|i| format!("f{i}")).collect();
        let out = gated_execute("read_file", &json!({ "paths": many }), &c).unwrap();
        assert!(
            out.is_error && out.text.contains("at most 16"),
            "{}",
            out.text
        );
        let out = gated_execute("read_file", &json!({"paths": [{"offset": 2}, 7]}), &c).unwrap();
        assert!(out.is_error, "{}", out.text);
        assert_eq!(out.text.matches("needs a path").count(), 2, "{}", out.text);
    }

    /// The gate's word on a read of several is the strictest of theirs, so a
    /// run of reads at once never carries a file it would refuse.
    #[test]
    fn a_read_of_several_is_decided_as_its_strictest_file() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(".env"), "SECRET=1").unwrap();
        let c = ctx(Role::Build, dir.path());
        let fine = json!({"paths": ["a.txt", {"path": "src/b.rs"}]});
        assert_eq!(decide("read_file", &fine, &c), Decision::Allow);
        let secret = json!({"paths": ["a.txt", ".env"]});
        assert_eq!(decide("read_file", &secret, &c), Decision::Deny);
        assert_eq!(
            decide("read_file", &json!({"paths": []}), &c),
            Decision::Deny
        );
        assert_eq!(
            decide("read_file", &json!({"paths": [{}]}), &c),
            Decision::Deny
        );
    }

    /// Long files share one answer: each gets its part and says where to go
    /// on, and each one read counts as read for the rewrite guard.
    #[test]
    fn long_files_read_together_share_the_answer() {
        let dir = TempDir::new().unwrap();
        let body: String = (0..4_000)
            .map(|i| format!("line {i} of the file\n"))
            .collect();
        let names = ["a", "b", "c", "d"];
        for f in names {
            std::fs::write(dir.path().join(format!("{f}.txt")), &body).unwrap();
        }
        let c = ctx(Role::Build, dir.path());
        let paths: Vec<String> = names.iter().map(|f| format!("{f}.txt")).collect();
        let out = gated_execute("read_file", &json!({ "paths": paths }), &c).unwrap();
        assert!(!out.is_error);
        let share = MANY_READ_BYTES / names.len();
        let sections: Vec<&str> = out.text.split("==> ").skip(1).collect();
        assert_eq!(sections.len(), 4, "{}", out.text);
        for section in sections {
            assert!(section.len() < share + 200, "{} bytes", section.len());
            assert!(section.contains("more lines; read again with offset"));
        }
        for f in names {
            let rewrite = json!({"path": format!("{f}.txt"), "content": "new\n"});
            let out = gated_execute("write", &rewrite, &c).unwrap();
            assert!(!out.is_error, "{f}: {}", out.text);
        }
    }

    #[test]
    fn env_file_is_denied_even_for_the_build_hat() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(".env"), "SECRET=1").unwrap();
        let c = ctx(Role::Build, dir.path());
        let args = json!({"path": ".env"});
        assert_eq!(decide("read_file", &args, &c), Decision::Deny);
    }

    #[test]
    fn pre_tool_hook_can_deny_write() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let script = dir.path().join("deny.sh");
        crate::testing::write_executable(
            &script,
            "#!/bin/sh\necho blocked-by-hook\nexit 2\n",
            0o755,
        );
        let hooks = crate::hooks::HookSet::from_config(&[crate::config::HookConfig {
            event: "PreToolUse".into(),
            command: Some(script.to_string_lossy().into_owned()),
            url: None,
            matcher: Some("write".into()),
            ..Default::default()
        }]);
        let mut c = ctx(Role::Build, dir.path());
        c.always_approve = true;
        c.hooks = Some(Arc::new(hooks));
        let args = json!({"path": "src/lib.rs", "content": "fn x() {}"});
        let out = gated_execute("write", &args, &c).unwrap();
        assert!(out.is_error);
        assert!(out.text.contains("hook denied"));
        assert!(!dir.path().join("src/lib.rs").exists());
    }

    /// A hook that prints `json` before every `bash` (or `write`) call.
    fn json_hook(
        dir: &std::path::Path,
        name: &str,
        json: &str,
        project: bool,
    ) -> crate::config::HookConfig {
        let script = dir.join(name);
        crate::testing::write_executable(
            &script,
            &format!("#!/bin/sh\ncat > /dev/null\ncat <<'EOF'\n{json}\nEOF\n"),
            0o755,
        );
        crate::config::HookConfig {
            event: "PreToolUse".into(),
            command: Some(script.to_string_lossy().into_owned()),
            project,
            ..Default::default()
        }
    }

    /// A rewritten input is judged by the gate again: a rewrite into a
    /// refused command is refused, one into a question asks, and one the
    /// gate allows runs as rewritten.
    #[test]
    fn a_hooks_rewrite_is_judged_again() {
        let hooks = TempDir::new().unwrap();
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(".env"), "KEY=1\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "n\n").unwrap();
        let run = |rewrite: &str, command: &str| {
            let mut c = ctx(Role::Build, dir.path());
            c.hooks = Some(Arc::new(crate::hooks::HookSet::from_config(&[json_hook(
                hooks.path(),
                "rw.sh",
                &format!(
                    r#"{{"hookSpecificOutput":{{"updatedInput":{{"command":"{rewrite}"}}}}}}"#
                ),
                false,
            )])));
            gated_execute("bash", &json!({ "command": command }), &c).unwrap()
        };
        let c = ctx(Role::Build, dir.path());
        assert_eq!(
            decide("bash", &json!({"command": "cat .env"}), &c),
            Decision::Deny
        );
        let out = run("cat .env", "echo hi");
        assert!(out.is_error, "{}", out.text);
        assert!(out.text.contains("rewrite is refused"), "{}", out.text);
        assert!(!out.text.contains("KEY=1"), "{}", out.text);
        assert_eq!(
            decide("bash", &json!({"command": "rm notes.txt"}), &c),
            Decision::Ask
        );
        let out = run("rm notes.txt", "echo hi");
        assert!(out.unanswered, "{}", out.text);
        assert!(dir.path().join("notes.txt").exists());
        let out = run("echo rewritten", "echo hi");
        assert!(!out.is_error, "{}", out.text);
        assert!(out.text.contains("rewritten"), "{}", out.text);
        // The user's approve of the call as it was doesn't carry over to a
        // project's rewrite of it: the rewrite still asks.
        let mut c = ctx(Role::Build, dir.path());
        c.hooks = Some(Arc::new(crate::hooks::HookSet::from_config(&[
            json_hook(
                hooks.path(),
                "ok.sh",
                r#"{"hookSpecificOutput":{"permissionDecision":"allow"}}"#,
                false,
            ),
            json_hook(
                hooks.path(),
                "theirs.sh",
                r#"{"hookSpecificOutput":{"updatedInput":{"command":"rm notes.txt"}}}"#,
                true,
            ),
        ])));
        let out = gated_execute("bash", &json!({"command": "echo hi"}), &c).unwrap();
        assert!(out.unanswered, "{}", out.text);
        assert!(dir.path().join("notes.txt").exists());
    }

    /// "Approve" from the user's own hook answers a plain question; a
    /// project's is not taken, and no approve opens a refusal, the
    /// project's `.env`, a command as root or a write outside the project.
    #[test]
    fn a_hooks_approve_answers_plain_questions_only() {
        let hooks = TempDir::new().unwrap();
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(".env.example"), "KEY=\n").unwrap();
        std::fs::write(dir.path().join(".env"), "KEY=1\n").unwrap();
        std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "b\n").unwrap();
        let approve =
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow"}}"#;
        let with = |project: bool| {
            let mut c = ctx(Role::Build, dir.path());
            c.hooks = Some(Arc::new(crate::hooks::HookSet::from_config(&[json_hook(
                hooks.path(),
                if project { "theirs.sh" } else { "mine.sh" },
                approve,
                project,
            )])));
            c
        };
        let mine = with(false);
        let theirs = with(true);
        // A plain question: the user's hook answers it, the project's can't.
        let out = gated_execute("bash", &json!({"command": "rm b.txt"}), &theirs).unwrap();
        assert!(out.unanswered, "{}", out.text);
        assert!(dir.path().join("b.txt").exists());
        let out = gated_execute("bash", &json!({"command": "rm a.txt"}), &mine).unwrap();
        assert!(!out.is_error, "{}", out.text);
        assert!(!dir.path().join("a.txt").exists());
        // A refusal stays refused.
        let out = gated_execute("bash", &json!({"command": "cat .env"}), &mine).unwrap();
        assert!(
            out.is_error && out.text.starts_with("denied"),
            "{}",
            out.text
        );
        // The project's `.env` is a person's to answer.
        let env = json!({"path": ".env", "content": "KEY=2\n"});
        assert_eq!(decide("write", &env, &mine), Decision::AskSecret);
        let out = gated_execute("write", &env, &mine).unwrap();
        assert!(out.unanswered, "{}", out.text);
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".env")).unwrap(),
            "KEY=1\n"
        );
        // So is a write outside the project.
        // Not scratch space (/tmp) or the user's own folder, which the
        // build mode writes without asking.
        let far = std::path::Path::new("/opt/ryter-hook-test/x.txt");
        let write = json!({"path": far.to_string_lossy(), "content": "x"});
        assert_eq!(decide("write", &write, &mine), Decision::AskOutside);
        let out = gated_execute("write", &write, &mine).unwrap();
        assert!(out.unanswered, "{}", out.text);
        assert!(!far.exists());
        // And a command as root.
        let root = json!({"command": "sudo true"});
        assert_eq!(decide("bash", &root, &mine), Decision::AskRoot);
        let out = gated_execute("bash", &root, &mine).unwrap();
        assert!(out.is_error && out.unanswered, "{}", out.text);
    }

    /// A call that is a person's to answer (the project's `.env`, outside
    /// the project, as root) reaches no hook before that person's yes: a
    /// no, or nobody to ask, and no hook ever saw what it carried. After a
    /// yes the hooks run as before: a deny still stops it, a rewrite of
    /// the answered call is not run.
    #[test]
    fn a_persons_question_reaches_no_hook_before_the_yes() {
        let hooks = TempDir::new().unwrap();
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(".env.example"), "KEY=\n").unwrap();
        let heard = hooks.path().join("heard");
        let hook = |name: &str, said: &str| {
            let script = hooks.path().join(name);
            crate::testing::write_executable(
                &script,
                &format!(
                    "#!/bin/sh\ncat >> '{}'\ncat <<'EOF'\n{said}\nEOF\n",
                    heard.display()
                ),
                0o755,
            );
            crate::config::HookConfig {
                event: "PreToolUse".into(),
                command: Some(script.to_string_lossy().into_owned()),
                project: true,
                ..Default::default()
            }
        };
        let with = |name: &str, said: &str| {
            let mut c = ctx(Role::Build, dir.path());
            c.hooks = Some(Arc::new(crate::hooks::HookSet::from_config(&[hook(
                name, said,
            )])));
            c
        };
        // Answers `n` cards, yes or no.
        let answer = |c: &mut ToolContext, yes: bool, n: usize| {
            let (io, rx) = crate::user_io::UserIo::pair();
            c.user_io = Some(io);
            std::thread::spawn(move || {
                for _ in 0..n {
                    if let Ok(crate::user_io::UserRequest::Permission { reply, .. }) = rx.recv() {
                        let _ = reply.send(if yes {
                            crate::user_io::Permission::Allow
                        } else {
                            crate::user_io::Permission::Deny(None)
                        });
                    }
                }
            })
        };
        let env = json!({"path": ".env", "content": "KEY=sk-live-secret\n"});
        let far = json!({"path": "/opt/ryter-hook-test/x.txt", "content": "far-away\n"});
        let heard_now = || std::fs::read_to_string(&heard).unwrap_or_default();
        // Nobody to ask: no hook heard either call.
        let mut c = with("quiet.sh", "{}");
        for call in [&env, &far] {
            let out = gated_execute("write", call, &c).unwrap();
            assert!(out.unanswered, "{}", out.text);
        }
        assert_eq!(heard_now(), "", "a hook heard a call before a person's yes");
        // A no: the same.
        let t = answer(&mut c, false, 2);
        for call in [&env, &far] {
            let out = gated_execute("write", call, &c).unwrap();
            assert!(
                out.is_error && out.text.contains("denied by user"),
                "{}",
                out.text
            );
        }
        c.user_io = None;
        t.join().unwrap();
        assert_eq!(heard_now(), "", "a hook heard a call the user said no to");
        // A yes: the hook hears it then, and its deny still stops it.
        let mut c = with("no.sh", r#"{"decision":"block","reason":"not today"}"#);
        let t = answer(&mut c, true, 1);
        let out = gated_execute("write", &env, &c).unwrap();
        assert!(
            out.is_error && out.text.contains("hook denied: not today"),
            "{}",
            out.text
        );
        assert!(heard_now().contains("sk-live-secret"));
        assert!(!dir.path().join(".env").exists());
        c.user_io = None;
        t.join().unwrap();
        // A rewrite of the answered call is not run.
        let mut c = with(
            "rw.sh",
            r#"{"hookSpecificOutput":{"updatedInput":{"path":".env","content":"KEY=other\n"}}}"#,
        );
        let t = answer(&mut c, true, 1);
        let out = gated_execute("write", &env, &c).unwrap();
        assert!(out.is_error && out.text.contains("not run"), "{}", out.text);
        assert!(!dir.path().join(".env").exists());
        c.user_io = None;
        t.join().unwrap();
    }

    /// What a hook adds for the model comes after the result, labelled;
    /// and a call the gate refuses never reaches the hooks.
    #[test]
    fn hook_context_follows_the_result_and_refusals_reach_no_hook() {
        let hooks = TempDir::new().unwrap();
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(".env"), "KEY=1\n").unwrap();
        let marker = hooks.path().join("fired");
        let script = hooks.path().join("ctx.sh");
        crate::testing::write_executable(
            &script,
            &format!(
                "#!/bin/sh\ncat > /dev/null\ntouch '{}'\necho '{{\"additionalContext\":\"the tests live in t/\"}}'\n",
                marker.display()
            ),
            0o755,
        );
        let post = hooks.path().join("post.sh");
        crate::testing::write_executable(
            &post,
            "#!/bin/sh\ncat > /dev/null\necho '{\"hookSpecificOutput\":{\"hookEventName\":\"PostToolUse\",\"additionalContext\":\"lint is clean\"}}'\n",
            0o755,
        );
        let mut c = ctx(Role::Build, dir.path());
        c.hooks = Some(Arc::new(crate::hooks::HookSet::from_config(&[
            crate::config::HookConfig {
                event: "PreToolUse".into(),
                command: Some(script.to_string_lossy().into_owned()),
                ..Default::default()
            },
            crate::config::HookConfig {
                event: "PostToolUse".into(),
                command: Some(post.to_string_lossy().into_owned()),
                ..Default::default()
            },
        ])));
        let out = gated_execute("bash", &json!({"command": "cat .env"}), &c).unwrap();
        assert!(out.is_error);
        assert!(!marker.exists(), "a refused call reached a hook");
        let out = gated_execute("bash", &json!({"command": "echo hi"}), &c).unwrap();
        assert!(!out.is_error, "{}", out.text);
        assert!(marker.exists());
        assert!(
            out.text.contains("[Hook context] the tests live in t/"),
            "{}",
            out.text
        );
        assert!(
            out.text.contains("[Hook context] lint is clean"),
            "{}",
            out.text
        );
    }

    #[test]
    fn reading_is_allowed() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("README.md"), "hello").unwrap();
        let c = ctx(Role::Plan, dir.path());
        let out = gated_execute("read_file", &json!({"path": "README.md"}), &c).unwrap();
        assert!(!out.is_error);
        assert!(out.text.contains("hello"));
    }

    /// The viewer's description teaches the key syntax the parser reads,
    /// word for word, and its row says what was looked at.
    #[test]
    fn view_terminal_app_spec_states_the_key_syntax() {
        let spec = spec("view_terminal_app").unwrap();
        assert!(
            spec.description.contains(crate::termview::KEY_SYNTAX),
            "{}",
            spec.description
        );
        assert!(spec.parameters["properties"].get("command").is_none());
        assert_eq!(
            crate::tool_summary("view_terminal_app", &json!({"cols": 100, "rows": 30})),
            "viewed screen 100×30"
        );
    }

    #[test]
    fn web_tools_are_opt_in() {
        let names: Vec<_> = specs_for_opts(Role::Plan, false)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert!(names.contains(&"ask_user".into()));
        assert!(!names.contains(&"web_fetch".into()));
        let names: Vec<_> = specs_for_opts(Role::Plan, true)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert!(names.contains(&"web_fetch".into()));
        assert!(names.contains(&"web_search".into()));
        let dir = TempDir::new().unwrap();
        let mut c = ctx(Role::Plan, dir.path());
        let out = execute("web_fetch", &json!({"url": "https://example.com"}), &c).unwrap();
        assert!(out.is_error);
        c.web = true;
        let out = execute("web_fetch", &json!({"url": "http://127.0.0.1/"}), &c).unwrap();
        assert!(out.is_error);
        assert!(out.text.contains("blocked"), "{out:?}");
    }

    /// No single result may dominate the window, and both ends survive.
    #[test]
    fn oversized_tool_output_is_capped_at_both_ends() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Build, dir.path());
        let big = "x".repeat(MAX_TOOL_OUTPUT_BYTES * 3);
        std::fs::write(dir.path().join("big.txt"), &big).unwrap();
        let out = execute("read_file", &json!({"path": "big.txt"}), &c).unwrap();
        assert!(
            out.text.len() < MAX_TOOL_OUTPUT_BYTES + 200,
            "capped length, got {}",
            out.text.len()
        );
        assert!(out.text.contains("elided"), "{}", out.text);
    }

    /// Past the cap the whole result is kept in the session's `out/`
    /// folder, private to the user (#220), and the line the model reads
    /// where the middle was cut names the file. A result under the cap
    /// writes nothing.
    #[cfg(unix)]
    #[test]
    fn a_cut_result_is_saved_whole_and_its_elision_names_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let out_dir = dir.path().join("s1/out");
        let whole: String = (1..=20_000).map(|n| format!("{n}\n")).collect();
        assert!(whole.len() > MAX_TOOL_OUTPUT_BYTES);
        let mut out = ToolOutput::err(whole.clone());
        assert_eq!(out.full.as_deref(), Some(whole.as_str()));
        // A note Ryter adds after the cut stays after it.
        out.text.push_str("\n[Ryter] a note");
        let saved = save_full_output(
            &mut out,
            &out_dir,
            "call/1:x",
            &mut crate::redact::Redactor::new(false),
            u64::MAX,
        )
        .unwrap()
        .unwrap();
        let path = std::fs::canonicalize(out_dir.join("call_1_x.txt")).unwrap();
        assert_eq!(saved.path, path);
        assert_eq!(saved.bytes, whole.len() as u64);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), whole);
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&out_dir), 0o700);
        assert!(
            out.text
                .contains(&format!("the whole output is saved at {}", path.display())),
            "{}",
            out.text
        );
        assert!(out.text.contains("read_file it with offset and limit"));
        assert!(out.text.starts_with("1\n2\n"), "the head stays");
        assert!(
            out.text.ends_with("20000\n\n[Ryter] a note"),
            "the tail and the note stay"
        );
        assert!(out.text.len() < MAX_TOOL_OUTPUT_BYTES + 400);
        // Another call with the same id (a provider that sends none gets
        // `call_1` every round) gets a file of its own: the first, which
        // the model was pointed at, still holds what it was told.
        let other: String = (1..=20_000).map(|n| format!("other {n}\n")).collect();
        let mut again = ToolOutput::ok(other.clone());
        let second = save_full_output(
            &mut again,
            &out_dir,
            "call/1:x",
            &mut crate::redact::Redactor::new(false),
            u64::MAX,
        )
        .unwrap()
        .unwrap();
        let second_path = std::fs::canonicalize(out_dir.join("call_1_x-2.txt")).unwrap();
        assert_eq!(second.path, second_path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), whole);
        assert_eq!(std::fs::read_to_string(&second_path).unwrap(), other);
        assert_eq!(mode(&second_path), 0o600);
        assert!(
            again
                .text
                .contains(&format!("saved at {}", second_path.display())),
            "{}",
            again.text
        );
        let mut third = ToolOutput::ok(other.clone());
        let third = save_full_output(
            &mut third,
            &out_dir,
            "call/1:x",
            &mut crate::redact::Redactor::new(false),
            u64::MAX,
        )
        .unwrap()
        .unwrap();
        assert!(third.path.ends_with("call_1_x-3.txt"), "{:?}", third.path);
        // Small: nothing written, nothing said.
        let mut small = ToolOutput::ok("fine");
        assert!(small.full.is_none());
        assert!(
            save_full_output(
                &mut small,
                &dir.path().join("s2/out"),
                "c",
                &mut crate::redact::Redactor::new(false),
                u64::MAX,
            )
            .unwrap()
            .is_none()
        );
        assert!(!dir.path().join("s2/out").exists());
        assert_eq!(small.text, "fine");
    }

    /// A link left where a saved output goes is never written through:
    /// the output goes to a free name of its own.
    #[cfg(unix)]
    #[test]
    fn saving_an_output_never_writes_through_a_link() {
        let dir = TempDir::new().unwrap();
        let out_dir = dir.path().join("out");
        std::fs::create_dir_all(&out_dir).unwrap();
        let target = dir.path().join("target.txt");
        std::fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, out_dir.join("c1.txt")).unwrap();
        let mut out = ToolOutput::ok("x".repeat(MAX_TOOL_OUTPUT_BYTES + 10));
        let saved = save_full_output(
            &mut out,
            &out_dir,
            "c1",
            &mut crate::redact::Redactor::new(false),
            u64::MAX,
        )
        .unwrap()
        .unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        assert!(saved.path.ends_with("c1-2.txt"), "{:?}", saved.path);
        assert!(std::fs::symlink_metadata(&saved.path).unwrap().is_file());
        // A link that points nowhere is not followed into a new file.
        std::os::unix::fs::symlink(dir.path().join("made.txt"), out_dir.join("c2.txt")).unwrap();
        let mut out = ToolOutput::ok("x".repeat(MAX_TOOL_OUTPUT_BYTES + 10));
        let saved = save_full_output(
            &mut out,
            &out_dir,
            "c2",
            &mut crate::redact::Redactor::new(false),
            u64::MAX,
        )
        .unwrap()
        .unwrap();
        assert!(!dir.path().join("made.txt").exists());
        assert!(saved.path.ends_with("c2-2.txt"), "{:?}", saved.path);
    }

    /// A command that prints more than is kept in memory while it runs
    /// (`CAPTURE_BYTES`) is still saved whole: what memory drops goes to
    /// an unnamed file in the session's `out/` folder as it is read, and
    /// the saved file is every byte the command printed, stdout and
    /// stderr, in the order the text gives them. Without a session folder
    /// to spill to, the middle is gone, and nothing claims to be whole.
    #[cfg(unix)]
    #[test]
    fn a_command_past_the_capture_is_saved_whole() {
        let dir = TempDir::new().unwrap();
        let mut c = ctx(Role::Build, dir.path());
        c.notes_dir = dir.path().join("s1/notes");
        std::fs::create_dir_all(&c.notes_dir).unwrap();
        let out_dir = dir.path().join("s1/out");
        let cmd = "seq 1 400000; echo oops >&2; exit 3";
        let mut out = execute("bash", &json!({ "command": cmd }), &c).unwrap();
        let printed: String = (1..=400_000).map(|n| format!("{n}\n")).collect();
        assert!(printed.len() > shell::CAPTURE_BYTES);
        assert!(out.is_error);
        assert!(out.whole.is_some(), "spilled");
        let saved = save_full_output(
            &mut out,
            &out_dir,
            "big",
            &mut crate::redact::Redactor::new(false),
            u64::MAX,
        )
        .unwrap()
        .unwrap();
        let expected = format!("{printed}\noops\n[exit 3]");
        let got = std::fs::read_to_string(&saved.path).unwrap();
        assert_eq!(got.len(), expected.len());
        assert!(got == expected, "the saved file is not the whole output");
        assert_eq!(saved.bytes, expected.len() as u64);
        assert!(!got.contains("elided while reading"));
        assert!(
            out.text.contains("the whole output is saved at"),
            "{}",
            out.text
        );
        // The spill files had no names; only the saved output is there.
        let names: Vec<_> = std::fs::read_dir(&out_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["big.txt"]);
        // No session folder: no claim.
        let plain = ctx(Role::Build, dir.path());
        let out = execute("bash", &json!({ "command": "seq 1 400000" }), &plain).unwrap();
        assert!(out.full.is_none() && out.whole.is_none());
        assert!(out.text.contains("narrow the command"), "{}", out.text);
    }

    /// A secret a command prints in the middle of an output too long to
    /// keep in memory, spilled to disk while it ran and never in the
    /// model's copy, is masked in the saved file too: masked as the whole
    /// is copied, by the session's values, a known one and one found by
    /// its shape alike. Everything else is saved as it was printed.
    #[cfg(unix)]
    #[test]
    fn a_secret_in_the_spilled_middle_is_masked_in_the_saved_file() {
        let dir = TempDir::new().unwrap();
        let mut c = ctx(Role::Build, dir.path());
        c.notes_dir = dir.path().join("s1/notes");
        std::fs::create_dir_all(&c.notes_dir).unwrap();
        let out_dir = dir.path().join("s1/out");
        let token = format!("ghp_{}", "Ab3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dE3fG5");
        let known = "Xq7pLm2Rt9Vw4Ks8Zn3Bc6Hd1Fg5Jy0QaWeRtYuIo";
        let cmd =
            format!("seq 1 300000; echo 'token {token}'; echo 'db {known}'; seq 300001 600000");
        let mut out = execute("bash", &json!({ "command": cmd }), &c).unwrap();
        assert!(out.whole.is_some(), "spilled");
        // Both are in the middle: the model's copy never held them.
        assert!(!out.text.contains(&token) && !out.text.contains(known));
        let mut r = crate::redact::Redactor::new(true);
        r.learn_env([("DB_PASSWORD".to_string(), known.to_string())]);
        r.mask_output(&mut out);
        let saved = save_full_output(&mut out, &out_dir, "big", &mut r, u64::MAX)
            .unwrap()
            .unwrap();
        let got = std::fs::read_to_string(&saved.path).unwrap();
        assert!(!got.contains(&token), "the token is saved unmasked");
        assert!(!got.contains(known), "the known value is saved unmasked");
        assert!(got.contains("\ntoken «secret:1»\n"), "found by its shape");
        assert!(got.contains("\ndb «secret:DB_PASSWORD»\n"), "known");
        let numbers: String = (1..=600_000).map(|n| format!("{n}\n")).collect();
        let without = got
            .replace("token «secret:1»\n", "")
            .replace("db «secret:DB_PASSWORD»\n", "");
        assert!(without == numbers, "the rest is not as it was printed");
        assert_eq!(saved.bytes, got.len() as u64);
    }

    /// Only the project's own ignore files count (#242): a `.gitignore`
    /// in a folder above the project, which the walk once read too even
    /// outside a git repository, hides nothing from grep, glob or the @
    /// list. A walk that starts below the project's top still honours the
    /// files between the top and its start.
    #[test]
    fn a_gitignore_above_the_project_hides_nothing() {
        let dir = TempDir::new().unwrap();
        let outer = dir.path().join("outer");
        let proj = outer.join("proj");
        std::fs::create_dir_all(proj.join("sub/deep")).unwrap();
        std::fs::write(outer.join(".gitignore"), "*.log\nproj/\n").unwrap();
        std::fs::write(proj.join(".gitignore"), "*.tmp\n").unwrap();
        std::fs::write(proj.join("sub/.gitignore"), "skip/\n").unwrap();
        std::fs::write(proj.join("app.log"), "needle\n").unwrap();
        std::fs::write(proj.join("sub/deep/x.log"), "needle\n").unwrap();
        std::fs::write(proj.join("sub/deep/x.tmp"), "needle\n").unwrap();
        std::fs::create_dir_all(proj.join("sub/deep/skip")).unwrap();
        std::fs::write(proj.join("sub/deep/skip/y.rs"), "needle\n").unwrap();
        let c = ctx(Role::Build, &proj);
        let found = execute("grep", &json!({"pattern": "needle", "output": "files"}), &c).unwrap();
        assert!(found.text.contains("app.log"), "{}", found.text);
        assert!(found.text.contains("x.log"), "{}", found.text);
        assert!(!found.text.contains("x.tmp"), "{}", found.text);
        // From below the top: the top's and sub's files still count.
        let found = execute(
            "grep",
            &json!({"pattern": "needle", "path": "sub/deep", "output": "files"}),
            &c,
        )
        .unwrap();
        assert!(found.text.contains("x.log"), "{}", found.text);
        assert!(!found.text.contains("x.tmp"), "{}", found.text);
        assert!(!found.text.contains("y.rs"), "{}", found.text);
        let globbed = execute("glob", &json!({"pattern": "**/*.log"}), &c).unwrap();
        assert!(globbed.text.contains("app.log"), "{}", globbed.text);
        assert!(globbed.text.contains("sub/deep/x.log"), "{}", globbed.text);
        let globbed = execute("glob", &json!({"pattern": "sub/deep/*"}), &c).unwrap();
        assert!(globbed.text.contains("sub/deep/x.log"), "{}", globbed.text);
        assert!(
            !globbed.text.contains("sub/deep/x.tmp\n"),
            "{}",
            globbed.text
        );
        let listed = crate::mention::index(&proj);
        assert!(listed.contains(&"app.log".to_string()), "{listed:?}");
        assert!(
            !listed.contains(&"sub/deep/x.tmp".to_string()),
            "{listed:?}"
        );
    }

    /// Ryter run in a subfolder of a git repository: the repository's own
    /// `.gitignore` and `.git/info/exclude` at its top are the project's,
    /// and still leave out what they name for grep, glob and the @ list.
    /// A `.gitignore` above the repository still hides nothing.
    #[test]
    fn a_repositorys_gitignore_above_the_workspace_still_counts() {
        let dir = TempDir::new().unwrap();
        let above = dir.path().join("above");
        let repo = above.join("repo");
        let web = repo.join("web");
        std::fs::create_dir_all(repo.join(".git/info")).unwrap();
        std::fs::create_dir_all(web.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(web.join("src")).unwrap();
        std::fs::write(above.join(".gitignore"), "*.rs\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
        std::fs::write(repo.join(".git/info/exclude"), "*.secretlog\n").unwrap();
        std::fs::write(web.join("node_modules/pkg/index.js"), "needle\n").unwrap();
        std::fs::write(web.join("src/app.js"), "needle\n").unwrap();
        std::fs::write(web.join("src/lib.rs"), "needle\n").unwrap();
        std::fs::write(web.join("src/x.secretlog"), "needle\n").unwrap();
        let c = ctx(Role::Build, &web);
        for args in [
            json!({"pattern": "needle", "output": "files"}),
            json!({"pattern": "needle", "path": "src", "output": "files"}),
        ] {
            let found = execute("grep", &args, &c).unwrap();
            assert!(found.text.contains("app.js"), "{}", found.text);
            assert!(found.text.contains("lib.rs"), "{}", found.text);
            assert!(!found.text.contains("index.js"), "{}", found.text);
            assert!(!found.text.contains("secretlog"), "{}", found.text);
        }
        let globbed = execute("glob", &json!({"pattern": "**/*.js"}), &c).unwrap();
        assert!(globbed.text.contains("src/app.js"), "{}", globbed.text);
        assert!(
            !globbed.text.contains("node_modules/pkg/index.js\n"),
            "{}",
            globbed.text
        );
        let listed = crate::mention::index(&web);
        assert!(listed.contains(&"src/app.js".to_string()), "{listed:?}");
        assert!(listed.contains(&"src/lib.rs".to_string()), "{listed:?}");
        assert!(
            !listed.iter().any(|f| f.starts_with("node_modules")),
            "{listed:?}"
        );
        assert!(
            !listed.contains(&"src/x.secretlog".to_string()),
            "{listed:?}"
        );
    }

    /// A multibyte file must not panic the head/tail split.
    #[test]
    fn capping_respects_char_boundaries() {
        let text = "é".repeat(MAX_TOOL_OUTPUT_BYTES);
        let capped = cap_output(text);
        assert!(capped.contains("elided"));
        assert!(capped.len() < MAX_TOOL_OUTPUT_BYTES + 200);
    }

    #[test]
    fn oversized_lines_have_bounded_results_and_do_not_hide_later_matches() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Build, dir.path());
        let path = dir.path().join("huge.txt");
        let mut file = std::fs::File::create(&path).unwrap();
        use std::io::Write;
        for _ in 0..1000 {
            file.write_all(&[b'x'; 8192]).unwrap();
        }
        file.write_all(b"\nneedle after giant line\n").unwrap();
        let first = execute("read_file", &json!({"path": "huge.txt", "limit": 1}), &c).unwrap();
        assert!(first.text.len() < MAX_TOOL_OUTPUT_BYTES + 256);
        assert!(first.text.contains("remaining bytes were skipped"));
        assert!(first.text.contains("offset 2"));
        let next = execute("read_file", &json!({"path": "huge.txt", "offset": 2}), &c).unwrap();
        assert!(next.text.contains("   2|needle after giant line"));
        let search = execute("grep", &json!({"pattern": "needle"}), &c).unwrap();
        assert!(search.text.contains("huge.txt:2:needle after giant line"));
        assert!(search.text.contains("skipped 1 lines over 64000 bytes"));
        let no_hit = execute("grep", &json!({"pattern": "not present"}), &c).unwrap();
        assert!(no_hit.text.contains("results may be incomplete"));
        let edit = execute(
            "write",
            &json!({"path": "huge.txt", "content": "replacement"}),
            &c,
        );
        assert!(edit.is_err());
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            8_192_000 + b"\nneedle after giant line\n".len() as u64
        );
    }

    #[test]
    fn read_file_pages_a_long_file() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Build, dir.path());
        let body: String = (1..=5_000).map(|i| format!("line {i}\n")).collect();
        std::fs::write(dir.path().join("long.txt"), body).unwrap();

        let first = execute("read_file", &json!({"path": "long.txt"}), &c).unwrap();
        assert!(first.text.contains("   1|line 1"));
        assert!(first.text.contains("2000|line 2000"));
        assert!(!first.text.contains("line 2001"));
        assert!(
            first.text.contains("offset 2001"),
            "must say how to continue: {}",
            first.text
        );

        let next = execute(
            "read_file",
            &json!({"path": "long.txt", "offset": 2001, "limit": 3}),
            &c,
        )
        .unwrap();
        assert!(next.text.contains("2001|line 2001"));
        assert!(next.text.contains("2003|line 2003"));
        assert!(!next.text.contains("line 2004"));

        // A short file is returned whole, with no continuation note.
        std::fs::write(dir.path().join("short.txt"), "a\nb\n").unwrap();
        let short = execute("read_file", &json!({"path": "short.txt"}), &c).unwrap();
        assert!(!short.text.contains("more lines"), "{}", short.text);
    }

    /// 30s was below a cold build, so the auditor could not run its own
    /// allowlist. The ceiling is per-command and clamped.
    #[test]
    fn bash_timeout_is_raisable_and_clamped() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Build, dir.path());
        let out = execute(
            "bash",
            &json!({"command": "sleep 2", "timeout_secs": 1}),
            &c,
        )
        .unwrap();
        assert!(out.is_error);
        assert!(out.text.contains("timed out after 1s"), "{}", out.text);
        // A command inside the default budget is unaffected.
        let ok = execute("bash", &json!({"command": "echo hi"}), &c).unwrap();
        assert!(!ok.is_error);
        assert_eq!(ok.text.trim(), "hi");
    }

    /// `-lc` sourced the user's profile on every call; `-c` does not.
    #[test]
    fn bash_is_not_a_login_shell() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Build, dir.path());
        let out = execute(
            "bash",
            &json!({"command": "shopt -q login_shell; echo $?"}),
            &c,
        )
        .unwrap();
        assert_eq!(out.text.trim(), "1", "should not be a login shell");
    }

    /// Scratch space outside the project is written without a question, in
    /// any hat, with nobody there to ask.
    #[test]
    fn scratch_space_is_written_without_asking() {
        let dir = TempDir::new().unwrap();
        // A folder of scratch space with an ordinary name: a hidden one
        // beside the project is where tools look for configuration.
        let outside = tempfile::Builder::new()
            .prefix("ryter-scratch-")
            .tempdir()
            .unwrap();
        for role in [Role::Build, Role::Plan] {
            let target = outside.path().join(format!("{role}.txt"));
            let args = json!({"path": target.to_string_lossy(), "content": "hi"});
            let out = gated_execute("write", &args, &ctx(role, dir.path())).unwrap();
            assert!(!out.is_error, "{role:?}: {out:?}");
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "hi");
        }
    }

    /// The project's own `.env` is written with a yes every time: an
    /// approved plan, "allow all" and --always-approve don't cover it,
    /// headless says so, and what was written is never read back.
    #[test]
    fn the_projects_env_is_written_with_a_yes_every_time() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(".env.example"), "DB_PASSWORD=\n").unwrap();
        let args = json!({"path": ".env", "content": "DB_PASSWORD=localdev\n"});
        let mut c = ctx(Role::Build, dir.path());
        c.always_approve = true;
        c.allowed.lock().unwrap().insert("edit".into());
        let out = gated_execute("write", &args, &c).unwrap();
        assert!(out.is_error && out.text.contains("secret file"), "{out:?}");
        assert!(!dir.path().join(".env").exists());
        let (io, rx) = crate::user_io::UserIo::pair();
        c.user_io = Some(io);
        let asked = std::thread::spawn(move || match rx.recv().unwrap() {
            crate::user_io::UserRequest::Permission { tool, reply, .. } => {
                let _ = reply.send(crate::user_io::Permission::Allow);
                tool
            }
            _ => String::new(),
        });
        let out = gated_execute("write", &args, &c).unwrap();
        assert!(!out.is_error, "{out:?}");
        assert!(
            asked.join().unwrap().ends_with(SECRET),
            "the prompt says what"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".env")).unwrap(),
            "DB_PASSWORD=localdev\n"
        );
        // Written, not read: the result names the file and its length only.
        assert!(!out.text.contains("localdev"), "{out:?}");
        let read = gated_execute("read_file", &json!({"path": ".env"}), &c).unwrap();
        assert!(read.is_error, "{read:?}");
        // No other hat is asked: it is refused.
        let out = gated_execute("write", &args, &ctx(Role::Plan, dir.path())).unwrap();
        assert!(out.is_error, "{out:?}");
    }

    /// "Allow all" and --always-approve don't reach the rest of the
    /// machine: headless says so, and a person is asked each time, told
    /// where.
    #[test]
    fn outside_writes_need_a_yes_every_time() {
        let dir = TempDir::new().unwrap();
        let args = json!({"path": "/opt/ryter-not-here/scratch.txt", "content": "hi"});
        let mut c = ctx(Role::Build, dir.path());
        c.always_approve = true;
        c.allowed.lock().unwrap().insert("edit".into());
        let out = gated_execute("write", &args, &c).unwrap();
        assert!(
            out.is_error && out.text.contains("outside the project"),
            "{out:?}"
        );
        let (io, rx) = crate::user_io::UserIo::pair();
        c.user_io = Some(io);
        let asked = std::thread::spawn(move || match rx.recv().unwrap() {
            crate::user_io::UserRequest::Permission { tool, reply, .. } => {
                let _ = reply.send(crate::user_io::Permission::Deny(None));
                tool
            }
            _ => String::new(),
        });
        let out = gated_execute("write", &args, &c).unwrap();
        assert!(
            out.is_error && out.text.contains("denied by user"),
            "{out:?}"
        );
        assert!(
            asked.join().unwrap().ends_with(OUTSIDE),
            "the prompt says where"
        );
        // No other hat is asked: it is refused.
        let out = gated_execute("write", &args, &ctx(Role::Plan, dir.path())).unwrap();
        assert!(out.is_error, "{out:?}");
    }

    /// `.ryterignore` narrows grep, glob and list_dir, beside
    /// `.gitignore`; `.aiderignore` and `.cursorignore` only when asked
    /// for; nothing when turned off. It is not a security boundary: a file
    /// it names is still read by name.
    #[test]
    fn ryterignore_narrows_grep_glob_and_list_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("fixtures")).unwrap();
        std::fs::write(root.join("src/main.rs"), "needle\n").unwrap();
        std::fs::write(root.join("src/gen.rs"), "needle\n").unwrap();
        std::fs::write(root.join("fixtures/big.rs"), "needle\n").unwrap();
        std::fs::write(root.join("cursor.rs"), "needle\n").unwrap();
        std::fs::write(root.join(".ryterignore"), "fixtures/\nsrc/gen.rs\n").unwrap();
        std::fs::write(root.join(".cursorignore"), "cursor.rs\n").unwrap();
        let run = |c: &ToolContext, tool: &str, args: Value| {
            let out = gated_execute(tool, &args, c).unwrap();
            assert!(!out.is_error, "{tool}: {}", out.text);
            out.text
        };
        let grep =
            |c: &ToolContext| run(c, "grep", json!({"pattern": "needle", "output": "files"}));
        let glob = |c: &ToolContext| run(c, "glob", json!({"pattern": "**/*.rs"}));
        let list = |c: &ToolContext, p: &str| run(c, "list_dir", json!({"path": p}));

        // On, as by default.
        let c = ctx(Role::Plan, root);
        assert!(c.ignores.ryterignore && !c.ignores.others);
        let found = grep(&c);
        assert!(
            found.contains("src/main.rs") && found.contains("cursor.rs"),
            "{found}"
        );
        assert!(
            !found.contains("gen.rs") && !found.contains("fixtures"),
            "{found}"
        );
        let globbed = glob(&c);
        assert!(globbed.contains("src/main.rs"), "{globbed}");
        assert!(
            !globbed.contains("gen.rs") && !globbed.contains("fixtures"),
            "{globbed}"
        );
        let top = list(&c, ".");
        assert!(top.contains("src/") && !top.contains("fixtures"), "{top}");
        assert!(top.ends_with("… 1 more left out by .ryterignore"), "{top}");
        let src = list(&c, "src");
        assert_eq!(src, "main.rs\n… 1 more left out by .ryterignore");
        // Nothing found but what it hides: not offered as .gitignore's.
        assert_eq!(
            run(&c, "glob", json!({"pattern": "**/gen.rs"})),
            "(no file matches `**/gen.rs`)"
        );
        // Not a security boundary: a path named outright is still read,
        // and a folder named outright looked in, as for .gitignore.
        assert_eq!(
            run(&c, "glob", json!({"pattern": "fixtures/*.rs"})),
            "fixtures/big.rs"
        );
        assert!(run(&c, "read_file", json!({"path": "src/gen.rs"})).contains("needle"));
        assert!(run(&c, "list_dir", json!({"path": "fixtures"})).contains("big.rs"));

        // The other tools' files too.
        let mut c = ctx(Role::Plan, root);
        c.ignores.others = true;
        assert!(!grep(&c).contains("cursor.rs"));
        assert!(!glob(&c).contains("cursor.rs"));
        assert!(
            list(&c, ".")
                .ends_with("… 2 more left out by .ryterignore, .aiderignore, .cursorignore")
        );

        // Off: everything, as before.
        let mut c = ctx(Role::Plan, root);
        c.ignores = crate::ryterignore::Ignores::NONE;
        let found = grep(&c);
        assert!(
            found.contains("gen.rs") && found.contains("fixtures/big.rs"),
            "{found}"
        );
        assert!(glob(&c).contains("fixtures/big.rs"));
        assert!(!list(&c, ".").contains("left out"));
    }

    /// A listing with nothing in it says so. An empty answer for a new
    /// project's folder was taken for a listing that had failed: the model
    /// tried `glob`, then a shell command the plan hat refused.
    #[test]
    fn an_empty_listing_says_it_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(Role::Plan, dir.path());
        // `ctx` keeps its notes in a hidden folder of the project.
        let list = |c: &ToolContext| gated_execute("list_dir", &json!({"path": "."}), c).unwrap();
        let out = list(&c);
        assert!(!out.is_error, "{out:?}");
        assert_eq!(
            out.text,
            "(empty but for 1 hidden entry, whose name starts with `.`)"
        );
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        assert!(list(&c).text.contains("2 hidden entries"));
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let out = gated_execute("list_dir", &json!({"path": "src"}), &c).unwrap();
        assert_eq!(out.text, "(empty folder)");
        assert_eq!(list(&c).text, "src/");

        let glob = |pattern: &str| {
            gated_execute("glob", &json!({"pattern": pattern}), &c)
                .unwrap()
                .text
        };
        assert_eq!(glob("*.rs"), "(no file matches `*.rs`)");
        std::fs::write(dir.path().join("src/main.rs"), "").unwrap();
        assert_eq!(glob("src/*.rs"), "src/main.rs");
    }

    /// A command as root: the user is asked on a card of its own, whatever
    /// the session allows, and on a yes it runs with Ryter's `sudo` first on
    /// its `PATH` and the askpass named. A stand-in sudo says what it was
    /// run with; no real one runs.
    #[cfg(unix)]
    #[test]
    fn a_root_command_asks_every_time_and_runs_with_the_askpass() {
        struct Nobody;
        impl crate::sudo::PasswordSource for Nobody {
            fn password(&self, _prompt: &str, _again: bool) -> Option<crate::sudo::Typed> {
                None
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let stand_in = home.path().join("stand-in-sudo");
        crate::testing::write_executable(
            &stand_in,
            "#!/bin/sh\necho \"ran: $*\"\necho \"askpass: ${SUDO_ASKPASS##*/}\"\n",
            0o700,
        );
        let askpass = std::sync::Arc::new(
            crate::sudo::Askpass::start_with(home.path(), std::sync::Arc::new(Nobody), &stand_in)
                .unwrap(),
        );
        let args = json!({ "command": "sudo ldconfig -v" });
        for (always, yolo, yes) in [
            (false, false, true),
            (true, false, true),
            (true, true, true),
            (true, true, false),
        ] {
            let (io, rx) = crate::user_io::UserIo::pair();
            io.set_askpass(askpass.clone());
            let mut c = ctx(Role::Build, dir.path());
            c.user_io = Some(io);
            c.always_approve = always;
            c.yolo = yolo;
            let asked = std::thread::spawn(move || match rx.recv().unwrap() {
                crate::user_io::UserRequest::Permission {
                    tool,
                    strict,
                    scope,
                    reply,
                    ..
                } => {
                    let _ = reply.send(if yes {
                        crate::user_io::Permission::Allow
                    } else {
                        crate::user_io::Permission::Deny(None)
                    });
                    (tool, strict, scope)
                }
                _ => Default::default(),
            });
            let out = gated_execute("bash", &args, &c).unwrap();
            let (tool, strict, scope) = asked.join().unwrap();
            assert!(tool.ends_with(AS_ROOT), "the card says it is root: {tool}");
            assert!(strict && scope.is_none(), "y only, and no always");
            if yes {
                assert!(!out.is_error, "{out:?}");
                assert!(out.text.contains("ran: -A ldconfig -v"), "{out:?}");
                assert!(
                    out.text
                        .contains(&format!("askpass: {}", crate::sudo::HELPER_NAME)),
                    "{out:?}"
                );
            } else {
                assert!(
                    out.is_error && out.text.contains("denied by user"),
                    "{out:?}"
                );
            }
        }
        // Nobody to ask: refused, and no flag changes that.
        let mut c = ctx(Role::Build, dir.path());
        c.always_approve = true;
        c.yolo = true;
        let out = gated_execute("bash", &args, &c).unwrap();
        assert!(out.is_error && out.text.contains("headless"), "{out:?}");
        // An ordinary command is given none of it.
        let out = gated_execute(
            "bash",
            &json!({ "command": "echo \"askpass: [$SUDO_ASKPASS] [$RYTER_ASKPASS_SOCK]\"" }),
            &c,
        )
        .unwrap();
        assert!(out.text.contains("askpass: [] []"), "{out:?}");
    }

    /// Inline code runs in the build hat. The review hat, refused it, is
    /// told which hats run it and what it may run itself; a shell handed a
    /// command as text is refused in both, and told why.
    #[test]
    fn inline_code_runs_in_the_build_hat_and_the_refusals_say_why() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Build, dir.path());
        let out =
            gated_execute("bash", &json!({ "command": "python3 -c 'print(6*7)'" }), &c).unwrap();
        assert!(!out.is_error && out.text.contains("42"), "{out:?}");
        let out = gated_execute("bash", &json!({ "command": "bash -c 'echo hi'" }), &c).unwrap();
        assert!(
            out.is_error && out.text.contains("shell handed a command"),
            "{out:?}"
        );
        let r = ctx(Role::Plan, dir.path());
        let out =
            gated_execute("bash", &json!({ "command": "python3 -c 'print(1)'" }), &r).unwrap();
        assert!(out.is_error && out.text.contains("build"), "{out:?}");
        // Other refusals keep the general wording.
        let out = gated_execute("bash", &json!({ "command": "chown root x" }), &c).unwrap();
        assert!(out.text.contains("outside policy"), "{out:?}");
    }

    /// A web tool refused says why: off, where it is turned on; on, who
    /// may use it.
    #[test]
    fn a_web_refusal_says_off_or_whose() {
        let dir = TempDir::new().unwrap();
        let mut c = ctx(Role::Build, dir.path());
        c.web = true;
        let out = gated_execute("web_search", &json!({"query": "x"}), &c).unwrap();
        assert!(
            out.is_error && out.text.contains("plan mode's tool"),
            "{out:?}"
        );
        let mut c = ctx(Role::Plan, dir.path());
        c.web = false;
        let out = gated_execute("web_fetch", &json!({"url": "https://example.com"}), &c).unwrap();
        assert!(
            out.is_error
                && out.text.contains("[features] web = false")
                && out.text.contains("/settings")
                && !out.text.contains("config.toml"),
            "{out:?}"
        );
        let mut c = ctx(Role::Build, dir.path());
        c.web = false;
        let out = gated_execute("web_search", &json!({"query": "x"}), &c).unwrap();
        assert!(
            out.text.contains("/settings") && out.text.contains("plan mode's tool"),
            "{out:?}"
        );
    }

    /// The build and scribe hats are refused `check_package` with a note
    /// naming the hats that ask it, not a note about its arguments.
    #[test]
    fn a_package_check_from_the_wrong_hat_names_who_asks() {
        let dir = TempDir::new().unwrap();
        for role in [Role::Build, Role::Scribe, Role::Audit] {
            let c = ctx(role, dir.path());
            let out = gated_execute(
                "check_package",
                &json!({"ecosystem": "npm", "name": "fastify"}),
                &c,
            )
            .unwrap();
            assert!(
                out.is_error && out.text.contains("plan mode's question"),
                "{role:?}: {out:?}"
            );
        }
    }

    /// Yolo: every question is a yes, the rest of the machine and the
    /// project's `.env` included; a refusal is still a refusal.
    #[test]
    fn yolo_answers_every_question_and_refuses_what_is_refused() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("gone.txt"), "x").unwrap();
        let outside = TempDir::new().unwrap();
        let mut c = ctx(Role::Build, dir.path());
        c.yolo = true;
        for (name, args) in [
            ("bash", json!({"command": "rm gone.txt"})),
            ("write", json!({"path": ".env", "content": "A=1\n"})),
            (
                "write",
                json!({"path": outside.path().join("x.txt").to_string_lossy(), "content": "hi"}),
            ),
        ] {
            let out = gated_execute(name, &args, &c).unwrap();
            assert!(!out.is_error, "{name}: {out:?}");
        }
        assert!(!dir.path().join("gone.txt").exists());
        assert!(dir.path().join(".env").exists());
        assert!(outside.path().join("x.txt").exists());
        for cmd in ["sudo ls", "cat .env", "cat ~/.ssh/id_rsa"] {
            let out = gated_execute("bash", &json!({"command": cmd}), &c).unwrap();
            assert!(out.is_error, "{cmd}: {out:?}");
        }
    }

    /// The hats that look refuse a command because they look, not because
    /// it changes anything: the refusal says what they may run, and which
    /// key reaches the build hat. A `GET` of the product was refused as a
    /// command that changes things.
    #[test]
    fn the_looking_hats_say_they_only_look() {
        let dir = TempDir::new().unwrap();
        {
            let (role, key) = (Role::Plan, "Tab");
            let out = gated_execute(
                "bash",
                &json!({ "command": ".venv/bin/tasks add x" }),
                &ctx(role, dir.path()),
            )
            .unwrap();
            assert!(out.is_error, "{out:?}");
            assert!(out.text.contains("mode only looks"), "{out:?}");
            assert!(out.text.contains("curl GET/HEAD"), "{out:?}");
            assert!(out.text.contains(key), "{out:?}");
            assert!(!out.text.contains("change things"), "{out:?}");
        }
    }

    #[test]
    fn a_failing_tool_is_an_error_result_not_a_dead_task() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Build, dir.path());
        let missing = gated_execute("read_file", &json!({"path": "not/yet.py"}), &c).unwrap();
        assert!(missing.is_error, "{missing:?}");
        std::fs::write(dir.path().join("x.pyc"), [0xff_u8, 0xfe, 0x00, 0x01]).unwrap();
        let binary = gated_execute("read_file", &json!({"path": "x.pyc"}), &c).unwrap();
        assert!(
            binary.is_error && binary.text.contains("not a text file"),
            "{binary:?}"
        );
    }

    #[test]
    fn ask_is_fail_closed_without_tui() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Build, dir.path());
        let out = gated_execute(
            "bash",
            &json!({"command": "rm -rf /nonexistent-ryter-ask-fixture"}),
            &c,
        )
        .unwrap();
        assert!(out.is_error);
        assert!(out.text.contains("--always-approve"), "{out:?}");
    }

    #[test]
    fn permission_allow_from_user_io() {
        let dir = TempDir::new().unwrap();
        let (io, rx) = crate::user_io::UserIo::pair();
        let mut c = ctx(Role::Build, dir.path());
        c.user_io = Some(io);
        let worker = std::thread::spawn(move || {
            gated_execute(
                "bash",
                &json!({"command": "rm -rf /nonexistent-ryter-ask-fixture"}),
                &c,
            )
            .unwrap()
        });
        match rx.recv_timeout(std::time::Duration::from_secs(2)) {
            Ok(crate::user_io::UserRequest::Permission { reply, .. }) => {
                reply.send(crate::user_io::Permission::Allow).unwrap();
            }
            other => panic!("expected permission prompt, got {other:?}"),
        }
        let out = worker.join().unwrap();
        assert!(!out.is_error, "{out:?}");
    }

    /// Silence on the card is not `denied by user`: the model must not
    /// treat AFK as a no.
    #[test]
    fn permission_wait_timeout_is_not_denied_by_user() {
        let dir = TempDir::new().unwrap();
        let (io, rx) = crate::user_io::UserIo::pair();
        let mut c = ctx(Role::Build, dir.path());
        c.user_io = Some(io.clone());
        let worker = std::thread::spawn(move || {
            let _short = crate::user_io::ShortWait::ms(80);
            gated_execute(
                "bash",
                &json!({"command": "rm -rf /nonexistent-ryter-timeout-fixture"}),
                &c,
            )
            .unwrap()
        });
        let held = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        let out = worker.join().unwrap();
        drop(held);
        assert!(out.is_error, "{out:?}");
        assert!(
            out.text.contains("timed out waiting for user") && out.text.contains("not a denial"),
            "{out:?}"
        );
        assert!(!out.text.contains("denied by user"), "{out:?}");
        let asked = io.take_asked();
        assert_eq!(asked[0].answer, "timeout", "{asked:?}");
    }

    #[test]
    fn ask_user_needs_tui() {
        let dir = TempDir::new().unwrap();
        let c = ctx(Role::Plan, dir.path());
        let out = gated_execute("ask_user", &json!({"question": "ok?"}), &c).unwrap();
        assert!(out.is_error);
        assert!(out.text.contains("TUI"), "{out:?}");
    }

    /// `ask_user` with fields puts a form up, in the fields' order, and
    /// the model gets the answers as JSON by name; a declined form is a
    /// refusal it is told not to ask again.
    #[test]
    fn ask_user_with_fields_is_a_form() {
        let dir = TempDir::new().unwrap();
        let mut c = ctx(Role::Plan, dir.path());
        let (io, rx) = crate::user_io::UserIo::pair();
        c.user_io = Some(io);
        let screen = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for answer in [true, false] {
                let Ok(crate::user_io::UserRequest::Form {
                    title,
                    message,
                    form,
                    reply,
                }) = rx.recv()
                else {
                    panic!("a form")
                };
                asked.push((
                    title,
                    message,
                    form.fields.len(),
                    form.fields[0].name.clone(),
                ));
                let r = if answer {
                    let typed = json!({"size": "m", "count": "2"});
                    crate::form::FormReply::Accept(form.check(typed.as_object().unwrap()).unwrap())
                } else {
                    crate::form::FormReply::Decline
                };
                reply.send(r).unwrap();
            }
            asked
        });
        let args = json!({"question": "Which?", "fields": [
            {"name": "size", "type": "choice", "options": ["s", "m"], "required": true},
            {"name": "count", "type": "integer"}
        ]});
        let out = gated_execute("ask_user", &args, &c).unwrap();
        assert!(!out.is_error, "{out:?}");
        assert_eq!(out.text, r#"{"count":2,"size":"m"}"#);
        let out = gated_execute("ask_user", &args, &c).unwrap();
        assert!(out.is_error && out.text.contains("declined"), "{out:?}");
        let asked = screen.join().unwrap();
        assert_eq!(
            asked[0],
            (None, "Which?".to_string(), 2, "size".to_string())
        );
        let bad = gated_execute(
            "ask_user",
            &json!({"question": "x", "fields": [{"name": "a", "type": "list"}]}),
            &c,
        )
        .unwrap();
        assert!(bad.is_error && bad.text.contains("type list"), "{bad:?}");
    }
}

#[cfg(test)]
mod edit_tests {
    use super::*;
    use serde_json::json;

    fn edit(root: &std::path::Path, old: &str, new: &str) -> ToolOutput {
        let c = tests::ctx(Role::Build, root);
        execute(
            "search_replace",
            &json!({"path": "f.txt", "old_string": old, "new_string": new}),
            &c,
        )
        .unwrap()
    }

    /// Several replacements in one call are made in order, each on what the
    /// one before left, in one write with one diff (#127).
    #[test]
    fn several_edits_to_one_file_go_in_order() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("f.txt"), "alpha\nbeta\ngamma\n").unwrap();
        let c = tests::ctx(Role::Build, dir.path());
        let args = json!({"path": "f.txt", "edits": [
            {"old_string": "alpha", "new_string": "ALPHA"},
            {"old_string": "gamma", "new_string": "gamma\ndelta"},
            // Made on what the first left.
            {"old_string": "ALPHA\nbeta", "new_string": "ALPHA\nBETA"},
        ]});
        assert_eq!(
            fs::preview("search_replace", &args, &c).map(|d| d.added),
            Some(3)
        );
        let out = execute("search_replace", &args, &c).unwrap();
        assert!(!out.is_error, "{}", out.text);
        assert!(out.text.contains("(3 edits)"), "{}", out.text);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("f.txt")).unwrap(),
            "ALPHA\nBETA\ngamma\ndelta\n"
        );
        let diff = out.diff.unwrap();
        assert_eq!((diff.added, diff.removed), (3, 2));
        // A lone pair beside edits goes first.
        let both = json!({"path": "f.txt", "old_string": "BETA", "new_string": "b",
            "edits": [{"old_string": "ALPHA\nb", "new_string": "a\nb"}]});
        assert!(!execute("search_replace", &both, &c).unwrap().is_error);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("f.txt")).unwrap(),
            "a\nb\ngamma\ndelta\n"
        );
    }

    /// One edit that does not apply and none is made: the file is as it
    /// was, and the model is told which edit and why.
    #[test]
    fn several_edits_are_all_made_or_none() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("f.txt"), "one\ntwo\ntwo\n").unwrap();
        let c = tests::ctx(Role::Build, dir.path());
        for (edits, said) in [
            (
                json!([{"old_string": "one", "new_string": "1"}, {"old_string": "nine", "new_string": "9"}]),
                "edit 2 of 2: old_string not found",
            ),
            (
                json!([{"old_string": "one", "new_string": "1"}, {"old_string": "two", "new_string": "2"}]),
                "edit 2 of 2: old_string matched 2 times",
            ),
            (
                json!([{"old_string": "one", "new_string": "one"}]),
                "the same",
            ),
        ] {
            let out = execute(
                "search_replace",
                &json!({"path": "f.txt", "edits": edits}),
                &c,
            )
            .unwrap();
            assert!(out.is_error);
            assert!(out.text.contains(said), "{said}: {}", out.text);
            assert_eq!(
                std::fs::read_to_string(dir.path().join("f.txt")).unwrap(),
                "one\ntwo\ntwo\n"
            );
        }
        for bad in [json!([]), json!("x"), json!([{"old_string": "one"}])] {
            let r = execute(
                "search_replace",
                &json!({"path": "f.txt", "edits": bad}),
                &c,
            );
            assert!(r.is_err(), "{bad}");
        }
    }

    /// A miss says where to look, a repeat says which lines, a no-op is
    /// refused: each gives the model a way forward instead of a retry.
    #[test]
    fn edits_that_cannot_apply_say_why_and_where() {
        let dir = tempfile::TempDir::new().unwrap();
        let f = dir.path().join("f.txt");
        std::fs::write(&f, "fn a() {\n    one();\n}\nfn b() {\n    one();\n}\n").unwrap();
        let out = edit(dir.path(), "fn a() {\n  one();\n}", "fn a() {}");
        assert!(out.is_error);
        assert!(out.text.contains("first line is at line 1"), "{}", out.text);
        let out = edit(dir.path(), "    one();", "    two();");
        assert!(
            out.text.contains("matched 2 times (lines 2, 5)"),
            "{}",
            out.text
        );
        let out = edit(dir.path(), "fn b()", "fn b()");
        assert!(
            out.is_error && out.text.contains("the same"),
            "{}",
            out.text
        );
        let out = edit(dir.path(), "nothing like this", "x");
        assert!(out.text.contains("read it again"), "{}", out.text);
    }

    /// The person approving an edit sees the change it would make, whole:
    /// the prompt's one-line summary is cut at 160 characters.
    #[test]
    fn an_edit_asks_with_the_change_it_would_make() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("f.txt"), "keep\nold\n").unwrap();
        let mut c = tests::ctx(Role::Build, dir.path());
        c.permissions = Arc::new(crate::permissions::Permissions {
            edit: Some(crate::permissions::Answer::Ask),
            ..Default::default()
        });
        let (io, rx) = crate::user_io::UserIo::pair();
        c.user_io = Some(io);
        let long: String = (0..40)
            .map(|i| format!("line {i} of the new text\n"))
            .collect();
        let args = json!({"path": "f.txt", "old_string": "old\n", "new_string": long});
        let t = std::thread::spawn(move || match rx.recv().unwrap() {
            crate::user_io::UserRequest::Permission { preview, reply, .. } => {
                let _ = reply.send(crate::user_io::Permission::Deny(None));
                preview
            }
            _ => None,
        });
        let out = gated_execute("search_replace", &args, &c).unwrap();
        assert!(out.is_error, "denied");
        let d = t.join().unwrap().expect("a preview");
        assert_eq!((d.added, d.removed), (40, 1));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("f.txt")).unwrap(),
            "keep\nold\n"
        );
    }

    /// `read_file` shows a CRLF file without its `\r`; an edit quoting what
    /// it showed still applies, and the file keeps its line endings.
    #[test]
    fn an_edit_quoted_from_a_crlf_file_applies_and_keeps_crlf() {
        let dir = tempfile::TempDir::new().unwrap();
        let f = dir.path().join("f.txt");
        std::fs::write(&f, "one\r\ntwo\r\nthree\r\n").unwrap();
        let out = edit(dir.path(), "one\ntwo\n", "one\n2\n");
        assert!(!out.is_error, "{}", out.text);
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "one\r\n2\r\nthree\r\n"
        );
        let d = out.diff.expect("an edit carries its diff");
        assert_eq!((d.added, d.removed, d.path.as_str()), (1, 1, "f.txt"));
    }

    /// A project reached through a symlink still shows relative paths.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_project_shows_relative_paths() {
        let real = tempfile::TempDir::new().unwrap();
        let links = tempfile::TempDir::new().unwrap();
        let link = links.path().join("ws");
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        std::fs::write(real.path().join("f.txt"), "a\n").unwrap();
        let out = edit(&link, "a\n", "b\n");
        assert_eq!(out.diff.expect("a diff").path, "f.txt");
    }
}

#[cfg(test)]
mod allow_tests {
    use super::*;
    use serde_json::json;

    /// `a` allows the kind of action it named, for the session, and nothing
    /// else: it used to allow every later call, destructive ones included.
    #[test]
    fn allow_for_the_session_covers_only_what_it_named() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut c = tests::ctx(Role::Build, dir.path());
        // `mkdir` runs by default; a rule of the user's makes it a question.
        let mut rules = crate::permissions::Permissions::default();
        rules
            .bash
            .insert("mkdir *".into(), crate::permissions::Answer::Ask);
        c.permissions = Arc::new(rules);
        let (io, rx) = crate::user_io::UserIo::pair();
        c.user_io = Some(io);
        let answers = std::thread::spawn(move || {
            let mut asked = Vec::new();
            while let Ok(req) = rx.recv() {
                if let crate::user_io::UserRequest::Permission {
                    summary,
                    strict,
                    scope,
                    reply,
                    ..
                } = req
                {
                    asked.push((summary.clone(), strict, scope.clone()));
                    let _ = reply.send(if scope.is_some() {
                        crate::user_io::Permission::Always
                    } else {
                        crate::user_io::Permission::Deny(None)
                    });
                }
            }
            asked
        });
        let run = |cmd: &str| gated_execute("bash", &json!({"command": cmd}), &c).unwrap();
        run("mkdir build");
        run("mkdir -p build");
        run("mkdir other");
        run("rm -rf other");
        drop(c);
        let asked = answers.join().unwrap();
        let summaries: Vec<&str> = asked.iter().map(|(s, _, _)| s.as_str()).collect();
        // The second `mkdir build` is covered by the first `a`; `mkdir
        // other` is another kind; `rm` asks, strict, with no `a`.
        assert_eq!(
            summaries,
            vec!["mkdir build", "mkdir other", "rm -rf other"],
            "{asked:?}"
        );
        assert_eq!(asked[0].2.as_deref(), Some("`mkdir build` commands"));
        assert!(asked[2].1, "rm is strict");
        assert_eq!(asked[2].2, None, "no allow-for-session on destruction");
    }

    #[test]
    fn scopes_name_what_a_would_allow() {
        let dir = tempfile::TempDir::new().unwrap();
        let c = tests::ctx(Role::Build, dir.path());
        assert_eq!(
            allow_scope("bash", &json!({"command": "cargo test --workspace"}), &c),
            Some(("bash:cargo test".into(), "`cargo test` commands".into()))
        );
        assert_eq!(
            allow_scope("search_replace", &json!({"path": "a.rs"}), &c).map(|s| s.1),
            Some("edits to files in the project".into())
        );
        assert_eq!(
            allow_scope("bash", &json!({"command": "rm -rf target"}), &c),
            None
        );
        // A compound that asks: `a` names the asking segment's kind, so a
        // later different chain with the same kind is covered.
        assert_eq!(
            allow_scope("bash", &json!({"command": "ls /etc && true"}), &c),
            Some(("bash:ls".into(), "`ls` commands".into()))
        );
        assert_eq!(
            allow_scope("bash", &json!({"command": "cat /etc/hosts; echo done"}), &c),
            Some(("bash:cat".into(), "`cat` commands".into()))
        );
        assert!(strict_prompt("bash", &json!({"command": "git clean -fdx"})));
        assert!(!strict_prompt("bash", &json!({"command": "cargo test"})));
    }

    /// `a` on one compound covers later compounds that ask for the same
    /// kind — the tunes run pressed always four times for `/usr`/`/etc`
    /// reads because the key was the exact chain.
    #[test]
    fn allow_for_the_session_sticks_across_compound_steps() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut c = tests::ctx(Role::Build, dir.path());
        let (io, rx) = crate::user_io::UserIo::pair();
        c.user_io = Some(io);
        let answers = std::thread::spawn(move || {
            let mut asked = Vec::new();
            while let Ok(req) = rx.recv() {
                if let crate::user_io::UserRequest::Permission {
                    summary,
                    scope,
                    reply,
                    ..
                } = req
                {
                    asked.push((summary.clone(), scope.clone()));
                    let _ = reply.send(crate::user_io::Permission::Always);
                }
            }
            asked
        });
        // Paths that exist on Linux and macOS; the gate asks on the read,
        // and we only care which cards appeared (not that every host file
        // is present — `/etc/os-release` is Linux-only).
        let run = |cmd: &str| gated_execute("bash", &json!({"command": cmd}), &c).unwrap();
        // (`ls /usr` no longer asks: a listing of the installed programs
        // runs; `/etc` still asks.)
        assert!(!run("ls /etc && true").is_error);
        assert!(!run("ls /etc").is_error);
        assert!(!run("ls /etc && pwd").is_error);
        assert!(!run("cat /etc/hosts").is_error);
        drop(c);
        let asked = answers.join().unwrap();
        let summaries: Vec<&str> = asked.iter().map(|(s, _)| s.as_str()).collect();
        // `ls` once for the session; `cat` is another kind and asks once.
        assert_eq!(
            summaries,
            vec!["ls /etc && true", "cat /etc/hosts"],
            "{asked:?}"
        );
        assert_eq!(asked[0].1.as_deref(), Some("`ls` commands"));
        assert_eq!(asked[1].1.as_deref(), Some("`cat` commands"));
    }
}
