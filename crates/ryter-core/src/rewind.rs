//! Going back in a session (0.73.0): rewind, edit and resend, fork, the
//! checkpoint list and export. Both screens and the CLI call these; the
//! worker carries them as `Work` and answers with events.
//!
//! A *turn* is a message the user sent: not Ryter's own word to the model
//! (`[Ryter] …`), not a message typed while a turn ran (it steered that
//! turn), and not a compaction's extract. Turns are numbered from 1 over
//! the whole session, the compacted ones counted ([`Meta::turns`]), so a
//! number stays the same turn when compaction folds older ones away.
//!
//! Nothing is deleted. A rewound conversation's tail is kept beside the
//! transcript as `transcript.cut-<n>.jsonl`; files rewound are undone one
//! build turn at a time, as `/undo` does, so `/redo` brings them back.
//!
//! [`Meta::turns`]: crate::session::Meta::turns

use std::collections::BTreeSet;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::llm::Message;
use crate::session::{ForkedFrom, Meta, Session};

/// What a rewind takes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RewindScope {
    /// The conversation only: the files stay as they are.
    Conversation,
    /// The files only: the conversation stays.
    Files,
    /// Both, the files first: when they are refused, nothing changes.
    Both,
}

impl RewindScope {
    /// It takes the conversation back.
    pub fn conversation(self) -> bool {
        matches!(self, Self::Conversation | Self::Both)
    }

    /// It takes the files back.
    pub fn files(self) -> bool {
        matches!(self, Self::Files | Self::Both)
    }

    /// The word for it: `conversation`, `files` or `both`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::Files => "files",
            Self::Both => "both",
        }
    }
}

impl fmt::Display for RewindScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RewindScope {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "conversation" | "chat" => Ok(Self::Conversation),
            "files" | "code" => Ok(Self::Files),
            "both" | "" => Ok(Self::Both),
            other => Err(Error::Config(format!(
                "a rewind takes back the conversation, files or both, not {other}"
            ))),
        }
    }
}

/// One turn of the user's, for the rewind picker and the bubbles' menus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnInfo {
    /// Its number, from 1, the compacted turns counted.
    pub number: u64,
    /// The transcript row its message is, for a screen to find its bubble.
    /// `None` for a turn folded into a compaction's extract.
    pub message: Option<usize>,
    /// What the user typed (without the mode's note or the mention block).
    pub text: String,
    /// It can be rewound to: it comes after the last compaction. A turn
    /// folded into an extract shows greyed, as "compacted".
    pub rewindable: bool,
    /// The checkpoint a rewind of files to this turn goes back to, which is
    /// also the base for "changes since turn N". `None`: no build turn has
    /// changed files since (or, for a compacted turn, not looked for).
    pub checkpoint: Option<String>,
}

/// One kept checkpoint, for the checkpoint list (newest first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointInfo {
    /// Its commit: the base for the diff since it
    /// ([`crate::review::changes`]).
    pub sha: String,
    /// The turn it was taken in; `None` for one taken before turns were
    /// numbered (0.73.0).
    pub turn: Option<u64>,
    /// What that turn asked, as typed.
    pub prompt: String,
    /// When it was taken, unix millis; `None` when unknown.
    pub at: Option<String>,
    /// The files the turn changed from it, when its end was recorded.
    pub files: Vec<String>,
}

/// What a rewind did, or why it did nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RewindOutcome {
    /// What to tell the user.
    pub message: String,
    /// It went ahead. `false`: nothing changed.
    pub done: bool,
    /// The files the user changed since that a rewind of files would
    /// overwrite: refused, and the same rewind with force goes ahead.
    pub clash: Vec<String>,
    /// What the user typed in that turn, for edit and resend.
    pub text: String,
    /// Where the cut tail of the conversation was kept.
    pub cut: Option<PathBuf>,
}

impl RewindOutcome {
    fn refused(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }
}

/// Where the files of a turn are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesTarget {
    /// No build turn has changed files since that turn began.
    Nothing,
    /// The oldest checkpoint taken in that turn or after it: undoing back
    /// through it puts the files as the turn found them.
    At(String),
    /// Checkpoints from before turns were numbered stand where they can't
    /// be placed before or after the turn.
    Unmatched,
}

/// What a session's export is written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    /// A readable transcript.
    Md,
    /// The raw messages.
    Json,
}

impl ExportFormat {
    /// The file extension: `md` or `json`.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Md => "md",
            Self::Json => "json",
        }
    }
}

impl FromStr for ExportFormat {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" | "" => Ok(Self::Md),
            "json" => Ok(Self::Json),
            other => Err(Error::Config(format!(
                "an export is md or json, not {other}"
            ))),
        }
    }
}

/// The line every export carries, until tool output is redacted (0.80.0).
pub const EXPORT_WARNING: &str = "Secret values Ryter knows are masked as «secret:…» unless \
    masking is off, but tool output may hold others (a password a command printed in a form \
    Ryter doesn't know). Read it before you share it.";

/// What the user typed in a saved message: without the mode's note Ryter
/// puts in front, and without the block naming the files it mentioned.
pub fn typed(content: &str) -> String {
    let content = crate::mention::strip(content);
    match crate::role::Role::note_rest(content) {
        Some(rest) => match rest.split_once("]\n\n") {
            Some((_, typed)) => typed.to_string(),
            None => content.to_string(),
        },
        None => content.to_string(),
    }
}

/// Whether `m` starts a turn of the user's.
pub fn is_turn(m: &Message) -> bool {
    m.role == "user"
        && !crate::compact::is_extract(m)
        && a_turns_words(&m.content)
        && (!m.content.trim().is_empty() || !m.parts.is_empty())
}

/// Whether `content` is what the user typed as a turn, the test
/// [`is_turn`] makes of a message's words: steering and Ryter's briefs are
/// not.
fn a_turns_words(content: &str) -> bool {
    let said = typed(content);
    !content.starts_with(crate::steer::NOTE)
        && !said.starts_with(crate::steer::NOTE)
        && !said.starts_with("[Ryter]")
}

/// The turns of the user's folded into extract `m`, as their words, and
/// how many more it had no room for. A compaction folds steering and
/// Ryter's briefs in as the user's too: they are left out here as
/// [`is_turn`] leaves them out, so a compaction does not move the numbers.
/// (Those the extract had no room for are counted as they were said: their
/// words are gone.)
fn folded_turns(m: &Message) -> (Vec<String>, usize) {
    let (folded, left_out) = crate::compact::folded_user_turns(m);
    (
        folded.into_iter().filter(|t| a_turns_words(t)).collect(),
        left_out,
    )
}

/// How many turns of the user's `transcript` holds or stands for: its own,
/// and those folded into an extract, the ones it had no room for counted.
/// Only the count for a session saved without one: [`Session::turns_now`].
pub fn turns_held(transcript: &[Message]) -> u64 {
    transcript
        .iter()
        .map(|m| {
            if is_turn(m) {
                1
            } else {
                let (folded, left_out) = folded_turns(m);
                (folded.len() + left_out) as u64
            }
        })
        .sum()
}

/// Every turn of the session, oldest first: the compacted ones (from the
/// extract, not rewindable) and then the rest.
pub fn turns(session: &Session) -> Vec<TurnInfo> {
    let t = &session.transcript;
    let live: Vec<usize> = (0..t.len()).filter(|&i| is_turn(&t[i])).collect();
    let newest = session.turns_now();
    let base = newest.saturating_sub(live.len() as u64);
    let mut out = Vec::new();
    for m in t.iter().filter(|m| crate::compact::is_extract(m)) {
        let (folded, _) = folded_turns(m);
        let first = base.saturating_sub(folded.len() as u64);
        for (i, text) in folded.into_iter().enumerate() {
            out.push(TurnInfo {
                number: first + i as u64 + 1,
                message: None,
                text: typed(&text),
                rewindable: false,
                checkpoint: None,
            });
        }
    }
    for (j, &i) in live.iter().enumerate() {
        let number = base + j as u64 + 1;
        out.push(TurnInfo {
            number,
            message: Some(i),
            text: typed(&t[i].content),
            rewindable: true,
            checkpoint: match files_target(&session.meta, number) {
                FilesTarget::At(sha) => Some(sha),
                _ => None,
            },
        });
    }
    out
}

/// What the user typed in turn `n`, for edit and resend: `None` for a turn
/// that is not there or was compacted.
pub fn turn_text(session: &Session, n: u64) -> Option<String> {
    turns(session)
        .into_iter()
        .find(|t| t.number == n && t.rewindable)
        .map(|t| t.text)
}

/// The number of the turn whose message is transcript row `message`.
pub fn turn_at_message(session: &Session, message: usize) -> Option<u64> {
    turns(session)
        .into_iter()
        .find(|t| t.message == Some(message))
        .map(|t| t.number)
}

/// Where a rewind of files to turn `turn` goes back to.
pub fn files_target(meta: &Meta, turn: u64) -> FilesTarget {
    // Unplaced: a checkpoint with no mark that no marked checkpoint of an
    // earlier turn comes after. Every checkpoint a Ryter that numbers turns
    // takes is marked, so unmarked ones before a mark of `turn` itself were
    // taken before it: only a first mark past `turn` leaves them in doubt.
    let mut unplaced = false;
    for sha in &meta.checkpoints {
        match meta.checkpoint_turns.get(sha) {
            Some(mark) if mark.turn >= turn => {
                return if unplaced && mark.turn > turn {
                    FilesTarget::Unmatched
                } else {
                    FilesTarget::At(sha.clone())
                };
            }
            Some(_) => unplaced = false,
            None => unplaced = true,
        }
    }
    if unplaced {
        FilesTarget::Unmatched
    } else {
        FilesTarget::Nothing
    }
}

/// The session's checkpoints, newest first. `dir` is the project: each
/// checkpoint's files are read from its repository (under the agent's
/// sandbox when there is one: [`crate::Agent::checkpoint_list`]).
pub fn checkpoints(session: &Session, dir: &Path) -> Vec<CheckpointInfo> {
    let meta = &session.meta;
    meta.checkpoints
        .iter()
        .rev()
        .map(|sha| {
            let mark = meta.checkpoint_turns.get(sha);
            let record = meta.turn_records.get(sha);
            let mut files = record
                .and_then(|r| r.after.as_deref())
                .and_then(|after| crate::git::paths_between(dir, sha, after).ok())
                .unwrap_or_default();
            if let Some(r) = record {
                files.extend(r.ignored.iter().map(|f| f.path.clone()));
            }
            files.sort();
            files.dedup();
            CheckpointInfo {
                sha: sha.clone(),
                turn: mark.map(|m| m.turn),
                prompt: mark.map(|m| m.prompt.clone()).unwrap_or_default(),
                at: mark.map(|m| m.at.clone()),
                files,
            }
        })
        .collect()
}

/// Rewind the conversation of `session` to turn `turn`, with no agent (the
/// files are not touched): what the worker does before a provider is
/// connected. [`crate::Agent::rewind`] does the rest.
pub fn rewind_conversation(session: &mut Session, turn: u64) -> Result<RewindOutcome> {
    let (at, text) = match find_turn(session, turn) {
        Ok(found) => found,
        Err(refused) => return Ok(refused),
    };
    let (cut, n) = session.cut_transcript(at)?;
    renumber_after_cut(session, turn)?;
    Ok(RewindOutcome {
        message: conversation_said(turn, n, &cut),
        done: true,
        clash: Vec::new(),
        text,
        cut: Some(cut),
    })
}

/// The transcript row and typed text of rewindable turn `turn`, or the
/// refusal that says why it can't be rewound to.
fn find_turn(session: &Session, turn: u64) -> std::result::Result<(usize, String), RewindOutcome> {
    let list = turns(session);
    let Some(info) = list.iter().find(|t| t.number == turn) else {
        return Err(RewindOutcome::refused(format!(
            "not rewound: there is no turn {turn} in this conversation"
        )));
    };
    match info.message {
        Some(at) if info.rewindable => Ok((at, info.text.clone())),
        _ => Err(RewindOutcome::refused(format!(
            "not rewound: turn {turn} was folded into a compaction, so only its words are left. \
             Turns after the last compaction can be rewound to."
        ))),
    }
}

/// After the conversation is cut at turn `turn`: the next turn is `turn`
/// again, and checkpoints marked as that turn's or later belong before it
/// now (their files are what it starts from).
fn renumber_after_cut(session: &mut Session, turn: u64) -> Result<()> {
    let before = turn.saturating_sub(1);
    session.meta.turns = before;
    for mark in session.meta.checkpoint_turns.values_mut() {
        if mark.turn >= turn {
            mark.turn = before;
        }
    }
    session.save_meta()
}

fn conversation_said(turn: u64, n: usize, cut: &Path) -> String {
    format!(
        "rewound the conversation to before turn {turn}: the {n} message{} from it on {} kept in {}",
        if n == 1 { "" } else { "s" },
        if n == 1 { "is" } else { "are" },
        cut.file_name().unwrap_or_default().to_string_lossy()
    )
}

/// `a.rs`, `a.rs and b.rs`, `a.rs, b.rs and 3 more files`.
fn name_files(paths: &[String]) -> String {
    match paths {
        [] => "nothing".into(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more files", rest.len()),
    }
}

/// [`crate::Agent::rewind`]: the files first, walked back one build turn
/// at a time with `/undo`'s own clash check, then the conversation.
pub(crate) fn rewind_agent(
    agent: &mut crate::Agent,
    turn: u64,
    scope: RewindScope,
    force: bool,
) -> Result<RewindOutcome> {
    let (at, text) = match find_turn(&agent.session, turn) {
        Ok(found) => found,
        Err(refused) => return Ok(refused),
    };
    // Asked before the files are touched: a cut refused after them would
    // leave them walked back under a conversation that was not.
    if scope.conversation() && scope.files() {
        agent.session.check_cut()?;
    }
    let mut said = Vec::new();
    let mut over = Vec::new();
    let mut walked = None;
    if scope.files() {
        match files_target(&agent.session.meta, turn) {
            FilesTarget::Nothing => {
                said.push(format!("no build turn has changed files since turn {turn}"));
            }
            FilesTarget::Unmatched => {
                return Ok(RewindOutcome {
                    text,
                    ..RewindOutcome::refused(format!(
                        "not rewound: this session's older checkpoints were taken before Ryter \
                         numbered turns, so they can't be matched to turn {turn}. `/undo` walks \
                         the files back one build turn at a time."
                    ))
                });
            }
            FilesTarget::At(sha) => match walk_back(agent, &sha, force)? {
                Walked::Done {
                    put,
                    clash,
                    before,
                    undone,
                } => {
                    walked = Some((before, undone));
                    if put.is_empty() {
                        said.push(format!("the files were already as turn {turn} found them"));
                    } else {
                        said.push(format!(
                            "put back {} ({}) as turn {turn} found {}; `/redo` brings them back \
                             one build turn at a time",
                            if put.len() == 1 {
                                "1 file".to_string()
                            } else {
                                format!("{} files", put.len())
                            },
                            name_files(&put),
                            if put.len() == 1 { "it" } else { "them" }
                        ));
                    }
                    over = clash;
                }
                Walked::Refused { message, clash } => {
                    return Ok(RewindOutcome {
                        message,
                        done: false,
                        clash,
                        text,
                        cut: None,
                    });
                }
            },
        }
    }
    let mut cut = None;
    if scope.conversation() {
        let (path, n) = match agent.session.cut_transcript(at) {
            Ok(cut) => cut,
            Err(e) => {
                // Another Ryter wrote between the check and the cut: the
                // files go back as they were too, so nothing was rewound.
                if let Some((before, undone)) = walked {
                    roll_back(agent, &before, undone)?;
                }
                return Err(e);
            }
        };
        renumber_after_cut(&mut agent.session, turn)?;
        agent.conversation_rewound();
        said.insert(0, conversation_said(turn, n, &path));
        cut = Some(path);
    }
    let mut message = said.join("; ");
    if !over.is_empty() {
        message.push_str(&format!(", over your edits to {}", name_files(&over)));
    }
    message.push('.');
    Ok(RewindOutcome {
        message,
        done: true,
        clash: Vec::new(),
        text,
        cut,
    })
}

enum Walked {
    /// The files put back, and the user's edits it went over (forced);
    /// the index before, and how many build turns were undone, to roll it
    /// back with.
    Done {
        put: Vec<String>,
        clash: Vec<String>,
        before: Box<Meta>,
        undone: usize,
    },
    /// Nothing changed.
    Refused { message: String, clash: Vec<String> },
}

/// Undo build turns until checkpoint `target` has been undone. Refused or
/// failed part way (the user's edits, no repository), every step taken is
/// redone and the index put back as it was, so nothing changes.
fn walk_back(agent: &mut crate::Agent, target: &str, force: bool) -> Result<Walked> {
    let before = agent.session.meta.clone();
    let mut undone = 0usize;
    let mut put = BTreeSet::new();
    let mut over = BTreeSet::new();
    while agent.session.meta.checkpoints.iter().any(|c| c == target) {
        let left = agent.session.meta.checkpoints.len();
        // Asked plainly first, so a forced walk knows whose edits it goes
        // over.
        let mut out = match agent.undo_checked(false) {
            Ok(out) => out,
            Err(e) => return Err(roll_back(agent, &before, undone).err().unwrap_or(e)),
        };
        if force && !out.clash.is_empty() {
            over.extend(out.clash.iter().cloned());
            out = match agent.undo_checked(true) {
                Ok(out) => out,
                Err(e) => return Err(roll_back(agent, &before, undone).err().unwrap_or(e)),
            };
        }
        let stuck = agent.session.meta.checkpoints.len() >= left;
        if !out.clash.is_empty() || stuck {
            roll_back(agent, &before, undone)?;
            let message = if out.clash.is_empty() {
                format!("not rewound: {}", out.message)
            } else {
                format!(
                    "not rewound: you changed {} since, and rewinding the files would lose your \
                     edits. Rewind again with force to go ahead (`/redo` then brings your \
                     version back); `/changes` shows the diff.",
                    name_files(&out.clash)
                )
            };
            return Ok(Walked::Refused {
                message,
                clash: out.clash,
            });
        }
        if out.message.starts_with("undone") {
            undone += 1;
            if let Some(r) = agent.session.meta.redo.last() {
                put.extend(r.paths.iter().cloned());
                put.extend(r.ignored.iter().map(|f| f.path.clone()));
            }
        }
    }
    Ok(Walked::Done {
        put: put.into_iter().collect(),
        clash: over.into_iter().collect(),
        before: Box::new(before),
        undone,
    })
}

/// Redo the `undone` build turns a walk back took, forced (they were the
/// files as they stood), and put the index back as `before` had it. The
/// index is put back even when a redo fails, whose error is returned.
fn roll_back(agent: &mut crate::Agent, before: &Meta, undone: usize) -> Result<()> {
    let mut failed = None;
    for _ in 0..undone {
        if let Err(e) = agent.redo_checked(true) {
            failed = Some(e);
            break;
        }
    }
    agent.session.restore_checkpoints(before)?;
    let _ = agent.emit(agent.checkpoint_event());
    failed.map_or(Ok(()), Err)
}

/// Fork `src` into a new session in the same project: its conversation up
/// to turn `upto` (what came before it, as a rewind to it would leave; the
/// whole when `None`) and its spend rows, marked as copied. The fork has no
/// checkpoints: `/undo` and a rewind of files reach only what is done in
/// it. `src` is not written to.
pub fn fork(home: &Path, src: &Session, upto: Option<u64>) -> Result<Session> {
    let (messages, newest) = match upto {
        None => (src.transcript.clone(), src.turns_now()),
        Some(n) => match find_turn(src, n) {
            Ok((at, _)) => (src.transcript[..at].to_vec(), n.saturating_sub(1)),
            Err(refused) => {
                return Err(Error::Config(refused.message.replacen(
                    "not rewound",
                    "not forked",
                    1,
                )));
            }
        },
    };
    // A turn stopped mid-call leaves a call no provider accepts unanswered.
    let (messages, _) = crate::session::answer_unanswered(&messages);
    let mut fork = Session::create(
        home,
        &src.meta.cwd,
        src.meta.connection.clone(),
        src.meta.model.clone(),
    )?;
    let named = if src.meta.title.trim().is_empty() {
        src.transcript
            .iter()
            .find(|m| is_turn(m))
            .map(|m| {
                typed(&m.content)
                    .trim()
                    .chars()
                    .take(60)
                    .collect::<String>()
            })
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "untitled".into())
    } else {
        src.meta.title.clone()
    };
    fork.meta.title = format!("{named} (fork)").chars().take(120).collect();
    fork.meta.mode = src.meta.mode;
    fork.meta.auto = src.meta.auto;
    fork.meta.todos = src.meta.todos.clone();
    fork.meta.plan_file = src.meta.plan_file.clone();
    // A name the user gave goes with it, as theirs.
    fork.meta.renamed = src.meta.renamed;
    fork.meta.forked_from = Some(ForkedFrom {
        id: src.meta.id.to_string(),
        turn: upto,
    });
    fork.meta.turns = newest;
    fork.save_meta()?;
    fork.replace_transcript(messages)?;
    for mut row in src.spend_log()? {
        row.forked = true;
        fork.record_spend(row)?;
    }
    // The plan mode's notes go with the conversation that wrote them.
    copy_files(&src.notes_dir(), &fork.notes_dir());
    Ok(fork)
}

/// Copy the plain files of `from` into `to`, one level deep. What can't be
/// copied is left: a note is not worth failing a fork over.
fn copy_files(from: &Path, to: &Path) {
    let Ok(entries) = std::fs::read_dir(from) else {
        return;
    };
    for e in entries.flatten() {
        if e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::copy(e.path(), to.join(e.file_name()));
        }
    }
}

/// The session as text: a readable transcript (`md`) or its raw messages
/// (`json`). Local only: nothing is sent anywhere. Both say
/// [`EXPORT_WARNING`]. Secret values are masked by `redact`
/// ([`crate::redact`]): a session from before masking, or a value the
/// user typed, is masked here too; with masking off, nothing is.
pub fn export(
    session: &Session,
    format: ExportFormat,
    redact: &mut crate::redact::Redactor,
) -> Result<String> {
    match format {
        ExportFormat::Md => Ok(redact.mask(&export_md(session)).text),
        ExportFormat::Json => {
            let m = &session.meta;
            let v = serde_json::json!({
                "ryter": crate::VERSION,
                "warning": EXPORT_WARNING,
                "session": {
                    "id": m.id.as_str(),
                    "title": m.title,
                    "cwd": m.cwd,
                    "created_at": m.created_at,
                    "updated_at": m.updated_at,
                    "connection": m.connection,
                    "model": m.model,
                    "forked_from": m.forked_from,
                },
                "messages": session.transcript,
            });
            let mut v = v;
            redact.mask_json(&mut v);
            let mut text =
                serde_json::to_string_pretty(&v).map_err(|e| Error::Io(e.to_string()))?;
            text.push('\n');
            Ok(text)
        }
    }
}

/// What [`export_to`] does with a file already at its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IfThere {
    /// Leave it as it was and write nothing. `hint` follows the refusal,
    /// in the caller's words (the CLI's: [`FORCE_HINT`]).
    Refuse { hint: &'static str },
    /// Write over it.
    WriteOver,
}

/// What the CLI's refusal of a file already there adds.
pub const FORCE_HINT: &str = "--force writes over it.";

/// Write [`export`] to `path`, readable by the user alone (it may hold
/// secrets). A file already there is refused, and left as it was, unless
/// `if_there` says to write over it.
pub fn export_to(
    session: &Session,
    format: ExportFormat,
    path: &Path,
    if_there: IfThere,
    redact: &mut crate::redact::Redactor,
) -> Result<()> {
    let text = export(session, format, redact)?;
    // A link at the path is never followed, --force or not: writing over
    // it would write wherever it points.
    let link = || std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    let linked = || {
        Error::Io(format!(
            "{} is a symbolic link, so nothing was written: an export never writes through \
             one. Name the file itself.",
            path.display()
        ))
    };
    if if_there == IfThere::WriteOver && link() {
        return Err(linked());
    }
    write_private(&text, path, if_there == IfThere::WriteOver).map_err(|e| {
        match (e.kind(), if_there) {
            // Made a link between the look and the open: refused there.
            _ if if_there == IfThere::WriteOver && link() => linked(),
            (std::io::ErrorKind::AlreadyExists, IfThere::Refuse { hint }) => {
                let said = format!(
                    "{} is already there, so nothing was written.",
                    path.display()
                );
                Error::Io(if hint.is_empty() {
                    said
                } else {
                    format!("{said} {hint}")
                })
            }
            _ => Error::Io(format!("{}: {e}", path.display())),
        }
    })
}

/// Write a screen's export of `session` to a new file under
/// `<home>/exports/` ([`export_path`]); when that name is taken, the first
/// free one of `-2`, `-3`… beside it. Nothing already there is written
/// over. Returns the path written.
pub fn export_new(
    home: &Path,
    session: &Session,
    format: ExportFormat,
    redact: &mut crate::redact::Redactor,
) -> Result<PathBuf> {
    let text = export(session, format, redact)?;
    let first = export_path(home, session, format);
    if let Some(dir) = first.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::Io(format!("{}: {e}", dir.display())))?;
    }
    write_first_free(&text, &first, format)
}

/// Write `text` to `first`, or the first free one of `-2`, `-3`… beside it.
fn write_first_free(text: &str, first: &Path, format: ExportFormat) -> Result<PathBuf> {
    let stem = first
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    for n in 1..=1000u32 {
        let path = if n == 1 {
            first.to_path_buf()
        } else {
            first.with_file_name(format!("{stem}-{n}.{}", format.extension()))
        };
        match write_private(text, &path, false) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Error::Io(format!("{}: {e}", path.display()))),
        }
    }
    Err(Error::Io(format!(
        "{}: no free name beside it, so nothing was written",
        first.display()
    )))
}

/// Write `text` to `path` with the user alone able to read it: over a file
/// already there only when `over`, else made here or not at all (nothing
/// between a look and the write).
fn write_private(text: &str, path: &Path, over: bool) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    if over {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        // Never through a link at `path` (the open fails), so what is
        // written, and the mode set below, are the file's own and never a
        // link's target.
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    let mut f = options.open(path)?;
    // The mode above only holds for a file made here: one already there
    // keeps its own until it is set (on the file opened, not a path).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(text.as_bytes())
}

/// Where a screen's export of `session` goes first: `<home>/exports/`, out
/// of the project so it is never committed with it.
pub fn export_path(home: &Path, session: &Session, format: ExportFormat) -> PathBuf {
    let id: String = session.meta.id.as_str().chars().take(8).collect();
    let stamp = crate::event::now_ms();
    home.join("exports")
        .join(format!("{id}-{stamp}.{}", format.extension()))
}

/// A code fence longer than any run of backticks in `text`.
fn fence(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}

fn fenced(text: &str, lang: &str) -> String {
    let f = fence(text);
    format!("{f}{lang}\n{}\n{f}\n\n", text.trim_end_matches('\n'))
}

fn export_md(session: &Session) -> String {
    let m = &session.meta;
    let t = &session.transcript;
    let title = if m.title.trim().is_empty() {
        "Ryter session".to_string()
    } else {
        m.title.trim().to_string()
    };
    let mut s = format!("# {title}\n\n");
    s.push_str(&format!(
        "Session `{}` · {} · {} · {}\n\n",
        m.id,
        m.cwd.display(),
        m.model,
        m.spend_label()
    ));
    if let Some(from) = &m.forked_from {
        match from.turn {
            Some(n) => s.push_str(&format!("Forked from `{}` before turn {n}.\n\n", from.id)),
            None => s.push_str(&format!("Forked from `{}`.\n\n", from.id)),
        }
    }
    s.push_str(&format!("> **Warning:** {EXPORT_WARNING}\n\n"));
    let numbers: std::collections::HashMap<usize, u64> = turns(session)
        .into_iter()
        .filter_map(|t| Some((t.message?, t.number)))
        .collect();
    for (i, msg) in t.iter().enumerate() {
        match msg.role.as_str() {
            "user" if crate::compact::is_extract(msg) => {
                s.push_str("## Earlier turns, compacted\n\n");
                s.push_str(&fenced(&msg.content, "text"));
            }
            "user" if msg.content.starts_with(crate::steer::NOTE) => {
                let said = msg.content[crate::steer::NOTE.len()..].trim();
                s.push_str(&format!(
                    "**You, while it worked:** {}\n\n",
                    crate::mention::strip(said)
                ));
            }
            "user" => {
                let said = typed(&msg.content);
                if let Some(n) = numbers.get(&i) {
                    s.push_str(&format!("## Turn {n} · You\n\n"));
                    s.push_str(said.trim());
                    s.push_str("\n\n");
                } else if !said.trim().is_empty() {
                    s.push_str("> **Ryter:** ");
                    s.push_str(
                        &said
                            .trim()
                            .trim_start_matches("[Ryter]")
                            .trim()
                            .replace('\n', "\n> "),
                    );
                    s.push_str("\n\n");
                }
                for p in &msg.parts {
                    s.push_str(&format!("- {}\n", p.info().tag()));
                }
                if !msg.parts.is_empty() {
                    s.push('\n');
                }
            }
            "assistant" => {
                if !msg.content.trim().is_empty() {
                    s.push_str("### Assistant\n\n");
                    s.push_str(msg.content.trim());
                    s.push_str("\n\n");
                }
                // Its results are the tool messages right after it.
                let results: Vec<&Message> =
                    t[i + 1..].iter().take_while(|m| m.role == "tool").collect();
                for c in msg.tool_calls.iter().flatten() {
                    let args: serde_json::Value =
                        serde_json::from_str(&c.arguments).unwrap_or(serde_json::Value::Null);
                    let summary = crate::tool_summary(&c.name, &args);
                    s.push_str(&format!("**Tool `{}`** {}\n\n", c.name, summary.trim()));
                    let result = results
                        .iter()
                        .find(|r| r.tool_call_id.as_deref() == Some(c.id.as_str()));
                    match result {
                        Some(r) if !r.content.trim().is_empty() => {
                            s.push_str(&fenced(&r.content, "text"));
                        }
                        Some(_) => s.push_str("(no output)\n\n"),
                        None => s.push_str("(no result was saved)\n\n"),
                    }
                }
            }
            _ => {}
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::AssistantToolCall;
    use crate::role::Role;
    use tempfile::TempDir;

    fn user(text: &str) -> Message {
        Message::plain(
            "user",
            format!("{}\n\n{text}", Role::Build.hat_note().unwrap()),
        )
    }

    fn call(id: &str) -> Message {
        Message {
            tool_calls: Some(vec![AssistantToolCall {
                id: id.into(),
                name: "bash".into(),
                arguments: r#"{"command":"ls"}"#.into(),
            }]),
            ..Message::plain("assistant", "")
        }
    }

    fn result(id: &str, out: &str) -> Message {
        Message {
            tool_call_id: Some(id.into()),
            ..Message::plain("tool", out)
        }
    }

    /// A session of `n` turns, each a command and a reply, with a spend row
    /// a turn.
    fn session(n: usize) -> (TempDir, TempDir, Session) {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let mut s = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        for i in 1..=n {
            s.push_message(user(&format!("turn {i}"))).unwrap();
            s.push_message(call(&format!("c{i}"))).unwrap();
            s.push_message(result(&format!("c{i}"), &format!("out {i}")))
                .unwrap();
            s.push_message(Message::plain("assistant", format!("done {i}")))
                .unwrap();
            s.record_spend(crate::session::spend_record(
                "c".into(),
                "m".into(),
                Role::Build,
                crate::spend::Usage::default(),
                Some(0.01),
            ))
            .unwrap();
        }
        (home, cwd, s)
    }

    /// Every tool call in `messages` has its result after it.
    fn all_answered(messages: &[Message]) -> bool {
        messages.iter().enumerate().all(|(i, m)| {
            m.tool_calls.iter().flatten().all(|c| {
                messages[i + 1..]
                    .iter()
                    .any(|r| r.tool_call_id.as_deref() == Some(c.id.as_str()))
            })
        })
    }

    fn files_of(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn turns_are_numbered_and_their_words_are_what_was_typed() {
        let (_h, _c, s) = session(3);
        let list = turns(&s);
        assert_eq!(list.len(), 3);
        assert_eq!(list[1].number, 2);
        assert_eq!(list[1].text, "turn 2");
        assert_eq!(list[1].message, Some(4));
        assert_eq!(s.meta.turns, 3);
        assert_eq!(turn_text(&s, 3).as_deref(), Some("turn 3"));
        assert_eq!(turn_at_message(&s, 8), Some(3));
        // No checkpoints: nothing for the files to go back to.
        assert!(list.iter().all(|t| t.checkpoint.is_none()));
    }

    /// Ryter's own words and a message typed while a turn ran are not
    /// turns: a rewind never lands between a call and what it steered.
    #[test]
    fn ryter_notes_and_steering_are_not_turns() {
        assert!(!is_turn(&Message::plain("user", "[Ryter] Not done: x")));
        assert!(!is_turn(&Message::plain(
            "user",
            format!("{}\n\n[Ryter] review it", Role::Build.hat_note().unwrap())
        )));
        assert!(!is_turn(&Message::plain(
            "user",
            format!("{} also this", crate::steer::NOTE)
        )));
        assert!(!is_turn(&Message::plain("assistant", "hi")));
        assert!(is_turn(&user("hi")));
    }

    #[test]
    fn a_rewound_conversation_keeps_its_tail_and_leaves_no_call_dangling() {
        let (_h, _c, mut s) = session(3);
        let all = s.transcript.clone();
        let out = rewind_conversation(&mut s, 2).unwrap();
        assert!(out.done, "{}", out.message);
        assert_eq!(out.text, "turn 2");
        assert_eq!(s.transcript, all[..4].to_vec());
        assert!(all_answered(&s.transcript));
        let cut = std::fs::read_to_string(out.cut.unwrap()).unwrap();
        assert_eq!(cut.lines().count(), 8);
        // A second rewind keeps its own tail beside the first.
        let out = rewind_conversation(&mut s, 1).unwrap();
        assert!(out.cut.unwrap().ends_with("transcript.cut-2.jsonl"));
        assert!(s.transcript.is_empty());
        assert_eq!(s.meta.turns, 0);
        // The next message is turn 1 again.
        s.push_message(user("again")).unwrap();
        assert_eq!(turns(&s)[0].number, 1);
    }

    /// A turn stopped mid-call, never repaired, left a call with no
    /// result before the next turn: the rewind answers it.
    #[test]
    fn a_call_left_unanswered_before_the_cut_is_answered() {
        let (_h, _c, mut s) = session(0);
        s.push_message(user("first")).unwrap();
        s.push_message(call("lost")).unwrap();
        s.push_message(user("second")).unwrap();
        s.push_message(Message::plain("assistant", "ok")).unwrap();
        let out = rewind_conversation(&mut s, 2).unwrap();
        assert!(out.done);
        assert!(all_answered(&s.transcript), "{:?}", s.transcript);
        assert_eq!(s.transcript.last().unwrap().role, "tool");
    }

    #[test]
    fn compacted_turns_are_listed_but_cannot_be_rewound_to() {
        let (_h, _c, mut s) = session(6);
        let next = crate::compact::compact(&s.transcript, "", 2, 1 << 20);
        s.replace_transcript(next).unwrap();
        let list = turns(&s);
        let numbers: Vec<(u64, bool)> = list.iter().map(|t| (t.number, t.rewindable)).collect();
        assert_eq!(
            numbers,
            vec![
                (1, false),
                (2, false),
                (3, false),
                (4, false),
                (5, true),
                (6, true)
            ]
        );
        assert_eq!(list[0].text, "turn 1");
        let out = rewind_conversation(&mut s, 3).unwrap();
        assert!(!out.done);
        assert!(out.message.contains("compaction"), "{}", out.message);
        assert!(turn_text(&s, 3).is_none());
        let out = rewind_conversation(&mut s, 5).unwrap();
        assert!(out.done, "{}", out.message);
        assert!(crate::compact::is_extract(&s.transcript[0]));
        assert_eq!(s.transcript.len(), 1);
    }

    /// Steering and a mode-noted brief folded into an extract are not
    /// counted as turns: the numbers after a compaction are the ones the
    /// checkpoints were marked with, and a session with no kept count
    /// counts the same from its transcript.
    #[test]
    fn a_compaction_folding_steering_and_briefs_keeps_the_numbers() {
        let (_h, _c, mut s) = session(2);
        s.push_message(Message::plain("user", crate::steer::as_sent("and this")))
            .unwrap();
        s.push_message(Message::plain(
            "user",
            format!("{}\n\n[Ryter] review it", Role::Build.hat_note().unwrap()),
        ))
        .unwrap();
        s.push_message(Message::plain("assistant", "ok")).unwrap();
        for i in 3..=6 {
            s.push_message(user(&format!("turn {i}"))).unwrap();
            s.push_message(Message::plain("assistant", format!("done {i}")))
                .unwrap();
        }
        assert_eq!(s.turns_now(), 6);
        let next = crate::compact::compact(&s.transcript, "", 2, 1 << 20);
        s.replace_transcript(next).unwrap();
        let numbers: Vec<u64> = turns(&s).iter().map(|t| t.number).collect();
        assert_eq!(numbers, vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(turn_text(&s, 5).as_deref(), Some("turn 5"));
        assert_eq!(turns_held(&s.transcript), 6);
        s.push_message(user("turn 7")).unwrap();
        assert_eq!(s.turns_now(), 7);
    }

    /// Two Ryters with one session open: when one rewinds, the other takes
    /// in the new count and the marks with the shorter transcript, and its
    /// next turn is numbered from them, not from its own older count.
    #[test]
    fn another_ryters_rewind_is_taken_in_with_its_numbers() {
        let (_h, _c, mut s) = session(3);
        s.meta.checkpoints = vec!["c3".into()];
        s.meta.checkpoint_turns.insert(
            "c3".into(),
            crate::session::CheckpointMark {
                turn: 3,
                ..Default::default()
            },
        );
        s.save_meta().unwrap();
        let mut other = Session::open(&s.dir).unwrap();
        assert_eq!(other.turns_now(), 3);
        assert!(rewind_conversation(&mut s, 2).unwrap().done);
        assert_eq!(s.meta.checkpoint_turns["c3"].turn, 1);
        other.push_message(user("again")).unwrap();
        assert_eq!(other.turns_now(), 2);
        assert_eq!(other.meta.checkpoint_turns["c3"].turn, 1);
        let numbers: Vec<u64> = turns(&other).iter().map(|t| t.number).collect();
        assert_eq!(numbers, vec![1, 2]);
        assert_eq!(files_target(&other.meta, 2), FilesTarget::Nothing);
        assert_eq!(files_target(&other.meta, 1), FilesTarget::At("c3".into()));
        let back = Session::open(&s.dir).unwrap();
        assert_eq!(back.meta.turns, 2);
        assert_eq!(back.meta.checkpoint_turns["c3"].turn, 1);
    }

    #[test]
    fn a_fork_copies_up_to_the_turn_and_leaves_the_original_untouched() {
        let (home, _c, s) = session(3);
        let before = files_of(&s.dir);
        let fork = fork(home.path(), &s, Some(3)).unwrap();
        assert_eq!(files_of(&s.dir), before, "the original was written to");
        assert_ne!(fork.meta.id, s.meta.id);
        assert_eq!(fork.dir.parent(), s.dir.parent(), "same project");
        assert_eq!(fork.transcript, s.transcript[..8].to_vec());
        assert_eq!(
            fork.meta.forked_from,
            Some(ForkedFrom {
                id: s.meta.id.to_string(),
                turn: Some(3)
            })
        );
        assert!(fork.meta.checkpoints.is_empty());
        assert_eq!(fork.meta.turns, 2);
        let rows = fork.spend_log().unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.forked));
        assert!((fork.meta.spend_usd_total.unwrap() - 0.03).abs() < 1e-9);
        // The project's total counts the copied rows once.
        let project = crate::project::spend_since(home.path(), &s.meta.cwd, 0);
        assert_eq!(project.calls, 3);
        // Read back from disk, the fork is the same.
        let reopened = Session::open(&fork.dir).unwrap();
        assert_eq!(reopened.transcript, fork.transcript);
        assert_eq!(reopened.meta.forked_from, fork.meta.forked_from);
        // The whole conversation.
        let whole = super::fork(home.path(), &s, None).unwrap();
        assert_eq!(whole.transcript, s.transcript);
        assert_eq!(whole.meta.turns, 3);
        assert_eq!(files_of(&s.dir), before);
    }

    #[test]
    fn an_export_reads_as_a_transcript_or_the_raw_messages_and_warns() {
        let (_h, _c, mut s) = session(2);
        s.set_title("fix the parser").unwrap();
        let off = &mut crate::redact::Redactor::new(false);
        let md = export(&s, ExportFormat::Md, off).unwrap();
        assert!(md.starts_with("# fix the parser\n"), "{md}");
        assert!(md.contains(EXPORT_WARNING));
        assert!(md.contains("## Turn 1 · You\n\nturn 1"), "{md}");
        assert!(md.contains("## Turn 2 · You"), "{md}");
        assert!(md.contains("**Tool `bash`**"), "{md}");
        assert!(md.contains("```text\nout 2\n```"), "{md}");
        assert!(md.contains("done 2"));
        assert!(
            !md.contains("[mode: build"),
            "the mode's note is Ryter's: {md}"
        );
        let json: serde_json::Value =
            serde_json::from_str(&export(&s, ExportFormat::Json, off).unwrap()).unwrap();
        assert_eq!(json["warning"], EXPORT_WARNING);
        assert_eq!(json["session"]["id"], s.meta.id.as_str());
        let messages: Vec<Message> = serde_json::from_value(json["messages"].clone()).unwrap();
        assert_eq!(messages, s.transcript);
        // Over a file already there that others could read.
        let out = s.dir.join("x.md");
        std::fs::write(&out, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        // Refused without force, and left as it was; the hint is the
        // caller's (the CLI's names --force, a path given in a screen none).
        let refuse = IfThere::Refuse { hint: FORCE_HINT };
        let err = export_to(&s, ExportFormat::Md, &out, refuse, off)
            .unwrap_err()
            .to_string();
        assert!(
            err.ends_with("x.md is already there, so nothing was written. --force writes over it."),
            "{err}"
        );
        let err = export_to(
            &s,
            ExportFormat::Md,
            &out,
            IfThere::Refuse { hint: "" },
            off,
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.ends_with("x.md is already there, so nothing was written.")
                && !err.contains("--force"),
            "{err}"
        );
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "old");
        export_to(&s, ExportFormat::Md, &out, IfThere::WriteOver, off).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), md);
        // A link at the path is refused, --force or not: neither its
        // target's text nor its mode is touched, and a dangling one makes
        // nothing.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let target = s.dir.join("target.txt");
            std::fs::write(&target, "theirs").unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
            let link = s.dir.join("link.md");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let err = export_to(&s, ExportFormat::Md, &link, IfThere::WriteOver, off)
                .unwrap_err()
                .to_string();
            assert!(
                err.ends_with(
                    "link.md is a symbolic link, so nothing was written: an export never \
                     writes through one. Name the file itself."
                ),
                "{err}"
            );
            assert!(export_to(&s, ExportFormat::Md, &link, refuse, off).is_err());
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "theirs");
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o644);
            // The open itself won't follow one, should a link appear
            // after the look.
            assert!(write_private("x", &link, true).is_err());
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "theirs");
            let dangling = s.dir.join("dangling.md");
            let nowhere = s.dir.join("nowhere.txt");
            std::os::unix::fs::symlink(&nowhere, &dangling).unwrap();
            assert!(export_to(&s, ExportFormat::Md, &dangling, IfThere::WriteOver, off).is_err());
            assert!(!nowhere.exists());
        }
        // A new file is written without force.
        let fresh = s.dir.join("fresh.md");
        export_to(&s, ExportFormat::Md, &fresh, refuse, off).unwrap();
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), md);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&out).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "an export may hold secrets");
        }
    }

    /// An export masks what the session's own masking would have, a
    /// session saved before masking included; off, it masks nothing.
    #[test]
    fn an_export_masks_secret_values() {
        let (_h, _c, mut s) = session(1);
        // A value the user typed, saved before masking.
        s.push_message(Message {
            role: "user".into(),
            content: "OPENAI_API_KEY=sk-proj-abc123DEF456ghi789JKL\nok".into(),
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        })
        .unwrap();
        let on = &mut crate::redact::Redactor::new(true);
        let md = export(&s, ExportFormat::Md, on).unwrap();
        assert!(!md.contains("sk-proj-abc123DEF456ghi789JKL"), "{md}");
        assert!(md.contains("«secret:OPENAI_API_KEY»"), "{md}");
        let json = export(&s, ExportFormat::Json, on).unwrap();
        assert!(!json.contains("sk-proj-abc123DEF456ghi789JKL"), "{json}");
        let off = &mut crate::redact::Redactor::new(false);
        let md = export(&s, ExportFormat::Md, off).unwrap();
        assert!(md.contains("sk-proj-abc123DEF456ghi789JKL"));
    }

    /// A screen's export never writes over a file: a taken name gets -2,
    /// -3… beside it.
    #[test]
    fn a_screens_export_takes_a_free_name() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("abc-1.md");
        std::fs::write(&first, "old").unwrap();
        std::fs::write(dir.path().join("abc-1-2.md"), "old 2").unwrap();
        let got = write_first_free("new", &first, ExportFormat::Md).unwrap();
        assert_eq!(got, dir.path().join("abc-1-3.md"));
        assert_eq!(std::fs::read_to_string(&got).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "old");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("abc-1-2.md")).unwrap(),
            "old 2"
        );
        let free = dir.path().join("free.json");
        assert_eq!(
            write_first_free("{}", &free, ExportFormat::Json).unwrap(),
            free
        );
    }

    /// A fence around output that holds backticks is longer than they are.
    #[test]
    fn an_exported_output_with_backticks_keeps_its_fence() {
        assert_eq!(fence("a ``` b"), "````");
        assert_eq!(fence("plain"), "```");
    }

    #[test]
    fn scopes_and_formats_read_from_words() {
        assert_eq!("both".parse::<RewindScope>().unwrap(), RewindScope::Both);
        assert_eq!(
            "conversation".parse::<RewindScope>().unwrap(),
            RewindScope::Conversation
        );
        assert_eq!("files".parse::<RewindScope>().unwrap(), RewindScope::Files);
        assert!("all".parse::<RewindScope>().is_err());
        assert_eq!("json".parse::<ExportFormat>().unwrap(), ExportFormat::Json);
        assert!("pdf".parse::<ExportFormat>().is_err());
    }

    /// Checkpoints from before turns were numbered can't be placed: a
    /// rewind of files says so rather than guess.
    #[test]
    fn unmarked_checkpoints_are_not_guessed_at() {
        let (_h, _c, mut s) = session(3);
        s.meta.checkpoints = vec!["old".into(), "new".into()];
        s.meta.checkpoint_turns.insert(
            "new".into(),
            crate::session::CheckpointMark {
                turn: 3,
                ..Default::default()
            },
        );
        // An unmarked checkpoint before turn 3's own was taken before it.
        assert_eq!(files_target(&s.meta, 3), FilesTarget::At("new".into()));
        // To turn 2, it can't be told whether "old" came before or after.
        assert_eq!(files_target(&s.meta, 2), FilesTarget::Unmatched);
        s.meta.checkpoint_turns.insert(
            "old".into(),
            crate::session::CheckpointMark {
                turn: 1,
                ..Default::default()
            },
        );
        assert_eq!(files_target(&s.meta, 3), FilesTarget::At("new".into()));
        assert_eq!(files_target(&s.meta, 2), FilesTarget::At("new".into()));
        assert_eq!(files_target(&s.meta, 1), FilesTarget::At("old".into()));
        s.meta.checkpoint_turns.clear();
        s.meta.checkpoints = vec!["x".into()];
        s.meta.checkpoint_turns.insert(
            "x".into(),
            crate::session::CheckpointMark {
                turn: 1,
                ..Default::default()
            },
        );
        assert_eq!(files_target(&s.meta, 2), FilesTarget::Nothing);
    }
}
