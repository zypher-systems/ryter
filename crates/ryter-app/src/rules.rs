//! A durable permission rule drafted from an allow card, the same in
//! every screen: the TUI's `r` on a card and the window's "Make this a
//! rule…" prefill the add-rule field with what [`rule_draft`] gives.

use ryter_core::tools::{AS_ROOT, OUTSIDE, SECRET};

/// The pattern a person can save as a `[permissions]` command rule from
/// the card a command asked on, or `None` where the card can't take one:
/// only a bash ask can, and not one outside the project, on a secret file,
/// or run as root (those are asked every time, with no durable carve-out),
/// nor the model's question to switch modes.
pub fn rule_draft(tool: &str, asks: Option<&str>, summary: &str) -> Option<String> {
    if [OUTSIDE, SECRET, AS_ROOT].iter().any(|s| tool.ends_with(s)) {
        return None;
    }
    if tool.trim() != "bash" {
        return None;
    }
    Some(ryter_core::permissions::suggest_pattern(asks, summary))
}

#[cfg(test)]
mod tests {
    use super::rule_draft;

    #[test]
    fn a_bash_card_drafts_the_asking_command() {
        assert_eq!(
            rule_draft("bash", Some("rm -rf target"), "cd x && rm -rf target").as_deref(),
            Some("rm -rf target")
        );
        assert_eq!(
            rule_draft("bash", None, "git push origin main").as_deref(),
            Some("git push origin main")
        );
        // The same as the core's suggestion, which the screens show.
        let long = "x".repeat(300);
        assert_eq!(
            rule_draft("bash", None, &long),
            Some(ryter_core::permissions::suggest_pattern(None, &long))
        );
    }

    #[test]
    fn cards_asked_every_time_draft_nothing() {
        for tool in [
            format!("bash {}", ryter_core::tools::AS_ROOT),
            format!("bash {}", ryter_core::tools::OUTSIDE),
            format!("write {}", ryter_core::tools::SECRET),
            "write".to_string(),
            "switch mode".to_string(),
        ] {
            assert_eq!(rule_draft(&tool, None, "ls"), None, "{tool}");
        }
    }
}
