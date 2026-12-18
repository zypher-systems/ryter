//! The columns beside the conversation: the sidebar at the right, and on a wide screen the rail at the left
//! that takes its header and its hats. Every row on them is a
//! measurement, an event or a name: the hats as a ledger, what the model
//! is doing now, the context gauge, the files touched, and what the hat
//! may do. Cost is on `/spend` and the `$` drawer, not here. Nothing on them
//! reads `off`, `none` or `idle` as a steady state.

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ryter_core::Role;

use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

/// The modes, in the order the rail lists them.
pub const HATS: [Role; 2] = ryter_core::role::MODES;
/// Dots the `turns` row shows: the newest turns, oldest first.
pub const TURN_DOTS: usize = 15;
/// A hat's name as the screen says it: lowercase everywhere.
pub fn hat_name(hat: Role) -> &'static str {
    hat.hat().as_str()
}

/// What the hat may do, in two or three words: build's follows the tools
/// mode, in the words the window's rail shows.
pub fn hat_may(hat: Role, tools_mode: &str) -> &'static str {
    match hat {
        Role::Plan | Role::Audit | Role::Scribe => "read only",
        Role::Build | Role::Crew => ryter_app::wording::tools_mode(tools_mode).short,
    }
}

/// The context gauge's color: the hat's, until it is full enough to warn.
pub fn gauge_color(view: &View, theme: Theme) -> Color {
    let c = crate::panel::widgets::gauge_color(view.ctx_frac(), theme);
    if c == theme.success {
        theme.mode(view.mode)
    } else {
        c
    }
}

/// `left` and `right` at the two ends of a row `w` columns wide, on `bg`.
pub(crate) fn ends(
    left: Vec<Span<'static>>,
    right: Vec<Span<'static>>,
    w: usize,
    bg: Color,
) -> Line<'static> {
    let used: usize = left
        .iter()
        .chain(&right)
        .map(|s| wrap::width(&s.content))
        .sum();
    let mut spans = left;
    spans.push(Span::styled(
        " ".repeat(w.saturating_sub(used)),
        Style::default().bg(bg),
    ));
    spans.extend(right);
    Line::from(spans)
}
