//! The backend seam every tool call crosses, plus an in-memory mock for tests.
//!
//! `rom-mcp` owns the MCP wire surface, not the orchestration it drives. Tool definitions,
//! argument validation, and scope checks happen here; the action itself goes to whatever
//! [`McpBackend`] the server was built with. `rom-server` wires the real
//! `rom-orchestrator` + `rom-vcs` + `rom-runtime` backend, and tests wire [`MockMcpBackend`].

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard},
};

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::{
    error::{McpError, McpResult},
    protocol::McpToolResult,
};

/// What the MCP server needs from whatever actually performs Romulus actions.
///
/// One method instead of one per tool keeps the seam stable: the registry owns names, schemas,
/// and scopes, so adding a tool never changes this trait.
#[async_trait]
pub trait McpBackend: Send + Sync {
    /// Runs `tool` with arguments that already passed schema validation and the scope guard.
    ///
    /// Returning [`McpError::Backend`] reports a refusal to the agent as a tool result with
    /// `isError: true`; any other error is a protocol failure.
    async fn invoke(&self, tool: &str, arguments: Value) -> McpResult<McpToolResult>;
}

/// One call the server forwarded to the backend.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedToolCall {
    /// The tool name the server dispatched.
    pub tool: String,
    /// The validated argument object.
    pub arguments: Value,
}

/// An in-memory backend: records every call and answers with a canned result or failure.
///
/// The default answer echoes the validated arguments, so a test can assert both the dispatch and
/// the exact payload the server forwarded.
#[derive(Debug, Default)]
pub struct MockMcpBackend {
    calls: Mutex<Vec<RecordedToolCall>>,
    responses: Mutex<BTreeMap<String, McpToolResult>>,
    failures: Mutex<BTreeMap<String, String>>,
}

impl MockMcpBackend {
    /// An empty mock.
    pub fn new() -> Self {
        Self::default()
    }

    /// Answers `tool` with `result` instead of the default echo.
    pub fn record_response(&self, tool: &str, result: McpToolResult) {
        lock(&self.responses).insert(tool.to_owned(), result);
    }

    /// Refuses `tool` with a backend failure carrying `message`.
    pub fn record_failure(&self, tool: &str, message: &str) {
        lock(&self.failures).insert(tool.to_owned(), message.to_owned());
    }

    /// Every call recorded so far, in dispatch order.
    pub fn calls(&self) -> Vec<RecordedToolCall> {
        lock(&self.calls).clone()
    }

    /// The number of calls recorded so far.
    pub fn call_count(&self) -> usize {
        lock(&self.calls).len()
    }

    /// The most recent call, if any.
    pub fn last_call(&self) -> Option<RecordedToolCall> {
        lock(&self.calls).last().cloned()
    }

    /// The tool names recorded so far, in dispatch order.
    pub fn called_tools(&self) -> Vec<String> {
        lock(&self.calls)
            .iter()
            .map(|call| call.tool.clone())
            .collect()
    }

    /// Forgets every recorded call and canned answer.
    pub fn clear(&self) {
        lock(&self.calls).clear();
        lock(&self.responses).clear();
        lock(&self.failures).clear();
    }
}

/// Locks a mutex, recovering from a poisoned writer instead of panicking.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[async_trait]
impl McpBackend for MockMcpBackend {
    async fn invoke(&self, tool: &str, arguments: Value) -> McpResult<McpToolResult> {
        lock(&self.calls).push(RecordedToolCall {
            tool: tool.to_owned(),
            arguments: arguments.clone(),
        });

        let failure = lock(&self.failures).get(tool).cloned();
        if let Some(message) = failure {
            return Err(McpError::backend(tool, message));
        }

        let canned = lock(&self.responses).get(tool).cloned();
        if let Some(result) = canned {
            return Ok(result);
        }

        Ok(McpToolResult::json(json!({
            "tool": tool,
            "arguments": arguments,
            "backend": "mock",
        })))
    }
}
