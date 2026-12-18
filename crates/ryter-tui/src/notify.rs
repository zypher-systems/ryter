//! Desktop notifications from the terminal (0.78.0, `[ui] notify`).
//!
//! Whether one is due, and its words, are ryter-app's
//! ([`ryter_app::notify`]), the same the window goes by. Here it reaches the
//! terminal: OSC 9 (iTerm2, WezTerm, kitty, Windows Terminal, ghostty),
//! OSC 777 (foot, VTE's terminals, urxvt) and a plain `BEL` after them for
//! a terminal that knows neither, which most turn into an urgent window or
//! a flash. A terminal ignores an OSC it doesn't know. Inside tmux the two
//! OSCs go through its passthrough (`allow-passthrough on`); the bell
//! reaches tmux as itself.

use std::io::Write;

use ryter_app::notify::Note;

/// The most characters of a notification's title or body sent.
const MOST_CHARS: usize = 200;

/// `text` as it may go inside an OSC: no control characters (they would
/// end the sequence or start another) and no `;` (OSC 777 splits on it),
/// cut to [`MOST_CHARS`].
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .map(|c| if c == ';' { ',' } else { c })
        .take(MOST_CHARS)
        .collect()
}

/// An OSC wrapped for tmux's passthrough: every `ESC` in it doubled.
fn tmux_wrap(seq: &str) -> String {
    format!("\x1bPtmux;{}\x1b\\", seq.replace('\x1b', "\x1b\x1b"))
}

/// The bytes that notify `note`: OSC 9, OSC 777, then `BEL`.
pub fn sequences(note: &Note, tmux: bool) -> Vec<u8> {
    let title = clean(&note.title);
    let body = clean(&note.body);
    let osc9 = format!("\x1b]9;{title}: {body}\x07");
    let osc777 = format!("\x1b]777;notify;{title};{body}\x07");
    let mut out = String::new();
    for seq in [osc9, osc777] {
        if tmux {
            out.push_str(&tmux_wrap(&seq));
        } else {
            out.push_str(&seq);
        }
    }
    out.push('\x07');
    out.into_bytes()
}

/// Write `note` to the terminal `out` is, and flush it.
pub fn send(out: &mut impl Write, note: &Note, tmux: bool) -> std::io::Result<()> {
    out.write_all(&sequences(note, tmux))?;
    out.flush()
}

/// Whether this terminal runs inside tmux.
pub fn in_tmux() -> bool {
    std::env::var_os("TMUX").is_some_and(|v| !v.is_empty())
}

/// What the loop writes for the alerts that came in: each one `[ui]`
/// wants, given whether the terminal is in front. Returns whether any was
/// written (its `BEL` rings: a `[ui] bell` this tick need not as well).
pub fn flush_alerts(
    out: &mut impl Write,
    alerts: &mut Vec<ryter_app::notify::Alert>,
    ui: &ryter_core::config::UiConfig,
    focused: Option<bool>,
    session: &str,
    tmux: bool,
) -> bool {
    let mut sent = false;
    for alert in alerts.drain(..) {
        if ryter_app::notify::wanted(ui, focused, alert) {
            let _ = send(out, &ryter_app::notify::note(alert, session), tmux);
            sent = true;
        }
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;
    use ryter_app::notify::{Alert, note};
    use ryter_core::config::UiConfig;

    fn ui(notify: &str, unfocused_only: bool) -> UiConfig {
        UiConfig {
            notify: notify.into(),
            notify_unfocused_only: unfocused_only,
            ..UiConfig::default()
        }
    }

    #[test]
    fn the_sequences_are_osc_9_and_777_then_a_bell() {
        let n = note(Alert::Done, "fix it");
        let got = String::from_utf8(sequences(&n, false)).unwrap();
        assert_eq!(
            got,
            "\x1b]9;Ryter · fix it: The turn is done.\x07\
             \x1b]777;notify;Ryter · fix it;The turn is done.\x07\
             \x07"
        );
    }

    #[test]
    fn tmux_passes_the_oscs_through_and_rings_its_own_bell() {
        let n = note(Alert::Question, "");
        let got = String::from_utf8(sequences(&n, true)).unwrap();
        assert_eq!(
            got,
            "\x1bPtmux;\x1b\x1b]9;Ryter: A question is waiting for you.\x07\x1b\\\
             \x1bPtmux;\x1b\x1b]777;notify;Ryter;A question is waiting for you.\x07\x1b\\\
             \x07"
        );
    }

    #[test]
    fn a_session_name_cannot_break_out_of_the_sequence() {
        let n = Note {
            title: "Ryter · a\x07b\x1b]0;evil\x1b\\;c".into(),
            body: "x;y\nz".into(),
        };
        let got = String::from_utf8(sequences(&n, false)).unwrap();
        assert_eq!(
            got,
            "\x1b]9;Ryter · ab]0,evil\\,c: x,yz\x07\
             \x1b]777;notify;Ryter · ab]0,evil\\,c;x,yz\x07\
             \x07"
        );
    }

    #[test]
    fn the_default_writes_nothing() {
        let mut out = Vec::new();
        let mut alerts = vec![Alert::Question, Alert::Done, Alert::Failed];
        let sent = flush_alerts(
            &mut out,
            &mut alerts,
            &UiConfig::default(),
            Some(false),
            "",
            false,
        );
        assert!(!sent);
        assert!(out.is_empty());
        assert!(alerts.is_empty(), "the alerts are used up either way");
    }

    #[test]
    fn question_and_done_unfocused_write_both() {
        let mut out = Vec::new();
        let mut alerts = vec![Alert::Question, Alert::Done];
        let sent = flush_alerts(
            &mut out,
            &mut alerts,
            &ui("question+done", true),
            Some(false),
            "",
            false,
        );
        assert!(sent);
        let got = String::from_utf8(out).unwrap();
        assert!(got.contains("\x1b]9;Ryter: A question is waiting for you.\x07"));
        assert!(got.contains("\x1b]9;Ryter: The turn is done.\x07"));
        assert_eq!(got.matches("\x1b]777;notify;").count(), 2);
    }

    #[test]
    fn focused_with_unfocused_only_writes_nothing() {
        let mut out = Vec::new();
        for focused in [Some(true), None] {
            let mut alerts = vec![Alert::Question, Alert::Done];
            let sent = flush_alerts(
                &mut out,
                &mut alerts,
                &ui("question+done", true),
                focused,
                "",
                false,
            );
            assert!(!sent);
        }
        assert!(out.is_empty());
    }
}

#[cfg(test)]
mod event_tests {
    use ryter_app::notify::Alert;
    use ryter_core::{AgentEvent, Role};

    use crate::view::View;

    /// A turn that ends on its own leaves a done alert for the loop; one the
    /// person stopped leaves none.
    #[test]
    fn a_turns_end_waits_for_the_loop() {
        let mut v = View::new("c".into(), "m".into(), "~/p".into());
        let started = || AgentEvent::TurnStarted {
            turn: 1,
            role: Role::Build,
            at: 0,
        };
        let finished = || AgentEvent::TurnFinished {
            turn: 1,
            tools: 0,
            duration_ms: 5,
        };
        crate::run::events::apply(&mut v, started());
        crate::run::events::apply(&mut v, finished());
        assert_eq!(v.alerts, vec![Alert::Done]);
        v.alerts.clear();
        crate::run::events::apply(&mut v, started());
        crate::run::events::apply(&mut v, AgentEvent::Cancelled);
        crate::run::events::apply(&mut v, finished());
        assert!(v.alerts.is_empty());
    }
}
