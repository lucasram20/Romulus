//! ProviderAdapter trait, native ACP v1/v2 (Mistral Vibe + Registry), direct drivers, and Replay.

pub mod acp;
pub mod adapter;
pub mod drivers;
pub mod error;
pub mod manifest;
pub mod registry;
pub mod replay;

pub use adapter::{
    ExternalSessionSummary, McpBridgeInjection, ModelOptionSpec, PermissionDecision,
    ProviderAdapter, ProviderCapabilities, ProviderDescriptor, ProviderDriverKind, ProviderEvent,
    ProviderModelInfo, ProviderSessionHandle, RuntimeMode, SessionStartRequest, TokenUsage,
    TurnAttachment, TurnRequest,
};
pub use error::{ProviderError, ProviderResult};
