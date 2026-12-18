//! The project's instruction files: `RYTER.md` and `AGENTS.md`.
//!
//! - **At the top of the project** both are read, `RYTER.md` first, then
//!   `AGENTS.md`, each under its own path, into the system prompt.
//! - **In a folder below it** (`pkg/a/AGENTS.md`) a file stays out of the
//!   system prompt, which keeps it the same from call to call (and the
//!   provider's cache with it). The first time in a session the model reads,
//!   lists or searches in that folder or below, the file's text comes with
//!   that tool's result, once ([`for_folder`]).
//! - **`@path` imports.** A word `@docs/style.md` in a file brings that file's
//!   text in after its line. The path is taken from the file's own folder,
//!   and only a file inside the project is read; a link anywhere on the way
//!   is refused, as are loops and imports more than [`MAX_DEPTH`] deep. A
//!   refused import leaves a one-line note where it would have gone. A word
//!   that names nothing there (`@types/node`, a person) is left as it is.
//!
//! The trust rules are as they were: these are read in a project that is
//! not trusted too, since they are instructions, not anything that runs.

use std::path::{Component, Path, PathBuf};

/// The names an instruction file has, in the order they are read.
pub const NAMES: [&str; 2] = ["RYTER.md", "AGENTS.md"];

/// The most one instruction file brings in, its imports counted.
pub const MAX_BYTES: usize = 48_000;

/// How many imports deep a file may go: an import's import is two.
pub const MAX_DEPTH: usize = 5;

/// How many entries the search for folders' own files looks at.
const MAX_ENTRIES: usize = 20_000;

/// A run of an instruction file's text, and the file it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// The file, relative to the project (`docs/style.md`).
    pub rel: String,
    /// The file that imported it; `None` for the file itself.
    pub by: Option<String>,
    /// The text, as it goes to the model.
    pub text: String,
}

/// An instruction file as read, its imports in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    /// The file, relative to the project (`RYTER.md`, `pkg/a/AGENTS.md`).
    pub rel: String,
    /// Its text and its imports' in order: together, what the model reads.
    pub pieces: Vec<Piece>,
}

impl Loaded {
    /// The whole text, imports in place.
    pub fn text(&self) -> String {
        self.pieces.iter().map(|p| p.text.as_str()).collect()
    }
}

/// The instruction files at the top of the project, in the order they are
/// read: `RYTER.md`, then `AGENTS.md`. A file that is missing, empty or a
/// link is left out.
pub fn project(root: &Path) -> Vec<Loaded> {
    NAMES.iter().filter_map(|n| load(root, n)).collect()
}

/// The file at `rel` with its imports in place; `None` when it is missing,
/// empty, a link, or can't be read.
pub fn load(root: &Path, rel: &str) -> Option<Loaded> {
    let text = crate::project_file::read(root, Path::new(rel), MAX_BYTES).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    let mut ex = Expand {
        root,
        budget: MAX_BYTES.saturating_sub(text.len()),
        stack: vec![rel.to_string()],
        seen: vec![rel.to_string()],
        out: Vec::new(),
    };
    ex.file(rel, None, &text);
    Some(Loaded {
        rel: rel.to_string(),
        pieces: ex.out,
    })
}

/// The project's instructions as they go into the system prompt; `None`
/// when it has none.
pub fn section(files: &[Loaded]) -> Option<Vec<(String, Option<String>, String)>> {
    if files.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    let mut head = String::from("\n## Project instructions\n");
    if files.len() > 1 {
        let names: Vec<String> = files.iter().map(|f| format!("`{}`", f.rel)).collect();
        head.push_str(&format!(
            "From {}, in that order. Where they differ, the first wins.\n",
            names.join(" and ")
        ));
    }
    for (i, f) in files.iter().enumerate() {
        let mut first = true;
        for p in &f.pieces {
            let mut text = String::new();
            if first {
                if i == 0 {
                    text.push_str(&head);
                }
                text.push_str(&format!("\n### From `{}`\n", f.rel));
                first = false;
            }
            text.push_str(&p.text);
            out.push((p.rel.clone(), p.by.clone(), text));
        }
        if let Some(last) = out.last_mut() {
            if !last.2.ends_with('\n') {
                last.2.push('\n');
            }
        }
    }
    Some(out)
}

/// A folder's own instruction files, as a tool's result brings them: a
/// line saying what they are, then the text.
pub fn for_tool_result(file: &Loaded) -> String {
    let folder = Path::new(&file.rel)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let mut s = format!(
        "\n\n[The instructions for `{folder}/`, from `{}`. They add to the project's \
         instructions, and win where they differ inside that folder. Shown once this \
         session.]\n",
        file.rel
    );
    s.push_str(&file.text());
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// The folders' own instruction files that apply in `dir` (relative to the
/// project, `""` for its top): one in `dir` or in a folder above it, below
/// the top. Outermost first; `RYTER.md` before `AGENTS.md` in a folder.
pub fn for_folder(root: &Path, dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut prefix = PathBuf::new();
    for part in Path::new(dir).components() {
        let Component::Normal(name) = part else {
            // `..`, a root, a prefix: not a folder in the project.
            if matches!(part, Component::CurDir) {
                continue;
            }
            return Vec::new();
        };
        if name
            .to_str()
            .is_none_or(|n| crate::map::SKIP_DIRS.contains(&n) || n == ".git")
        {
            return out;
        }
        prefix.push(name);
        for file in NAMES {
            let rel = prefix.join(file);
            let is_file = root
                .join(&rel)
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_file());
            if is_file {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out
}

/// Every folder's own instruction file in the project, below its top: what
/// `/context` names as waiting for a read there. The walk keeps out what
/// `.gitignore` names and the folders the map skips.
pub fn nested(root: &Path) -> Vec<String> {
    if !root.is_dir() {
        return Vec::new();
    }
    let mut walker = ignore::WalkBuilder::new(root);
    walker
        .hidden(true)
        .git_ignore(true)
        .git_exclude(true)
        .require_git(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(|e| {
            !(e.file_type().is_some_and(|t| t.is_dir())
                && e.file_name()
                    .to_str()
                    .is_some_and(|n| crate::map::SKIP_DIRS.contains(&n)))
        });
    let mut out = Vec::new();
    for (n, entry) in walker.build().flatten().enumerate() {
        if n >= MAX_ENTRIES {
            break;
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        if rel.components().count() < 2 {
            continue;
        }
        if rel
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| NAMES.contains(&n))
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    // Outermost first, then by name: the order a read brings them in.
    out.sort_by(|a, b| {
        let depth = |s: &str| s.matches('/').count();
        depth(a).cmp(&depth(b)).then(a.cmp(b))
    });
    out
}

/// A `/context` row's file, read for a screen to show: a project file
/// (the row's path is relative to the project) through the project's own
/// checks, so no link is followed; the user's own files (their rules,
/// their prompt) as they are. At most [`VIEW_BYTES`].
pub fn read_for_view(part: &crate::event::ContextPart) -> std::io::Result<String> {
    let file = Path::new(part.file.as_deref().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "this part is no file")
    })?);
    let rel = part
        .path
        .as_deref()
        .map(Path::new)
        .filter(|p| p.is_relative() && !p.starts_with("~") && file.ends_with(p));
    if let Some(rel) = rel {
        let root = file
            .ancestors()
            .nth(rel.components().count())
            .unwrap_or(Path::new("/"));
        if is_kept_from_imports(rel) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "it is a secret file, and secret files are not read",
            ));
        }
        return crate::project_file::read(root, rel, VIEW_BYTES);
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(file)?
        .take(VIEW_BYTES as u64)
        .read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Whether the project file `rel` is never brought into the prompt or a
/// viewer: a secret file, which every read tool refuses too, or anything in
/// `.git/` (its `config` can hold a token in a remote's address).
fn is_kept_from_imports(rel: &Path) -> bool {
    crate::tools::secret::is_secret(rel)
        || rel
            .components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
}

/// The most a viewer reads of a file.
pub const VIEW_BYTES: usize = 256 * 1024;

/// Why an `@path` was not brought in.
enum Refused {
    /// It names nothing there: not an import, and left as it is.
    NotAFile,
    /// Brought in it would not be, for this reason.
    Because(&'static str),
}

struct Expand<'a> {
    root: &'a Path,
    /// Bytes still to be had.
    budget: usize,
    /// The files being read, outermost first: an import of one is a loop.
    stack: Vec<String>,
    /// Every file brought in so far.
    seen: Vec<String>,
    out: Vec<Piece>,
}

impl Expand<'_> {
    /// `text`, the file `rel`'s, with each import brought in after the line
    /// that names it.
    fn file(&mut self, rel: &str, by: Option<&str>, text: &str) {
        let mut cur = String::new();
        let mut fence: Option<&str> = None;
        for line in text.split_inclusive('\n') {
            cur.push_str(line);
            // Nothing in a fenced block is an import, nor is its fence.
            let trimmed = line.trim_start();
            if let Some(mark) = ["```", "~~~"].into_iter().find(|m| trimmed.starts_with(m)) {
                fence = match fence {
                    None => Some(mark),
                    Some(open) if open == mark => None,
                    open => open,
                };
                continue;
            }
            if fence.is_some() {
                continue;
            }
            for word in imports_in(line) {
                if !cur.ends_with('\n') {
                    cur.push('\n');
                }
                match self.resolve(rel, &word) {
                    Err(Refused::NotAFile) => {}
                    Err(Refused::Because(why)) => {
                        cur.push_str(&format!("[@{word} was not imported: {why}.]\n"));
                    }
                    Ok(target) => {
                        if self.stack.contains(&target) {
                            cur.push_str(&format!(
                                "[@{word} was not imported: it imports a file that imports it.]\n"
                            ));
                        } else if self.seen.contains(&target) {
                            cur.push_str(&format!(
                                "[@{word} was not imported again: it is above.]\n"
                            ));
                        } else if self.stack.len() > MAX_DEPTH {
                            cur.push_str(&format!(
                                "[@{word} was not imported: imports go {MAX_DEPTH} deep at most.]\n"
                            ));
                        } else if self.budget == 0 {
                            cur.push_str(&format!(
                                "[@{word} was not imported: the instructions are at their size limit.]\n"
                            ));
                        } else {
                            match crate::project_file::read(
                                self.root,
                                Path::new(&target),
                                self.budget,
                            ) {
                                Err(_) => cur.push_str(&format!(
                                    "[@{word} was not imported: it can't be read.]\n"
                                )),
                                Ok(body) => {
                                    self.budget = self.budget.saturating_sub(body.len());
                                    cur.push_str(&format!("[`{target}`, imported here:]\n"));
                                    self.flush(rel, by, &mut cur);
                                    self.stack.push(target.clone());
                                    self.seen.push(target.clone());
                                    let mut body = body;
                                    if !body.ends_with('\n') {
                                        body.push('\n');
                                    }
                                    self.file(&target, Some(rel), &body);
                                    self.stack.pop();
                                    cur.push_str(&format!("[end of `{target}`]\n"));
                                }
                            }
                        }
                    }
                }
            }
        }
        self.flush(rel, by, &mut cur);
    }

    fn flush(&mut self, rel: &str, by: Option<&str>, cur: &mut String) {
        if cur.is_empty() {
            return;
        }
        self.out.push(Piece {
            rel: rel.to_string(),
            by: by.map(str::to_string),
            text: std::mem::take(cur),
        });
    }

    /// The project file `word` names from `rel`'s folder.
    fn resolve(&self, rel: &str, word: &str) -> Result<String, Refused> {
        const OUTSIDE: Refused = Refused::Because("only a file inside the project is imported");
        if word.starts_with('~') || word.contains('$') {
            return Err(OUTSIDE);
        }
        let named = Path::new(word);
        let joined: PathBuf = if named.is_absolute() {
            match named.strip_prefix(self.root) {
                Ok(inside) => inside.to_path_buf(),
                Err(_) => return Err(OUTSIDE),
            }
        } else {
            Path::new(rel).parent().unwrap_or(Path::new("")).join(named)
        };
        let mut parts: Vec<String> = Vec::new();
        for c in joined.components() {
            match c {
                Component::Normal(n) => parts.push(n.to_string_lossy().into_owned()),
                Component::CurDir => {}
                Component::ParentDir => {
                    if parts.pop().is_none() {
                        return Err(OUTSIDE);
                    }
                }
                Component::RootDir | Component::Prefix(_) => return Err(OUTSIDE),
            }
        }
        if parts.is_empty() {
            return Err(Refused::NotAFile);
        }
        // A link on the way is refused, however it is reached.
        let mut at = self.root.to_path_buf();
        for (i, part) in parts.iter().enumerate() {
            at.push(part);
            let Ok(meta) = at.symlink_metadata() else {
                return Err(Refused::NotAFile);
            };
            if meta.file_type().is_symlink() {
                return Err(Refused::Because("it is a link, and links are not followed"));
            }
            if i + 1 == parts.len() && !meta.is_file() {
                return Err(Refused::Because("it is not a file"));
            }
        }
        let target = parts.join("/");
        if is_kept_from_imports(Path::new(&target)) {
            return Err(Refused::Because(
                "it is a secret file, and secret files are not read",
            ));
        }
        Ok(target)
    }
}

/// The words in `line` that may be imports: `@` then a path with a `/` or a
/// `.` in it, at the start of a word and outside `code`.
fn imports_in(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_code = false;
    let mut prev: Option<char> = None;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            in_code = !in_code;
        } else if c == '@'
            && !in_code
            && prev.is_none_or(|p| p.is_whitespace() || matches!(p, '(' | '[' | '"' | '\''))
        {
            let mut end = i + 1;
            while end < chars.len() && !chars[end].is_whitespace() && chars[end] != '`' {
                end += 1;
            }
            let mut word: String = chars[i + 1..end].iter().collect();
            while word.ends_with(['.', ',', ';', ':', '!', '?', ')', ']', '"', '\'']) {
                word.pop();
            }
            if word.contains(['/', '.']) && !word.chars().all(|c| c == '.' || c == '/') {
                out.push(word);
            }
            prev = chars.get(end.saturating_sub(1)).copied();
            i = end;
            continue;
        }
        prev = Some(c);
        i += 1;
    }
    out
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn project() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn both_files_are_read_ryter_md_first_each_under_its_path() {
        let p = project();
        fs::write(p.path().join("AGENTS.md"), "from agents\n").unwrap();
        fs::write(p.path().join("RYTER.md"), "from ryter\n").unwrap();
        let files = super::project(p.path());
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(rels, ["RYTER.md", "AGENTS.md"]);
        let text: String = section(&files)
            .unwrap()
            .into_iter()
            .map(|(_, _, t)| t)
            .collect();
        let r = text.find("### From `RYTER.md`\nfrom ryter").unwrap();
        let a = text.find("### From `AGENTS.md`\nfrom agents").unwrap();
        assert!(r < a, "{text}");
        assert!(text.contains("the first wins"), "{text}");
        // One file: no order to say.
        fs::remove_file(p.path().join("RYTER.md")).unwrap();
        let one: String = section(&super::project(p.path()))
            .unwrap()
            .into_iter()
            .map(|(_, _, t)| t)
            .collect();
        assert!(!one.contains("first wins") && one.contains("### From `AGENTS.md`"));
    }

    #[test]
    fn an_import_comes_in_after_its_line_from_the_files_folder() {
        let p = project();
        fs::create_dir_all(p.path().join("docs/more")).unwrap();
        fs::write(
            p.path().join("RYTER.md"),
            "Style: see @docs/style.md.\nlast line\n",
        )
        .unwrap();
        fs::write(
            p.path().join("docs/style.md"),
            "tabs, not spaces\n@more/x.md\n",
        )
        .unwrap();
        fs::write(p.path().join("docs/more/x.md"), "deeper\n").unwrap();
        let f = load(p.path(), "RYTER.md").unwrap();
        let text = f.text();
        let style = text.find("tabs, not spaces").unwrap();
        let deeper = text.find("deeper").unwrap();
        let last = text.find("last line").unwrap();
        assert!(style < deeper && deeper < last, "{text}");
        assert!(text.contains("[`docs/style.md`, imported here:]"), "{text}");
        let rels: Vec<(&str, Option<&str>)> = f
            .pieces
            .iter()
            .map(|p| (p.rel.as_str(), p.by.as_deref()))
            .collect();
        assert!(
            rels.contains(&("docs/more/x.md", Some("docs/style.md"))),
            "{rels:?}"
        );
    }

    #[test]
    fn imports_outside_the_project_links_and_loops_are_refused_with_a_note() {
        let tmp = project();
        let root = tmp.path().join("p");
        fs::create_dir_all(&root).unwrap();
        fs::write(tmp.path().join("secret.md"), "FAKE_PRIVATE_SENTINEL").unwrap();
        symlink(tmp.path().join("secret.md"), root.join("linked.md")).unwrap();
        fs::create_dir(tmp.path().join("outdir")).unwrap();
        fs::write(tmp.path().join("outdir/s.md"), "FAKE_PRIVATE_SENTINEL").unwrap();
        symlink(tmp.path().join("outdir"), root.join("dir")).unwrap();
        fs::write(root.join("a.md"), "A @b.md\n").unwrap();
        fs::write(root.join("b.md"), "B @a.md\n").unwrap();
        let outside = tmp.path().join("secret.md");
        fs::write(
            root.join("RYTER.md"),
            format!(
                "@../secret.md\n@linked.md\n@dir/s.md\n@{}\n@~/x.md\n@a.md\n@types/node and me@x.org and `@a.md`\n",
                outside.display()
            ),
        )
        .unwrap();
        let text = load(&root, "RYTER.md").unwrap().text();
        assert!(!text.contains("FAKE_PRIVATE_SENTINEL"), "{text}");
        assert_eq!(
            text.matches("only a file inside the project is imported")
                .count(),
            3,
            "{text}"
        );
        assert_eq!(text.matches("links are not followed").count(), 2, "{text}");
        assert!(
            text.contains("A @b.md") && text.contains("B @a.md"),
            "{text}"
        );
        assert!(text.contains("it imports a file that imports it"), "{text}");
        // Not paths here: left alone, with no note.
        assert!(!text.contains("@types/node was not"), "{text}");
        assert!(!text.contains("me@x.org was"), "{text}");
        // In code, not an import: `a.md` once only, through the first.
        assert_eq!(
            text.matches("[`a.md`, imported here:]").count(),
            1,
            "{text}"
        );
    }

    #[test]
    fn a_secret_file_is_never_imported() {
        let p = project();
        let root = p.path();
        fs::create_dir_all(root.join("config")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("pkg")).unwrap();
        for f in [
            ".env",
            ".env.local",
            "config/credentials.json",
            "server.key",
            ".git/config",
        ] {
            fs::write(root.join(f), "FAKE_PRIVATE_SENTINEL").unwrap();
        }
        fs::write(root.join(".env.example"), "API_KEY=\n").unwrap();
        fs::write(
            root.join("RYTER.md"),
            "Settings: @.env\n@.env.local\n@config/credentials.json\n@server.key\n@.git/config\n@.env.example\n",
        )
        .unwrap();
        // Reached from a folder's file too, by a path that climbs.
        fs::write(root.join("pkg/AGENTS.md"), "@../.env\n").unwrap();
        let text = load(root, "RYTER.md").unwrap().text();
        assert!(!text.contains("FAKE_PRIVATE_SENTINEL"), "{text}");
        assert_eq!(text.matches("it is a secret file").count(), 5, "{text}");
        // What a project ships to name its variables holds no values.
        assert!(text.contains("[`.env.example`, imported here:]"), "{text}");
        let folder = load(root, "pkg/AGENTS.md").unwrap().text();
        assert!(!folder.contains("FAKE_PRIVATE_SENTINEL"), "{folder}");
        assert!(folder.contains("it is a secret file"), "{folder}");
        // Nor does a viewer open one, whatever a row names.
        let row = crate::event::ContextPart {
            name: "instructions".into(),
            path: Some(".env".into()),
            file: Some(root.join(".env").to_string_lossy().into_owned()),
            tokens: 1,
            note: None,
        };
        assert!(read_for_view(&row).is_err());
    }

    #[test]
    fn imports_stop_at_the_depth_cap() {
        let p = project();
        for i in 0..10 {
            fs::write(
                p.path().join(format!("f{i}.md")),
                format!("level {i}\n@f{}.md\n", i + 1),
            )
            .unwrap();
        }
        fs::write(p.path().join("RYTER.md"), "@f0.md\n").unwrap();
        let text = load(p.path(), "RYTER.md").unwrap().text();
        assert!(text.contains(&format!("level {}", MAX_DEPTH - 1)), "{text}");
        assert!(!text.contains(&format!("level {MAX_DEPTH}\n")), "{text}");
        assert!(text.contains("deep at most"), "{text}");
    }

    #[test]
    fn a_viewer_reads_a_project_file_without_following_links() {
        let tmp = project();
        let root = tmp.path().join("p");
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(tmp.path().join("secret"), "FAKE_PRIVATE_SENTINEL").unwrap();
        fs::write(root.join("pkg/AGENTS.md"), "folder rules").unwrap();
        symlink(tmp.path().join("secret"), root.join("RYTER.md")).unwrap();
        let row = |rel: &str| crate::event::ContextPart {
            name: "instructions".into(),
            path: Some(rel.into()),
            file: Some(root.join(rel).to_string_lossy().into_owned()),
            tokens: 1,
            note: None,
        };
        assert_eq!(
            read_for_view(&row("pkg/AGENTS.md")).unwrap(),
            "folder rules"
        );
        assert!(read_for_view(&row("RYTER.md")).is_err());
        // The user's own file, kept elsewhere, is read as it is.
        let rules = crate::event::ContextPart {
            path: Some("~/.ryter/RYTER.md".into()),
            file: Some(tmp.path().join("secret").to_string_lossy().into_owned()),
            ..row("x")
        };
        assert!(read_for_view(&rules).unwrap().contains("SENTINEL"));
        let none = crate::event::ContextPart {
            file: None,
            ..row("x")
        };
        assert!(read_for_view(&none).is_err());
    }

    #[test]
    fn a_folders_files_are_found_outermost_first() {
        let p = project();
        fs::create_dir_all(p.path().join("pkg/a/src")).unwrap();
        fs::create_dir_all(p.path().join("node_modules/x")).unwrap();
        fs::write(p.path().join("RYTER.md"), "top").unwrap();
        fs::write(p.path().join("pkg/AGENTS.md"), "pkg").unwrap();
        fs::write(p.path().join("pkg/a/AGENTS.md"), "a").unwrap();
        fs::write(p.path().join("pkg/a/RYTER.md"), "a ryter").unwrap();
        fs::write(p.path().join("node_modules/x/AGENTS.md"), "vendored").unwrap();
        assert_eq!(
            for_folder(p.path(), "pkg/a/src"),
            ["pkg/AGENTS.md", "pkg/a/RYTER.md", "pkg/a/AGENTS.md"]
        );
        assert!(
            for_folder(p.path(), "").is_empty(),
            "the top is the prompt's"
        );
        assert!(for_folder(p.path(), "node_modules/x").is_empty());
        assert!(for_folder(p.path(), "../x").is_empty());
        assert_eq!(
            nested(p.path()),
            ["pkg/AGENTS.md", "pkg/a/AGENTS.md", "pkg/a/RYTER.md"]
        );
    }
}
