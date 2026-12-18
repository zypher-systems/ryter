//! `/models` → on a model's row: override its context window or its price.
//! Saved to `~/.ryter/models.toml` through ryter-app, as the window's
//! Settings > Models saves them; `config.toml` is not touched.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;
use ryter_app::overrides;
use ryter_core::{ModelInfo, format_tokens};

use super::{Body, Outcome, Panel, widgets};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

/// The rows: the window, then the price.
const ROWS: usize = 2;

/// One model's overrides.
#[derive(Debug, Clone)]
pub struct ModelOverride {
    model: String,
    /// What the model's list says, for the rows' "listed" values.
    listed: ModelInfo,
    selected: usize,
    /// Typing a value for the selected row.
    editing: bool,
    error: Option<String>,
}

impl ModelOverride {
    /// For `listed`, a row of `/models`.
    pub fn new(listed: &ModelInfo) -> Self {
        Self {
            model: listed.id.clone(),
            listed: listed.clone(),
            selected: 0,
            editing: false,
            error: None,
        }
    }

    fn window_value(&self, view: &View) -> (String, &'static str) {
        match view.context_windows.get(&self.model) {
            Some(w) => (format_tokens(*w), "yours"),
            None => match self.listed.context_length {
                Some(w) => (format_tokens(w), "listed"),
                None => (
                    format_tokens(ryter_core::window_for(&self.model)),
                    "assumed",
                ),
            },
        }
    }

    fn price_value(&self, view: &View) -> (String, &'static str) {
        match view.pricing.get(&self.model) {
            Some(p) => (
                format!(
                    "${} in · ${} out{}",
                    overrides::rate_text(p.input_per_million),
                    overrides::rate_text(p.output_per_million),
                    p.cached_per_million
                        .map(|c| format!(" · ${} cached", overrides::rate_text(Some(c))))
                        .unwrap_or_default()
                ),
                "yours",
            ),
            None => match (
                self.listed.input_per_million,
                self.listed.output_per_million,
            ) {
                (Some(i), Some(o)) if i >= 0.0 && o >= 0.0 => (
                    format!(
                        "${} in · ${} out",
                        overrides::rate_text(Some(i)),
                        overrides::rate_text(Some(o))
                    ),
                    "listed",
                ),
                _ => ("unknown".into(), "$?.??"),
            },
        }
    }

    /// What the field opens with: the override saved, else empty.
    fn current_text(&self, view: &View) -> String {
        if self.selected == 0 {
            view.context_windows
                .get(&self.model)
                .map(|w| w.to_string())
                .unwrap_or_default()
        } else {
            view.pricing
                .get(&self.model)
                .map(overrides::price_line)
                .unwrap_or_default()
        }
    }

    fn label(&self) -> &'static str {
        if self.selected == 0 {
            "context window"
        } else {
            "price per M: in out [cached] [cache write]"
        }
    }

    /// The typed value, as the action that saves it.
    fn save(&self, text: &str) -> Result<Action, String> {
        let model = self.model.clone();
        if self.selected == 0 {
            overrides::parse_window(text).map(|window| Action::SetContextWindow { model, window })
        } else {
            overrides::parse_price_line(text).map(|price| Action::SetPrice { model, price })
        }
    }

    fn clear(&self) -> Action {
        let model = self.model.clone();
        if self.selected == 0 {
            Action::SetContextWindow {
                model,
                window: None,
            }
        } else {
            Action::SetPrice { model, price: None }
        }
    }
}

impl Panel for ModelOverride {
    fn kind(&self) -> &'static str {
        "model override"
    }

    fn title(&self, _view: &View) -> String {
        format!("override · {}", self.model)
    }

    fn legend(&self, _view: &View) -> String {
        if self.editing {
            "type · enter save (empty clears) · esc back".into()
        } else {
            "↑↓ move · enter change · d clear · esc back".into()
        }
    }

    fn input(&self, _view: &View) -> Option<String> {
        self.editing.then(|| self.label().into())
    }

    fn prefill(&self, view: &View) -> Option<String> {
        self.editing.then(|| self.current_text(view))
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        (super::MEDIUM, 9)
    }

    fn render(&self, view: &View, width: u16, _height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let (window, wfrom) = self.window_value(view);
        let (price, pfrom) = self.price_value(view);
        let mut lines: Vec<Line<'static>> = vec![
            widgets::list_row(
                "·",
                "context window",
                &window,
                wfrom,
                self.selected == 0,
                w,
                theme,
                None,
            ),
            widgets::list_row(
                "·",
                "price per M tokens",
                &price,
                pfrom,
                self.selected == 1,
                w,
                theme,
                None,
            ),
            widgets::blank(theme),
            widgets::note(
                &wrap::truncate(
                    if self.selected == 0 {
                        "tokens, like 128000 or 128k · what Ryter measures context and compacts by"
                    } else {
                        "dollars per million: input and output, then cached and cache write if wanted"
                    },
                    w.saturating_sub(2),
                ),
                theme,
            ),
            widgets::note(
                &wrap::truncate(
                    "saved to ~/.ryter/models.toml · config.toml is left as it is",
                    w.saturating_sub(2),
                ),
                theme,
            ),
        ];
        if let Some(e) = &self.error {
            lines.push(widgets::colored(
                &wrap::truncate(&format!("✕ {e}"), w.saturating_sub(2)),
                theme.error,
                theme,
            ));
        }
        Body {
            lines,
            scroll: None,
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        if self.editing {
            return match key.code {
                KeyCode::Esc => {
                    self.editing = false;
                    self.error = None;
                    view.composer.clear();
                    Outcome::Stay
                }
                KeyCode::Enter => match self.save(view.composer.text()) {
                    Ok(a) => {
                        self.editing = false;
                        self.error = None;
                        view.composer.clear();
                        Outcome::Act(a)
                    }
                    Err(e) => {
                        self.error = Some(e);
                        Outcome::Stay
                    }
                },
                _ => {
                    super::edit_field(&mut view.composer, key);
                    self.error = None;
                    Outcome::Stay
                }
            };
        }
        match key.code {
            KeyCode::Esc | KeyCode::Left => Outcome::Close,
            KeyCode::Up => {
                self.selected = super::step(self.selected, -1, ROWS);
                Outcome::Stay
            }
            KeyCode::Down | KeyCode::Tab => {
                self.selected = super::step(self.selected, 1, ROWS);
                Outcome::Stay
            }
            KeyCode::Enter => {
                self.editing = true;
                self.error = None;
                Outcome::Stay
            }
            KeyCode::Char('d') | KeyCode::Delete => Outcome::Act(self.clear()),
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
    use crossterm::event::KeyModifiers;

    /// A key to the panel on top, as the TUI's loop sends it.
    fn press(v: &mut View, code: KeyCode) -> Action {
        let a = crate::panel::handle_key(v, KeyEvent::new(code, KeyModifiers::NONE));
        crate::panel::sync_composer(v);
        a
    }

    fn listed() -> ModelInfo {
        ModelInfo {
            id: "x/model".into(),
            context_length: Some(200_000),
            input_per_million: Some(3.0),
            output_per_million: Some(15.0),
            cached_per_million: None,
            cache_write_per_million: None,
            connection: Some("c".into()),
            created: None,
            tools: Some(true),
            images: None,
            runtime: None,
            reasoning: None,
        }
    }

    fn shown(v: &View) -> String {
        let p = v.panels.top().expect("open");
        p.render(v, 78, 9, Theme::truecolor_dark())
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn a_window_and_a_price_are_typed_and_saved() {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.context_windows.insert("x/model".into(), 64_000);
        v.panels.push(Box::new(ModelOverride::new(&listed())));
        crate::panel::sync_composer(&mut v);
        assert!(matches!(press(&mut v, KeyCode::Enter), Action::None));
        assert_eq!(v.panels.wants_input(&v).as_deref(), Some("context window"));
        assert_eq!(v.composer.text(), "64000", "opens on the saved value");
        v.composer.set_text("32k");
        match press(&mut v, KeyCode::Enter) {
            Action::SetContextWindow { model, window } => {
                assert_eq!(model, "x/model");
                assert_eq!(window, Some(32_000));
            }
            other => panic!("{other:?}"),
        }
        assert!(v.panels.wants_input(&v).is_none());
        press(&mut v, KeyCode::Down);
        press(&mut v, KeyCode::Enter);
        v.composer.set_text("3");
        assert!(matches!(press(&mut v, KeyCode::Enter), Action::None));
        assert!(shown(&v).contains("input and output both"), "{}", shown(&v));
        v.composer.set_text("2 6 0.5");
        match press(&mut v, KeyCode::Enter) {
            Action::SetPrice {
                price: Some(pr), ..
            } => {
                assert_eq!(pr.input_per_million, Some(2.0));
                assert_eq!(pr.cached_per_million, Some(0.5));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            press(&mut v, KeyCode::Char('d')),
            Action::SetPrice { price: None, .. }
        ));
    }

    #[test]
    fn the_rows_say_where_each_value_comes_from() {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.panels.push(Box::new(ModelOverride::new(&listed())));
        let t = shown(&v);
        assert!(t.contains("200k") && t.contains("listed"), "{t}");
        v.context_windows.insert("x/model".into(), 32_000);
        v.pricing.insert(
            "x/model".into(),
            ryter_core::PriceOverride {
                input_per_million: Some(1.0),
                output_per_million: Some(2.0),
                ..Default::default()
            },
        );
        let t = shown(&v);
        assert!(t.contains("32k") && t.contains("yours"), "{t}");
        assert!(t.contains("$1 in · $2 out"), "{t}");
    }
}
