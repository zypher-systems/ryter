//! Messages held for after the turn under way (the TUI's `Ctrl+N`, the
//! window's *Queue* or `Alt+Enter`, `R-COMP-16`), and the rules both
//! screens send them by.
//!
//! Each one is sent as a turn of its own, in the order it was queued:
//! the first when the turn under way ends, the next when that one ends.
//! None is dropped or replaced when another is added (#203). Where a
//! message goes ([`MessageQueue::route`]) and when the next waiting one is
//! sent ([`MessageQueue::next`]) are decided here, so the two screens hold
//! and send a queue the same way. The queue lasts as long as the session
//! open on screen: `/new`, a resume and quitting drop it.

use std::collections::VecDeque;

use ryter_core::AgentEvent;

/// Where a turn stands, as a queue needs to know it.
///
/// `busy` runs from the moment a message is handed to the worker until the
/// turn says it ended, however it ended (finished, failed, stopped).
/// `open` runs from the turn's start to its close (`TurnFinished`): a
/// failed or stopped turn says so before it closes, and a message sent in
/// that gap would let the stale close release the next one while it runs,
/// one turn ahead from there on (#203).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TurnState {
    /// A message was handed over, and its turn has not said it ended.
    pub busy: bool,
    /// A turn started and has not closed.
    pub open: bool,
}

impl TurnState {
    /// Whether a turn is under way: one running, or one that ended and
    /// has not closed yet.
    pub fn under_way(self) -> bool {
        self.busy || self.open
    }

    /// A message was handed to the worker as a new turn.
    pub fn sent(&mut self) {
        self.busy = true;
    }

    /// Follow the worker's events.
    pub fn apply(&mut self, ev: &AgentEvent) {
        match ev {
            AgentEvent::TurnStarted { .. } => {
                self.busy = true;
                self.open = true;
            }
            AgentEvent::TurnFinished { .. } => {
                self.busy = false;
                self.open = false;
            }
            // A turn's own failure, or a stop, ends it. Another piece of
            // work failing (a stop of the product, a compaction) says
            // nothing of the turn: not of one running, nor of a message
            // handed over and not yet started, whose turn the worker runs
            // after that work (#203).
            AgentEvent::Error { turn: true, .. } | AgentEvent::Cancelled => self.busy = false,
            _ => {}
        }
    }

    /// A new or resumed session: no turn is under way in it.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Where a message the user sent goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Into the running turn, read at its next round (#131).
    Steer,
    /// Onto the queue, after every message already waiting.
    Queue,
    /// Out now, as a new turn.
    Send,
}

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

    /// Where a message goes. `hold` is the queue key (`Ctrl+N`,
    /// `Alt+Enter`): it never steers. Enter steers a running turn. Either
    /// way, a message never goes ahead of those already waiting, nor
    /// starts a turn while one that ended has yet to close: it joins the
    /// queue (#203). With nothing under way and nothing waiting it is sent.
    pub fn route(&self, turn: TurnState, hold: bool) -> Route {
        if turn.busy && !hold {
            Route::Steer
        } else if turn.under_way() || !self.is_empty() {
            Route::Queue
        } else {
            Route::Send
        }
    }

    /// The message to send now, taken off the queue: the oldest, once no
    /// turn is under way. One at a time: the caller sends it as a turn
    /// (and marks `turn` [`TurnState::sent`]), and the next waits for that
    /// one to end.
    pub fn next(&mut self, turn: TurnState) -> Option<String> {
        if turn.under_way() {
            return None;
        }
        self.items.pop_front()
    }

    /// Add a message after every one already waiting.
    pub fn push(&mut self, text: String) {
        self.items.push_back(text);
    }

    /// The message to send next, taken off the queue, whatever the turn.
    pub fn pop_front(&mut self) -> Option<String> {
        self.items.pop_front()
    }

    /// The newest message, taken off the queue: the TUI's `Esc` drops it,
    /// and its `↑` takes it back into the prompt.
    pub fn pop_back(&mut self) -> Option<String> {
        self.items.pop_back()
    }

    /// Take the message at `index` (0 is the oldest) off the queue, if
    /// it is still `text`: a screen that shows the queue names what it
    /// showed, and one sent or removed meanwhile is left alone.
    pub fn remove(&mut self, index: usize, text: &str) -> Option<String> {
        if self.items.get(index).map(String::as_str) != Some(text) {
            return None;
        }
        self.items.remove(index)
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

/// The line a screen shows once a message joins the queue and `n` wait.
pub fn queued_line(n: usize) -> String {
    if n <= 1 {
        "queued · sent when the current turn completes".into()
    } else {
        format!("{n} messages queued · sent one after another as each turn completes")
    }
}

/// The line a screen shows when `n` queued messages were dropped (`/new`,
/// a resume, the TUI's `Esc`); none when none were.
pub fn dropped_line(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("queued message dropped".into()),
        n => Some(format!("{n} queued messages dropped")),
    }
}

/// The line a screen shows when `Esc` drops the newest queued message
/// and `left` still wait.
pub fn dropped_last_line(left: usize) -> String {
    match left {
        0 => "queued message dropped".into(),
        n => format!("queued message dropped · {n} still queued"),
    }
}

/// One queued message on one short line, as both screens list the queue:
/// its words with runs of whitespace (newlines too) as one space.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::{
        MessageQueue, Route, TurnState, dropped_last_line, dropped_line, one_line, queued_line,
    };
    use ryter_core::AgentEvent;

    fn started(t: &mut TurnState) {
        t.apply(&AgentEvent::TurnStarted {
            turn: 1,
            role: ryter_core::Role::Build,
            at: 0,
        });
    }

    fn finished(t: &mut TurnState) {
        t.apply(&AgentEvent::TurnFinished {
            turn: 1,
            tools: 0,
            duration_ms: 1,
        });
    }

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

    /// The accept check of 0.72.0, on the shared rules: three queued, the
    /// middle one removed, and the other two go in order, one turn each.
    #[test]
    fn queue_three_remove_the_middle_and_they_send_in_order() {
        let mut q = MessageQueue::new();
        let mut t = TurnState::default();
        assert_eq!(q.route(t, true), Route::Send, "nothing under way");
        t.sent();
        started(&mut t);
        for m in ["m1", "m2", "m3"] {
            assert_eq!(q.route(t, true), Route::Queue);
            q.push(m.into());
        }
        assert_eq!(q.remove(1, "m2").as_deref(), Some("m2"));
        assert_eq!(q.iter().collect::<Vec<_>>(), ["m1", "m3"]);
        assert_eq!(q.next(t), None, "the turn is running");
        finished(&mut t);
        assert_eq!(q.next(t).as_deref(), Some("m1"));
        t.sent();
        assert_eq!(q.next(t), None, "one turn at a time");
        started(&mut t);
        finished(&mut t);
        assert_eq!(q.next(t).as_deref(), Some("m3"));
        t.sent();
        started(&mut t);
        finished(&mut t);
        assert_eq!(q.next(t), None);
    }

    #[test]
    fn a_failed_turn_holds_the_queue_until_it_closes() {
        let mut q = MessageQueue::new();
        let mut t = TurnState::default();
        t.sent();
        started(&mut t);
        q.push("m1".into());
        t.apply(&AgentEvent::Error {
            message: "provider said no".into(),
            turn: true,
        });
        assert!(!t.busy && t.open);
        assert_eq!(q.next(t), None);
        // Enter in the gap queues: there is no turn to steer, and the
        // stale close must not count as the new one's.
        assert_eq!(q.route(t, false), Route::Queue);
        t.apply(&AgentEvent::Cancelled);
        assert_eq!(q.next(t), None);
        finished(&mut t);
        assert_eq!(q.next(t).as_deref(), Some("m1"));
        // An error with no turn behind it (no key) frees the queue too.
        let mut t = TurnState::default();
        t.sent();
        t.apply(&AgentEvent::Error {
            message: "no API key".into(),
            turn: true,
        });
        assert!(!t.under_way());
    }

    /// Another piece of work failing between a queued message's hand-over
    /// and its start (a stop of the product that failed) does not end that
    /// message's turn: the next queued one waits for it.
    #[test]
    fn another_works_error_does_not_release_the_next_queued() {
        let mut q = MessageQueue::new();
        let mut t = TurnState::default();
        t.sent();
        started(&mut t);
        q.push("m1".into());
        q.push("m2".into());
        finished(&mut t);
        assert_eq!(q.next(t).as_deref(), Some("m1"));
        t.sent();
        t.apply(&AgentEvent::Error {
            message: "the project was not stopped: gone".into(),
            turn: false,
        });
        assert!(t.busy, "m1 is still to start");
        assert_eq!(q.next(t), None, "one turn at a time");
        started(&mut t);
        finished(&mut t);
        assert_eq!(q.next(t).as_deref(), Some("m2"));
        // Nor does it end a running turn: Enter still steers it.
        let mut t = TurnState::default();
        t.sent();
        started(&mut t);
        t.apply(&AgentEvent::Error {
            message: "the project was not stopped: gone".into(),
            turn: false,
        });
        assert!(t.busy && t.open);
        assert_eq!(q.route(t, false), Route::Steer);
    }

    #[test]
    fn enter_steers_a_running_turn_and_never_jumps_the_queue() {
        let mut q = MessageQueue::new();
        let mut t = TurnState::default();
        assert_eq!(q.route(t, false), Route::Send);
        t.sent();
        assert_eq!(q.route(t, false), Route::Steer);
        assert_eq!(q.route(t, true), Route::Queue);
        q.push("m1".into());
        finished(&mut t);
        assert_eq!(q.route(t, false), Route::Queue, "m1 goes first");
        t.reset();
        assert!(!t.under_way());
    }

    #[test]
    fn a_removal_names_what_it_saw() {
        let mut q = MessageQueue::new();
        q.push("a".into());
        q.push("b".into());
        assert_eq!(q.remove(0, "b"), None, "a is first now");
        assert_eq!(q.remove(5, "a"), None);
        assert_eq!(q.pop_back().as_deref(), Some("b"));
        assert_eq!(q.remove(0, "a").as_deref(), Some("a"));
        assert!(q.is_empty());
    }

    #[test]
    fn the_lines_both_screens_show() {
        assert_eq!(
            queued_line(1),
            "queued · sent when the current turn completes"
        );
        assert!(queued_line(3).starts_with("3 messages queued"));
        assert_eq!(dropped_last_line(0), "queued message dropped");
        assert_eq!(
            dropped_last_line(2),
            "queued message dropped · 2 still queued"
        );
        assert_eq!(dropped_line(0), None);
        assert_eq!(dropped_line(1).as_deref(), Some("queued message dropped"));
        assert_eq!(
            dropped_line(2).as_deref(),
            Some("2 queued messages dropped")
        );
        assert_eq!(one_line("fix\n\n  the  tests\t"), "fix the tests");
    }
}
