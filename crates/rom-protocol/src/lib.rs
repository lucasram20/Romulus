//! Effect-RPC JSON wire framing, WsRpcGroup schemas, EnvironmentHttpApi DTOs, and auth scopes.
//!
//! Wire parity lives here: every type in this crate is the Rust half of a schema
//! in `packages/contracts`, and `tests/golden_roundtrip.rs` holds the Rust half to
//! frames recorded from the Effect server.

pub mod catalog;
pub mod codec;
pub mod error;
pub mod frames;
pub mod handshake;
pub mod http;
pub mod metrics;
pub mod scopes;

pub use codec::{
    decode_client_frame, decode_server_frame, encode_client_batch, encode_client_frame,
    encode_server_batch, encode_server_frame,
};
pub use error::{ProtocolError, ProtocolResult};
pub use frames::{
    CauseItem, ExitEncoded, FromClientEncoded, FromServerEncoded, RequestId, RpcHeaders,
    validate_chunk_values,
};
pub use handshake::{
    CLIENT_CAPABILITIES_QUERY_PARAM, ClientCapabilities, HTTP_USAGE_LIMIT_SOURCES_CAPABILITY,
    ORCHESTRATION_PROTOCOL_HEADER, ORCHESTRATION_PROTOCOL_QUERY_PARAM,
    ORCHESTRATION_PROTOCOL_VERSION, ORCHESTRATION_PROTOCOL_VERSION_TEXT,
    SETTINGS_SECRET_REFERENCES_CAPABILITY, WsHandshakeQuery, validate_protocol_header,
    validate_protocol_version,
};
pub use metrics::{
    ContextUsage, SubagentSummary, TokenUsageScope, TokenUsageStatus, TurnTiming, TurnTokenUsage,
};
pub use scopes::{
    AuthEnvironmentScope, AuthMcpClientAccess, CLIENT_GUARDED_RPC_SCOPES, client_guarded_scope,
    client_rpc_required_scopes, is_client_guarded, mcp_client_scopes,
};
