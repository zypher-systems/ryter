//! What every Ryter front end shares: starting a session, the worker
//! thread that runs it, and the session as inbound MCP sees it.
//!
//! A front end calls [`prepare`], shows what it needs from the
//! [`Prepared`] session, then [`spawn`]s the worker. From there it sends
//! [`Work`] and reads [`ryter_core::AgentEvent`]s and
//! [`ryter_core::UserRequest`]s from the [`Engine`]. Nothing here draws.

#![forbid(unsafe_code)]

pub mod attach;
pub mod diag;
pub mod doctor;
pub mod effort;
pub mod form;
pub mod highlight;
pub mod host;
pub mod launch;
pub mod models;
pub mod notify;
pub mod open;
pub mod overrides;
pub mod queue;
pub mod rules;
pub mod saved;
pub mod sidecar_settings;
pub mod slash;
pub mod spend_view;
pub mod tests_seen;
pub mod wording;
pub mod worker;

pub use attach::{Attachment, Attachments, ClipboardProvider, SystemClipboard};
pub use host::{InboundTurn, Listening, SessionHost, start_inbound};
pub use launch::{
    Engine, Prepared, Spawn, StartOpts, prepare, spawn, start_tools_mode, worker_config,
};
pub use models::{typed_id_refusal, typed_model_id};
pub use queue::{MessageQueue, Route, TurnState};
pub use rules::rule_draft;
pub use sidecar_settings::SidecarSettings;
pub use slash::{CatalogAt, Expansion, McpPromptCall, Slash};
pub use tests_seen::{TestsSeen, test_summary};
pub use worker::{BtwStop, LiveSettings, ModelChecks, Work, WorkerInit, book_for};

/// What is said after the model when modes that had their own now follow
/// it: ` · all modes follow it (plan had a model of its own)`. Empty when
/// none did.
pub fn followed(own: &[&str]) -> String {
    let names = match own {
        [] => return String::new(),
        [one] => (*one).to_string(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    };
    let had = if own.len() == 1 {
        "had a model of its own"
    } else {
        "had models of their own"
    };
    format!(" · all modes follow it ({names} {had})")
}

#[cfg(test)]
mod tests {
    use super::followed;

    #[test]
    fn followed_names_the_modes_that_had_their_own() {
        assert_eq!(followed(&[]), "");
        assert_eq!(
            followed(&["plan"]),
            " · all modes follow it (plan had a model of its own)"
        );
        assert_eq!(
            followed(&["plan", "build"]),
            " · all modes follow it (plan and build had models of their own)"
        );
    }
}
