//! Core types, config, spend, and inference for the Ryter coding harness.

#![forbid(unsafe_code)]

pub mod agent;
pub mod browser;
pub mod cancel;
pub mod check;
pub mod clock;
pub mod compact;
pub mod config;
pub mod decisions;
pub mod diag;
pub mod diff;
pub mod doctor;
pub mod error;
pub mod event;
pub mod failures;
pub mod form;
pub mod git;
pub mod hooks;
pub mod ids;
pub mod instructions;
pub mod json_schema;
pub mod llm;
pub mod map;
pub mod mcp;
pub mod media;
pub mod memory;
pub mod mention;
pub mod net;
pub mod observed;
mod outside;
pub mod page;
pub mod permissions;
pub mod plan;
pub mod prices;
pub mod project;
mod project_file;
pub mod prompt;
pub mod rack;
pub mod redact;
pub mod review;
pub mod rewind;
pub mod role;
pub mod rules;
pub mod run;
pub mod ryterignore;
pub mod sandbox;
pub mod schema;
pub mod search;
pub mod secret_scan;
pub mod session;
pub mod skill;
pub mod spend;
pub mod steer;
pub mod stop;
pub mod storage;
#[cfg(unix)]
pub mod sudo;
pub mod termview;
#[cfg(all(test, unix))]
pub(crate) mod testing;
pub mod todo;
pub mod tools;
pub mod trace;
pub mod update;
pub mod user_io;
pub mod verbs;
pub mod warm;

pub use agent::{Agent, BtwAnswer, StopReason, TurnResult, UndoOutcome, tool_summary};
pub use cancel::Cancel;
pub use compact::{ContextReport, format_context_used, format_tokens, window_for};
pub use config::{
    Config, ConnectionConfig, FeaturesConfig, HookConfig, LastRoute, McpServerConfig, McpSettings,
    PriceOverride, RoleModel, RoutingConfig, RoutingMaxPrice, RoutingPercentiles, RoutingSort,
    SandboxConfig, SecretStore, SpendConfig, UI_KEYS, UiConfig, canonical_connection,
    connection_template, has_secret, list_mcp_tokens, load, load_at, load_last_route, load_routing,
    load_user_connections, new_inbound_token, resolve_route, resolve_secret, resolve_secret_in,
    resolve_secret_with, save_hooks, save_last_route, save_mcp, save_mcp_tokens, save_permissions,
    save_routing, save_settings, save_user_connections, store_secret_at, user_connection_names,
    well_known_env, write_default_config, write_default_connection,
};
pub use doctor::Report as DoctorReport;
pub use error::{Error, Result};
pub use event::AgentEvent;
pub use hooks::{HookDecision, HookEvent, HookSet};
pub use ids::{ConnectionId, SessionId};
pub use llm::{
    AssistantToolCall, Backend, CompletionRequest, HttpProvider, Message, ModelInfo, Provider,
    ReplayProvider, StreamDelta, ToolSpec, http_provider, probe_model,
};
pub use mcp::{
    EchoHost, InboundHost, McpHub, McpServerState, McpServerStatus, StatusSnapshot, check_tcp,
    default_socket_path, serve_echo, serve_inbound, serve_session, serve_tcp,
};

#[cfg(unix)]
pub use mcp::{bind_unix, serve_unix};
pub use memory::load_project_memory;
pub use prompt::load_project_instructions;
pub use role::Role;
pub use sandbox::SandboxProfile;
pub use session::{CallDetail, CallKind, Session, SessionInfo, SpendRecord};
pub use skill::{
    Skill, SlashCatalog, UserCommand, load_catalog, remove_catalog_entry, write_command,
    write_skill,
};
pub use spend::{
    PriceBook, Rates, Usage, format_rates, format_rates_short, format_usd, format_usd_fine,
};
pub use tools::{
    Decision, ToolContext, ToolOutput, ToolsMode, decide, gated_execute, is_secret_path, specs_for,
    specs_for_opts, tools_for,
};
pub use user_io::{Permission, UserIo, UserRequest};

/// Crate version, same as the CLI binary.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
