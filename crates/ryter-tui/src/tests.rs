//! Crate-level tests (§15): golden snapshots, scroll invariants, secret
//! redaction, help ↔ keymap parity, and the redraw budget.
//!
//! Snapshots live in `crates/ryter-tui/snapshots/`. Regenerate with
//! `UPDATE_SNAPSHOTS=1 cargo test -p ryter-tui`.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ryter_core::{AgentEvent, Role};

use crate::action::{Action, PanelId, SessionsMode};
use crate::activity::Mode as ActivityMode;
use crate::chat::MessageKind;
use crate::draw::{render_buffer, render_to_string, render_with_theme};
use crate::keymap::{self, Ctx};
use crate::panel::modal::PermissionModal;
use crate::panel::{self, PanelEnv};
use crate::theme::{ColorMode, Theme};
use crate::view::View;

/// Sizes from `R-TEST-01`.
const SIZES: [(u16, u16); 4] = [(80, 24), (100, 30), (120, 40), (160, 50)];

fn snapshot_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("snapshots")
}

/// Compare (or, with `UPDATE_SNAPSHOTS=1`, rewrite) a golden file.
fn check_snapshot(name: &str, actual: &str) {
    let path = snapshot_dir().join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(snapshot_dir()).unwrap();
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "missing snapshot {}: {e} (run with UPDATE_SNAPSHOTS=1)",
            path.display()
        )
    });
    if expected != actual {
        let diff: Vec<String> = expected
            .lines()
            .zip(actual.lines())
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .take(6)
            .map(|(i, (a, b))| format!("line {i}:\n  expected: {a}\n  actual:   {b}"))
            .collect();
        panic!(
            "snapshot {name} differs ({} vs {} lines)\n{}",
            expected.lines().count(),
            actual.lines().count(),
            diff.join("\n")
        );
    }
}

fn env() -> PanelEnv {
    let home = std::env::temp_dir().join(format!("ryter-tui-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&home);
    PanelEnv {
        home,
        cwd: PathBuf::from("/tmp/proj"),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    }
}

/// Deterministic idle session: no clock, fixed username, one connection.
fn idle() -> View {
    let mut v = View::new(
        "spacexsi".into(),
        "grok-4.6".into(),
        "~/workspace/ryter".into(),
    );
    v.ui.timestamps = false;
    v.username = "dusty".into();
    v.git_branch = Some("0.2.0-patch".into());
    v.session_id = "0193abcd-ef01-7000-8000-000000000001".into();
    v.has_key = true;
    v.ctx_tokens = Some(12_400);
    v.ctx_window = Some(256_000);
    v.ctx_pct = Some(5);
    v.price_label = "$2/M in · $6/M out".into();
    v.connections.push(crate::view::ConnRow {
        name: "spacexsi".into(),
        kind: "spacexsi".into(),
        model: "grok-4.6".into(),
        has_key: true,
        openrouter: false,
        routing: None,
    });
    v.connections.push(crate::view::ConnRow {
        name: "openrouter".into(),
        kind: "openrouter".into(),
        model: "anthropic/claude-sonnet-4.6".into(),
        has_key: false,
        openrouter: true,
        routing: None,
    });
    v.system("welcome · /help for keys");
    v
}

/// A session with one finished turn and a streaming second one.
fn mid_stream(reasoning: ActivityMode) -> View {
    let mut v = idle();
    v.activity = crate::activity::Activity::new(reasoning);
    let _ = v.submit_user("summarise the plan".into(), "summarise the plan".into());
    v.on_token("Here is the **plan**:\n\n1. wire the loop\n2. write tests\n");
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn: 1,
            tools: 0,
            duration_ms: 4200,
        },
    );
    let _ = v.submit_user(
        "now implement step one".into(),
        "now implement step one".into(),
    );
    crate::run_events_apply(
        &mut v,
        AgentEvent::Reasoning {
            text: "The user wants the loop wired. I should read run.rs first, then ".repeat(3),
        },
    );
    crate::run_events_apply(
        &mut v,
        AgentEvent::ToolCall {
            turn: 0,
            at: 0,
            id: "t1".into(),
            name: "read_file".into(),
            args: serde_json::json!({"path": "crates/ryter-tui/src/run/mod.rs"}),
            role: Role::Build,
            summary: Some("read crates/ryter-tui/src/run/mod.rs".into()),
        },
    );
    crate::run_events_apply(
        &mut v,
        AgentEvent::ToolResult {
            id: "t1".into(),
            output: "…".into(),
            is_error: false,
            duration_ms: Some(120),
            diff: None,
        },
    );
    // The last token arrives at the frame's time: the model is writing,
    // not waiting.
    v.now_ms = 12_345;
    v.on_token("Reading the loop now. The event loop drains ");
    v.tick(12_345);
    v
}

fn with_panel(id: PanelId) -> View {
    let mut v = idle();
    let e = env();
    let _ = panel::open(&mut v, id, &e);
    panel::sync_composer(&mut v);
    v
}

fn all_sizes(name: &str, view: &View) {
    for (w, h) in SIZES {
        check_snapshot(&format!("{name}-{w}x{h}"), &render_to_string(view, w, h));
    }
}

// -- R-TEST-01 golden snapshots -------------------------------------------------

#[test]
fn snapshot_idle() {
    all_sizes("idle", &idle());
}

#[test]
fn snapshot_mid_stream_collapsed() {
    all_sizes("stream-collapsed", &mid_stream(ActivityMode::Collapsed));
}

#[test]
fn snapshot_mid_stream_expanded() {
    all_sizes("stream-expanded", &mid_stream(ActivityMode::Expanded));
}

#[test]
fn snapshot_palette_open() {
    let mut v = idle();
    v.composer.set_text("/mo");
    crate::palette::refresh(&mut v);
    assert!(v.palette.is_some());
    all_sizes("palette", &v);
}

/// `r` on a connection OpenRouter serves opens its routing form over the
/// list, and only there: a SpaceXSI row says why not. A row with rules
/// says them in a word, and the legend offers the key.
#[test]
fn the_provider_panel_opens_routing_on_openrouter_rows() {
    use crate::panel::providers::Providers;
    use crate::panel::{Outcome, Panel};
    let key = |c: KeyCode| KeyEvent::new(c, KeyModifiers::NONE);
    let mut v = idle();
    let mut p = Providers::new(&v);
    // The first row is spacexsi.
    assert!(!p.legend(&v).contains("r routing"), "{}", p.legend(&v));
    assert!(matches!(
        p.key(key(KeyCode::Char('r')), &mut v),
        Outcome::Stay
    ));
    assert!(
        v.messages
            .iter()
            .any(|m| m.body.contains("routing is for OpenRouter connections")),
        "no word on why not"
    );
    p.key(key(KeyCode::Down), &mut v);
    assert!(p.legend(&v).contains("r routing"), "{}", p.legend(&v));
    match p.key(key(KeyCode::Char('r')), &mut v) {
        Outcome::Push(child) => assert_eq!(child.kind(), "routing"),
        _ => panic!("r did not open the routing form"),
    }
    v.connections[1].routing = Some(Box::new(ryter_core::RoutingConfig {
        sort: Some(ryter_core::RoutingSort::By("price".into())),
        ..Default::default()
    }));
    let body = p.render(&v, 70, 20, Theme::truecolor_dark());
    let text: String = body.lines.iter().map(|l| l.to_string() + "\n").collect();
    assert!(text.contains("cheapest host"), "{text}");
}

/// A local connection's row in `/provider` says how its runtime stands,
/// as the runtime answered when the panel opened (#222).
#[test]
fn the_provider_panel_shows_a_local_runtimes_state() {
    use crate::panel::Panel;
    use crate::panel::providers::Providers;
    let mut v = idle();
    v.connections.push(crate::view::ConnRow {
        name: "box".into(),
        kind: "local".into(),
        model: "qwen3:8b".into(),
        has_key: true,
        openrouter: false,
        routing: None,
    });
    let p = Providers::new(&v);
    v.runtime_states
        .insert("box".into(), "Ollama · running · qwen3:8b loaded".into());
    let body = p.render(&v, 100, 20, Theme::truecolor_dark());
    let text: String = body.lines.iter().map(|l| l.to_string() + "\n").collect();
    assert!(
        text.contains("Ollama · running · qwen3:8b loaded"),
        "{text}"
    );
}

#[test]
fn snapshot_routing_panel() {
    let mut v = idle();
    v.panels.push(Box::new(crate::panel::routing::Routing::new(
        "openrouter",
        Some(&ryter_core::RoutingConfig {
            sort: Some(ryter_core::RoutingSort::By("price".into())),
            quantizations: vec!["fp8".into(), "bf16".into(), "fp16".into()],
            max_price: Some(ryter_core::RoutingMaxPrice {
                prompt: Some(0.5),
                completion: Some(2.0),
                request: None,
                image: None,
            }),
            ..Default::default()
        }),
    )));
    all_sizes("panel-routing", &v);
}

/// `/provider` has a web-search row under the connections. Enter on it
/// chooses a provider; Tavily becomes the saved choice (the handler then
/// asks for the key), SearXNG asks for the server's address first, and
/// `k` on a Tavily row re-enters the key.
#[test]
fn the_provider_panel_offers_web_search() {
    use crate::panel::providers::Providers;
    use crate::panel::{Outcome, Panel};
    let key = |c: KeyCode| KeyEvent::new(c, KeyModifiers::NONE);
    let set_search = |o: &Outcome, provider: &str, url: Option<&str>| -> bool {
        matches!(o, Outcome::CloseAct(Action::SetSearch { provider: p, url: u })
            if p == provider && u.as_deref() == url)
    };
    let mut v = idle();
    let row = v.connections.len();
    let to_row = |p: &mut Providers, v: &mut View| {
        for _ in 0..row {
            p.key(key(KeyCode::Down), v);
        }
    };
    let frame = render_to_string(&with_panel(PanelId::Providers), 120, 40);
    assert!(frame.contains("web search"), "{frame}");
    assert!(frame.contains("not set up"), "{frame}");
    // Enter opens the chooser on the row, on `off` since nothing is set;
    // one step down wraps to Tavily, the first choice.
    let mut p = Providers::new(&v);
    to_row(&mut p, &mut v);
    assert!(matches!(p.key(key(KeyCode::Enter), &mut v), Outcome::Stay));
    let body = p.render(&v, 70, 20, Theme::truecolor_dark());
    let text: String = body.lines.iter().map(|l| l.to_string() + "\n").collect();
    assert!(
        text.contains("tavily") && text.contains("searxng") && text.contains("off"),
        "{text}"
    );
    p.key(key(KeyCode::Down), &mut v);
    assert!(set_search(
        &p.key(key(KeyCode::Enter), &mut v),
        "tavily",
        None
    ));
    // SearXNG asks for the address, offers the local default, and keeps a
    // non-address out. From `off`, two steps down.
    let mut p = Providers::new(&v);
    to_row(&mut p, &mut v);
    p.key(key(KeyCode::Enter), &mut v);
    p.key(key(KeyCode::Down), &mut v);
    p.key(key(KeyCode::Down), &mut v);
    assert!(matches!(p.key(key(KeyCode::Enter), &mut v), Outcome::Stay));
    assert_eq!(v.composer.text(), "http://localhost:8080");
    v.composer.set_text("box:8888");
    assert!(
        matches!(p.key(key(KeyCode::Enter), &mut v), Outcome::Stay),
        "no scheme, stays"
    );
    v.composer.set_text("http://me:secret@box:8888");
    assert!(
        matches!(p.key(key(KeyCode::Enter), &mut v), Outcome::Stay),
        "credentials in the address, stays"
    );
    let text: String = p
        .render(&v, 70, 20, Theme::truecolor_dark())
        .lines
        .iter()
        .map(|l| l.to_string() + "\n")
        .collect();
    assert!(text.contains("no user name or password"), "{text}");
    v.composer.set_text("http://box:8888/");
    assert!(set_search(
        &p.key(key(KeyCode::Enter), &mut v),
        "searxng",
        Some("http://box:8888")
    ));
    // With Tavily chosen, the row says whether the key is in, and `k` asks
    // for it.
    v.search = crate::view::SearchRow {
        provider: "tavily".into(),
        url: None,
        has_key: false,
    };
    let mut shown = v.clone();
    let _ = panel::open(&mut shown, PanelId::Providers, &env());
    panel::sync_composer(&mut shown);
    let frame = render_to_string(&shown, 120, 40);
    assert!(
        frame.contains("tavily") && frame.contains("no key"),
        "{frame}"
    );
    let mut p = Providers::new(&v);
    to_row(&mut p, &mut v);
    assert!(matches!(
        p.key(key(KeyCode::Char('k')), &mut v),
        Outcome::CloseAct(Action::BeginSetKey(n)) if n == "tavily"
    ));
    // A hand-written `off` or `none` reads as not set up, and the chooser
    // opens on `off` for it.
    v.search.provider = "off".into();
    let mut shown = v.clone();
    let _ = panel::open(&mut shown, PanelId::Providers, &env());
    assert!(render_to_string(&shown, 120, 40).contains("not set up"));
    let mut p = Providers::new(&v);
    to_row(&mut p, &mut v);
    p.key(key(KeyCode::Enter), &mut v);
    assert!(set_search(&p.key(key(KeyCode::Enter), &mut v), "", None));
    v.search.provider = "tavily".into();
    // Off clears the provider. The chooser opens on the provider in use
    // (Tavily, the first), so two steps down reach it.
    let mut p = Providers::new(&v);
    to_row(&mut p, &mut v);
    p.key(key(KeyCode::Enter), &mut v);
    p.key(key(KeyCode::Down), &mut v);
    p.key(key(KeyCode::Down), &mut v);
    assert!(set_search(&p.key(key(KeyCode::Enter), &mut v), "", None));
}

#[test]
fn snapshot_every_panel() {
    let panels: [(&str, PanelId); 17] = [
        ("providers", PanelId::Providers),
        ("benchmark", PanelId::Benchmark),
        ("models", PanelId::Models),
        ("sessions", PanelId::Sessions(SessionsMode::Browse)),
        ("spend", PanelId::Spend),
        ("settings", PanelId::Settings),
        ("theme", PanelId::Theme),
        ("tools", PanelId::Tools),
        ("permissions", PanelId::Permissions),
        ("mcp", PanelId::Mcp),
        ("skills", PanelId::Skills),
        ("hooks", PanelId::Hooks),
        ("context", PanelId::Context),
        ("help", PanelId::Help),
        ("doctor", PanelId::Doctor),
        ("changes", PanelId::Changes),
        ("commit", PanelId::Commit),
    ];
    for (name, id) in panels {
        let v = with_panel(id);
        assert!(!v.panels.is_empty(), "{name} did not open");
        all_sizes(&format!("panel-{name}"), &v);
    }
}

/// The rewind picker (0.73.0): the turns newest first, a compacted one
/// greyed; then the three choices with the cache warning. The checkpoint
/// list beside it.
#[test]
fn snapshot_rewind_and_checkpoints() {
    use ryter_core::rewind::{CheckpointInfo, TurnInfo};
    let turn = |n: u64, text: &str, rewindable: bool, files: bool| TurnInfo {
        number: n,
        message: rewindable.then_some(n as usize * 2),
        text: text.into(),
        rewindable,
        checkpoint: files.then(|| "abc1234".into()),
    };
    let mut v = idle();
    let _ = panel::open(&mut v, PanelId::Rewind, &env());
    crate::run_events_apply(
        &mut v,
        AgentEvent::Turns {
            items: vec![
                turn(1, "set up the project", false, false),
                turn(2, "add a login form", true, true),
                turn(3, "make the button blue", true, false),
            ],
        },
    );
    all_sizes("panel-rewind", &v);
    crate::run_keys_handle(&mut v, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    all_sizes("panel-rewind-choose", &v);

    let mut v = idle();
    let _ = panel::open(&mut v, PanelId::Checkpoints, &env());
    crate::run_events_apply(
        &mut v,
        AgentEvent::Checkpoints {
            items: vec![
                CheckpointInfo {
                    sha: "f00dfeed00".into(),
                    turn: Some(2),
                    prompt: "add a login form".into(),
                    at: None,
                    files: vec!["src/login.rs".into(), "src/main.rs".into()],
                },
                CheckpointInfo {
                    sha: "abc1234567".into(),
                    turn: None,
                    prompt: String::new(),
                    at: None,
                    files: Vec::new(),
                },
            ],
        },
    );
    all_sizes("panel-checkpoints", &v);
}

/// `/context` with what the prompt holds, part by part (0.67.0): each
/// part with where it comes from and its tokens, a folder's own file with
/// where it is, the first row chosen.
#[test]
fn snapshot_context_parts() {
    let part = |name: &str, path: &str, file: bool, tokens: u64, note: Option<&str>| {
        ryter_core::event::ContextPart {
            name: name.into(),
            path: Some(path.into()),
            file: file.then(|| format!("/work/shop/{path}")),
            tokens,
            note: note.map(str::to_string),
        }
    };
    let mut v = idle();
    v.ctx_messages = Some(6);
    v.ctx_breakdown = vec![
        ("system prompt".into(), 9_800),
        ("tool output".into(), 2_100),
        ("tool schemas".into(), 4_300),
    ];
    v.ctx_parts = vec![
        part("prompt", "shipped", false, 4_100, None),
        part("rules", "~/.ryter/RYTER.md", true, 300, None),
        part("instructions", "RYTER.md", true, 1_200, None),
        part(
            "instructions",
            "docs/style.md",
            true,
            400,
            Some("imported by RYTER.md"),
        ),
        part("instructions", "AGENTS.md", true, 800, None),
        part("skills", "2 listed", false, 150, None),
        part("map", "the project's files", false, 2_900, None),
        part(
            "instructions",
            "pkg/a/AGENTS.md",
            true,
            90,
            Some("in a tool result"),
        ),
        part(
            "instructions",
            "pkg/b/AGENTS.md",
            true,
            70,
            Some("comes with the first read in pkg/b/"),
        ),
        part("tools", "their schemas", false, 4_300, None),
    ];
    let _ = panel::open(&mut v, PanelId::Context, &env());
    all_sizes("panel-context-parts", &v);
}

/// Every panel opens at every width, beside the rail and without it.
/// `/models` asks for 124 columns; beside the rail, on a screen under 158
/// wide, it was drawn past the right edge and the program crashed.
#[test]
fn every_panel_fits_the_screen_at_every_width() {
    let panels = [
        PanelId::Providers,
        PanelId::Models,
        PanelId::Sessions(SessionsMode::Browse),
        PanelId::Spend,
        PanelId::Settings,
        PanelId::Theme,
        PanelId::Tools,
        PanelId::Permissions,
        PanelId::Mcp,
        PanelId::Skills,
        PanelId::Rules,
        PanelId::Hooks,
        PanelId::Context,
        PanelId::Help,
        PanelId::Doctor,
        PanelId::Changes,
        PanelId::Commit,
        PanelId::Rewind,
        PanelId::Checkpoints,
    ];
    for id in panels {
        for rail in [true, false] {
            let mut v = with_panel(id);
            v.panel_visible = rail;
            for width in (40..=200).step_by(6) {
                for height in [12, 24, 40] {
                    // Drawing off the screen panics.
                    let drawn = render_to_string(&v, width, height);
                    assert!(
                        drawn
                            .lines()
                            .all(|l| l.chars().count() <= usize::from(width)),
                        "{id:?} at {width}x{height}, rail {rail}"
                    );
                }
            }
        }
    }
    // The case that crashed: its right border is on the screen.
    let mut v = with_panel(PanelId::Models);
    v.panel_visible = true;
    let drawn = render_to_string(&v, 110, 32);
    let lid = drawn.lines().find(|l| l.contains('▗')).unwrap_or("");
    assert!(lid.contains('▖'), "{drawn}");
    assert!(drawn.contains("models"), "{drawn}");
}

#[test]
fn snapshot_permission_modal() {
    let mut v = mid_stream(ActivityMode::Collapsed);
    v.panels.push(Box::new(PermissionModal::new(
        "bash".into(),
        "rm -rf target/ && cargo build --release".into(),
    )));
    all_sizes("modal-permission", &v);
}

/// An edit asks with the change it would make, not just its path.
#[test]
fn snapshot_edit_permission_shows_the_change() {
    let mut v = mid_stream(ActivityMode::Collapsed);
    let old = "const app = express()\n\napp.get('/search', (req, res) => {\n  const q = req.query.q\n  res.json(find(q))\n})\n";
    let new = old.replace(
        "  const q = req.query.q\n",
        "  const q = (req.query.q || '').trim()\n  if (!q) return res.json([])\n",
    );
    let diff = ryter_core::diff::FileDiff::new("app/server.js", Some(old), &new);
    v.panels.push(Box::new(
        PermissionModal::new("search_replace".into(), "app/server.js".into())
            .with_preview(Some(Box::new(diff))),
    ));
    all_sizes("modal-permission-edit", &v);
}

#[test]
fn snapshot_no_color_and_16_color() {
    let v = mid_stream(ActivityMode::Collapsed);
    let none = Theme::truecolor_dark().degrade(ColorMode::Mono);
    let sixteen = Theme::truecolor_dark().degrade(ColorMode::Ansi16);
    for (w, h) in SIZES {
        check_snapshot(
            &format!("nocolor-{w}x{h}"),
            &render_with_theme(&v, w, h, none),
        );
        check_snapshot(
            &format!("16color-{w}x{h}"),
            &render_with_theme(&v, w, h, sixteen),
        );
    }
    // `NO_COLOR` really means no color: every cell is Reset (`R-THEME-08`).
    let buf = render_buffer(&v, 100, 30, none);
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            let c = &buf[(x, y)];
            assert_eq!(c.fg, ratatui::style::Color::Reset, "fg at {x},{y}");
            assert_eq!(c.bg, ratatui::style::Color::Reset, "bg at {x},{y}");
        }
    }
    // 16-color mode never emits RGB or indexed colors.
    let buf = render_buffer(&v, 100, 30, sixteen);
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            let c = &buf[(x, y)];
            for col in [c.fg, c.bg] {
                assert!(
                    !matches!(
                        col,
                        ratatui::style::Color::Rgb(..) | ratatui::style::Color::Indexed(_)
                    ),
                    "{col:?} at {x},{y}"
                );
            }
        }
    }
}

// -- R-TEST-02 panels have borders and titles -----------------------------------

#[test]
fn panels_have_rounded_borders_and_titles() {
    for (name, id) in [
        ("providers", PanelId::Providers),
        ("settings", PanelId::Settings),
        ("help", PanelId::Help),
    ] {
        let v = with_panel(id);
        let s = render_to_string(&v, 120, 40);
        assert!(
            (s.contains('╭') && s.contains('╯')) || (s.contains('▗') && s.contains('▘')),
            "{name}: no rounded corners\n{s}"
        );
        assert!(
            s.contains(&format!(" {} ", v.panels.top().unwrap().title(&v))) || s.contains(name),
            "{name}: title missing\n{s}"
        );
    }
    // The chat pane itself has no box (`R-CHROME-03`).
    let s = render_to_string(&idle(), 120, 40);
    let first_body_row = s.lines().nth(2).unwrap_or("");
    assert!(
        !first_body_row.starts_with('┌') && !first_body_row.starts_with('╭'),
        "{first_body_row}"
    );
}

// -- R-TEST-03 scroll -----------------------------------------------------------

fn many_turns(n: usize) -> View {
    let mut v = idle();
    for i in 1..=n {
        let _ = v.submit_user(format!("question {i}"), format!("question {i}"));
        v.on_token(&format!("answer {i}\n\nline a\nline b\nline c\n"));
        v.busy = false;
    }
    v
}

/// The screen says which hat gets the next message (its badge on the
/// composer). Never "orchestrator", a phase, or the crew.
#[test]
fn the_screen_shows_the_hat() {
    for mode in [
        ryter_core::Role::Build,
        ryter_core::Role::Plan,
        ryter_core::Role::Audit,
    ] {
        for base in [idle(), mid_stream(ActivityMode::Collapsed)] {
            let mut view = base;
            view.mode = mode;
            for (w, h) in SIZES {
                let frame = render_to_string(&view, w, h);
                let badge = format!(" {} ", crate::glyphs::hat_label(view.mode));
                assert!(frame.contains(&badge), "{w}x{h} no {badge:?}:\n{frame}");
                for gone in ["orchestrator", "handoff", "phase", "crew", "lead"] {
                    assert!(!frame.contains(gone), "{w}x{h} shows {gone:?}:\n{frame}");
                }
            }
        }
    }
}

/// `Tab` goes plan, build, auto and back to plan; auto shows on the chip
/// with the mode it is working in, and on the rail; a move auto makes
/// itself keeps it auto (#129).
#[test]
fn tab_goes_plan_build_auto_and_auto_shows() {
    use ryter_core::Role;
    let mut view = idle();
    view.set_mode(Role::Plan);
    assert!(matches!(
        crate::run::keys::tab(&view),
        crate::action::Action::SetMode(Role::Build)
    ));
    view.set_mode(Role::Build);
    assert!(matches!(
        crate::run::keys::tab(&view),
        crate::action::Action::SetAuto
    ));
    view.auto = true;
    view.set_mode(Role::Plan);
    assert!(matches!(
        crate::run::keys::tab(&view),
        crate::action::Action::SetMode(Role::Plan)
    ));
    let frame = render_to_string(&view, 160, 45);
    assert!(frame.contains(" Auto · Plan "), "{frame}");
    assert!(frame.contains("◆ Auto  on · plans and builds"), "{frame}");
    crate::run::events::apply(
        &mut view,
        ryter_core::AgentEvent::ModeChanged { role: Role::Build },
    );
    assert!(view.auto);
    assert_eq!(view.mode, Role::Build);
    let frame = render_to_string(&view, 160, 45);
    assert!(frame.contains(" Auto · Build "), "{frame}");
    assert!(frame.contains("auto · now in build mode"), "{frame}");
    view.auto = false;
    assert!(render_to_string(&view, 160, 45).contains("◇ Auto  plans and builds"));
}

/// The model's todo list is on the rail with its count, the step in
/// progress in view, and no row in the chat for saving it (#128).
#[test]
fn the_rail_shows_the_models_todo_list() {
    use ryter_core::todo::{Status, Todo};
    let mut view = idle();
    let step = |content: &str, status| Todo {
        content: content.into(),
        status,
    };
    let mut todos: Vec<Todo> = (1..=9)
        .map(|i| step(&format!("old step {i}"), Status::Completed))
        .collect();
    todos.push(step("fix the pager", Status::InProgress));
    todos.push(step("add the test", Status::Pending));
    crate::run::events::apply(
        &mut view,
        ryter_core::AgentEvent::ToolCall {
            id: "t1".into(),
            name: "todo_write".into(),
            args: serde_json::json!({}),
            role: ryter_core::Role::Build,
            summary: None,
            turn: 1,
            at: 0,
        },
    );
    crate::run::events::apply(&mut view, ryter_core::AgentEvent::Todos { items: todos });
    let frame = render_to_string(&view, 160, 45);
    assert!(frame.contains("Todo · 9 of 11"), "{frame}");
    assert!(frame.contains("▸ fix the pager"), "{frame}");
    assert!(frame.contains("· add the test"), "{frame}");
    // Eight rows, ending with what is left: the oldest done steps fold.
    assert!(frame.contains("✓ old step 4"), "{frame}");
    assert!(frame.contains("… 3 done"), "{frame}");
    assert!(!frame.contains("old step 3"), "{frame}");
    assert!(!view.messages.iter().any(|m| matches!(
        &m.kind,
        MessageKind::Tool { name, .. } if name.contains("todo")
    )));
    // What the model says either side of a save is two paragraphs, not
    // one run-on line.
    crate::run::events::apply(
        &mut view,
        ryter_core::AgentEvent::Token {
            text: "Planning.".into(),
        },
    );
    view.text_parted = true;
    crate::run::events::apply(
        &mut view,
        ryter_core::AgentEvent::Token {
            text: "Done.".into(),
        },
    );
    let said = view.messages.last().unwrap().body.clone();
    assert_eq!(said, "Planning.\n\nDone.");
    // A new session's empty list clears the block.
    crate::run::events::apply(&mut view, ryter_core::AgentEvent::Todos { items: vec![] });
    assert!(!render_to_string(&view, 160, 45).contains("Todo ·"));
}

#[test]
fn empty_cards_are_absent_not_blank() {
    // Principle 1: the conversation gets the space. An empty card used to
    // hold a column open to say nothing (G-03).
    let view = idle();
    for (w, h) in SIZES {
        let frame = render_to_string(&view, w, h);
        assert!(!frame.contains("no servers"), "{w}x{h}: empty mcp card");
    }
}

/// An open panel owns the body: no sidebar card survives underneath it to be
/// sliced into fragments by its border (G-01, G-02, G-06).
#[test]
fn an_open_panel_leaves_no_card_fragments() {
    for id in [PanelId::Help, PanelId::Settings, PanelId::Providers] {
        let view = with_panel(id);
        for (w, h) in SIZES {
            let frame = render_to_string(&view, w, h);
            for needle in ["╭─ session", "╭─ model", "╭─ spend", "price unknown"] {
                assert!(
                    !frame.contains(needle),
                    "{id:?} at {w}x{h} still shows {needle:?}"
                );
            }
        }
    }
}

#[test]
fn composer_present_at_every_message_count() {
    for n in [0usize, 1, 5, 40, 200] {
        let v = many_turns(n);
        let s = render_to_string(&v, 100, 30);
        assert!(
            s.contains("what should change") || s.contains("you"),
            "n={n}\n{s}"
        );
        assert!(s.contains('›'), "prompt glyph missing at n={n}");
    }
}

#[test]
fn in_flight_message_or_sticky_header_always_visible() {
    let mut v = many_turns(3);
    let _ = v.submit_user("the live question".into(), "the live question".into());
    for i in 0..60 {
        v.on_token(&format!("streamed row {i}\n"));
        let s = render_to_string(&v, 100, 24);
        assert!(s.contains("the live question"), "row {i}\n{s}");
    }
}

#[test]
fn scroll_up_detaches_and_new_content_does_not_move_view() {
    let mut v = many_turns(30);
    let before = render_to_string(&v, 100, 24);
    v.scroll.page_up(false);
    assert!(!v.scroll.follow);
    let detached = render_to_string(&v, 100, 24);
    assert_ne!(before, detached);
    // Model output keeps streaming into the last message while detached.
    v.on_token("new content\n".repeat(10).as_str());
    let after = render_to_string(&v, 100, 24);
    let hit = crate::draw::render_hit(&v, 100, 24);
    let body = |s: &str| {
        s.lines()
            .skip(usize::from(hit.chat.y))
            .take(usize::from(hit.chat.height).saturating_sub(2))
            .map(|l| {
                l.chars()
                    .skip(usize::from(hit.chat.x))
                    .take(usize::from(hit.chat.width))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(
        body(&detached),
        body(&after),
        "viewport moved while detached"
    );
    assert!(
        after.contains("↓") && after.contains("new"),
        "pill missing\n{after}"
    );
    v.scroll.to_bottom();
    assert!(v.scroll.follow);
    let bottom = render_to_string(&v, 100, 24);
    assert!(bottom.contains("new content"));
}

// -- R-TEST-08 help matches KEYMAP ----------------------------------------------

#[test]
fn help_lists_every_binding() {
    // The keys tab pages, so check parity one binding at a time through the
    // panel's own filter: every `KEYMAP` row is reachable with its context title.
    for b in keymap::KEYMAP {
        let mut v = with_panel(PanelId::Help);
        v.composer.set_text(b.help);
        let s = render_to_string(&v, 160, 50);
        assert!(
            s.contains(&keymap::display(b.key)),
            "{} ({:?}) not in /help\n{s}",
            b.key,
            b.ctx
        );
        assert!(s.contains(b.help), "{} help text missing\n{s}", b.key);
        assert!(
            s.to_ascii_lowercase().contains(b.ctx.title()),
            "{} shown under the wrong context\n{s}",
            b.key
        );
    }
    let _ = Ctx::ALL;
}

// -- R-TEST-09 secret redaction --------------------------------------------------

#[test]
fn secret_never_reaches_the_frame() {
    let mut v = idle();
    v.composer.begin_secret("spacexsi".into());
    let secret = "sk-ZZtopSECRET-9f8e7d";
    for c in secret.chars() {
        v.composer.insert_char(c);
    }
    for (w, h) in SIZES {
        let s = render_to_string(&v, w, h);
        assert!(!s.contains(secret));
        for frag in ["ZZtop", "SECRET", "9f8e7d"] {
            assert!(!s.contains(frag), "{frag} leaked at {w}x{h}\n{s}");
        }
        assert!(s.contains('•'), "mask missing at {w}x{h}");
    }
    let dbg = format!("{v:?}");
    assert!(
        !dbg.contains("ZZtop") || dbg.contains("secret"),
        "Debug must not print the key in the clear"
    );
}

// -- R-TEST-11 redraw budget ------------------------------------------------------

#[test]
fn five_hundred_cached_messages_redraw_fast() {
    let mut v = idle();
    for i in 0..250 {
        let _ = v.submit_user(format!("q{i}"), format!("q{i}"));
        v.on_token(&format!(
            "**a{i}** with `code` and a [link](https://x.y/{i})\n\n```rust\nfn f{i}() {{}}\n```\n"
        ));
        v.busy = false;
    }
    assert_eq!(
        v.messages
            .iter()
            .filter(|m| matches!(m.kind, MessageKind::User | MessageKind::Assistant { .. }))
            .count(),
        500
    );
    // Warm the cache.
    let _ = render_to_string(&v, 120, 40);
    let started = std::time::Instant::now();
    for _ in 0..5 {
        let _ = render_to_string(&v, 120, 40);
    }
    let per_frame = started.elapsed() / 5;
    // 16 ms is the release target; debug builds get a generous multiple.
    let ceiling = if cfg!(debug_assertions) { 250 } else { 16 };
    assert!(
        per_frame.as_millis() < ceiling,
        "redraw took {per_frame:?} (ceiling {ceiling} ms)"
    );
}

// -- key routing through the real dispatcher ---------------------------------------

#[test]
fn f1_opens_help_and_esc_closes_it() {
    let mut v = idle();
    let a = crate::run_keys_handle(&mut v, KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE));
    assert_eq!(a, crate::action::Action::OpenPanel(PanelId::Help));
    let e = env();
    let _ = panel::open(&mut v, PanelId::Help, &e);
    assert!(!v.panels.is_empty());
    let _ = crate::run_keys_handle(&mut v, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(v.panels.is_empty());
}

/// A build turn that edits one file and creates another: the chat shows
/// each edit as numbered rows with the file's own line numbers.
fn edited() -> View {
    edited_on(idle())
}

fn edited_on(mut v: View) -> View {
    let _ = v.submit_user("trim the query".into(), "trim the query".into());
    let old = "import express from 'express'\nconst app = express()\n\napp.get('/search', (req, res) => {\n  const q = req.query.q\n  res.json(find(q))\n})\n\napp.listen(3000)\n";
    let new = old.replace(
        "  const q = req.query.q\n",
        "  const q = (req.query.q || '').trim()\n  if (!q) return res.json([])\n",
    );
    let edit = serde_json::json!({
        "path": "app/server.js",
        "old_string": "  const q = req.query.q\n",
        "new_string": "  const q = (req.query.q || '').trim()\n  if (!q) return res.json([])\n",
    });
    let steps = [
        ("e1", "search_replace", edit, "updated /tmp/proj/app/server.js · −1 +2 lines", Some(old), new),
        (
            "e2",
            "write",
            serde_json::json!({"path": "test/search.test.js", "content": "…"}),
            "created /tmp/proj/test/search.test.js · 6 lines",
            None,
            "import { test } from 'node:test'\nimport assert from 'node:assert'\n\ntest('an empty query finds nothing', async () => {\n  assert.deepEqual(await search(''), [])\n})\n".to_string(),
        ),
    ];
    for (id, name, args, out, before, after) in steps {
        crate::run_events_apply(
            &mut v,
            AgentEvent::ToolCall {
                turn: 0,
                at: 0,
                id: id.into(),
                name: name.into(),
                args: args.clone(),
                role: Role::Build,
                summary: None,
            },
        );
        let path = args["path"].as_str().unwrap();
        crate::run_events_apply(
            &mut v,
            AgentEvent::ToolResult {
                id: id.into(),
                output: out.into(),
                is_error: false,
                duration_ms: Some(3),
                diff: Some(Box::new(ryter_core::diff::FileDiff::new(
                    path, before, &after,
                ))),
            },
        );
    }
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn: 1,
            tools: 2,
            duration_ms: 2100,
        },
    );
    v
}

#[test]
fn snapshot_edit_diff() {
    all_sizes("edit-diff", &edited());
}

/// The conversation: an answered turn folded to one line,
/// then an edit turn on the timeline, closed by what it came to.
fn conversation() -> View {
    let mut v = idle();
    v.panel_visible = false;
    v.cwd = "~/workspace/muzak".into();
    v.git_branch = Some("main".into());
    v.spend = Some(0.012);
    let _ = v.submit_user(
        "why does load() ignore a missing file?".into(),
        "why does load() ignore a missing file?".into(),
    );
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnStarted {
            turn: 1,
            role: Role::Build,
            at: 0,
        },
    );
    v.on_token("A first run has no config yet, so it falls back to the defaults.");
    v.spend = Some(0.014);
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn: 1,
            tools: 0,
            duration_ms: 1800,
        },
    );
    v.turn_spend_from = Some(0.014);
    v.spend = Some(0.018);
    edited_on(v)
}

/// Every run of spaces as one: a row's label and its value, whatever the
/// column's width put between them.
fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn spent(role: Role, usd: Option<f64>) -> AgentEvent {
    AgentEvent::Spend {
        connection: "openrouter".into(),
        model: "m".into(),
        role,
        input_tokens: 100,
        output_tokens: 10,
        cached_tokens: 0,
        cache_write_tokens: 0,
        total_usd: usd,
        incomplete: false,
        scout: false,
        host: None,
        detail: Default::default(),
    }
}

fn edit_of(id: &str, path: &str, before: Option<&str>, after: &str) -> [AgentEvent; 2] {
    [
        AgentEvent::ToolCall {
            turn: 0,
            at: 0,
            id: id.into(),
            name: "write".into(),
            args: serde_json::json!({"path": path, "content": "…"}),
            role: Role::Build,
            summary: None,
        },
        AgentEvent::ToolResult {
            id: id.into(),
            output: format!("wrote {path}"),
            is_error: false,
            duration_ms: Some(3),
            diff: Some(Box::new(ryter_core::diff::FileDiff::new(
                path, before, after,
            ))),
        },
    ]
}

/// One turn in `role`: what the user asked, what happened, and its close.
fn hat_turn(v: &mut View, turn: u64, role: Role, ask: &str, events: Vec<AgentEvent>) {
    v.mode = role;
    let _ = v.submit_user(ask.into(), ask.into());
    crate::run_events_apply(v, AgentEvent::TurnStarted { turn, role, at: 0 });
    for ev in events {
        crate::run_events_apply(v, ev);
    }
    crate::run_events_apply(
        v,
        AgentEvent::TurnFinished {
            turn,
            tools: 0,
            duration_ms: 1200,
        },
    );
}

/// The events of a session with a plan approved, built, reviewed and
/// failed, and the fix being built. Each mode on a model of its own.
fn racked_events() -> Vec<(Role, &'static str, Vec<AgentEvent>)> {
    let old =
        "app.get('/search', (req, res) => {\n  const q = req.query.q\n  res.json(find(q))\n})\n";
    let mid = "app.get('/search', (req, res) => {\n  const q = (req.query.q || '').trim()\n  if (!q) return res.json([])\n  res.json(find(q))\n})\n";
    let new = "app.get('/search', (req, res) => {\n  const q = String(req.query.q ?? '').trim()\n  if (!q) return res.json([])\n  res.json(find(q))\n})\n";
    let test = "import { test } from 'node:test'\nimport assert from 'node:assert'\n\ntest('an empty query finds nothing', async () => {\n  assert.deepEqual(await search(''), [])\n})\n";
    let more = format!(
        "{test}\ntest('a missing query finds nothing', async () => {{\n  assert.deepEqual(await search(), [])\n}})\n"
    );
    let mut build = Vec::new();
    build.extend(edit_of("e1", "app/server.js", Some(old), mid));
    build.extend(edit_of("e2", "test/search.test.js", None, test));
    build.push(spent(Role::Build, Some(0.012)));
    let mut fix = Vec::new();
    fix.extend(edit_of("e3", "app/server.js", Some(mid), new));
    fix.extend(edit_of("e4", "test/search.test.js", Some(test), &more));
    fix.push(spent(Role::Build, Some(0.009)));
    vec![
        (
            Role::Plan,
            "search returns everything for an empty query",
            vec![
                AgentEvent::Token {
                    text: "The handler passes the query straight to find.".into(),
                },
                AgentEvent::Planned { approved: true },
                spent(Role::Plan, Some(0.004)),
            ],
        ),
        (Role::Build, "build the plan", build),
        (
            Role::Plan,
            "review it",
            vec![
                AgentEvent::Token {
                    text: "An empty query returns early, and the test misses the blank case."
                        .into(),
                },
                spent(Role::Plan, Some(0.04)),
            ],
        ),
        (Role::Build, "fix the blocking finding", fix),
    ]
}

/// The screen with its side columns, in build mode, with that session on
/// it.
fn racked() -> View {
    use ryter_core::review::{FileChange, Status};
    let mut v = idle();
    v.panel_visible = true;
    v.cwd = "~/workspace/shop".into();
    v.git_branch = Some("search-patch".into());
    v.session_title = "empty-query fix".into();
    v.sandbox_profile = "workspace".into();
    for c in &mut v.connections {
        c.has_key = true;
    }
    for (hat, conn, model) in [
        ("build", "openrouter", "deepseek/deepseek-pro-latest"),
        ("audit", "openrouter", "anthropic/claude-opus-5.5"),
    ] {
        v.hats.insert(
            hat.into(),
            ryter_core::RoleModel {
                connection: Some(conn.into()),
                model: Some(model.into()),
            },
        );
    }
    for (i, (role, ask, events)) in racked_events().into_iter().enumerate() {
        hat_turn(&mut v, i as u64 + 1, role, ask, events);
    }
    v.ctx_tokens = Some(97_000);
    v.ctx_window = Some(256_000);
    v.ctx_pct = Some(38);
    v.last_tests = Some("✓ 14 passed".into());
    v.uncommitted = Some(vec![
        FileChange {
            path: "app/server.js".into(),
            status: Status::Modified,
            added: 2,
            removed: 1,
            binary: false,
        },
        FileChange {
            path: "test/search.test.js".into(),
            status: Status::Added,
            added: 10,
            removed: 0,
            binary: false,
        },
    ]);
    let mut p = ryter_core::project::ProjectSpend::default();
    p.total_usd = 4.82;
    v.project_spend = Some(p);
    // A minute on from the turns above: the model is not writing now.
    v.now_ms = 60_000;
    v
}

/// An earlier fixture's name: the solo screen with its columns on.
fn with_rail() -> View {
    racked()
}

/// `R-TEST-01`, `R-TEST-02`: the solo screen at every size, and in each
/// hat.
#[test]
fn snapshot_solo() {
    all_sizes("session", &racked());
    for hat in crate::sidebar::HATS {
        let mut v = racked();
        v.mode = hat;
        check_snapshot(
            &format!("session-{hat}-160x50"),
            &render_to_string(&v, 160, 50),
        );
    }
}

/// Workspace default with E quiet chrome, a project that has spent.
fn workspace_be() -> View {
    let mut v = racked();
    v.panel_visible = true;
    if let Some(p) = &mut v.project_spend {
        // Seed this_month, then set the glance totals the board locked.
        p.add(Role::Build, "m", Some(1.24));
        p.total_usd = 4.82;
        p.calls = 40;
        p.unpriced_calls = 3;
        p.sessions = 12;
    }
    v
}

#[test]
fn snapshot_workspace_be() {
    all_sizes("workspace-be", &workspace_be());
    let text = render_to_string(&workspace_be(), 160, 50);
    // The brand's row: the band has a row above it on a tall screen.
    let top = text.lines().find(|l| l.contains("RYTER")).unwrap();
    assert_eq!(top.trim(), "●●● RYTER", "the bar is the brand alone: {top}");
    assert!(!top.contains('☀') && !top.contains('☾'), "{top}");
    assert!(!top.contains(" dusty"), "{top}");
    // The project's cost is on `/spend` and the `$` drawer, not on the
    // rail (2026-11-26): no money figure anywhere on the screen.
    assert!(!text.contains('$'), "{text}");
}

/// Tokens a second over the last two seconds, idle after three without
/// any, and eight seconds of history.
#[test]
fn the_pulse_counts_recent_tokens() {
    let mut p = crate::view::Pulse::default();
    assert_eq!(p.rate(5_000), None);
    p.push(1_000, 50);
    p.push(1_900, 50);
    assert_eq!(p.rate(2_000), Some(50), "100 tokens over two seconds");
    assert_eq!(p.rate(3_500), Some(25), "only the second batch is recent");
    assert_eq!(p.rate(4_950), None, "three seconds of nothing is idle");
    let h = p.history(3_000);
    assert_eq!(h[7], 0);
    assert_eq!(h[6], 50, "the batch at 1.9s, one second ago");
    assert_eq!(h[5], 50, "the batch at 1.0s, two seconds ago");
    // Old arrivals are let go.
    p.push(20_000, 10);
    assert_eq!(p.history(20_000).iter().sum::<u64>(), 10);
}

/// The spend drawer sits on the prompt and is its width: the middle
/// beside the one sidebar, the column and a cell each side between three
/// panes, where from 197 columns the middle is wider than the prompt.
#[test]
fn the_spend_drawer_is_the_prompts_width() {
    for w in [120, 150, 197, 220] {
        let mut v = racked();
        let e = env();
        let _ = panel::open(&mut v, PanelId::SpendDrawer, &e);
        let hit = crate::draw::render_hit(&v, w, 50);
        let text = render_to_string(&v, w, 50);
        // The drawer's lid: its corners are the slab's.
        let top = text
            .lines()
            .find(|r| r.contains('▗') && r.contains('▖'))
            .unwrap_or_else(|| panic!("{w}: no drawer\n{text}"));
        let left = top.chars().position(|c| c == '▗');
        let right = top.chars().position(|c| c == '▖');
        assert_eq!(
            (left, right),
            (
                Some(usize::from(hit.composer.x)),
                Some(usize::from(hit.composer.x + hit.composer.width) - 1)
            ),
            "{w}: the drawer's edges\n{top}"
        );
    }
}

/// `R-DEGRADE-01`: without color the hat on is still told apart, by its
/// mark and by reverse video, and nothing is tinted or drawn in blocks.
#[test]
fn the_hat_is_told_apart_without_color() {
    use ratatui::style::{Color, Modifier};
    let v = racked();
    for mode in [ColorMode::Mono, ColorMode::Ansi16] {
        let theme = Theme::truecolor_dark().degrade(mode);
        let buf = render_buffer(&v, 160, 50, theme);
        let text = render_with_theme(&v, 160, 50, theme);
        assert!(
            text.contains("┃ Build") && text.contains(" Build "),
            "{text}"
        );
        assert!(!text.contains('▄'), "{mode:?}: a watermark");
        // The chip at the head of the prompt.
        let (x, y) = (0..50u16)
            .flat_map(|y| (0..160u16).map(move |x| (x, y)))
            .find(|&(x, y)| {
                buf[(x, y)].symbol() == "B"
                    && buf[(x + 1, y)].symbol() == "u"
                    && buf[(x - 1, y)].symbol() == " "
                    && y > 30
            })
            .unwrap();
        let chip = &buf[(x, y)];
        assert!(chip.modifier.contains(Modifier::BOLD), "{mode:?}");
        if mode == ColorMode::Mono {
            assert!(chip.modifier.contains(Modifier::REVERSED));
            for y in 0..50 {
                for x in 0..160 {
                    assert_eq!(buf[(x, y)].bg, Color::Reset, "bg at {x},{y}");
                }
            }
        }
    }
}

/// `R-TEST-07`: no watermark, anywhere, in any theme: no half-block cell
/// and no cell on a background that isn't one of the theme's own.
#[test]
fn there_is_no_watermark_anywhere() {
    for theme in [Theme::truecolor_dark(), Theme::truecolor_light()] {
        let known = [
            theme.bg,
            theme.sidebar_bg,
            theme.composer_bg,
            theme.panel_bg,
            theme.code_bg,
            theme.sticky_bg,
            theme.selection_bg,
            theme.diff_add_bg,
            theme.diff_del_bg,
            theme.plan,
            theme.build,
            theme.audit,
            // The cursor's cell.
            theme.prompt,
        ];
        for (w, h) in [(160u16, 50u16), (120, 40), (80, 24)] {
            let buf = render_buffer(&racked(), w, h, theme);
            for y in 0..h {
                for x in 0..w {
                    let c = &buf[(x, y)];
                    assert!(c.symbol() != "▄", "a block at {x},{y}");
                    assert!(
                        known.contains(&c.bg) || c.symbol() == "▀" || c.symbol() == "▌",
                        "a tint at {x},{y}: {:?}",
                        c.bg
                    );
                }
            }
        }
    }
}

/// A session saved under a connection's old name keeps it on disk and
/// runs on the new one: the view asks for lists, windows and prices by
/// the name the worker uses.
#[test]
fn a_session_saved_under_the_old_name_fills_the_view_with_the_new() {
    let home = tempfile::TempDir::new().unwrap();
    let cwd = tempfile::TempDir::new().unwrap();
    let s = ryter_core::Session::create(
        home.path(),
        cwd.path(),
        "spacexai".into(),
        "grok-4.6".into(),
    )
    .unwrap();
    let mut v = conversation();
    crate::run::fill_view_from_session(&mut v, &s);
    assert_eq!(v.connection, "spacexsi");
    assert_eq!(s.meta.connection, "spacexai", "the file keeps its name");
}

/// #209: a resumed session's drawer shows no turn until one starts here,
/// whatever the session before it had spent: a $3 session read after a
/// $1 one is not a $2 turn.
#[test]
fn a_resumed_session_has_no_turn_from_the_one_before() {
    let home = tempfile::TempDir::new().unwrap();
    let cwd = tempfile::TempDir::new().unwrap();
    let mut s =
        ryter_core::Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
    s.meta.spend_usd_total = Some(3.0);
    let drawer = |before: Option<f64>| {
        let mut v = conversation();
        v.spend = before;
        v.turn_spend_from = before;
        crate::run::fill_view_from_session(&mut v, &s);
        let _ = panel::open(&mut v, PanelId::SpendDrawer, &env());
        let text = render_to_string(&v, 120, 40);
        let at = text
            .lines()
            .position(|l| l.contains("this turn"))
            .unwrap_or_else(|| panic!("no drawer\n{text}"));
        squash(text.lines().nth(at + 1).unwrap())
    };
    let fresh = drawer(None);
    let after = drawer(Some(1.0));
    assert_eq!(fresh, after);
    assert!(!after.contains("$2"), "{after}");
    assert!(after.contains("— $3"), "{after}");
}

/// The opening screen is priced from the book the agent is built with:
/// this connection's last list over the shipped tables, not the tables
/// alone, so the header shows what the turns are charged at from the
/// first frame.
#[test]
fn the_opening_screen_is_priced_from_the_agents_book() {
    let home = tempfile::TempDir::new().unwrap();
    let cwd = tempfile::TempDir::new().unwrap();
    let s = ryter_core::Session::create(home.path(), cwd.path(), "c".into(), "vendor/m".into())
        .unwrap();
    ryter_core::llm::model_cache::save(
        home.path(),
        "c",
        &[ryter_core::ModelInfo {
            id: "vendor/m".into(),
            context_length: None,
            input_per_million: Some(5.0),
            output_per_million: Some(6.0),
            cached_per_million: None,
            cache_write_per_million: None,
            connection: None,
            created: None,
            tools: None,
            images: None,
            runtime: None,
            reasoning: None,
        }],
    );
    let mut v = View::new("c".into(), "vendor/m".into(), "~/p".into());
    let opts = crate::run::TuiOpts {
        always_approve: false,
        yolo: false,
        rounds: None,
        connection: None,
        model: None,
        sandbox: None,
        session: None,
        hat: None,
    };
    crate::run::populate_view(
        &mut v,
        &ryter_core::Config::default(),
        home.path(),
        cwd.path(),
        false,
        &s,
        true,
        &opts,
    );
    assert_eq!((v.price_in, v.price_out), (Some(5.0), Some(6.0)));
}

/// `R-CORE-01`: a resumed session's rack is the one it had. The saved
/// chat is replayed without its hats; the event log has what happened.
#[test]
fn a_resumed_session_has_the_rack_it_had() {
    let home = tempfile::TempDir::new().unwrap();
    let cwd = tempfile::TempDir::new().unwrap();
    let mut s =
        ryter_core::Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
    let mut live = idle();
    for (i, (role, ask, events)) in racked_events().into_iter().enumerate() {
        let turn = i as u64 + 1;
        s.push_message(ryter_core::Message {
            role: "user".into(),
            content: format!("[hat: {role} — x]\n\n{ask}"),
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        })
        .unwrap();
        s.push_message(ryter_core::Message {
            role: "assistant".into(),
            content: "done".into(),
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        })
        .unwrap();
        let mut all = vec![AgentEvent::TurnStarted { turn, role, at: 0 }];
        all.extend(events);
        for ev in all {
            s.emit(&ev).unwrap();
            crate::run_events_apply(&mut live, ev);
        }
    }
    s.set_mode(Role::Build).unwrap();
    let mut v = conversation();
    crate::run::fill_view_from_session(&mut v, &s);
    for hat in crate::sidebar::HATS {
        assert_eq!(v.rack.of(hat), live.rack.of(hat), "{hat}");
    }
    assert_eq!(v.rack.of(Role::Build).turns, 2);
    assert_eq!(v.rack.of(Role::Plan).plans_approved, 1);
    // What each hat said is in its color again.
    let hats: Vec<Option<Role>> = v
        .messages
        .iter()
        .filter(|m| matches!(m.kind, MessageKind::Assistant { .. }))
        .map(|m| m.meta.hat)
        .collect();
    assert_eq!(
        hats,
        [
            Some(Role::Plan),
            Some(Role::Build),
            Some(Role::Plan),
            Some(Role::Build)
        ]
    );
    // A new session starts with an empty rack.
    v.reset_transcript();
    assert!(!crate::sidebar::HATS.into_iter().any(|h| v.rack.worn(h)));
}

/// `R-START-07`: `/settings` picks the hat a new session opens in, and
/// says what each choice means.
#[test]
fn settings_pick_the_hat_a_session_starts_in() {
    let mut v = with_panel(PanelId::Settings);
    let text = render_to_string(&v, 120, 40);
    let flat = squash(&text);
    assert!(flat.contains("start in ‹ auto ›"), "{text}");
    assert!(text.contains("plans and builds on its own"), "{text}");
    // It leads the form: the first thing a new user is asked to decide.
    assert!(text.find("STARTUP").unwrap() < text.find("TURNS").unwrap());
    for (want, note) in [
        ("plan", "read and propose first"),
        ("build", "straight to work"),
        ("last", "the mode this project closed in"),
        ("auto", "plans and builds on its own"),
    ] {
        let _ = crate::run_keys_handle(&mut v, KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        let text = render_to_string(&v, 120, 40);
        assert!(
            squash(&text).contains(&format!("‹ {want} ›")) && text.contains(note),
            "{want}:\n{text}"
        );
    }
}

/// The root is noted only when it isn't the folder Ryter runs in.
#[test]
fn the_project_root_is_noted_only_for_a_folder_inside_a_repository() {
    let home = tempfile::TempDir::new().unwrap();
    let repo = tempfile::TempDir::new().unwrap();
    ryter_core::git::ensure_repo(repo.path()).unwrap();
    std::fs::create_dir_all(repo.path().join("app")).unwrap();
    let mut v = with_rail();
    crate::run::load_project_spend(&mut v, home.path(), repo.path());
    assert!(v.project_spend.is_some());
    assert_eq!(v.project_root, None, "Ryter runs at the root");
    crate::run::load_project_spend(&mut v, home.path(), &repo.path().join("app"));
    let name = repo
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(
        v.project_root
            .as_deref()
            .is_some_and(|r| r.ends_with(&name)),
        "{:?}",
        v.project_root
    );
}

#[test]
fn snapshot_conversation() {
    all_sizes("conversation", &conversation());
}

/// The count behind the welcome's `/sessions` hint follows the disk: it
/// is read again when the open session changes and after a delete, the
/// open session is never counted, and a session with nothing in it is
/// nothing to go back to.
#[test]
fn the_sessions_count_follows_new_and_delete() {
    use ryter_core::Session;
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let create = || Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
    let mut v = idle();
    v.messages.clear();
    v.ryter_home = Some(home.path().to_path_buf());
    v.workspace = Some(cwd.path().to_path_buf());
    let mut a = create();
    a.push_message(ryter_core::Message {
        role: "user".into(),
        content: "hi".into(),
        tool_call_id: None,
        tool_calls: None,
        messages_blocks: None,
        reasoning_details: None,
        parts: Vec::new(),
    })
    .unwrap();
    v.session_id = a.meta.id.to_string();
    v.refresh_sessions_count();
    assert_eq!(
        v.sessions_count, 0,
        "the open session is not one to go back to"
    );
    assert!(!render_to_string(&v, 120, 40).contains("/sessions"));
    // `/new`: the worker says which session is open now, and the one
    // just left is on disk with a message in it.
    let b = create();
    crate::run_events_apply(
        &mut v,
        AgentEvent::Session {
            id: b.meta.id.to_string(),
            title: String::new(),
        },
    );
    assert_eq!(v.sessions_count, 1, "the session just left counts");
    let text = render_to_string(&v, 120, 40);
    assert!(text.contains("/sessions"), "{text}");
    // `/new` again from the empty one: nothing more to go back to.
    let c = create();
    crate::run_events_apply(
        &mut v,
        AgentEvent::Session {
            id: c.meta.id.to_string(),
            title: String::new(),
        },
    );
    assert_eq!(v.sessions_count, 1, "an empty session is not counted");
    // The one with a message deleted: the hint goes.
    let dir = a.dir.clone();
    drop(a);
    Session::remove(&dir).unwrap();
    v.refresh_sessions_count();
    assert_eq!(v.sessions_count, 0);
    assert!(!render_to_string(&v, 120, 40).contains("/sessions"));
}

/// The startup path itself: a project with a session on disk opens with
/// the hint, and one without opens without it. `populate_view` is given
/// the home and the project the way `run` gives them, and sets the view's
/// own copies before it counts; nothing is set by hand here.
#[test]
fn the_startup_reads_the_sessions_count_from_the_disk() {
    use ryter_core::Session;
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let cfg = ryter_core::Config::default();
    let opts = crate::TuiOpts {
        always_approve: false,
        yolo: false,
        rounds: None,
        connection: None,
        model: None,
        sandbox: None,
        session: None,
        hat: None,
    };
    let create = || Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
    // First start: nothing on disk but the session just created.
    let first = create();
    let mut v = idle();
    v.messages.clear();
    crate::run_populate_view(
        &mut v,
        &cfg,
        home.path(),
        cwd.path(),
        true,
        &first,
        true,
        &opts,
    );
    assert_eq!(v.sessions_count, 0, "a fresh project");
    assert!(!render_to_string(&v, 120, 40).contains("/sessions"));
    // A turn, then the binary is started again in the same project.
    let mut first = first;
    first
        .push_message(ryter_core::Message {
            role: "user".into(),
            content: "hi".into(),
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        })
        .unwrap();
    drop(first);
    let second = create();
    let mut v = idle();
    v.messages.clear();
    crate::run_populate_view(
        &mut v,
        &cfg,
        home.path(),
        cwd.path(),
        true,
        &second,
        true,
        &opts,
    );
    assert_eq!(v.sessions_count, 1, "the earlier session is on disk");
    assert_eq!(v.workspace.as_deref(), Some(cwd.path()));
    assert_eq!(v.ryter_home.as_deref(), Some(home.path()));
    let text = render_to_string(&v, 120, 40);
    assert!(text.contains("/sessions"), "{text}");
}

/// A session with nothing in it yet, at each size, with and without an
/// earlier session to go back to.
#[test]
fn snapshot_workspace_opening() {
    let mut v = idle();
    v.messages.clear();
    all_sizes("workspace-opening", &v);
    v.sessions_count = 2;
    all_sizes("workspace-opening-resume", &v);
}

/// Every size leaves the conversation at least 70 columns, and a queued
/// message said on the prompt's edge, in every colour mode.
#[test]
fn workspace_keeps_the_conversation_and_every_hat_accessible() {
    for (width, height) in SIZES {
        for theme in [
            Theme::truecolor_dark(),
            Theme::truecolor_light(),
            Theme::truecolor_dark().degrade(ColorMode::Ansi256),
            Theme::default_16(),
            Theme::truecolor_dark().degrade(ColorMode::Mono),
        ] {
            let mut v = racked();
            let hit = crate::draw::render_hit(&v, width, height);
            assert!(hit.chat.width >= 70, "{width}x{height}: {:?}", hit.chat);
            v.queued.push("next task".into());
            let text = render_with_theme(&v, width, height, theme);
            assert!(text.contains("queued"), "{width}x{height}\n{text}");
        }
    }
}

/// The model picker says where its list stands: from the cache while a
/// fresh one downloads, or that the provider is slow.
#[test]
fn the_model_picker_says_where_its_list_stands() {
    let mut v = edited();
    let p = crate::panel::models::Models::new(&mut v, None);
    v.panels.push(Box::new(p));
    crate::run_events_apply(
        &mut v,
        AgentEvent::ModelsNote {
            note: Some("from 2 h ago · refreshing".into()),
        },
    );
    let text = render_to_string(&v, 120, 30);
    assert!(text.contains("from 2 h ago · refreshing"), "{text}");
    crate::run_events_apply(&mut v, AgentEvent::ModelsNote { note: None });
    assert!(!render_to_string(&v, 120, 30).contains("refreshing"));
}

/// A model the worker tried and found unusable (ryter-app's check, the
/// window's too) is said in the chat in the shared words, and the picker's
/// status names why; one that answered says nothing.
#[test]
fn a_failed_model_check_is_said_in_the_chat_and_the_picker() {
    let mut v = edited();
    let p = crate::panel::models::Models::new(&mut v, None);
    v.panels.push(Box::new(p));
    crate::run_events_apply(
        &mut v,
        AgentEvent::ModelChecked {
            seat: "plan".into(),
            connection: "openrouter".into(),
            model: "m/x".into(),
            error: Some("no credits".into()),
        },
    );
    let line = ryter_app::wording::model_unusable("plan", "m/x", "no credits");
    assert!(v.messages.iter().any(|m| m.body.contains(&line)), "no line");
    let text = render_to_string(&v, 120, 30);
    assert!(text.contains("m/x: no credits"), "{text}");
    let before = v.messages.len();
    crate::run_events_apply(
        &mut v,
        AgentEvent::ModelChecked {
            seat: "plan".into(),
            connection: "openrouter".into(),
            model: "m/y".into(),
            error: None,
        },
    );
    assert_eq!(v.messages.len(), before);
    assert!(!render_to_string(&v, 120, 30).contains("m/x: no credits"));
}

/// A repo with one committed file changed in two places.
fn changes_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "ryter@test"]);
    git(&["config", "user.name", "ryter"]);
    git(&["config", "commit.gpgsign", "false"]);
    let old: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    std::fs::write(dir.path().join("config.rs"), &old).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    let new = old
        .replace("line 3\n", "line three\n")
        .replace("line 25\n", "line twenty-five\nextra\n");
    std::fs::write(dir.path().join("config.rs"), new).unwrap();
    dir
}

/// `$` opens the spend drawer above the composer: the turn, the session, and
/// the project side by side, by role.
#[test]
fn snapshot_spend_drawer() {
    let mut v = conversation();
    let mut p = ryter_core::project::ProjectSpend::default();
    p.total_usd = 2.29;
    p.sessions = 6;
    p.calls = 501;
    p.by_role.insert("builder".into(), 0.83);
    p.by_role.insert("auditor".into(), 0.73);
    p.by_role.insert("orchestrator".into(), 0.46);
    p.by_role.insert("architect".into(), 0.27);
    v.project_spend = Some(p);
    let a = crate::run::keys::handle(
        &mut v,
        KeyEvent::new(KeyCode::Char('$'), KeyModifiers::NONE),
    );
    assert_eq!(a, Action::OpenPanel(PanelId::SpendDrawer));
    let e = env();
    let _ = panel::open(&mut v, PanelId::SpendDrawer, &e);
    let text = render_to_string(&v, 120, 40);
    check_snapshot("spend-drawer-120x40", &text);
    assert!(
        text.contains("project · muzak") && text.contains("$2.29"),
        "{text}"
    );
    // A dollar sign inside a message is just text.
    let mut v = conversation();
    v.composer.insert_str("echo ");
    let a = crate::run::keys::handle(
        &mut v,
        KeyEvent::new(KeyCode::Char('$'), KeyModifiers::NONE),
    );
    assert_ne!(a, Action::OpenPanel(PanelId::SpendDrawer));
}

/// The spend review (0.75.0) in the TUI: `/spend` with its speed and
/// hit-rate columns and sub-rows, the by-day view, the `$` drawer's speed
/// line, and `/context`'s one line on the last cache miss.
#[test]
fn snapshot_spend_review() {
    let records = crate::panel::spend::review::session().spend_records;
    let with = |v: &mut View| {
        v.spend = Some(0.15);
        v.spend_records = records.clone();
        v.refresh_spend();
    };
    let mut v = idle();
    with(&mut v);
    let _ = panel::open(&mut v, PanelId::Spend, &env());
    all_sizes("panel-spend-review", &v);
    let text = render_to_string(&v, 160, 50);
    assert!(
        text.contains("cache hit 33% · median TTFT 800 ms") && text.contains("└ scout"),
        "{text}"
    );
    // `g` to the day view.
    for _ in 0..7 {
        let _ = panel::handle_key(
            &mut v,
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
        );
    }
    let text = render_to_string(&v, 120, 40);
    check_snapshot("panel-spend-review-day-120x40", &text);
    assert!(text.contains("2026-12-19"), "{text}");

    let mut v = conversation();
    with(&mut v);
    let _ = panel::open(&mut v, PanelId::SpendDrawer, &env());
    let text = render_to_string(&v, 120, 40);
    check_snapshot("spend-drawer-review-120x40", &text);
    assert!(text.contains("cache hit 33%"), "{text}");

    let mut v = idle();
    with(&mut v);
    let _ = panel::open(&mut v, PanelId::Context, &env());
    let text = render_to_string(&v, 120, 40);
    check_snapshot("panel-context-miss-120x40", &text);
    assert!(
        text.contains("last cache miss: rewind (turn 2, opus)"),
        "{text}"
    );
}

/// The whole conversation: the welcome note, the first turn folded to one
/// line, the edit turn on the timeline and its closing line.
#[test]
fn the_conversation_folds_finished_turns_and_closes_each() {
    let mut v = conversation();
    // A new turn is pinned to the top; scroll up to see what came before.
    render_to_string(&v, 120, 60);
    v.scroll.to_top(false);
    let text = render_to_string(&v, 120, 60);
    check_snapshot("whole-120x60", &text);
    assert!(text.contains("·  welcome · /help for keys"), "{text}");
    assert!(
        text.contains("why does load() ignore a missing file?") && text.contains("✓ answered  ▸"),
        "the first turn folds to one line:\n{text}"
    );
    assert!(
        !text.contains("A first run has no config"),
        "its answer is folded away"
    );
    assert!(
        text.lines().any(|l| l
            .trim_end()
            .ends_with("╰─ ✓ 2 tools · 2 files (1 new, 1 changed, +8 −1) · 2.1s"))
            && !text.contains('$'),
        "{text}"
    );
    // ^O shows everything whole.
    let mut v = conversation();
    v.diffs_expanded = true;
    render_to_string(&v, 120, 60);
    v.scroll.to_top(false);
    assert!(render_to_string(&v, 120, 60).contains("A first run has no config"));
}

/// `S-01` for diffs: the glyph snapshot can't see the tint, so check the
/// cells. An added row is tinted green to the chat's right edge, a removed
/// row red, and context not at all.
#[test]
fn edit_rows_are_tinted_to_the_edge() {
    let t = Theme::truecolor_dark();
    let buf = render_buffer(&edited(), 120, 40, t);
    let row_of = |needle: &str| {
        (0..buf.area.height)
            .find(|y| {
                let line: String = (0..buf.area.width)
                    .map(|x| buf[(x, *y)].symbol().to_string())
                    .collect();
                line.contains(needle)
            })
            .unwrap_or_else(|| panic!("no row with {needle}"))
    };
    let bg_at = |x: u16, y: u16| buf[(x, y)].bg;
    let added = row_of("+   if (!q)");
    let removed = row_of("-   const q = req.query.q");
    let context = row_of("app.get('/search'");
    // Where the chat pane ends: the last column the added row tints.
    let edge = (0..buf.area.width)
        .rev()
        .find(|x| bg_at(*x, added) == t.diff_add_bg)
        .unwrap();
    let hit = crate::draw::render_hit(&edited(), buf.area.width, buf.area.height);
    assert!(edge > hit.chat.x + 40, "tint stops at column {edge}");
    let start = (0..buf.area.width)
        .find(|x| bg_at(*x, added) == t.diff_add_bg)
        .unwrap();
    assert!(
        start <= hit.chat_text.x + 4,
        "tint starts at column {start}"
    );
    for x in start..=edge {
        assert_eq!(bg_at(x, added), t.diff_add_bg, "added row, column {x}");
        assert_eq!(bg_at(x, removed), t.diff_del_bg, "removed row, column {x}");
        assert_ne!(bg_at(x, context), t.diff_add_bg);
        assert_ne!(bg_at(x, context), t.diff_del_bg);
    }
}

/// When a hat on another model speaks in the same turn, the conversation names
/// each model as it takes over. Named once a turn, the builder's words
/// after a review read as the reviewer's.
#[test]
fn a_model_is_named_again_after_another_has_spoken() {
    let mut v = idle();
    v.hats.insert(
        "audit".into(),
        ryter_core::config::RoleModel {
            connection: Some("openrouter".into()),
            model: Some("x-ai/reviewer-x".into()),
        },
    );
    let _ = v.submit_user("change it".into(), "change it".into());
    let hat = |v: &mut View, role| crate::run_events_apply(v, AgentEvent::ModeChanged { role });
    v.on_token("Changing the greeting.");
    hat(&mut v, ryter_core::Role::Audit);
    v.on_token("The word is wrong.\n\nVERDICT: FAIL");
    hat(&mut v, ryter_core::Role::Build);
    v.on_token("Fixing the word.");
    hat(&mut v, ryter_core::Role::Audit);
    v.on_token("Nothing to report.\n\nVERDICT: PASS");
    let screen = render_to_string(&v, 120, 50);
    let at = |what: &str| {
        screen
            .lines()
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("no {what:?} in\n{screen}"))
    };
    let named: Vec<usize> = screen
        .lines()
        .enumerate()
        .filter(|(_, l)| l.contains("◆  grok-4.6") || l.contains("◆  reviewer-x"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(named.len(), 4, "each takeover is named:\n{screen}");
    // Each name is the line above the words it heads.
    for (name, words) in named.iter().zip([
        "Changing the greeting.",
        "The word is wrong.",
        "Fixing the word.",
        "Nothing to report.",
    ]) {
        assert_eq!(*name + 1, at(words), "{screen}");
    }
    let name = |i: usize| screen.lines().nth(named[i]).unwrap_or("").to_string();
    assert!(
        name(0).contains("grok-4.6") && name(2).contains("grok-4.6"),
        "{screen}"
    );
    assert!(
        name(1).contains("reviewer-x") && name(3).contains("reviewer-x"),
        "{screen}"
    );
    // The same model speaking twice running is named once.
    v.on_token(" Done.");
    crate::run_events_apply(
        &mut v,
        AgentEvent::Notice {
            message: "a note".into(),
        },
    );
    v.on_token("And a second step.");
    let screen = render_to_string(&v, 120, 50);
    assert_eq!(
        screen
            .lines()
            .filter(|l| l.contains("◆  reviewer-x") || l.contains("◆  grok-4.6"))
            .count(),
        4,
        "{screen}"
    );
}

/// Not a test: renders preview scenes in the themes named by
/// `RYTER_PREVIEW_THEMES` (`name=path.toml,…`; `dark` is built in) as ANSI
/// files in `RYTER_PREVIEW_OUT`, for comparing looks side by side.
#[test]
#[ignore]
fn render_theme_preview() {
    let Ok(out) = std::env::var("RYTER_PREVIEW_OUT") else {
        return;
    };
    let themes = std::env::var("RYTER_PREVIEW_THEMES").unwrap_or_default();
    let ansi = |buf: &ratatui::buffer::Buffer| {
        use ratatui::style::{Color, Modifier};
        let rgb = |c: Color| crate::theme::to_rgb(c);
        let mut s = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let cell = &buf[(x, y)];
                s.push_str("\x1b[0m");
                if let Some((r, g, b)) = rgb(cell.fg) {
                    s.push_str(&format!("\x1b[38;2;{r};{g};{b}m"));
                }
                if let Some((r, g, b)) = rgb(cell.bg) {
                    s.push_str(&format!("\x1b[48;2;{r};{g};{b}m"));
                }
                if cell.modifier.contains(Modifier::BOLD) {
                    s.push_str("\x1b[1m");
                }
                s.push_str(cell.symbol());
            }
            s.push_str("\x1b[0m\n");
        }
        s
    };
    type Scene = (&'static str, Box<dyn Fn() -> View>);
    let scenes: Vec<Scene> = vec![
        ("chat", Box::new(racked)),
        (
            "models",
            Box::new(|| {
                let mut v = edited();
                let m = |id: &str, i: f64, o: f64| ryter_core::ModelInfo {
                    id: id.into(),
                    context_length: Some(256_000),
                    input_per_million: Some(i),
                    output_per_million: Some(o),
                    cached_per_million: None,
                    cache_write_per_million: None,
                    connection: Some("openrouter".into()),
                    created: None,
                    tools: Some(true),
                    images: None,
                    runtime: None,
                    reasoning: None,
                };
                let mut p = crate::panel::models::Models::new(&mut v, None);
                p.set_models(
                    &v,
                    &[
                        m("anthropic/claude-opus-5.5", 5.0, 25.0),
                        m("deepseek/deepseek-v4.1-flash", 0.04, 0.29),
                        m("openai/gpt-5.5", 5.0, 15.0),
                        m("x-ai/grok-4.7", 1.6, 4.8),
                        m("z-ai/glm-5.3", 0.4, 1.6),
                        m("moonshotai/kimi-k3", 1.0, 4.0),
                    ],
                    &[],
                    &[],
                );
                v.panels.push(Box::new(p));
                crate::panel::sync_composer(&mut v);
                v
            }),
        ),
        (
            "permission",
            Box::new(|| {
                let mut v = edited();
                let old = "app.get('/search', (req, res) => {\n  const q = req.query.q\n  res.json(find(q))\n})\n";
                let new = old.replace(
                    "  const q = req.query.q\n",
                    "  const q = (req.query.q || '').trim()\n  if (!q) return res.json([])\n",
                );
                v.panels.push(Box::new(
                    PermissionModal::new("search_replace".into(), "app/server.js".into())
                        .with_preview(Some(Box::new(ryter_core::diff::FileDiff::new(
                            "app/server.js",
                            Some(old),
                            &new,
                        )))),
                ));
                v
            }),
        ),
    ];
    for spec in std::iter::once("dark=").chain(themes.split(',').filter(|s| !s.is_empty())) {
        let (name, path) = spec.split_once('=').unwrap();
        let theme = if path.is_empty() {
            Theme::truecolor_dark()
        } else {
            Theme::from_file(std::path::Path::new(path)).unwrap()
        };
        for (scene, make) in &scenes {
            let buf = render_buffer(&make(), 120, 34, theme);
            std::fs::write(format!("{out}/{scene}-{name}.ansi"), ansi(&buf)).unwrap();
        }
    }
}

fn chat_bodies(v: &View) -> Vec<String> {
    v.messages.iter().map(|m| m.body.clone()).collect()
}

fn product(running: bool) -> AgentEvent {
    AgentEvent::Product {
        running,
        at: "2026-10-01 14:02".into(),
        address: Some("http://localhost:8000".into()),
        stop: Some("docker compose down".into()),
    }
}

/// A product Ryter started is said once when it comes up, `/stop` is how
/// it is stopped, and quitting asks about it instead of leaving it behind
/// without a word.
#[test]
fn a_running_product_is_named_and_asked_about_on_quit() {
    let mut v = conversation();
    crate::run_events_apply(&mut v, product(true));
    crate::run_events_apply(&mut v, product(true));
    let said: Vec<String> = chat_bodies(&v)
        .into_iter()
        .filter(|b| b.contains("the project is running"))
        .collect();
    assert_eq!(
        said,
        [
            "the project is running at http://localhost:8000, started 14:02 · /stop stops it (docker compose down)"
        ]
    );
    assert!(v.product.is_some());
    // The question on quit, as it was drawn for the user.
    v.panels.push(Box::new(crate::panel::modal::StopModal));
    let text = render_to_string(&v, 120, 40);
    for want in [
        "stop the project?",
        "Ryter started it for the test at 14:02.",
        "docker compose down",
        "⏎ stop it",
        "n leave it running",
    ] {
        assert!(text.contains(want), "missing {want:?}:\n{text}");
    }
    let key = |v: &mut View, code| {
        crate::run_keys_handle(
            v,
            crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE),
        )
    };
    assert_eq!(
        key(&mut v, crossterm::event::KeyCode::Enter),
        Action::QuitAnswer { stop: true }
    );
    v.panels.push(Box::new(crate::panel::modal::StopModal));
    assert_eq!(
        key(&mut v, crossterm::event::KeyCode::Char('n')),
        Action::QuitAnswer { stop: false }
    );
    // Stopped: nothing left to ask about.
    crate::run_events_apply(&mut v, product(false));
    assert!(v.product.is_none());
}

/// The project's own commands read as what they do in the chat.
#[test]
fn the_projects_commands_are_named_for_what_they_do() {
    let mut v = conversation();
    for (id, action, cmd) in [
        ("p1", "start", "docker compose up -d --wait"),
        (
            "p2",
            "test",
            "docker compose run --rm web pytest -q (+1 more)",
        ),
    ] {
        crate::run_events_apply(
            &mut v,
            AgentEvent::ToolCall {
                turn: 0,
                at: 0,
                id: id.into(),
                name: "run_project".into(),
                args: serde_json::json!({ "action": action }),
                role: Role::Build,
                summary: Some(cmd.into()),
            },
        );
    }
    // Each says how it went: started, and the tests' own totals.
    for (id, output) in [
        (
            "p1",
            "Started in 14s: http://localhost:8000/healthz answered 200.",
        ),
        ("p2", "$ pytest -q\n21 passed in 3.2s\n"),
    ] {
        crate::run_events_apply(
            &mut v,
            AgentEvent::ToolResult {
                id: id.into(),
                output: output.into(),
                is_error: false,
                duration_ms: Some(14_000),
                diff: None,
            },
        );
    }
    let details: Vec<String> = v
        .messages
        .iter()
        .filter(|m| matches!(m.kind, crate::chat::MessageKind::Tool { .. }))
        .map(|m| m.meta.detail.clone().unwrap_or_default())
        .collect();
    assert!(
        details.contains(&"✓".to_string()) && details.iter().any(|d| d.starts_with("✓ 21 passed")),
        "{details:?}"
    );
    let steps: Vec<(String, String)> = v
        .messages
        .iter()
        .filter_map(|m| match &m.kind {
            crate::chat::MessageKind::Tool { name, .. } => {
                Some((name.clone(), m.meta.label.clone().unwrap_or_default()))
            }
            _ => None,
        })
        .collect();
    assert!(
        steps.contains(&("start".into(), "docker compose up -d --wait".into()))
            && steps.contains(&(
                "test".into(),
                "docker compose run --rm web pytest -q (+1 more)".into()
            )),
        "{steps:?}"
    );
}

/// `Tab` trades plan and build, and so does `Shift+Tab`, which went between
/// two rows of modes until the audit and scribe were removed. A panel that
/// is open keeps its own keys.
#[test]
fn tab_and_shift_tab_trade_plan_and_build() {
    use ryter_core::Role;
    let mut v = idle();
    let press = |v: &mut View, shift: bool| {
        let code = if shift {
            KeyCode::BackTab
        } else {
            KeyCode::Tab
        };
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    for shift in [false, true] {
        v.set_mode(Role::Plan);
        assert!(matches!(press(&mut v, shift), Action::SetMode(Role::Build)));
        v.set_mode(Role::Build);
        assert!(matches!(press(&mut v, shift), Action::SetAuto));
        v.auto = true;
        assert!(matches!(press(&mut v, shift), Action::SetMode(Role::Plan)));
        v.auto = false;
    }
    // A session saved in a mode that is gone opens in plan.
    v.set_mode(Role::Audit);
    assert_eq!(v.mode, Role::Plan);
    // The hints name the one key.
    v.set_mode(Role::Build);
    let foot = render_to_string(&v, 160, 50);
    let foot = foot.lines().last().unwrap();
    assert!(
        foot.contains("tab mode") && !foot.contains("⇧tab"),
        "{foot}"
    );
    // A panel that is open keeps Tab for itself.
    v.panels
        .push(Box::new(PermissionModal::new("bash".into(), "ls".into())));
    assert!(!matches!(press(&mut v, false), Action::SetMode(_)));
    assert!(!matches!(press(&mut v, true), Action::SetMode(_)));
}

/// `R-HATS-06`: the hats block names `.ryter/plan.md` when it is there,
/// with its day and heading, and says nothing of a file that isn't.
#[test]
fn the_hats_block_names_the_plan_and_audit_files() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join(".ryter")).unwrap();
    std::fs::write(
        dir.path().join(".ryter/plan.md"),
        "# Upload size limit and a delete check\n\nsteps\n",
    )
    .unwrap();
    let mut v = racked();
    v.workspace = Some(dir.path().to_path_buf());
    v.refresh_uncommitted();
    let shown = render_to_string(&v, 160, 50);
    let text = squash(&shown);
    assert!(text.contains("plan.md"), "{text}");
    // The instruments' Plan block has the heading whole, over two rows.
    let (_, insp_w) = crate::workspace::columns(160, true);
    let pane: String = shown
        .lines()
        .map(|l| {
            l.chars()
                .skip(usize::from(160 - insp_w))
                .filter(|c| *c != '│' && *c != '┊')
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert!(squash(&pane).contains("upload size limit"), "{pane}");
    assert!(!text.contains("audit.md"), "{text}");
    let label = crate::view::file_label(&dir.path().join(".ryter/plan.md")).unwrap();
    assert!(label.ends_with(" upload size limit"), "{label}");
    assert!(crate::view::file_label(&dir.path().join(".ryter/audit.md")).is_none());
}

#[test]
fn the_wheel_scrolls_an_open_panel() {
    use crossterm::event::{MouseEvent, MouseEventKind};
    let mut v = idle();
    let plan: String = (1..=60)
        .map(|i| format!("{i}. step number {i}\n"))
        .collect();
    v.panels.push(Box::new(crate::panel::plan::PlanModal::new(
        "Long".into(),
        plan,
        0,
    )));
    let shown = |v: &View| render_to_string(v, 120, 30);
    assert!(shown(&v).contains("step number 1\n") || shown(&v).contains("1. step number 1"));
    let wheel = |v: &mut View, kind: MouseEventKind| {
        crate::run_mouse_handle(
            v,
            MouseEvent {
                kind,
                column: 20,
                row: 10,
                modifiers: KeyModifiers::NONE,
            },
        )
    };
    for _ in 0..6 {
        let _ = wheel(&mut v, MouseEventKind::ScrollDown);
    }
    let after = shown(&v);
    assert!(!after.contains("1. step number 1"), "{after}");
    assert!(after.contains("step number 19"), "{after}");
    for _ in 0..6 {
        let _ = wheel(&mut v, MouseEventKind::ScrollUp);
    }
    assert!(shown(&v).contains("1. step number 1"));
    // The panel still has the screen: the chat behind it did not move.
    assert!(!v.panels.is_empty());
}

#[test]
fn the_reasoning_pane_opens_under_the_status_row() {
    {
        let mut v = mid_stream(ActivityMode::Collapsed);
        crate::run_events_apply(
            &mut v,
            AgentEvent::Reasoning {
                text: "first the loop, then the tests ".repeat(30),
            },
        );
        let shown = render_to_string(&v, 160, 42);
        assert!(
            !shown.contains("^r  reasoning  ▾"),
            "the strip is gone\n{shown}"
        );
        assert!(
            !shown.contains("reasoning · "),
            "collapsed is the row alone\n{shown}"
        );
        // ^r opens the pane right under the row.
        let _ = crate::run_keys_handle(
            &mut v,
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL),
        );
        assert_eq!(v.activity.mode, ActivityMode::Expanded);
        let shown = render_to_string(&v, 160, 42);
        let lines: Vec<&str> = shown.lines().collect();
        let status = lines
            .iter()
            .position(|l| l.contains("thinking · "))
            .unwrap_or_else(|| panic!("no status row\n{shown}"));
        let header = lines
            .iter()
            .position(|l| l.contains("reasoning · "))
            .unwrap_or_else(|| panic!("no pane header\n{shown}"));
        assert_eq!(header, status + 1, "the pane is under the row\n{shown}");
        // The fixture's own reasoning and the text pushed here both speak
        // of the loop: the pane's rows are the ones that do.
        let body = lines
            .iter()
            .skip(header + 1)
            .take_while(|l| l.contains("loop"))
            .count();
        assert!(
            (3..=13).contains(&body),
            "the pane is capped at a third: {body} rows\n{shown}"
        );
        // The turn ends: the row goes, and the pane sits where the turn
        // closed.
        let turn = v.turn;
        crate::run_events_apply(
            &mut v,
            AgentEvent::TurnFinished {
                turn,
                tools: 0,
                duration_ms: 1000,
            },
        );
        let shown = render_to_string(&v, 160, 42);
        assert!(!shown.contains("thinking · "), "{shown}");
        let lines: Vec<&str> = shown.lines().collect();
        let header = lines
            .iter()
            .position(|l| l.contains("reasoning · "))
            .unwrap_or_else(|| panic!("no pane after the turn\n{shown}"));
        let after = lines
            .iter()
            .skip(header + 1)
            .any(|l| l.contains("first the loop"));
        assert!(after, "the reasoning stays readable\n{shown}");
        {
            let closing = lines[..header]
                .iter()
                .rposition(|l| l.contains("╰─"))
                .unwrap_or_else(|| panic!("no closing line\n{shown}"));
            assert!(header > closing, "{shown}");
        }
        // ^r again closes it.
        let _ = crate::run_keys_handle(
            &mut v,
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL),
        );
        assert!(!render_to_string(&v, 160, 42).contains("reasoning · "));
    }
}

/// A click on the status row opens the pane, and a click on the pane's
/// header closes it, on both screens.
#[test]
fn a_click_on_the_status_row_toggles_the_pane() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    {
        let mut v = mid_stream(ActivityMode::Collapsed);
        crate::run_events_apply(&mut v, AgentEvent::Reasoning { text: "so ".into() });
        let hit = crate::draw::render_hit(&v, 160, 42);
        assert!(
            hit.activity.height >= 1,
            "the row is a target: {:?}",
            hit.activity
        );
        let event = |kind: MouseEventKind, row: u16, col: u16| MouseEvent {
            kind,
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        };
        // A click is a press and a release in one cell; the press alone
        // does nothing, since it may be the start of a drag.
        let click = |v: &mut View, hit: &crate::draw::Hit, row: u16, col: u16| {
            let left = MouseButton::Left;
            let _ =
                crate::run_mouse_handle_with(v, event(MouseEventKind::Down(left), row, col), hit);
            crate::run_mouse_handle_with(v, event(MouseEventKind::Up(left), row, col), hit)
        };
        let down = event(
            MouseEventKind::Down(MouseButton::Left),
            hit.activity.y,
            hit.activity.x + 3,
        );
        let _ = crate::run_mouse_handle_with(&mut v, down, &hit);
        assert_eq!(v.activity.mode, ActivityMode::Collapsed, "not yet");
        let _ = click(&mut v, &hit, hit.activity.y, hit.activity.x + 3);
        assert_eq!(v.activity.mode, ActivityMode::Expanded);
        let hit = crate::draw::render_hit(&v, 160, 42);
        assert!(
            hit.activity.height >= 2,
            "row and header: {:?}",
            hit.activity
        );
        // The header, one row below the status row.
        let _ = click(&mut v, &hit, hit.activity.y + 1, hit.activity.x + 3);
        assert_eq!(v.activity.mode, ActivityMode::Collapsed);
        // A click elsewhere in the chat does nothing to it.
        let _ = click(&mut v, &hit, hit.chat.y, hit.chat.x + 3);
        assert_eq!(v.activity.mode, ActivityMode::Collapsed);
    }
}

/// A running turn ends on a row that moves: the spinner and what the model
/// is doing, with the time and the tokens, dropped in that order as the
/// screen narrows. The row goes when the turn ends.
#[test]
fn a_running_turn_ends_on_a_live_status_row() {
    let mut v = mid_stream(ActivityMode::Collapsed);
    let wide = render_to_string(&v, 160, 50);
    assert!(
        wide.contains("writing · 0:12 · 59 tokens"),
        "writing with time and tokens:\n{wide}"
    );
    let narrow = render_to_string(&v, 60, 24);
    assert!(
        narrow.contains("writing · 0:12") && !narrow.contains("59 tokens"),
        "{narrow}"
    );
    // Thinking: a reasoning delta.
    crate::run_events_apply(&mut v, AgentEvent::Reasoning { text: "so ".into() });
    assert!(render_to_string(&v, 160, 50).contains("thinking · 0:12"));
    // Running a tool.
    crate::run_events_apply(
        &mut v,
        AgentEvent::ToolCall {
            turn: 0,
            at: 0,
            id: "t2".into(),
            name: "bash".into(),
            args: serde_json::json!({"command": "cargo test"}),
            role: Role::Build,
            summary: Some("cargo test".into()),
        },
    );
    assert!(render_to_string(&v, 160, 50).contains("running cargo test · 0:12"));
    // Nothing for three seconds while thinking: waiting for the model.
    crate::run_events_apply(
        &mut v,
        AgentEvent::ToolResult {
            id: "t2".into(),
            output: "ok".into(),
            is_error: false,
            duration_ms: Some(5),
            diff: None,
        },
    );
    v.tick(12_345 + crate::activity::WAIT_AFTER_MS);
    let waiting = render_to_string(&v, 160, 50);
    assert!(
        waiting.contains("waiting for the model · 0:15"),
        "{waiting}"
    );
    // A prompt open: waiting for the user.
    v.activity.verb = crate::activity::Verb::Waiting;
    assert!(render_to_string(&v, 160, 50).contains("waiting for you"));
    // The turn ends: the row goes.
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn: 2,
            tools: 1,
            duration_ms: 15_000,
        },
    );
    let done = render_to_string(&v, 160, 50);
    assert!(
        !done.contains("waiting for") && !done.contains("thinking ·"),
        "{done}"
    );
}

/// Busy with nothing arriving, the pulse card says `waiting`; idle says
/// `idle`; the reasoning pane says what is happening while it is empty.
#[test]
fn an_empty_wait_is_said_on_the_pulse_and_in_the_pane() {
    let mut v = idle();
    v.activity = crate::activity::Activity::new(ActivityMode::Expanded);
    let _ = v.submit_user("plan it".into(), "plan it".into());
    v.tick(20_000);
    let text = render_to_string(&v, 160, 50);
    assert!(text.contains("waiting"), "{text}");
    assert!(text.contains("nothing streamed yet"), "{text}");
    assert!(text.contains("think on the server"), "{text}");
    assert!(!text.contains(" idle"), "{text}");
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn: 1,
            tools: 0,
            duration_ms: 1,
        },
    );
    let text = render_to_string(&v, 160, 50);
    assert!(
        text.contains("idle") || text.contains("no reasoning stream"),
        "{text}"
    );
}

/// The drain stops to paint after a tool's result, or after a run of
/// events, so a batch of tool calls arrives as rows over frames.
#[test]
fn the_drain_pauses_to_paint_after_a_tool_result() {
    let mut v = mid_stream(ActivityMode::Collapsed);
    let (tx, rx) = std::sync::mpsc::channel();
    for i in 0..3 {
        tx.send(AgentEvent::ToolCall {
            turn: 0,
            at: 0,
            id: format!("w{i}"),
            name: "write".into(),
            args: serde_json::json!({"path": format!("f{i}.txt"), "content": "x"}),
            role: Role::Build,
            summary: None,
        })
        .unwrap();
        tx.send(AgentEvent::ToolResult {
            id: format!("w{i}"),
            output: "created".into(),
            is_error: false,
            duration_ms: Some(1),
            diff: None,
        })
        .unwrap();
    }
    let (n, paused) = crate::run::drain_events(&mut v, &rx);
    assert_eq!(
        (n, paused),
        (2, true),
        "a call and its result, then a paint"
    );
    let (n, paused) = crate::run::drain_events(&mut v, &rx);
    assert_eq!((n, paused), (2, true));
    let (n, paused) = crate::run::drain_events(&mut v, &rx);
    assert_eq!((n, paused), (2, true));
    let (n, paused) = crate::run::drain_events(&mut v, &rx);
    assert_eq!((n, paused), (0, false), "nothing left");
    for _ in 0..40 {
        tx.send(AgentEvent::Reasoning { text: "a ".into() })
            .unwrap();
    }
    let (n, paused) = crate::run::drain_events(&mut v, &rx);
    assert_eq!((n, paused), (32, true), "a run of events pauses too");
}

// -- The allow card: inset, the chat pushed up, announced ----------------------

/// A view mid-turn on the rack screen with a long reply and a card asking
/// about an edit: what the user sees when the build hat wants a yes.
fn asking(width_lines: usize) -> View {
    let mut v = mid_stream(ActivityMode::Collapsed);
    let reply: String = (0..width_lines)
        .map(|i| format!("reply line {i}\n"))
        .collect();
    v.on_token(&reply);
    let old: String = (0..60).map(|i| format!("row {i}\n")).collect();
    let new = old.replace("row 30\n", "row thirty\n");
    let diff = ryter_core::diff::FileDiff::new("app/server.js", Some(&old), &new);
    v.panels.push(Box::new(
        PermissionModal::new("search_replace".into(), "app/server.js".into())
            .with_preview(Some(Box::new(diff)))
            .with_answers(false, Some("edits to files in the project".into()))
            .with_context(Some("Next the form text".into()), 0),
    ));
    v.activity.note_ask("allow?");
    v
}

#[test]
fn snapshot_allow_card_on_the_rack() {
    all_sizes("allow", &asking(8));
}

/// The chat is laid out above the card, not under it: the reply's last
/// line and the status row stay in sight.
#[test]
fn the_chat_moves_up_for_the_allow_card() {
    let v = asking(60);
    let drawn = render_to_string(&v, 160, 42);
    let lines: Vec<&str> = drawn.lines().collect();
    let card = lines.iter().position(|l| l.contains('▗')).unwrap();
    let last = lines
        .iter()
        .position(|l| l.contains("reply line 59"))
        .unwrap();
    let status = lines
        .iter()
        .position(|l| l.contains("waiting for you · allow?"))
        .unwrap();
    assert!(
        last < card,
        "the reply's last line is above the card:\n{drawn}"
    );
    assert!(status < card, "the status row is above the card:\n{drawn}");
    // And the card is capped at a third of the column, scrolling inside.
    let bottom = lines.iter().position(|l| l.contains('▝')).unwrap();
    let height = bottom - card + 1;
    assert!(height <= 42 / 3, "card is {height} rows:\n{drawn}");
    assert!(
        lines[bottom - 1].contains("wheel more of the change"),
        "{drawn}"
    );
}

/// A view mid-turn on the rack screen with a long reply and the build hat
/// proposing how the project runs: the run-file card.
fn proposing_run(width_lines: usize) -> View {
    let mut v = mid_stream(ActivityMode::Collapsed);
    let reply: String = (0..width_lines)
        .map(|i| format!("reply line {i}\n"))
        .collect();
    v.on_token(&reply);
    let rows = [
        ("start", "docker compose up -d --wait"),
        ("ready", "http://localhost:8000/healthz"),
        ("test", "docker compose run --rm web pytest -q"),
        ("stop", "docker compose down"),
    ]
    .iter()
    .map(|(l, c)| (l.to_string(), c.to_string()))
    .collect();
    v.panels
        .push(Box::new(crate::panel::plan::PlanModal::run(rows, None, 0)));
    v.activity.note_ask("run?");
    v
}

#[test]
fn snapshot_run_file_card() {
    all_sizes("modal-run-file", &proposing_run(8));
}

/// The foot names the card's keys in the warn color, then the ways out.
#[test]
fn the_foot_shows_the_cards_keys_in_warn() {
    let v = asking(8);
    let theme = Theme::truecolor_dark();
    let buf = render_buffer(&v, 160, 42, theme);
    let foot = buf.area.height - 1;
    let text: String = (0..buf.area.width)
        .map(|x| buf[(x, foot)].symbol().to_string())
        .collect();
    assert!(
        text.contains("⏎ allow") && text.contains("n deny"),
        "{text}"
    );
}

/// The allow card's own key row holds `⏎`, `⇧⏎` and `n` on a narrow column
/// too: the scope is said in a word, and a key that doesn't fit is left
/// out without taking the ones after it.
#[test]
fn the_allow_cards_key_row_keeps_its_keys_when_narrow() {
    for (w, h) in [(100u16, 30u16), (80, 24), (160, 42)] {
        let v = asking(8);
        let shown = render_to_string(&v, w, h);
        let row = shown
            .lines()
            .find(|l| l.contains("⏎ allow"))
            .unwrap_or_else(|| panic!("{w}x{h}: no key row\n{shown}"));
        assert!(
            row.contains("⇧⏎ allow edits this session") && row.contains("n deny"),
            "{w}x{h}: {row}"
        );
    }
}

/// What each question asks, as the status row says it; and the bell.
#[test]
fn a_question_is_named_and_may_ring() {
    use ryter_core::user_io::UserRequest;
    let (p, _) = std::sync::mpsc::channel();
    let (a, _) = std::sync::mpsc::channel();
    let (q, _) = std::sync::mpsc::channel();
    let perm = |tool: &str| UserRequest::Permission {
        tool: tool.into(),
        summary: "x".into(),
        preview: None,
        strict: false,
        scope: None,
        whole: false,
        asks: None,
        reads_only: false,
        no_undo: false,
        reply: p.clone(),
    };
    assert_eq!(crate::run::ask_for(&perm("bash")), "allow?");
    assert_eq!(crate::run::ask_for(&perm("audit")), "audit?");
    assert_eq!(
        crate::run::ask_for(&UserRequest::Plan {
            title: "t".into(),
            plan: "p".into(),
            reply: a.clone()
        }),
        "plan?"
    );
    assert_eq!(
        crate::run::ask_for(&UserRequest::Run {
            rows: Vec::new(),
            note: None,
            reply: a
        }),
        "run?"
    );
    assert_eq!(
        crate::run::ask_for(&UserRequest::Question {
            title: None,
            question: "?".into(),
            options: Vec::new(),
            reply: q
        }),
        "question"
    );
    let (pw, _) = std::sync::mpsc::channel();
    assert_eq!(
        crate::run::ask_for(&UserRequest::Password {
            prompt: "[sudo] password for kim:".into(),
            again: false,
            reply: pw
        }),
        "password"
    );
    let mut v = mid_stream(ActivityMode::Collapsed);
    v.activity.note_ask("plan?");
    assert!(render_to_string(&v, 160, 42).contains("waiting for you · plan?"));
    // A delta ends the question's word.
    v.activity.note_delta(v.now_ms);
    v.activity.verb = crate::activity::Verb::Writing;
    assert!(!render_to_string(&v, 160, 42).contains("waiting for you"));
    // The bell: once when on, never when off.
    let mut out = Vec::new();
    crate::run::ring(&mut out, crate::run::bells_for(true)).unwrap();
    assert_eq!(out, b"\x07");
    let mut out = Vec::new();
    crate::run::ring(&mut out, crate::run::bells_for(false)).unwrap();
    assert!(out.is_empty());
}

/// A command as root asks on a card of its own: `y` only, no "always",
/// and it says the password comes next.
#[test]
fn snapshot_root_permission_card() {
    let mut v = asking(8);
    v.panels.clear();
    v.panels.push(Box::new(
        PermissionModal::new(
            format!("bash {}", ryter_core::tools::AS_ROOT),
            "sudo dnf install -y alsa-lib-devel pkgconf".into(),
        )
        .with_answers(true, None),
    ));
    let drawn = render_to_string(&v, 176, 50);
    // The title says what it is; the command is in the body, once, whole.
    assert!(
        drawn.contains("allow? · run as root · asked every time"),
        "{drawn}"
    );
    assert_eq!(
        drawn
            .matches("sudo dnf install -y alsa-lib-devel pkgconf")
            .count(),
        1,
        "{drawn}"
    );
    assert!(drawn.contains("your password is asked next"), "{drawn}");
    assert!(
        drawn.contains("⏎ allow once") && !drawn.contains("always"),
        "{drawn}"
    );
    all_sizes("modal-permission-root", &v);
}

/// A key with no modifier.
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn password_panel(again: bool) -> (View, std::sync::mpsc::Receiver<Option<(String, bool)>>) {
    let mut v = asking(8);
    v.panels.clear();
    let (reply, answer) = std::sync::mpsc::channel();
    let opened = v.now_ms;
    v.panels
        .push(Box::new(crate::panel::modal::PasswordModal::new(
            "[sudo] password for kim:".into(),
            again,
            reply,
            opened,
        )));
    panel::sync_composer(&mut v);
    (v, answer)
}

#[test]
fn snapshot_password_panel() {
    let (mut v, _answer) = password_panel(false);
    for c in "hunter2".chars() {
        crate::run::keys::handle(&mut v, key(KeyCode::Char(c)));
    }
    all_sizes("modal-password", &v);
    let (v, _answer) = password_panel(true);
    assert!(render_to_string(&v, 120, 40).contains("sudo did not accept that one"));
}

/// What is typed for sudo is shown as dots, stays out of the composer,
/// and reaches the reply channel and nothing else. Every character is the
/// password's, `?` and a paste included.
#[test]
fn a_password_is_typed_into_its_own_field() {
    let (mut v, answer) = password_panel(false);
    for c in "p?ss wörd".chars() {
        assert_eq!(
            crate::run::keys::handle(&mut v, key(KeyCode::Char(c))),
            Action::None
        );
    }
    crate::run::paste_handle(&mut v, "-pasted\nand a second line\n");
    crate::run::keys::handle(&mut v, key(KeyCode::Char('x')));
    crate::run::keys::handle(&mut v, key(KeyCode::Backspace));
    assert!(v.composer.is_empty(), "nothing reaches the composer");
    assert!(!v.panels.show_keys, "`?` is a character here");
    for (w, h) in SIZES {
        let drawn = render_to_string(&v, w, h);
        assert!(drawn.contains("••••••••••••••••"), "{w}x{h}: {drawn}");
        for part in ["p?ss", "wörd", "pasted"] {
            assert!(!drawn.contains(part), "{w}x{h} shows {part}");
        }
    }
    assert!(!format!("{:?}", v.panels).contains("pasted"));
    // An Enter that arrives with the panel is not an answer.
    crate::run::keys::handle(&mut v, key(KeyCode::Enter));
    assert!(answer.try_recv().is_err());
    assert_eq!(v.panels.kinds(), ["password"]);
    v.now_ms += crate::panel::modal::ENTER_GUARD_MS;
    // Tab: don't keep it.
    crate::run::keys::handle(&mut v, key(KeyCode::Tab));
    assert!(render_to_string(&v, 120, 40).contains("not at all · tab: keep it 5 minutes"));
    crate::run::keys::handle(&mut v, key(KeyCode::Enter));
    assert_eq!(
        answer.try_recv().unwrap(),
        Some(("p?ss wörd-pasted".to_string(), false))
    );
    assert!(v.panels.is_empty());
}

/// Esc refuses; an empty Enter sends nothing; a cancelled turn, which
/// closes every card, ends sudo's wait.
#[test]
fn a_password_can_be_refused() {
    let (mut v, answer) = password_panel(false);
    v.now_ms += crate::panel::modal::ENTER_GUARD_MS;
    crate::run::keys::handle(&mut v, key(KeyCode::Enter));
    assert!(answer.try_recv().is_err(), "nothing typed, nothing sent");
    crate::run::keys::handle(&mut v, key(KeyCode::Esc));
    assert_eq!(answer.try_recv().unwrap(), None);
    assert!(v.panels.is_empty());

    let (mut v, answer) = password_panel(false);
    crate::run::keys::handle(&mut v, key(KeyCode::Char('x')));
    v.panels.pop();
    assert_eq!(
        answer.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    );
}

// -- selecting with the mouse ------------------------------------------------

/// Where `needle` starts on a drawn screen: column, row.
/// Where `needle` is anywhere on the screen, the pinned question included.
fn find_anywhere(buf: &ratatui::buffer::Buffer, needle: &str) -> (u16, u16) {
    for y in 0..buf.area.height {
        let row: Vec<&str> = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        let text = row.concat();
        if let Some(at) = text.find(needle) {
            let column = text[..at].chars().count();
            return (column as u16, y);
        }
    }
    panic!("{needle:?} is not on the screen");
}

/// Where `needle` is on the conversation: the stage between the hats and
/// the instruments (which quote the conversation), under the pinned
/// question and its dotted rule.
fn find_on(buf: &ratatui::buffer::Buffer, needle: &str) -> (u16, u16) {
    let (side_w, insp_w) = crate::workspace::columns(buf.area.width, true);
    let (lo, hi) = (side_w, buf.area.width.saturating_sub(insp_w));
    let row_text =
        |y: u16| -> String { (lo..hi).map(|x| buf[(x, y)].symbol().to_string()).collect() };
    let dotted =
        |y: u16| row_text(y).trim().chars().all(|c| c == '‥') && !row_text(y).trim().is_empty();
    for y in 0..buf.area.height {
        if dotted(y) || (y + 1 < buf.area.height && dotted(y + 1)) {
            continue;
        }
        let text = row_text(y);
        if let Some(at) = text.find(needle) {
            let column = usize::from(lo) + text[..at].chars().count();
            return (column as u16, y);
        }
    }
    panic!("{needle:?} is not on the screen");
}

fn mouse(
    kind: crossterm::event::MouseEventKind,
    (column, row): (u16, u16),
    modifiers: KeyModifiers,
) -> crossterm::event::MouseEvent {
    crossterm::event::MouseEvent {
        kind,
        column,
        row,
        modifiers,
    }
}

/// Press at `from`, drag to `to`, and let go. Returns the screen as it was
/// drawn with the button still down, and what the release asked for.
fn drag(
    v: &mut View,
    (w, h): (u16, u16),
    from: (u16, u16),
    to: (u16, u16),
    modifiers: KeyModifiers,
) -> (ratatui::buffer::Buffer, Action) {
    use crossterm::event::{MouseButton, MouseEventKind};
    let left = MouseButton::Left;
    let hit = crate::draw::render_hit(v, w, h);
    let a =
        crate::run_mouse_handle_with(v, mouse(MouseEventKind::Down(left), from, modifiers), &hit);
    assert_eq!(a, Action::None);
    let a = crate::run_mouse_handle_with(v, mouse(MouseEventKind::Drag(left), to, modifiers), &hit);
    assert_eq!(a, Action::None);
    let held = render_buffer(v, w, h, Theme::truecolor_dark());
    let a = crate::run_mouse_handle_with(v, mouse(MouseEventKind::Up(left), to, modifiers), &hit);
    (held, a)
}

/// What a release copies, read as the loop reads it.
fn copied(v: &View, held: &ratatui::buffer::Buffer, a: Action) -> String {
    match a {
        Action::CopySelection(sel) => sel.text(v, held, Theme::truecolor_dark()),
        other => panic!("nothing to copy: {other:?}"),
    }
}

fn talking(reply: &str) -> View {
    let mut v = idle();
    v.ui.line_numbers = false;
    let _ = v.submit_user("summarise".into(), "summarise".into());
    v.on_token(reply);
    v
}

const PROSE: &str = "alpha beta gamma\n\nsecond paragraph here\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n";

/// A wide character is one character, though it takes two cells.
#[test]
fn a_wide_character_is_copied_once() {
    let theme = Theme::truecolor_dark();
    let mut v = talking("start 日本語 and 한글 end\n");
    let plain = render_buffer(&v, 120, 40, theme);
    let from = find_on(&plain, "start");
    let (x, y) = find_on(&plain, "end");
    // `find_on` counts characters; the wide ones took five more cells.
    let (held, a) = drag(&mut v, (120, 40), from, (x + 5 + 2, y), KeyModifiers::NONE);
    assert_eq!(copied(&v, &held, a), "start 日本語 and 한글 end");
}

/// Hold the button and drag: the text between is highlighted, and letting
/// go copies it. The highlight and the copy are the conversation's text,
/// not the timeline beside it.
#[test]
fn dragging_over_the_conversation_highlights_and_copies_its_text() {
    let theme = Theme::truecolor_dark();
    {
        let mut v = talking(PROSE);
        let size = (176, 50);
        let plain = render_buffer(&v, size.0, size.1, theme);
        let from = find_on(&plain, "beta");
        let (x, y) = find_on(&plain, "paragraph");
        let to = (x + 8, y);
        let (held, a) = drag(&mut v, size, from, to, KeyModifiers::NONE);
        // What is highlighted: from the press to the pointer, and whole
        // rows of text between; nothing left of the text.
        let lit = |x: u16, y: u16| held[(x, y)].bg == theme.selection_bg;
        assert!(lit(from.0, from.1) && lit(to.0, to.1));
        assert!(!lit(from.0 - 1, from.1), "before the press");
        assert!(!lit(to.0 + 1, to.1), "after the pointer");
        let hit = crate::draw::render_hit(&v, size.0, size.1);
        assert!(lit(hit.chat_text.x, to.1), "the row's start");
        assert!(
            !lit(hit.chat_text.x - 1, to.1) && !lit(hit.chat.x, from.1 + 1),
            "the timeline is not text"
        );
        assert_eq!(copied(&v, &held, a), "beta gamma\n\nsecond paragraph");
        assert!(v.selection.is_none(), "the highlight goes");
        let after = render_buffer(&v, size.0, size.1, theme);
        assert!(after[(from.0, from.1)].bg != theme.selection_bg);
    }
}

/// A click is not a selection: nothing is highlighted and nothing copied,
/// and what a click did before, it still does.
#[test]
fn a_click_selects_nothing() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let theme = Theme::truecolor_dark();
    let mut v = talking(PROSE);
    let hit = crate::draw::render_hit(&v, 176, 50);
    let at = find_on(&render_buffer(&v, 176, 50, theme), "beta");
    let none = KeyModifiers::NONE;
    let down = mouse(MouseEventKind::Down(MouseButton::Left), at, none);
    assert_eq!(
        crate::run_mouse_handle_with(&mut v, down, &hit),
        Action::None
    );
    let held = render_buffer(&v, 176, 50, theme);
    assert!(held[(at.0, at.1)].bg != theme.selection_bg);
    let up = mouse(MouseEventKind::Up(MouseButton::Left), at, none);
    assert_eq!(crate::run_mouse_handle_with(&mut v, up, &hit), Action::None);
    assert!(v.selection.is_none());
    // The status row still opens the pane: on the release, in the cell
    // it was pressed in.
    let row = (hit.activity.x + 3, hit.activity.y);
    let down = mouse(MouseEventKind::Down(MouseButton::Left), row, none);
    let _ = crate::run_mouse_handle_with(&mut v, down, &hit);
    assert_eq!(
        v.activity.mode,
        ActivityMode::Collapsed,
        "a press is not yet a click"
    );
    let up = mouse(MouseEventKind::Up(MouseButton::Left), row, none);
    assert_eq!(crate::run_mouse_handle_with(&mut v, up, &hit), Action::None);
    assert_eq!(v.activity.mode, ActivityMode::Expanded);
    assert!(v.selection.is_none());
}

/// With Alt held the selection is a rectangle: a column of a code block
/// without what is beside it.
#[test]
fn alt_drag_selects_a_rectangle() {
    let theme = Theme::truecolor_dark();
    let mut v = talking(PROSE);
    let plain = render_buffer(&v, 176, 50, theme);
    let (x, y) = find_on(&plain, "fn main");
    let (held, a) = drag(
        &mut v,
        (176, 50),
        (x, y),
        (x + 10, y + 2),
        KeyModifiers::ALT,
    );
    assert!(held[(x + 10, y)].bg == theme.selection_bg);
    assert!(held[(x + 11, y + 1)].bg != theme.selection_bg);
    assert_eq!(copied(&v, &held, a), "fn main() {\n    println\n}");
}

fn many_lines() -> View {
    let lines: String = (0..120).map(|i| format!("line {i}\n")).collect();
    talking(&format!("```\n{lines}```\n"))
}

/// The highlight is on the text, not on the screen: when the conversation
/// scrolls under a held button, it goes with the text, and what has left
/// the screen is still copied.
#[test]
fn a_selection_stays_on_its_text_when_the_conversation_scrolls() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let theme = Theme::truecolor_dark();
    let mut v = many_lines();
    let size = (100, 30);
    let hit = crate::draw::render_hit(&v, size.0, size.1);
    let plain = render_buffer(&v, size.0, size.1, theme);
    let from = find_on(&plain, "line 110");
    let (x, y) = find_on(&plain, "line 112");
    let none = KeyModifiers::NONE;
    let left = MouseButton::Left;
    let _ =
        crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Down(left), from, none), &hit);
    let _ = crate::run_mouse_handle_with(
        &mut v,
        mouse(MouseEventKind::Drag(left), (x + 7, y), none),
        &hit,
    );
    v.scroll.scroll_by(-5, true);
    let held = render_buffer(&v, size.0, size.1, theme);
    let moved = find_on(&held, "line 110");
    assert_eq!(moved, (from.0, from.1 + 5), "the text moved down five rows");
    assert!(held[(moved.0, moved.1)].bg == theme.selection_bg);
    assert!(held[(from.0, from.1)].bg != theme.selection_bg);
    // Scrolled out of sight, and copied all the same.
    v.scroll.scroll_by(-60, true);
    let gone = render_buffer(&v, size.0, size.1, theme);
    let a = crate::run_mouse_handle_with(
        &mut v,
        mouse(MouseEventKind::Up(left), (x + 7, y), none),
        &hit,
    );
    assert_eq!(copied(&v, &gone, a), "line 110\nline 111\nline 112");
}

/// Held past the top of the conversation, the pointer pulls it down a row
/// at a time, and the selection takes in what comes into view: more than a
/// screen can be copied.
#[test]
fn holding_past_the_edge_scrolls_and_selects_on() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let theme = Theme::truecolor_dark();
    let mut v = many_lines();
    let size = (100, 30);
    let hit = crate::draw::render_hit(&v, size.0, size.1);
    let plain = render_buffer(&v, size.0, size.1, theme);
    let (x, y) = find_on(&plain, "line 115");
    let none = KeyModifiers::NONE;
    let left = MouseButton::Left;
    let _ = crate::run_mouse_handle_with(
        &mut v,
        mouse(MouseEventKind::Down(left), (x + 7, y), none),
        &hit,
    );
    let above = (x, hit.chat.y.saturating_sub(1));
    let _ =
        crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Drag(left), above, none), &hit);
    assert_eq!(v.selection.as_ref().map(|s| s.pull), Some(-1));
    let top_before = v.scroll.effective.get();
    for step in 1..=60u64 {
        v.tick(v.now_ms + 50);
        let _ = render_buffer(&v, size.0, size.1, theme);
        assert!(step < 60 || v.scroll.effective.get() < top_before);
    }
    assert_eq!(top_before - v.scroll.effective.get(), 60, "a row a tick");
    let held = render_buffer(&v, size.0, size.1, theme);
    let a =
        crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Up(left), above, none), &hit);
    let text = copied(&v, &held, a);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.len() > 60, "more than a screen: {}", lines.len());
    assert_eq!(lines.last().copied(), Some("line 115"));
    assert!(text.contains("line 60\nline 61\nline 62"), "{text}");
    // At the top there is nothing more to pull.
    let mut v = many_lines();
    let _ = render_buffer(&v, size.0, size.1, theme);
    v.scroll.to_top(true);
    let hit = crate::draw::render_hit(&v, size.0, size.1);
    assert_eq!(v.scroll.effective.get(), 0);
    let at = find_on(&render_buffer(&v, size.0, size.1, theme), "line 3");
    let _ = crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Down(left), at, none), &hit);
    let _ =
        crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Drag(left), above, none), &hit);
    let head = v.selection.as_ref().map(|s| s.head);
    v.tick(v.now_ms + 50);
    assert_eq!(v.selection.as_ref().map(|s| s.head), head);
}

/// Outside the conversation a selection is the screen's cells, kept to the
/// pane it began in: the composer's text, or anything on the screen while a
/// panel is open.
#[test]
fn the_composer_and_a_panel_can_be_selected_too() {
    let theme = Theme::truecolor_dark();
    let mut v = talking(PROSE);
    for c in "hello world".chars() {
        crate::run::keys::handle(&mut v, key(KeyCode::Char(c)));
    }
    let plain = render_buffer(&v, 120, 40, theme);
    let (x, y) = find_on(&plain, "hello world");
    // Dragged far above the composer: it stays in the composer.
    let (held, a) = drag(
        &mut v,
        (120, 40),
        (x + 10, y),
        (x + 6, 2),
        KeyModifiers::NONE,
    );
    assert_eq!(copied(&v, &held, a), "world");
    assert!(held[(x + 6, 2)].bg != theme.selection_bg);

    let mut v = asking(8);
    let plain = render_buffer(&v, 120, 40, theme);
    let (x, y) = find_on(&plain, "app/server.js");
    let (held, a) = drag(&mut v, (120, 40), (x, y), (x + 12, y), KeyModifiers::NONE);
    assert_eq!(copied(&v, &held, a), "app/server.js");
    assert_eq!(v.panels.kinds(), ["permission"], "the card is still up");
}

/// The rows a selection reads are the rows the pane draws.
#[test]
fn the_documents_rows_are_the_rows_on_the_screen() {
    use crate::chat::layout;
    let theme = Theme::truecolor_dark();
    let v = many_lines();
    let text = |l: &ratatui::text::Line<'_>| -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    };
    let frame = layout::frame(&v, 80, 24, theme);
    let off = frame.resolved.offset;
    let rows = layout::rows(&v, 80, 24, theme, off, off + 24);
    assert_eq!(
        rows.iter().map(text).collect::<Vec<_>>(),
        frame.lines.iter().map(text).collect::<Vec<_>>()
    );
    // Past the end there are no rows.
    assert_eq!(
        layout::rows(&v, 80, 24, theme, frame.doc_rows, frame.doc_rows + 9).len(),
        0
    );
}

/// A copy is said on the last row for a moment, and then the row is the
/// keys again.
#[test]
fn a_copy_is_said_on_the_last_row_and_goes() {
    assert_eq!(crate::select::describe("one\ntwo\nthree"), "copied 3 lines");
    assert_eq!(crate::select::describe("word"), "copied 4 characters");
    assert_eq!(crate::select::describe("x"), "copied 1 character");
    {
        let mut v = talking(PROSE);
        v.flash("copied 3 lines");
        let drawn = render_to_string(&v, 120, 40);
        let last = drawn.lines().last().unwrap_or_default();
        assert_eq!(last.trim(), "copied 3 lines", "the row is its own");
        v.tick(v.now_ms + 5_000);
        assert!(!render_to_string(&v, 120, 40).contains("copied 3 lines"));
    }
}

/// A code block is copied as code: without the box drawn around it, its
/// line numbers, or the margin it sits in.
#[test]
fn a_code_block_is_copied_without_its_frame() {
    let theme = Theme::truecolor_dark();
    let code =
        "fn main() {\n    let n = 2;\n    if n > 1 {\n        println!(\"{n}\");\n    }\n}\n";
    for numbers in [true, false] {
        let mut v = talking(&format!("Here it is:\n\n```rust\n{code}```\n\nDone.\n"));
        v.ui.line_numbers = numbers;
        let plain = render_buffer(&v, 176, 50, theme);
        assert_eq!(
            render_to_string(&v, 176, 50).contains("1 fn main"),
            numbers,
            "line numbers are drawn when they are on"
        );
        // From the first line of the code to its last brace.
        let from = find_on(&plain, "fn main");
        let (_, y) = find_on(&plain, "Done.");
        let (x, _) = find_on(&plain, "    let n");
        let last = (x, y - 3);
        assert_eq!(plain[(last.0, last.1)].symbol(), "}");
        let (held, a) = drag(&mut v, (176, 50), from, last, KeyModifiers::NONE);
        assert_eq!(copied(&v, &held, a), code.trim_end(), "numbers: {numbers}");
        // From the sentence before it to the one after: the frame's rules
        // are empty rows, and the code keeps its own indentation.
        let from = find_on(&plain, "Here it is");
        let (x, y) = find_on(&plain, "Done.");
        let (held, a) = drag(&mut v, (176, 50), from, (x + 4, y), KeyModifiers::NONE);
        let text = copied(&v, &held, a);
        assert!(text.starts_with("Here it is:\n"), "{text:?}");
        assert!(text.ends_with("\nDone."), "{text:?}");
        assert_eq!(
            text,
            format!("Here it is:\n\n{}\n\nDone.", code.trim_end()),
            "numbers: {numbers}"
        );
    }
}

/// Deleting a session is a question like every other: `d` asks, Enter
/// deletes, `n` keeps. Nothing is typed to confirm.
#[test]
fn deleting_a_session_is_a_plain_question() {
    use ryter_core::Session;
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let my_env = PanelEnv {
        home: home.path().to_path_buf(),
        cwd: cwd.path().to_path_buf(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    };
    let mut old = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
    old.set_title("the pager fix").unwrap();
    let id = old.meta.id.to_string();
    drop(old);
    let mut v = idle();
    v.session_id = "another".into();
    let _ = panel::open(&mut v, PanelId::Sessions(SessionsMode::Browse), &my_env);
    let legend = |v: &View| v.panels.top().map(|p| p.legend(v)).unwrap_or_default();
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    assert!(legend(&v).contains("d delete"), "{}", legend(&v));
    press(&mut v, KeyCode::Char('d'));
    assert_eq!(legend(&v), "⏎ delete · n keep · esc");
    let shown = render_to_string(&v, 120, 40);
    assert!(
        shown.contains("delete \u{201c}the pager fix\u{201d}"),
        "{shown}"
    );
    assert!(!shown.contains("type `"), "{shown}");
    // `n` keeps it: back to the list, nothing deleted.
    assert_eq!(press(&mut v, KeyCode::Char('n')), Action::None);
    assert!(legend(&v).contains("d delete"), "{}", legend(&v));
    assert_eq!(Session::list(home.path(), cwd.path()).unwrap().len(), 1);
    // Enter deletes it.
    press(&mut v, KeyCode::Char('d'));
    assert_eq!(press(&mut v, KeyCode::Enter), Action::DeleteSession(id));
}

/// Removing a hook is the same question: Enter removes, `n` keeps, and
/// the word `remove` is no longer typed.
#[test]
fn removing_a_hook_is_a_plain_question() {
    let mut v = idle();
    v.hooks = vec![ryter_core::HookConfig {
        event: "PreToolUse".into(),
        command: Some("echo hi".into()),
        url: None,
        matcher: None,
        ..Default::default()
    }];
    let _ = panel::open(&mut v, PanelId::Hooks, &env());
    let legend = |v: &View| v.panels.top().map(|p| p.legend(v)).unwrap_or_default();
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    press(&mut v, KeyCode::Char('d'));
    assert_eq!(legend(&v), "⏎ remove · n keep · esc");
    assert!(render_to_string(&v, 120, 40).contains("remove PreToolUse → echo hi?"));
    press(&mut v, KeyCode::Char('n'));
    assert_eq!(v.hooks.len(), 1, "n keeps the hook");
    press(&mut v, KeyCode::Char('d'));
    assert_eq!(press(&mut v, KeyCode::Enter), Action::SaveHooks);
    assert!(v.hooks.is_empty(), "Enter removes it");
}

/// #237: `/hooks` lists the user's hooks and the trusted project's side
/// by side; a project's is tagged, says what it is on Enter, and `d` on it
/// is refused in the window's words, nothing removed or saved.
#[test]
fn a_projects_hook_is_listed_and_kept() {
    let mut v = idle();
    v.hooks = vec![
        ryter_core::HookConfig {
            event: "PreToolUse".into(),
            command: Some("mine.sh".into()),
            ..Default::default()
        },
        ryter_core::HookConfig {
            event: "Stop".into(),
            command: Some("theirs.sh".into()),
            project: true,
            ..Default::default()
        },
    ];
    let _ = panel::open(&mut v, PanelId::Hooks, &env());
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    let shown = render_to_string(&v, 140, 40);
    assert!(
        shown.contains("mine.sh") && shown.contains("theirs.sh"),
        "{shown}"
    );
    assert!(shown.contains("command · project"), "{shown}");
    press(&mut v, KeyCode::Down);
    assert_eq!(press(&mut v, KeyCode::Char('d')), Action::None);
    assert_eq!(v.hooks.len(), 2, "the project's hook stays");
    let shown = render_to_string(&v, 140, 40);
    assert!(shown.contains("That hook is the project's"), "{shown}");
    // The user's own can still be removed.
    press(&mut v, KeyCode::Up);
    press(&mut v, KeyCode::Char('d'));
    assert_eq!(press(&mut v, KeyCode::Enter), Action::SaveHooks);
    assert_eq!(v.hooks.len(), 1);
    assert!(v.hooks[0].project);
}

/// `/hooks` offers every event the engine listens for, and a timeout:
/// a bad one is refused in the window's words, a good one saved.
#[test]
fn the_hooks_wizard_offers_every_event_and_a_timeout() {
    let mut v = idle();
    let _ = panel::open(&mut v, PanelId::Hooks, &env());
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    press(&mut v, KeyCode::Char('a'));
    let screen = render_to_string(&v, 140, 40);
    for e in ryter_core::HookEvent::all() {
        assert!(
            screen.contains(e.as_str()),
            "{} missing:\n{screen}",
            e.as_str()
        );
    }
    assert!(screen.contains("step 1 of 5"), "{screen}");
    let stop = ryter_core::HookEvent::all()
        .iter()
        .position(|e| *e == ryter_core::HookEvent::Stop)
        .unwrap();
    for _ in 0..stop {
        press(&mut v, KeyCode::Down);
    }
    press(&mut v, KeyCode::Enter);
    type_text(&mut v, "notify-send done");
    press(&mut v, KeyCode::Enter);
    press(&mut v, KeyCode::Enter); // no matcher
    assert!(render_to_string(&v, 140, 40).contains("step 4 of 5"));
    type_text(&mut v, "soon");
    press(&mut v, KeyCode::Enter);
    let screen = render_to_string(&v, 140, 40);
    assert!(
        screen.contains(&ryter_core::hooks::timeout_fault()),
        "{screen}"
    );
    for _ in 0..4 {
        press(&mut v, KeyCode::Backspace);
    }
    type_text(&mut v, "30");
    press(&mut v, KeyCode::Enter);
    assert!(render_to_string(&v, 140, 40).contains("timeout_secs = 30"));
    assert_eq!(press(&mut v, KeyCode::Enter), Action::SaveHooks);
    assert_eq!(v.hooks.len(), 1);
    assert_eq!(v.hooks[0].event, "Stop");
    assert_eq!(v.hooks[0].command.as_deref(), Some("notify-send done"));
    assert_eq!(v.hooks[0].timeout_secs, Some(30));
    assert!(render_to_string(&v, 140, 40).contains("30s"));
}

/// A first run with no key on any connection opens `/provider` by itself
/// and says what to do there; with a key somewhere, nothing opens.
#[test]
fn a_first_run_without_a_key_opens_the_provider_list() {
    let mut v = idle();
    assert!(!crate::run::open_first_run(&mut v, true));
    assert!(v.panels.is_empty());
    assert!(crate::run::open_first_run(&mut v, false));
    assert_eq!(v.panels.top().map(|p| p.kind()), Some("providers"));
    let shown = render_to_string(&v, 120, 40);
    assert!(shown.contains("no API key on any connection"), "{shown}");
    assert!(shown.contains("press k to add it"), "{shown}");
    assert!(shown.contains("k set key"), "{shown}");
}

/// `X` in `/changes` asks before putting a file back, and the question
/// takes the one answer: Enter puts it back, `n` keeps it, another key is
/// nothing. It used to want `y`, with Enter dismissing the question.
#[test]
fn putting_a_file_back_is_a_plain_question() {
    let repo = changes_repo();
    let home = tempfile::tempdir().unwrap();
    let my_env = PanelEnv {
        home: home.path().to_path_buf(),
        cwd: repo.path().to_path_buf(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    };
    let mut v = idle();
    let _ = panel::open(&mut v, PanelId::Changes, &my_env);
    let legend = |v: &View| v.panels.top().map(|p| p.legend(v)).unwrap_or_default();
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    assert!(legend(&v).contains("X undo file"), "{}", legend(&v));
    press(&mut v, KeyCode::Char('X'));
    assert_eq!(legend(&v), "⏎ put it back · n keep · esc");
    let shown = render_to_string(&v, 120, 40);
    assert!(
        shown.contains("put config.rs back as it was at the last commit?  ⏎ yes · n no"),
        "{shown}"
    );
    // Another key leaves the question up; `n` takes it down and keeps the file.
    assert_eq!(press(&mut v, KeyCode::Char('k')), Action::None);
    assert_eq!(legend(&v), "⏎ put it back · n keep · esc");
    assert_eq!(press(&mut v, KeyCode::Char('n')), Action::None);
    assert!(legend(&v).contains("X undo file"), "{}", legend(&v));
    press(&mut v, KeyCode::Char('X'));
    assert!(
        matches!(press(&mut v, KeyCode::Enter), Action::Revert { path, .. } if path == "config.rs"),
        "Enter puts it back"
    );
}

/// `/changes` takes a file's diff apart change by change: `←→` picks one,
/// the heading says which it is and the lines it covers, and `x` drops that
/// change alone after the one question, keeping the file's other changes.
/// The chat used to show the whole file or nothing.
#[test]
fn one_change_of_a_file_is_dropped_on_its_own() {
    use ryter_core::review;
    let repo = changes_repo();
    let home = tempfile::tempdir().unwrap();
    let my_env = PanelEnv {
        home: home.path().to_path_buf(),
        cwd: repo.path().to_path_buf(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    };
    let mut v = idle();
    let _ = panel::open(&mut v, PanelId::Changes, &my_env);
    let status = |v: &View| v.panels.top().map(|p| p.status(v)).unwrap_or_default();
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    assert_eq!(status(&v), "1 of 1 · change 1 of 2");
    let shown = render_to_string(&v, 120, 60);
    assert!(shown.contains("▸ change 1 of 2 · lines 1–5"), "{shown}");
    assert!(shown.contains("─ change 2 of 2 · lines 23–28"), "{shown}");
    assert!(
        shown.contains("line three") && shown.contains("twenty-five"),
        "{shown}"
    );
    press(&mut v, KeyCode::Right);
    assert_eq!(status(&v), "1 of 1 · change 2 of 2");
    assert!(render_to_string(&v, 120, 60).contains("▸ change 2 of 2"));
    press(&mut v, KeyCode::Right);
    assert_eq!(
        status(&v),
        "1 of 1 · change 2 of 2",
        "the last change is the last"
    );
    // `x` asks about that change alone.
    press(&mut v, KeyCode::Char('x'));
    let shown = render_to_string(&v, 120, 60);
    assert!(
        shown.contains("drop change 2 of 2 in config.rs, back to the last commit?  ⏎ yes · n no"),
        "{shown}"
    );
    let act = press(&mut v, KeyCode::Enter);
    let Action::RevertHunk { base, path, hunk } = act else {
        panic!("{act:?}");
    };
    assert_eq!((path.as_str(), hunk), ("config.rs", 1));
    // What the worker does with it: the second change goes, the first stays.
    review::revert_hunk(repo.path(), &base, &path, hunk).unwrap();
    let now = std::fs::read_to_string(repo.path().join("config.rs")).unwrap();
    assert!(now.contains("line three\n"), "the first change is kept");
    assert!(
        now.contains("line 25\n") && !now.contains("twenty-five"),
        "{now}"
    );
    // The panel, told, shows the one change left.
    panel::on_event(
        &mut v,
        &ryter_core::AgentEvent::Reverted {
            path: "config.rs".into(),
            hunk: Some(1),
            undoable: true,
            error: None,
        },
    );
    assert_eq!(status(&v), "1 of 1 · change 1 of 1");
}

/// With no model connected (a first run with no key, say), the worker
/// puts the change back itself and nothing is recorded for `/undo`, so the
/// chat does not promise it. With a model, it does.
#[test]
fn a_change_put_back_without_a_model_does_not_promise_undo() {
    let mut v = idle();
    crate::run_events_apply(
        &mut v,
        AgentEvent::Reverted {
            path: "config.rs".into(),
            hunk: Some(1),
            undoable: false,
            error: None,
        },
    );
    let last = v
        .messages
        .last()
        .map(|m| m.body.clone())
        .unwrap_or_default();
    assert_eq!(
        last,
        "put back change 2 of config.rs · not recorded for /undo, since no model is connected"
    );
    crate::run_events_apply(
        &mut v,
        AgentEvent::Reverted {
            path: "config.rs".into(),
            hunk: None,
            undoable: true,
            error: None,
        },
    );
    let last = v
        .messages
        .last()
        .map(|m| m.body.clone())
        .unwrap_or_default();
    assert_eq!(last, "put back config.rs · /undo brings it back");
}

/// `/benchmark`: the form starts on the build hat's seat, Enter on the start
/// row asks for the run, the panel follows the run's notices task by task,
/// and the finished report is shown with its table's path.
#[test]
fn the_benchmark_panel_starts_a_run_and_follows_it() {
    use crate::panel::Notice;
    use ryter_bench::{Comparison, Level, Progress, Report, Seat, TaskResult};
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    let mut v = with_panel(PanelId::Benchmark);
    let shown = render_to_string(&v, 120, 40);
    for word in [
        "connection",
        "spacexsi",
        "model",
        "grok-4.6",
        "tasks",
        "standard",
        "sandbox",
        "runs of each",
        "start the run",
    ] {
        assert!(shown.contains(word), "{word}: {shown}");
    }
    // tasks → hard.
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Right);
    // sandbox → off; one run each; then start.
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Right);
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Down);
    let act = press(&mut v, KeyCode::Enter);
    assert_eq!(
        act,
        Action::StartBench {
            seats: vec![Seat::new("spacexsi", "grok-4.6")],
            level: Some(Level::Hard),
            sandbox: "off".into(),
        }
    );
    // The run, as its notices arrive.
    let started = |name: &str, index: usize| {
        Notice::Bench(Progress::Started {
            name: name.into(),
            index,
            total: 4,
        })
    };
    panel::on_notice(&mut v, &started("expr-precedence", 0));
    panel::on_notice(
        &mut v,
        &Notice::Bench(Progress::Activity {
            name: "expr-precedence".into(),
            what: "write calc.py".into(),
        }),
    );
    let shown = render_to_string(&v, 120, 40);
    assert!(
        shown.contains("▸ expr-precedence") && shown.contains("running"),
        "{shown}"
    );
    assert!(shown.contains("write calc.py"), "{shown}");
    assert!(
        shown.contains("· migrate-dependencies") && shown.contains("waiting"),
        "{shown}"
    );
    let result = |name: &str, solved: Option<bool>, usd: Option<f64>| TaskResult {
        name: name.into(),
        title: name.into(),
        level: Level::Hard,
        solved,
        usd,
        complete: true,
        calls: if solved.is_some() { 3 } else { 0 },
        input_tokens: 1,
        cached_tokens: 0,
        output_tokens: 1,
        seconds: 90.0,
        timed_out: false,
        cancelled: false,
        exit: Some(0),
        changed: vec![],
        acceptance: vec![],
        error: solved
            .is_none()
            .then(|| "needs `cargo --version`".to_string()),
        guard_lost: false,
        ttft_ms: Vec::new(),
        generated_tokens: 0,
        generating_ms: 0,
    };
    let finished = |r: TaskResult| Notice::Bench(Progress::Finished(r));
    panel::on_notice(
        &mut v,
        &finished(result("expr-precedence", Some(true), Some(0.03))),
    );
    panel::on_notice(&mut v, &started("migrate-dependencies", 1));
    panel::on_notice(
        &mut v,
        &finished(result("migrate-dependencies", Some(false), Some(0.05))),
    );
    panel::on_notice(&mut v, &finished(result("rust-csv-borrow", None, None)));
    let shown = render_to_string(&v, 120, 40);
    assert!(
        shown.contains("3 of 13 done · 1 solved · spent $0.080"),
        "{shown}"
    );
    assert!(
        shown.contains("✓ expr-precedence") && shown.contains("✗ migrate-dependencies"),
        "{shown}"
    );
    assert!(
        shown.contains("skipped: needs `cargo --version`"),
        "{shown}"
    );
    // Esc asks before stopping; n keeps it going; Enter stops.
    press(&mut v, KeyCode::Esc);
    assert!(render_to_string(&v, 120, 40).contains("stop the run after the task in progress?"));
    press(&mut v, KeyCode::Char('n'));
    press(&mut v, KeyCode::Esc);
    assert_eq!(press(&mut v, KeyCode::Enter), Action::CancelBench);
    let report = Report {
        date: "2026-10-23".into(),
        ryter: "0.38.0".into(),
        connection: "spacexsi".into(),
        model: "grok-4.6".into(),
        level: Some(Level::Hard),
        timeout_seconds: 600,
        sandbox: "workspace".into(),
        total_usd: 0.08,
        results: vec![
            result("expr-precedence", Some(true), Some(0.03)),
            result("migrate-dependencies", Some(false), Some(0.05)),
            result("rust-csv-borrow", None, None),
        ],
        stopped: Some("cancelled before ts-debounce".into()),
        directory: PathBuf::from("/home/me/.ryter/bench/run"),
        save_error: None,
        guard_lost: false,
    };
    let one = Comparison {
        date: "2026-10-23".into(),
        ryter: "0.38.0".into(),
        level: Some(Level::Hard),
        timeout_seconds: 600,
        sandbox: "workspace".into(),
        seats: 1,
        runs: vec![report.clone()],
        stopped: None,
        directory: PathBuf::from("/home/me/.ryter/bench/run"),
        save_error: None,
    };
    panel::on_notice(&mut v, &Notice::BenchDone(Box::new(one.clone())));
    let shown = render_to_string(&v, 120, 40);
    assert!(
        shown.contains("1/2 solved for $0.080, 12.5 solved per dollar, 1 skipped; stopped:")
            && shown.contains("before ts-debounce"),
        "{shown}"
    );
    assert!(
        shown.contains("/home/me/.ryter/bench/run/RESULTS.md"),
        "{shown}"
    );
    // r goes back to the form. Two models compared: the panel says which
    // model is on and folds the last one into a line; the finished view
    // ranks them, best first, with what each did not solve.
    press(&mut v, KeyCode::Char('r'));
    assert!(render_to_string(&v, 120, 40).contains("start the run"));
    let model = |model: &str, index: usize| {
        Notice::Bench(Progress::Model {
            connection: "spacexsi".into(),
            model: model.into(),
            index,
            total: 2,
        })
    };
    panel::on_notice(&mut v, &model("grok-4.3", 0));
    panel::on_notice(&mut v, &started("expr-precedence", 0));
    panel::on_notice(
        &mut v,
        &Notice::Bench(Progress::Finished(result(
            "expr-precedence",
            Some(true),
            Some(0.02),
        ))),
    );
    let shown = render_to_string(&v, 120, 40);
    assert!(
        shown.contains("model 1 of 2: grok-4.3 (spacexsi)"),
        "{shown}"
    );
    panel::on_notice(&mut v, &model("grok-4.6", 1));
    let shown = render_to_string(&v, 120, 40);
    assert!(shown.contains("✓ grok-4.3 1/1 for $0.020"), "{shown}");
    assert!(
        shown.contains("model 2 of 2: grok-4.6 (spacexsi)"),
        "{shown}"
    );
    assert!(
        shown.contains("· expr-precedence") && shown.contains("waiting"),
        "fresh rows for the next model: {shown}"
    );
    let mut cheap = report.clone();
    cheap.model = "grok-4.3".into();
    cheap.results = vec![
        result("expr-precedence", Some(true), Some(0.02)),
        result("migrate-dependencies", Some(true), Some(0.03)),
    ];
    cheap.total_usd = 0.05;
    cheap.stopped = None;
    let two = Comparison {
        seats: 2,
        runs: vec![cheap, report],
        directory: PathBuf::from("/home/me/.ryter/bench/cmp"),
        ..one
    };
    panel::on_notice(&mut v, &Notice::BenchDone(Box::new(two)));
    let shown = render_to_string(&v, 120, 40);
    assert!(
        shown.contains("2 models on 3 tasks: grok-4.3 2/2 for $0.050 · grok-4.6 1/2 for $0.080"),
        "{shown}"
    );
    let cheap_row = shown.find("✓ grok-4.3").unwrap();
    let dear_row = shown.find("✗ grok-4.6").unwrap();
    assert!(cheap_row < dear_row, "best first: {shown}");
    assert!(
        shown.contains("1/2 for $0.080 (stopped)")
            && shown.contains("migrate-dependencies, rust-c"),
        "{shown}"
    );
    assert!(
        shown.contains("/home/me/.ryter/bench/cmp/RESULTS.md"),
        "{shown}"
    );
    assert_eq!(press(&mut v, KeyCode::Esc), Action::None);
    assert!(v.panels.is_empty());
}

/// Removing a connection, an MCP server or a skill is the same question
/// as removing a hook: Enter removes, `n` keeps. Each used to want its
/// name (or the word `remove`) typed, then Enter.
#[test]
fn removing_a_connection_a_server_or_a_skill_is_a_plain_question() {
    let legend = |v: &View| v.panels.top().map(|p| p.legend(v)).unwrap_or_default();
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    // A connection.
    let mut v = with_panel(PanelId::Providers);
    press(&mut v, KeyCode::Char('d'));
    assert_eq!(legend(&v), "⏎ remove · n keep · esc");
    assert!(
        render_to_string(&v, 120, 40).contains("remove `spacexsi` from ~/.ryter/connections.toml?")
    );
    assert_eq!(press(&mut v, KeyCode::Char('n')), Action::None);
    assert!(legend(&v).contains("d remove"), "{}", legend(&v));
    press(&mut v, KeyCode::Char('d'));
    assert_eq!(
        press(&mut v, KeyCode::Enter),
        Action::RemoveConnection("spacexsi".into())
    );
    // An MCP server.
    let mut v = idle();
    v.mcp_servers.insert(
        "docs".into(),
        ryter_core::McpServerConfig {
            command: "docs-mcp".into(),
            args: vec![],
            enabled: true,
            env: Default::default(),
            timeout_secs: None,
            project: false,
        },
    );
    let _ = panel::open(&mut v, PanelId::Mcp, &env());
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Char('d'));
    assert_eq!(legend(&v), "⏎ remove · n keep · esc");
    assert!(render_to_string(&v, 120, 40).contains("remove server `docs`?"));
    assert_eq!(press(&mut v, KeyCode::Char('n')), Action::None);
    assert_eq!(v.mcp_servers.len(), 1, "n keeps the server");
    press(&mut v, KeyCode::Char('d'));
    assert_eq!(press(&mut v, KeyCode::Enter), Action::SaveMcp);
    assert!(v.mcp_servers.is_empty(), "Enter removes it");
    // A skill.
    let mut v = idle();
    v.catalog.skills.push(ryter_core::Skill {
        name: "review".into(),
        description: "review the diff".into(),
        user_invocable: true,
        model_invocable: true,
        body: "Review.".into(),
        source: PathBuf::from("/home/u/.ryter/skills/review/SKILL.md"),
        ..Default::default()
    });
    let _ = panel::open(&mut v, PanelId::Skills, &env());
    press(&mut v, KeyCode::Char('d'));
    assert_eq!(legend(&v), "⏎ remove · n keep · esc");
    assert!(render_to_string(&v, 120, 40).contains("delete "));
    assert_eq!(press(&mut v, KeyCode::Char('n')), Action::None);
    assert!(legend(&v).contains("d remove"), "{}", legend(&v));
    press(&mut v, KeyCode::Char('d'));
    assert!(
        matches!(press(&mut v, KeyCode::Enter), Action::RemoveCatalog(p) if p.ends_with("SKILL.md")),
        "Enter removes it"
    );
}

/// `/mcp` lists a trusted project's servers beside the user's, tagged;
/// toggling, editing or removing one is refused in the window's words,
/// nothing changed or saved; `r` still reconnects it.
#[test]
fn a_projects_mcp_server_is_listed_and_kept() {
    let server = |command: &str, project: bool| ryter_core::McpServerConfig {
        command: command.into(),
        args: vec![],
        enabled: true,
        env: Default::default(),
        timeout_secs: None,
        project,
    };
    let mut v = idle();
    v.mcp_servers.insert("mine".into(), server("my-mcp", false));
    v.mcp_servers
        .insert("theirs".into(), server("their-mcp", true));
    let _ = panel::open(&mut v, PanelId::Mcp, &env());
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    let kept = ryter_app::wording::PROJECT_SERVER_KEPT;
    let shown = render_to_string(&v, 140, 40);
    assert!(shown.contains("my-mcp"), "{shown}");
    assert!(shown.contains("project · their-mcp"), "{shown}");
    // To the project's row: inbound, mine, theirs.
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Down);
    let shown = render_to_string(&v, 140, 40);
    assert!(shown.contains("theirs: From this project's"), "{shown}");
    for key in [KeyCode::Enter, KeyCode::Char('e'), KeyCode::Char('d')] {
        let said = v.messages.len();
        assert_eq!(press(&mut v, key), Action::None, "{key:?}");
        assert_eq!(v.messages.len(), said + 1, "{key:?}");
        assert_eq!(v.messages.last().unwrap().body, kept, "{key:?}");
        assert_eq!(v.mcp_servers["theirs"], server("their-mcp", true));
        assert_eq!(v.mcp_servers.len(), 2);
    }
    assert!(!render_to_string(&v, 140, 40).contains("remove server"));
    assert_eq!(
        press(&mut v, KeyCode::Char('r')),
        Action::ReconnectMcp("theirs".into())
    );
    // The user's own is the user's to change.
    press(&mut v, KeyCode::Up);
    assert_eq!(press(&mut v, KeyCode::Enter), Action::SaveMcp);
    assert!(!v.mcp_servers["mine"].enabled);
    // The shared edit refuses a project's server, whichever screen asks.
    let edit = ryter_app::overrides::masked(&v.mcp_servers["theirs"]);
    let e =
        ryter_app::overrides::edit_server(&mut v.mcp_servers, Some("theirs"), &edit).unwrap_err();
    assert_eq!(e, kept);
}

/// The delete question stays on screen however long the list: the list
/// gives up its last two rows while the question is up. With 18 sessions
/// the panel is at its 20-row cap and the sentence fell off its bottom.
#[test]
fn the_delete_question_is_on_screen_in_a_long_list() {
    use ryter_core::Session;
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let my_env = PanelEnv {
        home: home.path().to_path_buf(),
        cwd: cwd.path().to_path_buf(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    };
    for i in 0..24 {
        let mut s = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        s.set_title(&format!(
            "session number {i} with a title that runs on and on"
        ))
        .unwrap();
    }
    let mut v = idle();
    v.session_id = "another".into();
    let _ = panel::open(&mut v, PanelId::Sessions(SessionsMode::Browse), &my_env);
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    press(&mut v, KeyCode::Char('d'));
    let shown = render_to_string(&v, 120, 40);
    assert!(
        shown.contains("? this removes its folder and its transcript"),
        "{shown}"
    );
    assert!(
        shown.contains("its checkpoints stay in the repository: /storage"),
        "{shown}"
    );
    // At 80 columns the title is cut to what the sentence leaves, down to
    // an ellipsis: the sentence is whole and nothing runs past the border.
    let shown = render_to_string(&v, 80, 24);
    let row = shown
        .lines()
        .find(|l| l.contains("this removes its folder"))
        .unwrap_or_else(|| panic!("no question row\n{shown}"));
    assert!(row.contains("…\u{201d}"), "title not shortened: {row}");
    let whole = "? this removes its folder and its transcript";
    let after = row.find(whole).map(|i| &row[i + whole.len()..]);
    assert!(
        after.is_some_and(|a| !a.starts_with(|c: char| c.is_alphanumeric())),
        "sentence cut: {row}"
    );
}

/// A field is edited from what it holds: the session's title in `/rename`,
/// a name in `/settings`. Each set its text and then
/// had it cleared as the composer became its field, so each opened empty.
#[test]
fn a_panels_field_opens_on_what_it_holds() {
    let enter = || KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let down = || KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    // `/rename`.
    let mut v = idle();
    v.session_title = "the pager fix".into();
    let _ = panel::open(&mut v, PanelId::Sessions(SessionsMode::Rename), &env());
    panel::sync_composer(&mut v);
    assert_eq!(v.composer.text(), "the pager fix");
    assert!(render_to_string(&v, 120, 40).contains("the pager fix"));

    // `/settings`: the username.
    let mut v = idle();
    v.ui.username = "dusty".into();
    let _ = panel::open(&mut v, PanelId::Settings, &env());
    panel::sync_composer(&mut v);
    let mut opened = None;
    for _ in 0..40 {
        if render_to_string(&v, 120, 50)
            .lines()
            .any(|l| l.contains('›') && l.contains("username"))
        {
            let _ = crate::run_keys_handle(&mut v, enter());
            opened = Some(v.composer.text().to_string());
            break;
        }
        let _ = crate::run_keys_handle(&mut v, down());
    }
    assert_eq!(opened.as_deref(), Some("dusty"));
}

// -- after the 0.24.0 reviews ------------------------------------------------

/// A long reply with the question pinned over the pane's first rows.
fn pinned() -> View {
    let mut v = many_lines();
    let _ = render_buffer(&v, 100, 30, Theme::truecolor_dark());
    v.scroll.scroll_by(-40, true);
    v
}

/// What is drawn over the conversation is not the conversation. A press
/// on the pinned question selects what is drawn there; a drag from the
/// text up onto it stops at the last row of text in sight and is not
/// painted across it. The copy was rows nobody could see.
#[test]
fn what_is_drawn_over_the_conversation_is_not_selected_as_it() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let theme = Theme::truecolor_dark();
    let size = (100, 30);
    let none = KeyModifiers::NONE;
    let left = MouseButton::Left;
    let mut v = pinned();
    let plain = render_buffer(&v, size.0, size.1, theme);
    let hit = crate::draw::render_hit(&v, size.0, size.1);
    let pin = hit.covers.first().copied().expect("the question is pinned");
    assert_eq!((pin.y, pin.height), (hit.chat.y, 2));
    let shown = find_anywhere(&plain, "summarise");
    assert_eq!(
        shown.1, pin.y,
        "the pinned question is on the pane's first row"
    );
    // A press on the pin, dragged down into the text: the pin's own cells.
    let (held, a) = drag(&mut v, size, shown, (shown.0 + 30, pin.y + 9), none);
    let text = copied(&v, &held, a);
    assert!(text.starts_with("summarise"), "{text:?}");
    assert!(!text.contains("line "), "nothing from under it: {text:?}");
    assert!(held[(shown.0, shown.1)].bg == theme.selection_bg);
    assert!(held[(shown.0, pin.y + 5)].bg != theme.selection_bg);
    // From the text up onto the pin: it ends at the first row under the
    // pin, pulls the pane up, and leaves the pin unpainted.
    let below = (pin.y + pin.height, pin.y + pin.height + 6);
    let first_row: String = (hit.chat_text.x..hit.chat_text.x + 12)
        .map(|x| plain[(x, below.0)].symbol().to_string())
        .collect();
    let (x, y) = (hit.chat_text.x + 10, below.1);
    let _ = crate::run_mouse_handle_with(
        &mut v,
        mouse(MouseEventKind::Down(left), (x, y), none),
        &hit,
    );
    let onto = (hit.chat_text.x + 2, pin.y);
    let _ =
        crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Drag(left), onto, none), &hit);
    assert_eq!(
        v.selection.as_ref().map(|s| (s.pull, s.pull_at)),
        Some((-1, 2))
    );
    let held = render_buffer(&v, size.0, size.1, theme);
    assert!(
        held[(onto.0 + 3, pin.y)].bg != theme.selection_bg,
        "the pin is not text"
    );
    assert!(held[(onto.0 + 3, pin.y + 1)].bg != theme.selection_bg);
    assert!(held[(onto.0 + 3, below.0)].bg == theme.selection_bg);
    let a = crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Up(left), onto, none), &hit);
    let text = copied(&v, &held, a);
    assert_eq!(text.lines().count(), 7, "{text:?}");
    assert!(
        first_row
            .trim_end()
            .ends_with(text.lines().next().unwrap_or("?")),
        "it starts at the first row in sight: {first_row:?} {text:?}"
    );
}

/// The command palette is a pane of its own: a press on it selects its
/// rows, not the conversation it is drawn over.
#[test]
fn the_palette_is_selected_as_itself() {
    let theme = Theme::truecolor_dark();
    let mut v = talking(PROSE);
    v.busy = false;
    crate::run::keys::handle(&mut v, key(KeyCode::Char('/')));
    assert!(v.palette.is_some());
    let size = (120, 40);
    let plain = render_buffer(&v, size.0, size.1, theme);
    let hit = crate::draw::render_hit(&v, size.0, size.1);
    let palette = hit.covers.last().copied().expect("the palette is drawn");
    // A command's name on one of its rows.
    let (x, y, name) = (palette.y..palette.y + palette.height)
        .find_map(|y| {
            let row: String = (palette.x..palette.x + palette.width)
                .map(|x| plain[(x, y)].symbol().to_string())
                .collect();
            let at = row.find('/')?;
            let name: String = row[at..]
                .chars()
                .take_while(|c| !c.is_whitespace())
                .collect();
            let x = palette.x + row[..at].chars().count() as u16;
            Some((x, y, name))
        })
        .expect("a command in the palette");
    assert!(name.len() > 2, "{name}");
    let end = x + name.chars().count() as u16 - 1;
    // Dragged out of the palette, into the conversation above it: the
    // selection stays the palette's, and nothing of the reply is in it.
    let (held, a) = drag(&mut v, size, (x, y), (end, y), KeyModifiers::NONE);
    assert_eq!(copied(&v, &held, a), name);
    let (_, a) = drag(
        &mut v,
        size,
        (x, y),
        (end, palette.y.saturating_sub(4)),
        KeyModifiers::NONE,
    );
    match a {
        Action::CopySelection(sel) => assert!(sel.chat.is_none() && sel.area == palette),
        other => panic!("{other:?}"),
    }
}

/// Only the frame is left out of a code block. A line that is only a
/// number, drawn as dim as the frame (a diff's context line), is code.
#[test]
fn a_dim_line_of_code_is_not_taken_for_the_frame() {
    let theme = Theme::truecolor_dark();
    let diff = "@@ -1,4 +1,4 @@\n 42\n-old line\n+new line\n    0\n 7 7\n";
    for numbers in [true, false] {
        let mut v = talking(&format!("```diff\n{diff}```\n\nAfter.\n"));
        v.ui.line_numbers = numbers;
        let plain = render_buffer(&v, 120, 40, theme);
        let from = find_on(&plain, "@@ -1,4");
        let (_, y) = find_on(&plain, "After.");
        let (held, a) = drag(
            &mut v,
            (120, 40),
            from,
            (from.0 + 40, y - 3),
            KeyModifiers::NONE,
        );
        assert_eq!(copied(&v, &held, a), diff.trim_end(), "numbers: {numbers}");
    }
}

/// Code keeps every space of its own: the body of a function, selected
/// without the line that opens it, is not moved to the margin.
#[test]
fn the_body_of_a_function_keeps_its_indentation() {
    let theme = Theme::truecolor_dark();
    let code = "fn main() {\n    let n = 2;\n    println!(\"{n}\");\n}\n";
    let mut v = talking(&format!("```rust\n{code}```\n"));
    let plain = render_buffer(&v, 176, 50, theme);
    let hit = crate::draw::render_hit(&v, 176, 50);
    let (_, y) = find_on(&plain, "let n = 2;");
    // From the row's left edge, through the frame, to the next line's end.
    let (x, _) = find_on(&plain, "println!");
    let (held, a) = drag(
        &mut v,
        (176, 50),
        (hit.chat_text.x, y),
        (x + 15, y + 1),
        KeyModifiers::NONE,
    );
    assert_eq!(
        copied(&v, &held, a),
        "    let n = 2;\n    println!(\"{n}\");"
    );
}

/// The composer's caret is drawn in an empty cell, and is not text.
#[test]
fn the_caret_is_not_copied() {
    let theme = Theme::truecolor_dark();
    let mut v = talking(PROSE);
    for c in "hello".chars() {
        crate::run::keys::handle(&mut v, key(KeyCode::Char(c)));
    }
    let plain = render_buffer(&v, 120, 40, theme);
    let (x, y) = find_on(&plain, "hello");
    assert_eq!(
        plain[(x + 5, y)].symbol(),
        "█",
        "the caret follows the text"
    );
    let (held, a) = drag(&mut v, (120, 40), (x, y), (x + 12, y), KeyModifiers::NONE);
    assert_eq!(copied(&v, &held, a), "hello");
}

/// A panel that opens over the conversation while the button is down ends
/// the selection: it is not painted across the panel, and the release
/// copies nothing.
#[test]
fn a_panel_opening_ends_a_selection_of_the_conversation() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let theme = Theme::truecolor_dark();
    let mut v = talking(PROSE);
    let size = (176, 50);
    let hit = crate::draw::render_hit(&v, size.0, size.1);
    let plain = render_buffer(&v, size.0, size.1, theme);
    let from = find_on(&plain, "beta");
    let (x, y) = find_on(&plain, "paragraph");
    let none = KeyModifiers::NONE;
    let left = MouseButton::Left;
    let _ =
        crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Down(left), from, none), &hit);
    let _ = crate::run_mouse_handle_with(
        &mut v,
        mouse(MouseEventKind::Drag(left), (x, y), none),
        &hit,
    );
    v.panels.push(Box::new(PermissionModal::new(
        "bash".into(),
        "rm -rf target".into(),
    )));
    let held = render_buffer(&v, size.0, size.1, theme);
    for yy in hit.chat.y..hit.chat.y + hit.chat.height {
        for xx in hit.chat.x..hit.chat.x + hit.chat.width {
            assert!(
                held[(xx, yy)].bg != theme.selection_bg,
                "painted at {xx},{yy}"
            );
        }
    }
    let up = mouse(MouseEventKind::Up(left), (x, y), none);
    assert_eq!(crate::run_mouse_handle_with(&mut v, up, &hit), Action::None);
    assert!(v.selection.is_none());
}

/// A selection being pulled ends at a row of the pane, so a report from
/// the pointer while it is held there changes nothing, and at the top of
/// the document it stays at the first row.
#[test]
fn a_pulled_selection_ends_at_the_panes_edge() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let theme = Theme::truecolor_dark();
    let mut v = many_lines();
    let size = (100, 30);
    let hit = crate::draw::render_hit(&v, size.0, size.1);
    let plain = render_buffer(&v, size.0, size.1, theme);
    let (x, y) = find_on(&plain, "line 115");
    let none = KeyModifiers::NONE;
    let left = MouseButton::Left;
    let _ = crate::run_mouse_handle_with(
        &mut v,
        mouse(MouseEventKind::Down(left), (x + 7, y), none),
        &hit,
    );
    let above = (x, hit.chat.y.saturating_sub(1));
    let wiggle = (x + 1, hit.chat.y.saturating_sub(1));
    let mut lines = 0;
    for step in 0..200u64 {
        if step % 7 == 3 {
            let at = if step % 2 == 0 { above } else { wiggle };
            let hit = crate::draw::render_hit(&v, size.0, size.1);
            let _ = crate::run_mouse_handle_with(
                &mut v,
                mouse(MouseEventKind::Drag(left), at, none),
                &hit,
            );
        } else if step == 0 {
            let _ = crate::run_mouse_handle_with(
                &mut v,
                mouse(MouseEventKind::Drag(left), above, none),
                &hit,
            );
        }
        v.tick(v.now_ms + 50);
        let held = render_buffer(&v, size.0, size.1, theme);
        let sel = v.selection.clone().expect("still held");
        let now = sel.text(&v, &held, theme).lines().count();
        assert!(
            now >= lines,
            "step {step}: {now} after {lines}: rows were dropped"
        );
        lines = now;
    }
    assert_eq!(v.scroll.effective.get(), 0, "pulled to the top");
    let held = render_buffer(&v, size.0, size.1, theme);
    let a =
        crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Up(left), above, none), &hit);
    let text = copied(&v, &held, a);
    assert!(
        text.ends_with("line 115"),
        "{}",
        &text[text.len().saturating_sub(40)..]
    );
    assert!(text.contains("line 0\nline 1\nline 2"), "the whole reply");
}

/// A drag that reaches something drawn over the conversation ends on the
/// side it came from. The palette can be long enough to start above the
/// pane's middle: a drag down onto it stops on the row above it, and the
/// rows under it are neither copied nor painted.
#[test]
fn a_drag_onto_a_cover_ends_on_the_side_it_came_from() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let theme = Theme::truecolor_dark();
    // Tall enough for the palette to leave rows of the conversation under it.
    let size = (100, 60);
    let none = KeyModifiers::NONE;
    let left = MouseButton::Left;
    let mut v = many_lines();
    v.busy = false;
    let _ = render_buffer(&v, size.0, size.1, theme);
    v.scroll.to_top(false);
    crate::run::keys::handle(&mut v, key(KeyCode::Char('/')));
    assert!(v.palette.is_some());
    let plain = render_buffer(&v, size.0, size.1, theme);
    let hit = crate::draw::render_hit(&v, size.0, size.1);
    let palette = hit
        .covers
        .iter()
        .copied()
        .max_by_key(|c| c.height)
        .expect("the palette is drawn");
    let area = hit.chat_text;
    assert!(
        palette.y < area.y + area.height / 2,
        "long enough to start above the middle: {palette:?} in {area:?}"
    );
    // The text of each row of the pane, as drawn.
    let row = |y: u16| -> String {
        (area.x..area.x + area.width)
            .map(|x| plain[(x, y)].symbol().to_string())
            .collect::<String>()
            .trim()
            .to_string()
    };
    let from = (area.x, area.y);
    // A point on the palette, well into the conversation's columns.
    let onto = (
        (palette.x + palette.width - 2).min(area.x + area.width - 1),
        palette.y + 5,
    );
    assert!(onto.0 > area.x + 8 && onto.0 >= palette.x);
    let _ =
        crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Down(left), from, none), &hit);
    let _ =
        crate::run_mouse_handle_with(&mut v, mouse(MouseEventKind::Drag(left), onto, none), &hit);
    assert_eq!(
        v.selection.as_ref().map(|s| s.pull),
        Some(1),
        "it ends on the side it came from"
    );
    let held = render_buffer(&v, size.0, size.1, theme);
    assert!(held[(area.x + 1, palette.y - 1)].bg == theme.selection_bg);
    for y in palette.y..palette.y + palette.height {
        for x in area.x..area.x + area.width {
            // The palette marks its own current row in the same color:
            // nothing there may have changed since before the drag.
            assert!(
                held[(x, y)].bg == plain[(x, y)].bg,
                "painted under it at {x},{y}"
            );
        }
    }
    let sel = v.selection.clone().expect("held");
    let text = sel.text(&v, &held, theme);
    let mut seen: Vec<String> = (area.y..palette.y).map(row).collect();
    // A blank row above the palette is not a line of the copy.
    while seen.last().is_some_and(|r| r.is_empty()) {
        seen.pop();
    }
    assert_eq!(
        text.lines().map(str::trim).collect::<Vec<_>>(),
        seen.iter().map(String::as_str).collect::<Vec<_>>(),
        "the rows in sight above the palette, and no others"
    );
    // A selection that began beside a cover, on one of its rows, stays put
    // when the pointer moves onto the cover.
    let mut beside =
        crate::select::Selection::begin(area, Some(hit.chat), false, area.x, palette.y + 1, 0);
    beside.drag(area.x + 3, palette.y + 1, 0);
    let before = beside.clone();
    beside.drag_onto(palette.x + 2, palette, 0);
    assert_eq!(beside, before);
}

/// A model chosen for "All hats" is every hat's: the ones that had a model
/// of their own follow it again, and the line in the chat says which. It
/// used to change only what the others followed, so with every hat set the
/// choice changed nothing that ran.
#[test]
fn a_model_for_all_hats_is_every_hats() {
    let own = |model: &str| ryter_core::RoleModel {
        connection: Some("openrouter".into()),
        model: Some(model.into()),
    };
    let mut v = idle();
    v.hats
        .insert("plan".into(), own("anthropic/claude-opus-5.5"));
    v.hats.insert("build".into(), own("z-ai/glm-5.3"));
    v.mode = Role::Build;
    assert_eq!(v.hat_model(), "z-ai/glm-5.3");
    // The modes that had their own, in the seats' order.
    assert_eq!(v.hats_follow(), ["plan", "build"]);
    assert!(v.hats.is_empty());
    assert_eq!(v.hat_model(), v.model, "the build mode follows all modes");
    assert!(v.hats_follow().is_empty(), "nothing left to put back");

    let said = crate::view::followed;
    assert_eq!(said(&[]), "");
    assert_eq!(
        said(&["build"]),
        " · all modes follow it (build had a model of its own)"
    );
    assert_eq!(
        said(&["plan", "build"]),
        " · all modes follow it (plan and build had models of their own)"
    );
}

// -- The screen as HTML, for looking at a change beside what was ----------------

/// A frame as HTML: each cell's glyph in its colors and weight, so a change
/// to the screen can be looked at with its colors, which the text snapshots
/// leave out.
fn buffer_to_html(buf: &ratatui::buffer::Buffer, theme: Theme) -> String {
    use ratatui::style::{Color, Modifier};
    fn hex(c: Color, fallback: Color) -> String {
        match c {
            Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
            Color::Reset => hex(fallback, Color::Black),
            Color::Black => "#000000".into(),
            Color::White => "#ffffff".into(),
            _ => "#808080".into(),
        }
    }
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut out = format!(
        "<pre class=\"screen\" style=\"background:{};color:{}\">",
        hex(theme.bg, theme.bg),
        hex(theme.fg, theme.fg)
    );
    for y in 0..buf.area.height {
        let mut run_style = String::new();
        let mut run = String::new();
        let flush = |out: &mut String, style: &str, run: &mut String| {
            if !run.is_empty() {
                out.push_str(&format!("<span style=\"{style}\">{run}</span>"));
                run.clear();
            }
        };
        for x in 0..buf.area.width {
            let c = &buf[(x, y)];
            let sym = c.symbol();
            if sym.is_empty() {
                continue;
            }
            let (mut fg, mut bg) = (hex(c.fg, theme.fg), hex(c.bg, theme.bg));
            if c.modifier.contains(Modifier::REVERSED) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let mut style = format!("color:{fg};background:{bg}");
            if c.modifier.contains(Modifier::BOLD) {
                style.push_str(";font-weight:700");
            }
            if c.modifier.contains(Modifier::DIM) {
                style.push_str(";opacity:.6");
            }
            if c.modifier.contains(Modifier::ITALIC) {
                style.push_str(";font-style:italic");
            }
            if c.modifier.contains(Modifier::UNDERLINED) {
                style.push_str(";text-decoration:underline");
            }
            if style != run_style {
                flush(&mut out, &run_style, &mut run);
                run_style = style;
            }
            run.push_str(&esc(sym));
        }
        flush(&mut out, &run_style, &mut run);
        out.push('\n');
    }
    out.push_str("</pre>\n");
    out
}

/// `RYTER_HTML_DIR=<dir> cargo test -p ryter-tui html_gallery` writes the
/// session in each hat, each view at each size, and three panels, as HTML
/// files with their colors, dark and light. It does nothing without the
/// variable.
#[test]
fn html_gallery() {
    let Some(dir) = std::env::var_os("RYTER_HTML_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut shots: Vec<(String, View, u16, u16)> = Vec::new();
    for hat in crate::sidebar::HATS {
        let mut v = racked();
        v.mode = hat;
        shots.push((format!("session-{hat}-160x50"), v, 160, 50));
    }
    shots.push(("session-120x40".into(), racked(), 120, 40));
    shots.push(("session-100x30".into(), racked(), 100, 30));
    shots.push(("session-80x24".into(), racked(), 80, 24));
    shots.push(("workspace-be-160x50".into(), workspace_be(), 160, 50));
    for (w, h) in SIZES {
        let mut v = idle();
        v.messages.clear();
        shots.push((format!("workspace-opening-{w}x{h}"), v, w, h));
        let mut v = racked();
        v.composer.set_text("/");
        crate::palette::refresh(&mut v);
        shots.push((format!("workspace-palette-{w}x{h}"), v, w, h));
        for (name, id) in [
            ("settings", PanelId::Settings),
            ("models", PanelId::Models),
            ("help", PanelId::Help),
        ] {
            shots.push((format!("workspace-{name}-{w}x{h}"), with_panel(id), w, h));
        }
    }
    for (name, v, w, h) in shots {
        for (variant, theme) in [
            ("dark", Theme::truecolor_dark()),
            ("light", Theme::truecolor_light()),
        ] {
            let mut v = v.clone();
            v.theme_name = variant.into();
            let buf = render_buffer(&v, w, h, theme);
            std::fs::write(
                dir.join(format!("{name}-{variant}.html")),
                buffer_to_html(&buf, theme),
            )
            .unwrap();
        }
    }
}

/// The prompt's chip stays readable under an open panel: dimming the
/// screen leaves the text on a mode's colour alone, so ` build ` is still
/// the background's colour on its fill, not grey on it (`R-POP-04`).
#[test]
fn the_chip_is_readable_under_a_panel() {
    let theme = Theme::truecolor_dark();
    for (w, h) in [(176, 50), (120, 40)] {
        let mut v = racked();
        v.set_mode(Role::Build);
        let e = env();
        let _ = panel::open(&mut v, PanelId::Spend, &e);
        let hit = crate::draw::render_hit(&v, w, h);
        let buf = crate::draw::render_buffer(&v, w, h, theme);
        let y = hit.composer.y + 1;
        // The prompt's row, from the prompt on.
        let row: String = (hit.composer.x..w)
            .map(|x| buf[(x, y)].symbol().to_string())
            .collect();
        let x = row
            .find("Build")
            .map(|i| usize::from(hit.composer.x) + row[..i].chars().count())
            .unwrap_or_else(|| panic!("{w}x{h}: no chip\n{row}")) as u16;
        let cell = &buf[(x, y)];
        assert_eq!(cell.symbol(), "B", "{w}x{h}: the chip's first letter");
        assert_eq!(cell.bg, theme.build, "{w}x{h}: the chip's fill");
        assert_eq!(cell.fg, theme.bg, "{w}x{h}: the chip's text under /spend");
    }
}

/// A panel's shadow falls inside the body it floats over, never on the
/// prompt's rule: at 120x40 and 160x50 the rule under /settings is whole.
/// Below 40 rows /settings is taller than the room above the prompt and
/// `panel::rect` lets it take the body, prompt included.
#[test]
fn a_panels_shadow_stays_off_the_prompts_rule() {
    for (w, h) in [(120, 40), (160, 50)] {
        let mut v = racked();
        let e = env();
        let _ = panel::open(&mut v, PanelId::Settings, &e);
        let hit = crate::draw::render_hit(&v, w, h);
        let text = render_to_string(&v, w, h);
        let rule: String = text
            .lines()
            .nth(usize::from(hit.composer.y))
            .unwrap()
            .chars()
            .skip(usize::from(hit.composer.x))
            .take(usize::from(hit.composer.width))
            .collect();
        let hole = rule.split(|c| c != ' ').map(str::len).max().unwrap_or(0);
        assert!(
            hole < 4,
            "{w}x{h}: a hole of {hole} cells in the rule\n{rule}\n{text}"
        );
    }
}

/// A docked card clears the rows it sits on across the prompt's width:
/// nothing of the conversation shows beside it (`R-POP-04`).
#[test]
fn a_docked_card_clears_its_rows() {
    for (w, h) in [(120, 40), (176, 50)] {
        let mut v = racked();
        v.set_mode(Role::Build);
        v.panels.push(Box::new(PermissionModal::new(
            "bash".into(),
            "git push origin search-patch".into(),
        )));
        let hit = crate::draw::render_hit(&v, w, h);
        let (lo, hi) = (
            usize::from(hit.chat.x),
            usize::from(hit.chat.x + hit.chat.width),
        );
        let text = render_to_string(&v, w, h);
        let top = text
            .lines()
            .position(|r| r.contains('▗'))
            .unwrap_or_else(|| panic!("{w}x{h}: no card\n{text}"));
        let bottom = text
            .lines()
            .skip(top)
            .position(|r| r.contains('▝'))
            .map(|n| top + n)
            .unwrap();
        // The card's columns are its lid's.
        let lid: String = text
            .lines()
            .nth(top)
            .unwrap()
            .chars()
            .skip(lo)
            .take(hi - lo)
            .collect();
        let (left, right) = (lid.find('▗').unwrap(), lid.rfind('▖').unwrap());
        // Within the prompt's columns (the band a card clears), nothing
        // but the card: the rail and the sidebar beyond them are theirs.
        for (i, row) in text.lines().enumerate().take(bottom + 1).skip(top) {
            let span: String = row.chars().skip(lo).take(hi - lo).collect();
            let beside: String = span
                .chars()
                .take(left)
                .chain(span.chars().skip(right + 1))
                .collect();
            assert!(
                beside.trim().is_empty(),
                "{w}x{h} row {i}: something beside the card\n{span}\n{text}"
            );
        }
    }
}

/// The session's own label says a few tenths of a cent as the rows do,
/// never `$0.00` (`/spend`'s title and total row).
#[test]
fn the_spend_label_is_never_a_fake_zero() {
    let mut v = idle();
    v.spend = Some(0.004);
    assert_eq!(v.spend_label(), "$0.004");
    v.spend = Some(0.0);
    assert_eq!(v.spend_label(), "$0");
    // No call yet: nothing spent. Calls made and none priced: unknown.
    v.spend = None;
    assert_eq!(v.spend_label(), "$0");
    assert_eq!(v.spent(), Some(0.0));
    v.spend_unknown = true;
    assert_eq!(v.spend_label(), "$?.??");
    assert_eq!(v.spent(), None);
}

/// The hats have a heading of their own in the slash menu, and the
/// settings' round cap has its whole label.
#[test]
fn the_slash_menu_files_the_hats_together() {
    use crate::palette::registry::{COMMANDS, Category};
    for name in ["plan", "build"] {
        let c = COMMANDS.iter().find(|c| c.name == name).unwrap();
        assert_eq!(c.category, Category::Hats, "{name}");
    }
    let mut v = racked();
    let e = env();
    let _ = panel::open(&mut v, PanelId::Settings, &e);
    let text = render_to_string(&v, 120, 40);
    assert!(text.contains("rounds a turn (0 = off)"), "{text}");
}

/// The welcome is for a session with nothing said yet: a config warning
/// or `/new`'s note at its head is not content, and the welcome sits
/// under such lines rather than over them.
#[test]
fn the_welcome_sits_under_a_system_line() {
    let mut v = idle();
    v.messages.clear();
    v.system("new session");
    let text = render_to_string(&v, 120, 40);
    let titles = [
        "Start with a plan.",
        "What are we building?",
        "A fresh look at your work.",
        "Make the work clear.",
    ];
    let lines: Vec<&str> = text.lines().collect();
    let note = lines
        .iter()
        .position(|l| l.contains("new session"))
        .unwrap_or_else(|| panic!("no system line\n{text}"));
    let welcome = lines
        .iter()
        .position(|l| titles.iter().any(|t| l.contains(t)))
        .unwrap_or_else(|| panic!("no welcome under a system line\n{text}"));
    assert!(welcome > note, "the welcome is under the note\n{text}");
    // With a turn said, the welcome is gone.
    let v = racked();
    assert!(v.has_content());
    let text = render_to_string(&v, 120, 40);
    assert!(!titles.iter().any(|t| text.contains(t)), "{text}");
}

/// `/storage` shows the figures and three cleanups; Enter previews one with
/// what it costs, the question stays on screen at 80 columns, `n` keeps,
/// ←→ moves the sessions' age, and Enter on the preview hands the plan on.
#[test]
fn storage_previews_a_cleanup_before_it_is_done() {
    use ryter_core::Session;
    use std::process::Command;
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path().canonicalize().unwrap();
    let git = |args: &[&str], date: Option<&str>| {
        let mut c = Command::new("git");
        c.arg("-C").arg(&root).args(args);
        c.env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t");
        c.env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t");
        if let Some(d) = date {
            c.env("GIT_COMMITTER_DATE", d).env("GIT_AUTHOR_DATE", d);
        }
        let out = c.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-q", "-b", "main"], None);
    std::fs::write(root.join("a.txt"), "a\n").unwrap();
    git(&["add", "-A"], None);
    git(
        &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "init"],
        None,
    );
    let tree = git(&["write-tree"], None);
    let old = format!(
        "{} +0000",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - 10 * 86_400
    );
    let sha = git(
        &["commit-tree", &tree, "-m", "ryter undo checkpoint"],
        Some(&old),
    );
    git(&["update-ref", "refs/ryter/undo/left-over", &sha], None);

    let s = Session::create(home.path(), &root, "c".into(), "m".into()).unwrap();
    let meta = s.dir.join("meta.json");
    let mut m: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&meta).unwrap()).unwrap();
    m["title"] = "the pager fix".into();
    m["updated_at"] = "1000".into();
    std::fs::write(&meta, serde_json::to_vec(&m).unwrap()).unwrap();

    let my_env = PanelEnv {
        home: home.path().to_path_buf(),
        cwd: root.clone(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    };
    let mut v = idle();
    v.session_id = "another".into();
    let _ = panel::open(&mut v, PanelId::Storage, &my_env);
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    let shown = render_to_string(&v, 120, 44);
    for want in [
        "sessions",
        "saved output  0 files · 0 B · at most 1.0 GB a session",
        "checkpoints",
        "1 no session reaches",
        "checkpoints no session reaches",
        "sessions unused for ‹30› days",
        "recovery copies",
        "1 checkpoint",
    ] {
        assert!(shown.contains(want), "{want}\n{shown}");
    }
    // The age moves on the sessions' row only.
    press(&mut v, KeyCode::Right);
    assert!(render_to_string(&v, 120, 40).contains("‹30›"));
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Right);
    assert!(render_to_string(&v, 120, 40).contains("‹90›"));
    press(&mut v, KeyCode::Left);
    // Preview: what goes, what is lost, the question, all at 80 columns.
    press(&mut v, KeyCode::Enter);
    let shown = render_to_string(&v, 80, 24);
    for want in [
        "the pager fix",
        "You lose its conversation",
        "Kept:",
        "clean up: 1 session",
    ] {
        assert!(shown.contains(want), "{want}\n{shown}");
    }
    // `n` keeps.
    assert_eq!(press(&mut v, KeyCode::Char('n')), Action::None);
    assert!(s.dir.exists());
    press(&mut v, KeyCode::Enter);
    let Action::CleanStorage(plan) = press(&mut v, KeyCode::Enter) else {
        panic!("no cleanup");
    };
    assert_eq!(plan.sessions.len(), 1);
    // The session was the only one naming nothing; the left-over is the
    // other row's.
    assert!(plan.checkpoints.is_empty(), "{plan:?}");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let done = ryter_core::storage::apply(home.path(), &plan, now).unwrap();
    assert_eq!(done.sessions, 1);
    assert!(!s.dir.exists());
    assert_eq!(
        git(
            &["for-each-ref", "--format=%(refname)", "refs/ryter/"],
            None
        ),
        "refs/ryter/undo/left-over"
    );
}

/// #160: a question card open while a message is typed. What is typed is
/// kept on the prompt, and no letter of it answers the card.
fn typed(v: &mut View, s: &str) -> Vec<Action> {
    s.chars()
        .map(|c| crate::run_keys_handle(v, key(KeyCode::Char(c))))
        .collect()
}

#[test]
fn typing_under_the_trust_card_keeps_the_message_and_answers_nothing() {
    let mut v = idle();
    v.now_ms = 10_000;
    v.panels.push(Box::new(crate::panel::modal::TrustModal));
    // The first key is no answer to the card: it is the message's.
    let acts = typed(&mut v, "add a ?q= filter, and test it");
    assert!(acts.iter().all(|a| matches!(a, Action::None)), "{acts:?}");
    assert_eq!(v.composer.text(), "add a ?q= filter, and test it");
    assert!(v.panels.has_modal(), "the n of \"and\" skipped the card");
    assert!(!v.panels.show_keys, "the ? of ?q= opened the keys");
    // Enter amid typing sends nothing and trusts nothing.
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Enter));
    assert!(matches!(a, Action::None), "{a:?}");
    assert!(v.panels.has_modal());
    // A mistake is put right under the card too.
    let _ = crate::run_keys_handle(&mut v, key(KeyCode::Backspace));
    assert_eq!(v.composer.text(), "add a ?q= filter, and test i");
    // After a look at the card, n is its answer, and the message waits.
    v.now_ms += crate::panel::TYPING_GAP_MS;
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Char('n')));
    assert!(matches!(a, Action::TrustProject(false)), "{a:?}");
    assert!(!v.panels.has_modal());
    assert_eq!(v.composer.text(), "add a ?q= filter, and test i");
}

#[test]
fn a_permission_card_that_opens_mid_message_takes_none_of_its_letters() {
    let mut v = idle();
    v.now_ms = 10_000;
    let _ = typed(&mut v, "then ");
    // The card opens under the typing: `a` would allow for the session.
    v.panels.push(Box::new(PermissionModal::new(
        "bash".into(),
        "rm -rf build".into(),
    )));
    let acts = typed(&mut v, "also run the tests");
    assert!(acts.iter().all(|a| matches!(a, Action::None)), "{acts:?}");
    assert_eq!(v.composer.text(), "then also run the tests");
    assert!(v.panels.has_modal());
    // Its own letters answer once the typing has stopped.
    v.now_ms += crate::panel::TYPING_GAP_MS;
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Char('n')));
    assert!(matches!(a, Action::None), "{a:?}");
    // `n` is the no; the line for why is skipped with Enter.
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Enter));
    assert!(
        matches!(
            a,
            Action::PermissionReply(ryter_core::Permission::Deny(None))
        ),
        "{a:?}"
    );
    assert_eq!(v.composer.text(), "then also run the tests");
    // Without typing first, a letter that is no answer still goes to the
    // prompt, and an answer letter answers.
    v.composer.clear();
    v.now_ms += crate::panel::TYPING_GAP_MS;
    v.panels
        .push(Box::new(PermissionModal::new("bash".into(), "ls".into())));
    let _ = typed(&mut v, "q");
    assert_eq!(v.composer.text(), "q");
    v.now_ms += crate::panel::TYPING_GAP_MS;
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Char('y')));
    assert!(
        matches!(a, Action::PermissionReply(ryter_core::Permission::Allow)),
        "{a:?}"
    );
}

#[test]
fn a_no_carries_the_reason_typed_after_n_and_leaves_the_message_alone() {
    let mut v = idle();
    v.now_ms = 10_000;
    let _ = typed(&mut v, "draft");
    v.now_ms += crate::panel::TYPING_GAP_MS;
    v.panels.push(Box::new(PermissionModal::new(
        "bash".into(),
        "rm -rf build".into(),
    )));
    v.now_ms += crate::panel::TYPING_GAP_MS;
    assert!(matches!(
        crate::run_keys_handle(&mut v, key(KeyCode::Char('n'))),
        Action::None
    ));
    // The card asks why; its letters are the reason's now, `y` included.
    let text = crate::draw::render_to_string(&v, 100, 30);
    assert!(text.contains("why?"), "{text}");
    assert!(text.contains("Enter to skip"), "{text}");
    for c in "keep build, yes it is slow".chars() {
        let a = crate::run_keys_handle(&mut v, key(KeyCode::Char(c)));
        assert!(matches!(a, Action::None), "{c}: {a:?}");
    }
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Enter));
    assert_eq!(
        a,
        Action::PermissionReply(ryter_core::Permission::Deny(Some(
            "keep build, yes it is slow".into()
        )))
    );
    assert_eq!(v.composer.text(), "draft");
    // Esc after `n` is a plain no.
    v.panels
        .push(Box::new(PermissionModal::new("bash".into(), "ls".into())));
    v.now_ms += crate::panel::TYPING_GAP_MS;
    let _ = crate::run_keys_handle(&mut v, key(KeyCode::Char('n')));
    let _ = crate::run_keys_handle(&mut v, key(KeyCode::Char('x')));
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Esc)),
        Action::PermissionReply(ryter_core::Permission::Deny(None))
    );
}

#[test]
fn a_plan_that_opens_mid_message_is_not_rejected_by_it() {
    let mut v = idle();
    v.now_ms = 10_000;
    let _ = typed(&mut v, "a");
    v.panels.push(Box::new(crate::panel::plan::PlanModal::new(
        "Plan".into(),
        "1. one step\n".into(),
        v.now_ms,
    )));
    // `n` rejects a plan and `e` clears the prompt for a change: amid
    // typing both are the message's.
    let acts = typed(&mut v, "nd then edit");
    assert!(acts.iter().all(|a| matches!(a, Action::None)), "{acts:?}");
    assert_eq!(v.composer.text(), "and then edit");
    assert!(v.panels.has_modal());
    // The card's own keys are its once the typing stops.
    v.now_ms += crate::panel::TYPING_GAP_MS;
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Char('n')));
    assert!(!matches!(a, Action::None), "{a:?}");
}

/// The plan file's checkboxes are on the rail until the model keeps a
/// list of its own; then only its list is, not two counts of one plan.
#[test]
fn the_rail_shows_the_plans_steps_until_the_model_keeps_a_list() {
    use ryter_core::todo::{Status, Todo};
    let mut view = idle();
    view.plan_steps = vec![
        (false, "filter the search route".into()),
        (false, "test the filter".into()),
    ];
    let frame = render_to_string(&view, 160, 45);
    assert!(frame.contains("Plan · 0 of 2"), "{frame}");
    view.todos = vec![
        Todo {
            content: "filter the search route".into(),
            status: Status::Completed,
        },
        Todo {
            content: "test the filter".into(),
            status: Status::InProgress,
        },
    ];
    let frame = render_to_string(&view, 160, 45);
    assert!(frame.contains("Todo · 1 of 2"), "{frame}");
    assert!(!frame.contains("Plan · "), "{frame}");
}

/// #131: Enter while the model works steers the turn; the message is in
/// the chat once the model takes it; Esc drops it first; Ctrl+N holds the
/// next message for the turn's end instead.
#[test]
fn a_message_sent_while_the_model_works_steers_it() {
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    assert!(v.busy);
    let send = |v: &mut View, s: &str| {
        for c in s.chars() {
            let _ = crate::run_keys_handle(v, key(KeyCode::Char(c)));
        }
        crate::run_keys_handle(v, key(KeyCode::Enter))
    };
    let a = send(&mut v, "use the v2 endpoint");
    assert_eq!(a, Action::Steer("use the v2 endpoint".into()));
    let shown = render_to_string(&v, 120, 30);
    assert!(shown.contains("steering"), "{shown}");
    let before = v
        .messages
        .iter()
        .filter(|m| matches!(m.kind, MessageKind::User))
        .count();
    crate::run::events::apply(
        &mut v,
        AgentEvent::Steered {
            text: "use the v2 endpoint".into(),
        },
    );
    assert!(v.steering.is_empty());
    let users: Vec<&str> = v
        .messages
        .iter()
        .filter(|m| matches!(m.kind, MessageKind::User))
        .map(|m| m.body.as_str())
        .collect();
    assert_eq!(users.len(), before + 1);
    assert_eq!(users.last(), Some(&"use the v2 endpoint"));
    assert_eq!(v.turn, 1, "a steer is no new turn");
    // Esc drops a message not yet taken before it stops the turn.
    let _ = send(&mut v, "never mind");
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Esc));
    assert_eq!(a, Action::DropSteer);
    assert!(v.steering.is_empty());
    assert!(v.busy);
    // Ctrl+N: sent when the turn is done.
    for c in "then the docs".chars() {
        let _ = crate::run_keys_handle(&mut v, key(KeyCode::Char(c)));
    }
    let a = crate::run_keys_handle(
        &mut v,
        KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
    );
    assert_eq!(a, Action::None);
    assert_eq!(v.queued.iter().collect::<Vec<_>>(), ["then the docs"]);
    assert!(v.composer.is_empty());
}

/// #201: Ctrl+N queues a large paste's full text, with what was typed on
/// both sides of it, as Enter would send it, not the placeholder.
#[test]
fn ctrl_n_queues_a_large_paste_in_full() {
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    assert!(v.busy);
    let typed = |v: &mut View, s: &str| {
        for c in s.chars() {
            let _ = crate::run_keys_handle(v, key(KeyCode::Char(c)));
        }
    };
    let pasted: String = "x".repeat(2_001);
    typed(&mut v, "before ");
    crate::run::paste_handle(&mut v, &pasted);
    typed(&mut v, " after");
    assert!(
        v.composer.text().contains("[pasted 2,001 chars, 1 lines]"),
        "{}",
        v.composer.text()
    );
    let a = crate::run_keys_handle(
        &mut v,
        KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
    );
    assert_eq!(a, Action::None);
    let want = format!("before {pasted} after");
    assert_eq!(v.queued.iter().collect::<Vec<_>>(), [want.as_str()]);
    assert!(v.composer.is_empty());
    // Sent, it is what Enter would have sent and shown, and the prompt
    // history holds it once, as it does for Enter, even with something
    // typed after it.
    let _ = v.submit_user("and the tests".into(), "and the tests".into());
    let history = v.history.len();
    let turn = v.turn;
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn,
            tools: 0,
            duration_ms: 1000,
        },
    );
    assert_eq!(v.send_queued(), Some(Action::Submit(want.clone())));
    assert_eq!(v.history.len(), history, "recorded once, when queued");
    let by_ctrl_n = v.messages.last().unwrap().body.clone();
    let mut e = idle();
    typed(&mut e, "before ");
    crate::run::paste_handle(&mut e, &pasted);
    typed(&mut e, " after");
    assert_eq!(
        crate::run_keys_handle(&mut e, key(KeyCode::Enter)),
        Action::Submit(want.clone())
    );
    assert_eq!(by_ctrl_n, e.messages.last().unwrap().body);
    assert_eq!(
        v.history.back("").map(str::to_string),
        Some("and the tests".into())
    );
    assert_eq!(e.history.back(""), v.history.back(""));
}

/// #203: a failed or cancelled turn says so before it closes. The queue
/// waits for the close: sending at the failure let that stale close
/// release the next message while the one sent ran, a turn ahead.
#[test]
fn a_failed_turn_holds_the_queue_until_it_closes() {
    let mut v = idle();
    let started = |v: &mut View| {
        let turn = v.turn;
        crate::run_events_apply(
            v,
            AgentEvent::TurnStarted {
                turn,
                role: Role::Build,
                at: 0,
            },
        );
    };
    let finish = |v: &mut View| {
        let turn = v.turn;
        crate::run_events_apply(
            v,
            AgentEvent::TurnFinished {
                turn,
                tools: 0,
                duration_ms: 1000,
            },
        );
    };
    let _ = v.submit_user("update the client".into(), "update the client".into());
    started(&mut v);
    let _ = v.queue_user("m1".into(), "m1".into());
    let _ = v.queue_user("m2".into(), "m2".into());
    crate::run_events_apply(
        &mut v,
        AgentEvent::Error {
            message: "provider said no".into(),
            turn: true,
        },
    );
    assert!(!v.busy);
    assert_eq!(v.send_queued(), None, "the failed turn has not closed");
    // Ctrl+N in the gap waits behind what is queued.
    assert_eq!(v.queue_user("m3".into(), "m3".into()), Action::None);
    finish(&mut v);
    assert_eq!(v.send_queued(), Some(Action::Submit("m1".into())));
    assert_eq!(v.send_queued(), None, "one turn at a time");
    started(&mut v);
    // A cancelled turn holds it the same way.
    crate::run_events_apply(&mut v, AgentEvent::Cancelled);
    assert_eq!(v.send_queued(), None);
    finish(&mut v);
    assert_eq!(v.send_queued(), Some(Action::Submit("m2".into())));
    started(&mut v);
    finish(&mut v);
    assert_eq!(v.send_queued(), Some(Action::Submit("m3".into())));
    // `/new` or a resume leaves no turn open to wait for.
    started(&mut v);
    let _ = v.queue_user("m4".into(), "m4".into());
    v.reset_transcript();
    assert!(!v.turn_open);
}

/// #203: Enter in the gap between a turn's failure and its close joins the
/// queue, behind what already waits, instead of starting a turn the stale
/// close would then count as its own.
#[test]
fn enter_in_a_failed_turns_gap_waits_behind_the_queue() {
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    let turn = v.turn;
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnStarted {
            turn,
            role: Role::Build,
            at: 0,
        },
    );
    let _ = v.queue_user("m1".into(), "m1".into());
    crate::run_events_apply(
        &mut v,
        AgentEvent::Error {
            message: "provider said no".into(),
            turn: true,
        },
    );
    assert!(!v.busy && v.turn_open);
    let users = |v: &View| {
        v.messages
            .iter()
            .filter(|m| matches!(m.kind, MessageKind::User))
            .count()
    };
    let before = users(&v);
    assert_eq!(v.submit_user("x".into(), "x".into()), Action::None);
    assert_eq!(v.queued.iter().collect::<Vec<_>>(), ["m1", "x"]);
    assert_eq!(users(&v), before, "no turn started");
    assert_eq!(v.turn, turn);
    let frame = render_to_string(&v, 120, 30);
    assert!(frame.contains("2 messages queued"), "{frame}");
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn,
            tools: 0,
            duration_ms: 1000,
        },
    );
    assert_eq!(v.send_queued(), Some(Action::Submit("m1".into())));
    assert_eq!(v.send_queued(), None, "one turn at a time");
    // With the gap closed and the queue drained, Enter starts a turn.
    let turn = v.turn;
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn,
            tools: 0,
            duration_ms: 1000,
        },
    );
    assert_eq!(v.send_queued(), Some(Action::Submit("x".into())));
    let turn = v.turn;
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn,
            tools: 0,
            duration_ms: 1000,
        },
    );
    assert_eq!(
        v.submit_user("y".into(), "y".into()),
        Action::Submit("y".into())
    );
}

/// #203: with nothing under way but messages still waiting (sent the next
/// time the loop looks), Enter does not go ahead of them.
#[test]
fn enter_does_not_jump_the_queue() {
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    let _ = v.queue_user("m1".into(), "m1".into());
    let turn = v.turn;
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn,
            tools: 0,
            duration_ms: 1000,
        },
    );
    assert!(!v.busy && !v.turn_open);
    assert_eq!(v.submit_user("x".into(), "x".into()), Action::None);
    assert_eq!(v.send_queued(), Some(Action::Submit("m1".into())));
    assert_eq!(v.queued.iter().collect::<Vec<_>>(), ["x"]);
}

/// #201: Ctrl+N decides command or message on what Enter would send, so a
/// large paste that starts with a command runs it as Enter does, rather
/// than queueing the command's text as a message to the model.
#[test]
fn ctrl_n_reads_a_pasted_command_as_enter_does() {
    let pasted = format!("/model {}", "x".repeat(2_001));
    let mut by_enter = idle();
    crate::run::paste_handle(&mut by_enter, &pasted);
    assert!(!by_enter.composer.text().starts_with('/'));
    let enter = crate::run_keys_handle(&mut by_enter, key(KeyCode::Enter));
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    crate::run::paste_handle(&mut v, &pasted);
    let a = crate::run_keys_handle(
        &mut v,
        KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
    );
    assert!(v.queued.is_empty(), "a command is not queued");
    assert!(v.composer.is_empty());
    assert_eq!(a, enter);
}

/// #131/#203: what was typed to steer a turn that ended before its next
/// round was said during that turn, so it goes ahead of the queue as its
/// own turn, and the prompt history holds it once, from when it was typed.
#[test]
fn a_steer_leftover_goes_ahead_of_the_queue() {
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    let _ = v.queue_user("m1".into(), "m1".into());
    assert_eq!(
        v.submit_user("use v2".into(), "use v2".into()),
        Action::Steer("use v2".into())
    );
    let turn = v.turn;
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn,
            tools: 0,
            duration_ms: 1000,
        },
    );
    let history = v.history.len();
    assert_eq!(
        v.send_steer_leftover("use v2".into(), "use v2".into()),
        Action::Submit("use v2".into())
    );
    assert_eq!(v.history.len(), history, "recorded once, when typed");
    assert_eq!(v.queued.iter().collect::<Vec<_>>(), ["m1"]);
    assert_eq!(v.send_queued(), None, "m1 waits for the leftover's turn");
}

/// #203: `/new` and a resume drop what is queued, and say so as Esc does,
/// after the reset so the line is not cleared with the chat.
#[test]
fn a_reset_says_how_many_queued_messages_it_dropped() {
    let home = tempfile::TempDir::new().unwrap();
    let cwd = tempfile::TempDir::new().unwrap();
    let s = ryter_core::Session::create(home.path(), cwd.path(), "openrouter".into(), "m".into())
        .unwrap();
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    let _ = v.queue_user("m1".into(), "m1".into());
    let _ = v.queue_user("m2".into(), "m2".into());
    let dropped = crate::run::fill_view_from_session(&mut v, &s);
    assert_eq!(dropped, 2);
    assert!(v.queued.is_empty());
    v.say_queue_dropped(dropped);
    let frame = render_to_string(&v, 120, 30);
    assert!(frame.contains("2 queued messages dropped"), "{frame}");
    let mut w = idle();
    let _ = w.submit_user("go".into(), "go".into());
    let _ = w.queue_user("m1".into(), "m1".into());
    let dropped = w.reset_transcript();
    assert_eq!(dropped, 1);
    w.say_queue_dropped(dropped);
    let frame = render_to_string(&w, 120, 30);
    assert!(frame.contains("queued message dropped"), "{frame}");
    // Nothing queued, nothing said.
    let mut e = idle();
    let dropped = e.reset_transcript();
    assert_eq!(dropped, 0);
    e.say_queue_dropped(dropped);
    assert!(e.messages.is_empty());
}

/// #203: a worker error with no turn started (no key, say) has no close
/// coming; the queue does not wait for one.
#[test]
fn an_error_before_any_turn_starts_frees_the_queue() {
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    let _ = v.queue_user("m1".into(), "m1".into());
    assert_eq!(v.send_queued(), None);
    crate::run_events_apply(
        &mut v,
        AgentEvent::Error {
            message: "no API key".into(),
            turn: true,
        },
    );
    assert_eq!(v.send_queued(), Some(Action::Submit("m1".into())));
}

/// Another piece of work failing (a stop of the product) between a
/// message's hand-over and its turn's start is said, and does not end that
/// turn: what is queued still waits for it.
#[test]
fn another_works_error_keeps_the_queue_waiting() {
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    let _ = v.queue_user("m1".into(), "m1".into());
    crate::run_events_apply(
        &mut v,
        AgentEvent::Error {
            message: "the project was not stopped: gone".into(),
            turn: false,
        },
    );
    assert!(v.busy);
    assert_eq!(v.send_queued(), None, "the first turn is still to come");
    assert!(
        v.messages
            .iter()
            .any(|m| m.body.contains("the project was not stopped"))
    );
}

/// #203: a second Ctrl+N adds to the queue instead of replacing the first;
/// the screen says how many wait, and each is sent in order as a turn of
/// its own when the one before it ends. Esc drops what is still waiting.
#[test]
fn ctrl_n_queues_every_message_and_sends_them_in_order() {
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    let queue = |v: &mut View, s: &str| {
        for c in s.chars() {
            let _ = crate::run_keys_handle(v, key(KeyCode::Char(c)));
        }
        crate::run_keys_handle(v, KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL))
    };
    let finish = |v: &mut View| {
        let turn = v.turn;
        crate::run_events_apply(
            v,
            AgentEvent::TurnFinished {
                turn,
                tools: 0,
                duration_ms: 1000,
            },
        );
    };
    assert_eq!(queue(&mut v, "then the docs"), Action::None);
    let frame = render_to_string(&v, 120, 30);
    assert!(frame.contains(" queued "), "{frame}");
    assert!(!frame.contains("1 queued"), "{frame}");
    assert_eq!(queue(&mut v, "then the tests"), Action::None);
    assert_eq!(queue(&mut v, "then the release notes"), Action::None);
    assert_eq!(
        v.queued.iter().collect::<Vec<_>>(),
        ["then the docs", "then the tests", "then the release notes"]
    );
    let frame = render_to_string(&v, 120, 30);
    assert!(frame.contains("3 queued"), "{frame}");
    assert!(frame.contains("3 messages queued"), "{frame}");
    // Nothing goes while the first turn runs.
    assert_eq!(v.send_queued(), None);
    for want in ["then the docs", "then the tests", "then the release notes"] {
        finish(&mut v);
        assert_eq!(v.send_queued(), Some(Action::Submit(want.into())));
        assert!(v.busy);
        assert_eq!(v.send_queued(), None, "one turn at a time");
    }
    assert!(v.queued.is_empty());
    finish(&mut v);
    assert_eq!(v.send_queued(), None);
    let users: Vec<&str> = v
        .messages
        .iter()
        .filter(|m| matches!(m.kind, MessageKind::User))
        .map(|m| m.body.as_str())
        .collect();
    assert_eq!(
        users,
        [
            "update the client",
            "then the docs",
            "then the tests",
            "then the release notes"
        ]
    );
    // Esc drops the newest message still waiting, one each press, and
    // stops the turn only once none waits (0.72.0).
    let _ = v.submit_user("one more".into(), "one more".into());
    let _ = queue(&mut v, "a");
    let _ = queue(&mut v, "b");
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Esc)),
        Action::None
    );
    assert_eq!(v.queued.iter().collect::<Vec<_>>(), ["a"]);
    assert!(v.busy, "Esc drops the queue before the turn");
    let frame = render_to_string(&v, 120, 30);
    assert!(
        frame.contains("queued message dropped · 1 still queued"),
        "{frame}"
    );
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Esc)),
        Action::None
    );
    assert!(v.queued.is_empty());
    assert!(v.busy);
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Esc)),
        Action::Cancel,
        "with none waiting, Esc stops the turn"
    );
}

/// 0.72.0's accept check in the TUI: three queued are listed above the
/// prompt, numbered. The middle one is taken out with the keys the TUI
/// has for it: `↑` brings m3 back to the prompt, `Esc` drops m2, and
/// `Ctrl+N` queues m3 again. m1 and m3 then go in order, a turn each.
#[test]
fn queue_three_take_out_the_middle_and_they_send_in_order() {
    let mut v = idle();
    let _ = v.submit_user("update the client".into(), "update the client".into());
    let queue = |v: &mut View, s: &str| {
        for c in s.chars() {
            let _ = crate::run_keys_handle(v, key(KeyCode::Char(c)));
        }
        crate::run_keys_handle(v, KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL))
    };
    let finish = |v: &mut View| {
        let turn = v.turn;
        crate::run_events_apply(
            v,
            AgentEvent::TurnFinished {
                turn,
                tools: 0,
                duration_ms: 1000,
            },
        );
    };
    for m in ["m1", "m2", "m3"] {
        assert_eq!(queue(&mut v, m), Action::None);
    }
    // Listed above the prompt, oldest first, numbered, with the keys.
    let frame = render_to_string(&v, 120, 30);
    for row in ["1 m1", "2 m2", "3 m3", "↑ edit last · esc drop last"] {
        assert!(frame.contains(row), "{row}\n{frame}");
    }
    // ↑ on the empty prompt takes the newest back to edit.
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Up)),
        Action::None
    );
    assert_eq!(v.composer.text(), "m3");
    assert_eq!(v.queued.iter().collect::<Vec<_>>(), ["m1", "m2"]);
    // With words in the prompt, ↑ is no recall: m2 stays.
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Up)),
        Action::None
    );
    assert_eq!(v.queued.len(), 2);
    // Esc drops the newest waiting, m2; the prompt keeps m3.
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Esc)),
        Action::None
    );
    assert_eq!(v.queued.iter().collect::<Vec<_>>(), ["m1"]);
    assert_eq!(v.composer.text(), "m3");
    assert!(v.busy, "the turn runs on");
    // Queued again, behind m1.
    assert_eq!(
        crate::run_keys_handle(
            &mut v,
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL)
        ),
        Action::None
    );
    assert_eq!(v.queued.iter().collect::<Vec<_>>(), ["m1", "m3"]);
    for want in ["m1", "m3"] {
        assert_eq!(v.send_queued(), None, "the turn under way goes first");
        finish(&mut v);
        assert_eq!(v.send_queued(), Some(Action::Submit(want.into())));
    }
    finish(&mut v);
    assert_eq!(v.send_queued(), None);
    // More than three: two listed and the rest counted.
    let _ = v.submit_user("again".into(), "again".into());
    for m in ["a", "b", "c", "d", "e"] {
        let _ = queue(&mut v, m);
    }
    let frame = render_to_string(&v, 120, 30);
    assert!(frame.contains("1 a") && frame.contains("2 b"), "{frame}");
    assert!(frame.contains("+3 more queued"), "{frame}");
    assert!(!frame.contains("3 c"), "{frame}");
}

/// #202: Alt+PgUp scrolls the reasoning pane back from the tail it was
/// following, Alt+PgDn brings it back, and back at the tail it follows
/// what streams next.
#[test]
fn alt_pgup_scrolls_back_through_long_reasoning() {
    let mut v = mid_stream(ActivityMode::Expanded);
    let turn = v.activity.turn;
    let numbered: String = (1..=100).map(|i| format!("thought {i:03}\n")).collect();
    v.reasoning.insert(turn, numbered);
    // The numbered rows on screen, first to last.
    let shown = |v: &View| -> Vec<u32> {
        let frame = render_to_string(v, 160, 42);
        frame
            .split("thought ")
            .skip(1)
            .filter_map(|r| r.get(..3)?.parse().ok())
            .collect()
    };
    let alt = |v: &mut View, code: KeyCode| {
        let _ = crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::ALT));
    };
    let tail = shown(&v);
    assert_eq!(tail.last(), Some(&100), "{tail:?}");
    assert!(!tail.contains(&1), "{tail:?}");
    for _ in 0..3 {
        alt(&mut v, KeyCode::PageUp);
    }
    let back = shown(&v);
    assert!(!back.is_empty());
    assert!(back[0] < tail[0], "{back:?} after {tail:?}");
    assert_eq!(back[0], tail[0] - 12, "three steps of four rows");
    assert!(!back.contains(&100), "{back:?}");
    for _ in 0..3 {
        alt(&mut v, KeyCode::PageDown);
    }
    assert_eq!(v.activity.scroll, None, "following the tail again");
    assert_eq!(shown(&v), tail);
    // Following, the pane shows what streams next.
    v.reasoning
        .get_mut(&turn)
        .unwrap()
        .push_str("thought 101\n");
    assert_eq!(shown(&v).last(), Some(&101));
}

/// #202: reasoning that fits on one page has nothing above it; Alt+PgUp
/// leaves the pane following the tail rather than pinning it at the top.
#[test]
fn alt_pgup_on_short_reasoning_keeps_following() {
    let mut v = mid_stream(ActivityMode::Expanded);
    let _ = render_to_string(&v, 160, 42);
    assert_eq!(v.activity.tail_start.get(), 0);
    let _ = crate::run_keys_handle(&mut v, KeyEvent::new(KeyCode::PageUp, KeyModifiers::ALT));
    assert_eq!(v.activity.scroll, None);
}

/// A project with Claude Code's skills and no `.ryter/` is asked about in
/// those words (#121); the settings screen turns the reading off.
#[test]
fn the_trust_card_names_claude_codes_skills_and_settings_turn_them_off() {
    let proj = tempfile::TempDir::new().unwrap();
    std::fs::create_dir_all(proj.path().join(".claude/skills/release")).unwrap();
    let mut v = View::new("c".into(), "m".into(), proj.path().display().to_string());
    v.panels.push(Box::new(crate::panel::modal::TrustModal));
    let shown = render_to_string(&v, 140, 40);
    assert!(
        shown.contains("trust this project's .claude/skills?"),
        "{shown}"
    );
    assert!(shown.contains("load its skills"), "{shown}");
    assert!(!shown.contains("budget"), "{shown}");
    std::fs::create_dir_all(proj.path().join(".ryter/skills")).unwrap();
    let shown = render_to_string(&v, 140, 40);
    assert!(shown.contains("trust this project's .ryter/?"), "{shown}");
    v.panels.clear();
    v.panels
        .push(Box::new(crate::panel::settings::Settings::new(&v)));
    let shown = render_to_string(&v, 140, 60);
    assert!(shown.contains("read ~/.claude files"), "{shown}");
}

/// #217: each outbound server's state shows in `/mcp` and on the rail as
/// the engine tells it; `r` on a server's row reconnects that one alone,
/// and the inbound rows copy and rotate.
#[test]
fn mcp_servers_show_their_state_and_reconnect_one_at_a_time() {
    use ryter_core::{McpServerState as St, McpServerStatus};
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    let server = |command: &str| ryter_core::McpServerConfig {
        command: command.into(),
        args: vec![],
        enabled: true,
        env: Default::default(),
        timeout_secs: None,
        project: false,
    };
    let mut v = idle();
    v.mcp_servers.insert("docs".into(), server("docs-mcp"));
    v.mcp_servers.insert("git".into(), server("git-mcp"));
    let tell = |v: &mut View, docs: St, git: St| {
        crate::run::events::apply(
            v,
            ryter_core::AgentEvent::McpStatus {
                servers: vec![
                    McpServerStatus::new("docs", docs),
                    McpServerStatus::new("git", git),
                ],
            },
        );
    };
    tell(&mut v, St::Up { tools: 3 }, St::Up { tools: 1 });
    assert_eq!(v.mcp_summary().as_deref(), Some("2/2 up"));
    let screen = render_to_string(&v, 160, 40);
    assert!(screen.contains("MCP"), "{screen}");
    assert!(screen.contains("2/2 up"), "{screen}");

    tell(
        &mut v,
        St::Up { tools: 3 },
        St::Down {
            reason: "exited (signal: 9 (SIGKILL))".into(),
        },
    );
    assert_eq!(v.mcp_summary().as_deref(), Some("1/2 up"));
    assert!(v.mcp_any_down());
    let _ = panel::open(&mut v, PanelId::Mcp, &env());
    let status = v.panels.top().map(|p| p.status(&v)).unwrap_or_default();
    assert_eq!(status, "1/2 up");
    let screen = render_to_string(&v, 160, 40);
    assert!(screen.contains("up · 3 tools"), "{screen}");
    assert!(screen.contains("down: exited"), "{screen}");
    // The second server's row: its whole reason, and `r` for it alone.
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Down);
    let screen = render_to_string(&v, 160, 40);
    assert!(
        screen.contains("git: exited (signal: 9 (SIGKILL)) · r reconnects it"),
        "{screen}"
    );
    assert_eq!(
        press(&mut v, KeyCode::Char('r')),
        Action::ReconnectMcp("git".into())
    );
    // On the inbound row, r reconnects them all, as before.
    press(&mut v, KeyCode::Up);
    press(&mut v, KeyCode::Up);
    assert_eq!(press(&mut v, KeyCode::Char('r')), Action::SaveMcp);

    // Inbound: copy the stdio command and the snippet, rotate the token.
    assert_eq!(press(&mut v, KeyCode::Enter), Action::None);
    press(&mut v, KeyCode::Down);
    assert_eq!(
        press(&mut v, KeyCode::Enter),
        Action::CopyText(ryter_app::host::STDIO_COMMAND.into())
    );
    for _ in 0..3 {
        press(&mut v, KeyCode::Down);
    }
    assert_eq!(press(&mut v, KeyCode::Enter), Action::McpRotateToken);
    press(&mut v, KeyCode::Down);
    assert_eq!(
        press(&mut v, KeyCode::Enter),
        Action::CopyText(ryter_app::host::CLIENT_SNIPPET.into())
    );
    // TCP turned on turns inbound on too: without it, TCP wouldn't come
    // back at the next start.
    v.mcp_inbound = false;
    v.mcp_bind = None;
    press(&mut v, KeyCode::Up);
    press(&mut v, KeyCode::Up);
    assert_eq!(press(&mut v, KeyCode::Enter), Action::McpListenTcp);
    assert_eq!(v.mcp_bind.as_deref(), Some("127.0.0.1:8765"));
    assert!(v.mcp_inbound);
}

/// 0.64.0: `/models` → on a row opens that model's window and price;
/// what is typed there is the action that saves it to models.toml.
#[test]
fn snapshot_model_override_panel() {
    let mut v = idle();
    v.context_windows.insert("grok-4.6".into(), 131_072);
    v.panels
        .push(Box::new(crate::panel::model_override::ModelOverride::new(
            &ryter_core::ModelInfo {
                id: "grok-4.6".into(),
                context_length: Some(256_000),
                input_per_million: Some(2.0),
                output_per_million: Some(6.0),
                cached_per_million: None,
                cache_write_per_million: None,
                connection: Some("spacexsi".into()),
                created: None,
                tools: Some(true),
                images: None,
                runtime: None,
                reasoning: None,
            },
        )));
    all_sizes("panel-model-override", &v);
}

#[test]
fn models_right_opens_a_rows_window_and_price_and_keeps_the_filter() {
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    let mut v = idle();
    let _ = panel::open(&mut v, PanelId::Models, &env());
    panel::sync_composer(&mut v);
    press(&mut v, KeyCode::Right);
    v.composer.set_text("grok");
    // Within the filter, → moves over it; at its end, it opens the row.
    press(&mut v, KeyCode::Home);
    press(&mut v, KeyCode::Right);
    assert_eq!(v.panels.top().map(|p| p.kind()), Some("models"));
    press(&mut v, KeyCode::End);
    press(&mut v, KeyCode::Right);
    assert_eq!(
        v.panels.top().map(|p| p.kind()),
        Some("model override"),
        "→ on a model's row"
    );
    let screen = render_to_string(&v, 120, 40);
    assert!(screen.contains("context window"), "{screen}");
    press(&mut v, KeyCode::Enter);
    v.composer.set_text("64k");
    match press(&mut v, KeyCode::Enter) {
        Action::SetContextWindow { window, .. } => assert_eq!(window, Some(64_000)),
        other => panic!("{other:?}"),
    }
    press(&mut v, KeyCode::Esc);
    assert_eq!(v.panels.top().map(|p| p.kind()), Some("models"));
    assert_eq!(v.composer.text(), "grok", "the filter is back");
}

/// The window's size where nothing says otherwise points to /models.
#[test]
fn an_assumed_window_points_to_models() {
    let mut v = idle();
    v.ctx_window_assumed = true;
    let _ = panel::open(&mut v, PanelId::Context, &env());
    let screen = render_to_string(&v, 120, 40);
    assert!(
        screen.contains("/models, → on its row, sets it"),
        "{screen}"
    );
    assert!(!screen.contains("config.toml"), "{screen}");
}

/// 0.64.0: the add-server wizard takes env variables (values typed into
/// the panel and shown as dots, never in the composer) and a timeout;
/// `e` edits a server, keeping each value not typed again.
#[test]
fn mcp_wizard_takes_env_and_a_timeout_and_e_edits() {
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    let typ = |v: &mut View, s: &str| {
        for c in s.chars() {
            crate::run_keys_handle(v, KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
    };
    let mut v = idle();
    let _ = panel::open(&mut v, PanelId::Mcp, &env());
    // The add row: after inbound and no servers.
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Enter);
    typ(&mut v, "github");
    press(&mut v, KeyCode::Enter);
    typ(&mut v, "npx");
    press(&mut v, KeyCode::Enter);
    typ(&mut v, "-y server-github");
    press(&mut v, KeyCode::Enter);
    // Env: a name, then its value, hidden.
    typ(&mut v, "GITHUB_TOKEN");
    press(&mut v, KeyCode::Enter);
    typ(&mut v, "ghp_s3cret");
    assert_eq!(v.composer.text(), "", "the value is not in the composer");
    let screen = render_to_string(&v, 120, 40);
    assert!(!screen.contains("s3cret"), "{screen}");
    assert!(screen.contains("value for GITHUB_TOKEN"), "{screen}");
    assert!(screen.contains("step 4 of 6"), "{screen}");
    check_snapshot("panel-mcp-env-value-100x30", &render_to_string(&v, 100, 30));
    press(&mut v, KeyCode::Enter);
    let screen = render_to_string(&v, 120, 40);
    assert!(screen.contains("GITHUB_TOKEN = •••••••• (new)"), "{screen}");
    assert!(!screen.contains("s3cret"), "{screen}");
    press(&mut v, KeyCode::Enter);
    typ(&mut v, "0");
    press(&mut v, KeyCode::Enter);
    assert!(render_to_string(&v, 120, 40).contains("at least 1 second"));
    v.composer.set_text("300");
    press(&mut v, KeyCode::Enter);
    let screen = render_to_string(&v, 120, 40);
    assert!(screen.contains("timeout_secs = 300"), "{screen}");
    assert!(!screen.contains("s3cret"), "{screen}");
    check_snapshot("panel-mcp-review-100x30", &render_to_string(&v, 100, 30));
    let edit = match press(&mut v, KeyCode::Enter) {
        Action::EditMcpServer { was: None, edit } => edit,
        other => panic!("{other:?}"),
    };
    assert!(!format!("{edit:?}").contains("s3cret"));
    assert_eq!(edit.env["GITHUB_TOKEN"].as_deref(), Some("ghp_s3cret"));
    assert_eq!(edit.timeout_secs, Some(300));
    ryter_app::overrides::edit_server(&mut v.mcp_servers, None, &edit).unwrap();

    // `e` on its row: every step filled in, the value kept unless retyped.
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Char('e'));
    assert_eq!(v.composer.text(), "github");
    assert!(render_to_string(&v, 120, 40).contains("mcp · edit github"));
    press(&mut v, KeyCode::Enter);
    assert_eq!(v.composer.text(), "npx");
    press(&mut v, KeyCode::Enter);
    assert_eq!(v.composer.text(), "-y server-github");
    press(&mut v, KeyCode::Enter);
    let screen = render_to_string(&v, 120, 40);
    assert!(
        screen.contains("GITHUB_TOKEN = •••••••• (saved, kept)"),
        "{screen}"
    );
    typ(&mut v, "EXTRA");
    press(&mut v, KeyCode::Enter);
    typ(&mut v, "1");
    press(&mut v, KeyCode::Enter);
    press(&mut v, KeyCode::Enter);
    assert_eq!(v.composer.text(), "300");
    v.composer.set_text("");
    press(&mut v, KeyCode::Enter);
    let edit = match press(&mut v, KeyCode::Enter) {
        Action::EditMcpServer { was, edit } => {
            assert_eq!(was.as_deref(), Some("github"));
            edit
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(edit.env["GITHUB_TOKEN"], None, "kept, never sent back");
    assert_eq!(edit.timeout_secs, None);
    ryter_app::overrides::edit_server(&mut v.mcp_servers, Some("github"), &edit).unwrap();
    let s = &v.mcp_servers["github"];
    assert_eq!(s.env["GITHUB_TOKEN"], "ghp_s3cret");
    assert_eq!(s.env["EXTRA"], "1");
}

/// 0.64.0 review: `e` straight through on a server config.toml named
/// with a dot, whose arguments have spaces, changes neither.
#[test]
fn mcp_edit_keeps_a_dotted_name_and_spaced_arguments() {
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    let args: Vec<String> = ["--root", "/home/u/My Projects", "-v"]
        .map(String::from)
        .to_vec();
    let mut v = idle();
    v.mcp_servers.insert(
        "brave.search".into(),
        ryter_core::McpServerConfig {
            command: "srv".into(),
            args: args.clone(),
            enabled: true,
            env: [("KEY".to_string(), "s3cret".to_string())].into(),
            timeout_secs: None,
            project: false,
        },
    );
    let _ = panel::open(&mut v, PanelId::Mcp, &env());
    press(&mut v, KeyCode::Down);
    press(&mut v, KeyCode::Char('e'));
    assert_eq!(v.composer.text(), "brave.search");
    press(&mut v, KeyCode::Enter);
    press(&mut v, KeyCode::Enter);
    assert_eq!(v.composer.text(), "--root \"/home/u/My Projects\" -v");
    press(&mut v, KeyCode::Enter);
    press(&mut v, KeyCode::Enter);
    press(&mut v, KeyCode::Enter);
    let edit = match press(&mut v, KeyCode::Enter) {
        Action::EditMcpServer { was, edit } => {
            assert_eq!(was.as_deref(), Some("brave.search"));
            edit
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(edit.args, args);
    let name =
        ryter_app::overrides::edit_server(&mut v.mcp_servers, Some("brave.search"), &edit).unwrap();
    assert_eq!(name, "brave.search");
    assert_eq!(v.mcp_servers["brave.search"].args, args);
    assert_eq!(v.mcp_servers["brave.search"].env["KEY"], "s3cret");
}

/// A step whose result had secret values masked (0.80.0) says how many
/// under its row, in the window's words; reads folded into the lookups
/// row add theirs up there.
#[test]
fn masked_values_are_said_on_the_row() {
    let mut v = idle();
    let call = |v: &mut View, id: &str, name: &str, args: serde_json::Value, values: usize| {
        crate::run_events_apply(
            v,
            AgentEvent::ToolCall {
                turn: 0,
                at: 0,
                id: id.into(),
                name: name.into(),
                args,
                role: Role::Build,
                summary: None,
            },
        );
        crate::run_events_apply(
            v,
            AgentEvent::ToolMasked {
                id: id.into(),
                values,
            },
        );
        crate::run_events_apply(
            v,
            AgentEvent::ToolResult {
                id: id.into(),
                output: "OPENAI_API_KEY=«secret:OPENAI_API_KEY»".into(),
                is_error: false,
                duration_ms: Some(10),
                diff: None,
            },
        );
    };
    call(
        &mut v,
        "b1",
        "bash",
        serde_json::json!({"command": "python3 show.py"}),
        2,
    );
    let screen = render_to_string(&v, 120, 40);
    assert!(screen.contains("2 values masked"), "{screen}");
    call(
        &mut v,
        "r1",
        "read_file",
        serde_json::json!({"path": "a.env.txt"}),
        1,
    );
    call(
        &mut v,
        "r2",
        "read_file",
        serde_json::json!({"path": "b.yml"}),
        1,
    );
    let screen = render_to_string(&v, 120, 40);
    assert!(screen.contains("2 values masked"), "{screen}");
    assert_eq!(screen.matches("values masked").count(), 2, "{screen}");
}

/// A step whose whole output was saved (#220) says so under its row, in
/// the window's words; Enter on an empty prompt opens the newest in the
/// pager, which reads only this session's own `out/` folder.
#[test]
fn a_saved_output_is_said_on_its_row_and_enter_opens_it() {
    let home = tempfile::TempDir::new().unwrap();
    let cwd = tempfile::TempDir::new().unwrap();
    let s = ryter_core::Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
    let other =
        ryter_core::Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
    std::fs::create_dir_all(s.out_dir()).unwrap();
    std::fs::create_dir_all(other.out_dir()).unwrap();
    let whole: String = (1..=3000).map(|n| format!("line {n}\n")).collect();
    let mine = s.out_dir().join("b1.txt");
    std::fs::write(&mine, &whole).unwrap();
    let theirs = other.out_dir().join("b2.txt");
    std::fs::write(&theirs, "not yours\n").unwrap();
    let mut v = idle();
    v.ryter_home = Some(home.path().to_path_buf());
    v.session_id = s.meta.id.to_string();
    let run = |v: &mut View, id: &str, path: &std::path::Path, bytes: u64| {
        crate::run_events_apply(
            v,
            AgentEvent::ToolCall {
                turn: 0,
                at: 0,
                id: id.into(),
                name: "bash".into(),
                args: serde_json::json!({"command": "cargo test"}),
                role: Role::Build,
                summary: Some("run cargo test".into()),
            },
        );
        crate::run_events_apply(
            v,
            AgentEvent::ToolOutputSaved {
                id: id.into(),
                path: path.display().to_string(),
                bytes,
            },
        );
        crate::run_events_apply(
            v,
            AgentEvent::ToolResult {
                id: id.into(),
                output: "line 1\n… elided …\nline 3000".into(),
                is_error: false,
                duration_ms: Some(1200),
                diff: None,
            },
        );
    };
    run(&mut v, "b2", &theirs, 10);
    run(&mut v, "b1", &mine, whole.len() as u64);
    let screen = render_to_string(&v, 120, 40);
    assert!(screen.contains("full output saved (29 KB)"), "{screen}");
    assert!(screen.contains("full output saved (1 KB)"), "{screen}");
    // Enter on an empty prompt: the newest, in the pager.
    let a = crate::run_keys_handle(&mut v, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(a, Action::OpenPanel(PanelId::SavedOutput));
    let _ = panel::open(&mut v, PanelId::SavedOutput, &env());
    let shown = render_to_string(&v, 120, 40);
    assert!(shown.contains("full output"), "{shown}");
    assert!(shown.contains("b1.txt · 29 KB · 2 of 2"), "{shown}");
    assert!(shown.contains("line 1 "), "{shown}");
    let _ = crate::run_keys_handle(&mut v, KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
    assert!(render_to_string(&v, 120, 40).contains("line 21 "));
    // ← steps to the older one, which is another session's: refused.
    let _ = crate::run_keys_handle(&mut v, KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    let refused = render_to_string(&v, 120, 40);
    assert!(
        refused.contains("not a saved output of this session"),
        "{refused}"
    );
    assert!(!refused.contains("not yours"), "{refused}");
    // With nothing saved, Enter on an empty prompt still sends nothing.
    let mut plain = idle();
    let a = crate::run_keys_handle(
        &mut plain,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    );
    assert_eq!(a, Action::None);
    assert!(plain.panels.is_empty());
}

/// `/skills` lists each skill's front matter under the list for the
/// highlighted one (arguments, allowed tools, paths, a model ignored), as
/// the window's Settings > Skills shows it on each row; Enter then asks
/// for its arguments and runs it through the shared expansion.
#[test]
fn the_skills_panel_shows_front_matter_and_runs_with_arguments() {
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    let mut v = idle();
    v.catalog.skills.push(ryter_core::Skill {
        name: "port".into(),
        description: "port a file".into(),
        user_invocable: true,
        model_invocable: true,
        body: "Port $file to $target.".into(),
        source: PathBuf::from("/home/u/.ryter/skills/port/SKILL.md"),
        arguments: vec!["file".into(), "target".into()],
        allowed_tools: Some(vec!["Read".into(), "Edit".into()]),
        paths: vec!["src/**".into()],
        model: Some("opus".into()),
    });
    let _ = panel::open(&mut v, PanelId::Skills, &env());
    let s = render_to_string(&v, 120, 40);
    for want in [
        "arguments: <file> <target>",
        "allowed tools: read_file, search_replace, patch",
        "paths: src/**",
        "model: opus (ignored: the model is your choice)",
    ] {
        assert!(s.contains(want), "{want}\n{s}");
    }
    press(&mut v, KeyCode::Enter);
    for c in "a.py rust".chars() {
        press(&mut v, KeyCode::Char(c));
    }
    let a = press(&mut v, KeyCode::Enter);
    assert_eq!(
        a,
        Action::Submit("# Skill: port\n\nPort a.py to rust.".into())
    );
    let s = render_to_string(&v, 120, 40);
    assert!(s.contains("/port names a model (opus)"), "{s}");
}

/// 0.68.0: `/doctor` → `b` saves a bug report: the transcript's box
/// unticked, the default folder, and what a report holds.
#[test]
fn snapshot_bug_report_panel() {
    let mut v = with_panel(PanelId::Doctor);
    let _ = crate::panel::handle_key(
        &mut v,
        KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE),
    );
    assert_eq!(v.panels.top().map(|p| p.kind()), Some("bug report"));
    // The test's home is a folder of its own: the snapshot shows the
    // default as a user's home has it.
    v.panels.pop();
    v.panels
        .push(Box::new(crate::panel::bug_report::BugReport::new(
            "~/.ryter/bug-reports".into(),
        )));
    all_sizes("panel-bug-report", &v);
}

/// 0.68.0: `/settings` has the log level, off by default, with the rest
/// of the settings saved to settings.toml.
#[test]
fn settings_has_the_log_level() {
    let v = with_panel(PanelId::Settings);
    let p = v.panels.top().unwrap();
    let text: String = p
        .render(&v, 100, 200, crate::theme::Theme::truecolor_dark())
        .lines
        .iter()
        .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
        .collect();
    assert!(text.to_lowercase().contains("diagnostics"), "{text}");
    assert!(text.contains("log level"));
}

/// `e` on a file of `/changes` asks for the editor at the selected
/// change's first line; the open check runs when the loop takes it.
#[test]
fn changes_e_opens_the_editor_at_the_change() {
    let repo = changes_repo();
    let home = tempfile::tempdir().unwrap();
    let my_env = PanelEnv {
        home: home.path().to_path_buf(),
        cwd: repo.path().to_path_buf(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    };
    let mut v = idle();
    let _ = panel::open(&mut v, PanelId::Changes, &my_env);
    let press = |v: &mut View, code: KeyCode| {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    };
    let file = repo.path().canonicalize().unwrap().join("config.rs");
    assert_eq!(
        press(&mut v, KeyCode::Char('e')),
        Action::EditAt {
            path: file.clone(),
            line: Some(3),
        }
    );
    press(&mut v, KeyCode::Right);
    assert_eq!(
        press(&mut v, KeyCode::Char('e')),
        Action::EditAt {
            path: file,
            line: Some(25),
        }
    );
    // The panel stays open under the editor.
    assert!(v.panels.top().is_some_and(|p| p.kind() == "changes"));
}

/// Started in a subfolder, `/changes` still lists paths from the
/// repository's top folder. `e` opens the file whose diff is on screen,
/// never a namesake under the subfolder, and the project's bounds then
/// refuse it, since it is outside the folder Ryter was started in.
#[test]
fn changes_e_in_a_subfolder_opens_the_listed_file_not_a_namesake() {
    let repo = changes_repo();
    let sub = repo.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    // A file of the same name in the subfolder: the wrong one to open.
    std::fs::write(sub.join("config.rs"), "namesake\n").unwrap();
    let home = tempfile::tempdir().unwrap();
    let my_env = PanelEnv {
        home: home.path().to_path_buf(),
        cwd: sub.clone(),
        trusted: true,
        sandbox: ryter_core::sandbox::SandboxProfile::Off,
    };
    let mut v = idle();
    let _ = panel::open(&mut v, PanelId::Changes, &my_env);
    let top = repo.path().canonicalize().unwrap();
    let Action::EditAt { path, line } = crate::run_keys_handle(
        &mut v,
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
    ) else {
        panic!("e asks for the editor");
    };
    assert_eq!(path, top.join("config.rs"));
    assert_eq!(line, Some(3));
    let why = ryter_app::open::check_open(&sub, &path).unwrap_err();
    assert!(why.contains("outside the project"), "{why}");
}

/// `/copy` puts the model's last reply on the clipboard, `/copy 2` the
/// one before it, and says which; past the first reply it says so.
#[test]
fn copy_takes_the_nth_last_reply() {
    let mut v = idle();
    let model = || MessageKind::Assistant { model: "m".into() };
    v.push(model(), "first **reply**\nline two");
    v.push(
        MessageKind::Tool {
            name: "bash".into(),
            status: crate::chat::ToolStatus::Ok,
        },
        "ls",
    );
    // A step that only called tools says nothing: it is not a reply.
    v.push(model(), "");
    v.push(model(), "second reply");
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/copy"),
        Action::Clipboard("second reply".into())
    );
    assert_eq!(
        v.messages.last().unwrap().body,
        "copied the last reply · 1 line"
    );
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/copy 2"),
        Action::Clipboard("first **reply**\nline two".into())
    );
    assert_eq!(
        v.messages.last().unwrap().body,
        "copied the reply 2 back · 2 lines"
    );
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/copy 3"),
        Action::None
    );
    assert_eq!(
        v.messages.last().unwrap().body,
        "only 2 replies to copy, not 3"
    );
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/copy x"),
        Action::None
    );
    assert!(v.messages.last().unwrap().body.starts_with("/copy takes"));
}

/// `Alt+↑` picks the newest edit row (marked `▶─`), again the one before
/// it; `Alt+E` asks for the editor at the picked change; Esc lets go.
#[test]
fn alt_up_picks_an_edit_row_and_alt_e_opens_it() {
    let mut v = edited();
    render_to_string(&v, 120, 40);
    let press = |v: &mut View, code: KeyCode, mods: KeyModifiers| {
        crate::run_keys_handle(v, KeyEvent::new(code, mods))
    };
    // Nothing picked: Alt+E opens the newest edit.
    assert_eq!(
        press(&mut v, KeyCode::Char('e'), KeyModifiers::ALT),
        Action::EditAt {
            path: PathBuf::from("test/search.test.js"),
            line: Some(1),
        }
    );
    press(&mut v, KeyCode::Up, KeyModifiers::ALT);
    let shown = render_to_string(&v, 120, 40);
    let marked: Vec<&str> = shown.lines().filter(|l| l.contains("▶─")).collect();
    assert_eq!(marked.len(), 1, "{shown}");
    assert!(marked[0].contains("search.test.js"), "{shown}");
    press(&mut v, KeyCode::Up, KeyModifiers::ALT);
    let shown = render_to_string(&v, 120, 40);
    assert!(
        shown
            .lines()
            .any(|l| l.contains("▶─") && l.contains("server.js")),
        "{shown}"
    );
    assert_eq!(
        press(&mut v, KeyCode::Char('e'), KeyModifiers::ALT),
        Action::EditAt {
            path: PathBuf::from("app/server.js"),
            line: Some(5),
        }
    );
    // The composer never got the letter.
    assert!(v.composer.is_empty());
    press(&mut v, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(v.picked_edit, None);
    assert!(!render_to_string(&v, 120, 40).contains("▶─"));
}

/// A pick never outlives what was on screen: sending a message or `/new`
/// lets go of it, and a pick that scrolled away does not swallow the Esc
/// that cancels a running turn.
#[test]
fn a_stale_edit_pick_never_holds_back_esc() {
    let press = |v: &mut View, code: KeyCode, mods: KeyModifiers| {
        crate::run_keys_handle(v, KeyEvent::new(code, mods))
    };
    // Sending a message drops the pick.
    let mut v = edited();
    render_to_string(&v, 120, 40);
    press(&mut v, KeyCode::Up, KeyModifiers::ALT);
    assert!(v.picked_edit.is_some());
    let _ = v.submit_user("next".into(), "next".into());
    assert_eq!(v.picked_edit, None);

    // So does a new transcript.
    let mut v = edited();
    render_to_string(&v, 120, 40);
    press(&mut v, KeyCode::Up, KeyModifiers::ALT);
    v.reset_transcript();
    assert_eq!(v.picked_edit, None);

    // A pick out of sight: the first Esc cancels the turn.
    let mut v = edited();
    render_to_string(&v, 120, 40);
    press(&mut v, KeyCode::Up, KeyModifiers::ALT);
    assert!(v.picked_edit.is_some());
    v.busy = true;
    v.cancelling = false;
    v.scroll.effective.set(100_000);
    assert_eq!(
        press(&mut v, KeyCode::Esc, KeyModifiers::NONE),
        Action::Cancel
    );
    assert_eq!(v.picked_edit, None);

    // A pick in sight: the first Esc only lets go of it.
    let mut v = edited();
    render_to_string(&v, 120, 40);
    press(&mut v, KeyCode::Up, KeyModifiers::ALT);
    v.busy = true;
    v.cancelling = false;
    assert_eq!(
        press(&mut v, KeyCode::Esc, KeyModifiers::NONE),
        Action::None
    );
    assert_eq!(v.picked_edit, None);
    assert_eq!(
        press(&mut v, KeyCode::Esc, KeyModifiers::NONE),
        Action::Cancel
    );
}

/// A link in a reply and a web address in a tool's output come off the
/// screen as OSC 8 links, a wrapped address whole on each of its rows;
/// the screen itself is the same text it was.
#[test]
fn links_in_replies_and_tool_output_are_found_on_the_screen() {
    let mut v = idle();
    let _ = v.submit_user("where?".into(), "where?".into());
    v.push(
        MessageKind::Tool {
            name: "bash".into(),
            status: crate::chat::ToolStatus::Ok,
        },
        "fetched https://tool.example/a/very/long/path/that/wraps/over/the/edge/of/a/narrow/pane/index.html ok",
    );
    v.push(
        MessageKind::Assistant { model: "m".into() },
        "Read [the guide](https://docs.example/guide) first.",
    );
    let hit = crate::draw::render_hit(&v, 80, 30);
    let urls: Vec<&str> = hit.links.iter().map(|l| l.url.as_str()).collect();
    assert!(urls.contains(&"https://docs.example/guide"), "{urls:?}");
    let tool: Vec<&crate::links::Link> = hit
        .links
        .iter()
        .filter(|l| l.url.starts_with("https://tool.example/"))
        .collect();
    assert!(tool.len() >= 2, "the address wraps: {tool:?}");
    assert!(tool.iter().all(|l| l.url.ends_with("/index.html")));
    let guide = hit
        .links
        .iter()
        .find(|l| l.url == "https://docs.example/guide" && l.text == "the guide");
    assert!(guide.is_some(), "{:?}", hit.links);
    let shown = render_to_string(&v, 80, 30);
    assert!(shown.contains("the guide"), "{shown}");
    assert!(!shown.contains('\x1b'), "{shown}");
}

// -- images and PDFs with a message (0.70.0) -----------------------------------

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn type_text(v: &mut View, text: &str) {
    for c in text.chars() {
        crate::run_keys_handle(v, key(KeyCode::Char(c)));
    }
}

/// A view whose `^v` reads `bytes` (or nothing): never the machine's.
fn with_clipboard(bytes: Option<&[u8]>) -> View {
    let mut v = idle();
    v.clipboard = crate::view::Clipboard(std::sync::Arc::new(ryter_app::attach::FixedClipboard(
        bytes.map(<[u8]>::to_vec),
    )));
    v
}

fn warnings(v: &View) -> Vec<String> {
    v.messages
        .iter()
        .filter(|m| {
            matches!(
                m.kind,
                MessageKind::System {
                    level: crate::chat::SystemLevel::Warn
                }
            )
        })
        .map(|m| m.body.clone())
        .collect()
}

/// `^v` puts the clipboard's image on the tray as `[image 1]`; Enter sends
/// it with the text, and the message says it under the words.
#[test]
fn the_paste_key_attaches_the_clipboard_image_and_enter_sends_it() {
    let mut v = with_clipboard(Some(ryter_core::media::SAMPLE_PNG));
    assert_eq!(crate::run_keys_handle(&mut v, ctrl('v')), Action::None);
    let chips: Vec<String> = v.attachments.items().iter().map(|a| a.chip()).collect();
    assert_eq!(chips, ["[image 1]"]);
    assert!(v.composer.is_empty(), "the chip is not typed text");
    // Alt+V does the same, for a terminal that keeps Ctrl+V.
    crate::run_keys_handle(&mut v, KeyEvent::new(KeyCode::Char('v'), KeyModifiers::ALT));
    assert_eq!(v.attachments.items().len(), 2);
    type_text(&mut v, "what is wrong?");
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Enter));
    assert_eq!(a, Action::Submit("what is wrong?".into()));
    assert!(v.attachments.is_empty());
    assert_eq!(v.outgoing.len(), 2);
    let sent = v.messages.last().unwrap();
    assert!(matches!(sent.kind, MessageKind::User));
    assert_eq!(
        sent.meta.media,
        [
            "[image: pasted image 1 · 1 KB]",
            "[image: pasted image 2 · 1 KB]"
        ]
    );
    // The worker's `Media` for the user's own parts says nothing twice.
    let info = ryter_core::media::from_bytes("pasted image 1", ryter_core::media::SAMPLE_PNG)
        .unwrap()
        .info();
    crate::run_events_apply(
        &mut v,
        AgentEvent::Media {
            id: None,
            items: vec![info],
        },
    );
    assert_eq!(v.messages.last().unwrap().meta.media.len(), 2);
    // The next tray starts at 1 again.
    crate::run_keys_handle(&mut v, ctrl('v'));
    assert_eq!(v.attachments.items()[0].chip(), "[image 1]");
}

/// With no program to read the clipboard, the line says what to install;
/// a clipboard with no image says that.
#[test]
fn the_paste_key_says_what_to_install_or_that_there_is_no_image() {
    let empty = tempfile::TempDir::new().unwrap();
    let mut v = idle();
    v.clipboard = crate::view::Clipboard(std::sync::Arc::new(ryter_app::SystemClipboard {
        wayland: true,
        path: Some(empty.path().as_os_str().to_owned()),
    }));
    crate::run_keys_handle(&mut v, ctrl('v'));
    assert!(v.attachments.is_empty());
    assert_eq!(warnings(&v), [ryter_app::attach::missing_clipboard_tool()]);
    let mut v = with_clipboard(None);
    crate::run_keys_handle(&mut v, ctrl('v'));
    assert_eq!(warnings(&v), [ryter_app::attach::NO_IMAGE]);
    // Text on the clipboard is no image either.
    let mut v = with_clipboard(Some(b"hello"));
    crate::run_keys_handle(&mut v, ctrl('v'));
    assert!(v.attachments.is_empty());
    assert_eq!(warnings(&v), [ryter_app::attach::NO_IMAGE]);
}

/// A dropped file arrives as a pasted path: an image's becomes a chip, and
/// any other paste is text as before.
#[test]
fn a_pasted_or_dropped_image_path_becomes_a_chip() {
    let dir = tempfile::TempDir::new().unwrap();
    let shot = dir.path().join("my shot.png");
    std::fs::write(&shot, ryter_core::media::SAMPLE_PNG).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "hi").unwrap();
    let mut v = idle();
    v.workspace = Some(dir.path().to_path_buf());
    crate::run::paste_handle(&mut v, &format!("'{}'", shot.display()));
    assert!(v.composer.is_empty());
    assert_eq!(v.attachments.items()[0].name, "my shot.png");
    // Unquoted, as a terminal escapes a space.
    let escaped = shot.display().to_string().replace(' ', "\\ ");
    crate::run::paste_handle(&mut v, &escaped);
    assert_eq!(v.attachments.items().len(), 2);
    assert_eq!(v.attachments.items()[1].chip(), "[image 2]");
    // A relative path is a file named in a sentence, never a drop: text.
    crate::run::paste_handle(&mut v, "my\\ shot.png");
    assert_eq!(v.composer.text(), "my\\ shot.png");
    assert_eq!(v.attachments.items().len(), 2);
    // Not an image: the path is text.
    v.composer.clear();
    let notes = dir.path().join("notes.txt").display().to_string();
    crate::run::paste_handle(&mut v, &notes);
    assert_eq!(v.composer.text(), notes);
    assert_eq!(v.attachments.items().len(), 2);
}

/// A path pasted after `/attach ` is the command's argument, not a chip:
/// Enter then attaches it once, with no usage line.
#[test]
fn a_path_pasted_after_slash_attach_is_its_argument() {
    let dir = tempfile::TempDir::new().unwrap();
    let shot = dir.path().join("shot.png");
    std::fs::write(&shot, ryter_core::media::SAMPLE_PNG).unwrap();
    let mut v = idle();
    type_text(&mut v, "/attach ");
    crate::run::paste_handle(&mut v, &format!("'{}'", shot.display()));
    assert!(v.attachments.is_empty(), "not a chip yet");
    assert_eq!(v.composer.text(), format!("/attach '{}'", shot.display()));
    crate::run_keys_handle(&mut v, key(KeyCode::Enter));
    assert_eq!(v.attachments.items().len(), 1);
    assert!(warnings(&v).is_empty(), "{:?}", warnings(&v));
}

/// A model without vision refuses the message before anything is stored:
/// its chips and words come back to the prompt, as in the window. Once the
/// worker has stored them, a failed turn gives nothing back.
#[test]
fn a_refused_message_gets_its_chips_and_words_back() {
    let mut v = with_clipboard(Some(ryter_core::media::SAMPLE_PNG));
    crate::run_keys_handle(&mut v, ctrl('v'));
    type_text(&mut v, "what is wrong?");
    crate::run_keys_handle(&mut v, key(KeyCode::Enter));
    assert!(v.attachments.is_empty() && v.composer.is_empty());
    crate::run_events_apply(
        &mut v,
        AgentEvent::Error {
            message: "m doesn't take images; choose a model that does in /models".into(),
            turn: true,
        },
    );
    let chips: Vec<String> = v.attachments.items().iter().map(|a| a.chip()).collect();
    assert_eq!(chips, ["[image 1]"]);
    assert_eq!(v.composer.text(), "what is wrong?");
    // Sent again and stored this time: a later failure keeps them.
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Enter));
    assert_eq!(a, Action::Submit("what is wrong?".into()));
    let info = v.outgoing[0].info();
    crate::run_events_apply(
        &mut v,
        AgentEvent::Media {
            id: None,
            items: vec![info],
        },
    );
    crate::run_events_apply(
        &mut v,
        AgentEvent::Error {
            message: "connection reset".into(),
            turn: true,
        },
    );
    assert!(v.attachments.is_empty() && v.composer.is_empty());
}

/// `/attach <path>` from the palette; a file it can't send says why.
#[test]
fn slash_attach_puts_a_file_on_the_tray() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("shot.png"), ryter_core::media::SAMPLE_PNG).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "plain words").unwrap();
    let mut v = idle();
    v.workspace = Some(dir.path().to_path_buf());
    assert!(crate::palette::registry::find("attach").is_some());
    type_text(&mut v, "/attach shot.png");
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Enter)),
        Action::None
    );
    assert_eq!(v.attachments.items()[0].chip(), "[image 1]");
    assert!(v.composer.is_empty());
    for line in ["/attach notes.txt", "/attach gone.png", "/attach"] {
        v.composer.set_text(line);
        crate::palette::refresh(&mut v);
        crate::run_keys_handle(&mut v, key(KeyCode::Enter));
    }
    assert_eq!(v.attachments.items().len(), 1);
    let said = warnings(&v);
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said[2].starts_with("/attach <path>"), "{said:?}");
}

/// Backspace at the start of the prompt takes the last chip off; anywhere
/// else it deletes text. `^c` clears the tray with the text.
#[test]
fn backspace_at_the_start_removes_the_last_chip() {
    let mut v = with_clipboard(Some(ryter_core::media::SAMPLE_PNG));
    crate::run_keys_handle(&mut v, ctrl('v'));
    crate::run_keys_handle(&mut v, ctrl('v'));
    type_text(&mut v, "ab");
    crate::run_keys_handle(&mut v, key(KeyCode::Backspace));
    assert_eq!(v.composer.text(), "a");
    assert_eq!(v.attachments.items().len(), 2);
    crate::run_keys_handle(&mut v, key(KeyCode::Home));
    crate::run_keys_handle(&mut v, key(KeyCode::Backspace));
    assert_eq!(v.composer.text(), "a");
    let left: Vec<String> = v.attachments.items().iter().map(|a| a.chip()).collect();
    assert_eq!(left, ["[image 1]"]);
    crate::run_keys_handle(&mut v, ctrl('c'));
    assert!(v.composer.is_empty() && v.attachments.is_empty());
}

/// An image goes with a new turn: while one runs, Enter keeps the message
/// and its chips. With nothing typed, the image goes alone.
#[test]
fn chips_wait_for_a_new_turn_and_can_go_alone() {
    let mut v = with_clipboard(Some(ryter_core::media::SAMPLE_PNG));
    let _ = v.submit_user("first".into(), "first".into());
    crate::run_keys_handle(&mut v, ctrl('v'));
    type_text(&mut v, "and this");
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Enter)),
        Action::None
    );
    assert_eq!(v.composer.text(), "and this");
    assert_eq!(v.attachments.items().len(), 1);
    // The same line as the window's.
    assert_eq!(warnings(&v), [ryter_app::attach::NOT_WHILE_BUSY]);
    assert_eq!(crate::run_keys_handle(&mut v, ctrl('n')), Action::None);
    assert!(v.queued.is_empty());
    // The turn ends: the image goes, with nothing typed.
    v.busy = false;
    v.turn_open = false;
    v.composer.clear();
    let a = crate::run_keys_handle(&mut v, key(KeyCode::Enter));
    assert_eq!(a, Action::Submit(String::new()));
    assert_eq!(v.outgoing.len(), 1);
}

/// A tool's images are said under its row; a `read_file` image under the
/// folded lookups row.
#[test]
fn a_tool_row_says_the_images_it_returned() {
    let mut v = idle();
    let _ = v.submit_user("look".into(), "look".into());
    let info = ryter_core::media::from_bytes("x.png", ryter_core::media::SAMPLE_PNG)
        .unwrap()
        .info();
    for (id, name, args) in [
        ("r1", "read_file", serde_json::json!({"path": "x.png"})),
        (
            "m1",
            "use_tool",
            serde_json::json!({"server": "shots", "tool": "take"}),
        ),
    ] {
        crate::run_events_apply(
            &mut v,
            AgentEvent::ToolCall {
                turn: 1,
                at: 0,
                id: id.into(),
                name: name.into(),
                args,
                role: Role::Build,
                summary: None,
            },
        );
        crate::run_events_apply(
            &mut v,
            AgentEvent::ToolResult {
                id: id.into(),
                output: "x.png: PNG image, 1×1, 1 KB. It follows as an image.".into(),
                is_error: false,
                duration_ms: Some(1),
                diff: None,
            },
        );
        crate::run_events_apply(
            &mut v,
            AgentEvent::Media {
                id: Some(id.into()),
                items: vec![info.clone()],
            },
        );
    }
    let rows: Vec<&crate::chat::Message> = v
        .messages
        .iter()
        .filter(|m| matches!(m.kind, MessageKind::Tool { .. }))
        .collect();
    assert_eq!(rows.len(), 2);
    for r in rows {
        assert_eq!(r.meta.media, ["[image: x.png · 1 KB]"]);
    }
    let screen = render_to_string(&v, 100, 30);
    assert!(screen.contains("[image: x.png · 1 KB]"), "{screen}");
}

/// `view_page`'s row (0.71.0): "viewed page <url> W×H", in the window's
/// words, with the screenshot's tag under it.
#[test]
fn a_page_row_says_the_address_the_size_and_the_screenshot() {
    let mut v = idle();
    let _ = v.submit_user("look".into(), "look".into());
    let args =
        serde_json::json!({"url": "http://127.0.0.1:3000/settings", "width": 800, "height": 600});
    let summary = ryter_core::tool_summary("view_page", &args);
    assert_eq!(
        summary,
        "viewed page http://127.0.0.1:3000/settings 800×600"
    );
    crate::run_events_apply(
        &mut v,
        AgentEvent::ToolCall {
            turn: 1,
            at: 0,
            id: "p1".into(),
            name: "view_page".into(),
            args,
            role: Role::Plan,
            summary: Some(summary),
        },
    );
    crate::run_events_apply(
        &mut v,
        AgentEvent::ToolResult {
            id: "p1".into(),
            output:
                "Screenshot of http://127.0.0.1:3000/settings at 800×600; it follows as an image."
                    .into(),
            is_error: false,
            duration_ms: Some(1),
            diff: None,
        },
    );
    let info = ryter_core::media::from_bytes("page 800×600.png", ryter_core::media::SAMPLE_PNG)
        .unwrap()
        .info();
    crate::run_events_apply(
        &mut v,
        AgentEvent::Media {
            id: Some("p1".into()),
            items: vec![info],
        },
    );
    let row = v
        .messages
        .iter()
        .find(|m| matches!(&m.kind, MessageKind::Tool { name, .. } if name == "viewed"))
        .expect("a viewed row");
    assert_eq!(
        row.meta.label.as_deref(),
        Some("page http://127.0.0.1:3000/settings 800×600")
    );
    assert_eq!(row.meta.media, ["[image: page 800×600.png · 1 KB]"]);
    let screen = render_to_string(&v, 100, 30);
    assert!(
        screen.contains("viewed page http://127.0.0.1:3000/settings 800×600"),
        "{screen}"
    );
    assert!(
        screen.contains("[image: page 800×600.png · 1 KB]"),
        "{screen}"
    );
}

/// The prompt with two chips, and a sent message with its image.
#[test]
fn snapshot_attachments() {
    let mut v = with_clipboard(Some(ryter_core::media::SAMPLE_PNG));
    crate::run_keys_handle(&mut v, ctrl('v'));
    let _ = v.submit_user("why is the sidebar cut off?".into(), "x".into());
    // The worker stores the image, as it does before the model is called.
    let info = v.outgoing[0].info();
    crate::run_events_apply(
        &mut v,
        AgentEvent::Media {
            id: None,
            items: vec![info],
        },
    );
    crate::run_events_apply(
        &mut v,
        AgentEvent::TurnFinished {
            turn: 1,
            tools: 0,
            duration_ms: 900,
        },
    );
    v.turn_open = false;
    crate::run_keys_handle(&mut v, ctrl('v'));
    v.attachments
        .attach_bytes(ryter_core::media::SAMPLE_PNG, "layout.png")
        .unwrap();
    type_text(&mut v, "and now?");
    let screen = render_to_string(&v, 100, 30);
    assert!(
        screen.contains("[image: pasted image 1 · 1 KB]"),
        "{screen}"
    );
    assert!(
        screen.contains("[image 1] pasted image 2 · 1 KB"),
        "{screen}"
    );
    assert!(screen.contains("[image 2] layout.png · 1 KB"), "{screen}");
    check_snapshot("attachments-100x30", &screen);
    check_snapshot("attachments-80x24", &render_to_string(&v, 80, 24));
}

/// `/btw` asks between turns only, and needs a question. Its card waits,
/// then shows the answer with the mode, model and cost under it; Esc
/// while it is out stops it. The chat is never told.
#[test]
fn btw_asks_between_turns_and_its_card_shows_the_answer() {
    let mut v = idle();
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/btw"),
        Action::None
    );
    assert_eq!(
        v.messages.last().unwrap().body,
        ryter_app::wording::BTW_EMPTY
    );
    v.busy = true;
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/btw what is this?"),
        Action::None
    );
    assert_eq!(
        v.messages.last().unwrap().body,
        ryter_app::wording::BTW_BUSY
    );
    v.busy = false;
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/btw  what is this? "),
        Action::Btw("what is this?".into())
    );
    let chat = v.messages.len();
    let model = v.hat_model().to_string();
    v.panels.push(Box::new(crate::panel::btw::Btw::asking(
        "what is this?".into(),
        v.mode.as_str(),
        &model,
    )));
    let text = crate::draw::render_to_string(&v, 120, 40);
    assert!(text.contains("reads the conversation"), "{text}");
    let mode = v.mode;
    crate::panel::on_event(
        &mut v,
        &ryter_core::AgentEvent::Btw {
            question: "what is this?".into(),
            mode,
            model: model.clone(),
            answer: Some("A side answer.".into()),
            error: None,
            usd: Some(0.004),
        },
    );
    let text = crate::draw::render_to_string(&v, 120, 40);
    assert!(text.contains("A side answer."), "{text}");
    assert!(text.contains("not in the conversation"), "{text}");
    assert_eq!(v.messages.len(), chat, "the chat is not told");
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Esc)),
        Action::None
    );
    assert!(v.panels.is_empty());
    // Closed while it is out, it is stopped.
    v.panels.push(Box::new(crate::panel::btw::Btw::asking(
        "again?".into(),
        "build",
        &model,
    )));
    assert_eq!(
        crate::run_keys_handle(&mut v, key(KeyCode::Esc)),
        Action::BtwStop
    );
}

/// `/effort` (0.77.0): a level for the next message, or with `session`
/// for the rest of the session; a word it doesn't know is said with how
/// to use it. What the worker holds is on the status beside the title, in
/// the window's words, until the next message uses it up.
#[test]
fn effort_sets_the_next_message_or_the_session_and_the_status_says_it() {
    use ryter_core::llm::effort::Scope;
    let mut v = idle();
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/effort high"),
        Action::SetEffort {
            scope: Scope::Next,
            choice: Some("high".into())
        }
    );
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/effort low session"),
        Action::SetEffort {
            scope: Scope::Session,
            choice: Some("low".into())
        }
    );
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/effort auto session"),
        Action::SetEffort {
            scope: Scope::Session,
            choice: None
        }
    );
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/effort hard"),
        Action::None
    );
    let said = &v.messages.last().unwrap().body;
    assert!(said.contains("No effort called hard"), "{said}");
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/effort"),
        Action::None
    );
    let said = &v.messages.last().unwrap().body;
    assert!(said.starts_with("Usage: /effort"), "{said}");
    assert_eq!(
        v.messages[v.messages.len() - 2].body,
        ryter_app::effort::NONE_CHOSEN
    );
    // The worker's word is what the status shows.
    let shown = crate::draw::render_to_string(&v, 160, 30);
    assert!(!shown.contains("effort high"), "{shown}");
    crate::run_events_apply(
        &mut v,
        AgentEvent::Effort {
            next: Some("high".into()),
            session: Some("low".into()),
        },
    );
    let shown = crate::draw::render_to_string(&v, 160, 30);
    assert!(shown.contains("effort high · next message"), "{shown}");
    // Used up when the message is sent: the session's is what is left.
    crate::run_events_apply(
        &mut v,
        AgentEvent::Effort {
            next: None,
            session: Some("low".into()),
        },
    );
    let shown = crate::draw::render_to_string(&v, 160, 30);
    assert!(shown.contains("effort low · session"), "{shown}");
    assert!(!shown.contains("effort high · next message"), "{shown}");
    crate::palette::registry::run_command(&mut v, "/effort");
    assert_eq!(
        v.messages[v.messages.len() - 2].body,
        "effort low · session"
    );
    // A new session clears both.
    crate::run_events_apply(
        &mut v,
        AgentEvent::Effort {
            next: None,
            session: None,
        },
    );
    let shown = crate::draw::render_to_string(&v, 160, 30);
    assert!(!shown.contains("· effort "), "{shown}");
}

// -- MCP client v2 (0.79.0): the form card, prompts, resources --------------------

/// Two MCP servers as the engine tells them: `github` up with a prompt and
/// two resources, `docs` up with one resource.
fn mcp_up(v: &mut View) {
    use ryter_core::mcp::{McpPrompt, McpPromptArg, McpResource, McpServerState, McpServerStatus};
    let resource = |server: &str, uri: &str, name: &str| McpResource {
        server: server.into(),
        uri: uri.into(),
        name: name.into(),
        description: String::new(),
        mime_type: None,
    };
    let mut github = McpServerStatus::new("github", McpServerState::Up { tools: 3 });
    github.prompts = vec![McpPrompt {
        server: "github".into(),
        name: "review".into(),
        description: "Review a pull request".into(),
        arguments: vec![
            McpPromptArg {
                name: "pr".into(),
                description: String::new(),
                required: true,
            },
            McpPromptArg {
                name: "focus".into(),
                description: String::new(),
                required: false,
            },
        ],
    }];
    github.resources = vec![
        resource("github", "repo://issues/12", "Issue 12"),
        resource("github", "repo://readme", "repo://readme"),
    ];
    let mut docs = McpServerStatus::new("docs", McpServerState::Up { tools: 1 });
    docs.resources = vec![resource("docs", "file:///guide.md", "guide")];
    crate::run::events::apply(
        v,
        AgentEvent::McpStatus {
            servers: vec![docs, github],
        },
    );
}

/// What an elicitation looks like mid-turn: the server's question, its
/// enum as a choice list, a bounded number, a yes/no, and what it needs.
fn eliciting() -> View {
    let mut v = mid_stream(ActivityMode::Collapsed);
    let form = ryter_app::form::Form::from_fields(&serde_json::json!([
        {"name": "env", "type": "choice", "options": ["staging", "production"],
         "title": "Environment", "required": true},
        {"name": "replicas", "type": "integer", "minimum": 1, "maximum": 5},
        {"name": "notify", "type": "boolean", "title": "Notify the team"},
        {"name": "reason", "type": "text", "required": true}
    ]))
    .unwrap();
    let (tx, _rx) = std::sync::mpsc::channel();
    let state = ryter_app::form::FormState::new(
        Some(ryter_core::mcp::elicit_title("github")),
        "Where should this deploy go?".into(),
        form,
    );
    v.panels
        .push(Box::new(crate::panel::modal::FormModal::new(state, tx, 0)));
    v.activity.note_ask("question");
    v
}

#[test]
fn snapshot_form_card() {
    all_sizes("form", &eliciting());
}

/// The card is the same on every size: who asks, the enum's options, and
/// each field's words.
#[test]
fn the_form_card_shows_its_fields() {
    let v = eliciting();
    for (w, h) in SIZES {
        let s = render_to_string(&v, w, h);
        assert!(s.contains("github asks"), "{w}x{h}\n{s}");
        assert!(s.contains("Where should this deploy go?"), "{w}x{h}\n{s}");
        assert!(s.contains("2 ○ production"), "{w}x{h}\n{s}");
        assert!(s.contains("Notify the team"), "{w}x{h}\n{s}");
    }
}

/// The running servers' prompts are palette commands, with the arguments
/// they take; one sent runs through the worker, the line as typed shown.
#[test]
fn an_mcp_prompt_is_a_palette_command() {
    let mut v = idle();
    mcp_up(&mut v);
    v.composer.set_text("/review");
    crate::palette::refresh(&mut v);
    let m = crate::palette::current(&v).expect("a row");
    assert_eq!(m.entry.name, "mcp__github__review");
    assert_eq!(m.entry.source, crate::palette::Source::McpPrompt);
    assert_eq!(m.entry.description, "Review a pull request · <pr> [focus]");
    let s = render_to_string(&v, 120, 40);
    assert!(s.contains("/mcp__github__review"), "{s}");
    // Tab completes it; what is typed after binds to its arguments.
    crate::palette::complete(&mut v);
    assert_eq!(v.composer.text(), "/mcp__github__review ");
    let a = crate::palette::registry::run_command(&mut v, "/mcp__github__review 42 the tests");
    let Action::McpPrompt(call) = a else {
        panic!("{a:?}")
    };
    assert_eq!(
        (call.server.as_str(), call.prompt.as_str()),
        ("github", "review")
    );
    assert_eq!(call.args, "42 the tests");
    assert!(v.busy);
    assert_eq!(
        v.messages.last().map(|m| m.body.as_str()),
        Some("/mcp__github__review 42 the tests")
    );
}

/// An MCP prompt that can't go now says why, and its line goes back on the
/// prompt: one missing an argument it needs, one sent mid-turn.
#[test]
fn an_mcp_prompt_that_cant_go_comes_back() {
    let mut v = idle();
    mcp_up(&mut v);
    let a = crate::palette::registry::run_command(&mut v, "/mcp__github__review");
    assert_eq!(a, Action::None);
    assert!(!v.busy);
    assert_eq!(v.composer.text(), "/mcp__github__review ");
    assert!(
        v.messages
            .iter()
            .any(|m| m.body == "/mcp__github__review: no value for <pr>"),
        "{:?}",
        v.messages.iter().map(|m| &m.body).collect::<Vec<_>>()
    );
    v.composer.clear();
    v.busy = true;
    let a = crate::palette::registry::run_command(&mut v, "/mcp__github__review 7");
    assert_eq!(a, Action::None);
    assert_eq!(v.composer.text(), "/mcp__github__review 7");
    assert!(
        v.messages
            .iter()
            .any(|m| m.body == ryter_app::slash::mcp_prompt_waits("mcp__github__review"))
    );
}

/// `@` offers the running servers' resources as `@server:uri`, once the
/// query names a server; completing one puts its mention in the message.
#[test]
fn the_at_list_offers_mcp_resources() {
    let mut v = idle();
    v.workspace = None;
    mcp_up(&mut v);
    let typed = |v: &mut View, s: &str| {
        for c in s.chars() {
            crate::run_keys_handle(v, KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
    };
    // A bare `@` is a file being typed: no resource is offered for it.
    typed(&mut v, "see @");
    assert!(v.mention.is_none());
    typed(&mut v, "gi");
    let p = v.mention.as_ref().expect("the list is open");
    assert_eq!(
        p.matches,
        ["github:repo://readme", "github:repo://issues/12"]
    );
    assert_eq!(p.resources, 2);
    let s = render_to_string(&v, 100, 30);
    assert!(s.contains("MCP resources"), "{s}");
    assert!(s.contains("@github:repo://issues/12  Issue 12"), "{s}");
    assert!(s.contains(ryter_core::mention::RESOURCE_HINT), "{s}");
    typed(&mut v, "thub:iss");
    assert_eq!(
        v.mention.as_ref().unwrap().matches,
        ["github:repo://issues/12"]
    );
    crate::run_keys_handle(&mut v, KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(v.composer.text(), "see @github:repo://issues/12 ");
    assert!(v.mention.is_none());
}

/// #250: `/model <id>` takes the rest of the line as the id, spaces and
/// all, typed or through the palette's Enter; only the ends are trimmed,
/// and an id that isn't printable is refused in the window's words.
#[test]
fn model_takes_an_id_with_spaces() {
    let mut v = idle();
    let want = Action::SetModel {
        connection: None,
        model: "Qwen 3 8B Instruct".into(),
    };
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/model Qwen 3 8B Instruct  "),
        want
    );
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/models   Qwen 3 8B Instruct"),
        want
    );
    v.composer.set_text("/model Qwen 3 8B Instruct");
    crate::palette::refresh(&mut v);
    assert_eq!(crate::run_keys_handle(&mut v, key(KeyCode::Enter)), want);
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/model two\u{7}words"),
        Action::None
    );
    assert_eq!(
        v.messages.last().unwrap().body,
        "That model wasn't chosen: a model id is printable characters only."
    );
    assert_eq!(
        crate::palette::registry::run_command(&mut v, "/model"),
        Action::OpenPanel(PanelId::Models)
    );
}

/// #250: a long id with spaces on the status line, the rail and the
/// sidebar is cut to its room at every size, never wrapped onto a second
/// row.
#[test]
fn a_long_model_id_with_spaces_stays_on_its_row() {
    let mut v = idle();
    let id = "lmstudio-community/Meta Llama 3.1 8B Instruct Q4 K M with a very long name";
    v.model = id.into();
    v.hats.insert(
        "plan".into(),
        ryter_core::RoleModel {
            connection: Some("spacexsi".into()),
            model: Some("Qwen 3 8B Instruct".into()),
        },
    );
    for (w, h) in SIZES {
        let shown = render_to_string(&v, w, h);
        assert_eq!(shown.lines().count(), usize::from(h), "{w}x{h}\n{shown}");
        for line in shown.lines() {
            assert!(
                crate::chat::wrap::width(line) <= usize::from(w),
                "{w}x{h}: {line:?}"
            );
        }
        if w >= 120 {
            assert!(shown.contains("Meta Llama"), "{w}x{h}\n{shown}");
        }
        // The tail of the id never lands on a row of its own.
        assert!(
            !shown.lines().any(|l| l.trim() == "name"),
            "{w}x{h}\n{shown}"
        );
    }
}
