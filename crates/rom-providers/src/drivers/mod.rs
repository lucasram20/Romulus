//! Direct CLI/stdio/HTTP provider drivers (Claude Code, Codex, Cursor, OpenCode,
//! Grok, Antigravity, Kiro, Pi, Muse, fx), with zero Node.js SDK dependencies.
//!
//! Every driver here speaks the provider's own local protocol over a spawned CLI
//! process or a localhost HTTP endpoint. Nothing in this module depends on the ACP
//! core, the model manifest, the registry, or Replay, so the direct drivers can be
//! built and merged independently of those modules.

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod cursor;
pub mod fx;
pub mod grok;
pub mod kiro;
pub mod muse;
pub mod opencode;
pub mod pi;
pub mod process;

pub use antigravity::{AntigravityConfig, AntigravityDriver, AntigravityProtocol};
pub use claude::{ClaudeConfig, ClaudeDriver, ClaudeProtocol};
pub use codex::{CodexConfig, CodexDriver, CodexProtocol};
pub use cursor::{CursorConfig, CursorDriver, CursorProtocol};
pub use fx::{FxConfig, FxDriver, FxProtocol};
pub use grok::{GrokConfig, GrokDriver, GrokProtocol};
pub use kiro::{KiroConfig, KiroDriver, KiroProtocol};
pub use muse::{MuseConfig, MuseDriver, MuseProtocol};
pub use opencode::{OpencodeConfig, OpencodeDriver, SseDecoder, SseEvent};
pub use pi::{PiConfig, PiDriver, PiProtocol};
pub use process::{
    AcpLiteParser, BinaryResolver, FrameContext, FrameParser, SpawnSpec, StdioDriver,
    StdioProtocol, StdioSession, StdioTransport,
};

use std::sync::Arc;

use crate::adapter::{ProviderAdapter, ProviderDriverKind};

/// Every provider kind served by a direct native driver, in registry order.
pub const DIRECT_DRIVER_KINDS: [ProviderDriverKind; 10] = [
    ProviderDriverKind::Claude,
    ProviderDriverKind::Codex,
    ProviderDriverKind::Cursor,
    ProviderDriverKind::OpenCode,
    ProviderDriverKind::Grok,
    ProviderDriverKind::Antigravity,
    ProviderDriverKind::Kiro,
    ProviderDriverKind::Pi,
    ProviderDriverKind::Muse,
    ProviderDriverKind::Fx,
];

/// Returns every provider kind served by a direct native driver.
pub fn all_direct_driver_kinds() -> Vec<ProviderDriverKind> {
    DIRECT_DRIVER_KINDS.to_vec()
}

/// Builds one default-configured driver per direct provider kind.
///
/// Instance ids follow `<kind>:default` so a `ProviderRegistry` can index them
/// without any per-user configuration.
pub fn build_default_direct_drivers() -> Vec<Arc<dyn ProviderAdapter>> {
    vec![
        Arc::new(ClaudeDriver::new(instance_id(ProviderDriverKind::Claude))),
        Arc::new(CodexDriver::new(instance_id(ProviderDriverKind::Codex))),
        Arc::new(CursorDriver::new(instance_id(ProviderDriverKind::Cursor))),
        Arc::new(OpencodeDriver::new(instance_id(
            ProviderDriverKind::OpenCode,
        ))),
        Arc::new(GrokDriver::new(instance_id(ProviderDriverKind::Grok))),
        Arc::new(AntigravityDriver::new(instance_id(
            ProviderDriverKind::Antigravity,
        ))),
        Arc::new(KiroDriver::new(instance_id(ProviderDriverKind::Kiro))),
        Arc::new(PiDriver::new(instance_id(ProviderDriverKind::Pi))),
        Arc::new(MuseDriver::new(instance_id(ProviderDriverKind::Muse))),
        Arc::new(FxDriver::new(instance_id(ProviderDriverKind::Fx))),
    ]
}

/// Builds the default provider instance id for one direct driver kind.
pub fn instance_id(kind: ProviderDriverKind) -> String {
    format!("{}:default", kind.as_str())
}
