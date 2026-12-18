//! `Ctrl+F` (0.76.0): find a word in the open conversation and jump from
//! one match to the next.
//!
//! The matches are what `ryter_core::search::find` finds in what the user
//! typed and the model answered, the same messages `/sessions` searches;
//! tool rows and notices are not searched. The chat highlights each match
//! it draws, the one the bar is on in the warn colour, and a jump scrolls
//! that one into sight (opening its turn when it is folded).

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::action::Action;
use crate::chat::MessageKind;
use crate::keymap::{self, Ctx};
use crate::theme::Theme;
use crate::view::View;

/// The find bar's state.
#[derive(Debug, Clone, Default)]
pub struct FindBar {
    /// What is looked for.
    pub query: String,
    /// Keys go into the query; otherwise `n`/`N` step.
    pub editing: bool,
    /// The match the bar is on: the message's id, and which of its
    /// matches (0 is the first).
    pub current: Option<(u64, usize)>,
    /// The next frame brings the current match into sight.
    pub reveal: bool,
    /// The current match's document row, from the last layout.
    pub row: Cell<Option<usize>>,
}

/// One match in the open conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    /// The message's id.
    pub id: u64,
    /// Its turn.
    pub turn: u64,
    /// Which of the message's matches it is.
    pub nth: usize,
    /// Whether `/sessions`' search finds it too: not in a message said
    /// aside (a steering note, the compaction's extract).
    pub indexed: bool,
}

/// Whether `Ctrl+F` reads message `kind`: the user's words and the
/// model's answers, as the sessions' search does.
pub fn searched(kind: &MessageKind) -> bool {
    matches!(kind, MessageKind::User | MessageKind::Assistant { .. })
}

/// Every match of `query` in the conversation, oldest first.
pub fn matches(view: &View, query: &str) -> Vec<Match> {
    let msgs: Vec<&crate::chat::Message> = view
        .messages
        .iter()
        .filter(|m| searched(&m.kind) && !m.body.trim().is_empty())
        .collect();
    let texts: Vec<&str> = msgs.iter().map(|m| m.body.as_str()).collect();
    let mut out: Vec<Match> = Vec::new();
    for f in ryter_core::search::find(&texts, query) {
        let m = msgs[f.message];
        let nth = out.iter().rev().take_while(|x| x.id == m.id).count();
        out.push(Match {
            id: m.id,
            turn: m.turn,
            nth,
            indexed: !m.meta.aside,
        });
    }
    out
}

/// Where the bar is: the current match's place in the list (1 is the
/// first) and how many there are.
pub fn position(view: &View) -> (Option<usize>, usize) {
    let Some(f) = &view.find else {
        return (None, 0);
    };
    let all = matches(view, &f.query);
    let at = f
        .current
        .and_then(|(id, nth)| all.iter().position(|m| m.id == id && m.nth == nth));
    (at.map(|i| i + 1), all.len())
}

/// The turn the current match is in: shown whole, though folded.
pub fn open_turn(view: &View) -> Option<u64> {
    let (id, _) = view.find.as_ref()?.current?;
    view.messages.iter().find(|m| m.id == id).map(|m| m.turn)
}

/// `Ctrl+F`: open the bar, or go back to typing in it.
pub fn open(view: &mut View) {
    match &mut view.find {
        Some(f) => f.editing = true,
        None => {
            view.find = Some(FindBar {
                editing: true,
                ..FindBar::default()
            });
        }
    }
}

/// Open the bar on `query` at its `nth` match (0 is the first) as
/// `/sessions`' search counts them: a session opened from a search hit
/// shows the word it was found by, on the match the hit showed. Matches
/// that search does not see (a steering note, the compaction's extract)
/// are still the bar's, but are not counted.
pub fn open_at(view: &mut View, query: &str, nth: usize) {
    view.find = Some(FindBar {
        query: query.trim().to_string(),
        editing: false,
        ..FindBar::default()
    });
    let all = matches(view, query);
    let indexed: Vec<&Match> = all.iter().filter(|m| m.indexed).collect();
    let pick = indexed
        .get(nth)
        .or(indexed.last())
        .copied()
        .or(all.last())
        .copied();
    if let Some(f) = view.find.as_mut() {
        f.current = pick.map(|m| (m.id, m.nth));
        f.reveal = pick.is_some();
    }
}

/// Close the bar: the highlights go with it.
pub fn close(view: &mut View) {
    view.find = None;
}

/// The query changed: on to its newest match, which is nearest the end
/// of the conversation, where the eye is.
fn requery(view: &mut View) {
    let Some(q) = view.find.as_ref().map(|f| f.query.clone()) else {
        return;
    };
    let pick = matches(view, &q).last().copied();
    if let Some(f) = view.find.as_mut() {
        f.current = pick.map(|m| (m.id, m.nth));
        f.reveal = pick.is_some();
    }
}

/// Jump `dir` matches on (1 next, -1 previous), round the ends.
pub fn step(view: &mut View, dir: isize) {
    let Some(q) = view.find.as_ref().map(|f| f.query.clone()) else {
        return;
    };
    let all = matches(view, &q);
    if all.is_empty() {
        if !q.trim().is_empty() {
            view.flash(format!("no match for \u{201c}{}\u{201d}", q.trim()));
        }
        return;
    }
    let n = all.len() as isize;
    let at = view
        .find
        .as_ref()
        .and_then(|f| f.current)
        .and_then(|(id, nth)| all.iter().position(|m| m.id == id && m.nth == nth));
    let next = match at {
        Some(i) => (i as isize + dir).rem_euclid(n),
        None if dir < 0 => n - 1,
        None => 0,
    } as usize;
    if let Some(f) = view.find.as_mut() {
        f.current = Some((all[next].id, all[next].nth));
        f.reveal = true;
    }
}

/// A key while the bar is open and no panel is. `None` lets it go on to
/// the chat's scroll keys; every other key is the bar's, so nothing typed
/// for it lands in the prompt.
pub fn key(view: &mut View, key: KeyEvent) -> Option<Action> {
    let f = view.find.as_ref()?;
    let editing = f.editing;
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Char('f') if ctrl => {
            open(view);
            return Some(Action::None);
        }
        KeyCode::Enter => {
            step(view, if shift || alt { -1 } else { 1 });
            if let Some(f) = view.find.as_mut() {
                f.editing = false;
            }
            return Some(Action::None);
        }
        // Plain arrows only: Shift (a line), Ctrl (a turn) and Alt (an
        // edit to pick) go on to the chat's scroll keys.
        KeyCode::Down if key.modifiers.is_empty() => {
            step(view, 1);
            return Some(Action::None);
        }
        KeyCode::Up if key.modifiers.is_empty() => {
            step(view, -1);
            return Some(Action::None);
        }
        _ => {}
    }
    if keymap::lookup(Ctx::Scroll, key).is_some() {
        return None;
    }
    let typed = |c: char| !ctrl && !alt && !c.is_control();
    match key.code {
        KeyCode::Char('n') if !editing && !ctrl && !alt => step(view, 1),
        KeyCode::Char('N') if !editing && !ctrl && !alt => step(view, -1),
        KeyCode::Char('u') if ctrl => {
            if let Some(f) = view.find.as_mut() {
                f.query.clear();
                f.editing = true;
            }
            requery(view);
        }
        KeyCode::Char(c) if typed(c) => {
            if let Some(f) = view.find.as_mut() {
                f.query.push(c);
                f.editing = true;
            }
            requery(view);
        }
        KeyCode::Backspace => {
            if let Some(f) = view.find.as_mut() {
                f.query.pop();
                f.editing = true;
            }
            requery(view);
        }
        _ => {}
    }
    Some(Action::None)
}

/// Bring a jump's match into sight, laying the chat out at the size it
/// was last drawn (`chat`): run before the frame is drawn.
pub fn settle(view: &mut View, chat: Rect, theme: Theme) {
    if !view.find.as_ref().is_some_and(|f| f.reveal) || chat.height == 0 {
        return;
    }
    let width = usize::from(chat.width).saturating_sub(2).max(12);
    let (row, doc_rows) =
        crate::chat::layout::find_row(view, width, usize::from(chat.height), theme);
    if let Some(f) = view.find.as_mut() {
        f.reveal = false;
    }
    if let Some(row) = row {
        // The turn may have opened: the jump measures against the
        // document as it is now.
        let busy = view.busy;
        view.scroll
            .show(row, doc_rows, usize::from(chat.height), busy);
    }
}

/// The look of a match: the current one in the warn colour, the rest on
/// the selection's tint.
fn styles(theme: Theme) -> (Style, Style) {
    (
        Style::default()
            .fg(theme.bg)
            .bg(theme.warn)
            .add_modifier(Modifier::BOLD),
        Style::default()
            .bg(theme.selection_bg)
            .add_modifier(Modifier::UNDERLINED),
    )
}

/// Mark the matches of `query` in the rendered rows of one message whose
/// text is `body`. `from` skips its header row. Returns the rows, and the
/// row (within them) where its `current`th match starts, when that was
/// drawn.
///
/// The rows are read as one text without their spaces, so a match the
/// wrapping split over two rows is found (and marked on both). The bar
/// counts the matches in `body`, so the current one is marked only when
/// the rows hold as many as the body does: when the markdown hid one (a
/// link's address) there is no telling which drawn match is which, and
/// none is marked as current (the jump goes to the message's top).
pub fn mark(
    lines: &[Line<'static>],
    from: usize,
    body: &str,
    query: &str,
    current: Option<usize>,
    theme: Theme,
) -> (Vec<Line<'static>>, Option<usize>) {
    let (now, other) = styles(theme);
    let bare: String = query.chars().filter(|c| !c.is_whitespace()).collect();
    if bare.is_empty() {
        return (lines.to_vec(), None);
    }
    // Every drawn character but the spaces, and where it is: its row, and
    // its place in that row's text.
    let mut joined = String::new();
    let mut place: Vec<(usize, usize)> = Vec::new();
    for (i, line) in lines.iter().enumerate().skip(from) {
        let chars = line.spans.iter().flat_map(|s| s.content.chars());
        for (col, c) in chars.enumerate() {
            if !c.is_whitespace() {
                joined.push(c);
                place.push((i, col));
            }
        }
    }
    let drawn = ryter_core::search::find_in(&joined, &bare);
    let in_body = ryter_core::search::find_in(body, query).len();
    let body_bare: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    let aligned =
        drawn.len() == in_body && ryter_core::search::find_in(&body_bare, &bare).len() == in_body;
    let current = current.filter(|_| aligned);
    let mut ranges: Vec<Vec<(std::ops::Range<usize>, Style)>> = vec![Vec::new(); lines.len()];
    let mut at = None;
    for (k, r) in drawn.iter().enumerate() {
        let style = if Some(k) == current {
            at = Some(place[r.start].0);
            now
        } else {
            other
        };
        // One range a row, from the match's first character there to its
        // last (the spaces between its words with them).
        let mut row: Option<(usize, usize, usize)> = None;
        for &(i, col) in &place[r.clone()] {
            match row {
                Some((ri, a, _)) if ri == i => row = Some((ri, a, col)),
                Some((ri, a, b)) => {
                    ranges[ri].push((a..b + 1, style));
                    row = Some((i, col, col));
                }
                None => row = Some((i, col, col)),
            }
        }
        if let Some((ri, a, b)) = row {
            ranges[ri].push((a..b + 1, style));
        }
    }
    let out = lines
        .iter()
        .zip(&ranges)
        .map(|(line, r)| {
            if r.is_empty() {
                line.clone()
            } else {
                paint(line, r)
            }
        })
        .collect();
    (out, at)
}

/// `line` with the characters in each range restyled.
fn paint(line: &Line<'static>, ranges: &[(std::ops::Range<usize>, Style)]) -> Line<'static> {
    let style_at = |i: usize| ranges.iter().find(|(r, _)| r.contains(&i)).map(|(_, s)| *s);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut pos = 0usize;
    for span in &line.spans {
        let mut buf = String::new();
        let mut cur: Option<Style> = None;
        for c in span.content.chars() {
            let mark = style_at(pos);
            if mark != cur && !buf.is_empty() {
                let st = cur.map_or(span.style, |m| span.style.patch(m));
                spans.push(Span::styled(std::mem::take(&mut buf), st));
            }
            cur = mark;
            buf.push(c);
            pos += 1;
        }
        if !buf.is_empty() {
            let st = cur.map_or(span.style, |m| span.style.patch(m));
            spans.push(Span::styled(buf, st));
        }
    }
    let mut out = line.clone();
    out.spans = spans;
    out
}

/// The bar, one row: what is looked for and where the jump is.
pub fn bar(view: &View, width: usize, theme: Theme) -> (Line<'static>, Option<u16>) {
    let Some(f) = &view.find else {
        return (Line::default(), None);
    };
    let (at, n) = position(view);
    let count = if f.query.trim().is_empty() {
        String::new()
    } else if n == 0 {
        "no match".into()
    } else {
        match at {
            Some(i) => format!("{i} of {n}"),
            None => format!("{n} matches"),
        }
    };
    let keys = if f.editing {
        "enter next · ⇧enter previous · esc close"
    } else {
        "n next · N previous · type to change · esc close"
    };
    let bg = theme.panel_bg;
    let label = " find ";
    let q = crate::chat::wrap::truncate(&f.query, width.saturating_sub(40).max(8));
    let right = format!("{count}   {keys} ");
    let used = crate::chat::wrap::width(label) + crate::chat::wrap::width(&q) + 1;
    let right = crate::chat::wrap::truncate(&right, width.saturating_sub(used + 1));
    let gap = width.saturating_sub(used + crate::chat::wrap::width(&right));
    let caret = f
        .editing
        .then(|| u16::try_from(crate::chat::wrap::width(label) + crate::chat::wrap::width(&q)).ok())
        .flatten();
    let line = Line::from(vec![
        Span::styled(
            label.to_string(),
            Style::default()
                .fg(theme.accent)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(q, Style::default().fg(theme.fg).bg(bg)),
        Span::styled(" ".repeat(gap + 1), Style::default().bg(bg)),
        Span::styled(right, Style::default().fg(theme.dim).bg(bg)),
    ]);
    (line, caret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn painting_splits_spans_at_the_match() {
        let line = Line::from(vec![Span::raw("the Parser "), Span::raw("parses")]);
        let (out, at) = mark(
            &[line],
            0,
            "the Parser parses",
            "pars",
            Some(1),
            Theme::truecolor_dark(),
        );
        let text: Vec<&str> = out[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, vec!["the ", "Pars", "er ", "pars", "es"]);
        assert_eq!(at, Some(0));
        let (now, other) = styles(Theme::truecolor_dark());
        assert_eq!(out[0].spans[1].style, Style::default().patch(other));
        assert_eq!(out[0].spans[3].style, Style::default().patch(now));
    }

    #[test]
    fn the_header_row_is_not_marked() {
        let lines = vec![Line::from("you"), Line::from("you said")];
        let (out, at) = mark(
            &lines,
            1,
            "you said",
            "you",
            Some(0),
            Theme::truecolor_dark(),
        );
        assert_eq!(out[0].spans.len(), 1);
        assert_eq!(at, Some(1));
    }

    #[test]
    fn a_match_split_by_the_wrapping_is_the_one_marked() {
        let (now, other) = styles(Theme::truecolor_dark());
        let body = "yyyparserzz then parser there";
        let lines = vec![
            Line::from("model"),
            Line::from("yyyp"),
            Line::from("arserzz then parser"),
            Line::from("there"),
        ];
        let (out, at) = mark(&lines, 1, body, "parser", Some(0), Theme::truecolor_dark());
        assert_eq!(at, Some(1), "the first match starts on the first row");
        assert_eq!(out[1].spans[1].content, "p");
        assert_eq!(out[1].spans[1].style, Style::default().patch(now));
        assert_eq!(out[2].spans[0].content, "arser");
        assert_eq!(out[2].spans[0].style, Style::default().patch(now));
        let second = out[2].spans.iter().find(|s| s.content == "parser").unwrap();
        assert_eq!(second.style, Style::default().patch(other));
    }

    #[test]
    fn a_match_the_markdown_hid_marks_none_as_current() {
        let (now, _) = styles(Theme::truecolor_dark());
        let body = "[docs](https://x/parser) and the parser";
        let lines = vec![Line::from("model"), Line::from("docs and the parser")];
        let (out, at) = mark(&lines, 1, body, "parser", Some(0), Theme::truecolor_dark());
        assert_eq!(at, None, "no telling which one is the bar's");
        assert!(
            out[1]
                .spans
                .iter()
                .all(|s| s.style != Style::default().patch(now))
        );
        assert!(out[1].spans.iter().any(|s| s.content == "parser"));
    }
}
