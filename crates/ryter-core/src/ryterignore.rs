//! `.ryterignore`: files the user keeps out of what Ryter shows the model.
//!
//! A `.ryterignore` (gitignore syntax, at the project's top or in any
//! folder below it) narrows the project map, `grep`, `glob` and
//! `list_dir`, on top of `.gitignore`. `.aiderignore` and `.cursorignore`
//! are read the same way when `[ignore] others` is on, so a project set up
//! for another tool needs no second file.
//!
//! It is **not a security boundary**: `read_file` and `bash` still reach
//! every file, and a path named outright is still read. What keeps a file
//! from the model is the gate's secrets rule. Both screens say so wherever
//! the setting or its count is shown.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};

/// Ryter's own ignore file.
pub const RYTERIGNORE: &str = ".ryterignore";

/// Other tools' ignore files, read when `[ignore] others` is on.
pub const OTHERS: [&str; 2] = [".aiderignore", ".cursorignore"];

/// What both screens say beside the setting and the count.
pub const NOT_A_BOUNDARY: &str = "not a security boundary";

/// What the files do and don't do, in a line, for both screens.
pub const ABOUT: &str = "narrows the map, grep, glob and list_dir; not a security boundary: \
                         read_file and bash still reach every file";

/// The most entries [`ignored_count`] looks at: a count for a screen, not
/// an inventory.
const MAX_COUNTED: usize = 100_000;

/// How long a count is kept before the project is walked again, when its
/// top-level ignore files haven't changed.
const KEPT_FOR: Duration = Duration::from_secs(30);

/// Which ignore files are read, from `[ignore]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ignores {
    /// `.ryterignore`.
    pub ryterignore: bool,
    /// `.aiderignore` and `.cursorignore`.
    pub others: bool,
}

impl Default for Ignores {
    /// What a session reads unless the user says otherwise:
    /// `.ryterignore` alone.
    fn default() -> Self {
        Self::from_config(&crate::config::IgnoreConfig::default())
    }
}

impl Ignores {
    /// None at all.
    pub const NONE: Self = Self {
        ryterignore: false,
        others: false,
    };

    /// As `[ignore]` says.
    pub fn from_config(c: &crate::config::IgnoreConfig) -> Self {
        Self {
            ryterignore: c.ryterignore,
            others: c.others,
        }
    }

    /// The file names read, in order.
    pub fn names(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.ryterignore {
            out.push(RYTERIGNORE);
        }
        if self.others {
            out.extend(OTHERS);
        }
        out
    }

    /// Have `walker` read these files in every folder it walks, as it
    /// reads `.gitignore`.
    pub fn apply(self, walker: &mut ignore::WalkBuilder) {
        for name in self.names() {
            walker.add_custom_ignore_filename(name);
        }
    }

    /// A matcher for paths below `root`, for a listing that doesn't walk.
    pub fn matcher(self, root: &Path) -> Matcher {
        Matcher {
            root: root.to_path_buf(),
            names: self.names(),
            dirs: HashMap::new(),
        }
    }
}

/// Have `walker`, which starts at `start` in the project at `top`, read
/// only the project's own ignore files: never a `.gitignore` (or
/// `.ryterignore`) in a folder above the project, which the walker's
/// default (`parents`) reads even outside a git repository once
/// `require_git(false)` is set. The project is the git repository `top`
/// is in, when it is in one (Ryter run in a subfolder of a repository
/// still honours the repository's own `.gitignore` and
/// `.git/info/exclude` at its top), and `top` itself otherwise. The files
/// of the folders between the project's top and the walk's start are read
/// here ([`Above`]), from the top down, the nearest speaking first. `git`
/// says whether `.gitignore` and `.ignore` count (and `.git/info/exclude`
/// at the repository's top); `ignores` adds `.ryterignore` and the
/// others. The walker's own reading, from `start` down, is unchanged; a
/// pattern there that brings back what a file above it left out
/// (`!keep`) is the one case read differently, and leaves the path out.
///
/// This sets the walker's `filter_entry`: a caller with a filter of its
/// own uses [`Above`] in it instead.
pub fn project_only(
    walker: &mut ignore::WalkBuilder,
    top: &Path,
    start: &Path,
    git: bool,
    ignores: Ignores,
) {
    walker.parents(false);
    if let Some(above) = Above::new(top, start, git, ignores) {
        walker.filter_entry(move |e| {
            let is_dir = e.file_type().is_some_and(|t| t.is_dir());
            !above.ignored(e.path(), is_dir)
        });
    }
}

/// The project's own ignore files in the folders above a walk's start,
/// which a walker with `parents(false)` doesn't read ([`project_only`]).
#[derive(Debug)]
pub struct Above {
    /// Nearest first.
    read: Vec<Gitignore>,
}

impl Above {
    /// The files of the folders from the project's top (the git
    /// repository `top` is in, or `top`) down to `start`'s parent; `None`
    /// when there are none to read.
    pub fn new(top: &Path, start: &Path, git: bool, ignores: Ignores) -> Option<Self> {
        // As the walk names its paths.
        let canon = top.canonicalize().unwrap_or_else(|_| top.to_path_buf());
        let (base, _) = [top.to_path_buf(), canon]
            .into_iter()
            .find_map(|b| Some((b.clone(), start.strip_prefix(&b).ok()?.to_path_buf())))?;
        // The repository's top, when `top` is in one: its own files are
        // the project's, wherever in it Ryter was started.
        let base = base
            .ancestors()
            .find(|d| d.join(".git").exists())
            .map_or(base.clone(), Path::to_path_buf);
        let rel = start.strip_prefix(&base).ok()?;
        if rel.as_os_str().is_empty() {
            return None;
        }
        let mut names: Vec<&str> = Vec::new();
        if git {
            names.extend([".gitignore", ".ignore"]);
        }
        names.extend(ignores.names());
        let mut dirs = vec![base.clone()];
        let mut at = base.clone();
        let parts: Vec<_> = rel.components().collect();
        for part in &parts[..parts.len() - 1] {
            at.push(part);
            dirs.push(at.clone());
        }
        let mut read: Vec<Gitignore> = Vec::new();
        for (i, dir) in dirs.iter().enumerate() {
            let mut b = GitignoreBuilder::new(dir);
            let mut any = false;
            let mut files: Vec<PathBuf> = Vec::new();
            if git && i == 0 {
                files.push(dir.join(".git/info/exclude"));
            }
            files.extend(names.iter().map(|n| dir.join(n)));
            for file in files {
                if file.is_file() {
                    any = true;
                    let _ = b.add(file);
                }
            }
            if let Some(gi) = any.then(|| b.build().ok()).flatten() {
                read.push(gi);
            }
        }
        if read.is_empty() {
            return None;
        }
        read.reverse();
        Some(Self { read })
    }

    /// Whether these files leave `path` out.
    pub fn ignored(&self, path: &Path, is_dir: bool) -> bool {
        for gi in &self.read {
            match gi.matched(path, is_dir) {
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
                Match::None => {}
            }
        }
        false
    }
}

/// The ignore files of the folders from the project's top down to a path,
/// read once each.
#[derive(Debug)]
pub struct Matcher {
    root: PathBuf,
    names: Vec<&'static str>,
    dirs: HashMap<PathBuf, Option<Gitignore>>,
}

impl Matcher {
    /// Whether these files leave `path` out. A path outside the root, or
    /// the root itself, never is.
    pub fn ignored(&mut self, path: &Path, is_dir: bool) -> bool {
        if self.names.is_empty() || !path.starts_with(&self.root) || path == self.root {
            return false;
        }
        // The nearest folder's file speaks first, as `.gitignore` does: a
        // `!keep` below wins over a pattern above.
        let mut dir = path.parent();
        while let Some(d) = dir {
            if !d.starts_with(&self.root) {
                break;
            }
            if let Some(gi) = self.at(d) {
                match gi.matched(path, is_dir) {
                    Match::Ignore(_) => return true,
                    Match::Whitelist(_) => return false,
                    Match::None => {}
                }
            }
            if d == self.root {
                break;
            }
            dir = d.parent();
        }
        false
    }

    fn at(&mut self, dir: &Path) -> Option<&Gitignore> {
        let names = &self.names;
        self.dirs
            .entry(dir.to_path_buf())
            .or_insert_with(|| {
                let mut b = GitignoreBuilder::new(dir);
                let mut any = false;
                for name in names {
                    let file = dir.join(name);
                    if file.is_file() {
                        any = true;
                        let _ = b.add(file);
                    }
                }
                any.then(|| b.build().ok()).flatten()
            })
            .as_ref()
    }
}

/// How many paths in the project at `root` these files leave out, that
/// `.gitignore` doesn't already: a folder counts once, not its contents.
/// Counted from a walk of at most a hundred thousand entries, and kept
/// for half a minute while the top-level files are unchanged, so a screen
/// can ask after every turn.
pub fn ignored_count(root: &Path, ignores: Ignores) -> usize {
    if ignores.names().is_empty() || !root.is_dir() {
        return 0;
    }
    type Stamp = Vec<Option<(u64, Option<SystemTime>)>>;
    type Kept = HashMap<(PathBuf, Ignores), (Instant, Stamp, usize)>;
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    let stamp: Stamp = ignores
        .names()
        .iter()
        .map(|n| {
            std::fs::metadata(root.join(n))
                .ok()
                .map(|m| (m.len(), m.modified().ok()))
        })
        .collect();
    let key = (root.to_path_buf(), ignores);
    let kept = KEPT.get_or_init(Default::default);
    if let Some((at, was, n)) = kept
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
    {
        if at.elapsed() < KEPT_FOR && *was == stamp {
            return *n;
        }
    }
    let n = count(root, ignores);
    kept.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, (Instant::now(), stamp, n));
    n
}

/// [`ignored_count`] without the keeping.
fn count(root: &Path, ignores: Ignores) -> usize {
    let matcher = Arc::new(Mutex::new(ignores.matcher(root)));
    let left_out = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut walker = ignore::WalkBuilder::new(root);
    {
        let matcher = Arc::clone(&matcher);
        let left_out = Arc::clone(&left_out);
        walker
            .hidden(false)
            .git_ignore(true)
            .git_exclude(true)
            .require_git(false)
            .filter_entry(move |e| {
                if e.file_name() == ".git" {
                    return false;
                }
                let is_dir = e.file_type().is_some_and(|t| t.is_dir());
                let out = matcher
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .ignored(e.path(), is_dir);
                if out {
                    left_out.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                !out
            });
    }
    for (n, _) in walker.build().flatten().enumerate() {
        if n >= MAX_COUNTED {
            break;
        }
    }
    left_out.load(std::sync::atomic::Ordering::Relaxed)
}

/// The line `/context` and the window's Context sheet show: how many paths
/// the files leave out, which files those are, and that they are not a
/// security boundary.
pub fn context_line(root: &Path, ignores: Ignores) -> String {
    let names = ignores.names();
    if names.is_empty() {
        return format!("ignore files off ({RYTERIGNORE} not read)");
    }
    let n = ignored_count(root, ignores);
    format!(
        "{n} path{} ignored by {} · {NOT_A_BOUNDARY}",
        if n == 1 { "" } else { "s" },
        names.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn project() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        fs::create_dir_all(p.join("src")).unwrap();
        fs::create_dir_all(p.join("data/raw")).unwrap();
        fs::create_dir_all(p.join("target")).unwrap();
        fs::write(p.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(p.join("src/secret_sauce.rs"), "fn sauce() {}\n").unwrap();
        fs::write(p.join("data/raw/a.csv"), "1\n").unwrap();
        fs::write(p.join("data/keep.csv"), "1\n").unwrap();
        fs::write(p.join("target/out.rs"), "fn out() {}\n").unwrap();
        fs::write(p.join("notes.aider"), "x\n").unwrap();
        fs::write(p.join(".gitignore"), "target/\n").unwrap();
        fs::write(
            p.join(".ryterignore"),
            "data/\n!data/keep.csv\nsrc/secret_sauce.rs\ntarget/\n",
        )
        .unwrap();
        fs::write(p.join(".aiderignore"), "notes.aider\n").unwrap();
        d
    }

    #[test]
    fn the_matcher_reads_each_folders_file() {
        let d = project();
        let root = d.path();
        let mut m = Ignores::default().matcher(root);
        assert!(m.ignored(&root.join("data"), true));
        assert!(m.ignored(&root.join("src/secret_sauce.rs"), false));
        assert!(!m.ignored(&root.join("src/main.rs"), false));
        assert!(!m.ignored(&root.join("notes.aider"), false), "others off");
        assert!(!m.ignored(root, true));
        let mut all = Ignores {
            ryterignore: true,
            others: true,
        }
        .matcher(root);
        assert!(all.ignored(&root.join("notes.aider"), false));
        let mut none = Ignores::NONE.matcher(root);
        assert!(!none.ignored(&root.join("data"), true));
        // A folder's own file below the top.
        fs::write(root.join("src/.ryterignore"), "main.rs\n").unwrap();
        let mut m = Ignores::default().matcher(root);
        assert!(m.ignored(&root.join("src/main.rs"), false));
    }

    /// The count is what these files leave out and `.gitignore` doesn't:
    /// `data/` and the one source file, not `target/`, which both name.
    #[test]
    fn the_count_leaves_out_what_gitignore_already_does() {
        let d = project();
        let root = d.path();
        assert_eq!(count(root, Ignores::default()), 2);
        assert_eq!(
            count(
                root,
                Ignores {
                    ryterignore: true,
                    others: true
                }
            ),
            3
        );
        assert_eq!(count(root, Ignores::NONE), 0);
        assert_eq!(
            context_line(root, Ignores::default()),
            "2 paths ignored by .ryterignore · not a security boundary"
        );
        assert!(context_line(root, Ignores::NONE).starts_with("ignore files off"));
    }

    /// A changed top-level file is counted again at once.
    #[test]
    fn a_changed_file_is_counted_again() {
        let d = project();
        let root = d.path();
        assert_eq!(ignored_count(root, Ignores::default()), 2);
        // A different length is a different file, even within the same
        // tick of a coarse filesystem's clock.
        fs::write(root.join(".ryterignore"), "data/\n").unwrap();
        assert_eq!(ignored_count(root, Ignores::default()), 1);
    }
}
