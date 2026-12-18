//! Ratatui frontend for Ryter.

#![forbid(unsafe_code)]

mod action;
mod activity;
mod chat;
mod clipboard;
mod composer;
mod draw;
mod find;
mod glyphs;
mod keymap;
mod links;
mod mention;
mod motion;
mod notify;
mod palette;
mod panel;
mod run;
mod select;
mod shimmer;
mod sidebar;
mod theme;
mod view;
mod workspace;

pub use draw::{render_to_string, render_with_theme};
pub use run::{TuiOpts, run};
pub use view::View;

#[cfg(test)]
mod find_tests;
#[cfg(test)]
mod rewind_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
use run::{
    events::apply as run_events_apply, keys::handle as run_keys_handle,
    mouse_handle as run_mouse_handle, mouse_handle_with as run_mouse_handle_with,
    populate_view as run_populate_view,
};
