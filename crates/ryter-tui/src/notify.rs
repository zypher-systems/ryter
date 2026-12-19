//! Desktop notifications from the terminal (0.78.0, `[ui] notify`).
//!
//! Whether one is due, and its words, are ryter-app's
//! ([`ryter_app::notify`]), the same the window goes by. Here it reaches the
//! terminal, with one sequence chosen by the terminal it is ([`Term`]):
//! OSC 9 (iTerm2, WezTerm, kitty, Windows Terminal, Ghostty, and any
//! terminal not known) or OSC 777 (foot, VTE's terminals, urxvt), never
//! both, since a terminal that knows both would show two notifications.
//! A terminal known not to parse OSC (the Linux console, `dumb`) gets no
//! sequence at all: it would print the payload over the screen. A plain
//! `BEL` follows in every case, which most terminals turn into an urgent
//! window or a flash. Inside tmux the OSC goes through its passthrough
//! (`allow-passthrough on`); the bell reaches tmux as itself.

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

/// Which notification sequence a terminal takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Osc {
    /// `ESC ] 9 ; text BEL`.
    Nine,
    /// `ESC ] 777 ; notify ; title ; body BEL`.
    SevenSevenSeven,
    /// None: the terminal would print it. The bell alone.
    Bell,
}

/// The terminal Ryter runs in, as far as notifications go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Term {
    pub osc: Osc,
    /// Inside tmux: the OSC goes through its passthrough.
    pub tmux: bool,
}

impl Term {
    /// This process's terminal, from its environment.
    pub fn detect() -> Term {
        Term::from_env(|k| std::env::var(k).ok())
    }

    /// The terminal `var` describes (an environment lookup). A variable set
    /// to the empty string counts as unset.
    pub fn from_env(var: impl Fn(&str) -> Option<String>) -> Term {
        let get = |k: &str| var(k).filter(|v| !v.is_empty());
        let tmux = get("TMUX").is_some();
        let term = get("TERM").unwrap_or_default();
        let program = get("TERM_PROGRAM").unwrap_or_default();
        // Terminals that print an OSC they can't parse. Inside tmux, TERM
        // is tmux's own, so this only catches a console outside it.
        let no_osc = term.is_empty()
            || term == "dumb"
            || term == "linux"
            || term.starts_with("linux-")
            || term.starts_with("vt")
            || term.starts_with("cons");
        // Terminals that take OSC 9. Checked before OSC 777's: some of
        // them take both, and one is enough. The `*_PANE`/`*_ID` markers
        // survive into tmux from the terminal that started it.
        let nine = matches!(
            program.as_str(),
            "iTerm.app" | "WezTerm" | "ghostty" | "WarpTerminal"
        ) || term == "xterm-kitty"
            || term == "xterm-ghostty"
            || [
                "ITERM_SESSION_ID",
                "WEZTERM_PANE",
                "KITTY_WINDOW_ID",
                "GHOSTTY_RESOURCES_DIR",
                "WT_SESSION",
            ]
            .iter()
            .any(|k| get(k).is_some());
        // Terminals that take OSC 777 and not OSC 9.
        let seven =
            term.starts_with("foot") || term.starts_with("rxvt") || get("VTE_VERSION").is_some();
        let osc = if nine {
            Osc::Nine
        } else if no_osc && !tmux {
            Osc::Bell
        } else if seven {
            Osc::SevenSevenSeven
        } else {
            Osc::Nine
        };
        Term { osc, tmux }
    }
}

/// The bytes that notify `note` in `term`: its one OSC, then `BEL`.
pub fn sequences(note: &Note, term: Term) -> Vec<u8> {
    let title = clean(&note.title);
    let body = clean(&note.body);
    let seq = match term.osc {
        Osc::Nine => Some(format!("\x1b]9;{title}: {body}\x07")),
        Osc::SevenSevenSeven => Some(format!("\x1b]777;notify;{title};{body}\x07")),
        Osc::Bell => None,
    };
    let mut out = String::new();
    if let Some(seq) = seq {
        if term.tmux {
            out.push_str(&tmux_wrap(&seq));
        } else {
            out.push_str(&seq);
        }
    }
    out.push('\x07');
    out.into_bytes()
}

/// Write `note` to the terminal `out` is, and flush it.
pub fn send(out: &mut impl Write, note: &Note, term: Term) -> std::io::Result<()> {
    out.write_all(&sequences(note, term))?;
    out.flush()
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
    term: Term,
) -> bool {
    let mut sent = false;
    for alert in alerts.drain(..) {
        if ryter_app::notify::wanted(ui, focused, alert) {
            let _ = send(out, &ryter_app::notify::note(alert, session), term);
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

    const NINE: Term = Term {
        osc: Osc::Nine,
        tmux: false,
    };

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn osc_9_is_one_sequence_then_a_bell() {
        let n = note(Alert::Done, "fix it");
        let got = String::from_utf8(sequences(&n, NINE)).unwrap();
        assert_eq!(got, "\x1b]9;Ryter · fix it: The turn is done.\x07\x07");
    }

    #[test]
    fn osc_777_is_one_sequence_then_a_bell() {
        let n = note(Alert::Done, "fix it");
        let t = Term {
            osc: Osc::SevenSevenSeven,
            tmux: false,
        };
        let got = String::from_utf8(sequences(&n, t)).unwrap();
        assert_eq!(
            got,
            "\x1b]777;notify;Ryter · fix it;The turn is done.\x07\x07"
        );
    }

    #[test]
    fn a_console_gets_the_bell_alone() {
        let n = note(Alert::Done, "fix it");
        let t = Term {
            osc: Osc::Bell,
            tmux: false,
        };
        assert_eq!(sequences(&n, t), b"\x07");
    }

    #[test]
    fn tmux_passes_the_osc_through_and_rings_its_own_bell() {
        let n = note(Alert::Question, "");
        let t = Term {
            osc: Osc::Nine,
            tmux: true,
        };
        let got = String::from_utf8(sequences(&n, t)).unwrap();
        assert_eq!(
            got,
            "\x1bPtmux;\x1b\x1b]9;Ryter: A question is waiting for you.\x07\x1b\\\x07"
        );
    }

    #[test]
    fn a_session_name_cannot_break_out_of_the_sequence() {
        let n = Note {
            title: "Ryter · a\x07b\x1b]0;evil\x1b\\;c".into(),
            body: "x;y\nz".into(),
        };
        let got = String::from_utf8(sequences(&n, NINE)).unwrap();
        assert_eq!(got, "\x1b]9;Ryter · ab]0,evil\\,c: x,yz\x07\x07");
        let t = Term {
            osc: Osc::SevenSevenSeven,
            tmux: false,
        };
        let got = String::from_utf8(sequences(&n, t)).unwrap();
        assert_eq!(got, "\x1b]777;notify;Ryter · ab]0,evil\\,c;x,yz\x07\x07");
    }

    #[test]
    fn each_terminal_gets_one_sequence() {
        let cases: &[(&[(&str, &str)], Osc)] = &[
            // Terminals that take both get OSC 9 alone.
            (
                &[("TERM", "xterm-ghostty"), ("TERM_PROGRAM", "ghostty")],
                Osc::Nine,
            ),
            (
                &[("TERM", "xterm-256color"), ("TERM_PROGRAM", "WezTerm")],
                Osc::Nine,
            ),
            (&[("TERM", "xterm-kitty")], Osc::Nine),
            (
                &[("TERM", "xterm-256color"), ("TERM_PROGRAM", "iTerm.app")],
                Osc::Nine,
            ),
            (
                &[("TERM", "xterm-256color"), ("WT_SESSION", "x")],
                Osc::Nine,
            ),
            // OSC 777's own.
            (&[("TERM", "foot")], Osc::SevenSevenSeven),
            (&[("TERM", "rxvt-unicode-256color")], Osc::SevenSevenSeven),
            (
                &[("TERM", "xterm-256color"), ("VTE_VERSION", "7800")],
                Osc::SevenSevenSeven,
            ),
            // Not known: OSC 9, which a terminal ignores if it doesn't know it.
            (&[("TERM", "xterm-256color")], Osc::Nine),
            // Consoles that would print it: the bell alone.
            (&[("TERM", "linux")], Osc::Bell),
            (&[("TERM", "dumb")], Osc::Bell),
            (&[("TERM", "vt100")], Osc::Bell),
            (&[], Osc::Bell),
            (&[("TERM", "")], Osc::Bell),
        ];
        for (vars, want) in cases {
            let t = Term::from_env(env(vars));
            assert_eq!(t.osc, *want, "{vars:?}");
            assert!(!t.tmux, "{vars:?}");
        }
    }

    #[test]
    fn inside_tmux_the_outer_terminal_decides() {
        let t = Term::from_env(env(&[
            ("TERM", "tmux-256color"),
            ("TMUX", "/tmp/tmux-1000/default,1,0"),
            ("TERM_PROGRAM", "tmux"),
            ("WEZTERM_PANE", "3"),
        ]));
        assert_eq!(
            t,
            Term {
                osc: Osc::Nine,
                tmux: true
            }
        );
        let t = Term::from_env(env(&[
            ("TERM", "screen-256color"),
            ("TMUX", "x"),
            ("VTE_VERSION", "7800"),
        ]));
        assert_eq!(t.osc, Osc::SevenSevenSeven);
        assert!(t.tmux);
        // An empty TMUX is not tmux.
        assert!(!Term::from_env(env(&[("TERM", "foot"), ("TMUX", "")])).tmux);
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
            NINE,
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
            NINE,
        );
        assert!(sent);
        let got = String::from_utf8(out).unwrap();
        assert!(got.contains("\x1b]9;Ryter: A question is waiting for you.\x07"));
        assert!(got.contains("\x1b]9;Ryter: The turn is done.\x07"));
        assert_eq!(got.matches("\x1b]").count(), 2, "one OSC each");
        assert!(!got.contains("\x1b]777;"));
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
                NINE,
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
