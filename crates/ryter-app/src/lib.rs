//! What every Ryter front end shares: starting a session, the worker
//! thread that runs it, and the session as inbound MCP sees it.
//!
//! A front end calls [`prepare`], shows what it needs from the
//! [`Prepared`] session, then [`spawn`]s the worker. From there it sends
//! [`Work`] and reads [`ryter_core::AgentEvent`]s and
//! [`ryter_core::UserRequest`]s from the [`Engine`]. Nothing here draws.

#![forbid(unsafe_code)]

pub mod host;
pub mod launch;
pub mod tests_seen;
pub mod worker;

pub use host::{InboundTurn, Listening, SessionHost, start_inbound};
pub use launch::{
    Engine, Prepared, Spawn, StartOpts, prepare, spawn, start_tools_mode, worker_config,
};
pub use tests_seen::{TestsSeen, test_summary};
pub use worker::{LiveSettings, Work, WorkerInit, book_for};
