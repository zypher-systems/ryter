//! Syntax highlighting both screens share (`R-SYN-*`): syntect parses, and
//! each run of a code block gets a [`Slot`] of the user's palette. The TUI
//! turns a slot into its theme's colour; the window into a CSS class
//! (`syn-keyword`) whose colour its stylesheet sets per theme.
//!
//! Bundled TextMate themes are deliberately unused: scope stacks map onto
//! palette slots, so highlighting always obeys the user's palette.

use std::sync::OnceLock;

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

/// Blocks at or over this many lines render unhighlighted (`R-SYN-06`).
pub const SKIP_LINES: usize = 2000;

/// A block with a line longer than this many bytes renders unhighlighted:
/// syntect's time grows faster than a line's length, and a minified bundle
/// on one line would hold the screen for seconds.
pub const SKIP_LINE_BYTES: usize = 4000;

/// A block over this many bytes in all renders unhighlighted, whatever its
/// lines.
pub const SKIP_BYTES: usize = 256 * 1024;

/// Whether `lines` are too many or too long to highlight: the screens show
/// them plain.
pub fn too_big(lines: &[String]) -> bool {
    lines.len() >= SKIP_LINES
        || lines.iter().any(|l| l.len() > SKIP_LINE_BYTES)
        || lines.iter().map(|l| l.len() + 1).sum::<usize>() > SKIP_BYTES
}

/// What a run of code is, as the palette colours it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// Plain code: the code colour.
    Code,
    /// Comments (italic).
    Comment,
    /// Strings and characters.
    String,
    /// Numbers and language constants.
    Number,
    /// Keywords and storage (bold).
    Keyword,
    /// Function names.
    Function,
    /// Types and classes.
    Type,
    /// Parameters and members.
    Variable,
    /// Punctuation.
    Punct,
    /// Tags, attributes, annotations.
    Attr,
    /// Invalid code: the error colour.
    Invalid,
    /// A diff's file and index lines (bold, dim).
    DiffMeta,
    /// A diff's `@@` hunk line.
    DiffHunk,
    /// An added line.
    DiffAdd,
    /// A removed line.
    DiffDel,
    /// A context line.
    DiffContext,
}

impl Slot {
    /// The slot's name: the window's CSS class is `syn-<name>`.
    pub fn name(self) -> &'static str {
        match self {
            Slot::Code => "code",
            Slot::Comment => "comment",
            Slot::String => "string",
            Slot::Number => "number",
            Slot::Keyword => "keyword",
            Slot::Function => "function",
            Slot::Type => "type",
            Slot::Variable => "variable",
            Slot::Punct => "punct",
            Slot::Attr => "attr",
            Slot::Invalid => "invalid",
            Slot::DiffMeta => "diff-meta",
            Slot::DiffHunk => "diff-hunk",
            Slot::DiffAdd => "diff-add",
            Slot::DiffDel => "diff-del",
            Slot::DiffContext => "diff-ctx",
        }
    }
}

/// One run of text in one slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// The text, without its line's newline.
    pub text: String,
    /// How it is coloured.
    pub slot: Slot,
}

/// Result of highlighting one code block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Highlighted {
    /// One row of runs per input line. A row is never empty: a blank line
    /// is one empty [`Slot::Code`] run.
    pub rows: Vec<Vec<Span>>,
    /// True when the block took the skip path.
    pub skipped: bool,
    /// Language actually used (`None` = plain text).
    pub lang: Option<String>,
}

static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();

/// The extended syntax set, loaded on first use.
pub fn syntax_set() -> &'static SyntaxSet {
    SYNTAXES.get_or_init(two_face::syntax::extra_newlines)
}

/// Find a syntax by fence token or file extension (case-insensitive).
pub fn resolve_lang(token: &str) -> Option<&'static SyntaxReference> {
    let t = token.trim().trim_start_matches('.');
    if t.is_empty() {
        return None;
    }
    let ss = syntax_set();
    let lower = t.to_ascii_lowercase();
    let alias = match lower.as_str() {
        "rs" => "rust",
        "py" => "python",
        "sh" | "shell" | "zsh" => "bash",
        "js" => "javascript",
        "ts" => "typescript",
        "yml" => "yaml",
        "md" => "markdown",
        "txt" | "text" | "plain" => return None,
        other => other,
    };
    ss.find_syntax_by_token(alias)
        .or_else(|| ss.find_syntax_by_extension(alias))
        .or_else(|| ss.find_syntax_by_token(t))
}

/// Language token from a path (`src/main.rs` → `rs`), for `R-SYN-04`.
pub fn lang_from_path(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    let ext = name.rsplit_once('.').map(|(_, e)| e)?;
    if ext.is_empty() || ext.len() > 12 {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// The slot for the innermost mapped scope on the stack (`R-SYN-03`).
pub fn scope_slot(stack: &[Scope]) -> Slot {
    for scope in stack.iter().rev() {
        if let Some(slot) = map_scope(&scope.build_string()) {
            return slot;
        }
    }
    Slot::Code
}

fn map_scope(scope: &str) -> Option<Slot> {
    // (prefix, slot). Longest matching prefix wins within one scope.
    const TABLE: &[(&str, Slot)] = &[
        ("comment", Slot::Comment),
        ("string", Slot::String),
        ("constant.character", Slot::String),
        ("constant.numeric", Slot::Number),
        ("constant.language", Slot::Number),
        ("keyword", Slot::Keyword),
        ("storage", Slot::Keyword),
        ("storage.type", Slot::Type),
        ("entity.name.function", Slot::Function),
        ("support.function", Slot::Function),
        ("entity.name.type", Slot::Type),
        ("entity.name.class", Slot::Type),
        ("support.type", Slot::Type),
        ("variable.parameter", Slot::Variable),
        ("variable.other.member", Slot::Variable),
        ("punctuation", Slot::Punct),
        ("meta.brace", Slot::Punct),
        ("entity.name.tag", Slot::Attr),
        ("meta.attribute", Slot::Attr),
        ("meta.annotation", Slot::Attr),
        ("invalid", Slot::Invalid),
    ];
    let mut best: Option<(usize, Slot)> = None;
    for (prefix, slot) in TABLE {
        let hit = scope == *prefix
            || scope
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('.'));
        if hit && best.is_none_or(|(len, _)| prefix.len() > len) {
            best = Some((prefix.len(), *slot));
        }
    }
    best.map(|(_, slot)| slot)
}

fn plain(lines: &[String]) -> Vec<Vec<Span>> {
    lines
        .iter()
        .map(|l| {
            vec![Span {
                text: l.clone(),
                slot: Slot::Code,
            }]
        })
        .collect()
}

/// Highlight a block. `lang` is the fence token; `hint` is a file extension
/// guessed from a preceding tool row or the file's name (`R-SYN-04`).
pub fn highlight(lang: Option<&str>, hint: Option<&str>, lines: &[String]) -> Highlighted {
    if too_big(lines) {
        return Highlighted {
            rows: plain(lines),
            skipped: true,
            lang: lang.map(str::to_string),
        };
    }
    let token = lang.map(str::trim).filter(|s| !s.is_empty());
    if matches!(token, Some("diff" | "patch" | "udiff")) {
        return Highlighted {
            rows: lines
                .iter()
                .map(|l| {
                    vec![Span {
                        text: l.clone(),
                        slot: diff_slot(l),
                    }]
                })
                .collect(),
            skipped: false,
            lang: Some("diff".into()),
        };
    }
    let syntax = token
        .and_then(resolve_lang)
        .or_else(|| hint.and_then(resolve_lang));
    let Some(syntax) = syntax else {
        return Highlighted {
            rows: plain(lines),
            skipped: false,
            lang: None,
        };
    };
    let ss = syntax_set();
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut rows = Vec::with_capacity(lines.len());
    for line in lines {
        let mut with_nl = line.clone();
        with_nl.push('\n');
        let ops = match state.parse_line(&with_nl, ss) {
            Ok(ops) => ops,
            Err(_) => {
                rows.push(vec![Span {
                    text: line.clone(),
                    slot: Slot::Code,
                }]);
                continue;
            }
        };
        let mut row: Vec<Span> = Vec::new();
        let mut last = 0usize;
        for (idx, op) in &ops {
            let idx = (*idx).min(line.len());
            if idx > last {
                push_run(&mut row, &line[last..idx], scope_slot(stack.as_slice()));
                last = idx;
            }
            let _ = stack.apply(op);
        }
        if last < line.len() {
            push_run(&mut row, &line[last..], scope_slot(stack.as_slice()));
        }
        if row.is_empty() {
            row.push(Span {
                text: String::new(),
                slot: Slot::Code,
            });
        }
        rows.push(row);
    }
    Highlighted {
        rows,
        skipped: false,
        lang: Some(syntax.name.to_ascii_lowercase()),
    }
}

fn push_run(row: &mut Vec<Span>, text: &str, slot: Slot) {
    if text.is_empty() {
        return;
    }
    match row.last_mut() {
        Some(s) if s.slot == slot => s.text.push_str(text),
        _ => row.push(Span {
            text: text.to_string(),
            slot,
        }),
    }
}

/// `R-SYN-07`: diff colouring independent of syntect.
pub fn diff_slot(line: &str) -> Slot {
    if line.starts_with("+++") || line.starts_with("---") {
        Slot::DiffMeta
    } else if line.starts_with("@@") {
        Slot::DiffHunk
    } else if line.starts_with('+') {
        Slot::DiffAdd
    } else if line.starts_with('-') {
        Slot::DiffDel
    } else if line.starts_with("diff ") || line.starts_with("index ") {
        Slot::DiffMeta
    } else {
        Slot::DiffContext
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(str::to_string).collect()
    }

    #[test]
    fn a_rust_block_has_three_or_more_slots_and_keeps_its_text() {
        let src = lines(
            "// a comment\nfn main() {\n    let x: u32 = 42;\n    println!(\"hi {}\", x);\n}\n",
        );
        let h = highlight(Some("rust"), None, &src);
        assert!(!h.skipped);
        assert_eq!(h.lang.as_deref(), Some("rust"));
        let slots: HashSet<Slot> = h.rows.iter().flatten().map(|s| s.slot).collect();
        assert!(slots.len() >= 3, "{slots:?}");
        assert!(h.rows[0].iter().any(|s| s.slot == Slot::Comment));
        assert!(slots.contains(&Slot::Keyword), "{slots:?}");
        assert!(slots.contains(&Slot::Number), "{slots:?}");
        assert!(slots.contains(&Slot::String), "{slots:?}");
        // Nothing is lost or added: each row's runs are its line.
        for (row, line) in h.rows.iter().zip(&src) {
            let joined: String = row.iter().map(|s| s.text.as_str()).collect();
            assert_eq!(&joined, line);
        }
    }

    #[test]
    fn diff_lines_take_the_diff_slots() {
        let h = highlight(
            Some("diff"),
            None,
            &lines("--- a\n+++ b\n@@ -1 +1 @@\n-old\n+new\n ctx"),
        );
        let slots: Vec<Slot> = h.rows.iter().map(|r| r[0].slot).collect();
        assert_eq!(
            slots,
            [
                Slot::DiffMeta,
                Slot::DiffMeta,
                Slot::DiffHunk,
                Slot::DiffDel,
                Slot::DiffAdd,
                Slot::DiffContext
            ]
        );
    }

    #[test]
    fn unknown_language_is_plain_and_a_hint_is_used() {
        let h = highlight(Some("no-such-lang-xyz"), None, &lines("hello\nworld"));
        assert_eq!(h.rows.len(), 2);
        assert!(h.lang.is_none());
        assert!(h.rows.iter().flatten().all(|s| s.slot == Slot::Code));
        let h = highlight(None, Some("rs"), &lines("fn x() {}"));
        assert_eq!(h.lang.as_deref(), Some("rust"));
        // A blank line is one empty run, never an empty row.
        let h = highlight(Some("rust"), None, &["".to_string()]);
        assert_eq!(
            h.rows,
            vec![vec![Span {
                text: String::new(),
                slot: Slot::Code
            }]]
        );
    }

    #[test]
    fn a_huge_block_takes_the_skip_path() {
        let src: Vec<String> = (0..SKIP_LINES)
            .map(|i| format!("let x{i} = {i};"))
            .collect();
        let h = highlight(Some("rust"), None, &src);
        assert!(h.skipped);
        assert!(
            h.rows
                .iter()
                .all(|r| r.len() == 1 && r[0].slot == Slot::Code)
        );
    }

    #[test]
    fn a_long_line_or_a_large_block_is_not_highlighted() {
        // A minified bundle: one line, far past the line limit.
        let bundle = vec!["var a=1;".repeat(SKIP_LINE_BYTES / 8 + 1)];
        let start = std::time::Instant::now();
        let h = highlight(None, Some("js"), &bundle);
        assert!(h.skipped);
        assert_eq!(h.rows.len(), 1);
        assert_eq!(h.rows[0].len(), 1);
        assert_eq!(h.rows[0][0].text, bundle[0]);
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        // Many short lines, under the line count, over the byte limit.
        let big: Vec<String> = (0..1000).map(|i| format!("// {i:0>300}")).collect();
        assert!(big.len() < SKIP_LINES);
        assert!(highlight(Some("rust"), None, &big).skipped);
        // A line at the limit is still highlighted.
        let edge = vec![format!("let s = \"{}\";", "x".repeat(SKIP_LINE_BYTES - 12))];
        assert!(edge[0].len() <= SKIP_LINE_BYTES);
        assert!(!highlight(Some("rust"), None, &edge).skipped);
    }

    #[test]
    fn scope_mapping_prefers_the_longest_prefix() {
        let s = Scope::new("storage.type.rust").unwrap();
        assert_eq!(scope_slot(&[s]), Slot::Type);
        let s = Scope::new("storage.modifier.rust").unwrap();
        assert_eq!(scope_slot(&[s]), Slot::Keyword);
        // A prefix matches whole parts only: `stringy` is not a string.
        assert_eq!(map_scope("stringy.thing"), None);
        assert_eq!(
            lang_from_path("crates/x/src/main.rs").as_deref(),
            Some("rs")
        );
        assert_eq!(lang_from_path("Makefile"), None);
    }

    #[test]
    fn slot_names_are_distinct() {
        let all = [
            Slot::Code,
            Slot::Comment,
            Slot::String,
            Slot::Number,
            Slot::Keyword,
            Slot::Function,
            Slot::Type,
            Slot::Variable,
            Slot::Punct,
            Slot::Attr,
            Slot::Invalid,
            Slot::DiffMeta,
            Slot::DiffHunk,
            Slot::DiffAdd,
            Slot::DiffDel,
            Slot::DiffContext,
        ];
        let names: HashSet<&str> = all.iter().map(|s| s.name()).collect();
        assert_eq!(names.len(), all.len());
    }
}
