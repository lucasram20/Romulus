//! Providers, ACP registry, settings, diagnostics, traces, scheduler, workflows, device,
//! assets/attachments, peer links, guest shares, MCP apps, and zero-telemetry guards.

use std::path::{Path, PathBuf};

use chrono::{TimeDelta, Utc};
use rom_mcp::McpCallerContext;
use rom_mcp::toolkits::FEEDBACK_DISABLED_REASON;
use rom_orchestrator::state as usage_keys;
use rom_orchestrator::{TurnTiming, TurnTokenUsage};
use rom_protocol::AuthMcpClientAccess;
use rom_protocol::scopes::AuthEnvironmentScope;
use rom_providers::adapter::{
    ProviderDescriptor, ProviderDriverKind, ProviderModelInfo, RuntimeMode as ProviderRuntimeMode,
};
use rom_providers::drivers::process::{
    BinaryResolver, read_version, resolve_managed_antigravity_binary_in,
    resolve_managed_tool_binary_in,
};
use rom_providers::manifest::ModelManifest;
use rom_providers::registry::manifest_key_for_kind;
use rom_runtime::assets::SignAssetOptions;
use rom_runtime::auth::{
    AuthenticatedSession, CreatePairingLink, GuestShareClaim, GuestShareState, GuestShareStatus,
    PairingLinkSummary, SessionSummary, iso8601, public_session_id,
};
use rom_runtime::device::DevicePlatform;
use rom_runtime::keyring::{SecretReference, SecretValue};
use rom_runtime::peer::{PeerLinkRecord, UpsertPeerLink};
use rom_runtime::scheduler::{
    PROJECT_MISSING_ERROR, ScheduledTask, TaskSchedule, WebhookDelivery, format_utc_iso,
};
use rom_runtime::speech::SpeechPlatformCapabilities;
use rom_runtime::traces::{TraceEvent, TraceReader};
use rom_runtime::workflows::{WorkflowDefinition, WorkflowRunStatus, WorkflowStep};
use rom_storage::stores::projections;
use rom_storage::stores::scheduled_tasks as st_store;
use rom_storage::stores::settings::{read_json_or_default, write_json_atomic};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::{ServerError, ServerResult};
use crate::state::{ServerServices, ServerState};
use crate::ws::orchestration::{
    opt_bool, opt_str, opt_typed, opt_u64, parse_json_str, req_str, sanitize_provider_slug,
};

const SETTINGS_FILE_NAME: &str = "settings.json";
const KEYBINDINGS_FILE_NAME: &str = "keybindings.json";
const OTLP_DISABLED_REASON: &str = "remote OTLP trace export is disabled in Romulus privacy builds; traces remain local in server.trace.ndjson";

// ---------------------------------------------------------------- Settings & Keybindings

pub(crate) fn read_settings(services: &ServerServices) -> ServerResult<Value> {
    if services.config.in_memory {
        return Ok(services
            .runtime_prefs
            .lock()
            .get("settings")
            .cloned()
            .unwrap_or_else(|| json!({})));
    }
    let path = services.config.state_dir.join(SETTINGS_FILE_NAME);
    let value: Value = read_json_or_default(&path)?;
    if value.is_object() {
        Ok(value)
    } else {
        Ok(json!({}))
    }
}

pub(crate) fn write_settings(services: &ServerServices, value: &Value) -> ServerResult<()> {
    if services.config.in_memory {
        services
            .runtime_prefs
            .lock()
            .insert("settings".to_owned(), value.clone());
        return Ok(());
    }
    let path = services.config.state_dir.join(SETTINGS_FILE_NAME);
    write_json_atomic(&path, value)?;
    Ok(())
}

pub(crate) fn read_keybindings(services: &ServerServices) -> ServerResult<Vec<Value>> {
    if services.config.in_memory {
        return Ok(services
            .runtime_prefs
            .lock()
            .get("keybindings")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default());
    }
    let path = services.config.state_dir.join(KEYBINDINGS_FILE_NAME);
    let value: Value = read_json_or_default(&path)?;
    Ok(value.as_array().cloned().unwrap_or_default())
}

fn write_keybindings(services: &ServerServices, list: &[Value]) -> ServerResult<()> {
    let value = Value::Array(list.to_vec());
    if services.config.in_memory {
        services
            .runtime_prefs
            .lock()
            .insert("keybindings".to_owned(), value);
        return Ok(());
    }
    let path = services.config.state_dir.join(KEYBINDINGS_FILE_NAME);
    write_json_atomic(&path, &value)?;
    Ok(())
}

fn merge_json_patch(target: &mut Value, patch: &Value) {
    match (target, patch) {
        (Value::Object(dst), Value::Object(src)) => {
            for (key, value) in src {
                if value.is_null() {
                    dst.remove(key);
                } else {
                    merge_json_patch(dst.entry(key.clone()).or_insert(Value::Null), value);
                }
            }
        }
        (dst, src) => {
            *dst = src.clone();
        }
    }
}

fn is_secret_setting_key(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(|ch| *ch != '_' && *ch != '-')
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    matches!(
        normalized.as_str(),
        "apikey"
            | "token"
            | "secret"
            | "password"
            | "clientsecret"
            | "privatekey"
            | "accesstoken"
            | "refreshtoken"
            | "authorization"
    ) || normalized.ends_with("apikey")
        || normalized.ends_with("secret")
        || normalized.ends_with("password")
        || normalized.ends_with("privatekey")
        || normalized.ends_with("accesstoken")
        || normalized.ends_with("refreshtoken")
        || normalized.ends_with("token")
}

/// Recursively masks non-empty literal secret values in settings snapshots while preserving
/// `keyring:` / `env:` strings and structured `{ "provider", "reference" }` secret references.
pub(crate) fn redact_settings_secrets(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (key, val) in map {
                let redacted = if is_secret_setting_key(key) {
                    match val {
                        Value::String(text)
                            if !text.trim().is_empty() && SecretReference::parse(text).is_err() =>
                        {
                            Value::String("[REDACTED]".to_owned())
                        }
                        other => redact_settings_secrets(other),
                    }
                } else {
                    redact_settings_secrets(val)
                };
                out.insert(key.clone(), redacted);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_settings_secrets).collect()),
        other => other.clone(),
    }
}

// ---------------------------------------------------------------- Server & Config

fn wire_provider_driver_kind(kind: ProviderDriverKind) -> &'static str {
    match kind {
        ProviderDriverKind::Claude => "claudeAgent",
        other => other.as_str(),
    }
}

fn wire_provider_runtime_mode(mode: ProviderRuntimeMode) -> &'static str {
    match mode {
        ProviderRuntimeMode::ApprovalRequired => "approval-required",
        ProviderRuntimeMode::AutoAcceptEdits => "auto-accept-edits",
        ProviderRuntimeMode::Auto => "auto",
        ProviderRuntimeMode::FullAccess => "full-access",
    }
}

fn default_enabled_for_driver(driver: &str) -> bool {
    !matches!(
        driver,
        "grok" | "cursor" | "fx" | "kiro" | "muse" | "pi" | "opencode" | "antigravity"
    )
}

fn resolve_instance_enabled(driver: &str, cfg: Option<&Value>) -> bool {
    if driver == "grok" {
        return false;
    }
    let top_enabled = cfg.and_then(|c| c.get("enabled")).and_then(Value::as_bool);
    let nested_enabled = cfg
        .and_then(|c| c.get("config"))
        .and_then(|c| c.get("enabled"))
        .and_then(Value::as_bool);
    if top_enabled == Some(false) || nested_enabled == Some(false) {
        return false;
    }
    top_enabled
        .or(nested_enabled)
        .unwrap_or_else(|| default_enabled_for_driver(driver))
}

/// Extracts a clean semver-like version string from noisy CLI `--version` output
/// (e.g. `python.exe C:\...\vibe-acp 3.1.4` -> `3.1.4`, `v2.1.336 (Claude Code)` -> `2.1.336`,
/// `agy_acp_server_1.5.24` -> `1.5.24`).
fn extract_clean_version(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Scan whitespace-separated tokens for a `major.minor[.patch]` version (optionally prefixed
    // by `v` or `agy_acp_server_`).
    for token in trimmed.split_whitespace() {
        let stripped = token
            .trim_matches(|ch: char| matches!(ch, '(' | ')' | '[' | ']' | ',' | ';'))
            .trim_start_matches("agy_acp_server_")
            .trim_start_matches(['v', 'V']);
        let mut parts = stripped.split('.');
        let Some(major) = parts.next() else {
            continue;
        };
        let Some(minor) = parts.next() else {
            continue;
        };
        if !major.is_empty()
            && major.chars().all(|ch| ch.is_ascii_digit())
            && !minor.is_empty()
            && minor.chars().take_while(|ch| ch.is_ascii_digit()).count() > 0
        {
            return Some(stripped.to_owned());
        }
    }
    Some(trimmed.to_owned())
}

fn default_setup_for_driver(driver: &str) -> Option<Value> {
    match driver {
        "antigravity" => Some(json!({
            "canAuthenticate": true,
            "canInstall": true,
        })),
        "acpRegistry" => Some(json!({
            "canAuthenticate": true,
            "canInstall": false,
        })),
        _ => None,
    }
}

/// Resolves Romulus/legacy home roots from `services.config.state_dir` (`<home>/userdata`).
///
/// In-memory test servers return an empty list so tests stay completely isolated from the host.
/// Non-home temporary `state_dir`s only include their own parent directory, while the live
/// `~/.rom/userdata` directory also falls back to `~/.t3` for Electron 0.1.x upgrades.
pub(crate) fn home_roots_for_services(services: &ServerServices) -> Vec<PathBuf> {
    if services.config.in_memory {
        return Vec::new();
    }
    let mut roots = Vec::new();
    let Some(parent) = services.config.state_dir.parent() else {
        return roots;
    };
    roots.push(parent.to_path_buf());
    if let Some(home) = dirs::home_dir() {
        let live_rom = home.join(".rom");
        let live_t3 = home.join(".t3");
        if parent == live_rom && !roots.contains(&live_t3) {
            roots.push(live_t3);
        } else if parent == live_t3 && !roots.contains(&live_rom) {
            roots.push(live_rom);
        }
    }
    roots
}

fn read_cached_provider_snapshot(roots: &[PathBuf], instance_id: &str) -> Option<Value> {
    let trimmed = instance_id.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return None;
    }
    for root in roots {
        let path = root.join("caches").join(format!("{trimmed}.json"));
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw)
            && parsed.is_object()
        {
            return Some(parsed);
        }
    }
    None
}

fn normalize_manifest_capabilities(
    driver_kind: ProviderDriverKind,
    model: &ProviderModelInfo,
    manifest: Option<&ModelManifest>,
) -> Value {
    if let Some(manifest) = manifest {
        let key = manifest_key_for_kind(driver_kind);
        if let Some(caps) = manifest.model_capabilities_json(key, model.id.trim())
            && caps
                .get("optionDescriptors")
                .and_then(Value::as_array)
                .is_some_and(|arr| !arr.is_empty())
        {
            return caps;
        }
    }
    if model.options.is_empty() {
        return Value::Null;
    }
    let descriptors: Vec<Value> = model
        .options
        .iter()
        .filter(|opt| !opt.id.trim().is_empty())
        .map(|opt| {
            let label = match opt.id.as_str() {
                "effort" | "reasoningEffort" => "Reasoning",
                "thought_level" | "thinking" => "Thinking",
                "fastMode" => "Fast Mode",
                "contextWindow" => "Context Window",
                other => other,
            };
            let is_boolean = opt.values.len() == 2
                && opt.values.iter().any(|v| v == "true")
                && opt.values.iter().any(|v| v == "false");
            if is_boolean {
                json!({
                    "id": opt.id,
                    "label": label,
                    "type": "boolean",
                })
            } else {
                let choices: Vec<Value> = opt
                    .values
                    .iter()
                    .map(|val| {
                        let mut choice = json!({
                            "id": val,
                            "label": val,
                        });
                        if opt.default.as_deref() == Some(val.as_str())
                            && let Some(obj) = choice.as_object_mut()
                        {
                            obj.insert("isDefault".to_owned(), Value::Bool(true));
                        }
                        choice
                    })
                    .collect();
                json!({
                    "id": opt.id,
                    "label": label,
                    "type": "select",
                    "options": choices,
                })
            }
        })
        .collect();
    if descriptors.is_empty() {
        Value::Null
    } else {
        json!({ "optionDescriptors": descriptors })
    }
}

fn models_to_wire_json(
    driver_kind: ProviderDriverKind,
    models: &[ProviderModelInfo],
    manifest: Option<&ModelManifest>,
) -> Vec<Value> {
    let manifest_key = manifest_key_for_kind(driver_kind);
    let default_slug = manifest.and_then(|m| m.default_chat_model(manifest_key));
    let has_explicit_default =
        default_slug.is_some_and(|slug| models.iter().any(|model| model.id.trim() == slug));
    models
        .iter()
        .filter(|model| !model.id.trim().is_empty())
        .enumerate()
        .map(|(index, model)| {
            let slug = model.id.trim();
            let manifest_entry = manifest.and_then(|m| m.resolve_model_alias(manifest_key, slug));
            let name = model
                .label
                .as_deref()
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .or_else(|| manifest_entry.map(|entry| entry.name.as_str()))
                .unwrap_or(slug);
            let mut limits = Map::new();
            if let Some(ctx) = model.context_window.filter(|&v| v > 0) {
                limits.insert("contextWindowTokens".to_owned(), json!(ctx));
            }
            if let Some(max_in) = model.max_input_tokens.filter(|&v| v > 0) {
                limits.insert("maxInputTokens".to_owned(), json!(max_in));
            }
            if let Some(max_out) = model.max_output_tokens.filter(|&v| v > 0) {
                limits.insert("maxOutputTokens".to_owned(), json!(max_out));
            }
            if let Some(shared) = model.shared_output_budget {
                limits.insert("sharedOutputBudget".to_owned(), Value::Bool(shared));
            }
            let is_default = if has_explicit_default {
                default_slug == Some(slug)
            } else {
                index == 0
            };
            let capabilities = normalize_manifest_capabilities(driver_kind, model, manifest);
            let mut row = json!({
                "slug": slug,
                "name": name,
                "isCustom": false,
                "isDefault": is_default,
                "capabilities": capabilities,
            });
            if let Some(obj) = row.as_object_mut() {
                if !limits.is_empty() {
                    obj.insert("limits".to_owned(), Value::Object(limits));
                }
                if let Some(entry) = manifest_entry {
                    if !entry.aliases.is_empty() {
                        obj.insert("aliases".to_owned(), json!(entry.aliases));
                    }
                    if let Some(sub) = entry
                        .sub_provider
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        obj.insert("subProvider".to_owned(), Value::String(sub.to_owned()));
                    }
                }
            }
            row
        })
        .collect()
}

/// Applies rich cached provider metadata from Electron 0.1.x / Romulus (`~/.rom/caches/<id>.json`)
/// while preserving live probe health (`installed`, `enabled`, `status`).
fn apply_cached_provider_snapshot(provider: &mut Value, cached: &Value) {
    let Some(obj) = provider.as_object_mut() else {
        return;
    };
    let Some(cache_obj) = cached.as_object() else {
        return;
    };
    let installed = obj
        .get("installed")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    // Hydrate discovered models (including capabilities/optionDescriptors, aliases, limits)
    // whenever the cache has a valid non-empty model list.
    if let Some(cached_models) = cache_obj.get("models").and_then(Value::as_array) {
        let valid_models: Vec<Value> = cached_models
            .iter()
            .filter(|item| {
                item.get("slug")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
                    && item
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty())
            })
            .cloned()
            .collect();
        if !valid_models.is_empty() {
            obj.insert("models".to_owned(), Value::Array(valid_models));
        }
    }

    if installed {
        if let Some(cached_auth) = cache_obj.get("auth").filter(|v| v.is_object())
            && cached_auth.get("status").and_then(Value::as_str) == Some("authenticated")
        {
            obj.insert("auth".to_owned(), cached_auth.clone());
        }
        let missing_version = obj
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_none_or(str::is_empty);
        if missing_version
            && let Some(cached_ver) = cache_obj
                .get("version")
                .and_then(Value::as_str)
                .and_then(extract_clean_version)
        {
            obj.insert("version".to_owned(), Value::String(cached_ver));
        }
    }

    for key in [
        "setup",
        "slashCommands",
        "skills",
        "usageLimits",
        "nativeSessions",
        "configurableProviders",
        "showInteractionModeToggle",
        "supportsConversationRollback",
        "reportsContextWindow",
        "supportedRuntimeModes",
        "continuation",
    ] {
        if let Some(val) = cache_obj.get(key)
            && !val.is_null()
        {
            obj.insert(key.to_owned(), val.clone());
        }
    }
    if obj.get("iconUrl").is_none()
        && let Some(icon_url) = cache_obj
            .get("iconUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
    {
        obj.insert("iconUrl".to_owned(), Value::String(icon_url.to_owned()));
    }
}

pub(crate) fn provider_descriptor_to_server_provider_with_manifest(
    desc: &ProviderDescriptor,
    checked_at: &str,
    manifest: Option<&ModelManifest>,
) -> Value {
    let driver = wire_provider_driver_kind(desc.driver_kind);
    let instance_id = sanitize_provider_slug(&desc.provider_instance_id, driver);
    let display_name = if desc.display_name.trim().is_empty() {
        driver
    } else {
        desc.display_name.trim()
    };
    let version = desc.version.as_deref().and_then(extract_clean_version);
    let supported_modes: Vec<&'static str> = if desc.runtime_modes.is_empty() {
        vec![
            "approval-required",
            "auto-accept-edits",
            "auto",
            "full-access",
        ]
    } else {
        desc.runtime_modes
            .iter()
            .copied()
            .map(wire_provider_runtime_mode)
            .collect()
    };
    let models = models_to_wire_json(desc.driver_kind, &desc.models, manifest);

    let enabled = default_enabled_for_driver(driver);
    let status = if !enabled {
        "disabled"
    } else if desc.available {
        "ready"
    } else {
        "warning"
    };
    let auth_status = if desc.available {
        "authenticated"
    } else {
        "unknown"
    };

    let mut provider = json!({
        "instanceId": instance_id,
        "driver": driver,
        "displayName": display_name,
        "reportsContextWindow": true,
        "supportedRuntimeModes": supported_modes,
        "supportsConversationRollback": false,
        "supportsTextGeneration": true,
        "enabled": enabled,
        "installed": desc.available,
        "version": version,
        "status": status,
        "auth": {
            "status": auth_status,
        },
        "checkedAt": checked_at,
        "availability": "available",
        "models": models,
        "slashCommands": [],
        "skills": [],
    });
    if let Some(obj) = provider.as_object_mut() {
        if let Some(setup) = default_setup_for_driver(driver) {
            obj.insert("setup".to_owned(), setup);
        }
        if !desc.available
            && let Some(reason) = desc
                .constraints
                .iter()
                .rev()
                .map(|s| s.trim())
                .find(|s| !s.is_empty())
        {
            obj.insert("message".to_owned(), Value::String(reason.to_owned()));
        }
    }
    provider
}

#[cfg(test)]
pub(crate) fn provider_descriptor_to_server_provider(
    desc: &ProviderDescriptor,
    checked_at: &str,
) -> Value {
    provider_descriptor_to_server_provider_with_manifest(desc, checked_at, None)
}

fn driver_kind_from_wire(driver: &str) -> ProviderDriverKind {
    match driver {
        "claudeAgent" | "claude" => ProviderDriverKind::Claude,
        "codex" => ProviderDriverKind::Codex,
        "cursor" => ProviderDriverKind::Cursor,
        "opencode" => ProviderDriverKind::OpenCode,
        "grok" => ProviderDriverKind::Grok,
        "antigravity" => ProviderDriverKind::Antigravity,
        "kiro" => ProviderDriverKind::Kiro,
        "pi" => ProviderDriverKind::Pi,
        "muse" => ProviderDriverKind::Muse,
        "fx" => ProviderDriverKind::Fx,
        "acpRegistry" => ProviderDriverKind::AcpRegistry,
        "acpLocal" => ProviderDriverKind::AcpLocal,
        _ => ProviderDriverKind::AcpRegistry,
    }
}

fn candidate_binaries_for_configured_instance(
    driver: &str,
    cfg: &Value,
) -> (Option<PathBuf>, Vec<String>) {
    let inner = cfg.get("config");
    let explicit_binary = inner
        .and_then(|c| c.get("binaryPath").or_else(|| c.get("command")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    if explicit_binary.is_some() {
        return (explicit_binary, Vec::new());
    }
    let mut candidates = Vec::new();
    let agent_id = inner
        .and_then(|c| c.get("agentId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(dist) = inner.and_then(|c| c.get("distribution")) {
        for key in ["binary", "command", "executable", "npx", "uvx"] {
            if let Some(val) = dist.get(key).and_then(Value::as_str) {
                let trimmed = val.trim();
                if !trimmed.is_empty() && !candidates.iter().any(|c| c == trimmed) {
                    candidates.push(trimmed.to_owned());
                }
            }
        }
    }

    if let Some(agent_id) = agent_id {
        if agent_id.eq_ignore_ascii_case("mistral-vibe") || agent_id.contains("vibe") {
            for bin in ["vibe-acp", "vibe"] {
                if !candidates.iter().any(|c| c == bin) {
                    candidates.push(bin.to_owned());
                }
            }
        }
        if !candidates.iter().any(|c| c == agent_id) {
            candidates.push(agent_id.to_owned());
        }
    } else {
        let default_bin = match driver {
            "claudeAgent" => Some("claude"),
            "codex" => Some("codex"),
            "cursor" => Some("cursor-agent"),
            "opencode" => Some("opencode"),
            "grok" => Some("grok"),
            "antigravity" => Some("antigravity"),
            "kiro" => Some("kiro-cli"),
            "pi" => Some("pi"),
            "muse" => Some("muse"),
            "fx" => Some("fx"),
            _ => None,
        };
        if let Some(bin) = default_bin {
            candidates.push(bin.to_owned());
        }
    }
    (None, candidates)
}

async fn probe_custom_instance_binary(
    driver: &str,
    cfg: &Value,
    home_roots: &[PathBuf],
) -> (bool, Option<String>, Option<String>) {
    let kind = driver_kind_from_wire(driver);
    let (explicit, candidates) = candidate_binaries_for_configured_instance(driver, cfg);
    let agent_id = cfg
        .get("config")
        .and_then(|c| c.get("agentId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let resolver = if let Some(path) = explicit {
        BinaryResolver::new(path.to_string_lossy().into_owned()).with_explicit_path(path)
    } else if let Some((first, rest)) = candidates.split_first() {
        let mut r = BinaryResolver::new(first.clone());
        for candidate in rest {
            r = r.with_candidate(candidate.clone());
        }
        if driver == "antigravity"
            && let Some(managed) = resolve_managed_antigravity_binary_in(home_roots)
        {
            r = r.with_managed_path(managed);
        } else if let Some(agent_id) = agent_id {
            let name_refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
            if let Some(managed) = resolve_managed_tool_binary_in(home_roots, agent_id, &name_refs)
            {
                r = r.with_managed_path(managed);
            }
        }
        r
    } else {
        return (false, None, Some("CLI not detected on PATH.".to_owned()));
    };
    match resolver.resolve() {
        Ok(path) => {
            let raw_version = read_version(kind, &path, &["--version".to_owned()]).await;
            let version = raw_version.as_deref().and_then(extract_clean_version);
            (true, version, None)
        }
        Err(err) => (false, None, Some(err.to_string())),
    }
}

fn apply_instance_settings_overlay(provider: &mut Value, driver: &str, cfg: &Value) {
    let enabled = resolve_instance_enabled(driver, Some(cfg));
    let Some(obj) = provider.as_object_mut() else {
        return;
    };
    let installed = obj
        .get("installed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    obj.insert("enabled".to_owned(), Value::Bool(enabled));
    let next_status = if !enabled {
        "disabled"
    } else if installed {
        "ready"
    } else {
        "warning"
    };
    obj.insert("status".to_owned(), Value::String(next_status.to_owned()));
    if installed && enabled {
        obj.remove("message");
    }
    if let Some(name) = cfg
        .get("displayName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        obj.insert("displayName".to_owned(), Value::String(name.to_owned()));
    }
    if let Some(color) = cfg
        .get("accentColor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        obj.insert("accentColor".to_owned(), Value::String(color.to_owned()));
    }
    if let Some(icon_url) = cfg
        .get("config")
        .and_then(|c| c.get("registryIconUrl"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && (s.starts_with("https://") || s.starts_with("http://")))
    {
        obj.insert("iconUrl".to_owned(), Value::String(icon_url.to_owned()));
    }
}

async fn build_server_providers(
    services: &ServerServices,
    settings: &Value,
    checked_at: &str,
) -> Vec<Value> {
    let home_roots = home_roots_for_services(services);
    let manifest = services.providers.manifest();
    let raw_providers = services.providers.probe_all_with_models().await;
    let mut providers: Vec<Value> = raw_providers
        .iter()
        .map(|desc| {
            provider_descriptor_to_server_provider_with_manifest(desc, checked_at, manifest)
        })
        .collect();

    // Ensure managed Antigravity binaries inside `<state_dir>/../tools/antigravity-acp` are
    // detected even when `ROM_HOME` differs from `~/.rom` (e.g. custom profile or tests).
    if let Some(managed_agy) = resolve_managed_antigravity_binary_in(&home_roots)
        && let Some(agy) = providers
            .iter_mut()
            .find(|entry| entry.get("driver").and_then(Value::as_str) == Some("antigravity"))
        && agy.get("installed").and_then(Value::as_bool) != Some(true)
    {
        let raw_version = read_version(
            ProviderDriverKind::Antigravity,
            &managed_agy,
            &["--version".to_owned()],
        )
        .await;
        let version = raw_version.as_deref().and_then(extract_clean_version);
        if let Some(obj) = agy.as_object_mut() {
            obj.insert("installed".to_owned(), Value::Bool(true));
            obj.insert(
                "version".to_owned(),
                version.map_or(Value::Null, Value::String),
            );
            obj.insert("auth".to_owned(), json!({ "status": "authenticated" }));
            obj.remove("message");
            let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            obj.insert(
                "status".to_owned(),
                Value::String(if enabled { "ready" } else { "disabled" }.to_owned()),
            );
        }
    }

    if let Some(instances_map) = settings.get("providerInstances").and_then(Value::as_object) {
        for (raw_id, cfg) in instances_map {
            let Some(driver) = cfg
                .get("driver")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let instance_id = sanitize_provider_slug(raw_id, driver);
            let has_custom_binary = cfg
                .get("config")
                .and_then(|c| c.get("binaryPath").or_else(|| c.get("command")))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());

            if let Some(existing) = providers.iter_mut().find(|entry| {
                entry
                    .get("instanceId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id == instance_id)
            }) {
                if has_custom_binary {
                    let (installed, version, message) =
                        probe_custom_instance_binary(driver, cfg, &home_roots).await;
                    if let Some(obj) = existing.as_object_mut() {
                        obj.insert("installed".to_owned(), Value::Bool(installed));
                        obj.insert(
                            "version".to_owned(),
                            version.map_or(Value::Null, Value::String),
                        );
                        obj.insert(
                            "auth".to_owned(),
                            json!({
                                "status": if installed { "authenticated" } else { "unknown" }
                            }),
                        );
                        if let Some(msg) = message {
                            obj.insert("message".to_owned(), Value::String(msg));
                        } else {
                            obj.remove("message");
                        }
                    }
                }
                apply_instance_settings_overlay(existing, driver, cfg);
                continue;
            }

            // Extra or ACP-registry configured instance (e.g. `acpRegistry_mistral_vibe`).
            let mut base = providers
                .iter()
                .find(|entry| entry.get("driver").and_then(Value::as_str) == Some(driver))
                .cloned();

            let mut provider = if let Some(mut cloned) = base.take() {
                if let Some(obj) = cloned.as_object_mut() {
                    obj.insert("instanceId".to_owned(), Value::String(instance_id.clone()));
                }
                if has_custom_binary {
                    let (installed, version, message) =
                        probe_custom_instance_binary(driver, cfg, &home_roots).await;
                    if let Some(obj) = cloned.as_object_mut() {
                        obj.insert("installed".to_owned(), Value::Bool(installed));
                        obj.insert(
                            "version".to_owned(),
                            version.map_or(Value::Null, Value::String),
                        );
                        obj.insert(
                            "auth".to_owned(),
                            json!({
                                "status": if installed { "authenticated" } else { "unknown" }
                            }),
                        );
                        if let Some(msg) = message {
                            obj.insert("message".to_owned(), Value::String(msg));
                        } else {
                            obj.remove("message");
                        }
                    }
                }
                cloned
            } else {
                let (installed, version, message) =
                    probe_custom_instance_binary(driver, cfg, &home_roots).await;
                let kind = driver_kind_from_wire(driver);
                let manifest_models = services.providers.manifest_models_for(kind);
                let models = models_to_wire_json(kind, &manifest_models, manifest);
                let display_name = cfg
                    .get("displayName")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(driver);
                let mut row = json!({
                    "instanceId": instance_id,
                    "driver": driver,
                    "displayName": display_name,
                    "reportsContextWindow": true,
                    "supportedRuntimeModes": [
                        "approval-required",
                        "auto-accept-edits",
                        "auto",
                        "full-access"
                    ],
                    "supportsConversationRollback": false,
                    "supportsTextGeneration": true,
                    "enabled": true,
                    "installed": installed,
                    "version": version,
                    "status": if installed { "ready" } else { "warning" },
                    "auth": {
                        "status": if installed { "authenticated" } else { "unknown" },
                    },
                    "checkedAt": checked_at,
                    "availability": "available",
                    "models": models,
                    "slashCommands": [],
                    "skills": [],
                });
                if let Some(obj) = row.as_object_mut() {
                    if let Some(setup) = default_setup_for_driver(driver) {
                        obj.insert("setup".to_owned(), setup);
                    }
                    if !installed && let Some(msg) = message {
                        obj.insert("message".to_owned(), Value::String(msg));
                    }
                }
                row
            };

            apply_instance_settings_overlay(&mut provider, driver, cfg);
            providers.push(provider);
        }
    }

    // Hydrate every provider with rich Electron 0.1.x / Romulus cached metadata (models,
    // reasoning optionDescriptors, auth details, setup, slash commands, skills, usageLimits).
    for provider in &mut providers {
        let Some(instance_id) = provider
            .get("instanceId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        if let Some(cached) = read_cached_provider_snapshot(&home_roots, &instance_id) {
            apply_cached_provider_snapshot(provider, &cached);
        }
        // Guarantee Antigravity always advertises its setup block so the UI never displays
        // "Update required — Update this environment to manage Antigravity."
        if provider.get("driver").and_then(Value::as_str) == Some("antigravity")
            && provider.get("setup").is_none()
            && let Some(obj) = provider.as_object_mut()
            && let Some(setup) = default_setup_for_driver("antigravity")
        {
            obj.insert("setup".to_owned(), setup);
        }
    }

    // Refresh live quota windows for providers that expose usage limits locally
    // (Antigravity, Codex, Claude Code). Providers without quota APIs are never probed.
    crate::ws::usage_limits::hydrate_live_usage_limits(
        services,
        settings,
        &home_roots,
        &mut providers,
        false,
        None,
    )
    .await;

    providers
}

fn filter_resolved_keybindings(entries: Vec<Value>) -> Vec<Value> {
    entries
        .into_iter()
        .filter(|entry| {
            entry
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(|cmd| !cmd.trim().is_empty())
                && entry.get("shortcut").is_some_and(Value::is_object)
        })
        .collect()
}

const PROVIDER_PROBE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(15);

fn provider_instances_fingerprint(settings: &Value) -> String {
    settings
        .get("providerInstances")
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_default()
}

/// Coalesces concurrent provider probes and serves fresh results within `PROVIDER_PROBE_CACHE_TTL`
/// so startup/config subscribers never spawn duplicate waves of CLI subprocesses.
async fn get_or_probe_server_providers(
    services: &ServerServices,
    settings: &Value,
    checked_at: &str,
    force_refresh: bool,
) -> Vec<Value> {
    let fingerprint = provider_instances_fingerprint(settings);
    let mut cache = services.provider_probe_cache.lock().await;
    if !force_refresh
        && let Some(cached) = cache.as_ref()
        && cached.settings_fingerprint == fingerprint
        && cached.probed_at.elapsed() < PROVIDER_PROBE_CACHE_TTL
    {
        return cached.providers.clone();
    }
    let providers = build_server_providers(services, settings, checked_at).await;
    *cache = Some(crate::state::CachedProviderSnapshot {
        settings_fingerprint: fingerprint,
        probed_at: std::time::Instant::now(),
        providers: providers.clone(),
    });
    providers
}

pub(crate) async fn server_get_config(services: &ServerServices) -> ServerResult<Value> {
    let checked_at = iso8601(Utc::now());
    let raw_settings = read_settings(services)?;
    let providers =
        get_or_probe_server_providers(services, &raw_settings, &checked_at, false).await;
    let settings = redact_settings_secrets(&raw_settings);
    let keybindings = filter_resolved_keybindings(read_keybindings(services)?);
    let speech_caps = SpeechPlatformCapabilities::detect();
    let speech_models = services.speech_models.list_models().unwrap_or_default();
    let cwd = std::env::current_dir()
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| {
            let fallback = services.config.state_dir.to_string_lossy().into_owned();
            if fallback.trim().is_empty() {
                ".".to_owned()
            } else {
                fallback
            }
        });
    let keybindings_path = services
        .config
        .state_dir
        .join(KEYBINDINGS_FILE_NAME)
        .to_string_lossy()
        .into_owned();
    let logs_dir = services
        .config
        .state_dir
        .join("logs")
        .to_string_lossy()
        .into_owned();

    let available_editors = detect_available_editors(services.config.in_memory);
    Ok(json!({
        "environment": crate::http::endpoints::build_environment_descriptor(services),
        "auth": crate::http::auth::server_auth_descriptor_from_config(&services.config),
        "cwd": cwd,
        "keybindingsConfigPath": keybindings_path,
        "keybindings": keybindings,
        "issues": [],
        "providers": providers,
        "availableEditors": available_editors,
        "observability": {
            "logsDirectoryPath": logs_dir,
            "localTracingEnabled": true,
            "otlpTracesEnabled": false,
            "otlpMetricsEnabled": false,
            "otlpLogsEnabled": false,
        },
        "settings": settings,
        "serverTime": checked_at,
        "environmentId": services.identity.environment_id(),
        "version": env!("CARGO_PKG_VERSION"),
        "stateDir": services.config.state_dir.to_string_lossy(),
        "startedAt": iso8601(services.started_at),
        "speech": {
            "capabilities": speech_caps,
            "models": speech_models,
        },
        "telemetry": {
            "enabled": false,
            "localTracesOnly": true,
        },
    }))
}

pub(crate) fn server_get_settings(services: &ServerServices) -> ServerResult<Value> {
    Ok(redact_settings_secrets(&read_settings(services)?))
}

pub(crate) async fn server_update_settings(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let patch = payload
        .get("patch")
        .or_else(|| payload.get("settings"))
        .unwrap_or(payload);
    let mut current = read_settings(services)?;
    if patch.is_object() {
        merge_json_patch(&mut current, patch);
    }

    let mut providers_changed = patch
        .as_object()
        .is_some_and(|obj| obj.contains_key("providerInstances") || obj.contains_key("providers"));

    if let Some(mutation) = payload
        .get("providerInstanceMutation")
        .and_then(Value::as_object)
    {
        providers_changed = true;
        let operation = mutation
            .get("operation")
            .and_then(Value::as_str)
            .unwrap_or("");
        if let Some(instance_id) = mutation
            .get("instanceId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(root) = current.as_object_mut()
        {
            let instances = root
                .entry("providerInstances".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !instances.is_object() {
                *instances = Value::Object(Map::new());
            }
            if let Some(map) = instances.as_object_mut() {
                match operation {
                    "remove" => {
                        map.remove(instance_id);
                    }
                    "create" | "upsert" => {
                        if let Some(instance) = mutation.get("instance") {
                            map.insert(instance_id.to_owned(), instance.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    write_settings(services, &current)?;
    let redacted = redact_settings_secrets(&current);
    let _ = services.config_events.send(json!({
        "version": 1,
        "type": "settingsUpdated",
        "payload": {
            "settings": redacted,
        },
    }));

    if providers_changed {
        let checked_at = iso8601(Utc::now());
        let providers = get_or_probe_server_providers(services, &current, &checked_at, true).await;
        let _ = services.config_events.send(json!({
            "version": 1,
            "type": "providerStatuses",
            "payload": {
                "providers": providers,
            },
        }));
    }

    Ok(redacted)
}

pub(crate) fn server_upsert_keybinding(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let command = req_str(payload, &["command", "id"], "command")?;
    let mut bindings = read_keybindings(services)?;
    bindings.retain(|entry| entry.get("command").and_then(Value::as_str) != Some(command));
    bindings.push(payload.clone());
    write_keybindings(services, &bindings)?;
    let resolved = filter_resolved_keybindings(bindings.clone());
    let _ = services.config_events.send(json!({
        "version": 1,
        "type": "keybindingsUpdated",
        "payload": {
            "keybindings": resolved,
            "issues": [],
        },
    }));
    Ok(json!({ "keybindings": bindings, "issues": [] }))
}

pub(crate) fn server_remove_keybinding(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let command = req_str(payload, &["command", "id"], "command")?;
    let mut bindings = read_keybindings(services)?;
    let before = bindings.len();
    bindings.retain(|entry| entry.get("command").and_then(Value::as_str) != Some(command));
    write_keybindings(services, &bindings)?;
    let resolved = filter_resolved_keybindings(bindings.clone());
    let _ = services.config_events.send(json!({
        "version": 1,
        "type": "keybindingsUpdated",
        "payload": {
            "keybindings": resolved,
            "issues": [],
        },
    }));
    Ok(json!({
        "removed": bindings.len() != before,
        "keybindings": bindings,
        "issues": [],
    }))
}

pub(crate) fn server_probe(services: &ServerServices) -> Value {
    let now = Utc::now();
    let uptime_seconds = (now - services.started_at).num_seconds().max(0);
    json!({
        "ok": true,
        "environmentId": services.identity.environment_id(),
        "version": env!("CARGO_PKG_VERSION"),
        "startedAt": iso8601(services.started_at),
        "uptimeSeconds": uptime_seconds,
    })
}

pub(crate) async fn server_refresh_providers(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let checked_at = iso8601(Utc::now());
    let settings = read_settings(services)?;
    let limits_only = opt_bool(payload, &["limitsOnly"]).unwrap_or(false);
    let target_instance_id = opt_str(payload, &["instanceId"]).map(str::to_owned);

    if let Some(ref target) = target_instance_id {
        services.usage_limits_cache.remove(target);
    } else {
        services.usage_limits_cache.clear();
    }

    let providers = if limits_only {
        let mut providers =
            get_or_probe_server_providers(services, &settings, &checked_at, false).await;
        let home_roots = home_roots_for_services(services);
        crate::ws::usage_limits::hydrate_live_usage_limits(
            services,
            &settings,
            &home_roots,
            &mut providers,
            true,
            target_instance_id.as_deref(),
        )
        .await;
        let mut cache = services.provider_probe_cache.lock().await;
        if let Some(entry) = cache.as_mut() {
            entry.providers = providers.clone();
        }
        providers
    } else {
        get_or_probe_server_providers(services, &settings, &checked_at, true).await
    };

    let _ = services.config_events.send(json!({
        "version": 1,
        "type": "providerStatuses",
        "payload": {
            "providers": providers,
        },
    }));
    Ok(json!({ "providers": providers }))
}

pub(crate) async fn server_update_provider(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let mut settings = read_settings(services)?;
    let provider_id = opt_str(
        payload,
        &["instanceId", "providerInstanceId", "providerId", "provider"],
    )
    .unwrap_or("default");
    if let Some(root) = settings.as_object_mut() {
        let providers_map = root
            .entry("providers".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(obj) = providers_map.as_object_mut() {
            obj.insert(provider_id.to_owned(), payload.clone());
        }
    }
    write_settings(services, &settings)?;
    let checked_at = iso8601(Utc::now());
    let providers = get_or_probe_server_providers(services, &settings, &checked_at, true).await;
    let _ = services.config_events.send(json!({
        "version": 1,
        "type": "providerStatuses",
        "payload": {
            "providers": providers,
        },
    }));
    Ok(json!({
        "ok": true,
        "providerInstanceId": provider_id,
        "providers": providers,
    }))
}

pub(crate) async fn server_list_text_generator_models(
    services: &ServerServices,
) -> ServerResult<Value> {
    let mut models = Vec::new();
    let manifest = services
        .providers
        .manifest()
        .cloned()
        .or_else(|| ModelManifest::bundled().ok());
    if let Some(manifest) = manifest {
        for key in manifest.provider_keys() {
            for model in manifest.provider_models(key) {
                models.push(json!({
                    "provider": key,
                    "id": model.id,
                    "label": model.label,
                    "supportsImages": model.supports_images,
                    "supportsStreaming": model.supports_streaming,
                    "contextWindow": model.context_window,
                    "maxInputTokens": model.max_input_tokens,
                    "maxOutputTokens": model.max_output_tokens,
                    "sharedOutputBudget": model.shared_output_budget,
                }));
            }
        }
    }
    Ok(json!({ "models": models }))
}

pub(crate) async fn server_get_provider_runtime_mode_limits(
    _services: &ServerServices,
) -> ServerResult<Value> {
    Ok(json!({ "limits": [] }))
}

/// Computes the canonical shared endpoint identity for an HTTP usage-quota source.
///
/// Only anonymous bare HTTP/HTTPS URLs (no query string and no management key/token) are shared
/// across environments, because tokens or query parameters can scope the returned dataset and
/// must never be leaked to clients.
pub(crate) fn canonical_shared_quota_endpoint(
    kind: &str,
    raw_url: Option<&str>,
    has_management_key: bool,
) -> Option<String> {
    if kind != "http" || has_management_key {
        return None;
    }
    let parsed = url::Url::parse(raw_url?.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if parsed.query().is_some() || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    let mut endpoint = format!("{}://{}", parsed.scheme(), host);
    if let Some(port) = parsed.port() {
        endpoint.push(':');
        endpoint.push_str(&port.to_string());
    }
    endpoint.push_str(parsed.path());
    Some(endpoint)
}

/// Deduplicates usage-quota sources shared across multiple environments so each shared source
/// appears once with its freshest snapshot.
pub(crate) fn deduplicate_quota_sources(entries: &[Value]) -> Vec<Value> {
    use std::collections::{BTreeMap, BTreeSet};

    struct EntryState {
        source: Value,
        checked_at: String,
        environment_labels: BTreeSet<String>,
    }

    let mut all_envs: BTreeSet<String> = BTreeSet::new();
    for entry in entries {
        if let Some(env_id) = entry.get("environmentId").and_then(Value::as_str) {
            all_envs.insert(env_id.to_owned());
        }
    }

    let mut by_key: BTreeMap<String, EntryState> = BTreeMap::new();
    for entry in entries {
        let env_id = entry
            .get("environmentId")
            .and_then(Value::as_str)
            .unwrap_or("local");
        let env_label = entry
            .get("environmentLabel")
            .and_then(Value::as_str)
            .unwrap_or(env_id);
        let source_id = entry.get("id").and_then(Value::as_str).unwrap_or("default");
        let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("http");
        let has_management_key = entry
            .get("managementKey")
            .and_then(Value::as_str)
            .is_some_and(|key| !key.trim().is_empty());
        let endpoint = entry
            .get("endpoint")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                canonical_shared_quota_endpoint(
                    kind,
                    entry.get("url").and_then(Value::as_str),
                    has_management_key,
                )
            });
        let key = endpoint
            .as_deref()
            .map(|ep| format!("shared:{kind}:{ep}"))
            .unwrap_or_else(|| format!("{env_id}:{source_id}"));
        let checked_at = entry
            .get("checkedAt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();

        let mut sanitized = entry.clone();
        if let Some(obj) = sanitized.as_object_mut() {
            obj.remove("managementKey");
            if let Some(ep) = endpoint {
                obj.insert("endpoint".to_owned(), Value::String(ep));
            }
        }

        match by_key.get_mut(&key) {
            Some(existing) => {
                existing.environment_labels.insert(env_label.to_owned());
                if checked_at > existing.checked_at {
                    existing.checked_at = checked_at;
                    existing.source = sanitized;
                }
            }
            None => {
                let mut labels = BTreeSet::new();
                labels.insert(env_label.to_owned());
                by_key.insert(
                    key,
                    EntryState {
                        source: sanitized,
                        checked_at,
                        environment_labels: labels,
                    },
                );
            }
        }
    }

    let multi_env = all_envs.len() > 1;
    by_key
        .into_iter()
        .map(|(key, mut state)| {
            if let Some(obj) = state.source.as_object_mut() {
                obj.insert("key".to_owned(), Value::String(key));
                if multi_env
                    && state.environment_labels.len() == 1
                    && let Some(only_env) = state.environment_labels.iter().next()
                    && let Some(base_label) = obj.get("label").and_then(Value::as_str)
                {
                    let prefixed = format!("{only_env} · {base_label}");
                    obj.insert("label".to_owned(), Value::String(prefixed));
                }
            }
            state.source
        })
        .collect()
}

pub(crate) fn server_get_usage_summary(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let settings = read_settings(services)?;
    let mut raw_sources: Vec<Value> = payload
        .get("sources")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Some(configured) = settings.get("usageLimitSources").and_then(Value::as_array) {
        for source in configured {
            let mut item = source.clone();
            if let Some(obj) = item.as_object_mut() {
                obj.entry("environmentId".to_owned()).or_insert_with(|| {
                    Value::String(services.identity.environment_id().to_owned())
                });
            }
            raw_sources.push(item);
        }
    }
    let sources = deduplicate_quota_sources(&raw_sources);
    let now = Utc::now();
    let since = now - usage_window(USAGE_WINDOWS[USAGE_WINDOW_COUNT - 1].1);
    let turns = services
        .storage
        .read(|conn| projections::list_turns_completed_since(conn, &iso8601(since)))?;
    let registered: Vec<(String, String)> = services
        .providers
        .list()
        .iter()
        .map(|adapter| {
            (
                adapter.provider_instance_id().to_owned(),
                adapter.driver_kind().as_str().to_owned(),
            )
        })
        .collect();
    Ok(json!({
        "providers": summarize_provider_usage(&turns, &registered, now),
        "sources": sources,
        "localOnly": true,
        "updatedAt": iso8601(now),
    }))
}

/// Number of rolling usage windows.
const USAGE_WINDOW_COUNT: usize = 3;

/// Rolling windows local usage is totalled over, as `(label, seconds)`, narrowest first.
const USAGE_WINDOWS: [(&str, i64); USAGE_WINDOW_COUNT] = [
    ("5h", 5 * 60 * 60),
    ("weekly", 7 * 24 * 60 * 60),
    ("monthly", 30 * 24 * 60 * 60),
];

fn usage_window(seconds: i64) -> TimeDelta {
    TimeDelta::seconds(seconds)
}

/// Token totals over a set of finished turns.
#[derive(Debug, Default, Clone, Copy)]
struct TokenTally {
    turns: u64,
    input: u64,
    cached: u64,
    cache_creation: u64,
    output: u64,
    reasoning: u64,
}

impl TokenTally {
    fn add(&mut self, usage: Option<&TurnTokenUsage>) {
        self.turns += 1;
        if let Some(usage) = usage {
            self.input = self.input.saturating_add(usage.input_tokens);
            self.cached = self
                .cached
                .saturating_add(usage.cached_input_tokens.unwrap_or_default());
            self.cache_creation = self
                .cache_creation
                .saturating_add(usage.cache_creation_tokens.unwrap_or_default());
            self.output = self.output.saturating_add(usage.output_tokens);
            self.reasoning = self
                .reasoning
                .saturating_add(usage.reasoning_tokens.unwrap_or_default());
        }
    }

    fn to_json(self) -> Value {
        json!({
            "turns": self.turns,
            "inputTokens": self.input,
            "cachedInputTokens": self.cached,
            "cacheCreationTokens": self.cache_creation,
            "outputTokens": self.output,
            "reasoningTokens": self.reasoning,
            "totalTokens": self.input.saturating_add(self.output),
        })
    }
}

/// The latest finished turn seen for one provider.
#[derive(Debug)]
struct LatestTurn {
    completed_at: chrono::DateTime<Utc>,
    status: String,
    model: Option<String>,
}

/// Local usage aggregates for one provider instance.
#[derive(Debug, Default)]
struct ProviderUsage {
    driver: Option<String>,
    windows: [TokenTally; USAGE_WINDOW_COUNT],
    completed: u64,
    failed: u64,
    interrupted: u64,
    timed_output_tokens: u64,
    output_ms: u64,
    first_output_ms_total: u64,
    first_output_samples: u64,
    latest: Option<LatestTurn>,
}

impl ProviderUsage {
    fn to_json(&self, provider_instance_id: &str) -> Value {
        let monthly = self.windows[USAGE_WINDOW_COUNT - 1];
        let health = match &self.latest {
            None => "idle",
            Some(latest) if latest.status == "failed" => "failing",
            Some(_) => "ok",
        };
        let ratio = |numerator: u64, denominator: u64| {
            (denominator > 0).then(|| numerator as f64 / denominator as f64)
        };
        json!({
            "providerInstanceId": provider_instance_id,
            "driver": self.driver,
            "activeModel": self.latest.as_ref().and_then(|latest| latest.model.clone()),
            "lastTurnAt": self.latest.as_ref().map(|latest| iso8601(latest.completed_at)),
            "health": {
                "status": health,
                "completedTurns": self.completed,
                "failedTurns": self.failed,
                "interruptedTurns": self.interrupted,
            },
            "totals": monthly.to_json(),
            "cacheHitRate": ratio(monthly.cached, monthly.input),
            "throughput": {
                "outputTokensPerSecond": ratio(self.timed_output_tokens.saturating_mul(1000), self.output_ms),
                "averageFirstOutputMs": ratio(self.first_output_ms_total, self.first_output_samples),
            },
            "localWindows": USAGE_WINDOWS
                .iter()
                .zip(self.windows.iter())
                .map(|((label, seconds), tally)| {
                    let mut entry = tally.to_json();
                    if let Some(object) = entry.as_object_mut() {
                        object.insert("window".to_owned(), json!(label));
                        object.insert("durationSeconds".to_owned(), json!(seconds));
                    }
                    entry
                })
                .collect::<Vec<_>>(),
            // No provider CLI reports its quota windows to Romulus locally, so none are shown;
            // quota numbers are never estimated.
            "windowsSupported": false,
            "windows": [],
        })
    }
}

/// Aggregates finished turns into per-provider local usage, including idle registered providers.
///
/// Every number comes from turns recorded on this machine: token counts the provider reported
/// and timing measured locally. Turns older than the widest window are ignored.
pub(crate) fn summarize_provider_usage(
    turns: &[projections::Turn],
    registered: &[(String, String)],
    now: chrono::DateTime<Utc>,
) -> Vec<Value> {
    use std::collections::BTreeMap;

    let mut by_provider: BTreeMap<String, ProviderUsage> = BTreeMap::new();
    for (provider_instance_id, driver) in registered {
        by_provider
            .entry(provider_instance_id.clone())
            .or_default()
            .driver = Some(driver.clone());
    }
    for turn in turns {
        let Some(completed_at) = turn
            .completed_at
            .as_deref()
            .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
            .map(|instant| instant.with_timezone(&Utc))
        else {
            continue;
        };
        let age = now.signed_duration_since(completed_at);
        if age > usage_window(USAGE_WINDOWS[USAGE_WINDOW_COUNT - 1].1) {
            continue;
        }
        let key = usage_provider_key(turn, registered);
        let payload = parse_json_str(&turn.payload_json, json!({}));
        let usage = opt_typed::<TurnTokenUsage>(&payload, &[usage_keys::TURN_TOKEN_USAGE_KEY]);
        let timing = opt_typed::<TurnTiming>(&payload, &[usage_keys::TURN_TIMING_KEY]);
        let entry = by_provider.entry(key).or_default();
        if entry.driver.is_none() {
            entry.driver = Some(turn.provider.clone());
        }
        for (tally, (_, seconds)) in entry.windows.iter_mut().zip(USAGE_WINDOWS.iter()) {
            if age <= usage_window(*seconds) {
                tally.add(usage.as_ref());
            }
        }
        match turn.status.as_str() {
            "completed" => entry.completed += 1,
            "failed" => entry.failed += 1,
            "interrupted" | "cancelled" => entry.interrupted += 1,
            _ => {}
        }
        if let Some(timing) = timing {
            if let (Some(usage), Some(output_ms)) = (usage, timing.output_ms.filter(|ms| *ms > 0)) {
                entry.timed_output_tokens = entry
                    .timed_output_tokens
                    .saturating_add(usage.output_tokens);
                entry.output_ms = entry.output_ms.saturating_add(output_ms);
            }
            if let Some(first_output_ms) = timing.first_output_ms {
                entry.first_output_ms_total =
                    entry.first_output_ms_total.saturating_add(first_output_ms);
                entry.first_output_samples += 1;
            }
        }
        if entry
            .latest
            .as_ref()
            .is_none_or(|latest| latest.completed_at <= completed_at)
        {
            entry.latest = Some(LatestTurn {
                completed_at,
                status: turn.status.clone(),
                model: opt_str(&payload, &[usage_keys::TURN_MODEL_KEY]).map(str::to_owned),
            });
        }
    }
    by_provider
        .iter()
        .map(|(provider_instance_id, usage)| usage.to_json(provider_instance_id))
        .collect()
}

/// The provider instance a turn counts against: its own instance, else the driver's default one.
fn usage_provider_key(turn: &projections::Turn, registered: &[(String, String)]) -> String {
    if let Some(instance) = turn
        .provider_instance_id
        .as_deref()
        .filter(|instance| !instance.trim().is_empty())
    {
        return instance.to_owned();
    }
    let default_instance = format!("{}:default", turn.provider);
    if registered.iter().any(|(id, _)| *id == default_instance) {
        default_instance
    } else {
        turn.provider.clone()
    }
}

pub(crate) fn server_get_host_resources(services: &ServerServices) -> Value {
    let snapshot = services.monitor.lock().sample_host();
    services.resource_history.lock().record(snapshot.clone());
    let cpu_count = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let cpu_util = (f64::from(snapshot.cpu_usage_percent) / 100.0).clamp(0.0, 1.0);
    let available_mem = snapshot
        .total_memory_bytes
        .saturating_sub(snapshot.used_memory_bytes);
    json!({
        "sampledAt": snapshot.sampled_at.timestamp_millis().max(0),
        "cpuUtilization": cpu_util,
        "cpuCount": cpu_count,
        "availableMemoryBytes": available_mem,
        "totalMemoryBytes": snapshot.total_memory_bytes,
        "usedMemoryBytes": snapshot.used_memory_bytes,
        "processCount": snapshot.process_count,
    })
}

pub(crate) fn server_get_resource_telemetry_snapshot(services: &ServerServices) -> Value {
    let now = iso8601(Utc::now());
    let host = services.monitor.lock().sample_host();
    services.resource_history.lock().record(host.clone());
    let zero_group = json!({
        "processCount": 0,
        "currentCpuPercent": 0.0,
        "cpuTimeMs": 0,
        "currentRssBytes": 0,
        "peakRssBytes": 0,
        "ioReadBytes": 0,
        "ioWriteBytes": 0,
        "ioReadBytesPerSecond": 0.0,
        "ioWriteBytesPerSecond": 0.0,
        "processStarts": 0,
        "processExits": 0,
    });
    let power_source = match std::env::consts::OS {
        "windows" => "node-windows",
        "linux" => "node-linux",
        "macos" => "node-macos-native",
        _ => "unknown",
    };
    json!({
        "readAt": &now,
        "sampleIntervalMs": 5000,
        "processes": [],
        "groups": {
            "backend": &zero_group,
            "electron": &zero_group,
            "monitor": &zero_group,
            "allT3": &zero_group,
        },
        "power": {
            "source": power_source,
            "idle": "false",
            "idleSeconds": Value::Null,
            "locked": "false",
            "suspended": false,
            "onBattery": "unknown",
            "lowPowerMode": "unknown",
            "thermalState": "nominal",
            "stale": false,
            "updatedAt": &now,
        },
        "speedLimitPercent": { "_tag": "None" },
        "attribution": {
            "readAt": &now,
            "entries": [],
        },
        "health": {
            "native": {
                "status": "healthy",
                "lastSampleAt": { "_tag": "Some", "value": &now },
                "lastError": { "_tag": "None" },
            },
            "desktop": {
                "status": "unavailable",
                "lastSampleAt": { "_tag": "None" },
                "lastError": { "_tag": "None" },
            },
            "sidecarVersion": { "_tag": "Some", "value": env!("CARGO_PKG_VERSION") },
            "sidecarPid": { "_tag": "Some", "value": std::process::id().max(1) },
            "restartCount": 0,
            "collectionDurationMicros": 0,
            "scannedProcessCount": host.process_count,
            "retainedProcessCount": 0,
            "inaccessibleProcessCount": 0,
        },
    })
}

pub(crate) fn server_get_process_diagnostics(services: &ServerServices, payload: &Value) -> Value {
    let pids: Vec<u32> = payload
        .get("pids")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_u64)
                .filter_map(|v| u32::try_from(v).ok())
                .collect()
        })
        .unwrap_or_default();
    let processes = if pids.is_empty() {
        services
            .monitor
            .lock()
            .sample_all_processes()
            .into_iter()
            .take(100)
            .collect()
    } else {
        services.monitor.lock().sample_processes(&pids)
    };
    json!({
        "sampledAt": iso8601(Utc::now()),
        "processes": processes,
        "redacted": true,
    })
}

pub(crate) fn server_get_resource_history(services: &ServerServices) -> Value {
    let history = services.resource_history.lock();
    let snapshots: Vec<_> = history.snapshots().iter().cloned().collect();
    json!({
        "capacity": history.capacity(),
        "snapshots": snapshots,
    })
}

pub(crate) fn server_get_trace_diagnostics(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let limit = opt_u64(payload, &["limit"]).unwrap_or(200).min(1000) as usize;
    let level = opt_str(payload, &["level"]);
    let target_prefix = opt_str(payload, &["targetPrefix", "target"]);
    let events = TraceReader::query_recent(services.traces.path(), limit, level, target_prefix)?;
    Ok(json!({
        "path": services.traces.path().to_string_lossy(),
        "localOnly": true,
        "events": events,
    }))
}

pub(crate) fn server_check_secret_source(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let raw_ref = req_str(
        payload,
        &["secretRef", "reference", "source", "value"],
        "secretRef",
    )?;
    let reference = SecretReference::parse(raw_ref)?;
    let resolved = reference.resolve(services.secrets.as_ref())?;
    // Never return raw secret material on the wire; report presence and metadata only.
    Ok(json!({
        "ok": resolved.is_some(),
        "exists": resolved.is_some(),
        "scheme": reference.scheme(),
        "name": reference.name(),
        "isEnvironmentVariable": reference.is_environment_variable(),
    }))
}

pub(crate) fn server_check_otlp_endpoint() -> Value {
    json!({
        "ok": false,
        "disabled": true,
        "reason": OTLP_DISABLED_REASON,
    })
}

pub(crate) fn server_reclaim_database_space(services: &ServerServices) -> ServerResult<Value> {
    services.storage.reclaim_space()?;
    Ok(Value::Null)
}

pub(crate) fn server_run_storage_cleanup(services: &ServerServices) -> ServerResult<Value> {
    let checkpoint = services.storage.checkpoint_truncate()?;
    Ok(json!({
        "ok": true,
        "busy": checkpoint.busy,
        "walPages": checkpoint.wal_pages,
        "checkpointedPages": checkpoint.checkpointed_pages,
    }))
}

pub(crate) fn server_report_client_activity(services: &ServerServices, payload: &Value) -> Value {
    let event = TraceEvent::debug("rom_server::ws", "client activity reported")
        .with_field("activity", payload.clone());
    let _ = services.traces.write_event(&event);
    Value::Null
}

// ---------------------------------------------------------------- ACP Registry & Providers

pub(crate) async fn acp_registry_query(
    services: &ServerServices,
    operation: &str,
    payload: &Value,
) -> ServerResult<Value> {
    match operation {
        "listProviders" => {
            let providers = services.providers.probe_all_with_models().await;
            let acp_providers: Vec<_> = providers
                .into_iter()
                .filter(|desc| {
                    matches!(
                        desc.driver_kind,
                        rom_providers::adapter::ProviderDriverKind::AcpRegistry
                            | rom_providers::adapter::ProviderDriverKind::AcpLocal
                    )
                })
                .collect();
            Ok(json!({ "providers": acp_providers }))
        }
        "search" => {
            let query = opt_str(payload, &["query", "q"])
                .unwrap_or_default()
                .to_lowercase();
            let providers = services.providers.probe_all_with_models().await;
            let matches: Vec<_> = providers
                .into_iter()
                .filter(|desc| {
                    query.is_empty()
                        || desc.display_name.to_lowercase().contains(&query)
                        || desc.provider_instance_id.to_lowercase().contains(&query)
                })
                .collect();
            Ok(json!({ "agents": matches, "providers": matches }))
        }
        "listSessions" => {
            let cwd = opt_str(payload, &["cwd"]).map(PathBuf::from);
            let mut sessions = Vec::new();
            for adapter in services.providers.list() {
                if let Ok(found) = adapter.list_sessions(cwd.as_ref()).await {
                    for session in found {
                        sessions.push(json!({
                            "providerInstanceId": adapter.provider_instance_id(),
                            "externalSessionId": session.external_session_id,
                            "title": session.title,
                            "cwd": session.cwd.map(|p| p.to_string_lossy().into_owned()),
                            "updatedAt": session.updated_at,
                        }));
                    }
                }
            }
            Ok(json!({ "sessions": sessions }))
        }
        "setProvider"
        | "disableProvider"
        | "prepareAgent"
        | "uninstallManagedBinary"
        | "acceptUrlAuth"
        | "logout"
        | "importSession"
        | "deleteSession" => {
            let provider_id =
                opt_str(payload, &["providerInstanceId", "agentId", "id"]).unwrap_or("acp");
            let mut settings = read_settings(services)?;
            if operation == "setProvider"
                && let Some(root) = settings.as_object_mut()
            {
                let acp = root
                    .entry("acpRegistry".to_owned())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(obj) = acp.as_object_mut() {
                    obj.insert(provider_id.to_owned(), payload.clone());
                }
                write_settings(services, &settings)?;
            } else if operation == "disableProvider"
                && let Some(root) = settings.as_object_mut()
                && let Some(acp) = root.get_mut("acpRegistry").and_then(Value::as_object_mut)
            {
                acp.remove(provider_id);
                write_settings(services, &settings)?;
            }
            Ok(json!({
                "ok": true,
                "operation": operation,
                "providerInstanceId": provider_id,
            }))
        }
        _ => Ok(json!({ "ok": true, "operation": operation })),
    }
}

pub(crate) fn feedback_disabled_error() -> ServerError {
    ServerError::Forbidden(FEEDBACK_DISABLED_REASON.to_owned())
}

// ---------------------------------------------------------------- Scheduled Tasks

pub(crate) fn scheduled_task_to_json(task: &ScheduledTask) -> Value {
    json!({
        "taskId": task.task_id,
        "id": task.task_id,
        "title": task.title,
        "prompt": task.prompt,
        "enabled": task.enabled,
        "schedule": parse_json_str(&task.schedule_json, json!({})),
        "projectId": task.project_id,
        "threadId": task.thread_id,
        "workspaceStrategy": parse_json_str(&task.workspace_strategy_json, json!({})),
        "modelSelection": parse_json_str(&task.model_selection_json, json!({})),
        "runtimeMode": task.runtime_mode,
        "interactionMode": task.interaction_mode,
        "createdBy": task.created_by,
        "creationSource": task.creation_source,
        "createdAt": task.created_at,
        "updatedAt": task.updated_at,
        "nextRunAt": task.next_run_at,
        "lastRunAt": task.last_run_at,
        "lastRunStatus": task.last_run_status,
        "lastRunError": task.last_run_error,
        "runCount": task.run_count,
        "hasWebhook": task.webhook_token.is_some(),
        "threadMode": task.thread_mode,
    })
}

fn webhook_delivery_to_json(delivery: &WebhookDelivery) -> Value {
    json!({
        "deliveryId": delivery.delivery_id,
        "taskId": delivery.task_id,
        "receivedAt": delivery.received_at,
        "method": delivery.method,
        "query": delivery.query,
        "headers": parse_json_str(&delivery.headers_json, json!({})),
        "body": delivery.body,
        "bodyBytes": delivery.body_bytes,
        "bodyTruncated": delivery.body_truncated,
        "outcome": delivery.outcome,
        "signatureVerified": delivery.signature_verified,
        "missingFields": parse_json_str(&delivery.missing_fields_json, json!([])),
        "renderedPrompt": delivery.rendered_prompt,
        "error": delivery.error,
    })
}

pub(crate) fn list_all_scheduled_tasks(
    services: &ServerServices,
) -> ServerResult<Vec<ScheduledTask>> {
    let projects = services.storage.read(projections::list_projects)?;
    let mut tasks = Vec::new();
    for project in projects {
        tasks.extend(services.scheduler.list_tasks(&project.project_id)?);
    }
    Ok(tasks)
}

pub(crate) fn scheduled_tasks_upsert(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let now = Utc::now();
    let task_id = opt_str(payload, &["taskId", "id"])
        .map_or_else(|| format!("task-{}", Uuid::new_v4()), str::to_owned);
    let existing = services.scheduler.get_task(&task_id)?;

    let project_id = opt_str(payload, &["projectId"])
        .map(str::to_owned)
        .or_else(|| existing.as_ref().map(|t| t.project_id.clone()))
        .ok_or_else(|| ServerError::InvalidRequest("missing required `projectId`".to_owned()))?;
    let title = opt_str(payload, &["title", "name"])
        .map(str::to_owned)
        .or_else(|| existing.as_ref().map(|t| t.title.clone()))
        .unwrap_or_else(|| "Scheduled task".to_owned());
    let prompt = opt_str(payload, &["prompt"])
        .map(str::to_owned)
        .or_else(|| existing.as_ref().map(|t| t.prompt.clone()))
        .ok_or_else(|| ServerError::InvalidRequest("missing required `prompt`".to_owned()))?;
    let enabled = opt_bool(payload, &["enabled"])
        .or_else(|| existing.as_ref().map(|t| t.enabled))
        .unwrap_or(true);

    let schedule_json = if let Some(schedule) = payload.get("schedule") {
        let parsed: TaskSchedule = serde_json::from_value(schedule.clone()).map_err(|err| {
            ServerError::InvalidRequest(format!("invalid `schedule` payload: {err}"))
        })?;
        serde_json::to_string(&parsed)?
    } else if let Some(cron_expr) = opt_str(payload, &["cron", "cronExpression"]) {
        serde_json::to_string(&TaskSchedule::Cron {
            expression: cron_expr.to_owned(),
            timezone: opt_str(payload, &["timezone"]).map(str::to_owned),
        })?
    } else if let Some(every_seconds) = opt_u64(payload, &["everySeconds"]) {
        serde_json::to_string(&TaskSchedule::Interval { every_seconds })?
    } else if let Some(ref prev) = existing {
        prev.schedule_json.clone()
    } else {
        return Err(ServerError::InvalidRequest(
            "missing required `schedule` or `cron`".to_owned(),
        ));
    };

    let now_iso = format_utc_iso(now);
    let task = ScheduledTask {
        task_id: task_id.clone(),
        title,
        prompt,
        enabled,
        schedule_json,
        project_id,
        thread_id: opt_str(payload, &["threadId"])
            .map(str::to_owned)
            .or_else(|| existing.as_ref().and_then(|t| t.thread_id.clone())),
        workspace_strategy_json: payload
            .get("workspaceStrategy")
            .map(serde_json::to_string)
            .transpose()?
            .or_else(|| existing.as_ref().map(|t| t.workspace_strategy_json.clone()))
            .unwrap_or_else(|| "{}".to_owned()),
        model_selection_json: payload
            .get("modelSelection")
            .map(serde_json::to_string)
            .transpose()?
            .or_else(|| existing.as_ref().map(|t| t.model_selection_json.clone()))
            .unwrap_or_else(|| "{}".to_owned()),
        runtime_mode: opt_str(payload, &["runtimeMode"])
            .map(str::to_owned)
            .or_else(|| existing.as_ref().map(|t| t.runtime_mode.clone()))
            .unwrap_or_else(|| "auto-accept-edits".to_owned()),
        interaction_mode: opt_str(payload, &["interactionMode"])
            .map(str::to_owned)
            .or_else(|| existing.as_ref().map(|t| t.interaction_mode.clone()))
            .unwrap_or_else(|| "default".to_owned()),
        created_by: existing
            .as_ref()
            .map(|t| t.created_by.clone())
            .unwrap_or_else(|| "user".to_owned()),
        creation_source: existing
            .as_ref()
            .map(|t| t.creation_source.clone())
            .unwrap_or_else(|| "web".to_owned()),
        created_at: existing
            .as_ref()
            .map(|t| t.created_at.clone())
            .unwrap_or_else(|| now_iso.clone()),
        updated_at: now_iso,
        next_run_at: None,
        last_run_at: existing.as_ref().and_then(|t| t.last_run_at.clone()),
        last_run_status: existing
            .as_ref()
            .map(|t| t.last_run_status.clone())
            .unwrap_or_else(|| "never".to_owned()),
        last_run_error: existing.as_ref().and_then(|t| t.last_run_error.clone()),
        run_count: existing.as_ref().map_or(0, |t| t.run_count),
        webhook_token: existing.as_ref().and_then(|t| t.webhook_token.clone()),
        webhook_secret: existing.as_ref().and_then(|t| t.webhook_secret.clone()),
        last_run_webhook_delivery_id: existing
            .as_ref()
            .and_then(|t| t.last_run_webhook_delivery_id.clone()),
        thread_mode: opt_str(payload, &["threadMode"])
            .map(str::to_owned)
            .or_else(|| existing.as_ref().map(|t| t.thread_mode.clone()))
            .unwrap_or_else(|| "new_thread".to_owned()),
        pending_outcome_thread_id: existing
            .as_ref()
            .and_then(|t| t.pending_outcome_thread_id.clone()),
        pending_outcome_message_id: existing
            .as_ref()
            .and_then(|t| t.pending_outcome_message_id.clone()),
    };

    let saved = if existing.is_some() {
        services.scheduler.update_task(task, now)?
    } else {
        services.scheduler.create_task(task, now)?
    };
    Ok(json!({ "task": scheduled_task_to_json(&saved) }))
}

pub(crate) fn scheduled_tasks_delete(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let task_id = req_str(payload, &["taskId", "id"], "taskId")?;
    let deleted = services.scheduler.delete_task(task_id)?;
    Ok(json!({ "taskId": task_id, "deleted": deleted }))
}

pub(crate) fn scheduled_tasks_set_enabled(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let task_id = req_str(payload, &["taskId", "id"], "taskId")?;
    let enabled = opt_bool(payload, &["enabled"]).unwrap_or(true);
    let changed = services
        .scheduler
        .set_enabled(task_id, enabled, Utc::now())?;
    Ok(json!({ "taskId": task_id, "enabled": enabled, "updated": changed }))
}

pub(crate) fn scheduled_tasks_run_now(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let task_id = req_str(payload, &["taskId", "id"], "taskId")?;
    let Some(task) = services.scheduler.get_task(task_id)? else {
        return Err(ServerError::NotFound(format!(
            "scheduled task `{task_id}` not found"
        )));
    };
    let now = Utc::now();
    if let Err(err) = services
        .scheduler
        .ensure_task_project_exists(&task.project_id)
    {
        let _ = services.scheduler.record_run_outcome(
            task_id,
            "failed",
            Some(PROJECT_MISSING_ERROR.to_owned()),
            now,
        );
        return Err(err.into());
    }
    let outcome = services
        .scheduler
        .record_run_outcome(task_id, "succeeded", None, now)?;
    Ok(json!({
        "taskId": task_id,
        "ranAt": outcome.ran_at,
        "status": outcome.status,
        "nextRunAt": outcome.next_run_at,
    }))
}

pub(crate) fn scheduled_tasks_rotate_webhook_token(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let task_id = req_str(payload, &["taskId", "id"], "taskId")?;
    let Some(mut task) = services.scheduler.get_task(task_id)? else {
        return Err(ServerError::NotFound(format!(
            "scheduled task `{task_id}` not found"
        )));
    };
    let new_token = format!("wh-{}", Uuid::new_v4());
    task.webhook_token = Some(new_token.clone());
    let updated = services.scheduler.update_task(task, Utc::now())?;
    Ok(json!({
        "taskId": updated.task_id,
        "webhookToken": new_token,
        "webhookPath": format!("/api/hooks/{new_token}"),
    }))
}

pub(crate) fn scheduled_tasks_list_webhook_deliveries(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let task_id = req_str(payload, &["taskId", "id"], "taskId")?;
    let limit = opt_u64(payload, &["limit"]).unwrap_or(50).min(200) as i64;
    let deliveries = services.storage.read(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT delivery_id, task_id, received_at, method, query, headers_json, body,
                        body_bytes, body_truncated, outcome, signature_verified,
                        missing_fields_json, rendered_prompt, error
                 FROM scheduled_task_webhook_deliveries
                 WHERE task_id = ?1
                 ORDER BY received_at DESC
                 LIMIT ?2",
            )
            .map_err(|err| rom_storage::StorageError::sql("prepare webhook delivery list", err))?;
        let rows = stmt
            .query_map(rusqlite::params![task_id, limit], |row| {
                Ok(WebhookDelivery {
                    delivery_id: row.get("delivery_id")?,
                    task_id: row.get("task_id")?,
                    received_at: row.get("received_at")?,
                    method: row.get("method")?,
                    query: row.get("query")?,
                    headers_json: row.get("headers_json")?,
                    body: row.get("body")?,
                    body_bytes: row.get("body_bytes")?,
                    body_truncated: row.get("body_truncated")?,
                    outcome: row.get("outcome")?,
                    signature_verified: row.get("signature_verified")?,
                    missing_fields_json: row.get("missing_fields_json")?,
                    rendered_prompt: row.get("rendered_prompt")?,
                    error: row.get("error")?,
                })
            })
            .map_err(|err| rom_storage::StorageError::sql("query webhook deliveries", err))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(
                row.map_err(|err| rom_storage::StorageError::sql("decode webhook delivery", err))?,
            );
        }
        Ok(out)
    })?;
    Ok(json!({
        "deliveries": deliveries.iter().map(webhook_delivery_to_json).collect::<Vec<_>>(),
    }))
}

pub(crate) fn scheduled_tasks_get_webhook_delivery(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let delivery_id = req_str(payload, &["deliveryId", "id"], "deliveryId")?;
    let delivery = services
        .storage
        .read(|conn| st_store::find_delivery(conn, delivery_id))?;
    match delivery {
        Some(found) => Ok(json!({ "delivery": webhook_delivery_to_json(&found) })),
        None => Err(ServerError::NotFound(format!(
            "webhook delivery `{delivery_id}` not found"
        ))),
    }
}

// ---------------------------------------------------------------- Workflows

pub(crate) fn workflows_about(services: &ServerServices) -> Value {
    let definitions = services.workflows.list_definitions();
    let runs = services.workflows.list_runs(None);
    json!({
        "definitionCount": definitions.len(),
        "runCount": runs.len(),
        "webhookRoutePrefix": rom_runtime::workflows::WORKFLOW_WEBHOOK_ROUTE_PREFIX,
    })
}

pub(crate) fn workflows_get(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let run_id = req_str(payload, &["runId", "id"], "runId")?;
    let run = services
        .workflows
        .get_run(run_id)
        .ok_or_else(|| ServerError::NotFound(format!("workflow run `{run_id}` not found")))?;
    Ok(serde_json::to_value(run)?)
}

pub(crate) fn workflows_get_definition(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let workflow_id = req_str(payload, &["workflowId", "id"], "workflowId")?;
    let def = services
        .workflows
        .get_definition(workflow_id)
        .ok_or_else(|| {
            ServerError::NotFound(format!("workflow definition `{workflow_id}` not found"))
        })?;
    Ok(serde_json::to_value(def)?)
}

pub(crate) fn workflows_save_definition(
    services: &ServerServices,
    session: &AuthenticatedSession,
    payload: &Value,
) -> ServerResult<Value> {
    let raw = payload.get("definition").unwrap_or(payload);
    let definition: WorkflowDefinition = if raw.get("id").is_some() && raw.get("name").is_some() {
        serde_json::from_value(raw.clone())
            .map_err(|err| ServerError::InvalidRequest(format!("invalid workflow: {err}")))?
    } else {
        WorkflowDefinition {
            id: opt_str(raw, &["workflowId", "id"])
                .map_or_else(|| format!("wf-{}", Uuid::new_v4()), str::to_owned),
            name: req_str(raw, &["name", "title"], "name")?.to_owned(),
            version: opt_u64(raw, &["version"]).unwrap_or(1) as u32,
            description: opt_str(raw, &["description"]).map(str::to_owned),
            steps: raw
                .get("steps")
                .cloned()
                .map(serde_json::from_value::<Vec<WorkflowStep>>)
                .transpose()
                .map_err(|err| ServerError::InvalidRequest(format!("invalid steps: {err}")))?
                .unwrap_or_default(),
            webhook_hook_name: opt_str(raw, &["webhookHookName"]).map(str::to_owned),
            enabled: opt_bool(raw, &["enabled"]).unwrap_or(true),
        }
    };
    let caller_full_access = session.holds(AuthEnvironmentScope::TerminalOperate);
    let order = services
        .workflows
        .save_definition(definition.clone(), caller_full_access)?;
    Ok(json!({
        "definition": definition,
        "executionOrder": order,
    }))
}

pub(crate) fn workflows_delete_definition(
    services: &ServerServices,
    session: &AuthenticatedSession,
    payload: &Value,
) -> ServerResult<Value> {
    let workflow_id = req_str(payload, &["workflowId", "id"], "workflowId")?;
    let caller_full_access = session.holds(AuthEnvironmentScope::TerminalOperate);
    let deleted = services
        .workflows
        .delete_definition(workflow_id, caller_full_access)?;
    Ok(json!({ "workflowId": workflow_id, "deleted": deleted }))
}

pub(crate) fn workflows_cancel(
    services: &ServerServices,
    session: &AuthenticatedSession,
    payload: &Value,
) -> ServerResult<Value> {
    let run_id = req_str(payload, &["runId", "id"], "runId")?;
    let reason = opt_str(payload, &["reason"]).map(str::to_owned);
    let caller_full_access = session.holds(AuthEnvironmentScope::OrchestrationOperate);
    let _ = services.workflows.transition_run_status(
        run_id,
        WorkflowRunStatus::Cancelled,
        reason,
        caller_full_access,
    )?;
    Ok(Value::Null)
}

pub(crate) fn workflows_resume(
    services: &ServerServices,
    session: &AuthenticatedSession,
    payload: &Value,
) -> ServerResult<Value> {
    let run_id = req_str(payload, &["runId", "id"], "runId")?;
    let caller_full_access = session.holds(AuthEnvironmentScope::OrchestrationOperate);
    let _ = services.workflows.transition_run_status(
        run_id,
        WorkflowRunStatus::Running,
        None,
        caller_full_access,
    )?;
    Ok(Value::Null)
}

pub(crate) fn workflows_answer(
    services: &ServerServices,
    session: &AuthenticatedSession,
    payload: &Value,
) -> ServerResult<Value> {
    let run_id = req_str(payload, &["runId", "id"], "runId")?;
    let step_id = opt_str(payload, &["stepId"]);
    let caller_full_access = session.holds(AuthEnvironmentScope::OrchestrationOperate);
    if let Some(step) = step_id {
        let _ = services.workflows.transition_step(
            run_id,
            step,
            rom_runtime::workflows::WorkflowStepStatus::Completed,
            payload.get("answer").cloned(),
            None,
            caller_full_access,
        )?;
    }
    Ok(Value::Null)
}

// ---------------------------------------------------------------- Device

pub(crate) async fn device_list(services: &ServerServices, payload: &Value) -> Value {
    let platform = match opt_str(payload, &["platform"]) {
        Some("android") => Some(DevicePlatform::Android),
        Some("ios") => Some(DevicePlatform::Ios),
        _ => None,
    };
    match services.device.list_devices(platform).await {
        Ok(devices) => json!({ "devices": devices, "available": true }),
        Err(error) => json!({
            "devices": [],
            "available": false,
            "reason": error.to_string(),
        }),
    }
}

pub(crate) async fn device_detail(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let device_id = req_str(payload, &["deviceId", "id"], "deviceId")?;
    let platform = match opt_str(payload, &["platform"]) {
        Some("android") => Some(DevicePlatform::Android),
        Some("ios") => Some(DevicePlatform::Ios),
        _ => None,
    };
    let found = services
        .device
        .locate_device_live(device_id, platform)
        .await?;
    Ok(json!({
        "deviceId": device_id,
        "device": found,
    }))
}

// ---------------------------------------------------------------- Assets & Attachments

fn resolve_asset_request_path(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<(PathBuf, Option<String>, bool)> {
    if let Some(resource) = payload.get("resource").and_then(Value::as_object) {
        let tag = resource.get("_tag").and_then(Value::as_str).unwrap_or("");
        let download = resource
            .get("disposition")
            .and_then(Value::as_str)
            .is_some_and(|d| d == "attachment");
        match tag {
            "draft-workspace-file" => {
                let cwd = resource.get("cwd").and_then(Value::as_str).ok_or_else(|| {
                    ServerError::InvalidRequest("missing resource.cwd".to_owned())
                })?;
                let rel = resource
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ServerError::InvalidRequest("missing resource.path".to_owned())
                    })?;
                let joined = Path::new(cwd).join(rel);
                return Ok((joined, None, download));
            }
            "workspace-file" | "media-file" => {
                let rel = resource
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ServerError::InvalidRequest("missing resource.path".to_owned())
                    })?;
                let rel_path = Path::new(rel);
                if rel_path.is_absolute() {
                    return Ok((rel_path.to_path_buf(), None, download));
                }
                if let Some(tid) = resource.get("threadId").and_then(Value::as_str)
                    && let Ok(cwd) = crate::ws::orchestration::resolve_thread_cwd(services, tid)
                {
                    return Ok((cwd.join(rel_path), None, download));
                }
                return Ok((rel_path.to_path_buf(), None, download));
            }
            "project-favicon" => {
                let cwd = resource.get("cwd").and_then(Value::as_str).ok_or_else(|| {
                    ServerError::InvalidRequest("missing resource.cwd".to_owned())
                })?;
                let root = Path::new(cwd);
                if let Some(explicit) = resource
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let candidate = root.join(explicit);
                    if candidate.is_file() {
                        return Ok((candidate, None, false));
                    }
                }
                for candidate_rel in [
                    "favicon.ico",
                    "favicon.png",
                    "favicon.svg",
                    "public/favicon.ico",
                    "public/favicon.png",
                    "public/favicon.svg",
                    "app/favicon.ico",
                    "assets/favicon.png",
                ] {
                    let candidate = root.join(candidate_rel);
                    if candidate.is_file() {
                        return Ok((candidate, None, false));
                    }
                }
                return Err(ServerError::NotFound(format!(
                    "project favicon not found in `{cwd}`"
                )));
            }
            "attachment" => {
                let attachment_id = resource
                    .get("attachmentId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ServerError::InvalidRequest("missing resource.attachmentId".to_owned())
                    })?;
                let path = services.attachments.resolve_file(attachment_id)?;
                let file_name = resource
                    .get("fileName")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                return Ok((path, file_name, download));
            }
            _ => {}
        }
    }
    let path = req_str(payload, &["path", "filePath"], "path")?;
    let download = opt_bool(payload, &["download"]).unwrap_or(false);
    let file_name = opt_str(payload, &["fileName", "filename"]).map(str::to_owned);
    Ok((PathBuf::from(path), file_name, download))
}

fn safe_asset_url_segment(path: &Path, explicit_name: Option<&str>) -> String {
    let raw = explicit_name
        .or_else(|| path.file_name().and_then(|n| n.to_str()))
        .unwrap_or("asset");
    let cleaned: String = raw
        .chars()
        .filter(|ch| !matches!(ch, '/' | '\\' | '?' | '#' | '\0') && !ch.is_whitespace())
        .take(128)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "asset".to_owned()
    } else {
        cleaned
    }
}

pub(crate) fn assets_create_url(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let (target_path, explicit_file_name, download) =
        resolve_asset_request_path(services, payload)?;
    let path_str = target_path.to_string_lossy();
    if path_str.contains('\0') {
        return Err(ServerError::Forbidden(
            "asset path must not contain NUL bytes".to_owned(),
        ));
    }
    let canonical_target = dunce::canonicalize(&target_path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ServerError::NotFound(format!("asset `{path_str}` not found"))
        } else {
            ServerError::Forbidden(format!("asset path `{path_str}` cannot be resolved"))
        }
    })?;
    let canonical_state_dir = dunce::canonicalize(&services.config.state_dir)
        .unwrap_or_else(|_| rom_vcs::canonicalize(&services.config.state_dir));
    let canonical_attachments_dir =
        dunce::canonicalize(services.config.state_dir.join("attachments"))
            .unwrap_or_else(|_| canonical_state_dir.join("attachments"));
    let is_attachment_file = canonical_target.starts_with(&canonical_attachments_dir);
    if (!is_attachment_file && canonical_target.starts_with(&canonical_state_dir))
        || canonical_target.starts_with(Path::new("/dev/fd"))
    {
        return Err(ServerError::Forbidden(
            "access to server internal state directory is forbidden".to_owned(),
        ));
    }

    let ttl_seconds = opt_u64(payload, &["ttlSeconds"])
        .unwrap_or(3600)
        .clamp(1, 86_400) as i64;
    let expires_at = Utc::now() + TimeDelta::seconds(ttl_seconds);
    let options = SignAssetOptions {
        download,
        file_name: explicit_file_name.clone(),
        mime_type: opt_str(payload, &["mimeType"]).map(str::to_owned),
    };
    let signed = services
        .asset_signer
        .sign_path(&canonical_target, expires_at, options)?;
    let segment = safe_asset_url_segment(&canonical_target, explicit_file_name.as_deref());
    let relative_url = format!("{}/{segment}", signed.relative_url);
    Ok(json!({
        "relativeUrl": relative_url,
        "url": relative_url,
        "token": signed.token,
        "expiresAt": signed.claims.expires_at.timestamp_millis(),
        "sourcePath": canonical_target.to_string_lossy(),
    }))
}

pub(crate) fn assets_persist_chat_attachments(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let items = payload
        .get("attachments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut stored = Vec::new();
    for item in items {
        let name = opt_str(&item, &["name", "fileName"]);
        let raw_data = item
            .get("dataUrl")
            .or_else(|| item.get("base64"))
            .or_else(|| item.get("content"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let bytes = if let Some((_, b64)) = raw_data.split_once(";base64,") {
            decode_base64_standard(b64).unwrap_or_else(|| raw_data.as_bytes().to_vec())
        } else {
            decode_base64_standard(raw_data).unwrap_or_else(|| raw_data.as_bytes().to_vec())
        };
        let saved = services.attachments.store(name, &bytes)?;
        stored.push(json!({
            "id": saved.id,
            "fileName": saved.file_name,
            "extension": saved.extension,
            "sizeBytes": saved.size_bytes,
            "sha256": saved.sha256,
            "url": format!("/api/attachments/{}", saved.file_name),
        }));
    }
    Ok(json!({ "attachments": stored }))
}

pub(crate) fn attachments_create_upload_url(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let upload_id = format!("upl-{}", Uuid::new_v4());
    let file_name = opt_str(payload, &["fileName", "name"]).unwrap_or("attachment.bin");
    let ttl_seconds = opt_u64(payload, &["ttlSeconds"])
        .unwrap_or(300)
        .clamp(1, 3_600) as i64;
    let (token, expires_at) = crate::http::assets::mint_attachment_upload_token(
        services,
        &upload_id,
        file_name,
        ttl_seconds,
    )?;
    Ok(json!({
        "uploadId": upload_id,
        "fileName": file_name,
        "uploadUrl": format!("/api/attachments/upload/{token}"),
        "expiresAt": iso8601(expires_at),
        "method": "POST",
    }))
}

pub(crate) fn attachments_delete(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let file_name = req_str(payload, &["fileName", "attachmentId", "id"], "fileName")?;
    services.attachments.delete(file_name)?;
    Ok(Value::Null)
}

// ---------------------------------------------------------------- Guest Shares & Peer Links

pub(crate) fn guest_share_create(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let action = opt_str(payload, &["action"]).unwrap_or("create");
    match action {
        "close" | "archive" => {
            let next_status = if action == "archive" {
                GuestShareStatus::Archived
            } else {
                GuestShareStatus::Closed
            };
            let share_id = if let Some(id) = opt_str(payload, &["shareId"]) {
                id.to_owned()
            } else if let Some(thread_id) = opt_str(payload, &["threadId"]) {
                services
                    .guest_shares
                    .iter()
                    .find(|entry| {
                        entry.value().thread_id == thread_id
                            && entry.value().status == GuestShareStatus::Active
                    })
                    .map(|entry| entry.key().clone())
                    .ok_or_else(|| {
                        ServerError::NotFound(format!(
                            "no active guest share found for thread `{thread_id}`"
                        ))
                    })?
            } else {
                return Err(ServerError::InvalidRequest(
                    "missing required `shareId` or `threadId`".to_owned(),
                ));
            };

            let updated = {
                let Some(mut entry) = services.guest_shares.get_mut(&share_id) else {
                    return Err(ServerError::NotFound(format!(
                        "guest share `{share_id}` not found"
                    )));
                };
                let next = entry.value().clone().with_status(next_status);
                *entry.value_mut() = next.clone();
                next
            };

            Ok(json!({
                "shareId": updated.share_id,
                "threadId": updated.thread_id,
                "generation": updated.generation,
                "hostname": updated.hostname,
                "status": next_status.as_str(),
                "revoked": true,
            }))
        }
        "replace" => {
            let prior_id = opt_str(payload, &["shareId", "replaceShareId"]).map(str::to_owned);
            let prior = match &prior_id {
                Some(id) => services
                    .guest_shares
                    .get(id)
                    .map(|entry| entry.value().clone()),
                None => opt_str(payload, &["threadId"]).and_then(|thread_id| {
                    services
                        .guest_shares
                        .iter()
                        .find(|entry| {
                            entry.value().thread_id == thread_id
                                && entry.value().status == GuestShareStatus::Active
                        })
                        .map(|entry| entry.value().clone())
                }),
            };

            let thread_id = opt_str(payload, &["threadId"])
                .map(str::to_owned)
                .or_else(|| prior.as_ref().map(|state| state.thread_id.clone()))
                .ok_or_else(|| {
                    ServerError::InvalidRequest("missing required `threadId` string".to_owned())
                })?;

            if let Some(old_state) = &prior {
                services.guest_shares.insert(
                    old_state.share_id.clone(),
                    old_state.clone().with_status(GuestShareStatus::Replaced),
                );
            }

            let new_share_id = opt_str(payload, &["newShareId"])
                .map_or_else(|| format!("share-{}", Uuid::new_v4()), str::to_owned);
            let hostname = opt_str(payload, &["hostname"])
                .map(str::to_owned)
                .or_else(|| prior.as_ref().map(|state| state.hostname.clone()))
                .or_else(|| services.config.served_hostnames.first().cloned())
                .unwrap_or_else(|| services.config.host.clone());
            let generation = opt_u64(payload, &["generation"])
                .unwrap_or_else(|| prior.as_ref().map_or(1, |state| state.generation + 1));

            let state = GuestShareState::active(&thread_id, &new_share_id, generation, &hostname);
            let claim = GuestShareClaim {
                thread_id: thread_id.clone(),
                share_id: new_share_id.clone(),
                generation,
                hostname: hostname.clone(),
            };
            let now = Utc::now();
            let token = services.guest_tokens.issue(&claim, now)?;
            services.guest_shares.insert(new_share_id.clone(), state);

            Ok(json!({
                "shareId": new_share_id,
                "replacedShareId": prior.map(|state| state.share_id),
                "threadId": thread_id,
                "generation": generation,
                "hostname": hostname,
                "status": "active",
                "token": token.expose(),
                "url": format!("/api/guest?share={new_share_id}&token={}", token.expose()),
            }))
        }
        "create" => {
            let thread_id = req_str(payload, &["threadId"], "threadId")?;
            let share_id = opt_str(payload, &["shareId"])
                .map_or_else(|| format!("share-{}", Uuid::new_v4()), str::to_owned);
            let hostname = opt_str(payload, &["hostname"])
                .map(str::to_owned)
                .or_else(|| services.config.served_hostnames.first().cloned())
                .unwrap_or_else(|| services.config.host.clone());
            let generation = opt_u64(payload, &["generation"]).unwrap_or(1);

            let state = GuestShareState::active(thread_id, &share_id, generation, &hostname);
            let claim = GuestShareClaim {
                thread_id: thread_id.to_owned(),
                share_id: share_id.clone(),
                generation,
                hostname: hostname.clone(),
            };
            let now = Utc::now();
            let token = services.guest_tokens.issue(&claim, now)?;
            services.guest_shares.insert(share_id.clone(), state);

            Ok(json!({
                "shareId": share_id,
                "threadId": thread_id,
                "generation": generation,
                "hostname": hostname,
                "status": "active",
                "token": token.expose(),
                "url": format!("/api/guest?share={share_id}&token={}", token.expose()),
            }))
        }
        other => Err(ServerError::InvalidRequest(format!(
            "unsupported guestShare action `{other}`"
        ))),
    }
}

pub(crate) fn peer_link_to_json(link: &PeerLinkRecord) -> Value {
    json!({
        "environmentId": link.environment_id,
        "label": link.label,
        "access": link.access.as_str(),
        "urls": link.urls,
        "linkedAt": iso8601(link.linked_at),
        "expiresAt": iso8601(link.expires_at),
        "lastReachedAt": link.last_reached_at.map(iso8601),
        "lastError": link.last_error,
        "fenced": link.fenced,
        "active": link.is_active(Utc::now()),
    })
}

pub(crate) fn peer_links_list(services: &ServerServices) -> ServerResult<Value> {
    let links = services.peer_links.list()?;
    Ok(json!({
        "links": links.iter().map(peer_link_to_json).collect::<Vec<_>>(),
    }))
}

pub(crate) fn peer_links_names(services: &ServerServices) -> ServerResult<Value> {
    let links = services.peer_links.list()?;
    let names: Vec<Value> = links
        .into_iter()
        .map(|link| {
            json!({
                "environmentId": link.environment_id,
                "label": link.label,
            })
        })
        .collect();
    Ok(json!({ "names": names }))
}

pub(crate) fn peer_links_link(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let environment_id = req_str(payload, &["environmentId", "id"], "environmentId")?;
    let label = opt_str(payload, &["label", "name"]).unwrap_or(environment_id);
    let access_str = opt_str(payload, &["access"]).unwrap_or("read-only");
    let access: AuthMcpClientAccess = access_str.parse()?;
    let urls: Vec<String> = payload
        .get("urls")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .or_else(|| opt_str(payload, &["url"]).map(|u| vec![u.to_owned()]))
        .unwrap_or_default();
    let mut upsert = UpsertPeerLink::new(environment_id, label, access, urls);
    if let Some(token) = opt_str(payload, &["credential", "token", "bearer"]) {
        upsert = upsert.with_credential(SecretValue::new(token));
    }
    let record = services.peer_links.upsert(&upsert, Utc::now())?;
    Ok(json!({ "link": peer_link_to_json(&record) }))
}

pub(crate) fn peer_links_unlink(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let environment_id = req_str(payload, &["environmentId", "id"], "environmentId")?;
    services.peer_links.remove(environment_id)?;
    Ok(json!({ "environmentId": environment_id, "unlinked": true }))
}

pub(crate) fn peer_links_pair_link(
    services: &ServerServices,
    session: &AuthenticatedSession,
    payload: &Value,
) -> ServerResult<Value> {
    let access_str = opt_str(payload, &["access"]).unwrap_or("read-only");
    let access: AuthMcpClientAccess = access_str.parse()?;
    let scopes = rom_protocol::scopes::mcp_client_scopes(access);
    let mut req = CreatePairingLink::new(scopes);
    if let Some(label) = opt_str(payload, &["label", "name"]) {
        req = req.with_label(label);
    }
    let credential = services
        .auth
        .create_pairing_link(session, &req, Utc::now())?;
    Ok(json!({
        "linkId": credential.link_id,
        "credential": credential.credential.expose(),
        "subject": credential.subject,
        "access": access.as_str(),
        "expiresAt": iso8601(credential.expires_at),
    }))
}

pub(crate) fn peer_links_pair_client(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let environment_id = req_str(payload, &["environmentId", "id"], "environmentId")?;
    let pairing = services
        .peer_links
        .mint_peer_client_pairing(environment_id, Utc::now())?;
    Ok(json!({
        "environmentId": pairing.environment_id,
        "pairingCode": pairing.pairing_code.expose(),
        "expiresAt": iso8601(pairing.expires_at),
    }))
}

fn normalize_wire_session_method(raw: &str) -> &'static str {
    match raw {
        "browser-session-cookie" => "browser-session-cookie",
        "dpop-access-token" => "dpop-access-token",
        _ => "bearer-access-token",
    }
}

pub(crate) fn session_summary_to_json(summary: &SessionSummary) -> Value {
    let (legacy_scopes, permissions) = crate::http::auth::wire_scope_lists(&summary.scopes);
    let mut client = json!({
        "deviceType": "desktop",
    });
    if let Some(label) = summary
        .client_label
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && let Some(obj) = client.as_object_mut()
    {
        obj.insert("label".to_owned(), Value::String(label.to_owned()));
    }
    let subject = if summary.subject.trim().is_empty() {
        "local"
    } else {
        summary.subject.trim()
    };
    json!({
        "sessionId": summary.public_id,
        "subject": subject,
        "audience": summary.audience.as_str(),
        "scopes": legacy_scopes,
        "permissions": permissions,
        "method": normalize_wire_session_method(&summary.method),
        "client": client,
        "clientLabel": summary.client_label,
        "issuedAt": iso8601(summary.issued_at),
        "expiresAt": iso8601(summary.expires_at),
        "lastConnectedAt": summary.last_connected_at.map(iso8601),
        "connected": true,
        "current": false,
        "proofKeyBound": summary.proof_key_thumbprint.is_some(),
        "renewable": summary.renewable,
    })
}

pub(crate) fn pairing_link_summary_to_json(summary: &PairingLinkSummary) -> Value {
    let (legacy_scopes, permissions) = crate::http::auth::wire_scope_lists(&summary.scopes);
    let subject = if summary.subject.trim().is_empty() {
        "local"
    } else {
        summary.subject.trim()
    };
    let mut out = json!({
        "id": summary.link_id,
        "linkId": summary.link_id,
        "method": summary.method,
        "subject": subject,
        "scopes": legacy_scopes,
        "permissions": permissions,
        "createdAt": iso8601(summary.created_at),
        "expiresAt": iso8601(summary.expires_at),
        "consumedAt": summary.consumed_at.map(iso8601),
        "revokedAt": summary.revoked_at.map(iso8601),
        "requiresConnectApproval": summary.requires_connect_approval,
        "proofKeyBound": summary.proof_key_bound,
    });
    if let Some(label) = summary
        .label
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("label".to_owned(), Value::String(label.to_owned()));
    }
    out
}

// ---------------------------------------------------------------- MCP Apps & Tools

pub(crate) fn tools_list(state: &ServerState) -> Value {
    let tools: Vec<Value> = state
        .mcp_server()
        .registry()
        .tools()
        .iter()
        .filter(|def| def.toolkit.is_enabled())
        .map(|def| {
            json!({
                "name": def.name,
                "description": def.description,
                "toolkit": def.toolkit.as_str(),
                "inputSchema": def.input_schema,
                "requiredScopes": def.required_scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "tools": tools })
}

pub(crate) async fn mcp_apps_call_tool(
    state: &ServerState,
    session: &AuthenticatedSession,
    payload: &Value,
) -> ServerResult<Value> {
    let name = req_str(payload, &["name", "tool"], "name")?;
    let arguments = payload
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let caller = McpCallerContext::with_scopes(session.scopes.iter().copied())
        .with_session(public_session_id(&session.session_id));
    let rpc_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments,
        }
    });
    let response = state
        .mcp_server()
        .handle_value(rpc_req, &caller)
        .await
        .unwrap_or_else(|| json!({}));
    if let Some(err) = response.get("error") {
        return Err(ServerError::InvalidRequest(
            err.get("message")
                .and_then(Value::as_str)
                .unwrap_or("MCP tool call failed")
                .to_owned(),
        ));
    }
    Ok(response.get("result").cloned().unwrap_or(response))
}

pub(crate) async fn mcp_apps_read_resource(
    state: &ServerState,
    session: &AuthenticatedSession,
    payload: &Value,
) -> ServerResult<Value> {
    let uri = req_str(payload, &["uri"], "uri")?;
    let caller = McpCallerContext::with_scopes(session.scopes.iter().copied())
        .with_session(public_session_id(&session.session_id));
    let rpc_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "resources/read",
        "params": { "uri": uri }
    });
    let response = state
        .mcp_server()
        .handle_value(rpc_req, &caller)
        .await
        .unwrap_or_else(|| json!({}));
    if let Some(err) = response.get("error") {
        return Err(ServerError::NotFound(
            err.get("message")
                .and_then(Value::as_str)
                .unwrap_or("MCP resource not found")
                .to_owned(),
        ));
    }
    Ok(response.get("result").cloned().unwrap_or(response))
}

pub(crate) fn mcp_apps_tool_info(state: &ServerState, payload: &Value) -> ServerResult<Value> {
    let name = req_str(payload, &["name", "tool"], "name")?;
    let def = state
        .mcp_server()
        .registry()
        .get(name)
        .ok_or_else(|| ServerError::NotFound(format!("MCP tool `{name}` not found")))?;
    Ok(serde_json::to_value(def)?)
}

pub(crate) fn secrets_answer_request(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    if let Some(name) = opt_str(payload, &["secretName", "name"])
        && let Some(value) = opt_str(payload, &["value", "secret"])
    {
        services.secrets.set_str(name, value)?;
    }
    Ok(Value::Null)
}

// ---------------------------------------------------------------- Local Editors & File Manager

const KNOWN_EDITORS: &[(&str, &[&str], &[&str])] = &[
    ("cursor", &["cursor"], &["--classic"]),
    ("vscode", &["code"], &[]),
    ("vscode-insiders", &["code-insiders"], &[]),
    ("vscodium", &["codium"], &[]),
    ("zed", &["zed", "zeditor"], &[]),
    ("antigravity", &["antigravity-ide", "agy-ide"], &[]),
    ("kiro", &["kiro"], &["ide"]),
    ("trae", &["trae"], &[]),
    ("idea", &["idea"], &[]),
    ("webstorm", &["webstorm"], &[]),
    ("pycharm", &["pycharm"], &[]),
    ("rustrover", &["rustrover"], &[]),
    ("goland", &["goland"], &[]),
    ("clion", &["clion"], &[]),
    ("rider", &["rider"], &[]),
    ("devin", &["devin-desktop"], &[]),
];

fn detect_available_editors(in_memory: bool) -> Vec<&'static str> {
    if in_memory {
        return Vec::new();
    }
    let mut available = Vec::new();
    for (id, commands, _) in KNOWN_EDITORS {
        if commands.iter().any(|cmd| which::which(cmd).is_ok()) {
            available.push(*id);
        }
    }
    available.push("file-manager");
    available
}

pub(crate) fn shell_open_in_editor(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = req_str(payload, &["cwd", "path"], "cwd")?;
    let editor = opt_str(payload, &["editor"]).unwrap_or("file-manager");
    let reveal = opt_bool(payload, &["reveal"]).unwrap_or(false);
    if services.config.in_memory {
        return Ok(Value::Null);
    }

    let target_path = Path::new(cwd);
    if editor == "file-manager" {
        #[cfg(target_os = "windows")]
        {
            let mut cmd = std::process::Command::new("explorer.exe");
            if reveal && target_path.is_file() {
                cmd.arg(format!("/select,{}", target_path.display()));
            } else {
                cmd.arg(target_path);
            }
            let _ = cmd.spawn();
        }
        #[cfg(target_os = "macos")]
        {
            let mut cmd = std::process::Command::new("open");
            if reveal {
                cmd.arg("-R");
            }
            cmd.arg(target_path);
            let _ = cmd.spawn();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let open_dir = if reveal && target_path.is_file() {
                target_path.parent().unwrap_or(target_path)
            } else {
                target_path
            };
            let _ = std::process::Command::new("xdg-open").arg(open_dir).spawn();
        }
        return Ok(Value::Null);
    }

    let Some((_, commands, base_args)) = KNOWN_EDITORS.iter().find(|(id, _, _)| *id == editor)
    else {
        return Err(ServerError::InvalidRequest(format!(
            "unsupported editor `{editor}`"
        )));
    };
    let Some(binary) = commands.iter().find_map(|cmd| which::which(cmd).ok()) else {
        return Err(ServerError::NotFound(format!(
            "editor `{editor}` was not found on PATH"
        )));
    };

    let mut cmd = std::process::Command::new(binary);
    for arg in *base_args {
        cmd.arg(arg);
    }
    let line = payload
        .get("position")
        .and_then(|p| p.get("line"))
        .and_then(Value::as_u64);
    let column = payload
        .get("position")
        .and_then(|p| p.get("column"))
        .and_then(Value::as_u64);
    if let Some(line_num) = line {
        let goto_target = match column {
            Some(col) => format!("{cwd}:{line_num}:{col}"),
            None => format!("{cwd}:{line_num}"),
        };
        if matches!(
            editor,
            "cursor"
                | "vscode"
                | "vscode-insiders"
                | "vscodium"
                | "antigravity"
                | "kiro"
                | "trae"
                | "devin"
        ) {
            cmd.arg("--goto").arg(goto_target);
        } else {
            cmd.arg(goto_target);
        }
    } else {
        cmd.arg(target_path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn()?;
    Ok(Value::Null)
}

// ---------------------------------------------------------------- Minimal Base64 decoder (zero extra dep)

fn decode_base64_standard(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() || byte == b'=' {
            continue;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_source_deduplication_merges_shared_anonymous_http_sources() {
        assert_eq!(
            canonical_shared_quota_endpoint("http", Some("https://quota.local/v1/limits"), false)
                .as_deref(),
            Some("https://quota.local/v1/limits")
        );
        // Query parameters and management keys scope the dataset and must not share or leak.
        assert!(
            canonical_shared_quota_endpoint("http", Some("https://quota.local/v1?team=a"), false)
                .is_none()
        );
        assert!(
            canonical_shared_quota_endpoint("http", Some("https://quota.local/v1"), true).is_none()
        );

        let aggregated = deduplicate_quota_sources(&[
            json!({
                "environmentId": "env-a",
                "environmentLabel": "MacBook",
                "id": "src-1",
                "kind": "http",
                "label": "Team Quota",
                "url": "https://quota.local/v1/limits",
                "checkedAt": "2026-12-05T10:00:00Z",
                "remaining": 40
            }),
            json!({
                "environmentId": "env-b",
                "environmentLabel": "Linux Box",
                "id": "src-2",
                "kind": "http",
                "label": "Team Quota",
                "url": "https://quota.local/v1/limits",
                "checkedAt": "2026-12-05T10:05:00Z",
                "remaining": 38
            }),
            json!({
                "environmentId": "env-b",
                "environmentLabel": "Linux Box",
                "id": "src-private",
                "kind": "http",
                "label": "Private Hub",
                "url": "https://quota.local/v1/private",
                "managementKey": "secret-token",
                "checkedAt": "2026-12-05T10:05:00Z",
                "remaining": 99
            }),
        ]);

        assert_eq!(aggregated.len(), 2);
        let shared = aggregated
            .iter()
            .find(|item| item["endpoint"] == "https://quota.local/v1/limits")
            .expect("shared source present once");
        assert_eq!(shared["label"], "Team Quota");
        assert_eq!(shared["remaining"], 38);

        let private = aggregated
            .iter()
            .find(|item| item["id"] == "src-private")
            .expect("private source stays distinct");
        assert_eq!(private["label"], "Linux Box · Private Hub");
        assert!(private.get("managementKey").is_none());
    }

    fn finished_turn(
        run_id: &str,
        instance: Option<&str>,
        status: &str,
        completed_at: chrono::DateTime<Utc>,
        payload: Value,
    ) -> projections::Turn {
        projections::Turn {
            run_id: run_id.to_owned(),
            thread_id: "thr-1".to_owned(),
            provider: "codex".to_owned(),
            provider_instance_id: instance.map(str::to_owned),
            status: status.to_owned(),
            completed_at: Some(iso8601(completed_at)),
            payload_json: payload.to_string(),
            ..projections::Turn::default()
        }
    }

    #[test]
    fn usage_summary_aggregates_local_turns_without_inventing_quota_windows() {
        let now = Utc::now();
        let usage = |input: u64, cached: u64, output: u64| {
            json!({
                "usageScope": "main_agent",
                "usageStatus": "complete",
                "inputTokens": input,
                "cachedInputTokens": cached,
                "outputTokens": output,
                "hasSubagents": false
            })
        };
        let turns = vec![
            finished_turn(
                "run-old",
                None,
                "completed",
                now - TimeDelta::days(10),
                json!({ "turnTokenUsage": usage(1000, 500, 100), "model": "gpt-6-luna" }),
            ),
            finished_turn(
                "run-recent",
                Some("codex:default"),
                "completed",
                now - TimeDelta::hours(1),
                json!({
                    "turnTokenUsage": usage(3000, 2500, 400),
                    "timing": { "firstOutputMs": 300, "outputMs": 2000 },
                    "model": "gpt-6-astra"
                }),
            ),
            finished_turn(
                "run-ancient",
                None,
                "failed",
                now - TimeDelta::days(45),
                json!({ "turnTokenUsage": usage(9, 0, 9) }),
            ),
        ];
        let registered = vec![
            ("codex:default".to_owned(), "codex".to_owned()),
            ("claude:default".to_owned(), "claude".to_owned()),
        ];
        let providers = summarize_provider_usage(&turns, &registered, now);
        assert_eq!(providers.len(), 2);

        let claude = &providers[0];
        assert_eq!(claude["providerInstanceId"], "claude:default");
        assert_eq!(claude["health"]["status"], "idle");
        assert_eq!(claude["totals"]["turns"], 0);
        assert_eq!(claude["cacheHitRate"], Value::Null);

        let codex = &providers[1];
        assert_eq!(codex["driver"], "codex");
        assert_eq!(codex["activeModel"], "gpt-6-astra");
        assert_eq!(codex["health"]["status"], "ok");
        assert_eq!(codex["health"]["completedTurns"], 2);
        assert_eq!(
            codex["health"]["failedTurns"], 0,
            "turns outside the window are ignored"
        );
        assert_eq!(codex["totals"]["inputTokens"], 4000);
        assert_eq!(codex["totals"]["totalTokens"], 4500);
        assert_eq!(codex["cacheHitRate"], 0.75);
        assert_eq!(codex["throughput"]["outputTokensPerSecond"], 200.0);
        assert_eq!(codex["throughput"]["averageFirstOutputMs"], 300.0);
        let windows = codex["localWindows"].as_array().expect("local windows");
        assert_eq!(windows[0]["window"], "5h");
        assert_eq!(windows[0]["turns"], 1);
        assert_eq!(windows[1]["window"], "weekly");
        assert_eq!(windows[1]["turns"], 1);
        assert_eq!(windows[2]["window"], "monthly");
        assert_eq!(windows[2]["turns"], 2);
        // No provider exposes quota windows locally, so none are reported.
        assert_eq!(codex["windowsSupported"], false);
        assert_eq!(codex["windows"], json!([]));
    }

    #[test]
    fn default_provider_descriptors_map_to_canonical_wire_instance_ids() {
        let checked_at = "2026-12-06T12:00:00Z";
        let cases = [
            (
                "claude:default",
                ProviderDriverKind::Claude,
                "claudeAgent",
                "claudeAgent",
                true,
            ),
            (
                "codex:default",
                ProviderDriverKind::Codex,
                "codex",
                "codex",
                true,
            ),
            (
                "opencode:default",
                ProviderDriverKind::OpenCode,
                "opencode",
                "opencode",
                false,
            ),
            (
                "antigravity:default",
                ProviderDriverKind::Antigravity,
                "antigravity",
                "antigravity",
                false,
            ),
            (
                "kiro:default",
                ProviderDriverKind::Kiro,
                "kiro",
                "kiro",
                false,
            ),
            ("pi:default", ProviderDriverKind::Pi, "pi", "pi", false),
            (
                "replay:default",
                ProviderDriverKind::Replay,
                "replay",
                "replay",
                true,
            ),
        ];
        for (raw_id, kind, expected_id, expected_driver, default_enabled) in cases {
            let desc = ProviderDescriptor {
                provider_instance_id: raw_id.to_owned(),
                driver_kind: kind,
                display_name: expected_driver.to_owned(),
                available: true,
                executable_path: None,
                version: Some("1.0.0".to_owned()),
                capabilities: Default::default(),
                runtime_modes: vec![ProviderRuntimeMode::Auto],
                models: Vec::new(),
                constraints: vec!["some hint".to_owned()],
            };
            let wire = provider_descriptor_to_server_provider(&desc, checked_at);
            assert_eq!(wire["instanceId"], expected_id);
            assert_eq!(wire["driver"], expected_driver);
            assert_eq!(wire["enabled"], default_enabled);
            assert_eq!(wire["installed"], true);
            assert_eq!(
                wire["status"],
                if default_enabled { "ready" } else { "disabled" }
            );
            assert!(wire.get("message").is_none());
        }
    }

    #[test]
    fn configured_acp_mistral_vibe_resolves_vibe_binary_candidates_and_overlay() {
        let cfg = json!({
            "driver": "acpRegistry",
            "enabled": true,
            "displayName": "Mistral Vibe",
            "config": {
                "agentId": "mistral-vibe",
                "registryIconUrl": "https://example.com/vibe.svg"
            }
        });
        let (explicit, candidates) =
            candidate_binaries_for_configured_instance("acpRegistry", &cfg);
        assert!(explicit.is_none());
        assert_eq!(candidates, vec!["vibe-acp", "vibe", "mistral-vibe"]);

        let mut row = json!({
            "instanceId": "acpRegistry_mistral_vibe",
            "driver": "acpRegistry",
            "displayName": "acpRegistry",
            "enabled": false,
            "installed": true,
            "status": "disabled",
        });
        apply_instance_settings_overlay(&mut row, "acpRegistry", &cfg);
        assert_eq!(row["enabled"], true);
        assert_eq!(row["status"], "ready");
        assert_eq!(row["displayName"], "Mistral Vibe");
        assert_eq!(row["iconUrl"], "https://example.com/vibe.svg");
    }

    #[test]
    fn extract_clean_version_strips_wrappers_and_prefixes() {
        assert_eq!(
            extract_clean_version(r"python.exe C:\Users\demo\.local\bin\vibe-acp 3.1.4"),
            Some("3.1.4".to_owned())
        );
        assert_eq!(
            extract_clean_version("v2.1.336 (Claude Code)"),
            Some("2.1.336".to_owned())
        );
        assert_eq!(
            extract_clean_version("agy_acp_server_1.5.24"),
            Some("1.5.24".to_owned())
        );
        assert_eq!(
            extract_clean_version("codex-cli 0.163.0"),
            Some("0.163.0".to_owned())
        );
        assert_eq!(extract_clean_version("   "), None);
    }

    #[test]
    fn manifest_models_hydrate_option_descriptors_and_defaults() {
        let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
        let models = manifest.provider_models("claudeAgent");
        let wire = models_to_wire_json(ProviderDriverKind::Claude, &models, Some(&manifest));
        assert!(wire.len() > 1, "expected full claudeAgent catalog");
        let opus = wire
            .iter()
            .find(|item| item["slug"] == "claude-opus-5-5")
            .expect("claude-opus-5-5 entry");
        assert_eq!(opus["isDefault"], true);
        let descriptors = opus["capabilities"]["optionDescriptors"]
            .as_array()
            .expect("optionDescriptors array");
        assert!(
            descriptors.iter().any(|desc| desc["id"] == "effort"),
            "expected effort descriptor on claude-opus-5-5"
        );
        // Optional fields must be omitted rather than serialized as null for Effect Schema parity.
        for desc in descriptors {
            assert!(
                desc.get("description").is_none_or(|val| !val.is_null()),
                "description must not be null"
            );
            assert!(
                desc.get("currentValue").is_none_or(|val| !val.is_null()),
                "currentValue must not be null"
            );
        }
    }

    #[test]
    fn cached_provider_snapshot_hydrates_models_auth_and_setup_without_faking_install() {
        let mut live = json!({
            "instanceId": "antigravity",
            "driver": "antigravity",
            "displayName": "Antigravity",
            "enabled": true,
            "installed": true,
            "version": Value::Null,
            "status": "ready",
            "auth": { "status": "authenticated" },
            "models": [{ "slug": "gemini-3-pro", "name": "Gemini 3 Pro", "isCustom": false, "isDefault": true, "capabilities": Value::Null }],
            "slashCommands": [],
            "skills": [],
        });
        let cached = json!({
            "version": "1.5.24",
            "auth": {
                "status": "authenticated",
                "type": "oauth-personal",
                "label": "Google account"
            },
            "setup": {
                "canAuthenticate": true,
                "canInstall": true
            },
            "models": [
                {
                    "slug": "gemini-4-neon",
                    "name": "Gemini 4 Neon",
                    "isCustom": false,
                    "isDefault": true,
                    "capabilities": {
                        "optionDescriptors": [
                            {
                                "id": "thought_level",
                                "label": "Thinking Level",
                                "type": "select",
                                "options": [{ "id": "high", "label": "High" }],
                                "role": "reasoning"
                            }
                        ]
                    }
                }
            ],
            "slashCommands": [{ "name": "/review", "description": "Review changes" }]
        });
        apply_cached_provider_snapshot(&mut live, &cached);
        assert_eq!(live["version"], "1.5.24");
        assert_eq!(live["auth"]["label"], "Google account");
        assert_eq!(live["setup"]["canInstall"], true);
        assert_eq!(live["models"][0]["slug"], "gemini-4-neon");
        assert_eq!(
            live["models"][0]["capabilities"]["optionDescriptors"][0]["id"],
            "thought_level"
        );
        assert_eq!(live["slashCommands"][0]["name"], "/review");
    }

    #[test]
    fn managed_tool_resolvers_find_antigravity_and_mistral_vibe() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        #[cfg(all(windows, target_arch = "aarch64"))]
        let (agy_plat, agy_bin, vibe_plat, vibe_bin) =
            ("win32-arm64", "agy.exe", "windows-aarch64", "vibe-acp.exe");
        #[cfg(all(windows, not(target_arch = "aarch64")))]
        let (agy_plat, agy_bin, vibe_plat, vibe_bin) =
            ("win32-x64", "agy.exe", "windows-x86_64", "vibe-acp.exe");
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let (agy_plat, agy_bin, vibe_plat, vibe_bin) =
            ("darwin-arm64", "agy", "darwin-arm64", "vibe-acp");
        #[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
        let (agy_plat, agy_bin, vibe_plat, vibe_bin) =
            ("darwin-x64", "agy", "darwin-x64", "vibe-acp");
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        let (agy_plat, agy_bin, vibe_plat, vibe_bin) =
            ("linux-arm64", "agy", "linux-aarch64", "vibe-acp");
        #[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
        let (agy_plat, agy_bin, vibe_plat, vibe_bin) =
            ("linux-x64", "agy", "linux-x86_64", "vibe-acp");

        let agy_dir = root.join("tools").join("antigravity-acp").join(agy_plat);
        let agy_ver = agy_dir.join("versions").join("rel-123");
        std::fs::create_dir_all(&agy_ver).expect("create agy dir");
        std::fs::write(agy_dir.join("active.json"), r#"{"releaseId":"rel-123"}"#)
            .expect("write active.json");
        let agy_exe = agy_ver.join(agy_bin);
        std::fs::write(&agy_exe, b"bin").expect("write agy bin");

        let vibe_dir = root
            .join("tools")
            .join("mistral-vibe")
            .join("3.2.1")
            .join(vibe_plat);
        std::fs::create_dir_all(&vibe_dir).expect("create vibe dir");
        let vibe_exe = vibe_dir.join(vibe_bin);
        std::fs::write(&vibe_exe, b"bin").expect("write vibe bin");

        assert_eq!(
            resolve_managed_antigravity_binary_in(std::slice::from_ref(&root)),
            Some(agy_exe)
        );
        assert_eq!(
            resolve_managed_tool_binary_in(&[root], "mistral-vibe", &["vibe-acp", "vibe"]),
            Some(vibe_exe)
        );
    }
}
