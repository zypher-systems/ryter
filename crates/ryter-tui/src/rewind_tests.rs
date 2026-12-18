//! Rewind, fork, checkpoints and export in the terminal (0.73.0), driven
//! through the keys and the real worker: the worker runs with no
//! connection set up, so nothing is ever sent to a model.

use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ryter_app::Work;
use ryter_core::rewind::{CheckpointInfo, ExportFormat, RewindScope, TurnInfo};
use ryter_core::{AgentEvent, Message, Session};

use crate::action::{Action, PanelId, SessionsMode};
use crate::panel::{self, Notice, PanelEnv};
use crate::run::events::apply;
use crate::run::keys::handle;
use crate::run::{fill_view_from_session, rewind_work};
use crate::view::View;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn view() -> View {
    let mut v = View::new("openrouter".into(), "m".into(), "~/p".into());
    v.ui.timestamps = false;
    v.now_ms = 10_000;
    v
}

fn turn(n: u64, rewindable: bool) -> TurnInfo {
    TurnInfo {
        number: n,
        message: rewindable.then_some(n as usize * 2),
        text: format!("ask {n}"),
        rewindable,
        checkpoint: None,
    }
}

fn top(v: &View) -> Option<&'static str> {
    v.panels.top().map(|p| p.kind())
}

/// Esc Esc opens the picker on an empty prompt with no turn running; an
/// Esc that clears a draft, stops a turn or drops a queued message is not
/// the first of the two, a key between them breaks the pair, and the
/// second must come within half a second.
#[test]
fn esc_esc_opens_the_rewind_picker_only_when_nothing_else_is_meant() {
    let mut v = view();
    assert_eq!(handle(&mut v, key(KeyCode::Esc)), Action::None);
    assert_eq!(
        handle(&mut v, key(KeyCode::Esc)),
        Action::OpenPanel(PanelId::Rewind)
    );

    // Too slow: the second arms again instead.
    let mut v = view();
    handle(&mut v, key(KeyCode::Esc));
    v.now_ms += 600;
    assert_eq!(handle(&mut v, key(KeyCode::Esc)), Action::None);

    // A draft: the first Esc clears it and counts for nothing.
    let mut v = view();
    v.composer.set_text("draft");
    assert_eq!(handle(&mut v, key(KeyCode::Esc)), Action::None);
    assert!(v.composer.is_empty());
    assert_eq!(handle(&mut v, key(KeyCode::Esc)), Action::None);
    assert_eq!(
        handle(&mut v, key(KeyCode::Esc)),
        Action::OpenPanel(PanelId::Rewind)
    );

    // A key between the two breaks the pair.
    let mut v = view();
    handle(&mut v, key(KeyCode::Esc));
    handle(&mut v, key(KeyCode::Char('a')));
    handle(&mut v, key(KeyCode::Backspace));
    assert_eq!(handle(&mut v, key(KeyCode::Esc)), Action::None);

    // A turn running: Esc stops it, and the next one is no rewind.
    let mut v = view();
    let _ = v.submit_user("go".into(), "go".into());
    assert_eq!(handle(&mut v, key(KeyCode::Esc)), Action::Cancel);
    v.cancelling = true;
    assert_eq!(handle(&mut v, key(KeyCode::Esc)), Action::None);
    assert_eq!(handle(&mut v, key(KeyCode::Esc)), Action::None);

    // A queued message is dropped first, one per Esc.
    let mut v = view();
    let _ = v.submit_user("go".into(), "go".into());
    let _ = v.queue_user("later".into(), "later".into());
    assert_eq!(handle(&mut v, key(KeyCode::Esc)), Action::None);
    assert_eq!(handle(&mut v, key(KeyCode::Esc)), Action::Cancel);
}

/// The picker lists the turns newest first, the compacted ones greyed and
/// passed over; a turn picked, the three choices and the cache warning,
/// and the choice is the rewind sent.
#[test]
fn the_picker_greys_compacted_turns_and_sends_the_choice() {
    let mut v = view();
    let then = panel::open(&mut v, PanelId::Rewind, &env(Path::new("/tmp")));
    assert_eq!(then, Action::ListTurns);
    apply(
        &mut v,
        AgentEvent::Turns {
            items: vec![turn(1, false), turn(2, true), turn(3, true)],
        },
    );
    let shown = crate::render_to_string(&v, 120, 40);
    assert!(shown.contains("ask 3"), "{shown}");
    let row1 = shown.lines().find(|l| l.contains("ask 1")).unwrap();
    assert!(row1.contains("compacted"), "{row1}");
    assert!(
        shown.find("ask 3").unwrap() < shown.find("ask 2").unwrap(),
        "newest first"
    );
    // Down twice stops on turn 2: turn 1 is compacted.
    handle(&mut v, key(KeyCode::Down));
    handle(&mut v, key(KeyCode::Down));
    assert_eq!(handle(&mut v, key(KeyCode::Enter)), Action::None);
    let shown = crate::render_to_string(&v, 140, 40);
    assert!(shown.contains("rewind to before turn 2"), "{shown}");
    for (_, label) in ryter_app::wording::REWIND_CHOICES {
        assert!(shown.contains(label), "{label}\n{shown}");
    }
    assert!(shown.contains("A rewind loses the prompt cache"), "{shown}");
    // Esc goes back to the turns, Enter on the second choice rewinds the
    // conversation only.
    handle(&mut v, key(KeyCode::Esc));
    assert_eq!(top(&v), Some("rewind"));
    handle(&mut v, key(KeyCode::Enter));
    handle(&mut v, key(KeyCode::Down));
    assert_eq!(
        handle(&mut v, key(KeyCode::Enter)),
        Action::Rewind {
            turn: 2,
            scope: RewindScope::Conversation,
            force: false
        }
    );
}

/// Refused over the user's edits, the picker asks to force it, and Enter
/// sends the same rewind with force; a refusal of another kind closes it
/// and says why.
#[test]
fn a_rewind_refused_over_your_edits_can_be_forced() {
    let mut v = view();
    let _ = panel::open(&mut v, PanelId::Rewind, &env(Path::new("/tmp")));
    apply(
        &mut v,
        AgentEvent::Turns {
            items: vec![turn(1, true), turn(2, true)],
        },
    );
    handle(&mut v, key(KeyCode::Enter));
    let sent = handle(&mut v, key(KeyCode::Char('3')));
    assert_eq!(
        sent,
        Action::Rewind {
            turn: 2,
            scope: RewindScope::Files,
            force: false
        }
    );
    apply(
        &mut v,
        AgentEvent::Rewound {
            turn: 2,
            scope: RewindScope::Files,
            message: "not rewound: you changed a.rs since".into(),
            done: false,
            clash: vec!["a.rs".into()],
            text: String::new(),
            resent: false,
        },
    );
    assert_eq!(top(&v), Some("rewind"), "still open, asking");
    let shown = crate::render_to_string(&v, 120, 40);
    assert!(shown.contains("rewind anyway"), "{shown}");
    assert_eq!(
        handle(&mut v, key(KeyCode::Enter)),
        Action::Rewind {
            turn: 2,
            scope: RewindScope::Files,
            force: true
        }
    );
    apply(
        &mut v,
        AgentEvent::Rewound {
            turn: 2,
            scope: RewindScope::Files,
            message: "not rewound: no repository".into(),
            done: false,
            clash: Vec::new(),
            text: String::new(),
            resent: false,
        },
    );
    assert_eq!(top(&v), None);
    assert!(v.messages.iter().any(|m| m.body.contains("no repository")));
}

/// `/rewind`, `/fork`, `/export` and `/checkpoints` read their words.
#[test]
fn the_commands_read_their_words() {
    use crate::palette::registry::run_command;
    let mut v = view();
    assert_eq!(
        run_command(&mut v, "/rewind"),
        Action::OpenPanel(PanelId::Rewind)
    );
    assert_eq!(
        run_command(&mut v, "/rewind 3 files force"),
        Action::Rewind {
            turn: 3,
            scope: RewindScope::Files,
            force: true
        }
    );
    assert_eq!(
        run_command(&mut v, "/rewind 2"),
        Action::Rewind {
            turn: 2,
            scope: RewindScope::Both,
            force: false
        }
    );
    assert_eq!(run_command(&mut v, "/rewind two"), Action::None);
    assert_eq!(
        run_command(&mut v, "/fork"),
        Action::Fork {
            id: None,
            upto: None
        }
    );
    assert_eq!(
        run_command(&mut v, "/fork 4"),
        Action::Fork {
            id: None,
            upto: Some(4)
        }
    );
    assert_eq!(
        run_command(&mut v, "/export"),
        Action::Export {
            id: None,
            format: ExportFormat::Md
        }
    );
    assert_eq!(
        run_command(&mut v, "/export json"),
        Action::Export {
            id: None,
            format: ExportFormat::Json
        }
    );
    assert_eq!(run_command(&mut v, "/export pdf"), Action::None);
    assert_eq!(
        run_command(&mut v, "/checkpoints"),
        Action::OpenPanel(PanelId::Checkpoints)
    );
    // Not while a turn runs.
    let _ = v.submit_user("go".into(), "go".into());
    assert_eq!(run_command(&mut v, "/rewind"), Action::None);
}

fn env(dir: &Path) -> PanelEnv {
    PanelEnv {
        home: dir.to_path_buf(),
        cwd: dir.to_path_buf(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    }
}

/// A worker with no connection set up, on a saved session of two turns.
struct Running {
    home: tempfile::TempDir,
    cwd: tempfile::TempDir,
    work: mpsc::Sender<Work>,
    events: mpsc::Receiver<AgentEvent>,
    thread: Option<std::thread::JoinHandle<()>>,
    view: View,
}

impl Running {
    fn start() -> Self {
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let cfg = ryter_core::Config::default();
        let conn = cfg.connections["openrouter"].clone();
        let mut session =
            Session::create(home.path(), cwd.path(), "openrouter".into(), "m".into()).unwrap();
        for i in 1..=2 {
            session
                .push_message(Message::plain("user", format!("ask {i}")))
                .unwrap();
            session
                .push_message(Message::plain("assistant", format!("said {i}")))
                .unwrap();
        }
        let mut view = view();
        view.ryter_home = Some(home.path().to_path_buf());
        view.workspace = Some(cwd.path().to_path_buf());
        fill_view_from_session(&mut view, &session);
        let (work, work_rx) = mpsc::channel();
        let (ev_tx, events) = mpsc::channel();
        let (user_io, _asks) = ryter_core::UserIo::pair();
        let init = ryter_app::WorkerInit {
            cfg,
            conn,
            key: None,
            session,
            cwd: cwd.path().to_path_buf(),
            home: home.path().to_path_buf(),
            trusted: false,
            conn_name: "openrouter".into(),
            model: "m".into(),
            always_approve: false,
            yolo: false,
            profile: ryter_core::sandbox::SandboxProfile::Off,
            work_rx,
            ev_tx,
            cancel: ryter_core::Cancel::new(),
            steer: Default::default(),
            live_status: Default::default(),
            live_spend: Default::default(),
            live_transcript: Default::default(),
            user_io,
        };
        let thread = std::thread::spawn(move || ryter_app::worker::run(init));
        Self {
            home,
            cwd,
            work,
            events,
            thread: Some(thread),
            view,
        }
    }

    /// Do what the loop does with an action: open a panel, or hand the
    /// worker its request.
    fn act(&mut self, a: Action) {
        match a {
            Action::OpenPanel(id) => {
                let env = env(self.home.path());
                let then = panel::open(&mut self.view, id, &env);
                panel::sync_composer(&mut self.view);
                if then != Action::None {
                    self.act(then);
                }
            }
            Action::None => {}
            other => {
                let w = rewind_work(&other).unwrap_or_else(|| panic!("{other:?}"));
                self.work.send(w).unwrap();
            }
        }
    }

    fn press(&mut self, code: KeyCode) {
        let a = handle(&mut self.view, key(code));
        self.act(a);
    }

    /// Apply the worker's events to the view until one `want` matches.
    fn until(&mut self, want: fn(&AgentEvent) -> bool) -> AgentEvent {
        loop {
            let ev = self
                .events
                .recv_timeout(Duration::from_secs(10))
                .expect("the worker answers");
            let hit = want(&ev);
            apply(&mut self.view, ev.clone());
            if hit {
                return ev;
            }
        }
    }

    fn said(&self) -> Vec<String> {
        self.view.messages.iter().map(|m| m.body.clone()).collect()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.work.send(Work::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Esc Esc, turn 2, conversation only: the chat holds turn 1 alone, the
/// cut tail is kept beside the transcript, and turn 2's text waits in the
/// prompt. Files without a connection are refused and nothing changes.
#[test]
fn esc_esc_rewinds_the_conversation_and_puts_the_text_back() {
    let mut r = Running::start();
    assert!(r.said().iter().any(|b| b.contains("said 2")));
    r.press(KeyCode::Esc);
    r.press(KeyCode::Esc);
    assert_eq!(top(&r.view), Some("rewind"));
    r.until(|e| matches!(e, AgentEvent::Turns { .. }));
    // Both, before a connection is set up: refused, the picker closes.
    r.press(KeyCode::Enter);
    r.press(KeyCode::Char('1'));
    r.until(|e| matches!(e, AgentEvent::Rewound { .. }));
    assert_eq!(top(&r.view), None);
    assert!(
        r.said()
            .iter()
            .any(|b| b.contains(ryter_app::wording::REWIND_FILES_NEED_AGENT))
    );
    assert!(r.said().iter().any(|b| b.contains("said 2")), "unchanged");
    // Conversation only goes ahead.
    r.press(KeyCode::Esc);
    r.press(KeyCode::Esc);
    r.until(|e| matches!(e, AgentEvent::Turns { .. }));
    r.press(KeyCode::Enter);
    r.press(KeyCode::Char('2'));
    let AgentEvent::Rewound { done, .. } = r.until(|e| matches!(e, AgentEvent::Rewound { .. }))
    else {
        unreachable!()
    };
    assert!(done);
    assert_eq!(top(&r.view), None);
    let said = r.said();
    assert!(said.iter().any(|b| b.contains("said 1")), "{said:?}");
    assert!(
        !said.iter().any(|b| b == "ask 2" || b == "said 2"),
        "{said:?}"
    );
    assert!(
        said.iter()
            .any(|b| b == ryter_app::wording::REWIND_TEXT_BACK)
    );
    assert_eq!(r.view.composer.text(), "ask 2");
    let s = Session::find(r.home.path(), Some(r.cwd.path()), &r.view.session_id).unwrap();
    assert!(s.dir.join("transcript.cut-1.jsonl").exists());
    assert_eq!(s.transcript.len(), 2);
}

/// `f` in /sessions forks the session picked and goes on in the fork; the
/// original is left byte for byte, and the fork's lack of checkpoints is
/// said.
#[test]
fn f_in_sessions_forks_and_leaves_the_original() {
    let mut r = Running::start();
    let original = r.view.session_id.clone();
    let src = Session::find(r.home.path(), Some(r.cwd.path()), &original).unwrap();
    let before = std::fs::read(src.dir.join("transcript.jsonl")).unwrap();
    let env = env(r.home.path());
    let mut env = env;
    env.cwd = r.cwd.path().to_path_buf();
    let _ = panel::open(&mut r.view, PanelId::Sessions(SessionsMode::Browse), &env);
    panel::sync_composer(&mut r.view);
    r.press(KeyCode::Char('f'));
    // It asks first: nothing is forked until Enter.
    let shown = crate::render_to_string(&r.view, 140, 40);
    assert!(
        shown.contains("into a new session and go on there?"),
        "{shown}"
    );
    assert_eq!(top(&r.view), Some("sessions"));
    r.press(KeyCode::Enter);
    let AgentEvent::Forked { id, from, .. } = r.until(|e| matches!(e, AgentEvent::Forked { .. }))
    else {
        unreachable!()
    };
    assert_eq!(from, original);
    r.until(|e| matches!(e, AgentEvent::Notice { .. }));
    assert_eq!(r.view.session_id, id);
    assert!(r.view.session_title.ends_with("(fork)"));
    let said = r.said();
    assert!(said.iter().any(|b| b.contains("said 2")), "{said:?}");
    assert!(
        said.iter()
            .any(|b| b == ryter_app::wording::FORK_NO_CHECKPOINTS),
        "{said:?}"
    );
    assert!(said.iter().any(|b| b.starts_with("forked ")), "{said:?}");
    assert_eq!(
        std::fs::read(src.dir.join("transcript.jsonl")).unwrap(),
        before
    );
}

/// `f` and `x` start filter words too: a key that answers neither
/// question puts the letter and the key into the filter, and `n` or Esc
/// drops the question with nothing forked or exported.
#[test]
fn f_and_x_in_sessions_still_start_a_filter() {
    let home = tempfile::TempDir::new().unwrap();
    let cwd = tempfile::TempDir::new().unwrap();
    for t in ["fix login", "xterm colours", "other"] {
        let mut s = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        s.set_title(t).unwrap();
    }
    let mut env = env(home.path());
    env.cwd = cwd.path().to_path_buf();
    let mut v = view();
    v.session_id = "another".into();
    let open = |v: &mut View| {
        v.panels = Default::default();
        v.composer.clear();
        let _ = panel::open(v, PanelId::Sessions(SessionsMode::Browse), &env);
        panel::sync_composer(v);
    };
    let typed = |v: &mut View, text: &str| -> Vec<Action> {
        text.chars()
            .map(|c| handle(v, key(KeyCode::Char(c))))
            .collect()
    };
    let shown = |v: &View| crate::render_to_string(v, 140, 40);

    open(&mut v);
    let acts = typed(&mut v, "fix");
    assert!(acts.iter().all(|a| *a == Action::None), "{acts:?}");
    assert_eq!(v.composer.text(), "fix");
    assert_eq!(top(&v), Some("sessions"));
    let s = shown(&v);
    assert!(
        s.contains("fix login") && !s.contains("xterm colours"),
        "{s}"
    );

    open(&mut v);
    let acts = typed(&mut v, "xterm");
    assert!(acts.iter().all(|a| *a == Action::None), "{acts:?}");
    assert_eq!(v.composer.text(), "xterm");
    let s = shown(&v);
    assert!(
        s.contains("xterm colours") && !s.contains("fix login"),
        "{s}"
    );

    // `n` and Esc keep: back to the list, nothing sent, panel open.
    open(&mut v);
    for answer in [KeyCode::Char('n'), KeyCode::Esc] {
        for lead in ['f', 'x'] {
            assert_eq!(handle(&mut v, key(KeyCode::Char(lead))), Action::None);
            assert_eq!(handle(&mut v, key(answer)), Action::None);
            assert_eq!(top(&v), Some("sessions"));
            assert!(v.composer.is_empty());
            let legend = v.panels.top().unwrap().legend(&v);
            assert!(legend.contains("f fork"), "{legend}");
        }
    }
    // An arrow drops the question and moves nothing into the filter.
    handle(&mut v, key(KeyCode::Char('f')));
    handle(&mut v, key(KeyCode::Down));
    assert!(v.composer.is_empty());
    assert!(v.panels.top().unwrap().legend(&v).contains("f fork"));
}

/// `/fork 2` forks from before turn 2.
#[test]
fn fork_before_a_turn_copies_what_came_before_it() {
    let mut r = Running::start();
    let a = crate::palette::registry::run_command(&mut r.view, "/fork 2");
    r.act(a);
    r.until(|e| matches!(e, AgentEvent::Forked { .. }));
    let said = r.said();
    assert!(said.iter().any(|b| b.contains("said 1")), "{said:?}");
    assert!(!said.iter().any(|b| b == "said 2"), "{said:?}");
    assert!(said.iter().any(|b| b.contains("before turn 2")), "{said:?}");
}

/// `x` in /sessions, then `j`: the file is written into ~/.ryter/exports
/// and the line says where, with the warning about secrets.
#[test]
fn x_in_sessions_exports_and_says_where() {
    let mut r = Running::start();
    let mut env = env(r.home.path());
    env.cwd = r.cwd.path().to_path_buf();
    let _ = panel::open(&mut r.view, PanelId::Sessions(SessionsMode::Browse), &env);
    panel::sync_composer(&mut r.view);
    r.press(KeyCode::Char('x'));
    let shown = crate::render_to_string(&r.view, 140, 40);
    assert!(shown.contains("as m markdown or j json"), "{shown}");
    r.press(KeyCode::Char('j'));
    assert_eq!(top(&r.view), None);
    let AgentEvent::Exported { path, error, .. } =
        r.until(|e| matches!(e, AgentEvent::Exported { .. }))
    else {
        unreachable!()
    };
    assert_eq!(error, None);
    let path = path.unwrap();
    assert!(path.starts_with(r.home.path().join("exports").to_str().unwrap()));
    assert!(path.ends_with(".json"));
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["messages"].as_array().unwrap().len(), 4);
    let said = r.said();
    assert!(said.contains(&format!("exported to {path}")), "{said:?}");
    assert!(said.iter().any(|b| b == ryter_app::wording::EXPORT_WARNING));
    // /export md as a command too.
    let a = crate::palette::registry::run_command(&mut r.view, "/export md");
    r.act(a);
    let AgentEvent::Exported { path, .. } = r.until(|e| matches!(e, AgentEvent::Exported { .. }))
    else {
        unreachable!()
    };
    assert!(path.unwrap().ends_with(".md"));
}

/// `/checkpoints` asks the worker for the list; this session has none.
#[test]
fn the_checkpoint_list_comes_from_the_worker() {
    let mut r = Running::start();
    let a = crate::palette::registry::run_command(&mut r.view, "/checkpoints");
    r.act(a);
    assert_eq!(top(&r.view), Some("checkpoints"));
    r.until(|e| matches!(e, AgentEvent::Checkpoints { .. }));
    let shown = crate::render_to_string(&r.view, 140, 40);
    assert!(
        shown.contains("no checkpoints in this session yet"),
        "{shown}"
    );
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `/changes` since turn N: `t` opens the checkpoint list, Enter there
/// gives `/changes` that base, and Tab goes round all three scopes.
#[test]
fn changes_since_a_turn_compares_against_its_checkpoint() {
    let dir = tempfile::TempDir::new().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["config", "user.email", "r@t"]);
    git(dir.path(), &["config", "user.name", "r"]);
    git(dir.path(), &["config", "commit.gpgsign", "false"]);
    std::fs::write(dir.path().join("a.rs"), "one\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-qm", "base"]);
    let base = git(dir.path(), &["rev-parse", "HEAD"]);
    std::fs::write(dir.path().join("b.rs"), "two\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-qm", "turn"]);
    std::fs::write(dir.path().join("a.rs"), "one more\n").unwrap();

    let mut v = view();
    let _ = panel::open(&mut v, PanelId::Changes, &env(dir.path()));
    // Uncommitted: a.rs alone.
    let shown = crate::render_to_string(&v, 160, 50);
    assert!(shown.contains("a.rs") && !shown.contains("b.rs"), "{shown}");
    // `t`: the checkpoint list, over /changes.
    assert_eq!(
        handle(&mut v, key(KeyCode::Char('t'))),
        Action::ListCheckpoints
    );
    assert_eq!(top(&v), Some("checkpoints"));
    apply(
        &mut v,
        AgentEvent::Checkpoints {
            items: vec![CheckpointInfo {
                sha: base.clone(),
                turn: Some(1),
                prompt: "add b".into(),
                at: None,
                files: vec!["b.rs".into()],
            }],
        },
    );
    let shown = crate::render_to_string(&v, 160, 50);
    assert!(shown.contains("add b") && shown.contains("#1"), "{shown}");
    let picked = handle(&mut v, key(KeyCode::Enter));
    assert_eq!(
        picked,
        Action::ChangesSince {
            sha: base.clone(),
            turn: Some(1)
        }
    );
    // What the loop does with it: /changes is open, so it takes the scope.
    assert_eq!(top(&v), Some("changes"));
    panel::on_notice(
        &mut v,
        &Notice::ChangesSince {
            sha: base,
            turn: Some(1),
        },
    );
    let shown = crate::render_to_string(&v, 160, 50);
    assert!(shown.contains("since turn 1"), "{shown}");
    assert!(shown.contains("a.rs") && shown.contains("b.rs"), "{shown}");
    // Tab: uncommitted, then last turn, then since turn 1 again.
    handle(&mut v, key(KeyCode::Tab));
    let shown = crate::render_to_string(&v, 160, 50);
    assert!(!shown.contains("b.rs"), "uncommitted again\n{shown}");
    handle(&mut v, key(KeyCode::Tab));
    handle(&mut v, key(KeyCode::Tab));
    let shown = crate::render_to_string(&v, 160, 50);
    assert!(shown.contains("b.rs"), "since turn 1 again\n{shown}");
}
