//! Keyboard dispatch: `KEYMAP` contexts → view mutations / `Action`s (§12).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::action::{Action, PanelId};
use crate::composer::Mode as ComposerMode;
use crate::keymap::{self, Ctx, KeyAction};
use crate::palette;
use crate::panel;
use crate::view::View;

/// Window for the second `Ctrl+C` (`R-COMP-14`).
pub const QUIT_ARM_MS: u64 = 2000;

/// `^b`: show or hide the instruments beside the conversation.
fn toggle_side(view: &mut View) {
    view.panel_visible = !view.panel_visible;
}

/// Route one key press.
pub fn handle(view: &mut View, key: KeyEvent) -> Action {
    route(view, key)
}

fn route(view: &mut View, key: KeyEvent) -> Action {
    // Esc Esc is two Escs with nothing between them.
    if key.code != KeyCode::Esc {
        view.rewind_armed_until = None;
    }
    // Global bindings win everywhere, except `Esc` which panels interpret
    // themselves (wizard step back, confirm cancel). `Ctrl+D` quits from
    // an empty composer. The palette is `/`, not a chord.
    if let Some(a) = keymap::lookup(Ctx::Global, key) {
        match a {
            KeyAction::CtrlC => return ctrl_c(view),
            KeyAction::Redraw => return Action::Redraw,
            KeyAction::ToggleMouse => return Action::ToggleMouse,
            KeyAction::TogglePanel => {
                toggle_side(view);
                return Action::None;
            }
            KeyAction::ToggleReasoning => {
                view.activity.toggle();
                return Action::None;
            }
            KeyAction::ToggleDiffs => {
                view.diffs_expanded = !view.diffs_expanded;
                return Action::None;
            }
            KeyAction::Help if !view.panels.has_modal() => {
                if view.panels.top().is_some_and(|p| p.kind() == "help") {
                    view.panels.pop();
                    return Action::None;
                }
                return Action::OpenPanel(PanelId::Help);
            }
            KeyAction::QuitIfEmpty
                if view.panels.is_empty()
                    && view.composer.is_empty()
                    && view.attachments.is_empty() =>
            {
                return Action::Quit;
            }
            KeyAction::Back if view.panels.is_empty() => return esc(view),
            _ => {}
        }
    }

    // Workspace chrome: the rail's F2. A palette keeps the key. A
    // permission card does not: it is not one of its answers.
    if let Some(a) = crate::workspace::chrome_key(view, key) {
        return a;
    }

    // A focused panel (or modal) owns everything else.
    if !view.panels.is_empty() {
        let a = panel::handle_key(view, key);
        panel::sync_composer(view);
        return a;
    }

    // `Ctrl+F`'s bar has the keys while it is open; the chat's scroll
    // keys go on to scroll.
    if view.find.is_some() {
        if let Some(a) = crate::find::key(view, key) {
            return a;
        }
    }

    // Secret capture (`R-COMP-07`): only Enter / Esc / edit keys.
    if matches!(view.composer.mode, ComposerMode::Secret { .. }) {
        return secret_key(view, key);
    }

    // The list of files under an `@` mention (#219): arrows move, Tab or
    // Enter completes, Esc (in `esc`) closes.
    if view.mention.is_some() && key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
        match key.code {
            KeyCode::Up => {
                crate::mention::step(view, -1);
                return Action::None;
            }
            KeyCode::Down => {
                crate::mention::step(view, 1);
                return Action::None;
            }
            KeyCode::Tab | KeyCode::Enter if key.modifiers.is_empty() => {
                crate::mention::complete(view);
                crate::mention::refresh(view);
                return Action::None;
            }
            _ => {}
        }
    }

    // Palette navigation (`R-PAL-*`).
    if view.palette.is_some() {
        if let Some(a) = keymap::lookup(Ctx::Palette, key) {
            match a {
                KeyAction::Up => {
                    palette::step(view, -1);
                    return Action::None;
                }
                KeyAction::Down => {
                    palette::step(view, 1);
                    return Action::None;
                }
                KeyAction::Complete => {
                    palette::complete(view);
                    return Action::None;
                }
                KeyAction::Activate => return palette::run(view),
                KeyAction::OpenRow => return palette::open_row(view),
                KeyAction::Back => {
                    palette::close(view);
                    return Action::None;
                }
                _ => {}
            }
        }
    }

    // Chat scroll (`R-SCROLL-10`).
    if let Some(a) = keymap::lookup(Ctx::Scroll, key) {
        let busy = view.busy;
        match a {
            KeyAction::PageUp => view.scroll.page_up(busy),
            KeyAction::PageDown => view.scroll.page_down(busy),
            KeyAction::LineUp => view.scroll.scroll_by(-1, busy),
            KeyAction::LineDown => view.scroll.scroll_by(1, busy),
            KeyAction::Top => view.scroll.to_top(busy),
            KeyAction::Bottom => view.scroll.to_bottom(),
            KeyAction::PrevTurn => view.scroll.prev_turn(busy),
            KeyAction::NextTurn => view.scroll.next_turn(busy),
            KeyAction::ReasoningUp => reasoning_scroll(view, -1),
            KeyAction::ReasoningDown => reasoning_scroll(view, 1),
            KeyAction::PickEditUp => pick_edit(view, -1),
            KeyAction::PickEditDown => pick_edit(view, 1),
            KeyAction::EditPicked => return edit_picked(view),
            // Not over the palette's list or the files of a mention.
            KeyAction::Find if view.palette.is_none() && view.mention.is_none() => {
                crate::find::open(view);
            }
            _ => {}
        }
        return Action::None;
    }

    // `$` on an empty composer opens the spend drawer. Anywhere in a
    // message it is just a dollar sign.
    if key.code == KeyCode::Char('$')
        && !key.modifiers.contains(KeyModifiers::CONTROL)
        && view.composer.is_empty()
        && matches!(view.composer.mode, ComposerMode::Normal)
    {
        return Action::OpenPanel(PanelId::SpendDrawer);
    }

    composer_key(view, key)
}

/// `Alt+↑`/`Alt+↓`: move the pick over the conversation's edit rows (a
/// tool row with a diff, in a turn shown whole), and scroll it into sight.
/// The first `Alt+↑` picks the newest; `Alt+↓` past it picks none.
pub fn pick_edit(view: &mut View, step: isize) {
    let rows: Vec<(u64, usize)> = view.scroll.edit_tops.borrow().clone();
    if rows.is_empty() {
        view.picked_edit = None;
        view.flash("no edit in sight to pick · ^o shows folded turns whole");
        return;
    }
    let at = view
        .picked_edit
        .and_then(|id| rows.iter().position(|(m, _)| *m == id));
    let next = match (at, step < 0) {
        (None, true) => Some(rows.len() - 1),
        (None, false) => None,
        (Some(0), true) => Some(0),
        (Some(i), true) => Some(i - 1),
        (Some(i), false) => (i + 1 < rows.len()).then_some(i + 1),
    };
    view.picked_edit = next.map(|i| rows[i].0);
    if let Some(i) = next {
        view.scroll.reveal(rows[i].1, view.busy);
    }
}

/// Whether edit row `id` was drawn in the viewport at the last draw.
fn picked_in_sight(view: &View, id: u64) -> bool {
    let top = view.scroll.effective.get();
    let rows = view.scroll.viewport.get();
    view.scroll
        .edit_tops
        .borrow()
        .iter()
        .any(|(m, row)| *m == id && *row >= top && *row < top + rows)
}

/// `Alt+E`: the picked edit row's file (the newest edit's when none is
/// picked) in the editor, at its first changed line.
pub fn edit_picked(view: &mut View) -> Action {
    let id = view
        .picked_edit
        .or_else(|| view.scroll.edit_tops.borrow().last().map(|(id, _)| *id));
    let diff = id.and_then(|id| {
        view.messages
            .iter()
            .find(|m| m.id == id)
            .and_then(|m| m.meta.diff.as_deref())
    });
    match diff {
        Some(d) => Action::EditAt {
            path: std::path::PathBuf::from(&d.path),
            line: ryter_app::open::change_line(d, 0),
        },
        None => {
            view.flash("no edit in sight to open");
            Action::None
        }
    }
}

/// `Ctrl+C`: clear composer → close panels → cancel turn → quit (double-press).
fn ctrl_c(view: &mut View) -> Action {
    if view.find.is_some() && view.panels.is_empty() {
        crate::find::close(view);
        return Action::None;
    }
    if !view.composer.is_empty() || !view.attachments.is_empty() {
        view.attachments.take();
        view.composer.end_special();
        view.palette = None;
        view.mention = None;
        view.quit_armed_until = None;
        return Action::None;
    }
    if !view.panels.is_empty() {
        // A permission or question open mid-turn: Ctrl+C means stop, not
        // just "close this". Closing it alone left the turn waiting on an
        // answer nobody could give.
        let prompt = view.panels.has_modal();
        view.panels.clear();
        panel::sync_composer(view);
        return if prompt && view.busy {
            Action::Cancel
        } else {
            Action::None
        };
    }
    if view.busy {
        return Action::Cancel;
    }
    if view.quit_armed_until.is_some_and(|t| view.now_ms <= t) {
        return Action::Quit;
    }
    view.quit_armed_until = Some(view.now_ms + QUIT_ARM_MS);
    Action::None
}

/// `Esc` precedence (`R-COMP-15`): panel → palette → handoff → steering →
/// the newest queued message (one per press) → in-flight turn → clear
/// composer.
fn esc(view: &mut View) -> Action {
    if view.find.is_some() {
        crate::find::close(view);
        return Action::None;
    }
    if view.mention.is_some() {
        crate::mention::close(view);
        return Action::None;
    }
    if view.palette.is_some() {
        palette::close(view);
        return Action::None;
    }
    if let ComposerMode::Secret { .. } = view.composer.mode {
        view.composer.end_special();
        view.system("cancelled");
        return Action::None;
    }
    if !view.steering.is_empty() {
        view.steering.clear();
        view.system("steering message dropped");
        return Action::DropSteer;
    }
    // Messages waiting go before the turn: each press drops the newest,
    // and once none waits Esc stops the turn (`^c` stops it at once).
    if view.drop_last_queued() {
        return Action::None;
    }
    // The first Esc lets go of a pick the user can see. A pick that has
    // scrolled away or folded is dropped quietly, and Esc goes on to do
    // what it would have done: a running turn is cancelled at once.
    if let Some(id) = view.picked_edit.take()
        && picked_in_sight(view, id)
    {
        return Action::None;
    }
    if view.busy && !view.cancelling {
        return Action::Cancel;
    }
    // Esc Esc (0.73.0): two presses within [`REWIND_ESC_MS`] on an empty
    // prompt with no turn running open the rewind picker. Every Esc that
    // meant something else returned above; one that clears a draft does
    // not count as the first of the two.
    let empty = view.composer.is_empty() && view.attachments.is_empty();
    let armed = view.rewind_armed_until.take();
    view.composer.clear();
    view.attachments.take();
    view.history.reset();
    if empty && !view.busy {
        if armed.is_some_and(|t| view.now_ms <= t) {
            return Action::OpenPanel(PanelId::Rewind);
        }
        view.rewind_armed_until = Some(view.now_ms + REWIND_ESC_MS);
    }
    Action::None
}

/// The window for the second `Esc` of Esc Esc.
pub const REWIND_ESC_MS: u64 = 500;

fn secret_key(view: &mut View, key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Enter => match view.composer.take_secret() {
            Some((name, secret)) if !secret.trim().is_empty() => Action::SetKey {
                name,
                key: secret.trim().to_string(),
            },
            Some((name, _)) => {
                view.warn(format!("empty key for {name} — nothing saved"));
                Action::None
            }
            None => Action::None,
        },
        KeyCode::Backspace => {
            view.composer.backspace();
            Action::None
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            view.composer.insert_char(c);
            Action::None
        }
        _ => Action::None,
    }
}

/// `Alt+PgUp`/`Alt+PgDn` over the reasoning pane. Following the tail
/// starts from the last page as last drawn, not from the end of all rows
/// (#202): from there a step up was clamped back to the last page and the
/// pane never moved.
fn reasoning_scroll(view: &mut View, dir: i32) {
    let tail = view.activity.tail_start.get();
    // All of it fits on one page: there is nothing above to scroll to, and
    // a `Some(0)` would stop the pane following what streams next.
    if tail == 0 {
        view.activity.scroll = None;
        return;
    }
    let cur = view.activity.scroll.unwrap_or(tail).min(tail);
    // `None` follows the tail; any explicit value detaches. Reaching the
    // last page going down follows it again, so new reasoning shows.
    view.activity.scroll = if dir < 0 {
        Some(cur.saturating_sub(4))
    } else if cur + 4 >= tail {
        None
    } else {
        Some(cur + 4)
    };
}

/// What `Tab` moves to: plan, build, auto, plan.
pub(crate) fn tab(view: &View) -> Action {
    use ryter_core::Role;
    if view.auto {
        Action::SetMode(Role::Plan)
    } else if view.mode == Role::Build {
        Action::SetAuto
    } else {
        Action::SetMode(view.mode.next())
    }
}

/// Composer editing and submit (`R-COMP-09..13`).
fn composer_key(view: &mut View, key: KeyEvent) -> Action {
    // Tab goes plan, build, auto (#129), and back to plan. Shift+Tab,
    // which went between the two rows of modes until the audit and scribe
    // were removed, does the same.
    if matches!(view.composer.mode, crate::composer::Mode::Normal)
        && matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
    {
        return tab(view);
    }
    let action = keymap::lookup(Ctx::Composer, key);
    let mut edited = true;
    let result = match action {
        Some(KeyAction::Send) => return submit(view),
        Some(KeyAction::Queue) => return queue(view),
        Some(KeyAction::Newline) => {
            view.composer.newline();
            Action::None
        }
        Some(KeyAction::Left) => {
            view.composer.left();
            Action::None
        }
        Some(KeyAction::Right) => {
            view.composer.right();
            Action::None
        }
        Some(KeyAction::Home) => {
            view.composer.home();
            Action::None
        }
        Some(KeyAction::End) => {
            view.composer.end();
            Action::None
        }
        Some(KeyAction::WordLeft) => {
            view.composer.word_left();
            Action::None
        }
        Some(KeyAction::WordRight) => {
            view.composer.word_right();
            Action::None
        }
        Some(KeyAction::Up) => {
            if view.composer.is_multiline() && view.composer.up() {
                // moved within the buffer
            } else if view.composer.is_empty()
                && !view.history.browsing()
                && matches!(view.composer.mode, ComposerMode::Normal)
                && view.recall_queued()
            {
                // the newest queued message is back in the prompt
            } else if view.composer.is_empty() || view.history.browsing() {
                let cur = view.composer.text().to_string();
                if let Some(prev) = view.history.back(&cur).map(str::to_string) {
                    view.composer.set_text(&prev);
                }
            }
            Action::None
        }
        Some(KeyAction::Down) => {
            if view.composer.is_multiline() && view.composer.down() {
                // moved within the buffer
            } else if view.history.browsing() {
                let next = view.history.forward().unwrap_or_default();
                view.composer.set_text(&next);
            }
            Action::None
        }
        Some(KeyAction::KillWord) => {
            view.composer.kill_word_back();
            Action::None
        }
        Some(KeyAction::KillToStart) => {
            view.composer.kill_to_line_start();
            Action::None
        }
        Some(KeyAction::KillToEnd) => {
            view.composer.kill_to_line_end();
            Action::None
        }
        // At the very start of the prompt, Backspace takes the last chip
        // off the tray.
        Some(KeyAction::Backspace)
            if view.composer.cursor() == 0
                && matches!(view.composer.mode, ComposerMode::Normal)
                && !view.attachments.is_empty() =>
        {
            if let Some(a) = view.attachments.pop() {
                view.flash(format!("removed {}", a.chip()));
            }
            Action::None
        }
        Some(KeyAction::PasteImage) => {
            paste_image(view);
            Action::None
        }
        Some(KeyAction::Backspace) => {
            view.composer.backspace();
            view.last_typed_ms = Some(view.now_ms);
            Action::None
        }
        Some(KeyAction::Delete) => {
            view.composer.delete();
            Action::None
        }
        _ => match key.code {
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                view.composer.insert_char(c);
                view.last_typed_ms = Some(view.now_ms);
                Action::None
            }
            KeyCode::Tab => {
                view.composer.insert_char('\t');
                Action::None
            }
            _ => {
                edited = false;
                Action::None
            }
        },
    };
    if edited {
        view.quit_armed_until = None;
        palette::refresh(view);
        crate::mention::refresh(view);
    }
    result
}

/// `^v`: the clipboard's image onto the tray, or a line saying why not
/// (what to install, when no program can read it).
pub(crate) fn paste_image(view: &mut View) {
    if !matches!(view.composer.mode, ComposerMode::Normal) {
        return;
    }
    let clipboard = view.clipboard.0.clone();
    match view.attachments.paste(clipboard.as_ref()) {
        Ok(a) => {
            let line = View::attachment_line(a);
            view.flash(format!("attached {line}"));
        }
        Err(e) => view.warn(e),
    }
}

/// `Enter` in the composer.
fn submit(view: &mut View) -> Action {
    if view.palette.is_some() {
        return palette::run(view);
    }
    // Images go with a new turn: while one runs, the message and its chips
    // both stay where they are, and the line says so as the window does.
    if !view.composer.text().trim_start().starts_with('/')
        && let Some(why) = view.attachments_wait()
    {
        view.warn(why);
        return Action::None;
    }
    let text = view.composer.take();
    let trimmed = text.trim();
    if trimmed.is_empty() && !view.attachments.is_empty() {
        view.history.reset();
        return view.submit_user(String::new(), String::new());
    }
    if trimmed.is_empty() {
        // A tool step's whole output was saved: Enter here opens the
        // newest in the pager (#220). Nothing is sent either way.
        if view.messages.iter().any(|m| m.meta.saved.is_some()) {
            return Action::OpenPanel(PanelId::SavedOutput);
        }
        view.composer.rejected = true;
        return Action::None;
    }
    view.history.reset();
    if trimmed.starts_with('/') {
        let shown = trimmed.to_string();
        let a = palette::registry::run_command(view, &shown);
        return a;
    }
    let shown = trimmed.to_string();
    view.submit_user(shown, text.trim().to_string())
}

/// `Ctrl+N` in the composer: the message waits for the turn under way to
/// end instead of steering it.
fn queue(view: &mut View) -> Action {
    // Command or message is decided on what Enter would send: a large
    // paste's full text, not the placeholder the composer shows for it,
    // and that full text is what is queued (#201).
    let expanded = view.composer.expanded();
    let trimmed = expanded.trim();
    if view.palette.is_some() || trimmed.is_empty() || trimmed.starts_with('/') {
        return submit(view);
    }
    if let Some(why) = view.attachments_wait() {
        view.warn(why);
        return Action::None;
    }
    let text = view.composer.take().trim().to_string();
    view.history.reset();
    view.queue_user(text.clone(), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v() -> View {
        let mut v = View::new("c".into(), "m".into(), "p".into());
        v.now_ms = 10_000;
        v
    }

    fn press(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn ctrl_c_clears_then_cancels_then_arms_quit() {
        let mut view = v();
        view.composer.insert_char('x');
        assert_eq!(
            handle(&mut view, press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Action::None
        );
        assert!(view.composer.is_empty());
        let _ = view.submit_user("go".into(), "go".into());
        assert_eq!(
            handle(&mut view, press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Action::Cancel
        );
        view.busy = false;
        assert_eq!(
            handle(&mut view, press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Action::None
        );
        assert!(view.quit_armed_until.is_some());
        assert_eq!(
            handle(&mut view, press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Action::Quit
        );
        // Expired arm does not quit.
        let mut view = v();
        view.quit_armed_until = Some(1);
        assert_eq!(
            handle(&mut view, press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Action::None
        );
    }

    #[test]
    fn enter_submits_and_shift_enter_inserts_newline() {
        let mut view = v();
        for c in "hi".chars() {
            handle(&mut view, press(KeyCode::Char(c), KeyModifiers::NONE));
        }
        handle(&mut view, press(KeyCode::Enter, KeyModifiers::SHIFT));
        assert_eq!(view.composer.text(), "hi\n");
        handle(&mut view, press(KeyCode::Char('!'), KeyModifiers::NONE));
        let a = handle(&mut view, press(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(a, Action::Submit("hi\n!".into()));
        assert!(view.composer.is_empty());
    }

    #[test]
    fn slash_opens_palette_and_esc_precedence() {
        let mut view = v();
        handle(&mut view, press(KeyCode::Char('/'), KeyModifiers::NONE));
        assert!(view.palette.is_some());
        handle(&mut view, press(KeyCode::Esc, KeyModifiers::NONE));
        assert!(view.palette.is_none());
        assert_eq!(view.composer.text(), "/");
        handle(&mut view, press(KeyCode::Esc, KeyModifiers::NONE));
        assert!(view.composer.is_empty());
        // Esc during a turn cancels.
        let _ = view.submit_user("go".into(), "go".into());
        assert_eq!(
            handle(&mut view, press(KeyCode::Esc, KeyModifiers::NONE)),
            Action::Cancel
        );
    }

    #[test]
    fn history_recall_when_empty_only() {
        let mut view = v();
        let _ = view.submit_user("first".into(), "first".into());
        view.busy = false;
        handle(&mut view, press(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(view.composer.text(), "first");
        handle(&mut view, press(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(view.composer.text(), "");
        // Non-empty single-line composer: Up does nothing to the text.
        view.composer.set_text("draft");
        view.history.reset();
        handle(&mut view, press(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(view.composer.text(), "draft");
    }

    #[test]
    fn scroll_keys_detach_and_end_refollows() {
        let mut view = v();
        view.scroll.doc_rows.set(200);
        view.scroll.viewport.set(20);
        view.scroll.effective.set(180);
        handle(&mut view, press(KeyCode::PageUp, KeyModifiers::NONE));
        assert!(!view.scroll.follow);
        handle(&mut view, press(KeyCode::End, KeyModifiers::CONTROL));
        assert!(view.scroll.follow);
    }

    #[test]
    fn secret_mode_enter_yields_set_key() {
        let mut view = v();
        view.composer.begin_secret("spacexsi".into());
        for c in "sk-1".chars() {
            handle(&mut view, press(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(view.composer.text(), "");
        let a = handle(&mut view, press(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            a,
            Action::SetKey {
                name: "spacexsi".into(),
                key: "sk-1".into()
            }
        );
    }
}
