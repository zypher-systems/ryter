//! OSC 8 hyperlinks: a link in a reply, or a URL in a tool's output, is one
//! a terminal that knows OSC 8 opens on a click (with Ctrl or Shift held,
//! in most, while Ryter has the mouse).
//!
//! A cell of the screen holds what is printed in it and that text's width;
//! an escape sequence put there while drawing would count as text, and
//! every width after it would be wrong. So a link travels through the
//! drawing as a mark only: [`tag`] puts the link's number in the style's
//! underline color, which nothing else here sets. At the end of a drawing
//! [`strip`] takes the marks off (the screen is as it was without links,
//! which the tests and the snapshots read) and says where the links are.
//! Just before the frame goes to the terminal, [`apply`] wraps each linked
//! cell's text in the OSC 8 sequence and pins the cell's width to its
//! text's (ratatui's `ForcedWidth`, there for this), so nothing moves.
//! A terminal without OSC 8 ignores the sequence, as it does any OSC it
//! does not know.

use std::collections::HashMap;
use std::num::NonZeroU16;
use std::sync::{Mutex, OnceLock};

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::style::{Color, Style};
use unicode_width::UnicodeWidthStr;

/// The longest URL made a link: some terminals drop longer ones.
const MOST_URL: usize = 2048;

/// Link numbers, one per URL, for the life of the process: rendered rows
/// are cached, so a number once given keeps its URL.
#[derive(Default)]
struct Table {
    urls: Vec<String>,
    ids: HashMap<String, u32>,
}

fn table() -> &'static Mutex<Table> {
    static T: OnceLock<Mutex<Table>> = OnceLock::new();
    T.get_or_init(Mutex::default)
}

/// Whether `url` may be a link: a web address, printable ASCII without
/// spaces (nothing that could end the escape sequence early), not too long.
pub fn linkable(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    let scheme = if lower.starts_with("https://") {
        "https://".len()
    } else if lower.starts_with("http://") {
        "http://".len()
    } else {
        return false;
    };
    url.len() > scheme && url.len() <= MOST_URL && url.bytes().all(|b| (0x21..0x7f).contains(&b))
}

fn number(url: &str) -> Option<u32> {
    let mut t = table().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(id) = t.ids.get(url) {
        return Some(*id);
    }
    // 24 bits of color; 0 is not a number.
    let id = u32::try_from(t.urls.len() + 1)
        .ok()
        .filter(|n| *n < 1 << 24)?;
    t.urls.push(url.to_string());
    t.ids.insert(url.to_string(), id);
    Some(id)
}

fn url_of(id: u32) -> Option<String> {
    let t = table().lock().unwrap_or_else(|e| e.into_inner());
    t.urls
        .get(usize::try_from(id).ok()?.checked_sub(1)?)
        .cloned()
}

fn id_of(c: Color) -> Option<u32> {
    match c {
        Color::Rgb(r, g, b) => {
            let id = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
            (id != 0).then_some(id)
        }
        _ => None,
    }
}

/// `style`, marked as a link to `url`. A URL that may not be a link
/// leaves the style as it is.
pub fn tag(style: Style, url: &str) -> Style {
    if !linkable(url) {
        return style;
    }
    match number(url) {
        Some(id) => style.underline_color(Color::Rgb((id >> 16) as u8, (id >> 8) as u8, id as u8)),
        None => style,
    }
}

/// The web addresses in `text`, as byte ranges: from `http://` or
/// `https://` to a space, a quote or an angle bracket, without the
/// punctuation that ends a sentence around it.
pub fn find_urls(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find("http") {
        let start = from + rel;
        let rest = &text[start..];
        if !(rest.starts_with("http://") || rest.starts_with("https://")) {
            from = start + 4;
            continue;
        }
        let mut end = start
            + rest
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`'))
                .unwrap_or(rest.len());
        while end > start
            && text[..end].ends_with(['.', ',', ')', ']', ';', ':', '!', '?'])
            // A closing bracket the URL opened stays: `wiki/Rust_(language)`.
            && !(text[..end].ends_with(')') && text[start..end].contains('('))
        {
            end -= 1;
        }
        if linkable(&text[start..end]) {
            out.push((start, end));
        }
        from = end.max(start + 4);
    }
    out
}

/// One link on the screen: a run of cells on one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// First column.
    pub x: u16,
    /// Row.
    pub y: u16,
    /// Columns it takes.
    pub width: u16,
    /// Its number, which terminals use to light up every piece of a link
    /// wrapped over rows at once.
    pub id: u32,
    /// Where it goes.
    pub url: String,
    /// The text the cells held when it was found.
    pub text: String,
}

/// Take the link marks off `buf`, and say where the links are.
pub fn strip(buf: &mut Buffer) -> Vec<Link> {
    let area = buf.area;
    let mut out: Vec<Link> = Vec::new();
    for y in area.top()..area.bottom() {
        let mut open: Option<Link> = None;
        let mut x = area.left();
        while x < area.right() {
            let cell = &mut buf[(x, y)];
            let id = id_of(cell.underline_color);
            if id.is_some() {
                cell.underline_color = Color::Reset;
            }
            let sym = cell.symbol().to_string();
            let w = (sym.width().max(1) as u16).min(area.right() - x);
            // A wide character's second cell is part of it.
            for k in 1..w {
                buf[(x + k, y)].underline_color = Color::Reset;
            }
            match (id, open.as_mut()) {
                (Some(id), Some(l)) if l.id == id && l.x + l.width == x => {
                    l.width += w;
                    l.text.push_str(&sym);
                }
                (Some(id), _) => {
                    out.extend(open.take());
                    open = url_of(id).map(|url| Link {
                        x,
                        y,
                        width: w,
                        id,
                        url,
                        text: sym,
                    });
                }
                (None, _) => out.extend(open.take()),
            }
            x += w;
        }
        out.extend(open);
    }
    out
}

/// The OSC 8 sequence that opens link `id` to `url`.
fn open_seq(id: u32, url: &str) -> String {
    format!("\x1b]8;id=ryter-{id};{url}\x1b\\")
}

/// The OSC 8 sequence that ends a link.
const CLOSE: &str = "\x1b]8;;\x1b\\";

/// Make each of `links` a link in `buf`, the frame about to be sent:
/// every cell of it carries the sequence around its text, at the text's
/// width. A link whose cells no longer hold its text (something was drawn
/// over it) is left alone.
pub fn apply(buf: &mut Buffer, links: &[Link]) {
    let area = buf.area;
    for l in links {
        if l.y >= area.bottom() || l.x < area.left() || l.x + l.width > area.right() {
            continue;
        }
        // The cells that start a character, and their widths.
        let mut heads = Vec::new();
        let mut text = String::new();
        let mut x = l.x;
        while x < l.x + l.width {
            let cell = &buf[(x, l.y)];
            if cell.symbol().starts_with('\x1b') {
                break;
            }
            let w = (cell.symbol().width().max(1) as u16).min(l.x + l.width - x);
            text.push_str(cell.symbol());
            heads.push((x, w));
            x += w;
        }
        if text != l.text {
            continue;
        }
        let open = open_seq(l.id, &l.url);
        for (x, w) in heads {
            let cell = &mut buf[(x, l.y)];
            let wrapped = format!("{open}{}{CLOSE}", cell.symbol());
            cell.set_symbol(&wrapped);
            if let Some(w) = NonZeroU16::new(w) {
                cell.set_diff_option(CellDiffOption::ForcedWidth(w));
            }
        }
    }
}

/// `buf` without the sequences [`apply`] put in: the text a selection
/// copies.
pub fn plain(buf: &mut Buffer) {
    for cell in &mut buf.content {
        let sym = cell.symbol();
        if !sym.starts_with("\x1b]8;") {
            continue;
        }
        let inner = sym
            .split_once("\x1b\\")
            .and_then(|(_, rest)| rest.strip_suffix(CLOSE))
            .unwrap_or(" ")
            .to_string();
        cell.set_symbol(&inner);
        cell.set_diff_option(CellDiffOption::None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::text::{Line, Span};
    use ratatui::widgets::{Paragraph, Widget};

    #[test]
    fn only_web_addresses_are_links() {
        assert!(linkable("https://example.com/a?b=c#d"));
        assert!(linkable("HTTP://example.com"));
        assert!(!linkable("file:///etc/passwd"));
        assert!(!linkable("javascript:alert(1)"));
        assert!(!linkable("https://"));
        assert!(!linkable("https://x.y/a b"));
        assert!(!linkable("https://x.y/\x1b]8;;\x07"));
        assert!(!linkable(&format!("https://x.y/{}", "a".repeat(3000))));
        // Not a link: the style is as it was.
        let s = Style::default();
        assert_eq!(tag(s, "ftp://x"), s);
    }

    #[test]
    fn urls_are_found_in_plain_text() {
        let find = |t: &str| -> Vec<String> {
            find_urls(t)
                .into_iter()
                .map(|(a, b)| t[a..b].to_string())
                .collect()
        };
        assert_eq!(
            find("see https://a.io/x. and (http://b.io/y), \"https://c.io\""),
            ["https://a.io/x", "http://b.io/y", "https://c.io"]
        );
        assert_eq!(
            find("https://en.wikipedia.org/wiki/Rust_(language)"),
            ["https://en.wikipedia.org/wiki/Rust_(language)"]
        );
        assert!(find("httpx and http:// alone").is_empty());
    }

    fn drawn(line: Line<'static>, width: u16) -> Buffer {
        let area = Rect::new(0, 0, width, 1);
        let mut buf = Buffer::empty(area);
        Paragraph::new(line).render(area, &mut buf);
        buf
    }

    /// A tagged span comes off the screen as a link where it was drawn,
    /// and the screen without the mark is the screen without the link.
    #[test]
    fn strip_finds_the_link_and_leaves_the_screen_as_it_was() {
        let style = Style::default().fg(Color::Blue);
        let url = "https://strip.example/docs";
        let mut buf = drawn(
            Line::from(vec![
                Span::raw("see "),
                Span::styled("the 文档", tag(style, url)),
                Span::raw(" now"),
            ]),
            20,
        );
        let links = strip(&mut buf);
        assert_eq!(links.len(), 1);
        let l = &links[0];
        assert_eq!((l.x, l.y, l.width), (4, 0, 8));
        assert_eq!(l.url, url);
        assert_eq!(l.text, "the 文档");
        let plain_drawn = drawn(
            Line::from(vec![
                Span::raw("see "),
                Span::styled("the 文档", style),
                Span::raw(" now"),
            ]),
            20,
        );
        assert_eq!(buf, plain_drawn);
    }

    /// Applied, each cell of the link carries the sequence and keeps its
    /// width; the cells around it, and what a terminal shows, stay put.
    #[test]
    fn apply_wraps_each_cell_and_keeps_every_width() {
        let url = "https://apply.example/";
        let mut buf = drawn(
            Line::from(vec![
                Span::raw("a "),
                Span::styled("b文c", tag(Style::default(), url)),
                Span::raw(" d"),
            ]),
            10,
        );
        let links = strip(&mut buf);
        let before = buf.clone();
        apply(&mut buf, &links);
        let id = links[0].id;
        let open = format!("\x1b]8;id=ryter-{id};{url}\x1b\\");
        assert_eq!(buf[(2, 0)].symbol(), format!("{open}b{CLOSE}"));
        assert_eq!(buf[(3, 0)].symbol(), format!("{open}文{CLOSE}"));
        assert_eq!(
            buf[(3, 0)].diff_option,
            CellDiffOption::ForcedWidth(NonZeroU16::new(2).unwrap())
        );
        assert_eq!(buf[(5, 0)].symbol(), format!("{open}c{CLOSE}"));
        assert_eq!(buf[(0, 0)].symbol(), "a");
        assert_eq!(buf[(7, 0)].symbol(), "d");
        // What ratatui sends: the same cells at the same columns.
        let empty = Buffer::empty(buf.area);
        let sent: Vec<u16> = empty.diff(&buf).iter().map(|(x, _, _)| *x).collect();
        let sent_plain: Vec<u16> = empty.diff(&before).iter().map(|(x, _, _)| *x).collect();
        assert_eq!(sent, sent_plain);
        // Taken off again for a selection's copy, it is the plain screen.
        plain(&mut buf);
        assert_eq!(buf, before);
    }

    /// Something drawn over a link after it was found takes its place.
    #[test]
    fn a_link_drawn_over_is_left_alone() {
        let mut buf = drawn(
            Line::from(Span::styled(
                "link",
                tag(Style::default(), "https://over.example"),
            )),
            6,
        );
        let links = strip(&mut buf);
        buf[(1, 0)].set_symbol("X");
        let before = buf.clone();
        apply(&mut buf, &links);
        assert_eq!(buf, before);
    }
}
