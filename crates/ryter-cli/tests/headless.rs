//! `ryter -p` for scripts (0.74.0): its exit codes, the closing `result`
//! record of `--json` and the `schema` on every line, the prompt from stdin
//! or a file with piped input beside it, `--resume`, `--deny` and
//! `--output-schema`. Driven through the binary with a Ryter home of its own
//! and a scripted stand-in model server on this machine: no real provider,
//! nothing of the user's `~/.ryter`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// One reply of the scripted model.
#[derive(Clone)]
enum Reply {
    /// Text, then a normal stop.
    Text(&'static str),
    /// One tool call.
    Call(&'static str, serde_json::Value),
    /// Text cut off at the output limit.
    CutOff,
    /// Nothing for this long, then text: the turn is still waiting.
    Stall(Duration),
    /// A refusal from the server (400).
    Fail,
}

/// A model server speaking the OpenAI chat API. Each chat request's body is
/// kept and answered with the script's next reply; past its end, the last
/// one again.
fn stand_in(script: Vec<Reply>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(sock) = sock else { return };
            let mut reader = BufReader::new(sock.try_clone().unwrap());
            let mut head = String::new();
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap_or(0);
                }
                let end = line == "\r\n";
                head.push_str(&line);
                if end {
                    break;
                }
            }
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);
            let mut sock = sock;
            if !head.contains("/chat/completions") {
                let body = "{\"data\":[]}";
                let _ = write!(
                    sock,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                continue;
            }
            let n = {
                let mut l = log.lock().unwrap();
                l.push(String::from_utf8_lossy(&body).into_owned());
                l.len()
            };
            let reply = script[(n - 1).min(script.len() - 1)].clone();
            // Answered on its own thread, so a stall holds up nothing else.
            std::thread::spawn(move || {
                let chunk = |delta: &str, finish: &str| {
                    format!(
                        "data: {{\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{delta},\"finish_reason\":{finish}}}]}}\n\n"
                    )
                };
                let text = |t: &str| serde_json::json!({ "content": t }).to_string();
                if let Reply::Fail = reply {
                    let body = "{\"error\":{\"message\":\"no such model\"}}";
                    let _ = write!(
                        sock,
                        "HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    return;
                }
                let sse = match reply {
                    Reply::Fail => unreachable!(),
                    Reply::Text(t) => {
                        format!("{}{}", chunk(&text(t), "null"), chunk("{}", "\"stop\""))
                    }
                    Reply::CutOff => format!(
                        "{}{}",
                        chunk(&text("half an ans"), "null"),
                        chunk("{}", "\"length\"")
                    ),
                    Reply::Stall(d) => {
                        std::thread::sleep(d);
                        format!(
                            "{}{}",
                            chunk(&text("late"), "null"),
                            chunk("{}", "\"stop\"")
                        )
                    }
                    Reply::Call(name, args) => {
                        let delta = serde_json::json!({"tool_calls": [{
                            "index": 0,
                            "id": format!("call_{n}"),
                            "type": "function",
                            "function": {"name": name, "arguments": args.to_string()}
                        }]});
                        format!(
                            "{}{}",
                            chunk(&delta.to_string(), "null"),
                            chunk("{}", "\"tool_calls\"")
                        )
                    }
                };
                let _ = write!(
                    sock,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{sse}data: [DONE]\n\n"
                );
            });
        }
    });
    (base, seen)
}

/// A user folder with a Ryter home pointing at `base`, and a project.
struct Place {
    user: tempfile::TempDir,
    project: tempfile::TempDir,
}

impl Place {
    fn new(base: &str) -> Self {
        let user = tempfile::tempdir().unwrap();
        let home = user.path().join("ryter-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("config.toml"),
            format!(
                "schema = 1\ndefault_connection = \"box\"\n\n[connections.box]\nkind = \"local\"\n\
                 base_url = \"{base}\"\napi_backend = \"chat_completions\"\nenv_key = \"RYTER_STAND_IN_KEY\"\n\
                 default_model = \"stand-in\"\n"
            ),
        )
        .unwrap();
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("a.txt"), "hello\n").unwrap();
        Self { user, project }
    }

    fn home(&self) -> PathBuf {
        self.user.path().join("ryter-home")
    }

    fn command(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ryter"));
        cmd.args(args)
            .args(["--connection", "box", "-m", "stand-in", "--no-remember"])
            .current_dir(cwd)
            .env("RYTER_HOME", self.home())
            .env("HOME", self.user.path())
            .env("XDG_CONFIG_HOME", self.user.path().join(".config"))
            .env("XDG_DATA_HOME", self.user.path().join(".local/share"))
            .env("RYTER_STAND_IN_KEY", "stand-in")
            .env_remove("RYTER_SANDBOX");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(self.project.path(), args)
            .output()
            .expect("run ryter")
    }

    /// With `input` piped into stdin.
    fn run_piped(&self, args: &[&str], input: &str) -> Output {
        let mut child = self
            .command(self.project.path(), args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

/// Every `--json` line, each checked for its schema, and the last one, the
/// `result` record's body.
fn lines(out: &Output) -> (Vec<serde_json::Value>, serde_json::Value) {
    let text = String::from_utf8_lossy(&out.stdout);
    let all: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect();
    for v in &all {
        assert_eq!(v["schema"], 1, "{v}");
    }
    let last = all.last().expect("a line").clone();
    assert_eq!(last["kind"], "result", "{last}");
    (all, last["result"].clone())
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

const DIFF: &str = "diff --git a/a.txt b/a.txt\n-hello\n+hello, world\n";

#[test]
fn a_piped_prompt_completes_with_a_result_record() {
    let (base, seen) = stand_in(vec![Reply::Text("looks fine")]);
    let place = Place::new(&base);
    // git diff | ryter -p - --json --mode plan
    let out = place.run_piped(&["-p", "-", "--json", "--mode", "plan"], DIFF);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(code(&out), 0, "{err}");
    let (all, result) = lines(&out);
    assert!(all.iter().any(|v| v["kind"] == "turn_started"));
    assert_eq!(result["reason"], "completed");
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["text"], "looks fine");
    assert!(result["session"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(result["files_changed"], serde_json::json!([]));
    assert_eq!(result["check"], serde_json::Value::Null);
    assert!(result["spend"].is_object());
    {
        let sent = seen.lock().unwrap();
        assert!(sent[0].contains("+hello, world"), "{}", sent[0]);
        assert!(!sent[0].contains("[Piped input"), "the prompt is the input");
    }

    // A prompt given, and the diff piped beside it as context.
    let out = place.run_piped(&["-p", "review this", "--json"], DIFF);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    let sent = seen.lock().unwrap();
    let body = sent.last().unwrap();
    assert!(body.contains("review this"), "{body}");
    assert!(body.contains("[Piped input"), "{body}");
    assert!(body.contains("+hello, world"), "{body}");
}

/// `ryter` with a pipe for stdin that the caller keeps open: `input` is
/// written and the pipe is held until the run ends, as
/// `subprocess.Popen(…, stdin=PIPE)` does when nobody closes it.
fn run_with_open_pipe(place: &Place, args: &[&str], input: &str) -> (Output, Duration) {
    let mut child = place
        .command(place.project.path(), args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut held = child.stdin.take().unwrap();
    held.write_all(input.as_bytes()).unwrap();
    held.flush().unwrap();
    let t0 = std::time::Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let out = rx
        .recv_timeout(Duration::from_secs(60))
        .expect("ryter waited on the open pipe")
        .unwrap();
    drop(held);
    (out, t0.elapsed())
}

#[test]
fn a_pipe_the_caller_keeps_open_is_not_waited_on_forever() {
    let (base, seen) = stand_in(vec![Reply::Text("ok")]);
    let place = Place::new(&base);
    // `--no-stdin`: not read at all, so no wait.
    let (out, took) = run_with_open_pipe(&place, &["-p", "fix it", "--no-stdin"], "");
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(took < Duration::from_secs(8), "{took:?}");
    assert!(!seen.lock().unwrap()[0].contains("[Piped input"));
    // Without it, what came before the pipe went quiet goes with the
    // prompt, and the run says why it went on.
    let (out, took) = run_with_open_pipe(&place, &["-p", "review this"], DIFF);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(code(&out), 0, "{err}");
    assert!(took < Duration::from_secs(40), "{took:?}");
    assert!(err.contains("stayed open"), "{err}");
    let sent = seen.lock().unwrap();
    let body = sent.last().unwrap();
    assert!(
        body.contains("[Piped input") && body.contains("+hello, world"),
        "{body}"
    );
    drop(sent);
    // `-p -` with --no-stdin is refused, before anything is sent.
    let out = place.run(&["-p", "-", "--no-stdin"]);
    assert_eq!(code(&out), 1);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn a_prompt_file_is_the_prompt() {
    let (base, seen) = stand_in(vec![Reply::Text("ok")]);
    let place = Place::new(&base);
    let file = place.user.path().join("ask.md");
    std::fs::write(&file, "PROMPT-FROM-A-FILE").unwrap();
    let out = place.run(&["--prompt-file", file.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(seen.lock().unwrap()[0].contains("PROMPT-FROM-A-FILE"));
    // Not both.
    let out = place.run(&["-p", "x", "--prompt-file", file.to_str().unwrap()]);
    assert_ne!(code(&out), 0);
    assert_eq!(seen.lock().unwrap().len(), 1, "nothing more was sent");
}

#[test]
fn a_looping_model_exits_5() {
    let (base, _seen) = stand_in(vec![Reply::Call(
        "read_file",
        serde_json::json!({"path": "a.txt"}),
    )]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "read it", "--json", "--mode", "plan"]);
    assert_eq!(code(&out), 5, "{}", String::from_utf8_lossy(&out.stderr));
    let (_, result) = lines(&out);
    assert_eq!(result["reason"], "stuck");
    // Without --json, the agent's notice says so on stderr.
    let out = place.run(&["-p", "read it", "--mode", "plan"]);
    assert_eq!(code(&out), 5);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("stopped: the model made the same call"),
        "{err}"
    );
    assert!(err.contains("(exit 5)"), "{err}");
}

#[test]
fn the_round_cap_exits_4_and_a_cut_off_reply_6() {
    let (base, _seen) = stand_in(vec![Reply::Call(
        "read_file",
        serde_json::json!({"path": "a.txt"}),
    )]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "x", "--json", "--rounds", "2", "--mode", "plan"]);
    assert_eq!(code(&out), 4, "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(lines(&out).1["reason"], "round_cap");

    let (base, _seen) = stand_in(vec![Reply::CutOff]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "x", "--json", "--mode", "plan"]);
    assert_eq!(code(&out), 6, "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(lines(&out).1["reason"], "cut_off");
}

#[test]
fn a_resume_chain_continues_the_session_here_only() {
    let (base, seen) = stand_in(vec![Reply::Text("noted")]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "FIRST-STEP", "--json"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    let id = lines(&out).1["session"].as_str().unwrap().to_string();

    let out = place.run(&["-p", "SECOND-STEP", "--resume", &id, "--json"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(lines(&out).1["session"], id.as_str());
    {
        let sent = seen.lock().unwrap();
        let second = sent.last().unwrap();
        assert!(second.contains("FIRST-STEP") && second.contains("SECOND-STEP"));
    }
    // By a unique prefix too.
    let out = place.run(&["-p", "THIRD", "--resume", &id[..8], "--json"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(lines(&out).1["session"], id.as_str());

    // From another directory it is refused, and nothing is sent.
    let before = seen.lock().unwrap().len();
    let elsewhere = tempfile::tempdir().unwrap();
    let out = place
        .command(elsewhere.path(), &["-p", "x", "--resume", &id, "--json"])
        .output()
        .unwrap();
    assert_eq!(code(&out), 1);
    let (_, result) = lines(&out);
    assert_eq!(result["reason"], "error");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("belongs to another directory"),
        "{result}"
    );
    assert_eq!(seen.lock().unwrap().len(), before);
    // Not with -c.
    assert_ne!(code(&place.run(&["-p", "x", "-c", "--resume", &id])), 0);
}

#[test]
fn deny_narrows_even_under_yolo() {
    let script = vec![
        Reply::Call("bash", serde_json::json!({"command": "touch made.txt"})),
        Reply::Text("done"),
    ];
    // Without it, build runs the command.
    let (base, _seen) = stand_in(script.clone());
    let place = Place::new(&base);
    let out = place.run(&["-p", "make it", "--json"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(place.project.path().join("made.txt").exists());

    let (base, _seen) = stand_in(script);
    let place = Place::new(&base);
    let out = place.run(&["-p", "make it", "--json", "--yolo", "--deny", "touch *"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!place.project.path().join("made.txt").exists());
    // What took effect is said on stderr before the turn.
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("ryter: --deny \"touch *\" (commands)"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (all, _) = lines(&out);
    let result = all
        .iter()
        .find(|v| v["kind"] == "tool_result")
        .expect("the call's result");
    assert_eq!(result["is_error"], true, "{result}");

    // `edit` refuses the project's files.
    let (base, _seen) = stand_in(vec![
        Reply::Call(
            "write",
            serde_json::json!({"path": "b.txt", "content": "x"}),
        ),
        Reply::Text("done"),
    ]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "write", "--json", "--deny", " Edit "]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!place.project.path().join("b.txt").exists());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("ryter: --deny edit (the project's files)"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // An editing tool's name refuses edits, as `edit` does.
    let (base, _seen) = stand_in(vec![
        Reply::Call(
            "write",
            serde_json::json!({"path": "c.txt", "content": "x"}),
        ),
        Reply::Text("done"),
    ]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "write", "--json", "--deny", "write"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!place.project.path().join("c.txt").exists());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(
            "ryter: --deny \"write\" (the project's files: Ryter's edit tools are refused)"
        ),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // `patch` is a command too: both, said on stderr.
    let (base, _seen) = stand_in(vec![Reply::Text("done")]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "x", "--json", "--deny", "patch"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(
            "ryter: --deny \"patch\" (commands, and the project's files: Ryter's edit tools \
             are refused)"
        ),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // A name that is also a command stays a command pattern.
    let out = place.run(&["-p", "x", "--json", "--deny", "grep"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("ryter: --deny \"grep\" (commands)\n"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Any other of Ryter's tools refuses nothing, so the run is refused
    // before anything runs.
    for tool in ["read_file", "web_fetch", "view_terminal_app"] {
        let out = place.run(&["-p", "x", "--json", "--deny", tool]);
        assert_eq!(code(&out), 1, "{}", String::from_utf8_lossy(&out.stderr));
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(&format!(
                "--deny takes a command pattern or edit; {tool} is one of Ryter's tools, \
                 which --deny doesn't refuse"
            )),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    // Without -p it is refused.
    assert_ne!(code(&place.run(&["--deny", "x"])), 0);

    // The memory files are the project's too, in plan mode as in build.
    let (base, _seen) = stand_in(vec![
        Reply::Call(
            "write",
            serde_json::json!({"path": "ROADMAP.md", "content": "x"}),
        ),
        Reply::Text("done"),
    ]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "plan", "--json", "--mode", "plan", "--deny", "edit"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!place.project.path().join("ROADMAP.md").exists());
    let (_, result) = lines(&out);
    assert_eq!(result["files_changed"], serde_json::json!([]));
}

#[test]
fn an_ask_nobody_can_answer_exits_8() {
    let (base, _seen) = stand_in(vec![
        Reply::Call(
            "bash",
            serde_json::json!({"command": "git push origin main"}),
        ),
        Reply::Text("could not push"),
    ]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "push it", "--json"]);
    assert_eq!(code(&out), 8, "{}", String::from_utf8_lossy(&out.stderr));
    let (_, result) = lines(&out);
    assert_eq!(result["reason"], "refused");
    assert!(
        result["unanswered"][0]
            .as_str()
            .unwrap()
            .contains("git push"),
        "{result}"
    );
}

#[test]
fn output_schema_retries_once_then_exits_9() {
    let dir = tempfile::tempdir().unwrap();
    let schema = dir.path().join("schema.json");
    std::fs::write(
        &schema,
        r#"{"type":"object","required":["ok"],"properties":{"ok":{"type":"boolean"}},"additionalProperties":false}"#,
    )
    .unwrap();
    let schema = schema.to_str().unwrap();

    let (base, seen) = stand_in(vec![
        Reply::Text("sure, it is ok"),
        Reply::Text("{\"ok\": true}"),
    ]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "is it ok?", "--json", "--output-schema", schema]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stderr));
    let (_, result) = lines(&out);
    assert_eq!(result["output"], serde_json::json!({"ok": true}));
    {
        let sent = seen.lock().unwrap();
        assert_eq!(sent.len(), 2, "one retry");
        assert!(sent[0].contains("JSON Schema"), "{}", sent[0]);
        assert!(
            sent[1].contains("does not match the JSON Schema"),
            "{}",
            sent[1]
        );
    }

    let (base, seen) = stand_in(vec![
        Reply::Text("{\"ok\": 1}"),
        Reply::Text("{\"ok\": \"yes\"}"),
    ]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "is it ok?", "--json", "--output-schema", schema]);
    assert_eq!(code(&out), 9, "{}", String::from_utf8_lossy(&out.stderr));
    let (_, result) = lines(&out);
    assert_eq!(result["reason"], "schema_mismatch");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("/ok: expected boolean"),
        "{result}"
    );
    assert_eq!(seen.lock().unwrap().len(), 2, "only one retry");

    // A schema Ryter can't check is refused before anything is sent.
    std::fs::write(dir.path().join("ref.json"), r##"{"$ref":"#/x"}"##).unwrap();
    let out = place.run(&[
        "-p",
        "x",
        "--output-schema",
        dir.path().join("ref.json").to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("$ref"));
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[cfg(unix)]
#[test]
fn ctrl_c_stops_the_turn_with_exit_7() {
    let (base, seen) = stand_in(vec![Reply::Stall(Duration::from_secs(30))]);
    let place = Place::new(&base);
    let child = place
        .command(place.project.path(), &["-p", "wait", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Once the model has been asked, the turn is waiting on it.
    let t0 = std::time::Instant::now();
    while seen.lock().unwrap().is_empty() {
        assert!(t0.elapsed() < Duration::from_secs(20), "never asked");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));
    let pid = rustix::process::Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::INT).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(code(&out), 7, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(
        t0.elapsed() < Duration::from_secs(20),
        "it did not wait out the stall"
    );
    let (_, result) = lines(&out);
    assert_eq!(result["reason"], "cancelled");
}

/// Ctrl+C while the prompt is still being read from stdin: exit 7 with the
/// record, at once, nothing sent and no empty session left behind.
#[cfg(unix)]
#[test]
fn ctrl_c_before_the_session_exits_7_and_makes_none() {
    let (base, seen) = stand_in(vec![Reply::Text("never")]);
    let place = Place::new(&base);
    let mut child = place
        .command(place.project.path(), &["-p", "-", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Half a prompt, the pipe held open: the run waits on the rest.
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"half a prompt").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    let t0 = std::time::Instant::now();
    let pid = rustix::process::Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::INT).unwrap();
    let out = child.wait_with_output().unwrap();
    drop(stdin);
    assert_eq!(code(&out), 7, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(
        t0.elapsed() < Duration::from_secs(20),
        "it waited out the quiet"
    );
    let (_, result) = lines(&out);
    assert_eq!(result["reason"], "cancelled");
    assert_eq!(result["session"], serde_json::Value::Null);
    assert!(seen.lock().unwrap().is_empty());
    let sessions = place.home().join("sessions");
    let left: Vec<_> = walk(&sessions)
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        }
        out.push(p);
    }
    out
}

#[test]
fn a_failed_turn_exits_1_with_its_record() {
    let (base, _seen) = stand_in(vec![Reply::Fail]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "x", "--json"]);
    assert_eq!(code(&out), 1, "{}", String::from_utf8_lossy(&out.stderr));
    let (_, result) = lines(&out);
    assert_eq!(result["reason"], "error");
    assert!(result["session"].is_string(), "{result}");
    assert!(result["error"].as_str().is_some_and(|e| !e.is_empty()));
    // Without --json the error is said on stderr, as before.
    let out = place.run(&["-p", "x"]);
    assert_eq!(code(&out), 1);
    assert!(!String::from_utf8_lossy(&out.stderr).trim().is_empty());
}
