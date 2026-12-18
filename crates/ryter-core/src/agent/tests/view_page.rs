//! `view_page` (0.71.0) through the agent loop: the product's own page,
//! shot with a browser the user approved once for the project, back to the
//! model as an image. The browser is a script the test writes: nothing
//! here depends on what is installed, and no real browser or model runs.
use super::*;
use crate::user_io::{Permission, UserRequest};
use serde_json::json;
use std::path::{Path, PathBuf};

const READY: &str = "http://127.0.0.1:47123/";

/// A stand-in for Chromium that writes the sample PNG where
/// `--screenshot=` says and notes each run.
fn fake_browser(dir: &Path) -> PathBuf {
    let png = dir.join("sample.png");
    std::fs::write(&png, crate::media::SAMPLE_PNG).unwrap();
    let script = dir.join("chromium");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho run >> '{runs}'\nfor a in \"$@\"; do\n  case \"$a\" in\n    --screenshot=*) cp '{png}' \"${{a#--screenshot=}}\" ;;\n  esac\ndone\n",
            runs = dir.join("runs.txt").display(),
            png = png.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    script
}

fn runs(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("runs.txt"))
        .map(|t| t.lines().count())
        .unwrap_or(0)
}

/// A plan-mode agent whose project's approved run file is ready at
/// [`READY`], with the browser set to `browser` (none: looked for on an
/// empty `PATH`).
fn planner(browser: Option<&Path>) -> (TempDir, TempDir, TempDir, Agent) {
    let (home, cwd, mut agent) = setup(ReplayProvider::new(vec![]));
    let run = crate::run::RunFile {
        start: Some("true".into()),
        ready: Some(READY.into()),
        ..Default::default()
    };
    crate::run::save_approved(cwd.path(), home.path(), &run).unwrap();
    let mut cfg = crate::config::Config::default();
    cfg.browser.path = browser.map(|b| b.display().to_string());
    agent.cfg = Some(cfg);
    agent.put_on(Role::Plan).unwrap();
    let empty = TempDir::new().unwrap();
    crate::browser::TEST_PATH.with(|p| *p.borrow_mut() = Some(empty.path().as_os_str().into()));
    (home, cwd, empty, agent)
}

/// One turn that calls `view_page` with `args`, the cards answered with
/// `answer`: the cards shown, the tool's result and its parts.
async fn view(
    agent: &mut Agent,
    args: serde_json::Value,
    answer: Permission,
    person: bool,
) -> (Vec<String>, Message, Vec<AgentEvent>) {
    agent.provider = Arc::new(ReplayProvider::scripted(vec![
        call("view_page", args),
        say("seen"),
    ]));
    let asked = if person {
        let (io, rx) = crate::user_io::UserIo::pair();
        agent.ctx.user_io = Some(io);
        Some(std::thread::spawn(move || {
            let mut asked = Vec::new();
            while let Ok(req) = rx.recv() {
                if let UserRequest::Permission {
                    tool,
                    summary,
                    reply,
                    ..
                } = req
                {
                    asked.push(format!("{tool}: {summary}"));
                    let _ = reply.send(answer);
                }
            }
            asked
        }))
    } else {
        agent.ctx.user_io = None;
        None
    };
    let (tx, events) = std::sync::mpsc::channel();
    agent.sink = Some(tx);
    let before = agent.session.transcript.len();
    agent.turn("look at the page").await.unwrap();
    agent.ctx.user_io = None;
    agent.sink = None;
    let result = agent.session.transcript[before..]
        .iter()
        .find(|m| m.role == "tool")
        .cloned()
        .unwrap();
    let asked = asked.map(|h| h.join().unwrap()).unwrap_or_default();
    (asked, result, events.try_iter().collect())
}

/// The page comes back as an image; the browser is asked about once, by
/// its path, and remembered for the project; the row names the address
/// and the size in both screens' words.
#[tokio::test]
async fn the_page_is_an_image_and_the_browser_is_approved_once() {
    let bin = TempDir::new().unwrap();
    let browser = fake_browser(bin.path());
    let (home, cwd, _path, mut agent) = planner(Some(&browser));
    let (asked, result, events) = view(
        &mut agent,
        json!({"url": "/settings", "width": 800, "height": 600}),
        Permission::Allow,
        true,
    )
    .await;
    let real = std::fs::canonicalize(&browser).unwrap();
    assert_eq!(
        asked,
        [format!("view_page: run the browser {}", real.display())]
    );
    assert!(!result.content.starts_with("denied"), "{}", result.content);
    assert_eq!(
        result.content,
        "Screenshot of http://127.0.0.1:47123/settings at 800×600; it follows as an image."
    );
    assert!(
        matches!(&result.parts[..], [crate::media::Part::Image(m)] if m.name == "page 800×600.png")
    );
    assert_eq!(runs(bin.path()), 1);
    // The row: the address it shot and the window, as both screens say it.
    let row = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ToolCall { name, summary, .. } if name == "view_page" => summary.clone(),
            _ => None,
        })
        .unwrap();
    assert_eq!(row, "viewed page http://127.0.0.1:47123/settings 800×600");
    // The image is told to the screens, under the row.
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::Media { id: Some(_), items } if items[0].tag().starts_with("[image: page 800×600.png")
    )));
    // Kept outside the project, for this project and this browser.
    assert!(crate::browser::approved(home.path(), cwd.path(), &real));
    // Asked once: the next look runs without a card.
    let (asked, result, _) = view(&mut agent, json!({}), Permission::Deny, true).await;
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(result.parts.len(), 1, "{}", result.content);
    assert!(result.content.contains(READY), "{}", result.content);
    assert_eq!(runs(bin.path()), 2);
}

/// A no is said, the browser never runs, and the next call asks again.
#[tokio::test]
async fn a_no_runs_nothing_and_is_not_kept() {
    let bin = TempDir::new().unwrap();
    let browser = fake_browser(bin.path());
    let (_home, _cwd, _path, mut agent) = planner(Some(&browser));
    let (asked, result, _) = view(&mut agent, json!({}), Permission::Deny, true).await;
    assert_eq!(asked.len(), 1);
    assert!(
        result.content.starts_with("denied by user: view_page"),
        "{}",
        result.content
    );
    assert!(result.parts.is_empty());
    assert_eq!(runs(bin.path()), 0);
    let (asked, _, _) = view(&mut agent, json!({}), Permission::Deny, true).await;
    assert_eq!(asked.len(), 1, "a no is not remembered as a yes");
}

/// Anything but the product's own address is refused before a browser is
/// looked for or asked about.
#[tokio::test]
async fn an_address_that_is_not_the_products_is_refused() {
    let bin = TempDir::new().unwrap();
    let browser = fake_browser(bin.path());
    let (_home, _cwd, _path, mut agent) = planner(Some(&browser));
    for url in [
        "https://example.com/",
        "http://127.0.0.1:47124/",
        "http://169.254.169.254/latest/meta-data/",
        "file:///etc/passwd",
    ] {
        let (asked, result, _) =
            view(&mut agent, json!({ "url": url }), Permission::Allow, true).await;
        assert!(asked.is_empty(), "{url}: {asked:?}");
        assert!(
            result
                .content
                .starts_with("view_page looks only at the product's own address"),
            "{url}: {}",
            result.content
        );
    }
    assert_eq!(runs(bin.path()), 0);
}

/// With no browser on PATH and none set, the model is told which to
/// install; nothing is asked.
#[tokio::test]
async fn no_browser_says_which_to_install() {
    let (_home, _cwd, _path, mut agent) = planner(None);
    let (asked, result, _) = view(&mut agent, json!({}), Permission::Allow, true).await;
    assert!(asked.is_empty());
    assert_eq!(result.content, crate::browser::no_browser());
    assert!(result.content.contains("install Chromium"));
}

/// The plan mode's tool (D6, unruled): the build mode is refused, in the
/// web tools' words, and offered the same list of tools.
#[tokio::test]
async fn view_page_is_the_plan_modes() {
    let bin = TempDir::new().unwrap();
    let browser = fake_browser(bin.path());
    let (_home, _cwd, _path, mut agent) = planner(Some(&browser));
    agent.put_on(Role::Build).unwrap();
    let (asked, result, _) = view(&mut agent, json!({}), Permission::Allow, true).await;
    assert!(asked.is_empty());
    assert_eq!(result.content, crate::tools::view_page_refused(Role::Build));
    assert_eq!(runs(bin.path()), 0);
    // In every mode's list, as web_fetch is.
    for role in [Role::Plan, Role::Build] {
        let tools = crate::tools::tools_for(role);
        assert!(tools.contains(&"view_page") && tools.contains(&"web_fetch"));
    }
}

/// Headless, nobody approves the browser: refused, unless a flag says yes
/// for this once, which is not kept.
#[tokio::test]
async fn headless_runs_only_on_a_flag_and_keeps_nothing() {
    let bin = TempDir::new().unwrap();
    let browser = fake_browser(bin.path());
    let (home, cwd, _path, mut agent) = planner(Some(&browser));
    agent.ctx.always_approve = false;
    let (_, result, _) = view(&mut agent, json!({}), Permission::Allow, false).await;
    assert!(
        result
            .content
            .starts_with("nobody can approve the browser here"),
        "{}",
        result.content
    );
    assert_eq!(runs(bin.path()), 0);
    agent.ctx.always_approve = true;
    let (_, result, _) = view(&mut agent, json!({}), Permission::Allow, false).await;
    assert_eq!(result.parts.len(), 1, "{}", result.content);
    let real = std::fs::canonicalize(&browser).unwrap();
    assert!(!crate::browser::approved(home.path(), cwd.path(), &real));
}

/// A run file the user has not approved as it stands gives no address.
#[tokio::test]
async fn an_unapproved_run_file_gives_no_address() {
    let bin = TempDir::new().unwrap();
    let browser = fake_browser(bin.path());
    let (_home, cwd, _path, mut agent) = planner(Some(&browser));
    std::fs::write(
        cwd.path().join(crate::run::FILE),
        "ready = \"http://127.0.0.1:47123/\"\nstart = \"make up\"\n",
    )
    .unwrap();
    let (asked, result, _) = view(&mut agent, json!({}), Permission::Allow, true).await;
    assert!(asked.is_empty());
    assert!(
        result.content.contains("not as the user last approved it"),
        "{}",
        result.content
    );
    assert_eq!(runs(bin.path()), 0);
}

/// A model that can't see images gets a line in the screenshot's place.
#[tokio::test]
async fn a_model_without_vision_gets_a_line() {
    let bin = TempDir::new().unwrap();
    let browser = fake_browser(bin.path());
    let (home, _cwd, _path, mut agent) = planner(Some(&browser));
    crate::browser::approve(
        home.path(),
        &agent.root(),
        &std::fs::canonicalize(&browser).unwrap(),
    )
    .unwrap();
    crate::llm::model_cache::save(
        home.path(),
        "spacexsi",
        &[crate::llm::ModelInfo {
            images: Some(false),
            ..crate::llm::ModelInfo::named("grok-4.6", None)
        }],
    );
    let provider = Arc::new(PartsSeen {
        inner: ReplayProvider::scripted(vec![call("view_page", json!({})), say("seen")]),
        takes: crate::media::Takes::CHAT,
        seen: Mutex::new(Vec::new()),
    });
    agent.provider = provider.clone();
    agent.turn("look").await.unwrap();
    let seen = provider.seen.lock().unwrap();
    let result = seen[1].last().unwrap();
    assert!(result.parts.is_empty());
    assert!(
        result
            .content
            .ends_with("[image omitted: page 1280×800.png, 1 KB]"),
        "{}",
        result.content
    );
}
