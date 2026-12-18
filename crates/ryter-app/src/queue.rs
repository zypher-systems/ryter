//! Messages held for after the turn under way (`Ctrl+N`, `R-COMP-16`).
//!
//! Each one is sent as a turn of its own, in the order it was queued:
//! the first when the turn under way ends, the next when that one ends.
//! The TUI keeps its queue in this type, so none is dropped or replaced
//! when another is added (#203); the window will keep its own here too
//! when it gets a queue.

use std::collections::VecDeque;

/// Messages waiting their turn, oldest first.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MessageQueue {
    items: VecDeque<String>,
}

impl MessageQueue {
    /// An empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a message after every one already waiting.
    pub fn push(&mut self, text: String) {
        self.items.push_back(text);
    }

    /// The message to send next, taken off the queue.
    pub fn pop_front(&mut self) -> Option<String> {
        self.items.pop_front()
    }

    /// Whether nothing is waiting.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// How many messages are waiting.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Drop every waiting message; how many there were.
    pub fn clear(&mut self) -> usize {
        let n = self.items.len();
        self.items.clear();
        n
    }

    /// The waiting messages, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.items.iter().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::MessageQueue;

    #[test]
    fn messages_come_out_in_the_order_they_went_in() {
        let mut q = MessageQueue::new();
        assert!(q.is_empty());
        q.push("first".into());
        q.push("second".into());
        q.push("third".into());
        assert_eq!(q.len(), 3);
        assert_eq!(q.iter().collect::<Vec<_>>(), ["first", "second", "third"]);
        assert_eq!(q.pop_front().as_deref(), Some("first"));
        assert_eq!(q.pop_front().as_deref(), Some("second"));
        assert_eq!(q.len(), 1);
        assert_eq!(q.pop_front().as_deref(), Some("third"));
        assert_eq!(q.pop_front(), None);
        assert!(q.is_empty());
    }

    #[test]
    fn clear_says_how_many_it_dropped() {
        let mut q = MessageQueue::new();
        assert_eq!(q.clear(), 0);
        q.push("a".into());
        q.push("b".into());
        assert_eq!(q.clear(), 2);
        assert!(q.is_empty());
    }
}
