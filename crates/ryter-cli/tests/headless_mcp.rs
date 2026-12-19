//! `ryter -p` and MCP (0.80.0): a headless run connects the servers in its
//! Ryter home's mcp.toml, `--no-mcp` connects none, `--mcp-config <file>`
//! connects that file's instead, and an MCP tool that would ask is refused
//! unless `--allow-mcp` names it. Driven through the binary with a Ryter
//! home of its own, a scripted stand-in model server on this machine, and
//! stand-in MCP servers in `sh`: no real provider, nothing of the user's
//! `~/.ryter`, nothing on the internet.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

/// One reply of the scripted model.
#[derive(Clone)]
enum Reply {
    /// Text, then a normal stop.
    Text(&'static str),
    /// One tool call.
    Call(&'static str, serde_json::Value),
}

/// A model server speaking the OpenAI chat API: each chat request's body
/// is kept and answered with the script's next reply; past its end, the
/// last one again.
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
            let chunk = |delta: &str, finish: &str| {
                format!(
                    "data: {{\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{delta},\"finish_reason\":{finish}}}]}}\n\n"
                )
            };
            let sse = match script[(n - 1).min(script.len() - 1)].clone() {
                Reply::Text(t) => format!(
                    "{}{}",
                    chunk(&serde_json::json!({ "content": t }).to_string(), "null"),
                    chunk("{}", "\"stop\"")
                ),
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
        }
    });
    (base, seen)
}

/// A stand-in MCP server as an `[servers.<name>]` table: tools `look`
/// (read-only) and `change` (no hints); every call answers `MCP-DID-<tool>`
/// and is appended to `<calls>`.
fn mcp_table(name: &str, calls: &Path) -> String {
    let tools = r#"{"name":"look","description":"reads","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}},{"name":"change","description":"changes","inputSchema":{"type":"object"}}"#;
    let script = format!(
        r#"while IFS= read -r line; do
  rest=${{line#*\"id\":}}
  id=${{rest%%,*}}
  case "$line" in
    *'"method":"initialize"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"protocolVersion":"2025-06-18","capabilities":{{"tools":{{}},"resources":{{}}}}}}}}' ;;
    *'"method":"resources/list"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"resources":[{{"uri":"mem://notes","name":"notes"}}]}}}}' ;;
    *'"method":"resources/read"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"contents":[{{"uri":"mem://notes","text":"RESOURCE-TEXT"}}]}}}}' ;;
    *'"method":"tools/list"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"tools":[{tools}]}}}}' ;;
    *'"name":"look"'*)
      printf '%s\n' look >> '{calls}'
      printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"content":[{{"type":"text","text":"MCP-DID-look"}}]}}}}' ;;
    *'"name":"change"'*)
      printf '%s\n' change >> '{calls}'
      printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"content":[{{"type":"text","text":"MCP-DID-change"}}]}}}}' ;;
  esac
done
"#,
        calls = calls.display()
    );
    format!(
        "[servers.{name}]\ncommand = \"sh\"\nargs = [\"-c\", {}]\ntimeout_secs = 20\n",
        toml_string(&script)
    )
}

/// `s` as a TOML basic string.
fn toml_string(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

/// A user folder with a Ryter home pointing at `base`, whose mcp.toml has
/// the server `home`, and a project.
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
        let place = Self {
            user,
            project: tempfile::tempdir().unwrap(),
        };
        std::fs::write(
            home.join("mcp.toml"),
            mcp_table("home", &place.calls("home")),
        )
        .unwrap();
        place
    }

    /// Where the server `name` notes each call it runs.
    fn calls(&self, name: &str) -> PathBuf {
        self.user.path().join(format!("{name}-calls"))
    }

    fn called(&self, name: &str) -> String {
        std::fs::read_to_string(self.calls(name)).unwrap_or_default()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ryter"))
            .args(args)
            .args([
                "--connection",
                "box",
                "-m",
                "stand-in",
                "--no-remember",
                "--no-stdin",
            ])
            .current_dir(self.project.path())
            .env("RYTER_HOME", self.user.path().join("ryter-home"))
            .env("HOME", self.user.path())
            .env("XDG_CONFIG_HOME", self.user.path().join(".config"))
            .env("XDG_DATA_HOME", self.user.path().join(".local/share"))
            .env("RYTER_STAND_IN_KEY", "stand-in")
            .env_remove("RYTER_SANDBOX")
            .output()
            .expect("run ryter")
    }
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn err(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn use_tool(key: &str) -> Reply {
    Reply::Call(
        "use_tool",
        serde_json::json!({"name": key, "arguments": {}}),
    )
}

#[test]
fn a_headless_run_connects_the_homes_servers_and_calls_a_read_only_tool_it_allows() {
    let (base, seen) = stand_in(vec![use_tool("home__look"), Reply::Text("ok")]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "look", "--allow-mcp", "home:look"]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let sent = seen.lock().unwrap();
    assert!(sent[0].contains("## MCP servers"), "{}", sent[0]);
    assert!(sent[0].contains("- home: change, look"), "{}", sent[0]);
    assert!(sent[1].contains("MCP-DID-look"), "{}", sent[1]);
    assert_eq!(place.called("home"), "look\n");
}

/// Nobody can be asked headless: a tool its server marks read-only needs
/// an allow too, in either mode.
#[test]
fn a_read_only_tool_is_refused_headless_unless_allow_mcp_names_it() {
    let (base, seen) = stand_in(
        [use_tool("home__look"), Reply::Text("ok")]
            .into_iter()
            .cycle()
            .take(4)
            .collect(),
    );
    let place = Place::new(&base);
    for mode in ["build", "plan"] {
        let out = place.run(&["-p", "look", "--mode", mode]);
        assert_eq!(code(&out), 8, "{mode}: {}", err(&out));
        let sent = seen.lock().unwrap();
        let told = sent.last().unwrap();
        assert!(told.contains("--allow-mcp home:look"), "{mode}: {told}");
        assert!(
            told.contains("a read-only tool needs it too"),
            "{mode}: {told}"
        );
    }
    assert_eq!(place.called("home"), "");
}

/// A server mcp.toml turns off can't be allowed: said before anything is
/// spent.
#[test]
fn allow_mcp_refuses_a_disabled_server_before_anything_is_sent() {
    let (base, seen) = stand_in(vec![use_tool("home__look"), Reply::Text("ok")]);
    let place = Place::new(&base);
    let toml = place.user.path().join("ryter-home/mcp.toml");
    let table = std::fs::read_to_string(&toml).unwrap();
    std::fs::write(&toml, format!("{table}enabled = false\n")).unwrap();
    for allow in ["home", "home:look"] {
        let out = place.run(&["-p", "look", "--allow-mcp", allow]);
        assert_eq!(code(&out), 1, "{allow}: {}", err(&out));
        assert!(
            err(&out).contains("home is disabled (enabled = false)"),
            "{}",
            err(&out)
        );
    }
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(place.called("home"), "");
}

/// A resource named in the prompt is attached, as in the TUI: the user
/// named it, so no gate is asked.
#[test]
fn a_resource_named_in_the_prompt_is_attached() {
    let (base, seen) = stand_in(vec![Reply::Text("ok")]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "summarise @home:notes", "--mode", "plan"]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let sent = seen.lock().unwrap();
    assert!(sent[0].contains("RESOURCE-TEXT"), "{}", sent[0]);
}

#[test]
fn no_mcp_connects_nothing() {
    let (base, seen) = stand_in(vec![use_tool("home__look"), Reply::Text("ok")]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "look", "--no-mcp"]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let sent = seen.lock().unwrap();
    assert!(!sent[0].contains("## MCP servers"), "{}", sent[0]);
    assert!(sent[1].contains("no MCP servers connected"), "{}", sent[1]);
    assert_eq!(place.called("home"), "");
    // Not with a file of servers, nor an allow.
    drop(sent);
    let file = place.user.path().join("servers.toml");
    std::fs::write(&file, mcp_table("alt", &place.calls("alt"))).unwrap();
    let out = place.run(&[
        "-p",
        "x",
        "--no-mcp",
        "--mcp-config",
        file.to_str().unwrap(),
    ]);
    assert_ne!(code(&out), 0);
    let out = place.run(&["-p", "x", "--no-mcp", "--allow-mcp", "home"]);
    assert_ne!(code(&out), 0);
}

#[test]
fn mcp_config_connects_that_files_servers_instead() {
    let (base, seen) = stand_in(vec![use_tool("alt__look"), Reply::Text("ok")]);
    let place = Place::new(&base);
    let file = place.user.path().join("servers.toml");
    std::fs::write(&file, mcp_table("alt", &place.calls("alt"))).unwrap();
    let out = place.run(&[
        "-p",
        "look",
        "--mcp-config",
        file.to_str().unwrap(),
        "--allow-mcp",
        "alt:look",
    ]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let sent = seen.lock().unwrap();
    assert!(sent[0].contains("- alt: change, look"), "{}", sent[0]);
    assert!(!sent[0].contains("- home:"), "{}", sent[0]);
    assert!(sent[1].contains("MCP-DID-look"), "{}", sent[1]);
    assert_eq!(place.called("alt"), "look\n");
    assert_eq!(place.called("home"), "");
    drop(sent);
    // A file that won't do is refused before anything is sent.
    std::fs::write(&file, "nothing = 1\n").unwrap();
    let out = place.run(&["-p", "look", "--mcp-config", file.to_str().unwrap()]);
    assert_eq!(code(&out), 1);
    assert!(err(&out).contains("names no servers"), "{}", err(&out));
    assert_eq!(seen.lock().unwrap().len(), 2);
}

/// A trusted project's own servers connect headless beside the home's;
/// `--mcp-config` replaces them as it does mcp.toml's: the file is the
/// user's choice for the run, so it is all the run has.
#[test]
fn mcp_config_replaces_a_trusted_projects_servers_too() {
    let (base, seen) = stand_in(vec![
        use_tool("proj__look"),
        Reply::Text("ok"),
        use_tool("proj__look"),
        Reply::Text("ok"),
    ]);
    let place = Place::new(&base);
    let ryter = place.project.path().join(".ryter");
    std::fs::create_dir_all(&ryter).unwrap();
    std::fs::write(
        ryter.join("config.toml"),
        mcp_table("proj", &place.calls("proj")).replace("[servers.", "[mcp_servers."),
    )
    .unwrap();
    let canon = std::fs::canonicalize(place.project.path()).unwrap();
    std::fs::write(
        place.user.path().join("ryter-home/trusted.json"),
        serde_json::json!({ "paths": [canon] }).to_string(),
    )
    .unwrap();
    let out = place.run(&["-p", "look", "--allow-mcp", "proj:look"]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    {
        let sent = seen.lock().unwrap();
        assert!(sent[0].contains("- home: change, look"), "{}", sent[0]);
        assert!(sent[0].contains("- proj: change, look"), "{}", sent[0]);
        assert!(sent[1].contains("MCP-DID-look"), "{}", sent[1]);
    }
    assert_eq!(place.called("proj"), "look\n");
    let file = place.user.path().join("servers.toml");
    std::fs::write(&file, mcp_table("alt", &place.calls("alt"))).unwrap();
    let out = place.run(&[
        "-p",
        "look",
        "--mcp-config",
        file.to_str().unwrap(),
        "--allow-mcp",
        "alt",
    ]);
    let sent = seen.lock().unwrap();
    assert!(sent.len() >= 4, "{}", err(&out));
    let prompt = &sent[2];
    assert!(prompt.contains("- alt: change, look"), "{prompt}");
    assert!(
        !prompt.contains("- proj:") && !prompt.contains("- home:"),
        "{prompt}"
    );
    // The project's server was not connected: its call never ran.
    assert!(!sent[3].contains("MCP-DID-look"), "{}", sent[3]);
    assert_eq!(place.called("proj"), "look\n");
}

#[test]
fn an_mcp_tool_that_asks_is_refused_unless_allow_mcp_names_it() {
    // A call, then text, for each of the three runs that reach the model.
    let (base, seen) = stand_in(
        [use_tool("home__change"), Reply::Text("ok")]
            .into_iter()
            .cycle()
            .take(6)
            .collect(),
    );
    let place = Place::new(&base);
    // --always-approve doesn't cover a server's tool.
    let out = place.run(&["-p", "change it", "--always-approve"]);
    assert_eq!(code(&out), 8, "{}", err(&out));
    {
        let sent = seen.lock().unwrap();
        assert!(sent[1].contains("--allow-mcp home:change"), "{}", sent[1]);
    }
    assert_eq!(place.called("home"), "");
    // Named, it runs; its server as a whole allows it too.
    for allow in ["home:change", "home"] {
        let out = place.run(&["-p", "change it", "--allow-mcp", allow]);
        assert_eq!(code(&out), 0, "{allow}: {}", err(&out));
        let sent = seen.lock().unwrap();
        assert!(sent.last().unwrap().contains("MCP-DID-change"), "{allow}");
    }
    assert_eq!(place.called("home"), "change\nchange\n");
    // A server the run doesn't have is refused before anything is sent.
    let before = seen.lock().unwrap().len();
    let out = place.run(&["-p", "change it", "--allow-mcp", "nope:change"]);
    assert_eq!(code(&out), 1);
    assert!(
        err(&out).contains("no MCP server called nope"),
        "{}",
        err(&out)
    );
    assert_eq!(seen.lock().unwrap().len(), before);
}

#[test]
fn plan_mode_headless_refuses_a_tool_not_marked_read_only() {
    let (base, seen) = stand_in(vec![use_tool("home__change"), Reply::Text("ok")]);
    let place = Place::new(&base);
    let out = place.run(&["-p", "x", "--mode", "plan", "--allow-mcp", "home:change"]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let sent = seen.lock().unwrap();
    assert!(sent[1].contains("readOnlyHint"), "{}", sent[1]);
    assert_eq!(place.called("home"), "");
}
