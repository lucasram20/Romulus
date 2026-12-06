//! Feeds one provider turn's normalized events into the orchestrator.
//!
//! Text and reasoning become transcript items, tool calls and permission prompts become thread
//! activity, and turn timing is measured with a monotonic clock. Every measurement stays local:
//! it lands in the local database and the `/ws` stream, and nowhere else.

use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use rom_orchestrator::{
    CommandEnvelope, ContextUsage, OrchestrationCommand, ThreadActivity, TurnMetrics, TurnTiming,
};
use rom_providers::adapter::{ProviderDriverKind, ProviderEvent, TokenUsage};
use rom_providers::manifest::ModelContextLimits;
use uuid::Uuid;

use crate::state::ServerServices;

/// Transcript item type for assistant text.
const ASSISTANT_ITEM_TYPE: &str = "assistant_message";
/// Transcript item type for reasoning text; the live stream treats its deltas as thinking.
const REASONING_ITEM_TYPE: &str = "reasoning";

/// Milliseconds between two instants, saturating instead of wrapping.
fn millis_between(earlier: Instant, later: Instant) -> u64 {
    u64::try_from(later.saturating_duration_since(earlier).as_millis()).unwrap_or(u64::MAX)
}

/// Turn timing from its start, first output, and end instants.
///
/// `first_output_ms` is the time to first output (TTFT); `output_ms` is the window the output
/// was produced in, which tokens-per-second divides by. Both stay unknown without any output.
pub(crate) fn turn_timing(
    started_at: Instant,
    first_output_at: Option<Instant>,
    completed_at: Instant,
) -> TurnTiming {
    TurnTiming {
        first_output_ms: first_output_at.map(|first| millis_between(started_at, first)),
        output_ms: first_output_at.map(|first| millis_between(first, completed_at)),
    }
}

/// Merges a live context report with what is already known about the window.
///
/// The provider's own numbers win, then the last report of this turn, then the offline
/// catalog entry for the running model. A limit nobody knows stays unknown.
pub(crate) fn merge_context_usage(
    previous: Option<ContextUsage>,
    used: u64,
    size: Option<u64>,
    max_output: Option<u64>,
    catalog: Option<ModelContextLimits>,
) -> ContextUsage {
    ContextUsage::new(
        used,
        size.or_else(|| previous.and_then(|usage| usage.max_tokens))
            .or_else(|| catalog.and_then(|limits| limits.context_window)),
        max_output
            .or_else(|| previous.and_then(|usage| usage.max_output_tokens))
            .or_else(|| catalog.and_then(|limits| limits.max_output_tokens)),
    )
}

/// The transcript item currently receiving deltas.
struct OpenItem {
    id: String,
    item_type: &'static str,
}

/// Records one running turn: transcript items, activity, context usage, and timing.
pub(crate) struct TurnRecorder {
    services: Arc<ServerServices>,
    thread_id: String,
    run_id: String,
    driver_kind: ProviderDriverKind,
    model: Option<String>,
    started_at: Instant,
    first_output_at: Option<Instant>,
    open_item: Option<OpenItem>,
    summary: String,
    activity: Option<(ThreadActivity, Option<String>)>,
    context_usage: Option<ContextUsage>,
}

impl TurnRecorder {
    /// Starts recording a turn whose prompt is about to reach the provider.
    pub(crate) fn new(
        services: Arc<ServerServices>,
        thread_id: String,
        run_id: String,
        driver_kind: ProviderDriverKind,
        model: Option<String>,
    ) -> Self {
        Self {
            services,
            thread_id,
            run_id,
            driver_kind,
            model,
            started_at: Instant::now(),
            first_output_at: None,
            open_item: None,
            summary: String::new(),
            activity: None,
            context_usage: None,
        }
    }

    /// Handles one provider event; returns `true` once the turn reached a terminal event.
    pub(crate) fn handle(&mut self, event: ProviderEvent) -> bool {
        match event {
            ProviderEvent::TurnStarted { model, .. } => {
                if model.is_some() {
                    self.model = model;
                }
                self.dispatch(OrchestrationCommand::TurnStart {
                    thread_id: self.thread_id.clone(),
                    run_id: self.run_id.clone(),
                });
                self.set_activity(ThreadActivity::Thinking, None);
                false
            }
            ProviderEvent::TextDelta { text, .. } => {
                self.append(ASSISTANT_ITEM_TYPE, text);
                self.set_activity(ThreadActivity::Working, None);
                false
            }
            ProviderEvent::ThinkingDelta { text, .. } => {
                self.append(REASONING_ITEM_TYPE, text);
                self.set_activity(ThreadActivity::Thinking, None);
                false
            }
            ProviderEvent::ToolCallStarted { tool_name, .. } => {
                self.mark_output();
                self.close_item();
                let detail = (!tool_name.trim().is_empty()).then_some(tool_name);
                self.set_activity(ThreadActivity::Working, detail);
                false
            }
            ProviderEvent::ToolCallUpdated { .. } | ProviderEvent::ToolCallCompleted { .. } => {
                false
            }
            ProviderEvent::PermissionRequested {
                request_id,
                action,
                summary,
                ..
            } => {
                self.close_item();
                let request_id = if request_id.trim().is_empty() {
                    format!("perm-{}", Uuid::new_v4())
                } else {
                    request_id
                };
                let action = (!action.trim().is_empty()).then_some(action);
                let title = summary
                    .filter(|summary| !summary.trim().is_empty())
                    .or_else(|| action.clone())
                    .unwrap_or_else(|| "Permission requested".to_owned());
                self.dispatch(OrchestrationCommand::PermissionRequest {
                    thread_id: self.thread_id.clone(),
                    run_id: self.run_id.clone(),
                    request_id,
                    title,
                });
                self.set_activity(ThreadActivity::Waiting, action);
                false
            }
            ProviderEvent::ContextUsage {
                used,
                size,
                max_output,
                ..
            } => {
                self.record_context_usage(used, size, max_output);
                false
            }
            ProviderEvent::TurnCompleted { usage, .. } => {
                self.complete(usage.as_ref());
                true
            }
            ProviderEvent::TurnFailed { message, .. } => {
                self.fail(message);
                true
            }
            ProviderEvent::TurnInterrupted { .. } => {
                self.close_item();
                self.dispatch(OrchestrationCommand::TurnInterrupt {
                    thread_id: self.thread_id.clone(),
                    run_id: self.run_id.clone(),
                    reason: Some("the provider stopped the turn".to_owned()),
                });
                true
            }
            ProviderEvent::SessionClosed { reason, .. } => {
                self.fail(reason.unwrap_or_else(|| {
                    "the provider session closed before the turn finished".to_owned()
                }));
                true
            }
            ProviderEvent::SessionStarted { .. }
            | ProviderEvent::SlashCommandsDiscovered { .. } => false,
        }
    }

    /// Fails the turn when the provider stream ended without a terminal event.
    pub(crate) fn abandon(&mut self) {
        self.fail("the provider stream ended before the turn finished".to_owned());
    }

    /// Fails the turn with an explicit provider or session-startup error.
    pub(crate) fn fail_with(&mut self, message: String) {
        self.fail(message);
    }

    fn dispatch(&self, command: OrchestrationCommand) -> bool {
        let envelope =
            CommandEnvelope::from_server(format!("srv-{}", Uuid::new_v4()), Utc::now(), command);
        match self.services.orchestrator.dispatch(&envelope) {
            Ok(_) => true,
            Err(error) => {
                tracing::debug!(
                    target: "rom_server::turns",
                    thread_id = %self.thread_id,
                    run_id = %self.run_id,
                    "turn event was not applied: {error}"
                );
                false
            }
        }
    }

    fn mark_output(&mut self) {
        if self.first_output_at.is_none() {
            self.first_output_at = Some(Instant::now());
        }
    }

    /// Appends text to the open item of `item_type`, opening a new item when the kind changes.
    fn append(&mut self, item_type: &'static str, text: String) {
        self.mark_output();
        if text.is_empty() {
            return;
        }
        let reusable = self
            .open_item
            .as_ref()
            .filter(|item| item.item_type == item_type)
            .map(|item| item.id.clone());
        let item_id = match reusable {
            Some(item_id) => item_id,
            None => {
                self.close_item();
                let item_id = format!("item-{}", Uuid::new_v4());
                let opened = self.dispatch(OrchestrationCommand::TurnItemStart {
                    thread_id: self.thread_id.clone(),
                    run_id: self.run_id.clone(),
                    turn_item_id: item_id.clone(),
                    item_type: item_type.to_owned(),
                });
                if !opened {
                    return;
                }
                self.open_item = Some(OpenItem {
                    id: item_id.clone(),
                    item_type,
                });
                item_id
            }
        };
        if item_type == ASSISTANT_ITEM_TYPE {
            self.summary.push_str(&text);
        }
        self.dispatch(OrchestrationCommand::TurnItemDelta {
            thread_id: self.thread_id.clone(),
            run_id: self.run_id.clone(),
            turn_item_id: item_id,
            delta: text,
        });
    }

    fn close_item(&mut self) {
        if let Some(item) = self.open_item.take() {
            self.dispatch(OrchestrationCommand::TurnItemComplete {
                thread_id: self.thread_id.clone(),
                run_id: self.run_id.clone(),
                turn_item_id: item.id,
            });
        }
    }

    /// Records an activity transition; repeats of the current activity write nothing.
    fn set_activity(&mut self, activity: ThreadActivity, detail: Option<String>) {
        if self
            .activity
            .as_ref()
            .is_some_and(|(current, current_detail)| {
                *current == activity && current_detail == &detail
            })
        {
            return;
        }
        let applied = self.dispatch(OrchestrationCommand::ThreadActivityUpdate {
            thread_id: self.thread_id.clone(),
            run_id: self.run_id.clone(),
            activity,
            detail: detail.clone(),
        });
        if applied {
            self.activity = Some((activity, detail));
        }
    }

    fn record_context_usage(&mut self, used: u64, size: Option<u64>, max_output: Option<u64>) {
        let catalog = self.model.as_deref().and_then(|model| {
            self.services
                .providers
                .model_limits_for(self.driver_kind, model)
        });
        let next = merge_context_usage(self.context_usage, used, size, max_output, catalog);
        if self.context_usage == Some(next) {
            return;
        }
        self.context_usage = Some(next);
        self.dispatch(OrchestrationCommand::ThreadContextUsageUpdate {
            thread_id: self.thread_id.clone(),
            run_id: Some(self.run_id.clone()),
            context_usage: next,
        });
    }

    fn complete(&mut self, usage: Option<&TokenUsage>) {
        self.close_item();
        let timing = turn_timing(self.started_at, self.first_output_at, Instant::now());
        let metrics = TurnMetrics {
            token_usage: usage.map(TokenUsage::to_turn_token_usage),
            timing: (!timing.is_empty()).then_some(timing),
            context_usage: self.context_usage,
            model: self.model.clone(),
        };
        let summary = (!self.summary.is_empty()).then(|| self.summary.clone());
        self.dispatch(OrchestrationCommand::TurnComplete {
            thread_id: self.thread_id.clone(),
            run_id: self.run_id.clone(),
            summary,
            metrics,
        });
    }

    fn fail(&mut self, message: String) {
        self.close_item();
        let error = if message.trim().is_empty() {
            "the provider reported a turn failure".to_owned()
        } else {
            message
        };
        self.dispatch(OrchestrationCommand::TurnFail {
            thread_id: self.thread_id.clone(),
            run_id: self.run_id.clone(),
            error,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rom_orchestrator::OrchestrationActor;
    use rom_storage::stores::projections;
    use serde_json::Value;

    use super::*;
    use crate::config::ServerConfig;
    use crate::state::ServerState;

    #[test]
    fn timing_measures_first_output_and_output_window() {
        let start = Instant::now();
        let first = start + Duration::from_millis(250);
        let end = first + Duration::from_millis(2_000);
        assert_eq!(
            turn_timing(start, Some(first), end),
            TurnTiming {
                first_output_ms: Some(250),
                output_ms: Some(2_000),
            }
        );
        assert!(turn_timing(start, None, end).is_empty());
        // A clock that appears to run backwards saturates at zero instead of wrapping.
        assert_eq!(millis_between(end, start), 0);
    }

    #[test]
    fn context_usage_prefers_live_then_previous_then_catalog_limits() {
        let catalog = ModelContextLimits {
            context_window: Some(1_048_576),
            max_output_tokens: Some(65_536),
            ..ModelContextLimits::default()
        };
        let from_catalog = merge_context_usage(None, 10, None, None, Some(catalog));
        assert_eq!(from_catalog.max_tokens, Some(1_048_576));
        assert_eq!(from_catalog.max_output_tokens, Some(65_536));

        let live = merge_context_usage(Some(from_catalog), 20, Some(272_000), None, Some(catalog));
        assert_eq!(live.used_tokens, 20);
        assert_eq!(live.max_tokens, Some(272_000), "the provider's window wins");
        assert_eq!(live.max_output_tokens, Some(65_536));

        let carried = merge_context_usage(Some(live), 30, None, None, None);
        assert_eq!(carried.max_tokens, Some(272_000));

        let unknown = merge_context_usage(None, 5, None, None, None);
        assert_eq!(unknown.max_tokens, None, "no window is invented");
    }

    fn dispatch(services: &ServerServices, command_id: &str, command: OrchestrationCommand) {
        services
            .orchestrator
            .dispatch(&CommandEnvelope::from_client(
                command_id,
                OrchestrationActor::User,
                Utc::now(),
                command,
            ))
            .expect("seed command applies");
    }

    #[tokio::test]
    async fn recorder_streams_items_activity_usage_and_timing_into_projections() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = ServerState::initialize(ServerConfig::ephemeral_for_tests(dir.path()))
            .expect("server state");
        let services = Arc::clone(state.services());
        dispatch(
            &services,
            "seed-project",
            OrchestrationCommand::ProjectCreate {
                project_id: "proj-1".to_owned(),
                title: "Romulus".to_owned(),
                workspace_root: dir.path().to_string_lossy().into_owned(),
            },
        );
        dispatch(
            &services,
            "seed-thread",
            OrchestrationCommand::ThreadCreate {
                thread_id: "thr-1".to_owned(),
                project_id: "proj-1".to_owned(),
                title: "Metrics".to_owned(),
                provider: "replay".to_owned(),
                provider_instance_id: None,
                runtime_mode: "auto-accept-edits".to_owned(),
                interaction_mode: "default".to_owned(),
            },
        );
        dispatch(
            &services,
            "seed-turn",
            OrchestrationCommand::TurnDispatch {
                thread_id: "thr-1".to_owned(),
                run_id: "run-1".to_owned(),
                prompt: "hello".to_owned(),
                provider: None,
            },
        );

        let mut recorder = TurnRecorder::new(
            Arc::clone(&services),
            "thr-1".to_owned(),
            "run-1".to_owned(),
            ProviderDriverKind::Claude,
            None,
        );
        let events = vec![
            ProviderEvent::TurnStarted {
                turn_id: "run-1".to_owned(),
                model: Some("claude-sonnet-4-6".to_owned()),
            },
            ProviderEvent::ThinkingDelta {
                turn_id: "run-1".to_owned(),
                text: "planning".to_owned(),
            },
            ProviderEvent::ToolCallStarted {
                turn_id: "run-1".to_owned(),
                call_id: "call-1".to_owned(),
                tool_name: "Bash".to_owned(),
                arguments: Value::Null,
            },
            ProviderEvent::TextDelta {
                turn_id: "run-1".to_owned(),
                text: "done".to_owned(),
            },
            ProviderEvent::ContextUsage {
                turn_id: "run-1".to_owned(),
                used: 4_000,
                size: None,
                max_output: None,
            },
        ];
        for event in events {
            assert!(!recorder.handle(event), "no terminal event yet");
        }
        let thread = services
            .storage
            .read(|conn| projections::get_v2_thread(conn, "thr-1"))
            .expect("read thread")
            .expect("thread exists");
        let payload: Value = serde_json::from_str(&thread.payload_json).expect("payload");
        assert_eq!(payload["activity"]["state"], "working");
        // The catalog fills the window the provider did not report.
        assert_eq!(payload["contextUsage"]["maxTokens"], 200_000);

        assert!(recorder.handle(ProviderEvent::TurnCompleted {
            turn_id: "run-1".to_owned(),
            stop_reason: Some("end_turn".to_owned()),
            usage: Some(TokenUsage {
                input_tokens: 1_200,
                output_tokens: 80,
                cache_read_tokens: 1_000,
                ..TokenUsage::default()
            }),
        }));

        let turn = services
            .storage
            .read(|conn| projections::get_turn(conn, "run-1"))
            .expect("read turn")
            .expect("turn exists");
        assert_eq!(turn.status, "completed");
        let turn_payload: Value = serde_json::from_str(&turn.payload_json).expect("payload");
        assert_eq!(turn_payload["summary"], "done");
        assert_eq!(turn_payload["model"], "claude-sonnet-4-6");
        assert_eq!(turn_payload["turnTokenUsage"]["inputTokens"], 1_200);
        assert_eq!(turn_payload["turnTokenUsage"]["cachedInputTokens"], 1_000);
        assert!(turn_payload["timing"]["firstOutputMs"].is_u64());

        let items = services
            .storage
            .read(|conn| projections::list_turn_items(conn, "thr-1"))
            .expect("list items");
        let kinds: Vec<(&str, &str)> = items
            .iter()
            .map(|item| (item.item_type.as_str(), item.status.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("reasoning", "completed"),
                ("assistant_message", "completed")
            ]
        );

        let thread = services
            .storage
            .read(|conn| projections::get_v2_thread(conn, "thr-1"))
            .expect("read thread")
            .expect("thread exists");
        let payload: Value = serde_json::from_str(&thread.payload_json).expect("payload");
        assert!(
            payload.get("activity").is_none(),
            "activity ends with the turn"
        );
        assert_eq!(payload["lastTurnTokenUsage"]["outputTokens"], 80);
    }
}
