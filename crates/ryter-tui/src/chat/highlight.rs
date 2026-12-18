//! Syntax highlighting: ryter-app's shared highlighter picks each run's
//! palette slot (`R-SYN-*`), and the theme colours it. The window colours
//! the same slots from its stylesheet, so both screens agree.

use ratatui::style::{Modifier, Style};
use ryter_app::highlight::{self as shared, Slot};

use super::wrap::Chunk;
use crate::theme::Theme;

pub use shared::{SKIP_LINES, lang_from_path};

/// Result of highlighting one code block.
#[derive(Debug, Clone, PartialEq)]
pub struct Highlighted {
    /// One row of styled runs per input line.
    pub rows: Vec<Vec<Chunk>>,
    /// True when the block took the skip path.
    pub skipped: bool,
    /// Language actually used (`None` = plain text).
    pub lang: Option<String>,
}

/// The theme's style for a palette slot (`R-SYN-03`, `R-SYN-07`).
pub fn slot_style(slot: Slot, theme: Theme) -> Style {
    let base = theme.code();
    match slot {
        Slot::Code => base,
        Slot::Comment => base.fg(theme.syn_comment).add_modifier(Modifier::ITALIC),
        Slot::String => base.fg(theme.syn_string),
        Slot::Number => base.fg(theme.syn_number),
        Slot::Keyword => base.fg(theme.syn_keyword).add_modifier(Modifier::BOLD),
        Slot::Function => base.fg(theme.syn_function),
        Slot::Type => base.fg(theme.syn_type),
        Slot::Variable => base.fg(theme.syn_variable),
        Slot::Punct => base.fg(theme.syn_punct),
        Slot::Attr => base.fg(theme.syn_attr),
        Slot::Invalid => base.fg(theme.error),
        Slot::DiffMeta => base.fg(theme.dim).add_modifier(Modifier::BOLD),
        Slot::DiffHunk => base.fg(theme.accent),
        Slot::DiffAdd => base.fg(theme.success),
        Slot::DiffDel => base.fg(theme.error),
        Slot::DiffContext => base.fg(theme.dim),
    }
}

/// Highlight a block. `lang` is the fence token; `hint` is a file extension
/// guessed from a preceding tool row (`R-SYN-04`).
pub fn highlight(
    lang: Option<&str>,
    hint: Option<&str>,
    lines: &[String],
    theme: Theme,
) -> Highlighted {
    let h = shared::highlight(lang, hint, lines);
    let rows = h
        .rows
        .into_iter()
        .map(|row| {
            let mut out: Vec<Chunk> = Vec::with_capacity(row.len());
            for span in row {
                let style = slot_style(span.slot, theme);
                // Two slots one theme colours alike (sixteen colours) are
                // one run.
                match out.last_mut() {
                    Some(c) if c.style == style => c.text.push_str(&span.text),
                    _ => out.push(Chunk::new(span.text, style)),
                }
            }
            out
        })
        .collect();
    Highlighted {
        rows,
        skipped: h.skipped,
        lang: h.lang,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;
    use std::collections::HashSet;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(str::to_string).collect()
    }

    #[test]
    fn rust_block_has_three_or_more_colors() {
        let t = Theme::truecolor_dark();
        let src = lines(
            "// a comment\nfn main() {\n    let x: u32 = 42;\n    println!(\"hi {}\", x);\n}\n",
        );
        let h = highlight(Some("rust"), None, &src, t);
        assert!(!h.skipped);
        let colors: HashSet<Option<Color>> = h.rows.iter().flatten().map(|c| c.style.fg).collect();
        assert!(colors.len() >= 3, "{colors:?}");
        // The comment row is italic in the comment slot.
        assert!(h.rows[0].iter().any(|c| c.style.fg == Some(t.syn_comment)));
    }

    #[test]
    fn diff_lines_use_success_and_error() {
        let t = Theme::truecolor_dark();
        let h = highlight(
            Some("diff"),
            None,
            &lines("--- a\n+++ b\n@@ -1 +1 @@\n-old\n+new\n ctx"),
            t,
        );
        assert_eq!(h.rows[3][0].style.fg, Some(t.error));
        assert_eq!(h.rows[4][0].style.fg, Some(t.success));
        assert_eq!(h.rows[2][0].style.fg, Some(t.accent));
        assert_eq!(h.rows[5][0].style.fg, Some(t.dim));
    }

    #[test]
    fn unknown_language_does_not_panic() {
        let t = Theme::truecolor_dark();
        let h = highlight(Some("no-such-lang-xyz"), None, &lines("hello\nworld"), t);
        assert_eq!(h.rows.len(), 2);
        assert!(h.lang.is_none());
        let h = highlight(None, Some("rs"), &lines("fn x() {}"), t);
        assert_eq!(h.lang.as_deref(), Some("rust"));
    }

    #[test]
    fn huge_block_takes_skip_path() {
        let t = Theme::truecolor_dark();
        let src: Vec<String> = (0..SKIP_LINES)
            .map(|i| format!("let x{i} = {i};"))
            .collect();
        let h = highlight(Some("rust"), None, &src, t);
        assert!(h.skipped);
        assert!(h.rows.iter().all(|r| r.len() == 1));
    }

    #[test]
    fn slots_take_the_theme_slots() {
        let t = Theme::truecolor_dark();
        assert_eq!(slot_style(Slot::Type, t).fg, Some(t.syn_type));
        assert_eq!(slot_style(Slot::Keyword, t).fg, Some(t.syn_keyword));
        assert!(
            slot_style(Slot::Keyword, t)
                .add_modifier
                .contains(Modifier::BOLD)
        );
        assert_eq!(slot_style(Slot::Code, t), t.code());
    }
}
