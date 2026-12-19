//! Stand-in MCP servers for tests: `sh` scripts that read each request,
//! keep it in a file, and answer by its method. Nothing beyond the `sh`
//! the other client tests run in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config::McpServerConfig;

/// A server whose answers are `arms`: `case` arms on each line read, with
/// `$id` the request's id (`3`, or `"e1"` for an answer to the server's own
/// request). Every line read is appended to `<dir>/seen`.
pub fn server(dir: &Path, arms: &str) -> McpServerConfig {
    let seen = dir.join("seen");
    let script = format!(
        r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> '{seen}'
  rest=${{line#*\"id\":}}
  id=${{rest%%,*}}
  case "$line" in
{arms}
  esac
done
"#,
        seen = seen.display()
    );
    McpServerConfig {
        command: "sh".into(),
        args: vec!["-c".into(), script],
        enabled: true,
        env: BTreeMap::new(),
        timeout_secs: Some(10),
        project: false,
    }
}

/// A `case` arm: lines matching `pattern` (a `sh` glob) run `body`.
pub fn arm(pattern: &str, body: &str) -> String {
    format!("    {pattern})\n{body}\n      ;;\n")
}

/// `printf` of a reply to the request being read: `result` is its JSON.
pub fn answer(result: &str) -> String {
    answer_to("$id", result)
}

/// `printf` of a reply to request `id` (a shell word: `$id`, `$callid`).
pub fn answer_to(id: &str, result: &str) -> String {
    format!("      printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":'\"{id}\"',\"result\":{result}}}'")
}

/// `printf` of a message as it is.
pub fn say(json: &str) -> String {
    format!("      printf '%s\\n' '{json}'")
}

/// A glob for a request of `method`.
pub fn method(m: &str) -> String {
    format!("*'\"method\":\"{m}\"'*")
}

/// The `initialize` arm: tools always, and `resources` and `prompts` when
/// asked for.
pub fn init(resources: bool, prompts: bool) -> String {
    let mut caps = vec![r#""tools":{"listChanged":true}"#];
    if resources {
        caps.push(r#""resources":{}"#);
    }
    if prompts {
        caps.push(r#""prompts":{}"#);
    }
    arm(
        &method("initialize"),
        &answer(&format!(
            r#"{{"protocolVersion":"2025-06-18","capabilities":{{{}}}}}"#,
            caps.join(",")
        )),
    )
}

/// A tool's JSON, for a list.
pub fn tool(name: &str) -> String {
    format!(
        r#"{{"name":"{name}","description":"the {name} tool","inputSchema":{{"type":"object","properties":{{}}}}}}"#
    )
}

/// What the server was sent, once `want` is in it (it may lag a moment).
pub fn seen_with(dir: &Path, want: &str) -> String {
    let path: PathBuf = dir.join("seen");
    let mut seen = String::new();
    for _ in 0..100 {
        seen = std::fs::read_to_string(&path).unwrap_or_default();
        if seen.contains(want) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    seen
}
