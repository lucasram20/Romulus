//! Scheduled tasks (cron, interval, one-shot, fixed-time, and HMAC-verified webhook dispatch).

use std::collections::BTreeSet;
use std::str::FromStr;
use std::sync::Arc;

use chrono::{DateTime, Datelike, FixedOffset, SecondsFormat, TimeDelta, Utc};
use cron::Schedule;
use hmac::{Hmac, Mac};
use rom_storage::StorageEngine;
use rom_storage::stores::scheduled_tasks;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::error::{RuntimeError, RuntimeResult};

pub use rom_storage::stores::scheduled_tasks::{
    PendingWebhook, RunOutcome, ScheduledTask, WebhookDelivery,
};

type HmacSha256 = Hmac<Sha256>;

/// Maximum number of raw body bytes stored in `scheduled_task_webhook_deliveries`.
const MAX_STORED_WEBHOOK_BODY_BYTES: usize = 64 * 1024;

/// Default replay-key retention window (7 days), matching Milestone 1's `webhookDedupe.ts`.
pub const DEFAULT_WEBHOOK_REPLAY_TTL_SECONDS: i64 = 7 * 24 * 60 * 60;

/// Schedule configuration stored in `scheduled_tasks.schedule_json`.
///
/// Deserialization accepts both Milestone 2 snake_case payloads (`every_seconds`, `run_at`,
/// `time_of_day`, `"type"` or `"kind"`) and Milestone 1 camelCase payloads (`everyMs`, `runAt`,
/// `timeOfDay`, `webhook`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TaskSchedule {
    /// Cron expression schedule (standard 5-field, 6/7-field, or `@shorthand`).
    Cron {
        /// Cron expression string.
        expression: String,
        /// Optional timezone (`"UTC"`, `"Etc/UTC"`, or fixed offset like `"+02:00"`).
        #[serde(skip_serializing_if = "Option::is_none")]
        timezone: Option<String>,
    },
    /// Fixed elapsed-time interval schedule.
    Interval {
        /// Interval duration in seconds.
        every_seconds: u64,
    },
    /// One-shot schedule firing once at `run_at` (RFC 3339 / ISO-8601 timestamp).
    Once {
        /// RFC 3339 timestamp with timezone offset.
        run_at: String,
    },
    /// Milestone 1 fixed wall-clock UTC time-of-day schedule (`fixed_time`).
    FixedTime {
        /// Wall-clock `HH:MM` UTC time of day.
        time_of_day: String,
        /// Optional weekday filter (`0` = Sunday .. `6` = Saturday).
        #[serde(skip_serializing_if = "Option::is_none")]
        weekdays: Option<Vec<u8>>,
    },
    /// Webhook-triggered task (does not fire on a wall-clock timer).
    Webhook,
}

#[derive(Deserialize)]
struct RawTaskSchedule {
    #[serde(rename = "type")]
    schedule_type: Option<String>,
    kind: Option<String>,
    expression: Option<String>,
    timezone: Option<String>,
    #[serde(alias = "everySeconds")]
    every_seconds: Option<u64>,
    #[serde(alias = "everyMs")]
    every_ms: Option<u64>,
    #[serde(alias = "runAt")]
    run_at: Option<String>,
    #[serde(alias = "timeOfDay")]
    time_of_day: Option<String>,
    weekdays: Option<Vec<u8>>,
}

impl<'de> Deserialize<'de> for TaskSchedule {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawTaskSchedule::deserialize(deserializer)?;
        let tag = raw
            .schedule_type
            .or(raw.kind)
            .ok_or_else(|| serde::de::Error::missing_field("type"))?;
        match tag.as_str() {
            "cron" => {
                let expression = raw
                    .expression
                    .ok_or_else(|| serde::de::Error::missing_field("expression"))?;
                Ok(Self::Cron {
                    expression,
                    timezone: raw.timezone,
                })
            }
            "interval" => {
                if let Some(every_seconds) = raw.every_seconds {
                    Ok(Self::Interval { every_seconds })
                } else if let Some(every_ms) = raw.every_ms {
                    if every_ms == 0 {
                        return Err(serde::de::Error::custom(
                            "interval everyMs must be greater than zero",
                        ));
                    }
                    Ok(Self::Interval {
                        every_seconds: every_ms.div_ceil(1000),
                    })
                } else {
                    Err(serde::de::Error::missing_field("every_seconds"))
                }
            }
            "once" => {
                let run_at = raw
                    .run_at
                    .ok_or_else(|| serde::de::Error::missing_field("run_at"))?;
                Ok(Self::Once { run_at })
            }
            "fixed_time" | "fixedTime" => {
                let time_of_day = raw
                    .time_of_day
                    .ok_or_else(|| serde::de::Error::missing_field("time_of_day"))?;
                Ok(Self::FixedTime {
                    time_of_day,
                    weekdays: raw.weekdays,
                })
            }
            "webhook" => Ok(Self::Webhook),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["cron", "interval", "once", "fixed_time", "webhook"],
            )),
        }
    }
}

/// Formats a UTC timestamp using the canonical Milestone 1/2 millisecond ISO-8601 format
/// (`YYYY-MM-DDTHH:MM:SS.sssZ`), which sorts identically lexicographically and chronologically.
#[must_use]
pub fn format_utc_iso(timestamp: DateTime<Utc>) -> String {
    timestamp.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Parses a standard 5-field POSIX cron expression (`min hour dom month dow`), a 6/7-field
/// `cron` expression (`sec min hour dom month dow [year]`), or a `@shorthand` (`@hourly`,
/// `@daily`, `@midnight`, `@weekly`, `@monthly`, `@yearly`, `@annually`).
///
/// For 5-field POSIX expressions, seconds default to `0` and numeric day-of-week values are
/// translated from POSIX (`0`/`7` = Sunday, `1`..=`6` = Monday..Saturday) to `cron` 0.15's
/// `1`..=`7` convention (`1` = Sunday, `2`..=`7` = Monday..Saturday).
pub fn parse_cron_schedule(expr: &str) -> RuntimeResult<Schedule> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err(RuntimeError::InvalidInput(
            "cron expression must not be empty".to_owned(),
        ));
    }

    let fields: Vec<&str> = trimmed.split_whitespace().collect();
    let normalized = match fields.as_slice() {
        [shorthand] if shorthand.starts_with('@') => {
            if shorthand.eq_ignore_ascii_case("@annually") {
                "@yearly".to_owned()
            } else if shorthand.eq_ignore_ascii_case("@midnight") {
                "@daily".to_owned()
            } else {
                (*shorthand).to_owned()
            }
        }
        [min, hour, dom, mon, dow] => {
            let cron_dow = normalize_posix_dow(dow)?;
            format!("0 {min} {hour} {dom} {mon} {cron_dow}")
        }
        [_, _, _, _, _, _] | [_, _, _, _, _, _, _] => fields.join(" "),
        _ => {
            return Err(RuntimeError::InvalidInput(format!(
                "cron expression must contain 5, 6, or 7 fields (or @shorthand), got {}",
                fields.len()
            )));
        }
    };

    Schedule::from_str(&normalized).map_err(|err| {
        RuntimeError::InvalidInput(format!("invalid cron expression '{expr}': {err}"))
    })
}

fn posix_dow_to_cron(day: u32) -> u32 {
    if day == 0 || day == 7 { 1 } else { day + 1 }
}

fn is_ascii_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

fn normalize_posix_dow(dow: &str) -> RuntimeResult<String> {
    let mut normalized_parts = Vec::new();
    for part in dow.split(',') {
        if part.is_empty() {
            return Err(RuntimeError::InvalidInput(format!(
                "empty day-of-week item in cron field '{dow}'"
            )));
        }
        let (base, step) = match part.split_once('/') {
            Some((b, s)) => {
                let parsed: usize = s.parse().map_err(|_| {
                    RuntimeError::InvalidInput(format!(
                        "invalid step '{s}' in day-of-week field '{dow}'"
                    ))
                })?;
                if !(1..=7).contains(&parsed) {
                    return Err(RuntimeError::InvalidInput(format!(
                        "day-of-week step must be between 1 and 7, got {parsed}"
                    )));
                }
                (b, Some(parsed))
            }
            None => (part, None),
        };

        if base == "*" || base == "?" {
            match step {
                Some(s) => normalized_parts.push(format!("{base}/{s}")),
                None => normalized_parts.push(base.to_owned()),
            }
            continue;
        }

        if let Some((start_str, end_str)) = base.split_once('-')
            && is_ascii_digits(start_str)
            && is_ascii_digits(end_str)
        {
            let start: u32 = start_str.parse().map_err(|_| {
                RuntimeError::InvalidInput(format!("invalid day-of-week start '{start_str}'"))
            })?;
            let end: u32 = end_str.parse().map_err(|_| {
                RuntimeError::InvalidInput(format!("invalid day-of-week end '{end_str}'"))
            })?;
            if start > 7 || end > 7 || start > end {
                return Err(RuntimeError::InvalidInput(format!(
                    "invalid day-of-week range '{start}-{end}'"
                )));
            }
            if step.is_none() && end < 7 {
                normalized_parts.push(format!("{}-{}", start + 1, end + 1));
            } else {
                let step_size = step.unwrap_or(1);
                let ordinals: BTreeSet<u32> = (start..=end)
                    .step_by(step_size)
                    .map(posix_dow_to_cron)
                    .collect();
                for ordinal in ordinals {
                    normalized_parts.push(ordinal.to_string());
                }
            }
            continue;
        }

        if is_ascii_digits(base) {
            let day: u32 = base.parse().map_err(|_| {
                RuntimeError::InvalidInput(format!("invalid day-of-week value '{base}'"))
            })?;
            if day > 7 {
                return Err(RuntimeError::InvalidInput(format!(
                    "day-of-week value must be between 0 and 7, got {day}"
                )));
            }
            if let Some(step_size) = step {
                if day == 7 {
                    normalized_parts.push("1".to_owned());
                } else {
                    let ordinals: BTreeSet<u32> = (day..=6)
                        .step_by(step_size)
                        .map(posix_dow_to_cron)
                        .collect();
                    for ordinal in ordinals {
                        normalized_parts.push(ordinal.to_string());
                    }
                }
            } else {
                normalized_parts.push(posix_dow_to_cron(day).to_string());
            }
            continue;
        }

        normalized_parts.push(part.to_owned());
    }

    Ok(normalized_parts.join(","))
}

enum CronTimezone {
    Utc,
    Fixed(FixedOffset),
}

fn parse_cron_timezone(timezone: Option<&str>) -> RuntimeResult<CronTimezone> {
    let Some(raw) = timezone else {
        return Ok(CronTimezone::Utc);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("UTC")
        || trimmed.eq_ignore_ascii_case("Etc/UTC")
        || trimmed.eq_ignore_ascii_case("GMT")
        || trimmed.eq_ignore_ascii_case("Z")
    {
        return Ok(CronTimezone::Utc);
    }

    let bytes = trimmed.as_bytes();
    let sign = match bytes.first() {
        Some(b'+') => 1i32,
        Some(b'-') => -1i32,
        _ => {
            return Err(RuntimeError::InvalidInput(format!(
                "unsupported cron timezone '{trimmed}' (expected UTC or fixed offset ±HH:MM)"
            )));
        }
    };
    let rest = trimmed.get(1..).unwrap_or("");
    let (hour_str, minute_str) = match rest.split_once(':') {
        Some((h, m)) if h.len() == 2 && m.len() == 2 => (h, m),
        None if rest.is_ascii() && rest.len() == 4 => (&rest[..2], &rest[2..]),
        _ => {
            return Err(RuntimeError::InvalidInput(format!(
                "invalid fixed timezone offset '{trimmed}' (expected ±HH:MM)"
            )));
        }
    };
    if !is_ascii_digits(hour_str) || !is_ascii_digits(minute_str) {
        return Err(RuntimeError::InvalidInput(format!(
            "invalid fixed timezone offset digits in '{trimmed}'"
        )));
    }
    let hours: i32 = hour_str.parse().map_err(|_| {
        RuntimeError::InvalidInput(format!("invalid timezone offset hours in '{trimmed}'"))
    })?;
    let minutes: i32 = minute_str.parse().map_err(|_| {
        RuntimeError::InvalidInput(format!("invalid timezone offset minutes in '{trimmed}'"))
    })?;
    if !(0..=23).contains(&hours) || !(0..=59).contains(&minutes) {
        return Err(RuntimeError::InvalidInput(format!(
            "timezone offset out of range in '{trimmed}'"
        )));
    }
    let total_seconds = sign * (hours * 3600 + minutes * 60);
    let offset = FixedOffset::east_opt(total_seconds).ok_or_else(|| {
        RuntimeError::InvalidInput(format!("timezone offset out of range in '{trimmed}'"))
    })?;
    Ok(CronTimezone::Fixed(offset))
}

fn parse_time_of_day(value: &str) -> RuntimeResult<(u32, u32)> {
    let trimmed = value.trim();
    let Some((hour_str, minute_str)) = trimmed.split_once(':') else {
        return Err(RuntimeError::InvalidInput(format!(
            "invalid time_of_day '{value}' (expected HH:MM)"
        )));
    };
    if minute_str.len() != 2
        || hour_str.is_empty()
        || hour_str.len() > 2
        || !is_ascii_digits(hour_str)
        || !is_ascii_digits(minute_str)
    {
        return Err(RuntimeError::InvalidInput(format!(
            "invalid time_of_day '{value}' (expected HH:MM)"
        )));
    }
    let hour: u32 = hour_str.parse().map_err(|_| {
        RuntimeError::InvalidInput(format!("invalid hour in time_of_day '{value}'"))
    })?;
    let minute: u32 = minute_str.parse().map_err(|_| {
        RuntimeError::InvalidInput(format!("invalid minute in time_of_day '{value}'"))
    })?;
    if hour > 23 || minute > 59 {
        return Err(RuntimeError::InvalidInput(format!(
            "time_of_day out of range: '{value}'"
        )));
    }
    Ok((hour, minute))
}

/// Computes the next UTC fire time strictly after `after` for `schedule`.
///
/// Returns `Ok(None)` for one-shot schedules whose `run_at` is at or before `after`, for webhook
/// schedules, or when a cron schedule has no future occurrence.
pub fn compute_next_run_at(
    schedule: &TaskSchedule,
    after: DateTime<Utc>,
) -> RuntimeResult<Option<DateTime<Utc>>> {
    match schedule {
        TaskSchedule::Cron {
            expression,
            timezone,
        } => {
            let parsed = parse_cron_schedule(expression)?;
            match parse_cron_timezone(timezone.as_deref())? {
                CronTimezone::Utc => Ok(parsed.after(&after).next()),
                CronTimezone::Fixed(offset) => {
                    let localized = after.with_timezone(&offset);
                    Ok(parsed
                        .after(&localized)
                        .next()
                        .map(|dt| dt.with_timezone(&Utc)))
                }
            }
        }
        TaskSchedule::Interval { every_seconds } => {
            if *every_seconds == 0 {
                return Err(RuntimeError::InvalidInput(
                    "interval every_seconds must be greater than zero".to_owned(),
                ));
            }
            let seconds = i64::try_from(*every_seconds).map_err(|_| {
                RuntimeError::InvalidInput("interval every_seconds overflows i64".to_owned())
            })?;
            let next = after
                .checked_add_signed(TimeDelta::seconds(seconds))
                .ok_or_else(|| {
                    RuntimeError::InvalidInput("interval schedule overflows timestamp".to_owned())
                })?;
            Ok(Some(next))
        }
        TaskSchedule::Once { run_at } => {
            let parsed = DateTime::parse_from_rfc3339(run_at.trim())
                .map_err(|err| {
                    RuntimeError::InvalidInput(format!(
                        "invalid once run_at timestamp '{run_at}': {err}"
                    ))
                })?
                .with_timezone(&Utc);
            if parsed > after {
                Ok(Some(parsed))
            } else {
                Ok(None)
            }
        }
        TaskSchedule::FixedTime {
            time_of_day,
            weekdays,
        } => {
            let (hour, minute) = parse_time_of_day(time_of_day)?;
            if let Some(days) = weekdays
                && days.iter().any(|&day| day > 6)
            {
                return Err(RuntimeError::InvalidInput(
                    "fixed_time weekdays must be in 0..=6 (0 = Sunday)".to_owned(),
                ));
            }
            let base_date = after.date_naive();
            for offset in 0..=7i64 {
                let Some(date) = base_date.checked_add_signed(TimeDelta::days(offset)) else {
                    break;
                };
                let Some(naive) = date.and_hms_opt(hour, minute, 0) else {
                    continue;
                };
                let candidate = DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc);
                if candidate <= after {
                    continue;
                }
                if let Some(days) = weekdays
                    && !days.is_empty()
                {
                    let weekday = candidate.weekday().num_days_from_sunday() as u8;
                    if !days.contains(&weekday) {
                        continue;
                    }
                }
                return Ok(Some(candidate));
            }
            Ok(None)
        }
        TaskSchedule::Webhook => Ok(None),
    }
}

/// Computes the lowercase hex HMAC-SHA256 digest for a webhook payload.
pub fn sign_webhook_body(secret: &str, body: &[u8]) -> RuntimeResult<String> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|err| RuntimeError::Crypto(format!("invalid HMAC-SHA256 key: {err}")))?;
    mac.update(body);
    Ok(hex::encode(mac.finalize().into_bytes()))
}

/// Verifies an HMAC-SHA256 hex webhook signature using constant-time byte comparison.
///
/// Accepts either raw hex or a `"sha256="` (case-insensitive) prefixed hex header value.
#[must_use]
pub fn verify_webhook_signature(secret: &str, body: &[u8], signature_header: &str) -> bool {
    let trimmed = signature_header.trim();
    let hex_signature = if let Some(prefix) = trimmed.get(..7)
        && prefix.eq_ignore_ascii_case("sha256=")
    {
        trimmed.get(7..).unwrap_or("")
    } else {
        trimmed
    };

    let Ok(provided) = hex::decode(hex_signature) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    let expected = mac.finalize().into_bytes();
    let expected_bytes: &[u8] = &expected;
    bool::from(expected_bytes.ct_eq(&provided))
}

/// Parameters for an incoming scheduled-task webhook delivery.
#[derive(Debug, Clone)]
pub struct WebhookDeliveryInput<'a> {
    /// Stable delivery identifier (e.g. UUID or carrier delivery header).
    pub delivery_id: &'a str,
    /// Target scheduled task id.
    pub task_id: &'a str,
    /// Optional deduplication replay key scoped to `(task_id, replay_key)`.
    pub replay_key: Option<&'a str>,
    /// Optional raw signature header value (raw hex or `"sha256=<hex>"`).
    pub signature_header: Option<&'a str>,
    /// HTTP method (`POST`, etc.).
    pub method: &'a str,
    /// Raw query string without leading `?`.
    pub query: &'a str,
    /// Redacted headers serialized as JSON object.
    pub headers_json: &'a str,
    /// Raw request body bytes used for HMAC verification and audit storage.
    pub body: &'a [u8],
    /// Receive timestamp in UTC.
    pub received_at: DateTime<Utc>,
    /// Replay-key TTL in seconds (clamped to >= 1).
    pub replay_ttl_seconds: i64,
}

/// Outcome of atomically ingesting a webhook delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhookIngestOutcome {
    /// Signature verified (or no secret required) and delivery was not seen before.
    Accepted {
        /// Recorded delivery id.
        delivery_id: String,
    },
    /// Delivery or replay key was already accepted within its replay window.
    Duplicate {
        /// Recorded delivery id.
        delivery_id: String,
    },
    /// Task requires a webhook secret and the provided signature did not match.
    RejectedSignature {
        /// Recorded delivery id.
        delivery_id: String,
    },
    /// Target task is currently disabled.
    TaskDisabled {
        /// Recorded delivery id.
        delivery_id: String,
    },
}

/// Service managing scheduled tasks, next-run computation, run outcomes, and webhook ingestion.
#[derive(Debug, Clone)]
pub struct ScheduledTaskService {
    storage: Arc<StorageEngine>,
}

impl ScheduledTaskService {
    /// Creates a scheduled task service backed by `storage`.
    #[must_use]
    pub fn new(storage: Arc<StorageEngine>) -> Self {
        Self { storage }
    }

    /// Returns the underlying storage engine handle.
    #[must_use]
    pub fn storage(&self) -> &Arc<StorageEngine> {
        &self.storage
    }

    /// Creates a new scheduled task, validating its `schedule_json` and populating `next_run_at`
    /// when enabled and unset.
    pub fn create_task(
        &self,
        mut task: ScheduledTask,
        now: DateTime<Utc>,
    ) -> RuntimeResult<ScheduledTask> {
        validate_task_identifiers(&task)?;
        let schedule: TaskSchedule = serde_json::from_str(&task.schedule_json)?;
        let now_iso = format_utc_iso(now);

        if task.created_at.is_empty() {
            task.created_at = now_iso.clone();
        }
        if task.updated_at.is_empty() {
            task.updated_at = now_iso;
        }
        if task.last_run_status.is_empty() {
            task.last_run_status = "never".to_owned();
        }
        if task.thread_mode.is_empty() {
            task.thread_mode = "new_thread".to_owned();
        }
        if task.enabled && task.next_run_at.is_none() {
            task.next_run_at = compute_next_run_at(&schedule, now)?.map(format_utc_iso);
        }

        let outcome: RuntimeResult<()> = self.storage.with_write_tx(|conn| {
            if scheduled_tasks::find_task(conn, &task.task_id)?.is_some() {
                return Ok(Err(RuntimeError::Conflict(format!(
                    "scheduled task '{}' already exists",
                    task.task_id
                ))));
            }
            scheduled_tasks::upsert_task(conn, &task)?;
            Ok(Ok(()))
        })?;
        outcome?;
        Ok(task)
    }

    /// Fetches a single scheduled task by id.
    pub fn get_task(&self, task_id: &str) -> RuntimeResult<Option<ScheduledTask>> {
        let task = self
            .storage
            .read(|conn| scheduled_tasks::find_task(conn, task_id))?;
        Ok(task)
    }

    /// Lists all scheduled tasks belonging to `project_id`, ordered by next fire time.
    pub fn list_tasks(&self, project_id: &str) -> RuntimeResult<Vec<ScheduledTask>> {
        let tasks = self
            .storage
            .read(|conn| scheduled_tasks::list_tasks(conn, project_id))?;
        Ok(tasks)
    }

    /// Updates an existing scheduled task, validating its `schedule_json` and recomputing
    /// `next_run_at` when enabled and unset.
    pub fn update_task(
        &self,
        mut task: ScheduledTask,
        now: DateTime<Utc>,
    ) -> RuntimeResult<ScheduledTask> {
        validate_task_identifiers(&task)?;
        let schedule: TaskSchedule = serde_json::from_str(&task.schedule_json)?;
        task.updated_at = format_utc_iso(now);
        if task.enabled && task.next_run_at.is_none() {
            task.next_run_at = compute_next_run_at(&schedule, now)?.map(format_utc_iso);
        }

        let outcome: RuntimeResult<()> = self.storage.with_write_tx(|conn| {
            if scheduled_tasks::find_task(conn, &task.task_id)?.is_none() {
                return Ok(Err(RuntimeError::NotFound(format!(
                    "scheduled task '{}' not found",
                    task.task_id
                ))));
            }
            scheduled_tasks::upsert_task(conn, &task)?;
            Ok(Ok(()))
        })?;
        outcome?;
        Ok(task)
    }

    /// Arms or disarms a scheduled task, returning `false` when it does not exist.
    pub fn set_enabled(
        &self,
        task_id: &str,
        enabled: bool,
        now: DateTime<Utc>,
    ) -> RuntimeResult<bool> {
        let updated_at = format_utc_iso(now);
        let changed = self.storage.with_write_tx(|conn| {
            scheduled_tasks::set_enabled(conn, task_id, enabled, &updated_at)
        })?;
        Ok(changed)
    }

    /// Deletes a scheduled task (and cascades its pending webhooks and replay keys).
    pub fn delete_task(&self, task_id: &str) -> RuntimeResult<bool> {
        let deleted = self
            .storage
            .with_write_tx(|conn| scheduled_tasks::delete_task(conn, task_id))?;
        Ok(deleted)
    }

    /// Lists enabled tasks whose `next_run_at` is at or before `now`.
    pub fn list_due_tasks(
        &self,
        now: DateTime<Utc>,
        limit: u32,
    ) -> RuntimeResult<Vec<ScheduledTask>> {
        let now_iso = format_utc_iso(now);
        let tasks = self
            .storage
            .read(|conn| scheduled_tasks::list_due_tasks(conn, &now_iso, limit))?;
        Ok(tasks)
    }

    /// Records the outcome of a task run and recomputes `next_run_at` from the stored schedule.
    pub fn record_run_outcome(
        &self,
        task_id: &str,
        status: &str,
        error: Option<String>,
        ran_at: DateTime<Utc>,
    ) -> RuntimeResult<RunOutcome> {
        if !matches!(status, "running" | "succeeded" | "failed") {
            return Err(RuntimeError::InvalidInput(format!(
                "invalid run outcome status '{status}' (expected running, succeeded, or failed)"
            )));
        }

        let result: RuntimeResult<RunOutcome> = self.storage.with_write_tx(|conn| {
            let Some(task) = scheduled_tasks::find_task(conn, task_id)? else {
                return Ok(Err(RuntimeError::NotFound(format!(
                    "scheduled task '{task_id}' not found"
                ))));
            };
            let schedule: TaskSchedule = match serde_json::from_str(&task.schedule_json) {
                Ok(parsed) => parsed,
                Err(err) => return Ok(Err(RuntimeError::Json(err))),
            };
            let next_run_at = if task.enabled {
                match compute_next_run_at(&schedule, ran_at) {
                    Ok(next) => next.map(format_utc_iso),
                    Err(err) => return Ok(Err(err)),
                }
            } else {
                None
            };

            let outcome = RunOutcome {
                ran_at: format_utc_iso(ran_at),
                status: status.to_owned(),
                error,
                next_run_at,
            };
            scheduled_tasks::record_run(conn, task_id, &outcome)?;
            Ok(Ok(outcome))
        })?;
        result
    }

    /// Validates an incoming webhook delivery's HMAC signature and atomically records
    /// replay-deduplicated delivery state in SQLite.
    pub fn ingest_webhook_delivery(
        &self,
        input: WebhookDeliveryInput<'_>,
    ) -> RuntimeResult<WebhookIngestOutcome> {
        if input.delivery_id.trim().is_empty() {
            return Err(RuntimeError::InvalidInput(
                "webhook delivery_id must not be empty".to_owned(),
            ));
        }

        let (logged_body, body_truncated) =
            truncate_utf8(input.body, MAX_STORED_WEBHOOK_BODY_BYTES);
        let body_bytes = i64::try_from(input.body.len()).unwrap_or(i64::MAX);
        let received_at_iso = format_utc_iso(input.received_at);
        let now_ms = input.received_at.timestamp_millis();
        let replay_ttl_ms = input.replay_ttl_seconds.max(1).saturating_mul(1000);
        let replay_expires_at = now_ms.saturating_add(replay_ttl_ms);

        let result: RuntimeResult<WebhookIngestOutcome> = self.storage.with_write_tx(|conn| {
            let Some(task) = scheduled_tasks::find_task(conn, input.task_id)? else {
                return Ok(Err(RuntimeError::NotFound(format!(
                    "scheduled task '{}' not found",
                    input.task_id
                ))));
            };

            let signature_verified = match task.webhook_secret.as_deref() {
                Some(secret) if !secret.is_empty() => input
                    .signature_header
                    .is_some_and(|header| verify_webhook_signature(secret, input.body, header)),
                _ => true,
            };

            let make_delivery = |outcome: &str, error: Option<String>| WebhookDelivery {
                delivery_id: input.delivery_id.to_owned(),
                task_id: input.task_id.to_owned(),
                received_at: received_at_iso.clone(),
                method: input.method.to_owned(),
                query: input.query.to_owned(),
                headers_json: input.headers_json.to_owned(),
                body: logged_body.clone(),
                body_bytes,
                body_truncated,
                outcome: outcome.to_owned(),
                signature_verified,
                missing_fields_json: "[]".to_owned(),
                rendered_prompt: None,
                error,
            };

            if !signature_verified {
                let delivery = make_delivery(
                    "rejected",
                    Some("webhook HMAC-SHA256 signature verification failed".to_owned()),
                );
                scheduled_tasks::record_delivery(conn, &delivery)?;
                return Ok(Ok(WebhookIngestOutcome::RejectedSignature {
                    delivery_id: input.delivery_id.to_owned(),
                }));
            }

            if !task.enabled {
                let delivery =
                    make_delivery("rejected", Some("scheduled task is disabled".to_owned()));
                scheduled_tasks::record_delivery(conn, &delivery)?;
                return Ok(Ok(WebhookIngestOutcome::TaskDisabled {
                    delivery_id: input.delivery_id.to_owned(),
                }));
            }

            scheduled_tasks::prune_replay_keys(conn, now_ms)?;

            if let Some(replay_key) = input.replay_key.filter(|key| !key.is_empty()) {
                let claimed = scheduled_tasks::record_replay_key(
                    conn,
                    input.task_id,
                    replay_key,
                    input.delivery_id,
                    replay_expires_at,
                )?;
                if !claimed {
                    let delivery =
                        make_delivery("duplicate", Some("duplicate webhook replay key".to_owned()));
                    scheduled_tasks::record_delivery(conn, &delivery)?;
                    return Ok(Ok(WebhookIngestOutcome::Duplicate {
                        delivery_id: input.delivery_id.to_owned(),
                    }));
                }
            }

            let delivery = make_delivery("accepted", None);
            let inserted = scheduled_tasks::record_delivery(conn, &delivery)?;
            if !inserted {
                return Ok(Ok(WebhookIngestOutcome::Duplicate {
                    delivery_id: input.delivery_id.to_owned(),
                }));
            }

            Ok(Ok(WebhookIngestOutcome::Accepted {
                delivery_id: input.delivery_id.to_owned(),
            }))
        })?;
        result
    }

    /// Reads one recorded webhook delivery by id.
    pub fn get_webhook_delivery(
        &self,
        delivery_id: &str,
    ) -> RuntimeResult<Option<WebhookDelivery>> {
        let delivery = self
            .storage
            .read(|conn| scheduled_tasks::find_delivery(conn, delivery_id))?;
        Ok(delivery)
    }
}

fn validate_task_identifiers(task: &ScheduledTask) -> RuntimeResult<()> {
    if task.task_id.trim().is_empty() {
        return Err(RuntimeError::InvalidInput(
            "scheduled task task_id must not be empty".to_owned(),
        ));
    }
    if task.project_id.trim().is_empty() {
        return Err(RuntimeError::InvalidInput(
            "scheduled task project_id must not be empty".to_owned(),
        ));
    }
    Ok(())
}

fn truncate_utf8(bytes: &[u8], max_bytes: usize) -> (String, bool) {
    let text = String::from_utf8_lossy(bytes);
    if text.len() <= max_bytes {
        return (text.into_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}
