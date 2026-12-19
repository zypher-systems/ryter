//! Output redaction (0.80.0, `[security] redact`, on unless the user turns
//! it off).
//!
//! Every tool result passes through a session's [`Redactor`] before the
//! transcript, `events.jsonl`, a spill file in `<session>/out/` or the
//! model sees it, and so does the live tail of a running command and an
//! export. A secret value becomes a placeholder, the same one for the same
//! value all session:
//!
//! - the value of a variable whose name says it is a secret (`API_KEY`,
//!   `GITHUB_TOKEN`, `DB_PASSWORD`, ...), from Ryter's own environment and
//!   from the project's `.env` files, as `«secret:NAME»`;
//! - a value of a well-known token shape (`sk-…`, `ghp_…`, `AKIA…`,
//!   `xox…-`, a JWT, a PEM private key, the password in
//!   `scheme://user:password@host`), and a `NAME=value` line whose name
//!   says secret, as `«secret:N»` or `«secret:NAME»`.
//!
//! A placeholder the model writes back is put back to the real value by
//! the file edits only: `write`, `search_replace` and `patch` (its edits
//! are `search_replace`s). A file edited through a placeholder keeps its
//! real value. Nothing else puts one back: a `bash` command, a web fetch
//! or an MCP call gets the placeholder as typed, so the model can't send
//! a value it was never shown anywhere by naming it. (`bash` refuses a
//! command holding one, which would only have written the placeholder
//! into a file: [`Redactor::placeholders_in`].)
//!
//! Redaction keeps values out of what is sent and stored. It is not a
//! sandbox: the gate decides what runs.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use regex::Regex;
use serde_json::Value;

/// How a placeholder starts: `«secret:NAME»`.
pub const OPEN: &str = "«secret:";
/// How it ends.
pub const CLOSE: &str = "»";

/// The shortest value of a secret-named variable that is masked: shorter
/// ones (`PORT`-like flags, `true`, `dev`) would mask common words.
const MIN_VALUE: usize = 8;

/// Folders not looked in for `.env` files.
const SKIP_DIRS: [&str; 10] = [
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "dist",
    "build",
    "vendor",
    ".ryter",
    "__pycache__",
];

/// How deep below the project's top `.env` files are looked for.
const DOTENV_DEPTH: usize = 3;

/// The most `.env` files read, and the most bytes of each.
const DOTENV_FILES: usize = 64;
const DOTENV_BYTES: u64 = 256 * 1024;

/// A session's masked values, and whether masking is on.
#[derive(Debug, Default)]
pub struct Redactor {
    on: bool,
    /// Every value known or found, to its placeholder.
    by_value: HashMap<String, String>,
    /// Every placeholder, to its value.
    by_placeholder: HashMap<String, String>,
    /// The known values, longest first, so a value inside another is
    /// masked as part of the longer one.
    order: Vec<String>,
    /// The number the next value found by its shape takes.
    next: usize,
    /// The model has been told what a placeholder is.
    told: bool,
}

/// What a pass over a text came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Masked {
    /// The text with each secret value replaced.
    pub text: String,
    /// How many distinct values were masked in it.
    pub values: usize,
}

impl Redactor {
    /// One that knows no values yet.
    pub fn new(on: bool) -> Self {
        Self {
            on,
            next: 1,
            ..Self::default()
        }
    }

    /// One for a project: knows Ryter's own environment's secret-named
    /// variables and the project's `.env` files' (read here, by Ryter;
    /// the gate still refuses the model's own reads of them).
    pub fn for_project(on: bool, root: &Path) -> Self {
        let mut r = Self::new(on);
        r.learn_env(std::env::vars());
        r.learn_dotenv_files(root);
        r
    }

    /// Whether masking is on.
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Turn masking on or off. What was masked stays known, so a
    /// placeholder already in the conversation still writes back.
    pub fn set_on(&mut self, on: bool) {
        self.on = on;
    }

    /// Learn each variable whose name says it is a secret.
    pub fn learn_env(&mut self, vars: impl IntoIterator<Item = (String, String)>) {
        for (name, value) in vars {
            if secret_name(&name) && worth_masking(&value) {
                self.add(&name, &value);
            }
        }
    }

    /// Learn a `.env` file's secret-named values.
    pub fn learn_dotenv(&mut self, text: &str) {
        let vars: Vec<(String, String)> = parse_dotenv(text);
        self.learn_env(vars);
    }

    /// Learn the `.env` files under `root`: its own and its folders' to a
    /// few levels down, leaving out dependency and build folders.
    pub fn learn_dotenv_files(&mut self, root: &Path) {
        let mut files = Vec::new();
        find_dotenv(root, root, 0, &mut files);
        files.sort();
        for f in files.into_iter().take(DOTENV_FILES) {
            let Ok(meta) = std::fs::metadata(&f) else {
                continue;
            };
            if !meta.is_file() || meta.len() > DOTENV_BYTES {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&f) {
                self.learn_dotenv(&text);
            }
        }
    }

    /// Know `value` under `name`; its placeholder. A value already known
    /// keeps the one it has; a name already taken by another value gets a
    /// number (`«secret:DB_PASSWORD_2»`).
    pub fn add(&mut self, name: &str, value: &str) -> String {
        if let Some(p) = self.by_value.get(value) {
            return p.clone();
        }
        let name: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let mut placeholder = format!("{OPEN}{name}{CLOSE}");
        let mut n = 2;
        while self.by_placeholder.contains_key(&placeholder) {
            placeholder = format!("{OPEN}{name}_{n}{CLOSE}");
            n += 1;
        }
        self.insert(value, placeholder.clone());
        placeholder
    }

    /// Know a value found by its shape, under the next number.
    fn add_found(&mut self, value: &str) -> String {
        if let Some(p) = self.by_value.get(value) {
            return p.clone();
        }
        let mut placeholder = format!("{OPEN}{}{CLOSE}", self.next);
        while self.by_placeholder.contains_key(&placeholder) {
            self.next += 1;
            placeholder = format!("{OPEN}{}{CLOSE}", self.next);
        }
        self.next += 1;
        self.insert(value, placeholder.clone());
        placeholder
    }

    fn insert(&mut self, value: &str, placeholder: String) {
        self.by_value.insert(value.to_string(), placeholder.clone());
        self.by_placeholder.insert(placeholder, value.to_string());
        let at = self.order.partition_point(|v| v.len() >= value.len());
        self.order.insert(at, value.to_string());
    }

    /// How many values are known.
    pub fn known(&self) -> usize {
        self.by_value.len()
    }

    /// `text` with every secret value in it masked, and how many distinct
    /// values that was. Off, `text` as it is.
    pub fn mask(&mut self, text: &str) -> Masked {
        let mut hit = HashSet::new();
        let text = self.mask_into(text, &mut hit);
        Masked {
            text,
            values: hit.len(),
        }
    }

    /// [`Self::mask`], adding each placeholder used to `hit`.
    fn mask_into(&mut self, text: &str, hit: &mut HashSet<String>) -> String {
        if !self.on || text.is_empty() {
            return text.to_string();
        }
        let mut s = self.replace_known(text, hit);
        let before = self.by_value.len();
        for shape in shapes() {
            s = self.replace_shape(&s, shape, hit);
        }
        // A value found by its shape may stand elsewhere in the text too,
        // where no shape caught it.
        if self.by_value.len() != before {
            s = self.replace_known(&s, hit);
        }
        s
    }

    fn replace_known(&self, text: &str, hit: &mut HashSet<String>) -> String {
        let mut s = text.to_string();
        for v in &self.order {
            if s.contains(v.as_str()) {
                let p = &self.by_value[v];
                s = s.replace(v.as_str(), p);
                hit.insert(p.clone());
            }
        }
        s
    }

    fn replace_shape(&mut self, text: &str, shape: &Shape, hit: &mut HashSet<String>) -> String {
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for caps in shape.re.captures_iter(text) {
            let Some(v) = caps.name("v") else { continue };
            let (mut start, mut end) = (v.start(), v.end());
            // A quoted value is what is inside the quotes.
            let raw = v.as_str();
            if raw.len() >= 2
                && (raw.starts_with('"') && raw.ends_with('"')
                    || raw.starts_with('\'') && raw.ends_with('\''))
            {
                start += 1;
                end -= 1;
            }
            let value = &text[start..end];
            if value.contains(OPEN) || !(shape.keep)(value) {
                continue;
            }
            let placeholder = match caps.name("name").map(|n| n.as_str()) {
                Some(name) if !secret_name(name) => continue,
                Some(name) => self.add(name, value),
                None => self.add_found(value),
            };
            out.push_str(&text[last..start]);
            out.push_str(&placeholder);
            last = end;
            hit.insert(placeholder);
        }
        if last == 0 {
            return text.to_string();
        }
        out.push_str(&text[last..]);
        out
    }

    /// Mask every string in a JSON value, its keys left as they are;
    /// how many distinct values that was.
    pub fn mask_json(&mut self, v: &mut Value) -> usize {
        let mut seen = HashSet::new();
        self.mask_json_into(v, &mut seen);
        seen.len()
    }

    fn mask_json_into(&mut self, v: &mut Value, seen: &mut HashSet<String>) {
        match v {
            Value::String(s) => *s = self.mask_into(s, seen),
            Value::Array(items) => {
                for item in items {
                    self.mask_json_into(item, seen);
                }
            }
            Value::Object(map) => {
                for (_, item) in map.iter_mut() {
                    self.mask_json_into(item, seen);
                }
            }
            _ => {}
        }
    }

    /// Mask a tool's result: its text, its whole text kept for the spill
    /// file, and an edit's diff. Adds how many distinct values that was
    /// to `out.masked`.
    pub fn mask_output(&mut self, out: &mut crate::tools::ToolOutput) {
        if !self.on {
            return;
        }
        let mut hit = HashSet::new();
        // The whole text first, where a value the cap cut in two is
        // whole; the model's copy is then cut again from the masked
        // whole, so no part of a value is left at either cut. Anything
        // Ryter added after the cut is masked on its own.
        if let Some(full) = out.full.take() {
            let before = crate::tools::cap_saying(&full, None, 0);
            let masked = self.mask_into(&full, &mut hit);
            out.text = match out.text.strip_prefix(&before) {
                Some(rest) => {
                    let rest = self.mask_into(rest, &mut hit);
                    format!("{}{rest}", crate::tools::cap_output(masked.clone()))
                }
                None => self.mask_into(&out.text, &mut hit),
            };
            // Masked short enough to need no cut, it is all in the text.
            out.full = (masked.len() > crate::tools::MAX_TOOL_OUTPUT_BYTES).then_some(masked);
        } else {
            out.text = self.mask_into(&out.text, &mut hit);
        }
        if let Some(diff) = out.diff.as_mut() {
            for line in diff.hunks.iter_mut().flat_map(|h| h.lines.iter_mut()) {
                line.text = self.mask_into(&line.text, &mut hit);
            }
        }
        out.masked += hit.len();
    }

    /// The note the model gets with the first result masked in a session:
    /// what a placeholder is and where one is put back. `None` once said.
    pub fn first_note(&mut self) -> Option<&'static str> {
        if self.told {
            return None;
        }
        self.told = true;
        Some(NOTE)
    }

    /// `text` with each placeholder put back to its value; `None` when
    /// nothing was. A placeholder that stands in `literal` (the file's
    /// text as it is) is text, not a masked value, and stays; so does a
    /// named one this session doesn't hold. `Err` names a numbered one it
    /// doesn't hold: a value found by its shape before the session was
    /// reopened, which would be written as typed.
    pub fn restore(&self, text: &str, literal: &str) -> Result<Option<String>, String> {
        if !text.contains(OPEN) {
            return Ok(None);
        }
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        let mut any = false;
        for m in placeholder_re().find_iter(text) {
            let p = m.as_str();
            if literal.contains(p) {
                continue;
            }
            let Some(value) = self.by_placeholder.get(p) else {
                let inner = &p[OPEN.len()..p.len() - CLOSE.len()];
                if inner.chars().all(|c| c.is_ascii_digit()) {
                    return Err(p.to_string());
                }
                continue;
            };
            out.push_str(&text[last..m.start()]);
            out.push_str(value);
            last = m.end();
            any = true;
        }
        if !any {
            return Ok(None);
        }
        out.push_str(&text[last..]);
        Ok(Some(out))
    }

    /// The placeholders this session holds that stand in `text`.
    pub fn placeholders_in(&self, text: &str) -> Vec<String> {
        if !text.contains(OPEN) {
            return Vec::new();
        }
        let mut out: Vec<String> = Vec::new();
        for m in placeholder_re().find_iter(text) {
            let p = m.as_str().to_string();
            if self.by_placeholder.contains_key(&p) && !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }
}

/// What the model is told with the first masked result.
pub const NOTE: &str = "\n\n[Ryter] Secret values in this result are masked as «secret:NAME» or \
«secret:N». Writing a placeholder with write, search_replace or patch puts the real value in \
the file. Nothing else puts it back: in a bash command, a web fetch or an MCP call it stays as \
typed, so use the variable that holds the value instead.";

/// Why an edit holding a placeholder this session doesn't know was not made.
pub fn unknown_placeholder(tool: &str, placeholder: &str) -> String {
    format!(
        "{tool}: {placeholder} is not a value masked in this session (it was masked before \
         the session was reopened), so it can't be put back. Nothing was written: read the \
         file again and edit what it holds now."
    )
}

/// Why a command holding a placeholder was not run.
pub fn placeholder_in_command(tool: &str, found: &[String]) -> String {
    format!(
        "{tool} not run: it holds {}, a masked value, and a placeholder is not put back in a \
         command; it would only be written as typed. Use the variable that holds the value \
         (`$NAME`), or change a file with write, search_replace or patch, which put it back.",
        found.join(", ")
    )
}

/// A session's redactor, shared by the tools and the agent.
#[derive(Debug, Clone, Default)]
pub struct Redact(Arc<Mutex<Redactor>>);

impl Redact {
    /// Share `r`.
    pub fn new(r: Redactor) -> Self {
        Self(Arc::new(Mutex::new(r)))
    }

    /// The redactor, a poisoned lock's included.
    pub fn lock(&self) -> MutexGuard<'_, Redactor> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Mask `text`: [`Redactor::mask`].
    pub fn mask(&self, text: &str) -> Masked {
        self.lock().mask(text)
    }

    /// Put placeholders back: [`Redactor::restore`].
    pub fn restore(&self, text: &str, literal: &str) -> Result<Option<String>, String> {
        self.lock().restore(text, literal)
    }

    /// Whether masking is on.
    pub fn is_on(&self) -> bool {
        self.lock().is_on()
    }
}

/// How much of a stream [`MaskingWriter`] masks at a time.
const STREAM_CHUNK: usize = 1 << 20;
/// How much it holds back past each piece it masks, so a value that the
/// end of a piece cuts through is masked whole with the next one.
const STREAM_OVERLAP: usize = 64 << 10;
/// The most it holds while one match runs on past every cut it could
/// make (a value longer than this is masked in parts, as it was read).
const STREAM_MAX: usize = 16 << 20;

/// A writer that masks what passes through it, as [`Redactor::mask`]
/// would the whole of it, without holding the whole in memory: the
/// whole of a command's output, spilled to disk while it ran, as it is
/// copied into the session's `out/` folder. It masks a piece at a time,
/// cut at a line's end where it can, and never cuts through anything a
/// secret's shape or a known value matches: a value split across two
/// pieces of what was written to it is still masked whole. Bytes that
/// are not UTF-8 pass as they are. Off, it masks nothing.
///
/// [`MaskingWriter::finish`] masks and writes what is still held.
pub struct MaskingWriter<'a, W: std::io::Write> {
    r: &'a mut Redactor,
    to: W,
    held: Vec<u8>,
    written: u64,
}

impl<'a, W: std::io::Write> MaskingWriter<'a, W> {
    /// Mask with `r` into `to`.
    pub fn new(r: &'a mut Redactor, to: W) -> Self {
        Self {
            r,
            to,
            held: Vec::new(),
            written: 0,
        }
    }

    /// Mask and write what is still held; the writer, and how many bytes
    /// were written to it in all.
    pub fn finish(mut self) -> std::io::Result<(W, u64)> {
        let rest = std::mem::take(&mut self.held);
        self.emit(&rest)?;
        Ok((self.to, self.written))
    }

    /// Mask `bytes` (nothing in them runs on past their end) and write
    /// them.
    fn emit(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if !self.r.on {
            self.to.write_all(bytes)?;
            self.written += bytes.len() as u64;
            return Ok(());
        }
        let mut hit = HashSet::new();
        for chunk in bytes.utf8_chunks() {
            let text = chunk.valid();
            if !text.is_empty() {
                let masked = self.r.mask_into(text, &mut hit);
                self.to.write_all(masked.as_bytes())?;
                self.written += masked.len() as u64;
            }
            self.to.write_all(chunk.invalid())?;
            self.written += chunk.invalid().len() as u64;
        }
        Ok(())
    }

    /// Mask and write the held bytes up to a cut that no match runs
    /// across, while more than a piece and its overlap are held.
    fn drain(&mut self) -> std::io::Result<()> {
        while self.held.len() >= STREAM_CHUNK + STREAM_OVERLAP {
            let cut = match self.safe_cut() {
                Some(cut) => cut,
                // One match runs across every cut: hold more, up to a
                // point.
                None if self.held.len() < STREAM_MAX => return Ok(()),
                None => self.held.len() - STREAM_OVERLAP,
            };
            let rest = self.held.split_off(cut);
            let piece = std::mem::replace(&mut self.held, rest);
            self.emit(&piece)?;
        }
        Ok(())
    }

    /// Where the held bytes can be cut: after the last line's end before
    /// the overlap (or at the overlap, on a character's start), moved back
    /// before any match that runs across it.
    fn safe_cut(&self) -> Option<usize> {
        let held = &self.held;
        let target = held.len() - STREAM_OVERLAP;
        let mut cut = match held[..target].iter().rposition(|&b| b == b'\n') {
            Some(i) => i + 1,
            None => target,
        };
        while cut > 0 && cut < held.len() && held[cut] & 0xC0 == 0x80 {
            cut -= 1;
        }
        let spans = self.spans();
        while let Some(start) = spans
            .iter()
            .filter(|&&(s, e)| s < cut && cut < e)
            .map(|&(s, _)| s)
            .min()
        {
            cut = start;
        }
        (cut > 0).then_some(cut)
    }

    /// Every stretch of the held bytes a secret's shape matches (the whole
    /// match, a `NAME=` with its value), or a known value stands in.
    fn spans(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut at = 0;
        for chunk in self.held.utf8_chunks() {
            let text = chunk.valid();
            for shape in shapes() {
                for m in shape.re.find_iter(text) {
                    out.push((at + m.start(), at + m.end()));
                }
            }
            for v in &self.r.order {
                for (i, _) in text.match_indices(v.as_str()) {
                    out.push((at + i, at + i + v.len()));
                }
            }
            at += text.len() + chunk.invalid().len();
        }
        out
    }
}

impl<W: std::io::Write> std::io::Write for MaskingWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if !self.r.on {
            self.to.write_all(buf)?;
            self.written += buf.len() as u64;
            return Ok(buf.len());
        }
        self.held.extend_from_slice(buf);
        self.drain()?;
        Ok(buf.len())
    }

    /// Flushes what was written on; what is held waits for
    /// [`MaskingWriter::finish`], which alone knows nothing follows it.
    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}

/// Whether a variable's name says it holds a secret: `API_KEY`,
/// `GITHUB_TOKEN`, `DB_PASSWORD`, `AWS_SECRET_ACCESS_KEY`. A name that
/// says where one is (`*_FILE`, `*_PATH`, `*_DIR`) is not, nor `PWD`.
pub fn secret_name(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    if up.is_empty() || matches!(up.as_str(), "PWD" | "OLDPWD") {
        return false;
    }
    let parts: Vec<&str> = up
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|p| !p.is_empty())
        .collect();
    if parts
        .last()
        .is_some_and(|l| matches!(*l, "FILE" | "PATH" | "DIR" | "SOCK" | "URL" | "HOST"))
        && !up.contains("DATABASE_URL")
    {
        return false;
    }
    let whole = [
        "SECRET",
        "TOKEN",
        "PASSWORD",
        "PASSWD",
        "PASSPHRASE",
        "APIKEY",
        "CREDENTIAL",
    ];
    if whole.iter().any(|w| up.contains(w)) {
        return true;
    }
    parts.iter().any(|p| {
        matches!(
            *p,
            "KEY" | "PASS" | "PWD" | "PAT" | "DSN" | "PRIVATE" | "COOKIE"
        )
    }) || up == "DATABASE_URL"
}

/// Whether a secret-named variable's value is one to mask: long enough
/// not to be a common word, and not a path or a yes/no.
fn worth_masking(value: &str) -> bool {
    let v = value.trim();
    if v.chars().count() < MIN_VALUE || v.contains(OPEN) {
        return false;
    }
    if v.starts_with('/') || v.starts_with("~/") || v.starts_with("./") {
        return false;
    }
    if v.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let lower = v.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "changeme" | "password" | "true" | "false" | "localhost" | "undefined" | "required"
    ) || lower.starts_with("${")
        || lower.starts_with("<")
    {
        return false;
    }
    // A word alone (`postgres`, `development`) would mask that word
    // everywhere; a value of two kinds of character, or a long one, is
    // not a word.
    let kinds = [
        v.chars().any(|c| c.is_ascii_lowercase()),
        v.chars().any(|c| c.is_ascii_uppercase()),
        v.chars().any(|c| c.is_ascii_digit()),
        v.chars().any(|c| !c.is_ascii_alphanumeric()),
    ]
    .iter()
    .filter(|k| **k)
    .count();
    kinds >= 2 || v.len() >= 16
}

/// `NAME=value` pairs of a `.env` file: `export` allowed, quotes taken
/// off, a comment after an unquoted value dropped.
pub fn parse_dotenv(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let value = value.trim();
        let value = match value.chars().next() {
            Some(q @ ('"' | '\'')) => match value[1..].find(q) {
                Some(end) => &value[1..=end],
                None => &value[1..],
            },
            _ => value.split(" #").next().unwrap_or(value).trim_end(),
        };
        out.push((name.to_string(), value.to_string()));
    }
    out
}

fn find_dotenv(root: &Path, dir: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if out.len() >= DOTENV_FILES {
            return;
        }
        let Ok(kind) = e.file_type() else { continue };
        let path = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if kind.is_dir() {
            if depth < DOTENV_DEPTH && !SKIP_DIRS.contains(&name.as_str()) {
                find_dotenv(root, &path, depth + 1, out);
            }
        } else if kind.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            if crate::tools::secret::is_dotenv(rel) {
                out.push(path);
            }
        }
    }
}

/// A well-known secret's shape. `v` is the value masked; `name`, when
/// the shape has one, names it.
struct Shape {
    re: Regex,
    keep: fn(&str) -> bool,
}

fn any(_: &str) -> bool {
    true
}

/// A key's body is letters and digits mixed, never a hyphenated phrase.
fn mixed(v: &str) -> bool {
    v.chars().filter(char::is_ascii_digit).count() >= 2
        && v.chars().any(|c| c.is_ascii_alphabetic())
}

/// A password in a URL that is not a stand-in for one (`pass`,
/// `${PASSWORD}`, `***`).
fn url_password(v: &str) -> bool {
    let lower = v.to_ascii_lowercase();
    !(v.starts_with('$')
        || v.starts_with('<')
        || v.starts_with('{')
        || v.starts_with('%')
        || v.chars().all(|c| c == '*' || c == 'x' || c == 'X')
        || matches!(
            lower.as_str(),
            "pass" | "password" | "secret" | "pwd" | "token"
        ))
}

/// A value assigned at a line's start that is worth masking and is not
/// a name in code. Such a value is masked wherever it stands for the rest
/// of the session, so a constant like `SORT_KEY=created_at` would mask
/// `created_at` in every later result.
fn assigned(v: &str) -> bool {
    let v = v.trim_matches(|c| c == '"' || c == '\'');
    worth_masking(v) && !identifier_like(v)
}

/// Whether `v` reads as a name in code rather than a secret: letters
/// joined by `_`, `-` or `.` and no digit (`account_id`, `user-profile`,
/// `createdAt`). A generated secret has digits in all but a rare case.
fn identifier_like(v: &str) -> bool {
    !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '-' | '.'))
}

fn shapes() -> &'static [Shape] {
    static SHAPES: OnceLock<Vec<Shape>> = OnceLock::new();
    SHAPES.get_or_init(|| {
        let shape = |re: &str, keep: fn(&str) -> bool| Shape {
            re: Regex::new(re).expect("redaction pattern"),
            keep,
        };
        vec![
            shape(
                r"(?P<v>-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----[A-Za-z0-9+/=:,\s\-]*?-----END (?:[A-Z0-9]+ )*PRIVATE KEY-----)",
                any,
            ),
            // `NAME=value` and `export NAME=value` at a line's start, as
            // `env`, `printenv` and a `.env` file print them, first: a
            // value of a known shape there is named by its variable. No
            // space around the `=`: `FOREIGN_KEY = "account_id"` is code.
            shape(
                r#"(?m)^[ \t]*(?:export[ \t]+)?(?P<name>[A-Za-z_][A-Za-z0-9_]*)=(?P<v>"[^"\n]*"|'[^'\n]*'|[^\s#]+)"#,
                assigned,
            ),
            // A key the output cap cut through: its start to the last
            // line of key, or its last lines to its end.
            shape(
                r"(?P<v>-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----(?:\r?\n[A-Za-z0-9+/=:, \-]*)+)",
                any,
            ),
            shape(
                r"(?P<v>(?:[A-Za-z0-9+/=]{16,}\r?\n)+[A-Za-z0-9+/=]*\r?\n?-----END (?:[A-Z0-9]+ )*PRIVATE KEY-----)",
                any,
            ),
            shape(
                r"\b(?P<v>sk-(?:ant-|proj-|or-v1-|live-)?[A-Za-z0-9_\-]{20,})",
                mixed,
            ),
            shape(r"\b(?P<v>gh[pousr]_[A-Za-z0-9]{30,})\b", any),
            shape(r"\b(?P<v>github_pat_[A-Za-z0-9_]{40,})", any),
            shape(r"\b(?P<v>glpat-[A-Za-z0-9_\-]{20,})", any),
            shape(r"\b(?P<v>(?:AKIA|ASIA)[0-9A-Z]{16})\b", any),
            shape(r"\b(?P<v>xox[abposr]-[A-Za-z0-9\-]{10,})", mixed),
            shape(r"\b(?P<v>AIza[0-9A-Za-z_\-]{35})", any),
            shape(r"\b(?P<v>[rs]k_live_[0-9A-Za-z]{20,})", any),
            shape(r"\b(?P<v>npm_[A-Za-z0-9]{36})\b", any),
            shape(r"\b(?P<v>hf_[A-Za-z0-9]{30,})\b", mixed),
            shape(
                r"\b(?P<v>eyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,})",
                any,
            ),
            shape(
                r"[A-Za-z][A-Za-z0-9+.\-]*://[^\s:/@]+:(?P<v>[^\s@/]+)@",
                url_password,
            ),
        ]
    })
}

fn placeholder_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"«secret:[A-Za-z0-9_]+»").expect("placeholder pattern"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
            .collect()
    }

    #[test]
    fn names_that_say_secret() {
        for n in [
            "API_KEY",
            "OPENAI_API_KEY",
            "GITHUB_TOKEN",
            "DB_PASSWORD",
            "AWS_SECRET_ACCESS_KEY",
            "MYSQL_PASS",
            "client_secret",
            "DATABASE_URL",
            "SENTRY_DSN",
        ] {
            assert!(secret_name(n), "{n}");
        }
        for n in [
            "PWD",
            "OLDPWD",
            "PATH",
            "HOME",
            "SSH_AUTH_SOCK",
            "KEYBOARD",
            "GNOME_KEYRING_CONTROL",
            "PASSWORD_STORE_DIR",
            "GOOGLE_APPLICATION_CREDENTIALS_FILE",
            "PORT",
            "AUTHOR",
            "SESSION_MANAGER",
        ] {
            assert!(!secret_name(n), "{n}");
        }
    }

    #[test]
    fn env_and_dotenv_values_mask_by_name() {
        let mut r = Redactor::new(true);
        r.learn_env(vars(&[
            ("GITHUB_TOKEN", "abcDEF123456789"),
            ("HOME", "/home/someone"),
            ("EDITOR", "vimvimvim1"),
        ]));
        r.learn_dotenv(
            "# local\nexport DB_PASSWORD=\"s3cr3t-Pa55\"\nPORT=3000\nNODE_ENV=development\n\
             STRIPE_KEY=sk_test_51abcdefXYZ # test key\n",
        );
        let m = r.mask("token abcDEF123456789, pw s3cr3t-Pa55, stripe sk_test_51abcdefXYZ, port 3000, vimvimvim1");
        assert_eq!(
            m.text,
            "token «secret:GITHUB_TOKEN», pw «secret:DB_PASSWORD», stripe «secret:STRIPE_KEY», port 3000, vimvimvim1"
        );
        assert_eq!(m.values, 3);
    }

    #[test]
    fn common_words_under_secret_names_are_not_masked() {
        let mut r = Redactor::new(true);
        r.learn_env(vars(&[
            ("POSTGRES_PASSWORD", "postgres"),
            ("API_KEY", "changeme"),
            ("SECRET_FLAG", "true"),
            ("TOKEN_TTL", "3600"),
            ("PRIVATE_DIR", "/var/lib/x"),
        ]));
        assert_eq!(r.known(), 0);
        let text = "postgres listens; changeme; true; 3600; /var/lib/x";
        assert_eq!(r.mask(text).text, text);
    }

    #[test]
    fn well_known_shapes_are_masked_and_numbered() {
        let mut r = Redactor::new(true);
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        let text = format!(
            "openai sk-proj-abc123DEF456ghi789JKL\n\
             gh ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n\
             aws AKIAIOSFODNN7EXAMPLE\n\
             slack xoxb-1234567890-abcdefghij\n\
             jwt {jwt}\n\
             db postgres://app:hunter2hunter@db:5432/app\n\
             again sk-proj-abc123DEF456ghi789JKL\n"
        );
        let m = r.mask(&text);
        assert_eq!(m.values, 6, "{}", m.text);
        assert!(m.text.contains("openai «secret:1»"), "{}", m.text);
        assert!(m.text.contains("again «secret:1»"), "{}", m.text);
        assert!(
            m.text.contains("postgres://app:«secret:6»@db"),
            "{}",
            m.text
        );
        assert!(!m.text.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(!m.text.contains(jwt));
        // The same value is the same placeholder in a later result.
        assert_eq!(r.mask("x AKIAIOSFODNN7EXAMPLE").text, "x «secret:3»");
    }

    #[test]
    fn a_pem_private_key_is_masked_whole_and_a_public_one_is_not() {
        let mut r = Redactor::new(true);
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\nAAAAbm9uZQ==\n-----END OPENSSH PRIVATE KEY-----";
        let public = "-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkqhkiG9w0B\n-----END PUBLIC KEY-----";
        let m = r.mask(&format!("{key}\n{public}\n"));
        assert_eq!(m.text, format!("«secret:1»\n{public}\n"));
    }

    #[test]
    fn a_private_key_cut_by_the_cap_is_masked_in_both_halves() {
        let mut r = Redactor::new(true);
        let head = "-----BEGIN RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEA1234567890abcdef\nQUJDREVGR0hJSktMTU5PUFFSU1RVVldY\n";
        let tail = "QUJDREVGR0hJSktMTU5PUFFSU1RVVldY\nZmVkY2JhOTg3NjU0MzIx\n-----END RSA PRIVATE KEY-----\n";
        let m = r.mask(&format!("{head}[... 4000 bytes cut ...]\n{tail}done\n"));
        assert!(!m.text.contains("MIIEpAIBAAKCAQEA"), "{}", m.text);
        assert!(!m.text.contains("ZmVkY2JhOTg3NjU0MzIx"), "{}", m.text);
        assert!(m.text.contains("[... 4000 bytes cut ...]"), "{}", m.text);
        assert!(m.text.ends_with("done\n"), "{}", m.text);
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        let mut r = Redactor::new(true);
        r.learn_env(vars(&[("API_KEY", "Zq9!x7Lm2#")]));
        let text = "fn main() {\n    let key = map.get(\"task-scheduler-default\");\n    \
                    let url = \"https://user:pass@example.com\";\n    // risk-free disk-usage-report-generator\n    \
                    println!(\"PASSWORD=${PASSWORD} TOKEN=<your token>\");\n    \
                    docker pull keycloak:21; git push origin x:main\n}\n\
                    NODE_ENV=production\nSECRET_KEY=changeme\n";
        let m = r.mask(text);
        assert_eq!(m.text, text);
        assert_eq!(m.values, 0);
    }

    #[test]
    fn assignment_lines_mask_by_name() {
        let mut r = Redactor::new(true);
        let m = r.mask(
            "PATH=/usr/bin\nOPENROUTER_API_KEY=k9Xq2Lr8Vt5Wn3\nLANG=C.UTF-8\nexport DB_PASS='Qq1Ww2Ee3'\n",
        );
        assert_eq!(
            m.text,
            "PATH=/usr/bin\nOPENROUTER_API_KEY=«secret:OPENROUTER_API_KEY»\nLANG=C.UTF-8\n\
             export DB_PASS='«secret:DB_PASS»'\n"
        );
        assert_eq!(m.values, 2);
        // The quotes are not the value: it is masked without them too.
        assert_eq!(r.mask("pw Qq1Ww2Ee3").text, "pw «secret:DB_PASS»");
    }

    #[test]
    fn constants_in_code_are_not_taken_for_secrets() {
        let mut r = Redactor::new(true);
        let code = "class Account:\n    FOREIGN_KEY = \"account_id\"\n\
                    CACHE_KEY=\"user_profile\"\nSORT_KEY=created_at\n\
                    TOKEN_TYPE=bearer_token\nPASSWORD_FIELD=passwordHash\n";
        let m = r.mask(code);
        assert_eq!(m.text, code);
        assert_eq!(m.values, 0);
        assert_eq!(r.known(), 0);
        // Nothing learned, so the same words stay in later results.
        let later = "def get_account_id(): return user_profile.created_at";
        assert_eq!(r.mask(later).text, later);
        // A real value at a line's start is still masked.
        let m = r.mask("SESSION_KEY=f3a9c1e07b5d42aa\n");
        assert_eq!(m.text, "SESSION_KEY=«secret:SESSION_KEY»\n");
    }

    #[test]
    fn a_named_value_cut_by_the_cap_leaves_no_part_in_the_text() {
        let secret = "Xq7pLm2Rt9Vw4Ks8Zn3Bc6Hd1Fg5Jy0QaWeRtYuIo";
        let mut r = Redactor::new(true);
        r.learn_env(vars(&[("DB_PASSWORD", secret)]));
        let keep = crate::tools::MAX_TOOL_OUTPUT_BYTES / 2;
        for at in [keep - 20, 40_000 - keep - 20] {
            // The value straddles the head's cut, then the tail's.
            let mut whole = "a".repeat(at);
            whole.push_str(secret);
            whole.push_str(&"b".repeat(40_000 - whole.len()));
            let mut out = crate::tools::ToolOutput::ok(whole);
            out.text.push_str("\n[Ryter] a note");
            r.mask_output(&mut out);
            for part in [&secret[..12], &secret[secret.len() - 12..]] {
                assert!(!out.text.contains(part), "{part} left at {at}");
            }
            assert!(out.text.ends_with("\n[Ryter] a note"));
            let full = out.full.as_deref().expect("still cut");
            assert!(full.contains("«secret:DB_PASSWORD»"));
            assert!(!full.contains(secret));
            assert_eq!(out.masked, 1);
        }
    }

    /// A stream masked as it is written, in pieces of any size, comes out
    /// as the whole masked at once would: a value the writer's own cut
    /// would fall in (a long line, no line's end near) is masked whole,
    /// and bytes that are not UTF-8 pass as they are.
    #[test]
    fn a_masked_stream_catches_a_value_across_its_cuts() {
        use std::io::Write;
        let token = format!("ghp_{}", "Ab3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dE3fG5");
        let known = "Xq7pLm2Rt9Vw4Ks8Zn3Bc6Hd1Fg5Jy0QaWeRtYuIo";
        // One line with no end, the values where the first cut is made
        // (a piece and its overlap held, the overlap kept back), and again
        // where a line's end is near.
        let first_cut = STREAM_CHUNK;
        let mut text = "a ".repeat(first_cut / 2 - 10).into_bytes();
        text.extend_from_slice(format!("{token} ").as_bytes());
        text.extend_from_slice(&[0xff, 0xfe, b' ']);
        text.extend_from_slice(" b".repeat(STREAM_CHUNK).as_bytes());
        text.extend_from_slice(b"\n");
        let near = text.len() + STREAM_CHUNK - 5;
        text.extend_from_slice("c".repeat(near - text.len()).as_bytes());
        text.extend_from_slice(format!("\ndb {known} end\n").as_bytes());
        text.extend_from_slice("d\n".repeat(STREAM_CHUNK).as_bytes());
        for piece in [1 << 13, 1 << 20, 7_777] {
            let mut r = Redactor::new(true);
            r.learn_env(vars(&[("DB_PASSWORD", known)]));
            let mut w = MaskingWriter::new(&mut r, Vec::new());
            for part in text.chunks(piece) {
                w.write_all(part).unwrap();
            }
            let (got, n) = w.finish().unwrap();
            assert_eq!(n, got.len() as u64);
            let lossy = String::from_utf8_lossy(&got);
            assert!(!lossy.contains(&token), "token left with pieces of {piece}");
            assert!(!lossy.contains(&known[..12]) && !lossy.contains(&known[known.len() - 12..]));
            assert!(lossy.contains("«secret:1» "), "{piece}");
            assert!(lossy.contains("\ndb «secret:DB_PASSWORD» end\n"), "{piece}");
            assert!(got.windows(2).any(|w| w == [0xff, 0xfe]), "bytes kept");
            let want = String::from_utf8_lossy(&text)
                .replace(&token, "«secret:1»")
                .replace(known, "«secret:DB_PASSWORD»");
            assert!(lossy == want, "not as the whole masked at once");
        }
        // Off, every byte as it was.
        let mut r = Redactor::new(false);
        let mut w = MaskingWriter::new(&mut r, Vec::new());
        w.write_all(&text).unwrap();
        assert_eq!(w.finish().unwrap().0, text);
    }

    #[test]
    fn off_masks_nothing_but_still_puts_back() {
        let mut r = Redactor::new(true);
        r.learn_env(vars(&[("API_KEY", "Zq9x7Lm2Kp")]));
        assert_eq!(r.mask("Zq9x7Lm2Kp").text, "«secret:API_KEY»");
        r.set_on(false);
        assert_eq!(r.mask("Zq9x7Lm2Kp").text, "Zq9x7Lm2Kp");
        assert_eq!(
            r.restore("k=«secret:API_KEY»", "").unwrap().as_deref(),
            Some("k=Zq9x7Lm2Kp")
        );
    }

    #[test]
    fn restore_puts_each_placeholder_back_and_names_an_unknown_one() {
        let mut r = Redactor::new(true);
        r.learn_env(vars(&[("API_KEY", "Zq9x7Lm2Kp"), ("DB_PASS", "Hh8Jj7Kk6")]));
        assert_eq!(r.restore("plain", "").unwrap(), None);
        assert_eq!(
            r.restore("a=«secret:API_KEY»\nb=«secret:DB_PASS»", "")
                .unwrap()
                .as_deref(),
            Some("a=Zq9x7Lm2Kp\nb=Hh8Jj7Kk6")
        );
        assert_eq!(
            r.restore("«secret:API_KEY» «secret:9»", ""),
            Err("«secret:9»".to_string())
        );
        // One the file holds as text is text; a named one nobody masked
        // is too.
        assert_eq!(
            r.restore(
                "«secret:API_KEY» «secret:9» «secret:OTHER»",
                "see «secret:9»"
            )
            .unwrap()
            .as_deref(),
            Some("Zq9x7Lm2Kp «secret:9» «secret:OTHER»")
        );
        assert_eq!(
            r.restore("«secret:API_KEY»", "docs: «secret:API_KEY»")
                .unwrap(),
            None
        );
        assert_eq!(
            r.placeholders_in("x «secret:API_KEY» «secret:9»"),
            vec!["«secret:API_KEY»"]
        );
    }

    #[test]
    fn the_same_name_with_another_value_gets_a_number() {
        let mut r = Redactor::new(true);
        r.learn_dotenv("DB_PASSWORD=Aa1Bb2Cc3\n");
        r.learn_dotenv("DB_PASSWORD=Dd4Ee5Ff6\n");
        let m = r.mask("Aa1Bb2Cc3 Dd4Ee5Ff6");
        assert_eq!(m.text, "«secret:DB_PASSWORD» «secret:DB_PASSWORD_2»");
    }

    #[test]
    fn dotenv_files_are_found_below_the_top_but_not_in_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".env"), "API_TOKEN=Top1Value2x\n").unwrap();
        std::fs::create_dir_all(root.join("api")).unwrap();
        std::fs::write(root.join("api/.env.local"), "DB_PASSWORD=Api3Value4y\n").unwrap();
        std::fs::write(root.join("api/.env.example"), "API_KEY=Example5Value6\n").unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::write(root.join("node_modules/x/.env"), "API_KEY=Dep7Value8zz\n").unwrap();
        let mut r = Redactor::new(true);
        r.learn_dotenv_files(root);
        let m = r.mask("Top1Value2x Api3Value4y Example5Value6 Dep7Value8zz");
        assert_eq!(
            m.text,
            "«secret:API_TOKEN» «secret:DB_PASSWORD» Example5Value6 Dep7Value8zz"
        );
    }

    #[test]
    fn json_strings_are_masked_in_place() {
        let mut r = Redactor::new(true);
        r.learn_env(vars(&[("API_KEY", "Zq9x7Lm2Kp")]));
        let mut v = serde_json::json!({"messages": [{"content": "key Zq9x7Lm2Kp"}, {"content": "AKIAIOSFODNN7EXAMPLE"}], "n": 1});
        assert_eq!(r.mask_json(&mut v), 2);
        assert_eq!(v["messages"][0]["content"], "key «secret:API_KEY»");
        assert_eq!(v["messages"][1]["content"], "«secret:1»");
    }
}
