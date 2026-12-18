//! `/commit` — choose the files, read (or edit) a drafted message, see the
//! receipt, commit.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::Line;
use ryter_core::AgentEvent;
use ryter_core::review::{self, Receipt, Status};

use super::{Body, Outcome, Panel, PanelEnv, widgets};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    /// Waiting for the model's draft.
    Drafting,
    /// Message shown; ready to commit.
    Ready,
    /// The composer holds the message.
    Editing,
    /// Commit sent to git.
    Committing,
    /// Held by the pre-commit secret check (0.80.0): what it found, by
    /// file and line. Enter commits anyway, `n` goes back.
    Held(Vec<ryter_core::secret_scan::SecretFinding>),
}

/// Commit panel.
#[derive(Debug, Clone)]
pub struct Commit {
    files: Vec<(review::FileChange, bool)>,
    selected: usize,
    message: String,
    stage: Stage,
    receipt: Receipt,
    error: Option<String>,
    /// `view.now_ms` when the secret check held the commit: the question
    /// opened on its own, so an Enter in its first half second, or one
    /// still held from the Enter that sent the commit, is no answer.
    held_ms: u64,
    /// The last Enter outside the message field, to tell a held key from a
    /// fresh press.
    last_enter_ms: Option<u64>,
}

impl Commit {
    /// Open on everything uncommitted, all chosen, and ask for a draft.
    pub fn new(view: &View, env: &PanelEnv) -> (Self, Action) {
        let base = review::head_base(&env.cwd);
        let (files, error) = match review::changes(&env.cwd, &base) {
            Ok(c) => (c.files.into_iter().map(|f| (f, true)).collect(), None),
            Err(e) => (Vec::new(), Some(super::changes::plain(&e))),
        };
        let since = review::head_time_ms(&env.cwd).unwrap_or(0);
        let spend = ryter_core::project::spend_since(&env.home, &env.cwd, since);
        let receipt = Receipt {
            models: spend.models.into_iter().map(|(m, _)| m).collect(),
            usd: spend.usd,
            partial: spend.unpriced > 0,
            tests: view.last_tests.clone(),
            tests_stale: view.tests_stale,
        };
        let mut c = Self {
            files,
            selected: 0,
            message: String::new(),
            stage: Stage::Ready,
            receipt,
            error,
            held_ms: 0,
            last_enter_ms: None,
        };
        let act = if c.files.is_empty() {
            if c.error.is_none() {
                c.error = Some("nothing to commit: the files match the last commit".into());
            }
            Action::None
        } else {
            c.stage = Stage::Drafting;
            Action::DraftCommit(c.chosen())
        };
        (c, act)
    }

    fn chosen(&self) -> Vec<String> {
        self.files
            .iter()
            .filter(|(_, on)| *on)
            .map(|(f, _)| f.path.clone())
            .collect()
    }

    /// The message as it will be committed.
    fn full_message(&self, view: &View) -> String {
        if view.ui.receipts {
            review::with_receipt(&self.message, &self.receipt)
        } else {
            format!("{}\n", self.message.trim_end())
        }
    }
}

impl Panel for Commit {
    fn kind(&self) -> &'static str {
        "commit"
    }

    fn title(&self, _view: &View) -> String {
        "commit".into()
    }

    fn status(&self, _view: &View) -> String {
        let n = self.files.iter().filter(|(_, on)| *on).count();
        format!("{n} of {} files", self.files.len())
    }

    fn legend(&self, _view: &View) -> String {
        if self.files.is_empty() {
            return "t receipt on/off · esc".into();
        }
        match self.stage {
            Stage::Editing => "type · shift/alt+enter new line · enter done · esc cancel".into(),
            Stage::Drafting => "drafting the message… · space choose files · esc".into(),
            Stage::Committing => "committing…".into(),
            Stage::Held(_) => ryter_app::wording::COMMIT_HELD_KEYS.into(),
            Stage::Ready => {
                "enter commit · e edit · d redraft · space choose file · t receipt · esc".into()
            }
        }
    }

    fn input(&self, _view: &View) -> Option<String> {
        (self.stage == Stage::Editing).then(|| "commit message".into())
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        if self.files.is_empty() {
            (super::WIDE, 3)
        } else {
            (100, 40)
        }
    }

    fn render(&self, view: &View, width: u16, height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let h = usize::from(height).max(4);
        let mut lines: Vec<Line<'static>> = Vec::new();
        if self.files.is_empty() {
            let why = self.error.as_deref().unwrap_or("nothing to commit");
            for row in wrap::wrap_plain(why, w.saturating_sub(2)) {
                lines.push(widgets::text(&row, theme));
            }
            return Body {
                lines,
                scroll: None,
            };
        }
        let list_h = self.files.len().min((h / 3).max(3));
        let first = super::window(self.selected, self.files.len(), list_h);
        let hidden = self.files.len() - list_h;
        for (i, (f, on)) in self.files.iter().enumerate().skip(first).take(list_h) {
            let color = match f.status {
                Status::Added => theme.success,
                Status::Modified => theme.warn,
                Status::Deleted => theme.error,
            };
            let stat = if f.binary {
                "binary".to_string()
            } else {
                format!("+{} −{}", f.added, f.removed)
            };
            lines.push(widgets::list_row(
                if *on { "[x]" } else { "[ ]" },
                &format!("{} {}", f.status.letter(), f.path),
                "",
                &stat,
                i == self.selected,
                w,
                theme,
                Some(color),
            ));
        }
        // A list cut short says so: seven files must never read as five.
        if hidden > 0 {
            let above = first;
            let below = hidden - above;
            let where_ = match (above, below) {
                (0, n) => format!("{n} more below · ↑↓"),
                (n, 0) => format!("{n} more above · ↑↓"),
                (a, b) => format!("{a} more above · {b} below · ↑↓"),
            };
            lines.push(widgets::note(&where_, theme));
        }
        lines.push(widgets::blank(theme));
        match &self.stage {
            Stage::Drafting => lines.push(widgets::note(
                "drafting a message from the diff and this conversation…",
                theme,
            )),
            Stage::Editing => lines.push(widgets::note("editing the message below", theme)),
            Stage::Held(findings) => {
                let head = ryter_app::wording::commit_held_head(findings.len());
                lines.push(widgets::colored(&head, theme.warn, theme));
                for row in ryter_app::wording::commit_held_rows(findings) {
                    for r in wrap::wrap_plain(&format!("  {row}"), w.saturating_sub(2)) {
                        lines.push(widgets::colored(&r, theme.warn, theme));
                    }
                }
                for r in wrap::wrap_plain(ryter_app::wording::COMMIT_HELD_NOTE, w.saturating_sub(2))
                {
                    lines.push(widgets::note(&r, theme));
                }
            }
            _ => {
                let full = self.full_message(view);
                for (i, l) in full.lines().enumerate() {
                    for row in wrap::wrap_plain(l, w.saturating_sub(2)) {
                        lines.push(if i == 0 {
                            widgets::colored(&row, theme.accent, theme)
                        } else if l.starts_with("Ryter: ") {
                            widgets::colored(&row, theme.dim, theme)
                        } else {
                            widgets::text(&row, theme)
                        });
                    }
                }
            }
        }
        if let Some(e) = &self.error {
            lines.push(widgets::blank(theme));
            for row in wrap::wrap_plain(e, w.saturating_sub(2)) {
                lines.push(widgets::colored(&row, theme.error, theme));
            }
        }
        let receipt_note = if view.ui.receipts {
            "receipt on · t turns it off"
        } else {
            "receipt off · t adds model, cost, tests and review to the message"
        };
        if lines.len() + 2 < h {
            while lines.len() + 1 < h {
                lines.push(widgets::blank(theme));
            }
            lines.push(widgets::note(receipt_note, theme));
        }
        lines.truncate(h);
        Body {
            lines,
            scroll: None,
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        if self.stage == Stage::Editing {
            let shift = key
                .modifiers
                .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT);
            return match key.code {
                KeyCode::Esc => {
                    self.stage = Stage::Ready;
                    view.composer.clear();
                    Outcome::Stay
                }
                KeyCode::Enter if shift => {
                    view.composer.newline();
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    let text = view.composer.text().trim().to_string();
                    if !text.is_empty() {
                        self.message = text;
                    }
                    self.stage = Stage::Ready;
                    view.composer.clear();
                    Outcome::Stay
                }
                KeyCode::Up => {
                    view.composer.up();
                    Outcome::Stay
                }
                KeyCode::Down => {
                    view.composer.down();
                    Outcome::Stay
                }
                _ => {
                    super::edit_field(&mut view.composer, key);
                    Outcome::Stay
                }
            };
        }
        // Every Enter is recorded, so the one that sent the commit, still
        // held down when the check holds it, is seen as the same key.
        let enter_held = key.code == KeyCode::Enter
            && super::modal::enter_held(self.held_ms, &mut self.last_enter_ms, view.now_ms);
        // A held commit is a question like every other: Enter is the yes,
        // `n` (or Esc) goes back to the commit, nothing committed. It opened
        // on its own, so an Enter or `y` in its first half second, or an
        // Enter still held from before, is no answer.
        if matches!(self.stage, Stage::Held(_)) {
            return match key.code {
                KeyCode::Enter if enter_held => Outcome::Stay,
                KeyCode::Char('y' | 'Y')
                    if view.now_ms < self.held_ms + super::modal::ENTER_GUARD_MS =>
                {
                    Outcome::Stay
                }
                KeyCode::Enter | KeyCode::Char('y' | 'Y') => {
                    let paths = self.chosen();
                    self.stage = Stage::Committing;
                    Outcome::Act(Action::Commit {
                        paths,
                        message: self.full_message(view),
                        anyway: true,
                    })
                }
                KeyCode::Esc | KeyCode::Char('n' | 'N') => {
                    self.stage = Stage::Ready;
                    Outcome::Stay
                }
                _ => Outcome::Stay,
            };
        }
        match key.code {
            KeyCode::Esc => Outcome::Close,
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                Outcome::Stay
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(self.files.len().saturating_sub(1));
                Outcome::Stay
            }
            KeyCode::Char(' ') => {
                if let Some((_, on)) = self.files.get_mut(self.selected) {
                    *on = !*on;
                }
                Outcome::Stay
            }
            KeyCode::Char('t') => {
                let on = !view.ui.receipts;
                Outcome::Act(Action::SetReceipts(on))
            }
            _ if self.stage != Stage::Ready => Outcome::Stay,
            KeyCode::Char('e') => {
                // Enter field mode here, with the text: the sync after this
                // key would start an empty field.
                view.composer.begin_field("commit message", &self.message);
                self.stage = Stage::Editing;
                Outcome::Stay
            }
            KeyCode::Char('d') if !self.chosen().is_empty() => {
                self.stage = Stage::Drafting;
                self.error = None;
                Outcome::Act(Action::DraftCommit(self.chosen()))
            }
            KeyCode::Enter => {
                let paths = self.chosen();
                if view.busy {
                    self.error = Some("wait for the turn to finish before committing".into());
                } else if paths.is_empty() {
                    self.error = Some("choose at least one file (space)".into());
                } else if self.message.trim().is_empty() {
                    self.error = Some("the message is empty: e to write one".into());
                } else {
                    self.error = None;
                    self.stage = Stage::Committing;
                    return Outcome::Act(Action::Commit {
                        paths,
                        message: self.full_message(view),
                        anyway: false,
                    });
                }
                Outcome::Stay
            }
            _ => Outcome::Stay,
        }
    }

    fn on_event(&mut self, ev: &AgentEvent, view: &mut View) {
        match ev {
            AgentEvent::CommitDraft { message, error } if self.stage == Stage::Drafting => {
                self.stage = Stage::Ready;
                if let Some(m) = message {
                    self.message = m.clone();
                }
                self.error = error
                    .as_ref()
                    .map(|e| format!("couldn't draft a message: {e} · e to write one"));
            }
            AgentEvent::CommitHeld { findings } if self.stage == Stage::Committing => {
                self.stage = Stage::Held(findings.clone());
                self.held_ms = view.now_ms;
            }
            AgentEvent::Committed { error: Some(e), .. } => {
                self.stage = Stage::Ready;
                self.error = Some(format!("git refused the commit: {}", e.trim()));
            }
            _ => {}
        }
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ryter_core::review::{FileChange, Status};

    fn text(body: Body) -> String {
        body.lines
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

    fn one_file(stage: Stage) -> Commit {
        Commit {
            files: vec![(
                FileChange {
                    path: "conf.py".into(),
                    status: Status::Added,
                    added: 2,
                    removed: 0,
                    binary: false,
                },
                true,
            )],
            selected: 0,
            message: "Add the config".into(),
            stage,
            receipt: Receipt::default(),
            error: None,
            held_ms: 0,
            last_enter_ms: None,
        }
    }

    /// A commit the secret check held names file, line and kind, with
    /// Enter to commit anyway and `n` to go back (0.80.0).
    #[test]
    fn a_held_commit_asks_before_it_goes_ahead() {
        use crossterm::event::KeyEvent;
        use ryter_core::secret_scan::SecretFinding;
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        let mut c = one_file(Stage::Committing);
        let findings = vec![SecretFinding {
            path: "conf.py".into(),
            line: Some(2),
            kind: "AWS access key".into(),
        }];
        c.on_event(
            &AgentEvent::CommitHeld {
                findings: findings.clone(),
            },
            &mut v,
        );
        assert_eq!(c.stage, Stage::Held(findings));
        let shown = text(c.render(&v, 90, 30, Theme::truecolor_dark()));
        assert!(
            shown.contains("This commit looks like it holds a secret:"),
            "{shown}"
        );
        assert!(shown.contains("conf.py:2 · AWS access key"), "{shown}");
        assert_eq!(c.legend(&v), ryter_app::wording::COMMIT_HELD_KEYS);
        // n: back, nothing sent.
        let back = c.key(KeyEvent::from(KeyCode::Char('n')), &mut v);
        assert!(matches!(back, Outcome::Stay));
        assert_eq!(c.stage, Stage::Ready);
        // Held again, Enter past the guard: the same commit, anyway.
        c.stage = Stage::Held(Vec::new());
        v.now_ms += 1_000;
        let yes = c.key(KeyEvent::from(KeyCode::Enter), &mut v);
        let Outcome::Act(Action::Commit { paths, anyway, .. }) = yes else {
            panic!("Enter commits anyway")
        };
        assert!(anyway);
        assert_eq!(paths, vec!["conf.py".to_string()]);
        assert_eq!(c.stage, Stage::Committing);
        // A plain Enter on a ready commit is not past the check.
        c.stage = Stage::Ready;
        let Outcome::Act(Action::Commit { anyway, .. }) =
            c.key(KeyEvent::from(KeyCode::Enter), &mut v)
        else {
            panic!("Enter commits")
        };
        assert!(!anyway);
    }

    /// The Enter that sent the commit, held down or tapped twice, never
    /// answers the secret check's question: only a fresh press after the
    /// first half second commits anyway (0.80.0 review).
    #[test]
    fn a_held_enter_never_commits_past_the_check() {
        use crossterm::event::KeyEvent;
        use ryter_core::secret_scan::SecretFinding;
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.now_ms = 10_000;
        let mut c = one_file(Stage::Ready);
        let Outcome::Act(Action::Commit { anyway, .. }) =
            c.key(KeyEvent::from(KeyCode::Enter), &mut v)
        else {
            panic!("Enter commits")
        };
        assert!(!anyway);
        v.now_ms += 40;
        let findings = vec![SecretFinding {
            path: "conf.py".into(),
            line: Some(2),
            kind: "AWS access key".into(),
        }];
        c.on_event(&AgentEvent::CommitHeld { findings }, &mut v);
        assert!(matches!(c.stage, Stage::Held(_)));
        // Autorepeat of the same Enter, then a quick second tap and a `y`
        // inside the guard: none of them commit.
        for (dt, code) in [
            (30, KeyCode::Enter),
            (30, KeyCode::Enter),
            (100, KeyCode::Char('y')),
        ] {
            v.now_ms += dt;
            assert!(matches!(c.key(KeyEvent::from(code), &mut v), Outcome::Stay));
            assert!(matches!(c.stage, Stage::Held(_)));
        }
        // A held key keeps repeating past the guard: still the same key.
        for _ in 0..20 {
            v.now_ms += 40;
            assert!(matches!(
                c.key(KeyEvent::from(KeyCode::Enter), &mut v),
                Outcome::Stay
            ));
        }
        assert!(matches!(c.stage, Stage::Held(_)));
        // Let go, then a fresh press: commit anyway.
        v.now_ms += 1_000;
        let Outcome::Act(Action::Commit { anyway, .. }) =
            c.key(KeyEvent::from(KeyCode::Enter), &mut v)
        else {
            panic!("a fresh Enter commits anyway")
        };
        assert!(anyway);
    }

    /// On a short screen the file list says how many files are out of
    /// sight, so a commit of seven files never reads as five.
    #[test]
    fn a_short_list_says_how_many_more() {
        let files = (1..=7)
            .map(|i| {
                (
                    FileChange {
                        path: format!("src/f{i}.rs"),
                        status: Status::Added,
                        added: i,
                        removed: 0,
                        binary: false,
                    },
                    true,
                )
            })
            .collect();
        let c = Commit {
            files,
            selected: 0,
            message: "Add seven".into(),
            stage: Stage::Ready,
            receipt: Receipt::default(),
            error: None,
            held_ms: 0,
            last_enter_ms: None,
        };
        let v = View::new("c".into(), "m".into(), "/tmp".into());
        let short = text(c.render(&v, 90, 12, Theme::truecolor_dark()));
        assert!(short.contains("src/f4.rs"), "{short}");
        assert!(!short.contains("src/f5.rs"), "{short}");
        assert!(short.contains("3 more"), "{short}");
        let tall = text(c.render(&v, 90, 40, Theme::truecolor_dark()));
        assert!(
            tall.contains("src/f7.rs") && !tall.contains("more"),
            "{tall}"
        );
    }
}
