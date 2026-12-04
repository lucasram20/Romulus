//! The JSON framing `effect/rpc` uses over `/ws`.
//!
//! `RpcSerialization.layerJson` accepts either one frame per message or a batch
//! of frames in a single JSON array (`Array.isArray(decoded) ? decoded : [decoded]`).
//! Both shapes are decoded here, and both are produced.

use serde::Deserialize;
use serde_json::Value;

use crate::error::{ProtocolError, ProtocolResult};
use crate::frames::{FromClientEncoded, FromServerEncoded};

/// Frames a client may send.
const CLIENT_TAGS: [&str; 5] = ["Request", "Ack", "Interrupt", "Ping", "Eof"];

/// Frames a server may send.
const SERVER_TAGS: [&str; 5] = ["Chunk", "Exit", "Defect", "Pong", "Request"];

/// Decodes one WebSocket message from a client into the frames it carries.
///
/// A message holds either a single frame or a JSON array of frames. An empty
/// array is an empty frame list, which the caller may treat as a no-op.
pub fn decode_client_frame(input: &str) -> ProtocolResult<Vec<FromClientEncoded>> {
    decode_message(input, decode_client_value)
}

/// Decodes one WebSocket message from a server into the frames it carries.
pub fn decode_server_frame(input: &str) -> ProtocolResult<Vec<FromServerEncoded>> {
    decode_message(input, decode_server_value)
}

/// Encodes a frame a client sends, as a single JSON object.
pub fn encode_client_frame(frame: &FromClientEncoded) -> ProtocolResult<String> {
    Ok(serde_json::to_string(frame)?)
}

/// Encodes frames a client sends, as one JSON array batch.
pub fn encode_client_batch(frames: &[FromClientEncoded]) -> ProtocolResult<String> {
    Ok(serde_json::to_string(frames)?)
}

/// Encodes a frame a server sends, as a single JSON object.
///
/// Fails rather than write a frame the peer would reject, such as an empty chunk.
pub fn encode_server_frame(frame: &FromServerEncoded) -> ProtocolResult<String> {
    frame.validate()?;
    Ok(serde_json::to_string(frame)?)
}

/// Encodes frames a server sends, as one JSON array batch.
pub fn encode_server_batch(frames: &[FromServerEncoded]) -> ProtocolResult<String> {
    for frame in frames {
        frame.validate()?;
    }
    Ok(serde_json::to_string(frames)?)
}

fn decode_message<T>(
    input: &str,
    decode_frame: fn(Value) -> ProtocolResult<T>,
) -> ProtocolResult<Vec<T>> {
    let decoded: Value = serde_json::from_str(input)?;
    match decoded {
        Value::Array(frames) => frames.into_iter().map(decode_frame).collect(),
        frame @ Value::Object(_) => Ok(vec![decode_frame(frame)?]),
        _ => Err(ProtocolError::UnexpectedFrameShape),
    }
}

fn decode_client_value(frame: Value) -> ProtocolResult<FromClientEncoded> {
    let tag = frame_tag(&frame)?;
    if !CLIENT_TAGS.contains(&tag) {
        return Err(direction_error(tag, SERVER_TAGS, "server", "client"));
    }
    Ok(FromClientEncoded::deserialize(frame)?)
}

fn decode_server_value(frame: Value) -> ProtocolResult<FromServerEncoded> {
    let tag = frame_tag(&frame)?;
    if !SERVER_TAGS.contains(&tag) {
        return Err(direction_error(tag, CLIENT_TAGS, "client", "server"));
    }
    let decoded = FromServerEncoded::deserialize(frame)?;
    decoded.validate()?;
    Ok(decoded)
}

fn frame_tag(frame: &Value) -> ProtocolResult<&str> {
    match frame {
        Value::Object(map) => match map.get("_tag") {
            Some(Value::String(tag)) => Ok(tag.as_str()),
            _ => Err(ProtocolError::MissingFrameTag),
        },
        _ => Err(ProtocolError::UnexpectedFrameShape),
    }
}

fn direction_error(
    tag: &str,
    other_direction_tags: [&str; 5],
    actual: &'static str,
    expected: &'static str,
) -> ProtocolError {
    if other_direction_tags.contains(&tag) {
        return ProtocolError::WrongFrameDirection {
            tag: tag.to_owned(),
            actual,
            expected,
        };
    }
    ProtocolError::UnknownFrameTag {
        tag: tag.to_owned(),
    }
}
