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
    let file = open_for_read(&path, ctx).map_err(|e| Error::Config(e.to_string()))?;
    let mut reader = BufReader::new(file);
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
            content.to_string()
        }
        "search_replace" | "propose_edit" => {
            old.as_deref()?;
            let edits = edit_list(args).ok()?;
            plan_edits(&path, &edits, ctx).ok()?.1
        }
        _ => return None,
    };
    Some(FileDiff::new(shown(&path, ctx), old.as_deref(), &new))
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
        let suffix = if ent.path().is_dir() { "/" } else { "" };
        names.insert(format!("{name}{suffix}"));
        if names.len() > 1_000 {
            names.pop_last();
            limited = true;
        }
    }
    // Nothing listed is said, not left blank: a model handed an empty
    // answer for a new project's folder took it for a listing that had
    // failed, and went looking another way.
    if names.is_empty() {
        return Ok(ToolOutput::ok(match hidden {
            0 => "(empty folder)".to_string(),
            1 => "(empty but for 1 hidden entry, whose name starts with `.`)".to_string(),
            n => format!("(empty but for {n} hidden entries, whose names start with `.`)"),
        }));
    }
    let mut out = names.into_iter().collect::<Vec<_>>().join("\n");
    if limited {
        out.push_str("\n… first 1000 names; narrow the directory or use glob");
    }
    Ok(ToolOutput::ok(out))
}

pub fn grep(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Config("grep: missing pattern".into()))?;
    let re = RegexBuilder::new(pattern)
        .case_insensitive(
            args.get("case_insensitive")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        )
        .build()
        .map_err(|e| Error::Config(e.to_string()))?;
    // Optional root and file filter. The root goes through the same
    // containment check as every other path argument.
    let root = match args.get("path").and_then(Value::as_str) {
        Some(p) if !p.is_empty() => crate::tools::policy::resolve(ctx, p)
            // The session's own saved outputs (#220), and nothing else
            // outside the project.
            .or_else(|| {
                crate::tools::policy::resolve_outside(ctx, p)
                    .filter(|r| crate::tools::policy::own_output(r, ctx))
            })
            .ok_or_else(|| Error::Config(format!("grep: {p} is outside the workspace")))?,
        _ => ctx.workspace.clone(),
    };
    let mut builder = ignore::WalkBuilder::new(&root);
    builder.hidden(false).git_ignore(true);
    if let Some(include) = args.get("include").and_then(Value::as_str) {
        let mut ov = ignore::overrides::OverrideBuilder::new(&root);
        ov.add(include)
            .map_err(|e| Error::Config(format!("grep include: {e}")))?;
        builder.overrides(ov.build().map_err(|e| Error::Config(e.to_string()))?);
    }
    let walker = builder.build();
    let mut out = String::new();
    let mut hits = 0;
    let mut skipped = 0usize;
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
        let mut reader = BufReader::new(file);
        let rel = path.strip_prefix(&ctx.workspace).unwrap_or(path);
        let mut number = 0u64;
        loop {
            let line = super::bounded::line(&mut reader, 64_000, &ctx.cancel)
                .map_err(|e| Error::Config(e.to_string()))?;
            let Some(line) = line else {
                break;
            };
            number += 1;
            if line.truncated {
                skipped += 1;
                continue;
            }
            let Ok(text) = line.text() else {
                break;
            };
            if re.is_match(&text) {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&format!("{}:{number}:{text}", rel.display()));
                hits += 1;
                if hits >= 200 || out.len() >= super::MAX_TOOL_OUTPUT_BYTES {
                    limited = true;
                    break;
                }
            }
        }
        if limited {
            break;
        }
    }
    if out.is_empty() {
        out.push_str("no matches");
    }
    if limited {
        out.push_str("\n… stopped at the match/output limit (at most 200 matches); narrow with path or include");
    }
    if skipped > 0 {
        out.push_str(&format!(
            "\n… skipped {skipped} lines over 64000 bytes; results may be incomplete"
        ));
    }
    Ok(ToolOutput::ok(out))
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

pub fn glob_files(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    let pattern = args
        .get("pattern")
        .or_else(|| args.get("glob"))
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Config("glob: missing pattern".into()))?;
    let full = ctx.workspace.join(pattern);
    let paths = glob::glob(&full.to_string_lossy()).map_err(|e| Error::Config(e.to_string()))?;
    let mut out = Vec::new();
    for p in paths.flatten() {
        if let Ok(rel) = p.strip_prefix(&ctx.workspace) {
            out.push(rel.display().to_string());
        }
        if out.len() >= 200 {
            break;
        }
    }
    out.sort();
    if out.is_empty() {
        return Ok(ToolOutput::ok(format!("(no file matches `{pattern}`)")));
    }
    Ok(ToolOutput::ok(out.join("\n")))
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
