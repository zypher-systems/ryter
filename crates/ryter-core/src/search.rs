//! Finding things (0.76.0): words across a project's saved sessions
//! ([`search`], for the session lists' filter) and within one conversation
//! ([`find`], for the screens' Ctrl+F). Both match case-insensitively.
//!
//! No database: each session's text is read from its transcript, and kept
//! in memory keyed by the transcript file's size and modification time, so
//! a second search reads only the sessions that changed. Nothing is written
//! to disk, so nothing the transcript holds is kept anywhere else.
//!
//! What is searched is what the user and the model said: the user's words
//! as typed (without the mode's note or the mentioned files' block, as
//! [`crate::rewind::typed`] reads them) and the model's answers. Tool calls,
//! their output, and compaction extracts are not.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use crate::error::Result;
use crate::llm::Message;
use crate::session::{Session, cwd_slug};

/// The most hits [`search`] returns, across every session.
pub const MAX_HITS: usize = 500;

/// The most hits one session gives: past it, the session is still found.
pub const MAX_HITS_PER_SESSION: usize = 20;

/// About how many characters a snippet runs to.
pub const SNIPPET_CHARS: usize = 120;

/// One place a word was found in a saved session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The session's full id.
    pub session: String,
    /// Its folder, to resume or open it.
    pub dir: PathBuf,
    /// Its title, or its first message, or `untitled`, as the list shows it.
    pub title: String,
    /// The message's row in the transcript.
    pub message: usize,
    /// The user's turn the message is in (1 is the first), as the rewind
    /// picker numbers it; `None` before the first turn.
    pub turn: Option<u64>,
    /// `user` or `assistant`.
    pub role: String,
    /// The words around the match, on one line, with `…` where they were
    /// cut.
    pub snippet: String,
    /// The match within [`Self::snippet`], in characters (not bytes).
    pub matched: Range<usize>,
    /// The session's last use, unix millis as its index says it.
    pub at: String,
    /// The session is archived.
    pub archived: bool,
    /// The session is pinned.
    pub pinned: bool,
}

/// A match in one of the texts given to [`find`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindMatch {
    /// Which text (the message's index in the slice given).
    pub message: usize,
    /// Where in it, in characters (not bytes).
    pub chars: Range<usize>,
}

/// Every case-insensitive match of `query` in `texts`, in order: the
/// screens' Ctrl+F jumps through them (n/N, Enter/Shift+Enter). Matches do
/// not overlap. An empty or blank query finds nothing.
pub fn find<S: AsRef<str>>(texts: &[S], query: &str) -> Vec<FindMatch> {
    let Some(needle) = needle(query) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, t) in texts.iter().enumerate() {
        out.extend(
            matches_in(t.as_ref(), &needle)
                .into_iter()
                .map(|chars| FindMatch { message: i, chars }),
        );
    }
    out
}

/// Every case-insensitive match of `query` in `text`, in characters.
pub fn find_in(text: &str, query: &str) -> Vec<Range<usize>> {
    needle(query).map_or_else(Vec::new, |n| matches_in(text, &n))
}

/// The query, lowercased, as characters; `None` when blank.
fn needle(query: &str) -> Option<Vec<char>> {
    let q = query.trim();
    (!q.is_empty()).then(|| q.chars().flat_map(char::to_lowercase).collect())
}

/// Matches of `needle` (already lowercased) in `text`, as ranges of
/// `text`'s own characters. A character that lowercases to several (`İ`)
/// is matched by them all.
fn matches_in(text: &str, needle: &[char]) -> Vec<Range<usize>> {
    // The lowercased text, each character with the original it came from.
    let mut low: Vec<char> = Vec::with_capacity(text.len());
    let mut from: Vec<usize> = Vec::with_capacity(text.len());
    for (i, c) in text.chars().enumerate() {
        for l in c.to_lowercase() {
            low.push(l);
            from.push(i);
        }
    }
    let mut out = Vec::new();
    if needle.is_empty() || needle.len() > low.len() {
        return out;
    }
    let mut at = 0;
    while at + needle.len() <= low.len() {
        if low[at..at + needle.len()] == *needle {
            let start = from[at];
            let end = from[at + needle.len() - 1] + 1;
            out.push(start..end);
            at += needle.len();
        } else {
            at += 1;
        }
    }
    out
}

/// One searchable message of a session.
#[derive(Debug)]
struct Indexed {
    message: usize,
    turn: Option<u64>,
    role: &'static str,
    text: String,
}

/// A session's searchable text, as its transcript was when read: kept
/// while the file's size and time and the index's last write are the same
/// (every write to the transcript writes the index too, so a rewrite of
/// the same size within the file system's clock tick is still seen).
#[derive(Debug)]
struct Entry {
    len: u64,
    modified: SystemTime,
    updated_at: String,
    /// What the list calls an untitled session: its first message.
    first: String,
    messages: Arc<Vec<Indexed>>,
}

/// How many sessions' text the cache keeps: past it, the one least
/// recently searched goes, so a long-running window that searches many
/// projects doesn't hold every session it ever read.
const CACHE_CAP: usize = 256;

/// The cache, bounded: each entry stamped with when it was last used.
#[derive(Debug)]
struct Lru<V> {
    cap: usize,
    clock: u64,
    map: HashMap<PathBuf, (u64, V)>,
}

impl<V> Lru<V> {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            clock: 0,
            map: HashMap::new(),
        }
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// The entry for `key`, marked as just used.
    fn get(&mut self, key: &Path) -> Option<&V> {
        let now = self.tick();
        let (used, v) = self.map.get_mut(key)?;
        *used = now;
        Some(v)
    }

    /// Keep `v` for `key`; the least recently used go while there are more
    /// than the cap.
    fn insert(&mut self, key: PathBuf, v: V) {
        let now = self.tick();
        self.map.insert(key, (now, v));
        while self.map.len() > self.cap {
            let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, (used, _))| *used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.map.remove(&oldest);
        }
    }
}

fn cache() -> &'static Mutex<Lru<Entry>> {
    static CACHE: OnceLock<Mutex<Lru<Entry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Lru::new(CACHE_CAP)))
}

/// The searchable messages of `transcript`, numbered by turn as
/// [`crate::rewind::turns`] numbers them.
fn index(transcript: &[Message], turns_now: u64) -> Vec<Indexed> {
    let live = transcript
        .iter()
        .filter(|m| crate::rewind::is_turn(m))
        .count() as u64;
    let mut turn = turns_now.saturating_sub(live);
    let mut out = Vec::new();
    for (i, m) in transcript.iter().enumerate() {
        if crate::rewind::is_turn(m) {
            turn += 1;
        }
        let (role, text) = match m.role.as_str() {
            "user" if crate::rewind::is_turn(m) => ("user", crate::rewind::typed(&m.content)),
            "assistant" => ("assistant", m.content.clone()),
            _ => continue,
        };
        if text.trim().is_empty() {
            continue;
        }
        out.push(Indexed {
            message: i,
            turn: (turn > 0).then_some(turn),
            role,
            text,
        });
    }
    out
}

/// What the list calls an untitled session: its first message, or
/// `untitled`.
fn first_words(transcript: &[Message]) -> String {
    transcript
        .iter()
        .find(|m| crate::rewind::is_turn(m))
        .map(|m| {
            crate::rewind::typed(&m.content)
                .trim()
                .chars()
                .take(60)
                .collect::<String>()
        })
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "untitled".into())
}

/// The sessions of `cwd`'s project (the same ones `/sessions` lists, never
/// another project's) whose conversation holds `query`, case-insensitively:
/// newest session first, each session's hits in the order they were said.
/// At most [`MAX_HITS_PER_SESSION`] per session and [`MAX_HITS`] in all.
/// A blank query finds nothing; a session that can't be read is passed
/// over.
pub fn search(home: &Path, cwd: &Path, query: &str) -> Result<Vec<Hit>> {
    let Some(needle) = needle(query) else {
        return Ok(Vec::new());
    };
    let root = home.join("sessions").join(cwd_slug(cwd));
    let Ok(rd) = std::fs::read_dir(&root) else {
        return Ok(Vec::new());
    };
    let mut sessions: Vec<(String, Vec<Hit>)> = Vec::new();
    for ent in rd.flatten() {
        let dir = ent.path();
        if !dir.join("meta.json").is_file() {
            continue;
        }
        let Some((meta, title, messages)) = read(&dir) else {
            continue;
        };
        let mut hits = Vec::new();
        'messages: for m in messages.iter() {
            for r in matches_in(&m.text, &needle) {
                if hits.len() >= MAX_HITS_PER_SESSION {
                    break 'messages;
                }
                let (snippet, matched) = snippet(&m.text, r);
                hits.push(Hit {
                    session: meta.id.to_string(),
                    dir: dir.clone(),
                    title: title.clone(),
                    message: m.message,
                    turn: m.turn,
                    role: m.role.to_string(),
                    snippet,
                    matched,
                    at: meta.updated_at.clone(),
                    archived: meta.archived,
                    pinned: meta.pinned,
                });
            }
        }
        if !hits.is_empty() {
            sessions.push((meta.updated_at.clone(), hits));
        }
    }
    sessions.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out: Vec<Hit> = sessions.into_iter().flat_map(|(_, h)| h).collect();
    out.truncate(MAX_HITS);
    Ok(out)
}

/// A session's index, title and searchable messages: from the cache when
/// its transcript is as it was, else read again.
fn read(dir: &Path) -> Option<(crate::session::Meta, String, Arc<Vec<Indexed>>)> {
    // The index alone is cheap, and holds the marks and the title, which
    // change without the transcript changing.
    let meta: crate::session::Meta =
        serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).ok()?).ok()?;
    let title = |first: &str| {
        if meta.title.trim().is_empty() {
            first.to_string()
        } else {
            meta.title.clone()
        }
    };
    let stat = std::fs::metadata(dir.join("transcript.jsonl")).ok();
    let len = stat.as_ref().map_or(0, std::fs::Metadata::len);
    let modified = stat.as_ref().and_then(|m| m.modified().ok());
    if let (Some(modified), Ok(mut c)) = (modified, cache().lock()) {
        if let Some(e) = c.get(dir) {
            if e.len == len && e.modified == modified && e.updated_at == meta.updated_at {
                let t = title(&e.first);
                return Some((meta, t, e.messages.clone()));
            }
        }
    }
    let s = Session::open(dir).ok()?;
    let messages = Arc::new(index(&s.transcript, s.turns_now()));
    let first = first_words(&s.transcript);
    if let (Some(modified), Ok(mut c)) = (modified, cache().lock()) {
        c.insert(
            dir.to_path_buf(),
            Entry {
                len,
                modified,
                updated_at: s.meta.updated_at.clone(),
                first: first.clone(),
                messages: messages.clone(),
            },
        );
    }
    let t = if s.meta.title.trim().is_empty() {
        first
    } else {
        s.meta.title.clone()
    };
    Some((s.meta, t, messages))
}

/// The words around `hit` (characters of `text`), on one line: about
/// [`SNIPPET_CHARS`] of them, with `…` where the text was cut, and where
/// the match is in it.
fn snippet(text: &str, hit: Range<usize>) -> (String, Range<usize>) {
    let chars: Vec<char> = text.chars().collect();
    let width = hit.end - hit.start;
    let room = SNIPPET_CHARS.saturating_sub(width);
    let span = SNIPPET_CHARS.max(width);
    let start = hit.start.saturating_sub(room / 3);
    let end = (start + span).min(chars.len());
    // The room the end didn't need goes before the match.
    let start = end.saturating_sub(span).min(start);
    let mut out = String::new();
    let mut matched = 0..0;
    let mut n = 0usize;
    let mut last_space = true;
    if start > 0 {
        out.push('…');
        n += 1;
    }
    for (i, &c) in chars.iter().enumerate().take(end).skip(start) {
        if i == hit.start {
            matched.start = n;
        }
        if c.is_whitespace() && !(hit.start..hit.end).contains(&i) {
            if !last_space {
                out.push(' ');
                n += 1;
                last_space = true;
            }
        } else {
            out.push(if c.is_whitespace() { ' ' } else { c });
            n += 1;
            last_space = c.is_whitespace();
        }
        if i + 1 == hit.end {
            matched.end = n;
        }
    }
    if end < chars.len() {
        while out.ends_with(' ') {
            out.pop();
            n -= 1;
        }
        out.push('…');
    }
    (out, matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Message;

    fn msg(role: &str, content: &str) -> Message {
        Message {
            role: role.into(),
            content: content.into(),
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        }
    }

    fn session(home: &Path, cwd: &Path, said: &[(&str, &str)]) -> Session {
        let mut s = Session::create(home, cwd, "c".into(), "m".into()).unwrap();
        for (role, text) in said {
            s.push_message(msg(role, text)).unwrap();
        }
        // `updated_at` is in millis: keep the sessions apart.
        std::thread::sleep(std::time::Duration::from_millis(3));
        s
    }

    /// A word from three sessions ago is found, with the words around it,
    /// and the sessions after it don't hide it.
    #[test]
    fn a_word_from_three_sessions_ago_is_found_with_a_snippet() {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let old = session(
            home.path(),
            cwd.path(),
            &[
                ("user", "the tests are slow"),
                (
                    "assistant",
                    "The fixture spins up a Postgres container for every test; \
                     sharing one across the module makes the suite four times faster.",
                ),
            ],
        );
        for n in 0..3 {
            session(
                home.path(),
                cwd.path(),
                &[("user", &format!("unrelated work number {n}"))],
            );
        }
        let hits = Session::search(home.path(), cwd.path(), "POSTGRES").unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        let h = &hits[0];
        assert_eq!(h.session, old.meta.id.to_string());
        assert_eq!(h.message, 1);
        assert_eq!(h.turn, Some(1));
        assert_eq!(h.role, "assistant");
        assert_eq!(h.title, "the tests are slow");
        let shown: String = h.snippet.chars().skip(h.matched.start).take(8).collect();
        assert_eq!(shown, "Postgres");
        assert!(h.snippet.contains("container"), "{}", h.snippet);
        // What the user typed is searched too, by turn.
        let hits = Session::search(home.path(), cwd.path(), "number 2").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].role, "user");
        assert_eq!(hits[0].turn, Some(1));
        assert!(
            Session::search(home.path(), cwd.path(), "  ")
                .unwrap()
                .is_empty()
        );
        assert!(
            Session::search(home.path(), cwd.path(), "nowhere")
                .unwrap()
                .is_empty()
        );
    }

    /// Another project's sessions are never searched.
    #[test]
    fn another_projects_sessions_are_not_searched() {
        let home = tempfile::tempdir().unwrap();
        let here = tempfile::tempdir().unwrap();
        let there = tempfile::tempdir().unwrap();
        session(home.path(), there.path(), &[("user", "the kettle number")]);
        session(home.path(), here.path(), &[("user", "something else")]);
        assert!(
            Session::search(home.path(), here.path(), "kettle")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            Session::search(home.path(), there.path(), "kettle")
                .unwrap()
                .len(),
            1
        );
    }

    /// The cache holds at most its cap, and what goes is what was used
    /// longest ago.
    #[test]
    fn the_cache_forgets_the_least_recently_used() {
        let mut lru = Lru::new(2);
        lru.insert(PathBuf::from("a"), 1);
        lru.insert(PathBuf::from("b"), 2);
        assert_eq!(lru.get(Path::new("a")), Some(&1));
        lru.insert(PathBuf::from("c"), 3);
        assert_eq!(lru.map.len(), 2);
        assert_eq!(lru.get(Path::new("b")), None, "b was used longest ago");
        assert_eq!(lru.get(Path::new("a")), Some(&1));
        assert_eq!(lru.get(Path::new("c")), Some(&3));
        lru.insert(PathBuf::from("c"), 4);
        assert_eq!(lru.map.len(), 2, "a key put again isn't a second entry");
        assert_eq!(lru.get(Path::new("c")), Some(&4));
        const { assert!(CACHE_CAP > 0) };
    }

    /// A session that changes is read again: the cache never answers with
    /// what the transcript no longer says, and a new title is the hit's.
    #[test]
    fn the_cache_follows_the_transcript_and_the_title() {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let mut s = session(home.path(), cwd.path(), &[("user", "alpha")]);
        s.set_title("first").unwrap();
        assert!(
            Session::search(home.path(), cwd.path(), "beta")
                .unwrap()
                .is_empty()
        );
        s.push_message(msg("assistant", "beta")).unwrap();
        s.set_title("second").unwrap();
        let hits = Session::search(home.path(), cwd.path(), "beta").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "second");
        s.set_archived(true).unwrap();
        let hits = Session::search(home.path(), cwd.path(), "alpha").unwrap();
        assert!(hits[0].archived, "an archived session is still searched");
    }

    /// Tool output and the mode's note are not searched; the user's words
    /// are.
    #[test]
    fn only_what_was_said_is_searched() {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let note = crate::role::Role::Plan.hat_note().unwrap_or("");
        session(
            home.path(),
            cwd.path(),
            &[
                ("user", &format!("{note}\n\nmake it quick")),
                ("tool", "secretword from a command"),
            ],
        );
        assert!(
            Session::search(home.path(), cwd.path(), "secretword")
                .unwrap()
                .is_empty()
        );
        let hits = Session::search(home.path(), cwd.path(), "quick").unwrap();
        assert_eq!(hits.len(), 1);
        assert!(!hits[0].snippet.contains('['), "{}", hits[0].snippet);
    }

    /// Ctrl+F's matches: every one, case-insensitive, by message and
    /// character.
    #[test]
    fn find_gives_each_match_by_message_and_characters() {
        let texts = ["Find the cat. CAT!", "no", "concatenate — café cat"];
        let got = find(&texts, "Cat");
        assert_eq!(
            got,
            vec![
                FindMatch {
                    message: 0,
                    chars: 9..12
                },
                FindMatch {
                    message: 0,
                    chars: 14..17
                },
                FindMatch {
                    message: 2,
                    chars: 3..6
                },
                FindMatch {
                    message: 2,
                    chars: 19..22
                },
            ]
        );
        // Characters, not bytes: "é" is one.
        assert_eq!(find_in("café CAFÉ", "café"), vec![0..4, 5..9]);
        assert!(find(&texts, " ").is_empty());
        // Matches don't overlap.
        assert_eq!(find_in("aaaa", "aa"), vec![0..2, 2..4]);
        // A character that lowercases to two is matched as itself.
        assert_eq!(find_in("xİy", "i̇"), vec![1..2]);
    }

    /// A long message's snippet is cut around the match, on one line.
    #[test]
    fn a_snippet_is_cut_around_the_match() {
        let text = format!("{}\n\nneedle here\n{}", "a ".repeat(200), "b ".repeat(200));
        let r = find_in(&text, "needle")[0].clone();
        let (s, m) = snippet(&text, r);
        assert!(s.starts_with('…') && s.ends_with('…'), "{s}");
        assert!(!s.contains('\n'));
        assert!(
            s.chars().count() <= SNIPPET_CHARS + 2,
            "{}",
            s.chars().count()
        );
        let shown: String = s.chars().skip(m.start).take(m.end - m.start).collect();
        assert_eq!(shown, "needle");
        let (s, m) = snippet("short needle", 6..12);
        assert_eq!(s, "short needle");
        assert_eq!(m, 6..12);
    }
}
