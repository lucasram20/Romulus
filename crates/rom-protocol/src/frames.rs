//! Wire frames of `effect/rpc`'s `RpcMessage`, as `RpcSerialization.layerJson` writes them.
//!
//! Every frame is an internally tagged object: `_tag` names the variant and the
//! remaining keys are camelCase. Fields that Effect leaves absent stay absent on
//! re-encode, so a decode/re-encode round trip is a structural no-op.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::ProtocolError;

/// Header pairs a request carries, in wire order.
///
/// Effect encodes each pair as a two-element JSON array, e.g.
/// `[["x-rom-client", "web-astro"]]`.
pub type RpcHeaders = Vec<(String, String)>;

/// A client-chosen request id: a string, or the numeric counter Effect uses by default.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    /// A caller-chosen string id, e.g. `"stream-1"`.
    String(String),
    /// An integer id. Values outside `i64` are not valid Effect request ids.
    Number(i64),
}

impl RequestId {
    /// The id as a string, when the client chose a string id.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            Self::Number(_) => None,
        }
    }

    /// The id as an integer, when the client chose a numeric id.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::String(_) => None,
            Self::Number(value) => Some(*value),
        }
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::String(value) => formatter.write_str(value),
            Self::Number(value) => write!(formatter, "{value}"),
        }
    }
}

impl From<&str> for RequestId {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<String> for RequestId {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<i64> for RequestId {
    fn from(value: i64) -> Self {
        Self::Number(value)
    }
}

/// A frame only a client sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum FromClientEncoded {
    /// Calls an RPC method, or notifies the server when `isNotification` is set.
    Request {
        /// The id the response frames answer.
        id: RequestId,
        /// The RPC method tag, e.g. `server.getConfig`.
        tag: String,
        /// The encoded method input.
        payload: Value,
        /// Header pairs the caller attached.
        #[serde(default)]
        headers: RpcHeaders,
        /// A notification has no `Chunk` and no `Exit`.
        #[serde(
            rename = "isNotification",
            skip_serializing_if = "Option::is_none",
            default
        )]
        is_notification: Option<bool>,
        /// The caller does not read the result.
        #[serde(skip_serializing_if = "Option::is_none", default)]
        discard: Option<bool>,
        /// W3C `traceparent` trace id, as lowercase hex; absent when untraced.
        #[serde(rename = "traceId", skip_serializing_if = "Option::is_none", default)]
        trace_id: Option<String>,
        /// W3C `traceparent` parent span id, as lowercase hex; absent when untraced.
        #[serde(rename = "spanId", skip_serializing_if = "Option::is_none", default)]
        span_id: Option<String>,
        /// Whether the caller recorded this request.
        #[serde(skip_serializing_if = "Option::is_none", default)]
        sampled: Option<bool>,
    },
    /// The client consumed a `Chunk`, so the server may send the next one.
    Ack {
        /// The request whose chunk was consumed.
        #[serde(rename = "requestId")]
        request_id: RequestId,
    },
    /// The client no longer wants the result of a request.
    Interrupt {
        /// The request to abandon.
        #[serde(rename = "requestId")]
        request_id: RequestId,
    },
    /// Liveness probe; the peer answers [`FromServerEncoded::Pong`].
    Ping,
    /// The client will send no more frames.
    Eof,
}

impl FromClientEncoded {
    /// An untraced, teardown-free request for `tag`.
    pub fn request(id: impl Into<RequestId>, tag: impl Into<String>, payload: Value) -> Self {
        Self::Request {
            id: id.into(),
            tag: tag.into(),
            payload,
            headers: RpcHeaders::new(),
            is_notification: None,
            discard: None,
            trace_id: None,
            span_id: None,
            sampled: None,
        }
    }

    /// The `_tag` this frame serializes with.
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Request { .. } => "Request",
            Self::Ack { .. } => "Ack",
            Self::Interrupt { .. } => "Interrupt",
            Self::Ping => "Ping",
            Self::Eof => "Eof",
        }
    }

    /// The request this frame answers, when it names one.
    pub fn request_id(&self) -> Option<&RequestId> {
        match self {
            Self::Request { id, .. } => Some(id),
            Self::Ack { request_id } | Self::Interrupt { request_id } => Some(request_id),
            Self::Ping | Self::Eof => None,
        }
    }
}

/// A frame only a server sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum FromServerEncoded {
    /// Streamed results of a request; `values` is never empty.
    Chunk {
        /// The request these values answer.
        #[serde(rename = "requestId")]
        request_id: RequestId,
        /// Encoded stream elements, in order.
        values: Vec<Value>,
    },
    /// The terminal frame of a request: its result, or why it did not finish.
    Exit {
        /// The request this exit answers.
        #[serde(rename = "requestId")]
        request_id: RequestId,
        /// The result or failure.
        exit: ExitEncoded,
    },
    /// An unhandled defect, reported outside any single request.
    Defect {
        /// The encoded defect.
        defect: Value,
    },
    /// Answer to [`FromClientEncoded::Ping`].
    Pong,
    /// A server-originated request, such as a config-changed notification.
    Request {
        /// The id the client's answer frames would carry.
        id: RequestId,
        /// The RPC method tag.
        tag: String,
        /// The encoded method input.
        payload: Value,
        /// Header pairs the server attached.
        #[serde(default)]
        headers: RpcHeaders,
        /// A notification has no `Chunk` and no `Exit`.
        #[serde(
            rename = "isNotification",
            skip_serializing_if = "Option::is_none",
            default
        )]
        is_notification: Option<bool>,
        /// The server does not read the result.
        #[serde(skip_serializing_if = "Option::is_none", default)]
        discard: Option<bool>,
        /// W3C `traceparent` trace id, as lowercase hex; absent when untraced.
        #[serde(rename = "traceId", skip_serializing_if = "Option::is_none", default)]
        trace_id: Option<String>,
        /// W3C `traceparent` parent span id, as lowercase hex; absent when untraced.
        #[serde(rename = "spanId", skip_serializing_if = "Option::is_none", default)]
        span_id: Option<String>,
        /// Whether the server recorded this request.
        #[serde(skip_serializing_if = "Option::is_none", default)]
        sampled: Option<bool>,
    },
}

impl FromServerEncoded {
    /// The `_tag` this frame serializes with.
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Chunk { .. } => "Chunk",
            Self::Exit { .. } => "Exit",
            Self::Defect { .. } => "Defect",
            Self::Pong => "Pong",
            Self::Request { .. } => "Request",
        }
    }

    /// The request this frame answers, when it names one.
    pub fn request_id(&self) -> Option<&RequestId> {
        match self {
            Self::Chunk { request_id, .. } | Self::Exit { request_id, .. } => Some(request_id),
            Self::Request { id, .. } => Some(id),
            Self::Defect { .. } | Self::Pong => None,
        }
    }

    /// Rejects frames `effect/rpc` would never write.
    ///
    /// A stream chunk always carries at least one value; an empty one means the
    /// encoder lost its elements, so it must not reach a socket.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if let Self::Chunk { request_id, values } = self {
            validate_chunk_values(request_id, values)?;
        }
        Ok(())
    }
}

/// Rejects an empty chunk, which `effect/rpc` treats as a malformed frame.
pub fn validate_chunk_values(
    request_id: &RequestId,
    values: &[Value],
) -> Result<(), ProtocolError> {
    if values.is_empty() {
        return Err(ProtocolError::EmptyChunkValues {
            request_id: request_id.clone(),
        });
    }
    Ok(())
}

/// The terminal outcome of a request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum ExitEncoded {
    /// The request succeeded.
    Success {
        /// The encoded result.
        value: Value,
    },
    /// The request failed; `cause` holds at least one reason.
    Failure {
        /// Why it failed, in the order Effect recorded.
        cause: Vec<CauseItem>,
    },
}

/// One reason a request failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum CauseItem {
    /// A typed, expected failure such as a missing scope.
    Fail {
        /// The encoded error, with its own `_tag`.
        error: Value,
    },
    /// An unexpected defect: a bug, not a modelled failure.
    Die {
        /// The encoded defect.
        defect: Value,
    },
    /// The work was interrupted, here or upstream.
    Interrupt {
        /// The fiber that was interrupted.
        #[serde(rename = "fiberId")]
        fiber_id: u64,
    },
}

impl ExitEncoded {
    /// Whether the request produced a value rather than a failure.
    pub fn is_success(&self) -> bool {
        matches!(self, Self::Success { .. })
    }

    /// The success value, when the request succeeded.
    pub fn value(&self) -> Option<&Value> {
        match self {
            Self::Success { value } => Some(value),
            Self::Failure { .. } => None,
        }
    }

    /// The failure reasons, when the request failed.
    pub fn cause(&self) -> Option<&[CauseItem]> {
        match self {
            Self::Success { .. } => None,
            Self::Failure { cause } => Some(cause),
        }
    }
}
