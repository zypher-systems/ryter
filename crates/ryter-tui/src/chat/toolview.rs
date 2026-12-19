//! How a tool step reads in the chat: a verb people use ("edit", "run"),
//! what it touched, and what came of it ("new · 48 lines", "✓ 12 passed",
//! "✗ exit 1" with the last lines of output). Everything here is measured by
//! Ryter from the call and its result, so it is accurate whatever the model
//! says about its own work.

use serde_json::Value;

/// Lookups fold into one line; the chat is for the work.
pub fn is_lookup(tool: &str) -> bool {
    matches!(tool, "read_file" | "grep" | "glob" | "list_dir")
}

/// The verb shown for a tool.
pub fn verb(tool: &str) -> &str {
    match tool {
        "write" => "write",
        "search_replace" => "edit",
        "patch" => "patch",
        "bash" => "run",
        "read_file" => "read",
        "grep" => "search",
        "glob" => "find",
        "list_dir" => "list",
        "request_hat" => "mode",
        "ask_user" => "ask",
        "record_decision" => "decide",
        "present_plan" => "plan",
        "propose_run" => "setup",
        "web_fetch" => "fetch",
        "web_search" => "web",
        "view_page" => ryter_core::browser::VERB,
        "check_package" => "package",
        "scout" => "scout",
        "run_project" => "run",
        "update_rules" => "rules",
        "show_page" => "page",
        "load_skill" => "skill",
        "search_tool" => "tools",
        "use_tool" => "tool",
        "view_terminal_app" => "viewed",
        other => other,
    }
}

#[cfg(test)]
mod verbs {
    /// Every tool the model has gets a word, not its name cut at seven.
    #[test]
    fn every_tool_has_a_short_verb() {
        for tool in [
            "run_project",
            "update_rules",
            "show_page",
            "load_skill",
            "search_tool",
            "use_tool",
            "search_replace",
            "present_plan",
            "check_package",
            "view_terminal_app",
            "view_page",
        ] {
            let v = super::verb(tool);
            assert!(v != tool && v.len() <= 7, "{tool} -> {v}");
        }
    }
}

fn arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| args.get(*k).and_then(Value::as_str))
}

/// The files a `read_file` call names, when it names several with `paths`
/// (#126). `None`: a read of one file, or another tool.
pub fn read_paths(tool: &str, args: &Value) -> Option<Vec<String>> {
    if tool != "read_file" {
        return None;
    }
    let reads = ryter_core::tools::read_entries(args)?;
    Some(
        reads
            .iter()
            .filter_map(ryter_core::tools::read_path)
            .map(str::to_string)
            .collect(),
    )
}

/// What the step touched: a path, a command, a pattern.
pub fn target(tool: &str, args: &Value) -> String {
    if let Some(paths) = read_paths(tool, args) {
        return match paths.as_slice() {
            [] => String::new(),
            [a] => a.clone(),
            [a, b] => format!("{a} and {b}"),
            [a, rest @ ..] => format!("{a} and {} more files", rest.len()),
        };
    }
    if tool == "patch" {
        let paths: Vec<&str> = args
            .get("files")
            .and_then(Value::as_array)
            .map(|f| {
                f.iter()
                    .filter_map(|f| f.get("path").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default();
        return match paths.as_slice() {
            [] => String::new(),
            [a] => (*a).to_string(),
            [a, b] => format!("{a} and {b}"),
            [a, rest @ ..] => format!("{a} and {} more files", rest.len()),
        };
    }
    // `screen 80×24`: what the row says it viewed, in the window's words.
    if tool == "view_terminal_app" {
        return ryter_core::termview::size_words(args);
    }
    // The address the page was shot at and the window's size, in the
    // words the window shows too.
    if tool == "view_page" {
        return ryter_core::browser::row_words(args);
    }
    let t = match tool {
        "bash" => arg(args, &["command"]),
        "grep" | "glob" => arg(args, &["pattern"]),
        "request_hat" => arg(args, &["hat"]),
        "ask_user" | "scout" => arg(args, &["question"]),
        "record_decision" | "present_plan" => arg(args, &["title"]),
        "web_fetch" => arg(args, &["url"]),
        "web_search" => arg(args, &["query"]),
        "check_package" => arg(args, &["name"]),
        _ => arg(args, &["path", "target_file"]),
    };
    let t = t.unwrap_or("").lines().next().unwrap_or("").trim();
    // grep's context and output, web_fetch's part of the page, in the
    // words the window shows too.
    ryter_core::tools::with_flags(tool, args, t)
}

/// Lines shown under an edit before it runs: what goes, what comes.
/// `- ` and `+ ` lead each line; a few of each, then `…`.
pub fn edit_preview(tool: &str, args: &Value) -> String {
    if tool != "search_replace" {
        return String::new();
    }
    const EACH: usize = 3;
    // Every replacement the call makes: the one beside `edits`, then each
    // of them (#127).
    let mut pairs: Vec<&Value> = Vec::new();
    if args.get("old_string").is_some() || args.get("edits").is_none() {
        pairs.push(args);
    }
    if let Some(edits) = args.get("edits").and_then(Value::as_array) {
        pairs.extend(edits);
    }
    // Only what changes: unchanged lines the model quoted around the edit
    // for context aren't shown as removed and added again.
    let (mut gone, mut come) = (Vec::new(), Vec::new());
    for pair in pairs {
        let (g, c) = ryter_core::tools::changed_lines(
            arg(pair, &["old_string"]).unwrap_or(""),
            arg(pair, &["new_string"]).unwrap_or(""),
        );
        gone.extend(g);
        come.extend(c);
    }
    let side = |lines: &[&str], mark: &str| -> Vec<String> {
        let lines: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|l| !l.trim().is_empty())
            .collect();
        let mut out: Vec<String> = lines
            .iter()
            .take(EACH)
            .map(|l| format!("{mark} {}", l.trim_end()))
            .collect();
        if lines.len() > EACH {
            out.push(format!("{mark} … {} more", lines.len() - EACH));
        }
        out
    };
    let mut rows = side(&gone, "-");
    rows.extend(side(&come, "+"));
    rows.join("\n")
}

/// Test-runner summaries worth lifting out of a command's output: shared
/// with the window, which puts the latest in a commit's receipt too.
pub use ryter_app::test_summary;

/// What a verb said in a word under the command it ran: `built`, `clean`,
/// `passed`, `nothing to format`, `formatted 3 files:`.
fn verb_word(output: &str) -> Option<String> {
    let line = output
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("$ "))?;
    (matches!(line, "built" | "clean" | "passed" | "nothing to format")
        || line.starts_with("formatted "))
    .then(|| line.trim_end_matches(':').to_string())
}

fn last_lines(output: &str, n: usize, skip: impl Fn(&str) -> bool) -> Vec<String> {
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty() && !skip(l))
        .collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|l| l.chars().take(140).collect())
        .collect()
}

/// The lines of a failure worth reading: the first one that reads like an
/// error (usually the cause), then the last few. The tail alone is often
/// boilerplate: npm ends every failure with where its log went, after the
/// line that said `Missing script: "lint"`.
fn failure_lines(output: &str) -> String {
    const MARKERS: &[&str] = &[
        "error",
        "failed",
        "fail:",
        "missing",
        "not found",
        "cannot",
        "can't",
        "no such",
        "denied",
        "refused",
        "panicked",
        "traceback",
        "exception",
        "undefined",
    ];
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty() && !l.trim().starts_with("[exit "))
        .collect();
    let cause = lines.iter().position(|l| {
        let low = l.to_ascii_lowercase();
        MARKERS.iter().any(|m| low.contains(m))
            // `npm error` alone, with nothing after it, says nothing.
            && low.split_whitespace().count() > 2
    });
    let tail_from = lines.len().saturating_sub(3);
    let mut picked: Vec<usize> = cause.into_iter().filter(|c| *c < tail_from).collect();
    picked.extend(tail_from..lines.len());
    let mut out = Vec::new();
    for (k, i) in picked.iter().enumerate() {
        if k > 0 && *i > picked[k - 1] + 1 {
            out.push("! …".to_string());
        }
        out.push(format!(
            "! {}",
            lines[*i].chars().take(140).collect::<String>()
        ));
    }
    out.join("\n")
}

/// What came of a step: a short detail for the row's right side, and lines
/// for under it. Error lines lead with `! `, plain ones with two spaces.
pub fn result(tool: &str, output: &str, is_error: bool) -> (String, String) {
    let first = output.lines().next().unwrap_or("");
    // The scout's own request failed: what it had read and cost by then,
    // and the failure under it.
    if is_error && tool == "scout" {
        return (scout_detail(output, true), failure_lines(output));
    }
    if is_error {
        // A failing test run leads with its totals; anything else with how
        // it exited.
        let exit = test_summary(output)
            .map(|s| format!("✗ {s}"))
            .or_else(|| {
                output
                    .lines()
                    .rev()
                    .find_map(|l| {
                        l.trim()
                            .strip_prefix("[exit ")
                            .and_then(|r| r.strip_suffix(']'))
                    })
                    .map(|c| format!("✗ exit {c}"))
            })
            .unwrap_or_else(|| "✗".into());
        return (exit, failure_lines(output));
    }
    // The part of a page a fetch returned, as the window says it.
    if let Some(note) = ryter_core::tools::result_note(tool, output) {
        return (note, String::new());
    }
    match tool {
        "write" => {
            let detail = if let Some(rest) = first.strip_prefix("created ") {
                format!("new · {}", rest.rsplit(" · ").next().unwrap_or(""))
            } else if let Some(rest) = first.strip_prefix("rewrote ") {
                format!("rewrote · {}", rest.rsplit(" · ").next().unwrap_or(""))
            } else {
                String::new()
            };
            (detail, String::new())
        }
        "search_replace" => (
            first
                .rsplit(" · ")
                .next()
                .filter(|d| d.starts_with('−'))
                .map(|d| d.trim_end_matches(" lines").to_string())
                .unwrap_or_default(),
            String::new(),
        ),
        "bash" => match test_summary(output) {
            // The test totals say it; the raw tail (`# duration_ms …`) doesn't.
            Some(s) => (format!("✓ {s}"), String::new()),
            None => (
                "✓".into(),
                last_lines(output, 2, |_| false)
                    .into_iter()
                    .map(|l| format!("  {l}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
        },
        // What the scout's reading came to and what the question cost,
        // from the line Ryter put under its answer: `✓ 3 reads · 1 search ·
        // $0.004`. The answer itself went to the model that asked.
        "scout" => (scout_detail(output, false), String::new()),
        // The project's own commands: its tests' totals when there are
        // any, otherwise that it went through. What Ryter told the model
        // about it is not the user's to read.
        "run_project" | "test" | "build" | "check" | "lint" | "format" => (
            match test_summary(output).or_else(|| verb_word(output)) {
                Some(s) => format!("✓ {s}"),
                None => "✓".into(),
            },
            String::new(),
        ),
        _ => (String::new(), String::new()),
    }
}

/// The scout row's detail from the line under its answer
/// (`[scout: 3 reads · 1 search · 2 rounds · grok-4.6 · $0.004]`): the
/// reading, not the rounds, the model or the cost, which is on `/spend`.
fn scout_detail(output: &str, failed: bool) -> String {
    let Some(line) = output.lines().rev().find_map(|l| {
        l.trim()
            .strip_prefix("[scout: ")
            .and_then(|r| r.strip_suffix(']'))
    }) else {
        return if failed { "✗" } else { "✓" }.into();
    };
    let parts: Vec<&str> = line.split(" · ").collect();
    let looked: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|p| {
            p.ends_with("read")
                || p.ends_with("reads")
                || p.contains("search")
                || p.contains("listing")
                || *p == "nothing read"
        })
        .collect();
    let stopped = output.starts_with("The scout stopped");
    let parts: Vec<&str> = looked;
    let mark = if failed {
        "✗"
    } else if stopped {
        "stopped"
    } else {
        "✓"
    };
    if parts.is_empty() {
        mark.to_string()
    } else {
        format!("{mark} {}", parts.join(" · "))
    }
}

/// The folded lookup line: `read 3 files · 2 searches · 1 listing`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lookups {
    /// Files read.
    pub reads: usize,
    /// `grep` / `glob` calls.
    pub searches: usize,
    /// Directory listings.
    pub listings: usize,
    /// The most recent thing looked at.
    pub last: String,
}

impl Lookups {
    /// Count one lookup.
    pub fn add(&mut self, tool: &str, target: &str) {
        self.add_many(tool, target, 1);
    }

    /// Count a lookup that looked at `n` things: a read of several files
    /// is that many reads (#126), `last` the last of them.
    pub fn add_many(&mut self, tool: &str, last: &str, n: usize) {
        match tool {
            "read_file" => self.reads += n,
            "list_dir" => self.listings += 1,
            _ => self.searches += 1,
        }
        self.last = last.to_string();
    }

    /// Lookups counted so far.
    pub fn count(&self) -> usize {
        self.reads + self.searches + self.listings
    }

    /// The row's label. One lookup reads plainly (`crates/…/mod.rs`); more
    /// become a count.
    pub fn label(&self) -> String {
        if self.count() == 1 {
            return self.last.clone();
        }
        let mut parts = Vec::new();
        let n =
            |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
        if self.reads > 0 {
            parts.push(format!("read {}", n(self.reads, "file", "files")));
        }
        if self.searches > 0 {
            parts.push(n(self.searches, "search", "searches"));
        }
        if self.listings > 0 {
            parts.push(n(self.listings, "listing", "listings"));
        }
        let mut s = parts.join(" · ");
        if !self.last.is_empty() {
            s.push_str(&format!("  ({})", self.last));
        }
        s
    }
}

/// What a turn did, for the line that closes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnTally {
    /// Files created.
    pub created: usize,
    /// Files changed (rewritten or edited), counted once each.
    pub changed: usize,
    /// Lines added / removed by edits and new files.
    pub plus: usize,
    /// Lines removed.
    pub minus: usize,
    /// Commands that exited 0.
    pub ok: usize,
    /// Commands that failed.
    pub failed: usize,
    /// Paths already counted.
    seen: Vec<String>,
}

impl TurnTally {
    /// Count a finished step.
    pub fn add(&mut self, tool: &str, target: &str, output: &str, is_error: bool) {
        let first = output.lines().next().unwrap_or("");
        let num = |s: &str| {
            s.chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
                .parse::<usize>()
                .unwrap_or(0)
        };
        match tool {
            // Stopped by the user: not a failure of the command.
            "bash" if is_error && output.trim() == "cancelled" => {}
            "bash" if is_error => self.failed += 1,
            "bash" => self.ok += 1,
            "write" if !is_error => {
                let lines = first.rsplit(" · ").next().unwrap_or("");
                let now = num(lines.split(" lines").next().unwrap_or(""));
                if first.starts_with("created ") {
                    self.created += 1;
                    self.seen.push(target.to_string());
                    self.plus += now;
                } else {
                    self.count_change(target);
                    let was = lines.split("(was ").nth(1).map(num).unwrap_or(0);
                    self.plus += now.saturating_sub(was);
                    self.minus += was.saturating_sub(now);
                }
            }
            "search_replace" if !is_error => {
                self.count_change(target);
                if let Some(d) = first.rsplit(" · ").next() {
                    let mut it = d.split_whitespace();
                    self.minus += it.next().map(num).unwrap_or(0);
                    self.plus += it.next().map(num).unwrap_or(0);
                }
            }
            _ => {}
        }
    }

    /// Count an edit from its measured diff: real line counts, where a
    /// rewrite's own summary only gives the file's length before and after.
    pub fn add_diff(&mut self, target: &str, diff: &ryter_core::diff::FileDiff) {
        if diff.created && !self.seen.iter().any(|s| s == target) {
            self.created += 1;
            self.seen.push(target.to_string());
        } else {
            self.count_change(target);
        }
        self.plus += diff.added;
        self.minus += diff.removed;
    }

    fn count_change(&mut self, target: &str) {
        if !self.seen.iter().any(|s| s == target) {
            self.seen.push(target.to_string());
            self.changed += 1;
        }
    }

    /// Nothing worth a closing line.
    pub fn is_empty(&self) -> bool {
        self.created + self.changed + self.ok + self.failed == 0
    }

    /// `9 files (6 new, 3 changed, +412 −18) · 4 commands (3 ok, 1 failed)`.
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        let files = self.created + self.changed;
        if files > 0 {
            let mut what = Vec::new();
            if self.created > 0 {
                what.push(format!("{} new", self.created));
            }
            if self.changed > 0 {
                what.push(format!("{} changed", self.changed));
            }
            what.push(format!("+{} −{}", self.plus, self.minus));
            parts.push(format!(
                "{files} file{} ({})",
                if files == 1 { "" } else { "s" },
                what.join(", ")
            ));
        }
        let cmds = self.ok + self.failed;
        if cmds > 0 {
            let status = if self.failed == 0 {
                format!("{} ok", self.ok)
            } else {
                format!("{} ok, {} failed", self.ok, self.failed)
            };
            parts.push(format!(
                "{cmds} command{} ({status})",
                if cmds == 1 { "" } else { "s" }
            ));
        }
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// grep's options and web_fetch's part of a page are on the row, in
    /// the words the window uses (the core's `with_flags` and
    /// `result_note`, which `tool_summary` uses for the window).
    #[test]
    fn search_and_fetch_rows_name_their_options() {
        let args = json!({"pattern": "TODO", "context": 3, "multiline": true});
        assert_eq!(target("grep", &args), "TODO (±3 lines · multiline)");
        assert_eq!(
            ryter_core::tool_summary("grep", &args),
            format!("grep {}", target("grep", &args))
        );
        assert_eq!(target("grep", &json!({"pattern": "TODO"})), "TODO");
        let args = json!({"url": "https://e.com/doc", "offset": 24000});
        assert_eq!(
            target("web_fetch", &args),
            "https://e.com/doc (from char 24000)"
        );
        assert_eq!(
            result(
                "web_fetch",
                "text\n\n[chars 24000–48000 of 95000; more at offset 48000]",
                false
            ),
            ("chars 24000–48000 of 95000".to_string(), String::new())
        );
        assert_eq!(result("web_fetch", "a short page", false).0, "");
    }

    #[test]
    fn results_say_what_happened() {
        assert_eq!(
            result("write", "created /p/app/db.js · 48 lines", false).0,
            "new · 48 lines"
        );
        assert_eq!(
            result("write", "rewrote /p/a.js · 50 lines (was 40)", false).0,
            "rewrote · 50 lines (was 40)"
        );
        assert_eq!(
            result("search_replace", "updated /p/a.js · −3 +7 lines", false).0,
            "−3 +7"
        );
        let (d, body) = result(
            "bash",
            "collected 12 items\n...\n===== 12 passed in 0.31s =====\n",
            false,
        );
        assert_eq!(d, "✓ 12 passed in 0.31s");
        assert!(body.is_empty(), "the summary says it: {body}");
        let (d, body) = result(
            "bash",
            "Error: listen EADDRINUSE: address already in use :::8080\n    at Server.listen\n[exit 1]",
            true,
        );
        assert_eq!(d, "✗ exit 1");
        assert!(body.starts_with("! Error: listen EADDRINUSE"), "{body}");
        assert!(!body.contains("[exit"));
        let (d, _) = result("bash", "Ran 5 tests in 0.002s\n\nOK", false);
        assert_eq!(d, "✓ Ran 5 tests in 0.002s");
        // node:test (TAP totals), as npm test printed it in a real run.
        let node = "# tests 12\n# suites 0\n# pass 12\n# fail 0\n# cancelled 0\n# todo 0\n# duration_ms 184.36\n";
        assert_eq!(
            result("bash", node, false),
            ("✓ 12 passed".to_string(), String::new())
        );
        let (d, _) = result("bash", "# pass 11\n# fail 1\n[exit 1]", true);
        assert_eq!(d, "✗ 11 passed, 1 failed");
        assert_eq!(
            test_summary("# pass 11\n# fail 1"),
            Some("11 passed, 1 failed".into())
        );
        assert_eq!(
            test_summary("  12 passing (40ms)\n"),
            Some("12 passing (40ms)".into())
        );
    }

    /// The scout's row says what it read, from the line Ryter wrote under
    /// its answer; the answer stays with the model that asked, and the
    /// cost is on `/spend`.
    #[test]
    fn a_scout_row_says_what_it_read() {
        let out = "main is in src/main.rs (src/main.rs:1).\n\n[scout: 3 reads · 1 search · 2 rounds · grok-4.6 · $0.004]";
        assert_eq!(
            result("scout", out, false),
            ("✓ 3 reads · 1 search".into(), String::new())
        );
        let out = "The scout stopped after 12 rounds before it answered. What it had:\n\nReading.\n\n[scout: 1 read · 12 rounds · grok-4.6 · $0.02]";
        assert_eq!(result("scout", out, false).0, "stopped 1 read");
        assert_eq!(result("scout", "no line", false).0, "✓");
        // Its own request failed: the same line, marked, and the failure
        // under it.
        let out = "The scout's request failed before it answered: provider: 404\n\nIt had nothing yet.\n\n[scout: nothing read · 1 round · grok-4.6 · $0.003]";
        let (d, body) = result("scout", out, true);
        assert_eq!(d, "✗ nothing read");
        assert!(body.contains("request failed"), "{body}");
    }

    /// A check's row says its count: `✗ 2 errors`, and `✓` when it passed.
    #[test]
    fn a_check_row_says_how_many_errors() {
        let out = "2 errors\n\nerror[E0308]: mismatched types\n --> src/main.rs:4:9\n\nerror: x\n --> src/a.rs:1:1";
        let (d, body) = result("run_project", out, true);
        assert_eq!(d, "✗ 2 errors");
        assert!(body.contains("error[E0308]"), "{body}");
        // A clean check says so, and a verb says its word under the command.
        assert_eq!(result("run_project", "passed", false).0, "✓ passed");
        assert_eq!(result("build", "$ cargo build\nbuilt", false).0, "✓ built");
        assert_eq!(result("lint", "$ cargo clippy\nclean", false).0, "✓ clean");
        assert_eq!(
            result(
                "format",
                "$ cargo fmt\nformatted 2 files:\na.rs\nb.rs",
                false
            )
            .0,
            "✓ formatted 2 files"
        );
        assert_eq!(
            result(
                "lint",
                "$ cargo clippy\n3 errors\n\nerror: x\n --> a.rs:1:1",
                true
            )
            .0,
            "✗ 3 errors"
        );
    }

    /// From a real run: the cause was above npm's closing boilerplate.
    #[test]
    fn a_failure_shows_its_cause_not_just_its_tail() {
        let npm = "npm error Missing script: \"lint\"\nnpm error\nnpm error Did you mean this?\nnpm error   npm link # Symlink a package folder\nnpm error\nnpm error To see a list of scripts, run:\nnpm error   npm run\nnpm error A complete log of this run can be found in: /home/u/.npm/_logs/x.log\n[exit 1]";
        let (_, body) = result("bash", npm, true);
        let lines: Vec<&str> = body.lines().collect();
        assert_eq!(lines[0], "! npm error Missing script: \"lint\"");
        assert_eq!(lines[1], "! …");
        assert!(lines.last().unwrap().contains("complete log"));
        assert!(!body.contains("[exit"));
    }

    #[test]
    fn an_edit_previews_what_goes_and_comes() {
        let args = json!({"path": "a.js", "old_string": "const q = req.query.q\n", "new_string": "const q = (req.query.q || '').trim()\nif (!q) return all()\n"});
        assert_eq!(
            edit_preview("search_replace", &args),
            "- const q = req.query.q\n+ const q = (req.query.q || '').trim()\n+ if (!q) return all()"
        );
        let long = json!({"old_string": "a\nb\nc\nd\ne", "new_string": "x"});
        assert!(edit_preview("search_replace", &long).contains("- … 2 more"));
        // From a real run: the model quoted two unchanged lines to add one.
        let ctx = json!({"old_string": "target/\n.DS_Store\n", "new_string": "target/\n.DS_Store\ndata/\n"});
        assert_eq!(edit_preview("search_replace", &ctx), "+ data/");
    }

    /// An edit's preview shows every replacement it makes, and a patch's
    /// row names its files (#127).
    #[test]
    fn several_edits_preview_and_a_patch_names_its_files() {
        let args = json!({"path": "a.rs", "edits": [
            {"old_string": "fn old()", "new_string": "fn new()"},
            {"old_string": "old();", "new_string": "new();"},
        ]});
        assert_eq!(
            edit_preview("search_replace", &args),
            "- fn old()\n- old();\n+ fn new()\n+ new();"
        );
        let patch =
            json!({"files": [{"path": "a.rs", "edits": []}, {"path": "b.rs"}, {"path": "c.rs"}]});
        assert_eq!(target("patch", &patch), "a.rs and 2 more files");
        assert_eq!(verb("patch"), "patch");
    }

    /// A read of several files is that many reads on the folded row, and
    /// its target names them (#126).
    #[test]
    fn a_read_of_several_files_counts_each() {
        let args = json!({"paths": ["src/a.rs", {"path": "src/b.rs", "offset": 4}, "c.md"]});
        assert_eq!(
            read_paths("read_file", &args).unwrap(),
            ["src/a.rs", "src/b.rs", "c.md"]
        );
        assert_eq!(target("read_file", &args), "src/a.rs and 2 more files");
        assert_eq!(
            target("read_file", &json!({"paths": ["a", "b"]})),
            "a and b"
        );
        assert_eq!(read_paths("read_file", &json!({"path": "a"})), None);
        let mut l = Lookups::default();
        l.add_many("read_file", "c.md", 3);
        l.add("grep", "TODO");
        assert_eq!(l.label(), "read 3 files · 1 search  (TODO)");
    }

    #[test]
    fn lookups_fold_and_turns_add_up() {
        let mut l = Lookups::default();
        l.add("read_file", "app/db.js");
        l.add("read_file", "app/x.js");
        l.add("grep", "TODO");
        assert_eq!(l.label(), "read 2 files · 1 search  (TODO)");
        let mut one = Lookups::default();
        one.add("read_file", "app/db.js");
        assert_eq!(one.label(), "app/db.js");
        let mut t = TurnTally::default();
        t.add("write", "a.js", "created /p/a.js · 48 lines", false);
        t.add(
            "write",
            "b.js",
            "rewrote /p/b.js · 50 lines (was 40)",
            false,
        );
        t.add(
            "search_replace",
            "b.js",
            "updated /p/b.js · −3 +7 lines",
            false,
        );
        t.add("bash", "npm test", "5 passed", false);
        t.add("bash", "docker up", "boom\n[exit 1]", true);
        assert_eq!(
            t.line(),
            "2 files (1 new, 1 changed, +65 −3) · 2 commands (1 ok, 1 failed)"
        );
    }
}
