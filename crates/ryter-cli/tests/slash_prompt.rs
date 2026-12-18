//! `ryter -p "/tidy x"` runs `~/.ryter/commands/tidy.md` as the TUI and the
//! window run it, and `ryter -p "/review"` says the audit mode is gone
//! without sending anything. Driven through the binary with a Ryter home of
//! its own and a stand-in model server on this machine: no real provider,
//! nothing of the user's `~/.ryter`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

/// A model server speaking the OpenAI chat API: every chat request's body
/// is kept and answered "done"; anything else gets an empty list.
fn stand_in() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(mut sock) = sock else { return };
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
            if head.contains("/chat/completions") {
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&body).into_owned());
                let chunk = |delta: &str, finish: &str| {
                    format!(
                        "data: {{\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{delta},\"finish_reason\":{finish}}}]}}\n\n"
                    )
                };
                let sse = format!(
                    "{}{}data: [DONE]\n\n",
                    chunk("{\"content\":\"done\"}", "null"),
                    chunk("{}", "\"stop\"")
                );
                let _ = write!(
                    sock,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{sse}"
                );
            } else {
                let body = "{\"data\":[]}";
                let _ = write!(
                    sock,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        }
    });
    (base, seen)
}

fn ryter(home: &Path, user: &Path, project: &Path, prompt: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ryter"))
        .args([
            "-p",
            prompt,
            "--connection",
            "box",
            "-m",
            "stand-in",
            "--no-remember",
        ])
        .current_dir(project)
        .env("RYTER_HOME", home)
        .env("HOME", user)
        .env("XDG_CONFIG_HOME", user.join(".config"))
        .env("XDG_DATA_HOME", user.join(".local/share"))
        .env("RYTER_STAND_IN_KEY", "stand-in")
        .env_remove("RYTER_SANDBOX")
        .output()
        .expect("run ryter")
}

#[test]
fn a_user_command_runs_headless_and_review_is_refused() {
    let (base, seen) = stand_in();
    let user = tempfile::tempdir().unwrap();
    let home = user.path().join("ryter-home");
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.join("commands")).unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "schema = 1\ndefault_connection = \"box\"\n\n[connections.box]\nkind = \"local\"\n\
             base_url = \"{base}\"\napi_backend = \"chat_completions\"\nenv_key = \"RYTER_STAND_IN_KEY\"\n\
             default_model = \"stand-in\"\n"
        ),
    )
    .unwrap();
    std::fs::write(
        home.join("commands/tidy.md"),
        "---\ndescription: Tidy a file\nmodel: someone-elses-model\n---\nTidy THE-FILE-$ARGUMENTS and keep its behaviour.\n",
    )
    .unwrap();
    std::fs::write(home.join("commands/review.md"), "MY-OWN-REVIEW\n").unwrap();

    let out = ryter(&home, user.path(), project.path(), "/tidy x");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains("/tidy names a model (someone-elses-model); Ryter ignores it"),
        "{err}"
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("done"));
    {
        let sent = seen.lock().unwrap();
        assert_eq!(sent.len(), 1, "one call");
        assert!(
            sent[0].contains("Tidy THE-FILE-x and keep its behaviour."),
            "{}",
            sent[0]
        );
        assert!(!sent[0].contains("\"/tidy x\""));
    }

    let out = ryter(&home, user.path(), project.path(), "/review");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        err.contains("/review went with the audit and scribe modes"),
        "{err}"
    );
    let out = ryter(&home, user.path(), project.path(), "/tdy x");
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown command /tdy"));
    assert_eq!(seen.lock().unwrap().len(), 1, "nothing more was sent");
}
