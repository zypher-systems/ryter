//! Reasoning effort levels (0.77.0): which levels a model on a connection
//! takes, and what each wire is sent for one.
//!
//! The levels are Ryter's own words, the same in both screens: `none`,
//! `minimal`, `low`, `medium`, `high`, `xhigh`, `max`. A model is offered
//! only the ones its wire and family take ([`levels_for`]): what is not
//! offered could be a 400.
//!
//! What each wire is sent:
//! - Anthropic Messages, Claude 4.6 and later: `thinking: adaptive` and
//!   `output_config.effort` (`low` to `max`; `xhigh` from 4.7). `none` is
//!   thinking left out, offered only where leaving it out turns it off
//!   (4.6 to 4.8): later models always think, and refuse `disabled`.
//! - Anthropic Messages, earlier Claude: `thinking.budget_tokens` (1024,
//!   8192, 16384, 32768 for `max`), cut below `max_tokens`.
//! - OpenAI: `reasoning.effort` on the Responses wire, `reasoning_effort`
//!   on Chat Completions, by family (`minimal` on GPT-5, `none` from 5.1,
//!   `xhigh` from 5.2).
//! - OpenRouter: `reasoning.effort`, which it maps for each host
//!   (`none` to `xhigh`; there is no `max`).
//! - SpaceXSI: nothing until #134's provider proof
//!   ([`SPACEXSI_EFFORT_PROVEN`]).
//! - Any other server: nothing; an unknown field can be a 400.

use serde::{Deserialize, Serialize};

use crate::config::ConnectionConfig;

/// Whether SpaceXSI's wire has been proved to take an effort (#134). Off
/// until a real key has run it: until then no level is offered there and
/// none is sent.
pub const SPACEXSI_EFFORT_PROVEN: bool = false;

/// Whether the Responses wire has been proved to take back
/// `reasoning.encrypted_content` within a tool loop (#134). Off, and the
/// carry is not built: no request asks for it (`include`), and nothing a
/// reply held is sent again. It lands with #134's provider fixture.
pub const RESPONSES_REASONING_CARRY_PROVEN: bool = false;

/// What an effort chosen with `/effort` (or the window's chip) is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// The next message alone: used up when its turn starts.
    Next,
    /// Every message from now until the session changes.
    Session,
}

impl Scope {
    /// The word both screens use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Next => "next",
            Self::Session => "session",
        }
    }
}

/// An effort chosen over the mode's and the model's: for the next message,
/// for the session, or both (the next message's wins for its turn).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Override {
    /// The next message's, until its turn starts.
    pub next: Option<String>,
    /// The session's.
    pub session: Option<String>,
    /// The one the turn in progress uses, taken from `next` at its start.
    pub turn: Option<String>,
}

impl Override {
    /// A choice as it is held: a level's word, `default` (the model's own:
    /// nothing sent), or `None` for `auto` (no override). `Err` says what is
    /// wrong, in the words both screens show.
    pub fn choice(word: Option<&str>) -> Result<Option<String>, String> {
        let Some(w) = word.map(|w| w.trim().to_ascii_lowercase()) else {
            return Ok(Option::None);
        };
        match w.as_str() {
            "" | "auto" => Ok(Option::None),
            "default" | "model's own" | "own" => Ok(Some("default".into())),
            w => Level::parse(w)
                .map(|l| Some(l.as_str().to_string()))
                .ok_or_else(|| {
                    format!(
                        "No effort called {w}: it is auto, one of {}, or default.",
                        Level::ALL.map(Level::as_str).join(", ")
                    )
                }),
        }
    }

    /// Set the choice for `scope`; `None` clears it.
    pub fn set(&mut self, scope: Scope, choice: Option<String>) {
        match scope {
            Scope::Next => self.next = choice,
            Scope::Session => self.session = choice,
        }
    }

    /// A turn starts: the next message's choice is used up by it.
    pub fn start_turn(&mut self) {
        self.turn = self.next.take();
    }

    /// The turn ended.
    pub fn end_turn(&mut self) {
        self.turn = Option::None;
    }

    /// What the turn in progress is to send, when it overrides: the turn's
    /// choice, else the session's. `Some(None)` is the model's own (nothing
    /// sent); `None` is no override.
    pub fn in_force(&self) -> Option<Option<String>> {
        let w = self.turn.as_ref().or(self.session.as_ref())?;
        Some((w != "default").then(|| w.clone()))
    }
}

/// How hard a model reasons, in Ryter's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// No reasoning.
    None,
    /// The least a model that always reasons does.
    Minimal,
    /// Low.
    Low,
    /// Medium.
    Medium,
    /// High.
    High,
    /// Above high (OpenAI's and Anthropic's `xhigh`).
    #[serde(rename = "xhigh")]
    XHigh,
    /// As much as the model will (Anthropic's `max`).
    Max,
}

impl Level {
    /// Every level, least first: the order both screens list them.
    pub const ALL: [Level; 7] = [
        Level::None,
        Level::Minimal,
        Level::Low,
        Level::Medium,
        Level::High,
        Level::XHigh,
        Level::Max,
    ];

    /// The word, as the screens show it and the files save it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// A level from its word, any case. `None` for anything else (`auto`,
    /// `default`, `off`: those are choices, not levels).
    pub fn parse(word: &str) -> Option<Self> {
        let w = word.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|l| l.as_str() == w)
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which way a connection is sent an effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    /// Anthropic's Messages API.
    Anthropic,
    /// OpenAI: `responses` says which of its wires.
    OpenAi {
        /// The Responses wire (`reasoning.effort`); else Chat Completions
        /// (`reasoning_effort`).
        responses: bool,
    },
    /// OpenRouter: `reasoning.effort`.
    OpenRouter,
    /// SpaceXSI, gated on #134.
    SpaceXsi,
    /// Anything else: nothing is sent.
    Other,
}

impl Wire {
    /// The wire a connection is sent an effort on.
    pub fn of(conn: &ConnectionConfig) -> Self {
        Self::from_parts(&conn.kind, &conn.api_backend, &conn.base_url)
    }

    /// [`Self::of`] from the connection's kind, `api_backend` and base URL.
    pub fn from_parts(kind: &str, backend: &str, base_url: &str) -> Self {
        if backend == "messages" {
            return Self::Anthropic;
        }
        if kind == "openrouter" || base_url.contains("openrouter.ai") {
            return Self::OpenRouter;
        }
        if kind == "openai" || base_url.contains("api.openai.com") {
            return Self::OpenAi {
                responses: backend == "responses",
            };
        }
        if kind == "spacexsi" || kind == "spacexai" {
            return Self::SpaceXsi;
        }
        Self::Other
    }
}

/// The levels `model` on `conn` takes, least first. Empty: no level is
/// sent there, and the screens offer only `auto` and the model's own.
pub fn levels_for(conn: &ConnectionConfig, model: &str) -> Vec<Level> {
    levels_on(Wire::of(conn), model, None)
}

/// What the catalogs say of whether `model` on the connection called
/// `connection` reasons: the connection's cached model list (OpenRouter's
/// `supported_parameters`), else models.dev's `reasoning`. `None`: neither
/// says. The screens offer, and the request body is fitted to,
/// [`levels_on`] with this, so the two never differ.
pub fn reasons(home: &std::path::Path, connection: &str, model: &str) -> Option<bool> {
    crate::llm::model_cache::load(home, connection)
        .and_then(|(models, _)| models.into_iter().find(|m| m.id == model))
        .and_then(|m| m.reasoning)
        .or_else(|| crate::prices::load(home).and_then(|c| c.reasons(model)))
}

/// [`levels_for`] on a wire, with what a catalog said of the model:
/// `reasons` is OpenRouter's `supported_parameters` naming `reasoning`, or
/// models.dev's `reasoning`. `Some(false)` offers nothing.
pub fn levels_on(wire: Wire, model: &str, reasons: Option<bool>) -> Vec<Level> {
    use Level::*;
    if reasons == Some(false) {
        return Vec::new();
    }
    match wire {
        Wire::Anthropic => claude_levels(model, true),
        // A model this does not know may be a newer reasoning model: what
        // every one of them takes.
        Wire::OpenAi { .. } => openai_levels(model).unwrap_or_else(|| vec![Low, Medium, High]),
        Wire::OpenRouter => {
            let short = model.rsplit('/').next().unwrap_or(model);
            if crate::llm::claude_version(model).is_some() {
                // OpenRouter has no `max`.
                return claude_levels(model, false);
            }
            if let Some(l) = openai_levels(short).filter(|_| model.starts_with("openai/")) {
                return l;
            }
            match reasons {
                Some(true) => vec![None, Minimal, Low, Medium, High, XHigh],
                // Unknown: what every reasoning model there takes.
                _ => vec![Low, Medium, High],
            }
        }
        Wire::SpaceXsi if SPACEXSI_EFFORT_PROVEN => vec![Low, High],
        Wire::SpaceXsi | Wire::Other => Vec::new(),
    }
}

/// Claude's levels; `max` only on Anthropic's own wire.
fn claude_levels(model: &str, own: bool) -> Vec<Level> {
    use Level::*;
    let mut out = match crate::llm::claude_version(model) {
        // Budget thinking: off, or a budget.
        Some(v) if v < (4, 6) => vec![None, Low, Medium, High, Max],
        Some((4, 6)) => vec![None, Low, Medium, High, Max],
        // Without `thinking` these run without it.
        Some(v) if v < (5, 0) => vec![None, Low, Medium, High, XHigh, Max],
        // Always reasons: `disabled` is a 400.
        Some(_) => vec![Low, Medium, High, XHigh, Max],
        // A proxy's own name on a Messages wire: the budget form.
        Option::None => vec![None, Low, Medium, High],
    };
    if !own {
        out.retain(|l| *l != Max);
    }
    out
}

/// OpenAI's reasoning families: empty for one that takes no effort
/// (GPT-4 and its kind), `None` for a model this does not know.
fn openai_levels(model: &str) -> Option<Vec<Level>> {
    use Level::*;
    let m = model.to_ascii_lowercase();
    if m.starts_with('o') && m[1..].starts_with(|c: char| c.is_ascii_digit()) {
        return Some(vec![Low, Medium, High]);
    }
    if m.starts_with("chatgpt-") || m.starts_with("gpt-3") {
        return Some(Vec::new());
    }
    let rest = m.strip_prefix("gpt-")?;
    let mut nums = rest
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty());
    let major: u32 = nums.next()?.parse().ok()?;
    if major < 5 {
        return Some(Vec::new());
    }
    // `gpt-5`, `gpt-5-mini`: no minor; `gpt-5.1`: minor 1.
    let minor: u32 = rest
        .strip_prefix(&major.to_string())
        .and_then(|r| r.strip_prefix('.'))
        .and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let v = (major, minor);
    Some(if v == (5, 0) {
        vec![Minimal, Low, Medium, High]
    } else if v == (5, 1) && !m.contains("codex-max") {
        vec![None, Low, Medium, High]
    } else {
        vec![None, Low, Medium, High, XHigh]
    })
}

/// `wanted` as the nearest level `offered` holds: the same, else the
/// nearest below, else the nearest above. `None` when nothing is offered.
/// A level set for every model (a mode's) can name one this model lacks.
pub fn fit(wanted: Level, offered: &[Level]) -> Option<Level> {
    if offered.contains(&wanted) {
        return Some(wanted);
    }
    offered
        .iter()
        .copied()
        .filter(|l| *l < wanted)
        .max()
        .or_else(|| offered.iter().copied().filter(|l| *l > wanted).min())
}

/// A choice in the `/models` `Tab` cycle and the window's effort chip:
/// `None` is `auto` (the mode's own), then each level the model takes,
/// then `default` (the model's own: nothing sent).
pub fn cycle(offered: &[Level]) -> Vec<Option<String>> {
    let mut out = vec![Option::None];
    out.extend(offered.iter().map(|l| Some(l.as_str().to_string())));
    out.push(Some("default".into()));
    out
}

/// The next (`forward`) or previous choice after `current` in [`cycle`].
/// A choice the model does not take (saved for another) starts from
/// `auto`.
pub fn cycle_next(current: Option<&str>, offered: &[Level], forward: bool) -> Option<String> {
    let all = cycle(offered);
    let i = all
        .iter()
        .position(|c| c.as_deref() == current)
        .unwrap_or(0);
    let n = all.len();
    let j = if forward {
        (i + 1) % n
    } else {
        (i + n - 1) % n
    };
    all[j].clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Level::*;

    fn conn(kind: &str, backend: &str, base: &str) -> ConnectionConfig {
        let mut c = crate::config::connection_template("openrouter").unwrap();
        c.kind = kind.into();
        c.api_backend = backend.into();
        c.base_url = base.into();
        c
    }

    #[test]
    fn levels_are_offered_per_model() {
        let anthropic = conn("anthropic", "messages", "https://api.anthropic.com/v1");
        assert_eq!(
            levels_for(&anthropic, "claude-opus-5-5"),
            vec![Low, Medium, High, XHigh, Max]
        );
        assert_eq!(
            levels_for(&anthropic, "claude-opus-4-7"),
            vec![None, Low, Medium, High, XHigh, Max]
        );
        assert_eq!(
            levels_for(&anthropic, "claude-sonnet-4-6"),
            vec![None, Low, Medium, High, Max]
        );
        assert_eq!(
            levels_for(&anthropic, "claude-haiku-4-5"),
            vec![None, Low, Medium, High, Max]
        );
        let openai = conn("openai", "responses", "https://api.openai.com/v1");
        assert_eq!(
            levels_for(&openai, "gpt-5"),
            vec![Minimal, Low, Medium, High]
        );
        assert_eq!(
            levels_for(&openai, "gpt-5-mini"),
            vec![Minimal, Low, Medium, High]
        );
        assert_eq!(
            levels_for(&openai, "gpt-5.1"),
            vec![None, Low, Medium, High]
        );
        assert_eq!(
            levels_for(&openai, "gpt-5.2"),
            vec![None, Low, Medium, High, XHigh]
        );
        assert_eq!(levels_for(&openai, "o3"), vec![Low, Medium, High]);
        assert!(levels_for(&openai, "gpt-4.1").is_empty());
        assert_eq!(levels_for(&openai, "next-model"), vec![Low, Medium, High]);
        let or = conn(
            "openrouter",
            "chat_completions",
            "https://openrouter.ai/api/v1",
        );
        assert_eq!(
            levels_for(&or, "anthropic/claude-opus-5-5"),
            vec![Low, Medium, High, XHigh],
            "OpenRouter has no max"
        );
        assert_eq!(
            levels_for(&or, "openai/gpt-5"),
            vec![Minimal, Low, Medium, High]
        );
        assert_eq!(levels_for(&or, "z-ai/glm-5.3"), vec![Low, Medium, High]);
        assert!(levels_for(&or, "openai/gpt-4o").is_empty());
        assert_eq!(
            levels_on(Wire::of(&or), "z-ai/glm-5.3", Some(true)),
            vec![None, Minimal, Low, Medium, High, XHigh]
        );
        assert!(levels_on(Wire::of(&or), "meta/llama", Some(false)).is_empty());
        // Gated on #134, and unknown servers take nothing.
        let xai = conn("spacexsi", "responses", "https://api.x.ai/v1");
        assert!(levels_for(&xai, "grok-4.6").is_empty());
        let local = conn("local", "chat_completions", "http://127.0.0.1:11434/v1");
        assert!(levels_for(&local, "qwen3").is_empty());
    }

    #[test]
    fn a_level_fits_to_the_nearest_offered() {
        let offered = [Low, Medium, High];
        assert_eq!(fit(Max, &offered), Some(High));
        assert_eq!(fit(None, &offered), Some(Low));
        assert_eq!(fit(Medium, &offered), Some(Medium));
        assert_eq!(fit(Medium, &[]), Option::None);
        assert_eq!(fit(Medium, &[Minimal, High]), Some(Minimal));
    }

    #[test]
    fn the_next_messages_effort_is_used_up_and_the_sessions_stays() {
        let mut o = Override::default();
        assert_eq!(o.in_force(), Option::None);
        o.set(Scope::Session, Override::choice(Some("Low")).unwrap());
        o.set(Scope::Next, Override::choice(Some("max")).unwrap());
        o.start_turn();
        assert_eq!(o.next, Option::None, "used up by its turn");
        assert_eq!(o.in_force(), Some(Some("max".into())));
        o.end_turn();
        assert_eq!(o.in_force(), Some(Some("low".into())));
        o.set(Scope::Session, Override::choice(Some("default")).unwrap());
        assert_eq!(o.in_force(), Some(Option::None), "the model's own");
        o.set(Scope::Session, Override::choice(Some("auto")).unwrap());
        assert_eq!(o.in_force(), Option::None);
        assert!(
            Override::choice(Some("hard"))
                .unwrap_err()
                .contains("none, minimal")
        );
    }

    #[test]
    fn the_cycle_runs_auto_levels_then_the_models_own() {
        let offered = [Low, High];
        assert_eq!(
            cycle_next(Option::None, &offered, true).as_deref(),
            Some("low")
        );
        assert_eq!(
            cycle_next(Some("high"), &offered, true).as_deref(),
            Some("default")
        );
        assert_eq!(cycle_next(Some("default"), &offered, true), Option::None);
        assert_eq!(
            cycle_next(Option::None, &offered, false).as_deref(),
            Some("default")
        );
        assert_eq!(
            cycle_next(Some("xhigh"), &offered, true).as_deref(),
            Some("low")
        );
        assert_eq!(Level::parse(" XHigh "), Some(XHigh));
        assert_eq!(Level::parse("auto"), Option::None);
    }
}
