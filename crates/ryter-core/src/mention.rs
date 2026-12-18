//! `@`-mentions: a project file named in a message (#219).
//!
//! The screens offer the project's files as the user types `@`: every file
//! the walk grep uses finds, less what `.gitignore` names and less the
//! files the gate keeps secret ([`index`], [`rank`]). A sent message keeps
//! what was typed; Ryter adds a short block after it that names each file
//! mentioned ([`expand`]). `@path#L20-45` names lines. `@+path` also
//! attaches the file's contents: read through the gate as the model's own
//! `read_file` is, so a secret is refused and the read counts as seen for
//! the rule that a file is read before it is rewritten.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::tools::{Decision, ToolContext};

/// Most files an index holds: a tree past this is cut, not walked to the end.
pub const MAX_INDEX: usize = 20_000;

/// How long an index is used before the project is walked again.
pub const FRESH_FOR: Duration = Duration::from_secs(10);

/// The line in front of the block [`expand`] adds to a message.
pub const BLOCK_HEAD: &str = "[Ryter: files the user mentioned with @]";

/// The one-line hint both screens show under their list of files.
pub const HINT: &str = "@path#L20-45 names lines · @+path attaches its contents";

/// A mention in a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    /// Byte offset of the `@`.
    pub start: usize,
    /// Byte offset just past the mention (trailing punctuation left out).
    pub end: usize,
    /// The path as typed.
    pub path: String,
    /// `#L20-45`: first line, and last when a range was given.
    pub lines: Option<(u64, Option<u64>)>,
    /// `@+path`: attach the file's contents.
    pub attach: bool,
}

impl Mention {
    /// `src/main.rs (lines 20-45)`, as the model is told it.
    pub fn reference(&self) -> String {
        match self.lines {
            None => self.path.clone(),
            Some((a, None)) => format!("{} (line {a})", self.path),
            Some((a, Some(b))) if b == a => format!("{} (line {a})", self.path),
            Some((a, Some(b))) => format!("{} (lines {a}-{b})", self.path),
        }
    }
}

/// Characters a sentence puts after a word, not part of a path.
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}', '"', '\'', '`'];

/// Every mention in `text`. An `@` starts one only at the start or after
/// whitespace or an opening bracket, so `me@example.com` is none.
pub fn parse(text: &str) -> Vec<Mention> {
    let mut out = Vec::new();
    for (at, _) in text.match_indices('@') {
        let before = text[..at].chars().next_back();
        if before.is_some_and(|c| !(c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\'')))
        {
            continue;
        }
        let rest = &text[at + 1..];
        let word_len = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let word = rest[..word_len].trim_end_matches(TRAILING);
        let (attach, word) = match word.strip_prefix('+') {
            Some(w) => (true, w),
            None => (false, word),
        };
        let (path, lines) = match word.split_once("#L") {
            Some((p, range)) => match parse_range(range) {
                Some(r) => (p, Some(r)),
                None => continue,
            },
            None => (word, None),
        };
        if path.is_empty() || path.contains('@') {
            continue;
        }
        let end = at + 1 + usize::from(attach) + word.len();
        out.push(Mention {
            start: at,
            end,
            path: path.to_string(),
            lines,
            attach,
        });
    }
    out
}

fn parse_range(range: &str) -> Option<(u64, Option<u64>)> {
    let (a, b) = match range.split_once('-') {
        Some((a, b)) => (a, Some(b.trim_start_matches('L'))),
        None => (range, None),
    };
    let a: u64 = a.parse().ok().filter(|n| *n > 0)?;
    match b {
        None => Some((a, None)),
        Some(b) => {
            let b: u64 = b.parse().ok()?;
            (b >= a).then_some((a, Some(b)))
        }
    }
}

/// The mention being typed at `cursor`, for the screens' list of files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typing {
    /// Byte offset of the `@`.
    pub start: usize,
    /// Byte offset of the end of the word the cursor is in.
    pub end: usize,
    /// `@+`.
    pub attach: bool,
    /// What follows `@` (or `@+`) up to the cursor.
    pub query: String,
}

/// The mention the cursor is in, while its path is being typed: a word that
/// starts with `@` at the start or after whitespace. A word with `#` in it
/// is past its path (a line range) and offers nothing.
pub fn typing_at(text: &str, cursor: usize) -> Option<Typing> {
    let cursor = cursor.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let start = text[..cursor].rfind(char::is_whitespace).map_or(0, |i| {
        i + text[i..].chars().next().map_or(1, char::len_utf8)
    });
    let typed = &text[start..cursor];
    let rest = typed.strip_prefix('@')?;
    let (attach, query) = match rest.strip_prefix('+') {
        Some(q) => (true, q),
        None => (false, rest),
    };
    if query.contains(['#', '@']) {
        return None;
    }
    let end = cursor
        + text[cursor..]
            .find(char::is_whitespace)
            .unwrap_or(text.len() - cursor);
    Some(Typing {
        start,
        end,
        attach,
        query: query.to_string(),
    })
}

/// `text` with the mention being typed replaced by `path`, and a space
/// after it; with where the cursor goes.
pub fn complete(text: &str, typing: &Typing, path: &str) -> (String, usize) {
    let mention = format!("@{}{path} ", if typing.attach { "+" } else { "" });
    let rest = text[typing.end..].trim_start_matches(' ');
    let out = format!("{}{mention}{rest}", &text[..typing.start]);
    (out, typing.start + mention.len())
}

/// The project's files a mention may name, `/`-separated and relative to
/// `root`, in name order: walked as grep walks (hidden files in, what
/// `.gitignore` names out, here even outside a git repository), with
/// `.git` and the gate's secret files left out. At most [`MAX_INDEX`].
pub fn index(root: &Path) -> Vec<String> {
    let mut walk = ignore::WalkBuilder::new(root);
    walk.hidden(false)
        .git_ignore(true)
        .require_git(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(|d| d.file_name() != ".git");
    let mut out = Vec::new();
    for dent in walk.build().flatten() {
        if !dent.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Ok(rel) = dent.path().strip_prefix(root) else {
            continue;
        };
        if crate::tools::secret::is_secret(rel) {
            continue;
        }
        let rel = rel.to_string_lossy().replace('\\', "/");
        out.push(rel);
        if out.len() >= MAX_INDEX {
            break;
        }
    }
    out
}

/// A project's files, walked once and kept for [`FRESH_FOR`].
#[derive(Debug, Clone)]
pub struct FileIndex {
    root: std::path::PathBuf,
    files: Vec<String>,
    built: Instant,
}

impl FileIndex {
    /// Walk `root` now.
    pub fn build(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            files: index(root),
            built: Instant::now(),
        }
    }

    /// The files, walked again first when the index is old or of another
    /// folder.
    pub fn files(&mut self, root: &Path) -> &[String] {
        if self.root != root || self.built.elapsed() > FRESH_FOR {
            *self = Self::build(root);
        }
        &self.files
    }

    /// The best `limit` files for `query` ([`rank`]).
    pub fn matches(&mut self, root: &Path, query: &str, limit: usize) -> Vec<String> {
        rank(self.files(root), query, limit)
    }
}

/// The files that match `query`, best first, at most `limit`. Ranked: the
/// whole path, a prefix of the path, a prefix of the file's name, a prefix
/// of a folder's name, the query anywhere, the query's parts as prefixes of
/// the path's parts in order (`sr/ma` for `src/main.rs`), then its letters
/// in order. Shorter paths first among equals. Case is ignored.
pub fn rank(files: &[String], query: &str, limit: usize) -> Vec<String> {
    let q = query.trim().trim_start_matches("./").to_lowercase();
    let mut scored: Vec<(u32, &String)> = files
        .iter()
        .filter_map(|f| score(&f.to_lowercase(), &q).map(|s| (s, f)))
        .collect();
    scored.sort_by(|(a, fa), (b, fb)| b.cmp(a).then(fa.len().cmp(&fb.len())).then(fa.cmp(fb)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, f)| f.clone())
        .collect()
}

fn score(path: &str, q: &str) -> Option<u32> {
    if q.is_empty() {
        return Some(0);
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if path == q {
        return Some(1000);
    }
    if path.starts_with(q) {
        return Some(900);
    }
    if name.starts_with(q) {
        return Some(800);
    }
    if path.split('/').any(|s| s.starts_with(q)) {
        return Some(700);
    }
    if path.contains(q) {
        return Some(600);
    }
    if segments(path, q) {
        return Some(500);
    }
    subsequence(path, q).then_some(100)
}

/// Each `/`-part of `q` a prefix of a part of `path`, in order.
fn segments(path: &str, q: &str) -> bool {
    if !q.contains('/') {
        return false;
    }
    let mut parts = path.split('/');
    q.split('/')
        .filter(|p| !p.is_empty())
        .all(|want| parts.any(|have| have.starts_with(want)))
}

fn subsequence(path: &str, q: &str) -> bool {
    let mut chars = path.chars();
    q.chars().all(|c| chars.any(|h| h == c))
}

/// What a mention came to when the message was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// Named: the model reads it if it needs to.
    Named(String),
    /// Named, and its contents attached below.
    Attached(String, String),
    /// Refused, and why. No contents.
    Refused(String, &'static str),
    /// Attached was asked, and the read failed.
    Unread(String, String),
}

/// `text` as the model is sent it: as typed, and, when it mentions project
/// files, a block after it naming each (lines included) and holding the
/// contents of each `@+` one. A mention of a file the gate keeps secret is
/// said to be refused, and nothing of it is read. A word that names no
/// file (`@channel`) is left as a word. Contents are read with the model's
/// own `read_file`, decided by the gate first, so the file counts as seen.
pub fn expand(text: &str, ctx: &ToolContext) -> String {
    let mentions = parse(text);
    if mentions.is_empty() {
        return text.to_string();
    }
    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut done: Vec<&Mention> = Vec::new();
    for m in &mentions {
        // The same file, lines and ask named twice is named once.
        if done
            .iter()
            .any(|d| d.path == m.path && d.lines == m.lines && d.attach == m.attach)
        {
            continue;
        }
        done.push(m);
        if let Some(o) = outcome(m, ctx) {
            outcomes.push(o);
        }
    }
    if outcomes.is_empty() {
        return text.to_string();
    }
    let mut out = format!("{text}\n\n{BLOCK_HEAD}");
    for o in &outcomes {
        out.push_str("\n- ");
        match o {
            Outcome::Named(r) => out.push_str(r),
            Outcome::Attached(r, _) => out.push_str(&format!("{r}: its contents follow")),
            Outcome::Refused(r, why) => {
                out.push_str(&format!("{r}: refused ({why}); nothing of it is attached"));
            }
            Outcome::Unread(r, e) => out.push_str(&format!("{r}: could not be read ({e})")),
        }
    }
    for o in &outcomes {
        if let Outcome::Attached(r, body) = o {
            out.push_str(&format!("\n\n--- {r} ---\n{body}\n--- end of {r} ---"));
        }
    }
    out
}

fn outcome(m: &Mention, ctx: &ToolContext) -> Option<Outcome> {
    let reference = m.reference();
    let secret = crate::tools::secret::is_secret(Path::new(&m.path));
    let inside = crate::tools::policy::resolve(ctx, &m.path);
    let allowed = crate::tools::decide("read_file", &json!({ "path": m.path }), ctx);
    let Some(resolved) = inside else {
        if secret {
            return Some(Outcome::Refused(reference, "a secret file"));
        }
        // Outside the project: a mention names only the project's files.
        // A word that names nothing is left as a word.
        let raw = Path::new(&m.path);
        return (raw.is_absolute() && raw.exists())
            .then_some(Outcome::Refused(reference, "outside the project"));
    };
    if secret || crate::tools::policy::is_secret(&resolved, ctx) {
        return Some(Outcome::Refused(reference, "a secret file"));
    }
    if allowed != Decision::Allow {
        return Some(Outcome::Refused(reference, "the gate refuses to read it"));
    }
    if resolved.is_dir() {
        return Some(Outcome::Named(format!("{} (a folder)", m.path)));
    }
    if !resolved.is_file() {
        return None;
    }
    if !m.attach {
        return Some(Outcome::Named(reference));
    }
    let mut args = json!({ "path": m.path });
    if let Some((a, b)) = m.lines {
        args["offset"] = json!(a);
        args["limit"] = json!(b.map_or(1, |b| b - a + 1));
    }
    match crate::tools::execute("read_file", &args, ctx) {
        Ok(o) if !o.is_error => Some(Outcome::Attached(reference, o.text)),
        Ok(o) => Some(Outcome::Unread(reference, o.text)),
        Err(e) => Some(Outcome::Unread(reference, e.to_string())),
    }
}

/// A saved message as the user typed it: without the block [`expand`]
/// added.
pub fn strip(content: &str) -> &str {
    match content.find(&format!("\n\n{BLOCK_HEAD}")) {
        Some(at) => &content[..at],
        None => content,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::role::Role;

    fn ctx(dir: &Path) -> ToolContext {
        ToolContext {
            sandbox: None,
            live: None,
            workspace: dir.to_path_buf(),
            notes_dir: dir.join("notes"),
            role: Role::Build,
            always_approve: false,
            yolo: false,
            permissions: Default::default(),
            mcp: None,
            hooks: None,
            cancel: crate::cancel::Cancel::new(),
            user_io: None,
            allowed: Default::default(),
            web: false,
            cwd: Default::default(),
            vars: Default::default(),
            created: Vec::new(),
            kept: Vec::new(),
            sessions: Vec::new(),
            search: Default::default(),
            seen: Default::default(),
        }
    }

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::create_dir_all(p.join("target/debug")).unwrap();
        std::fs::create_dir_all(p.join(".git")).unwrap();
        std::fs::write(p.join(".git/HEAD"), "ref").unwrap();
        std::fs::write(
            p.join("src/main.rs"),
            (1..=50).map(|n| format!("line {n}\n")).collect::<String>(),
        )
        .unwrap();
        std::fs::write(p.join("src/lib.rs"), "pub fn x() {}\n").unwrap();
        std::fs::write(p.join("README.md"), "# hi\n").unwrap();
        std::fs::write(p.join(".env"), "TOKEN=hunter2\n").unwrap();
        std::fs::write(p.join("server.key"), "KEY\n").unwrap();
        std::fs::write(p.join(".gitignore"), "target/\nbuild.log\n").unwrap();
        std::fs::write(p.join("build.log"), "noise\n").unwrap();
        std::fs::write(p.join("target/debug/app"), "bin").unwrap();
        dir
    }

    #[test]
    fn the_index_leaves_out_ignored_secret_and_git_files() {
        let dir = project();
        let files = index(dir.path());
        assert_eq!(
            files,
            [".gitignore", "README.md", "src/lib.rs", "src/main.rs"],
            "{files:?}"
        );
    }

    #[test]
    fn src_ma_completes_to_src_main_rs() {
        let dir = project();
        let files = index(dir.path());
        assert_eq!(rank(&files, "src/ma", 5), ["src/main.rs"]);
        // A name's prefix, a folder's parts and letters in order find it too.
        assert_eq!(rank(&files, "mai", 5)[0], "src/main.rs");
        assert_eq!(rank(&files, "s/m", 5)[0], "src/main.rs");
        assert_eq!(rank(&files, "smrs", 5)[0], "src/main.rs");
        // Nothing typed lists every file, shortest first.
        assert_eq!(rank(&files, "", 2), ["README.md", ".gitignore"]);
        // `.env` is never offered, however it is typed.
        assert!(rank(&files, ".env", 5).is_empty());
        assert!(rank(&files, "build.log", 5).is_empty());
        let typing = typing_at("look at @src/ma", 15).unwrap();
        assert_eq!(typing.query, "src/ma");
        let (text, cursor) = complete("look at @src/ma", &typing, "src/main.rs");
        assert_eq!(text, "look at @src/main.rs ");
        assert_eq!(cursor, text.len());
    }

    #[test]
    fn mentions_are_read_from_the_words_that_start_with_at() {
        let ms = parse("see @src/main.rs#L20-45, and @+README.md. Mail me@x.com @ (@lib.rs)");
        let got: Vec<_> = ms
            .iter()
            .map(|m| (m.path.as_str(), m.lines, m.attach, m.reference()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "src/main.rs",
                    Some((20, Some(45))),
                    false,
                    "src/main.rs (lines 20-45)".to_string()
                ),
                ("README.md", None, true, "README.md".to_string()),
                ("lib.rs", None, false, "lib.rs".to_string()),
            ]
        );
        assert_eq!(parse("@a#L7")[0].reference(), "a (line 7)");
        assert_eq!(parse("@a#L7-L9")[0].lines, Some((7, Some(9))));
        // A range backwards, or not a number, is no mention.
        assert!(parse("@a#L9-7").is_empty());
        assert!(parse("@a#Lx").is_empty());
        // Typing: the word at the cursor, `@+` kept, a range offers nothing.
        let t = typing_at("x @+sr y", 6).unwrap();
        assert_eq!(
            (t.start, t.end, t.attach, t.query.as_str()),
            (2, 6, true, "sr")
        );
        assert_eq!(
            complete("x @+sr y", &t, "src/main.rs").0,
            "x @+src/main.rs y"
        );
        assert!(typing_at("x @src/main.rs#L2", 17).is_none());
        assert!(typing_at("me@x", 4).is_none());
    }

    #[test]
    fn a_mention_names_the_file_and_lines_for_the_model() {
        let dir = project();
        let c = ctx(dir.path());
        let sent = expand("fix @src/main.rs#L20-45 and @channel", &c);
        assert_eq!(
            sent,
            format!(
                "fix @src/main.rs#L20-45 and @channel\n\n{BLOCK_HEAD}\n- src/main.rs (lines 20-45)"
            )
        );
        assert_eq!(strip(&sent), "fix @src/main.rs#L20-45 and @channel");
        // Naming reads nothing: the file is not seen.
        assert!(c.seen.lock().unwrap().is_empty());
        // No file named: the message goes as typed.
        assert_eq!(expand("ping @channel", &c), "ping @channel");
    }

    #[test]
    fn env_typed_by_hand_is_refused_and_never_read() {
        let dir = project();
        let c = ctx(dir.path());
        for typed in ["@.env", "@+.env", "@+server.key#L1", "@+./.env"] {
            let sent = expand(&format!("use {typed}"), &c);
            assert!(sent.contains("refused (a secret file)"), "{sent}");
            assert!(
                !sent.contains("hunter2") && !sent.contains("KEY\n"),
                "{sent}"
            );
        }
        // Even when there is no such file: it is refused, not passed over.
        let sent = expand("@+config/.env.production", &c);
        assert!(sent.contains("refused (a secret file)"), "{sent}");
        assert!(c.seen.lock().unwrap().is_empty());
    }

    #[test]
    fn attached_contents_count_as_read_for_a_rewrite() {
        let dir = project();
        let c = ctx(dir.path());
        let sent = expand("tidy @+src/main.rs#L2-3", &c);
        assert!(
            sent.contains("- src/main.rs (lines 2-3): its contents follow"),
            "{sent}"
        );
        assert!(
            sent.contains("--- src/main.rs (lines 2-3) ---\n   2|line 2\n   3|line 3\n"),
            "{sent}"
        );
        assert!(!sent.contains("line 4"), "{sent}");
        // The rewrite the model makes next is not refused for being unread.
        let out = crate::tools::execute(
            "write",
            &json!({ "path": "src/main.rs", "content": "fn main() {}\n" }),
            &c,
        )
        .unwrap();
        assert!(!out.is_error, "{}", out.text);
        // A file never read is refused a rewrite, as before.
        let out = crate::tools::execute(
            "write",
            &json!({ "path": "src/lib.rs", "content": "x\n" }),
            &c,
        )
        .unwrap();
        assert!(out.is_error, "{}", out.text);
    }

    #[test]
    fn outside_the_project_is_refused_and_a_folder_is_named() {
        let dir = project();
        let c = ctx(dir.path());
        let other = tempfile::NamedTempFile::new().unwrap();
        let p = other.path().display().to_string();
        let sent = expand(&format!("@+{p}"), &c);
        assert!(sent.contains("refused (outside the project)"), "{sent}");
        let sent = expand("@src", &c);
        assert!(sent.ends_with("- src (a folder)"), "{sent}");
    }
}
