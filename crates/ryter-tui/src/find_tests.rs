//! Finding things in the terminal (0.76.0): `Ctrl+F` in the open
//! conversation, the `/sessions` filter's search of what was said, and
//! pinning and archiving from the list.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ryter_core::{AgentEvent, Role, Session};

use crate::action::{Action, PanelId, SessionsMode};
use crate::draw::{render_buffer, render_hit, render_to_string};
use crate::panel::{self, PanelEnv};
use crate::theme::Theme;
use crate::view::View;

fn view() -> View {
    let mut v = View::new("c".into(), "m".into(), "~/proj".into());
    v.ui.timestamps = false;
    v.username = "dusty".into();
    v.has_key = true;
    v.panel_visible = false;
    v
}

fn turn(v: &mut View, n: u64, asked: &str, answer: &str) {
    let _ = v.submit_user(asked.into(), asked.into());
    crate::run_events_apply(
        v,
        AgentEvent::TurnStarted {
            turn: n,
            role: Role::Build,
            at: 0,
        },
    );
    v.on_token(answer);
    crate::run_events_apply(
        v,
        AgentEvent::TurnFinished {
            turn: n,
            tools: 0,
            duration_ms: 1000,
        },
    );
}

/// Three turns, the first far above the screen: a long middle answer.
fn three_turns() -> View {
    let mut v = view();
    turn(
        &mut v,
        1,
        "where is the parser?",
        "The parser lives in src/parse.rs, next to the lexer.",
    );
    let filler: String = (0..80)
        .map(|i| format!("line {i} of the plan\n\n"))
        .collect();
    turn(&mut v, 2, "write out the plan", &filler);
    turn(
        &mut v,
        3,
        "and the PARSER tests?",
        "Parser tests are in tests/parse.rs.",
    );
    v
}

fn press(v: &mut View, code: KeyCode, mods: KeyModifiers) -> Action {
    crate::run_keys_handle(v, KeyEvent::new(code, mods))
}

fn typed(v: &mut View, text: &str) {
    for c in text.chars() {
        let mods = if c.is_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        press(v, KeyCode::Char(c), mods);
    }
}

/// The frame as the loop draws it: a jump scrolls first.
fn drawn(v: &mut View, w: u16, h: u16) -> String {
    let hit = render_hit(v, w, h);
    crate::find::settle(v, hit.chat, Theme::truecolor_dark());
    render_to_string(v, w, h)
}

fn at(v: &View) -> (Option<usize>, usize) {
    crate::find::position(v)
}

/// The acceptance check in the terminal: Ctrl+F finds a word, and Enter,
/// `n` and `N` jump through its matches, round the ends; the match in a
/// folded turn far above is opened and brought into sight, marked; Esc
/// closes, and nothing typed for the bar reaches the prompt.
#[test]
fn ctrl_f_jumps_through_the_matches() {
    let mut v = three_turns();
    let shown = drawn(&mut v, 100, 30);
    assert!(!shown.contains("lives in src/parse.rs"), "turn 1 is folded");
    assert_eq!(
        press(&mut v, KeyCode::Char('f'), KeyModifiers::CONTROL),
        Action::None
    );
    assert!(v.find.as_ref().is_some_and(|f| f.editing));
    typed(&mut v, "parser");
    assert!(v.composer.is_empty(), "the bar has the keys");
    // Four matches, case-insensitively: the bar starts on the newest.
    assert_eq!(at(&v), (Some(4), 4));
    let shown = drawn(&mut v, 100, 30);
    assert!(shown.contains("find parser"), "{shown}");
    assert!(shown.contains("4 of 4"), "{shown}");
    assert!(shown.contains("enter next"), "{shown}");
    // Enter goes on, round the end to the first, in folded turn 1.
    press(&mut v, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(at(&v), (Some(1), 4));
    let shown = drawn(&mut v, 100, 30);
    assert!(shown.contains("1 of 4"), "{shown}");
    assert!(
        shown.contains("lives in src/parse.rs"),
        "the match's turn opens and comes into sight: {shown}"
    );
    // The current match is in the warn colour where it is drawn.
    let theme = Theme::truecolor_dark();
    let buf = render_buffer(&v, 100, 30, theme);
    let marked: String = (0..buf.area.height)
        .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
        .filter(|&(x, y)| buf[(x, y)].bg == theme.warn)
        .map(|(x, y)| buf[(x, y)].symbol().to_string())
        .collect();
    assert_eq!(marked.to_lowercase(), "parser", "{marked}");
    // After Enter, `n` and `N` step; past the first, back to the last.
    press(&mut v, KeyCode::Char('n'), KeyModifiers::NONE);
    assert_eq!(at(&v), (Some(2), 4));
    press(&mut v, KeyCode::Char('N'), KeyModifiers::SHIFT);
    press(&mut v, KeyCode::Char('N'), KeyModifiers::SHIFT);
    assert_eq!(at(&v), (Some(4), 4));
    press(&mut v, KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(at(&v), (Some(3), 4));
    // Any other letter goes back to typing.
    typed(&mut v, "x");
    assert_eq!(at(&v), (None, 0));
    assert!(drawn(&mut v, 100, 30).contains("no match"));
    press(&mut v, KeyCode::Backspace, KeyModifiers::NONE);
    assert_eq!(at(&v), (Some(4), 4));
    // The chat's scroll keys still scroll (every turn whole, so there is
    // somewhere to scroll to).
    press(&mut v, KeyCode::Char('o'), KeyModifiers::CONTROL);
    assert!(v.diffs_expanded);
    drawn(&mut v, 100, 30);
    press(&mut v, KeyCode::PageUp, KeyModifiers::NONE);
    assert!(!v.scroll.follow);
    assert!(v.find.is_some());
    // Shift, Ctrl and Alt with the arrows are the chat's: a line, a
    // turn, an edit to pick. The bar stays on its match; plain ones step.
    let before = at(&v);
    let offset = v.scroll.offset;
    for mods in [
        KeyModifiers::SHIFT,
        KeyModifiers::CONTROL,
        KeyModifiers::ALT,
    ] {
        press(&mut v, KeyCode::Up, mods);
        press(&mut v, KeyCode::Down, mods);
        assert_eq!(at(&v), before, "{mods:?}");
    }
    press(&mut v, KeyCode::Up, KeyModifiers::SHIFT);
    assert_ne!(v.scroll.offset, offset, "Shift+Up scrolls a line");
    press(&mut v, KeyCode::Up, KeyModifiers::NONE);
    assert_ne!(at(&v), before, "plain Up steps");
    press(&mut v, KeyCode::Down, KeyModifiers::NONE);
    assert_eq!(at(&v), before);
    // From the end of a long conversation, the first match is scrolled to.
    press(&mut v, KeyCode::End, KeyModifiers::CONTROL);
    assert!(!drawn(&mut v, 100, 30).contains("lives in src/parse.rs"));
    press(&mut v, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(at(&v), (Some(1), 4));
    let shown = drawn(&mut v, 100, 30);
    assert!(shown.contains("where is the parser?"), "{shown}");
    assert!(!shown.contains("line 40 of the plan"), "{shown}");
    press(&mut v, KeyCode::Char('N'), KeyModifiers::SHIFT);
    let shown = drawn(&mut v, 100, 30);
    assert!(shown.contains("Parser tests are in"), "{shown}");
    // Esc closes it, and the highlights go.
    press(&mut v, KeyCode::Esc, KeyModifiers::NONE);
    assert!(v.find.is_none());
    assert!(v.composer.is_empty());
    let buf = render_buffer(&v, 100, 30, theme);
    assert!(
        !(0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .any(|(x, y)| buf[(x, y)].bg == theme.warn)
    );
    // Ctrl+C closes it too, before it does anything else.
    press(&mut v, KeyCode::Char('f'), KeyModifiers::CONTROL);
    press(&mut v, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(v.find.is_none());
    assert!(v.quit_armed_until.is_none(), "not a step towards quitting");
}

/// Tool rows and notices are not searched, as the sessions' search
/// leaves them out: only what was said.
#[test]
fn ctrl_f_reads_what_was_said() {
    let mut v = three_turns();
    v.system("a note about the parser");
    let all = crate::find::matches(&v, "parser");
    assert_eq!(all.len(), 4);
    // `open_at` lands on the match asked for: a session opened from a
    // search hit shows the same one.
    crate::find::open_at(&mut v, "parser", 1);
    assert_eq!(at(&v), (Some(2), 4));
    assert!(!v.find.as_ref().unwrap().editing);
    crate::find::open_at(&mut v, "parser", 99);
    assert_eq!(at(&v), (Some(4), 4), "past the end, the last");
    // A new session or a resume shuts the bar.
    v.reset_transcript();
    assert!(v.find.is_none());
}

/// A match the wrapping splits over two rows is still the one marked
/// and jumped to: the bar's "1 of 2" is the first in the message, not
/// the next one drawn whole.
#[test]
fn a_wrapped_match_is_the_one_marked() {
    let mut v = view();
    turn(
        &mut v,
        1,
        "where?",
        "yyyyyyyyyyyyyyyyyyyyyyyyyyyparserzzzzzzzzzz then parser there.",
    );
    press(&mut v, KeyCode::Char('f'), KeyModifiers::CONTROL);
    typed(&mut v, "parser");
    press(&mut v, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(at(&v), (Some(1), 2));
    let theme = Theme::truecolor_dark();
    drawn(&mut v, 44, 20);
    let buf = render_buffer(&v, 44, 20, theme);
    let rows: Vec<(u16, String)> = (0..buf.area.height)
        .map(|y| {
            let marked: String = (0..buf.area.width)
                .filter(|&x| buf[(x, y)].bg == theme.warn)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect();
            (y, marked)
        })
        .filter(|(_, m)| !m.is_empty())
        .collect();
    let marked: String = rows.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(marked, "parser", "{rows:?}");
    assert_eq!(rows.len(), 2, "split over two rows: {rows:?}");
    let text = render_to_string(&v, 44, 20);
    let line = text.lines().nth(usize::from(rows[0].0)).unwrap();
    assert!(line.contains("yyyp"), "{line}");
}

fn said(role: &str, content: &str) -> ryter_core::Message {
    ryter_core::Message {
        role: role.into(),
        content: content.into(),
        tool_call_id: None,
        tool_calls: None,
        messages_blocks: None,
        reasoning_details: None,
        parts: Vec::new(),
    }
}

fn saved(home: &Path, cwd: &Path, title: &str, lines: &[(&str, &str)]) -> Session {
    let mut s = Session::create(home, cwd, "c".into(), "m".into()).unwrap();
    for (role, text) in lines {
        s.push_message(said(role, text)).unwrap();
    }
    if !title.is_empty() {
        s.set_title(title).unwrap();
    }
    // `updated_at` is in millis: keep the sessions apart.
    std::thread::sleep(std::time::Duration::from_millis(3));
    s
}

fn legend(v: &View) -> String {
    v.panels.top().map(|p| p.legend(v)).unwrap_or_default()
}

/// The acceptance check for the list: a word from three sessions ago,
/// in no title, is found in what was said, shown with the words around
/// it, and Enter opens that session at the match.
#[test]
fn the_sessions_filter_finds_what_was_said() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let env = PanelEnv {
        home: home.path().to_path_buf(),
        cwd: cwd.path().to_path_buf(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    };
    let old = saved(
        home.path(),
        cwd.path(),
        "slow tests",
        &[
            ("user", "the tests are slow"),
            (
                "assistant",
                "The fixture starts a Postgres container for every test.",
            ),
        ],
    );
    for n in 0..3 {
        saved(
            home.path(),
            cwd.path(),
            &format!("work {n}"),
            &[("user", &format!("unrelated work number {n}"))],
        );
    }
    let mut v = view();
    v.session_id = "another".into();
    let _ = panel::open(&mut v, PanelId::Sessions(SessionsMode::Browse), &env);
    // `p` first asks to pin; the next letter makes it a filter word.
    typed(&mut v, "postgres");
    assert_eq!(v.composer.text(), "postgres");
    let shown = render_to_string(&v, 120, 40);
    assert!(
        shown.contains("no title has \u{201c}postgres\u{201d}"),
        "{shown}"
    );
    assert!(shown.contains("slow tests"), "{shown}");
    assert!(shown.contains("turn 1 · model"), "{shown}");
    assert!(shown.contains("Postgres container"), "{shown}");
    assert!(shown.contains("1 match"), "{shown}");
    assert!(legend(&v).contains("open at the match"), "{}", legend(&v));
    assert_eq!(
        press(&mut v, KeyCode::Enter, KeyModifiers::NONE),
        Action::ResumeAt {
            id: old.meta.id.to_string(),
            query: "postgres".into(),
            nth: 0,
        }
    );
    // A word in a title is a title match, as before.
    let _ = panel::open(&mut v, PanelId::Sessions(SessionsMode::Browse), &env);
    typed(&mut v, "work 2");
    let shown = render_to_string(&v, 120, 40);
    assert!(!shown.contains("no title has"), "{shown}");
    assert!(shown.contains("work 2"), "{shown}");
}

/// `p` pins and `a` archives, each asked first; the row moves at once
/// and the mark goes to the worker. Pinned rows come first and say so;
/// archived ones are under `Tab`. What is saved shows the same way.
#[test]
fn p_pins_and_a_archives() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let env = PanelEnv {
        home: home.path().to_path_buf(),
        cwd: cwd.path().to_path_buf(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    };
    let oldest = saved(home.path(), cwd.path(), "oldest", &[("user", "a")]);
    let middle = saved(home.path(), cwd.path(), "middle", &[("user", "b")]);
    saved(home.path(), cwd.path(), "newest", &[("user", "c")]);
    let mut v = view();
    v.session_id = "another".into();
    let _ = panel::open(&mut v, PanelId::Sessions(SessionsMode::Browse), &env);
    assert!(legend(&v).contains("p pin"), "{}", legend(&v));
    // The oldest, pinned: asked, then first in the list, marked.
    press(&mut v, KeyCode::Down, KeyModifiers::NONE);
    press(&mut v, KeyCode::Down, KeyModifiers::NONE);
    press(&mut v, KeyCode::Char('p'), KeyModifiers::NONE);
    assert!(legend(&v).starts_with("⏎ pin · esc keep"), "{}", legend(&v));
    let shown = render_to_string(&v, 120, 40);
    assert!(shown.contains("pin \u{201c}oldest\u{201d}"), "{shown}");
    assert_eq!(
        press(&mut v, KeyCode::Enter, KeyModifiers::NONE),
        Action::MarkSession {
            dir: oldest.dir.clone(),
            label: "oldest".into(),
            pinned: Some(true),
            archived: None,
        }
    );
    let shown = render_to_string(&v, 120, 40);
    let first = shown.find("pin · oldest").expect("marked");
    assert!(first < shown.find("newest").unwrap(), "{shown}");
    // `Esc` keeps it as it is.
    press(&mut v, KeyCode::Char('a'), KeyModifiers::NONE);
    assert_eq!(
        press(&mut v, KeyCode::Esc, KeyModifiers::NONE),
        Action::None
    );
    assert!(v.panels.top().is_some(), "Esc answered the question only");
    // The middle one, archived: it leaves the list, and Tab shows it.
    press(&mut v, KeyCode::Down, KeyModifiers::NONE);
    press(&mut v, KeyCode::Down, KeyModifiers::NONE);
    press(&mut v, KeyCode::Char('a'), KeyModifiers::NONE);
    assert!(
        render_to_string(&v, 120, 40).contains("archive \u{201c}middle\u{201d}"),
        "the pick is on the middle one"
    );
    assert_eq!(
        press(&mut v, KeyCode::Enter, KeyModifiers::NONE),
        Action::MarkSession {
            dir: middle.dir.clone(),
            label: "middle".into(),
            pinned: None,
            archived: Some(true),
        }
    );
    assert!(!render_to_string(&v, 120, 40).contains("middle"));
    press(&mut v, KeyCode::Tab, KeyModifiers::NONE);
    let shown = render_to_string(&v, 120, 40);
    assert!(shown.contains("archived sessions"), "{shown}");
    assert!(shown.contains("middle"), "{shown}");
    assert!(!shown.contains("newest"), "{shown}");
    assert!(legend(&v).contains("a bring back"), "{}", legend(&v));
    press(&mut v, KeyCode::Tab, KeyModifiers::NONE);
    // As saved: the core's marks, read back by the list.
    Session::mark_at(&oldest.dir, None, Some(true), None).unwrap();
    Session::mark_at(&middle.dir, None, None, Some(true)).unwrap();
    let _ = panel::open(&mut v, PanelId::Sessions(SessionsMode::Browse), &env);
    let shown = render_to_string(&v, 120, 40);
    assert!(shown.contains("pin · oldest"), "{shown}");
    assert!(!shown.contains("middle"), "{shown}");
    assert!(
        shown.find("pin · oldest").unwrap() < shown.find("newest").unwrap(),
        "{shown}"
    );
}

/// Filter words that start with `p` or `a` are typed as written: the
/// question's `y` and `n` are letters of the word, never a yes or a no,
/// and nothing is pinned, archived or deleted on the way.
#[test]
fn p_and_a_words_go_into_the_filter() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let env = PanelEnv {
        home: home.path().to_path_buf(),
        cwd: cwd.path().to_path_buf(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    };
    saved(home.path(), cwd.path(), "oldest", &[("user", "a")]);
    let archived = saved(home.path(), cwd.path(), "middle", &[("user", "b")]);
    saved(home.path(), cwd.path(), "newest", &[("user", "c")]);
    Session::mark_at(&archived.dir, None, None, Some(true)).unwrap();
    let mut v = view();
    v.session_id = "another".into();
    for word in [
        "python",
        "android",
        "pnpm",
        "pytest",
        "ansible",
        "anthropic",
    ] {
        let _ = panel::open(&mut v, PanelId::Sessions(SessionsMode::Browse), &env);
        for c in word.chars() {
            let a = press(&mut v, KeyCode::Char(c), KeyModifiers::NONE);
            assert_eq!(a, Action::None, "{word}: {c} did something");
        }
        assert_eq!(v.composer.text(), word);
        // Enter is no yes to a question left over: nothing is asked.
        let a = press(&mut v, KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            !matches!(a, Action::DeleteSession(_) | Action::MarkSession { .. }),
            "{word}: {a:?}"
        );
        v.composer.clear();
        v.panels.clear();
    }
    // The archived list pins nothing: `p` starts the word there too.
    let _ = panel::open(&mut v, PanelId::Sessions(SessionsMode::Browse), &env);
    press(&mut v, KeyCode::Tab, KeyModifiers::NONE);
    typed(&mut v, "postgres");
    assert_eq!(v.composer.text(), "postgres");
}
