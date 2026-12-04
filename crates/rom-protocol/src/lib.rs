//! Effect-RPC JSON wire framing, WsRpcGroup schemas, EnvironmentHttpApi DTOs, and auth scopes.

pub mod catalog;

pub const ORCHESTRATION_PROTOCOL_VERSION: u32 = 2;
pub const ORCHESTRATION_PROTOCOL_VERSION_TEXT: &str = "2";
pub const ORCHESTRATION_PROTOCOL_QUERY_PARAM: &str = "orchestrationProtocol";
pub const ORCHESTRATION_PROTOCOL_HEADER: &str = "x-t3-orchestration-protocol";
pub const CLIENT_CAPABILITIES_QUERY_PARAM: &str = "clientCapabilities";
