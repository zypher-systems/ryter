//! `/budget` — spend limits: where spend stands, and the caps that stop it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ryter_core::{format_usd, format_usd_fine};

use super::widgets::{self, Field, Form, Kind};
use super::{Body, Outcome, Panel};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

const ON: &str = "at a figure set here Ryter asks before the next call: ⏎ goes on, n stops the \
                  turn. the call that reaches it is shown first, so spend can pass the figure by \
                  that call's cost. /budget N is for this session alone. headless, the session's \
                  budget stops the run.";
const OFF: &str = "nothing set: nothing asks about cost. the spend card keeps count.";

/// Budget form with a live status header.
#[derive(Debug, Clone)]
pub struct Budget {
    form: Form,
    /// Editing the focused number via the composer.
    editing: bool,
    /// `Esc` with edits asks first.
    confirm_discard: bool,
}

fn num(id: &'static str, label: &str, value: f64, min: f64, default: f64) -> Field {
    Field::new(
        id,
        label,
        Kind::Number {
            value,
            min,
            max: 10_000.0,
            step: 0.5,
            int: false,
        },
    )
    .origin(if (value - default).abs() < f64::EPSILON {
        "default"
    } else {
        "set"
    })
}

impl Budget {
    /// Build from the live view.
    pub fn new(view: &View) -> Self {
        // The form is the saved budget, the one every session starts
        // with: what `/budget N` set for this session is in the status.
        let on = view.budget_default > 0.0;
        let amount = if on {
            view.budget_default
        } else {
            view.budget_last.max(0.5)
        };
        let fields = vec![
            Field::new("g_session", "every session", Kind::Header),
            // Off is how it comes. The column had the two the wrong way
            // round: a budget switched on read `default`.
            Field::new("on", "budget", Kind::Toggle(on)).origin(if on { "set" } else { "default" }),
            num("amount", "budget $", amount, 0.5, 5.0),
            num("warn", "warn at $", view.warn_usd, 0.0, 1.0),
            Field::new("g_turn", "one message", Kind::Header),
            num("turn", "ask at $ (0 = off)", view.turn_usd, 0.0, 0.0),
            Field::new("g_month", "this project, a month", Kind::Header),
            num("month", "ask at $ (0 = off)", view.month_usd, 0.0, 0.0),
        ];
        Self {
            form: Form::new(fields),
            editing: false,
            confirm_discard: false,
        }
    }

    fn number(&self, id: &str) -> f64 {
        match self.form.get(id).map(|f| &f.kind) {
            Some(Kind::Number { value, .. }) => *value,
            _ => 0.0,
        }
    }

    fn on(&self) -> bool {
        matches!(
            self.form.get("on").map(|f| &f.kind),
            Some(Kind::Toggle(true))
        )
    }

    fn save(&self) -> Action {
        Action::SaveBudget {
            usd: if self.on() {
                self.number("amount")
            } else {
                0.0
            },
            warn: self.number("warn"),
            turn: self.number("turn"),
            month: self.number("month"),
        }
    }

    /// Where spend stands, from the live view (not the unsaved form).
    fn status_lines(view: &View, w: usize, theme: Theme) -> Vec<ratatui::text::Line<'static>> {
        let mut lines = Vec::new();
        let cells = w.saturating_sub(44).clamp(10, 24);
        let mark = view.budget_mark();
        if mark > 0.0 {
            match view.spent() {
                Some(spent) => {
                    let frac = spent / mark;
                    let color = if spent >= mark {
                        theme.error
                    } else if spent >= view.warn_usd && view.warn_usd > 0.0 {
                        theme.warn
                    } else {
                        theme.success
                    };
                    let left = (mark - spent).max(0.0);
                    lines.push(widgets::gauge(
                        "spent",
                        frac,
                        &format!(
                            "{}%  {} of {} · {} left",
                            (frac * 100.0).round().min(999.0) as u32,
                            format_usd_fine(spent),
                            format_usd_fine(mark),
                            format_usd_fine(left)
                        ),
                        cells,
                        theme.panel_bg,
                        theme,
                        color,
                    ));
                }
                None => lines.push(widgets::note(
                    &format!(
                        "spent {} of {} · a price is unknown, so no percentage",
                        format_usd(None),
                        format_usd_fine(mark)
                    ),
                    theme,
                )),
            }
        } else {
            lines.push(widgets::text(
                &format!("spent {} · no budget", view.spend_label()),
                theme,
            ));
        }
        // `/budget N` set this session's own: say both figures.
        if (view.budget_usd - view.budget_default).abs() > f64::EPSILON {
            let or_none = |v: f64| {
                if v > 0.0 {
                    format_usd_fine(v)
                } else {
                    "none".into()
                }
            };
            lines.push(widgets::note(
                &format!(
                    "this session {}, from /budget · every session starts with {}",
                    or_none(view.budget_usd),
                    or_none(view.budget_default)
                ),
                theme,
            ));
        }
        // The project's month, against its budget.
        if view.month_usd > 0.0 {
            if let Some(p) = &view.project_spend {
                lines.push(widgets::note(
                    &format!(
                        "this project, this month: {} of {}",
                        format_usd_fine(p.this_month()),
                        format_usd_fine(view.month_usd)
                    ),
                    theme,
                ));
            }
        }
        // The session has been taken past its budget: say what it is
        // measured against now, and that the budget is as it was set.
        if view.budget_passed > view.budget_usd && view.budget_usd > 0.0 {
            lines.push(widgets::note(
                &format!(
                    "you said go on past {}: Ryter asks again at {}",
                    format_usd_fine(view.budget_usd),
                    format_usd_fine(view.budget_passed)
                ),
                theme,
            ));
        }
        let mut by_role: Vec<(&String, &f64)> = view.spend_by_role.iter().collect();
        by_role.sort_by(|a, b| b.1.partial_cmp(a.1).unwrap_or(std::cmp::Ordering::Equal));
        if !by_role.is_empty() {
            let parts: Vec<String> = by_role
                .iter()
                .map(|(r, v)| format!("{r} {}", format_usd(Some(**v))))
                .collect();
            lines.push(widgets::note(&parts.join(" · "), theme));
        }
        lines
    }
}

impl Panel for Budget {
    fn kind(&self) -> &'static str {
        "budget"
    }

    fn title(&self, _view: &View) -> String {
        "budget".into()
    }

    fn status(&self, view: &View) -> String {
        if self.form.dirty {
            "unsaved".into()
        } else if view.budget_usd > 0.0 {
            format!("on · {}", format_usd_fine(view.budget_usd))
        } else if view.turn_usd > 0.0 || view.month_usd > 0.0 {
            "no session budget".into()
        } else {
            "off".into()
        }
    }

    fn legend(&self, _view: &View) -> String {
        if self.confirm_discard {
            "⏎ save · n discard · esc keep editing".into()
        } else if self.editing {
            "type · enter apply · esc cancel".into()
        } else {
            "↑↓ move · space/←→ change · enter edit · esc done".into()
        }
    }

    fn input(&self, _view: &View) -> Option<String> {
        self.editing.then(|| {
            self.form
                .current()
                .map(|f| f.label.clone())
                .unwrap_or_else(|| "value".into())
        })
    }

    /// A field is edited from what it holds, not from nothing.
    fn prefill(&self, _view: &View) -> Option<String> {
        self.editing
            .then(|| self.form.current().map(Field::value_text))
            .flatten()
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        (super::MEDIUM, 21)
    }

    fn render(&self, view: &View, width: u16, height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let mut lines = Self::status_lines(view, w, theme);
        lines.push(widgets::blank(theme));
        lines.extend(self.form.render(w, theme, true));
        lines.push(widgets::blank(theme));
        // Explain the field under the cursor's group, in words.
        let prose = if self.on() || self.number("turn") > 0.0 || self.number("month") > 0.0 {
            ON
        } else {
            OFF
        };
        for row in wrap::wrap_plain(prose, w.saturating_sub(2)) {
            lines.push(widgets::note(&row, theme));
        }
        lines.truncate(usize::from(height).max(1));
        if self.confirm_discard {
            lines = widgets::save_prompt(lines, w, usize::from(height).max(1), theme);
        }
        Body {
            lines,
            scroll: None,
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        if self.confirm_discard {
            return match key.code {
                KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                    if self.form.has_errors() {
                        self.confirm_discard = false;
                        return Outcome::Stay;
                    }
                    self.form.dirty = false;
                    Outcome::CloseAct(self.save())
                }
                KeyCode::Char('n' | 'N') => Outcome::Close,
                KeyCode::Esc => {
                    self.confirm_discard = false;
                    Outcome::Stay
                }
                _ => Outcome::Stay,
            };
        }
        if self.editing {
            return match key.code {
                KeyCode::Esc => {
                    self.editing = false;
                    view.composer.clear();
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    let text = view
                        .composer
                        .text()
                        .trim()
                        .trim_start_matches('$')
                        .to_string();
                    if self.form.set_from_text(&text) {
                        self.editing = false;
                        view.composer.clear();
                        // Typing an amount means you want a cap.
                        if self.form.current().is_some_and(|f| f.id == "amount") && !self.on() {
                            if let Some(f) = self.form.get_mut("on") {
                                f.kind = Kind::Toggle(true);
                            }
                        }
                    }
                    Outcome::Stay
                }
                _ => {
                    super::edit_field(&mut view.composer, key);
                    Outcome::Stay
                }
            };
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                if self.form.dirty {
                    self.confirm_discard = true;
                    Outcome::Stay
                } else {
                    Outcome::Close
                }
            }
            KeyCode::Char('s') if ctrl => {
                if self.form.has_errors() {
                    return Outcome::Stay;
                }
                self.form.dirty = false;
                Outcome::Act(self.save())
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.form.step(-1);
                Outcome::Stay
            }
            KeyCode::Down | KeyCode::Tab => {
                self.form.step(1);
                Outcome::Stay
            }
            KeyCode::Left => {
                self.form.adjust(-1);
                Outcome::Stay
            }
            KeyCode::Right | KeyCode::Char(' ') => {
                self.form.adjust(1);
                Outcome::Stay
            }
            KeyCode::Enter => {
                match self.form.current().map(|f| &f.kind) {
                    Some(Kind::Toggle(_)) => {
                        self.form.adjust(1);
                    }
                    Some(Kind::Number { .. }) => {
                        let v = self
                            .form
                            .current()
                            .map(Field::value_text)
                            .unwrap_or_default();
                        view.composer.set_text(&v);
                        self.editing = true;
                    }
                    _ => {}
                }
                Outcome::Stay
            }
            _ => Outcome::Stay,
        }
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn view() -> View {
        View::new("c".into(), "m".into(), "/tmp".into())
    }

    fn press(p: &mut Budget, v: &mut View, code: KeyCode) -> Outcome {
        p.key(KeyEvent::new(code, KeyModifiers::NONE), v)
    }

    fn save(p: &mut Budget, v: &mut View) -> Action {
        match p.key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL), v) {
            Outcome::Act(a) => a,
            _ => panic!("^s did not save"),
        }
    }

    fn text_of(p: &Budget, v: &View) -> String {
        p.render(v, 72, 21, Theme::truecolor_dark())
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    /// The panel says what the budget does: it asks, and the call that
    /// reaches it can pass it by its own cost.
    #[test]
    fn the_budget_says_it_asks_and_that_a_call_can_pass_it() {
        let mut v = view();
        v.budget_usd = 5.0;
        v.budget_default = 5.0;
        // The words, whatever row they wrap onto.
        let text = text_of(&Budget::new(&v), &v)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("Ryter asks before the next call"), "{text}");
        assert!(text.contains("spend can pass the figure"), "{text}");
    }

    /// The form is the budget every session starts with. What `/budget N`
    /// gave this session alone is said above it, and saving the form does
    /// not write the session's figure as the default. A figure typed for
    /// one piece of work used to become every later session's budget.
    #[test]
    fn the_form_is_the_saved_budget_and_says_this_sessions_own() {
        let mut v = view();
        v.budget_default = 0.5;
        v.budget_usd = 2.0;
        let mut p = Budget::new(&v);
        assert_eq!(p.status(&v), "on · $2.00");
        let text = text_of(&p, &v);
        assert!(
            text.contains("this session $2.00, from /budget · every session starts with $0.50"),
            "{text}"
        );
        assert!(matches!(
            save(&mut p, &mut v),
            Action::SaveBudget { usd, .. } if usd == 0.5
        ));
    }

    /// One message and the project's month have a row each, saved with the
    /// rest, and the month's spend is shown against its budget.
    #[test]
    fn a_message_and_a_month_have_their_own_rows() {
        let mut v = view();
        v.turn_usd = 0.25;
        v.month_usd = 20.0;
        let mut month = ryter_core::project::ProjectSpend::default();
        month.add(ryter_core::Role::Build, "m", Some(21.4));
        v.project_spend = Some(month);
        let mut p = Budget::new(&v);
        assert_eq!(p.status(&v), "no session budget");
        let text = p
            .render(&v, 72, 21, Theme::truecolor_dark())
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    + "\n"
            })
            .collect::<String>();
        assert!(text.contains("ONE MESSAGE"), "{text}");
        assert!(text.contains("THIS PROJECT, A MONTH"), "{text}");
        assert!(
            text.contains("this project, this month: $21.40 of $20.00"),
            "{text}"
        );
        assert!(text.contains("Ryter asks before the next"), "{text}");
        assert!(matches!(
            save(&mut p, &mut v),
            Action::SaveBudget { usd, turn, month, .. } if usd == 0.0 && turn == 0.25 && month == 20.0
        ));
    }

    /// A session that has made no call has spent nothing. With a budget
    /// set, the panel said `spent $?.?? … a price is unknown, so no
    /// percentage` before anything was sent (reported 2026-11-11).
    #[test]
    fn a_new_session_under_a_budget_has_spent_nothing() {
        let mut v = view();
        v.budget_usd = 0.5;
        v.budget_default = 0.5;
        let text = text_of(&Budget::new(&v), &v);
        assert!(text.contains("0%  $0 of $0.50 · $0.50 left"), "{text}");
        assert!(!text.contains("$?.??"), "{text}");
        // Calls made and none priced: that is unknown, and says so.
        v.spend_unknown = true;
        let text = text_of(&Budget::new(&v), &v);
        assert!(text.contains("spent $?.?? of $0.50"), "{text}");
    }

    /// After a yes at the budget's question the gauge is against where
    /// that took the session; the budget itself stays as it was set, and
    /// the panel says both. A small budget is written whole: `$0.045` read
    /// `$0.04` beside a spend of `$0.048`.
    #[test]
    fn a_session_taken_past_its_budget_is_measured_against_the_new_mark() {
        let mut v = view();
        v.budget_usd = 0.045;
        v.budget_default = 0.045;
        v.spend = Some(0.048);
        v.budget_passed = 0.09;
        let p = Budget::new(&v);
        assert_eq!(p.status(&v), "on · $0.045");
        let text = text_of(&p, &v);
        assert!(
            text.contains("53%  $0.048 of $0.090 · $0.042 left"),
            "{text}"
        );
        assert!(
            text.contains("you said go on past $0.045: Ryter asks again at $0.090"),
            "{text}"
        );
    }

    #[test]
    fn switching_off_and_on_keeps_the_amount() {
        let mut v = view();
        v.budget_usd = 7.5;
        v.budget_default = 7.5;
        let mut p = Budget::new(&v);
        // Cursor starts on "budget".
        press(&mut p, &mut v, KeyCode::Char(' '));
        assert_eq!(
            save(&mut p, &mut v),
            Action::SaveBudget {
                usd: 0.0,
                warn: 1.0,
                turn: 0.0,
                month: 0.0,
            }
        );
        v.budget_usd = 0.0;
        v.budget_default = 0.0;
        v.budget_last = 7.5;
        let mut p = Budget::new(&v);
        press(&mut p, &mut v, KeyCode::Char(' '));
        assert!(matches!(save(&mut p, &mut v), Action::SaveBudget { usd, .. } if usd == 7.5));
    }

    /// Esc on a changed form asks: y saves, n discards, esc keeps editing.
    #[test]
    fn esc_asks_to_save_changes() {
        let mut v = view();
        let mut p = Budget::new(&v);
        // Unchanged: esc just closes.
        assert!(matches!(
            press(&mut p, &mut v, KeyCode::Esc),
            Outcome::Close
        ));
        press(&mut p, &mut v, KeyCode::Char(' ')); // switch the cap on
        assert!(matches!(press(&mut p, &mut v, KeyCode::Esc), Outcome::Stay));
        let text: String = p
            .render(&v, 72, 17, Theme::truecolor_dark())
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(text.contains("save your changes?"), "{text}");
        // esc: back to editing.
        assert!(matches!(press(&mut p, &mut v, KeyCode::Esc), Outcome::Stay));
        assert!(!p.confirm_discard);
        // esc again, then y: saved with the cap on.
        press(&mut p, &mut v, KeyCode::Esc);
        match press(&mut p, &mut v, KeyCode::Char('y')) {
            Outcome::CloseAct(Action::SaveBudget { usd, .. }) => assert!(usd > 0.0),
            _ => panic!("y must save and close"),
        }
        // n discards.
        let mut p = Budget::new(&v);
        press(&mut p, &mut v, KeyCode::Char(' '));
        press(&mut p, &mut v, KeyCode::Esc);
        assert!(matches!(
            press(&mut p, &mut v, KeyCode::Char('n')),
            Outcome::Close
        ));
    }

    /// Typing a cap while the budget is off means "turn it on at this".
    #[test]
    fn typing_an_amount_turns_the_cap_on() {
        let mut v = view();
        v.budget_usd = 0.0;
        v.budget_default = 0.0;
        let mut p = Budget::new(&v);
        press(&mut p, &mut v, KeyCode::Down);
        press(&mut p, &mut v, KeyCode::Enter);
        v.composer.set_text("$12");
        press(&mut p, &mut v, KeyCode::Enter);
        assert!(matches!(save(&mut p, &mut v), Action::SaveBudget { usd, .. } if usd == 12.0));
    }
}
