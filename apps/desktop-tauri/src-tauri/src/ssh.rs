//! Desktop SSH host discovery, target validation, tunnel claim lifecycle, password prompt
//! coordination, and route-verified loopback HTTP helpers.

use std::collections::{HashMap, HashSet};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, TimeDelta, Utc};
use dashmap::DashMap;
use parking_lot::Mutex;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use rom_runtime::remote::{
    DEFAULT_REMOTE_SERVER_PORT, DEFAULT_SSH_PORT, RemoteServerOwnership, RouteTarget,
    SshCleanupPlan, SshTunnelDescriptor, VerifiedRoute, environment_id_in, is_loopback_host,
    verify_route_identity,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::oneshot;
use url::Url;
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};
use crate::events;
use crate::state::DesktopState;

const LAUNCHER_ID_FILE: &str = "ssh-launcher-id";
const SSH_HTTP_TIMEOUT_SECS: u64 = 10;
const SSH_RESOLVE_TIMEOUT_SECS: u64 = 5;
const DEFAULT_PASSWORD_PROMPT_TIMEOUT_SECS: i64 = 180;
const SSH_USER_AGENT: &str = concat!("Romulus/", env!("CARGO_PKG_VERSION"));

/// Default per-stage wait for a remote managed server PID to exit during reconnect (5 seconds).
pub const REMOTE_PID_EXIT_WAIT_MS: u64 = 5_000;

/// Number of PID exit wait stages accounted for in the remote launch lock budget (graceful stop,
/// pre-existing teardown wait, and post-SIGKILL exit wait).
pub const REMOTE_PID_EXIT_WAIT_STAGES: u64 = 3;

/// Default timeout for a single SSH loopback HTTP readiness probe (2 seconds).
pub const SSH_READY_PROBE_TIMEOUT_MS: u64 = 2_000;

const WELL_KNOWN_ENVIRONMENT_PATH: &str = "/.well-known/t3/environment";
const OAUTH_TOKEN_PATH: &str = "/oauth/token";
const AUTH_SESSION_PATH: &str = "/api/auth/session";
const AUTH_TOKEN_EXCHANGE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const AUTH_ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";
const AUTH_BOOTSTRAP_TOKEN_TYPE: &str = "urn:t3:params:oauth:token-type:environment-bootstrap";

/// Target descriptor matching `DesktopSshEnvironmentTargetSchema` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSshEnvironmentTarget {
    /// SSH host alias (or hostname when connecting directly).
    pub alias: String,
    /// Resolved target hostname or IP address.
    pub hostname: String,
    /// Optional SSH username.
    pub username: Option<String>,
    /// Optional SSH daemon port.
    pub port: Option<u16>,
}

/// Source where an SSH host entry was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SshHostSource {
    /// Discovered from `~/.ssh/config`.
    SshConfig,
    /// Discovered from `~/.ssh/known_hosts`.
    KnownHosts,
}

/// Discovered SSH host entry compatible with `DesktopDiscoveredSshHostSchema`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredSshHost {
    /// Concrete `Host` alias from SSH config (or hostname from `known_hosts`).
    pub alias: String,
    /// Configured `HostName` (with `%h` expanded) or the alias itself when omitted.
    pub hostname: String,
    /// Optional configured `User`.
    pub username: Option<String>,
    /// Optional configured `Port`.
    pub port: Option<u16>,
    /// Optional configured `IdentityFile` path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    /// Where the host was discovered.
    pub source: SshHostSource,
}

/// Options accepted by `desktop_ensure_ssh_environment`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSshEnvironmentEnsureOptions {
    /// Whether to request a one-time pairing token from the remote server.
    #[serde(default)]
    pub issue_pairing_token: Option<bool>,
    /// Whether to allocate a tracked tunnel claim token for onboarding.
    #[serde(default)]
    pub claim_tunnel: Option<bool>,
}

/// Remote Romulus server lifecycle ownership kind on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RemoteServerKind {
    /// Discovered already running (never stopped on disconnect).
    External,
    /// Started and owned by this launcher instance.
    Managed,
}

impl From<RemoteServerOwnership> for RemoteServerKind {
    fn from(ownership: RemoteServerOwnership) -> Self {
        match ownership {
            RemoteServerOwnership::StartedByLauncher => Self::Managed,
            RemoteServerOwnership::DiscoveredExisting => Self::External,
        }
    }
}

/// Bootstrap payload returned by `desktop_ensure_ssh_environment`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSshEnvironmentBootstrap {
    /// Validated SSH target.
    pub target: DesktopSshEnvironmentTarget,
    /// Local loopback HTTP origin forwarded to the remote server.
    pub http_base_url: String,
    /// Local loopback WebSocket origin forwarded to the remote server.
    pub ws_base_url: String,
    /// Optional one-time pairing credential when issued.
    pub pairing_token: Option<String>,
    /// Opaque claim token bound to this active tunnel when `claim_tunnel` was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_claim: Option<String>,
    /// Remote loopback port the remote Romulus server listens on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_port: Option<u16>,
    /// Whether the remote server is external (discovered) or managed by this launcher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_server_kind: Option<RemoteServerKind>,
}

/// Password prompt event emitted over `desktop:ssh-password-prompt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSshPasswordPromptRequest {
    /// Unique identifier used to match `desktop_resolve_ssh_password_prompt`.
    pub request_id: String,
    /// SSH destination label shown to the user.
    pub destination: String,
    /// Optional SSH username.
    pub username: Option<String>,
    /// Human-readable prompt string from SSH.
    pub prompt: String,
    /// ISO-8601 UTC expiration timestamp.
    pub expires_at: String,
}

/// OAuth token exchange response matching `AuthAccessTokenResult` in `packages/contracts/src/auth.ts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthAccessTokenResult {
    /// Issued access token.
    pub access_token: String,
    /// Token type URI (`urn:ietf:params:oauth:token-type:access_token`).
    pub issued_token_type: String,
    /// Authorization scheme (`Bearer` or `DPoP`).
    pub token_type: String,
    /// Lifetime in seconds.
    pub expires_in: f64,
    /// Space-delimited granted scopes.
    pub scope: String,
}

/// Outcome returned when releasing a tunnel claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelReleaseOutcome {
    /// Remaining active claim count on the tunnel after this release.
    pub remaining_claims: usize,
    /// Whether releasing this claim tore down the tunnel.
    pub tunnel_closed: bool,
    /// Cleanup plan applied if the tunnel was closed.
    pub cleanup_plan: Option<SshCleanupPlan>,
}

// -----------------------------------------------------------------------------
// Pure `~/.ssh/config` and `~/.ssh/known_hosts` parsers
// -----------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SshConfigRule {
    patterns: Option<Vec<String>>,
    directive: String,
    value: String,
}

/// Parses OpenSSH client config text (`~/.ssh/config`) into concrete [`DiscoveredSshHost`] records.
///
/// Wildcard patterns (`*`, `?`), negated patterns (`!`), `Match`-only entries, and option-like
/// tokens starting with `-` are excluded from the returned concrete alias list, while wildcard
/// blocks still supply inherited `HostName`, `User`, `Port`, and `IdentityFile` defaults using
/// OpenSSH's first-match-wins precedence.
#[must_use]
pub fn parse_ssh_config(contents: &str) -> Vec<DiscoveredSshHost> {
    let mut concrete_aliases: Vec<String> = Vec::new();
    let mut seen_aliases: HashSet<String> = HashSet::new();
    let mut rules: Vec<SshConfigRule> = Vec::new();
    let mut current_patterns: Option<Vec<String>> = Some(vec!["*".to_owned()]);

    for raw_line in contents.lines() {
        let Some((directive, args)) = parse_ssh_config_line(raw_line) else {
            continue;
        };

        match directive.as_str() {
            "host" => {
                if args.is_empty() {
                    current_patterns = None;
                    continue;
                }
                for alias in &args {
                    if is_concrete_ssh_alias(alias) && seen_aliases.insert(alias.clone()) {
                        concrete_aliases.push(alias.clone());
                    }
                }
                current_patterns = Some(args);
            }
            "match" => {
                // `Match` blocks have runtime predicates we cannot evaluate statically; reset
                // current host scope so directives inside `Match` do not bleed into earlier hosts.
                current_patterns = None;
            }
            "hostname" | "user" | "port" | "identityfile" => {
                if let Some(value) = args.first()
                    && !value.is_empty()
                {
                    rules.push(SshConfigRule {
                        patterns: current_patterns.clone(),
                        directive,
                        value: value.clone(),
                    });
                }
            }
            _ => {}
        }
    }

    let mut hosts = Vec::with_capacity(concrete_aliases.len());
    for alias in concrete_aliases {
        let raw_hostname = first_matching_directive(&alias, "hostname", &rules)
            .and_then(|value| expand_hostname_tokens(value, &alias));
        let hostname = raw_hostname.unwrap_or_else(|| alias.clone());
        if validate_ssh_token(&hostname, "SSH hostname").is_err() {
            continue;
        }

        let username = first_matching_directive(&alias, "user", &rules)
            .filter(|value| validate_ssh_token(value, "SSH user").is_ok())
            .map(str::to_owned);

        let port = first_matching_directive(&alias, "port", &rules)
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|&port| port > 0);

        let identity_file =
            first_matching_directive(&alias, "identityfile", &rules).map(str::to_owned);

        hosts.push(DiscoveredSshHost {
            alias,
            hostname,
            username,
            port,
            identity_file,
            source: SshHostSource::SshConfig,
        });
    }

    hosts.sort_by(|left, right| left.alias.cmp(&right.alias));
    hosts
}

/// Parses OpenSSH `known_hosts` text into concrete non-hashed [`DiscoveredSshHost`] records.
#[must_use]
pub fn parse_known_hosts(contents: &str) -> Vec<DiscoveredSshHost> {
    let mut hosts: HashMap<(String, Option<u16>), DiscoveredSshHost> = HashMap::new();

    for raw_line in contents.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let without_marker = trimmed
            .strip_prefix("@cert-authority")
            .map_or(trimmed, str::trim_start);
        let Some(host_field) = without_marker.split_whitespace().next() else {
            continue;
        };
        if host_field.is_empty() || host_field.starts_with('|') || host_field.starts_with('@') {
            continue;
        }

        for entry in host_field.split(',') {
            let Some((hostname, port)) = parse_known_host_token(entry.trim()) else {
                continue;
            };
            if !is_concrete_ssh_alias(&hostname) {
                continue;
            }
            hosts
                .entry((hostname.to_ascii_lowercase(), port))
                .or_insert_with(|| DiscoveredSshHost {
                    alias: hostname.clone(),
                    hostname,
                    username: None,
                    port,
                    identity_file: None,
                    source: SshHostSource::KnownHosts,
                });
        }
    }

    let mut result: Vec<DiscoveredSshHost> = hosts.into_values().collect();
    result.sort_by(|left, right| {
        left.alias
            .cmp(&right.alias)
            .then(left.port.cmp(&right.port))
    });
    result
}

/// Discovers SSH hosts from `<home_dir>/.ssh/config` and `<home_dir>/.ssh/known_hosts`.
#[must_use]
pub fn discover_ssh_hosts_in_home(home_dir: &Path) -> Vec<DiscoveredSshHost> {
    let ssh_dir = home_dir.join(".ssh");
    let mut discovered = std::fs::read_to_string(ssh_dir.join("config"))
        .map(|raw| parse_ssh_config(&raw))
        .unwrap_or_default();

    let mut configured_names: HashSet<String> = HashSet::new();
    for host in &discovered {
        configured_names.insert(host.alias.to_ascii_lowercase());
        configured_names.insert(host.hostname.to_ascii_lowercase());
    }

    if let Ok(known_raw) = std::fs::read_to_string(ssh_dir.join("known_hosts")) {
        for known in parse_known_hosts(&known_raw) {
            if !configured_names.contains(&known.hostname.to_ascii_lowercase()) {
                discovered.push(known);
            }
        }
    }

    discovered.sort_by(|left, right| {
        left.alias
            .cmp(&right.alias)
            .then(left.port.cmp(&right.port))
    });
    discovered
}

fn parse_ssh_config_line(raw_line: &str) -> Option<(String, Vec<String>)> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }

    let keyword_end = trimmed
        .find(|ch: char| ch.is_ascii_whitespace() || ch == '=')
        .unwrap_or(trimmed.len());

    let keyword = trimmed[..keyword_end].trim();
    if keyword.is_empty() {
        return None;
    }

    let mut rest = trimmed[keyword_end..].trim_start();
    if let Some(after_eq) = rest.strip_prefix('=') {
        rest = after_eq.trim_start();
    }

    let args = tokenize_ssh_config_args(rest)?;
    Some((keyword.to_ascii_lowercase(), args))
}

fn tokenize_ssh_config_args(rest: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut current: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = rest.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(&next) = chars.peek()
            && (matches!(next, '"' | '\'' | '\\') || (quote.is_none() && next == ' '))
        {
            chars.next();
            current.get_or_insert_with(String::new).push(next);
            continue;
        }

        if let Some(active_quote) = quote {
            if ch == active_quote {
                quote = None;
            } else {
                current.get_or_insert_with(String::new).push(ch);
            }
            continue;
        }

        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                current.get_or_insert_with(String::new);
            }
            c if c.is_ascii_whitespace() => {
                if let Some(token) = current.take() {
                    args.push(token);
                }
            }
            '#' if current.is_none() => break,
            other => {
                current.get_or_insert_with(String::new).push(other);
            }
        }
    }

    if quote.is_some() {
        return None;
    }
    if let Some(token) = current {
        args.push(token);
    }
    Some(args)
}

fn is_concrete_ssh_alias(value: &str) -> bool {
    !value.is_empty()
        && !value.contains('*')
        && !value.contains('?')
        && !value.starts_with('!')
        && validate_ssh_token(value, "SSH alias").is_ok()
}

fn first_matching_directive<'a>(
    alias: &str,
    directive: &str,
    rules: &'a [SshConfigRule],
) -> Option<&'a str> {
    for rule in rules {
        if rule.directive != directive {
            continue;
        }
        let Some(patterns) = rule.patterns.as_deref() else {
            continue;
        };
        if matches_host_patterns(alias, patterns) {
            return Some(rule.value.as_str());
        }
    }
    None
}

fn matches_host_patterns(alias: &str, patterns: &[String]) -> bool {
    let mut matched = false;
    for raw_pattern in patterns {
        let (negated, pattern) = match raw_pattern.strip_prefix('!') {
            Some(inner) => (true, inner),
            None => (false, raw_pattern.as_str()),
        };
        if glob_matches(pattern, alias) {
            if negated {
                return false;
            }
            matched = true;
        }
    }
    matched
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    let pat = pattern.as_bytes();
    let txt = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < txt.len() {
        if pi < pat.len() && (pat[pi] == b'?' || pat[pi] == txt[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(saved_pi) = star_pi {
            pi = saved_pi + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

fn expand_hostname_tokens(raw_hostname: &str, alias: &str) -> Option<String> {
    let expanded = raw_hostname.replace("%h", alias);
    if expanded.contains('%') || expanded.contains('$') {
        return None;
    }
    Some(expanded)
}

fn parse_known_host_token(raw: &str) -> Option<(String, Option<u16>)> {
    if let Some(rest) = raw.strip_prefix('[')
        && let Some((host, port_part)) = rest.split_once("]:")
    {
        let port = port_part.parse::<u16>().ok().filter(|&p| p > 0)?;
        return Some((host.trim().to_owned(), Some(port)));
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some((trimmed.to_owned(), None))
}

// -----------------------------------------------------------------------------
// Validation & `SshTunnelDescriptor` integration
// -----------------------------------------------------------------------------

fn validate_ssh_token(raw: &str, field: &str) -> DesktopResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DesktopError::InvalidInput(format!(
            "{field} cannot be empty"
        )));
    }
    if trimmed.starts_with('-') {
        return Err(DesktopError::InvalidInput(format!(
            "{field} cannot start with `-` (option injection rejected)"
        )));
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(DesktopError::InvalidInput(format!(
            "{field} cannot contain whitespace or control characters"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Validates every field of a [`DesktopSshEnvironmentTarget`] against option injection and builds
/// a verified [`SshTunnelDescriptor`] via `rom_runtime::remote::SshTunnelDescriptor`.
pub fn build_validated_tunnel_descriptor(
    target: &DesktopSshEnvironmentTarget,
    local_port: u16,
    remote_port: u16,
    started_by_launcher: bool,
    launcher_id: Option<&str>,
) -> DesktopResult<SshTunnelDescriptor> {
    let alias = validate_ssh_token(&target.alias, "SSH alias")?;
    let _ = validate_ssh_token(&target.hostname, "SSH hostname")?;

    let mut descriptor =
        SshTunnelDescriptor::new(alias, local_port, remote_port, started_by_launcher)?;

    if let Some(ref username) = target.username {
        let trimmed = username.trim();
        if !trimmed.is_empty() {
            descriptor = descriptor.with_user(trimmed)?;
        }
    }
    if let Some(port) = target.port {
        descriptor = descriptor.with_ssh_port(port)?;
    }
    if let Some(id) = launcher_id {
        descriptor = descriptor.with_launcher_id(id);
    }

    Ok(descriptor)
}

/// Validates a target without binding ports (rejects empty values, leading `-`, whitespace, zero port).
pub fn validate_ssh_target(target: &DesktopSshEnvironmentTarget) -> DesktopResult<()> {
    let _ = build_validated_tunnel_descriptor(target, 1, DEFAULT_REMOTE_SERVER_PORT, false, None)?;
    Ok(())
}

/// Canonical deduplication key for an SSH target.
#[must_use]
pub fn target_connection_key(target: &DesktopSshEnvironmentTarget) -> String {
    format!(
        "{}\0{}\0{}\0{}",
        target.alias.trim(),
        target.hostname.trim(),
        target.username.as_deref().map_or("", str::trim),
        target.port.map_or_else(String::new, |p| p.to_string()),
    )
}

/// Parses `ssh -G` output lines into a [`DesktopSshEnvironmentTarget`].
#[must_use]
pub fn parse_ssh_resolve_output(alias: &str, stdout: &str) -> DesktopSshEnvironmentTarget {
    let mut values: HashMap<String, String> = HashMap::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let Some(key) = parts.next().map(str::to_ascii_lowercase) else {
            continue;
        };
        let Some(val) = parts.next().map(str::trim) else {
            continue;
        };
        if !val.is_empty() {
            values.entry(key).or_insert_with(|| val.to_owned());
        }
    }

    let hostname = values
        .get("hostname")
        .filter(|val| validate_ssh_token(val, "SSH hostname").is_ok())
        .cloned()
        .unwrap_or_else(|| alias.to_owned());
    let username = values
        .get("user")
        .filter(|val| validate_ssh_token(val, "SSH user").is_ok())
        .cloned();
    let port = values
        .get("port")
        .and_then(|val| val.parse::<u16>().ok())
        .filter(|&port| port > 0);

    DesktopSshEnvironmentTarget {
        alias: alias.to_owned(),
        hostname,
        username,
        port,
    }
}

// -----------------------------------------------------------------------------
// Password prompt coordinator
// -----------------------------------------------------------------------------

/// Coordinates interactive SSH password prompts between backend tasks and the WebView UI.
#[derive(Default)]
pub struct SshPasswordPromptCoordinator {
    pending: Mutex<HashMap<String, oneshot::Sender<Option<String>>>>,
}

impl SshPasswordPromptCoordinator {
    /// Registers a new pending password prompt and returns the wire payload plus waiter channel.
    pub fn register_prompt(
        &self,
        destination: impl Into<String>,
        username: Option<String>,
        prompt: impl Into<String>,
        timeout_secs: Option<i64>,
    ) -> (
        DesktopSshPasswordPromptRequest,
        oneshot::Receiver<Option<String>>,
    ) {
        let request_id = Uuid::new_v4().to_string();
        let ttl = timeout_secs
            .unwrap_or(DEFAULT_PASSWORD_PROMPT_TIMEOUT_SECS)
            .max(1);
        let expires_at =
            (Utc::now() + TimeDelta::seconds(ttl)).to_rfc3339_opts(SecondsFormat::Millis, true);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(request_id.clone(), tx);

        let request = DesktopSshPasswordPromptRequest {
            request_id,
            destination: destination.into(),
            username,
            prompt: prompt.into(),
            expires_at,
        };
        (request, rx)
    }

    /// Resolves a pending password prompt with `Some(password)` or cancels it with `None`.
    pub fn resolve(&self, request_id: &str, password: Option<String>) -> DesktopResult<()> {
        let trimmed = request_id.trim();
        if trimmed.is_empty() {
            return Err(DesktopError::InvalidInput(
                "Invalid SSH password prompt id.".to_owned(),
            ));
        }

        let sender = self.pending.lock().remove(trimmed).ok_or_else(|| {
            DesktopError::NotFound("SSH password prompt expired. Try connecting again.".to_owned())
        })?;

        let _ = sender.send(password);
        Ok(())
    }

    /// Removes and cancels a pending prompt if still waiting.
    pub fn cancel(&self, request_id: &str) -> bool {
        self.pending.lock().remove(request_id.trim()).is_some()
    }

    /// Returns the number of currently pending password prompts.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.pending.lock().len()
    }

    /// Emits `desktop:ssh-password-prompt`, awaits user response with timeout, and always emits
    /// `desktop:ssh-password-prompt-settled` once settled.
    pub async fn request_with_app(
        &self,
        app: &AppHandle,
        destination: impl Into<String>,
        username: Option<String>,
        prompt: impl Into<String>,
        timeout_secs: Option<i64>,
    ) -> DesktopResult<Option<String>> {
        let ttl_secs = timeout_secs
            .unwrap_or(DEFAULT_PASSWORD_PROMPT_TIMEOUT_SECS)
            .max(1);
        let (request, rx) = self.register_prompt(destination, username, prompt, Some(ttl_secs));
        let request_id = request.request_id.clone();

        if let Err(error) = app.emit(events::EVENT_SSH_PASSWORD_PROMPT, request) {
            self.cancel(&request_id);
            let _ = app.emit(events::EVENT_SSH_PASSWORD_PROMPT_SETTLED, request_id);
            return Err(DesktopError::Tauri(error));
        }

        let timeout_secs = u64::try_from(ttl_secs).unwrap_or(180);
        let outcome = tokio::time::timeout(Duration::from_secs(timeout_secs), rx).await;
        self.cancel(&request_id);
        let _ = app.emit(events::EVENT_SSH_PASSWORD_PROMPT_SETTLED, request_id);

        match outcome {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(_)) => Ok(None),
            Err(_) => Err(DesktopError::Unavailable(
                "SSH password prompt timed out.".to_owned(),
            )),
        }
    }
}

// -----------------------------------------------------------------------------
// Active tunnel registry & claim manager
// -----------------------------------------------------------------------------

struct ActiveTunnelEntry {
    target: DesktopSshEnvironmentTarget,
    descriptor: SshTunnelDescriptor,
    http_base_url: String,
    ws_base_url: String,
    claims: HashSet<String>,
    retained: bool,
    stopping: bool,
    child: Option<tokio::process::Child>,
    expected_environment_id: Option<String>,
}

/// Manages active SSH tunnels, onboarding claim refcounting, launcher ownership, and password prompts.
pub struct SshManager {
    launcher_id: String,
    tunnels: Mutex<HashMap<String, ActiveTunnelEntry>>,
    claim_to_key: Mutex<HashMap<String, String>>,
    prompts: SshPasswordPromptCoordinator,
    http_client: reqwest::Client,
}

impl SshManager {
    /// Creates a manager storing its persistent launcher identity under `state_dir`.
    #[must_use]
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        let launcher_id = read_or_create_launcher_id(&state_dir.into());
        Self::with_launcher_id(launcher_id)
    }

    /// Creates a manager with an explicit `launcher_id` (useful for deterministic ownership tests).
    #[must_use]
    pub fn with_launcher_id(launcher_id: impl Into<String>) -> Self {
        let http_client = build_ssh_http_client().unwrap_or_else(|_| reqwest::Client::new());
        Self {
            launcher_id: launcher_id.into(),
            tunnels: Mutex::new(HashMap::new()),
            claim_to_key: Mutex::new(HashMap::new()),
            prompts: SshPasswordPromptCoordinator::default(),
            http_client,
        }
    }

    /// Returns this launcher's stable identifier.
    #[must_use]
    pub fn launcher_id(&self) -> &str {
        &self.launcher_id
    }

    /// Returns the shared password prompt coordinator.
    #[must_use]
    pub fn prompts(&self) -> &SshPasswordPromptCoordinator {
        &self.prompts
    }

    /// Returns the rustls HTTP client used for loopback SSH API calls.
    #[must_use]
    pub fn http_client(&self) -> &reqwest::Client {
        &self.http_client
    }

    /// Registers an active tunnel (used directly by unit tests and by `ensure_environment`) and
    /// optionally allocates an onboarding claim token.
    pub fn register_tunnel(
        &self,
        target: DesktopSshEnvironmentTarget,
        descriptor: SshTunnelDescriptor,
        claim_tunnel: bool,
        child: Option<tokio::process::Child>,
    ) -> DesktopResult<DesktopSshEnvironmentBootstrap> {
        validate_ssh_target(&target)?;
        let endpoint = descriptor.local_endpoint()?;
        let http_base_url = endpoint.origin();
        let ws_base_url = derive_ws_origin(&http_base_url)?;
        let key = target_connection_key(&target);
        let remote_port = descriptor.remote_port;
        let remote_server_kind = RemoteServerKind::from(descriptor.ownership());

        let claim_token = if claim_tunnel {
            Some(Uuid::new_v4().to_string())
        } else {
            None
        };

        let mut tunnels = self.tunnels.lock();
        let mut claims_map = self.claim_to_key.lock();

        if tunnels.get(&key).is_some_and(|existing| existing.stopping)
            && let Some(mut stuck) = tunnels.remove(&key)
        {
            for claim in &stuck.claims {
                claims_map.remove(claim);
            }
            terminate_tunnel_child(stuck.child.take());
        }

        if let Some(existing) = tunnels.get_mut(&key) {
            if let Some(ref token) = claim_token {
                existing.claims.insert(token.clone());
                claims_map.insert(token.clone(), key.clone());
            } else {
                existing.retained = true;
            }
            return Ok(DesktopSshEnvironmentBootstrap {
                target: existing.target.clone(),
                http_base_url: existing.http_base_url.clone(),
                ws_base_url: existing.ws_base_url.clone(),
                pairing_token: None,
                tunnel_claim: claim_token,
                remote_port: Some(existing.descriptor.remote_port),
                remote_server_kind: Some(RemoteServerKind::from(existing.descriptor.ownership())),
            });
        }

        let mut claim_set = HashSet::new();
        if let Some(ref token) = claim_token {
            claim_set.insert(token.clone());
            claims_map.insert(token.clone(), key.clone());
        }

        tunnels.insert(
            key,
            ActiveTunnelEntry {
                target: target.clone(),
                descriptor,
                http_base_url: http_base_url.clone(),
                ws_base_url: ws_base_url.clone(),
                claims: claim_set,
                retained: !claim_tunnel,
                stopping: false,
                child,
                expected_environment_id: None,
            },
        );

        Ok(DesktopSshEnvironmentBootstrap {
            target,
            http_base_url,
            ws_base_url,
            pairing_token: None,
            tunnel_claim: claim_token,
            remote_port: Some(remote_port),
            remote_server_kind: Some(remote_server_kind),
        })
    }

    /// Returns whether an active tunnel exists for `target`.
    #[must_use]
    pub fn has_active_tunnel(&self, target: &DesktopSshEnvironmentTarget) -> bool {
        let key = target_connection_key(target);
        self.tunnels.lock().contains_key(&key)
    }

    /// Marks an existing tunnel as stuck shutting down so the next reconnect replaces it instead
    /// of reusing it.
    pub fn mark_tunnel_stopping(&self, target: &DesktopSshEnvironmentTarget) -> bool {
        let key = target_connection_key(target);
        if let Some(entry) = self.tunnels.lock().get_mut(&key) {
            entry.stopping = true;
            return true;
        }
        false
    }

    /// Returns whether the registered tunnel for `target` is marked as shutting down.
    #[must_use]
    pub fn is_tunnel_stopping(&self, target: &DesktopSshEnvironmentTarget) -> bool {
        let key = target_connection_key(target);
        self.tunnels
            .lock()
            .get(&key)
            .is_some_and(|entry| entry.stopping)
    }

    /// Returns the number of live claims currently held on `target`'s tunnel.
    #[must_use]
    pub fn claim_count(&self, target: &DesktopSshEnvironmentTarget) -> usize {
        let key = target_connection_key(target);
        self.tunnels
            .lock()
            .get(&key)
            .map_or(0, |entry| entry.claims.len())
    }

    /// Marks the tunnel for `claim` as retained (e.g. after persisting to the connection catalog)
    /// and removes the temporary onboarding claim token.
    pub fn retain_tunnel_claim(&self, claim: &str) -> bool {
        let trimmed = claim.trim();
        let Some(key) = self.claim_to_key.lock().remove(trimmed) else {
            return false;
        };
        if let Some(entry) = self.tunnels.lock().get_mut(&key) {
            entry.claims.remove(trimmed);
            entry.retained = true;
            return true;
        }
        false
    }

    /// Releases a tunnel claim. When the final claim is released on an unretained tunnel, the
    /// local forward closes while preserving any pre-existing remote server (`started_by_launcher == false`).
    pub fn release_tunnel_claim(&self, claim: &str) -> Option<TunnelReleaseOutcome> {
        let trimmed = claim.trim();
        let key = self.claim_to_key.lock().remove(trimmed)?;

        let (remaining_claims, removed_entry) = {
            let mut tunnels = self.tunnels.lock();
            let entry = tunnels.get_mut(&key)?;
            entry.claims.remove(trimmed);
            let remaining = entry.claims.len();
            if remaining == 0 && !entry.retained {
                (0, tunnels.remove(&key))
            } else {
                (remaining, None)
            }
        };

        if let Some(mut entry) = removed_entry {
            let plan = entry
                .descriptor
                .cleanup_plan_for_launcher(Some(&self.launcher_id));
            terminate_tunnel_child(entry.child.take());
            return Some(TunnelReleaseOutcome {
                remaining_claims: 0,
                tunnel_closed: true,
                cleanup_plan: Some(plan),
            });
        }

        Some(TunnelReleaseOutcome {
            remaining_claims,
            tunnel_closed: false,
            cleanup_plan: None,
        })
    }

    /// Disconnects the SSH tunnel for `target`, closing its local forward process and returning
    /// its [`SshCleanupPlan`].
    ///
    /// Preserves the ownership invariant: a discovered pre-existing remote server
    /// (`started_by_launcher == false`) is NEVER marked for shutdown (`plan.stop_remote_server == false`).
    pub fn disconnect_tunnel(
        &self,
        target: &DesktopSshEnvironmentTarget,
    ) -> DesktopResult<Option<SshCleanupPlan>> {
        validate_ssh_target(target)?;
        let key = target_connection_key(target);

        let removed = {
            let mut tunnels = self.tunnels.lock();
            let entry = tunnels.remove(&key);
            if let Some(ref existing) = entry {
                let mut claims_map = self.claim_to_key.lock();
                for claim in &existing.claims {
                    claims_map.remove(claim);
                }
            }
            entry
        };

        let Some(mut entry) = removed else {
            return Ok(None);
        };

        let plan = entry
            .descriptor
            .cleanup_plan_for_launcher(Some(&self.launcher_id));
        terminate_tunnel_child(entry.child.take());

        Ok(Some(plan))
    }

    /// Records a verified environment id for the tunnel serving `origin`.
    pub fn record_environment_id_for_origin(&self, origin: &str, environment_id: &str) {
        let mut tunnels = self.tunnels.lock();
        for entry in tunnels.values_mut() {
            if entry.http_base_url == origin {
                entry.expected_environment_id = Some(environment_id.to_owned());
            }
        }
    }

    /// Returns any expected environment id recorded for the tunnel serving `origin`.
    #[must_use]
    pub fn expected_environment_id_for_origin(&self, origin: &str) -> Option<String> {
        let tunnels = self.tunnels.lock();
        tunnels
            .values()
            .find(|entry| entry.http_base_url == origin)
            .and_then(|entry| entry.expected_environment_id.clone())
    }

    /// Ensures an active local SSH loopback tunnel exists for `target`, spawning `ssh -L` with
    /// safe `--`-delimited arguments when not already active.
    pub async fn ensure_environment(
        &self,
        target: DesktopSshEnvironmentTarget,
        options: Option<DesktopSshEnvironmentEnsureOptions>,
    ) -> DesktopResult<DesktopSshEnvironmentBootstrap> {
        validate_ssh_target(&target)?;
        let claim_tunnel = options
            .as_ref()
            .and_then(|opts| opts.claim_tunnel)
            .unwrap_or(false);
        let key = target_connection_key(&target);

        // Reuse live tunnel if still registered, not stuck shutting down, and its child has not exited.
        {
            let mut tunnels = self.tunnels.lock();
            let mut expired = false;
            if let Some(existing) = tunnels.get_mut(&key) {
                if existing.stopping {
                    expired = true;
                } else if let Some(child) = existing.child.as_mut()
                    && matches!(child.try_wait(), Ok(Some(_)))
                {
                    expired = true;
                }
                if !expired {
                    let claim_token = if claim_tunnel {
                        let token = Uuid::new_v4().to_string();
                        existing.claims.insert(token.clone());
                        self.claim_to_key.lock().insert(token.clone(), key.clone());
                        Some(token)
                    } else {
                        existing.retained = true;
                        None
                    };
                    return Ok(DesktopSshEnvironmentBootstrap {
                        target: existing.target.clone(),
                        http_base_url: existing.http_base_url.clone(),
                        ws_base_url: existing.ws_base_url.clone(),
                        pairing_token: None,
                        tunnel_claim: claim_token,
                        remote_port: Some(existing.descriptor.remote_port),
                        remote_server_kind: Some(RemoteServerKind::from(
                            existing.descriptor.ownership(),
                        )),
                    });
                }
            }
            if expired && let Some(mut stale) = tunnels.remove(&key) {
                let mut claims_map = self.claim_to_key.lock();
                for claim in &stale.claims {
                    claims_map.remove(claim);
                }
                terminate_tunnel_child(stale.child.take());
            }
        }

        let local_port = reserve_loopback_port()?;
        // Default to discovered/external ownership unless a remote launch explicitly claimed ownership.
        let descriptor = build_validated_tunnel_descriptor(
            &target,
            local_port,
            DEFAULT_REMOTE_SERVER_PORT,
            false,
            Some(&self.launcher_id),
        )?;

        let ssh_bin = resolve_ssh_binary()?;
        let mut args = vec![
            "-o".to_owned(),
            "BatchMode=yes".to_owned(),
            "-o".to_owned(),
            "ConnectTimeout=10".to_owned(),
            "-o".to_owned(),
            "RemoteCommand=none".to_owned(),
            "-o".to_owned(),
            "RequestTTY=no".to_owned(),
            "-o".to_owned(),
            "ServerAliveInterval=15".to_owned(),
            "-o".to_owned(),
            "ServerAliveCountMax=3".to_owned(),
        ];
        args.extend(descriptor.ssh_forward_args());

        let mut command = tokio::process::Command::new(ssh_bin);
        command
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        configure_no_window(&mut command);

        let mut child = command.spawn().map_err(|error| {
            DesktopError::Unavailable(format!("failed to start SSH tunnel process: {error}"))
        })?;

        // Give SSH a short window to detect immediate forward/auth rejection.
        tokio::time::sleep(Duration::from_millis(120)).await;
        if let Ok(Some(status)) = child.try_wait() {
            return Err(DesktopError::Unavailable(format!(
                "SSH tunnel process exited immediately with status {status}"
            )));
        }

        self.register_tunnel(target, descriptor, claim_tunnel, Some(child))
    }
}

/// Observed lifecycle state of a remote Romulus server process during SSH reconnect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteServerProcessState {
    /// No managed process is running.
    NotRunning,
    /// Process is running normally and healthy.
    RunningHealthy,
    /// Process is already tearing down (ignores another `SIGTERM` and may hang without `SIGKILL`).
    Stopping,
    /// Process exited cleanly during the wait window.
    Exited,
}

/// Reconnect action decided for an existing remote server process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteReconnectAction {
    /// Reuse the existing healthy remote server without restarting it.
    ReuseRunning,
    /// Force-kill the exact stuck managed PID (`kill -9`) and wait for exit before launching a
    /// replacement server.
    ForceKillAndReplace {
        /// Exact remote PID previously started by this launcher.
        pid: u32,
    },
    /// Launch a fresh replacement remote server immediately.
    LaunchReplacement,
    /// Abort reconnect because the stuck remote PID remained alive even after `SIGKILL`.
    FailStillShuttingDown {
        /// Exact remote PID that refused to exit.
        pid: u32,
    },
}

/// Decides how SSH reconnect handles a remote server process.
///
/// A managed server already in teardown ignores another `SIGTERM` and has no exit deadline; when
/// it is still running after the graceful exit wait, reconnect escalates to `SIGKILL` on that
/// exact PID and replaces it once gone. External or foreign-launcher servers are never killed.
#[must_use]
pub fn decide_remote_reconnect_action(
    state_after_graceful_wait: RemoteServerProcessState,
    state_after_force_kill_wait: Option<RemoteServerProcessState>,
    remote_pid: Option<u32>,
    started_by_this_launcher: bool,
) -> RemoteReconnectAction {
    match state_after_graceful_wait {
        RemoteServerProcessState::RunningHealthy => RemoteReconnectAction::ReuseRunning,
        RemoteServerProcessState::NotRunning | RemoteServerProcessState::Exited => {
            RemoteReconnectAction::LaunchReplacement
        }
        RemoteServerProcessState::Stopping => {
            if !started_by_this_launcher {
                return RemoteReconnectAction::ReuseRunning;
            }
            let Some(pid) = remote_pid.filter(|&pid| pid > 0) else {
                return RemoteReconnectAction::LaunchReplacement;
            };
            match state_after_force_kill_wait {
                None => RemoteReconnectAction::ForceKillAndReplace { pid },
                Some(RemoteServerProcessState::NotRunning | RemoteServerProcessState::Exited) => {
                    RemoteReconnectAction::LaunchReplacement
                }
                Some(
                    RemoteServerProcessState::Stopping | RemoteServerProcessState::RunningHealthy,
                ) => RemoteReconnectAction::FailStillShuttingDown { pid },
            }
        }
    }
}

/// Renders the POSIX teardown-escalation snippet for a single managed remote PID that is stuck
/// shutting down during SSH reconnect.
#[must_use]
pub fn render_stopping_server_cleanup_script(pid: u32) -> String {
    format!(
        "wait_for_pid_exit \"{pid}\"\n\
         # A server already in its teardown ignores another SIGTERM and has no exit deadline.\n\
         if managed_server_running \"{pid}\"; then\n\
           kill -9 \"{pid}\" 2>/dev/null || true\n\
           wait_for_pid_exit \"{pid}\"\n\
         fi\n\
         if managed_server_running \"{pid}\"; then\n\
           printf 'The previous remote Romulus server (PID %s) is still shutting down. Retry once it has exited.\\n' \"{pid}\" >&2\n\
           exit 1\n\
         fi"
    )
}

/// Outcome of a single loopback HTTP readiness probe against a forwarded SSH tunnel port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshReadinessProbeOutcome {
    /// Server returned a complete 2xx HTTP response.
    Ready,
    /// TCP connection was refused (server not listening yet).
    Refused,
    /// Server returned non-2xx, timed out, or closed/interrupted the HTTP response before EOF.
    NotReady,
}

/// Probes a loopback SSH-forwarded URL once, classifying interrupted/truncated responses as
/// [`SshReadinessProbeOutcome::NotReady`] so callers retry cleanly instead of failing permanently.
pub async fn probe_loopback_http_readiness(
    client: &reqwest::Client,
    url: &Url,
    probe_timeout: Duration,
) -> SshReadinessProbeOutcome {
    if !matches!(url.scheme(), "http" | "https") || !is_loopback_host(url.host_str()) {
        return SshReadinessProbeOutcome::NotReady;
    }

    let response = match client.get(url.clone()).timeout(probe_timeout).send().await {
        Ok(resp) => resp,
        Err(error) => {
            if error.is_connect() {
                return SshReadinessProbeOutcome::Refused;
            }
            return SshReadinessProbeOutcome::NotReady;
        }
    };

    if !response.status().is_success() {
        return SshReadinessProbeOutcome::NotReady;
    }

    // Drain the full body so a server dropping the connection mid-response is detected as
    // `NotReady` and retried rather than falsely accepted or crashing the readiness loop.
    match tokio::time::timeout(probe_timeout, response.bytes()).await {
        Ok(Ok(_)) => SshReadinessProbeOutcome::Ready,
        Ok(Err(_)) | Err(_) => SshReadinessProbeOutcome::NotReady,
    }
}

/// Polls a loopback SSH-forwarded origin until [`probe_loopback_http_readiness`] succeeds,
/// retrying across both connection refusals and interrupted responses until `deadline` elapses.
pub async fn wait_for_loopback_http_readiness(
    client: &reqwest::Client,
    http_base_url: &str,
    path: &str,
    deadline: Duration,
    probe_timeout: Duration,
    poll_interval: Duration,
) -> DesktopResult<usize> {
    let base = resolve_loopback_ssh_http_base_url(http_base_url)?;
    let target = base.join(path).map_err(|error| {
        DesktopError::InvalidInput(format!(
            "invalid SSH readiness probe path `{path}`: {error}"
        ))
    })?;
    let start = Instant::now();
    let mut attempts = 0usize;

    loop {
        attempts += 1;
        let outcome = probe_loopback_http_readiness(client, &target, probe_timeout).await;
        if outcome == SshReadinessProbeOutcome::Ready {
            return Ok(attempts);
        }
        if start.elapsed() >= deadline {
            return Err(DesktopError::Unavailable(format!(
                "SSH remote server at {target} did not become ready after {attempts} attempt(s) (last state: {outcome:?})."
            )));
        }
        let remaining = deadline.saturating_sub(start.elapsed());
        tokio::time::sleep(poll_interval.min(remaining)).await;
    }
}

// -----------------------------------------------------------------------------
// Route-verified loopback HTTP helpers
// -----------------------------------------------------------------------------

/// Builds a `reqwest::Client` using rustls with redirects disabled so credentials can never
/// leak off-box through HTTP redirection.
pub fn build_ssh_http_client() -> DesktopResult<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(SSH_HTTP_TIMEOUT_SECS))
        .user_agent(SSH_USER_AGENT)
        .build()
        .map_err(|error| {
            DesktopError::Internal(format!("failed to build SSH HTTP client: {error}"))
        })
}

/// Validates that `raw_url` is an HTTP(S) loopback URL with no embedded credentials or fragment
/// and returns its normalized origin (`scheme://host[:port]`).
pub fn resolve_loopback_ssh_http_base_url(raw_url: &str) -> DesktopResult<Url> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(DesktopError::InvalidInput(
            "Invalid SSH forwarded http base URL.".to_owned(),
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|error| {
        DesktopError::InvalidInput(format!("Invalid SSH forwarded http base URL: {error}"))
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(DesktopError::InvalidInput(
            "SSH forwarded URL must use http or https.".to_owned(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(DesktopError::InvalidInput(
            "SSH forwarded URL cannot carry embedded credentials.".to_owned(),
        ));
    }
    if parsed.fragment().is_some() || parsed.query().is_some() {
        return Err(DesktopError::InvalidInput(
            "SSH forwarded URL must be an origin without query or fragment.".to_owned(),
        ));
    }
    if !is_loopback_host(parsed.host_str()) {
        return Err(DesktopError::Forbidden(
            "SSH desktop bridge only supports loopback forwarded URLs.".to_owned(),
        ));
    }
    let origin = parsed.origin().ascii_serialization();
    Url::parse(&origin).map_err(|error| {
        DesktopError::InvalidInput(format!("Unusable SSH forwarded origin: {error}"))
    })
}

/// Fetches and validates `/.well-known/t3/environment` from a loopback SSH tunnel origin.
pub async fn fetch_environment_descriptor(
    client: &reqwest::Client,
    http_base_url: &str,
) -> DesktopResult<Value> {
    let base = resolve_loopback_ssh_http_base_url(http_base_url)?;
    let url = base.join(WELL_KNOWN_ENVIRONMENT_PATH).map_err(|error| {
        DesktopError::InvalidInput(format!(
            "failed to build environment descriptor URL: {error}"
        ))
    })?;

    let response = client
        .get(url)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|error| {
            DesktopError::Unavailable(format!(
                "SSH remote API request failed during fetch-environment-descriptor: {error}"
            ))
        })?;

    if !response.status().is_success() {
        let code = response.status().as_u16();
        return Err(DesktopError::Unavailable(format!(
            "[ssh_http:{code}] SSH remote API request failed during fetch-environment-descriptor."
        )));
    }

    let descriptor: Value = response.json().await.map_err(|error| {
        DesktopError::Internal(format!(
            "invalid JSON returned by {WELL_KNOWN_ENVIRONMENT_PATH}: {error}"
        ))
    })?;

    validate_environment_descriptor(&descriptor)?;
    Ok(descriptor)
}

/// Proves that `http_base_url` answers as a genuine Romulus environment (and matches
/// `expected_environment_id` when provided) BEFORE any bearer token or pairing credential is sent.
pub async fn verify_ssh_route_identity(
    client: &reqwest::Client,
    http_base_url: &str,
    expected_environment_id: Option<&str>,
) -> DesktopResult<VerifiedRoute> {
    let base = resolve_loopback_ssh_http_base_url(http_base_url)?;
    let origin = base.origin().ascii_serialization();
    let descriptor = fetch_environment_descriptor(client, &origin).await?;
    let discovered_id = environment_id_in(&descriptor)
        .ok_or_else(|| {
            DesktopError::Forbidden(format!("{origin} did not report an environmentId"))
        })?
        .trim()
        .to_owned();

    if let Some(expected) = expected_environment_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        && expected != discovered_id
    {
        return Err(DesktopError::Forbidden(format!(
            "{origin} answered as environment `{discovered_id}`, expected `{expected}`"
        )));
    }

    let route_target = RouteTarget::loopback(&origin, &discovered_id);
    route_target.validate()?;

    match verify_route_identity(client, &route_target).await {
        Ok(verified) => Ok(verified),
        Err(rom_runtime::RuntimeError::Unauthorized(reason)) => {
            Err(DesktopError::Forbidden(reason))
        }
        Err(rom_runtime::RuntimeError::Http(message)) if message.contains("with 404") => {
            // Milestone 1 Node servers expose `/.well-known/t3/environment` without `/api/health`.
            Ok(VerifiedRoute {
                origin,
                environment_id: discovered_id,
            })
        }
        Err(error) => Err(DesktopError::Runtime(error)),
    }
}

/// Verifies route identity first, then exchanges a one-time bootstrap credential at `/oauth/token`.
pub async fn bootstrap_bearer_session(
    client: &reqwest::Client,
    http_base_url: &str,
    credential: &str,
    expected_environment_id: Option<&str>,
) -> DesktopResult<AuthAccessTokenResult> {
    let trimmed_credential = credential.trim();
    if trimmed_credential.is_empty() {
        return Err(DesktopError::InvalidInput(
            "SSH pairing credential cannot be empty.".to_owned(),
        ));
    }

    let verified =
        verify_ssh_route_identity(client, http_base_url, expected_environment_id).await?;
    let base = Url::parse(&verified.origin).map_err(|error| {
        DesktopError::InvalidInput(format!("invalid verified SSH origin: {error}"))
    })?;
    let url = base.join(OAUTH_TOKEN_PATH).map_err(|error| {
        DesktopError::InvalidInput(format!("failed to build token exchange URL: {error}"))
    })?;

    let form_body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", AUTH_TOKEN_EXCHANGE_GRANT_TYPE)
        .append_pair("subject_token", trimmed_credential)
        .append_pair("subject_token_type", AUTH_BOOTSTRAP_TOKEN_TYPE)
        .append_pair("requested_token_type", AUTH_ACCESS_TOKEN_TYPE)
        .append_pair("client_device_type", "desktop")
        .finish();

    let response = client
        .post(url)
        .header(ACCEPT, "application/json")
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form_body)
        .send()
        .await
        .map_err(|error| {
            DesktopError::Unavailable(format!(
                "SSH remote API request failed during bootstrap-bearer-session: {error}"
            ))
        })?;

    if !response.status().is_success() {
        let code = response.status().as_u16();
        return Err(DesktopError::Unavailable(format!(
            "[ssh_http:{code}] SSH remote API request failed during bootstrap-bearer-session."
        )));
    }

    response
        .json::<AuthAccessTokenResult>()
        .await
        .map_err(|error| {
            DesktopError::Internal(format!(
                "invalid JSON returned by {OAUTH_TOKEN_PATH}: {error}"
            ))
        })
}

/// Verifies route identity first, then reads `/api/auth/session` using `bearer_token`.
pub async fn fetch_session_state(
    client: &reqwest::Client,
    http_base_url: &str,
    bearer_token: &str,
    expected_environment_id: Option<&str>,
) -> DesktopResult<Value> {
    let trimmed_token = bearer_token.trim();
    if trimmed_token.is_empty() {
        return Err(DesktopError::InvalidInput(
            "SSH bearer token cannot be empty.".to_owned(),
        ));
    }

    let verified =
        verify_ssh_route_identity(client, http_base_url, expected_environment_id).await?;
    let base = Url::parse(&verified.origin).map_err(|error| {
        DesktopError::InvalidInput(format!("invalid verified SSH origin: {error}"))
    })?;
    let url = base.join(AUTH_SESSION_PATH).map_err(|error| {
        DesktopError::InvalidInput(format!("failed to build auth session URL: {error}"))
    })?;

    let response = client
        .get(url)
        .header(ACCEPT, "application/json")
        .header(AUTHORIZATION, format!("Bearer {trimmed_token}"))
        .send()
        .await
        .map_err(|error| {
            DesktopError::Unavailable(format!(
                "SSH remote API request failed during fetch-session-state: {error}"
            ))
        })?;

    if !response.status().is_success() {
        let code = response.status().as_u16();
        return Err(DesktopError::Unavailable(format!(
            "[ssh_http:{code}] SSH remote API request failed during fetch-session-state."
        )));
    }

    let payload: Value = response.json().await.map_err(|error| {
        DesktopError::Internal(format!(
            "invalid JSON returned by {AUTH_SESSION_PATH}: {error}"
        ))
    })?;

    let valid = payload
        .get("authenticated")
        .and_then(Value::as_bool)
        .is_some()
        && payload.get("auth").and_then(Value::as_object).is_some();
    if !valid {
        return Err(DesktopError::Internal(
            "remote /api/auth/session response missed required `authenticated` or `auth` fields."
                .to_owned(),
        ));
    }

    Ok(payload)
}

fn validate_environment_descriptor(descriptor: &Value) -> DesktopResult<()> {
    let Some(obj) = descriptor.as_object() else {
        return Err(DesktopError::Internal(
            "environment descriptor must be a JSON object".to_owned(),
        ));
    };
    if environment_id_in(descriptor).is_none() {
        return Err(DesktopError::Internal(
            "environment descriptor is missing `environmentId`".to_owned(),
        ));
    }
    let has_label = obj
        .get("label")
        .and_then(Value::as_str)
        .is_some_and(|v| !v.trim().is_empty());
    let has_version = obj
        .get("serverVersion")
        .and_then(Value::as_str)
        .is_some_and(|v| !v.trim().is_empty());
    let has_platform = obj.get("platform").and_then(Value::as_object).is_some();
    let has_capabilities = obj.get("capabilities").and_then(Value::as_object).is_some();

    if !(has_label && has_version && has_platform && has_capabilities) {
        return Err(DesktopError::Internal(
            "environment descriptor is missing required metadata fields".to_owned(),
        ));
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// Internal process & state helpers
// -----------------------------------------------------------------------------

fn manager_for(state: &DesktopState) -> Arc<SshManager> {
    static MANAGERS: OnceLock<DashMap<PathBuf, Arc<SshManager>>> = OnceLock::new();
    let registry = MANAGERS.get_or_init(DashMap::new);
    registry
        .entry(state.state_dir().clone())
        .or_insert_with(|| Arc::new(SshManager::new(state.state_dir().clone())))
        .value()
        .clone()
}

fn read_or_create_launcher_id(state_dir: &Path) -> String {
    let path = state_dir.join(LAUNCHER_ID_FILE);
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let trimmed = existing.trim();
        if trimmed.len() == 32 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return trimmed.to_owned();
        }
    }

    let generated = Uuid::new_v4().simple().to_string();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp_path = path.with_file_name(format!("{LAUNCHER_ID_FILE}.{}.tmp", Uuid::new_v4()));
    if std::fs::write(&tmp_path, format!("{generated}\n")).is_ok()
        && std::fs::rename(&tmp_path, &path).is_err()
    {
        let _ = std::fs::remove_file(&tmp_path);
    }
    generated
}

fn reserve_loopback_port() -> DesktopResult<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    drop(listener);
    if port == 0 {
        return Err(DesktopError::Internal(
            "OS assigned zero ephemeral loopback port".to_owned(),
        ));
    }
    Ok(port)
}

fn derive_ws_origin(http_origin: &str) -> DesktopResult<String> {
    let mut url = Url::parse(http_origin).map_err(|error| {
        DesktopError::InvalidInput(format!("invalid loopback HTTP origin: {error}"))
    })?;
    let ws_scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(ws_scheme).map_err(|()| {
        DesktopError::Internal("failed to convert HTTP scheme to WebSocket scheme".to_owned())
    })?;
    Ok(url.origin().ascii_serialization())
}

fn resolve_ssh_binary() -> DesktopResult<PathBuf> {
    let binary = if cfg!(target_os = "windows") {
        "ssh.exe"
    } else {
        "ssh"
    };
    which::which(binary).map_err(|_| {
        DesktopError::Unavailable(format!(
            "`{binary}` was not found on PATH; install OpenSSH client to connect over SSH"
        ))
    })
}

fn terminate_tunnel_child(child: Option<tokio::process::Child>) {
    if let Some(mut handle) = child {
        // Kills ONLY the exact local `ssh -L` child handle captured at spawn.
        let _ = handle.start_kill();
    }
}

#[cfg(target_os = "windows")]
fn configure_no_window(command: &mut tokio::process::Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn configure_no_window(_command: &mut tokio::process::Command) {}

async fn resolve_ssh_target_impl(alias: &str) -> DesktopResult<DesktopSshEnvironmentTarget> {
    let trimmed = validate_ssh_token(alias, "SSH alias")?;

    // Support `user@host` input while still rejecting option injection on either part.
    let (explicit_user, host_alias) = match trimmed.split_once('@') {
        Some((user_part, host_part)) => {
            let user = validate_ssh_token(user_part, "SSH user")?;
            let host = validate_ssh_token(host_part, "SSH alias")?;
            (Some(user), host)
        }
        None => (None, trimmed.clone()),
    };

    if let Ok(ssh_bin) = resolve_ssh_binary() {
        let mut command = tokio::process::Command::new(ssh_bin);
        command
            .args([
                "-G",
                "-o",
                "BatchMode=yes",
                "-o",
                "RemoteCommand=none",
                "-o",
                "RequestTTY=no",
                "--",
                &trimmed,
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        configure_no_window(&mut command);

        if let Ok(Ok(output)) = tokio::time::timeout(
            Duration::from_secs(SSH_RESOLVE_TIMEOUT_SECS),
            command.output(),
        )
        .await
            && output.status.success()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let mut resolved = parse_ssh_resolve_output(&host_alias, &stdout);
            if resolved.username.is_none() {
                resolved.username = explicit_user;
            }
            validate_ssh_target(&resolved)?;
            return Ok(resolved);
        }
    }

    // Fallback to static `~/.ssh/config` lookup when `ssh -G` is unavailable.
    if let Some(home_dir) = dirs::home_dir()
        && let Ok(config_raw) = std::fs::read_to_string(home_dir.join(".ssh").join("config"))
        && let Some(found) = parse_ssh_config(&config_raw)
            .into_iter()
            .find(|entry| entry.alias == host_alias)
    {
        let resolved = DesktopSshEnvironmentTarget {
            alias: found.alias,
            hostname: found.hostname,
            username: explicit_user.or(found.username),
            port: found.port,
        };
        validate_ssh_target(&resolved)?;
        return Ok(resolved);
    }

    let fallback = DesktopSshEnvironmentTarget {
        alias: host_alias.clone(),
        hostname: host_alias,
        username: explicit_user,
        port: Some(DEFAULT_SSH_PORT),
    };
    validate_ssh_target(&fallback)?;
    Ok(fallback)
}

// -----------------------------------------------------------------------------
// Tauri IPC commands (9 total)
// -----------------------------------------------------------------------------

/// Discovers SSH hosts from `~/.ssh/config` and `~/.ssh/known_hosts`.
#[tauri::command]
pub async fn desktop_discover_ssh_hosts() -> DesktopResult<Vec<DiscoveredSshHost>> {
    let Some(home_dir) = dirs::home_dir() else {
        return Ok(Vec::new());
    };
    Ok(discover_ssh_hosts_in_home(&home_dir))
}

/// Resolves an SSH host alias into a validated [`DesktopSshEnvironmentTarget`].
#[tauri::command]
pub async fn desktop_resolve_ssh_host(alias: String) -> DesktopResult<DesktopSshEnvironmentTarget> {
    resolve_ssh_target_impl(&alias).await
}

/// Ensures an SSH loopback tunnel exists for `target` and optionally allocates an onboarding claim.
#[tauri::command]
pub async fn desktop_ensure_ssh_environment(
    state: State<'_, DesktopState>,
    target: DesktopSshEnvironmentTarget,
    options: Option<DesktopSshEnvironmentEnsureOptions>,
) -> DesktopResult<DesktopSshEnvironmentBootstrap> {
    let manager = manager_for(&state);
    manager.ensure_environment(target, options).await
}

/// Releases an onboarding SSH tunnel claim, tearing down an unretained tunnel when its last claim ends.
#[tauri::command]
pub async fn desktop_release_ssh_tunnel_claim(
    state: State<'_, DesktopState>,
    claim: String,
) -> DesktopResult<()> {
    let manager = manager_for(&state);
    let _ = manager.release_tunnel_claim(&claim);
    Ok(())
}

/// Disconnects an active SSH tunnel while preserving any pre-existing discovered remote server.
#[tauri::command]
pub async fn desktop_disconnect_ssh_environment(
    state: State<'_, DesktopState>,
    target: DesktopSshEnvironmentTarget,
) -> DesktopResult<()> {
    let manager = manager_for(&state);
    let _ = manager.disconnect_tunnel(&target)?;
    Ok(())
}

/// Fetches the remote `ExecutionEnvironmentDescriptor` over the forwarded loopback origin.
#[tauri::command]
pub async fn desktop_fetch_ssh_environment_descriptor(
    state: State<'_, DesktopState>,
    http_base_url: String,
) -> DesktopResult<Value> {
    let manager = manager_for(&state);
    let base = resolve_loopback_ssh_http_base_url(&http_base_url)?;
    let origin = base.origin().ascii_serialization();
    let descriptor = fetch_environment_descriptor(manager.http_client(), &origin).await?;
    if let Some(env_id) = environment_id_in(&descriptor) {
        manager.record_environment_id_for_origin(&origin, env_id);
    }
    Ok(descriptor)
}

/// Verifies loopback route identity and exchanges a one-time pairing credential for a bearer token.
#[tauri::command]
pub async fn desktop_bootstrap_ssh_bearer_session(
    state: State<'_, DesktopState>,
    http_base_url: String,
    credential: String,
) -> DesktopResult<AuthAccessTokenResult> {
    let manager = manager_for(&state);
    let base = resolve_loopback_ssh_http_base_url(&http_base_url)?;
    let origin = base.origin().ascii_serialization();
    let expected_env_id = manager.expected_environment_id_for_origin(&origin);
    bootstrap_bearer_session(
        manager.http_client(),
        &origin,
        &credential,
        expected_env_id.as_deref(),
    )
    .await
}

/// Verifies loopback route identity and queries `/api/auth/session` with the caller's bearer token.
#[tauri::command]
pub async fn desktop_fetch_ssh_session_state(
    state: State<'_, DesktopState>,
    http_base_url: String,
    bearer_token: String,
) -> DesktopResult<Value> {
    let manager = manager_for(&state);
    let base = resolve_loopback_ssh_http_base_url(&http_base_url)?;
    let origin = base.origin().ascii_serialization();
    let expected_env_id = manager.expected_environment_id_for_origin(&origin);
    fetch_session_state(
        manager.http_client(),
        &origin,
        &bearer_token,
        expected_env_id.as_deref(),
    )
    .await
}

/// Resolves or cancels an active SSH password prompt and notifies the UI that it has settled.
#[tauri::command]
pub async fn desktop_resolve_ssh_password_prompt(
    state: State<'_, DesktopState>,
    app: AppHandle,
    request_id: String,
    password: Option<String>,
) -> DesktopResult<()> {
    let manager = manager_for(&state);
    let settled_id = request_id.trim().to_owned();
    manager.prompts().resolve(&settled_id, password)?;
    let _ = app.emit(events::EVENT_SSH_PASSWORD_PROMPT_SETTLED, settled_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    #[test]
    fn reconnect_replaces_stuck_stopping_managed_server_without_touching_external() {
        // Managed server stuck in teardown escalates to SIGKILL on that exact PID.
        assert_eq!(
            decide_remote_reconnect_action(
                RemoteServerProcessState::Stopping,
                None,
                Some(4242),
                true,
            ),
            RemoteReconnectAction::ForceKillAndReplace { pid: 4242 }
        );

        // Once SIGKILL terminates the stuck server, reconnect launches a replacement.
        assert_eq!(
            decide_remote_reconnect_action(
                RemoteServerProcessState::Stopping,
                Some(RemoteServerProcessState::Exited),
                Some(4242),
                true,
            ),
            RemoteReconnectAction::LaunchReplacement
        );

        // If still alive even after SIGKILL, fail clearly with that PID.
        assert_eq!(
            decide_remote_reconnect_action(
                RemoteServerProcessState::Stopping,
                Some(RemoteServerProcessState::Stopping),
                Some(4242),
                true,
            ),
            RemoteReconnectAction::FailStillShuttingDown { pid: 4242 }
        );

        // External / foreign-launcher server is NEVER force-killed.
        assert_eq!(
            decide_remote_reconnect_action(
                RemoteServerProcessState::Stopping,
                None,
                Some(4242),
                false,
            ),
            RemoteReconnectAction::ReuseRunning
        );

        let script = render_stopping_server_cleanup_script(4242);
        assert!(script.contains("kill -9 \"4242\""));
        assert!(script.contains("remote Romulus server"));
        assert!(!script.contains("pkill"));

        // Registering a replacement tunnel replaces an existing entry marked as stopping.
        let manager = SshManager::with_launcher_id("launcher-1");
        let target = DesktopSshEnvironmentTarget {
            alias: "devbox".to_owned(),
            hostname: "10.0.0.5".to_owned(),
            username: Some("alice".to_owned()),
            port: Some(22),
        };
        let old_desc =
            build_validated_tunnel_descriptor(&target, 45_101, 3773, true, Some("launcher-1"))
                .expect("old descriptor");
        let _ = manager
            .register_tunnel(target.clone(), old_desc, false, None)
            .expect("register old tunnel");
        assert!(manager.mark_tunnel_stopping(&target));
        assert!(manager.is_tunnel_stopping(&target));

        let new_desc =
            build_validated_tunnel_descriptor(&target, 45_102, 3773, true, Some("launcher-1"))
                .expect("new descriptor");
        let replaced = manager
            .register_tunnel(target.clone(), new_desc, false, None)
            .expect("replace stopping tunnel");
        assert_eq!(replaced.http_base_url, "http://127.0.0.1:45102");
        assert!(!manager.is_tunnel_stopping(&target));
    }

    #[tokio::test]
    async fn readiness_probe_retries_after_interrupted_http_response() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind loopback probe server");
        let addr = listener.local_addr().expect("local addr");

        let server = tokio::spawn(async move {
            // Attempt 1: send headers claiming 64 bytes, then drop the socket mid-response.
            let (mut first, _) = listener.accept().await.expect("accept attempt 1");
            let mut req_buf = [0_u8; 512];
            let _ = first.read(&mut req_buf).await;
            let _ = first
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 64\r\nConnection: close\r\n\r\npartial",
                )
                .await;
            let _ = first.shutdown().await;
            drop(first);

            // Attempt 2: return a complete 200 OK response.
            let (mut second, _) = listener.accept().await.expect("accept attempt 2");
            let _ = second.read(&mut req_buf).await;
            let _ = second
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await;
            let _ = second.shutdown().await;
        });

        let client = build_ssh_http_client().expect("build ssh http client");
        let origin = format!("http://{addr}");
        let attempts = wait_for_loopback_http_readiness(
            &client,
            &origin,
            "/api/health",
            Duration::from_secs(3),
            Duration::from_millis(500),
            Duration::from_millis(25),
        )
        .await
        .expect("readiness check must succeed after retrying interrupted response");

        assert_eq!(attempts, 2);
        server.await.expect("probe server task");
    }
}
