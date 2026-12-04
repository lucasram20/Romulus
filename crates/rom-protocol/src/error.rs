//! Typed failures for the wire layer.
//!
//! Every parser in this crate takes untrusted bytes from a socket or a query
//! string, so none of them panics: failures are reported as [`ProtocolError`].

use thiserror::Error;

use crate::frames::RequestId;

/// Anything the frame codec, the WebSocket handshake or the scope guard can reject.
#[derive(Debug, Error)]
pub enum ProtocolError {
    /// The input was not JSON, or a frame did not match its schema.
    #[error("frame is not valid Effect-RPC JSON: {0}")]
    Json(#[from] serde_json::Error),

    /// A top-level value that is neither an object nor an array of objects.
    #[error("a frame must be a JSON object or an array of objects")]
    UnexpectedFrameShape,

    /// An object without the string `_tag` discriminator every Effect-RPC frame carries.
    #[error("frame has no `_tag` string discriminator")]
    MissingFrameTag,

    /// A `_tag` this codec does not implement.
    #[error("unknown frame `_tag` {tag}")]
    UnknownFrameTag { tag: String },

    /// A frame only the other end of the socket may send.
    #[error("`{tag}` is a {actual} frame, not a {expected} frame")]
    WrongFrameDirection {
        tag: String,
        actual: &'static str,
        expected: &'static str,
    },

    /// A `Chunk` with no values: `effect/rpc` never emits one.
    #[error("Chunk for request {request_id} carries no values")]
    EmptyChunkValues { request_id: RequestId },

    /// A client that speaks another orchestration protocol generation.
    #[error(
        "client orchestration protocol {found} is not supported; this environment speaks {expected}"
    )]
    UnsupportedOrchestrationProtocol { found: String, expected: String },

    /// A query parameter that is not valid percent-encoded UTF-8.
    #[error("query parameter `{param}` is not valid percent-encoded UTF-8")]
    InvalidQueryEncoding { param: String },

    /// A durability scope string that is not part of `AuthEnvironmentScope`.
    #[error("unknown auth scope `{scope}`")]
    UnknownAuthScope { scope: String },
}

/// The result type every fallible function in this crate returns.
pub type ProtocolResult<T> = Result<T, ProtocolError>;
