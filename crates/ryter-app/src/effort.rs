//! Reasoning effort as both screens offer it (0.77.0): the levels a model
//! takes, the `/models` `Tab` cycle and the window's effort chip, `/effort`
//! for the next message or the session, and the words the status row and
//! the chip show. The levels themselves, and what each wire is sent, are
//! [`ryter_core::llm::effort`].

use std::path::Path;

use ryter_core::config::Config;
use ryter_core::llm::effort::{self, Level, Override, Scope, Wire};

/// How `/effort` is used, as both screens say it.
pub const USAGE: &str = "/effort <level> [session] — none, minimal, low, medium, high, xhigh, max, \
                         default (the model's own) or auto; for the next message, or with \
                         `session` for the rest of the session";

/// What `/effort` does, in a line: the palette's and `/help`'s.
pub const SUMMARY: &str = "Reasoning effort for the next message, or the rest of the session";

/// What `/effort` alone says when nothing is chosen.
pub const NONE_CHOSEN: &str = "effort · none chosen: the mode's and the model's are used";

/// The levels `model` on the connection called `connection` takes, least
/// first: its wire and family ([`effort::levels_on`]), narrowed by what the
/// connection's model list or the price catalog says of whether it reasons.
/// Empty: no level is sent there.
pub fn levels(home: &Path, cfg: &Config, connection: &str, model: &str) -> Vec<Level> {
    let Some(conn) = cfg.connections.get(connection) else {
        return Vec::new();
    };
    let wire = Wire::of(conn);
    if matches!(wire, Wire::Other | Wire::SpaceXsi) {
        return effort::levels_on(wire, model, None);
    }
    let said = ryter_core::llm::model_cache::load(home, connection)
        .and_then(|(models, _)| models.into_iter().find(|m| m.id == model))
        .and_then(|m| m.reasoning)
        .or_else(|| ryter_core::prices::load(home).and_then(|c| c.reasons(model)));
    effort::levels_on(wire, model, said)
}

/// The choice after `current` in the `/models` `Tab` cycle and the
/// window's chip: `auto` (`None`), each level `model` takes, then
/// `default` (the model's own).
pub fn cycle(
    home: &Path,
    cfg: &Config,
    connection: &str,
    model: &str,
    current: Option<&str>,
    forward: bool,
) -> Option<String> {
    effort::cycle_next(current, &levels(home, cfg, connection, model), forward)
}

/// Read `/effort`'s words: a choice, and `session` before or after it for
/// the rest of the session (else the next message). `Err` is what both
/// screens say.
pub fn parse(args: &str) -> Result<(Scope, Option<String>), String> {
    let mut scope = Scope::Next;
    let mut words = Vec::new();
    for w in args.split_whitespace() {
        match w.to_ascii_lowercase().as_str() {
            "session" | "--session" => scope = Scope::Session,
            "next" | "--next" => scope = Scope::Next,
            _ => words.push(w),
        }
    }
    match words.as_slice() {
        [w] => Override::choice(Some(w)).map(|c| (scope, c)),
        _ => Err(format!("Usage: {USAGE}")),
    }
}

/// A choice as people read it: `auto`, a level, `model's own`.
pub fn label(choice: Option<&str>) -> &'static str {
    ryter_core::config::reasoning_label(choice)
}

/// What the status row and the window's chip say of an effort chosen with
/// `/effort`: the next message's wins. `None` when nothing is chosen.
pub fn status(next: Option<&str>, session: Option<&str>) -> Option<String> {
    match (next, session) {
        (Some(n), _) => Some(format!("effort {} · next message", label(Some(n)))),
        (None, Some(s)) => Some(format!("effort {} · session", label(Some(s)))),
        (None, None) => None,
    }
}

/// What `/effort` says once it is set, for either screen.
pub fn confirmation(scope: Scope, choice: Option<&str>) -> String {
    match (scope, choice) {
        (Scope::Next, None) => "effort · the next message uses the mode's and the model's".into(),
        (Scope::Session, None) => "effort · the session uses the mode's and the model's".into(),
        (Scope::Next, Some(c)) => format!("effort {} · for the next message", label(Some(c))),
        (Scope::Session, Some(c)) => {
            format!("effort {} · for the rest of the session", label(Some(c)))
        }
    }
}

/// When `choice` is a level `model` doesn't take, what it is sent as
/// instead, in the words both screens show. `None` when it takes it, or
/// when the choice is no level.
pub fn fit_note(
    home: &Path,
    cfg: &Config,
    connection: &str,
    model: &str,
    choice: Option<&str>,
) -> Option<String> {
    let wanted = Level::parse(choice?)?;
    let offered = levels(home, cfg, connection, model);
    if offered.contains(&wanted) {
        return None;
    }
    Some(match effort::fit(wanted, &offered) {
        Some(sent) => format!("{model} doesn't take {wanted}: it is sent {sent}"),
        None => format!("{model} on {connection} takes no effort level: none is sent"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::default()
    }

    #[test]
    fn levels_come_from_the_wire_the_family_and_the_catalog() {
        let home = tempfile::tempdir().unwrap();
        let cfg = cfg();
        assert_eq!(
            levels(home.path(), &cfg, "anthropic", "claude-opus-5-5"),
            vec![
                Level::Low,
                Level::Medium,
                Level::High,
                Level::XHigh,
                Level::Max
            ]
        );
        assert!(levels(home.path(), &cfg, "spacexsi", "grok-4.6").is_empty());
        assert!(levels(home.path(), &cfg, "nowhere", "m").is_empty());
        // OpenRouter's list says the model reasons: every level it maps.
        let mut m = ryter_core::ModelInfo::named("z-ai/glm-5.3", None);
        m.reasoning = Some(true);
        ryter_core::llm::model_cache::save(home.path(), "openrouter", &[m]);
        assert_eq!(
            levels(home.path(), &cfg, "openrouter", "z-ai/glm-5.3").len(),
            6,
            "none to xhigh"
        );
        let mut m = ryter_core::ModelInfo::named("meta/llama-4", None);
        m.reasoning = Some(false);
        ryter_core::llm::model_cache::save(home.path(), "openrouter", &[m]);
        assert!(levels(home.path(), &cfg, "openrouter", "meta/llama-4").is_empty());
        assert_eq!(
            cycle(home.path(), &cfg, "openrouter", "meta/llama-4", None, true).as_deref(),
            Some("default"),
            "auto, then the model's own"
        );
    }

    /// The `/models` `Tab` cycle offers a model every level it takes, and
    /// only those: Claude Opus 5.5 its `xhigh` and `max`.
    #[test]
    fn the_cycle_steps_through_the_extra_levels() {
        let home = tempfile::tempdir().unwrap();
        let cfg = cfg();
        let mut seen = Vec::new();
        let mut c: Option<String> = None;
        for _ in 0..8 {
            seen.push(label(c.as_deref()));
            c = cycle(
                home.path(),
                &cfg,
                "anthropic",
                "claude-opus-5-5",
                c.as_deref(),
                true,
            );
        }
        assert_eq!(
            seen,
            [
                "auto",
                "low",
                "medium",
                "high",
                "xhigh",
                "max",
                "model's own",
                "auto"
            ]
        );
        assert_eq!(
            cycle(
                home.path(),
                &cfg,
                "anthropic",
                "claude-opus-5-5",
                None,
                false
            )
            .as_deref(),
            Some("default"),
            "back from auto is the model's own"
        );
    }

    #[test]
    fn effort_reads_its_words_and_says_what_it_set() {
        assert_eq!(parse("high").unwrap(), (Scope::Next, Some("high".into())));
        assert_eq!(
            parse("session XHigh").unwrap(),
            (Scope::Session, Some("xhigh".into()))
        );
        assert_eq!(parse("auto session").unwrap(), (Scope::Session, None));
        assert_eq!(
            parse("default").unwrap(),
            (Scope::Next, Some("default".into()))
        );
        assert!(parse("").unwrap_err().starts_with("Usage: /effort"));
        assert!(parse("hard").unwrap_err().contains("No effort called hard"));
        assert_eq!(
            status(Some("max"), Some("low")).as_deref(),
            Some("effort max · next message")
        );
        assert_eq!(
            status(None, Some("default")).as_deref(),
            Some("effort model's own · session")
        );
        assert_eq!(status(None, None), None);
        assert_eq!(
            confirmation(Scope::Session, Some("low")),
            "effort low · for the rest of the session"
        );
        let home = tempfile::tempdir().unwrap();
        assert_eq!(
            fit_note(
                home.path(),
                &cfg(),
                "anthropic",
                "claude-sonnet-4-6",
                Some("xhigh")
            )
            .as_deref(),
            Some("claude-sonnet-4-6 doesn't take xhigh: it is sent high")
        );
        assert_eq!(
            fit_note(
                home.path(),
                &cfg(),
                "anthropic",
                "claude-opus-5-5",
                Some("max")
            ),
            None
        );
    }
}
