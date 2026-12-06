//! Live local CLI usage-limit probes for providers that expose quota windows
//! (`antigravity`, `codex`, `claudeAgent`).
//!
//! Providers without local usage-limit APIs (`kiro`, `opencode`, `pi`, `acpRegistry`, `replay`,
//! `muse`, `fx`, etc.) are never probed and never fabricated. All child processes run strictly
//! locally with hidden console windows on Windows (`CREATE_NO_WINDOW`) and short bounded timeouts.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use futures_util::future::join_all;
use rom_providers::drivers::process::resolve_managed_antigravity_binary_in;
use rom_runtime::auth::iso8601;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::state::{CachedUsageLimits, ServerServices};

/// How long a freshly probed usage-limits snapshot is reused before re-querying the CLI.
const USAGE_LIMITS_CACHE_TTL: Duration = Duration::from_secs(60);

const ANTIGRAVITY_PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const CODEX_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const CLAUDE_PROBE_TIMEOUT: Duration = Duration::from_secs(6);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Returns `true` when `driver` supports local CLI quota probing.
pub(crate) fn driver_supports_usage_limits_probe(driver: &str) -> bool {
    matches!(driver, "antigravity" | "codex" | "claudeAgent")
}

struct UsageProbeTarget {
    idx: usize,
    instance_id: String,
    driver: String,
    instance_cfg: Option<Value>,
    auth: Option<Value>,
}

/// Refreshes live usage limits in parallel across all installed, enabled providers that support
/// local quota reporting, updating each provider's `usageLimits` field in place.
///
/// In-memory test servers skip live CLI probes so tests remain fast and host-isolated.
pub(crate) async fn hydrate_live_usage_limits(
    services: &ServerServices,
    settings: &Value,
    home_roots: &[PathBuf],
    providers: &mut [Value],
    force_refresh: bool,
    target_instance_id: Option<&str>,
) {
    if services.config.in_memory {
        return;
    }

    let checked_at = iso8601(Utc::now());
    let mut targets: Vec<UsageProbeTarget> = Vec::new();

    for (idx, provider) in providers.iter_mut().enumerate() {
        let Some(driver) = provider
            .get("driver")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        if !driver_supports_usage_limits_probe(&driver) {
            continue;
        }
        let Some(instance_id) = provider
            .get("instanceId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        if target_instance_id.is_some_and(|wanted| wanted != instance_id) {
            continue;
        }
        let installed = provider
            .get("installed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let enabled = provider
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !installed || !enabled {
            continue;
        }

        if !force_refresh
            && let Some(cached) = services.usage_limits_cache.get(&instance_id)
            && cached.fetched_at.elapsed() < USAGE_LIMITS_CACHE_TTL
        {
            if let Some(obj) = provider.as_object_mut() {
                obj.insert("usageLimits".to_owned(), cached.usage_limits.clone());
            }
            continue;
        }

        let instance_cfg = settings
            .get("providerInstances")
            .and_then(|map| map.get(&instance_id))
            .cloned();
        let auth = provider.get("auth").cloned();
        targets.push(UsageProbeTarget {
            idx,
            instance_id,
            driver,
            instance_cfg,
            auth,
        });
    }

    if targets.is_empty() {
        return;
    }

    let state_dir = services.config.state_dir.clone();
    let futures = targets.into_iter().map(|target| {
        let state_dir = state_dir.clone();
        let home_roots = home_roots.to_vec();
        let checked_at = checked_at.clone();
        async move {
            let UsageProbeTarget {
                idx,
                instance_id,
                driver,
                instance_cfg,
                auth,
            } = target;
            let probed = match driver.as_str() {
                "antigravity" => {
                    probe_antigravity_usage_limits(
                        &state_dir,
                        &home_roots,
                        &instance_id,
                        instance_cfg.as_ref(),
                        &checked_at,
                    )
                    .await
                }
                "codex" => {
                    probe_codex_usage_limits(instance_cfg.as_ref(), auth.as_ref(), &checked_at)
                        .await
                }
                "claudeAgent" => {
                    probe_claude_usage_limits(instance_cfg.as_ref(), auth.as_ref(), &checked_at)
                        .await
                }
                _ => None,
            };
            (idx, instance_id, probed)
        }
    });

    let results = join_all(futures).await;
    let now = Instant::now();
    for (idx, instance_id, maybe_limits) in results {
        let Some(limits) = maybe_limits else {
            continue;
        };
        let has_windows = limits
            .get("windows")
            .and_then(Value::as_array)
            .is_some_and(|w| !w.is_empty());
        let is_explicit_unsupported = limits
            .get("unavailable")
            .and_then(|u| u.get("reason"))
            .and_then(Value::as_str)
            == Some("unsupported");

        // Retain last known good windows if a transient probe returned empty without an explicit
        // `unsupported` status, matching `ServerProviderUsageLimits` contract semantics.
        let existing_has_windows = providers
            .get(idx)
            .and_then(|p| p.get("usageLimits"))
            .and_then(|u| u.get("windows"))
            .and_then(Value::as_array)
            .is_some_and(|w| !w.is_empty());

        if has_windows || is_explicit_unsupported || !existing_has_windows {
            services.usage_limits_cache.insert(
                instance_id,
                CachedUsageLimits {
                    fetched_at: now,
                    usage_limits: limits.clone(),
                },
            );
            if let Some(obj) = providers.get_mut(idx).and_then(Value::as_object_mut) {
                obj.insert("usageLimits".to_owned(), limits);
            }
        }
    }
}

fn configure_hidden_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn explicit_binary_from_cfg(cfg: Option<&Value>) -> Option<PathBuf> {
    cfg.and_then(|c| c.get("config"))
        .and_then(|c| c.get("binaryPath").or_else(|| c.get("command")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

fn instance_env_map(cfg: Option<&Value>) -> Map<String, Value> {
    cfg.and_then(|c| c.get("config"))
        .and_then(|c| c.get("env"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn has_non_empty_env_key(env_map: &Map<String, Value>, key: &str) -> bool {
    env_map
        .get(key)
        .and_then(Value::as_str)
        .is_some_and(|v| !v.trim().is_empty())
        || std::env::var(key).is_ok_and(|v| !v.trim().is_empty())
}

fn round_percent(value: f64) -> f64 {
    let clamped = value.clamp(0.0, 100.0);
    (clamped * 10.0).round() / 10.0
}

fn normalize_reset_timestamp(raw: Option<&Value>) -> Option<String> {
    let val = raw?;
    if let Some(text) = val.as_str() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Ok(parsed) = DateTime::parse_from_rfc3339(trimmed) {
            if parsed.timestamp() <= 0 {
                return None;
            }
            return Some(iso8601(parsed.with_timezone(&Utc)));
        }
        return None;
    }
    if let Some(num) = val.as_i64() {
        if num <= 0 {
            return None;
        }
        let secs = if num > 10_000_000_000 {
            num / 1000
        } else {
            num
        };
        let dt = DateTime::<Utc>::from_timestamp(secs, 0)?;
        return Some(iso8601(dt));
    }
    if let Some(num) = val.as_f64() {
        if !num.is_finite() || num <= 0.0 {
            return None;
        }
        let secs = if num > 10_000_000_000.0 {
            (num / 1000.0) as i64
        } else {
            num as i64
        };
        let dt = DateTime::<Utc>::from_timestamp(secs, 0)?;
        return Some(iso8601(dt));
    }
    None
}

// ---------------------------------------------------------------- Antigravity (`agy usage --json`)

fn antigravity_profile_hash(instance_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(instance_id.as_bytes());
    hex::encode(hasher.finalize())
}

fn resolve_antigravity_oauth_token(
    state_dir: &Path,
    instance_id: &str,
) -> Option<(PathBuf, PathBuf)> {
    let providers_root = state_dir.join("providers").join("antigravity");
    let primary_profile = providers_root.join(antigravity_profile_hash(instance_id));
    let primary_token = primary_profile
        .join("antigravity-acp")
        .join("antigravity-oauth-token");
    if primary_token.is_file() {
        return Some((primary_profile, primary_token));
    }

    // Fallback: scan existing Antigravity profiles under `<state_dir>/providers/antigravity/*`.
    if let Ok(entries) = std::fs::read_dir(&providers_root) {
        for entry in entries.flatten() {
            let profile = entry.path();
            let candidate = profile
                .join("antigravity-acp")
                .join("antigravity-oauth-token");
            if candidate.is_file() {
                return Some((profile, candidate));
            }
        }
    }

    // Fallback: global Antigravity CLI token in user's home directory.
    if let Some(home) = dirs::home_dir() {
        let global_token = home
            .join(".gemini")
            .join("antigravity-cli")
            .join("antigravity-oauth-token");
        if global_token.is_file() {
            return Some((primary_profile, global_token));
        }
    }

    None
}

async fn probe_antigravity_usage_limits(
    state_dir: &Path,
    home_roots: &[PathBuf],
    instance_id: &str,
    cfg: Option<&Value>,
    checked_at: &str,
) -> Option<Value> {
    let binary = explicit_binary_from_cfg(cfg)
        .or_else(|| resolve_managed_antigravity_binary_in(home_roots))
        .or_else(|| which::which("agy").ok())
        .or_else(|| which::which("antigravity").ok())?;

    let (profile_dir, token_src) = resolve_antigravity_oauth_token(state_dir, instance_id)?;
    let usage_home = profile_dir.join("usage-home");
    let target_dir = usage_home.join(".gemini").join("antigravity-cli");
    if std::fs::create_dir_all(&target_dir).is_err() {
        return None;
    }
    let target_token = target_dir.join("antigravity-oauth-token");
    if let Ok(token_bytes) = std::fs::read(&token_src) {
        let _ = std::fs::write(&target_token, token_bytes);
    }

    let mut cmd = configure_hidden_command(&binary);
    cmd.stdin(Stdio::null())
        .arg("usage")
        .arg("--json")
        .current_dir(&usage_home);
    for stripped in [
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "GOOGLE_CLOUD_PROJECT",
        "GOOGLE_CLOUD_LOCATION",
        "GOOGLE_APPLICATION_CREDENTIALS",
        "GOOGLE_GENAI_USE_VERTEXAI",
        "GEMINI_HOME",
        "AGY_HOME",
        "ANTIGRAVITY_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
    ] {
        cmd.env_remove(stripped);
    }
    let home_str = usage_home.to_string_lossy().into_owned();
    cmd.env("HOME", &home_str)
        .env("USERPROFILE", &home_str)
        .env("SSH_CONNECTION", "127.0.0.1 0 127.0.0.1 0")
        .env("AGY_ACP_FORCE_FILE_STORAGE", "1")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .env("NO_COLOR", "1");

    let output = tokio::time::timeout(ANTIGRAVITY_PROBE_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_antigravity_usage_json(&stdout, checked_at)
}

/// Parses `agy usage --json` stdout into a `ServerProviderUsageLimits` JSON object.
pub(crate) fn parse_antigravity_usage_json(stdout: &str, checked_at: &str) -> Option<Value> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .or_else(|_| {
            let start = trimmed.find('{').ok_or_else(|| {
                serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "no JSON object",
                ))
            })?;
            let end = trimmed.rfind('}').ok_or_else(|| {
                serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "unterminated JSON object",
                ))
            })?;
            serde_json::from_str(&trimmed[start..=end])
        })
        .ok()?;

    if let Some(status) = parsed.get("status").and_then(Value::as_str)
        && !status.eq_ignore_ascii_case("SUCCESS")
    {
        return None;
    }

    let groups = parsed
        .get("command")
        .and_then(|c| c.get("data"))
        .and_then(|d| d.get("groups"))
        .or_else(|| parsed.get("data").and_then(|d| d.get("groups")))
        .or_else(|| parsed.get("groups"))
        .and_then(Value::as_array)?;

    let mut ranked_windows: Vec<(u8, usize, Value)> = Vec::new();
    let mut seq = 0usize;

    for group in groups {
        let group_id = group
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default");
        let group_label = group
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(group_id);
        let model_ids: Vec<String> = group
            .get("model_ids")
            .or_else(|| group.get("modelIds"))
            .or_else(|| group.get("models"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        item.as_str()
                            .or_else(|| item.get("id").and_then(Value::as_str))
                            .or_else(|| item.get("slug").and_then(Value::as_str))
                    })
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for bucket in buckets {
            let raw_window = bucket
                .get("window")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("other");
            let remaining_fraction = bucket
                .get("remaining_fraction")
                .or_else(|| bucket.get("remainingFraction"))
                .and_then(Value::as_f64);
            let used_percent = if let Some(remaining) = remaining_fraction {
                round_percent((1.0 - remaining.clamp(0.0, 1.0)) * 100.0)
            } else if let Some(used) = bucket
                .get("used_percent")
                .or_else(|| bucket.get("usedPercent"))
                .and_then(Value::as_f64)
            {
                round_percent(used)
            } else {
                continue;
            };

            let normalized_window = raw_window.to_ascii_lowercase();
            let (kind, window_label, duration_mins, rank) = match normalized_window.as_str() {
                "5h" | "5-hour" | "five_hour" | "session" => {
                    ("session", "5-hour", Some(300u64), 0u8)
                }
                "weekly" | "7d" | "seven_day" | "week" => {
                    ("weekly", "Weekly", Some(10_080u64), 1u8)
                }
                "monthly" | "30d" | "month" => ("monthly", "Monthly", Some(43_200u64), 2u8),
                other => ("other", other, None, 3u8),
            };

            let window_id = format!("{group_id}-{raw_window}");
            let label = format!("{group_label} · {window_label}");
            let mut obj = Map::new();
            obj.insert("id".to_owned(), Value::String(window_id));
            obj.insert("kind".to_owned(), Value::String(kind.to_owned()));
            obj.insert("label".to_owned(), Value::String(label));
            obj.insert("usedPercent".to_owned(), json!(used_percent));
            if let Some(mins) = duration_mins {
                obj.insert("windowDurationMins".to_owned(), json!(mins));
            }
            if !model_ids.is_empty() {
                obj.insert("modelIds".to_owned(), json!(model_ids));
            }
            if let Some(resets_at) = normalize_reset_timestamp(
                bucket
                    .get("reset_time")
                    .or_else(|| bucket.get("resetTime"))
                    .or_else(|| bucket.get("resetsAt")),
            ) {
                obj.insert("resetsAt".to_owned(), Value::String(resets_at));
            }
            ranked_windows.push((rank, seq, Value::Object(obj)));
            seq += 1;
        }
    }

    if ranked_windows.is_empty() {
        return None;
    }
    ranked_windows.sort_by_key(|(rank, order, _)| (*rank, *order));
    let windows: Vec<Value> = ranked_windows.into_iter().map(|(_, _, w)| w).collect();
    Some(json!({
        "checkedAt": checked_at,
        "windows": windows,
    }))
}

// ---------------------------------------------------------------- Codex (`codex app-server`)

async fn probe_codex_usage_limits(
    cfg: Option<&Value>,
    auth: Option<&Value>,
    checked_at: &str,
) -> Option<Value> {
    let auth_type = auth
        .and_then(|a| a.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let has_custom_endpoint = auth
        .and_then(|a| a.get("endpoint"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let env_map = instance_env_map(cfg);
    if auth_type == "apiKey"
        || auth_type == "customEndpoint"
        || has_custom_endpoint
        || has_non_empty_env_key(&env_map, "OPENAI_BASE_URL")
    {
        return Some(json!({
            "checkedAt": checked_at,
            "windows": [],
            "unavailable": { "reason": "unsupported" },
        }));
    }

    let binary = explicit_binary_from_cfg(cfg).or_else(|| which::which("codex").ok())?;
    let mut cmd = configure_hidden_command(&binary);
    cmd.arg("app-server");
    for (k, v) in &env_map {
        if let Some(s) = v.as_str() {
            cmd.env(k, s);
        }
    }

    let mut child = cmd.spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "clientInfo": { "name": "romulus", "version": env!("CARGO_PKG_VERSION") },
            "capabilities": {},
        }
    });
    let init_notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized",
        "params": {},
    });
    let read_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "account/rateLimits/read",
        "params": {},
    });
    let batch = format!("{init_req}\n{init_notif}\n{read_req}\n");
    if stdin.write_all(batch.as_bytes()).await.is_err() {
        let _ = child.kill().await;
        return None;
    }
    let _ = stdin.flush().await;

    let response = tokio::time::timeout(CODEX_PROBE_TIMEOUT, async {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if !trimmed.starts_with('{') {
                continue;
            }
            let Ok(frame) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if frame.get("id").and_then(Value::as_u64) == Some(2) {
                return Some(frame);
            }
        }
        None
    })
    .await
    .ok()
    .flatten();

    let _ = child.kill().await;
    let frame = response?;
    if frame.get("error").is_some() {
        return None;
    }
    let result = frame.get("result")?;
    parse_codex_rate_limits_result(result, checked_at)
}

fn parse_codex_window(window: &Value, default_id: &str, prefix: Option<&str>) -> Option<Value> {
    let used = window
        .get("usedPercent")
        .or_else(|| window.get("used_percent"))
        .and_then(Value::as_f64)?;
    let duration_mins = window
        .get("windowDurationMins")
        .or_else(|| window.get("window_minutes"))
        .and_then(Value::as_u64);
    let (kind, default_label) = match duration_mins {
        Some(m) if m <= 360 => ("session", "5-hour"),
        Some(m) if m <= 10_800 => ("weekly", "Weekly"),
        Some(_) => ("monthly", "Monthly"),
        None if default_id.contains("primary") => ("session", "5-hour"),
        None if default_id.contains("secondary") => ("weekly", "Weekly"),
        None => ("other", "Usage"),
    };
    let label = match prefix {
        Some(name) if !name.trim().is_empty() => format!("{name} · {default_label}"),
        _ => default_label.to_owned(),
    };
    let mut obj = Map::new();
    obj.insert("id".to_owned(), Value::String(default_id.to_owned()));
    obj.insert("kind".to_owned(), Value::String(kind.to_owned()));
    obj.insert("label".to_owned(), Value::String(label));
    obj.insert("usedPercent".to_owned(), json!(round_percent(used)));
    if let Some(mins) = duration_mins.filter(|&m| m > 0) {
        obj.insert("windowDurationMins".to_owned(), json!(mins));
    }
    if let Some(resets_at) = normalize_reset_timestamp(
        window
            .get("resetsAt")
            .or_else(|| window.get("resets_at"))
            .or_else(|| window.get("resetAt")),
    ) {
        obj.insert("resetsAt".to_owned(), Value::String(resets_at));
    }
    Some(Value::Object(obj))
}

/// Parses Codex `account/rateLimits/read` JSON-RPC `result` into `ServerProviderUsageLimits`.
pub(crate) fn parse_codex_rate_limits_result(result: &Value, checked_at: &str) -> Option<Value> {
    let mut windows = Vec::new();
    if let Some(primary_bucket) = result.get("rateLimits").and_then(Value::as_object) {
        if let Some(primary) = primary_bucket.get("primary")
            && let Some(w) = parse_codex_window(primary, "codex-primary", None)
        {
            windows.push(w);
        }
        if let Some(secondary) = primary_bucket.get("secondary")
            && let Some(w) = parse_codex_window(secondary, "codex-secondary", None)
        {
            windows.push(w);
        }
    }
    if let Some(by_id) = result.get("rateLimitsByLimitId").and_then(Value::as_object) {
        for (limit_id, entry) in by_id {
            if limit_id == "codex" {
                continue;
            }
            let limit_name = entry
                .get("limitName")
                .and_then(Value::as_str)
                .unwrap_or(limit_id);
            if let Some(primary) = entry.get("primary")
                && let Some(w) =
                    parse_codex_window(primary, &format!("{limit_id}-primary"), Some(limit_name))
            {
                windows.push(w);
            }
            if let Some(secondary) = entry.get("secondary")
                && let Some(w) = parse_codex_window(
                    secondary,
                    &format!("{limit_id}-secondary"),
                    Some(limit_name),
                )
            {
                windows.push(w);
            }
        }
    }
    if windows.is_empty() {
        return None;
    }
    Some(json!({
        "checkedAt": checked_at,
        "windows": windows,
    }))
}

// ---------------------------------------------------------------- Claude Code (`get_usage`)

async fn probe_claude_usage_limits(
    cfg: Option<&Value>,
    auth: Option<&Value>,
    checked_at: &str,
) -> Option<Value> {
    let auth_type = auth
        .and_then(|a| a.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let has_custom_endpoint = auth
        .and_then(|a| a.get("endpoint"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let env_map = instance_env_map(cfg);
    if auth_type == "customEndpoint"
        || auth_type == "apiKey"
        || has_custom_endpoint
        || has_non_empty_env_key(&env_map, "ANTHROPIC_BASE_URL")
        || has_non_empty_env_key(&env_map, "ANTHROPIC_API_KEY")
    {
        return Some(json!({
            "checkedAt": checked_at,
            "windows": [],
            "unavailable": { "reason": "unsupported" },
        }));
    }

    let binary = explicit_binary_from_cfg(cfg).or_else(|| which::which("claude").ok())?;
    let mut cmd = configure_hidden_command(&binary);
    cmd.args([
        "--print",
        "--verbose",
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
    ]);
    for (k, v) in &env_map {
        if let Some(s) = v.as_str() {
            cmd.env(k, s);
        }
    }

    let mut child = cmd.spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;

    let req = json!({
        "type": "control_request",
        "request_id": "usage_1",
        "request": { "subtype": "get_usage" },
    });
    let line = format!("{req}\n");
    if stdin.write_all(line.as_bytes()).await.is_err() {
        let _ = child.kill().await;
        return None;
    }
    let _ = stdin.flush().await;

    let response = tokio::time::timeout(CLAUDE_PROBE_TIMEOUT, async {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(raw)) = lines.next_line().await {
            let trimmed = raw.trim();
            if !trimmed.starts_with('{') {
                continue;
            }
            let Ok(frame) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if frame.get("type").and_then(Value::as_str) == Some("control_response")
                && frame
                    .get("response")
                    .and_then(|r| r.get("request_id"))
                    .and_then(Value::as_str)
                    == Some("usage_1")
            {
                return Some(frame);
            }
        }
        None
    })
    .await
    .ok()
    .flatten();

    let _ = child.kill().await;
    let frame = response?;
    let payload = frame
        .get("response")
        .and_then(|r| r.get("response").or_else(|| r.get("usage")))
        .unwrap_or(&frame);
    parse_claude_usage_response(payload, checked_at)
}

fn parse_claude_bucket(
    bucket: &Value,
    id: &str,
    kind: &str,
    label: &str,
    duration_mins: Option<u64>,
    model_ids: Option<&[&str]>,
) -> Option<Value> {
    let util = bucket
        .get("utilization")
        .or_else(|| bucket.get("usedPercent"))
        .or_else(|| bucket.get("used_percent"))
        .and_then(Value::as_f64)?;
    // Claude returns utilization either as 0..=100 or 0.0..=1.0 fraction depending on CLI build.
    let used_percent = if util <= 1.0
        && bucket
            .get("utilization_is_fraction")
            .and_then(Value::as_bool)
            == Some(true)
    {
        round_percent(util * 100.0)
    } else {
        round_percent(util)
    };
    let mut obj = Map::new();
    obj.insert("id".to_owned(), Value::String(id.to_owned()));
    obj.insert("kind".to_owned(), Value::String(kind.to_owned()));
    obj.insert("label".to_owned(), Value::String(label.to_owned()));
    obj.insert("usedPercent".to_owned(), json!(used_percent));
    if let Some(mins) = duration_mins {
        obj.insert("windowDurationMins".to_owned(), json!(mins));
    }
    if let Some(models) = model_ids {
        obj.insert("modelIds".to_owned(), json!(models));
    }
    if let Some(resets_at) =
        normalize_reset_timestamp(bucket.get("resets_at").or_else(|| bucket.get("resetsAt")))
    {
        obj.insert("resetsAt".to_owned(), Value::String(resets_at));
    }
    Some(Value::Object(obj))
}

/// Parses Claude Code `get_usage` response into `ServerProviderUsageLimits`.
pub(crate) fn parse_claude_usage_response(payload: &Value, checked_at: &str) -> Option<Value> {
    let obj = payload.as_object()?;
    let mut windows = Vec::new();
    if let Some(five_hour) = obj.get("five_hour")
        && let Some(w) =
            parse_claude_bucket(five_hour, "five_hour", "session", "5-hour", Some(300), None)
    {
        windows.push(w);
    }
    if let Some(seven_day) = obj.get("seven_day")
        && let Some(w) = parse_claude_bucket(
            seven_day,
            "seven_day",
            "weekly",
            "Weekly",
            Some(10_080),
            None,
        )
    {
        windows.push(w);
    }
    if let Some(sonnet) = obj.get("seven_day_sonnet")
        && let Some(w) = parse_claude_bucket(
            sonnet,
            "seven_day_sonnet",
            "weekly",
            "Sonnet · Weekly",
            Some(10_080),
            Some(&["claude-sonnet"]),
        )
    {
        windows.push(w);
    }
    if let Some(opus) = obj.get("seven_day_opus")
        && let Some(w) = parse_claude_bucket(
            opus,
            "seven_day_opus",
            "weekly",
            "Opus · Weekly",
            Some(10_080),
            Some(&["claude-opus"]),
        )
    {
        windows.push(w);
    }
    if windows.is_empty() {
        return None;
    }
    Some(json!({
        "checkedAt": checked_at,
        "windows": windows,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_antigravity_usage_json_multi_pool_buckets() {
        let raw = r#"{
            "status": "SUCCESS",
            "command": {
                "data": {
                    "groups": [
                        {
                            "id": "3p",
                            "label": "Claude and GPT models",
                            "model_ids": ["claude-opus-5-5", "claude-sonnet-4-6"],
                            "buckets": [
                                { "window": "5h", "remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z" },
                                { "window": "weekly", "remaining_fraction": 0.5, "reset_time": "2026-12-13T00:00:00Z" }
                            ]
                        },
                        {
                            "id": "gemini",
                            "label": "Gemini Models",
                            "model_ids": ["gemini-4-neon", "gemini-3-pro"],
                            "buckets": [
                                { "window": "5h", "remaining_fraction": 0.89, "reset_time": "2026-12-07T05:00:00Z" },
                                { "window": "weekly", "remaining_fraction": 0.87, "reset_time": "2026-12-13T02:00:00Z" }
                            ]
                        }
                    ]
                }
            }
        }"#;
        let limits = parse_antigravity_usage_json(raw, "2026-12-07T00:00:00Z")
            .expect("should parse antigravity usage");
        let windows = limits["windows"].as_array().expect("windows array");
        assert_eq!(windows.len(), 4);
        assert_eq!(windows[0]["id"], "3p-5h");
        assert_eq!(windows[0]["usedPercent"], 0.0);
        assert!(windows[0].get("resetsAt").is_none());
        assert_eq!(windows[1]["id"], "gemini-5h");
        assert_eq!(windows[1]["usedPercent"], 11.0);
        assert_eq!(windows[1]["modelIds"][0], "gemini-4-neon");
        assert_eq!(windows[2]["id"], "3p-weekly");
        assert_eq!(windows[2]["usedPercent"], 50.0);
        assert_eq!(windows[3]["id"], "gemini-weekly");
        assert_eq!(windows[3]["usedPercent"], 13.0);
    }

    #[test]
    fn parses_codex_rate_limits_result() {
        let result = json!({
            "rateLimits": {
                "primary": { "usedPercent": 24, "windowDurationMins": 300, "resetsAt": 1796600000 },
                "secondary": { "usedPercent": 41, "windowDurationMins": 10080, "resetsAt": 1797100000 }
            }
        });
        let limits = parse_codex_rate_limits_result(&result, "2026-12-07T00:00:00Z")
            .expect("should parse codex limits");
        let windows = limits["windows"].as_array().expect("windows");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0]["kind"], "session");
        assert_eq!(windows[0]["usedPercent"], 24.0);
        assert_eq!(windows[1]["kind"], "weekly");
        assert_eq!(windows[1]["usedPercent"], 41.0);
    }

    #[test]
    fn parses_claude_usage_response() {
        let payload = json!({
            "five_hour": { "utilization": 18.5, "resets_at": "2026-12-07T05:00:00Z" },
            "seven_day": { "utilization": 32.0, "resets_at": "2026-12-13T00:00:00Z" }
        });
        let limits = parse_claude_usage_response(&payload, "2026-12-07T00:00:00Z")
            .expect("should parse claude limits");
        let windows = limits["windows"].as_array().expect("windows");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0]["id"], "five_hour");
        assert_eq!(windows[0]["usedPercent"], 18.5);
        assert_eq!(windows[1]["id"], "seven_day");
        assert_eq!(windows[1]["usedPercent"], 32.0);
    }

    #[test]
    fn unsupported_providers_are_not_probed() {
        assert!(driver_supports_usage_limits_probe("antigravity"));
        assert!(driver_supports_usage_limits_probe("codex"));
        assert!(driver_supports_usage_limits_probe("claudeAgent"));
        assert!(!driver_supports_usage_limits_probe("kiro"));
        assert!(!driver_supports_usage_limits_probe("opencode"));
        assert!(!driver_supports_usage_limits_probe("pi"));
        assert!(!driver_supports_usage_limits_probe("acpRegistry"));
        assert!(!driver_supports_usage_limits_probe("replay"));
    }
}
