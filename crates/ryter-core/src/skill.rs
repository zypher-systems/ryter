//! Skills (`SKILL.md`) and user slash commands (`commands/*.md`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// One `SKILL.md` (or `skills/<name>.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    /// Slash name (`/review`).
    pub name: String,
    /// One-line help.
    pub description: String,
    /// When true, offered in the slash palette.
    pub user_invocable: bool,
    /// When true, listed for the model, which loads it with `load_skill`
    /// when a task needs it (`model-invocable: false` keeps it slash-only).
    pub model_invocable: bool,
    /// Body injected as the user turn.
    pub body: String,
    /// File it was loaded from.
    pub source: PathBuf,
}

/// Skills that ship with Ryter. A user or project skill of the same name
/// replaces one.
const BUNDLED: &[(&str, &str)] = &[
    ("canvas", include_str!("../skills/canvas/SKILL.md")),
    ("rules", include_str!("../skills/rules/SKILL.md")),
];

/// The skills Ryter ships with.
pub fn bundled_skills() -> Vec<Skill> {
    BUNDLED
        .iter()
        .filter_map(|(name, text)| {
            parse_skill_text(
                text,
                name,
                PathBuf::from(format!("(built in)/{name}/SKILL.md")),
            )
        })
        .collect()
}

impl Skill {
    /// What `load_skill` hands the model: the instructions, and the files
    /// in the skill's folder, which it reads with `load_skill` and `file`.
    /// Naming the folder was no use: the sandbox and the secrets rule keep
    /// `~/.ryter` out of `read`.
    pub fn load_text(&self) -> String {
        let mut s = format!(
            "# Skill: {}

{}
",
            self.name,
            self.body.trim()
        );
        let files = self.files();
        if !files.is_empty() {
            s.push_str(&format!(
                "\nThis skill's own files: {}. Read one with load_skill, giving its name and \
                 `file`.\n",
                files.join(", ")
            ));
        }
        s
    }

    /// The folder of a `<name>/SKILL.md` skill. A flat `<name>.md` skill and
    /// a built-in one have none.
    fn folder(&self) -> Option<&Path> {
        if self.source.file_name().is_some_and(|n| n == "SKILL.md") {
            self.source.parent().filter(|d| d.is_dir())
        } else {
            None
        }
    }

    /// Files in the skill's folder besides `SKILL.md`, by relative path.
    /// Hidden entries and links are left out; the list stops at 50.
    pub fn files(&self) -> Vec<String> {
        fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
            let Ok(rd) = fs::read_dir(dir) else { return };
            let mut ents: Vec<_> = rd.flatten().collect();
            ents.sort_by_key(|e| e.file_name());
            for ent in ents {
                if out.len() >= 50 || ent.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                let Ok(kind) = ent.file_type() else { continue };
                let path = ent.path();
                if kind.is_dir() && depth < 3 {
                    walk(root, &path, depth + 1, out);
                } else if kind.is_file() && !(depth == 0 && ent.file_name() == "SKILL.md") {
                    if let Ok(rel) = path.strip_prefix(root) {
                        out.push(rel.to_string_lossy().into_owned());
                    }
                }
            }
        }
        let mut out = Vec::new();
        if let Some(dir) = self.folder() {
            walk(dir, dir, 0, &mut out);
        }
        out
    }

    /// The text of `rel`, a file inside the skill's folder. Nothing outside
    /// it: no absolute paths, no `..`, and no link that leads out. Nothing
    /// hidden either, which [`Skill::files`] doesn't list.
    pub fn read_file(&self, rel: &str) -> std::result::Result<String, String> {
        const MAX: u64 = 256 * 1024;
        let Some(dir) = self.folder() else {
            return Err(format!("the {} skill has no files of its own", self.name));
        };
        let rel_path = Path::new(rel);
        if rel.is_empty()
            || !rel_path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(n) if !n.to_string_lossy().starts_with('.')))
        {
            return Err(format!(
                "{rel:?} is not a file of the {} skill; give a name from its list",
                self.name
            ));
        }
        let (Ok(root), Ok(path)) = (fs::canonicalize(dir), fs::canonicalize(dir.join(rel_path)))
        else {
            return Err(format!("the {} skill has no file {rel:?}", self.name));
        };
        if !path.starts_with(&root) || !path.is_file() {
            return Err(format!("the {} skill has no file {rel:?}", self.name));
        }
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if size > MAX {
            return Err(format!(
                "{rel} is {} KB; the most load_skill reads is 256 KB",
                size / 1024
            ));
        }
        fs::read_to_string(&path).map_err(|e| format!("{rel}: {e}"))
    }

    /// Prompt sent to the model when the skill is invoked.
    pub fn expand(&self, args: &str) -> String {
        let mut s = format!("# Skill: {}\n\n{}", self.name, self.body.trim());
        if !args.trim().is_empty() {
            s.push_str("\n\nArguments: ");
            s.push_str(args.trim());
        }
        s
    }
}

/// One `~/.ryter/commands/<name>.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserCommand {
    /// Slash name.
    pub name: String,
    /// Optional first-heading help.
    pub description: String,
    /// Template; `$ARGUMENTS` is replaced.
    pub body: String,
    /// File it was loaded from.
    pub source: PathBuf,
}

impl UserCommand {
    /// Expand `$ARGUMENTS` (or append args when the placeholder is absent).
    pub fn expand(&self, args: &str) -> String {
        let args = args.trim();
        if self.body.contains("$ARGUMENTS") {
            self.body.replace("$ARGUMENTS", args)
        } else if args.is_empty() {
            self.body.clone()
        } else {
            format!("{}\n\n{args}", self.body.trim_end())
        }
    }
}

/// Skills + user commands. Project (trusted) wins over `~/.ryter`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlashCatalog {
    /// Loaded skills, name-sorted.
    pub skills: Vec<Skill>,
    /// Loaded user commands, name-sorted.
    pub commands: Vec<UserCommand>,
}

impl SlashCatalog {
    /// Names that belong in the slash palette (user-invocable skills + commands).
    pub fn names(&self) -> Vec<String> {
        let mut n: Vec<String> = self
            .skills
            .iter()
            .filter(|s| s.user_invocable)
            .map(|s| s.name.clone())
            .collect();
        for c in &self.commands {
            if !n.iter().any(|x| x == &c.name) {
                n.push(c.name.clone());
            }
        }
        n
    }

    /// Expand a skill or user command. Skills win on a name clash.
    pub fn expand(&self, name: &str, args: &str) -> Option<String> {
        let l = name.to_ascii_lowercase();
        if let Some(s) = self.skills.iter().find(|s| s.user_invocable && s.name == l) {
            return Some(s.expand(args));
        }
        self.commands
            .iter()
            .find(|c| c.name == l)
            .map(|c| c.expand(args))
    }

    /// Skills the model may load, name-sorted.
    pub fn for_model(&self) -> Vec<&Skill> {
        self.skills.iter().filter(|s| s.model_invocable).collect()
    }

    /// The skill `name` if the model may load it.
    pub fn model_skill(&self, name: &str) -> Option<&Skill> {
        let l = name.trim().trim_start_matches('/').to_ascii_lowercase();
        self.skills
            .iter()
            .find(|s| s.model_invocable && s.name == l)
    }

    /// Text for `/skills`.
    pub fn list_text(&self) -> String {
        if self.skills.is_empty() && self.commands.is_empty() {
            return "no skills or user commands (add ~/.ryter/skills/<name>/SKILL.md or ~/.ryter/commands/<name>.md)".into();
        }
        let mut s = String::new();
        if !self.skills.is_empty() {
            s.push_str("skills:\n");
            for sk in &self.skills {
                let flag = if sk.user_invocable {
                    ""
                } else {
                    "  (not slash)"
                };
                s.push_str("  /");
                s.push_str(&sk.name);
                if !sk.description.is_empty() {
                    s.push_str("  ");
                    s.push_str(&sk.description);
                }
                s.push_str(flag);
                s.push('\n');
            }
        }
        if !self.commands.is_empty() {
            s.push_str("commands:\n");
            for c in &self.commands {
                s.push_str("  /");
                s.push_str(&c.name);
                if !c.description.is_empty() {
                    s.push_str("  ");
                    s.push_str(&c.description);
                }
                s.push('\n');
            }
        }
        s
    }
}

/// Load user then trusted project overlays.
pub fn load_catalog(home: &Path, project_root: Option<&Path>, trusted: bool) -> SlashCatalog {
    load_catalog_with(home, project_root, trusted, true)
}

/// Claude Code's skills folder beside Ryter's home: `~/.claude/skills`
/// when Ryter's home is `~/.ryter`.
fn claude_skills(home: &Path) -> Option<PathBuf> {
    if home.file_name()? != ".ryter" {
        return None;
    }
    Some(home.parent()?.join(".claude").join("skills"))
}

/// Load the skills and commands. With `claude` on, Claude Code's skill
/// folders are read too (#121): `~/.claude/skills` beside Ryter's home,
/// and a trusted project's `.claude/skills`. Later wins on a name, and
/// Ryter's own folder comes after Claude Code's at each level: built in,
/// `~/.claude/skills`, `~/.ryter/skills`, the project's `.claude/skills`,
/// the project's `.ryter/skills`. A skill reached twice through a link is
/// one skill.
pub fn load_catalog_with(
    home: &Path,
    project_root: Option<&Path>,
    trusted: bool,
    claude: bool,
) -> SlashCatalog {
    let mut skills: BTreeMap<String, Skill> = BTreeMap::new();
    let mut commands: BTreeMap<String, UserCommand> = BTreeMap::new();
    for s in bundled_skills() {
        skills.insert(s.name.clone(), s);
    }
    if claude {
        if let Some(dir) = claude_skills(home) {
            load_skills_dir(&dir, &mut skills);
        }
    }
    load_skills_dir(&home.join("skills"), &mut skills);
    load_commands_dir(&home.join("commands"), &mut commands);
    if trusted {
        if let Some(root) = project_root {
            if claude {
                load_skills_dir(&root.join(".claude").join("skills"), &mut skills);
            }
            let base = root.join(".ryter");
            load_skills_dir(&base.join("skills"), &mut skills);
            load_commands_dir(&base.join("commands"), &mut commands);
        }
    }
    SlashCatalog {
        skills: skills.into_values().collect(),
        commands: commands.into_values().collect(),
    }
}

/// Write `~/.ryter/skills/<name>/SKILL.md` (user-invocable stub).
pub fn write_skill(home: &Path, name: &str, description: &str) -> Result<PathBuf> {
    let name = name.trim().to_ascii_lowercase();
    if !valid_name(&name) {
        return Err(Error::Config(
            "skill name must start with a letter (a-z, 0-9, -, _)".into(),
        ));
    }
    let dir = home.join("skills").join(&name);
    fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
    let path = dir.join("SKILL.md");
    if path.is_file() {
        return Err(Error::Config(format!("skill {name} already exists")));
    }
    let desc = description.trim();
    let body = format!(
        "---\nname: {name}\ndescription: {desc}\nuser-invocable: true\n---\n\nDescribe what Ryter should do.\n"
    );
    fs::write(&path, body).map_err(|e| Error::Io(e.to_string()))?;
    Ok(path)
}

/// Write `~/.ryter/commands/<name>.md` with `$ARGUMENTS`.
pub fn write_command(home: &Path, name: &str, description: &str) -> Result<PathBuf> {
    let name = name.trim().to_ascii_lowercase();
    if !valid_name(&name) {
        return Err(Error::Config(
            "command name must start with a letter (a-z, 0-9, -, _)".into(),
        ));
    }
    let dir = home.join("commands");
    fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
    let path = dir.join(format!("{name}.md"));
    if path.is_file() {
        return Err(Error::Config(format!("command {name} already exists")));
    }
    let desc = description.trim();
    let body = format!("---\nname: {name}\ndescription: {desc}\n---\n\n$ARGUMENTS\n");
    fs::write(&path, body).map_err(|e| Error::Io(e.to_string()))?;
    Ok(path)
}

/// Delete a user skill or command file. Refuses paths outside `home/skills` or `home/commands`.
pub fn remove_catalog_entry(home: &Path, source: &Path) -> Result<()> {
    let home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let src = fs::canonicalize(source).map_err(|e| Error::Io(e.to_string()))?;
    let skills = home.join("skills");
    let commands = home.join("commands");
    if !src.starts_with(&skills) && !src.starts_with(&commands) {
        return Err(Error::Config(
            "refusing to delete a project overlay skill".into(),
        ));
    }
    fs::remove_file(&src).map_err(|e| Error::Io(e.to_string()))?;
    if src.file_name().is_some_and(|n| n == "SKILL.md") {
        if let Some(parent) = src.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
    Ok(())
}

fn load_skills_dir(dir: &Path, into: &mut BTreeMap<String, Skill>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(fs::DirEntry::file_name);
    for ent in ents {
        let path = ent.path();
        let found = if path.is_dir() {
            let skill = path.join("SKILL.md");
            let fallback = ent.file_name().to_string_lossy().into_owned();
            skill
                .is_file()
                .then(|| parse_skill(&skill, &fallback))
                .flatten()
        } else if path.extension().and_then(|e| e.to_str()) == Some("md") {
            let fallback = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            parse_skill(&path, &fallback)
        } else {
            None
        };
        let Some(s) = found else { continue };
        // The same file under another name (a link in one folder to a
        // skill in another) is the skill already loaded: one copy, the
        // later folder's.
        let real = fs::canonicalize(&s.source).ok();
        if real.is_some() {
            into.retain(|name, kept| {
                *name == s.name || fs::canonicalize(&kept.source).ok() != real
            });
        }
        into.insert(s.name.clone(), s);
    }
}

fn load_commands_dir(dir: &Path, into: &mut BTreeMap<String, UserCommand>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        let path = ent.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let fallback = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(c) = parse_command(&path, &fallback) {
            into.insert(c.name.clone(), c);
        }
    }
}

fn parse_skill(path: &Path, fallback: &str) -> Option<Skill> {
    let text = fs::read_to_string(path).ok()?;
    parse_skill_text(&text, fallback, path.to_path_buf())
}

fn parse_skill_text(text: &str, fallback: &str, source: PathBuf) -> Option<Skill> {
    let (fm, body) = split_frontmatter(text);
    let raw_name = fm
        .get("name")
        .cloned()
        .unwrap_or_else(|| fallback.to_string());
    let name = raw_name.trim().to_ascii_lowercase();
    if !valid_name(&name) {
        return None;
    }
    let description = fm.get("description").cloned().unwrap_or_default();
    let user_invocable = fm
        .get("user-invocable")
        .or_else(|| fm.get("user_invocable"))
        .map(|s| parse_bool(s))
        .unwrap_or(true);
    // Claude Code's skills mark a skill for the user alone with
    // `disable-model-invocation: true`.
    let model_invocable = fm
        .get("model-invocable")
        .or_else(|| fm.get("model_invocable"))
        .map(|s| parse_bool(s))
        .or_else(|| fm.get("disable-model-invocation").map(|s| !parse_bool(s)))
        .unwrap_or(true);
    Some(Skill {
        name,
        description,
        user_invocable,
        model_invocable,
        body: body.trim().to_string(),
        source,
    })
}

fn parse_command(path: &Path, fallback: &str) -> Option<UserCommand> {
    let text = fs::read_to_string(path).ok()?;
    let (fm, body) = split_frontmatter(&text);
    let raw_name = fm
        .get("name")
        .cloned()
        .unwrap_or_else(|| fallback.to_string());
    let name = raw_name.trim().to_ascii_lowercase();
    if !valid_name(&name) {
        return None;
    }
    let description = fm.get("description").cloned().unwrap_or_else(|| {
        body.lines()
            .find(|l| !l.trim().is_empty())
            .and_then(|l| l.trim().strip_prefix("# "))
            .unwrap_or("")
            .to_string()
    });
    Some(UserCommand {
        name,
        description,
        body,
        source: path.to_path_buf(),
    })
}

fn valid_name(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn parse_bool(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "1" | "on"
    )
}

fn split_frontmatter(text: &str) -> (BTreeMap<String, String>, String) {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(after) = t.strip_prefix("---") else {
        return (BTreeMap::new(), t.to_string());
    };
    let after = after
        .strip_prefix('\n')
        .or_else(|| after.strip_prefix("\r\n"))
        .unwrap_or(after);
    let mut consumed = 0usize;
    let mut closed = false;
    let mut block: Vec<&str> = Vec::new();
    for line in after.split_inclusive('\n') {
        let content = line.trim_end_matches(['\n', '\r']);
        consumed += line.len();
        if content.trim() == "---" {
            closed = true;
            break;
        }
        block.push(content);
    }
    if !closed {
        return (BTreeMap::new(), t.to_string());
    }
    (frontmatter_fields(&block), after[consumed..].to_string())
}

/// The front matter's top-level `key: value` pairs. A value may run on
/// over indented lines, as YAML has it: a block scalar (`>`, `>-`, `|`,
/// `|-`) or a plain value continued on the next lines. `>` and plain
/// values fold onto one line, `|` keeps its lines. Quotes around a
/// one-line value are taken off. Lists and maps under a key are left as
/// they are written; nothing Ryter reads is one.
fn frontmatter_fields(lines: &[&str]) -> BTreeMap<String, String> {
    let mut fm = BTreeMap::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if line.starts_with([' ', '\t']) || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        if key.is_empty() {
            continue;
        }
        let head = v.trim();
        let mut more: Vec<&str> = Vec::new();
        while i < lines.len() && (lines[i].trim().is_empty() || lines[i].starts_with([' ', '\t'])) {
            more.push(lines[i].trim());
            i += 1;
        }
        while more.last().is_some_and(|l| l.is_empty()) {
            more.pop();
        }
        let literal = head.starts_with('|');
        let val = if matches!(head, ">" | ">-" | ">+" | "|" | "|-" | "|+")
            || (head.is_empty() && !more.is_empty())
        {
            if literal {
                more.join("\n")
            } else {
                fold(&more)
            }
        } else if more.is_empty() {
            unquote(head)
        } else {
            let mut all = vec![head];
            all.extend(more);
            fold(&all)
        };
        fm.insert(key, val);
    }
    fm
}

/// Lines folded as YAML folds them: one space between lines, a blank
/// line a line break.
fn fold(lines: &[&str]) -> String {
    let mut out = String::new();
    for l in lines {
        if l.is_empty() {
            out.push('\n');
        } else {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push(' ');
            }
            out.push_str(l);
        }
    }
    out
}

fn unquote(v: &str) -> String {
    if v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
    {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// The skills a test wrote: the catalog also holds the built-in ones.
    fn own(cat: &SlashCatalog) -> Vec<&Skill> {
        let built_in: Vec<String> = bundled_skills().into_iter().map(|s| s.name).collect();
        cat.skills
            .iter()
            .filter(|s| !built_in.contains(&s.name) || !s.source.starts_with("(built in)"))
            .collect()
    }

    /// Ryter ships the canvas skill: listed for the model and as `/canvas`.
    /// A skill of the same name in `~/.ryter/skills` replaces it.
    #[test]
    fn the_canvas_skill_ships_and_can_be_replaced() {
        let home = TempDir::new().unwrap();
        let cat = load_catalog(home.path(), None, false);
        let canvas = cat.model_skill("canvas").expect("built in");
        assert!(canvas.user_invocable && canvas.description.contains("page"));
        assert!(canvas.body.contains("show_page"));
        assert!(canvas.load_text().starts_with("# Skill: canvas"));
        assert!(!canvas.load_text().contains("own files"));
        assert_eq!(
            cat.model_skill("/Canvas").map(|s| &s.name),
            Some(&canvas.name)
        );
        fs::create_dir_all(home.path().join("skills/canvas")).unwrap();
        fs::write(
            home.path().join("skills/canvas/SKILL.md"),
            "---\ndescription: my pages\n---\nmine\n",
        )
        .unwrap();
        let cat = load_catalog(home.path(), None, false);
        let mine = cat.model_skill("canvas").unwrap();
        assert_eq!(mine.body, "mine");
        assert!(!mine.load_text().contains("own files"), "only SKILL.md");
    }

    /// A skill's own files are listed by name and read through the skill,
    /// and nothing outside its folder is: `..`, absolute paths and links
    /// that lead out are refused. The first version gave the model the
    /// folder's path, which the sandbox and the secrets rule keep it from
    /// reading.
    #[test]
    fn a_skill_reads_its_own_files_and_nothing_else() {
        let home = TempDir::new().unwrap();
        let dir = home.path().join("skills/deploy");
        fs::create_dir_all(dir.join("scripts")).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            "---\ndescription: d\n---\nsee notes.md\n",
        )
        .unwrap();
        fs::write(dir.join("notes.md"), "the notes").unwrap();
        fs::write(dir.join("scripts/check.sh"), "echo ok").unwrap();
        fs::write(dir.join(".hidden"), "x").unwrap();
        fs::write(dir.join("big.txt"), "x".repeat(300 * 1024)).unwrap();
        fs::create_dir_all(home.path().join("keys")).unwrap();
        fs::write(home.path().join("keys/spacexsi"), "xai-secret").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(home.path().join("keys/spacexsi"), dir.join("key")).unwrap();
        fs::write(home.path().join("skills/flat.md"), "flat\n").unwrap();

        let cat = load_catalog(home.path(), None, false);
        let skill = cat.model_skill("deploy").unwrap();
        assert_eq!(skill.files(), ["big.txt", "notes.md", "scripts/check.sh"]);
        let text = skill.load_text();
        assert!(
            text.contains("own files: big.txt, notes.md, scripts/check.sh")
                && !text.contains(&home.path().display().to_string()),
            "{text}"
        );
        assert_eq!(skill.read_file("notes.md").unwrap(), "the notes");
        assert_eq!(skill.read_file("scripts/check.sh").unwrap(), "echo ok");
        fs::create_dir_all(dir.join("scripts/.cache")).unwrap();
        fs::write(dir.join("scripts/.cache/x"), "x").unwrap();
        for bad in [
            ".hidden",
            "scripts/.cache/x",
            "./notes.md",
            "key",
            "../flat.md",
            "../../keys/spacexsi",
            "/etc/hostname",
            "",
            "missing.md",
            "scripts",
        ] {
            let err = skill.read_file(bad).unwrap_err();
            assert!(!err.contains("xai-secret"), "{bad}: {err}");
        }
        assert!(skill.read_file("big.txt").unwrap_err().contains("256 KB"));
        let flat = cat.model_skill("flat").unwrap();
        assert!(flat.files().is_empty(), "a flat skill's folder is others'");
        assert!(flat.read_file("deploy/notes.md").is_err());
    }

    /// `model-invocable: false` keeps a skill to the slash palette.
    #[test]
    fn a_skill_can_be_kept_from_the_model() {
        let home = TempDir::new().unwrap();
        fs::create_dir_all(home.path().join("skills")).unwrap();
        fs::write(
            home.path().join("skills/deploy.md"),
            "---\ndescription: ship it\nmodel-invocable: false\n---\nrun the deploy\n",
        )
        .unwrap();
        let cat = load_catalog(home.path(), None, false);
        assert!(cat.names().contains(&"deploy".to_string()));
        assert!(cat.model_skill("deploy").is_none());
        assert!(!cat.for_model().iter().any(|s| s.name == "deploy"));
        assert!(cat.for_model().iter().any(|s| s.name == "canvas"));
    }

    #[test]
    fn skill_dir_and_frontmatter() {
        let home = TempDir::new().unwrap();
        let dir = home.path().join("skills/review");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: Review\ndescription: Review the diff\nuser-invocable: true\n---\nLook at git diff.\n",
        )
        .unwrap();
        let cat = load_catalog(home.path(), None, false);
        let skills = own(&cat);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "review");
        assert_eq!(skills[0].description, "Review the diff");
        assert!(skills[0].user_invocable);
        let prompt = cat.expand("review", "src/lib.rs").unwrap();
        assert!(prompt.contains("Look at git diff."));
        assert!(prompt.contains("Arguments: src/lib.rs"));
        assert_eq!(
            cat.names(),
            vec![
                "canvas".to_string(),
                "review".to_string(),
                "rules".to_string()
            ]
        );
    }

    /// Ryter ships the rules skill, as `/rules` and for the model to load:
    /// when to save a standing rule, in which file, and that the user is
    /// asked.
    #[test]
    fn the_rules_skill_ships() {
        let home = TempDir::new().unwrap();
        let cat = load_catalog(home.path(), None, false);
        let rules = cat.model_skill("rules").expect("built in");
        assert!(rules.user_invocable && rules.description.contains("standing rule"));
        for part in [
            "update_rules",
            "~/.ryter/RYTER.md",
            "word for word",
            "They may say no",
        ] {
            assert!(rules.body.contains(part), "{part}");
        }
    }

    #[test]
    fn write_and_remove_skill_stub() {
        let home = TempDir::new().unwrap();
        let path = write_skill(home.path(), "summarize", "Sum up the diff").unwrap();
        assert!(path.ends_with("skills/summarize/SKILL.md"));
        let cat = load_catalog(home.path(), None, false);
        assert_eq!(own(&cat)[0].name, "summarize");
        assert!(own(&cat)[0].user_invocable);
        remove_catalog_entry(home.path(), &path).unwrap();
        assert!(own(&load_catalog(home.path(), None, false)).is_empty());
    }

    #[test]
    fn non_invocable_skill_is_hidden_from_slash() {
        let home = TempDir::new().unwrap();
        fs::create_dir_all(home.path().join("skills")).unwrap();
        fs::write(
            home.path().join("skills/internal.md"),
            "---\nuser-invocable: false\n---\nsecret sauce\n",
        )
        .unwrap();
        let cat = load_catalog(home.path(), None, false);
        assert!(!cat.names().contains(&"internal".to_string()));
        assert!(cat.expand("internal", "").is_none());
        assert!(cat.list_text().contains("(not slash)"));
    }

    #[test]
    fn user_command_arguments() {
        let home = TempDir::new().unwrap();
        fs::create_dir_all(home.path().join("commands")).unwrap();
        fs::write(
            home.path().join("commands/ticket.md"),
            "# Open a ticket\n\nFile $ARGUMENTS against the current bug.\n",
        )
        .unwrap();
        let cat = load_catalog(home.path(), None, false);
        assert_eq!(cat.commands[0].name, "ticket");
        assert_eq!(cat.commands[0].description, "Open a ticket");
        assert_eq!(
            cat.expand("ticket", "crash on boot").unwrap(),
            "# Open a ticket\n\nFile crash on boot against the current bug.\n"
        );
    }

    #[test]
    fn project_overlay_only_when_trusted() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::create_dir_all(home.path().join("skills")).unwrap();
        fs::write(home.path().join("skills/foo.md"), "from home\n").unwrap();
        fs::create_dir_all(proj.path().join(".ryter/skills")).unwrap();
        fs::write(proj.path().join(".ryter/skills/foo.md"), "from project\n").unwrap();
        let untrusted = load_catalog(home.path(), Some(proj.path()), false);
        assert_eq!(own(&untrusted)[0].body, "from home");
        let trusted = load_catalog(home.path(), Some(proj.path()), true);
        assert_eq!(own(&trusted)[0].body, "from project");
    }

    #[test]
    fn invalid_name_is_skipped() {
        let home = TempDir::new().unwrap();
        fs::create_dir_all(home.path().join("skills")).unwrap();
        fs::write(
            home.path().join("skills/bad.md"),
            "---\nname: ../etc\n---\nnope\n",
        )
        .unwrap();
        let cat = load_catalog(home.path(), None, false);
        assert!(own(&cat).is_empty());
    }

    fn skill_file(dir: &Path, name: &str, front: &str) {
        fs::create_dir_all(dir.join(name)).unwrap();
        fs::write(
            dir.join(name).join("SKILL.md"),
            format!("---\n{front}\n---\n\nDo the {name} thing.\n"),
        )
        .unwrap();
    }

    /// Claude Code's skill folders are read too (#121): `~/.claude/skills`
    /// beside Ryter's home, and a trusted project's `.claude/skills`. On a
    /// name, Ryter's own folder wins at each level; off, none are read.
    #[test]
    fn claude_codes_skills_load_beside_ryters() {
        let user = TempDir::new().unwrap();
        let home = user.path().join(".ryter");
        let claude = user.path().join(".claude/skills");
        let proj = TempDir::new().unwrap();
        skill_file(&claude, "deploy", "name: deploy\ndescription: from claude");
        skill_file(
            &claude,
            "shared",
            "name: shared\ndescription: claude's copy",
        );
        skill_file(
            &home.join("skills"),
            "shared",
            "name: shared\ndescription: ryter's copy",
        );
        skill_file(
            &proj.path().join(".claude/skills"),
            "release",
            "name: release\ndescription: the project's",
        );
        let desc = |cat: &SlashCatalog, name: &str| {
            cat.skills
                .iter()
                .find(|s| s.name == name)
                .map(|s| s.description.clone())
        };
        let cat = load_catalog_with(&home, Some(proj.path()), false, true);
        assert_eq!(desc(&cat, "deploy").as_deref(), Some("from claude"));
        assert_eq!(desc(&cat, "shared").as_deref(), Some("ryter's copy"));
        assert_eq!(desc(&cat, "release"), None, "an untrusted project's");
        let cat = load_catalog_with(&home, Some(proj.path()), true, true);
        assert_eq!(desc(&cat, "release").as_deref(), Some("the project's"));
        let off = load_catalog_with(&home, Some(proj.path()), true, false);
        assert_eq!(desc(&off, "deploy"), None);
        assert_eq!(desc(&off, "release"), None);
        assert_eq!(desc(&off, "shared").as_deref(), Some("ryter's copy"));
        // A home elsewhere (RYTER_HOME) has no Claude Code beside it.
        let elsewhere = TempDir::new().unwrap();
        let cat = load_catalog_with(elsewhere.path(), None, false, true);
        assert!(own(&cat).is_empty());
    }

    /// A skill linked into Ryter's folder under another name is one skill.
    #[cfg(unix)]
    #[test]
    fn a_linked_skill_is_one_skill() {
        let user = TempDir::new().unwrap();
        let home = user.path().join(".ryter");
        let claude = user.path().join(".claude/skills");
        skill_file(&claude, "deploy", "description: ship it");
        fs::create_dir_all(home.join("skills")).unwrap();
        std::os::unix::fs::symlink(claude.join("deploy"), home.join("skills/ship")).unwrap();
        let cat = load_catalog_with(&home, None, false, true);
        let names: Vec<&str> = own(&cat).iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["ship"], "{names:?}");
    }

    /// Claude Code's front matter: `disable-model-invocation: true` keeps a
    /// skill for the user, and a folded or literal description is read as
    /// YAML reads it, not as the literal `>-`.
    #[test]
    fn claude_code_front_matter_is_understood() {
        let s = parse_skill_text(
            "---\nname: commit\ndescription: >-\n  Write the commit message\n  from the staged diff.\ndisable-model-invocation: true\n---\nbody\n",
            "x",
            PathBuf::from("x"),
        )
        .unwrap();
        assert_eq!(
            s.description,
            "Write the commit message from the staged diff."
        );
        assert!(!s.model_invocable);
        assert!(s.user_invocable);
        let s = parse_skill_text(
            "---\nname: notes\ndescription: |\n  one\n  two\nallowed-tools:\n  - Read\n  - Grep\n---\nbody\n",
            "x",
            PathBuf::from("x"),
        )
        .unwrap();
        assert_eq!(s.description, "one\ntwo");
        assert!(s.model_invocable);
        let s = parse_skill_text(
            "---\nname: plain\ndescription: a value that\n  runs on\nmodel-invocable: false\ndisable-model-invocation: false\n---\n",
            "x",
            PathBuf::from("x"),
        )
        .unwrap();
        assert_eq!(s.description, "a value that runs on");
        assert!(!s.model_invocable, "Ryter's own key wins");
        let s = parse_skill_text(
            "---\nname: q\ndescription: \"quoted: yes\"\n---\n",
            "x",
            PathBuf::from("x"),
        )
        .unwrap();
        assert_eq!(s.description, "quoted: yes");
    }
}
