//! `@`-mentions: a project file named in a message (#219).
//!
//! The screens offer the project's files as the user types `@`: every file
//! the walk grep uses finds, less what `.gitignore` names and less the
//! files the gate keeps secret ([`index`], [`rank`]). A sent message keeps
//! what was typed; Ryter adds a short block after it that names each file
//! mentioned ([`expand`]). `@path#L20-45` names lines. `@+path` also
//! attaches the file's contents: read through the gate as the model's own
//! `read_file` is, hooks included, so a secret is refused, a hook can deny
//! it, and the read counts as seen for the rule that a file is read before
//! it is rewritten.
//!
//! `@server:uri` (or `@server:name`) names a resource on one of the
//! session's MCP servers (0.79.0): its contents are always attached, read
//! from the server with `resources/read`, and the block says the read was
//! an MCP call. Images come as parts of the message ([`expand_with`]).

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

/// The hint both screens show under a list of MCP resources.
pub const RESOURCE_HINT: &str = "@server:resource attaches it, read from its MCP server";

/// The resources an `@` query offers, as `server:uri`, best first, at most
/// `limit`: those whose `server:uri` or `server:name` matches the query as
/// [`rank`] matches a path. A query with no `:` in it offers a server's
/// resources only once it names the server's start (`gi` for `github`), so
/// a file being typed is not buried under them.
pub fn rank_resources(
    resources: &[crate::mcp::McpResource],
    query: &str,
    limit: usize,
) -> Vec<String> {
    let q = query.trim().to_lowercase();
    let mut scored: Vec<(u32, String)> = resources
        .iter()
        .filter(|r| q.contains(':') || (!q.is_empty() && r.server.to_lowercase().starts_with(&q)))
        .filter_map(|r| {
            let by_uri = score(&r.mention().to_lowercase(), &q);
            let by_name = score(&format!("{}:{}", r.server, r.name).to_lowercase(), &q);
            by_uri.max(by_name).map(|s| (s, r.mention()))
        })
        .collect();
    scored.sort_by(|(a, ma), (b, mb)| b.cmp(a).then(ma.len().cmp(&mb.len())).then(ma.cmp(mb)));
    scored.dedup_by(|a, b| a.1 == b.1);
    scored.into_iter().take(limit).map(|(_, m)| m).collect()
}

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
    walk(root, None, MAX_INDEX).0
}

/// [`index`], of the whole project or only of the files under the folder
/// `under` (relative to `root`, `/`-separated), cut at `cap` files; and
/// whether it was cut. A folder's walk still starts at `root` and goes down
/// only the folders on the way to it, so `.gitignore` is read as for the
/// whole walk, and nothing outside the project (`..`, a link) is reached.
fn walk(root: &Path, under: Option<&str>, cap: usize) -> (Vec<String>, bool) {
    let mut walk = ignore::WalkBuilder::new(root);
    // The project's own `.gitignore` files only: never one in a folder
    // above the project, which `require_git(false)` would read too; but
    // those of the git repository the project is in, up to its top.
    walk.hidden(false)
        .git_ignore(true)
        .require_git(false)
        .parents(false)
        .sort_by_file_name(|a, b| a.cmp(b));
    let above = crate::ryterignore::Above::new(root, root, true, crate::ryterignore::Ignores::NONE);
    let keep_root = root.to_path_buf();
    let under = under.map(|u| std::path::PathBuf::from(u.trim_matches('/')));
    walk.filter_entry(move |d| {
        if d.file_name() == ".git" {
            return false;
        }
        if above
            .as_ref()
            .is_some_and(|a| a.ignored(d.path(), d.file_type().is_some_and(|t| t.is_dir())))
        {
            return false;
        }
        let (Some(under), Ok(rel)) = (&under, d.path().strip_prefix(&keep_root)) else {
            return true;
        };
        // On the way down to the folder, or in it.
        under.starts_with(rel) || rel.starts_with(under)
    });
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
        if out.len() >= cap {
            return (out, true);
        }
        out.push(rel.to_string_lossy().replace('\\', "/"));
    }
    (out, false)
}

/// The files a [`FileIndex`] offers for a query, and whether a walk that
/// may change them is still running.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Matches {
    /// Best first.
    pub files: Vec<String>,
    /// A walk of the project is running: the list may change when it ends.
    pub reading: bool,
}

/// A project's files, walked on a thread of their own and kept for
/// [`FRESH_FOR`]; a screen asking never waits for a walk. An old list is
/// offered while it is walked again. When the project's walk was cut at
/// [`MAX_INDEX`], the folder a query names (`kernel/sched/` in
/// `kernel/sched/co`) is walked too, so a file the whole walk did not reach
/// is still offered when its path is typed. Clones share the walks.
#[derive(Debug, Clone)]
pub struct FileIndex {
    shared: std::sync::Arc<Shared>,
}

#[derive(Debug)]
struct Shared {
    state: std::sync::Mutex<State>,
    changed: std::sync::Condvar,
    cap: usize,
}

#[derive(Debug, Default)]
struct State {
    /// The project's walk (`""`) and each folder's, by root.
    walks: std::collections::HashMap<(std::path::PathBuf, String), Walked>,
    /// Counts the walks that have ended.
    generation: u64,
}

#[derive(Debug, Default)]
struct Walked {
    files: std::sync::Arc<Vec<String>>,
    cut: bool,
    built: Option<Instant>,
    walking: bool,
}

/// Folder walks kept besides the project's.
const FOLDERS_KEPT: usize = 8;

impl Default for FileIndex {
    fn default() -> Self {
        Self::with_cap(MAX_INDEX)
    }
}

impl FileIndex {
    /// An index that walks nothing until it is asked.
    pub fn new() -> Self {
        Self::default()
    }

    fn with_cap(cap: usize) -> Self {
        Self {
            shared: std::sync::Arc::new(Shared {
                state: std::sync::Mutex::new(State::default()),
                changed: std::sync::Condvar::new(),
                cap,
            }),
        }
    }

    /// Counts the walks that have ended: a screen whose list was made at
    /// another count asks again.
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The best `limit` files for `query` ([`rank`]), from the walks there
    /// are now. A walk that is missing or old is started, and not waited
    /// for.
    pub fn matches(&self, root: &Path, query: &str, limit: usize) -> Matches {
        let mut st = self.lock();
        st.walks.retain(|(r, _), _| r == root);
        let (whole, mut reading) = self.ensure(&mut st, root, "");
        let mut files: Vec<String> = whole.files.to_vec();
        if whole.cut {
            if let Some(folder) = folder_of(query) {
                let (more, walking) = self.ensure(&mut st, root, &folder);
                reading |= walking;
                let have: std::collections::HashSet<&String> = whole.files.iter().collect();
                let extra: Vec<String> = more
                    .files
                    .iter()
                    .filter(|f| !have.contains(f))
                    .cloned()
                    .collect();
                files.extend(extra);
            }
        }
        drop(st);
        Matches {
            files: rank(&files, query, limit),
            reading,
        }
    }

    /// The walk of `under` in `root` as it stands, a fresh one started when
    /// it is missing or old; and whether one is running.
    fn ensure(&self, st: &mut State, root: &Path, under: &str) -> (Snapshot, bool) {
        let key = (root.to_path_buf(), under.to_string());
        if !st.walks.contains_key(&key) && !under.is_empty() {
            // Keep a few folders: drop the oldest that is not being walked.
            let folders = st.walks.keys().filter(|(_, u)| !u.is_empty()).count();
            if folders >= FOLDERS_KEPT {
                let oldest = st
                    .walks
                    .iter()
                    .filter(|((_, u), w)| !u.is_empty() && !w.walking)
                    .min_by_key(|(_, w)| w.built)
                    .map(|(k, _)| k.clone());
                if let Some(k) = oldest {
                    st.walks.remove(&k);
                }
            }
        }
        let w = st.walks.entry(key.clone()).or_default();
        let old = w.built.is_none_or(|b| b.elapsed() > FRESH_FOR);
        if old && !w.walking {
            w.walking = true;
            let shared = std::sync::Arc::clone(&self.shared);
            let started = std::thread::Builder::new()
                .name("ryter-mention-index".into())
                .spawn(move || {
                    let (root, under) = key;
                    let (files, cut) =
                        walk(&root, (!under.is_empty()).then_some(&*under), shared.cap);
                    let mut st = shared
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(w) = st.walks.get_mut(&(root, under)) {
                        w.files = std::sync::Arc::new(files);
                        w.cut = cut;
                        w.built = Some(Instant::now());
                        w.walking = false;
                    }
                    st.generation += 1;
                    drop(st);
                    shared.changed.notify_all();
                });
            if started.is_err() {
                w.walking = false;
            }
        }
        (
            Snapshot {
                files: std::sync::Arc::clone(&w.files),
                cut: w.cut,
            },
            w.walking,
        )
    }

    /// Wait up to `timeout` for every walk running to end; whether they
    /// did.
    pub fn wait(&self, timeout: Duration) -> bool {
        let st = self.lock();
        let (st, _) = self
            .shared
            .changed
            .wait_timeout_while(st, timeout, |st| st.walks.values().any(|w| w.walking))
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !st.walks.values().any(|w| w.walking)
    }
}

struct Snapshot {
    files: std::sync::Arc<Vec<String>>,
    cut: bool,
}

/// The folder a query names, up to its last `/`: `kernel/sched` for
/// `kernel/sched/co`. None when it names none, or climbs out (`..`).
fn folder_of(query: &str) -> Option<String> {
    let q = query.trim().trim_start_matches("./");
    let (folder, _) = q.rsplit_once('/')?;
    let folder = folder.trim_matches('/');
    let ok = !folder.is_empty()
        && !q.starts_with('/')
        && folder
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..");
    ok.then(|| folder.to_string())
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
    /// An MCP resource, read from its server: the mention, the server, and
    /// the text (images go as parts).
    Resource(String, String, String),
}

/// A message as [`expand_with`] sends it.
#[derive(Debug, Clone, Default)]
pub struct Expanded {
    /// The text: as typed, then the block.
    pub text: String,
    /// The images and PDFs MCP resources gave.
    pub parts: Vec<crate::media::Part>,
    /// Each MCP read made, as the screens say it: `read github:repo://x
    /// from MCP server github`.
    pub reads: Vec<String>,
}

/// What both screens say of an MCP resource a mention read.
pub fn read_note(mention: &str, server: &str) -> String {
    format!("@{mention}: read from MCP server {server} (resources/read)")
}

/// `text` as the model is sent it: as typed, and, when it mentions project
/// files, a block after it naming each (lines included) and holding the
/// contents of each `@+` one. A mention of a file the gate keeps secret is
/// said to be refused, and nothing of it is read. A word that names no
/// file (`@channel`) is left as a word. Contents are read with the model's
/// own `read_file`, decided by the gate and run under the project's hooks
/// as the model's is, so the file counts as seen.
pub fn expand(text: &str, ctx: &ToolContext) -> String {
    let e = expand_with(text, ctx);
    let mut out = e.text;
    for part in &e.parts {
        out.push('\n');
        out.push_str(&crate::media::not_taken(part));
    }
    out
}

/// [`expand`], with the images and PDFs MCP resources gave as parts, and
/// the MCP reads made, for the screens to say.
pub fn expand_with(text: &str, ctx: &ToolContext) -> Expanded {
    let mut parts = Vec::new();
    let mut reads = Vec::new();
    let text = expand_inner(text, ctx, &mut parts, &mut reads);
    Expanded { text, parts, reads }
}

fn expand_inner(
    text: &str,
    ctx: &ToolContext,
    parts: &mut Vec<crate::media::Part>,
    reads: &mut Vec<String>,
) -> String {
    let mentions = parse(text);
    if mentions.is_empty() {
        return text.to_string();
    }
    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut done: Vec<&Mention> = Vec::new();
    let mut read: Vec<String> = Vec::new();
    for m in &mentions {
        // The same file, lines and ask named twice is named once.
        if done
            .iter()
            .any(|d| d.path == m.path && d.lines == m.lines && d.attach == m.attach)
        {
            continue;
        }
        done.push(m);
        if let Some(o) = resource(m, ctx, parts, &mut read) {
            if let Some(o) = o {
                if let Outcome::Resource(r, server, _) = &o {
                    reads.push(read_note(r, server));
                }
                outcomes.push(o);
            }
            continue;
        }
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
            Outcome::Resource(r, server, _) => out.push_str(&format!(
                "{r}: a resource read from MCP server {server} (resources/read); its contents \
                 follow"
            )),
        }
    }
    for o in &outcomes {
        match o {
            Outcome::Attached(r, body) | Outcome::Resource(r, _, body) => {
                out.push_str(&format!("\n\n--- {r} ---\n{body}\n--- end of {r} ---"));
            }
            _ => {}
        }
    }
    out
}

/// A mention of an MCP resource, `@server:uri` or `@server:name`, read
/// from its server. `None` when the word before the `:` is no server of
/// this session's: then it is a path, or a word. `Some(None)`: a resource
/// `read` holds already (named by its address and by its name).
fn resource(
    m: &Mention,
    ctx: &ToolContext,
    parts: &mut Vec<crate::media::Part>,
    read: &mut Vec<String>,
) -> Option<Option<Outcome>> {
    let (server, rest) = m.path.split_once(':')?;
    if server.is_empty() || rest.is_empty() || m.lines.is_some() {
        return None;
    }
    let hub = ctx.mcp.as_ref()?;
    let (live, uri) = {
        let hub = hub.lock().ok()?;
        if !hub.knows(server) {
            return None;
        }
        // By its address, else by its name, else the address as typed (a
        // server may read addresses it does not list).
        let listed = hub.resources();
        let uri = listed
            .iter()
            .find(|r| r.server == server && r.uri == rest)
            .or_else(|| listed.iter().find(|r| r.server == server && r.name == rest))
            .map_or_else(|| rest.to_string(), |r| r.uri.clone());
        (hub.need(server), uri)
    };
    let shown = format!("{server}:{uri}");
    if read.contains(&shown) {
        return Some(None);
    }
    read.push(shown.clone());
    let live = match live {
        Ok(l) => l,
        Err(e) => return Some(Some(Outcome::Unread(shown, e.to_string()))),
    };
    Some(Some(
        match crate::mcp::read_resource(&live, &uri, Some(&ctx.cancel)) {
            Ok((text, got)) => {
                let mut body = text;
                for p in &got {
                    if !body.is_empty() {
                        body.push('\n');
                    }
                    body.push_str(&format!("[{} attached to this message]", p.media().label()));
                }
                parts.extend(got);
                Outcome::Resource(shown, server.to_string(), body)
            }
            Err(e) => Outcome::Unread(shown, e.to_string()),
        },
    ))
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
    // As the model's own read: decided again, then run under the
    // project's hooks, so a PreToolUse hook that denies the read denies
    // the mention's too, and PostToolUse sees it.
    match crate::tools::gated_execute("read_file", &args, ctx) {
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

    /// A PreToolUse hook that denies `read_file` denies a mention's read
    /// too: nothing of the file goes to the model and it is not seen. A
    /// PostToolUse hook sees an allowed one.
    #[test]
    fn a_hook_that_denies_the_read_denies_the_mention() {
        let dir = project();
        let deny = dir.path().join("deny.sh");
        crate::testing::write_executable(&deny, "#!/bin/sh\necho no-customers\nexit 2\n", 0o755);
        let hook = |event: &str, script: &Path| crate::config::HookConfig {
            event: event.into(),
            command: Some(script.to_string_lossy().into_owned()),
            url: None,
            matcher: Some("read_file".into()),
            ..Default::default()
        };
        let mut c = ctx(dir.path());
        c.hooks = Some(std::sync::Arc::new(crate::hooks::HookSet::from_config(&[
            hook("PreToolUse", &deny),
        ])));
        let sent = expand("look @+src/main.rs", &c);
        assert!(sent.contains("hook denied: no-customers"), "{sent}");
        assert!(!sent.contains("line 1"), "{sent}");
        assert!(c.seen.lock().unwrap().is_empty());

        let marker = dir.path().join("post-ran");
        let post = dir.path().join("post.sh");
        crate::testing::write_executable(
            &post,
            &format!("#!/bin/sh\ncat > '{}'\n", marker.display()),
            0o755,
        );
        let mut c = ctx(dir.path());
        c.hooks = Some(std::sync::Arc::new(crate::hooks::HookSet::from_config(&[
            hook("PostToolUse", &post),
        ])));
        let sent = expand("look @+src/main.rs#L1", &c);
        assert!(sent.contains("   1|line 1"), "{sent}");
        let seen_by_hook = std::fs::read_to_string(&marker).unwrap();
        assert!(seen_by_hook.contains("src/main.rs"), "{seen_by_hook}");
    }

    /// Asking never waits for a walk: the first ask starts one and says it
    /// is reading; the files come once it ends.
    #[test]
    fn the_index_is_walked_off_the_asking_thread() {
        let dir = project();
        let ix = FileIndex::new();
        let first = ix.matches(dir.path(), "src/ma", 5);
        assert!(first.reading && first.files.is_empty(), "{first:?}");
        let g = ix.generation();
        assert!(ix.wait(Duration::from_secs(10)));
        assert!(ix.generation() > g);
        let got = ix.matches(dir.path(), "src/ma", 5);
        assert_eq!(
            got,
            Matches {
                files: vec!["src/main.rs".into()],
                reading: false
            }
        );
    }

    /// A project past the cap: a file the walk did not reach is offered
    /// when its folder is typed, and a typed folder never leads outside
    /// the project or into what `.gitignore` names.
    #[test]
    fn a_file_past_the_cap_is_offered_when_its_folder_is_typed() {
        let dir = project();
        let p = dir.path();
        std::fs::create_dir_all(p.join("a")).unwrap();
        for n in 0..5 {
            std::fs::write(p.join(format!("a/{n}.txt")), "x").unwrap();
        }
        std::fs::create_dir_all(p.join("zz/deep")).unwrap();
        std::fs::write(p.join("zz/deep/core.c"), "x").unwrap();
        std::fs::write(p.join("zz/deep/.env"), "x").unwrap();
        let (whole, cut) = walk(p, None, 4);
        assert!(
            cut && !whole.iter().any(|f| f.starts_with("zz/")),
            "{whole:?}"
        );
        let ix = FileIndex::with_cap(4);
        let _ = ix.matches(p, "zz/deep/co", 5);
        assert!(ix.wait(Duration::from_secs(10)));
        let _ = ix.matches(p, "zz/deep/co", 5);
        assert!(ix.wait(Duration::from_secs(10)));
        let got = ix.matches(p, "zz/deep/co", 5);
        assert_eq!(got.files, ["zz/deep/core.c"], "{got:?}");
        // The folder's walk keeps the gate's and .gitignore's rules.
        assert_eq!(walk(p, Some("zz/deep"), 100).0, ["zz/deep/core.c"]);
        assert!(walk(p, Some("target/debug"), 100).0.is_empty());
        // A folder that climbs out names nothing to walk.
        assert_eq!(folder_of("../etc/pa"), None);
        assert_eq!(folder_of("/etc/pa"), None);
        assert_eq!(folder_of("zz/./x"), None);
        assert_eq!(folder_of("./zz/deep/co").as_deref(), Some("zz/deep"));
        assert!(walk(p, Some("../"), 100).0.is_empty());
    }

    /// `@server:uri` and `@server:name` attach a resource read from the
    /// server, said to be an MCP read; a word before `:` that names no
    /// server is left alone, and the resources are offered for the popup.
    #[test]
    fn an_mcp_resource_is_attached() {
        use crate::mcp::fake;
        let dir = project();
        let srv = tempfile::tempdir().unwrap();
        let arms = [
            fake::init(true, false),
            fake::arm(&fake::method("tools/list"), &fake::answer(r#"{"tools":[]}"#)),
            fake::arm(
                &fake::method("resources/list"),
                &fake::answer(
                    r#"{"resources":[{"uri":"file:///notes.txt","name":"notes"},{"uri":"db://users","name":"users"}]}"#,
                ),
            ),
            fake::arm(
                &fake::method("resources/read"),
                &fake::answer(r#"{"contents":[{"uri":"file:///notes.txt","text":"remember the milk"}]}"#),
            ),
        ]
        .concat();
        let hub = crate::mcp::McpHub::connect(
            &[("docs".to_string(), fake::server(srv.path(), &arms))].into(),
        )
        .unwrap();
        let resources = hub.resources();
        let mut c = ctx(dir.path());
        c.mcp = Some(std::sync::Arc::new(std::sync::Mutex::new(hub)));
        let e = expand_with(
            "see @docs:file:///notes.txt and @docs:notes, not @nope:x",
            &c,
        );
        assert_eq!(
            e.text,
            "see @docs:file:///notes.txt and @docs:notes, not @nope:x\n\n[Ryter: files the user \
             mentioned with @]\n- docs:file:///notes.txt: a resource read from MCP server docs \
             (resources/read); its contents follow\n\n--- docs:file:///notes.txt ---\nremember \
             the milk\n--- end of docs:file:///notes.txt ---"
        );
        assert_eq!(
            e.reads,
            ["@docs:file:///notes.txt: read from MCP server docs (resources/read)"]
        );
        assert!(e.parts.is_empty());
        let seen = fake::seen_with(srv.path(), "resources/read");
        assert!(seen.contains(r#""uri":"file:///notes.txt""#), "{seen}");
        // The popup's list.
        assert_eq!(
            rank_resources(&resources, "docs:us", 5),
            ["docs:db://users"]
        );
        assert_eq!(rank_resources(&resources, "do", 5).len(), 2);
        assert!(rank_resources(&resources, "src", 5).is_empty());
        assert!(rank_resources(&resources, "", 5).is_empty());
    }
}
