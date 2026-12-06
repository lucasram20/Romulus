//! Local-only turn metrics, live context-window usage, and subagent summaries.
//!
//! Every value here is measured or reported on this machine and only travels between the
//! Romulus server and its own clients over `/ws`; nothing is exported anywhere else. Field names
//! follow `TurnTokenUsage` and `ThreadTokenUsageSnapshot` in
//! `packages/contracts/src/providerRuntime.ts`.

use serde::{Deserialize, Serialize};

/// Wall-clock timing of one turn, measured locally with a monotonic clock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnTiming {
    /// Milliseconds from turn start to the first text, reasoning, or tool output (TTFT).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_output_ms: Option<u64>,
    /// Milliseconds from the first output to turn completion: the window TPS divides by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_ms: Option<u64>,
}

impl TurnTiming {
    /// True when neither duration was measured.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.first_output_ms.is_none() && self.output_ms.is_none()
    }

    /// Output tokens per second over the output window, when the window is known and non-zero.
    #[must_use]
    pub fn tokens_per_second(&self, output_tokens: u64) -> Option<f64> {
        let output_ms = self.output_ms.filter(|ms| *ms > 0)?;
        Some(output_tokens as f64 * 1000.0 / output_ms as f64)
    }
}

/// Whose work a token count describes (`TurnTokenUsage.usageScope`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenUsageScope {
    /// The thread's own agent, excluding native subagents.
    #[default]
    MainAgent,
}

/// How complete a token count is (`TurnTokenUsage.usageStatus`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenUsageStatus {
    /// The provider reported every counter for the turn.
    #[default]
    Complete,
    /// The provider reported some counters.
    Partial,
    /// The provider reported nothing.
    Unavailable,
}

/// Token accounting for one turn (`TurnTokenUsage` in `providerRuntime.ts`).
///
/// `input_tokens` includes cache reads and cache writes, and `output_tokens` includes the
/// reasoning subset, so totals add up the same way for every provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnTokenUsage {
    /// Whose work the counters describe.
    #[serde(default)]
    pub usage_scope: TokenUsageScope,
    /// How complete the counters are.
    #[serde(default)]
    pub usage_status: TokenUsageStatus,
    /// Input tokens, including cache reads and writes.
    #[serde(default)]
    pub input_tokens: u64,
    /// Output tokens, including reasoning.
    #[serde(default)]
    pub output_tokens: u64,
    /// Input tokens served from the provider's prompt cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    /// Input tokens written into the provider's prompt cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_tokens: Option<u64>,
    /// Output tokens spent on reasoning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// Whether native subagents ran during the turn.
    #[serde(default)]
    pub has_subagents: bool,
}

impl TurnTokenUsage {
    /// A complete main-agent count.
    #[must_use]
    pub const fn complete(input_tokens: u64, output_tokens: u64) -> Self {
        Self {
            usage_scope: TokenUsageScope::MainAgent,
            usage_status: TokenUsageStatus::Complete,
            input_tokens,
            output_tokens,
            cached_input_tokens: None,
            cache_creation_tokens: None,
            reasoning_tokens: None,
            has_subagents: false,
        }
    }

    /// Input plus output tokens.
    #[must_use]
    pub const fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
}

/// Live context-window occupancy of a thread (`ThreadTokenUsageSnapshot` in `providerRuntime.ts`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    /// Tokens the conversation currently occupies.
    #[serde(default)]
    pub used_tokens: u64,
    /// Context window size, when the provider or the offline catalog knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// Largest response the model may produce, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    /// Input tokens of the latest request, including cache reads and writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    /// Cached input tokens of the latest request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    /// Output tokens of the latest request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    /// Reasoning tokens of the latest request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_output_tokens: Option<u64>,
}

impl ContextUsage {
    /// Builds a snapshot, dropping zero limits: the contract requires a positive `maxTokens`.
    #[must_use]
    pub fn new(used_tokens: u64, max_tokens: Option<u64>, max_output_tokens: Option<u64>) -> Self {
        Self {
            used_tokens,
            max_tokens: max_tokens.filter(|tokens| *tokens > 0),
            max_output_tokens: max_output_tokens.filter(|tokens| *tokens > 0),
            ..Self::default()
        }
    }

    /// Tokens left before the window is full, when the window size is known.
    #[must_use]
    pub fn remaining_tokens(&self) -> Option<u64> {
        self.max_tokens
            .map(|max| max.saturating_sub(self.used_tokens))
    }
}

/// One subagent a thread started, as the shell lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentSummary {
    /// Orchestration node or delegated task id.
    pub id: String,
    /// Thread the subagent runs in, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_thread_id: Option<String>,
    /// Provider driver running the subagent, when known.
    #[serde(default)]
    pub driver: Option<String>,
    /// Provider instance running the subagent, when known.
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    /// Lifecycle status, such as `running`, `waiting`, `completed`, or `cancelled`.
    pub status: String,
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    use super::*;

    /// Decodes `golden`, re-encodes it, and requires the same JSON back.
    fn roundtrip<T: Serialize + DeserializeOwned>(golden: &Value) -> T {
        let decoded: T = serde_json::from_value(golden.clone()).expect("golden JSON decodes");
        let encoded = serde_json::to_value(&decoded).expect("value encodes");
        assert_eq!(&encoded, golden);
        decoded
    }

    #[test]
    fn turn_timing_roundtrips_and_derives_throughput() {
        let timing: TurnTiming = roundtrip(&json!({ "firstOutputMs": 420, "outputMs": 2000 }));
        assert_eq!(timing.first_output_ms, Some(420));
        assert_eq!(timing.tokens_per_second(500), Some(250.0));
        assert!(!timing.is_empty());

        let empty: TurnTiming = roundtrip(&json!({}));
        assert!(empty.is_empty());
        assert_eq!(empty.tokens_per_second(500), None);
        let zero_window = TurnTiming {
            first_output_ms: Some(10),
            output_ms: Some(0),
        };
        assert_eq!(zero_window.tokens_per_second(500), None);
    }

    #[test]
    fn turn_token_usage_roundtrips_the_contract_shape() {
        let usage: TurnTokenUsage = roundtrip(&json!({
            "usageScope": "main_agent",
            "usageStatus": "complete",
            "inputTokens": 16,
            "outputTokens": 7,
            "cachedInputTokens": 3,
            "cacheCreationTokens": 2,
            "reasoningTokens": 4,
            "hasSubagents": false
        }));
        assert_eq!(usage.total_tokens(), 23);
        assert_eq!(usage.cached_input_tokens, Some(3));

        let minimal: TurnTokenUsage = roundtrip(&json!({
            "usageScope": "main_agent",
            "usageStatus": "partial",
            "inputTokens": 1,
            "outputTokens": 0,
            "hasSubagents": true
        }));
        assert_eq!(minimal.usage_status, TokenUsageStatus::Partial);
        assert_eq!(
            TurnTokenUsage::complete(5, 6),
            TurnTokenUsage {
                input_tokens: 5,
                output_tokens: 6,
                ..TurnTokenUsage::default()
            }
        );
    }

    #[test]
    fn context_usage_roundtrips_and_drops_zero_limits() {
        let usage: ContextUsage = roundtrip(&json!({
            "usedTokens": 53000,
            "maxTokens": 1000000,
            "maxOutputTokens": 128000,
            "inputTokens": 52000,
            "cachedInputTokens": 50000,
            "outputTokens": 1000,
            "reasoningOutputTokens": 200
        }));
        assert_eq!(usage.remaining_tokens(), Some(947_000));

        let live: ContextUsage = roundtrip(&json!({ "usedTokens": 12 }));
        assert_eq!(live.remaining_tokens(), None);

        let built = ContextUsage::new(10, Some(0), Some(0));
        assert_eq!(built.max_tokens, None);
        assert_eq!(built.max_output_tokens, None);
        assert_eq!(
            serde_json::to_value(ContextUsage::new(10, Some(200_000), None)).expect("encodes"),
            json!({ "usedTokens": 10, "maxTokens": 200000 })
        );
    }

    #[test]
    fn subagent_summary_roundtrips_with_explicit_nulls() {
        let summary: SubagentSummary = roundtrip(&json!({
            "id": "node-1",
            "childThreadId": "thr-child",
            "driver": "codex",
            "providerInstanceId": "codex:default",
            "status": "running"
        }));
        assert_eq!(summary.driver.as_deref(), Some("codex"));

        let unknown: SubagentSummary = roundtrip(&json!({
            "id": "task-1",
            "driver": null,
            "providerInstanceId": null,
            "status": "completed"
        }));
        assert_eq!(unknown.child_thread_id, None);
    }
}
