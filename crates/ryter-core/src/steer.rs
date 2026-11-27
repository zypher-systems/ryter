//! Messages typed while a turn runs (#131). The screen puts them here; the
//! agent takes them at the start of its next round and adds them to the
//! conversation, so the model is steered without the turn ending.

use std::sync::{Arc, Mutex};

/// A shared inbox: one end with the screen, the other with the agent.
#[derive(Clone, Debug, Default)]
pub struct Steer(Arc<Mutex<Vec<String>>>);

impl Steer {
    /// Hold a message for the model's next round.
    pub fn push(&self, text: impl Into<String>) {
        self.lock().push(text.into());
    }

    /// Every message held, oldest first, leaving none.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.lock())
    }

    /// Drop what is held.
    pub fn clear(&self) {
        self.lock().clear();
    }

    /// Whether nothing is held.
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// How a steering message reads in the conversation: the model is told it
/// came while it worked, so it takes it from here, not as a new task
/// replacing the one under way unless it says so.
pub fn as_sent(text: &str) -> String {
    format!("{NOTE}\n\n{text}")
}

/// The line in front of a steering message ([`as_sent`]).
pub const NOTE: &str = "[sent by the user while you were working: take it into account from here]";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ends_see_one_inbox() {
        let screen = Steer::default();
        let agent = screen.clone();
        screen.push("use the v2 endpoint");
        screen.push("and keep the old one");
        assert!(!agent.is_empty());
        assert_eq!(
            agent.take(),
            ["use the v2 endpoint", "and keep the old one"]
        );
        assert!(screen.is_empty());
        screen.push("x");
        screen.clear();
        assert!(agent.take().is_empty());
    }
}
