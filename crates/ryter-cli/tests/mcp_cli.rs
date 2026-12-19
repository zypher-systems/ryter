//! `ryter mcp add|list|remove` (0.79.0): the outbound servers in
//! `mcp.toml`, driven through the binary with a Ryter home of its own.
//! Nothing is started: adding a server only writes it down.

use std::path::Path;
use std::process::Command;

fn ryter(home: &Path, user: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ryter"))
        .args(args)
        .current_dir(user)
        .env("RYTER_HOME", home)
        .env("HOME", user)
        .env("XDG_CONFIG_HOME", user.join(".config"))
        .env("XDG_DATA_HOME", user.join(".local/share"))
        .env_remove("RYTER_SANDBOX")
        .env_remove("RYTER_TEST_NOT_SET")
        .output()
        .expect("run ryter")
}

fn ok(out: &std::process::Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn servers_are_added_listed_and_removed() {
    let user = tempfile::tempdir().unwrap();
    let home = user.path().join(".ryter");
    let out = ryter(
        &home,
        user.path(),
        &[
            "mcp",
            "add",
            "github",
            "--env",
            "GITHUB_TOKEN=secret-value",
            "--timeout",
            "30",
            "--",
            "npx",
            "-y",
            "@modelcontextprotocol/server-github",
        ],
    );
    assert!(ok(&out).contains("added MCP server github"));
    // KEY=VALUE still works, but says where the value is left.
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("process list"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let file = home.join("mcp.toml");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "it holds env values: owner only");
    }
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains("[servers.github]"), "{saved}");
    assert!(
        saved.contains("@modelcontextprotocol/server-github"),
        "{saved}"
    );

    // A second of the same name needs --replace; a bad name is refused.
    let again = ryter(&home, user.path(), &["mcp", "add", "github", "--", "true"]);
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("--replace"));
    let bad = ryter(&home, user.path(), &["mcp", "add", "a__b", "--", "true"]);
    assert!(!bad.status.success());
    // A bare KEY with nothing on stdin and no such variable: refused.
    let bad_env = ryter(
        &home,
        user.path(),
        &[
            "mcp",
            "add",
            "x",
            "--env",
            "RYTER_TEST_NOT_SET",
            "--",
            "true",
        ],
    );
    assert!(!bad_env.status.success());
    assert!(
        String::from_utf8_lossy(&bad_env.stderr).contains("no value came on stdin"),
        "{}",
        String::from_utf8_lossy(&bad_env.stderr)
    );
    let bad_env = ryter(
        &home,
        user.path(),
        &["mcp", "add", "x", "--env", "=v", "--", "true"],
    );
    assert!(String::from_utf8_lossy(&bad_env.stderr).contains("KEY=VALUE"));
    ok(&ryter(
        &home,
        user.path(),
        &["mcp", "add", "docs", "--disabled", "--", "docs-server"],
    ));

    let list = ok(&ryter(&home, user.path(), &["mcp", "list"]));
    assert!(
        list.contains("github") && list.contains("on ") && list.contains("env: GITHUB_TOKEN"),
        "{list}"
    );
    assert!(list.contains("docs") && list.contains("off"), "{list}");
    assert!(!list.contains("secret-value"), "never the value: {list}");

    let json: serde_json::Value =
        serde_json::from_str(&ok(&ryter(&home, user.path(), &["mcp", "list", "--json"]))).unwrap();
    assert_eq!(json["schema"], 1);
    assert_eq!(json["servers"][1]["name"], "github");
    assert_eq!(json["servers"][1]["command"], "npx");
    assert_eq!(
        json["servers"][1]["args"],
        serde_json::json!(["-y", "@modelcontextprotocol/server-github"])
    );
    assert_eq!(
        json["servers"][1]["env"],
        serde_json::json!(["GITHUB_TOKEN"])
    );
    assert_eq!(json["servers"][1]["timeout_secs"], 30);
    assert_eq!(json["servers"][0]["enabled"], false);
    assert!(!json.to_string().contains("secret-value"));

    assert!(ok(&ryter(&home, user.path(), &["mcp", "remove", "github"])).contains("removed"));
    let gone = ryter(&home, user.path(), &["mcp", "remove", "github"]);
    assert!(!gone.status.success());
    let list = ok(&ryter(&home, user.path(), &["mcp", "list"]));
    assert!(!list.contains("github") && list.contains("docs"), "{list}");
}

/// An mcp.toml that doesn't parse is never written over: add and remove
/// refuse, saying why, and the file and its keys stay as they were; list
/// warns.
#[test]
fn a_broken_mcp_file_is_left_alone() {
    let user = tempfile::tempdir().unwrap();
    let home = user.path().join(".ryter");
    std::fs::create_dir_all(&home).unwrap();
    let file = home.join("mcp.toml");
    let broken = "[servers.github]\ncommand = \"npx\nenv = { GITHUB_TOKEN = \"keep-me\" }\n";
    std::fs::write(&file, broken).unwrap();
    for args in [
        &["mcp", "add", "x", "--", "echo", "hi"][..],
        &["mcp", "remove", "github"][..],
    ] {
        let out = ryter(&home, user.path(), args);
        assert!(!out.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("doesn't parse"), "{err}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
    }
    let out = ryter(&home, user.path(), &["mcp", "list"]);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("doesn't parse"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
}

/// A bare `--env KEY` keeps the value off the command line: a line of
/// stdin per bare KEY, in order, or the variable of that name when it is
/// set; each says where it came from, and no warning is given.
#[test]
fn a_bare_env_key_reads_its_value_off_the_command_line() {
    use std::io::Write;
    use std::process::Stdio;
    let user = tempfile::tempdir().unwrap();
    let home = user.path().join(".ryter");
    let mut child = Command::new(env!("CARGO_BIN_EXE_ryter"))
        .args([
            "mcp",
            "add",
            "svc",
            "--env",
            "FIRST_TOKEN",
            "--env",
            "FROM_ENV",
            "--env",
            "SECOND_TOKEN",
            "--",
            "svc-server",
        ])
        .current_dir(user.path())
        .env("RYTER_HOME", &home)
        .env("HOME", user.path())
        .env("XDG_CONFIG_HOME", user.path().join(".config"))
        .env("XDG_DATA_HOME", user.path().join(".local/share"))
        .env_remove("RYTER_SANDBOX")
        .env_remove("FIRST_TOKEN")
        .env_remove("SECOND_TOKEN")
        .env("FROM_ENV", "env-value")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"one-value\ntwo-value\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    ok(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("process list"), "{err}");
    assert!(err.contains("FROM_ENV taken from the environment"), "{err}");
    assert!(err.contains("FIRST_TOKEN read from stdin"), "{err}");
    assert!(!err.contains("one-value"), "{err}");
    let saved = std::fs::read_to_string(home.join("mcp.toml")).unwrap();
    for row in [
        "FIRST_TOKEN = \"one-value\"",
        "FROM_ENV = \"env-value\"",
        "SECOND_TOKEN = \"two-value\"",
    ] {
        assert!(saved.contains(row), "{row} in {saved}");
    }
}
