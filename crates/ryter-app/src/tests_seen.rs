//! What a turn's tests said, for the receipt a commit carries: the latest
//! test result, and whether files changed after it.

/// The latest test result a session saw, and whether the model edited
/// files after it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestsSeen {
    /// `✓ 13 passed`, `✗ 11 passed, 1 failed`.
    pub last: Option<String>,
    /// Files changed after it.
    pub stale: bool,
}

impl TestsSeen {
    /// A tool call finished: a command whose output has a test count is the
    /// new result; an edit after one makes it stale.
    pub fn saw(&mut self, tool: &str, output: &str, is_error: bool) {
        match tool {
            "bash" => {
                if let Some(s) = test_summary(output) {
                    let mark = if is_error { '✗' } else { '✓' };
                    self.last = Some(format!("{mark} {s}"));
                    self.stale = false;
                }
            }
            "write" | "search_replace" | "patch" | "edits" if !is_error && self.last.is_some() => {
                self.stale = true;
            }
            _ => {}
        }
    }

    /// A commit was made: what came before it is the commit's.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Test-runner summaries worth lifting out of a command's output.
pub fn test_summary(output: &str) -> Option<String> {
    // node:test prints TAP totals: `# pass 12` / `# fail 0`.
    let tap = |key: &str| {
        output.lines().rev().find_map(|l| {
            l.trim()
                .strip_prefix(key)
                .and_then(|n| n.trim().parse::<u64>().ok())
        })
    };
    if let Some(pass) = tap("# pass ") {
        return Some(match tap("# fail ").filter(|f| *f > 0) {
            Some(fail) => format!("{pass} passed, {fail} failed"),
            None => format!("{pass} passed"),
        });
    }
    // A check's report leads with its count: `2 errors`, or `passed`; a
    // verb's leads with the command it ran.
    if let Some(first) = output.lines().map(str::trim).find(|l| !l.starts_with("$ ")) {
        let (n, word) = first.split_once(' ').unwrap_or(("", ""));
        if n.chars().all(|c| c.is_ascii_digit())
            && !n.is_empty()
            && matches!(word, "error" | "errors")
        {
            return Some(first.to_string());
        }
    }
    let found = output.lines().rev().map(str::trim).find(|l| {
        let low = l.to_ascii_lowercase();
        (low.contains(" passed")
            || low.contains(" failed")
            || low.contains(" passing")
            || low.contains(" failing"))
            && low.chars().any(|c| c.is_ascii_digit())
            || low.starts_with("ran ") && low.contains(" test")
            || low.starts_with("tests:") && low.contains("passed")
            || low.starts_with("test result:")
    })?;
    let clean: String = found
        .trim_matches(|c: char| c == '=' || c == '-' || c.is_whitespace())
        .chars()
        .take(60)
        .collect();
    Some(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_counts_are_read_from_several_runners() {
        assert_eq!(
            test_summary("# pass 11\n# fail 1"),
            Some("11 passed, 1 failed".into())
        );
        assert_eq!(
            test_summary("  12 passing (40ms)\n"),
            Some("12 passing (40ms)".into())
        );
        assert_eq!(
            test_summary("test result: ok. 6 passed; 0 failed"),
            Some("test result: ok. 6 passed; 0 failed".into())
        );
        assert_eq!(test_summary("hello"), None);
    }

    /// The receipt's tests: the latest run, stale after an edit, cleared by
    /// a commit.
    #[test]
    fn the_latest_run_goes_stale_after_an_edit() {
        let mut t = TestsSeen::default();
        t.saw("write", "", false);
        assert_eq!(
            t,
            TestsSeen::default(),
            "an edit before any test is nothing"
        );
        t.saw("bash", "test result: ok. 3 passed; 0 failed", false);
        assert_eq!(
            t.last.as_deref(),
            Some("✓ test result: ok. 3 passed; 0 failed")
        );
        assert!(!t.stale);
        t.saw("search_replace", "", false);
        assert!(t.stale);
        t.saw("bash", "# pass 2\n# fail 1", true);
        assert_eq!(t.last.as_deref(), Some("✗ 2 passed, 1 failed"));
        assert!(!t.stale);
        t.clear();
        assert_eq!(t, TestsSeen::default());
    }
}
