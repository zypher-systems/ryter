//! 0.80.0's output redaction in the agent loop: a tool's result has its
//! secret values masked before the transcript, the event log, a spill file
//! or the model sees it, the row says how many, and a placeholder written
//! back through an edit is the real value in the file.
use super::*;

const KEY: &str = "sk-proj-abc123DEF456ghi789JKL";
const PASSWORD: &str = "pg-Pa55word-x9";

/// A build agent whose project has a `.env` and a script that prints it
/// (the shape of `python3 -c 'print(open(".env").read())'`, with only the
/// shell), masking `on`, run on `turns`.
fn masking(on: bool, turns: Vec<Vec<StreamDelta>>) -> (TempDir, TempDir, Agent) {
    let (home, cwd, mut agent) = setup(ReplayProvider::scripted(turns));
    agent.role = Role::Build;
    agent.ctx.role = Role::Build;
    agent.ctx.always_approve = true;
    std::fs::write(
        cwd.path().join(".env"),
        format!(
            "OPENAI_API_KEY={KEY}\nDB_PASSWORD=\"{PASSWORD}\"\nPORT=3000\nNODE_ENV=development\n"
        ),
    )
    .unwrap();
    std::fs::write(cwd.path().join("show.sh"), "cat .env\n").unwrap();
    // The project's `.env` files, and no environment: what this machine's
    // own variables hold is not the test's.
    let mut r = crate::redact::Redactor::new(on);
    r.learn_dotenv_files(cwd.path());
    agent.ctx.redact = crate::redact::Redact::new(r);
    (home, cwd, agent)
}

fn events_log(agent: &Agent) -> String {
    std::fs::read_to_string(agent.session.dir.join(crate::session::EVENTS_FILE)).unwrap()
}

fn transcript(agent: &Agent) -> String {
    agent
        .session
        .transcript
        .iter()
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The acceptance check: a command that prints the project's `.env` shows
/// masked values on its row, in the transcript the model is sent and in
/// `events.jsonl`; the row says how many; what is not a secret is left.
#[tokio::test]
async fn a_printed_env_file_is_masked_everywhere_it_goes() {
    let (_home, _cwd, mut agent) = masking(
        true,
        vec![
            call("bash", serde_json::json!({"command": "sh show.sh"})),
            say("done"),
        ],
    );
    let (tx, rx) = std::sync::mpsc::channel();
    agent.sink = Some(tx);
    agent.turn("show me the env").await.unwrap();
    let events: Vec<AgentEvent> = rx.try_iter().collect();
    let output = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ToolResult { output, .. } => Some(output.clone()),
            _ => None,
        })
        .unwrap();
    assert!(
        !output.contains(KEY) && !output.contains(PASSWORD),
        "{output}"
    );
    assert!(
        output.contains("OPENAI_API_KEY=«secret:OPENAI_API_KEY»"),
        "{output}"
    );
    assert!(
        output.contains("DB_PASSWORD=\"«secret:DB_PASSWORD»\""),
        "{output}"
    );
    assert!(output.contains("PORT=3000") && output.contains("NODE_ENV=development"));
    // The model is told once what a placeholder is.
    assert!(output.contains("[Ryter] Secret values in this result are masked"));
    // Said just before the result, on its row.
    let at = |f: &dyn Fn(&AgentEvent) -> bool| events.iter().position(f).unwrap();
    let masked = at(&|e| matches!(e, AgentEvent::ToolMasked { values: 2, .. }));
    assert_eq!(
        masked + 1,
        at(&|e| matches!(e, AgentEvent::ToolResult { .. }))
    );
    let t = transcript(&agent);
    assert!(!t.contains(KEY) && !t.contains(PASSWORD), "{t}");
    assert!(t.contains("«secret:OPENAI_API_KEY»"));
    let log = events_log(&agent);
    assert!(!log.contains(KEY) && !log.contains(PASSWORD), "{log}");
    assert!(log.contains("\"tool_masked\""), "{log}");
}

/// Off, nothing is masked, and nothing says so.
#[tokio::test]
async fn off_nothing_is_masked() {
    let (_home, _cwd, mut agent) = masking(
        false,
        vec![
            call("bash", serde_json::json!({"command": "sh show.sh"})),
            say("done"),
        ],
    );
    let (tx, rx) = std::sync::mpsc::channel();
    agent.sink = Some(tx);
    agent.turn("show me the env").await.unwrap();
    assert!(transcript(&agent).contains(KEY));
    assert!(events_log(&agent).contains(KEY));
    assert!(
        rx.try_iter()
            .all(|e| !matches!(e, AgentEvent::ToolMasked { .. }))
    );
}

/// A file read with its secret masked, then edited through the
/// placeholder, keeps the real value; the edit's diff on the row and in
/// the log is masked too.
#[tokio::test]
async fn a_file_edited_through_a_placeholder_keeps_its_real_value() {
    let edit = serde_json::json!({
        "path": "settings.py",
        "old_string": "API_KEY = \"«secret:OPENAI_API_KEY»\"\n",
        "new_string": "API_KEY = \"«secret:OPENAI_API_KEY»\"\nDEBUG = True\n",
    });
    let (_home, cwd, mut agent) = masking(
        true,
        vec![
            call("read_file", serde_json::json!({"path": "settings.py"})),
            call("search_replace", edit),
            say("done"),
        ],
    );
    let file = cwd.path().join("settings.py");
    std::fs::write(&file, format!("API_KEY = \"{KEY}\"\n")).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    agent.sink = Some(tx);
    agent.turn("turn debug on").await.unwrap();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("API_KEY = \"{KEY}\"\nDEBUG = True\n")
    );
    let events: Vec<AgentEvent> = rx.try_iter().collect();
    let diff = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ToolResult { diff: Some(d), .. } => Some(d.clone()),
            _ => None,
        })
        .expect("the edit's diff");
    let lines: String = diff
        .hunks
        .iter()
        .flat_map(|h| h.lines.iter().map(|l| l.text.clone()))
        .collect();
    assert!(!lines.contains(KEY), "{lines}");
    assert!(lines.contains("«secret:OPENAI_API_KEY»"), "{lines}");
    assert!(!events_log(&agent).contains(KEY));
    assert!(!transcript(&agent).contains(KEY));
}

/// `write` puts a placeholder back too; one the file holds as text is
/// left as text.
#[tokio::test]
async fn a_write_puts_the_value_back_and_leaves_a_placeholder_that_is_text() {
    let content = "token: «secret:OPENAI_API_KEY»\ndocs: «secret:EXAMPLE»\n";
    let (_home, cwd, mut agent) = masking(true, vec![write("app.yml", content), say("done")]);
    agent.turn("write the config").await.unwrap();
    assert_eq!(
        std::fs::read_to_string(cwd.path().join("app.yml")).unwrap(),
        format!("token: {KEY}\ndocs: «secret:EXAMPLE»\n")
    );
}

/// A placeholder is not put back in a command: one that holds one is not
/// run, and the model is told what to do instead.
#[tokio::test]
async fn a_command_holding_a_placeholder_is_not_run() {
    let (_home, cwd, mut agent) = masking(
        true,
        vec![
            call(
                "bash",
                serde_json::json!({"command": "echo «secret:OPENAI_API_KEY» > out.txt"}),
            ),
            say("done"),
        ],
    );
    agent.turn("save the key").await.unwrap();
    assert!(!cwd.path().join("out.txt").exists());
    let t = transcript(&agent);
    assert!(
        t.contains("bash not run: it holds «secret:OPENAI_API_KEY»"),
        "{t}"
    );
}

/// A result too long for the model is saved whole to the session's `out/`
/// folder: masked there too.
#[tokio::test]
async fn a_spill_file_is_masked() {
    let (_home, cwd, mut agent) = masking(
        true,
        vec![
            call("bash", serde_json::json!({"command": "sh long.sh"})),
            say("done"),
        ],
    );
    std::fs::write(
        cwd.path().join("long.sh"),
        "cat .env\ni=0\nwhile [ $i -lt 3000 ]; do echo \"line $i of padding\"; i=$((i+1)); done\ncat .env\n",
    )
    .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    agent.sink = Some(tx);
    agent.turn("run it").await.unwrap();
    let path = rx
        .try_iter()
        .find_map(|e| match e {
            AgentEvent::ToolOutputSaved { path, .. } => Some(path),
            _ => None,
        })
        .expect("the whole output saved");
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(saved.contains("line 2999 of padding"));
    assert!(!saved.contains(KEY) && !saved.contains(PASSWORD));
    assert!(saved.contains("«secret:OPENAI_API_KEY»"));
}

/// The newest lines of a running command reach the screen masked.
#[tokio::test]
async fn the_live_tail_is_masked() {
    let (_home, _cwd, mut agent) = masking(true, vec![say("done")]);
    let (tx, rx) = std::sync::mpsc::channel();
    agent.sink = Some(tx);
    agent.listen_for_live("c1", "bash");
    let live = agent.ctx.live.clone().expect("listening");
    (live.0)(&[format!("key {KEY}"), "building".into()]);
    let tail = rx
        .try_iter()
        .find_map(|e| match e {
            AgentEvent::ToolLive { tail, .. } => Some(tail),
            _ => None,
        })
        .unwrap();
    assert_eq!(tail, vec!["key «secret:OPENAI_API_KEY»", "building"]);
}

/// Turned off mid-session, results are not masked from the next call; a
/// placeholder already in the conversation still writes back.
#[tokio::test]
async fn turning_it_off_keeps_what_was_masked_writable() {
    let (_home, cwd, mut agent) = masking(true, vec![say("done")]);
    agent.set_redact(false);
    assert!(!agent.ctx.redact.is_on());
    std::fs::write(cwd.path().join("a.txt"), "x\n").unwrap();
    seen(&agent, "a.txt");
    let out = crate::tools::gated_execute(
        "write",
        &serde_json::json!({"path": "a.txt", "content": "k=«secret:DB_PASSWORD»\n"}),
        &agent.ctx,
    )
    .unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(
        std::fs::read_to_string(cwd.path().join("a.txt")).unwrap(),
        format!("k={PASSWORD}\n")
    );
}
