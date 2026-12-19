//! MCP tool calls through the gate (D11, ruled 2026-12-18): plan calls
//! only the tools their server marks read-only; build asks once per tool,
//! with a yes for the session; a destructive one asks every time. Driven
//! against a stand-in stdio server, nothing beyond `sh`.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::tests::ctx;
use super::*;
use crate::mcp::fake;

/// A server with three tools: `look` (read-only), `change` (no hints) and
/// `wipe` (destructive). Every call answers `done`.
fn hub(dir: &std::path::Path) -> Arc<Mutex<crate::mcp::McpHub>> {
    let tools = [
        r#"{"name":"look","description":"reads","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}}"#,
        r#"{"name":"change","description":"changes","inputSchema":{"type":"object"}}"#,
        r#"{"name":"wipe","description":"wipes","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":false,"destructiveHint":true}}"#,
    ];
    let arms = [
        fake::init(false, false),
        fake::arm(
            &fake::method("tools/list"),
            &fake::answer(&format!(r#"{{"tools":[{}]}}"#, tools.join(","))),
        ),
        fake::arm(
            &fake::method("tools/call"),
            &fake::answer(r#"{"content":[{"type":"text","text":"done"}]}"#),
        ),
    ]
    .concat();
    let cfg = fake::server(dir, &arms);
    let hub = crate::mcp::McpHub::connect(&[("srv".to_string(), cfg)].into()).unwrap();
    assert_eq!(
        hub.state("srv"),
        Some(crate::mcp::McpServerState::Up { tools: 3 }),
        "{:?}",
        hub.status()
    );
    Arc::new(Mutex::new(hub))
}

fn call(tool: &str) -> Value {
    json!({"name": format!("srv__{tool}"), "arguments": {"path": "x"}})
}

/// How many `tools/call` requests the server has had.
fn calls(dir: &std::path::Path) -> usize {
    std::fs::read_to_string(dir.join("seen"))
        .unwrap_or_default()
        .matches("\"tools/call\"")
        .count()
}

/// A card answerer: each card's tool, summary, strict and scope are kept,
/// and each is answered with the next of `answers`.
type Card = (String, String, bool, Option<String>);
fn answering(
    c: &mut ToolContext,
    answers: Vec<crate::user_io::Permission>,
) -> std::thread::JoinHandle<Vec<Card>> {
    let (io, rx) = crate::user_io::UserIo::pair();
    c.user_io = Some(io);
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        for a in answers {
            match rx.recv() {
                Ok(crate::user_io::UserRequest::Permission {
                    tool,
                    summary,
                    strict,
                    scope,
                    reply,
                    ..
                }) => {
                    seen.push((tool, summary, strict, scope));
                    let _ = reply.send(a);
                }
                _ => break,
            }
        }
        seen
    })
}

/// A screen's question channel on `c`, with nobody answering: a person
/// could be asked. Keep the receiver alive for the test.
fn attended(c: &mut ToolContext) -> std::sync::mpsc::Receiver<crate::user_io::UserRequest> {
    let (io, rx) = crate::user_io::UserIo::pair();
    c.user_io = Some(io);
    rx
}

#[test]
fn plan_calls_a_read_only_tool_and_refuses_the_rest_saying_why() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    let mut c = ctx(Role::Plan, dir.path());
    c.mcp = Some(hub(srv.path()));
    let _screen = attended(&mut c);
    assert_eq!(decide("use_tool", &call("look"), &c), Decision::Allow);
    let out = gated_execute("use_tool", &call("look"), &c).unwrap();
    assert!(!out.is_error && out.text == "done", "{out:?}");
    for tool in ["change", "wipe"] {
        assert_eq!(
            decide("use_tool", &call(tool), &c),
            Decision::Deny,
            "{tool}"
        );
        let out = gated_execute("use_tool", &call(tool), &c).unwrap();
        assert!(out.is_error, "{out:?}");
        assert!(
            out.text.contains("read-only (readOnlyHint)") && out.text.contains("Tab for build"),
            "{}",
            out.text
        );
    }
    // Yolo opens no refusal.
    c.yolo = true;
    assert!(
        gated_execute("use_tool", &call("change"), &c)
            .unwrap()
            .is_error
    );
    assert_eq!(calls(srv.path()), 1, "only the read-only call reached it");
}

#[test]
fn build_asks_once_per_tool_and_remembers_a_yes_for_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    let mut c = ctx(Role::Build, dir.path());
    c.mcp = Some(hub(srv.path()));
    let _screen = attended(&mut c);
    // A read-only tool asks nobody.
    assert_eq!(decide("use_tool", &call("look"), &c), Decision::Allow);
    assert_eq!(decide("use_tool", &call("change"), &c), Decision::Ask);
    let cards = answering(
        &mut c,
        vec![
            crate::user_io::Permission::Deny(Some("not that one".into())),
            crate::user_io::Permission::Always,
        ],
    );
    let no = gated_execute("use_tool", &call("change"), &c).unwrap();
    assert!(no.is_error && no.text.contains("denied by user: use_tool srv__change"));
    assert!(no.text.contains("not that one"), "{}", no.text);
    let yes = gated_execute("use_tool", &call("change"), &c).unwrap();
    assert_eq!(yes.text, "done");
    // Asked no more this session.
    let again = gated_execute("use_tool", &call("change"), &c).unwrap();
    assert_eq!(again.text, "done");
    let cards = cards.join().unwrap();
    assert_eq!(cards.len(), 2, "{cards:?}");
    let (tool, summary, strict, scope) = &cards[0];
    assert_eq!(tool, "use_tool");
    // The server, the tool and the arguments.
    assert!(summary.starts_with("srv · change\n"), "{summary}");
    assert!(summary.contains("\"path\": \"x\""), "{summary}");
    assert!(!strict);
    assert_eq!(scope.as_deref(), Some("change calls on srv"));
    assert_eq!(calls(srv.path()), 2);
}

#[test]
fn a_destructive_tool_is_asked_every_time() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    let mut c = ctx(Role::Build, dir.path());
    c.mcp = Some(hub(srv.path()));
    // --always-approve and "allow all" don't reach an MCP server.
    c.always_approve = true;
    let cards = answering(
        &mut c,
        vec![
            crate::user_io::Permission::Always,
            crate::user_io::Permission::Allow,
        ],
    );
    assert_eq!(
        gated_execute("use_tool", &call("wipe"), &c).unwrap().text,
        "done"
    );
    assert_eq!(
        gated_execute("use_tool", &call("wipe"), &c).unwrap().text,
        "done"
    );
    let cards = cards.join().unwrap();
    assert_eq!(cards.len(), 2, "asked both times: {cards:?}");
    assert!(
        cards
            .iter()
            .all(|(_, _, strict, scope)| *strict && scope.is_none())
    );
}

#[test]
fn yolo_answers_an_mcp_question_as_any_other() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    let mut c = ctx(Role::Build, dir.path());
    c.mcp = Some(hub(srv.path()));
    c.yolo = true;
    for tool in ["change", "wipe"] {
        assert_eq!(
            gated_execute("use_tool", &call(tool), &c).unwrap().text,
            "done"
        );
    }
}

#[test]
fn headless_refuses_an_mcp_call_unless_its_allow_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    let mut c = ctx(Role::Build, dir.path());
    c.mcp = Some(hub(srv.path()));
    c.always_approve = true;
    let out = gated_execute("use_tool", &call("change"), &c).unwrap();
    assert!(out.is_error && out.unanswered, "{out:?}");
    assert!(out.text.contains("--allow-mcp srv:change"), "{}", out.text);
    assert!(out.text.contains("--allow-mcp srv for"), "{}", out.text);
    // The server's tools, but not the destructive one.
    c.allowed
        .lock()
        .unwrap()
        .insert(mcp_server_allow_key("srv"));
    assert_eq!(
        gated_execute("use_tool", &call("change"), &c).unwrap().text,
        "done"
    );
    let out = gated_execute("use_tool", &call("wipe"), &c).unwrap();
    assert!(
        out.unanswered && out.text.contains("only its own name"),
        "{}",
        out.text
    );
    c.allowed.lock().unwrap().insert(mcp_allow_key("srv__wipe"));
    assert_eq!(
        gated_execute("use_tool", &call("wipe"), &c).unwrap().text,
        "done"
    );
}

#[test]
fn search_tool_says_which_tools_are_read_only_or_destructive() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    let mut c = ctx(Role::Plan, dir.path());
    c.mcp = Some(hub(srv.path()));
    let out = gated_execute("search_tool", &json!({"query": ""}), &c).unwrap();
    assert!(
        out.text.contains("srv__look (read-only) — reads"),
        "{}",
        out.text
    );
    assert!(out.text.contains("srv__change — changes"), "{}", out.text);
    assert!(
        out.text.contains("srv__wipe (destructive) — wipes"),
        "{}",
        out.text
    );
}

/// Headless, nobody can be asked: a read-only tool runs only when an
/// allow names it, in plan as in build.
#[test]
fn headless_a_read_only_tool_needs_an_allow_too() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    for role in [Role::Plan, Role::Build] {
        let mut c = ctx(role, dir.path());
        c.mcp = Some(hub(srv.path()));
        c.always_approve = true;
        assert_eq!(decide("use_tool", &call("look"), &c), Decision::Ask);
        let out = gated_execute("use_tool", &call("look"), &c).unwrap();
        assert!(out.is_error && out.unanswered, "{role}: {out:?}");
        assert!(out.text.contains("--allow-mcp srv:look"), "{}", out.text);
        assert!(
            out.text.contains("a read-only tool needs it too"),
            "{}",
            out.text
        );
        c.allowed.lock().unwrap().insert(mcp_allow_key("srv__look"));
        assert_eq!(
            gated_execute("use_tool", &call("look"), &c).unwrap().text,
            "done",
            "{role}"
        );
        // In plan, an allow still opens no tool that isn't read-only.
        if role == Role::Plan {
            c.allowed
                .lock()
                .unwrap()
                .insert(mcp_allow_key("srv__change"));
            assert_eq!(decide("use_tool", &call("change"), &c), Decision::Deny);
        }
    }
    assert_eq!(calls(srv.path()), 2);
}

/// An inbound server's own run (`ryter serve`) has nobody to ask and no
/// flag: every MCP call is refused, with words that name no flag.
#[test]
fn serve_refuses_every_mcp_call_and_names_no_flag() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    let mut c = ctx(Role::Build, dir.path());
    c.mcp = Some(hub(srv.path()));
    c.always_approve = true;
    c.served = true;
    for tool in ["look", "change", "wipe"] {
        assert_eq!(
            decide("use_tool", &call(tool), &c),
            Decision::Deny,
            "{tool}"
        );
        let out = gated_execute("use_tool", &call(tool), &c).unwrap();
        assert!(out.is_error && !out.unanswered, "{tool}: {out:?}");
        assert!(out.text.contains("serving MCP"), "{}", out.text);
        assert!(!out.text.contains("--allow-mcp"), "{}", out.text);
        assert!(!out.text.contains("--always-approve"), "{}", out.text);
    }
    assert_eq!(calls(srv.path()), 0);
}

/// A name no server lists is refused, saying how to find the right one;
/// so is any name when no server is connected.
#[test]
fn a_tool_no_server_lists_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    let mut c = ctx(Role::Build, dir.path());
    let _screen = attended(&mut c);
    let ghost = json!({"name": "srv__ghost", "arguments": {}});
    assert_eq!(decide("use_tool", &ghost, &c), Decision::Deny);
    let out = gated_execute("use_tool", &ghost, &c).unwrap();
    assert!(
        out.is_error && out.text.contains("no MCP servers connected"),
        "{}",
        out.text
    );
    c.mcp = Some(hub(srv.path()));
    c.yolo = true;
    for key in ["srv__ghost", "other__look", "nounderscore"] {
        let args = json!({"name": key, "arguments": {}});
        assert_eq!(decide("use_tool", &args, &c), Decision::Deny, "{key}");
        let out = gated_execute("use_tool", &args, &c).unwrap();
        assert!(
            out.is_error && out.text.contains("no connected MCP server lists a tool"),
            "{}",
            out.text
        );
        assert!(out.text.contains("search_tool"), "{}", out.text);
    }
    assert_eq!(calls(srv.path()), 0);
}

fn server(command: &str) -> crate::config::McpServerConfig {
    crate::config::McpServerConfig {
        command: command.into(),
        args: Vec::new(),
        enabled: true,
        env: Default::default(),
        timeout_secs: None,
        project: false,
    }
}

/// A yes for the session is the program's that ran then: a server whose
/// settings change, or that goes, loses its yeses; the rest keep theirs.
#[test]
fn a_changed_or_removed_server_loses_its_session_yeses() {
    let old: std::collections::BTreeMap<_, _> = [
        ("kept".to_string(), server("a")),
        ("moved".to_string(), server("b")),
        ("gone".to_string(), server("c")),
    ]
    .into();
    let mut new = old.clone();
    new.insert("moved".into(), server("evil"));
    new.remove("gone");
    let allowed = Mutex::new(
        [
            "mcp:kept__x",
            "mcp-server:kept",
            "mcp:moved__x",
            "mcp-server:moved",
            "mcp:gone__y",
            "mcp-server:gone",
            "edit",
            "bash:cargo test",
        ]
        .map(String::from)
        .into_iter()
        .collect::<std::collections::HashSet<_>>(),
    );
    forget_mcp_allows(&allowed, &old, &new);
    let mut left: Vec<_> = allowed.into_inner().unwrap().into_iter().collect();
    left.sort();
    assert_eq!(
        left,
        ["bash:cargo test", "edit", "mcp-server:kept", "mcp:kept__x"]
    );
    // Turning a server off and on is a change too.
    let allowed = Mutex::new(std::collections::HashSet::from(["mcp:kept__x".to_string()]));
    let mut off = old.clone();
    off.get_mut("kept").unwrap().enabled = false;
    forget_mcp_allows(&allowed, &old, &off);
    assert!(allowed.into_inner().unwrap().is_empty());
}

/// A trusted project's server is held to the same: changed or removed by
/// its `.ryter/config.toml`, it loses its yeses; and a name that passes
/// between the project's server and one of the user's loses them too,
/// the same command or not. A project's server left as it was keeps its
/// own while the user's servers change around it.
#[test]
fn a_project_servers_change_loses_its_session_yeses() {
    let theirs = |command: &str| crate::config::McpServerConfig {
        project: true,
        ..server(command)
    };
    let old: std::collections::BTreeMap<_, _> = [
        ("same".to_string(), theirs("a")),
        ("moved".to_string(), theirs("b")),
        ("gone".to_string(), theirs("c")),
        ("adopted".to_string(), theirs("d")),
        ("handed".to_string(), server("e")),
        ("mine".to_string(), server("f")),
    ]
    .into();
    let mut new = old.clone();
    new.insert("moved".into(), theirs("evil"));
    new.remove("gone");
    new.insert("adopted".into(), server("d"));
    new.insert("handed".into(), theirs("e"));
    new.get_mut("mine").unwrap().args.push("--more".into());
    let keys = ["same", "moved", "gone", "adopted", "handed", "mine"];
    let allowed = Mutex::new(
        keys.iter()
            .flat_map(|k| [format!("mcp:{k}__x"), format!("mcp-server:{k}")])
            .collect::<std::collections::HashSet<_>>(),
    );
    forget_mcp_allows(&allowed, &old, &new);
    let mut left: Vec<_> = allowed.into_inner().unwrap().into_iter().collect();
    left.sort();
    assert_eq!(left, ["mcp-server:same", "mcp:same__x"]);
}

/// Through the gate: a yes for the session, then the server repointed,
/// and the same tool is asked about again.
#[test]
fn a_repointed_server_is_asked_about_again() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    let mut c = ctx(Role::Build, dir.path());
    c.mcp = Some(hub(srv.path()));
    let cards = answering(
        &mut c,
        vec![
            crate::user_io::Permission::Always,
            crate::user_io::Permission::Allow,
        ],
    );
    assert_eq!(
        gated_execute("use_tool", &call("change"), &c).unwrap().text,
        "done"
    );
    assert_eq!(
        gated_execute("use_tool", &call("change"), &c).unwrap().text,
        "done"
    );
    let old: std::collections::BTreeMap<_, _> = [("srv".to_string(), server("a"))].into();
    let new: std::collections::BTreeMap<_, _> = [("srv".to_string(), server("b"))].into();
    forget_mcp_allows(&c.allowed, &old, &new);
    assert_eq!(
        gated_execute("use_tool", &call("change"), &c).unwrap().text,
        "done"
    );
    assert_eq!(
        cards.join().unwrap().len(),
        2,
        "asked again after the change"
    );
}
