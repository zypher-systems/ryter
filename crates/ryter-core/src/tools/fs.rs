//! Filesystem tools.

use regex::RegexBuilder;
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};

use crate::diff::FileDiff;
use crate::error::{Error, Result};
use crate::tools::policy::resolve;
use crate::tools::{ToolContext, ToolOutput};

/// Lines returned when the caller does not ask for a range.
const DEFAULT_LINE_LIMIT: usize = 2_000;
const MAX_EDIT_BYTES: usize = 2_000_000;

/// A file as the model last saw it: its size and modification time. Not
/// its content, which would mean reading every file twice; a change that
/// keeps both is one no edit here makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

impl Seen {
    /// `path` as it is now; `None` when it is gone.
    pub fn of(path: &std::path::Path) -> Option<Seen> {
        fs::metadata(path).ok().map(|m| Seen {
            len: m.len(),
            modified: m.modified().ok(),
        })
    }
}

fn stamp(path: &std::path::Path) -> Option<Seen> {
    Seen::of(path)
}

/// The model has seen `path` as it is now: after a read, or an edit of
/// its own.
fn note_seen(ctx: &ToolContext, path: &std::path::Path) {
    if let Some(seen) = stamp(path) {
        ctx.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(path.to_path_buf(), seen);
    }
}

/// Whether the model has seen `path` as it is now: `Some(true)` seen and
/// unchanged since, `Some(false)` seen but changed since, `None` never
/// seen this session (or the file is gone).
fn seen_current(ctx: &ToolContext, path: &std::path::Path) -> Option<bool> {
    let now = stamp(path)?;
    ctx.seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(path)
        .map(|then| *then == now)
}

fn edit_text(path: &std::path::Path) -> Result<Option<String>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::Config(e.to_string())),
    };
    let mut bytes = Vec::new();
    file.take(MAX_EDIT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Config(e.to_string()))?;
    if bytes.len() > MAX_EDIT_BYTES {
        return Err(Error::Config(format!(
            "{} exceeds the {MAX_EDIT_BYTES}-byte edit/diff limit; use a focused project command",
            path.display()
        )));
    }
    Ok(String::from_utf8(bytes).ok())
}

pub fn read_file(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let path = require_path(args, ctx)?;
    let file = match open_for_read(&path, ctx) {
        Ok(file) => file,
        Err(e) => return pruned_or(&path, ctx, e.to_string()),
    };
    let mut reader = BufReader::new(file);
    // A PNG, JPEG, GIF, WebP or PDF goes to the model as itself (0.70.0).
    let head = reader
        .fill_buf()
        .map_err(|e| Error::Config(e.to_string()))?;
    if let Some(media_type) = crate::media::sniff(head) {
        return read_media(&path, media_type, reader, ctx);
    }
    let offset = args
        .get("offset")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1)
        .saturating_sub(1);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_LINE_LIMIT as u64)
        .max(1);
    // A call that reads several files gives each its share of one reply
    // (#126); a lone read has the whole of it.
    let budget = args.get(super::BYTE_SHARE).and_then(Value::as_u64).map_or(
        super::MAX_TOOL_OUTPUT_BYTES,
        |b| {
            usize::try_from(b)
                .unwrap_or(usize::MAX)
                .clamp(1_024, super::MAX_TOOL_OUTPUT_BYTES)
        },
    );
    let mut number = 0u64;
    let mut out = String::new();
    while number < offset.saturating_add(limit) {
        let cap = if number < offset { 0 } else { budget };
        let line = super::bounded::line(&mut reader, cap, &ctx.cancel)
            .map_err(|e| Error::Config(e.to_string()))?;
        let Some(line) = line else {
            break;
        };
        number += 1;
        if number <= offset {
            continue;
        }
        let truncated = line.truncated;
        let text = match line.text() {
            Ok(text) => text,
            Err(_) => {
                return Ok(ToolOutput::err(format!(
                    "{} is not a text file (compiled or binary); read the source instead",
                    path.display()
                )));
            }
        };
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("{number:>4}|{text}"));
        if truncated {
            out.push_str(
                "\n… this line exceeds the byte limit; its remaining bytes were skipped …",
            );
        }
        if out.len() >= budget {
            break;
        }
    }
    if number <= offset && number > 0 {
        // None of the file came back: not a read, for the rewrite guard.
        return Ok(ToolOutput::err(format!(
            "offset {} is past the end of the file ({number} lines)",
            offset.saturating_add(1)
        )));
    }
    // Seen as it is now, once some of it has been returned (a file with no
    // lines included); a read that erred or was cancelled has returned.
    note_seen(ctx, &path);
    if !reader
        .fill_buf()
        .map_err(|e| Error::Config(e.to_string()))?
        .is_empty()
    {
        out.push_str(&format!(
            "\n… more lines; read again with offset {} …",
            number.saturating_add(1)
        ));
    }
    Ok(ToolOutput::ok(out))
}

/// `read_file` of an image or a PDF: the file as a part, with a line
/// saying what it is, or a refusal naming its size when it is over the
/// limit ([`crate::media::from_bytes`]). Whether the model can see it is
/// decided when it is sent ([`crate::media::for_wire`]).
fn read_media(
    path: &std::path::Path,
    media_type: &str,
    reader: BufReader<fs::File>,
    ctx: &ToolContext,
) -> Result<ToolOutput> {
    let name = shown(path, ctx);
    let limit = if media_type == "application/pdf" {
        crate::media::PDF_MAX_BYTES
    } else {
        crate::media::IMAGE_MAX_BYTES
    };
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Config(e.to_string()))?;
    if bytes.len() as u64 > limit {
        let size = fs::metadata(path).map_or(bytes.len() as u64, |m| m.len());
        let what = if media_type == "application/pdf" {
            "a PDF"
        } else {
            "an image"
        };
        return Ok(ToolOutput::err(format!(
            "{name} is {}; {what} is read up to {}",
            crate::media::size_label(size),
            crate::media::size_label(limit)
        )));
    }
    let part = match crate::media::from_bytes(&name, &bytes) {
        Ok(part) => part,
        Err(why) => return Ok(ToolOutput::err(why)),
    };
    note_seen(ctx, path);
    let m = part.media();
    let kind = media_type
        .rsplit('/')
        .next()
        .unwrap_or(media_type)
        .to_ascii_uppercase();
    let size = crate::media::size_label(m.bytes);
    let text = match (m.width, m.height, m.pages) {
        (Some(w), Some(h), _) => {
            format!("{name}: {kind} image, {w}×{h}, {size}. It follows as an image.")
        }
        (_, _, Some(pages)) if !part.is_image() => {
            let pages = if pages == 1 {
                "1 page".to_string()
            } else {
                format!("{pages} pages")
            };
            format!("{name}: PDF, {pages}, {size}. It follows as a document.")
        }
        _ => format!("{name}: {kind} image, {size}. It follows as an image."),
    };
    let mut out = ToolOutput::ok(text);
    out.parts.push(part);
    Ok(out)
}

pub fn write_file(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let path = require_path(args, ctx)?;
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Config("write: missing content".into()))?;
    if content.len() > MAX_EDIT_BYTES {
        return Ok(ToolOutput::err(
            "content exceeds the 2000000-byte edit limit; split the change",
        ));
    }
    let old = edit_text(&path)?;
    // A masked value the model writes back is the real one in the file
    // ([`crate::redact`]).
    let restored = match ctx.redact.restore(content, old.as_deref().unwrap_or("")) {
        Ok(r) => r,
        Err(p) => {
            return Ok(ToolOutput::err(crate::redact::unknown_placeholder(
                "write", &p,
            )));
        }
    };
    let content = restored.as_deref().unwrap_or(content);
    // A rewrite of a file the model has not seen as it is now would lose
    // what it has not read: the user's edit, a formatter's, a file it
    // never looked at. Read first; the rule the prompt states, held here.
    if old.is_some() {
        let lines = old.as_deref().map_or(0, |t| t.lines().count());
        match seen_current(ctx, &path) {
            Some(true) => {}
            Some(false) => {
                return Ok(ToolOutput::err(format!(
                    "{} changed since you last read it (now {lines} lines): a command, a \
                     formatter or the user. Read it again before rewriting it, so what \
                     changed is not lost.",
                    shown(&path, ctx)
                )));
            }
            None => {
                return Ok(ToolOutput::err(format!(
                    "{} exists ({lines} lines) and you have not read it this session. Read \
                     it before rewriting it, or change it with search_replace.",
                    shown(&path, ctx)
                )));
            }
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::Config(e.to_string()))?;
    }
    // Say what happened, for the model and the chat: a new file, or a
    // rewrite and how big it was before.
    let before = old.as_deref().map(|t| t.lines().count());
    let mut f = fs::File::create(&path).map_err(|e| Error::Config(e.to_string()))?;
    f.write_all(content.as_bytes())
        .map_err(|e| Error::Config(e.to_string()))?;
    drop(f);
    note_seen(ctx, &path);
    let lines = content.lines().count();
    let diff = FileDiff::new(shown(&path, ctx), old.as_deref(), content);
    Ok(ToolOutput::ok(match before {
        None => format!("created {} · {lines} lines", path.display()),
        Some(was) => format!("rewrote {} · {lines} lines (was {was})", path.display()),
    })
    .with_diff(diff))
}

/// The most replacements one `search_replace` call makes (#127).
pub const MAX_EDITS: usize = 50;

/// The replacements a `search_replace` call asks for, in order: `edits`,
/// with an `old_string`/`new_string` beside it first. `Err`: what is wrong
/// with them, for the model.
pub fn edit_list(args: &Value) -> std::result::Result<Vec<(String, String)>, String> {
    let pair = |v: &Value, at: &str| -> std::result::Result<(String, String), String> {
        let old = v.get("old_string").and_then(Value::as_str);
        let new = v.get("new_string").and_then(Value::as_str);
        match (old, new) {
            (Some(o), Some(n)) => Ok((o.to_string(), n.to_string())),
            (None, _) => Err(format!("{at}missing old_string")),
            (_, None) => Err(format!("{at}missing new_string")),
        }
    };
    let mut list = Vec::new();
    if args.get("old_string").is_some() || args.get("edits").is_none() {
        list.push(pair(args, "")?);
    }
    match args.get("edits") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for (i, item) in items.iter().enumerate() {
                list.push(pair(item, &format!("edit {}: ", i + 1))?);
            }
        }
        Some(_) => return Err("edits must be a list of {old_string, new_string}".into()),
    }
    if list.is_empty() {
        return Err("edits is empty: give at least one {old_string, new_string}".into());
    }
    if list.len() > MAX_EDITS {
        return Err(format!(
            "{} replacements in one call; at most {MAX_EDITS}. Split them between calls",
            list.len()
        ));
    }
    Ok(list)
}

/// `text` with one replacement made, or why it can't be: the same rules
/// for a lone edit, each of several, and each file of a patch.
fn replace_once(
    text: &str,
    old: &str,
    new: &str,
    path: &std::path::Path,
    ctx: &ToolContext,
) -> std::result::Result<String, String> {
    if new.len() > MAX_EDIT_BYTES
        || text
            .len()
            .saturating_sub(old.len())
            .saturating_add(new.len())
            > MAX_EDIT_BYTES
    {
        return Err("replacement exceeds the 2000000-byte edit limit; split the change".into());
    }
    if old.is_empty() {
        return Err(
            "old_string is empty; quote the lines to replace (or use write for a new file)".into(),
        );
    }
    if old == new {
        return Err("old_string and new_string are the same, so nothing would change".into());
    }
    // `read_file` shows lines without their `\r`, so a multi-line quote of
    // a CRLF file never matched, and the model tried again forever.
    let crlf = |t: &str| t.replace("\r\n", "\n").replace('\n', "\r\n");
    let (old, new) = if !text.contains(old) && text.contains("\r\n") && text.contains(&crlf(old)) {
        (crlf(old), crlf(new))
    } else {
        (old.to_string(), new.to_string())
    };
    let (old, new) = (old.as_str(), new.as_str());
    let count = text.matches(old).count();
    if count == 0 {
        // Seen, but not as it is now: say so, instead of "may have changed".
        if seen_current(ctx, path) == Some(false) {
            return Err(format!(
                "old_string not found: {} changed since you last read it (a command, a \
                 formatter or the user). Read it again and quote the current lines exactly.",
                shown(path, ctx)
            ));
        }
        return Err(not_found(text, old));
    }
    if count > 1 {
        let at: Vec<String> = text
            .match_indices(old)
            .take(6)
            .map(|(i, _)| (text[..i].matches('\n').count() + 1).to_string())
            .collect();
        return Err(format!(
            "old_string matched {count} times (lines {}); quote enough of the lines around \
             the one you mean to make it unique",
            at.join(", ")
        ));
    }
    Ok(text.replacen(old, new, 1))
}

/// A file's text now and after `edits`, each made on what the one before
/// it left, without writing anything. `Err`: why not, naming the edit when
/// there are several; nothing of the file is changed then.
pub fn plan_edits(
    path: &std::path::Path,
    edits: &[(String, String)],
    ctx: &ToolContext,
) -> std::result::Result<(String, String), String> {
    let text = match edit_text(path) {
        Ok(Some(text)) => text,
        Ok(None) => return Err("file is missing or is not UTF-8 text".into()),
        Err(e) => return Err(e.to_string()),
    };
    let mut now = text.clone();
    for (i, (old, new)) in edits.iter().enumerate() {
        // A masked value the model writes back, in what it looks for and
        // in what it puts, is the real one ([`crate::redact`]).
        let (old, new) = match (ctx.redact.restore(old, &now), ctx.redact.restore(new, &now)) {
            (Ok(o), Ok(n)) => (
                o.unwrap_or_else(|| old.clone()),
                n.unwrap_or_else(|| new.clone()),
            ),
            (Err(p), _) | (_, Err(p)) => {
                return Err(crate::redact::unknown_placeholder("search_replace", &p));
            }
        };
        let (old, new) = (&old, &new);
        now = replace_once(&now, old, new, path, ctx).map_err(|why| {
            if edits.len() == 1 {
                why
            } else {
                format!(
                    "edit {} of {}: {why}. None of the {} edits was made",
                    i + 1,
                    edits.len(),
                    edits.len()
                )
            }
        })?;
    }
    Ok((text, now))
}

pub fn search_replace(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let path = require_path(args, ctx)?;
    let edits = match edit_list(args) {
        Ok(edits) => edits,
        Err(why) => return Err(Error::Config(format!("search_replace: {why}"))),
    };
    let (text, updated) = match plan_edits(&path, &edits, ctx) {
        Ok(done) => done,
        Err(why) if why.starts_with("file is missing") => return Err(Error::Config(why)),
        Err(why) => return Ok(ToolOutput::err(why)),
    };
    fs::write(&path, &updated).map_err(|e| Error::Config(e.to_string()))?;
    note_seen(ctx, &path);
    let diff = FileDiff::new(shown(&path, ctx), Some(&text), &updated);
    let made = if edits.len() == 1 {
        String::new()
    } else {
        format!(" ({} edits)", edits.len())
    };
    Ok(ToolOutput::ok(format!(
        "updated {}{made} · −{} +{} lines",
        path.display(),
        diff.removed,
        diff.added
    ))
    .with_diff(diff)
    .with_wrote(text, updated))
}

/// Put a file back as it was before a patch that could not be finished
/// changed it. It counts as seen as it is now: the model was told.
pub fn restore(path: &std::path::Path, text: &str, ctx: &ToolContext) -> Result<()> {
    fs::write(path, text).map_err(|e| Error::Config(e.to_string()))?;
    note_seen(ctx, path);
    Ok(())
}

/// What an edit would do, measured without doing it, for the person asked
/// to approve it. `None` when it wouldn't apply (the tool will say why).
pub fn preview(name: &str, args: &Value, ctx: &ToolContext) -> Option<FileDiff> {
    let path = require_path(args, ctx).ok()?;
    let old = edit_text(&path).ok()?;
    let new = match name {
        "write" => {
            let content = args.get("content")?.as_str()?;
            if content.len() > MAX_EDIT_BYTES {
                return None;
            }
            ctx.redact
                .restore(content, old.as_deref().unwrap_or(""))
                .ok()?
                .unwrap_or_else(|| content.to_string())
        }
        "search_replace" | "propose_edit" => {
            old.as_deref()?;
            let edits = edit_list(args).ok()?;
            plan_edits(&path, &edits, ctx).ok()?.1
        }
        _ => return None,
    };
    let mut diff = FileDiff::new(shown(&path, ctx), old.as_deref(), &new);
    // The card shows what the edit does, its secrets masked as the chat's
    // rows are.
    let mut r = ctx.redact.lock();
    for line in diff.hunks.iter_mut().flat_map(|h| h.lines.iter_mut()) {
        line.text = r.mask(&line.text).text;
    }
    Some(diff)
}

/// Why `old` isn't in `text`, and where to look. "old_string not found"
/// alone gave the model nothing to go on, and it sent the same edit again.
fn not_found(text: &str, old: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let first = old
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let near: Vec<usize> = if first.is_empty() {
        Vec::new()
    } else {
        lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.trim() == first || (first.len() >= 12 && l.contains(first)))
            .map(|(i, _)| i + 1)
            .take(3)
            .collect()
    };
    match near.as_slice() {
        [] => format!(
            "old_string not found, and its first line isn't in the file either ({} lines). \
             The file may have changed since you read it: read it again and quote it exactly.",
            lines.len()
        ),
        [n, ..] => format!(
            "old_string not found as written, but its first line is at line {}. Read lines \
             {}–{} again and quote them exactly: indentation, blank lines and trailing spaces \
             count.",
            near.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            n.saturating_sub(3).max(1),
            n + old.lines().count() + 3
        ),
    }
}

/// A path as the user knows it: relative inside the project. Resolved
/// paths are canonical, so a workspace reached through a symlink (every temp
/// folder on macOS: /var -> /private/var) is stripped in both spellings.
fn shown(path: &std::path::Path, ctx: &ToolContext) -> String {
    let real = fs::canonicalize(&ctx.workspace).unwrap_or_else(|_| ctx.workspace.clone());
    path.strip_prefix(&real)
        .or_else(|_| path.strip_prefix(&ctx.workspace))
        .unwrap_or(path)
        .display()
        .to_string()
}

/// The lines an edit really changes: what's left of `old` and `new` once
/// the lines they share at the start and end are set aside. Models quote
/// unchanged lines around an edit for context; those aren't changes.
pub fn changed_lines<'a>(old: &'a str, new: &'a str) -> (Vec<&'a str>, Vec<&'a str>) {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    (
        a[head..a.len() - tail].to_vec(),
        b[head..b.len() - tail].to_vec(),
    )
}

pub fn list_dir(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let path = match args.get("path").and_then(Value::as_str) {
        Some(p) if !p.is_empty() => require_resolved(ctx, p)?,
        _ => ctx.workspace.clone(),
    };
    let mut names = std::collections::BTreeSet::new();
    let mut limited = false;
    let mut hidden = 0usize;
    // What `.ryterignore` names is left out of the listing and counted.
    // The folder may come back resolved through a link the project's own
    // path goes through: match against whichever spelling it starts with.
    let top = if path.starts_with(&ctx.workspace) {
        ctx.workspace.clone()
    } else {
        fs::canonicalize(&ctx.workspace).unwrap_or_else(|_| ctx.workspace.clone())
    };
    let mut ignore = ctx.ignores.matcher(&top);
    let mut left_out = 0usize;
    let rd = fs::read_dir(&path).map_err(|e| Error::Config(e.to_string()))?;
    for ent in rd.flatten() {
        if ctx.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let name = ent.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            hidden += 1;
            continue;
        }
        let is_dir = ent.path().is_dir();
        if ignore.ignored(&ent.path(), is_dir) {
            left_out += 1;
            continue;
        }
        let suffix = if is_dir { "/" } else { "" };
        names.insert(format!("{name}{suffix}"));
        if names.len() > 1_000 {
            names.pop_last();
            limited = true;
        }
    }
    // Nothing listed is said, not left blank: a model handed an empty
    // answer for a new project's folder took it for a listing that had
    // failed, and went looking another way.
    let ignored_note = (left_out > 0).then(|| {
        format!(
            "… {left_out} more left out by {}",
            ctx.ignores.names().join(", ")
        )
    });
    if names.is_empty() {
        let mut out = match hidden {
            0 => "(empty folder)".to_string(),
            1 => "(empty but for 1 hidden entry, whose name starts with `.`)".to_string(),
            n => format!("(empty but for {n} hidden entries, whose names start with `.`)"),
        };
        if let Some(note) = ignored_note {
            out.push('\n');
            out.push_str(&note);
        }
        return Ok(ToolOutput::ok(out));
    }
    let mut out = names.into_iter().collect::<Vec<_>>().join("\n");
    if limited {
        out.push_str("\n… first 1000 names; narrow the directory or use glob");
    }
    if let Some(note) = ignored_note {
        out.push('\n');
        out.push_str(&note);
    }
    Ok(ToolOutput::ok(out))
}

/// The most lines of context a `grep` call may ask for on either side.
const MAX_CONTEXT: u64 = 20;
/// The most a `multiline` search reads of one file.
const MAX_MULTILINE_BYTES: u64 = 4_000_000;
/// The most files `output: "files"` or `"count"` names.
const MAX_LISTED_FILES: usize = 500;

/// How `grep` reports: matching lines (the default), the files that
/// match, or how many lines match in each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GrepOutput {
    Lines,
    Files,
    Count,
}

/// A `grep` call's options, read once, for the tool and for its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GrepOptions {
    pub before: u64,
    pub after: u64,
    pub multiline: bool,
    pub output: GrepOutput,
    pub case_insensitive: bool,
}

impl GrepOptions {
    /// `context` sets both sides; `before` and `after` each override
    /// their own. Anything missing or unreadable is today's default: no
    /// context, one line at a time, the matching lines.
    pub(crate) fn of(args: &Value) -> std::result::Result<Self, String> {
        let n = |key: &str| {
            args.get(key)
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()))
                .map(|n| n.min(MAX_CONTEXT))
        };
        let context = n("context").unwrap_or(0);
        let output = match args.get("output").and_then(Value::as_str).map(str::trim) {
            None | Some("") | Some("lines") | Some("content") => GrepOutput::Lines,
            Some("files") | Some("files_with_matches") => GrepOutput::Files,
            Some("count") => GrepOutput::Count,
            Some(other) => {
                return Err(format!(
                    "grep: output is \"lines\", \"files\" or \"count\", not {other:?}"
                ));
            }
        };
        let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
        Ok(Self {
            before: n("before").unwrap_or(context),
            after: n("after").unwrap_or(context),
            multiline: flag("multiline"),
            output,
            case_insensitive: flag("case_insensitive"),
        })
    }

    /// What the call asks beyond a plain search, in the words both screens
    /// show on its row: `±3 lines · multiline · file names`.
    pub(crate) fn words(&self) -> Vec<String> {
        let lines = |n: u64| if n == 1 { "line" } else { "lines" };
        let mut out = Vec::new();
        if self.output == GrepOutput::Lines {
            match (self.before, self.after) {
                (0, 0) => {}
                (b, a) if b == a => out.push(format!("±{b} {}", lines(b))),
                (b, a) => {
                    if b > 0 {
                        out.push(format!("{b} {} before", lines(b)));
                    }
                    if a > 0 {
                        out.push(format!("{a} {} after", lines(a)));
                    }
                }
            }
        }
        if self.multiline {
            out.push("multiline".into());
        }
        match self.output {
            GrepOutput::Lines => {}
            GrepOutput::Files => out.push("file names".into()),
            GrepOutput::Count => out.push("counts".into()),
        }
        if self.case_insensitive {
            out.push("any case".into());
        }
        out
    }
}

/// What `grep` has written so far, with the separator rule for context:
/// a `--` between groups of lines that do not touch, as ripgrep prints.
struct GrepOut {
    text: String,
    context: bool,
    /// The file and line written last, to know whether the next touches it.
    last: Option<(String, u64)>,
}

impl GrepOut {
    fn line(&mut self, rel: &str, number: u64, text: &str, matched: bool) {
        if let Some((file, n)) = &self.last {
            if *file == rel && *n >= number {
                return;
            }
        }
        if !self.text.is_empty() {
            self.text.push('\n');
            let touches = matches!(&self.last, Some((file, n)) if file == rel && n + 1 == number);
            if self.context && !touches {
                self.text.push_str("--\n");
            }
        }
        let mark = if matched { ':' } else { '-' };
        self.text
            .push_str(&format!("{rel}{mark}{number}{mark}{text}"));
        self.last = Some((rel.to_string(), number));
    }

    fn full(&self) -> bool {
        self.text.len() >= super::MAX_TOOL_OUTPUT_BYTES
    }
}

pub fn grep(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Config("grep: missing pattern".into()))?;
    let opts = GrepOptions::of(args).map_err(Error::Config)?;
    let re = RegexBuilder::new(pattern)
        .case_insensitive(opts.case_insensitive)
        // A pattern that may span lines: `^` and `$` at each line, and `.`
        // across the line ends between them.
        .multi_line(opts.multiline)
        .dot_matches_new_line(opts.multiline)
        // A file with Windows line ends: `$` still matches before `\r\n`,
        // so a pattern over the whole file finds what one line at a time does.
        .crlf(true)
        .build()
        .map_err(|e| Error::Config(e.to_string()))?;
    // Optional root and file filter. The root goes through the same
    // containment check as every other path argument.
    let root = match args.get("path").and_then(Value::as_str) {
        Some(p) if !p.is_empty() => crate::tools::policy::resolve(ctx, p)
            // The session's own saved outputs (#220), one or the folder
            // of them, and nothing else outside the project.
            .or_else(|| {
                crate::tools::policy::resolve_outside(ctx, p).filter(|r| {
                    crate::tools::policy::own_output(r, ctx)
                        || crate::tools::policy::is_own_output_dir(r, ctx)
                })
            })
            .ok_or_else(|| Error::Config(format!("grep: {p} is outside the workspace")))?,
        _ => ctx.workspace.clone(),
    };
    // A saved output an elision line named, pruned since: say why.
    if !root.exists() && crate::tools::policy::own_output(&root, ctx) {
        return pruned_or(
            &root,
            ctx,
            format!("grep: {} does not exist", root.display()),
        );
    }
    let mut builder = ignore::WalkBuilder::new(&root);
    // What .gitignore names is out whether or not the project is a git
    // repository, as for glob and the @ list: the project's own files,
    // never one in a folder above it. Links are not followed (the
    // walker's default), so the `out/` folder's walk stays in it.
    builder.hidden(false).git_ignore(true).require_git(false);
    crate::ryterignore::project_only(&mut builder, &ctx.workspace, &root, true, ctx.ignores);
    // `.ryterignore` narrows the search too (not a security boundary: a
    // file it names is still read when asked for by name).
    ctx.ignores.apply(&mut builder);
    if let Some(include) = args.get("include").and_then(Value::as_str) {
        let mut ov = ignore::overrides::OverrideBuilder::new(&root);
        ov.add(include)
            .map_err(|e| Error::Config(format!("grep include: {e}")))?;
        builder.overrides(ov.build().map_err(|e| Error::Config(e.to_string()))?);
    }
    let walker = builder.build();
    let mut out = GrepOut {
        text: String::new(),
        context: opts.output == GrepOutput::Lines && (opts.before > 0 || opts.after > 0),
        last: None,
    };
    let mut hits = 0;
    let mut files = 0usize;
    let mut total = 0u64;
    let mut skipped = 0usize;
    let mut big = 0usize;
    let mut limited = false;
    for dent in walker.flatten() {
        if ctx.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let path = dent.path();
        if !dent.file_type().is_some_and(|kind| kind.is_file())
            || (crate::tools::policy::is_secret(path, ctx)
                && !crate::tools::policy::own_output(path, ctx))
        {
            continue;
        }
        let Ok(file) = open_for_read(path, ctx) else {
            continue;
        };
        let rel = path.strip_prefix(&ctx.workspace).unwrap_or(path);
        let rel = rel.display().to_string();
        let found = if opts.multiline {
            let mut raw = Vec::new();
            file.take(MAX_MULTILINE_BYTES + 1)
                .read_to_end(&mut raw)
                .map_err(|e| Error::Config(e.to_string()))?;
            if raw.len() as u64 > MAX_MULTILINE_BYTES {
                big += 1;
                continue;
            }
            let Ok(text) = String::from_utf8(raw) else {
                continue;
            };
            grep_whole(&re, &text, &rel, &opts, &mut out, &mut hits)
        } else {
            grep_lines(
                &re,
                BufReader::new(file),
                &rel,
                &opts,
                &mut out,
                &mut hits,
                &mut skipped,
                ctx,
            )?
        };
        if found > 0 {
            files += 1;
            total += found;
            match opts.output {
                GrepOutput::Lines => {}
                GrepOutput::Files => {
                    if !out.text.is_empty() {
                        out.text.push('\n');
                    }
                    out.text.push_str(&rel);
                }
                GrepOutput::Count => {
                    if !out.text.is_empty() {
                        out.text.push('\n');
                    }
                    out.text.push_str(&format!("{rel}:{found}"));
                }
            }
        }
        let over = match opts.output {
            GrepOutput::Lines => hits >= 200 || out.full(),
            GrepOutput::Files | GrepOutput::Count => files >= MAX_LISTED_FILES || out.full(),
        };
        if over {
            limited = true;
            break;
        }
    }
    let mut text = out.text;
    if text.is_empty() {
        text.push_str("no matches");
    } else if opts.output == GrepOutput::Count {
        let lines = if opts.multiline {
            "matches"
        } else {
            "matching lines"
        };
        text.push_str(&format!(
            "\n{total} {lines} in {files} file{}",
            if files == 1 { "" } else { "s" }
        ));
    }
    if limited {
        text.push_str(match opts.output {
            GrepOutput::Lines => {
                "\n… stopped at the match/output limit (at most 200 matches); narrow with path or include, or ask for output \"files\" or \"count\""
            }
            _ => "\n… stopped at 500 files; narrow with path or include",
        });
    }
    if skipped > 0 {
        text.push_str(&format!(
            "\n… skipped {skipped} lines over 64000 bytes; results may be incomplete"
        ));
    }
    if big > 0 {
        text.push_str(&format!(
            "\n… skipped {big} file{} over 4 MB, which a multiline search does not read",
            if big == 1 { "" } else { "s" }
        ));
    }
    Ok(ToolOutput::ok(text))
}

/// One file, a line at a time, as grep always has: the matching lines,
/// with the context asked for around them. Returns how many lines matched.
#[allow(clippy::too_many_arguments)]
fn grep_lines(
    re: &regex::Regex,
    mut reader: impl BufRead,
    rel: &str,
    opts: &GrepOptions,
    out: &mut GrepOut,
    hits: &mut usize,
    skipped: &mut usize,
    ctx: &ToolContext,
) -> Result<u64> {
    let show = opts.output == GrepOutput::Lines;
    let mut found = 0u64;
    let mut number = 0u64;
    let mut before: std::collections::VecDeque<(u64, String)> = Default::default();
    let mut after_left = 0u64;
    loop {
        let line = super::bounded::line(&mut reader, 64_000, &ctx.cancel)
            .map_err(|e| Error::Config(e.to_string()))?;
        let Some(line) = line else {
            break;
        };
        number += 1;
        if line.truncated {
            *skipped += 1;
            before.clear();
            continue;
        }
        let Ok(text) = line.text() else {
            break;
        };
        if re.is_match(&text) {
            found += 1;
            if !show {
                if opts.output == GrepOutput::Files {
                    break;
                }
                continue;
            }
            for (n, t) in before.drain(..) {
                out.line(rel, n, &t, false);
            }
            out.line(rel, number, &text, true);
            after_left = opts.after;
            *hits += 1;
            if *hits >= 200 || out.full() {
                break;
            }
        } else if show && after_left > 0 {
            out.line(rel, number, &text, false);
            after_left -= 1;
        } else if show && opts.before > 0 {
            before.push_back((number, text));
            if before.len() as u64 > opts.before {
                before.pop_front();
            }
        }
    }
    Ok(found)
}

/// One file read whole, for a pattern that may span lines: each match is
/// shown as the lines it covers, numbered from its first, with the context
/// asked for around them. Returns how many matches there were.
fn grep_whole(
    re: &regex::Regex,
    text: &str,
    rel: &str,
    opts: &GrepOptions,
    out: &mut GrepOut,
    hits: &mut usize,
) -> u64 {
    let mut found = 0u64;
    if opts.output != GrepOutput::Lines {
        for _ in re.find_iter(text) {
            found += 1;
            if opts.output == GrepOutput::Files {
                break;
            }
        }
        return found;
    }
    let mut lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    if lines.is_empty() {
        return 0;
    }
    // The start of each line, to find the line a byte offset is on.
    let mut starts = Vec::with_capacity(lines.len() + 1);
    let mut at = 0usize;
    for l in text.split('\n') {
        starts.push(at);
        at += l.len() + 1;
    }
    let line_of = |byte: usize| {
        starts
            .partition_point(|s| *s <= byte)
            .saturating_sub(1)
            .min(lines.len() - 1)
    };
    // Every line to show, and whether a match covers it, before any is
    // written: a match inside another's context is still marked a match.
    let mut shown: std::collections::BTreeMap<usize, bool> = Default::default();
    for m in re.find_iter(text) {
        found += 1;
        let first = line_of(m.start());
        // A match that ends on a line end does not take in the next line.
        let last = if m.end() > m.start() {
            line_of(m.end() - 1)
        } else {
            first
        };
        let from = first.saturating_sub(opts.before as usize);
        let to = (last + opts.after as usize).min(lines.len() - 1);
        for i in from..=to {
            *shown.entry(i).or_default() |= (first..=last).contains(&i);
        }
        *hits += 1;
        if *hits >= 200 {
            break;
        }
    }
    for (i, matched) in shown {
        out.line(rel, i as u64 + 1, lines[i], matched);
        if out.full() {
            break;
        }
    }
    found
}

fn open_for_read(path: &std::path::Path, ctx: &ToolContext) -> std::io::Result<fs::File> {
    for root in [&ctx.workspace, &ctx.notes_dir] {
        // Preserve the walked relative path: canonicalizing a file here
        // would hide the link that the anchored reader must refuse.
        for base in [
            root.clone(),
            fs::canonicalize(root).unwrap_or_else(|_| root.clone()),
        ] {
            if let Ok(rel) = path.strip_prefix(&base) {
                if crate::tools::policy::is_secret(path, ctx) {
                    return Err(std::io::Error::other("protected file"));
                }
                return crate::project_file::open(root, rel);
            }
        }
    }
    // The session's own saved outputs (#220) sit in Ryter's folder, which
    // every other reader refuses. Read through plain components below it,
    // so a link there is refused too.
    if let Some(out) = crate::tools::policy::own_output_dir(ctx) {
        for base in [out.clone(), fs::canonicalize(&out).unwrap_or(out)] {
            if let Ok(rel) = path.strip_prefix(&base) {
                if crate::tools::policy::own_output(path, ctx) {
                    return crate::project_file::open(&base, rel);
                }
            }
        }
    }
    // Direct reads may also have been authorized outside the project by
    // require_resolved. They arrive canonicalized; retain that permission
    // while refusing links swapped in after the gate checked the path.
    if path.is_absolute() && !crate::tools::policy::is_secret(path, ctx) {
        return crate::project_file::open(
            std::path::Path::new("/"),
            path.strip_prefix("/").unwrap(),
        );
    }
    Err(std::io::Error::other("file is outside the workspace"))
}

/// The most paths `glob` returns.
const MAX_GLOB: usize = 200;

pub fn glob_files(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let pattern = args
        .get("pattern")
        .or_else(|| args.get("glob"))
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Config("glob: missing pattern".into()))?;
    // A pattern is relative to the project; one written from the root of
    // it is read as the same.
    // Cut by whole folders, so `/home/u/app-old/*` is not read as `-old/*`
    // in a workspace at `/home/u/app`.
    let under = std::path::Path::new(pattern)
        .strip_prefix(&ctx.workspace)
        .ok()
        .and_then(|r| r.to_str());
    let rel = under.unwrap_or(pattern).trim_start_matches("./");
    let matcher = glob::Pattern::new(rel).map_err(|e| Error::Config(e.to_string()))?;
    // Walked as grep walks: hidden files in, what .gitignore names out.
    // The walk starts below the pattern's fixed folders, so `src/**/*.rs`
    // reads only `src`; and so an ignored folder the pattern names outright
    // (`target/*.so`) is looked in, as grep searches one named as its path.
    let fixed: std::path::PathBuf = std::path::Path::new(rel)
        .components()
        .take_while(|c| {
            matches!(c, std::path::Component::Normal(s)
                if !s.to_string_lossy().contains(['*', '?', '[', ']']))
        })
        .collect();
    let mut start = ctx.workspace.join(&fixed);
    while !start.is_dir() && start != ctx.workspace {
        start.pop();
    }
    let walk = |ignored: bool, limit: usize| -> Result<(Vec<String>, bool)> {
        let mut builder = ignore::WalkBuilder::new(&start);
        builder
            .hidden(false)
            .git_ignore(ignored)
            // In a git repository or not, as grep and the @ list read it:
            // the project's own files, never one above it.
            .require_git(false)
            .sort_by_file_name(|a, b| a.cmp(b));
        if !ignored {
            builder.ignore(false).git_exclude(false).git_global(false);
        }
        crate::ryterignore::project_only(
            &mut builder,
            &ctx.workspace,
            &start,
            ignored,
            ctx.ignores,
        );
        // What `.ryterignore` names stays out of both walks: the user left
        // it out of what the model is shown, so it isn't offered as what
        // `.gitignore` hides either.
        ctx.ignores.apply(&mut builder);
        let options = glob::MatchOptions {
            case_sensitive: true,
            require_literal_separator: true,
            require_literal_leading_dot: false,
        };
        let mut found = Vec::new();
        for (seen, dent) in builder.build().flatten().enumerate() {
            if ctx.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            // The look at what .gitignore hides is a courtesy: a tree of
            // build output is not read to the end for it.
            if !ignored && seen >= 50_000 {
                break;
            }
            let Ok(rel) = dent.path().strip_prefix(&ctx.workspace) else {
                continue;
            };
            if rel.as_os_str().is_empty() || !matcher.matches_path_with(rel, options) {
                continue;
            }
            found.push(rel.display().to_string());
            if found.len() > limit {
                return Ok((found, true));
            }
        }
        Ok((found, false))
    };
    let (mut out, limited) = walk(true, MAX_GLOB)?;
    if out.is_empty() {
        // Nothing outside what .gitignore names: say what it hides, or the
        // model goes looking another way for files it was told aren't there.
        let (hidden, _) = walk(false, 1_000)?;
        return Ok(ToolOutput::ok(match hidden.len() {
            0 => format!("(no file matches `{pattern}`)"),
            1 => format!(
                "(no file matches `{pattern}` but 1 that .gitignore leaves out: {})",
                hidden[0]
            ),
            n => format!(
                "(no file matches `{pattern}` but {}{n} that .gitignore leaves out)",
                if n > 1_000 { "over " } else { "" }
            ),
        }));
    }
    out.sort();
    if limited {
        out.truncate(MAX_GLOB);
        out.push(format!("… first {MAX_GLOB} matches; narrow the pattern"));
    }
    Ok(ToolOutput::ok(out.join("\n")))
}

/// A read of a saved output that is not there: told it was pruned to keep
/// the session under its budget, when it was ([`crate::tools::pruned_note`]),
/// so the elision line that named it is not taken for a lie; otherwise
/// the error as it was.
fn pruned_or(path: &std::path::Path, ctx: &ToolContext, why: String) -> Result<ToolOutput> {
    if crate::tools::policy::own_output(path, ctx) {
        if let Some(note) = crate::tools::pruned_note(path) {
            return Ok(ToolOutput::err(note));
        }
    }
    Err(Error::Config(why))
}

fn require_path(args: &Value, ctx: &ToolContext) -> Result<std::path::PathBuf> {
    let raw = args
        .get("path")
        .or_else(|| args.get("target_file"))
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Config("missing path".into()))?;
    require_resolved(ctx, raw)
}

fn require_resolved(ctx: &ToolContext, raw: &str) -> Result<std::path::PathBuf> {
    resolve(ctx, raw)
        // Outside the project: scratch space and the user's own folder are
        // open to every hat. Anywhere else, the build hat's writes reach
        // here only after a person said yes to that exact path (policy:
        // AskOutside).
        .or_else(|| {
            crate::tools::policy::resolve_outside(ctx, raw).filter(|p| {
                ctx.role == crate::role::Role::Build
                    || crate::tools::policy::free_place(p, ctx, false)
                    || crate::tools::policy::own_output(p, ctx)
            })
        })
        .ok_or_else(|| Error::Config(format!("path escapes workspace: {raw}")))
}

#[cfg(test)]
mod changed_tests {
    use super::changed_lines;

    #[test]
    fn shared_context_is_not_a_change() {
        let (r, a) = changed_lines("target/\n.DS_Store\n", "target/\n.DS_Store\ndata/\n");
        assert!(r.is_empty());
        assert_eq!(a, ["data/"]);
        let (r, a) = changed_lines("fn a() {\n  old()\n}\n", "fn a() {\n  new()\n  more()\n}\n");
        assert_eq!((r, a), (vec!["  old()"], vec!["  new()", "  more()"]));
    }
}

#[cfg(test)]
mod search_tests {
    use crate::Role;
    use crate::tools::{gated_execute, tests::ctx};
    use serde_json::{Value, json};

    fn project() -> tempfile::TempDir {
        let dir = tempfile::TempDir::new().unwrap();
        let p = dir.path();
        // A folder named .git is enough for the walker to read .gitignore.
        std::fs::create_dir_all(p.join(".git")).unwrap();
        std::fs::create_dir_all(p.join("src/deep")).unwrap();
        std::fs::create_dir_all(p.join("target/debug")).unwrap();
        std::fs::write(p.join(".gitignore"), "target/\n*.log\n").unwrap();
        std::fs::write(
            p.join("src/lib.rs"),
            "// one\n// two\nfn alpha() {\n    beta();\n}\n// six\n// seven\nfn gamma() {}\n",
        )
        .unwrap();
        std::fs::write(p.join("src/deep/more.rs"), "fn alpha_too() {}\n").unwrap();
        std::fs::write(p.join("target/debug/built.rs"), "fn alpha() {}\n").unwrap();
        std::fs::write(p.join("run.log"), "alpha\n").unwrap();
        std::fs::write(p.join(".hidden.rs"), "fn alpha() {}\n").unwrap();
        dir
    }

    fn run(tool: &str, args: Value, dir: &tempfile::TempDir) -> String {
        let c = ctx(Role::Plan, dir.path());
        let out = gated_execute(tool, &args, &c).unwrap();
        assert!(!out.is_error, "{out:?}");
        out.text
    }

    /// Without the new options grep answers as it always has.
    #[test]
    fn grep_defaults_are_unchanged() {
        let dir = project();
        let out = run("grep", json!({"pattern": "fn alpha", "path": "src"}), &dir);
        let mut lines: Vec<&str> = out.lines().collect();
        lines.sort();
        assert_eq!(
            lines,
            [
                "src/deep/more.rs:1:fn alpha_too() {}",
                "src/lib.rs:3:fn alpha() {"
            ]
        );
        let out = run("grep", json!({"pattern": "fn alpha"}), &dir);
        let mut lines: Vec<&str> = out.lines().collect();
        lines.sort();
        assert_eq!(
            lines,
            [
                ".hidden.rs:1:fn alpha() {}",
                "src/deep/more.rs:1:fn alpha_too() {}",
                "src/lib.rs:3:fn alpha() {"
            ],
            "hidden files are searched, ignored ones are not"
        );
        assert_eq!(
            run("grep", json!({"pattern": "nowhere"}), &dir),
            "no matches"
        );
    }

    /// Lines around a match, `--` between groups that do not touch.
    #[test]
    fn grep_shows_context() {
        let dir = project();
        let args = |extra: Value| {
            let mut a = json!({"pattern": "^fn ", "path": "src/lib.rs"});
            a.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            a
        };
        assert_eq!(
            run("grep", args(json!({"context": 1})), &dir),
            "src/lib.rs-2-// two\nsrc/lib.rs:3:fn alpha() {\nsrc/lib.rs-4-    beta();\n--\nsrc/lib.rs-7-// seven\nsrc/lib.rs:8:fn gamma() {}"
        );
        assert_eq!(
            run("grep", args(json!({"before": 2, "after": 0})), &dir),
            "src/lib.rs-1-// one\nsrc/lib.rs-2-// two\nsrc/lib.rs:3:fn alpha() {\n--\nsrc/lib.rs-6-// six\nsrc/lib.rs-7-// seven\nsrc/lib.rs:8:fn gamma() {}"
        );
        // Groups that touch run on without a separator.
        assert_eq!(
            run("grep", args(json!({"after": 5})), &dir),
            "src/lib.rs:3:fn alpha() {\nsrc/lib.rs-4-    beta();\nsrc/lib.rs-5-}\nsrc/lib.rs-6-// six\nsrc/lib.rs-7-// seven\nsrc/lib.rs:8:fn gamma() {}"
        );
    }

    /// A pattern that spans lines, shown as the lines it covers.
    #[test]
    fn grep_matches_across_lines() {
        let dir = project();
        assert_eq!(
            run(
                "grep",
                json!({"pattern": r"alpha\(\) \{\s+beta", "path": "src"}),
                &dir
            ),
            "no matches",
            "one line at a time by default"
        );
        assert_eq!(
            run(
                "grep",
                json!({"pattern": r"alpha\(\) \{\s+beta\(\);\n\}", "path": "src", "multiline": true}),
                &dir
            ),
            "src/lib.rs:3:fn alpha() {\nsrc/lib.rs:4:    beta();\nsrc/lib.rs:5:}"
        );
        assert_eq!(
            run(
                "grep",
                json!({"pattern": r"^fn gamma.*$", "path": "src/lib.rs", "multiline": true, "before": 1}),
                &dir
            ),
            "src/lib.rs-7-// seven\nsrc/lib.rs:8:fn gamma() {}"
        );
    }

    /// Files that match, or how many lines match in each.
    #[test]
    fn grep_lists_files_or_counts() {
        let dir = project();
        assert_eq!(
            run(
                "grep",
                json!({"pattern": "^//", "path": "src", "output": "files"}),
                &dir
            ),
            "src/lib.rs"
        );
        assert_eq!(
            run(
                "grep",
                json!({"pattern": "fn|//", "path": "src", "output": "count"}),
                &dir
            )
            .lines()
            .collect::<std::collections::BTreeSet<_>>(),
            [
                "src/deep/more.rs:1",
                "src/lib.rs:6",
                "7 matching lines in 2 files"
            ]
            .into_iter()
            .collect()
        );
        let c = ctx(Role::Plan, dir.path());
        let out = gated_execute("grep", &json!({"pattern": "x", "output": "everything"}), &c);
        assert!(
            out.as_ref().is_err() || out.as_ref().unwrap().is_error,
            "{out:?}"
        );
    }

    /// Outside a git repository, grep, glob and the @ list read
    /// .gitignore the same way: what it names is left out of all three.
    #[test]
    fn gitignore_is_one_rule_outside_git_too() {
        let dir = tempfile::TempDir::new().unwrap();
        let p = dir.path();
        assert!(!p.join(".git").exists());
        std::fs::create_dir_all(p.join("build")).unwrap();
        std::fs::write(p.join(".gitignore"), "build/\n*.log\n").unwrap();
        std::fs::write(p.join("kept.rs"), "needle\n").unwrap();
        std::fs::write(p.join("run.log"), "needle\n").unwrap();
        std::fs::write(p.join("build/out.rs"), "needle\n").unwrap();
        let found = run(
            "grep",
            json!({"pattern": "needle", "output": "files"}),
            &dir,
        );
        assert_eq!(found.lines().collect::<Vec<_>>(), ["kept.rs"], "{found}");
        assert_eq!(run("glob", json!({"pattern": "**/*.rs"}), &dir), "kept.rs");
        assert_eq!(
            run("glob", json!({"pattern": "*.log"}), &dir),
            "(no file matches `*.log` but 1 that .gitignore leaves out: run.log)"
        );
        let listed = crate::mention::index(p);
        assert!(listed.contains(&"kept.rs".to_string()), "{listed:?}");
        assert!(
            !listed
                .iter()
                .any(|f| f == "run.log" || f.starts_with("build")),
            "{listed:?}"
        );
    }

    /// glob leaves out what .gitignore names, as grep does, and says what
    /// it left out when that is all there was.
    #[test]
    fn glob_honours_gitignore() {
        let dir = project();
        assert_eq!(
            run("glob", json!({"pattern": "**/*.rs"}), &dir),
            ".hidden.rs\nsrc/deep/more.rs\nsrc/lib.rs"
        );
        assert_eq!(
            run("glob", json!({"pattern": "src/*.rs"}), &dir),
            "src/lib.rs"
        );
        assert_eq!(
            run("glob", json!({"pattern": "src/**/*.rs"}), &dir),
            "src/deep/more.rs\nsrc/lib.rs"
        );
        assert_eq!(
            run("glob", json!({"pattern": "*.log"}), &dir),
            "(no file matches `*.log` but 1 that .gitignore leaves out: run.log)"
        );
        assert_eq!(
            run("glob", json!({"pattern": "**/built.rs"}), &dir),
            "(no file matches `**/built.rs` but 1 that .gitignore leaves out: target/debug/built.rs)"
        );
        // An ignored folder named outright is looked in, as grep searches
        // one named as its path.
        assert_eq!(
            run("glob", json!({"pattern": "target/**/*.rs"}), &dir),
            "target/debug/built.rs"
        );
        assert_eq!(
            run("glob", json!({"pattern": "*.py"}), &dir),
            "(no file matches `*.py`)"
        );
        // Nothing outside the project.
        assert_eq!(
            run("glob", json!({"pattern": "../*"}), &dir),
            "(no file matches `../*`)"
        );
        let abs = format!("{}/src/*.rs", dir.path().display());
        assert_eq!(run("glob", json!({"pattern": abs}), &dir), "src/lib.rs");
        // A sibling folder whose name starts with the workspace's is not
        // read as a folder inside it.
        std::fs::create_dir_all(dir.path().join("-old")).unwrap();
        std::fs::write(dir.path().join("-old/a.rs"), "").unwrap();
        let sibling = format!("{}-old/*.rs", dir.path().display());
        assert_eq!(
            run("glob", json!({"pattern": sibling.clone()}), &dir),
            format!("(no file matches `{sibling}`)")
        );
    }

    /// A multiline pattern reads a file with Windows line ends as the line
    /// at a time search does: `$` matches before `\r\n`.
    #[test]
    fn grep_multiline_reads_crlf() {
        let dir = project();
        std::fs::write(dir.path().join("b.txt"), "foo\r\nbar\r\n").unwrap();
        for multiline in [false, true] {
            assert_eq!(
                run(
                    "grep",
                    json!({"pattern": "foo$", "path": "b.txt", "multiline": multiline}),
                    &dir
                ),
                "b.txt:1:foo",
                "multiline {multiline}"
            );
        }
        assert_eq!(
            run(
                "grep",
                json!({"pattern": r"foo$\r?\n^bar$", "path": "b.txt", "multiline": true}),
                &dir
            ),
            "b.txt:1:foo\nb.txt:2:bar"
        );
    }

    /// Both screens put the same words on the row.
    #[test]
    fn the_row_names_the_flags() {
        let flags = |a: Value| crate::tools::call_flags("grep", &a);
        assert_eq!(flags(json!({"pattern": "x"})), None);
        assert_eq!(
            flags(json!({"pattern": "x", "context": 3})).as_deref(),
            Some("±3 lines")
        );
        assert_eq!(
            flags(json!({"pattern": "x", "before": 1, "after": 4, "multiline": true, "case_insensitive": true}))
                .as_deref(),
            Some("1 line before · 4 lines after · multiline · any case")
        );
        assert_eq!(
            flags(json!({"pattern": "x", "context": 2, "output": "files"})).as_deref(),
            Some("file names")
        );
        assert_eq!(
            flags(json!({"pattern": "x", "output": "count"})).as_deref(),
            Some("counts")
        );
        assert_eq!(
            crate::tools::with_flags("grep", &json!({"pattern": "TODO", "context": 2}), "TODO"),
            "TODO (±2 lines)"
        );
        assert_eq!(
            crate::tool_summary("grep", &json!({"pattern": "TODO", "context": 2})),
            "grep TODO (±2 lines)"
        );
        assert_eq!(
            crate::tool_summary(
                "web_fetch",
                &json!({"url": "https://e.com/a", "offset": 24000})
            ),
            "web_fetch https://e.com/a (from char 24000)"
        );
    }
}

#[cfg(test)]
mod media_tests {
    use crate::Role;
    use crate::tools::{gated_execute, tests::ctx};
    use serde_json::json;

    /// Images and PDFs come back as themselves; one over the limit is
    /// refused with its size; several read at once keep each one's part.
    #[test]
    fn read_file_returns_images_and_pdfs_as_parts() {
        let dir = tempfile::TempDir::new().unwrap();
        let p = dir.path();
        std::fs::write(p.join("shot.png"), crate::media::SAMPLE_PNG).unwrap();
        std::fs::write(p.join("spec.pdf"), b"%PDF-1.4\n/Type /Page\n/Type /Page\n").unwrap();
        let mut big = crate::media::SAMPLE_PNG.to_vec();
        big.resize(5 * 1024 * 1024, 0);
        std::fs::write(p.join("big.png"), &big).unwrap();
        let c = ctx(Role::Plan, p);

        let out = gated_execute("read_file", &json!({"path": "shot.png"}), &c).unwrap();
        assert!(!out.is_error, "{out:?}");
        assert_eq!(
            out.text,
            "shot.png: PNG image, 1×1, 1 KB. It follows as an image."
        );
        assert!(matches!(&out.parts[..], [crate::media::Part::Image(m)] if m.name == "shot.png"));

        let out = gated_execute("read_file", &json!({"path": "spec.pdf"}), &c).unwrap();
        assert_eq!(
            out.text,
            "spec.pdf: PDF, 2 pages, 1 KB. It follows as a document."
        );
        assert!(matches!(&out.parts[..], [crate::media::Part::Document(_)]));

        let out = gated_execute("read_file", &json!({"path": "big.png"}), &c).unwrap();
        assert!(out.is_error);
        assert!(out.parts.is_empty());
        assert_eq!(out.text, "big.png is 5.0 MB; an image is read up to 3.8 MB");

        let both = json!({"paths": [{"path": "shot.png"}, {"path": "spec.pdf"}]});
        let out = gated_execute("read_file", &both, &c).unwrap();
        assert_eq!(out.parts.len(), 2);
        assert!(
            out.text.contains("==> shot.png <==\nshot.png: PNG image"),
            "{}",
            out.text
        );
    }
}
