//! Deterministic offline Replay provider for UI development and scenario tests.
//!
//! `ReplayProviderAdapter` implements the same [`ProviderAdapter`] contract as a
//! real ACP agent or direct driver, but every event is scripted. It never spawns
//! a process, never reads the clock for content, and never touches the network,
//! so end-to-end tests and demos stay reproducible.

use std::collections::BTreeMap;
use std::sync::{Mutex as StdMutex, MutexGuard as StdMutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::adapter::{
    ExternalSessionSummary, ModelOptionSpec, PermissionDecision, ProviderAdapter,
    ProviderCapabilities, ProviderDescriptor, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    ProviderSessionHandle, RuntimeMode, SessionStartRequest, TokenUsage, TurnRequest,
};
use crate::error::{ProviderError, ProviderResult};

/// Character chunk size used by the deterministic echo scenario.
const ECHO_CHUNK_CHARS: usize = 8;

/// How long a scripted permission request waits for a decision.
const PERMISSION_TIMEOUT: Duration = Duration::from_secs(30);

/// Model id advertised by the Replay provider.
pub const REPLAY_MODEL_ID: &str = "replay-echo";

/// One scripted step of a replay scenario.
#[derive(Debug, Clone, PartialEq)]
pub enum ReplayStep {
    /// Streams assistant text.
    TextDelta(String),
    /// Streams reasoning text.
    ThinkingDelta(String),
    /// Opens a tool call.
    ToolCallStarted {
        call_id: String,
        tool_name: String,
        arguments: Value,
    },
    /// Closes a tool call.
    ToolCallCompleted {
        call_id: String,
        success: bool,
        output: Value,
    },
    /// Asks the caller to arbitrate a permission prompt.
    PermissionRequested {
        request_id: String,
        action: String,
        summary: Option<String>,
        details: Value,
    },
    /// Ends the turn successfully.
    TurnCompleted { stop_reason: Option<String> },
    /// Ends the turn with a failure event.
    TurnFailed { message: String, recoverable: bool },
}

impl ReplayStep {
    /// Streams one assistant text chunk.
    pub fn text(text: impl Into<String>) -> Self {
        Self::TextDelta(text.into())
    }

    /// Streams one reasoning chunk.
    pub fn thinking(text: impl Into<String>) -> Self {
        Self::ThinkingDelta(text.into())
    }

    /// Opens a tool call with JSON arguments.
    pub fn tool_call(
        call_id: impl Into<String>,
        tool_name: impl Into<String>,
        arguments: Value,
    ) -> Self {
        Self::ToolCallStarted {
            call_id: call_id.into(),
            tool_name: tool_name.into(),
            arguments,
        }
    }

    /// Closes a tool call with a JSON result.
    pub fn tool_result(call_id: impl Into<String>, success: bool, output: Value) -> Self {
        Self::ToolCallCompleted {
            call_id: call_id.into(),
            success,
            output,
        }
    }

    /// Requests a permission decision for one action.
    pub fn permission(
        request_id: impl Into<String>,
        action: impl Into<String>,
        details: Value,
    ) -> Self {
        Self::PermissionRequested {
            request_id: request_id.into(),
            action: action.into(),
            summary: None,
            details,
        }
    }

    /// Ends the turn with an optional stop reason.
    pub fn completed(stop_reason: impl Into<String>) -> Self {
        Self::TurnCompleted {
            stop_reason: Some(stop_reason.into()),
        }
    }

    /// Ends the turn with a failure.
    pub fn failed(message: impl Into<String>, recoverable: bool) -> Self {
        Self::TurnFailed {
            message: message.into(),
            recoverable,
        }
    }
}

/// A deterministic replay script: optional prompt echo plus ordered steps.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayScenario {
    echo_prompt: bool,
    steps: Vec<ReplayStep>,
}

impl ReplayScenario {
    /// Scenario that echoes the prompt back in fixed-size text chunks.
    pub fn echo() -> Self {
        Self {
            echo_prompt: true,
            steps: Vec::new(),
        }
    }

    /// Scenario that replays exactly `steps`.
    pub fn scripted(steps: Vec<ReplayStep>) -> Self {
        Self {
            echo_prompt: false,
            steps,
        }
    }

    /// Prepends the deterministic prompt echo to the scripted steps.
    pub fn with_echo(mut self) -> Self {
        self.echo_prompt = true;
        self
    }

    /// Appends one scripted step.
    pub fn push(mut self, step: ReplayStep) -> Self {
        self.steps.push(step);
        self
    }

    /// Scripted steps, in replay order.
    pub fn steps(&self) -> &[ReplayStep] {
        &self.steps
    }

    /// True when the scenario echoes the prompt before its scripted steps.
    pub fn echoes_prompt(&self) -> bool {
        self.echo_prompt
    }
}

impl Default for ReplayScenario {
    fn default() -> Self {
        Self::echo()
    }
}

/// Scripted session state.
struct ReplaySessionState {
    handle: ProviderSessionHandle,
    events: mpsc::Sender<ProviderEvent>,
    scenario: ReplayScenario,
    interrupted: bool,
    pending_permission: Option<(String, oneshot::Sender<PermissionDecision>)>,
}

/// One scripted permission prompt awaiting a caller decision.
struct PermissionPrompt {
    request_id: String,
    action: String,
    summary: Option<String>,
    details: Value,
}

/// Outcome of one scripted permission request.
enum PermissionOutcome {
    Allowed,
    Denied(Option<String>),
    Interrupted,
    TimedOut,
}

/// Deterministic offline provider adapter.
pub struct ReplayProviderAdapter {
    provider_instance_id: String,
    default_scenario: ReplayScenario,
    scenarios: BTreeMap<String, ReplayScenario>,
    sessions: StdMutex<BTreeMap<String, ReplaySessionState>>,
}

impl ReplayProviderAdapter {
    /// Creates a replay adapter whose default scenario echoes the prompt.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self {
            provider_instance_id: provider_instance_id.into(),
            default_scenario: ReplayScenario::echo(),
            scenarios: BTreeMap::new(),
            sessions: StdMutex::new(BTreeMap::new()),
        }
    }

    /// Registers a named scenario selectable through the `scenario` turn option.
    pub fn with_scenario(mut self, name: impl Into<String>, scenario: ReplayScenario) -> Self {
        self.scenarios.insert(name.into(), scenario);
        self
    }

    /// Replaces the scenario used when no `scenario` option is supplied.
    pub fn with_default_scenario(mut self, scenario: ReplayScenario) -> Self {
        self.default_scenario = scenario;
        self
    }

    /// Names of every registered scenario.
    pub fn scenario_names(&self) -> Vec<String> {
        self.scenarios.keys().cloned().collect()
    }

    /// Number of sessions currently open on this adapter.
    pub fn session_count(&self) -> usize {
        self.sessions.lock().map(|guard| guard.len()).unwrap_or(0)
    }

    fn lock(&self) -> ProviderResult<StdMutexGuard<'_, BTreeMap<String, ReplaySessionState>>> {
        self.sessions.lock().map_err(|_| ProviderError::Process {
            provider: self.provider_instance_id.clone(),
            message: "replay session lock poisoned".to_string(),
        })
    }

    fn scenario_for(&self, scenario_name: Option<&str>) -> ProviderResult<ReplayScenario> {
        match scenario_name {
            Some(name) => self.scenarios.get(name).cloned().ok_or_else(|| {
                ProviderError::InvalidRequest(format!("unknown replay scenario {name}"))
            }),
            None => Ok(self.default_scenario.clone()),
        }
    }

    /// Consumes the pending interrupt flag for one session.
    fn take_interrupt(&self, session_id: &str) -> ProviderResult<bool> {
        let mut sessions = self.lock()?;
        let Some(state) = sessions.get_mut(session_id) else {
            return Ok(true);
        };
        let interrupted = state.interrupted;
        state.interrupted = false;
        Ok(interrupted)
    }

    /// Emits a permission event and waits for the caller's decision.
    async fn arbiter_permission(
        &self,
        session_id: &str,
        turn_id: &str,
        sender: &mpsc::Sender<ProviderEvent>,
        prompt: PermissionPrompt,
    ) -> ProviderResult<PermissionOutcome> {
        let (decision_sender, decision_receiver) = oneshot::channel();
        {
            let mut sessions = self.lock()?;
            let state = sessions
                .get_mut(session_id)
                .ok_or_else(|| ProviderError::SessionNotFound(session_id.to_string()))?;
            state.pending_permission = Some((prompt.request_id.clone(), decision_sender));
        }
        send_event(
            sender,
            ProviderEvent::PermissionRequested {
                turn_id: turn_id.to_string(),
                request_id: prompt.request_id,
                action: prompt.action,
                summary: prompt.summary,
                details: prompt.details,
            },
        )
        .await;
        match tokio::time::timeout(PERMISSION_TIMEOUT, decision_receiver).await {
            Ok(Ok(decision)) if decision.allow => Ok(PermissionOutcome::Allowed),
            Ok(Ok(decision)) => Ok(PermissionOutcome::Denied(decision.reason)),
            Ok(Err(_)) => Ok(PermissionOutcome::Interrupted),
            Err(_) => {
                // Drop the stale waiter so a late decision cannot apply to this turn.
                if let Ok(mut sessions) = self.lock()
                    && let Some(state) = sessions.get_mut(session_id)
                {
                    let _ = state.pending_permission.take();
                }
                Ok(PermissionOutcome::TimedOut)
            }
        }
    }

    async fn replay_step(
        &self,
        session_id: &str,
        turn_id: &str,
        sender: &mpsc::Sender<ProviderEvent>,
        step: &ReplayStep,
    ) -> ProviderResult<bool> {
        match step {
            ReplayStep::TextDelta(text) => {
                send_event(
                    sender,
                    ProviderEvent::TextDelta {
                        turn_id: turn_id.to_string(),
                        text: text.clone(),
                    },
                )
                .await;
            }
            ReplayStep::ThinkingDelta(text) => {
                send_event(
                    sender,
                    ProviderEvent::ThinkingDelta {
                        turn_id: turn_id.to_string(),
                        text: text.clone(),
                    },
                )
                .await;
            }
            ReplayStep::ToolCallStarted {
                call_id,
                tool_name,
                arguments,
            } => {
                send_event(
                    sender,
                    ProviderEvent::ToolCallStarted {
                        turn_id: turn_id.to_string(),
                        call_id: call_id.clone(),
                        tool_name: tool_name.clone(),
                        arguments: arguments.clone(),
                    },
                )
                .await;
            }
            ReplayStep::ToolCallCompleted {
                call_id,
                success,
                output,
            } => {
                send_event(
                    sender,
                    ProviderEvent::ToolCallCompleted {
                        turn_id: turn_id.to_string(),
                        call_id: call_id.clone(),
                        success: *success,
                        output: output.clone(),
                    },
                )
                .await;
            }
            ReplayStep::PermissionRequested {
                request_id,
                action,
                summary,
                details,
            } => {
                let prompt = PermissionPrompt {
                    request_id: request_id.clone(),
                    action: action.clone(),
                    summary: summary.clone(),
                    details: details.clone(),
                };
                let outcome = self
                    .arbiter_permission(session_id, turn_id, sender, prompt)
                    .await?;
                match outcome {
                    PermissionOutcome::Allowed => {}
                    PermissionOutcome::Denied(reason) => {
                        let message = match reason {
                            Some(reason) => format!("permission denied for {action}: {reason}"),
                            None => format!("permission denied for {action}"),
                        };
                        send_event(
                            sender,
                            ProviderEvent::TurnFailed {
                                turn_id: turn_id.to_string(),
                                message,
                                recoverable: true,
                            },
                        )
                        .await;
                        return Ok(false);
                    }
                    PermissionOutcome::Interrupted => return Ok(false),
                    PermissionOutcome::TimedOut => {
                        send_event(
                            sender,
                            ProviderEvent::TurnFailed {
                                turn_id: turn_id.to_string(),
                                message: format!("permission request {request_id} timed out"),
                                recoverable: true,
                            },
                        )
                        .await;
                        return Ok(false);
                    }
                }
            }
            ReplayStep::TurnCompleted { stop_reason } => {
                send_event(
                    sender,
                    ProviderEvent::TurnCompleted {
                        turn_id: turn_id.to_string(),
                        stop_reason: stop_reason.clone(),
                        usage: None,
                    },
                )
                .await;
                return Ok(false);
            }
            ReplayStep::TurnFailed {
                message,
                recoverable,
            } => {
                send_event(
                    sender,
                    ProviderEvent::TurnFailed {
                        turn_id: turn_id.to_string(),
                        message: message.clone(),
                        recoverable: *recoverable,
                    },
                )
                .await;
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[async_trait]
impl ProviderAdapter for ReplayProviderAdapter {
    fn provider_instance_id(&self) -> &str {
        &self.provider_instance_id
    }

    fn driver_kind(&self) -> ProviderDriverKind {
        ProviderDriverKind::Replay
    }

    async fn probe(&self) -> ProviderResult<ProviderDescriptor> {
        Ok(ProviderDescriptor {
            provider_instance_id: self.provider_instance_id.clone(),
            driver_kind: ProviderDriverKind::Replay,
            display_name: "Replay (offline)".to_string(),
            available: true,
            executable_path: None,
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
            capabilities: ProviderCapabilities {
                streaming: true,
                tool_calls: true,
                mcp_stdio_bridge: false,
                session_resume: false,
                session_list: true,
                slash_commands: false,
                permission_arbitration: true,
                images: false,
                supports_acp_v2: false,
            },
            runtime_modes: vec![
                RuntimeMode::ApprovalRequired,
                RuntimeMode::AutoAcceptEdits,
                RuntimeMode::Auto,
                RuntimeMode::FullAccess,
            ],
            models: vec![ProviderModelInfo {
                id: REPLAY_MODEL_ID.to_string(),
                label: Some("Replay Echo".to_string()),
                options: vec![ModelOptionSpec {
                    id: "scenario".to_string(),
                    values: self.scenario_names(),
                    default: Some("echo".to_string()),
                }],
                supports_images: false,
                supports_streaming: true,
                context_window: Some(1_000_000),
                ..ProviderModelInfo::default()
            }],
            constraints: vec![
                "deterministic offline replay; never contacts a network provider".to_string(),
            ],
        })
    }

    async fn start_session(
        &self,
        request: SessionStartRequest,
        events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<ProviderSessionHandle> {
        let scenario = self.scenario_for(request.options.get("scenario").map(String::as_str))?;
        let handle = ProviderSessionHandle {
            session_id: request.session_id.clone(),
            provider_instance_id: self.provider_instance_id.clone(),
            external_session_id: Some(format!("replay:{}", request.session_id)),
            active_model: request
                .model
                .clone()
                .or_else(|| Some(REPLAY_MODEL_ID.to_string())),
        };
        let sender = events.clone();
        let _ = self.lock()?.insert(
            request.session_id.clone(),
            ReplaySessionState {
                handle: handle.clone(),
                events,
                scenario,
                interrupted: false,
                pending_permission: None,
            },
        );
        send_event(
            &sender,
            ProviderEvent::SessionStarted {
                session_id: request.session_id,
                external_session_id: handle.external_session_id.clone(),
                protocol_version: None,
            },
        )
        .await;
        Ok(handle)
    }

    async fn run_turn(
        &self,
        request: TurnRequest,
        events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<()> {
        let (scenario, sender) = {
            let mut sessions = self.lock()?;
            let state = sessions
                .get_mut(&request.session_id)
                .ok_or_else(|| ProviderError::SessionNotFound(request.session_id.clone()))?;
            state.events = events;
            state.interrupted = false;
            (state.scenario.clone(), state.events.clone())
        };
        let turn_id = request.turn_id.clone();
        send_event(
            &sender,
            ProviderEvent::TurnStarted {
                turn_id: turn_id.clone(),
                model: request
                    .model
                    .clone()
                    .or_else(|| Some(REPLAY_MODEL_ID.to_string())),
            },
        )
        .await;
        if scenario.echoes_prompt() {
            for chunk in echo_chunks(&request.prompt) {
                if self.take_interrupt(&request.session_id)? {
                    return Ok(());
                }
                send_event(
                    &sender,
                    ProviderEvent::TextDelta {
                        turn_id: turn_id.clone(),
                        text: chunk,
                    },
                )
                .await;
            }
        }
        let mut ran_to_terminal = false;
        for step in scenario.steps() {
            if self.take_interrupt(&request.session_id)? {
                return Ok(());
            }
            if !self
                .replay_step(&request.session_id, &turn_id, &sender, step)
                .await?
            {
                ran_to_terminal = true;
                break;
            }
        }
        if !ran_to_terminal {
            send_event(
                &sender,
                ProviderEvent::TurnCompleted {
                    turn_id: turn_id.clone(),
                    stop_reason: Some("end_turn".to_string()),
                    usage: Some(echo_usage(&request.prompt)),
                },
            )
            .await;
        }
        Ok(())
    }

    async fn respond_permission(
        &self,
        session_id: &str,
        decision: PermissionDecision,
    ) -> ProviderResult<()> {
        let sender = {
            let mut sessions = self.lock()?;
            let state = sessions
                .get_mut(session_id)
                .ok_or_else(|| ProviderError::SessionNotFound(session_id.to_string()))?;
            match state.pending_permission.as_ref() {
                Some((request_id, _)) if request_id == &decision.request_id => {}
                Some((request_id, _)) => {
                    return Err(ProviderError::InvalidRequest(format!(
                        "permission request {} is not pending; {request_id} is",
                        decision.request_id
                    )));
                }
                None => {
                    return Err(ProviderError::InvalidRequest(format!(
                        "no pending permission request {}",
                        decision.request_id
                    )));
                }
            }
            match state.pending_permission.take() {
                Some((_, sender)) => sender,
                None => {
                    return Err(ProviderError::InvalidRequest(format!(
                        "no pending permission request {}",
                        decision.request_id
                    )));
                }
            }
        };
        sender.send(decision).map_err(|_| ProviderError::Cancelled)
    }

    async fn interrupt_turn(&self, session_id: &str, turn_id: &str) -> ProviderResult<()> {
        let sender = {
            let mut sessions = self.lock()?;
            let state = sessions
                .get_mut(session_id)
                .ok_or_else(|| ProviderError::SessionNotFound(session_id.to_string()))?;
            state.interrupted = true;
            // Dropping the pending decision makes a blocked turn stop immediately.
            let _ = state.pending_permission.take();
            state.events.clone()
        };
        send_event(
            &sender,
            ProviderEvent::TurnInterrupted {
                turn_id: turn_id.to_string(),
            },
        )
        .await;
        Ok(())
    }

    async fn close_session(&self, session_id: &str) -> ProviderResult<()> {
        let state = { self.lock()?.remove(session_id) };
        let Some(state) = state else {
            return Ok(());
        };
        send_event(
            &state.events,
            ProviderEvent::SessionClosed {
                session_id: session_id.to_string(),
                reason: None,
            },
        )
        .await;
        Ok(())
    }

    async fn list_sessions(
        &self,
        _cwd: Option<&std::path::PathBuf>,
    ) -> ProviderResult<Vec<ExternalSessionSummary>> {
        let sessions = self.lock()?;
        let summaries = sessions
            .values()
            .map(|state| ExternalSessionSummary {
                external_session_id: state
                    .handle
                    .external_session_id
                    .clone()
                    .unwrap_or_else(|| state.handle.session_id.clone()),
                title: Some(state.handle.session_id.clone()),
                cwd: None,
                updated_at: None,
            })
            .collect();
        Ok(summaries)
    }
}

async fn send_event(sender: &mpsc::Sender<ProviderEvent>, event: ProviderEvent) {
    if let Err(error) = sender.send(event).await {
        tracing::debug!(
            target: "rom_providers::replay",
            "provider event receiver dropped: {error}"
        );
    }
}

/// Splits a prompt into fixed-size chunks on character boundaries.
fn echo_chunks(prompt: &str) -> Vec<String> {
    let characters = prompt.chars().collect::<Vec<char>>();
    characters
        .chunks(ECHO_CHUNK_CHARS)
        .map(|chunk| chunk.iter().collect())
        .collect()
}

/// Deterministic usage numbers derived only from the prompt itself.
fn echo_usage(prompt: &str) -> TokenUsage {
    let prompt_chars = prompt.chars().count() as u64;
    TokenUsage {
        input_tokens: prompt_chars,
        output_tokens: prompt_chars,
        ..TokenUsage::default()
    }
}
