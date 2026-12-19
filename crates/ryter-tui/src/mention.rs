//! The list of project files that opens when `@` is typed in the composer
//! (#219). The files and their order come from `ryter_core::mention`, as
//! the window's list does. The running MCP servers' resources are offered
//! in it too, as `@server:uri` (0.79.0), ahead of the files once the query
//! names a server.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::chat::wrap;
use crate::panel::chrome::{Chrome, draw_frame};
use crate::theme::Theme;
use crate::view::View;
use ryter_core::mention::{self, Typing};

/// Files the list shows at most.
pub const ROWS: usize = 8;

/// The list, while a mention is being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Popup {
    /// The mention under the cursor.
    pub typing: Typing,
    /// What matches it, best first: the MCP resources (`server:uri`), then
    /// the files.
    pub matches: Vec<String>,
    /// How many of [`Self::matches`] are MCP resources, at its head.
    pub resources: usize,
    /// Highlighted row.
    pub selected: usize,
    /// The project is being walked: the matches may change.
    pub reading: bool,
    /// The index's count of ended walks when the matches were made.
    pub generation: u64,
}

/// Open, move or close the list after an edit or a cursor move.
pub fn refresh(view: &mut View) {
    let typing = if matches!(view.composer.mode, crate::composer::Mode::Normal)
        && view.panels.is_empty()
        && view.palette.is_none()
    {
        mention::typing_at(view.composer.text(), view.composer.cursor())
    } else {
        None
    };
    let Some(typing) = typing else {
        view.mention = None;
        view.mention_closed = None;
        return;
    };
    let resources = mention::rank_resources(&view.mcp_resources, &typing.query, ROWS);
    let root = view.workspace.clone();
    if root.is_none() && resources.is_empty() {
        view.mention = None;
        view.mention_closed = None;
        return;
    }
    // Esc closed the list for this mention: it stays closed until another.
    if view.mention_closed == Some(typing.start) {
        view.mention = None;
        return;
    }
    view.mention_closed = None;
    // The walk runs on a thread of its own: the keys never wait for it.
    // An old list is offered while it is walked again.
    let (files, reading, generation) = match &root {
        Some(root) => {
            let index = view
                .mention_index
                .get_or_insert_with(mention::FileIndex::new);
            let generation = index.generation();
            let found = index.matches(root, &typing.query, 50);
            (found.files, found.reading, generation)
        }
        None => (Vec::new(), false, 0),
    };
    let count = resources.len();
    let mut matches = resources;
    matches.extend(files);
    let selected = match &view.mention {
        Some(p) if p.typing.query == typing.query && p.typing.start == typing.start => {
            p.selected.min(matches.len().saturating_sub(1))
        }
        _ => 0,
    };
    view.mention = Some(Popup {
        typing,
        matches,
        resources: count,
        selected,
        reading,
        generation,
    });
}

/// The list again when a walk of the project has ended since it was made;
/// whether it was. The loop calls this between keys.
pub fn poll(view: &mut View) -> bool {
    let (Some(p), Some(index)) = (&view.mention, &view.mention_index) else {
        return false;
    };
    if p.generation == index.generation() {
        return false;
    }
    refresh(view);
    true
}

/// Move the highlight.
pub fn step(view: &mut View, delta: i32) {
    if let Some(p) = &mut view.mention {
        let n = p.matches.len();
        if n > 0 {
            p.selected = (p.selected as i32 + delta).rem_euclid(n as i32) as usize;
        }
    }
}

/// `Tab` or `Enter`: put the highlighted file in the mention. With no match
/// the list closes and the text stays as typed.
pub fn complete(view: &mut View) {
    let Some(p) = view.mention.take() else {
        return;
    };
    let Some(path) = p.matches.get(p.selected) else {
        view.mention_closed = Some(p.typing.start);
        return;
    };
    let (text, cursor) = mention::complete(view.composer.text(), &p.typing, path);
    view.composer.set_text(&text);
    view.composer.set_cursor(cursor);
}

/// `Esc`: close the list, keep the text.
pub fn close(view: &mut View) {
    if let Some(p) = view.mention.take() {
        view.mention_closed = Some(p.typing.start);
    }
}

/// Draw the list just above the composer, at its left edge.
pub fn draw(frame: &mut Frame, ground: Rect, composer_top: u16, view: &View, theme: Theme) {
    let Some(p) = &view.mention else {
        return;
    };
    let shown = p.matches.len().clamp(1, ROWS);
    // Rows: the files (or "no file matches"), the keys, the hint, the frame.
    let want =
        u16::try_from(shown + 2).unwrap_or(u16::MAX) + crate::panel::chrome::frame_rows(theme);
    let room = composer_top.saturating_sub(ground.y);
    if room < 4 || ground.width < 20 {
        return;
    }
    let height = want.min(room);
    let width = ground.width.min(72);
    let area = Rect {
        x: ground.x,
        y: composer_top - height,
        width,
        height,
    };
    view.covers.borrow_mut().push(area);
    if !crate::panel::chrome::slab(theme) {
        crate::panel::drop_shadow(frame, area, theme);
    }
    let inner = draw_frame(
        frame,
        area,
        &Chrome {
            title: if p.resources == 0 {
                "Files"
            } else if p.resources == p.matches.len() {
                "MCP resources"
            } else {
                "Files and MCP resources"
            }
            .into(),
            status: format!("{} shown", p.matches.len().min(ROWS)),
            legend: String::new(),
            border: theme.panel_border,
            heavy: false,
        },
        theme,
    );
    let w = usize::from(inner.width);
    let vis = usize::from(inner.height).saturating_sub(2).max(1);
    let first = (p.selected + 1).saturating_sub(vis.min(ROWS));
    let mut lines: Vec<Line> = Vec::new();
    if p.matches.is_empty() {
        let empty = if p.reading {
            " reading the project's files…".to_string()
        } else {
            format!(" no file matches \"{}\"", p.typing.query)
        };
        lines.push(Line::from(Span::styled(
            wrap::truncate(&empty, w),
            theme.panel_muted(),
        )));
    }
    for (i, path) in p.matches.iter().enumerate().skip(first).take(vis) {
        let selected = i == p.selected;
        let bg = if selected {
            theme.selection_bg
        } else {
            theme.panel_bg
        };
        let base = Style::default().fg(theme.fg).bg(bg);
        let mark = Style::default().fg(theme.accent).bg(bg);
        // A resource says its name too, where it is not its address.
        let name = if i < p.resources {
            view.mcp_resources
                .iter()
                .find(|r| r.mention() == *path)
                .filter(|r| !r.name.is_empty() && r.name != r.uri)
                .map(|r| format!("  {}", r.name))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let label = wrap::truncate(&format!("@{path}"), w.saturating_sub(2));
        let name = wrap::truncate(&name, w.saturating_sub(2 + wrap::width(&label)));
        let pad = w.saturating_sub(2 + wrap::width(&label) + wrap::width(&name));
        lines.push(Line::from(vec![
            Span::styled(if selected { "›" } else { " " }, mark),
            Span::styled(" ", base),
            Span::styled(
                label,
                if selected {
                    base.add_modifier(Modifier::BOLD)
                } else {
                    base
                },
            ),
            Span::styled(name, Style::default().fg(theme.dim).bg(bg)),
            Span::styled(" ".repeat(pad), base),
        ]));
    }
    // The last two rows: the keys, then what a mention can say.
    let foot: u16 = if inner.height >= 3 { 2 } else { 1 };
    let body = Rect {
        height: inner.height.saturating_sub(foot),
        ..inner
    };
    frame.render_widget(Paragraph::new(lines).style(theme.panel()), body);
    let mut foot_lines = vec![Line::from(Span::styled(
        wrap::truncate(" tab/enter complete · esc close", w),
        theme.panel_muted(),
    ))];
    if foot == 2 {
        foot_lines.push(Line::from(Span::styled(
            wrap::truncate(
                &format!(
                    " {}",
                    if p.resources > 0 {
                        mention::RESOURCE_HINT
                    } else {
                        mention::HINT
                    }
                ),
                w,
            ),
            theme.panel_muted(),
        )));
    }
    frame.render_widget(
        Paragraph::new(foot_lines).style(theme.panel()),
        Rect {
            y: inner.y + inner.height.saturating_sub(foot),
            height: foot,
            ..inner
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::write(p.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(p.join(".env"), "TOKEN=x\n").unwrap();
        std::fs::write(p.join(".gitignore"), "secret-notes.txt\n").unwrap();
        std::fs::write(p.join("secret-notes.txt"), "x\n").unwrap();
        dir
    }

    fn view(dir: &std::path::Path) -> View {
        let mut v = View::new("c".into(), "m".into(), "p".into());
        v.workspace = Some(dir.to_path_buf());
        v
    }

    fn typed(v: &mut View, s: &str) {
        for c in s.chars() {
            crate::run_keys_handle(v, KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
    }

    /// Wait for the walk the list started, then let the loop's poll show
    /// its files.
    fn settle(v: &mut View) {
        let ix = v.mention_index.clone().expect("a walk was started");
        assert!(ix.wait(std::time::Duration::from_secs(10)));
        poll(v);
    }

    fn key(v: &mut View, code: KeyCode) -> crate::action::Action {
        crate::run_keys_handle(v, KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn at_opens_the_list_and_tab_completes_src_main_rs() {
        let dir = project();
        let mut v = view(dir.path());
        typed(&mut v, "look at @src/ma");
        // The first walk is running: the list says so, and waits for it.
        let p = v.mention.as_ref().expect("the list is open");
        assert!(p.reading && p.matches.is_empty(), "{p:?}");
        let s = crate::draw::render_to_string(&v, 100, 30);
        assert!(s.contains("reading the project's files"), "{s}");
        settle(&mut v);
        let p = v.mention.as_ref().expect("the list is open");
        assert_eq!(p.matches, ["src/main.rs"]);
        let s = crate::draw::render_to_string(&v, 100, 30);
        assert!(s.contains("Files") && s.contains("@src/main.rs"), "{s}");
        // Tab completes; it does not change the mode.
        let a = key(&mut v, KeyCode::Tab);
        assert!(matches!(a, crate::action::Action::None), "{a:?}");
        assert_eq!(v.composer.text(), "look at @src/main.rs ");
        assert!(v.mention.is_none());
        // Typing on after it is a message again.
        typed(&mut v, "please");
        assert!(v.mention.is_none());
        assert_eq!(v.composer.text(), "look at @src/main.rs please");
    }

    #[test]
    fn env_and_ignored_files_are_not_offered() {
        let dir = project();
        let mut v = view(dir.path());
        typed(&mut v, "@");
        settle(&mut v);
        let all = v.mention.as_ref().unwrap().matches.clone();
        assert!(all.contains(&"src/main.rs".to_string()), "{all:?}");
        assert!(
            !all.iter().any(|f| f == ".env" || f == "secret-notes.txt"),
            "{all:?}"
        );
        typed(&mut v, ".env");
        assert!(v.mention.as_ref().unwrap().matches.is_empty());
        let s = crate::draw::render_to_string(&v, 100, 30);
        assert!(s.contains("no file matches"), "{s}");
        // Enter with no match closes the list; a second Enter sends.
        key(&mut v, KeyCode::Enter);
        assert!(v.mention.is_none());
        assert_eq!(v.composer.text(), "@.env");
    }

    #[test]
    fn esc_closes_the_list_and_keeps_the_text() {
        let dir = project();
        let mut v = view(dir.path());
        typed(&mut v, "@+sr");
        settle(&mut v);
        assert!(v.mention.is_some());
        key(&mut v, KeyCode::Down);
        key(&mut v, KeyCode::Esc);
        assert!(v.mention.is_none());
        assert_eq!(v.composer.text(), "@+sr");
        // It stays closed while that mention is typed on.
        typed(&mut v, "c");
        assert!(v.mention.is_none());
        // A new one opens it again, and `@+` is kept on completion.
        typed(&mut v, " @+sr");
        assert!(v.mention.is_some());
        key(&mut v, KeyCode::Enter);
        assert_eq!(v.composer.text(), "@+src @+src/main.rs ");
    }
}
