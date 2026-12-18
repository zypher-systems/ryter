//! Desktop notifications, opt-in (0.78.0): `[ui] notify` and `[ui]
//! notify_unfocused_only`. Off by default (the user's 2026-10-04 ruling).
//!
//! Both screens ask [`wanted`] whether an alert is due and say it in the
//! words [`note`] gives. How it reaches the person is each screen's own:
//! the TUI writes OSC 9 and OSC 777 with a bell, the window asks for the
//! window manager's attention and shows a native notification.

use ryter_core::AgentEvent;
use ryter_core::config::{NOTIFY_LEVELS, UiConfig};

/// What `[ui] notify` takes, in the order both screens list them.
pub const LEVELS: [&str; 3] = NOTIFY_LEVELS;

/// The notify row's name, the same in both screens.
pub const NOTIFY_ROW: &str = "notify";

/// The "only when unfocused" row's name, the same in both screens.
pub const UNFOCUSED_ROW: &str = "only when unfocused";

/// The title every notification carries.
pub const TITLE: &str = "Ryter";

/// What each [`LEVELS`] value does, in the words both screens show beside
/// the row.
pub fn level_note(value: &str) -> &'static str {
    match Level::parse(value) {
        Level::Off => "no desktop notifications",
        Level::Question => "a desktop notification when a question waits for you",
        Level::QuestionDone => {
            "a desktop notification when a question waits for you, and when a turn ends"
        }
    }
}

/// What the "only when unfocused" row does, on or off.
pub fn unfocused_note(on: bool) -> &'static str {
    if on {
        "only while Ryter's terminal or window isn't the one in front; a terminal that doesn't report focus never notifies"
    } else {
        "whether or not Ryter is in front"
    }
}

/// `[ui] notify`, read. Anything it doesn't know is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// No notifications (the default).
    Off,
    /// A question waits.
    Question,
    /// A question waits, or a turn ended.
    QuestionDone,
}

impl Level {
    /// The level a config value names; off for anything else.
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "question" => Self::Question,
            "question+done" | "question-done" | "question,done" => Self::QuestionDone,
            _ => Self::Off,
        }
    }
}

/// Something that may earn a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    /// A question opened and waits for the person: a permission, a plan,
    /// a run file, an `ask_user`, a password.
    Question,
    /// A turn ended on its own.
    Done,
    /// A turn ended on an error.
    Failed,
}

/// Whether `alert` earns a notification under `ui`'s `notify` settings.
/// `focused` is whether the screen is in front: `None` when it isn't
/// known (a terminal that never reported focus), which counts as in
/// front, so "only when unfocused" never alerts someone looking at it.
pub fn wanted(ui: &UiConfig, focused: Option<bool>, alert: Alert) -> bool {
    let earned = match (Level::parse(&ui.notify), alert) {
        (Level::Off, _) => false,
        (Level::Question, a) => a == Alert::Question,
        (Level::QuestionDone, _) => true,
    };
    earned && !(ui.notify_unfocused_only && focused != Some(false))
}

/// A notification's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// `Ryter`, or `Ryter · <the session's name>`.
    pub title: String,
    /// What happened, in a sentence.
    pub body: String,
}

/// The most characters of the session's name a title carries.
const TITLE_NAME_CHARS: usize = 48;

/// The words for `alert` in the session called `session` (empty when it
/// has no name yet), the same in both screens.
pub fn note(alert: Alert, session: &str) -> Note {
    let name = session.trim();
    let title = if name.is_empty() {
        TITLE.to_string()
    } else {
        let mut cut: String = name.chars().take(TITLE_NAME_CHARS).collect();
        if name.chars().count() > TITLE_NAME_CHARS {
            cut.push('…');
        }
        format!("{TITLE} · {cut}")
    };
    let body = match alert {
        Alert::Question => "A question is waiting for you.",
        Alert::Done => "The turn is done.",
        Alert::Failed => "The turn stopped on an error.",
    }
    .to_string();
    Note { title, body }
}

/// Follows a session's events for the end of a turn: a turn the person
/// stopped earns nothing (they are there), one that failed says so.
#[derive(Debug, Default, Clone)]
pub struct TurnWatch {
    stopped: bool,
    failed: bool,
}

impl TurnWatch {
    /// The alert `ev` earns, if any: only a turn's end does.
    pub fn on_event(&mut self, ev: &AgentEvent) -> Option<Alert> {
        match ev {
            AgentEvent::TurnStarted { .. } => {
                *self = Self::default();
                None
            }
            AgentEvent::Cancelled => {
                self.stopped = true;
                None
            }
            AgentEvent::Error { turn: true, .. } => {
                self.failed = true;
                None
            }
            AgentEvent::TurnFinished { .. } => {
                let alert = match (self.stopped, self.failed) {
                    (true, _) => None,
                    (false, true) => Some(Alert::Failed),
                    (false, false) => Some(Alert::Done),
                };
                *self = Self::default();
                alert
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui(notify: &str, unfocused_only: bool) -> UiConfig {
        UiConfig {
            notify: notify.into(),
            notify_unfocused_only: unfocused_only,
            ..UiConfig::default()
        }
    }

    const ALL: [Alert; 3] = [Alert::Question, Alert::Done, Alert::Failed];

    #[test]
    fn the_default_notifies_nothing() {
        let d = UiConfig::default();
        assert_eq!(d.notify, "off");
        assert!(d.notify_unfocused_only);
        for focused in [None, Some(true), Some(false)] {
            for a in ALL {
                assert!(!wanted(&d, focused, a), "{a:?} {focused:?}");
            }
        }
    }

    #[test]
    fn question_and_done_unfocused_both_notify() {
        let u = ui("question+done", true);
        for a in ALL {
            assert!(wanted(&u, Some(false), a), "{a:?}");
        }
    }

    #[test]
    fn question_alone_leaves_the_turns_end_out() {
        let u = ui("question", true);
        assert!(wanted(&u, Some(false), Alert::Question));
        assert!(!wanted(&u, Some(false), Alert::Done));
        assert!(!wanted(&u, Some(false), Alert::Failed));
    }

    #[test]
    fn focused_with_unfocused_only_notifies_nothing() {
        let u = ui("question+done", true);
        for a in ALL {
            assert!(!wanted(&u, Some(true), a), "{a:?}");
            // Focus never reported counts as in front.
            assert!(!wanted(&u, None, a), "{a:?}");
        }
    }

    #[test]
    fn focused_notifies_when_unfocused_only_is_off() {
        let u = ui("question+done", false);
        for focused in [None, Some(true), Some(false)] {
            assert!(wanted(&u, focused, Alert::Done), "{focused:?}");
        }
    }

    #[test]
    fn an_unknown_level_is_off() {
        assert_eq!(Level::parse("loud"), Level::Off);
        assert_eq!(Level::parse(" Question+Done "), Level::QuestionDone);
        assert!(!wanted(&ui("loud", false), Some(false), Alert::Question));
    }

    #[test]
    fn the_words_name_the_session() {
        let n = note(Alert::Question, "");
        assert_eq!(n.title, "Ryter");
        assert_eq!(n.body, "A question is waiting for you.");
        let n = note(Alert::Done, "fix the parser");
        assert_eq!(n.title, "Ryter · fix the parser");
        assert_eq!(n.body, "The turn is done.");
        let long = "x".repeat(100);
        let n = note(Alert::Failed, &long);
        assert_eq!(n.title.chars().count(), "Ryter · ".chars().count() + 49);
        assert!(n.title.ends_with('…'));
    }

    #[test]
    fn every_level_has_its_note() {
        for l in LEVELS {
            assert!(!level_note(l).is_empty());
        }
        assert_ne!(level_note("question"), level_note("question+done"));
        assert_ne!(unfocused_note(true), unfocused_note(false));
    }

    #[test]
    fn a_turn_ends_done_failed_or_stopped() {
        let started = AgentEvent::TurnStarted {
            turn: 1,
            role: ryter_core::Role::Build,
            at: 0,
        };
        let finished = AgentEvent::TurnFinished {
            turn: 1,
            tools: 0,
            duration_ms: 1,
        };
        let mut w = TurnWatch::default();
        assert_eq!(w.on_event(&started), None);
        assert_eq!(w.on_event(&finished), Some(Alert::Done));

        w.on_event(&started);
        w.on_event(&AgentEvent::Error {
            message: "boom".into(),
            turn: true,
        });
        assert_eq!(w.on_event(&finished), Some(Alert::Failed));

        w.on_event(&started);
        w.on_event(&AgentEvent::Cancelled);
        assert_eq!(w.on_event(&finished), None);

        // Another piece of work failing is not the turn's failure.
        w.on_event(&started);
        w.on_event(&AgentEvent::Error {
            message: "stop failed".into(),
            turn: false,
        });
        assert_eq!(w.on_event(&finished), Some(Alert::Done));
    }
}
