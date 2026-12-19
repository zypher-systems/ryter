//! `/btw`: a side question on the conversation, answered by the mode's own
//! model with read tools only. The card shows the answer and what it cost;
//! nothing of it enters the conversation. Esc closes it, and stops the
//! question if it is still out.

use crossterm::event::{KeyCode, KeyEvent};
use ryter_core::AgentEvent;

use super::output::{for_screen, pager_body, scroll_key};
use super::{Body, Outcome, Panel};
use crate::action::Action;
use crate::theme::Theme;
use crate::view::View;

/// One side question and, once it is back, its answer.
#[derive(Debug, Clone)]
pub struct Btw {
    question: String,
    mode: String,
    model: String,
    /// `None` while it is out.
    answer: Option<Result<Vec<String>, String>>,
    footer: String,
    scroll: usize,
}

impl Btw {
    /// The card for `question`, sent from `mode` on `model`.
    pub fn asking(question: String, mode: &str, model: &str) -> Self {
        Self {
            question,
            mode: mode.to_string(),
            model: model.to_string(),
            answer: None,
            footer: String::new(),
            scroll: 0,
        }
    }

    /// The question is still out.
    pub fn waiting(&self) -> bool {
        self.answer.is_none()
    }

    fn lines(&self) -> Vec<String> {
        let mut out = vec![
            format!("you asked: {}", for_screen(&self.question)),
            String::new(),
        ];
        match &self.answer {
            None => out.push(ryter_app::wording::btw_waiting(&self.mode, &self.model)),
            Some(Ok(rows)) => {
                out.extend(rows.iter().cloned());
                out.push(String::new());
                out.push(self.footer.clone());
            }
            Some(Err(why)) => {
                out.push(format!("no answer: {why}"));
                out.push(String::new());
                out.push(self.footer.clone());
            }
        }
        out
    }
}

impl Panel for Btw {
    fn kind(&self) -> &'static str {
        "btw"
    }

    fn title(&self, _view: &View) -> String {
        "btw · a side question".into()
    }

    fn status(&self, _view: &View) -> String {
        self.mode.clone()
    }

    fn legend(&self, _view: &View) -> String {
        if self.waiting() {
            "esc stop and close".into()
        } else {
            "↑↓ scroll · pgup pgdn page · esc close".into()
        }
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        (super::WIDE, 16)
    }

    fn render(&self, _view: &View, width: u16, height: u16, theme: Theme) -> Body {
        pager_body(&Ok(self.lines()), self.scroll, width, height, theme)
    }

    fn key(&mut self, key: KeyEvent, _view: &mut View) -> Outcome {
        match key.code {
            KeyCode::Esc if self.waiting() => Outcome::CloseAct(Action::BtwStop),
            KeyCode::Esc | KeyCode::Char('q') => Outcome::Close,
            code => {
                let n = self.lines().len();
                scroll_key(&mut self.scroll, n, code);
                Outcome::Stay
            }
        }
    }

    fn on_event(&mut self, ev: &AgentEvent, _view: &mut View) {
        let AgentEvent::Btw {
            question,
            mode,
            model,
            answer,
            error,
            usd,
        } = ev
        else {
            return;
        };
        if !self.waiting() || *question != self.question {
            return;
        }
        self.mode = mode.as_str().to_string();
        self.model = model.clone();
        self.footer = ryter_app::wording::btw_footer(mode.as_str(), model, *usd);
        self.answer = Some(match (answer, error) {
            (Some(a), stopped) => {
                let mut rows: Vec<String> = a.lines().map(for_screen).collect();
                if let Some(why) = stopped {
                    rows.push(String::new());
                    rows.push(format!("({why})"));
                }
                Ok(rows)
            }
            (None, Some(why)) => Err(why.clone()),
            (None, None) => Err("the model said nothing".into()),
        });
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}
