//! Slash lines, read the same way by every way in: the TUI's composer, the
//! window's Send, `ryter -p`, and a prompt from inbound MCP
//! (`ryter_prompt`). The screens' own commands win (`R-PAL-18`), then the
//! names of commands that were removed, which say what took their place,
//! then the user's commands and skills, expanded here and nowhere else.
//! `/mcp__server__prompt` runs a prompt from an MCP server (0.79.0): the
//! worker gets it from the server ([`McpPromptCall`]).

use std::collections::BTreeMap;
use std::path::PathBuf;

use ryter_core::SlashCatalog;

/// The screens' own commands, with their aliases: the TUI's palette, and
/// the window's (`open` is the window's alone). A user command or skill of
/// one of these names never runs from a slash line. The TUI's and the
/// window's tests hold their lists to this one.
pub const BUILT_IN: &[&str] = &[
    "new",
    "sessions",
    "resume",
    "storage",
    "cleanup",
    "rename",
    "delete",
    "quit",
    "exit",
    "models",
    "model",
    "effort",
    "provider",
    "providers",
    "connections",
    "build",
    "plan",
    "auto",
    "undo",
    "redo",
    "rewind",
    "fork",
    "export",
    "checkpoints",
    "stop",
    "benchmark",
    "bench",
    "changes",
    "diff",
    "commit",
    "copy",
    "attach",
    "cancel",
    "context",
    "compact",
    "btw",
    "spend",
    "budget",
    "settings",
    "theme",
    "tools",
    "permissions",
    "ask",
    "always",
    "yolo",
    "mcp",
    "skills",
    "rules",
    "hooks",
    "help",
    "?",
    "doctor",
    "update",
    "open",
];

/// Built-in commands that are the way in to a skill of the same name:
/// with words after them they run the skill (`/rules <what to remember>`),
/// and the palettes list the command, not the skill a second time.
pub const FRONTS_SKILL: &[&str] = &["rules"];

/// What a command that was removed says in its place.
pub fn removed(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        // The test hat's command, for someone who had it in their hands.
        "test" => Some(
            "/test went with the test mode · the build mode starts the product (run_project) \
             and runs its tests, build, check, lint and format"
                .into(),
        ),
        // Crew mode's commands.
        "crew" | "crews" | "solo" | "agents" | "auditor" => Some(format!(
            "/{name} was part of crew mode, which was removed · the plan and build modes do \
             the work now (Tab) · /models gives each mode its model"
        )),
        // The audit and scribe modes' commands, removed with them in 0.56.2.
        "audit" | "review" | "second" | "second-opinion" | "scribe" | "docs" => Some(format!(
            "/{name} went with the audit and scribe modes · the modes are plan and build \
             (Tab); ask build mode to check its work or write the docs"
        )),
        _ => None,
    }
}

/// Whether `name` is taken before the user's commands and skills: a
/// built-in, or a removed command's.
pub fn reserved(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    BUILT_IN.contains(&l.as_str()) || removed(&l).is_some()
}

/// What is said for a slash name nobody knows.
pub fn unknown(name: &str) -> String {
    format!("unknown command /{name}")
}

/// What `ryter -p` and inbound MCP say for a screen's own command.
pub fn screens_only(name: &str) -> String {
    format!(
        "/{name} is a command of the TUI and the window; a prompt from here is a message, or \
         one of your commands or skills"
    )
}

/// A user command or skill, expanded for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expansion {
    /// The command's name, as typed.
    pub name: String,
    /// What the chat shows as the user's message: `/tidy x`.
    pub shown: String,
    /// What the model is sent.
    pub prompt: String,
    /// One-line notices to show before it: a model key ignored, an
    /// argument given no value.
    pub notices: Vec<String>,
}

/// A slash line, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slash {
    /// Not a command: a message, sent as typed. A line that doesn't start
    /// with `/`, or whose first word is no command name (`/etc/hosts`).
    Text,
    /// One of the screens' own commands: the screen runs it.
    BuiltIn {
        /// Its name, lowercased.
        name: String,
        /// The words after it.
        rest: String,
    },
    /// A removed command: what to say instead.
    Removed(String),
    /// A user command or skill, ready to send.
    Run(Expansion),
    /// A prompt from an MCP server: the worker gets its text from the
    /// server (`Work::McpPrompt`) and sends that.
    McpPrompt(McpPromptCall),
    /// A command name nobody knows.
    Unknown(String),
}

/// `/mcp__server__prompt args`, read: which prompt, and the words after it
/// ([`bind_prompt_args`] binds them to its arguments).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPromptCall {
    /// The server's name in `mcp.toml`.
    pub server: String,
    /// The prompt's name on the server.
    pub prompt: String,
    /// The words after the command, as typed.
    pub args: String,
    /// What the chat shows as the user's message: the line as typed.
    pub shown: String,
}

/// The palette's kind for an MCP prompt's row.
pub const MCP_PROMPT_KIND: &str = "mcp prompt";

/// What `ryter -p` and inbound MCP say for an MCP prompt: they connect no
/// MCP servers.
pub fn mcp_prompt_needs_screen(name: &str) -> String {
    format!("/{name} is a prompt from an MCP server; it runs in the TUI and the window")
}

/// What both screens say for an MCP prompt sent while a turn is under way
/// or messages wait: it is put back on the prompt, to send after.
pub fn mcp_prompt_waits(name: &str) -> String {
    format!("/{name} is a prompt from an MCP server: send it once the turn under way has ended")
}

/// `/mcp__server__prompt` read, or `None` when the name is not of that
/// shape.
fn mcp_prompt(cmd: &str, rest: &str) -> Option<McpPromptCall> {
    let tail = cmd.strip_prefix("mcp__")?;
    let (server, prompt) = tail.split_once("__")?;
    if server.is_empty() || prompt.is_empty() {
        return None;
    }
    Some(McpPromptCall {
        server: server.to_string(),
        prompt: prompt.to_string(),
        args: rest.to_string(),
        shown: if rest.is_empty() {
            format!("/{cmd}")
        } else {
            format!("/{cmd} {rest}")
        },
    })
}

/// Bind the words after an MCP prompt's command to its arguments:
/// `name=value` to the argument of that name, then the other words in
/// order to the arguments not yet given, the last of them taking the rest
/// of the line. `"two words"` is one word, and an `=` inside quotes is
/// part of the word. Refused, with what to say, when one the prompt needs
/// has no value, when a `name=value` names no argument of the prompt's,
/// or when words are left that no argument takes.
pub fn bind_prompt_args(
    call: &McpPromptCall,
    declared: &[ryter_core::mcp::McpPromptArg],
) -> Result<BTreeMap<String, String>, String> {
    let command = || ryter_core::mcp::prompt_command(&call.server, &call.prompt);
    let mut out = BTreeMap::new();
    let mut loose = Vec::new();
    for (word, eq) in split_words(&call.args) {
        match eq {
            Some(at) => {
                let (k, v) = (&word[..at], &word[at + 1..]);
                if !declared.iter().any(|a| a.name == k) {
                    return Err(format!(
                        "/{}: {k} isn't one of this prompt's arguments",
                        command()
                    ));
                }
                out.insert(k.to_string(), v.to_string());
            }
            None => loose.push(word),
        }
    }
    let open: Vec<&str> = declared
        .iter()
        .filter(|a| !out.contains_key(&a.name))
        .map(|a| a.name.as_str())
        .collect();
    let mut words = loose.into_iter();
    for (i, name) in open.iter().enumerate() {
        let value = if i + 1 == open.len() {
            words.by_ref().collect::<Vec<_>>().join(" ")
        } else {
            words.next().unwrap_or_default()
        };
        if !value.is_empty() {
            out.insert((*name).to_string(), value);
        }
    }
    let left: Vec<String> = words.collect();
    if !left.is_empty() {
        return Err(format!(
            "/{}: no argument is left to take \"{}\"",
            command(),
            left.join(" ")
        ));
    }
    let missing: Vec<String> = declared
        .iter()
        .filter(|a| a.required && !out.contains_key(&a.name))
        .map(|a| format!("<{}>", a.name))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "/{}: no value for {}",
            command(),
            missing.join(" ")
        ));
    }
    Ok(out)
}

/// Words split at spaces, `"…"` or `'…'` holding one together, each with
/// where its first `=` outside quotes is, when it has one and something
/// before it: `name=value`.
fn split_words(s: &str) -> Vec<(String, Option<usize>)> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut eq: Option<usize> = None;
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    words.push((std::mem::take(&mut cur), eq.take()));
                }
                any = false;
            }
            (None, '=') if eq.is_none() && !cur.is_empty() && !any => {
                eq = Some(cur.len());
                cur.push('=');
            }
            (None, c) => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        words.push((cur, eq));
    }
    words
}

/// The palette's rows for the MCP servers' prompts, as both screens list
/// them after the user's commands and skills.
pub fn mcp_entries(prompts: &[ryter_core::mcp::McpPrompt]) -> Vec<Entry> {
    prompts
        .iter()
        .map(|p| Entry {
            name: p.command(),
            kind: MCP_PROMPT_KIND,
            description: if p.description.is_empty() {
                format!("a prompt from MCP server {}", p.server)
            } else {
                p.description.clone()
            },
            arguments: p
                .arguments
                .iter()
                .map(|a| {
                    if a.required {
                        format!("<{}>", a.name)
                    } else {
                        format!("[{}]", a.name)
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
            takes_arguments: !p.arguments.is_empty(),
            shadowed: false,
        })
        .collect()
}

/// Read a line the user (or a caller) sent.
pub fn resolve(catalog: &SlashCatalog, line: &str) -> Slash {
    let line = line.trim();
    let Some(raw) = line.strip_prefix('/') else {
        return Slash::Text;
    };
    let (cmd, rest) = raw
        .split_once(char::is_whitespace)
        .map(|(a, b)| (a, b.trim()))
        .unwrap_or((raw, ""));
    if let Some(call) = mcp_prompt(cmd, rest) {
        return Slash::McpPrompt(call);
    }
    let lower = cmd.to_ascii_lowercase();
    if BUILT_IN.contains(&lower.as_str()) {
        if FRONTS_SKILL.contains(&lower.as_str()) && !rest.is_empty() {
            if let Some(e) = run(catalog, cmd, rest) {
                return Slash::Run(e);
            }
        }
        return Slash::BuiltIn {
            name: lower,
            rest: rest.to_string(),
        };
    }
    if !is_name(&lower) {
        return Slash::Text;
    }
    if let Some(hint) = removed(&lower) {
        return Slash::Removed(hint);
    }
    match run(catalog, cmd, rest) {
        Some(e) => Slash::Run(e),
        None => Slash::Unknown(cmd.to_string()),
    }
}

/// Run the user command or skill `name` with `args`: the one place a
/// command is expanded. Skills win a name over commands. `None` when there
/// is neither.
pub fn run(catalog: &SlashCatalog, name: &str, args: &str) -> Option<Expansion> {
    let args = args.trim();
    let prompt = catalog.expand(name, args)?;
    let l = name.to_ascii_lowercase();
    let (declared, model) = match catalog
        .skills
        .iter()
        .find(|s| s.user_invocable && s.name == l)
    {
        Some(s) => (s.arguments.clone(), s.model.clone()),
        None => catalog
            .commands
            .iter()
            .find(|c| c.name == l)
            .map(|c| (c.arguments.clone(), c.model.clone()))
            .unwrap_or_default(),
    };
    let mut notices = Vec::new();
    if let Some(m) = model {
        notices.push(ryter_core::skill::model_notice(&l, &m));
    }
    let missing: Vec<String> = ryter_core::skill::bind_arguments(&declared, args)
        .into_iter()
        .filter(|(_, v)| v.is_empty())
        .map(|(n, _)| format!("<{n}>"))
        .collect();
    if !missing.is_empty() {
        notices.push(format!("/{l}: no value for {}", missing.join(" ")));
    }
    Some(Expansion {
        name: name.to_string(),
        shown: if args.is_empty() {
            format!("/{name}")
        } else {
            format!("/{name} {args}")
        },
        prompt,
        notices,
    })
}

/// A line from somewhere with no screen (`ryter -p`, inbound MCP): the
/// prompt to send and the notices to give, or why it isn't sent.
pub fn headless(catalog: &SlashCatalog, line: &str) -> Result<(String, Vec<String>), String> {
    match resolve(catalog, line) {
        Slash::Text => Ok((line.to_string(), Vec::new())),
        Slash::Run(e) => Ok((e.prompt, e.notices)),
        Slash::McpPrompt(call) => Err(mcp_prompt_needs_screen(&ryter_core::mcp::prompt_command(
            &call.server,
            &call.prompt,
        ))),
        Slash::BuiltIn { name, .. } => Err(screens_only(&name)),
        Slash::Removed(hint) => Err(hint),
        Slash::Unknown(name) => Err(unknown(&name)),
    }
}

/// Where a session's commands and skills are read from: what
/// [`ryter_core::skill::load_catalog_with`] takes. Read again at every
/// line, so a command written a moment ago runs.
#[derive(Debug, Clone, Default)]
pub struct CatalogAt {
    /// Ryter's home (`~/.ryter` or `RYTER_HOME`).
    pub home: PathBuf,
    /// The project.
    pub root: Option<PathBuf>,
    /// Whether the project's own `.ryter` is read.
    pub trusted: bool,
    /// Whether Claude Code's skills are read too (`[features] claude`).
    pub claude: bool,
}

impl CatalogAt {
    /// The commands and skills there now.
    pub fn load(&self) -> SlashCatalog {
        ryter_core::skill::load_catalog_with(
            &self.home,
            self.root.as_deref(),
            self.trusted,
            self.claude,
        )
    }
}

/// A command name: a letter, then letters, digits, `-` and `_`.
fn is_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The palette's rows for the user's commands and skills, as both screens
/// list them: user-invocable skills (not those a built-in fronts), then
/// commands, each with its argument hint and whether a built-in of the
/// same name hides it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    /// Its name.
    pub name: String,
    /// `skill`, `command`, or `mcp prompt` ([`mcp_entries`]).
    pub kind: &'static str,
    /// Its one-line help.
    pub description: String,
    /// `<file> <focus>`, or empty.
    pub arguments: String,
    /// Whether running it asks for arguments.
    pub takes_arguments: bool,
    /// A built-in or removed command has the name: it never runs from a
    /// slash line.
    pub shadowed: bool,
}

/// The rows in [`Entry`]'s order.
pub fn entries(catalog: &SlashCatalog) -> Vec<Entry> {
    let skills = catalog
        .skills
        .iter()
        .filter(|s| s.user_invocable && !FRONTS_SKILL.contains(&s.name.as_str()))
        .map(|s| Entry {
            name: s.name.clone(),
            kind: "skill",
            description: s.description.clone(),
            arguments: ryter_core::skill::argument_hint(&s.arguments),
            takes_arguments: s.takes_arguments(),
            shadowed: reserved(&s.name),
        });
    let commands = catalog.commands.iter().map(|c| Entry {
        name: c.name.clone(),
        kind: "command",
        description: c.description.clone(),
        arguments: ryter_core::skill::argument_hint(&c.arguments),
        takes_arguments: c.takes_arguments(),
        shadowed: reserved(&c.name),
    });
    skills.chain(commands).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn home_with_tidy() -> tempfile::TempDir {
        let home = tempfile::TempDir::new().unwrap();
        fs::create_dir_all(home.path().join("commands")).unwrap();
        fs::write(
            home.path().join("commands/tidy.md"),
            "---\ndescription: Tidy a file\n---\nTidy $ARGUMENTS and keep its behaviour.\n",
        )
        .unwrap();
        // A user command named like a removed one never runs.
        fs::write(home.path().join("commands/review.md"), "my review\n").unwrap();
        fs::write(home.path().join("commands/models.md"), "my models\n").unwrap();
        home
    }

    fn at(home: &tempfile::TempDir) -> CatalogAt {
        CatalogAt {
            home: home.path().to_path_buf(),
            ..Default::default()
        }
    }

    fn arg(name: &str, required: bool) -> ryter_core::mcp::McpPromptArg {
        ryter_core::mcp::McpPromptArg {
            name: name.into(),
            description: String::new(),
            required,
        }
    }

    /// An MCP prompt sent during a turn is refused in words both screens
    /// show.
    #[test]
    fn an_mcp_prompt_waits_for_the_turn() {
        assert_eq!(
            mcp_prompt_waits("mcp__github__review"),
            "/mcp__github__review is a prompt from an MCP server: send it once the turn under way has ended"
        );
    }

    /// `/mcp__github__review 42 be brief` reads as the server's prompt, and
    /// its words bind to the prompt's arguments.
    #[test]
    fn an_mcp_prompt_reads_and_binds() {
        let cat = SlashCatalog::default();
        let Slash::McpPrompt(call) =
            resolve(&cat, "/mcp__github__review 42 focus=\"the tests\" be brief")
        else {
            panic!()
        };
        assert_eq!(
            (call.server.as_str(), call.prompt.as_str()),
            ("github", "review")
        );
        assert_eq!(
            call.shown,
            "/mcp__github__review 42 focus=\"the tests\" be brief"
        );
        let declared = [arg("pr", true), arg("focus", false), arg("tone", false)];
        let bound = bind_prompt_args(&call, &declared).unwrap();
        assert_eq!(bound["pr"], "42");
        assert_eq!(bound["focus"], "the tests");
        assert_eq!(bound["tone"], "be brief");
        let Slash::McpPrompt(bare) = resolve(&cat, "/mcp__github__review") else {
            panic!()
        };
        assert_eq!(
            bind_prompt_args(&bare, &declared),
            Err("/mcp__github__review: no value for <pr>".into())
        );
        // Every argument given by name: the words left are refused, not
        // dropped.
        let Slash::McpPrompt(named) =
            resolve(&cat, "/mcp__github__review pr=42 focus=x tone=y and more")
        else {
            panic!()
        };
        assert_eq!(
            bind_prompt_args(&named, &declared),
            Err("/mcp__github__review: no argument is left to take \"and more\"".into())
        );
        // A name the prompt doesn't declare is refused, not bound by place.
        let Slash::McpPrompt(stranger) = resolve(&cat, "/mcp__github__review 42 colour=red") else {
            panic!()
        };
        assert_eq!(
            bind_prompt_args(&stranger, &declared),
            Err("/mcp__github__review: colour isn't one of this prompt's arguments".into())
        );
        // An `=` inside quotes is part of a word.
        let Slash::McpPrompt(quoted) = resolve(&cat, "/mcp__github__review 42 \"a=b\"") else {
            panic!()
        };
        let bound = bind_prompt_args(&quoted, &declared).unwrap();
        assert_eq!(bound["focus"], "a=b");
        // A prompt with no arguments takes no words.
        assert_eq!(
            bind_prompt_args(&named, &[]),
            Err("/mcp__github__review: pr isn't one of this prompt's arguments".into())
        );
        assert_eq!(
            headless(&cat, "/mcp__github__review"),
            Err(
                "/mcp__github__review is a prompt from an MCP server; it runs in the TUI and \
                 the window"
                    .into()
            )
        );
        let rows = mcp_entries(&[ryter_core::mcp::McpPrompt {
            server: "github".into(),
            name: "review".into(),
            description: String::new(),
            arguments: declared.to_vec(),
        }]);
        assert_eq!(rows[0].name, "mcp__github__review");
        assert_eq!(rows[0].kind, MCP_PROMPT_KIND);
        assert_eq!(rows[0].arguments, "<pr> [focus] [tone]");
        assert_eq!(rows[0].description, "a prompt from MCP server github");
    }

    /// `~/.ryter/commands/tidy.md` runs as `/tidy x`: what every way in
    /// sends.
    #[test]
    fn a_user_command_expands() {
        let home = home_with_tidy();
        let cat = at(&home).load();
        let Slash::Run(e) = resolve(&cat, "/tidy x") else {
            panic!("{:?}", resolve(&cat, "/tidy x"))
        };
        assert_eq!(e.shown, "/tidy x");
        assert_eq!(e.prompt, "Tidy x and keep its behaviour.\n");
        assert!(e.notices.is_empty());
        assert_eq!(
            headless(&cat, "/tidy x").unwrap().0,
            "Tidy x and keep its behaviour.\n"
        );
    }

    /// `/review` is the removed audit mode's: its hint, never the user's
    /// command of that name. A built-in wins the same way.
    #[test]
    fn built_ins_and_removed_names_win() {
        let home = home_with_tidy();
        let cat = at(&home).load();
        let Slash::Removed(hint) = resolve(&cat, "/review src") else {
            panic!()
        };
        assert!(hint.contains("audit and scribe modes"), "{hint}");
        assert_eq!(headless(&cat, "/review").unwrap_err(), hint);
        assert_eq!(
            resolve(&cat, "/models gpt"),
            Slash::BuiltIn {
                name: "models".into(),
                rest: "gpt".into()
            }
        );
        assert!(
            headless(&cat, "/models")
                .unwrap_err()
                .contains("TUI and the window")
        );
        let es = entries(&cat);
        assert!(es.iter().any(|e| e.name == "review" && e.shadowed));
        assert!(
            es.iter()
                .any(|e| e.name == "tidy" && !e.shadowed && e.takes_arguments)
        );
    }

    /// Plain text, a path and an unknown name.
    #[test]
    fn text_paths_and_unknown_names() {
        let cat = SlashCatalog::default();
        assert_eq!(resolve(&cat, "hello /tidy"), Slash::Text);
        assert_eq!(resolve(&cat, "/etc/hosts is wrong"), Slash::Text);
        assert_eq!(resolve(&cat, "/tdy x"), Slash::Unknown("tdy".into()));
        assert_eq!(
            headless(&cat, "/tdy x").unwrap_err(),
            "unknown command /tdy"
        );
        assert_eq!(headless(&cat, "fix it").unwrap().0, "fix it");
    }

    /// `/rules <text>` runs the built-in rules skill; `/rules` alone is the
    /// screen's. `/canvas` is a skill.
    #[test]
    fn rules_with_words_and_canvas() {
        let home = tempfile::TempDir::new().unwrap();
        let cat = at(&home).load();
        let Slash::Run(e) = resolve(&cat, "/rules always British spelling") else {
            panic!()
        };
        assert!(e.prompt.starts_with("# Skill: rules"), "{}", e.prompt);
        assert!(e.prompt.contains("always British spelling"));
        assert!(matches!(resolve(&cat, "/rules"), Slash::BuiltIn { .. }));
        let Slash::Run(e) = resolve(&cat, "/canvas the plan") else {
            panic!()
        };
        assert!(e.prompt.starts_with("# Skill: canvas"));
        assert!(!entries(&cat).iter().any(|e| e.name == "rules"));
        assert!(entries(&cat).iter().any(|e| e.name == "canvas"));
    }

    /// `/init` runs the built-in skill that drafts the project's
    /// instructions file, from every way in, and both palettes list it.
    #[test]
    fn init_is_the_built_in_skill() {
        let home = tempfile::TempDir::new().unwrap();
        let cat = at(&home).load();
        let Slash::Run(e) = resolve(&cat, "/init") else {
            panic!("{:?}", resolve(&cat, "/init"))
        };
        assert!(e.prompt.starts_with("# Skill: init"), "{}", e.prompt);
        assert!(e.prompt.contains("ask_user"));
        assert_eq!(e.shown, "/init");
        assert!(
            headless(&cat, "/init")
                .unwrap()
                .0
                .starts_with("# Skill: init")
        );
        let row = entries(&cat)
            .into_iter()
            .find(|e| e.name == "init")
            .unwrap();
        assert_eq!((row.kind, row.shadowed), ("skill", false));
    }

    /// A skill's model key is read and ignored, with one line; declared
    /// arguments are bound and a missing one is said.
    #[test]
    fn model_key_and_arguments() {
        let home = tempfile::TempDir::new().unwrap();
        fs::create_dir_all(home.path().join("skills/port")).unwrap();
        fs::write(
            home.path().join("skills/port/SKILL.md"),
            "---\ndescription: Port a file\narguments: [file, target]\nmodel: claude-opus-4\n---\nPort $file to ${target}.\n",
        )
        .unwrap();
        let cat = at(&home).load();
        let e = run(&cat, "port", "a.py rust please").unwrap();
        assert_eq!(e.prompt, "# Skill: port\n\nPort a.py to rust please.");
        assert_eq!(
            e.notices,
            ["/port names a model (claude-opus-4); Ryter ignores it: the model is your choice"]
        );
        let e = run(&cat, "port", "").unwrap();
        assert!(
            e.notices
                .iter()
                .any(|n| n == "/port: no value for <file> <target>")
        );
        let row = entries(&cat)
            .into_iter()
            .find(|e| e.name == "port")
            .unwrap();
        assert_eq!(row.arguments, "<file> <target>");
    }
}
