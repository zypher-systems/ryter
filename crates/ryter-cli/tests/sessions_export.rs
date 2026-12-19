//! `ryter sessions export <id>` writes a session out, locally: the raw
//! messages as JSON or a readable transcript, to stdout or a file of the
//! user's alone, with the warning that tool output may hold secrets. Run
//! with a Ryter home of its own: nothing of the user's `~/.ryter`, and no
//! model is called.

use std::path::Path;
use std::process::Command;

use ryter_core::llm::Message;
use ryter_core::rewind::EXPORT_WARNING;
use ryter_core::session::Session;

fn ryter(home: &Path, user: &Path, project: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ryter"))
        .args(args)
        .current_dir(project)
        .env("RYTER_HOME", home)
        .env("HOME", user)
        .env("XDG_CONFIG_HOME", user.join(".config"))
        .env("XDG_DATA_HOME", user.join(".local/share"))
        .env_remove("RYTER_SANDBOX")
        .output()
        .expect("run ryter")
}

#[test]
fn a_session_exports_as_json_or_markdown() {
    let user = tempfile::tempdir().unwrap();
    let home = user.path().join("ryter-home");
    let project = tempfile::tempdir().unwrap();
    let mut s = Session::create(&home, project.path(), "c".into(), "m".into()).unwrap();
    s.push_message(Message::plain("user", "fix the parser"))
        .unwrap();
    s.push_message(Message::plain("assistant", "fixed it"))
        .unwrap();
    let id = s.meta.id.to_string();
    let short: String = id.chars().take(8).collect();

    let out = ryter(
        &home,
        user.path(),
        project.path(),
        &["sessions", "export", &short, "--format", "json"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["session"]["id"], id.as_str());
    assert_eq!(json["warning"], EXPORT_WARNING);
    assert_eq!(json["messages"].as_array().unwrap().len(), 2);

    let file = project.path().join("out.md");
    let out = ryter(
        &home,
        user.path(),
        project.path(),
        &["sessions", "export", &id, "-o", file.to_str().unwrap()],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(err.contains(EXPORT_WARNING), "{err}");
    assert!(out.stdout.is_empty());
    let md = std::fs::read_to_string(&file).unwrap();
    assert!(md.contains("## Turn 1 · You\n\nfix the parser"), "{md}");
    assert!(md.contains("fixed it"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }

    // A file already there is refused and left as it was; --force writes
    // over it.
    std::fs::write(&file, "mine").unwrap();
    let out = ryter(
        &home,
        user.path(),
        project.path(),
        &["sessions", "export", &id, "-o", file.to_str().unwrap()],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(
        err.contains("is already there, so nothing was written. --force writes over it."),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
    let out = ryter(
        &home,
        user.path(),
        project.path(),
        &[
            "sessions",
            "export",
            &id,
            "-o",
            file.to_str().unwrap(),
            "--force",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("fix the parser")
    );

    let out = ryter(
        &home,
        user.path(),
        project.path(),
        &["sessions", "export", &id, "--format", "pdf"],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("md or json"));
    let out = ryter(
        &home,
        user.path(),
        project.path(),
        &["sessions", "export", "nope"],
    );
    assert!(!out.status.success());
}

/// From another project's folder the id is refused, as `--resume`'s is:
/// nothing of the session is written (#247).
#[test]
fn another_folders_session_is_not_exported() {
    let user = tempfile::tempdir().unwrap();
    let home = user.path().join("ryter-home");
    let project = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let mut s = Session::create(&home, project.path(), "c".into(), "m".into()).unwrap();
    s.push_message(Message::plain("user", "SECRET-STEP"))
        .unwrap();
    let id = s.meta.id.to_string();
    let here = ryter(
        &home,
        user.path(),
        project.path(),
        &["sessions", "export", &id],
    );
    assert!(
        here.status.success(),
        "{}",
        String::from_utf8_lossy(&here.stderr)
    );
    assert!(String::from_utf8_lossy(&here.stdout).contains("SECRET-STEP"));
    let there = ryter(
        &home,
        user.path(),
        elsewhere.path(),
        &["sessions", "export", &id],
    );
    assert!(!there.status.success());
    assert!(!String::from_utf8_lossy(&there.stdout).contains("SECRET-STEP"));
    let err = String::from_utf8_lossy(&there.stderr);
    assert!(err.contains("belongs to another directory"), "{err}");
}
