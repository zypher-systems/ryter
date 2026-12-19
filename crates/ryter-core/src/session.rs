//! On-disk session: meta, events, transcript, spend.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, Result};
use crate::event::AgentEvent;
use crate::ids::SessionId;
use crate::llm::Message;
use crate::role::Role;
use crate::spend::{Usage, format_usd_fine};

/// What a build turn left, for an undo of only its files.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnRecord {
    /// A snapshot of the files when the turn ended.
    #[serde(default)]
    pub after: Option<String>,
    /// Gitignored files the turn wrote, which snapshots skip.
    #[serde(default)]
    pub ignored: Vec<SavedFile>,
}

/// One file's content before and after, as saved git objects (`None`: no
/// file).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedFile {
    /// Path in the project.
    pub path: String,
    /// Content before.
    pub before: Option<String>,
    /// Content after.
    pub after: Option<String>,
}

/// An undo, kept so `/redo` can reverse it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Redo {
    /// The checkpoint the undo popped, and its record. For an audit's
    /// rollback, the tree right after it, so that a later `/undo` takes
    /// back what the rollback put back and nothing it kept.
    pub checkpoint: String,
    /// Its record.
    pub record: TurnRecord,
    /// The files just before the undo.
    pub files: String,
    /// The files just after it.
    pub undone: String,
    /// What the undo put back.
    pub paths: Vec<String>,
    /// Ignored files the undo put back: `before` is what the undo replaced.
    pub ignored: Vec<SavedFile>,
    /// The undo was an audit's rollback, not a build turn undone: `/redo`
    /// brings the files back as the audit left them.
    #[serde(default)]
    pub audit: bool,
}

/// Where a forked session came from (0.73.0).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForkedFrom {
    /// The session it was forked from.
    pub id: String,
    /// The turn it was forked at: the fork holds what came before it.
    /// `None`: the whole conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
}

/// The turn a checkpoint was taken in (0.73.0), so a rewind knows which
/// checkpoints are that turn's and the ones after it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointMark {
    /// The turn's number ([`Meta::turns`] as it stood).
    pub turn: u64,
    /// When, in unix millis.
    pub at: String,
    /// What the user asked in that turn, as typed (cut to 200 characters).
    #[serde(default)]
    pub prompt: String,
}

/// Session index row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    /// What this was written as: see [`crate::schema`].
    #[serde(default = "crate::schema::unmarked")]
    pub schema: u32,
    /// Session id.
    pub id: SessionId,
    /// Working directory.
    pub cwd: PathBuf,
    /// RFC3339-ish unix millis as string for simplicity.
    pub created_at: String,
    /// Last write.
    pub updated_at: String,
    /// Active connection name.
    pub connection: String,
    /// Active model id.
    pub model: String,
    /// Display title.
    pub title: String,
    /// Sum of known USD. `None` if nothing priced yet.
    pub spend_usd_total: Option<f64>,
    /// True if any turn had unknown rates.
    #[serde(default)]
    pub spend_unknown: bool,
    /// At least one request ended without a complete accounting record.
    #[serde(default)]
    pub spend_incomplete: bool,
    /// The model whose last call had no price: its calls are left out of
    /// the total, which reads as a floor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpriced_model: Option<String>,
    /// Every model whose last call had no price. One slot was not enough:
    /// two unpriced models taking turns each replaced the other and neither
    /// was ever stopped.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub unpriced_models: std::collections::BTreeSet<String>,
    /// The plan the user last approved, as a path in the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_file: Option<String>,
    /// Build-hat checkpoints, oldest first, for `/undo`.
    #[serde(default)]
    pub checkpoints: Vec<String>,
    /// What each build turn changed, by the checkpoint it started from, so
    /// `/undo` puts back that turn's files and nothing else.
    #[serde(default)]
    pub turn_records: std::collections::BTreeMap<String, TurnRecord>,
    /// Undos `/redo` can reverse, newest last. A new build turn clears them.
    #[serde(default)]
    pub redo: Vec<Redo>,
    /// The files as the latest build turn found them: what `/changes` calls
    /// "last turn". Not moved by a file undone from `/changes`.
    #[serde(default)]
    pub turn_checkpoint: Option<String>,
    /// The hat the user left the session in. `None`, or a role from crew
    /// mode (sessions from before it was removed), means build.
    #[serde(default)]
    pub mode: Option<crate::role::Role>,
    /// The model's own list of the task's steps (#128), as it last saved it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<crate::todo::Todo>,
    /// Auto mode: Ryter goes between plan and build on its own (#129).
    /// `mode` is where it was working.
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto: bool,
    /// The session this one was forked from (0.73.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<ForkedFrom>,
    /// The user's turns so far, the compacted ones counted (0.73.0): the
    /// number of the newest. A session saved before it counts from what
    /// its transcript holds ([`Session::turns_now`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub turns: u64,
    /// The turn each checkpoint was taken in, by its commit (0.73.0).
    /// Checkpoints from before it have none.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub checkpoint_turns: std::collections::BTreeMap<String, CheckpointMark>,
    /// Pinned by the user (0.76.0): never offered by `/storage`'s
    /// cleanup. The screens show it at the top of their lists.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    /// Archived by the user (0.76.0): still listed and searched, marked,
    /// and moved out of the way by the screens. Nothing is deleted.
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// The user named the session themselves (0.76.0): no automatic title
    /// (the approved plan's goal, with `[ui] session_titles = "plan"`)
    /// replaces theirs.
    #[serde(default, skip_serializing_if = "is_false")]
    pub renamed: bool,
}

impl Meta {
    /// Whether `model`'s last call had no price. The single field is what
    /// sessions saved before the set hold.
    /// What this session has cost, in the words the rail uses: `$?.??` when
    /// nothing was priced, `≥` before a total that leaves calls out, and never
    /// `$0.00` for a session that cost something or `$?.??` for one that
    /// made no call.
    pub fn spend_label(&self) -> String {
        match (self.spend_usd_total, self.spend_unknown) {
            (Some(usd), true) if usd > 0.0 => format!("≥{}", format_usd_fine(usd)),
            (_, true) => "$?.??".into(),
            (usd, false) => format_usd_fine(usd.unwrap_or(0.0)),
        }
    }

    pub fn is_unpriced(&self, model: &str) -> bool {
        self.unpriced_models.contains(model) || self.unpriced_model.as_deref() == Some(model)
    }

    fn set_unpriced(&mut self, model: &str, unpriced: bool) {
        if unpriced {
            self.unpriced_models.insert(model.to_string());
            self.unpriced_model = Some(model.to_string());
        } else {
            self.unpriced_models.remove(model);
            if self.unpriced_model.as_deref() == Some(model) {
                self.unpriced_model = None;
            }
        }
    }
}

/// One priced model call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpendRecord {
    /// What this was written as: see [`crate::schema`].
    #[serde(default = "crate::schema::unmarked")]
    pub schema: u32,
    /// Unix millis.
    pub ts: String,
    /// Connection name.
    pub connection: String,
    /// Model id.
    pub model: String,
    /// The hat it was spent in (`crew` for a row from crew mode).
    pub role: Role,
    /// Prompt tokens.
    pub input_tokens: u64,
    /// Completion tokens.
    pub output_tokens: u64,
    /// Cached tokens: read from the cache, part of `input_tokens`.
    pub cached_tokens: u64,
    /// Tokens written to the cache, part of `input_tokens`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_write_tokens: u64,
    /// USD, or omitted when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_usd: Option<f64>,
    /// Counts and any estimated cost are a lower bound after interruption.
    #[serde(default)]
    pub incomplete: bool,
    /// A scout's call: charged to the hat that asked, but its prompt is
    /// not the conversation's size and its model has not read the
    /// conversation, so the context ring and the last reader skip it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub scout: bool,
    /// The host that served the call, where a router names one (OpenRouter
    /// does): the price depends on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// A row copied into a fork from the session it was forked from
    /// (0.73.0): the fork's own total counts it, the project's does not,
    /// since the session it came from already did.
    #[serde(default, skip_serializing_if = "is_false")]
    pub forked: bool,
    /// What kind of call it was, how fast it came and what it asked for
    /// (0.75.0). Written beside the fields above; a row written before has
    /// none of it.
    #[serde(flatten)]
    pub detail: CallDetail,
}

/// Which kind of model call a spend row is. A row without one (before
/// 0.75.0) is a scout's when it says `scout`, a turn's otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum CallKind {
    /// A round of the conversation: what the mode itself asked.
    Turn,
    /// A scout's round, charged to the mode that asked it.
    Scout,
    /// A side question (`/btw`), charged to the mode it was asked in.
    Btw,
    /// A one-off draft outside a turn (a commit message for the review).
    Draft,
    /// A keep-warm ping (0.77.0): the last request sent again while the
    /// session is idle, so the provider's cache keeps its prefix
    /// ([`crate::warm`]). Only when the user turned it on.
    CacheWarm,
}

impl CallKind {
    /// How the screens and the CSV name it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Scout => "scout",
            Self::Btw => "/btw",
            Self::Draft => "draft",
            Self::CacheWarm => "cache warm",
        }
    }
}

/// What a spend row says about its call besides the bill (0.75.0). Every
/// field is optional on disk: an older row reads as the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallDetail {
    /// The kind of call; `None` on an older row ([`SpendRecord::kind`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<CallKind>,
    /// Milliseconds from sending the request to the first token of the
    /// answer (text, reasoning or a tool call). `None`: none came.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    /// Milliseconds from sending the request to the end of its stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// The session's turn the call was made in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    /// The tools the answer asked for, by name, in the order asked; one
    /// name once. Empty: it answered without a tool.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// The MCP servers whose tools it asked for (`use_tool`'s
    /// `server__tool`), one name once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp: Vec<String>,
    /// What Ryter changed in the prompt since the conversation's call
    /// before this one, which throws a provider's prompt cache away: see
    /// [`crate::spend::CacheChange`]. Only on a turn's calls; `None` when
    /// nothing changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_change: Option<String>,
    /// The provider reported no usage, so the token counts are Ryter's
    /// estimate (bytes / 4), shown with `≈`. Never priced from.
    #[serde(default, skip_serializing_if = "is_false")]
    pub estimated: bool,
}

impl SpendRecord {
    /// What kind of call the row is, an older row's from its `scout` mark.
    pub fn kind(&self) -> CallKind {
        self.detail.call.unwrap_or(if self.scout {
            CallKind::Scout
        } else {
            CallKind::Turn
        })
    }
}

/// Open session on disk.
#[derive(Debug)]
pub struct Session {
    /// Directory containing the JSONL files.
    pub dir: PathBuf,
    /// Index.
    pub meta: Meta,
    /// Messages sent to the model.
    pub transcript: Vec<Message>,
    /// How many build turns in this process have gone on to change files.
    /// "Did that turn change anything?" was asked of the list of
    /// checkpoints, which stops growing at fifty: past that, no fix was
    /// seen as a change and no review of it was offered.
    pub changed_turns: u64,
    /// Recovery notices from opening this session, including backup paths.
    pub recovery_notices: Vec<String>,
    /// The transcript file as this instance last saw it, under the lock.
    /// Every write checks it first: another Ryter with the same session
    /// open writes behind this one's back, and the file is the session.
    seen: Seen,
    /// The user's own marks (title, pin, archive) as this instance last
    /// read or wrote them: one another Ryter changed since, and this one
    /// didn't, is taken from the file when the index is saved, so a pin
    /// set from another window is not written back off.
    flags: Flags,
}

/// The parts of the index the user sets from any window, for
/// [`Session::write_meta`]'s three-way merge.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
struct Flags {
    #[serde(default)]
    title: String,
    #[serde(default)]
    renamed: bool,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    archived: bool,
}

impl Flags {
    fn of(meta: &Meta) -> Self {
        Self {
            title: meta.title.clone(),
            renamed: meta.renamed,
            pinned: meta.pinned,
            archived: meta.archived,
        }
    }
}

/// A transcript file's length and a hash of its bytes: whether it is as an
/// instance last left it. The length alone misses a rewrite of the same
/// size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Seen {
    len: u64,
    hash: u64,
}

impl Seen {
    fn of(bytes: &[u8]) -> Self {
        // FNV-1a, 64 bits: this is a change detector, not a signature.
        let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
        });
        Self {
            len: bytes.len() as u64,
            hash,
        }
    }

    /// The file as it is now. A file not there yet is empty.
    fn read(path: &Path) -> Result<Self> {
        Ok(Self::of(&read_file(path)?))
    }
}

/// The file the conversation is kept in.
const TRANSCRIPT_FILE: &str = "transcript.jsonl";

/// The file every event of the session is logged to, each tool result
/// with the live flag that said whether it failed.
pub const EVENTS_FILE: &str = "events.jsonl";

/// A session's folder of whole tool outputs ([`Session::out_dir`]).
pub const OUT_DIR: &str = "out";

/// The most of a saved output a viewer reads: a screen has no use for
/// more, and the model reads the file itself by range.
pub const SAVED_OUTPUT_VIEW_BYTES: u64 = 8 << 20;

/// Read a tool output saved by session `session_id` under Ryter's `home`,
/// for a screen to show (the TUI's pager, the window's viewer). Only a
/// plain file directly in that session's own `out/` folder is read:
/// another session's, a link, or any other path is refused. Past
/// [`SAVED_OUTPUT_VIEW_BYTES`] the rest is left out, and the text says so.
pub fn read_saved_output(home: &Path, session_id: &str, path: &Path) -> Result<String> {
    let refused = || {
        Error::Config(format!(
            "not a saved output of this session: {}",
            path.display()
        ))
    };
    if session_id.is_empty()
        || !path.is_absolute()
        || path.components().any(|c| {
            !matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::RootDir
            )
        })
    {
        return Err(refused());
    }
    // The file itself, never a link: what a link points at is not
    // something this session saved.
    let meta = fs::symlink_metadata(path).map_err(|_| refused())?;
    if !meta.file_type().is_file() {
        return Err(refused());
    }
    let real = fs::canonicalize(path).map_err(|_| refused())?;
    let sessions = fs::canonicalize(home.join("sessions")).map_err(|_| refused())?;
    let out = real.parent().ok_or_else(refused)?;
    let session = out.parent().ok_or_else(refused)?;
    let project = session.parent().ok_or_else(refused)?;
    if out.file_name().is_none_or(|n| n != OUT_DIR)
        || session.file_name().is_none_or(|n| n != session_id)
        || project.parent() != Some(sessions.as_path())
        || real.extension().is_none_or(|e| e != "txt")
    {
        return Err(refused());
    }
    let file = File::open(&real).map_err(|e| Error::Io(e.to_string()))?;
    let mut bytes = Vec::new();
    file.take(SAVED_OUTPUT_VIEW_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Io(e.to_string()))?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if meta.len() > SAVED_OUTPUT_VIEW_BYTES {
        text.push_str(&format!(
            "\n… the first {} MB of {} bytes are shown",
            SAVED_OUTPUT_VIEW_BYTES >> 20,
            meta.len()
        ));
    }
    Ok(text)
}

/// The spend rows of the session in folder `dir`, read under the logs'
/// lock without opening the session: a screen reviewing what the session
/// it runs has spent reads them while its worker keeps appending. A
/// missing log is no rows.
pub fn read_spend_log(dir: &Path) -> Result<Vec<SpendRecord>> {
    read_jsonl(&dir.join("spend.jsonl"))
}

impl Session {
    /// Create a new session under `home/sessions/<slug>/<id>/`.
    pub fn create(home: &Path, cwd: &Path, connection: String, model: String) -> Result<Self> {
        let id = SessionId::generate();
        let dir = home.join("sessions").join(cwd_slug(cwd)).join(id.as_str());
        create_dir_private(&dir.join("notes"))?;
        let now = now_stamp();
        let meta = Meta {
            schema: crate::schema::WRITES,
            id: id.clone(),
            cwd: cwd.to_path_buf(),
            created_at: now.clone(),
            updated_at: now,
            connection,
            model,
            title: String::new(),
            spend_usd_total: None,
            spend_unknown: false,
            spend_incomplete: false,
            unpriced_model: None,
            unpriced_models: Default::default(),
            plan_file: None,
            checkpoints: Vec::new(),
            turn_records: Default::default(),
            redo: Vec::new(),
            turn_checkpoint: None,
            mode: None,
            todos: Vec::new(),
            auto: false,
            forked_from: None,
            turns: 0,
            checkpoint_turns: Default::default(),
            pinned: false,
            archived: false,
            renamed: false,
        };
        let mut s = Self {
            dir,
            flags: Flags::of(&meta),
            meta,
            transcript: Vec::new(),
            changed_turns: 0,
            recovery_notices: Vec::new(),
            seen: Seen::default(),
        };
        s.write_meta()?;
        for log in ["events.jsonl", TRANSCRIPT_FILE, "spend.jsonl"] {
            create_private(&s.dir.join(log))?;
        }
        crate::trace::log(
            home,
            &format!("session {} model={}", s.meta.id, s.meta.model),
        );
        Ok(s)
    }

    /// Open an existing session directory.
    pub fn open(dir: &Path) -> Result<Self> {
        let _lock = lock_logs(dir)?;
        let text =
            fs::read_to_string(dir.join("meta.json")).map_err(|e| Error::Io(e.to_string()))?;
        let meta: Meta = serde_json::from_str(&text).map_err(|e| Error::Io(e.to_string()))?;
        // Before anything below can write: saving a newer session's meta
        // would drop what this Ryter does not know.
        crate::schema::refuse_newer(meta.schema, dir.join("meta.json").display())?;
        let old_meta = serde_json::to_vec(&meta).map_err(|e| Error::Io(e.to_string()))?;
        // Inspect every log before changing any of them. Only a final,
        // unterminated EOF record is eligible for automatic recovery.
        let main_path = dir.join(TRANSCRIPT_FILE);
        let spend_path = dir.join("spend.jsonl");
        let main = inspect_jsonl::<Message>(&main_path, true)?;
        let spend = inspect_jsonl::<SpendRecord>(&spend_path, true)?;
        let repairs = [(&main_path, main.torn_at), (&spend_path, spend.torn_at)];
        let mut session = Self {
            dir: dir.to_path_buf(),
            flags: Flags::of(&meta),
            meta,
            transcript: main.rows,
            changed_turns: 0,
            recovery_notices: Vec::new(),
            seen: Seen::default(),
        };
        session.reconcile_spend(&spend.rows);
        // A transcript that holds images under a lower mark: raise it, so
        // an older Ryter refuses the session instead of dropping them.
        if session.meta.schema < crate::schema::PARTS
            && session.transcript.iter().any(|m| !m.parts.is_empty())
        {
            session.meta.schema = crate::schema::PARTS;
        }
        if repairs.iter().any(|(_, offset)| offset.is_some()) {
            // Persist uncertainty BEFORE discarding an incomplete record. A
            // crash during recovery must not make the next resume trust it.
            session.meta.spend_unknown = true;
            session.meta.spend_incomplete = true;
        }
        if old_meta != serde_json::to_vec(&session.meta).map_err(|e| Error::Io(e.to_string()))? {
            session.write_meta()?;
        }
        for (path, offset) in repairs {
            if let Some(offset) = offset {
                let backup = recover_prefix(path, offset)?;
                session.recovery_notices.push(format!(
                    "Recovered {} through its last complete record; original saved at {}. Spending may be incomplete.",
                    path.file_name().unwrap_or_default().to_string_lossy(), backup.display()
                ));
            }
        }
        session.seen = Seen::read(&main_path)?;
        // Files an earlier Ryter made with the process's default mode.
        keep_private(dir);
        Ok(session)
    }

    /// The append-only ledger can be ahead of cached metadata after a crash.
    /// Never reduce an older cached total: legacy writers updated meta first.
    fn reconcile_spend(&mut self, rows: &[SpendRecord]) {
        let cached = self.meta.spend_usd_total;
        let mut total: Option<f64> = None;
        for row in rows {
            self.meta.spend_unknown |= row.incomplete || row.total_usd.is_none();
            self.meta.spend_incomplete |= row.incomplete;
            match row.total_usd {
                Some(usd) if usd.is_finite() && usd >= 0.0 => {
                    total = Some(total.unwrap_or(0.0) + usd);
                    self.meta.set_unpriced(&row.model, false);
                }
                _ => {
                    self.meta.spend_unknown = true;
                    self.meta.set_unpriced(&row.model, true);
                    if row.total_usd.is_some() {
                        self.meta.spend_incomplete = true;
                    }
                }
            }
        }
        if cached.is_some_and(|v| !v.is_finite() || v < 0.0 || v > total.unwrap_or(0.0) + 1e-9) {
            if !self.meta.spend_incomplete {
                self.recovery_notices.push("Cached spending exceeds the readable ledger; kept the higher total and marked accounting incomplete.".into());
            }
            self.meta.spend_unknown = true;
            self.meta.spend_incomplete = true;
        }
        self.meta.spend_usd_total = match (cached, total) {
            (Some(old), Some(sum)) => Some(old.max(sum)),
            (old, sum) => old.or(sum),
        };
        if cached != self.meta.spend_usd_total {
            self.recovery_notices
                .push("Recovered spending totals from the session ledger.".into());
        }
    }

    /// Most recently updated session for `cwd`, if any.
    pub fn latest(home: &Path, cwd: &Path) -> Result<Option<Self>> {
        let root = home.join("sessions").join(cwd_slug(cwd));
        let Ok(rd) = fs::read_dir(&root) else {
            return Ok(None);
        };
        let mut best: Option<(String, PathBuf)> = None;
        for ent in rd.flatten() {
            let meta_path = ent.path().join("meta.json");
            let Ok(text) = fs::read_to_string(&meta_path) else {
                continue;
            };
            let Ok(meta) = serde_json::from_str::<Meta>(&text) else {
                continue;
            };
            let newer = best
                .as_ref()
                .map(|(t, _)| meta.updated_at.as_str() > t.as_str())
                .unwrap_or(true);
            if newer {
                best = Some((meta.updated_at, ent.path()));
            }
        }
        match best {
            Some((_, p)) => Ok(Some(Self::open(&p)?)),
            None => Ok(None),
        }
    }

    /// The hat the most recently updated session for `cwd` was left in,
    /// from its index alone: no conversation is opened. `None` when the
    /// project has no session. A session that never recorded a hat was
    /// left in build, as a resume of it opens: one from before sessions
    /// started in plan, that never left the hat it began in.
    pub fn latest_hat(home: &Path, cwd: &Path) -> Option<crate::role::Role> {
        latest_meta(home, cwd).map(|m| m.mode.unwrap_or(crate::role::Role::Build))
    }

    /// Whether the most recently updated session for `cwd` was left in auto
    /// mode (#129), from its index alone.
    pub fn latest_auto(home: &Path, cwd: &Path) -> bool {
        latest_meta(home, cwd).is_some_and(|m| m.auto)
    }

    /// Every project with a saved session, newest last use first: its
    /// folder (as the sessions recorded it), when it was last used (unix
    /// millis) and how many sessions it has. Folders that are gone are
    /// left out.
    pub fn projects(home: &Path) -> Vec<ProjectInfo> {
        let Ok(rd) = fs::read_dir(home.join("sessions")) else {
            return Vec::new();
        };
        let mut out: Vec<ProjectInfo> = Vec::new();
        for slug in rd.flatten() {
            let Ok(sessions) = fs::read_dir(slug.path()) else {
                continue;
            };
            let mut best: Option<Meta> = None;
            let mut count = 0;
            for ent in sessions.flatten() {
                let Ok(text) = fs::read_to_string(ent.path().join("meta.json")) else {
                    continue;
                };
                let Ok(meta) = serde_json::from_str::<Meta>(&text) else {
                    continue;
                };
                count += 1;
                if best
                    .as_ref()
                    .is_none_or(|b| meta.updated_at.as_str() > b.updated_at.as_str())
                {
                    best = Some(meta);
                }
            }
            let Some(meta) = best else { continue };
            if !meta.cwd.is_dir() || out.iter().any(|p| p.dir == meta.cwd) {
                continue;
            }
            out.push(ProjectInfo {
                dir: meta.cwd,
                updated_ms: meta.updated_at.trim().parse().unwrap_or(0),
                sessions: count,
            });
        }
        out.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
        out
    }

    /// Sessions for `cwd`, newest `updated_at` first.
    pub fn list(home: &Path, cwd: &Path) -> Result<Vec<SessionInfo>> {
        list_in(&home.join("sessions").join(cwd_slug(cwd)))
    }

    /// Open by full id or unique prefix. Prefers `cwd`, then any slug under `home/sessions`.
    pub fn find(home: &Path, cwd: Option<&Path>, query: &str) -> Result<Self> {
        let q = query.trim();
        if q.is_empty() {
            return Err(Error::Config("session id is empty".into()));
        }
        if let Some(cwd) = cwd {
            let listed = Self::list(home, cwd)?;
            if let Some(hit) = match_info(&listed, q) {
                return Self::open(&hit.dir);
            }
        }
        let root = home.join("sessions");
        let Ok(rd) = fs::read_dir(&root) else {
            return Err(Error::Config(format!("session {q} not found")));
        };
        let mut found: Vec<SessionInfo> = Vec::new();
        for slug in rd.flatten() {
            let listed = list_in(&slug.path())?;
            found.extend(match_all(&listed, q).into_iter().cloned());
        }
        match found.len() {
            0 => Err(Error::Config(format!("session {q} not found"))),
            1 => Self::open(&found[0].dir),
            _ => Err(Error::Config(format!("session id {q} is ambiguous"))),
        }
    }

    /// Open by full id or unique prefix, only if it is one of `cwd`'s
    /// sessions: [`Self::find`] falls back to every project's, which a
    /// resume, fork or export from this folder must not reach.
    pub fn find_here(home: &Path, cwd: &Path, query: &str) -> Result<Self> {
        let found = Self::find(home, Some(cwd), query)?;
        if !Self::list(home, cwd)?
            .iter()
            .any(|s| s.meta.id == found.meta.id)
        {
            return Err(Error::Config(format!(
                "session {} belongs to another directory; run from there to use it (`ryter \
                 sessions` lists this one's)",
                found.meta.id
            )));
        }
        Ok(found)
    }

    /// Set the display title (trimmed, capped): Ryter's own, from the
    /// first message or the approved plan. [`Self::rename`] is the user's,
    /// and once they have named the session this does nothing.
    pub fn set_title(&mut self, title: &str) -> Result<()> {
        if self.meta.renamed {
            return Ok(());
        }
        let t: String = title.trim().chars().take(120).collect();
        self.meta.title = t;
        self.touch()
    }

    /// The user names the session: kept over any automatic title from
    /// then on. An empty name gives the naming back to Ryter.
    pub fn rename(&mut self, title: &str) -> Result<()> {
        let t: String = title.trim().chars().take(120).collect();
        self.meta.renamed = !t.is_empty();
        self.meta.title = t;
        self.touch()
    }

    /// Title the session from the approved plan's goal (`[ui]
    /// session_titles = "plan"`): only when the user hasn't named it and
    /// the plan has a goal line. Returns whether the title changed.
    pub fn title_from_plan(&mut self, plan: &str) -> Result<bool> {
        if self.meta.renamed {
            return Ok(false);
        }
        let Some(goal) = crate::plan::goal(plan) else {
            return Ok(false);
        };
        let t: String = goal.chars().take(120).collect();
        if t == self.meta.title {
            return Ok(false);
        }
        self.set_title(&t)?;
        Ok(true)
    }

    /// Pin or unpin the session (0.76.0). A mark is not a use: the
    /// list's order and the cleanup's age go by the last write of the
    /// conversation, so `updated_at` is left as it was.
    pub fn set_pinned(&mut self, on: bool) -> Result<()> {
        self.meta.pinned = on;
        self.write_meta()
    }

    /// Archive or bring back the session (0.76.0). Nothing is deleted;
    /// `updated_at` is left as it was.
    pub fn set_archived(&mut self, on: bool) -> Result<()> {
        self.meta.archived = on;
        self.write_meta()
    }

    /// Change the user's marks on a session that is not the one open here
    /// (a row of the list): `None` leaves a mark as it is. The session that
    /// is open goes through its own [`Session`] (the worker's), so its copy
    /// of the index stays the file's.
    pub fn mark_at(
        dir: &Path,
        title: Option<&str>,
        pinned: Option<bool>,
        archived: Option<bool>,
    ) -> Result<()> {
        let mut s = Self::open(dir)?;
        if let Some(t) = title {
            let t: String = t.trim().chars().take(120).collect();
            s.meta.renamed = !t.is_empty();
            s.meta.title = t;
        }
        if let Some(p) = pinned {
            s.meta.pinned = p;
        }
        if let Some(a) = archived {
            s.meta.archived = a;
        }
        // A mark is not a use: the list's order and the cleanup's age go
        // by the last turn, so `updated_at` is left as it was.
        s.write_meta()
    }

    /// The sessions of `cwd` whose conversation holds `query`, newest
    /// first; see [`crate::search`].
    pub fn search(home: &Path, cwd: &Path, query: &str) -> Result<Vec<crate::search::Hit>> {
        crate::search::search(home, cwd, query)
    }

    /// Delete a session directory. Requires `meta.json` so we never `rm -rf` a random path.
    pub fn remove(dir: &Path) -> Result<()> {
        if !dir.join("meta.json").is_file() {
            return Err(Error::Config(format!(
                "not a session directory: {}",
                dir.display()
            )));
        }
        fs::remove_dir_all(dir).map_err(|e| Error::Io(e.to_string()))?;
        // Its pages go with it: `<home>/sessions/<project>/<id>` →
        // `<home>/pages/<id>`.
        let sessions = dir.parent().and_then(Path::parent);
        if let (Some(sessions), Some(id)) = (sessions, dir.file_name()) {
            if sessions.file_name().is_some_and(|n| n == "sessions") {
                if let Some(home) = sessions.parent() {
                    let _ = fs::remove_dir_all(crate::page::dir(home, &id.to_string_lossy()));
                }
            }
        }
        Ok(())
    }

    /// Append an event and flush.
    pub fn emit(&mut self, ev: &AgentEvent) -> Result<()> {
        append_jsonl(&self.dir.join(EVENTS_FILE), ev)?;
        self.touch()?;
        Ok(())
    }

    /// Append a message to the conversation. What another Ryter with the
    /// same session open wrote since this one last looked is taken in
    /// first, so memory is the file's before the file grows.
    pub fn push_message(&mut self, msg: Message) -> Result<()> {
        let _lock = lock_logs(&self.dir)?;
        let raised = self.mark_parts(std::slice::from_ref(&msg))?;
        let path = self.dir.join(TRANSCRIPT_FILE);
        // Nothing of the message written: a mark raised for it goes back.
        let appended = self.take_in(&path).and_then(|_| append_locked(&path, &msg));
        if let Err(e) = appended {
            self.unmark_parts(raised);
            return Err(e);
        }
        self.seen = Seen::read(&path)?;
        // A turn of the user's is numbered as it starts (0.73.0).
        if crate::rewind::is_turn(&msg) {
            self.meta.turns = self.turns_now() + 1;
        }
        self.transcript.push(msg);
        self.touch()?;
        Ok(())
    }

    /// Under the lock: where the transcript file is not as this instance
    /// last saw it, another Ryter wrote it. With this instance's own rows
    /// still in front, the rows after them are taken into memory; anything
    /// else was rewritten elsewhere, and memory follows the file, since the
    /// file is the session. Returns whether the file had changed.
    fn take_in(&mut self, path: &Path) -> Result<bool> {
        let now = Seen::read(path)?;
        if now == self.seen {
            return Ok(false);
        }
        let on_disk = inspect_jsonl::<Message>(path, false)?.rows;
        let ours = self.transcript.len();
        if on_disk.len() >= ours && on_disk[..ours] == self.transcript[..] {
            self.transcript.extend(on_disk[ours..].iter().cloned());
            self.follow_turns(false);
        } else {
            self.transcript = on_disk;
            self.follow_turns(true);
        }
        self.seen = now;
        // Rows another Ryter wrote may hold images: their mark is this
        // instance's too, before anything here writes meta.json again.
        if self.meta.schema < crate::schema::PARTS
            && self.transcript.iter().any(|m| !m.parts.is_empty())
        {
            self.meta.schema = crate::schema::PARTS;
        }
        Ok(true)
    }

    /// After another Ryter with this session open wrote the transcript:
    /// take in the turn count and checkpoint marks it saved with it, so this
    /// instance numbers the turns as the file now holds them. Rewritten (a
    /// rewind or compaction there), the index's count and marks are the
    /// file's; appended to, the count is the higher and marks this instance
    /// lacks are added. An index saved with no count (an older Ryter's)
    /// leaves the transcript to be counted.
    fn follow_turns(&mut self, rewritten: bool) {
        let Some(disk) = fs::read_to_string(self.dir.join("meta.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Meta>(&text).ok())
        else {
            return;
        };
        // The file's count after a rewrite. None there (an older Ryter
        // saved the index): the transcript is counted ([`Self::turns_now`]).
        self.meta.turns = if rewritten || disk.turns == 0 {
            disk.turns
        } else {
            self.meta.turns.max(disk.turns)
        };
        if rewritten {
            self.meta.checkpoint_turns = disk.checkpoint_turns;
        } else {
            for (sha, mark) in disk.checkpoint_turns {
                self.meta.checkpoint_turns.entry(sha).or_insert(mark);
            }
        }
    }

    /// Answer every tool call the transcript left unanswered, so providers
    /// accept it again. A turn stopped between an assistant's tool calls and
    /// their results (Esc during a command, a crash, an older Ryter) left a
    /// transcript every provider rejects, and every later message in the
    /// session failed. Returns how many calls were answered here.
    pub fn repair_unanswered(&mut self) -> Result<usize> {
        let (fixed, n) = answer_unanswered(&self.transcript);
        if n > 0 {
            self.replace_transcript(fixed)?;
        }
        Ok(n)
    }

    /// Rewrite the transcript file, after compaction. Events log is
    /// unchanged. Another Ryter with the same session open may have appended
    /// since this one last looked: those rows are kept, after the new
    /// messages, which were made from memory without them. A file that is
    /// otherwise not as this instance left it was rewritten elsewhere: it is
    /// left alone, memory follows it, and the rewrite asked for is refused,
    /// since it was made from a transcript that is no longer the file's.
    pub fn replace_transcript(&mut self, messages: Vec<Message>) -> Result<()> {
        let _lock = lock_logs(&self.dir)?;
        let raised = self.mark_parts(&messages)?;
        let path = self.dir.join(TRANSCRIPT_FILE);
        // Nothing rewritten: a mark raised for it goes back.
        match self.rewrite_locked(&path, messages) {
            Ok(messages) => {
                self.seen = Seen::read(&path)?;
                self.transcript = messages;
                self.touch()
            }
            Err(e) => {
                self.unmark_parts(raised);
                Err(e)
            }
        }
    }

    /// [`Self::replace_transcript`]'s rewrite, under the lock: the
    /// messages the file now holds, or why it was not rewritten.
    fn rewrite_locked(&mut self, path: &Path, mut messages: Vec<Message>) -> Result<Vec<Message>> {
        let path = path.to_path_buf();
        if Seen::read(&path)? != self.seen {
            let ours = self.transcript.len();
            let on_disk = inspect_jsonl::<Message>(&path, false)?.rows;
            let own_in_front = on_disk.len() >= ours && on_disk[..ours] == self.transcript[..];
            if !own_in_front {
                self.take_in(&path)?;
                return Err(Error::Io(format!(
                    "{} was rewritten by another Ryter with this session open; nothing of it was changed here",
                    path.display()
                )));
            }
            messages.extend(on_disk[ours..].iter().cloned());
            self.follow_turns(false);
        }
        atomic_write(&path, |f| {
            for m in &messages {
                let mut line = serde_json::to_string(m).map_err(|e| Error::Io(e.to_string()))?;
                line.push('\n');
                f.write_all(line.as_bytes())
                    .map_err(|e| Error::Io(e.to_string()))?;
            }
            Ok(())
        })?;
        Ok(messages)
    }

    /// Record a priced (or unpriced) model call.
    pub fn record_spend(&mut self, rec: SpendRecord) -> Result<()> {
        append_jsonl(&self.dir.join("spend.jsonl"), &rec)?;
        self.count_spend(&rec)
    }

    /// Add a row to the session's totals.
    fn count_spend(&mut self, rec: &SpendRecord) -> Result<()> {
        if rec.incomplete {
            self.meta.spend_unknown = true;
            self.meta.spend_incomplete = true;
        }
        match rec.total_usd {
            Some(v) => {
                self.meta.spend_usd_total = Some(self.meta.spend_usd_total.unwrap_or(0.0) + v);
                self.meta.set_unpriced(&rec.model, false);
            }
            None => {
                self.meta.spend_unknown = true;
                self.meta.set_unpriced(&rec.model, true);
            }
        }
        self.write_meta()
    }

    /// Where spend rows are appended.
    pub fn spend_path(&self) -> PathBuf {
        self.dir.join("spend.jsonl")
    }

    /// All spend rows.
    pub fn spend_log(&self) -> Result<Vec<SpendRecord>> {
        read_spend_log(&self.dir)
    }

    /// The newest provider `input_tokens` from the spend log, if any: the
    /// conversation's size, so a scout's rows are passed over.
    pub fn last_input_tokens(&self) -> Option<u64> {
        self.spend_log().ok()?.into_iter().rev().find_map(|r| {
            if r.input_tokens > 0 && !r.scout && !r.detail.estimated {
                Some(r.input_tokens)
            } else {
                None
            }
        })
    }

    /// The session's notes folder, which the plan hat may write in.
    pub fn notes_dir(&self) -> PathBuf {
        self.dir.join("notes")
    }

    /// Where a tool result too long for the model is kept whole, one file
    /// a call (`<call id>.txt`, `-N` added for a reused id). Removed with the session.
    pub fn out_dir(&self) -> PathBuf {
        self.dir.join(OUT_DIR)
    }

    /// Update connection + model on the session index.
    pub fn set_route(&mut self, connection: String, model: String) -> Result<()> {
        self.meta.connection = connection;
        self.meta.model = model;
        self.touch()
    }

    /// Remember the mode for resume.
    pub fn set_mode(&mut self, mode: crate::role::Role) -> Result<()> {
        self.meta.mode = Some(mode);
        self.touch()
    }

    /// Record a build-hat checkpoint (keeps the last 50).
    pub fn push_checkpoint(&mut self, sha: String) -> Result<()> {
        self.meta.checkpoints.push(sha);
        let n = self.meta.checkpoints.len();
        if n > 50 {
            self.meta.checkpoints.drain(..n - 50);
        }
        self.touch()
    }

    /// Remember where the latest build turn started.
    pub fn set_turn_checkpoint(&mut self, sha: Option<String>) -> Result<()> {
        self.meta.turn_checkpoint = sha;
        self.touch()
    }

    /// Record what the turn from checkpoint `sha` changed.
    pub fn set_turn_record(&mut self, sha: &str, record: TurnRecord) -> Result<()> {
        self.meta.turn_records.insert(sha.to_string(), record);
        // Only live checkpoints need a record.
        let live: std::collections::HashSet<&String> = self.meta.checkpoints.iter().collect();
        self.meta
            .turn_records
            .retain(|k, _| live.contains(k) || k == sha);
        self.touch()
    }

    /// Keep an undo for `/redo`.
    pub fn push_redo(&mut self, redo: Redo) -> Result<()> {
        self.meta.redo.push(redo);
        let n = self.meta.redo.len();
        if n > 20 {
            self.meta.redo.drain(..n - 20);
        }
        self.touch()
    }

    /// The newest undo, removed.
    pub fn pop_redo(&mut self) -> Result<Option<Redo>> {
        let r = self.meta.redo.pop();
        self.touch()?;
        Ok(r)
    }

    /// Forget what `/redo` could reverse: the files moved on.
    pub fn clear_redo(&mut self) -> Result<()> {
        if self.meta.redo.is_empty() {
            return Ok(());
        }
        self.meta.redo.clear();
        self.touch()
    }

    /// Drop the newest checkpoint.
    pub fn pop_checkpoint(&mut self) -> Result<Option<String>> {
        let c = self.meta.checkpoints.pop();
        self.touch()?;
        Ok(c)
    }

    /// Turn auto mode on or off for this session.
    pub fn set_auto(&mut self, on: bool) -> Result<()> {
        self.meta.auto = on;
        self.touch()
    }

    /// Keep the model's todo list.
    pub fn set_todos(&mut self, todos: Vec<crate::todo::Todo>) -> Result<()> {
        self.meta.todos = todos;
        self.touch()
    }

    /// Remember the plan the user approved.
    pub fn set_plan_file(&mut self, path: Option<String>) -> Result<()> {
        self.meta.plan_file = path;
        self.touch()
    }

    /// The number of the newest turn of the user's (0.73.0): the count kept
    /// in the index, or, for a session saved before it was kept (or by an
    /// older Ryter since), what the transcript holds, compacted turns
    /// counted. A kept count is never recounted from the transcript: an
    /// extract only estimates the turns it folded, and a number that moved
    /// would no longer match the checkpoints' marks.
    pub fn turns_now(&self) -> u64 {
        if self.meta.turns > 0 {
            self.meta.turns
        } else {
            crate::rewind::turns_held(&self.transcript)
        }
    }

    /// Say which turn checkpoint `sha` was taken in: the turn running now,
    /// and what it asked. A checkpoint a later turn starts from again (its
    /// files had not moved) is that later turn's from then on. Marks of
    /// checkpoints neither `/undo` nor `/redo` can reach any more go.
    pub fn mark_checkpoint(&mut self, sha: &str) -> Result<()> {
        let turn = self.turns_now();
        let prompt = self
            .transcript
            .iter()
            .rev()
            .find(|m| crate::rewind::is_turn(m))
            .map(|m| {
                crate::rewind::typed(&m.content)
                    .trim()
                    .chars()
                    .take(200)
                    .collect()
            })
            .unwrap_or_default();
        self.meta.checkpoint_turns.insert(
            sha.to_string(),
            CheckpointMark {
                turn,
                at: now_stamp(),
                prompt,
            },
        );
        let live: std::collections::HashSet<&String> = self
            .meta
            .checkpoints
            .iter()
            .chain(self.meta.redo.iter().map(|r| &r.checkpoint))
            .collect();
        let keep: Vec<String> = self
            .meta
            .checkpoint_turns
            .keys()
            .filter(|k| live.contains(k) || k.as_str() == sha)
            .cloned()
            .collect();
        self.meta.checkpoint_turns.retain(|k, _| keep.contains(k));
        self.touch()
    }

    /// Cut the conversation at message `at` (0.73.0): what comes from it on
    /// is kept beside the transcript as `transcript.cut-<n>.jsonl`, never
    /// deleted, and the messages before it stay. A tool call before the cut
    /// that has no result (a turn stopped mid-call) is answered, so no call
    /// is left dangling. Refused, with nothing changed, when another Ryter
    /// with this session open has written it since. Returns the cut file
    /// and how many messages went into it.
    pub fn cut_transcript(&mut self, at: usize) -> Result<(PathBuf, usize)> {
        if at > self.transcript.len() {
            return Err(Error::Config(format!(
                "no message {at}: the conversation has {}",
                self.transcript.len()
            )));
        }
        let _lock = lock_logs(&self.dir)?;
        let path = self.dir.join(TRANSCRIPT_FILE);
        self.refuse_written_elsewhere(&path)?;
        let (kept, _) = answer_unanswered(&self.transcript[..at]);
        let tail = &self.transcript[at..];
        let cut = next_cut_path(&self.dir);
        let mut file = create_private(&cut)?;
        for m in tail {
            let mut line = serde_json::to_string(m).map_err(|e| Error::Io(e.to_string()))?;
            line.push('\n');
            file.write_all(line.as_bytes())
                .map_err(|e| Error::Io(e.to_string()))?;
        }
        file.sync_all().map_err(|e| Error::Io(e.to_string()))?;
        drop(file);
        atomic_write(&path, |f| {
            for m in &kept {
                let mut line = serde_json::to_string(m).map_err(|e| Error::Io(e.to_string()))?;
                line.push('\n');
                f.write_all(line.as_bytes())
                    .map_err(|e| Error::Io(e.to_string()))?;
            }
            Ok(())
        })?;
        let n = tail.len();
        self.seen = Seen::read(&path)?;
        self.transcript = kept;
        self.touch()?;
        Ok((cut, n))
    }

    /// Whether [`Self::cut_transcript`] would be refused now because another
    /// Ryter with this session open wrote the transcript since this one
    /// looked: asked before a rewind touches the files, so a refusal leaves
    /// them alone too. Refused, memory follows the file.
    pub(crate) fn check_cut(&mut self) -> Result<()> {
        let _lock = lock_logs(&self.dir)?;
        let path = self.dir.join(TRANSCRIPT_FILE);
        self.refuse_written_elsewhere(&path)
    }

    /// Under the lock: refused, and memory following the file, when the
    /// transcript is not as this instance last saw it.
    fn refuse_written_elsewhere(&mut self, path: &Path) -> Result<()> {
        if Seen::read(path)? != self.seen {
            self.take_in(path)?;
            return Err(Error::Io(format!(
                "{} was written by another Ryter with this session open; nothing was rewound",
                path.display()
            )));
        }
        Ok(())
    }

    /// Put the checkpoints, their records and marks, and what `/redo` can
    /// reverse back as `before` had them: a rewind of files refused part
    /// way leaves the index as it found it.
    pub(crate) fn restore_checkpoints(&mut self, before: &Meta) -> Result<()> {
        self.meta.checkpoints = before.checkpoints.clone();
        self.meta.turn_records = before.turn_records.clone();
        self.meta.redo = before.redo.clone();
        self.meta.turn_checkpoint = before.turn_checkpoint.clone();
        self.meta.checkpoint_turns = before.checkpoint_turns.clone();
        self.touch()
    }

    /// Save the index after fields were set on [`Self::meta`] directly.
    pub fn save_meta(&mut self) -> Result<()> {
        self.touch()
    }

    fn touch(&mut self) -> Result<()> {
        self.meta.updated_at = now_stamp();
        self.write_meta()
    }

    /// Before the first image or PDF is written, mark the session
    /// [`crate::schema::PARTS`]: an older Ryter then refuses it instead of
    /// saving it again without them.
    ///
    /// Called under the logs' lock. Returns the mark before, when this call
    /// raised it, for [`Self::unmark_parts`].
    fn mark_parts(&mut self, messages: &[Message]) -> Result<Option<u32>> {
        if self.meta.schema < crate::schema::PARTS && messages.iter().any(|m| !m.parts.is_empty()) {
            let before = self.meta.schema;
            self.meta.schema = crate::schema::PARTS;
            if let Err(e) = self.write_meta() {
                self.meta.schema = before;
                return Err(e);
            }
            return Ok(Some(before));
        }
        Ok(None)
    }

    /// The write [`Self::mark_parts`] raised the mark for failed with
    /// nothing written: put the mark back to `raised`'s, in memory and on
    /// disk, so a session that holds no image or PDF stays readable by an
    /// older Ryter. Still under the logs' lock. Left raised when anything
    /// in the transcript, here or in the file, holds a part (another Ryter
    /// wrote one), or the file can't be read to tell; a meta write that
    /// fails leaves it raised too, which is safe.
    fn unmark_parts(&mut self, raised: Option<u32>) {
        let Some(before) = raised else {
            return;
        };
        let has_parts = |rows: &[Message]| rows.iter().any(|m| !m.parts.is_empty());
        if has_parts(&self.transcript) {
            return;
        }
        let path = self.dir.join(TRANSCRIPT_FILE);
        match inspect_jsonl::<Message>(&path, false) {
            Ok(file) if !has_parts(&file.rows) => {}
            _ => return,
        }
        self.meta.schema = before;
        let Ok(body) = serde_json::to_vec_pretty(&self.meta) else {
            return;
        };
        let _ = atomic_write(&self.dir.join("meta.json"), |f| {
            f.write_all(&body).map_err(|e| Error::Io(e.to_string()))
        });
    }

    /// Save the index. The mark on disk is never lowered: another Ryter
    /// with this session open may have raised it (an image it wrote), and
    /// this instance's older copy of the meta must not write it back down.
    fn write_meta(&mut self) -> Result<()> {
        let path = self.dir.join("meta.json");
        if let Some(on_disk) = disk_schema(&path) {
            self.meta.schema = self.meta.schema.max(on_disk);
        }
        // The user's marks: one this instance left alone and another
        // changed on disk (a pin from another window) is the disk's.
        if let Some(disk) = disk_flags(&path) {
            let was = self.flags.clone();
            let ours_unchanged = self.meta.title == was.title && self.meta.renamed == was.renamed;
            let theirs_changed = disk.title != was.title || disk.renamed != was.renamed;
            // The user's name from elsewhere beats an automatic one here.
            if ours_unchanged || (theirs_changed && disk.renamed && !self.meta.renamed) {
                self.meta.title = disk.title;
                self.meta.renamed = disk.renamed;
            }
            if self.meta.pinned == was.pinned {
                self.meta.pinned = disk.pinned;
            }
            if self.meta.archived == was.archived {
                self.meta.archived = disk.archived;
            }
        }
        let body = serde_json::to_vec_pretty(&self.meta).map_err(|e| Error::Io(e.to_string()))?;
        atomic_write(&path, |f| {
            f.write_all(&body).map_err(|e| Error::Io(e.to_string()))
        })?;
        self.flags = Flags::of(&self.meta);
        Ok(())
    }
}

/// Where the next cut tail of a conversation goes: `transcript.cut-<n>.jsonl`,
/// `n` one past the highest already there.
fn next_cut_path(dir: &Path) -> PathBuf {
    let highest = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_prefix("transcript.cut-")?
                .strip_suffix(".jsonl")?
                .parse::<u32>()
                .ok()
        })
        .max()
        .unwrap_or(0);
    dir.join(format!("transcript.cut-{}.jsonl", highest + 1))
}

/// The `schema` mark of the meta.json at `path`, if it can be read.
fn disk_schema(path: &Path) -> Option<u32> {
    #[derive(Deserialize)]
    struct Mark {
        #[serde(default = "crate::schema::unmarked")]
        schema: u32,
    }
    let text = fs::read(path).ok()?;
    serde_json::from_slice::<Mark>(&text).ok().map(|m| m.schema)
}

/// The user's marks in the meta.json at `path`, if it can be read.
fn disk_flags(path: &Path) -> Option<Flags> {
    let text = fs::read(path).ok()?;
    serde_json::from_slice::<Flags>(&text).ok()
}

/// One project in [`Session::projects`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInfo {
    /// The project's folder.
    pub dir: PathBuf,
    /// Its newest session's last write, unix millis.
    pub updated_ms: u64,
    /// How many sessions it has.
    pub sessions: usize,
}

/// One row for `/resume` and `ryter sessions`.
#[derive(Debug, Clone)]
pub struct SessionInfo {
    /// Session directory.
    pub dir: PathBuf,
    /// Index.
    pub meta: Meta,
    /// Title, or first user line, or `untitled`.
    pub preview: String,
    /// Transcript length (user + assistant + tool rows).
    pub messages: usize,
}

impl SessionInfo {
    /// Short id (first 8 hex-ish chars).
    pub fn short_id(&self) -> String {
        self.meta.id.as_str().chars().take(8).collect()
    }

    /// `updated_at` as unix milliseconds, if parseable.
    pub fn updated_millis(&self) -> Option<u64> {
        self.meta.updated_at.trim().parse().ok()
    }
}

fn list_in(root: &Path) -> Result<Vec<SessionInfo>> {
    let Ok(rd) = fs::read_dir(root) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for ent in rd.flatten() {
        let dir = ent.path();
        if !dir.join("meta.json").is_file() {
            continue;
        }
        let Ok(s) = Session::open(&dir) else {
            continue;
        };
        let preview = if !s.meta.title.trim().is_empty() {
            s.meta.title.clone()
        } else {
            s.transcript
                .iter()
                .find(|m| m.role == "user")
                .map(|m| m.content.chars().take(60).collect())
                .filter(|t: &String| !t.trim().is_empty())
                .unwrap_or_else(|| "untitled".into())
        };
        out.push(SessionInfo {
            dir,
            messages: s.transcript.len(),
            meta: s.meta,
            preview,
        });
    }
    out.sort_by(|a, b| b.meta.updated_at.cmp(&a.meta.updated_at));
    Ok(out)
}

fn match_info<'a>(listed: &'a [SessionInfo], q: &str) -> Option<&'a SessionInfo> {
    let hits = match_all(listed, q);
    if hits.len() == 1 { Some(hits[0]) } else { None }
}

fn match_all<'a>(listed: &'a [SessionInfo], q: &str) -> Vec<&'a SessionInfo> {
    let exact: Vec<_> = listed.iter().filter(|s| s.meta.id.as_str() == q).collect();
    if !exact.is_empty() {
        return exact;
    }
    listed
        .iter()
        .filter(|s| s.meta.id.as_str().starts_with(q) || s.short_id() == q)
        .collect()
}

/// Build a spend row from usage + optional USD.
pub fn spend_record(
    connection: String,
    model: String,
    role: Role,
    usage: Usage,
    total_usd: Option<f64>,
) -> SpendRecord {
    SpendRecord {
        schema: crate::schema::WRITES,
        ts: now_stamp(),
        connection,
        model,
        role,
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cached_tokens: usage.cached_tokens,
        cache_write_tokens: usage.cache_write_tokens,
        total_usd,
        incomplete: false,
        scout: false,
        host: None,
        forked: false,
        detail: CallDetail::default(),
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The index of the most recently updated session for `cwd`.
fn latest_meta(home: &Path, cwd: &Path) -> Option<Meta> {
    let root = home.join("sessions").join(cwd_slug(cwd));
    let rd = fs::read_dir(&root).ok()?;
    let mut best: Option<Meta> = None;
    for ent in rd.flatten() {
        let Ok(text) = fs::read_to_string(ent.path().join("meta.json")) else {
            continue;
        };
        let Ok(meta) = serde_json::from_str::<Meta>(&text) else {
            continue;
        };
        if best
            .as_ref()
            .is_none_or(|b| meta.updated_at.as_str() > b.updated_at.as_str())
        {
            best = Some(meta);
        }
    }
    best
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// How every stand-in for a call that never ran begins: the model is
/// told so, and a saved session read back shows the call as stopped,
/// not as failed.
pub const NOT_RUN: &str = "not run:";

/// What stands in for a result that never came.
pub const UNANSWERED: &str = "not run: the turn was stopped before this call ran";

/// What a call still waiting is answered with when the user stops the turn.
pub const CANCELLED: &str = "cancelled by the user";

/// How the refusal of a call whose arguments were not JSON begins. The
/// model's own call failed, so it must not read as a stand-in: it is
/// worded apart from [`NOT_RUN`].
pub const BAD_ARGUMENTS: &str = "error: the arguments were not valid JSON";

/// How that refusal began before it had its own wording, as older saved
/// sessions still have it.
const OLD_BAD_ARGUMENTS: &str = "not run: the arguments were not valid JSON";

/// The refusal for a call whose arguments did not parse, with the parser's
/// reason.
pub fn bad_arguments(why: impl std::fmt::Display) -> String {
    format!(
        "{BAD_ARGUMENTS} ({why}), so the call did not run. Send it again with the \
         arguments as one JSON object."
    )
}

/// Whether a saved tool result refuses a call for arguments that were not
/// JSON, in either wording: a failure of the model's call.
pub fn bad_arguments_refusal(output: &str) -> bool {
    output.starts_with(BAD_ARGUMENTS) || output.starts_with(OLD_BAD_ARGUMENTS)
}

/// Whether a saved tool result is one of the stand-ins for a call that
/// never ran ([`NOT_RUN`], [`UNANSWERED`], [`CANCELLED`]). The refusal of
/// arguments that were not JSON began with `not run:` too in older
/// sessions; it is the model's failure, not a stand-in.
pub fn never_ran(output: &str) -> bool {
    output == CANCELLED || (output.starts_with(NOT_RUN) && !bad_arguments_refusal(output))
}

/// `messages` with a stand-in result after every tool call that has none.
pub(crate) fn answer_unanswered(messages: &[Message]) -> (Vec<Message>, usize) {
    let mut out = Vec::with_capacity(messages.len());
    let mut added = 0;
    let mut i = 0;
    while i < messages.len() {
        let m = &messages[i];
        out.push(m.clone());
        i += 1;
        let Some(calls) = m.tool_calls.as_ref().filter(|_| m.role == "assistant") else {
            continue;
        };
        let mut answered = std::collections::HashSet::new();
        while i < messages.len() && messages[i].role == "tool" {
            if let Some(id) = &messages[i].tool_call_id {
                answered.insert(id.clone());
            }
            out.push(messages[i].clone());
            i += 1;
        }
        for c in calls.iter().filter(|c| !answered.contains(&c.id)) {
            out.push(Message {
                role: "tool".into(),
                content: UNANSWERED.into(),
                tool_call_id: Some(c.id.clone()),
                tool_calls: None,
                messages_blocks: None,
                reasoning_details: None,
                parts: Vec::new(),
            });
            added += 1;
        }
    }
    (out, added)
}

/// Append one record, under the directory lock.
pub(crate) fn append_jsonl<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let _lock = lock_logs(path.parent().unwrap_or_else(|| Path::new(".")))?;
    append_locked(path, value)
}

/// Append one record to a log whose directory lock the caller holds. The
/// lock is not taken again: a second `flock` on another descriptor of the
/// same file would wait on the first.
fn append_locked<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut options = OpenOptions::new();
    options.create(true).read(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(path).map_err(|e| Error::Io(e.to_string()))?;
    // A complete final JSON value without a newline is valid. Separate it
    // from the next append instead of concatenating two JSON objects.
    if f.metadata().map_err(|e| Error::Io(e.to_string()))?.len() > 0 {
        f.seek(SeekFrom::End(-1))
            .map_err(|e| Error::Io(e.to_string()))?;
        let mut last = [0];
        f.read_exact(&mut last)
            .map_err(|e| Error::Io(e.to_string()))?;
        if last[0] != b'\n' {
            f.write_all(b"\n").map_err(|e| Error::Io(e.to_string()))?;
        }
    }
    let mut line = serde_json::to_string(value).map_err(|e| Error::Io(e.to_string()))?;
    line.push('\n');
    f.write_all(line.as_bytes())
        .map_err(|e| Error::Io(e.to_string()))?;
    f.flush().map_err(|e| Error::Io(e.to_string()))?;
    f.sync_all().map_err(|e| Error::Io(e.to_string()))?;
    Ok(())
}

/// The file's bytes; a file not there yet is empty.
fn read_file(path: &Path) -> Result<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(Error::Io(e.to_string())),
    }
}

/// A session's folder and the folders down to it, readable by this account
/// alone. The home folder above `sessions/` is left as the user has it.
fn create_dir_private(dir: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir).map_err(|e| Error::Io(e.to_string()))
}

/// Tighten a session folder and its logs that an earlier Ryter created with
/// the process's default mode. Best effort: a mode that can't be changed is
/// left, and the session still opens.
fn keep_private(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        for log in ["events.jsonl", TRANSCRIPT_FILE, "spend.jsonl", "meta.json"] {
            let _ = fs::set_permissions(dir.join(log), fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

struct JsonLog<T> {
    rows: Vec<T>,
    torn_at: Option<u64>,
}

fn read_jsonl<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Vec<T>> {
    let _lock = lock_logs(path.parent().unwrap_or_else(|| Path::new(".")))?;
    Ok(inspect_jsonl(path, false)?.rows)
}

fn inspect_jsonl<T: for<'de> Deserialize<'de>>(path: &Path, recover: bool) -> Result<JsonLog<T>> {
    let f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(JsonLog {
                rows: Vec::new(),
                torn_at: None,
            });
        }
        Err(e) => return Err(Error::Io(e.to_string())),
    };
    let mut reader = BufReader::new(f);
    let mut out = JsonLog {
        rows: Vec::new(),
        torn_at: None,
    };
    let mut offset = 0;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader
            .read_until(b'\n', &mut line)
            .map_err(|e| Error::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        if !line.iter().all(u8::is_ascii_whitespace) {
            match serde_json::from_slice(&line) {
                Ok(row) => out.rows.push(row),
                Err(e) => {
                    let split_utf8 = std::str::from_utf8(&line).err().is_some_and(|e| {
                        e.error_len().is_none()
                            && serde_json::from_slice::<serde_json::Value>(&line[..e.valid_up_to()])
                                .is_err_and(|error| error.is_eof())
                    });
                    if recover && !line.ends_with(b"\n") && (e.is_eof() || split_utf8) {
                        out.torn_at = Some(offset);
                        break;
                    }
                    return Err(Error::Io(format!(
                        "{} at byte {offset}: {e}; original left unchanged",
                        path.display()
                    )));
                }
            }
        }
        offset += n as u64;
    }
    Ok(out)
}

/// Readers that may repair a tail and writers agree on one directory lock.
/// Advisory locking leaves stale lock files harmless after a process exits.
fn lock_logs(dir: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(dir.join(".jsonl.lock"))
        .map_err(|e| Error::Io(e.to_string()))?;
    #[cfg(unix)]
    rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive)
        .map_err(|e| Error::Io(e.to_string()))?;
    Ok(file)
}

fn sync_parent(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path.parent().unwrap_or_else(|| Path::new(".")))
        .and_then(|d| d.sync_all())
        .map_err(|e| Error::Io(e.to_string()))?;
    Ok(())
}

fn create_private(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(|e| Error::Io(e.to_string()))
}

/// Unique staging files prevent concurrent writes from sharing a temporary
/// pathname. The replacement and its directory entry are synced before return.
fn atomic_write(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", SessionId::generate()));
    let result = (|| {
        let mut f = create_private(&tmp)?;
        write(&mut f)?;
        f.sync_all().map_err(|e| Error::Io(e.to_string()))?;
        fs::rename(&tmp, path).map_err(|e| Error::Io(e.to_string()))?;
        sync_parent(path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn recover_prefix(path: &Path, length: u64) -> Result<PathBuf> {
    let backup = path.with_extension(format!("jsonl.recovery-{}.bak", SessionId::generate()));
    let mut original = File::open(path).map_err(|e| Error::Io(e.to_string()))?;
    let mut saved = create_private(&backup)?;
    std::io::copy(&mut original, &mut saved).map_err(|e| Error::Io(e.to_string()))?;
    saved.sync_all().map_err(|e| Error::Io(e.to_string()))?;
    sync_parent(&backup)?;
    original.rewind().map_err(|e| Error::Io(e.to_string()))?;
    atomic_write(path, |f| {
        std::io::copy(&mut original.take(length), f).map_err(|e| Error::Io(e.to_string()))?;
        Ok(())
    })?;
    Ok(backup)
}

fn now_stamp() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    ms.to_string()
}

pub fn cwd_slug(cwd: &Path) -> String {
    let raw = cwd.to_string_lossy();
    let mut enc = String::new();
    for b in raw.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => enc.push(*b as char),
            _ => enc.push_str(&format!("%{b:02X}")),
        }
    }
    if enc.len() <= 200 {
        enc
    } else {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut h = DefaultHasher::new();
        raw.hash(&mut h);
        format!("p-{:016x}", h.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: &str, content: &str) -> Message {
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

    /// Pinned and archived (0.76.0) round-trip through the index, are
    /// on the list's rows, leave `updated_at` alone, and a session saved
    /// before them reads as neither.
    #[test]
    fn pinned_and_archived_round_trip_and_are_listed() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut s = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        let text = fs::read_to_string(s.dir.join("meta.json")).unwrap();
        assert!(
            !text.contains("pinned") && !text.contains("archived") && !text.contains("renamed"),
            "unset, they are not written: {text}"
        );
        let used = s.meta.updated_at.clone();
        s.set_pinned(true).unwrap();
        s.set_archived(true).unwrap();
        assert_eq!(s.meta.updated_at, used, "a mark is not a use");
        let again = Session::open(&s.dir).unwrap();
        assert!(again.meta.pinned && again.meta.archived);
        let listed = Session::list(home.path(), cwd.path()).unwrap();
        assert_eq!(listed.len(), 1, "an archived session is still listed");
        assert!(listed[0].meta.archived && listed[0].meta.pinned);
        s.set_archived(false).unwrap();
        assert!(!Session::open(&s.dir).unwrap().meta.archived);
        // An index from before 0.76.0.
        let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
        v.as_object_mut().unwrap().remove("pinned");
        let old: Meta = serde_json::from_value(v).unwrap();
        assert!(!old.pinned && !old.archived && !old.renamed);
    }

    /// A pin or a name set from another window (on disk) is kept when the
    /// open session saves its index next; a change of its own wins.
    #[test]
    fn marks_from_another_window_survive_the_open_sessions_save() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut open = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        open.set_title("first words").unwrap();
        Session::mark_at(&open.dir, Some("my name"), Some(true), Some(true)).unwrap();
        open.push_message(message("user", "more")).unwrap();
        let disk = Session::open(&open.dir).unwrap().meta;
        assert_eq!(disk.title, "my name");
        assert!(disk.renamed && disk.pinned && disk.archived);
        assert_eq!(open.meta.title, "my name");
        // Its own unpin wins over the file's pin.
        open.set_pinned(false).unwrap();
        let disk = Session::open(&open.dir).unwrap().meta;
        assert!(!disk.pinned && disk.archived);
        // An automatic title here doesn't replace the user's from there.
        Session::mark_at(&open.dir, Some("theirs"), None, None).unwrap();
        open.set_title("automatic").unwrap();
        assert_eq!(Session::open(&open.dir).unwrap().meta.title, "theirs");
    }

    /// `[ui] session_titles = "plan"`: the approved plan's goal names the
    /// session, unless the user named it; a plan with no goal leaves it.
    #[test]
    fn a_plan_titles_the_session_unless_the_user_named_it() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut s = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        s.set_title("can you look at the exports").unwrap();
        assert!(!s.title_from_plan("## Steps\n1. x\n").unwrap());
        assert_eq!(s.meta.title, "can you look at the exports");
        assert!(
            s.title_from_plan("## Goal\nReports download as CSV.\n\n## Steps\n1. x\n")
                .unwrap()
        );
        assert_eq!(s.meta.title, "Reports download as CSV.");
        assert!(!s.meta.renamed);
        s.rename("csv work").unwrap();
        assert!(s.meta.renamed);
        assert!(!s.title_from_plan("## Goal\nSomething else\n").unwrap());
        assert_eq!(s.meta.title, "csv work");
        // An empty name gives the naming back.
        s.rename("  ").unwrap();
        assert!(!s.meta.renamed);
        assert!(s.title_from_plan("## Goal\nSomething else\n").unwrap());
        assert_eq!(s.meta.title, "Something else");
    }

    /// The window's project chooser: each project once, with its session
    /// count, newest first; a folder that is gone is left out.
    #[test]
    fn projects_lists_each_folder_once_newest_first() {
        let home = TempDir::new().unwrap();
        let one = TempDir::new().unwrap();
        let two = TempDir::new().unwrap();
        let gone = TempDir::new().unwrap();
        Session::create(home.path(), gone.path(), "c".into(), "m".into()).unwrap();
        let gone_path = gone.path().to_path_buf();
        drop(gone);
        Session::create(home.path(), one.path(), "c".into(), "m".into()).unwrap();
        Session::create(home.path(), one.path(), "c".into(), "m".into()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        Session::create(home.path(), two.path(), "c".into(), "m".into()).unwrap();
        let got = Session::projects(home.path());
        let dirs: Vec<_> = got.iter().map(|p| p.dir.clone()).collect();
        assert_eq!(dirs, [two.path().to_path_buf(), one.path().to_path_buf()]);
        assert_eq!(got[1].sessions, 2);
        assert!(!dirs.contains(&gone_path));
        assert!(Session::projects(&home.path().join("none")).is_empty());
    }

    /// Two Ryters with the same session open: a compaction in one keeps
    /// what the other appended behind its back, and the other's rewrite,
    /// from a transcript that is no longer the file's, is refused with the
    /// file left as it was.
    #[test]
    fn a_rewrite_keeps_what_another_instance_appended() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut a = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        a.push_message(message("user", "one")).unwrap();
        a.push_message(message("assistant", "two")).unwrap();
        let mut b = Session::open(&a.dir).unwrap();
        b.push_message(message("user", "three")).unwrap();
        // A compacts to a summary: B's row survives, after it.
        a.replace_transcript(vec![message("assistant", "summary")])
            .unwrap();
        assert_eq!(said(&a.transcript), ["summary", "three"]);
        assert_eq!(
            said(&Session::open(&a.dir).unwrap().transcript),
            ["summary", "three"]
        );
        // B's transcript is not the file's any more: its rewrite is refused.
        let err = b
            .replace_transcript(vec![message("user", "x")])
            .unwrap_err();
        assert!(
            err.to_string().contains("rewritten by another Ryter"),
            "{err}"
        );
        assert_eq!(
            said(&Session::open(&a.dir).unwrap().transcript),
            ["summary", "three"]
        );
        // B may still append, and A's next compaction keeps that too.
        b.push_message(message("user", "four")).unwrap();
        a.replace_transcript(vec![message("assistant", "summary2")])
            .unwrap();
        assert_eq!(
            said(&Session::open(&a.dir).unwrap().transcript),
            ["summary2", "four"]
        );
        // Nothing appended: the rewrite is as written.
        a.replace_transcript(vec![message("assistant", "summary3")])
            .unwrap();
        assert_eq!(
            said(&Session::open(&a.dir).unwrap().transcript),
            ["summary3"]
        );
    }

    /// A write of an image that fails with nothing written puts the parts
    /// mark back, in memory and on disk: the session holds no image, so an
    /// older Ryter may still open it (#243's review).
    #[cfg(unix)]
    #[test]
    fn a_failed_write_puts_the_parts_mark_back() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut a = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        let before = a.meta.schema;
        assert!(before < crate::schema::PARTS);
        let on_disk = |dir: &Path| disk_schema(&dir.join("meta.json")).unwrap();
        let shot = || {
            let mut m = message("user", "see this");
            m.parts = vec![crate::media::from_bytes("shot.png", crate::media::SAMPLE_PNG).unwrap()];
            m
        };
        // The append fails: the transcript is a link into a folder that
        // is not there, so it can't be made (root too).
        let transcript = a.dir.join(TRANSCRIPT_FILE);
        let _ = fs::remove_file(&transcript);
        std::os::unix::fs::symlink(a.dir.join("gone/transcript.jsonl"), &transcript).unwrap();
        assert!(a.push_message(shot()).is_err());
        assert_eq!(a.meta.schema, before);
        assert_eq!(on_disk(&a.dir), before);
        // A plain append that fails leaves it as it was, too.
        assert!(a.push_message(message("user", "plain")).is_err());
        assert_eq!(on_disk(&a.dir), before);
        fs::remove_file(&transcript).unwrap();
        // A rewrite refused, since another Ryter rewrote the file: nothing
        // of it written, the mark back.
        a.push_message(message("user", "one")).unwrap();
        let mut b = Session::open(&a.dir).unwrap();
        a.replace_transcript(vec![message("assistant", "summary")])
            .unwrap();
        assert!(b.replace_transcript(vec![shot()]).is_err());
        assert_eq!(b.meta.schema, before);
        assert_eq!(on_disk(&a.dir), before);
        // Written: raised, and it stays.
        a.push_message(shot()).unwrap();
        assert_eq!(on_disk(&a.dir), crate::schema::PARTS);
        a.replace_transcript(vec![shot(), message("assistant", "summary2")])
            .unwrap();
        // Another Ryter's image is in the file: a failed write of its own
        // never lowers the mark.
        b.meta.schema = before;
        let refused = b.replace_transcript(vec![shot()]);
        assert!(refused.is_err());
        assert_eq!(on_disk(&a.dir), crate::schema::PARTS);
    }

    /// Two Ryters with the same session open: the one that writes an
    /// image raises the mark, and the other, still holding the older meta,
    /// never writes it back down, by any of its meta writes. A session
    /// found with images under a lower mark is raised on open.
    #[test]
    fn another_instance_never_lowers_the_parts_mark() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut a = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        a.push_message(message("user", "one")).unwrap();
        let mut b = Session::open(&a.dir).unwrap();
        assert_eq!(b.meta.schema, crate::schema::WRITES);
        let mut shot = message("user", "see this");
        shot.parts = vec![crate::media::from_bytes("shot.png", crate::media::SAMPLE_PNG).unwrap()];
        a.push_message(shot).unwrap();
        let on_disk = || disk_schema(&a.dir.join("meta.json")).unwrap();
        assert_eq!(on_disk(), crate::schema::PARTS);
        // A meta write with nothing taken in.
        b.set_title("renamed").unwrap();
        assert_eq!(on_disk(), crate::schema::PARTS);
        // An append that takes A's image row in.
        b.push_message(message("assistant", "seen")).unwrap();
        assert_eq!(b.meta.schema, crate::schema::PARTS);
        assert_eq!(on_disk(), crate::schema::PARTS);
        // A spend row.
        b.record_spend(spend_record(
            "c".into(),
            "m".into(),
            Role::Build,
            Usage::default(),
            Some(0.01),
        ))
        .unwrap();
        assert_eq!(on_disk(), crate::schema::PARTS);
        // Written down by something else: open raises it again.
        let path = a.dir.join("meta.json");
        let text = fs::read_to_string(&path).unwrap();
        let mut meta: serde_json::Value = serde_json::from_str(&text).unwrap();
        meta["schema"] = 1.into();
        fs::write(&path, serde_json::to_vec(&meta).unwrap()).unwrap();
        let c = Session::open(&a.dir).unwrap();
        assert_eq!(c.meta.schema, crate::schema::PARTS);
        assert_eq!(on_disk(), crate::schema::PARTS);
    }

    /// Both Ryters append: an append takes in what the other wrote first,
    /// so a compaction's input has it, and a stale instance's append after
    /// the other's compaction follows the file instead of hiding it. A
    /// rewrite of the same length is still another Ryter's.
    #[test]
    fn an_append_takes_in_what_another_instance_wrote() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut a = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        a.push_message(message("user", "one")).unwrap();
        let mut b = Session::open(&a.dir).unwrap();
        b.push_message(message("user", "from-b")).unwrap();
        a.push_message(message("user", "from-a")).unwrap();
        assert_eq!(said(&a.transcript), ["one", "from-b", "from-a"]);
        assert_eq!(
            said(&Session::open(&a.dir).unwrap().transcript),
            ["one", "from-b", "from-a"]
        );
        // A compacts what it now holds, B's row among it.
        a.replace_transcript(vec![message("assistant", "summary")])
            .unwrap();
        assert_eq!(
            said(&Session::open(&a.dir).unwrap().transcript),
            ["summary"]
        );
        // B, stale, appends: its memory follows the file, and the file keeps
        // the compaction.
        b.push_message(message("user", "late")).unwrap();
        assert_eq!(said(&b.transcript), ["summary", "late"]);
        assert_eq!(
            said(&Session::open(&a.dir).unwrap().transcript),
            ["summary", "late"]
        );
        // The same number of bytes is not the same file.
        let mut a = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        a.push_message(message("user", "hello")).unwrap();
        let mut b = Session::open(&a.dir).unwrap();
        b.replace_transcript(vec![message("user", "world")])
            .unwrap();
        let err = a
            .replace_transcript(vec![message("user", "nope!")])
            .unwrap_err();
        assert!(
            err.to_string().contains("rewritten by another Ryter"),
            "{err}"
        );
        assert_eq!(said(&Session::open(&a.dir).unwrap().transcript), ["world"]);
        assert_eq!(said(&a.transcript), ["world"], "memory follows the file");
    }

    /// A session's folder and logs are this account's alone, whatever the
    /// process's umask, and an older session's are tightened when opened.
    #[cfg(unix)]
    #[test]
    fn session_files_are_private() {
        use crate::role::Role;
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut s = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        s.push_message(message("user", "hi")).unwrap();
        s.record_spend(spend_record(
            "c".into(),
            "m".into(),
            Role::Build,
            Usage::default(),
            Some(0.01),
        ))
        .unwrap();
        let logs = [
            "events.jsonl",
            "transcript.jsonl",
            "spend.jsonl",
            "meta.json",
        ];
        for dir in [
            home.path().join("sessions"),
            s.dir.parent().unwrap().to_path_buf(),
            s.dir.clone(),
        ] {
            assert_eq!(mode(&dir) & 0o077, 0, "{}", dir.display());
        }
        for log in logs {
            assert_eq!(mode(&s.dir.join(log)) & 0o077, 0, "{log}");
        }
        // A log that is missing is made private when first appended to.
        fs::remove_file(s.dir.join("spend.jsonl")).unwrap();
        s.record_spend(spend_record(
            "c".into(),
            "m".into(),
            Role::Build,
            Usage::default(),
            Some(0.01),
        ))
        .unwrap();
        assert_eq!(mode(&s.dir.join("spend.jsonl")) & 0o077, 0);
        // An older session, created loose: opening it tightens it.
        fs::set_permissions(&s.dir, fs::Permissions::from_mode(0o755)).unwrap();
        for log in logs {
            fs::set_permissions(s.dir.join(log), fs::Permissions::from_mode(0o644)).unwrap();
        }
        let _ = Session::open(&s.dir).unwrap();
        assert_eq!(mode(&s.dir) & 0o077, 0);
        for log in logs {
            assert_eq!(mode(&s.dir.join(log)) & 0o077, 0, "{log}");
        }
    }

    /// `/sessions` and `ryter sessions` say what the rail says.
    #[test]
    fn a_sessions_cost_reads_as_the_rail_reads_it() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut session = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        assert_eq!(session.meta.spend_label(), "$0", "no call, nothing unknown");
        let row = |model: &str, usd| {
            spend_record("c".into(), model.into(), Role::Build, Usage::default(), usd)
        };
        session.record_spend(row("free", None)).unwrap();
        assert_eq!(session.meta.spend_label(), "$?.??", "nothing priced");
        session.record_spend(row("m", Some(0.004))).unwrap();
        assert_eq!(session.meta.spend_label(), "≥$0.004", "a lower bound");

        let mut session = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        session.record_spend(row("m", Some(0.004))).unwrap();
        assert_eq!(session.meta.spend_label(), "$0.004", "not $0.00");
        session.record_spend(row("m", Some(1.5))).unwrap();
        assert_eq!(session.meta.spend_label(), "$1.50");
    }
    use tempfile::TempDir;

    #[cfg(unix)]
    /// `[ui] start_hat = "last"`: the hat the project's latest session was
    /// left in, read from the sessions' indexes.
    #[test]
    fn the_latest_hat_is_the_most_recent_sessions() {
        use crate::role::Role;
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        assert_eq!(Session::latest_hat(home.path(), cwd.path()), None);
        let mut first = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        // A session that never recorded a hat was left in build: that is
        // the hat a resume of it opens in.
        assert_eq!(
            Session::latest_hat(home.path(), cwd.path()),
            Some(Role::Build)
        );
        assert_eq!(
            crate::role::start_hat("last", Session::latest_hat(home.path(), cwd.path())),
            Role::Build
        );
        first.set_mode(Role::Audit).unwrap();
        assert_eq!(
            Session::latest_hat(home.path(), cwd.path()),
            Some(Role::Audit)
        );
        let mut second = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        second.set_mode(Role::Build).unwrap();
        // Later than the first, whatever the clock's grain.
        second.meta.updated_at = format!("{}9", first.meta.updated_at);
        second.write_meta().unwrap();
        assert_eq!(
            Session::latest_hat(home.path(), cwd.path()),
            Some(Role::Build)
        );
        // Another project's sessions are not this one's.
        let other = tempfile::tempdir().unwrap();
        assert_eq!(Session::latest_hat(home.path(), other.path()), None);
    }

    #[test]
    fn simultaneous_session_appends_remain_complete_on_resume() {
        let home = TempDir::new().unwrap();
        let session = Session::create(home.path(), home.path(), "c".into(), "m".into()).unwrap();
        let gate = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for writer in 0..4 {
                let gate = &gate;
                let dir = &session.dir;
                scope.spawn(move || {
                    let mut writer_session = Session::open(dir).unwrap();
                    gate.wait();
                    for n in 0..25 {
                        writer_session
                            .push_message(msg("user", &format!("{writer}:{n}")))
                            .unwrap();
                    }
                });
            }
        });
        let resumed = Session::open(&session.dir).unwrap();
        let unique: std::collections::HashSet<_> =
            resumed.transcript.iter().map(|m| &m.content).collect();
        assert_eq!(unique.len(), 100);
        assert_eq!(resumed.transcript.len(), 100);
        assert!(resumed.recovery_notices.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn recovery_waits_for_a_live_append_to_finish() {
        use std::sync::mpsc;
        use std::time::Duration;
        let home = TempDir::new().unwrap();
        let session = Session::create(home.path(), home.path(), "c".into(), "m".into()).unwrap();
        let path = session.dir.join("transcript.jsonl");
        let lock = lock_logs(&session.dir).unwrap();
        let bytes = serde_json::to_vec(&msg("user", "complete append")).unwrap();
        let cut = bytes.len() / 2;
        fs::write(&path, &bytes[..cut]).unwrap();
        let dir = session.dir.clone();
        let (started, start_rx) = mpsc::channel();
        let (done, done_rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            started.send(()).unwrap();
            done.send(Session::open(&dir)).unwrap();
        });
        start_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let blocked = matches!(
            done_rx.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        let mut writer = OpenOptions::new().append(true).open(&path).unwrap();
        writer.write_all(&bytes[cut..]).unwrap();
        writer.write_all(b"\n").unwrap();
        writer.sync_all().unwrap();
        drop(lock);
        let resumed = done_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        reader.join().unwrap();
        assert!(blocked);
        assert_eq!(said(&resumed.transcript), ["complete append"]);
        assert!(resumed.recovery_notices.is_empty());
    }

    #[test]
    fn torn_transcript_tails_keep_history_backup_and_allow_future_appends() {
        {
            for tail in [
                b"{\"role\":\"assistant\",\"content\":\"unfinished".as_slice(),
                b"{\"role\":\"assistant\",\"content\":\"\xe2\x82".as_slice(),
            ] {
                let home = TempDir::new().unwrap();
                let mut session =
                    Session::create(home.path(), home.path(), "c".into(), "m".into()).unwrap();
                session
                    .push_message(msg("user", "keep this constraint"))
                    .unwrap();
                let path = session.dir.join(TRANSCRIPT_FILE);
                let prefix = fs::read(&path).unwrap();
                OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .unwrap()
                    .write_all(tail)
                    .unwrap();
                let original = fs::read(&path).unwrap();
                let mut resumed = Session::open(&session.dir).unwrap();
                assert_eq!(said(&resumed.transcript), ["keep this constraint"]);
                assert_eq!(fs::read(&path).unwrap(), prefix);
                assert_eq!(resumed.recovery_notices.len(), 1);
                assert!(resumed.meta.spend_incomplete);
                let backup = fs::read_dir(&session.dir)
                    .unwrap()
                    .flatten()
                    .map(|e| e.path())
                    .find(|p| p.extension().is_some_and(|ext| ext == "bak"))
                    .unwrap();
                assert_eq!(fs::read(backup).unwrap(), original);
                resumed.push_message(msg("assistant", "continue")).unwrap();
                let again = Session::open(&session.dir).unwrap();
                assert_eq!(
                    said(&again.transcript),
                    ["keep this constraint", "continue"]
                );
                assert!(again.recovery_notices.is_empty());
                assert!(again.meta.spend_incomplete);
            }
        }
    }

    #[test]
    fn malformed_complete_or_middle_records_are_left_unchanged() {
        for tail in [
            "{\"role\":\"assistant\"\n",
            "not json",
            "{\"role\":false}",
            "{\"role\":\"assistant\"\n{}\n",
        ] {
            let home = TempDir::new().unwrap();
            let session =
                Session::create(home.path(), home.path(), "c".into(), "m".into()).unwrap();
            let path = session.dir.join("transcript.jsonl");
            fs::write(&path, tail).unwrap();
            assert!(Session::open(&session.dir).is_err(), "{tail}");
            assert_eq!(fs::read_to_string(path).unwrap(), tail);
            assert!(
                !fs::read_dir(&session.dir)
                    .unwrap()
                    .flatten()
                    .any(|e| e.path().extension().is_some_and(|x| x == "bak"))
            );
        }
    }

    #[test]
    fn complete_unterminated_record_is_separated_from_next_append() {
        let home = TempDir::new().unwrap();
        let session = Session::create(home.path(), home.path(), "c".into(), "m".into()).unwrap();
        fs::write(
            session.dir.join("transcript.jsonl"),
            serde_json::to_vec(&msg("user", "first")).unwrap(),
        )
        .unwrap();
        let mut resumed = Session::open(&session.dir).unwrap();
        assert!(resumed.recovery_notices.is_empty());
        resumed.push_message(msg("assistant", "second")).unwrap();
        assert_eq!(
            said(&Session::open(&session.dir).unwrap().transcript),
            ["first", "second"]
        );
    }

    #[test]
    fn spend_ledger_recovers_stale_meta_and_torn_cost_remains_unknown() {
        let home = TempDir::new().unwrap();
        let mut session =
            Session::create(home.path(), home.path(), "c".into(), "m".into()).unwrap();
        let record =
            |cost| spend_record("c".into(), "m".into(), Role::Build, Usage::default(), cost);
        session.record_spend(record(Some(0.25))).unwrap();
        // Emulate a durable ledger append followed by a crash before meta.
        append_jsonl(&session.spend_path(), &record(Some(0.75))).unwrap();
        let resumed = Session::open(&session.dir).unwrap();
        assert_eq!(resumed.meta.spend_usd_total, Some(1.0));
        assert!(!resumed.meta.spend_incomplete);
        assert_eq!(resumed.recovery_notices.len(), 1);
        assert_eq!(
            Session::open(&session.dir).unwrap().meta.spend_usd_total,
            Some(1.0)
        );
        OpenOptions::new()
            .append(true)
            .open(session.spend_path())
            .unwrap()
            .write_all(b"{\"total_usd\":")
            .unwrap();
        let resumed = Session::open(&session.dir).unwrap();
        assert_eq!(resumed.spend_log().unwrap().len(), 2);
        assert_eq!(resumed.meta.spend_usd_total, Some(1.0));
        assert!(resumed.meta.spend_unknown && resumed.meta.spend_incomplete);
        assert!(Session::open(&session.dir).unwrap().meta.spend_incomplete);
    }

    #[test]
    fn recovery_never_reduces_a_legacy_cached_spend_total() {
        let home = TempDir::new().unwrap();
        let mut session =
            Session::create(home.path(), home.path(), "c".into(), "m".into()).unwrap();
        session.meta.spend_usd_total = Some(2.0);
        session.write_meta().unwrap();
        let resumed = Session::open(&session.dir).unwrap();
        assert_eq!(resumed.meta.spend_usd_total, Some(2.0));
        assert!(resumed.meta.spend_unknown && resumed.meta.spend_incomplete);
        assert_eq!(resumed.recovery_notices.len(), 1);
    }

    /// A session saved in crew mode has fields and roles that are gone.
    /// It still opens, with its conversation and its spend, in the build
    /// hat.
    #[test]
    fn a_session_from_crew_mode_still_opens() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let s = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        let dir = s.dir.clone();
        drop(s);
        let meta = serde_json::json!({
            "id": "01a0f7ef-234b-718a-a02b-53d2d8f7884f",
            "cwd": cwd.path(),
            "created_at": "1790000000000",
            "updated_at": "1790000000001",
            "phase": "build",
            "connection": "openrouter",
            "model": "deepseek/deepseek-v4.1-flash",
            "title": "a docker stack",
            "spend_usd_total": 4.35,
            "auditor_enabled": true,
            "patch": {"branch": "ryter/patch-x-1", "worktree": "/w", "target": "main",
                      "base": "abc", "tasks": ["T-scaffold"]},
            "patches_opened": 1,
            "checks_offered": false,
            "rejections": {"T-scaffold": 7},
            "mode": "orchestrator"
        });
        fs::write(dir.join("meta.json"), meta.to_string()).unwrap();
        fs::write(
            dir.join("spend.jsonl"),
            "{\"ts\":\"1\",\"connection\":\"openrouter\",\"model\":\"z-ai/glm-5.3\",\"role\":\"builder\",\"input_tokens\":10,\"output_tokens\":5,\"cached_tokens\":0,\"total_usd\":0.5}\n\
             {\"ts\":\"2\",\"connection\":\"openrouter\",\"model\":\"x-ai/grok-4.7\",\"role\":\"auditor\",\"input_tokens\":10,\"output_tokens\":5,\"cached_tokens\":0,\"total_usd\":0.25}\n",
        )
        .unwrap();
        let s = Session::open(&dir).unwrap();
        assert_eq!(s.meta.title, "a docker stack");
        assert_eq!(s.meta.mode, Some(Role::Crew));
        assert_eq!(s.meta.mode.map(Role::hat), Some(Role::Build));
        let spend = s.spend_log().unwrap();
        assert_eq!(spend.len(), 2);
        assert!(spend.iter().all(|r| r.role == Role::Crew));
        assert_eq!(spend[0].total_usd, Some(0.5));
    }

    #[test]
    fn unanswered_calls_get_a_stand_in_result_where_providers_expect_it() {
        let call = |id: &str| crate::llm::AssistantToolCall {
            id: id.into(),
            name: "bash".into(),
            arguments: "{}".into(),
        };
        let msg = |role: &str,
                   content: &str,
                   id: Option<&str>,
                   calls: Option<Vec<crate::llm::AssistantToolCall>>| Message {
            role: role.into(),
            content: content.into(),
            tool_call_id: id.map(str::to_string),
            tool_calls: calls,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        };
        let t = vec![
            msg("user", "go", None, None),
            msg("assistant", "", None, Some(vec![call("a"), call("b")])),
            msg("tool", "ok", Some("a"), None),
            msg("user", "hello?", None, None),
        ];
        let (fixed, n) = answer_unanswered(&t);
        assert_eq!(n, 1);
        let shape: Vec<(String, Option<String>)> = fixed
            .iter()
            .map(|m| (m.role.clone(), m.tool_call_id.clone()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("user".into(), None),
                ("assistant".into(), None),
                ("tool".into(), Some("a".into())),
                ("tool".into(), Some("b".into())),
                ("user".into(), None),
            ]
        );
        assert_eq!(answer_unanswered(&fixed).1, 0);
    }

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

    fn said(messages: &[Message]) -> Vec<&str> {
        messages.iter().map(|m| m.content.as_str()).collect()
    }

    #[test]
    fn create_resume_and_spend() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut s = Session::create(
            home.path(),
            cwd.path(),
            "spacexsi".into(),
            "grok-4.6".into(),
        )
        .unwrap();
        s.push_message(Message {
            role: "user".into(),
            content: "hi".into(),
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        })
        .unwrap();
        s.record_spend(spend_record(
            "spacexsi".into(),
            "grok-4.6".into(),
            Role::Build,
            Usage {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: 4,
                cache_write_tokens: 3,
            },
            Some(0.01),
        ))
        .unwrap();
        let dir = s.dir.clone();
        drop(s);
        let s2 = Session::open(&dir).unwrap();
        assert_eq!(s2.transcript.len(), 1);
        assert_eq!(s2.meta.spend_usd_total, Some(0.01));
        let rec = &s2.spend_log().unwrap()[0];
        assert_eq!(
            (rec.cached_tokens, rec.cache_write_tokens),
            (4, 3),
            "both cache counts are kept"
        );
        let latest = Session::latest(home.path(), cwd.path()).unwrap().unwrap();
        assert_eq!(latest.meta.id, s2.meta.id);
        let listed = Session::list(home.path(), cwd.path()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].preview, "hi");
        let mut s2 = s2;
        s2.set_title("my chat").unwrap();
        let listed = Session::list(home.path(), cwd.path()).unwrap();
        assert_eq!(listed[0].preview, "my chat");
        let found =
            Session::find(home.path(), Some(cwd.path()), listed[0].short_id().as_str()).unwrap();
        assert_eq!(found.meta.id, s2.meta.id);
        let dir = s2.dir.clone();
        drop(s2);
        Session::remove(&dir).unwrap();
        assert!(Session::list(home.path(), cwd.path()).unwrap().is_empty());
    }

    /// `find_here` opens this folder's sessions only: another project's is
    /// refused, where `find` would open it.
    #[test]
    fn find_here_keeps_to_this_folder() {
        let home = TempDir::new().unwrap();
        let here = TempDir::new().unwrap();
        let there = TempDir::new().unwrap();
        let mine = Session::create(home.path(), here.path(), "c".into(), "m".into()).unwrap();
        let theirs = Session::create(home.path(), there.path(), "c".into(), "m".into()).unwrap();
        let got = Session::find_here(home.path(), here.path(), mine.meta.id.as_str()).unwrap();
        assert_eq!(got.meta.id, mine.meta.id);
        let id = theirs.meta.id.to_string();
        assert!(Session::find(home.path(), Some(here.path()), &id).is_ok());
        let Err(err) = Session::find_here(home.path(), here.path(), &id) else {
            panic!("another folder's session was opened");
        };
        let err = err.to_string();
        assert!(err.contains("belongs to another directory"), "{err}");
    }

    /// A screen shows a saved output of its own session only (#220): a
    /// file directly in that session's `out/` folder, not a link, not
    /// another session's, not any other file.
    #[test]
    fn only_a_sessions_own_saved_output_is_shown() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let s1 = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        let s2 = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        let id = s1.meta.id.to_string();
        for s in [&s1, &s2] {
            fs::create_dir_all(s.out_dir()).unwrap();
            fs::write(s.out_dir().join("c1.txt"), "whole output\n").unwrap();
        }
        let read = |p: &Path| read_saved_output(home.path(), &id, p);
        assert_eq!(
            read(&s1.out_dir().join("c1.txt")).unwrap(),
            "whole output\n"
        );
        for refused in [
            s2.out_dir().join("c1.txt"),
            s1.dir.join("meta.json"),
            s1.dir.join(EVENTS_FILE),
            s1.out_dir().join("../meta.json"),
            s1.out_dir(),
            s1.out_dir().join("missing.txt"),
            PathBuf::from("/etc/hosts"),
            PathBuf::from("out/c1.txt"),
        ] {
            let e = read(&refused).unwrap_err().to_string();
            assert!(
                e.contains("not a saved output of this session"),
                "{refused:?}: {e}"
            );
        }
        #[cfg(unix)]
        {
            let secret = home.path().join("keys");
            fs::write(&secret, "sk-x").unwrap();
            std::os::unix::fs::symlink(&secret, s1.out_dir().join("link.txt")).unwrap();
            assert!(read(&s1.out_dir().join("link.txt")).is_err());
        }
        assert!(read_saved_output(home.path(), "", &s1.out_dir().join("c1.txt")).is_err());
    }

    /// #205: only the stand-ins read as calls that never ran. The refusal
    /// of arguments that were not JSON is the model's call failing, in
    /// its new wording and in the one older sessions saved.
    #[test]
    fn only_the_stand_ins_never_ran() {
        let stopped = format!("{NOT_RUN} the turn was stopped");
        let errored = format!("{NOT_RUN} provider error: 502");
        for stand_in in [CANCELLED, UNANSWERED, &stopped, &errored] {
            assert!(never_ran(stand_in), "{stand_in}");
        }
        let refused = bad_arguments("EOF while parsing an object at line 1 column 20");
        let old = "not run: the arguments were not valid JSON (EOF while parsing). Send the \
                   call again with the arguments as one JSON object.";
        for failed in [refused.as_str(), old] {
            assert!(!never_ran(failed), "{failed}");
            assert!(bad_arguments_refusal(failed), "{failed}");
        }
        assert!(!never_ran("denied by user"));
    }
}
