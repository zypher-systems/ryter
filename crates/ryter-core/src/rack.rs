//! The rack: what each mode has done in a session, folded from the
//! session's events. The screen feeds it live; a resumed session reads it
//! back from the event log, so both show the same figures.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::Path;

use crate::event::AgentEvent;
use crate::role::Role;

/// One hat's totals for the session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HatTotals {
    /// Turns that started in this hat.
    pub turns: u32,
    /// Plans the user approved.
    pub plans_approved: u32,
    /// Plans the user rejected.
    pub plans_rejected: u32,
    /// Files this hat changed, each counted once.
    pub files: BTreeSet<String>,
    /// Lines it added, gross.
    pub added: u64,
    /// Lines it removed, gross.
    pub removed: u64,
}

/// The modes' totals.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rack {
    plan: HatTotals,
    build: HatTotals,
    /// Turns an older log records in a mode that is gone (audit, scribe):
    /// counted apart, so neither mode that is here takes them.
    gone: HatTotals,
    /// The hat the turn in progress is in.
    hat: Option<Role>,
    /// A hat put on in the middle of a turn that has not done anything
    /// yet. Its first step counts as a turn of its own: a plan approved in
    /// the plan hat is built in the build hat, in the same turn.
    switched: Option<Role>,
    /// The hat each turn started in, oldest first: the session's shape,
    /// for the sidebar's row of dots.
    turn_hats: Vec<Role>,
}

impl Rack {
    /// A hat's totals. A role from crew mode has none of its own: build's.
    pub fn of(&self, role: Role) -> &HatTotals {
        match role {
            Role::Plan => &self.plan,
            Role::Audit | Role::Scribe => &self.gone,
            Role::Build | Role::Crew => &self.build,
        }
    }

    fn of_mut(&mut self, role: Role) -> &mut HatTotals {
        match role {
            Role::Plan => &mut self.plan,
            Role::Audit | Role::Scribe => &mut self.gone,
            Role::Build | Role::Crew => &mut self.build,
        }
    }

    /// Whether any turn has run in `role`.
    pub fn worn(&self, role: Role) -> bool {
        self.of(role).turns > 0
    }

    /// The hat of each turn this session, oldest first. A hat put on
    /// mid-turn that did something counts as a turn of its own here too.
    pub fn turn_hats(&self) -> &[Role] {
        &self.turn_hats
    }

    /// A hat put on mid-turn has started to work: that is a turn of its.
    fn step(&mut self) {
        if let Some(role) = self.switched.take() {
            self.of_mut(role).turns += 1;
            self.turn_hats.push(role);
        }
    }

    /// Count what `ev` says happened.
    pub fn apply(&mut self, ev: &AgentEvent) {
        match ev {
            AgentEvent::TurnStarted { role, .. } => {
                self.hat = Some(*role);
                self.switched = None;
                self.of_mut(*role).turns += 1;
                self.turn_hats.push(*role);
            }
            AgentEvent::ModeChanged { role } => {
                if self.hat != Some(*role) {
                    self.switched = Some(*role);
                }
                self.hat = Some(*role);
            }
            AgentEvent::ToolCall { .. } => self.step(),
            AgentEvent::ToolResult { is_error, diff, .. } => {
                self.step();
                // Build mode changes the project's files; a plan's notes are
                // not the work.
                if let (false, Some(d)) = (*is_error, diff) {
                    if self.hat.is_none_or(Role::writes_source) {
                        let t = &mut self.build;
                        t.files.insert(d.path.clone());
                        t.added += d.added as u64;
                        t.removed += d.removed as u64;
                    }
                }
            }
            AgentEvent::Planned { approved } => {
                if *approved {
                    self.plan.plans_approved += 1;
                } else {
                    self.plan.plans_rejected += 1;
                }
            }
            _ => {}
        }
    }

    /// The totals a session's event log adds up to. A log that can't be
    /// read, or a line that isn't an event, counts for nothing.
    pub fn from_log(path: &Path) -> Self {
        let mut rack = Self::default();
        let Ok(file) = std::fs::File::open(path) else {
            return rack;
        };
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            // Most of a log is streamed text, which counts for nothing here.
            if line.starts_with("{\"kind\":\"token\"")
                || line.starts_with("{\"kind\":\"reasoning\"")
            {
                continue;
            }
            if let Ok(ev) = serde_json::from_str::<AgentEvent>(&line) {
                rack.apply(&ev);
            }
        }
        rack.hat = None;
        rack.switched = None;
        rack
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::FileDiff;

    fn started(role: Role) -> AgentEvent {
        AgentEvent::TurnStarted {
            turn: 1,
            role,
            at: 0,
        }
    }

    fn edit(path: &str, added: usize, removed: usize) -> AgentEvent {
        AgentEvent::ToolResult {
            id: "t".into(),
            output: String::new(),
            is_error: false,
            duration_ms: None,
            diff: Some(Box::new(FileDiff {
                path: path.into(),
                created: false,
                added,
                removed,
                hunks: Vec::new(),
                elided: 0,
            })),
        }
    }

    #[test]
    fn each_hat_counts_its_own() {
        let mut r = Rack::default();
        for ev in [
            started(Role::Plan),
            AgentEvent::Planned { approved: true },
            started(Role::Build),
            edit("a.rs", 8, 1),
            started(Role::Build),
            edit("a.rs", 5, 1),
            edit("b.rs", 2, 0),
        ] {
            r.apply(&ev);
        }
        assert_eq!(r.of(Role::Plan).turns, 1);
        assert_eq!(r.of(Role::Plan).plans_approved, 1);
        let b = r.of(Role::Build);
        assert_eq!((b.turns, b.files.len(), b.added, b.removed), (2, 2, 15, 2));
        assert!(!r.worn(Role::Audit));
        // A session from before: a turn in the test hat counts as build's.
        r.apply(&AgentEvent::TurnStarted {
            turn: 9,
            role: Role::Crew,
            at: 0,
        });
        assert_eq!(r.of(Role::Build).turns, 3);
    }

    #[test]
    fn an_edit_outside_the_build_hat_is_not_the_builds() {
        let mut r = Rack::default();
        r.apply(&started(Role::Plan));
        r.apply(&edit("notes/plan.md", 4, 0));
        assert!(r.of(Role::Build).files.is_empty());
        // A failed edit changed nothing.
        r.apply(&started(Role::Build));
        let AgentEvent::ToolResult { diff, .. } = edit("a.rs", 3, 0) else {
            unreachable!()
        };
        r.apply(&AgentEvent::ToolResult {
            id: "t".into(),
            output: "error".into(),
            is_error: true,
            duration_ms: None,
            diff,
        });
        assert_eq!(r.of(Role::Build).added, 0);
    }

    #[test]
    fn a_plan_built_in_the_turn_it_was_approved_in_is_a_build_turn() {
        let mut r = Rack::default();
        r.apply(&started(Role::Plan));
        r.apply(&AgentEvent::Planned { approved: true });
        r.apply(&AgentEvent::ModeChanged { role: Role::Build });
        assert_eq!(r.of(Role::Build).turns, 0, "nothing built yet");
        r.apply(&edit("a.rs", 1, 0));
        r.apply(&edit("b.rs", 1, 0));
        assert_eq!(r.of(Role::Build).turns, 1);
        // A mode change that a turn of its own follows is counted once.
        r.apply(&AgentEvent::ModeChanged { role: Role::Plan });
        r.apply(&started(Role::Plan));
        r.apply(&edit("notes/a.md", 1, 0));
        assert_eq!(r.of(Role::Plan).turns, 2);
    }

    #[test]
    fn a_log_adds_up_to_what_the_events_did() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let events = [
            started(Role::Build),
            AgentEvent::Token { text: "hi".into() },
            edit("a.rs", 2, 1),
            started(Role::Plan),
        ];
        let mut live = Rack::default();
        let mut text = String::new();
        for ev in &events {
            live.apply(ev);
            text.push_str(&serde_json::to_string(ev).unwrap());
            text.push('\n');
        }
        text.push_str("not an event\n");
        std::fs::write(&path, text).unwrap();
        let read = Rack::from_log(&path);
        assert_eq!(read.of(Role::Build), live.of(Role::Build));
        assert_eq!(read.of(Role::Plan), live.of(Role::Plan));
        assert_eq!(Rack::from_log(&dir.path().join("none")), Rack::default());
        // An older log: a turn in the audit mode (`review` before 0.16), a
        // scribe turn, and the audit's own events, which are gone. The turns
        // are counted apart from plan's and build's, and the rest is skipped.
        let old = dir.path().join("old.jsonl");
        std::fs::write(
            &old,
            "{\"kind\":\"turn_started\",\"turn\":1,\"role\":\"review\"}\n\
             {\"kind\":\"audited\",\"model\":\"m\",\"verdict\":true,\"headline\":\"✓\"}\n\
             {\"kind\":\"turn_started\",\"turn\":2,\"role\":\"scribe\"}\n\
             {\"kind\":\"turn_started\",\"turn\":3,\"role\":\"build\"}\n",
        )
        .unwrap();
        let old = Rack::from_log(&old);
        assert_eq!(old.of(Role::Audit).turns, 2);
        assert_eq!(
            (old.of(Role::Plan).turns, old.of(Role::Build).turns),
            (0, 1)
        );
        assert_eq!(old.turn_hats(), [Role::Audit, Role::Scribe, Role::Build]);
    }
}
