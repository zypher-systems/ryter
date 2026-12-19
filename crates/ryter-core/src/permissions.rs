//! `[permissions]`: what the build and test hats ask about, as rules the
//! user writes. The gate's fixed layers (what a hat may do at all, secrets,
//! privilege) are not rules; these decide the rest, where the shipped
//! answer is "run it" and the few asks can be turned off one by one.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// What a rule says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    /// Runs.
    Allow,
    /// A person is asked.
    Ask,
    /// Refused.
    Deny,
}

/// The user's rules.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Permissions {
    /// What the build hat does with the project's files: `allow` (the
    /// default) or `ask`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit: Option<Answer>,
    /// Patterns over a command, `*` for any run of characters and `?` for
    /// one: `"git push*" = "ask"`. The most specific pattern that matches
    /// wins; at a tie, the stricter answer.
    pub bash: BTreeMap<String, Answer>,
    /// Patterns refused for this run only (`ryter -p --deny`), never saved.
    /// One that matches refuses the command in every mode, whatever a more
    /// specific rule says: they only narrow.
    #[serde(skip)]
    pub run_deny: Vec<String>,
    /// `ryter -p --deny edit`: Ryter's edit tools may change none of the
    /// project's files for this run, in any mode, its memory files
    /// (`ROADMAP.md`, `DECISIONS.md`, `notes/`) included. Never saved.
    #[serde(skip)]
    pub run_deny_edit: bool,
}

impl Permissions {
    /// The rule for `command`, if one matches. `command` is one command
    /// as it runs: a segment of a longer line, or the whole line.
    pub fn for_command(&self, command: &str) -> Option<Answer> {
        let command = command.trim();
        if self.denied_for_run(command) {
            return Some(Answer::Deny);
        }
        self.bash
            .iter()
            .filter(|(pattern, _)| glob_matches(pattern, command))
            .max_by(|(pa, aa), (pb, ab)| {
                specificity(pa)
                    .cmp(&specificity(pb))
                    .then(strictness(**aa).cmp(&strictness(**ab)))
            })
            .map(|(_, a)| *a)
    }

    /// Whether the project's files are refused to every edit Ryter would
    /// make in them: `ryter -p --deny edit`, or `[permissions] edit =
    /// "deny"`. Its memory files (`ROADMAP.md`, `DECISIONS.md`, `notes/`)
    /// and its decisions record (`.ryter/decisions.md`) included.
    pub fn edits_refused(&self) -> bool {
        self.run_deny_edit || self.edit == Some(Answer::Deny)
    }

    /// Whether any rule is set.
    pub fn is_empty(&self) -> bool {
        self.edit.is_none()
            && self.bash.is_empty()
            && self.run_deny.is_empty()
            && !self.run_deny_edit
    }

    /// Whether a `--deny` pattern of this run refuses `command`, as
    /// written. Spaces between words count as one, in the pattern and in
    /// the command: `git  push` is `git push`. The gate also hands this
    /// the command it reads behind wrappers and options (`timeout 60 git
    /// push`, `git -C . push`), so a pattern names the command, not one
    /// spelling of it.
    pub fn denied_for_run(&self, command: &str) -> bool {
        if self.run_deny.is_empty() {
            return false;
        }
        let command = squeeze(command);
        self.run_deny
            .iter()
            .any(|p| glob_matches(&squeeze(p), &command))
    }

    /// Narrow these rules for one run (`ryter -p --deny <pattern>`):
    /// `edit` refuses the build mode's edits of the project's files; any
    /// other pattern refuses the commands it matches, in every mode. Nothing
    /// here can allow what the rules ask about or refuse.
    ///
    /// `Ok` is what took effect, for the run to say before its turn:
    /// `--deny "git push*" (commands)`, `--deny edit (the project's
    /// files)`. `edit` is read without case or the spaces around it.
    ///
    /// A bare name of one of Ryter's own tools is read by what the tool
    /// is: an editing tool's name (`write`, `search_replace`) refuses edits
    /// as `edit` does; a name that is also a common command (`grep`,
    /// `test`, `bash`) stays a command pattern, and `patch`, both, does
    /// both; any other tool's name (`read_file`, `web_fetch`) is refused,
    /// since --deny can't refuse that tool and must not seem to.
    pub fn deny_for_run(&mut self, pattern: &str) -> Result<String, String> {
        let p = pattern.trim();
        if p.is_empty() {
            return Err("--deny needs a pattern".into());
        }
        if p.eq_ignore_ascii_case("edit") {
            self.deny_edit_for_run();
            return Ok("--deny edit (the project's files)".into());
        }
        let low = p.to_ascii_lowercase();
        let tool = is_tool_name(&low);
        let command = !tool || ALSO_COMMANDS.contains(&low.as_str());
        let edits = tool && EDIT_TOOLS.contains(&low.as_str());
        if !command && !edits {
            return Err(format!(
                "--deny takes a command pattern or edit; {p} is one of Ryter's tools, which \
                 --deny doesn't refuse"
            ));
        }
        if edits {
            self.deny_edit_for_run();
        }
        if command && !self.run_deny.iter().any(|d| d == p) {
            self.run_deny.push(p.to_string());
        }
        Ok(match (command, edits) {
            (true, true) => format!(
                "--deny \"{p}\" (commands, and the project's files: Ryter's edit tools are \
                 refused)"
            ),
            (false, true) => {
                format!("--deny \"{p}\" (the project's files: Ryter's edit tools are refused)")
            }
            _ => format!("--deny \"{p}\" (commands)"),
        })
    }

    fn deny_edit_for_run(&mut self) {
        self.edit = Some(Answer::Deny);
        self.run_deny_edit = true;
    }
}

/// Ryter's tools that edit the project's files: a bare `--deny` of one
/// refuses edits, as `edit` does.
const EDIT_TOOLS: &[&str] = &["write", "search_replace", "patch"];

/// Ryter's tools whose names are also common commands: a bare `--deny` of
/// one stays a command pattern.
const ALSO_COMMANDS: &[&str] = &[
    "bash", "grep", "glob", "test", "build", "check", "lint", "format", "patch",
];

/// Whether `low` (already lowercase) is a built-in tool's name.
fn is_tool_name(low: &str) -> bool {
    crate::tools::tools_for(crate::role::Role::Build).contains(&low)
}

/// `text` with each run of whitespace made one space, and none at the ends.
fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A pattern a person can save from an allow card: the asking command, or
/// the summary when the card names one segment. Long lines keep a usable
/// head so the panel's field still fits.
pub fn suggest_pattern(asks: Option<&str>, summary: &str) -> String {
    let raw = asks
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(summary.trim());
    let one = raw.lines().next().unwrap_or(raw).trim();
    if one.chars().count() <= 120 {
        one.to_string()
    } else {
        one.chars().take(120).collect()
    }
}

/// How much of a pattern is spelled out: the characters that aren't
/// wildcards. `git push*` beats `git *`, which beats `*`.
fn specificity(pattern: &str) -> usize {
    pattern.chars().filter(|c| !matches!(c, '*' | '?')).count()
}

fn strictness(a: Answer) -> u8 {
    match a {
        Answer::Allow => 0,
        Answer::Ask => 1,
        Answer::Deny => 2,
    }
}

/// `pattern` against `text`, `*` any run (including none), `?` one
/// character, everything else itself.
pub fn glob_matches(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    // Classic two-pointer glob with backtracking to the last `*`.
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_deny_only_narrows() {
        let mut p = Permissions::default();
        p.bash.insert("git push origin*".into(), Answer::Allow);
        p.bash.insert("cargo *".into(), Answer::Ask);
        assert_eq!(p.for_command("git push origin main"), Some(Answer::Allow));
        p.deny_for_run("git push*").unwrap();
        // A more specific allow does not open it again.
        assert_eq!(p.for_command("git push origin main"), Some(Answer::Deny));
        assert_eq!(p.for_command("cargo test"), Some(Answer::Ask));
        assert_eq!(p.for_command("ls"), None);
        p.deny_for_run("edit").unwrap();
        assert_eq!(p.edit, Some(Answer::Deny));
        assert!(p.run_deny_edit);
        assert!(p.deny_for_run("  ").is_err());
        // `edit` in any case, with spaces round it.
        let mut q = Permissions::default();
        assert_eq!(
            q.deny_for_run("  Edit ").unwrap(),
            "--deny edit (the project's files)"
        );
        assert!(q.run_deny_edit && q.run_deny.is_empty());
        // A tool's name that is also a command stays a command pattern,
        // said as any command pattern is: only the editing tools' names
        // speak of edits.
        for tool in [
            "grep", "glob", "test", "format", "check", "lint", "build", "bash",
        ] {
            let said = q.deny_for_run(tool).unwrap();
            assert_eq!(said, format!("--deny \"{tool}\" (commands)"));
            assert!(!said.contains("edit"), "{said}");
        }
        assert!(q.denied_for_run("grep"));
        // An editing tool's name refuses edits, as `edit` does.
        for tool in ["write", "Search_Replace"] {
            let mut q = Permissions::default();
            assert_eq!(
                q.deny_for_run(tool).unwrap(),
                format!("--deny \"{tool}\" (the project's files: Ryter's edit tools are refused)")
            );
            assert!(q.run_deny_edit && q.run_deny.is_empty());
            assert_eq!(q.edit, Some(Answer::Deny));
        }
        // `patch` is both: a command pattern and the edit deny.
        let mut q = Permissions::default();
        assert_eq!(
            q.deny_for_run("Patch").unwrap(),
            "--deny \"Patch\" (commands, and the project's files: Ryter's edit tools are \
             refused)"
        );
        assert!(q.run_deny_edit && q.denied_for_run("Patch"));
        // Any other of Ryter's tools is refused: --deny can't refuse it.
        for tool in [
            "read_file",
            "list_dir",
            "view_page",
            "view_terminal_app",
            "web_fetch",
            "web_search",
            "use_tool",
            "search_tool",
            "scout",
        ] {
            let mut q = Permissions::default();
            assert_eq!(
                q.deny_for_run(tool).unwrap_err(),
                format!(
                    "--deny takes a command pattern or edit; {tool} is one of Ryter's tools, \
                     which --deny doesn't refuse"
                )
            );
            assert!(!q.run_deny_edit && q.run_deny.is_empty());
        }
        // Each editing tool and each shared name is a real tool.
        for name in EDIT_TOOLS.iter().chain(ALSO_COMMANDS) {
            assert!(is_tool_name(name), "{name}");
        }
        let mut q = Permissions::default();
        // `bash` is a command too, and a pattern says what took effect.
        assert_eq!(
            q.deny_for_run("bash").unwrap(),
            "--deny \"bash\" (commands)"
        );
        assert_eq!(
            q.deny_for_run(" git push* ").unwrap(),
            "--deny \"git push*\" (commands)"
        );
        // Spaces count as one, in the command and in the pattern.
        assert!(p.denied_for_run("git   push\torigin"));
        p.deny_for_run("curl  -X *").unwrap();
        assert!(p.denied_for_run("curl -X POST x"));
        // Never saved.
        let saved = toml::to_string(&p).unwrap();
        assert!(
            !saved.contains("run_deny")
                && !saved.contains("git push*\"")
                && !saved.contains("curl"),
            "{saved}"
        );
    }

    #[test]
    fn globs_match_as_a_shell_would() {
        for (p, t, want) in [
            ("git push*", "git push origin main", true),
            ("git push*", "git pushing", true),
            ("git push*", "git pull", false),
            ("*", "", true),
            ("*", "anything at all", true),
            ("rm -rf ?", "rm -rf x", true),
            ("rm -rf ?", "rm -rf xy", false),
            ("*prune*", "docker system prune -af", true),
            ("cargo *", "cargo", false),
            ("npm run *", "npm run build && echo", true),
            ("a*b*c", "aXXbYYc", true),
            ("a*b*c", "aXXbYY", false),
        ] {
            assert_eq!(glob_matches(p, t), want, "{p:?} vs {t:?}");
        }
    }

    #[test]
    fn the_most_specific_rule_wins_and_the_stricter_at_a_tie() {
        let text = r#"
            [bash]
            "*" = "allow"
            "git *" = "ask"
            "git push*" = "allow"
            "git push --force*" = "deny"
            "rm *" = "ask"
            "rm -rf target" = "allow"
        "#;
        let p: Permissions = toml::from_str(text).unwrap();
        assert_eq!(p.for_command("git status"), Some(Answer::Ask));
        assert_eq!(p.for_command("git push origin"), Some(Answer::Allow));
        assert_eq!(p.for_command("git push --force origin"), Some(Answer::Deny));
        assert_eq!(p.for_command("rm -rf target"), Some(Answer::Allow));
        assert_eq!(p.for_command("rm -rf src"), Some(Answer::Ask));
        assert_eq!(p.for_command("ls"), Some(Answer::Allow));
        assert_eq!(p.for_command("  ls  "), Some(Answer::Allow));
        // Two patterns as specific as each other: the stricter answer.
        let text = r#"
            [bash]
            "cargo publish*" = "allow"
            "*cargo publish" = "deny"
        "#;
        let p: Permissions = toml::from_str(text).unwrap();
        assert_eq!(p.for_command("cargo publish"), Some(Answer::Deny));
        // No rule, no answer.
        assert_eq!(Permissions::default().for_command("ls"), None);
        assert!(Permissions::default().is_empty());
        // `edit` on its own.
        let p: Permissions = toml::from_str("edit = \"ask\"\n").unwrap();
        assert_eq!(p.edit, Some(Answer::Ask));
    }

    #[test]
    fn suggest_pattern_prefers_the_asking_segment() {
        assert_eq!(
            suggest_pattern(Some("rm -rf target"), "cd x && rm -rf target"),
            "rm -rf target"
        );
        assert_eq!(
            suggest_pattern(None, "git push origin main"),
            "git push origin main"
        );
        assert_eq!(suggest_pattern(Some("  "), "git push"), "git push");
        let long = "x".repeat(200);
        assert_eq!(suggest_pattern(None, &long).chars().count(), 120);
    }
}
