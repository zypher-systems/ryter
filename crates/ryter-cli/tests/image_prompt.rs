//! `ryter -p "…" --image shot.png` sends the image with the prompt, and a
//! model its connection's list says is text-only refuses it before
//! anything is sent or a session is made. Driven through the binary with a
//! Ryter home of its own and a stand-in model server on this machine: no
//! real provider, nothing of the user's `~/.ryter`.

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

fn ryter(home: &Path, user: &Path, project: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ryter"))
        .args(["--connection", "box", "-m", "stand-in", "--no-remember"])
        .args(args)
        .current_dir(project)
        .env("RYTER_HOME", home)
        .env("HOME", user)
        .env("XDG_CONFIG_HOME", user.join(".config"))
        .env("XDG_DATA_HOME", user.join(".local/share"))
        .env("RYTER_STAND_IN_KEY", "stand-in")
        .env_remove("RYTER_SANDBOX")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("run ryter")
}

#[test]
fn an_image_goes_with_the_prompt_and_a_text_model_refuses_it() {
    let (base, seen) = stand_in();
    let user = tempfile::tempdir().unwrap();
    let home = user.path().join("ryter-home");
    let project = tempfile::tempdir().unwrap();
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
    let shot = project.path().join("shot.png");
    std::fs::write(&shot, ryter_core::media::SAMPLE_PNG).unwrap();
    let shot = shot.display().to_string();

    let out = ryter(
        &home,
        user.path(),
        project.path(),
        &["-p", "what is wrong?", "--image", &shot],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    {
        let sent = seen.lock().unwrap();
        assert_eq!(sent.len(), 1, "one call");
        let body: serde_json::Value = serde_json::from_str(&sent[0]).unwrap();
        let asked = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rfind(|m| m["role"] == "user")
            .unwrap();
        let url = asked["content"][1]["image_url"]["url"].as_str().unwrap();
        assert!(url.starts_with("data:image/png;base64,iVBOR"), "{asked}");
        assert!(
            asked["content"][0]["text"]
                .as_str()
                .unwrap()
                .ends_with("what is wrong?")
        );
    }

    // Not an image: said, and nothing sent.
    let notes = project.path().join("notes.txt");
    std::fs::write(&notes, "hello").unwrap();
    let out = ryter(
        &home,
        user.path(),
        project.path(),
        &["-p", "x", "--image", &notes.display().to_string()],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("--image: notes.txt is not a PNG, JPEG, GIF, WebP or PDF file"),
        "{err}"
    );

    // The connection's list says this model reads text only.
    std::fs::create_dir_all(home.join("cache/models")).unwrap();
    std::fs::write(
        home.join("cache/models/box.json"),
        r#"{"fetched_ms":0,"models":[{"id":"stand-in","images":false}]}"#,
    )
    .unwrap();
    let sessions = || {
        std::fs::read_dir(home.join("sessions"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|slug| std::fs::read_dir(slug.path()).ok())
            .map(|d| d.count())
            .sum::<usize>()
    };
    let before = sessions();
    assert_eq!(before, 1, "the first run made one");
    let out = ryter(
        &home,
        user.path(),
        project.path(),
        &["-p", "what is wrong?", "--image", &shot],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("stand-in doesn't take images; choose a model that does in /models"),
        "{err}"
    );
    assert_eq!(seen.lock().unwrap().len(), 1, "nothing more was sent");
    assert_eq!(sessions(), before, "no session was made");
}
