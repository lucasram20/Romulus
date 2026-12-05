//! Remote preview loopback tunnel policy, OS connection-owner verification, and port forwarding.
//!
//! Security invariants (see `docs/internals/05_remote.md`):
//! - Fixed SOCKS5 proxy only (`mode = "fixed_servers"`), NEVER a PAC script (Chromium/WebViews
//!   ignore PAC for loopback) and NEVER falling back directly to this machine's loopback on error.
//! - Bypass rules exclude link-local addresses (`*,<-loopback>,169.254.0.0/16,fe80::/10`).
//! - On Linux (`/proc/net/tcp` + `/proc/net/tcp6`) and macOS (`lsof -F un`), listeners serve
//!   only connections owned by the current OS user; if ownership cannot be determined, the
//!   connection is refused. On Windows, listeners do not enforce OS-user ownership.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use dashmap::DashMap;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};
use url::Url;

use crate::error::{DesktopError, DesktopResult};

/// Default local environment identifier matching `PRIMARY_LOCAL_ENVIRONMENT_ID` in contracts.
pub const PRIMARY_LOCAL_ENVIRONMENT_ID: &str = "primary";

/// Fixed proxy bypass rule list routing only loopback (excluding link-local) through the tunnel.
pub const LOOPBACK_PROXY_BYPASS_RULES: &str = "*,<-loopback>,169.254.0.0/16,fe80::/10";

/// Proxy configuration mode for remote preview sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    /// Fixed proxy server with no direct fallback.
    FixedServers,
}

/// Fixed SOCKS5 loopback proxy configuration for a tunnelled remote environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoopbackProxyPolicy {
    pub mode: ProxyMode,
    pub proxy_url: String,
    pub bypass_rules: String,
    /// Always `false`: a failed or disabled tunnel must error rather than reach local loopback.
    pub allow_direct_fallback: bool,
}

impl LoopbackProxyPolicy {
    /// Constructs a fixed SOCKS5 proxy policy targeting `127.0.0.1:<port>` with no direct fallback.
    #[must_use]
    pub fn fixed_socks5(port: u16) -> Self {
        Self {
            mode: ProxyMode::FixedServers,
            proxy_url: format!("socks5://127.0.0.1:{port}"),
            bypass_rules: LOOPBACK_PROXY_BYPASS_RULES.to_owned(),
            allow_direct_fallback: false,
        }
    }
}

/// Resolves the loopback routing policy for an environment.
///
/// When `tunnel_enabled` is `true`, a live proxy port is mandatory: missing or zero ports return
/// `DesktopError::Unavailable` instead of silently falling back to this machine's localhost.
pub fn resolve_tunnel_route(
    tunnel_enabled: bool,
    proxy_port: Option<u16>,
) -> DesktopResult<Option<LoopbackProxyPolicy>> {
    if !tunnel_enabled {
        return Ok(None);
    }
    match proxy_port {
        Some(port) if port > 0 => Ok(Some(LoopbackProxyPolicy::fixed_socks5(port))),
        _ => Err(DesktopError::Unavailable(
            "remote preview loopback tunnel is unavailable; refusing direct localhost fallback"
                .to_owned(),
        )),
    }
}

/// Platform classifier for local connection ownership policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerCheckPlatform {
    Linux,
    MacOs,
    Windows,
}

impl OwnerCheckPlatform {
    /// Returns the compile-time target OS platform.
    #[must_use]
    pub const fn current() -> Self {
        #[cfg(target_os = "linux")]
        {
            Self::Linux
        }
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Self::Windows
        }
    }
}

/// Returns whether a host name or IP literal denotes loopback (excluding link-local addresses).
#[must_use]
pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed == "localhost" || trimmed.ends_with(".localhost") {
        return true;
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_loopback() && !v4.is_link_local(),
            IpAddr::V6(v6) => {
                if let Some(mapped) = v6.to_ipv4_mapped() {
                    mapped.is_loopback() && !mapped.is_link_local()
                } else {
                    v6.is_loopback() && !is_ipv6_link_local(v6)
                }
            }
        };
    }
    false
}

/// Returns whether an IPv6 address falls in `fe80::/10` link-local space.
#[must_use]
pub fn is_ipv6_link_local(addr: Ipv6Addr) -> bool {
    (addr.segments()[0] & 0xffc0) == 0xfe80
}

/// Rewrites unspecified HTTP(S) addresses (`0.0.0.0`, `[::]`) to `localhost` so tunnel bypass rules
/// cannot accidentally reach this machine; returns `None` for non-rewritable or WebSocket URLs.
#[must_use]
pub fn rewrite_unspecified_url(raw: &str) -> Option<String> {
    let mut parsed = Url::parse(raw).ok()?;
    let host = parsed.host_str()?;
    let is_unspecified = host == "0.0.0.0" || host == "[::]" || host == "::";
    if !is_unspecified {
        return None;
    }
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    parsed.set_host(Some("localhost")).ok()?;
    Some(parsed.to_string())
}

/// Parses Linux `/proc/net/tcp` (or `/proc/net/tcp6`) table contents to locate the UID owning a
/// socket whose `local_address` matches `local_port`.
#[must_use]
pub fn parse_linux_proc_net_tcp_uid(contents: &str, local_port: u16) -> Option<u32> {
    for line in contents.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let Some(_sl) = fields.next() else {
            continue;
        };
        let Some(local_addr) = fields.next() else {
            continue;
        };
        let (Some(_), Some(_), Some(_), Some(_), Some(_)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            continue;
        };
        let Some(uid_str) = fields.next() else {
            continue;
        };

        let Some((_, hex_port)) = local_addr.split_once(':') else {
            continue;
        };
        let Ok(port) = u16::from_str_radix(hex_port, 16) else {
            continue;
        };
        if port == local_port {
            return uid_str.parse::<u32>().ok();
        }
    }
    None
}

/// Formats an IP address + port into `/proc/net/tcp` and `/proc/net/tcp6` hex endpoint forms.
fn format_proc_net_endpoints(ip: IpAddr, port: u16) -> Vec<String> {
    let hex_port = format!("{port:04X}");
    match ip {
        IpAddr::V4(v4) => format_proc_v4_endpoints(v4, &hex_port),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                format_proc_v4_endpoints(mapped, &hex_port)
            } else {
                let bytes = v6.octets();
                let mut hex_ip = String::with_capacity(32);
                for chunk in bytes.as_chunks::<4>().0 {
                    let word = u32::from_ne_bytes(*chunk);
                    let _ = std::fmt::Write::write_fmt(&mut hex_ip, format_args!("{word:08X}"));
                }
                vec![format!("{hex_ip}:{hex_port}")]
            }
        }
    }
}

fn format_proc_v4_endpoints(v4: Ipv4Addr, hex_port: &str) -> Vec<String> {
    let [a, b, c, d] = v4.octets();
    let v4_le = format!("{d:02X}{c:02X}{b:02X}{a:02X}");
    vec![
        format!("{v4_le}:{hex_port}"),
        format!("0000000000000000FFFF0000{v4_le}:{hex_port}"),
    ]
}

/// Parses Linux `/proc/net/tcp` and `/proc/net/tcp6` contents matching both client and listener
/// socket endpoints to find the owning UID.
#[must_use]
pub fn parse_linux_proc_net_tcp_connection_uid(
    tables: &[&str],
    client: SocketAddr,
    listener: SocketAddr,
) -> Option<u32> {
    let client_ends = format_proc_net_endpoints(client.ip(), client.port());
    let listener_ends = format_proc_net_endpoints(listener.ip(), listener.port());
    for table in tables {
        for line in table.lines().skip(1) {
            let mut fields = line.split_whitespace();
            let Some(_sl) = fields.next() else {
                continue;
            };
            let Some(local) = fields.next() else {
                continue;
            };
            let Some(remote) = fields.next() else {
                continue;
            };
            let (Some(_), Some(_), Some(_), Some(_)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Some(uid_str) = fields.next() else {
                continue;
            };
            let local_upper = local.to_ascii_uppercase();
            let remote_upper = remote.to_ascii_uppercase();
            if client_ends.iter().any(|end| end == &local_upper)
                && listener_ends.iter().any(|end| end == &remote_upper)
            {
                return uid_str.parse::<u32>().ok();
            }
        }
    }
    None
}

/// Parses the effective UID from Linux `/proc/self/status` contents (`Uid:\treal\teff\tsaved\tfs`).
#[must_use]
pub fn parse_proc_self_status_uid(contents: &str) -> Option<u32> {
    for line in contents.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let mut parts = rest.split_whitespace();
            let real = parts.next();
            let effective = parts.next().or(real)?;
            return effective.parse::<u32>().ok();
        }
    }
    None
}

/// Parses macOS `lsof -F un` stdout to extract the owning UID.
///
/// `lsof -F un` emits `p<pid>`, `u<uid>`, and `n<local>-><remote>` lines. When multiple process
/// records appear, prefers the UID of a record that also includes a matching socket `n` line.
#[must_use]
pub fn parse_macos_lsof_uid(stdout: &str) -> Option<u32> {
    let mut current_uid: Option<u32> = None;
    let mut first_uid: Option<u32> = None;
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.starts_with('p') {
            current_uid = None;
        } else if let Some(rest) = line.strip_prefix('u') {
            current_uid = rest.parse::<u32>().ok();
            if first_uid.is_none() {
                first_uid = current_uid;
            }
        } else if line.starts_with('n') && current_uid.is_some() {
            return current_uid;
        }
    }
    first_uid
}

/// Parses macOS `lsof -F un` stdout matching the exact `n<client>-><listener>` socket line.
#[must_use]
pub fn parse_macos_lsof_connection_uid(
    stdout: &str,
    client: SocketAddr,
    listener: SocketAddr,
) -> Option<u32> {
    let target = format!(
        "n{}:{}->{}:{}",
        plain_ip(client.ip()),
        client.port(),
        plain_ip(listener.ip()),
        listener.port(),
    );
    let mut current_uid: Option<u32> = None;
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.starts_with('p') {
            current_uid = None;
        } else if let Some(rest) = line.strip_prefix('u') {
            current_uid = rest.parse::<u32>().ok();
        } else if line == target {
            return current_uid;
        }
    }
    None
}

fn plain_ip(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => v6.to_string(),
        },
    }
}

/// Evaluates whether a local loopback listener connection belongs to the current OS user.
///
/// - On Linux and macOS: refuses (`false`) whenever either UID is unknown or they differ.
/// - On Windows: returns `true` (per `docs/internals/05_remote.md`).
#[must_use]
pub fn is_connection_owned_by_current_user(
    platform: OwnerCheckPlatform,
    peer_uid: Option<u32>,
    current_uid: Option<u32>,
) -> bool {
    match platform {
        OwnerCheckPlatform::Windows => true,
        OwnerCheckPlatform::Linux | OwnerCheckPlatform::MacOs => {
            matches!((peer_uid, current_uid), (Some(peer), Some(current)) if peer == current)
        }
    }
}

/// Checks live OS ownership for an accepted loopback connection on the current platform.
#[must_use]
pub fn check_live_connection_owner(client: SocketAddr, listener: SocketAddr) -> bool {
    let platform = OwnerCheckPlatform::current();
    match platform {
        OwnerCheckPlatform::Windows => is_connection_owned_by_current_user(platform, None, None),
        OwnerCheckPlatform::Linux => {
            let current_uid = std::fs::read_to_string("/proc/self/status")
                .ok()
                .and_then(|contents| parse_proc_self_status_uid(&contents));
            let tcp = std::fs::read_to_string("/proc/net/tcp").unwrap_or_default();
            let tcp6 = std::fs::read_to_string("/proc/net/tcp6").unwrap_or_default();
            let peer_uid =
                parse_linux_proc_net_tcp_connection_uid(&[&tcp, &tcp6], client, listener);
            is_connection_owned_by_current_user(platform, peer_uid, current_uid)
        }
        OwnerCheckPlatform::MacOs => {
            let current_uid = std::process::Command::new("/usr/bin/id")
                .arg("-u")
                .output()
                .ok()
                .filter(|out| out.status.success())
                .and_then(|out| String::from_utf8(out.stdout).ok())
                .and_then(|s| s.trim().parse::<u32>().ok());
            let spec = format!("-iTCP@{}:{}", plain_ip(client.ip()), client.port());
            let peer_uid = std::process::Command::new("/usr/sbin/lsof")
                .args(["-nP", &spec, "-F", "un"])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .and_then(|out| String::from_utf8(out.stdout).ok())
                .and_then(|stdout| parse_macos_lsof_connection_uid(&stdout, client, listener));
            is_connection_owned_by_current_user(platform, peer_uid, current_uid)
        }
    }
}

/// Event payload emitted to request a tunnel URL + media ticket from the renderer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewTunnelAccessRequest {
    pub request_id: String,
    pub environment_id: String,
}

/// An active loopback port forward from a remote environment onto `127.0.0.1:<local_port>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPortForward {
    pub environment_id: String,
    pub remote_port: u16,
    pub local_port: u16,
}

struct ActivePortForward {
    forward: DesktopPortForward,
    _listener_guard: Option<Arc<TcpListener>>,
    cancel_tx: Option<watch::Sender<bool>>,
}

/// Manages remote preview loopback proxy policies, tunnel access requests, and port forwards.
#[derive(Clone)]
pub struct TunnelManager {
    inner: Arc<TunnelManagerInner>,
}

struct TunnelManagerInner {
    request_counter: AtomicU64,
    local_environments: RwLock<HashSet<String>>,
    pending_access: DashMap<String, oneshot::Sender<Option<String>>>,
    resolved_access: DashMap<String, Option<String>>,
    environment_policies: DashMap<String, LoopbackProxyPolicy>,
    environment_listeners: DashMap<String, Arc<TcpListener>>,
    forwards: DashMap<(String, u16), ActivePortForward>,
}

impl Default for TunnelManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TunnelManager {
    /// Creates a new tunnel manager with `"primary"` registered as a local loopback environment.
    #[must_use]
    pub fn new() -> Self {
        let mut local_environments = HashSet::new();
        local_environments.insert(PRIMARY_LOCAL_ENVIRONMENT_ID.to_owned());
        Self {
            inner: Arc::new(TunnelManagerInner {
                request_counter: AtomicU64::new(1),
                local_environments: RwLock::new(local_environments),
                pending_access: DashMap::new(),
                resolved_access: DashMap::new(),
                environment_policies: DashMap::new(),
                environment_listeners: DashMap::new(),
                forwards: DashMap::new(),
            }),
        }
    }

    /// Registers an environment ID as running on this machine (shares loopback).
    pub fn register_local_environment(&self, environment_id: impl Into<String>) {
        let id = environment_id.into();
        if !id.trim().is_empty() {
            self.inner.local_environments.write().insert(id);
        }
    }

    /// Returns whether `environment_id` shares loopback with this machine.
    #[must_use]
    pub fn shares_loopback(&self, environment_id: &str) -> bool {
        let trimmed = environment_id.trim();
        if trimmed.is_empty() {
            return false;
        }
        self.inner.local_environments.read().contains(trimmed)
    }

    /// Ensures a fixed SOCKS5 loopback proxy listener and policy exist for `environment_id`.
    ///
    /// Never returns a direct fallback when `tunnel_loopback` is `true`.
    pub fn configure_environment_route(
        &self,
        environment_id: &str,
        tunnel_loopback: bool,
    ) -> DesktopResult<Option<LoopbackProxyPolicy>> {
        let env_id = environment_id.trim();
        if env_id.is_empty() {
            return Err(DesktopError::InvalidInput(
                "environmentId must not be empty".to_owned(),
            ));
        }
        if !tunnel_loopback {
            self.inner.environment_policies.remove(env_id);
            return Ok(None);
        }
        if let Some(existing) = self.inner.environment_policies.get(env_id) {
            return Ok(Some(existing.value().clone()));
        }
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|err| {
            DesktopError::Unavailable(format!(
                "failed to bind preview loopback proxy for environment `{env_id}`: {err}"
            ))
        })?;
        let port = listener.local_addr()?.port();
        let policy = resolve_tunnel_route(true, Some(port))?.ok_or_else(|| {
            DesktopError::Unavailable(format!(
                "missing proxy policy for tunnelled environment `{env_id}`"
            ))
        })?;
        self.inner
            .environment_listeners
            .insert(env_id.to_owned(), Arc::new(listener));
        self.inner
            .environment_policies
            .insert(env_id.to_owned(), policy.clone());
        Ok(Some(policy))
    }

    /// Returns the active fixed proxy policy for an environment, if tunnelled.
    #[must_use]
    pub fn policy_for_environment(&self, environment_id: &str) -> Option<LoopbackProxyPolicy> {
        self.inner
            .environment_policies
            .get(environment_id.trim())
            .map(|entry| entry.value().clone())
    }

    /// Creates a pending tunnel access request that the renderer answers via `resolve_tunnel_access`.
    pub fn begin_tunnel_access_request(
        &self,
        environment_id: &str,
    ) -> DesktopResult<(
        DesktopPreviewTunnelAccessRequest,
        oneshot::Receiver<Option<String>>,
    )> {
        let env_id = environment_id.trim();
        if env_id.is_empty() {
            return Err(DesktopError::InvalidInput(
                "environmentId must not be empty".to_owned(),
            ));
        }
        let seq = self.inner.request_counter.fetch_add(1, Ordering::Relaxed);
        let request_id = format!("preview-tunnel-{seq}");
        let (tx, rx) = oneshot::channel();
        self.inner.pending_access.insert(request_id.clone(), tx);
        Ok((
            DesktopPreviewTunnelAccessRequest {
                request_id,
                environment_id: env_id.to_owned(),
            },
            rx,
        ))
    }

    /// Resolves a pending tunnel access request with a validated tunnel URL or `None`.
    pub fn resolve_tunnel_access(
        &self,
        request_id: &str,
        url: Option<String>,
    ) -> DesktopResult<()> {
        let trimmed_id = request_id.trim();
        if trimmed_id.is_empty() {
            return Err(DesktopError::InvalidInput(
                "requestId must not be empty".to_owned(),
            ));
        }
        let validated_url = match url {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    let parsed = Url::parse(trimmed).map_err(|err| {
                        DesktopError::InvalidInput(format!("invalid tunnel URL: {err}"))
                    })?;
                    if !matches!(parsed.scheme(), "ws" | "wss" | "http" | "https") {
                        return Err(DesktopError::Forbidden(format!(
                            "unsupported tunnel URL scheme `{}`",
                            parsed.scheme()
                        )));
                    }
                    Some(parsed.to_string())
                }
            }
            None => None,
        };
        self.inner
            .resolved_access
            .insert(trimmed_id.to_owned(), validated_url.clone());
        if let Some((_, sender)) = self.inner.pending_access.remove(trimmed_id) {
            let _ = sender.send(validated_url);
        }
        Ok(())
    }

    /// Returns the last resolved URL for a tunnel access request ID, when present.
    #[must_use]
    pub fn resolved_tunnel_url(&self, request_id: &str) -> Option<Option<String>> {
        self.inner
            .resolved_access
            .get(request_id.trim())
            .map(|entry| entry.value().clone())
    }

    /// Starts (or returns an existing) loopback port forward for a remote environment port.
    ///
    /// Refuses to forward ports of environments that share loopback with this machine.
    pub fn forward_port(
        &self,
        environment_id: &str,
        remote_port: u16,
    ) -> DesktopResult<DesktopPortForward> {
        let env_id = environment_id.trim();
        if env_id.is_empty() {
            return Err(DesktopError::InvalidInput(
                "environmentId must not be empty".to_owned(),
            ));
        }
        if remote_port == 0 {
            return Err(DesktopError::InvalidInput(
                "remotePort must be between 1 and 65535".to_owned(),
            ));
        }
        if self.shares_loopback(env_id) {
            return Err(DesktopError::InvalidInput(format!(
                "environment `{env_id}` shares loopback with this machine; localhost:{remote_port} already reaches it"
            )));
        }

        let key = (env_id.to_owned(), remote_port);
        if let Some(existing) = self.inner.forwards.get(&key) {
            return Ok(existing.value().forward.clone());
        }

        // Prefer the matching port on 127.0.0.1, falling back to an OS-chosen ephemeral port.
        let std_listener = TcpListener::bind(("127.0.0.1", remote_port))
            .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
            .map_err(|err| {
                DesktopError::Unavailable(format!(
                    "failed to bind local port forward for `{env_id}:{remote_port}`: {err}"
                ))
            })?;
        let local_port = std_listener.local_addr()?.port();
        let forward = DesktopPortForward {
            environment_id: env_id.to_owned(),
            remote_port,
            local_port,
        };

        let (listener_guard, cancel_tx) = spawn_owner_guarded_listener(std_listener)?;
        self.inner.forwards.insert(
            key,
            ActivePortForward {
                forward: forward.clone(),
                _listener_guard: listener_guard,
                cancel_tx,
            },
        );
        Ok(forward)
    }

    /// Stops an active port forward if present.
    pub fn stop_port_forward(&self, environment_id: &str, remote_port: u16) -> DesktopResult<()> {
        let env_id = environment_id.trim();
        if env_id.is_empty() {
            return Err(DesktopError::InvalidInput(
                "environmentId must not be empty".to_owned(),
            ));
        }
        if let Some((_, active)) = self
            .inner
            .forwards
            .remove(&(env_id.to_owned(), remote_port))
            && let Some(cancel) = active.cancel_tx
        {
            let _ = cancel.send(true);
        }
        Ok(())
    }

    /// Lists all active port forwards in deterministic order.
    #[must_use]
    pub fn list_port_forwards(&self) -> Vec<DesktopPortForward> {
        let mut items: Vec<DesktopPortForward> = self
            .inner
            .forwards
            .iter()
            .map(|entry| entry.value().forward.clone())
            .collect();
        items.sort_by(|left, right| {
            left.environment_id
                .cmp(&right.environment_id)
                .then_with(|| left.remote_port.cmp(&right.remote_port))
        });
        items
    }
}

type OwnerGuardedListener = (Option<Arc<TcpListener>>, Option<watch::Sender<bool>>);

/// Spawns an async owner-checked accept loop when a Tokio runtime is active, or holds the bound
/// listener guard synchronously in non-async tests. Connections that fail OS-owner verification or
/// have no tunnel endpoint are immediately closed and never forwarded to local loopback.
fn spawn_owner_guarded_listener(std_listener: TcpListener) -> DesktopResult<OwnerGuardedListener> {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return Ok((Some(Arc::new(std_listener)), None));
    };
    std_listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(std_listener)?;
    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    handle.spawn(async move {
        loop {
            tokio::select! {
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    let Ok((stream, peer_addr)) = accepted else {
                        break;
                    };
                    let Ok(local_addr) = stream.local_addr() else {
                        drop(stream);
                        continue;
                    };
                    if !check_live_connection_owner(peer_addr, local_addr) {
                        tracing::warn!(
                            peer_port = peer_addr.port(),
                            local_port = local_addr.port(),
                            "refused preview port-forward connection from non-owner or unknown UID"
                        );
                        drop(stream);
                        continue;
                    }
                    // Never fall back directly to local loopback; close until a remote tunnel stream attaches.
                    drop(stream);
                }
            }
        }
    });
    Ok((None, Some(cancel_tx)))
}
