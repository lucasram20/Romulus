//! Server exposure modes (`local-only`/`loopback`, `network-accessible`/`lan`, `tailscale`),
//! LAN address discovery, Tailscale Serve controls, and advertised endpoint generation.

use std::collections::HashSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use dashmap::DashMap;
use parking_lot::RwLock;
use rom_runtime::remote::{
    DEFAULT_REMOTE_SERVER_PORT, DEFAULT_TAILSCALE_SERVE_PORT, EndpointScheme, LanAddress,
    ShareableEndpoint, TailscaleStatus, build_tailscale_https_endpoint, discover_lan_addresses,
    filter_tailscale_lan_addresses, is_tailscale_ip, parse_tailscale_status,
};
use serde::{Deserialize, Serialize};
use tauri::State;
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};
use crate::state::DesktopState;

/// Preferences file written atomically under `<state_dir>/desktop-exposure.json`.
pub const EXPOSURE_PREFERENCES_FILE: &str = "desktop-exposure.json";

const TAILSCALE_STATUS_TIMEOUT_SECS: u64 = 5;
const SERVER_PORT_SLOT_KEY: &str = "server.port";

/// Canonical exposure mode matching `DesktopServerExposureModeSchema` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DesktopServerExposureMode {
    /// Bind exclusively to `127.0.0.1` loopback.
    #[default]
    #[serde(rename = "local-only", alias = "loopback")]
    LocalOnly,
    /// Bind on all interfaces (`0.0.0.0`) so LAN and private-network devices can connect.
    #[serde(rename = "network-accessible", alias = "lan")]
    NetworkAccessible,
}

/// Exposure mode input accepted by `desktop_set_server_exposure_mode`.
///
/// Supports both canonical contract values (`local-only`, `network-accessible`) and shorthand
/// exposure mode aliases (`loopback`, `lan`, `tailscale`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerExposureModeInput {
    /// Loopback-only binding (`127.0.0.1`).
    #[serde(rename = "local-only", alias = "loopback")]
    LocalOnly,
    /// LAN / network-accessible binding (`0.0.0.0`).
    #[serde(rename = "network-accessible", alias = "lan")]
    NetworkAccessible,
    /// Network-accessible binding with Tailscale Serve HTTPS enabled.
    #[serde(rename = "tailscale")]
    Tailscale,
}

/// Wire contract state matching `DesktopServerExposureStateSchema` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopServerExposureState {
    /// Active server exposure mode (`local-only` or `network-accessible`).
    pub mode: DesktopServerExposureMode,
    /// Primary advertised LAN/Tailscale HTTP(S) URL, or `None` when `local-only`.
    pub endpoint_url: Option<String>,
    /// Primary advertised host or IP address, or `None` when `local-only`.
    pub advertised_host: Option<String>,
    /// Whether Tailscale Serve HTTPS exposure is enabled.
    pub tailscale_serve_enabled: bool,
    /// HTTPS port exposed by Tailscale Serve (defaults to `443`).
    pub tailscale_serve_port: u16,
}

/// Persisted server exposure preferences stored in `desktop-exposure.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedExposurePreferences {
    /// Configured exposure mode.
    #[serde(default)]
    pub mode: DesktopServerExposureMode,
    /// Whether Tailscale Serve is enabled.
    #[serde(default)]
    pub tailscale_serve_enabled: bool,
    /// Configured Tailscale Serve HTTPS port.
    #[serde(default = "default_tailscale_serve_port")]
    pub tailscale_serve_port: u16,
}

impl Default for PersistedExposurePreferences {
    fn default() -> Self {
        Self {
            mode: DesktopServerExposureMode::LocalOnly,
            tailscale_serve_enabled: false,
            tailscale_serve_port: DEFAULT_TAILSCALE_SERVE_PORT,
        }
    }
}

const fn default_tailscale_serve_port() -> u16 {
    DEFAULT_TAILSCALE_SERVE_PORT
}

/// Provider kind matching `AdvertisedEndpointProviderKind` in `packages/contracts/src/remoteAccess.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdvertisedEndpointProviderKind {
    Core,
    PrivateNetwork,
    Tunnel,
    Manual,
}

/// Reachability scope matching `AdvertisedEndpointReachability`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdvertisedEndpointReachability {
    Loopback,
    Lan,
    PrivateNetwork,
    Public,
}

/// Hosted HTTPS app compatibility matching `AdvertisedEndpointHostedHttpsCompatibility`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdvertisedEndpointHostedHttpsCompatibility {
    Compatible,
    MixedContentBlocked,
    RequiresConfiguration,
    Unknown,
}

/// Desktop app compatibility matching `AdvertisedEndpointCompatibility.desktopApp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdvertisedEndpointDesktopAppCompatibility {
    Compatible,
    Unknown,
}

/// Endpoint source matching `AdvertisedEndpointSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdvertisedEndpointSource {
    DesktopCore,
    DesktopAddon,
    Server,
    User,
}

/// Endpoint availability status matching `AdvertisedEndpointStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdvertisedEndpointStatus {
    Available,
    Unavailable,
    Unknown,
}

/// Endpoint provider metadata matching `AdvertisedEndpointProvider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvertisedEndpointProvider {
    pub id: String,
    pub label: String,
    pub kind: AdvertisedEndpointProviderKind,
    pub is_addon: bool,
}

/// Compatibility matrix matching `AdvertisedEndpointCompatibility`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvertisedEndpointCompatibility {
    pub hosted_https_app: AdvertisedEndpointHostedHttpsCompatibility,
    pub desktop_app: AdvertisedEndpointDesktopAppCompatibility,
}

/// Wire contract matching `AdvertisedEndpoint` in `packages/contracts/src/remoteAccess.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvertisedEndpoint {
    pub id: String,
    pub label: String,
    pub provider: AdvertisedEndpointProvider,
    pub http_base_url: String,
    pub ws_base_url: String,
    pub reachability: AdvertisedEndpointReachability,
    pub compatibility: AdvertisedEndpointCompatibility,
    pub source: AdvertisedEndpointSource,
    pub status: AdvertisedEndpointStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

// -----------------------------------------------------------------------------
// Pure state & advertised-endpoint builders
// -----------------------------------------------------------------------------

/// Selects the preferred non-Tailscale LAN address for advertising to devices on the local network.
#[must_use]
pub fn select_preferred_lan_address(addresses: &[LanAddress]) -> Option<&LanAddress> {
    let lan_only: Vec<&LanAddress> = addresses
        .iter()
        .filter(|entry| !is_tailscale_ip(entry.address))
        .collect();

    lan_only
        .iter()
        .copied()
        .find(|entry| entry.address.is_ipv4() && !is_virtual_interface(&entry.interface))
        .or_else(|| {
            lan_only
                .iter()
                .copied()
                .find(|entry| entry.address.is_ipv4())
        })
        .or_else(|| {
            lan_only
                .iter()
                .copied()
                .find(|entry| !is_virtual_interface(&entry.interface))
        })
        .or_else(|| lan_only.first().copied())
}

/// Builds the contract [`DesktopServerExposureState`] from preferences, server port, discovered
/// LAN addresses, and optional Tailscale status.
#[must_use]
pub fn build_exposure_state(
    prefs: &PersistedExposurePreferences,
    port: u16,
    lan_addresses: &[LanAddress],
    tailscale_status: Option<&TailscaleStatus>,
) -> DesktopServerExposureState {
    let effective_port = if port == 0 {
        DEFAULT_REMOTE_SERVER_PORT
    } else {
        port
    };

    if prefs.mode == DesktopServerExposureMode::LocalOnly {
        let tailscale_endpoint = if prefs.tailscale_serve_enabled {
            tailscale_status
                .filter(|status| status.is_running())
                .and_then(|status| status.magic_dns_name.as_deref())
                .and_then(|dns| {
                    build_tailscale_https_endpoint(dns, Some(prefs.tailscale_serve_port)).ok()
                })
        } else {
            None
        };

        return DesktopServerExposureState {
            mode: DesktopServerExposureMode::LocalOnly,
            endpoint_url: tailscale_endpoint.as_ref().map(ShareableEndpoint::origin),
            advertised_host: tailscale_endpoint.map(|ep| ep.host),
            tailscale_serve_enabled: prefs.tailscale_serve_enabled,
            tailscale_serve_port: prefs.tailscale_serve_port,
        };
    }

    let preferred_lan = select_preferred_lan_address(lan_addresses);
    let advertised_host = preferred_lan.map(LanAddress::host);
    let endpoint_url = advertised_host.as_deref().and_then(|host| {
        ShareableEndpoint::new(EndpointScheme::Http, host, effective_port)
            .ok()
            .map(|ep| ep.origin())
    });

    DesktopServerExposureState {
        mode: DesktopServerExposureMode::NetworkAccessible,
        endpoint_url,
        advertised_host,
        tailscale_serve_enabled: prefs.tailscale_serve_enabled,
        tailscale_serve_port: prefs.tailscale_serve_port,
    }
}

/// Builds the full list of [`AdvertisedEndpoint`] records using `rom_runtime::remote` primitives.
#[must_use]
pub fn build_advertised_endpoints(
    prefs: &PersistedExposurePreferences,
    port: u16,
    lan_addresses: &[LanAddress],
    tailscale_status: Option<&TailscaleStatus>,
) -> Vec<AdvertisedEndpoint> {
    let effective_port = if port == 0 {
        DEFAULT_REMOTE_SERVER_PORT
    } else {
        port
    };
    let mut endpoints = Vec::new();

    if let Ok(loopback) = ShareableEndpoint::for_loopback(effective_port) {
        let http_base_url = with_trailing_slash(&loopback.origin());
        let ws_base_url = to_ws_url(&loopback);
        endpoints.push(AdvertisedEndpoint {
            id: format!("desktop-loopback:{effective_port}"),
            label: "This machine".to_owned(),
            provider: desktop_core_provider(),
            http_base_url,
            ws_base_url,
            reachability: AdvertisedEndpointReachability::Loopback,
            compatibility: AdvertisedEndpointCompatibility {
                hosted_https_app: AdvertisedEndpointHostedHttpsCompatibility::MixedContentBlocked,
                desktop_app: AdvertisedEndpointDesktopAppCompatibility::Compatible,
            },
            source: AdvertisedEndpointSource::DesktopCore,
            status: AdvertisedEndpointStatus::Available,
            is_default: None,
            description: Some("Loopback endpoint for this desktop app.".to_owned()),
        });
    }

    if prefs.mode == DesktopServerExposureMode::NetworkAccessible
        && let Some(preferred_lan) = select_preferred_lan_address(lan_addresses)
        && let Ok(lan_endpoint) =
            ShareableEndpoint::new(EndpointScheme::Http, preferred_lan.host(), effective_port)
    {
        let origin = lan_endpoint.origin();
        let http_base_url = with_trailing_slash(&origin);
        let ws_base_url = to_ws_url(&lan_endpoint);
        endpoints.push(AdvertisedEndpoint {
            id: format!("desktop-lan:{origin}"),
            label: "Local network".to_owned(),
            provider: desktop_core_provider(),
            http_base_url,
            ws_base_url,
            reachability: AdvertisedEndpointReachability::Lan,
            compatibility: AdvertisedEndpointCompatibility {
                hosted_https_app: AdvertisedEndpointHostedHttpsCompatibility::MixedContentBlocked,
                desktop_app: AdvertisedEndpointDesktopAppCompatibility::Compatible,
            },
            source: AdvertisedEndpointSource::DesktopCore,
            status: AdvertisedEndpointStatus::Available,
            is_default: Some(true),
            description: Some("Reachable from devices on the same network.".to_owned()),
        });
    }

    if prefs.mode == DesktopServerExposureMode::NetworkAccessible || prefs.tailscale_serve_enabled {
        append_tailscale_endpoints(
            &mut endpoints,
            effective_port,
            prefs.tailscale_serve_enabled,
            prefs.tailscale_serve_port,
            lan_addresses,
            tailscale_status,
        );
    }

    endpoints
}

fn append_tailscale_endpoints(
    endpoints: &mut Vec<AdvertisedEndpoint>,
    port: u16,
    serve_enabled: bool,
    serve_port: u16,
    lan_addresses: &[LanAddress],
    tailscale_status: Option<&TailscaleStatus>,
) {
    let mut seen_ips: HashSet<IpAddr> = HashSet::new();

    for entry in filter_tailscale_lan_addresses(lan_addresses) {
        if !entry.address.is_ipv4() || !seen_ips.insert(entry.address) {
            continue;
        }
        if let Ok(ts_endpoint) = ShareableEndpoint::new(EndpointScheme::Http, entry.host(), port) {
            let origin = ts_endpoint.origin();
            endpoints.push(AdvertisedEndpoint {
                id: format!("tailscale-ip:{origin}"),
                label: "Tailscale IP".to_owned(),
                provider: tailscale_provider(),
                http_base_url: with_trailing_slash(&origin),
                ws_base_url: to_ws_url(&ts_endpoint),
                reachability: AdvertisedEndpointReachability::PrivateNetwork,
                compatibility: AdvertisedEndpointCompatibility {
                    hosted_https_app:
                        AdvertisedEndpointHostedHttpsCompatibility::MixedContentBlocked,
                    desktop_app: AdvertisedEndpointDesktopAppCompatibility::Compatible,
                },
                source: AdvertisedEndpointSource::DesktopAddon,
                status: AdvertisedEndpointStatus::Available,
                is_default: None,
                description: Some("Reachable from devices on the same Tailnet.".to_owned()),
            });
        }
    }

    if let Some(status) = tailscale_status {
        if status.is_running() {
            for &ip in &status.tailnet_ipv4_addresses {
                let addr = IpAddr::V4(ip);
                if !seen_ips.insert(addr) {
                    continue;
                }
                if let Ok(ts_endpoint) =
                    ShareableEndpoint::new(EndpointScheme::Http, ip.to_string(), port)
                {
                    let origin = ts_endpoint.origin();
                    endpoints.push(AdvertisedEndpoint {
                        id: format!("tailscale-ip:{origin}"),
                        label: "Tailscale IP".to_owned(),
                        provider: tailscale_provider(),
                        http_base_url: with_trailing_slash(&origin),
                        ws_base_url: to_ws_url(&ts_endpoint),
                        reachability: AdvertisedEndpointReachability::PrivateNetwork,
                        compatibility: AdvertisedEndpointCompatibility {
                            hosted_https_app:
                                AdvertisedEndpointHostedHttpsCompatibility::MixedContentBlocked,
                            desktop_app: AdvertisedEndpointDesktopAppCompatibility::Compatible,
                        },
                        source: AdvertisedEndpointSource::DesktopAddon,
                        status: AdvertisedEndpointStatus::Available,
                        is_default: None,
                        description: Some("Reachable from devices on the same Tailnet.".to_owned()),
                    });
                }
            }
        }

        if let Some(dns_name) = status.magic_dns_name.as_deref()
            && let Ok(https_endpoint) = build_tailscale_https_endpoint(dns_name, Some(serve_port))
        {
            let origin = https_endpoint.origin();
            let is_reachable = serve_enabled && status.is_running();
            endpoints.push(AdvertisedEndpoint {
                id: format!("tailscale-magicdns:{origin}"),
                label: "Tailscale HTTPS".to_owned(),
                provider: tailscale_provider(),
                http_base_url: with_trailing_slash(&origin),
                ws_base_url: to_ws_url(&https_endpoint),
                reachability: AdvertisedEndpointReachability::PrivateNetwork,
                compatibility: AdvertisedEndpointCompatibility {
                    hosted_https_app: if is_reachable {
                        AdvertisedEndpointHostedHttpsCompatibility::Compatible
                    } else {
                        AdvertisedEndpointHostedHttpsCompatibility::RequiresConfiguration
                    },
                    desktop_app: AdvertisedEndpointDesktopAppCompatibility::Compatible,
                },
                source: AdvertisedEndpointSource::DesktopAddon,
                status: if is_reachable {
                    AdvertisedEndpointStatus::Available
                } else {
                    AdvertisedEndpointStatus::Unavailable
                },
                is_default: None,
                description: Some(if is_reachable {
                    "HTTPS endpoint served by Tailscale Serve.".to_owned()
                } else {
                    "MagicDNS hostname. Configure Tailscale Serve for HTTPS access.".to_owned()
                }),
            });
        }
    }
}

fn desktop_core_provider() -> AdvertisedEndpointProvider {
    AdvertisedEndpointProvider {
        id: "desktop-core".to_owned(),
        label: "Desktop".to_owned(),
        kind: AdvertisedEndpointProviderKind::Core,
        is_addon: false,
    }
}

fn tailscale_provider() -> AdvertisedEndpointProvider {
    AdvertisedEndpointProvider {
        id: "tailscale".to_owned(),
        label: "Tailscale".to_owned(),
        kind: AdvertisedEndpointProviderKind::PrivateNetwork,
        is_addon: true,
    }
}

fn is_virtual_interface(name: &str) -> bool {
    const VIRTUAL_PREFIXES: &[&str] = &[
        "bridge",
        "utun",
        "ipsec",
        "ppp",
        "tun",
        "tap",
        "wg",
        "docker",
        "br-",
        "veth",
        "virbr",
        "vmnet",
        "vboxnet",
        "virtualbox",
        "vmware",
    ];
    let lower = name.to_ascii_lowercase();
    VIRTUAL_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn with_trailing_slash(origin: &str) -> String {
    if origin.ends_with('/') {
        origin.to_owned()
    } else {
        format!("{origin}/")
    }
}

fn to_ws_url(endpoint: &ShareableEndpoint) -> String {
    let origin = endpoint.origin();
    let ws_origin = if let Some(rest) = origin.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = origin.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        origin
    };
    with_trailing_slash(&ws_origin)
}

// -----------------------------------------------------------------------------
// Stateful exposure manager
// -----------------------------------------------------------------------------

/// Manages persisted server exposure settings and advertised endpoints for a `state_dir`.
pub struct ExposureManager {
    prefs_path: PathBuf,
    prefs: RwLock<PersistedExposurePreferences>,
}

impl ExposureManager {
    /// Creates an exposure manager loading any persisted `desktop-exposure.json` under `state_dir`.
    #[must_use]
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        let prefs_path = state_dir.into().join(EXPOSURE_PREFERENCES_FILE);
        let prefs = load_preferences(&prefs_path);
        Self {
            prefs_path,
            prefs: RwLock::new(prefs),
        }
    }

    /// Returns a snapshot of the currently persisted preferences.
    #[must_use]
    pub fn preferences(&self) -> PersistedExposurePreferences {
        self.prefs.read().clone()
    }

    /// Updates the server exposure mode and persists `desktop-exposure.json` atomically.
    pub fn set_mode(
        &self,
        input: ServerExposureModeInput,
    ) -> DesktopResult<PersistedExposurePreferences> {
        let next = {
            let mut guard = self.prefs.write();
            match input {
                ServerExposureModeInput::LocalOnly => {
                    guard.mode = DesktopServerExposureMode::LocalOnly;
                }
                ServerExposureModeInput::NetworkAccessible => {
                    guard.mode = DesktopServerExposureMode::NetworkAccessible;
                }
                ServerExposureModeInput::Tailscale => {
                    guard.mode = DesktopServerExposureMode::NetworkAccessible;
                    guard.tailscale_serve_enabled = true;
                }
            }
            guard.clone()
        };
        persist_preferences_atomic(&self.prefs_path, &next)?;
        Ok(next)
    }

    /// Toggles Tailscale Serve and optionally updates its HTTPS port, persisting atomically.
    pub fn set_tailscale_serve_enabled(
        &self,
        enabled: bool,
        port: Option<u16>,
    ) -> DesktopResult<PersistedExposurePreferences> {
        if let Some(0) = port {
            return Err(DesktopError::InvalidInput(
                "Tailscale Serve port must be between 1 and 65535".to_owned(),
            ));
        }

        let next = {
            let mut guard = self.prefs.write();
            guard.tailscale_serve_enabled = enabled;
            if let Some(serve_port) = port {
                guard.tailscale_serve_port = serve_port;
            }
            guard.clone()
        };
        persist_preferences_atomic(&self.prefs_path, &next)?;
        Ok(next)
    }

    /// Evaluates live [`DesktopServerExposureState`] using host LAN interfaces and Tailscale status.
    pub async fn read_state(&self, port: u16) -> DesktopServerExposureState {
        let prefs = self.preferences();
        let lan_addresses = discover_lan_addresses().unwrap_or_default();
        let tailscale_status = if prefs.tailscale_serve_enabled
            || prefs.mode == DesktopServerExposureMode::NetworkAccessible
        {
            probe_tailscale_status().await
        } else {
            None
        };
        build_exposure_state(&prefs, port, &lan_addresses, tailscale_status.as_ref())
    }

    /// Evaluates live [`AdvertisedEndpoint`] records using host LAN interfaces and Tailscale status.
    pub async fn read_advertised_endpoints(&self, port: u16) -> Vec<AdvertisedEndpoint> {
        let prefs = self.preferences();
        let lan_addresses = discover_lan_addresses().unwrap_or_default();
        let tailscale_status = if prefs.tailscale_serve_enabled
            || prefs.mode == DesktopServerExposureMode::NetworkAccessible
        {
            probe_tailscale_status().await
        } else {
            None
        };
        build_advertised_endpoints(&prefs, port, &lan_addresses, tailscale_status.as_ref())
    }
}

fn manager_for(state: &DesktopState) -> Arc<ExposureManager> {
    static MANAGERS: OnceLock<DashMap<PathBuf, Arc<ExposureManager>>> = OnceLock::new();
    let registry = MANAGERS.get_or_init(DashMap::new);
    registry
        .entry(state.state_dir().clone())
        .or_insert_with(|| Arc::new(ExposureManager::new(state.state_dir().clone())))
        .value()
        .clone()
}

fn resolve_server_port(state: &DesktopState) -> u16 {
    if let Some(value) = state.get_slot(SERVER_PORT_SLOT_KEY)
        && let Some(raw_port) = value.as_u64()
        && let Ok(port) = u16::try_from(raw_port)
        && port > 0
    {
        return port;
    }

    if let Ok(env_port) = std::env::var("ROM_PORT").or_else(|_| std::env::var("T3CODE_PORT"))
        && let Ok(port) = env_port.trim().parse::<u16>()
        && port > 0
    {
        return port;
    }

    DEFAULT_REMOTE_SERVER_PORT
}

fn load_preferences(path: &Path) -> PersistedExposurePreferences {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return PersistedExposurePreferences::default();
    };
    let mut parsed: PersistedExposurePreferences = match serde_json::from_str(&raw) {
        Ok(prefs) => prefs,
        Err(error) => {
            tracing::warn!(path = %path.display(), error = %error, "ignoring unreadable desktop-exposure.json");
            return PersistedExposurePreferences::default();
        }
    };
    if parsed.tailscale_serve_port == 0 {
        parsed.tailscale_serve_port = DEFAULT_TAILSCALE_SERVE_PORT;
    }
    parsed
}

fn persist_preferences_atomic(
    path: &Path,
    prefs: &PersistedExposurePreferences,
) -> DesktopResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let payload = serde_json::to_vec_pretty(prefs)?;
    let tmp_name = format!("{EXPOSURE_PREFERENCES_FILE}.{}.tmp", Uuid::new_v4());
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, payload)?;
    if let Err(error) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(DesktopError::Io(error));
    }
    Ok(())
}

async fn probe_tailscale_status() -> Option<TailscaleStatus> {
    let binary = if cfg!(target_os = "windows") {
        "tailscale.exe"
    } else {
        "tailscale"
    };
    let ts_path = which::which(binary).ok()?;

    let mut command = tokio::process::Command::new(ts_path);
    command
        .args(["status", "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    configure_no_window(&mut command);

    let output = tokio::time::timeout(
        Duration::from_secs(TAILSCALE_STATUS_TIMEOUT_SECS),
        command.output(),
    )
    .await
    .ok()?
    .ok()?;

    if !output.status.success() {
        return None;
    }

    let raw = String::from_utf8(output.stdout).ok()?;
    parse_tailscale_status(&raw).ok()
}

#[cfg(target_os = "windows")]
fn configure_no_window(command: &mut tokio::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn configure_no_window(_command: &mut tokio::process::Command) {}

// -----------------------------------------------------------------------------
// Tauri IPC commands (4 total)
// -----------------------------------------------------------------------------

/// Returns the current server exposure mode, advertised host/endpoint, and Tailscale Serve state.
#[tauri::command]
pub async fn desktop_get_server_exposure_state(
    state: State<'_, DesktopState>,
) -> DesktopResult<DesktopServerExposureState> {
    let manager = manager_for(&state);
    let port = resolve_server_port(&state);
    Ok(manager.read_state(port).await)
}

/// Updates server exposure mode (`local-only`/`loopback`, `network-accessible`/`lan`, or `tailscale`).
#[tauri::command]
pub async fn desktop_set_server_exposure_mode(
    state: State<'_, DesktopState>,
    mode: ServerExposureModeInput,
) -> DesktopResult<DesktopServerExposureState> {
    let manager = manager_for(&state);
    manager.set_mode(mode)?;
    let port = resolve_server_port(&state);
    Ok(manager.read_state(port).await)
}

/// Enables or disables Tailscale Serve and optionally updates its HTTPS port.
#[tauri::command]
pub async fn desktop_set_tailscale_serve_enabled(
    state: State<'_, DesktopState>,
    enabled: bool,
    port: Option<u16>,
) -> DesktopResult<DesktopServerExposureState> {
    let manager = manager_for(&state);
    manager.set_tailscale_serve_enabled(enabled, port)?;
    let server_port = resolve_server_port(&state);
    Ok(manager.read_state(server_port).await)
}

/// Returns all advertised loopback, LAN, and Tailscale endpoints for the active server.
#[tauri::command]
pub async fn desktop_get_advertised_endpoints(
    state: State<'_, DesktopState>,
) -> DesktopResult<Vec<AdvertisedEndpoint>> {
    let manager = manager_for(&state);
    let port = resolve_server_port(&state);
    Ok(manager.read_advertised_endpoints(port).await)
}
