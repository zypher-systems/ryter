//! Helpers shared by the tests.

use std::path::Path;

/// Write `body` to `path` as a program, with `mode`, without this process
/// ever holding the file open for writing. A script written with
/// `fs::write` and run straight after could fail to start with "Text file
/// busy": another test's thread forked while the write was open, and its
/// child held the descriptor until its own exec. Written by a child of
/// its own, the file's only writer is a process no other thread can copy
/// (#124).
pub(crate) fn write_executable(path: &Path, body: &str, mode: u32) {
    use std::io::Write as _;
    use std::process::{Command, Stdio};
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg("cat > \"$1\" && chmod \"$2\" \"$1\"")
        .arg("sh")
        .arg(path)
        .arg(format!("{mode:o}"))
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(body.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success(), "{}", path.display());
}
