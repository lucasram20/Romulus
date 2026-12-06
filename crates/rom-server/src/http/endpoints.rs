//! Remaining `EnvironmentHttpApi` endpoint groups (`metadata`, `orchestration`, `projects`,
//! `pullRequests`, `peerLink`, `connect`, `voice`, `webhooks`) plus read-only peer link thread
//! relay routes (`/api/links/thread/{stream,history,item}`).

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path as FsPath;
use std::str::FromStr;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ORIGIN};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{TimeDelta, Utc};
use rom_orchestrator::{CommandEnvelope, OrchestrationActor, OrchestrationCommand};
use rom_protocol::http::EnvironmentRequestInvalidReason;
use rom_protocol::scopes::mcp_client_scopes;
use rom_protocol::{
    AuthEnvironmentScope, AuthMcpClientAccess, ORCHESTRATION_PROTOCOL_HEADER,
    ORCHESTRATION_PROTOCOL_VERSION, validate_protocol_header,
};
use rom_runtime::auth::{
    DEFAULT_PAIRING_TTL_SECONDS, ScopeSet, encode_scopes, iso8601, public_session_id,
    value_requires_providers_manage,
};
use rom_runtime::keyring::SecretValue;
use rom_runtime::peer::relay::LINK_EXPIRES_AT_HEADER;
use rom_runtime::peer::{
    FencedOperation, LINK_ORIGIN_HEADER, LinkOrigin, PEER_LINK_THREAD_HISTORY_ROUTE,
    PEER_LINK_THREAD_ITEM_ROUTE, PEER_LINK_THREAD_STREAM_ROUTE, enforce_link_origin_fence,
};
use rom_runtime::scheduler::{
    DEFAULT_WEBHOOK_REPLAY_TTL_SECONDS, WebhookDeliveryInput, WebhookIngestOutcome,
    verify_webhook_signature,
};
use rom_runtime::speech::{
    CustomWordReplacement, SpeechModelDescriptor, SpeechPlatformCapabilities,
    SpeechPostProcessConfig, SpeechPostProcessor,
};
use rom_runtime::workflows::{WORKFLOW_HOOK_PREFIX, derive_webhook_hook_id};
use rom_storage::stores::{auth as auth_store, events, projections};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::http::{HttpError, HttpResult, auth, header_by_name, set_no_store_headers};
use crate::state::ServerState;

const BOUNDED_SNAPSHOT_MAX_ITEMS: usize = 200;
const HISTORY_PAGE_SIZE: usize = 50;
const MAX_VOICE_AUDIO_BYTES: usize = 25 * 1024 * 1024;
const MAX_WEBHOOK_BODY_BYTES: usize = 1024 * 1024;

const PREF_CONNECT_LINKED: &str = "connect.linked";
const PREF_CONNECT_CLOUD_USER_ID: &str = "connect.cloudUserId";
const PREF_CONNECT_RELAY_URL: &str = "connect.relayUrl";
const PREF_CONNECT_RELAY_ISSUER: &str = "connect.relayIssuer";
const PREF_CONNECT_PUBLISH_ACTIVITY: &str = "connect.publishAgentActivity";
const PREF_CONNECT_HOLD_WEBHOOKS: &str = "connect.holdWebhooksWhileOffline";
const PREF_CONNECT_LIVE_ACTIVITY: &str = "connect.liveActivitiesEnabled";
const PREF_VOICE_SELECTED_MODEL: &str = "voice.selectedModelId";
const PREF_VOICE_ACCELERATION: &str = "voice.acceleration";
const PREF_VOICE_UNLOAD_TIMEOUT: &str = "voice.modelUnloadTimeout";
const PREF_VOICE_MODEL_LOADED: &str = "voice.modelLoaded";

/// Builds the router for `metadata`, `orchestration`, `projects`, `pullRequests`, `peerLink`,
/// `/api/links/thread/*`, `connect`, `voice`, and `webhooks`.
pub fn endpoints_router() -> Router<ServerState> {
    Router::new()
        // Metadata (1)
        .route(
            "/.well-known/t3/environment",
            get(metadata_descriptor_handler),
        )
        // Orchestration (5)
        .route(
            "/api/orchestration/shell",
            get(orchestration_shell_snapshot_handler),
        )
        .route(
            "/api/orchestration/threads/{threadId}",
            get(orchestration_thread_snapshot_handler),
        )
        .route(
            "/api/orchestration/threads/{threadId}/bounded",
            get(orchestration_thread_bounded_snapshot_handler),
        )
        .route(
            "/api/orchestration/threads/{threadId}/history",
            get(orchestration_thread_history_page_handler),
        )
        .route(
            "/api/orchestration/threads/{threadId}/transcript",
            get(orchestration_thread_transcript_handler),
        )
        // Projects (2)
        .route("/api/projects", get(projects_snapshot_handler))
        .route("/api/projects/mutate", post(projects_mutate_handler))
        // Pull Requests (1)
        .route("/api/pull-requests/diff", post(pull_requests_diff_handler))
        // Peer Link (1 catalog + 3 read-only thread relay routes)
        .route(
            "/api/peer-link/client-pairing",
            post(peer_link_client_pairing_handler),
        )
        .route(
            PEER_LINK_THREAD_STREAM_ROUTE,
            get(peer_link_thread_stream_handler),
        )
        .route(
            PEER_LINK_THREAD_HISTORY_ROUTE,
            get(peer_link_thread_history_handler),
        )
        .route(
            PEER_LINK_THREAD_ITEM_ROUTE,
            get(peer_link_thread_item_handler),
        )
        // Connect (9)
        .route(
            "/api/connect/reachability",
            post(connect_check_reachability_handler),
        )
        .route("/api/t3-connect/health", post(connect_health_handler))
        .route("/api/connect/link-proof", post(connect_link_proof_handler))
        .route("/api/connect/link-state", get(connect_link_state_handler))
        .route(
            "/api/connect/live-activity-preference",
            post(connect_live_activity_preference_handler),
        )
        .route(
            "/api/connect/preferences",
            post(connect_preferences_handler),
        )
        .route(
            "/api/connect/relay-config",
            post(connect_relay_config_handler),
        )
        .route(
            "/api/t3-connect/mint-credential",
            post(connect_t3_mint_credential_handler),
        )
        .route("/api/connect/unlink", post(connect_unlink_handler))
        // Voice (17)
        .route(
            "/api/voice/models/cancel",
            post(voice_cancel_model_download_handler),
        )
        .route("/api/voice/cloud/keys", get(voice_cloud_keys_handler))
        .route(
            "/api/voice/cloud/openrouter/models",
            get(voice_cloud_models_handler),
        )
        .route(
            "/api/voice/models/download",
            post(voice_download_model_handler),
        )
        .route("/api/voice/models/link", post(voice_link_models_handler))
        .route("/api/voice/models", get(voice_models_handler))
        .route("/api/voice/post-process", post(voice_post_process_handler))
        .route(
            "/api/voice/models/prepare",
            post(voice_prepare_model_handler),
        )
        .route("/api/voice/models/remove", post(voice_remove_model_handler))
        .route("/api/voice/models/select", post(voice_select_model_handler))
        .route(
            "/api/voice/cloud/{provider}/key",
            post(voice_set_cloud_key_handler),
        )
        .route("/api/voice/status", get(voice_status_handler))
        .route("/api/voice/transcribe", post(voice_transcribe_handler))
        .route(
            "/api/voice/cloud/{provider}/transcribe",
            post(voice_transcribe_cloud_handler),
        )
        .route("/api/voice/models/unload", post(voice_unload_model_handler))
        .route(
            "/api/voice/acceleration",
            post(voice_update_acceleration_handler),
        )
        .route(
            "/api/voice/model-unload-timeout",
            post(voice_update_unload_timeout_handler),
        )
        // Webhooks (4: GET, POST, PUT, PATCH)
        .route(
            "/api/hooks/{hookId}/{token}",
            get(webhook_ingress_handler)
                .post(webhook_ingress_handler)
                .put(webhook_ingress_handler)
                .patch(webhook_ingress_handler),
        )
}

// -----------------------------------------------------------------------------
// Metadata (`/.well-known/t3/environment`)
// -----------------------------------------------------------------------------

pub(crate) fn build_environment_descriptor(services: &crate::state::ServerServices) -> Value {
    let platform_os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "windows",
        _ => "unknown",
    };
    let platform_arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        _ => "other",
    };
    let machine_kind = match services.config.mode {
        rom_runtime::auth::ServerMode::Desktop => "desktop",
        _ => "server",
    };
    let speech_caps = SpeechPlatformCapabilities::detect();

    json!({
        "environmentId": services.identity.environment_id(),
        "label": "Romulus",
        "platform": {
            "os": platform_os,
            "arch": platform_arch,
            "machine": machine_kind,
        },
        "serverVersion": env!("CARGO_PKG_VERSION"),
        "orchestrationProtocolVersion": ORCHESTRATION_PROTOCOL_VERSION,
        "databaseMigration": rom_storage::MIGRATION_HEAD,
        "capabilities": {
            "repositoryIdentity": true,
            "connectionProbe": true,
            "accessTokenRenewal": true,
            "attachmentUploads": true,
            "questionAttachments": true,
            "fileAttachments": {
                "maxUploadBytes": services.config.max_attachment_bytes,
            },
            "pullRequests": true,
            "issues": true,
            "vcsBranchStatus": true,
            "inlineMessageContext": true,
            "threadSettlement": true,
            "threadAutoSettlement": true,
            "storageCleanup": true,
            "databaseStorage": true,
            "threadSnooze": true,
            "threadForceStop": true,
            "hostPressure": true,
            "environmentThemes": true,
            "threadPinning": true,
            "threadVisitedTracking": true,
            "threadStop": true,
            "projectOrganization": true,
            "ignoredFileListing": true,
            "environmentIcon": true,
            "desktopAppUpdate": true,
            "peerLinks": true,
            "mcpModeLimitHeader": true,
            "linkFence": true,
            "linkThreadStream": true,
            "linkClientPairing": true,
            "linkPairingForLink": true,
            "mcpApprovalCodes": true,
            "peerLinkPairingCodes": true,
            "oneTimeSchedules": true,
            "freshContext": true,
            "scheduledTaskThreadModes": true,
            "voiceTranscription": speech_caps.platform_supported,
            "cloudVoiceTranscription": false,
        },
    })
}

async fn metadata_descriptor_handler(State(state): State<ServerState>) -> Json<Value> {
    Json(build_environment_descriptor(state.services()))
}

// -----------------------------------------------------------------------------
// Orchestration (`/api/orchestration/*`)
// -----------------------------------------------------------------------------

fn check_orchestration_protocol(headers: &HeaderMap) -> HttpResult<()> {
    validate_protocol_header(header_by_name(headers, ORCHESTRATION_PROTOCOL_HEADER))?;
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShellSnapshotQuery {
    #[serde(default)]
    resume_from: Option<String>,
}

async fn orchestration_shell_snapshot_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<ShellSnapshotQuery>,
) -> HttpResult<Json<Value>> {
    check_orchestration_protocol(&headers)?;
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;

    let latest_seq = state.services().storage.read(events::latest_sequence)?;

    if let Some(raw_resume) = query.resume_from.as_deref()
        && let Ok(resume_seq) = raw_resume.trim().parse::<i64>()
        && resume_seq >= 0
        && resume_seq <= latest_seq
    {
        return Ok(Json(json!({
            "resumable": true,
        })));
    }

    let snapshot = crate::ws::orchestration::build_shell_snapshot(state.services(), false)?;
    Ok(Json(snapshot))
}

async fn orchestration_thread_snapshot_handler(
    State(state): State<ServerState>,
    Path(thread_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    check_orchestration_protocol(&headers)?;
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;

    let (latest_seq, projection) = crate::ws::orchestration::build_thread_projection_with_sequence(
        state.services(),
        &thread_id,
    )
    .map_err(|error| match error {
        crate::error::ServerError::NotFound(_) => HttpError::not_found_thread(),
        other => HttpError::from(other),
    })?;
    Ok(Json(json!({
        "snapshotSequence": latest_seq,
        "projection": projection,
    })))
}

async fn orchestration_thread_bounded_snapshot_handler(
    State(state): State<ServerState>,
    Path(thread_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    check_orchestration_protocol(&headers)?;
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;

    let (latest_seq, mut projection) =
        crate::ws::orchestration::build_thread_projection_with_sequence(
            state.services(),
            &thread_id,
        )
        .map_err(|error| match error {
            crate::error::ServerError::NotFound(_) => HttpError::not_found_thread(),
            other => HttpError::from(other),
        })?;

    let latest_local_turn_ordinal = projection
        .get("runs")
        .and_then(Value::as_array)
        .and_then(|runs| runs.last())
        .and_then(|run| run.get("ordinal"))
        .and_then(Value::as_u64);

    let mut history_cursor: Option<String> = None;
    let mut has_more_history = false;
    if let Some(items) = projection
        .get_mut("visibleTurnItems")
        .and_then(Value::as_array_mut)
        && items.len() > BOUNDED_SNAPSHOT_MAX_ITEMS
    {
        let start = items.len() - BOUNDED_SNAPSHOT_MAX_ITEMS;
        let drained: Vec<Value> = items.drain(start..).collect();
        history_cursor = drained
            .first()
            .and_then(|entry| entry.get("position"))
            .and_then(Value::as_u64)
            .map(|pos| pos.to_string());
        *items = drained;
        has_more_history = true;
    }

    Ok(Json(json!({
        "snapshotSequence": latest_seq,
        "projection": projection,
        "historyCursor": history_cursor,
        "hasMoreHistory": has_more_history,
        "latestLocalTurnOrdinal": latest_local_turn_ordinal,
    })))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadHistoryQuery {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    detach: Option<String>,
}

async fn orchestration_thread_history_page_handler(
    State(state): State<ServerState>,
    Path(thread_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<ThreadHistoryQuery>,
) -> HttpResult<Json<Value>> {
    check_orchestration_protocol(&headers)?;
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;

    let raw_cursor = query
        .cursor
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidHistoryCursor,
                "a non-empty history cursor is required",
            )
        })?;
    let cursor: i64 = raw_cursor.parse().map_err(|_| {
        HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidHistoryCursor,
            format!("invalid history cursor `{raw_cursor}`"),
        )
    })?;

    let (latest_seq, projection) = crate::ws::orchestration::build_thread_projection_with_sequence(
        state.services(),
        &thread_id,
    )
    .map_err(|error| match error {
        crate::error::ServerError::NotFound(_) => HttpError::not_found_thread(),
        other => HttpError::from(other),
    })?;
    let all_items = projection
        .get("visibleTurnItems")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let earlier: Vec<Value> = all_items
        .into_iter()
        .filter(|entry| {
            entry
                .get("position")
                .and_then(Value::as_i64)
                .is_some_and(|position| position < cursor)
        })
        .collect();
    let has_more = earlier.len() > HISTORY_PAGE_SIZE;
    let page = if has_more {
        earlier
            .get(earlier.len() - HISTORY_PAGE_SIZE..)
            .unwrap_or_default()
            .to_vec()
    } else {
        earlier
    };
    let next_cursor = if has_more {
        page.first()
            .and_then(|entry| entry.get("position"))
            .and_then(Value::as_i64)
            .map(|position| position.to_string())
    } else {
        None
    };

    let mut body = json!({
        "snapshotSequence": latest_seq,
        "items": page,
        "nextCursor": next_cursor,
        "hasMoreHistory": has_more,
    });
    if query.detach.is_some()
        && let Some(obj) = body.as_object_mut()
    {
        obj.insert("detached".to_owned(), Value::Bool(true));
    }
    Ok(Json(body))
}

async fn orchestration_thread_transcript_handler(
    State(state): State<ServerState>,
    Path(thread_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    check_orchestration_protocol(&headers)?;
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;

    let (_latest_seq, projection) =
        crate::ws::orchestration::build_thread_projection_with_sequence(
            state.services(),
            &thread_id,
        )
        .map_err(|error| match error {
            crate::error::ServerError::NotFound(_) => HttpError::not_found_thread(),
            other => HttpError::from(other),
        })?;
    let title = projection
        .get("thread")
        .and_then(|thread| thread.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let updated_at = projection
        .get("updatedAt")
        .and_then(Value::as_str)
        .map_or_else(|| iso8601(Utc::now()), str::to_owned);
    let items = projection
        .get("visibleTurnItems")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    Ok(Json(json!({
        "threadId": thread_id,
        "title": title,
        "updatedAt": updated_at,
        "items": items,
    })))
}

type ThreadDetailTuple = (Value, Vec<Value>, Vec<Value>, Vec<Value>, i64);

fn load_thread_detail(state: &ServerState, thread_id: &str) -> HttpResult<ThreadDetailTuple> {
    let tid = thread_id.to_owned();
    let result = state.services().storage.read(|conn| {
        let v2 = projections::get_v2_thread(conn, &tid)?;
        let v1 = if v2.is_none() {
            projections::get_thread(conn, &tid)?
        } else {
            None
        };
        let thread_json = match (v2, v1) {
            (Some(t), _) => Some(v2_thread_to_json(&t)),
            (None, Some(t)) => Some(v1_thread_to_json(&t)),
            (None, None) => None,
        };
        let Some(thread_json) = thread_json else {
            return Ok(None);
        };
        let turns = projections::list_turns(conn, &tid)?;
        let items = projections::list_turn_items(conn, &tid)?;
        let checkpoints = projections::list_checkpoints(conn, &tid)?;
        let latest_seq = events::latest_sequence(conn)?;
        Ok(Some((thread_json, turns, items, checkpoints, latest_seq)))
    })?;

    let Some((thread_json, turns, items, checkpoints, latest_seq)) = result else {
        return Err(HttpError::not_found_thread());
    };

    let turn_values = turns.iter().map(turn_to_json).collect();
    let item_values = items.iter().map(turn_item_to_json).collect();
    let checkpoint_values = checkpoints
        .into_iter()
        .map(|cp| {
            let payload: Value =
                serde_json::from_str(&cp.payload_json).unwrap_or_else(|_| json!({}));
            json!({
                "id": cp.checkpoint_id,
                "threadId": cp.thread_id,
                "scopeId": cp.scope_id,
                "runId": cp.run_id,
                "nodeId": cp.node_id,
                "ordinalWithinScope": cp.ordinal_within_scope,
                "status": cp.status,
                "capturedAt": cp.captured_at,
                "payload": payload,
            })
        })
        .collect();

    Ok((
        thread_json,
        turn_values,
        item_values,
        checkpoint_values,
        latest_seq,
    ))
}

fn v2_thread_to_json(thread: &projections::V2Thread) -> Value {
    let payload: Value = serde_json::from_str(&thread.payload_json).unwrap_or_else(|_| json!({}));
    let status = payload
        .get("status")
        .or_else(|| payload.get("activity"))
        .and_then(Value::as_str)
        .unwrap_or("idle");
    let item_count = payload
        .get("itemCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    json!({
        "id": thread.thread_id,
        "projectId": thread.project_id,
        "title": thread.title,
        "status": status,
        "itemCount": item_count,
        "pinnedAt": payload.get("pinnedAt").cloned().unwrap_or(Value::Null),
        "settledAt": payload.get("settledAt").cloned().unwrap_or(Value::Null),
        "snoozedUntil": payload.get("snoozedUntil").cloned().unwrap_or(Value::Null),
        "worktreePath": payload.get("worktreePath").cloned().unwrap_or(Value::Null),
        "model": payload.get("model").cloned().unwrap_or(Value::Null),
        "contextUsage": payload.get("contextUsage").cloned().unwrap_or(Value::Null),
        "lastTurnTiming": payload.get("lastTurnTiming").cloned().unwrap_or(Value::Null),
        "defaultProvider": thread.default_provider,
        "providerInstanceId": thread.provider_instance_id,
        "runtimeMode": thread.runtime_mode,
        "interactionMode": thread.interaction_mode,
        "activeProviderThreadId": thread.active_provider_thread_id,
        "createdAt": thread.created_at,
        "updatedAt": thread.updated_at,
        "archivedAt": thread.archived_at,
        "deletedAt": thread.deleted_at,
        "payload": payload,
    })
}

fn v1_thread_to_json(thread: &projections::Thread) -> Value {
    json!({
        "id": thread.thread_id,
        "projectId": thread.project_id,
        "title": thread.title,
        "branch": thread.branch,
        "worktreePath": thread.worktree_path,
        "runtimeMode": thread.runtime_mode,
        "interactionMode": thread.interaction_mode,
        "createdAt": thread.created_at,
        "updatedAt": thread.updated_at,
        "archivedAt": thread.archived_at,
        "deletedAt": thread.deleted_at,
        "settledAt": thread.settled_at,
        "pinnedAt": thread.pinned_at,
        "snoozedUntil": thread.snoozed_until,
    })
}

fn turn_to_json(turn: &projections::Turn) -> Value {
    let payload: Value = serde_json::from_str(&turn.payload_json).unwrap_or_else(|_| json!({}));
    json!({
        "id": turn.run_id,
        "threadId": turn.thread_id,
        "ordinal": turn.ordinal,
        "provider": turn.provider,
        "providerThreadId": turn.provider_thread_id,
        "providerInstanceId": turn.provider_instance_id,
        "status": turn.status,
        "requestedAt": turn.requested_at,
        "completedAt": turn.completed_at,
        "payload": payload,
    })
}

fn turn_item_to_json(item: &projections::TurnItem) -> Value {
    let payload: Value = serde_json::from_str(&item.payload_json).unwrap_or_else(|_| json!({}));
    json!({
        "id": item.turn_item_id,
        "threadId": item.thread_id,
        "runId": item.run_id,
        "nodeId": item.node_id,
        "providerThreadId": item.provider_thread_id,
        "providerTurnId": item.provider_turn_id,
        "parentItemId": item.parent_item_id,
        "ordinal": item.ordinal,
        "type": item.item_type,
        "status": item.status,
        "updatedAt": item.updated_at,
        "inlineWorkOutput": item.inline_work_output,
        "payload": payload,
    })
}

// -----------------------------------------------------------------------------
// Projects (`/api/projects`, `/api/projects/mutate`)
// -----------------------------------------------------------------------------

fn project_to_json(project: &projections::Project) -> Value {
    crate::ws::orchestration::project_to_json(project)
}

async fn projects_snapshot_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;

    let projects = state.services().storage.read(projections::list_projects)?;
    let visible: Vec<Value> = projects
        .iter()
        .filter(|project| project.deleted_at.is_none())
        .map(project_to_json)
        .collect();

    Ok(Json(json!({
        "projects": visible,
        "updatedAt": iso8601(Utc::now()),
    })))
}

async fn projects_mutate_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<Value>,
) -> HttpResult<Json<Value>> {
    let mut required = vec![AuthEnvironmentScope::OrchestrationOperate];
    if payload
        .get("scripts")
        .is_some_and(|scripts| !scripts.is_null())
    {
        required.push(AuthEnvironmentScope::SettingsWrite);
    }
    if value_requires_providers_manage(&payload) {
        required.push(AuthEnvironmentScope::ProvidersManage);
    }
    let _session = auth::authenticate_environment(&state, "POST", &uri, &headers, &required)?;

    let mutation_type = payload.get("type").and_then(Value::as_str).ok_or_else(|| {
        HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            "project mutation requires `type`",
        )
    })?;
    let command_id = payload
        .get("commandId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map_or_else(|| Uuid::new_v4().to_string(), str::to_owned);
    let project_id = payload
        .get("projectId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                "project mutation requires `projectId`",
            )
        })?
        .to_owned();

    let services = state.services();
    let now = Utc::now();

    match mutation_type {
        "project.create" => {
            let title = payload
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    HttpError::invalid_request(
                        EnvironmentRequestInvalidReason::InvalidCommand,
                        "project.create requires `title`",
                    )
                })?
                .to_owned();
            let workspace_root = payload
                .get("workspaceRoot")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    HttpError::invalid_request(
                        EnvironmentRequestInvalidReason::InvalidCommand,
                        "project.create requires `workspaceRoot`",
                    )
                })?
                .to_owned();

            let envelope = CommandEnvelope::from_client(
                command_id,
                OrchestrationActor::User,
                now,
                OrchestrationCommand::ProjectCreate {
                    project_id: project_id.clone(),
                    title,
                    workspace_root,
                },
            );
            services.orchestrator.dispatch(&envelope)?;
            apply_extra_project_fields(&state, &project_id, &payload, now)?;
        }
        "project.update" => {
            let title = payload
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let default_thread_env_mode = payload
                .get("defaultThreadEnvMode")
                .and_then(Value::as_str)
                .map(str::to_owned);

            if title.is_some() || default_thread_env_mode.is_some() {
                let envelope = CommandEnvelope::from_client(
                    command_id.clone(),
                    OrchestrationActor::User,
                    now,
                    OrchestrationCommand::ProjectUpdate {
                        project_id: project_id.clone(),
                        title,
                        default_thread_env_mode,
                    },
                );
                services.orchestrator.dispatch(&envelope)?;
            }
            if let Some(archived) = payload.get("archived").and_then(Value::as_bool) {
                let envelope = CommandEnvelope::from_client(
                    format!("{command_id}:archive"),
                    OrchestrationActor::User,
                    now,
                    OrchestrationCommand::ProjectArchive {
                        project_id: project_id.clone(),
                        archived,
                    },
                );
                services.orchestrator.dispatch(&envelope)?;
            }
            if let Some(pinned) = payload.get("pinned").and_then(Value::as_bool) {
                let envelope = CommandEnvelope::from_client(
                    format!("{command_id}:pin"),
                    OrchestrationActor::User,
                    now,
                    OrchestrationCommand::ProjectPin {
                        project_id: project_id.clone(),
                        pinned,
                    },
                );
                services.orchestrator.dispatch(&envelope)?;
            }
            apply_extra_project_fields(&state, &project_id, &payload, now)?;
        }
        "project.delete" => {
            let deleted_at = iso8601(now);
            let changed = services
                .storage
                .write(|conn| projections::soft_delete_project(conn, &project_id, &deleted_at))?;
            if !changed {
                return Err(HttpError::not_found(format!(
                    "project `{project_id}` not found"
                )));
            }
        }
        other => {
            return Err(HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                format!("unsupported project mutation `{other}`"),
            ));
        }
    }

    let updated = services
        .storage
        .read(|conn| projections::get_project(conn, &project_id))?
        .ok_or_else(|| HttpError::not_found(format!("project `{project_id}` not found")))?;

    Ok(Json(project_to_json(&updated)))
}

fn apply_extra_project_fields(
    state: &ServerState,
    project_id: &str,
    payload: &Value,
    now: chrono::DateTime<Utc>,
) -> HttpResult<()> {
    let services = state.services();
    let Some(mut row) = services
        .storage
        .read(|conn| projections::get_project(conn, project_id))?
    else {
        return Err(HttpError::not_found(format!(
            "project `{project_id}` not found"
        )));
    };

    let mut dirty = false;
    if let Some(scripts) = payload.get("scripts") {
        row.scripts_json = serde_json::to_string(scripts).unwrap_or_else(|_| "[]".to_owned());
        dirty = true;
    }
    if let Some(tracked) = payload.get("trackedFolders") {
        row.tracked_folders_json =
            serde_json::to_string(tracked).unwrap_or_else(|_| "[]".to_owned());
        dirty = true;
    }
    if let Some(model) = payload.get("defaultModelSelection") {
        row.default_model_selection_json = if model.is_null() {
            None
        } else {
            serde_json::to_string(model).ok()
        };
        dirty = true;
    }
    if let Some(auto_pull) = payload.get("autoPull").and_then(Value::as_bool) {
        row.auto_pull = auto_pull;
        dirty = true;
    }
    if let Some(favicon) = payload.get("faviconPath") {
        row.favicon_path = favicon.as_str().map(str::to_owned);
        dirty = true;
    }
    if let Some(icon) = payload.get("projectIcon") {
        row.project_icon_json = if icon.is_null() {
            None
        } else {
            serde_json::to_string(icon).ok()
        };
        dirty = true;
    }
    if dirty {
        row.updated_at = iso8601(now);
        services
            .storage
            .write(|conn| projections::upsert_project(conn, &row))?;
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// Pull Requests (`POST /api/pull-requests/diff`)
// -----------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequestDiffPayload {
    project_id: String,
    repository: String,
    number: u64,
}

async fn pull_requests_diff_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<PullRequestDiffPayload>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;

    if payload.project_id.trim().is_empty()
        || payload.repository.trim().is_empty()
        || payload.number == 0
    {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            "projectId, repository, and positive pull request number are required",
        ));
    }

    let project_exists = state
        .services()
        .storage
        .read(|conn| projections::get_project(conn, payload.project_id.trim()))?
        .is_some();
    if !project_exists {
        return Err(HttpError::not_found(format!(
            "project `{}` not found",
            payload.project_id
        )));
    }

    Ok(Json(json!({
        "patch": "",
        "truncated": false,
        "nextCursor": null,
        "withheldFilesReadable": false,
    })))
}

// -----------------------------------------------------------------------------
// Peer Link Client Pairing & Read-Only Thread Relay (`/api/links/thread/*`)
// -----------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeerLinkClientPairingPayload {
    #[serde(default)]
    scopes: Vec<String>,
    client_label: String,
    #[serde(default)]
    link: Option<PeerLinkAccessPayload>,
}

#[derive(Debug, Deserialize)]
struct PeerLinkAccessPayload {
    access: AuthMcpClientAccess,
}

async fn peer_link_client_pairing_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<PeerLinkClientPairingPayload>,
) -> HttpResult<Response> {
    if headers.contains_key(ORIGIN) {
        return Err(HttpError::forbidden(
            None,
            "browser cross-origin requests to /api/peer-link/client-pairing are not permitted",
        ));
    }

    let caller = auth::authenticate_peer_or_env(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;

    if caller.is_mcp_client {
        if !caller.is_peer_link || !caller.is_full_access() {
            return Err(HttpError::forbidden(
                None,
                "only a full-access peer link may mint a client pairing credential",
            ));
        }
    } else if !caller.holds(AuthEnvironmentScope::AccessWrite) {
        return Err(HttpError::scope_required(
            AuthEnvironmentScope::AccessWrite,
            "minting a peer client pairing credential requires `access:write`",
        ));
    }

    let requested: Vec<AuthEnvironmentScope> = if let Some(link_req) = payload.link {
        mcp_client_scopes(link_req.access)
    } else {
        let mut parsed = Vec::with_capacity(payload.scopes.len());
        for raw in &payload.scopes {
            let scope = AuthEnvironmentScope::from_str(raw.trim()).map_err(|_| {
                HttpError::invalid_request(
                    EnvironmentRequestInvalidReason::InvalidScope,
                    format!("unknown scope `{raw}`"),
                )
            })?;
            parsed.push(scope);
        }
        parsed
    };

    if requested.is_empty() {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidScope,
            "at least one pairing scope is required",
        ));
    }

    let mut granted = ScopeSet::new();
    for scope in requested {
        if !scope.is_grantable() {
            return Err(HttpError::forbidden(
                None,
                format!(
                    "scope `{}` cannot be granted via peer pairing",
                    scope.as_str()
                ),
            ));
        }
        if !caller.holds(scope) {
            return Err(HttpError::scope_required(
                scope,
                format!(
                    "caller does not hold requested pairing scope `{}`",
                    scope.as_str()
                ),
            ));
        }
        granted.insert(scope);
    }

    let now = Utc::now();
    let expires_at = now + TimeDelta::seconds(DEFAULT_PAIRING_TTL_SECONDS);
    let raw_credential = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let caller_id = if caller.is_mcp_client {
        caller.session_id.clone()
    } else {
        public_session_id(&caller.session_id)
    };
    let link = auth_store::PairingLink {
        id: format!("pairing-{}", Uuid::new_v4().simple()),
        credential: raw_credential.clone(),
        method: "peer-link".to_owned(),
        scopes: encode_scopes(&granted),
        subject: format!("{}:{caller_id}", caller.subject),
        label: Some(payload.client_label.trim().to_owned()),
        created_at: iso8601(now),
        expires_at: iso8601(expires_at),
        consumed_at: None,
        revoked_at: None,
        proof_key_thumbprint: None,
        requires_connect_approval: false,
        requested_client_json: None,
        connect_denied: false,
    };

    state
        .services()
        .storage
        .write(|conn| auth_store::insert_pairing_link(conn, &link))?;

    let mut response = Json(json!({
        "credential": raw_credential,
        "expiresAt": iso8601(expires_at),
    }))
    .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

#[derive(Debug, Default, Deserialize)]
struct PeerLinkThreadQuery {
    #[serde(default)]
    thread: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    item: Option<String>,
}

fn validate_peer_link_read(headers: &HeaderMap, caller: &auth::PeerOrEnvSession) -> HttpResult<()> {
    if let Some(raw_origin) = header_by_name(headers, LINK_ORIGIN_HEADER) {
        let origin = LinkOrigin::parse_header_value(raw_origin)?;
        let _decision = enforce_link_origin_fence(
            Some(&origin),
            None,
            caller.is_full_access(),
            FencedOperation::ReadThread,
        )?;
    }
    Ok(())
}

fn attach_link_expires_header(headers: &mut HeaderMap, expires_at: chrono::DateTime<Utc>) {
    if let Ok(name) = HeaderName::from_bytes(LINK_EXPIRES_AT_HEADER.as_bytes())
        && let Ok(val) = HeaderValue::from_str(&iso8601(expires_at))
    {
        headers.insert(name, val);
    }
}

fn peer_thread_not_found_error() -> HttpError {
    HttpError::json(
        StatusCode::NOT_FOUND,
        json!({ "error": "thread_not_found" }),
    )
}

async fn peer_link_thread_stream_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<PeerLinkThreadQuery>,
) -> HttpResult<Response> {
    let caller = auth::authenticate_peer_or_env(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;
    validate_peer_link_read(&headers, &caller)?;

    let thread_id = query
        .thread
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                "query parameter `thread` is required",
            )
        })?;

    let (thread, turns, items, _checkpoints, latest_seq) =
        load_thread_detail(&state, thread_id).map_err(|_| peer_thread_not_found_error())?;

    let snapshot = json!({
        "type": "snapshot",
        "snapshotSequence": latest_seq,
        "thread": thread,
        "turns": turns,
        "items": items,
    });
    let frame = format!("event: snapshot\ndata: {snapshot}\n\n");

    let mut response = (StatusCode::OK, Body::from(frame)).into_response();
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    attach_link_expires_header(response.headers_mut(), caller.expires_at);
    Ok(response)
}

async fn peer_link_thread_history_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<PeerLinkThreadQuery>,
) -> HttpResult<Response> {
    let caller = auth::authenticate_peer_or_env(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;
    validate_peer_link_read(&headers, &caller)?;

    let thread_id = query
        .thread
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                "query parameter `thread` is required",
            )
        })?;
    let raw_cursor = query
        .cursor
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidHistoryCursor,
                "query parameter `cursor` is required",
            )
        })?;
    let cursor: i64 = raw_cursor.parse().map_err(|_| {
        HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidHistoryCursor,
            format!("invalid history cursor `{raw_cursor}`"),
        )
    })?;

    let (_thread, _turns, all_items, _checkpoints, _latest_seq) =
        load_thread_detail(&state, thread_id).map_err(|_| peer_thread_not_found_error())?;

    let earlier: Vec<Value> = all_items
        .into_iter()
        .filter(|item| {
            item.get("ordinal")
                .and_then(Value::as_i64)
                .is_some_and(|ordinal| ordinal < cursor)
        })
        .collect();
    let has_more = earlier.len() > HISTORY_PAGE_SIZE;
    let page = if has_more {
        earlier
            .get(earlier.len() - HISTORY_PAGE_SIZE..)
            .unwrap_or_default()
            .to_vec()
    } else {
        earlier
    };
    let next_cursor = if has_more {
        page.first()
            .and_then(|item| item.get("ordinal"))
            .and_then(Value::as_i64)
            .map(|ordinal| ordinal.to_string())
    } else {
        None
    };

    let mut response = Json(json!({
        "threadId": thread_id,
        "items": page,
        "nextCursor": next_cursor,
        "hasMore": has_more,
    }))
    .into_response();
    attach_link_expires_header(response.headers_mut(), caller.expires_at);
    Ok(response)
}

async fn peer_link_thread_item_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<PeerLinkThreadQuery>,
) -> HttpResult<Response> {
    let caller = auth::authenticate_peer_or_env(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;
    validate_peer_link_read(&headers, &caller)?;

    let thread_id = query
        .thread
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                "query parameter `thread` is required",
            )
        })?;
    let item_id = query
        .item
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                "query parameter `item` is required",
            )
        })?
        .to_owned();

    // Ensure target thread exists first.
    let _ = load_thread_detail(&state, thread_id).map_err(|_| peer_thread_not_found_error())?;

    let item = state
        .services()
        .storage
        .read(|conn| projections::get_turn_item(conn, &item_id))?
        .filter(|row| row.thread_id == thread_id)
        .ok_or_else(|| HttpError::not_found("turn item not found in thread"))?;

    let mut response = Json(turn_item_to_json(&item)).into_response();
    attach_link_expires_header(response.headers_mut(), caller.expires_at);
    Ok(response)
}

// -----------------------------------------------------------------------------
// Connect (`/api/connect/*`, `/api/t3-connect/*`) — 9 endpoints, zero telemetry
// -----------------------------------------------------------------------------

fn current_connect_link_state(state: &ServerState) -> Value {
    let prefs = state.services().runtime_prefs.lock();
    let linked = prefs
        .get(PREF_CONNECT_LINKED)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let cloud_user_id = prefs
        .get(PREF_CONNECT_CLOUD_USER_ID)
        .and_then(Value::as_str)
        .map(str::to_owned);
    let relay_url = prefs
        .get(PREF_CONNECT_RELAY_URL)
        .and_then(Value::as_str)
        .map(str::to_owned);
    let relay_issuer = prefs
        .get(PREF_CONNECT_RELAY_ISSUER)
        .and_then(Value::as_str)
        .map(str::to_owned);
    let publish_activity = prefs
        .get(PREF_CONNECT_PUBLISH_ACTIVITY)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let hold_webhooks = prefs
        .get(PREF_CONNECT_HOLD_WEBHOOKS)
        .and_then(Value::as_bool)
        .unwrap_or(false);

    json!({
        "linked": linked,
        "cloudUserId": cloud_user_id,
        "relayUrl": relay_url,
        "relayIssuer": relay_issuer,
        "managedTunnelActive": false,
        "publishAgentActivity": publish_activity,
        "holdWebhooksWhileOffline": hold_webhooks,
        "linkableHere": true,
    })
}

async fn connect_link_state_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::RelayRead],
    )?;
    Ok(Json(current_connect_link_state(&state)))
}

async fn connect_check_reachability_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::RelayRead],
    )?;
    let linked = state
        .services()
        .runtime_prefs
        .lock()
        .get(PREF_CONNECT_LINKED)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let checked_at = iso8601(Utc::now());

    if !linked {
        return Ok(Json(json!({
            "status": "unreachable",
            "checkedAt": checked_at,
            "cause": "not_linked",
            "reason": "This environment is not linked to a relay.",
            "hint": null,
            "fix": "Configure a relay link in Settings > Connect.",
        })));
    }

    Ok(Json(json!({
        "status": "unreachable",
        "checkedAt": checked_at,
        "cause": "connector_not_running",
        "reason": "No managed tunnel connector is active.",
        "hint": null,
        "fix": "Start a tunnel connector or connect directly over LAN/Tailscale.",
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectLinkProofPayload {
    challenge: String,
    relay_issuer: String,
}

async fn connect_link_proof_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<ConnectLinkProofPayload>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::RelayConfigure],
    )?;
    let services = state.services();
    let msg = format!(
        "connect-link-proof:{}:{}:{}",
        services.identity.environment_id(),
        payload.relay_issuer.trim(),
        payload.challenge.trim()
    );
    let signature = services.auth.signing_key().sign_base64url(msg.as_bytes())?;
    Ok(Json(Value::String(signature)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectRelayConfigPayload {
    relay_url: String,
    #[serde(default)]
    relay_issuer: Option<String>,
    cloud_user_id: String,
    environment_credential: String,
}

impl fmt::Debug for ConnectRelayConfigPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectRelayConfigPayload")
            .field("relay_url", &self.relay_url)
            .field("relay_issuer", &self.relay_issuer)
            .field("cloud_user_id", &self.cloud_user_id)
            .field("environment_credential", &"[REDACTED]")
            .finish()
    }
}

async fn connect_relay_config_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<ConnectRelayConfigPayload>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::RelayConfigure],
    )?;
    let services = state.services();
    services.secrets.set(
        "connect-environment-credential",
        &SecretValue::new(payload.environment_credential),
    )?;
    {
        let mut prefs = services.runtime_prefs.lock();
        prefs.insert(PREF_CONNECT_LINKED.to_owned(), json!(true));
        prefs.insert(
            PREF_CONNECT_CLOUD_USER_ID.to_owned(),
            json!(payload.cloud_user_id),
        );
        prefs.insert(PREF_CONNECT_RELAY_URL.to_owned(), json!(payload.relay_url));
        if let Some(issuer) = payload.relay_issuer {
            prefs.insert(PREF_CONNECT_RELAY_ISSUER.to_owned(), json!(issuer));
        }
    }
    Ok(Json(json!({
        "ok": true,
        "endpointRuntimeStatus": {
            "configured": true,
            "managedTunnelActive": false,
        },
    })))
}

async fn connect_unlink_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::RelayConfigure],
    )?;
    let services = state.services();
    let _ = services.secrets.delete("connect-environment-credential");
    {
        let mut prefs = services.runtime_prefs.lock();
        prefs.insert(PREF_CONNECT_LINKED.to_owned(), json!(false));
        prefs.remove(PREF_CONNECT_CLOUD_USER_ID);
        prefs.remove(PREF_CONNECT_RELAY_URL);
        prefs.remove(PREF_CONNECT_RELAY_ISSUER);
    }
    Ok(Json(json!({
        "ok": true,
        "endpointRuntimeStatus": {
            "configured": false,
            "managedTunnelActive": false,
        },
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectPreferencesPayload {
    publish_agent_activity: bool,
    #[serde(default)]
    hold_webhooks_while_offline: Option<bool>,
}

async fn connect_preferences_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<ConnectPreferencesPayload>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::RelayWrite],
    )?;
    {
        let mut prefs = state.services().runtime_prefs.lock();
        prefs.insert(
            PREF_CONNECT_PUBLISH_ACTIVITY.to_owned(),
            json!(payload.publish_agent_activity),
        );
        if let Some(hold) = payload.hold_webhooks_while_offline {
            prefs.insert(PREF_CONNECT_HOLD_WEBHOOKS.to_owned(), json!(hold));
        }
    }
    Ok(Json(current_connect_link_state(&state)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiveActivityPreferencePayload {
    live_activities_enabled: bool,
}

async fn connect_live_activity_preference_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<LiveActivityPreferencePayload>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::RelayWrite],
    )?;
    state.services().runtime_prefs.lock().insert(
        PREF_CONNECT_LIVE_ACTIVITY.to_owned(),
        json!(payload.live_activities_enabled),
    );
    Ok(Json(json!({ "ok": true })))
}

async fn connect_health_handler(State(state): State<ServerState>) -> Json<Value> {
    let linked = state
        .services()
        .runtime_prefs
        .lock()
        .get(PREF_CONNECT_LINKED)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Json(json!({
        "ok": true,
        "environmentId": state.services().identity.environment_id(),
        "version": env!("CARGO_PKG_VERSION"),
        "linked": linked,
    }))
}

async fn connect_t3_mint_credential_handler(
    State(state): State<ServerState>,
) -> HttpResult<Response> {
    let linked = state
        .services()
        .runtime_prefs
        .lock()
        .get(PREF_CONNECT_LINKED)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !linked {
        return Err(HttpError::forbidden(
            None,
            "environment is not linked to a Rom Connect relay",
        ));
    }
    Err(HttpError::forbidden(
        None,
        "relay-signed mint requests require verified cloud mint public key verification",
    ))
}

// -----------------------------------------------------------------------------
// Voice (`/api/voice/*`) — 17 endpoints, strictly offline / local-first
// -----------------------------------------------------------------------------

fn voice_models_response(state: &ServerState) -> HttpResult<Value> {
    let services = state.services();
    let selected = services
        .runtime_prefs
        .lock()
        .get(PREF_VOICE_SELECTED_MODEL)
        .and_then(Value::as_str)
        .map(str::to_owned);
    let models = services.speech_models.list_models()?;
    let entries: Vec<Value> = models
        .into_iter()
        .map(|model| {
            let installed = services
                .speech_models
                .is_installed(&model.id)
                .unwrap_or(false);
            let active = selected.as_deref() == Some(model.id.as_str());
            json!({
                "id": model.id,
                "name": model.name,
                "description": format!("Local model {}", model.filename),
                "size": model.size_bytes,
                "languages": model.languages,
                "accuracy": 0.9,
                "speed": 1.0,
                "recommended": false,
                "supportsStreaming": model.supports_streaming,
                "supportsLanguageDetection": true,
                "supportsTranslation": true,
                "active": active,
                "state": if installed { "installed" } else { "downloadable" },
            })
        })
        .collect();
    Ok(json!({ "models": entries }))
}

fn voice_status_response(state: &ServerState) -> HttpResult<Value> {
    let caps = SpeechPlatformCapabilities::detect();
    if !caps.platform_supported {
        return Ok(json!({
            "supported": false,
            "reason": format!("Local speech transcription is not supported on {}/{}", caps.os, caps.arch),
        }));
    }

    let services = state.services();
    let (selected_id, acceleration, unload_timeout, loaded) = {
        let prefs = services.runtime_prefs.lock();
        (
            prefs
                .get(PREF_VOICE_SELECTED_MODEL)
                .and_then(Value::as_str)
                .map(str::to_owned),
            prefs
                .get(PREF_VOICE_ACCELERATION)
                .and_then(Value::as_str)
                .unwrap_or("auto")
                .to_owned(),
            prefs
                .get(PREF_VOICE_UNLOAD_TIMEOUT)
                .and_then(Value::as_str)
                .unwrap_or("min_5")
                .to_owned(),
            prefs
                .get(PREF_VOICE_MODEL_LOADED)
                .and_then(Value::as_bool)
                .unwrap_or(false),
        )
    };

    let models = services.speech_models.list_models()?;
    let chosen = selected_id
        .as_deref()
        .and_then(|id| models.iter().find(|m| m.id == id))
        .or_else(|| models.first());

    let (model_id, model_name, size, installed, supports_streaming, languages) = match chosen {
        Some(model) => (
            model.id.clone(),
            model.name.clone(),
            model.size_bytes,
            services
                .speech_models
                .is_installed(&model.id)
                .unwrap_or(false),
            model.supports_streaming,
            model.languages.clone(),
        ),
        None => (
            "whisper-base-en".to_owned(),
            "Whisper Base (EN)".to_owned(),
            0,
            false,
            false,
            vec!["en".to_owned()],
        ),
    };

    let speech_state = if installed && (caps.whisper_cli_available || caps.native_apple_speech) {
        "ready"
    } else {
        "missing-model"
    };

    Ok(json!({
        "supported": true,
        "state": speech_state,
        "modelId": model_id,
        "model": model_name,
        "size": size,
        "supportsStreaming": supports_streaming,
        "supportsBufferedStreaming": true,
        "supportsModelLinking": true,
        "supportsTranslation": true,
        "languages": languages,
        "supportsLanguageDetection": true,
        "acceleration": acceleration,
        "benchmarkTier": "cpu",
        "modelUnloadTimeout": unload_timeout,
        "modelLoadState": if loaded { "loaded" } else { "unloaded" },
        "gpuDevices": [],
    }))
}

fn validate_cloud_speech_provider(provider: &str) -> HttpResult<&'static str> {
    match provider {
        "openai" => Ok("openai"),
        "xai" => Ok("xai"),
        "openrouter" => Ok("openrouter"),
        _ => Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            format!("unsupported cloud speech provider `{provider}`"),
        )),
    }
}

fn cloud_key_secret_name(provider: &str) -> String {
    format!("voice-cloud-key-{provider}")
}

async fn voice_status_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;
    Ok(Json(voice_status_response(&state)?))
}

async fn voice_models_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;
    Ok(Json(voice_models_response(&state)?))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceModelRequest {
    model_id: String,
}

async fn voice_download_model_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<VoiceModelRequest>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::SettingsWrite],
    )?;
    if payload.model_id.trim().is_empty() {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            "modelId must not be empty",
        ));
    }
    let mut response = voice_models_response(&state)?;
    if let Some(map) = response.as_object_mut() {
        map.insert("cancelled".to_owned(), json!(false));
    }
    Ok(Json(response))
}

async fn voice_cancel_model_download_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(_payload): Json<VoiceModelRequest>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::SettingsWrite],
    )?;
    Ok(Json(voice_models_response(&state)?))
}

async fn voice_select_model_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<VoiceModelRequest>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::SettingsWrite],
    )?;
    let model_id = payload.model_id.trim();
    if model_id.is_empty() {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            "modelId must not be empty",
        ));
    }
    state
        .services()
        .runtime_prefs
        .lock()
        .insert(PREF_VOICE_SELECTED_MODEL.to_owned(), json!(model_id));
    Ok(Json(voice_models_response(&state)?))
}

async fn voice_remove_model_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<VoiceModelRequest>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::SettingsWrite],
    )?;
    let _ = state
        .services()
        .speech_models
        .remove_model(payload.model_id.trim())?;
    Ok(Json(voice_models_response(&state)?))
}

#[derive(Debug, Deserialize)]
struct VoiceLinkModelsRequest {
    path: String,
}

async fn voice_link_models_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<VoiceLinkModelsRequest>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::SettingsWrite],
    )?;
    let candidate = FsPath::new(payload.path.trim());
    if !candidate.exists() {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            "model path does not exist on this host",
        ));
    }
    if candidate.is_file()
        && let Some(file_name) = candidate.file_name().and_then(std::ffi::OsStr::to_str)
    {
        let stem = candidate
            .file_stem()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("local-model");
        let size = std::fs::metadata(candidate).map_or(0, |meta| meta.len());
        let descriptor = SpeechModelDescriptor {
            id: stem.to_owned(),
            name: stem.to_owned(),
            filename: file_name.to_owned(),
            size_bytes: size,
            sha256: String::new(),
            languages: vec!["en".to_owned()],
            supports_streaming: false,
        };
        state.services().speech_models.register_model(descriptor)?;
    }
    Ok(Json(voice_models_response(&state)?))
}

async fn voice_prepare_model_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<StatusCode> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;
    state
        .services()
        .runtime_prefs
        .lock()
        .insert(PREF_VOICE_MODEL_LOADED.to_owned(), json!(true));
    Ok(StatusCode::NO_CONTENT)
}

async fn voice_unload_model_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<StatusCode> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;
    state
        .services()
        .runtime_prefs
        .lock()
        .insert(PREF_VOICE_MODEL_LOADED.to_owned(), json!(false));
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct VoiceAccelerationRequest {
    acceleration: String,
}

async fn voice_update_acceleration_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<VoiceAccelerationRequest>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::SettingsWrite],
    )?;
    let accel = payload.acceleration.trim();
    if accel != "auto" && accel != "cpu" && !accel.starts_with("gpu:") {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            format!("invalid speech acceleration `{accel}`"),
        ));
    }
    state
        .services()
        .runtime_prefs
        .lock()
        .insert(PREF_VOICE_ACCELERATION.to_owned(), json!(accel));
    Ok(Json(voice_status_response(&state)?))
}

#[derive(Debug, Deserialize)]
struct VoiceUnloadTimeoutRequest {
    timeout: String,
}

async fn voice_update_unload_timeout_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<VoiceUnloadTimeoutRequest>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::SettingsWrite],
    )?;
    let timeout = payload.timeout.trim();
    if !matches!(
        timeout,
        "never" | "immediately" | "min_2" | "min_5" | "min_10" | "min_15" | "hour_1"
    ) {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            format!("invalid model unload timeout `{timeout}`"),
        ));
    }
    state
        .services()
        .runtime_prefs
        .lock()
        .insert(PREF_VOICE_UNLOAD_TIMEOUT.to_owned(), json!(timeout));
    Ok(Json(voice_status_response(&state)?))
}

async fn voice_transcribe_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    body: Body,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;
    let bytes = axum::body::to_bytes(body, MAX_VOICE_AUDIO_BYTES)
        .await
        .map_err(|_| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidAudio,
                "audio payload exceeds maximum allowed size",
            )
        })?;
    if bytes.is_empty() {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidAudio,
            "audio payload must not be empty",
        ));
    }
    Err(HttpError::invalid_request(
        EnvironmentRequestInvalidReason::SpeechUnavailable,
        "no local speech recognition model is currently installed and active",
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoicePostProcessPayload {
    transcript: String,
    #[serde(default)]
    options: Option<VoicePostProcessOptionsPayload>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoicePostProcessOptionsPayload {
    #[serde(default)]
    speech_custom_words: Vec<VoiceCustomWordEntry>,
}

#[derive(Debug, Deserialize)]
struct VoiceCustomWordEntry {
    term: String,
    #[serde(default)]
    aliases: Vec<String>,
}

async fn voice_post_process_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<VoicePostProcessPayload>,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;

    let mut replacements = Vec::new();
    if let Some(opts) = payload.options {
        for entry in opts.speech_custom_words {
            replacements.push(CustomWordReplacement {
                from: entry.term.clone(),
                to: entry.term.clone(),
            });
            for alias in entry.aliases {
                replacements.push(CustomWordReplacement {
                    from: alias,
                    to: entry.term.clone(),
                });
            }
        }
    }

    let processor = SpeechPostProcessor::new(SpeechPostProcessConfig {
        strip_filler_words: true,
        custom_words: replacements,
        extra_fillers: Vec::new(),
    });
    let cleaned = processor.process(&payload.transcript);
    Ok(Json(json!({ "text": cleaned })))
}

async fn voice_cloud_keys_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationOperate],
    )?;
    let secrets = &state.services().secrets;
    let openai = secrets
        .get(&cloud_key_secret_name("openai"))?
        .is_some_and(|val| !val.is_empty());
    let xai = secrets
        .get(&cloud_key_secret_name("xai"))?
        .is_some_and(|val| !val.is_empty());
    let openrouter = secrets
        .get(&cloud_key_secret_name("openrouter"))?
        .is_some_and(|val| !val.is_empty());
    Ok(Json(json!({
        "openai": openai,
        "xai": xai,
        "openrouter": openrouter,
    })))
}

#[derive(Deserialize)]
struct VoiceSetCloudKeyPayload {
    key: Option<String>,
}

impl fmt::Debug for VoiceSetCloudKeyPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoiceSetCloudKeyPayload")
            .field("key", &self.key.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

async fn voice_set_cloud_key_handler(
    State(state): State<ServerState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<VoiceSetCloudKeyPayload>,
) -> HttpResult<StatusCode> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[
            AuthEnvironmentScope::ProvidersManage,
            AuthEnvironmentScope::SettingsWrite,
        ],
    )?;
    let canonical = validate_cloud_speech_provider(provider.trim())?;
    let secret_name = cloud_key_secret_name(canonical);
    match payload
        .key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        Some(key) => state
            .services()
            .secrets
            .set(&secret_name, &SecretValue::new(key))?,
        None => state.services().secrets.delete(&secret_name)?,
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn voice_cloud_models_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationOperate],
    )?;
    Ok(Json(json!({ "models": [] })))
}

async fn voice_transcribe_cloud_handler(
    State(state): State<ServerState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Body,
) -> HttpResult<Json<Value>> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationOperate],
    )?;
    let canonical = validate_cloud_speech_provider(provider.trim())?;
    let bytes = axum::body::to_bytes(body, MAX_VOICE_AUDIO_BYTES)
        .await
        .map_err(|_| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidAudio,
                "audio payload exceeds maximum allowed size",
            )
        })?;
    if bytes.is_empty() {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidAudio,
            "audio payload must not be empty",
        ));
    }

    let has_key = state
        .services()
        .secrets
        .get(&cloud_key_secret_name(canonical))?
        .is_some_and(|val| !val.is_empty());
    let reason = if has_key {
        "unavailable"
    } else {
        "missing-key"
    };
    Err(HttpError::json(
        StatusCode::UNPROCESSABLE_ENTITY,
        json!({
            "_tag": "CloudSpeechError",
            "provider": canonical,
            "reason": reason,
        }),
    ))
}

// -----------------------------------------------------------------------------
// Webhooks (`GET|POST|PUT|PATCH /api/hooks/{hookId}/{token}`) — 4 endpoints
// -----------------------------------------------------------------------------

fn redacted_headers_json(headers: &HeaderMap) -> String {
    let mut map = BTreeMap::new();
    for (name, value) in headers {
        let key = name.as_str().to_ascii_lowercase();
        if matches!(
            key.as_str(),
            "authorization" | "cookie" | "set-cookie" | "proxy-authorization" | "x-api-key"
        ) {
            map.insert(key, "[REDACTED]".to_owned());
        } else if let Ok(text) = value.to_str() {
            map.insert(key, text.to_owned());
        }
    }
    serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_owned())
}

fn extract_webhook_signature(headers: &HeaderMap) -> Option<&str> {
    header_by_name(headers, "x-hub-signature-256")
        .or_else(|| header_by_name(headers, "x-romulus-signature-256"))
        .or_else(|| header_by_name(headers, "x-t3-signature-256"))
        .or_else(|| header_by_name(headers, "x-signature-256"))
        .or_else(|| header_by_name(headers, "x-webhook-signature"))
}

fn extract_webhook_replay_key(headers: &HeaderMap) -> Option<&str> {
    header_by_name(headers, "x-github-delivery")
        .or_else(|| header_by_name(headers, "x-webhook-delivery"))
        .or_else(|| header_by_name(headers, "x-delivery-id"))
        .or_else(|| header_by_name(headers, "x-idempotency-key"))
        .or_else(|| header_by_name(headers, "idempotency-key"))
}

async fn webhook_ingress_handler(
    State(state): State<ServerState>,
    Path((hook_id, token)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> HttpResult<Response> {
    let raw_body = axum::body::to_bytes(body, MAX_WEBHOOK_BODY_BYTES)
        .await
        .map_err(|_| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                "webhook body exceeds maximum allowed size",
            )
        })?;

    let signature_header = extract_webhook_signature(&headers);
    let replay_key = extract_webhook_replay_key(&headers);
    // Each HTTP attempt gets a fresh delivery id so a rejected attempt cannot collide with the
    // real signed delivery on `delivery_id`; deduplication is keyed separately on `replay_key`.
    let delivery_id = Uuid::new_v4().to_string();
    let query = uri.query().unwrap_or("");
    let headers_json = redacted_headers_json(&headers);
    let services = state.services();
    let now = Utc::now();

    // Workflow webhook dispatch (`wf-<encoded_workflow>.<encoded_hook>`).
    if hook_id.starts_with(WORKFLOW_HOOK_PREFIX) {
        let matched = services
            .workflows
            .list_definitions()
            .into_iter()
            .find(|def| {
                let hook_name = def.webhook_hook_name.as_deref().unwrap_or("default");
                derive_webhook_hook_id(&def.id, hook_name).ok().as_deref() == Some(hook_id.as_str())
            });
        let Some(workflow) = matched else {
            return Err(HttpError::not_found(format!(
                "workflow webhook `{hook_id}` not found"
            )));
        };
        if !workflow.enabled {
            return Err(HttpError::forbidden(None, "workflow is disabled"));
        }

        let expected_token_key = format!("workflow-webhook-token-{}", workflow.id);
        let Some(expected_token) = services.secrets.get(&expected_token_key)? else {
            return Err(HttpError::auth_invalid(
                rom_protocol::http::EnvironmentAuthInvalidReason::InvalidCredential,
                None,
                "workflow webhook token is not configured",
                false,
            ));
        };
        if !expected_token.matches(&token) {
            return Err(HttpError::auth_invalid(
                rom_protocol::http::EnvironmentAuthInvalidReason::InvalidCredential,
                None,
                "invalid workflow webhook token",
                false,
            ));
        }

        let hmac_secret_key = format!("workflow-webhook-secret-{}", workflow.id);
        if let Some(hmac_secret) = services.secrets.get(&hmac_secret_key)?
            && !hmac_secret.is_empty()
            && !signature_header
                .is_some_and(|sig| verify_webhook_signature(hmac_secret.expose(), &raw_body, sig))
        {
            return Err(HttpError::auth_invalid(
                rom_protocol::http::EnvironmentAuthInvalidReason::InvalidCredential,
                None,
                "workflow webhook HMAC-SHA256 signature verification failed",
                false,
            ));
        }

        let parsed_body = serde_json::from_slice::<Value>(&raw_body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw_body).into_owned()));
        let mut input = Map::new();
        input.insert("deliveryId".to_owned(), json!(delivery_id));
        input.insert("method".to_owned(), json!(method.as_str()));
        input.insert("query".to_owned(), json!(query));
        input.insert("body".to_owned(), parsed_body);

        let run = services
            .workflows
            .create_run(&workflow.id, Some(Value::Object(input)), true)?;

        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({
                "deliveryId": delivery_id,
                "runId": run.run_id,
            })),
        )
            .into_response());
    }

    // Scheduled task webhook dispatch with constant-time path token check + HMAC-SHA256 + atomic
    // replay deduplication.
    let Some(task) = services.scheduler.get_task(&hook_id)? else {
        return Err(HttpError::not_found(format!(
            "webhook hook `{hook_id}` not found"
        )));
    };
    let Some(expected_token) = task.webhook_token.as_deref().filter(|t| !t.is_empty()) else {
        return Err(HttpError::auth_invalid(
            rom_protocol::http::EnvironmentAuthInvalidReason::InvalidCredential,
            None,
            "scheduled task does not accept webhook deliveries",
            false,
        ));
    };
    if !SecretValue::new(expected_token).matches(&token) {
        return Err(HttpError::auth_invalid(
            rom_protocol::http::EnvironmentAuthInvalidReason::InvalidCredential,
            None,
            "invalid webhook path token",
            false,
        ));
    }

    let outcome = services
        .scheduler
        .ingest_webhook_delivery(WebhookDeliveryInput {
            delivery_id: &delivery_id,
            task_id: &task.task_id,
            replay_key,
            signature_header,
            method: method.as_str(),
            query,
            headers_json: &headers_json,
            body: &raw_body,
            received_at: now,
            replay_ttl_seconds: DEFAULT_WEBHOOK_REPLAY_TTL_SECONDS,
        })?;

    match outcome {
        WebhookIngestOutcome::Accepted { delivery_id } => Ok((
            StatusCode::ACCEPTED,
            Json(json!({ "deliveryId": delivery_id })),
        )
            .into_response()),
        WebhookIngestOutcome::Duplicate { delivery_id } => Ok((
            StatusCode::ACCEPTED,
            Json(json!({
                "deliveryId": delivery_id,
                "duplicate": true,
            })),
        )
            .into_response()),
        WebhookIngestOutcome::RejectedSignature { .. } => Err(HttpError::auth_invalid(
            rom_protocol::http::EnvironmentAuthInvalidReason::InvalidCredential,
            None,
            "webhook HMAC-SHA256 signature verification failed",
            false,
        )),
        WebhookIngestOutcome::TaskDisabled { .. } => {
            Err(HttpError::forbidden(None, "scheduled task is disabled"))
        }
    }
}
