//! The modes: what the model may do in a turn. Two since 2026-11-26: plan
//! and build. The audit and scribe modes were removed (`DECISIONS.md`, "A
//! coding harness, not a budgeting machine"); their names still load.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

use crate::error::Error;

/// The mode a turn is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Plan mode: reading and proposing in the user's tree. Writes notes and
    /// memory only.
    #[serde(rename = "plan")]
    Plan,
    /// Build mode: changing the user's tree directly, behind the permission
    /// gate.
    #[serde(rename = "build")]
    Build,
    /// The audit mode, removed 2026-11-26 (the review hat until 0.16).
    /// Nothing runs as it: a session saved in it names it in its spend and
    /// its mode, so those still load under their own name, and the session
    /// opens in plan.
    #[serde(rename = "audit", alias = "review")]
    Audit,
    /// The scribe mode, removed 2026-11-26, kept as [`Role::Audit`] is.
    #[serde(rename = "scribe")]
    Scribe,
    /// A role from crew mode, which was removed, or the test hat, which
    /// was removed after it. Nothing runs as it: it is what a session saved
    /// before then names in its spend and its mode, so those still load.
    #[serde(
        alias = "orchestrator",
        alias = "architect",
        alias = "planner",
        alias = "builder",
        alias = "auditor",
        alias = "test"
    )]
    Crew,
}

/// The modes a turn can be in, in the order `Tab` goes through them.
pub const MODES: [Role; 2] = [Role::Plan, Role::Build];

impl Role {
    /// The mode `Tab` moves to: plan and build trade places.
    pub fn next(self) -> Self {
        match self.hat() {
            Self::Plan => Self::Build,
            _ => Self::Plan,
        }
    }

    /// Whether this mode may change the project's files.
    pub fn writes_source(self) -> bool {
        self == Self::Build
    }

    /// A mode a turn can be in: plan or build. The rest are names that only
    /// still load.
    pub fn is_hat(self) -> bool {
        matches!(self, Self::Plan | Self::Build)
    }

    /// The mode a saved session opens in: its own, plan for one saved in
    /// the audit or scribe mode, build for one from crew mode.
    pub fn hat(self) -> Self {
        match self {
            Self::Plan | Self::Audit | Self::Scribe => Self::Plan,
            Self::Build | Self::Crew => Self::Build,
        }
    }

    /// What follows the opening of a mode's note in front of a message:
    /// `[mode: build — …]`, or `[hat: build — …]` as every session saved
    /// before 0.47 has it. `None`: the message does not start with one.
    pub fn note_rest(content: &str) -> Option<&str> {
        content
            .strip_prefix("[mode: ")
            .or_else(|| content.strip_prefix("[hat: "))
    }

    /// The line put in front of each message in a mode, so the model knows
    /// what it may do this turn without the system prompt (and the prompt
    /// cache) changing on every switch.
    pub fn hat_note(self) -> Option<&'static str> {
        match self {
            // What the mode allows, not orders: a directive here made the
            // model start working on "are you there?".
            Self::Build => Some(
                "[mode: build — you may change files and run commands when the request calls for it]",
            ),
            Self::Plan => Some(
                "[mode: plan — nothing may change; read and think. check_package tells you a \
                 dependency's latest release and its known advisories; ask it before you pin a \
                 version. web_search and web_fetch are yours for what is current on the web. \
                 view_terminal_app shows you a terminal product's screen, keys and all: \
                 send keys that look, never ones that save, delete or reach a shell. \
                 It runs in a read-only sandbox, so a product that must write into the \
                 project won't run there. It can't open a Unix socket where the system \
                 allows (systemd --user, tmux, an agent, Docker's socket), but a service on \
                 the network still could act for it, so never reach for one. \
                 A question that takes reading several files goes to scout, which answers with \
                 paths and lines. When you have a plan, show it with present_plan: goal, steps, \
                 files, risks, and how to verify]",
            ),
            Self::Audit | Self::Scribe | Self::Crew => None,
        }
    }

    /// What the mode does, in a few words, for the screen's lists.
    pub fn describe(self) -> &'static str {
        match self.hat() {
            Self::Plan => "reads and proposes, changes nothing",
            _ => "makes the changes",
        }
    }

    /// Stable lowercase name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Crew => "crew",
            Self::Plan => "plan",
            Self::Build => "build",
            Self::Audit => "audit",
            Self::Scribe => "scribe",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What `[ui] start_in` may say (`start_mode` and `start_hat`, its earlier names).
pub const START_HATS: &[&str] = &["auto", "plan", "build", "last"];

/// What a person may choose with `--mode` or a setting: a mode, or auto,
/// which starts in plan and goes between the two on its own (#129).
pub fn parse_choice(s: &str) -> Result<(Role, bool), Error> {
    match s.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok((Role::Plan, true)),
        other => match other.parse::<Role>() {
            Ok(role) => Ok((role, false)),
            Err(Error::Config(why)) => Err(Error::Config(
                why.replace("build or plan", "build, plan or auto")
                    .replace("build and plan", "build, plan and auto"),
            )),
            Err(e) => Err(e),
        },
    }
}

/// Whether a new session opens in auto mode, from `[ui] start_in` and
/// whether this project's latest session was left in it.
pub fn start_auto(setting: &str, last_auto: bool) -> bool {
    match setting.trim().to_ascii_lowercase().as_str() {
        "auto" => true,
        "last" => last_auto,
        _ => false,
    }
}

/// The mode a new session opens in, from `[ui] start_in` and the mode this
/// project's latest session ended in. `last` with no earlier session is
/// plan; so is a value that isn't one of [`START_HATS`], `audit` included.
pub fn start_hat(setting: &str, last: Option<Role>) -> Role {
    match setting.trim().to_ascii_lowercase().as_str() {
        "build" => Role::Build,
        "last" => last.map_or(Role::Plan, Role::hat),
        _ => Role::Plan,
    }
}

impl FromStr for Role {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "plan" => Ok(Self::Plan),
            "build" => Ok(Self::Build),
            other @ ("audit" | "review" | "scribe") => Err(Error::Config(format!(
                "the {other} mode was removed in 0.56.2: the modes are build and plan"
            ))),
            other => Err(Error::Config(format!(
                "unknown mode {other:?}: build or plan"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message's note reads under the word it was saved with: `[mode: …]`
    /// now, `[hat: …]` in every session from before 0.47.
    #[test]
    fn a_saved_note_reads_under_either_word() {
        assert_eq!(
            Role::note_rest("[mode: build — x]\n\nhi"),
            Some("build — x]\n\nhi")
        );
        assert_eq!(
            Role::note_rest("[hat: plan — x]\n\nhi"),
            Some("plan — x]\n\nhi")
        );
        assert_eq!(Role::note_rest("hat: plan"), None);
        for role in MODES {
            let note = role.hat_note().unwrap();
            assert!(note.starts_with(&format!("[mode: {role} ")), "{note}");
        }
    }

    #[test]
    fn a_new_session_opens_in_the_mode_the_setting_names() {
        for (setting, last, want) in [
            ("plan", None, Role::Plan),
            ("build", Some(Role::Plan), Role::Build),
            (" Build ", None, Role::Build),
            ("last", None, Role::Plan),
            ("last", Some(Role::Build), Role::Build),
            // A project last left in a mode that is gone opens in plan.
            ("last", Some(Role::Audit), Role::Plan),
            ("last", Some(Role::Scribe), Role::Plan),
            // A setting that named a removed mode is plan.
            ("audit", None, Role::Plan),
            ("review", None, Role::Plan),
            ("scribe", None, Role::Plan),
            // A session from crew mode, or one left in the test hat that
            // was, opens in build.
            ("last", Some(Role::Crew), Role::Build),
            ("test", Some(Role::Build), Role::Plan),
            ("bulid", None, Role::Plan),
            ("", None, Role::Plan),
        ] {
            assert_eq!(start_hat(setting, last), want, "{setting:?} {last:?}");
        }
    }

    /// `auto` is a choice for a person, not a mode a turn is in: it starts
    /// in plan, and the model can't ask for it.
    #[test]
    fn auto_is_chosen_not_worn() {
        assert_eq!(parse_choice("auto").unwrap(), (Role::Plan, true));
        assert_eq!(parse_choice(" Build ").unwrap(), (Role::Build, false));
        assert!(
            parse_choice("bulid")
                .unwrap_err()
                .to_string()
                .contains("build, plan or auto")
        );
        assert!(
            parse_choice("audit")
                .unwrap_err()
                .to_string()
                .contains("removed")
        );
        assert!("auto".parse::<Role>().is_err());
        assert!(START_HATS.contains(&"auto"));
        assert_eq!(start_hat("auto", Some(Role::Build)), Role::Plan);
        assert!(start_auto("auto", false));
        assert!(start_auto("last", true));
        assert!(!start_auto("last", false));
        assert!(!start_auto("build", true));
    }

    #[test]
    fn only_build_writes_source() {
        assert!(Role::Build.writes_source());
        for role in [Role::Plan, Role::Audit, Role::Scribe, Role::Crew] {
            assert!(!role.writes_source(), "{role}");
        }
    }

    /// A session saved in a mode or role that is gone still loads under
    /// that name, and opens in a mode that is here.
    #[test]
    fn removed_modes_and_crew_roles_still_load() {
        for old in [
            "orchestrator",
            "architect",
            "planner",
            "builder",
            "auditor",
            "crew",
            "test",
        ] {
            let role: Role = serde_json::from_str(&format!("\"{old}\"")).unwrap();
            assert_eq!(role, Role::Crew, "{old}");
            assert_eq!(role.hat(), Role::Build);
            assert!(!role.is_hat());
        }
        for (old, role) in [
            ("audit", Role::Audit),
            ("review", Role::Audit),
            ("scribe", Role::Scribe),
        ] {
            let loaded: Role = serde_json::from_str(&format!("\"{old}\"")).unwrap();
            assert_eq!(loaded, role, "{old}");
            assert_eq!(loaded.hat(), Role::Plan);
            assert!(!loaded.is_hat());
            // Its spend keeps its own name.
            assert_eq!(
                serde_json::to_string(&loaded).unwrap(),
                format!("\"{role}\"")
            );
        }
        // Nobody can ask for one.
        for gone in ["builder", "crew", "test", "audit", "review", "scribe"] {
            assert!(gone.parse::<Role>().is_err(), "{gone}");
        }
        let said = "audit".parse::<Role>().unwrap_err().to_string();
        assert!(said.contains("removed"), "{said}");
    }

    /// `Tab` trades plan and build; from a mode that is gone it goes on
    /// from the one that session opened in.
    #[test]
    fn tab_trades_plan_and_build() {
        assert_eq!(Role::Plan.next(), Role::Build);
        assert_eq!(Role::Build.next(), Role::Plan);
        assert_eq!(Role::Audit.next(), Role::Build);
        assert_eq!(Role::Crew.next(), Role::Plan);
        assert_eq!("plan".parse::<Role>().unwrap(), Role::Plan);
        assert_eq!("build".parse::<Role>().unwrap(), Role::Build);
    }
}
