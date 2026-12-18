//! MCP JSON-RPC (stdio): outbound client and inbound server.

mod client;
#[cfg(test)]
pub(crate) mod fake;
mod listen;
mod rpc;
mod server;
mod transcript;

pub use transcript::transcript_snapshot;

pub use client::{
    CARD_NOTE, CARD_NOTE_DESTRUCTIVE, Elicit, Elicitation, Listing, LiveServer, McpHub, McpPrompt,
    McpPromptArg, McpResource, McpServerState, McpServerStatus, PROMPT_TOOLS_PER_SERVER,
    PROTOCOL_VERSION, RemoteTool, StatusSink, call_tool, call_tool_parts, call_tool_with,
    card_summary, elicit_title, get_prompt, mcp_summary, prompt_command, read_resource,
    search_tools, split_key, use_tool,
};
pub use listen::{check_tcp, default_socket_path, serve_tcp};
pub use rpc::{RpcError, RpcId, RpcRequest, RpcResponse};
pub use server::{EchoHost, InboundHost, StatusSnapshot, serve_echo, serve_inbound, serve_session};

#[cfg(unix)]
pub use listen::{bind_unix, serve_unix};
