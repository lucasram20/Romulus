//! Configuration resolution, local environment access, duration/scope parsing, and remote discovery helpers.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, TimeDelta, Utc};
use rom_protocol::AuthEnvironmentScope;
use rom_runtime::auth::{
    AuthSigningKey, AuthenticatedSession, CredentialKind, EnvironmentAuthService,
    EnvironmentIdentity, ScopeSet, ServerMode, SessionAudience, all_grantable_scopes,
    session_methods,
};
use rom_runtime::keyring::{FileBackedKeyringStore, SecretStore};
use rom_runtime::remote::{
    HEALTH_ROUTE, LanAddress, ShareableEndpoint, TailscaleStatus, discover_lan_addresses,
    filter_tailscale_lan_addresses, is_loopback_host, parse_tailscale_status,
};
use rom_server::{DEFAULT_BIND_HOST, DEFAULT_BIND_PORT, ServerConfig};
use rom_storage::StorageEngine;
use serde_json::{Value, json};
use tokio::process::Command;

use crate::cli::{Cli, CliServerMode, ServerArgs};

/// Canonical Romulus GitHub repository slug.
pub const ROMULUS_GITHUB_REPO: &str = "lucasram20/Romulus";

/// Canonical Romulus GitHub repository URL.
pub const ROMULUS_REPO_URL: &str = "https://github.com/lucasram20/Romulus";

/// Canonical Romulus GitHub Releases URL.
pub const ROMULUS_RELEASES_URL: &str = "https://github.com/lucasram20/Romulus/releases";

/// Canonical Romulus GitHub Issues URL (voluntary user bug reports only; zero auto-upload).
pub const ROMULUS_ISSUES_URL: &str = "https://github.com/lucasram20/Romulus/issues";

/// Resolved runtime locations and defaults for one CLI invocation.
#[derive(Debug, Clone)]
pub struct ResolvedCliConfig {
    /// Resolved bind/probe host.
    pub host: String,
    /// Whether the user explicitly supplied `--host`.
    pub host_explicit: bool,
    /// Resolved TCP port.
    pub port: u16,
    /// Resolved Romulus home directory (for example `~/.rom` or `--home <dir>`).
    pub home_dir: PathBuf,
    /// Resolved runtime state directory (defaults to `<home_dir>/userdata`).
    pub state_dir: PathBuf,
    /// Optional built static frontend directory.
    pub static_dir: Option<PathBuf>,
    /// Whether `--json` output was requested.
    pub json: bool,
    /// Whether verbose stderr logging was requested.
    pub verbose: bool,
}

impl ResolvedCliConfig {
    /// Resolves CLI flags over `ROM_*` / `T3CODE_*` environment variables and safe defaults.
    #[must_use]
    pub fn from_cli(cli: &Cli) -> Self {
        let host_explicit = cli.host.is_some();
        let host = cli
            .host
            .clone()
            .or_else(|| non_empty_env("ROM_HOST"))
            .or_else(|| non_empty_env("T3CODE_HOST"))
            .unwrap_or_else(|| DEFAULT_BIND_HOST.to_owned());

        let port = cli
            .port
            .or_else(|| parse_u16_env("ROM_PORT"))
            .or_else(|| parse_u16_env("T3CODE_PORT"))
            .unwrap_or(DEFAULT_BIND_PORT);

        let home_dir = cli
            .home
            .clone()
            .or_else(|| non_empty_env("ROM_HOME").map(PathBuf::from))
            .or_else(|| non_empty_env("T3CODE_HOME").map(PathBuf::from))
            .unwrap_or_else(default_home_dir);

        let state_dir = cli
            .state_dir
            .clone()
            .unwrap_or_else(|| home_dir.join("userdata"));

        let static_dir = cli
            .static_dir
            .clone()
            .or_else(|| non_empty_env("ROM_STATIC_DIR").map(PathBuf::from))
            .or_else(|| non_empty_env("T3CODE_STATIC_DIR").map(PathBuf::from));

        Self {
            host,
            host_explicit,
            port,
            home_dir,
            state_dir,
            static_dir,
            json: cli.json,
            verbose: cli.verbose,
        }
    }

    /// Single-origin HTTP base URL for the configured `host:port`.
    #[must_use]
    pub fn local_http_url(&self) -> String {
        format_http_origin(&self.host, self.port)
    }

    /// Single-origin WebSocket URL (`/ws`) for the configured `host:port`.
    #[must_use]
    pub fn local_ws_url(&self) -> String {
        format_ws_url(&self.host, self.port)
    }

    /// Path to `statev2.sqlite` inside `state_dir`.
    #[must_use]
    pub fn db_path(&self) -> PathBuf {
        self.state_dir.join("statev2.sqlite")
    }

    /// Path to `server.trace.ndjson` inside `state_dir`, honoring `ROM_TRACE_FILE` / `T3CODE_TRACE_FILE`.
    #[must_use]
    pub fn resolve_trace_path(&self, explicit: Option<&Path>) -> PathBuf {
        if let Some(path) = explicit {
            return path.to_path_buf();
        }
        if let Some(env_path) =
            non_empty_env("ROM_TRACE_FILE").or_else(|| non_empty_env("T3CODE_TRACE_FILE"))
        {
            return PathBuf::from(env_path);
        }
        let primary = self
            .state_dir
            .join(rom_runtime::traces::SERVER_TRACE_FILE_NAME);
        if primary.exists() {
            return primary;
        }
        let fallback = self
            .home_dir
            .join(rom_runtime::traces::SERVER_TRACE_FILE_NAME);
        if fallback.exists() {
            return fallback;
        }
        primary
    }

    /// Builds a [`ServerConfig`] for starting `rom-server`.
    #[must_use]
    pub fn to_server_config(&self, args: &ServerArgs) -> ServerConfig {
        let host = if args.lan && !self.host_explicit {
            "0.0.0.0".to_owned()
        } else {
            self.host.clone()
        };
        let mode = match args.mode {
            CliServerMode::Production => ServerMode::Production,
            CliServerMode::Web => ServerMode::Web,
            CliServerMode::Desktop => ServerMode::Desktop,
        };
        let dev_url = args
            .dev_url
            .clone()
            .or_else(|| non_empty_env("ROM_DEV_URL"))
            .or_else(|| non_empty_env("VITE_DEV_SERVER_URL"));
        let dev_auth_token = if mode.allows_dev_auth() {
            non_empty_env(rom_runtime::auth::DEV_AUTH_TOKEN_ENV)
        } else {
            None
        };

        let mut config = ServerConfig::in_state_dir(self.state_dir.clone())
            .with_host(host)
            .with_port(self.port)
            .with_mode(mode);
        if let Some(static_dir) = &self.static_dir {
            config = config.with_static_dir(static_dir.clone());
        }
        config.dev_url = dev_url;
        config.dev_auth_token = dev_auth_token;
        config
    }
}

/// Lightweight local backend handle used by offline CLI commands without binding any port.
pub struct LocalEnvironment {
    /// Opened SQLite WAL database (`<state_dir>/statev2.sqlite`).
    pub storage: StorageEngine,
    /// File-backed keyring store (`<state_dir>/secrets`).
    pub secrets: Arc<dyn SecretStore>,
    /// Stable persisted environment identity (`<state_dir>/environment-id`).
    pub identity: EnvironmentIdentity,
    /// Environment auth service backed by `storage`, `identity`, and persisted signing key.
    pub auth: EnvironmentAuthService,
}

impl LocalEnvironment {
    /// Opens or initializes storage, keyring, identity, and auth services inside `state_dir`.
    pub fn open(state_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(state_dir).with_context(|| {
            format!(
                "failed to create Romulus state directory {}",
                state_dir.display()
            )
        })?;
        let storage =
            StorageEngine::open(&state_dir.join("statev2.sqlite")).with_context(|| {
                format!("failed to open SQLite database in {}", state_dir.display())
            })?;
        let secrets: Arc<dyn SecretStore> = Arc::new(
            FileBackedKeyringStore::open(state_dir.join("secrets")).with_context(|| {
                format!(
                    "failed to open file-backed keyring in {}",
                    state_dir.display()
                )
            })?,
        );
        let identity = EnvironmentIdentity::initialize(state_dir).with_context(|| {
            format!(
                "failed to initialize environment identity in {}",
                state_dir.display()
            )
        })?;
        let signing_key =
            AuthSigningKey::from_secret_store(secrets.as_ref(), "auth-signing-key", 32)
                .with_context(|| {
                    format!(
                        "failed to load or create auth signing key in {}",
                        state_dir.display()
                    )
                })?;
        let auth = EnvironmentAuthService::new(storage.clone(), identity.clone(), signing_key);

        Ok(Self {
            storage,
            secrets,
            identity,
            auth,
        })
    }
}

/// Builds an in-memory local CLI administrative session for minting pairing links locally.
#[must_use]
pub fn local_cli_admin_session(now: DateTime<Utc>) -> AuthenticatedSession {
    AuthenticatedSession {
        session_id: "cli-local-admin".to_owned(),
        subject: "cli-local-admin".to_owned(),
        audience: SessionAudience::Environment,
        scopes: all_grantable_scopes(),
        method: session_methods::CLI.to_owned(),
        credential: CredentialKind::BearerAccessToken,
        proof_key_thumbprint: None,
        expires_at: now + TimeDelta::minutes(5),
        renewable: false,
    }
}

/// Formats a single-origin HTTP base URL for `host` and `port` (bracketing IPv6 literals and
/// mapping wildcard bind hosts to `127.0.0.1` for local connection hints).
#[must_use]
pub fn format_http_origin(host: &str, port: u16) -> String {
    let connect_host = normalize_connect_host(host);
    let formatted_host = bracket_ipv6_host(connect_host);
    if port == 80 {
        format!("http://{formatted_host}")
    } else {
        format!("http://{formatted_host}:{port}")
    }
}

/// Formats a single-origin WebSocket URL (`/ws`) for `host` and `port`.
#[must_use]
pub fn format_ws_url(host: &str, port: u16) -> String {
    let connect_host = normalize_connect_host(host);
    let formatted_host = bracket_ipv6_host(connect_host);
    if port == 80 {
        format!("ws://{formatted_host}/ws")
    } else {
        format!("ws://{formatted_host}:{port}/ws")
    }
}

/// Builds a pairing URL placing `?target=<origin>` in the query string and `#token=<secret>`
/// strictly in the URL fragment so the one-time secret is never transmitted in HTTP requests or
/// server access logs.
pub fn build_pairing_url(base_url: &str, token: &str) -> Result<String> {
    let trimmed_token = token.trim();
    if trimmed_token.is_empty() {
        bail!("pairing token must not be empty");
    }
    let parsed = url::Url::parse(base_url.trim())
        .with_context(|| format!("invalid base URL `{base_url}`"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("pairing base URL must use http:// or https://, got `{base_url}`");
    }
    let origin = parsed.origin().ascii_serialization();
    let mut pairing = url::Url::parse(&format!("{origin}/pair"))
        .with_context(|| format!("could not construct pairing URL from `{origin}`"))?;
    pairing.query_pairs_mut().append_pair("target", &origin);
    pairing.set_fragment(Some(&format!("token={trimmed_token}")));
    Ok(pairing.to_string())
}

/// Parses optional `--scope` arguments into a validated [`ScopeSet`], defaulting to all grantable
/// scopes when empty.
pub fn parse_scope_args(raw_scopes: &[String]) -> Result<ScopeSet> {
    if raw_scopes.is_empty() {
        return Ok(all_grantable_scopes());
    }
    let mut parsed = BTreeSet::new();
    for raw in raw_scopes {
        for part in raw
            .split([',', ' '])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let scope = AuthEnvironmentScope::from_str(part).with_context(|| {
                format!(
                    "unknown auth scope `{part}` (expected values such as `orchestration:read`, `access:write`)"
                )
            })?;
            if !scope.is_grantable() {
                bail!(
                    "scope `{}` cannot be granted to new credentials",
                    scope.as_str()
                );
            }
            parsed.insert(scope);
        }
    }
    if parsed.is_empty() {
        bail!("at least one valid scope is required");
    }
    Ok(parsed)
}

/// Parses a human duration string (`5m`, `1h`, `30d`, `600`, `15 minutes`) into positive seconds.
pub fn parse_duration_seconds(raw: &str) -> Result<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("duration must not be empty");
    }
    if let Ok(seconds) = trimmed.parse::<i64>() {
        if seconds <= 0 {
            bail!("duration must be positive, got `{trimmed}`");
        }
        return Ok(seconds);
    }

    let split_idx = trimmed
        .find(|ch: char| !ch.is_ascii_digit())
        .ok_or_else(|| anyhow::anyhow!("invalid duration `{trimmed}`"))?;
    let (amount_str, unit_raw) = trimmed.split_at(split_idx);
    let amount: i64 = amount_str
        .parse()
        .with_context(|| format!("invalid duration number in `{trimmed}`"))?;
    if amount <= 0 {
        bail!("duration must be positive, got `{trimmed}`");
    }
    let unit = unit_raw.trim().to_ascii_lowercase();
    let multiplier = match unit.as_str() {
        "s" | "sec" | "secs" | "second" | "seconds" => 1_i64,
        "m" | "min" | "mins" | "minute" | "minutes" => 60_i64,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3_600_i64,
        "d" | "day" | "days" => 86_400_i64,
        "w" | "wk" | "wks" | "week" | "weeks" => 7 * 86_400_i64,
        _ => {
            bail!("invalid duration `{trimmed}` (use values like `5m`, `1h`, `30d`, or `600`)");
        }
    };
    amount
        .checked_mul(multiplier)
        .ok_or_else(|| anyhow::anyhow!("duration `{trimmed}` overflows seconds"))
}

/// Discovered local LAN & Tailscale reachability details.
#[derive(Debug, Clone)]
pub struct NetworkDiscovery {
    /// All reachable non-loopback LAN addresses on this host.
    pub lan_addresses: Vec<LanAddress>,
    /// Subset of `lan_addresses` inside Tailscale's CGNAT / ULA ranges.
    pub tailscale_addresses: Vec<LanAddress>,
    /// Parsed output from local `tailscale status --json`, when available.
    pub tailscale_status: Option<TailscaleStatus>,
}

impl NetworkDiscovery {
    /// Collects strictly local interface discovery and optional local `tailscale status --json`.
    pub async fn collect() -> Self {
        let lan_addresses = discover_lan_addresses().unwrap_or_default();
        let tailscale_addresses = filter_tailscale_lan_addresses(&lan_addresses);
        let tailscale_status = probe_tailscale_status().await;
        Self {
            lan_addresses,
            tailscale_addresses,
            tailscale_status,
        }
    }

    /// Formats LAN HTTP origins for the given `port`.
    #[must_use]
    pub fn lan_http_origins(&self, port: u16) -> Vec<String> {
        self.lan_addresses
            .iter()
            .filter(|entry| !is_loopback_host(Some(&entry.host())))
            .map(|entry| format_http_origin(&entry.host(), port))
            .collect()
    }

    /// Resolves the shareable Tailscale HTTPS endpoint if Tailscale is running with MagicDNS.
    #[must_use]
    pub fn tailscale_https_endpoint(&self, serve_port: Option<u16>) -> Option<ShareableEndpoint> {
        self.tailscale_status
            .as_ref()
            .and_then(|status| status.https_endpoint(serve_port).ok().flatten())
    }

    /// Encodes discovery details as JSON.
    #[must_use]
    pub fn to_json(&self, port: u16, tailscale_serve_port: Option<u16>) -> Value {
        let lan: Vec<Value> = self
            .lan_addresses
            .iter()
            .map(|addr| {
                json!({
                    "interface": addr.interface,
                    "address": addr.host(),
                    "scope": addr.scope.as_str(),
                    "httpOrigin": format_http_origin(&addr.host(), port),
                })
            })
            .collect();
        let tailscale_ips: Vec<String> = self
            .tailscale_addresses
            .iter()
            .map(LanAddress::host)
            .collect();
        let tailscale_https = self
            .tailscale_https_endpoint(tailscale_serve_port)
            .map(|endpoint| ShareableEndpoint::origin(&endpoint));

        json!({
            "lanAddresses": lan,
            "tailscaleInterfaceAddresses": tailscale_ips,
            "tailscaleStatus": self.tailscale_status,
            "tailscaleHttpsOrigin": tailscale_https,
        })
    }
}

/// Best-effort local probe of `tailscale status --json` (strictly local daemon IPC, 1.5s timeout).
pub async fn probe_tailscale_status() -> Option<TailscaleStatus> {
    let mut cmd = Command::new("tailscale");
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.args(["status", "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_millis(1_500), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8(output.stdout).ok()?;
    parse_tailscale_status(&raw).ok()
}

/// Outcome of probing `GET <base_url>/api/health`.
#[derive(Debug, Clone)]
pub struct HealthProbeOutcome {
    /// Probed full health URL.
    pub health_url: String,
    /// Whether the server answered HTTP 2xx.
    pub reachable: bool,
    /// HTTP status code if a response arrived.
    pub status_code: Option<u16>,
    /// Decoded JSON body if the server returned JSON.
    pub body: Option<Value>,
    /// Error summary if unreachable.
    pub error: Option<String>,
}

/// Probes `GET <base_url>/api/health` with a short timeout.
pub async fn probe_server_health(base_url: &str) -> HealthProbeOutcome {
    let trimmed = base_url.trim_end_matches('/');
    let health_url = format!("{trimmed}{HEALTH_ROUTE}");
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            return HealthProbeOutcome {
                health_url,
                reachable: false,
                status_code: None,
                body: None,
                error: Some(error.to_string()),
            };
        }
    };

    match client.get(&health_url).send().await {
        Ok(response) => {
            let status = response.status();
            let body = response.json::<Value>().await.ok();
            HealthProbeOutcome {
                health_url,
                reachable: status.is_success(),
                status_code: Some(status.as_u16()),
                body,
                error: if status.is_success() {
                    None
                } else {
                    Some(format!("server responded with HTTP {}", status.as_u16()))
                },
            }
        }
        Err(error) => HealthProbeOutcome {
            health_url,
            reachable: false,
            status_code: None,
            body: None,
            error: Some(error.to_string()),
        },
    }
}

/// Reads an optional non-empty environment variable.
#[must_use]
pub fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|val| val.trim().to_owned())
        .filter(|val| !val.is_empty())
}

fn parse_u16_env(key: &str) -> Option<u16> {
    non_empty_env(key).and_then(|val| val.parse::<u16>().ok())
}

fn default_home_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".rom")
}

fn normalize_connect_host(host: &str) -> &str {
    let trimmed = host.trim();
    match trimmed {
        "" | "0.0.0.0" => "127.0.0.1",
        "::" | "[::]" => "::1",
        other => other,
    }
}

fn bracket_ipv6_host(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}
