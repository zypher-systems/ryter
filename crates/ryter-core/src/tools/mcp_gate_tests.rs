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

#[test]
fn plan_calls_a_read_only_tool_and_refuses_the_rest_saying_why() {
    let dir = tempfile::tempdir().unwrap();
    let srv = tempfile::tempdir().unwrap();
    let mut c = ctx(Role::Plan, dir.path());
    c.mcp = Some(hub(srv.path()));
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
