//! `--json` on `ryter sessions`, `spend`, `models`, `connections`,
//! `storage` and `doctor`, `ryter completions <shell>` and `ryter man`
//! (0.74.0). Driven through the binary with a Ryter home of its own and a
//! stand-in model server on this machine: no real provider, nothing of the
//! user's `~/.ryter`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

use ryter_core::session::{Session, SpendRecord};

/// A server that answers `GET …/models` with two models, one priced, and
/// anything else with an empty object.
fn stand_in() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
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
            let body = if head.contains("/models") {
                "{\"data\":[{\"id\":\"stand-in\",\"context_length\":32000,\
                 \"pricing\":{\"prompt\":\"0.000001\",\"completion\":\"0.000002\"}},\
                 {\"id\":\"other\"}]}"
            } else {
                "{}"
            };
            let _ = write!(
                sock,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    base
}

fn ryter(home: &Path, user: &Path, project: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ryter"))
        .args(args)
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

/// stdout as one JSON object, after a run that succeeded.
fn json(out: &std::process::Output) -> serde_json::Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(text.lines().count(), 1, "one line: {text}");
    serde_json::from_str(&text).unwrap()
}

struct Setup {
    user: tempfile::TempDir,
    home: std::path::PathBuf,
    project: tempfile::TempDir,
}

fn setup(base: &str) -> Setup {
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
    Setup {
        user,
        home,
        project,
    }
}

#[test]
fn sessions_and_spend_come_as_json() {
    let t = setup("http://127.0.0.1:9/v1");
    let run = |args: &[&str]| ryter(&t.home, t.user.path(), t.project.path(), args);

    // None yet: an empty list, not an error.
    let v = json(&run(&["sessions", "--json"]));
    assert_eq!(v["schema"], 1);
    assert_eq!(v["sessions"].as_array().unwrap().len(), 0);

    let mut s =
        Session::create(&t.home, t.project.path(), "box".into(), "stand-in".into()).unwrap();
    s.set_title("parser fix").unwrap();
    let row = |usd: Option<f64>| -> SpendRecord {
        serde_json::from_value(serde_json::json!({
            "schema": 1, "ts": "1766000000000", "connection": "box", "model": "stand-in",
            "role": "build", "input_tokens": 100, "output_tokens": 20, "cached_tokens": 40,
            "total_usd": usd,
        }))
        .unwrap()
    };
    s.record_spend(row(Some(0.25))).unwrap();
    s.record_spend(row(None)).unwrap();
    let id = s.meta.id.to_string();

    let v = json(&run(&["sessions", "--json"]));
    let rows = v["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], id.as_str());
    assert_eq!(rows[0]["title"], "parser fix");
    assert_eq!(rows[0]["model"], "stand-in");
    assert_eq!(rows[0]["connection"], "box");
    assert_eq!(rows[0]["spend_usd"], 0.25);
    assert_eq!(rows[0]["spend_lower_bound"], true);
    assert!(rows[0]["updated_ms"].is_u64());

    let v = json(&run(&["spend", "--json"]));
    assert_eq!(v["session"], id.as_str());
    assert_eq!(v["total_usd"], 0.25);
    assert_eq!(v["lower_bound"], true);
    let calls = v["calls"].as_array().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["mode"], "build");
    assert_eq!(calls[0]["ts_ms"], 1_766_000_000_000u64);
    assert_eq!(calls[0]["cached_tokens"], 40);
    assert_eq!(calls[0]["usd"], 0.25);
    assert!(calls[1]["usd"].is_null());
    // The review both screens show, from the same shared function.
    let log = Session::open(&s.dir).unwrap().spend_log().unwrap();
    let view = serde_json::to_value(ryter_app::spend_view::SpendView::of(&log)).unwrap();
    for (key, want) in view.as_object().unwrap() {
        assert_eq!(&v[key], want, "{key}");
    }
    assert_eq!(v["total"]["calls"], 2);
    assert_eq!(v["by_mode"][0]["name"], "build");
    assert_eq!(v["by_mode"][0]["cache_hit_rate"], 0.4);
    assert_eq!(v["by_tool"][0]["name"], "not recorded");
    assert_eq!(v["last_cache_miss"], serde_json::Value::Null);
    assert_eq!(calls[0]["call"], "turn");
    assert!(calls[0]["ttft_ms"].is_null());
    assert_eq!(calls[0]["estimated"], false);
    // By id, the same.
    let short: String = id.chars().take(8).collect();
    assert_eq!(
        json(&run(&["spend", &short, "--json"]))["session"],
        id.as_str()
    );

    let v = json(&run(&["spend", "--project", "--json"]));
    assert_eq!(v["schema"], 1);
    assert_eq!(v["total_usd"], 0.25);
    assert_eq!(v["calls"], 2);
    assert_eq!(v["unpriced_calls"], 1);
    assert_eq!(v["by_mode"]["build"], 0.25);

    let v = json(&run(&["storage", "--json"]));
    assert_eq!(v["sessions"]["count"], 1);
    assert!(v["sessions"]["bytes"].as_u64().unwrap() > 0);
    // Not a repository: no checkpoints, and why.
    assert!(v["checkpoints"].is_null());
    assert!(v["no_checkpoints_because"].is_string());
    let keys: Vec<&str> = v["cleanups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys.first(), Some(&"unreachable"));
    assert_eq!(keys.last(), Some(&"copies"));

    // `--json` on an export is refused, and says what to use.
    let out = run(&["sessions", "--json", "export", &short]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--format json"));
}

#[test]
fn connections_models_and_doctor_come_as_json() {
    let base = stand_in();
    let t = setup(&base);
    let run = |args: &[&str]| ryter(&t.home, t.user.path(), t.project.path(), args);

    let v = json(&run(&["connections", "--json"]));
    assert_eq!(v["default"], "box");
    let rows = v["connections"].as_array().unwrap();
    let boxed = rows.iter().find(|r| r["name"] == "box").unwrap();
    assert_eq!(boxed["default"], true);
    assert_eq!(boxed["key_set"], true);
    assert_eq!(boxed["model"], "stand-in");
    assert_eq!(boxed["base_url"], base.as_str());
    // The key itself is never in it.
    assert!(!String::from_utf8_lossy(&run(&["connections", "--json"]).stdout).contains("\"key\""));

    let v = json(&run(&["models", "--json"]));
    assert_eq!(v["connection"], "box");
    let models = v["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    let priced = models.iter().find(|m| m["id"] == "stand-in").unwrap();
    assert_eq!(priced["context_length"], 32000);
    let other = models.iter().find(|m| m["id"] == "other").unwrap();
    assert!(other["input_per_million"].is_null());

    // The doctor reaches the stand-in, and says so in the shape the
    // window's sheet reads.
    let out = run(&["doctor", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema"], 1);
    assert_eq!(v["failed"], !out.status.success());
    let checks = v["checks"].as_array().unwrap();
    let reach = checks.iter().find(|c| c["name"] == "reach box").unwrap();
    assert_eq!(reach["status"], "ok", "{reach}");
    assert!(checks.iter().all(|c| c["status"] != "pending"));
    for c in checks {
        assert!(c["name"].is_string() && c["detail"].is_string(), "{c}");
    }
}

#[test]
fn completions_and_the_manual_page_print() {
    let t = setup("http://127.0.0.1:9/v1");
    let run = |args: &[&str]| ryter(&t.home, t.user.path(), t.project.path(), args);
    for (shell, mark) in [
        ("bash", "complete -F _ryter"),
        ("zsh", "#compdef ryter"),
        ("fish", "complete -c ryter"),
    ] {
        let out = run(&["completions", shell]);
        assert!(out.status.success(), "{shell}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains(mark), "{shell}: {mark}");
        // The subcommands and their flags are in it.
        assert!(
            text.contains("sessions") && text.contains("json"),
            "{shell}"
        );
    }
    let out = run(&["completions", "tcsh"]);
    assert!(!out.status.success());

    let out = run(&["man"]);
    assert!(out.status.success());
    let page = String::from_utf8_lossy(&out.stdout);
    assert!(page.contains(".TH ryter 1"), "{page}");
    assert!(page.contains("completions"));
}
