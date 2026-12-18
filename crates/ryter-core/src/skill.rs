//! Skills (`SKILL.md`) and user slash commands (`commands/*.md`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// One `SKILL.md` (or `skills/<name>.md`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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
    /// Declared arguments (`arguments:`, or Claude Code's
    /// `argument-hint:`), in order: shown beside the name and bound to the
    /// words typed after it ([`bind_arguments`]).
    pub arguments: Vec<String>,
    /// `allowed-tools:` as written. Present, it narrows the tools offered
    /// for the turn the skill is run in ([`Skill::allowed_tools`]); it never
    /// adds one the mode doesn't offer.
    pub allowed_tools: Option<Vec<String>>,
    /// `paths:` globs. A skill with paths is left out of the system
    /// prompt's list, and offered in a tool result the first time the
    /// model reads or changes a file under them ([`Skill::covers`]).
    pub paths: Vec<String>,
    /// `model:` as written. Read and ignored: the model is the user's
    /// choice ([`model_notice`]).
    pub model: Option<String>,
}

/// The one line said when a skill or command that names a model is run.
pub fn model_notice(name: &str, model: &str) -> String {
    format!("/{name} names a model ({model}); Ryter ignores it: the model is your choice")
}

/// What a skill's or command's front matter says, as both screens list
/// it: one `label: value` pair per key that is set.
pub fn front_matter_rows(
    arguments: &[String],
    allowed_tools: Option<&[String]>,
    paths: &[String],
    model: Option<&str>,
) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if !arguments.is_empty() {
        rows.push(("arguments", argument_hint(arguments)));
    }
    if let Some(tools) = allowed_tools {
        let (known, unknown) = map_tools(tools);
        let mut v = if known.is_empty() {
            "none of the mode's tools".to_string()
        } else {
            known.join(", ")
        };
        if !unknown.is_empty() {
            v.push_str(&format!(" (not Ryter's: {})", unknown.join(", ")));
        }
        rows.push(("allowed tools", v));
    }
    if !paths.is_empty() {
        rows.push(("paths", paths.join(", ")));
    }
    if let Some(m) = model {
        rows.push(("model", format!("{m} (ignored: the model is your choice)")));
    }
    rows
}

/// `<file> <focus>`: declared arguments as the palette and the lists show
/// them.
pub fn argument_hint(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|a| format!("<{a}>"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The words typed after a command, bound to its declared arguments in
/// order; the last one takes the rest of the line. One left without a
/// word is bound to nothing.
pub fn bind_arguments<'a>(declared: &'a [String], args: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut rest = args.trim();
    let mut out = Vec::with_capacity(declared.len());
    for (i, name) in declared.iter().enumerate() {
        if i + 1 == declared.len() {
            out.push((name.as_str(), rest));
            rest = "";
        } else {
            let (word, more) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            out.push((name.as_str(), word));
            rest = more.trim_start();
        }
    }
    out
}

/// `body` with its placeholders filled, or `None` when it has none:
/// `$ARGUMENTS` (the whole line), and `$name` or `${name}` for a declared
/// argument. Any other `$` (`$HOME`, awk's `$1`) is left as written.
fn fill(body: &str, declared: &[String], args: &str) -> Option<String> {
    let args = args.trim();
    let bound = bind_arguments(declared, args);
    let mut out = String::with_capacity(body.len() + args.len());
    let mut used = false;
    let mut rest = body;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (ident, len) = if let Some(inner) = after.strip_prefix('{') {
            match inner.find('}') {
                Some(end) => (&inner[..end], end + 2),
                None => ("", 0),
            }
        } else {
            let end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            (&after[..end], end)
        };
        let value = if ident == "ARGUMENTS" {
            Some(args)
        } else {
            bound.iter().find(|(n, _)| *n == ident).map(|(_, v)| *v)
        };
        match value {
            Some(v) if len > 0 => {
                out.push_str(v);
                used = true;
                rest = &after[len..];
            }
            _ => {
                out.push('$');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    used.then_some(out)
}

/// The tools a skill's `allowed-tools` never takes away: `load_skill`, so
/// it can read its own files, and the ones a mode needs to ask, plan and
/// move between plan and build. Without them a narrowed turn in plan (where
/// auto mode starts every message) could never reach build.
pub const ALWAYS_OFFERED: &[&str] = &[
    "load_skill",
    "ask_user",
    "todo_write",
    "request_hat",
    "present_plan",
];

/// The tools in an `allowed-tools` list, as Ryter names them, and the
/// names that are none of Ryter's. Claude Code's names map to Ryter's
/// (`Read` is `read_file`, `Edit` is `search_replace` and `patch`), and a
/// pattern in brackets (`Bash(git:*)`) gives the whole tool: the gate still
/// judges every command it runs.
pub fn map_tools(listed: &[String]) -> (Vec<String>, Vec<String>) {
    let all = crate::tools::tools_for(crate::role::Role::Build);
    let mut known: Vec<String> = Vec::new();
    let mut unknown = Vec::new();
    for raw in listed {
        let bare = raw.split('(').next().unwrap_or(raw).trim();
        let l = bare.to_ascii_lowercase();
        let names: Vec<&str> = match l.as_str() {
            "read" => vec!["read_file"],
            "edit" | "multiedit" => vec!["search_replace", "patch"],
            "ls" => vec!["list_dir"],
            "webfetch" => vec!["web_fetch"],
            "websearch" => vec!["web_search"],
            "todowrite" => vec!["todo_write"],
            "task" | "agent" => vec!["scout"],
            m if m.starts_with("mcp__") => vec!["search_tool", "use_tool"],
            other => all.iter().copied().filter(|t| *t == other).collect(),
        };
        if names.is_empty() {
            if !bare.is_empty() {
                unknown.push(bare.to_string());
            }
            continue;
        }
        for n in names {
            if !known.iter().any(|k| k == n) {
                known.push(n.to_string());
            }
        }
    }
    (known, unknown)
}

/// The skill a turn's message runs: its name, when the message is a
/// skill's expansion ([`Skill::expand`] starts it `# Skill: <name>`).
pub fn invoked_skill(message: &str) -> Option<&str> {
    let first = message.lines().next()?;
    let name = first.strip_prefix("# Skill: ")?.trim();
    valid_name(name).then_some(name)
}

/// Skills that ship with Ryter. A user or project skill of the same name
/// replaces one.
const BUNDLED: &[(&str, &str)] = &[
    ("canvas", include_str!("../skills/canvas/SKILL.md")),
    ("init", include_str!("../skills/init/SKILL.md")),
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

    /// Prompt sent to the model when the skill is invoked. Placeholders in
    /// the body are filled ([`fill`]); a body with none gets the arguments
    /// after it, each declared one by name.
    pub fn expand(&self, args: &str) -> String {
        let head = format!("# Skill: {}\n\n", self.name);
        if let Some(body) = fill(&self.body, &self.arguments, args) {
            return format!("{head}{}", body.trim());
        }
        let mut s = format!("{head}{}", self.body.trim());
        if args.trim().is_empty() {
            return s;
        }
        if self.arguments.is_empty() {
            s.push_str("\n\nArguments: ");
            s.push_str(args.trim());
        } else {
            s.push_str("\n\nArguments:");
            for (name, value) in bind_arguments(&self.arguments, args) {
                s.push_str(&format!("\n- {name}: {value}"));
            }
        }
        s
    }

    /// Whether running it asks for arguments: it declares some, or its
    /// body has a placeholder for them.
    pub fn takes_arguments(&self) -> bool {
        !self.arguments.is_empty() || fill(&self.body, &[], "x").is_some()
    }

    /// The tools offered while the skill runs, as Ryter names them, when
    /// its front matter lists any: never more than the mode offers, and
    /// `load_skill` stays, so it can read its own files. `None` when it
    /// lists none, and nothing is narrowed.
    pub fn allowed_tools(&self) -> Option<Vec<String>> {
        let listed = self.allowed_tools.as_ref()?;
        let (mut known, _) = map_tools(listed);
        for keep in ALWAYS_OFFERED {
            if !known.iter().any(|k| k == keep) {
                known.push((*keep).into());
            }
        }
        Some(known)
    }

    /// Whether `rel`, a path from the project's root, is under one of its
    /// `paths`. A glob with no `/` matches a file's name at any depth (as
    /// in `.gitignore`); one ending in `/` is the folder and all in it.
    pub fn covers(&self, rel: &str) -> bool {
        let rel = rel.trim_start_matches("./");
        let opts = glob::MatchOptions {
            case_sensitive: true,
            require_literal_separator: true,
            require_literal_leading_dot: false,
        };
        self.paths.iter().any(|p| {
            let p = p.trim().trim_start_matches("./");
            let p = if let Some(dir) = p.strip_suffix('/') {
                format!("{dir}/**")
            } else {
                p.to_string()
            };
            let Ok(pat) = glob::Pattern::new(&p) else {
                return false;
            };
            if p.contains('/') {
                pat.matches_with(rel, opts)
            } else {
                rel.rsplit('/')
                    .next()
                    .is_some_and(|n| pat.matches_with(n, opts))
            }
        })
    }

    /// Its front matter, as both screens list it.
    pub fn front_matter(&self) -> Vec<(&'static str, String)> {
        front_matter_rows(
            &self.arguments,
            self.allowed_tools.as_deref(),
            &self.paths,
            self.model.as_deref(),
        )
    }
}

/// One `~/.ryter/commands/<name>.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserCommand {
    /// Slash name.
    pub name: String,
    /// Optional first-heading help.
    pub description: String,
    /// Template; `$ARGUMENTS` is replaced.
    pub body: String,
    /// File it was loaded from.
    pub source: PathBuf,
    /// Declared arguments, as a skill's.
    pub arguments: Vec<String>,
    /// `model:` as written: read and ignored, as a skill's.
    pub model: Option<String>,
}

impl UserCommand {
    /// Fill the placeholders (`$ARGUMENTS`, `$1`, a declared `$name`), or
    /// append the arguments when there are none.
    pub fn expand(&self, args: &str) -> String {
        if let Some(body) = fill(&self.body, &self.arguments, args) {
            return body;
        }
        let args = args.trim();
        if args.is_empty() {
            self.body.clone()
        } else {
            format!("{}\n\n{args}", self.body.trim_end())
        }
    }

    /// Whether running it asks for arguments.
    pub fn takes_arguments(&self) -> bool {
        !self.arguments.is_empty() || fill(&self.body, &[], "x").is_some()
    }

    /// Its front matter, as both screens list it.
    pub fn front_matter(&self) -> Vec<(&'static str, String)> {
        front_matter_rows(&self.arguments, None, &[], self.model.as_deref())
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

    /// The user-invocable skill a turn's message runs ([`invoked_skill`]).
    pub fn invoked(&self, message: &str) -> Option<&Skill> {
        let name = invoked_skill(message)?;
        self.skills
            .iter()
            .find(|s| s.user_invocable && s.name == name)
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
        arguments: arguments_of(&fm),
        allowed_tools: fm
            .get("allowed-tools")
            .or_else(|| fm.get("allowed_tools"))
            .map(|v| list_of(v)),
        paths: fm.get("paths").map(|v| list_of(v)).unwrap_or_default(),
        model: model_of(&fm),
    })
}

/// `arguments:` as a list, else the names in Claude Code's
/// `argument-hint: [file] [focus]`.
fn arguments_of(fm: &BTreeMap<String, String>) -> Vec<String> {
    let raw = match fm.get("arguments") {
        Some(v) => list_of(v),
        None => fm
            .get("argument-hint")
            .or_else(|| fm.get("argument_hint"))
            .map(|v| {
                v.split_whitespace()
                    .map(|w| w.trim_matches(|c| matches!(c, '[' | ']' | '<' | '>')))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    };
    raw.into_iter()
        .map(|a| a.trim().trim_start_matches('$').to_string())
        .filter(|a| valid_name(a))
        .collect()
}

fn model_of(fm: &BTreeMap<String, String>) -> Option<String> {
    fm.get("model")
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty() && m != "inherit")
}

/// A front-matter list: YAML's `- item` lines or `[a, b]`, or items
/// written on one line, apart by commas or spaces. A space inside
/// brackets (`Bash(git add:*)`) stays in its item.
fn list_of(v: &str) -> Vec<String> {
    let v = v.trim();
    let v = v
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .unwrap_or(v);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for c in v.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth <= 0 && (c == ',' || c.is_whitespace()) {
            if !cur.is_empty() {
                out.push(unquote(cur.trim()));
                cur.clear();
            }
            continue;
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() {
        out.push(unquote(cur.trim()));
    }
    out.retain(|s| !s.is_empty());
    out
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
        arguments: arguments_of(&fm),
        model: model_of(&fm),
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
        let listed = head.is_empty()
            && !more.is_empty()
            && more.iter().all(|l| l.is_empty() || l.starts_with("- "));
        let val = if listed {
            more.iter()
                .filter_map(|l| l.strip_prefix("- "))
                .map(|l| unquote(l.trim()))
                .collect::<Vec<_>>()
                .join("\n")
        } else if matches!(head, ">" | ">-" | ">+" | "|" | "|-" | "|+")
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
                "init".to_string(),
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

    /// Ryter ships `/init`: the user runs it, the model never loads it on
    /// its own, and it drafts the project's file and asks before writing.
    #[test]
    fn the_init_skill_ships() {
        let home = TempDir::new().unwrap();
        let cat = load_catalog(home.path(), None, false);
        assert!(cat.model_skill("init").is_none(), "slash only");
        let init = cat
            .skills
            .iter()
            .find(|s| s.name == "init")
            .expect("built in");
        assert!(init.user_invocable && init.description.contains("RYTER.md"));
        for part in [
            "AGENTS.md",
            "ask_user",
            "Never write the file without the user's yes",
            "Write it",
            "request_hat",
        ] {
            assert!(init.body.contains(part), "{part}");
        }
        // Writing is never the first option: an unread answer writes nothing.
        assert!(
            init.body
                .contains("`Change something`, `Don't write it`, `Write it`"),
            "option order"
        );
        assert!(cat.expand("init", "").unwrap().starts_with("# Skill: init"));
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

    /// The front matter 0.66.0 reads: `arguments` (or Claude Code's
    /// `argument-hint`), `allowed-tools` as a list or a line, `paths`, and a
    /// `model` that is kept only to be shown as ignored.
    #[test]
    fn the_new_front_matter_is_read() {
        let s = parse_skill_text(
            "---\nname: port\narguments:\n  - file\n  - target\nallowed-tools: Read, Grep, Bash(git log:*), Frobnicate\npaths:\n  - \"src/**/*.rs\"\n  - '*.toml'\nmodel: opus\n---\nPort $file to ${target}; all: $ARGUMENTS; $HOME stays; awk {print $1}\n",
            "x",
            PathBuf::from("x"),
        )
        .unwrap();
        assert_eq!(s.arguments, ["file", "target"]);
        assert_eq!(
            s.allowed_tools.as_deref().unwrap(),
            ["Read", "Grep", "Bash(git log:*)", "Frobnicate"]
        );
        assert_eq!(s.paths, ["src/**/*.rs", "*.toml"]);
        assert_eq!(s.model.as_deref(), Some("opus"));
        assert_eq!(
            s.allowed_tools().unwrap(),
            [
                "read_file",
                "grep",
                "bash",
                "load_skill",
                "ask_user",
                "todo_write",
                "request_hat",
                "present_plan"
            ]
        );
        assert_eq!(
            s.expand("a.py rust, please"),
            "# Skill: port\n\nPort a.py to rust, please; all: a.py rust, please; $HOME stays; awk {print $1}"
        );
        assert!(s.takes_arguments());
        let rows = s.front_matter();
        assert_eq!(rows[0], ("arguments", "<file> <target>".to_string()));
        assert_eq!(
            rows[1],
            (
                "allowed tools",
                "read_file, grep, bash (not Ryter's: Frobnicate)".to_string()
            )
        );
        assert_eq!(rows[2], ("paths", "src/**/*.rs, *.toml".to_string()));
        assert!(rows[3].1.contains("ignored"));
        // Claude Code's hint, and inline lists.
        let s = parse_skill_text(
            "---\nargument-hint: [issue] [priority]\nallowed-tools: [Read, Edit]\n---\nFix it.\n",
            "fix",
            PathBuf::from("x"),
        )
        .unwrap();
        assert_eq!(s.arguments, ["issue", "priority"]);
        assert_eq!(
            s.allowed_tools().unwrap(),
            [
                "read_file",
                "search_replace",
                "patch",
                "load_skill",
                "ask_user",
                "todo_write",
                "request_hat",
                "present_plan"
            ],
            "the mode's own tools stay, so plan can reach build"
        );
        assert_eq!(
            s.expand("12 high"),
            "# Skill: fix\n\nFix it.\n\nArguments:\n- issue: 12\n- priority: high"
        );
        // No front matter: nothing narrowed, nothing declared, old wording.
        let s = parse_skill_text("Look.\n", "look", PathBuf::from("x")).unwrap();
        assert!(s.allowed_tools().is_none() && s.front_matter().is_empty());
        assert_eq!(s.expand("x"), "# Skill: look\n\nLook.\n\nArguments: x");
        assert!(!s.takes_arguments());
    }

    /// `paths` globs: with a `/` from the project's root, without one a
    /// file's name at any depth, a trailing `/` a whole folder.
    #[test]
    fn paths_cover_files_as_gitignore_reads_them() {
        let s = Skill {
            name: "rs".into(),
            paths: vec!["src/*.rs".into(), "*.toml".into(), "docs/".into()],
            ..Default::default()
        };
        assert!(s.covers("src/main.rs"));
        assert!(s.covers("./src/main.rs"));
        assert!(!s.covers("src/a/b.rs"), "* stops at a /");
        assert!(s.covers("Cargo.toml") && s.covers("crates/x/Cargo.toml"));
        assert!(s.covers("docs/guide.md") && s.covers("docs/a/b.md"));
        assert!(!s.covers("README.md"));
        let deep = Skill {
            paths: vec!["src/**/*.rs".into()],
            ..Default::default()
        };
        assert!(deep.covers("src/a/b.rs") && deep.covers("src/main.rs"));
    }

    /// A skill's expansion names it on its first line, which is how a turn
    /// knows the skill the user ran; nothing else is read as one.
    #[test]
    fn the_skill_a_turn_runs_is_named_by_its_expansion() {
        let home = TempDir::new().unwrap();
        fs::create_dir_all(home.path().join("skills")).unwrap();
        fs::write(
            home.path().join("skills/look.md"),
            "---\nallowed-tools: Read\n---\nLook.\n",
        )
        .unwrap();
        let cat = load_catalog(home.path(), None, false);
        let msg = cat.expand("look", "src").unwrap();
        assert_eq!(cat.invoked(&msg).map(|s| s.name.as_str()), Some("look"));
        assert!(cat.invoked("look at # Skill: look").is_none());
        assert!(cat.invoked("# Skill: missing\n\nx").is_none());
        assert_eq!(invoked_skill("# Skill: ../x\n"), None);
    }
}
