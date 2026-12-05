//! Desktop window reveal, activation, web links, deep links, theme, and provider auth callbacks (Track 4A).

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::{Emitter as _, Manager as _};
use tauri_plugin_opener::OpenerExt as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
use url::Url;

use crate::error::{DesktopError, DesktopResult};
use crate::events;
use crate::state::DesktopState;

/// Protocol version matching `DESKTOP_APP_ACTIVATION_PROTOCOL_VERSION` in `packages/contracts`.
pub const DESKTOP_APP_ACTIVATION_PROTOCOL_VERSION: u8 = 1;

/// Maximum accepted external URL or authorization URL length in bytes.
pub const MAX_EXTERNAL_URL_BYTES: usize = 16_384;

/// Maximum accepted deep-link URL length in bytes.
pub const MAX_DEEP_LINK_BYTES: usize = 32_768;

/// Maximum pending activation or web-link events buffered before the WebView becomes ready.
const MAX_PENDING_QUEUE_LEN: usize = 64;

/// Maximum HTTP request header bytes accepted on the OAuth loopback callback socket.
const MAX_CALLBACK_REQUEST_BYTES: usize = 16 * 1024;

/// Default provider OAuth callback wait timeout (5 minutes, matching Milestone 1).
pub const DEFAULT_AUTH_CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);

const CALLBACK_SUCCESS_HTML: &str = "<!doctype html><html><head><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light dark\"><title>Romulus</title><style>body{font-family:system-ui;display:grid;place-items:center;min-height:90vh;margin:0}main{max-width:360px;padding:32px}h1{font-size:24px}p{line-height:1.6;opacity:.7}</style></head><body><main><h1>Return to Romulus</h1><p>Your sign-in response has been received. Romulus is finishing the connection. You can close this tab.</p></main></body></html>";

/// Window color scheme matching `DesktopTheme` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopTheme {
    Light,
    Dark,
    System,
}

impl DesktopTheme {
    /// Canonical lowercase string stored in [`DesktopState`].
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
        }
    }

    /// Maps onto Tauri's window theme (`None` follows the OS appearance).
    #[must_use]
    pub const fn to_tauri_theme(self) -> Option<tauri::Theme> {
        match self {
            Self::Light => Some(tauri::Theme::Light),
            Self::Dark => Some(tauri::Theme::Dark),
            Self::System => None,
        }
    }
}

/// Activation request emitted to the WebView via `desktop:app-activation-request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAppActivationRequest {
    pub version: u8,
    pub request_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub workspace_root: String,
    pub platform: String,
}

/// Activation completion response sent back from the WebView via `desktop_app_activation_complete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DesktopAppActivationResponse {
    Success {
        version: u8,
        #[serde(rename = "requestId")]
        request_id: String,
        ok: bool,
        #[serde(rename = "projectId")]
        project_id: String,
        #[serde(rename = "threadId")]
        thread_id: String,
    },
    Failure {
        version: u8,
        #[serde(rename = "requestId")]
        request_id: String,
        ok: bool,
        code: String,
        message: String,
    },
}

impl DesktopAppActivationResponse {
    /// Extracts the correlation `requestId` from either variant.
    #[must_use]
    pub fn request_id(&self) -> &str {
        match self {
            Self::Success { request_id, .. } | Self::Failure { request_id, .. } => request_id,
        }
    }
}

/// Parsed representation of a `romulus://` deep link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RomulusDeepLink {
    /// Opens a thread by ID (`romulus://thread/<id>` or `romulus://threads/<id>`).
    OpenThread {
        thread_id: String,
        environment_id: Option<String>,
    },
    /// Opens a local workspace path (`romulus://open-workspace?path=...`).
    OpenWorkspace { workspace_root: String },
    /// Opens a pairing flow (`romulus://pair?url=...&token=...`).
    Pair {
        url: Option<String>,
        token: Option<String>,
    },
    /// Provider OAuth callback handoff (`romulus://auth/<provider>?...`).
    ProviderAuthCallback {
        provider: String,
        query: BTreeMap<String, String>,
    },
    /// Any other valid `romulus://` deep link retained forward-compatibly.
    Custom {
        host: String,
        path: String,
        query: BTreeMap<String, String>,
    },
}

/// Pure parser for `romulus://` desktop deep links.
///
/// Rejects any non-`romulus` scheme, embedded credentials, control characters, or oversized inputs.
pub fn parse_romulus_deep_link(raw: &str) -> DesktopResult<RomulusDeepLink> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DesktopError::InvalidInput(
            "deep link URL must not be empty".to_owned(),
        ));
    }
    if trimmed.len() > MAX_DEEP_LINK_BYTES {
        return Err(DesktopError::InvalidInput(
            "deep link URL exceeds maximum allowed length".to_owned(),
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(DesktopError::InvalidInput(
            "deep link URL must not contain control characters".to_owned(),
        ));
    }

    let parsed = Url::parse(trimmed)
        .map_err(|error| DesktopError::InvalidInput(format!("invalid deep link URL: {error}")))?;
    if parsed.scheme() != "romulus" {
        return Err(DesktopError::InvalidInput(format!(
            "unsupported deep link scheme `{}`; expected `romulus`",
            parsed.scheme()
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(DesktopError::InvalidInput(
            "deep link URL must not carry userinfo credentials".to_owned(),
        ));
    }

    let host = parsed
        .host_str()
        .map(str::to_ascii_lowercase)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            DesktopError::InvalidInput("deep link URL is missing a target host".to_owned())
        })?;

    let path = parsed.path().trim_matches('/').to_owned();
    let mut query = BTreeMap::new();
    for (key, value) in parsed.query_pairs() {
        query.insert(key.into_owned(), value.into_owned());
    }

    match host.as_str() {
        "thread" | "threads" => {
            let thread_id = if !path.is_empty() {
                path
            } else {
                query
                    .get("threadId")
                    .or_else(|| query.get("id"))
                    .cloned()
                    .unwrap_or_default()
            };
            if thread_id.trim().is_empty() {
                return Err(DesktopError::InvalidInput(
                    "thread deep link requires a thread id".to_owned(),
                ));
            }
            let environment_id = query
                .get("environmentId")
                .or_else(|| query.get("env"))
                .cloned()
                .filter(|value| !value.trim().is_empty());
            Ok(RomulusDeepLink::OpenThread {
                thread_id,
                environment_id,
            })
        }
        "open-workspace" | "workspace" => {
            let workspace_root = query
                .get("path")
                .or_else(|| query.get("workspaceRoot"))
                .cloned()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    DesktopError::InvalidInput(
                        "workspace deep link requires a `path` or `workspaceRoot` query parameter"
                            .to_owned(),
                    )
                })?;
            Ok(RomulusDeepLink::OpenWorkspace { workspace_root })
        }
        "pair" => {
            let url = query
                .get("url")
                .cloned()
                .filter(|value| !value.trim().is_empty());
            let token = query
                .get("token")
                .or_else(|| query.get("credential"))
                .cloned()
                .filter(|value| !value.trim().is_empty());
            Ok(RomulusDeepLink::Pair { url, token })
        }
        "auth" => {
            let provider = path
                .split('/')
                .next()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    DesktopError::InvalidInput(
                        "auth deep link requires a provider path segment".to_owned(),
                    )
                })?
                .to_owned();
            Ok(RomulusDeepLink::ProviderAuthCallback { provider, query })
        }
        _ => Ok(RomulusDeepLink::Custom { host, path, query }),
    }
}

/// Validates an external URL against the strict `http:`, `https:`, `mailto:` scheme allowlist.
///
/// Rejects `file:`, `javascript:`, `cmd:`, `data:`, and all other potentially dangerous schemes.
pub fn validate_external_url(raw: &str) -> DesktopResult<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DesktopError::InvalidInput(
            "external URL must not be empty".to_owned(),
        ));
    }
    if trimmed.len() > MAX_EXTERNAL_URL_BYTES {
        return Err(DesktopError::InvalidInput(
            "external URL exceeds maximum allowed length".to_owned(),
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(DesktopError::Forbidden(
            "external URL must not contain control characters".to_owned(),
        ));
    }

    let parsed = Url::parse(trimmed)
        .map_err(|error| DesktopError::InvalidInput(format!("invalid external URL: {error}")))?;

    match parsed.scheme() {
        "http" | "https" => {
            if parsed.host().is_none() {
                return Err(DesktopError::InvalidInput(
                    "http(s) external URL must include a host".to_owned(),
                ));
            }
            Ok(parsed)
        }
        "mailto" => Ok(parsed),
        scheme => Err(DesktopError::Forbidden(format!(
            "refusing to open external URL with disallowed scheme `{scheme}`"
        ))),
    }
}

/// Queues pending activation requests and web links until the WebView registers readiness.
#[derive(Clone, Default)]
pub struct LifecycleController {
    inner: Arc<LifecycleControllerInner>,
}

#[derive(Default)]
struct LifecycleControllerInner {
    activation_ready: Mutex<bool>,
    pending_activations: Mutex<VecDeque<DesktopAppActivationRequest>>,
    activation_waiters: DashMap<String, oneshot::Sender<DesktopAppActivationResponse>>,
    web_links_ready: Mutex<bool>,
    pending_web_links: Mutex<VecDeque<String>>,
    auth_callbacks: ProviderAuthCallbackRegistry,
}

impl LifecycleController {
    /// Creates an empty lifecycle controller.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Borrows the provider OAuth loopback callback registry.
    #[must_use]
    pub fn auth_callbacks(&self) -> &ProviderAuthCallbackRegistry {
        &self.inner.auth_callbacks
    }

    /// Updates WebView activation readiness; returns any queued activation requests to flush.
    pub fn set_activation_ready(&self, ready: bool) -> Vec<DesktopAppActivationRequest> {
        *self.inner.activation_ready.lock() = ready;
        if !ready {
            return Vec::new();
        }
        let mut queue = self.inner.pending_activations.lock();
        queue.drain(..).collect()
    }

    /// Queues an activation request if the WebView is not yet ready, or returns `Some(req)` for immediate emit.
    pub fn enqueue_activation(
        &self,
        request: DesktopAppActivationRequest,
    ) -> Option<DesktopAppActivationRequest> {
        if *self.inner.activation_ready.lock() {
            return Some(request);
        }
        let mut queue = self.inner.pending_activations.lock();
        if queue.len() >= MAX_PENDING_QUEUE_LEN {
            queue.pop_front();
        }
        queue.push_back(request);
        None
    }

    /// Registers a completion waiter for `request_id`.
    #[must_use]
    pub fn register_activation_waiter(
        &self,
        request_id: impl Into<String>,
    ) -> oneshot::Receiver<DesktopAppActivationResponse> {
        let (tx, rx) = oneshot::channel();
        self.inner.activation_waiters.insert(request_id.into(), tx);
        rx
    }

    /// Completes a pending activation request when a matching waiter exists.
    pub fn complete_activation(&self, response: DesktopAppActivationResponse) -> bool {
        let key = response.request_id().to_owned();
        if let Some((_, sender)) = self.inner.activation_waiters.remove(&key) {
            return sender.send(response).is_ok();
        }
        false
    }

    /// Updates WebView web-link readiness; returns any queued URLs to flush.
    pub fn set_web_links_ready(&self, ready: bool) -> Vec<String> {
        *self.inner.web_links_ready.lock() = ready;
        if !ready {
            return Vec::new();
        }
        let mut queue = self.inner.pending_web_links.lock();
        queue.drain(..).collect()
    }

    /// Queues a web link if the WebView is not yet ready, or returns `Some(url)` for immediate emit.
    pub fn enqueue_web_link(&self, url: String) -> Option<String> {
        if *self.inner.web_links_ready.lock() {
            return Some(url);
        }
        let mut queue = self.inner.pending_web_links.lock();
        if queue.len() >= MAX_PENDING_QUEUE_LEN {
            queue.pop_front();
        }
        queue.push_back(url);
        None
    }
}

/// Validated provider OAuth authorization request targeting a loopback redirect URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProviderAuthRequest {
    pub authorization_url: String,
    pub redirect_uri: String,
    pub redirect_path: String,
    pub bind_port: u16,
    pub state: String,
}

/// Parses and validates an OAuth authorization URL whose `redirect_uri` targets loopback.
pub fn parse_provider_auth_request(raw: &str) -> DesktopResult<ParsedProviderAuthRequest> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_EXTERNAL_URL_BYTES {
        return Err(DesktopError::InvalidInput(
            "invalid provider authorization URL length".to_owned(),
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(DesktopError::Forbidden(
            "provider authorization URL must not contain control characters".to_owned(),
        ));
    }

    let url = Url::parse(trimmed).map_err(|error| {
        DesktopError::InvalidInput(format!("invalid provider authorization URL: {error}"))
    })?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(DesktopError::Forbidden(
            "provider authorization URL must use http(s) with a valid host".to_owned(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(DesktopError::InvalidInput(
            "provider authorization URL must not include userinfo".to_owned(),
        ));
    }

    let state = single_query_param(&url, "state")?;
    if state.len() > 256
        || !state
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(DesktopError::InvalidInput(
            "provider authorization URL carries an invalid `state` parameter".to_owned(),
        ));
    }

    let redirect_uri = single_query_param(&url, "redirect_uri")?;
    let redirect = Url::parse(&redirect_uri).map_err(|error| {
        DesktopError::InvalidInput(format!("invalid `redirect_uri` parameter: {error}"))
    })?;
    if redirect.scheme() != "http"
        || !matches!(redirect.host_str(), Some("127.0.0.1" | "localhost"))
        || !redirect.username().is_empty()
        || redirect.password().is_some()
        || redirect.fragment().is_some()
    {
        return Err(DesktopError::Forbidden(
            "provider OAuth callback `redirect_uri` must target loopback http://127.0.0.1 or http://localhost"
                .to_owned(),
        ));
    }

    let bind_port = redirect.port().unwrap_or(0);
    let redirect_path = redirect.path().to_owned();

    Ok(ParsedProviderAuthRequest {
        authorization_url: url.to_string(),
        redirect_uri,
        redirect_path,
        bind_port,
        state,
    })
}

fn single_query_param(url: &Url, name: &str) -> DesktopResult<String> {
    let mut found: Option<String> = None;
    for (key, value) in url.query_pairs() {
        if key == name {
            if found.is_some() || value.trim().is_empty() {
                return Err(DesktopError::InvalidInput(format!(
                    "expected a single non-empty `{name}` query parameter"
                )));
            }
            found = Some(value.into_owned());
        }
    }
    found.ok_or_else(|| {
        DesktopError::InvalidInput(format!("missing required `{name}` query parameter"))
    })
}

/// Registry of active loopback OAuth callback listeners with cancellation tokens.
#[derive(Clone, Default)]
pub struct ProviderAuthCallbackRegistry {
    active: Arc<DashMap<String, watch::Sender<bool>>>,
}

impl ProviderAuthCallbackRegistry {
    /// Creates an empty callback listener registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Binds a loopback listener for `request` (using `127.0.0.1:0` when `request.bind_port == 0`).
    pub async fn start_listener(
        &self,
        request: ParsedProviderAuthRequest,
    ) -> DesktopResult<PendingAuthCallback> {
        self.start_listener_on_port(request, None).await
    }

    /// Binds an ephemeral `127.0.0.1:0` loopback listener for `request` (ideal for tests and dynamic ports).
    pub async fn start_ephemeral_listener(
        &self,
        request: ParsedProviderAuthRequest,
    ) -> DesktopResult<PendingAuthCallback> {
        self.start_listener_on_port(request, Some(0)).await
    }

    async fn start_listener_on_port(
        &self,
        request: ParsedProviderAuthRequest,
        override_port: Option<u16>,
    ) -> DesktopResult<PendingAuthCallback> {
        let (cancel_tx, cancel_rx) = watch::channel(false);
        if self.active.contains_key(&request.state) {
            return Err(DesktopError::InvalidInput(
                "this provider sign-in is already active on this computer".to_owned(),
            ));
        }

        let port = override_port.unwrap_or(request.bind_port);
        let listener = TcpListener::bind(("127.0.0.1", port))
            .await
            .map_err(|error| {
                DesktopError::Unavailable(format!(
                    "could not bind loopback OAuth callback listener on 127.0.0.1:{port}: {error}"
                ))
            })?;
        let local_addr = listener.local_addr()?;

        self.active.insert(request.state.clone(), cancel_tx);

        Ok(PendingAuthCallback {
            listener,
            local_addr,
            cancel_rx,
            request,
            registry: self.clone(),
        })
    }

    /// Cancels an active loopback listener identified by `authorization_url`.
    pub fn cancel_by_authorization_url(&self, authorization_url: &str) -> DesktopResult<bool> {
        let parsed = parse_provider_auth_request(authorization_url)?;
        Ok(self.cancel_by_state(&parsed.state))
    }

    /// Cancels an active loopback listener identified by OAuth `state`.
    pub fn cancel_by_state(&self, state: &str) -> bool {
        if let Some((_, sender)) = self.active.remove(state) {
            let _ = sender.send(true);
            return true;
        }
        false
    }

    /// Number of currently active callback listeners.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.active.len()
    }
}

/// Active loopback OAuth callback listener bound to `127.0.0.1`.
pub struct PendingAuthCallback {
    listener: TcpListener,
    local_addr: SocketAddr,
    cancel_rx: watch::Receiver<bool>,
    request: ParsedProviderAuthRequest,
    registry: ProviderAuthCallbackRegistry,
}

impl PendingAuthCallback {
    /// Bound loopback socket address (including the resolved ephemeral port).
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Waits until a matching callback HTTP `GET` arrives, cancellation fires, or `timeout` elapses.
    pub async fn wait_for_callback(mut self, timeout: Duration) -> DesktopResult<String> {
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);

        loop {
            if *self.cancel_rx.borrow() {
                return Err(DesktopError::Unavailable(
                    "provider sign-in was cancelled".to_owned(),
                ));
            }

            tokio::select! {
                _ = &mut deadline => {
                    return Err(DesktopError::Unavailable(
                        "provider sign-in timed out waiting for callback".to_owned(),
                    ));
                }
                changed = self.cancel_rx.changed() => {
                    if changed.is_err() || *self.cancel_rx.borrow() {
                        return Err(DesktopError::Unavailable(
                            "provider sign-in was cancelled".to_owned(),
                        ));
                    }
                }
                accepted = self.listener.accept() => {
                    let (mut stream, _) = accepted?;
                    if let Some(callback_url) = handle_callback_connection(
                        &mut stream,
                        self.local_addr,
                        &self.request.redirect_path,
                        &self.request.state,
                    ).await {
                        return Ok(callback_url);
                    }
                }
            }
        }
    }
}

impl Drop for PendingAuthCallback {
    fn drop(&mut self) {
        self.registry.active.remove(&self.request.state);
    }
}

async fn handle_callback_connection(
    stream: &mut tokio::net::TcpStream,
    local_addr: SocketAddr,
    expected_path: &str,
    expected_state: &str,
) -> Option<String> {
    let mut buffer = vec![0_u8; MAX_CALLBACK_REQUEST_BYTES];
    let read_result = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer)).await;
    let Ok(Ok(bytes_read)) = read_result else {
        return None;
    };
    if bytes_read == 0 {
        return None;
    }

    let request_text = String::from_utf8_lossy(&buffer[..bytes_read]);
    let request_line = request_text.lines().next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");

    if method != "GET" || !target.starts_with('/') {
        let _ = write_http_response(
            stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            "This response does not belong to the active sign-in.",
        )
        .await;
        return None;
    }

    let candidate_url = format!("http://{local_addr}{target}");
    match validate_callback_url(&candidate_url, expected_path, expected_state) {
        Ok(valid_url) => {
            let _ = write_http_response(
                stream,
                "200 OK",
                "text/html; charset=utf-8",
                CALLBACK_SUCCESS_HTML,
            )
            .await;
            Some(valid_url)
        }
        Err(_) => {
            let _ = write_http_response(
                stream,
                "400 Bad Request",
                "text/plain; charset=utf-8",
                "This response does not belong to the active sign-in.",
            )
            .await;
            None
        }
    }
}

fn validate_callback_url(
    candidate: &str,
    expected_path: &str,
    expected_state: &str,
) -> DesktopResult<String> {
    if candidate.len() > MAX_EXTERNAL_URL_BYTES {
        return Err(DesktopError::InvalidInput(
            "callback URL exceeds maximum length".to_owned(),
        ));
    }
    let parsed = Url::parse(candidate)
        .map_err(|error| DesktopError::InvalidInput(format!("invalid callback URL: {error}")))?;
    if parsed.path() != expected_path || parsed.fragment().is_some() {
        return Err(DesktopError::InvalidInput(
            "callback path does not match active sign-in".to_owned(),
        ));
    }

    let mut states = Vec::new();
    let mut codes = Vec::new();
    let mut errors = Vec::new();
    for (key, value) in parsed.query_pairs() {
        match key.as_ref() {
            "state" => states.push(value.into_owned()),
            "code" => codes.push(value.into_owned()),
            "error" => errors.push(value.into_owned()),
            _ => {}
        }
    }

    let state_matches = states.len() == 1 && states[0] == expected_state;
    let has_code = codes.len() == 1 && !codes[0].is_empty() && errors.is_empty();
    let has_error = errors.len() == 1 && !errors[0].is_empty() && codes.is_empty();
    if !state_matches || !(has_code || has_error) {
        return Err(DesktopError::InvalidInput(
            "callback parameters do not match active sign-in".to_owned(),
        ));
    }
    Ok(parsed.to_string())
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n\
         Connection: close\r\n\
         \r\n\
         {body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await
}

/// Remote-capable editors probed via `which::which` (IDs match `EditorId` in `packages/contracts/src/editor.ts`).
pub const REMOTE_EDITOR_CANDIDATES: &[(&str, &[&str])] = &[
    ("cursor", &["cursor"]),
    ("vscode", &["code"]),
    ("vscode-insiders", &["code-insiders"]),
    ("vscodium", &["codium"]),
    ("zed", &["zed", "zeditor"]),
    ("idea", &["idea"]),
    ("aqua", &["aqua"]),
    ("clion", &["clion"]),
    ("datagrip", &["datagrip"]),
    ("dataspell", &["dataspell"]),
    ("goland", &["goland"]),
    ("phpstorm", &["phpstorm"]),
    ("pycharm", &["pycharm"]),
    ("rider", &["rider"]),
    ("rubymine", &["rubymine"]),
    ("rustrover", &["rustrover"]),
    ("webstorm", &["webstorm"]),
];

/// Probes locally installed remote-capable editors using a custom binary lookup predicate.
#[must_use]
pub fn probe_remote_editors_with<F>(mut binary_exists: F) -> Vec<String>
where
    F: FnMut(&str) -> bool,
{
    REMOTE_EDITOR_CANDIDATES
        .iter()
        .filter_map(|(editor_id, commands)| {
            commands
                .iter()
                .any(|cmd| binary_exists(cmd))
                .then(|| (*editor_id).to_owned())
        })
        .collect()
}

/// Probes locally installed remote-capable editors on `PATH` using `which::which` (zero shell exec).
#[must_use]
pub fn probe_installed_remote_editors() -> Vec<String> {
    probe_remote_editors_with(|cmd| which::which(cmd).is_ok())
}

/// Returns the managed [`LifecycleController`], initializing one on demand.
pub fn ensure_managed_lifecycle<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> LifecycleController {
    if let Some(existing) = app.try_state::<LifecycleController>() {
        return existing.inner().clone();
    }
    let created = LifecycleController::new();
    let _ = app.manage(created.clone());
    app.try_state::<LifecycleController>()
        .map_or(created, |managed| managed.inner().clone())
}

/// Marks the WebView ready (or not ready) to receive `desktop:app-activation-request` events.
#[tauri::command]
pub fn desktop_app_activation_set_ready(app: tauri::AppHandle, ready: bool) -> DesktopResult<()> {
    let controller = ensure_managed_lifecycle(&app);
    let pending = controller.set_activation_ready(ready);
    for request in pending {
        let _ = app.emit(events::EVENT_APP_ACTIVATION_REQUEST, &request);
    }
    Ok(())
}

/// Delivers the WebView's completion response for a pending desktop activation request.
#[tauri::command]
pub fn desktop_app_activation_complete(
    app: tauri::AppHandle,
    response: DesktopAppActivationResponse,
) -> DesktopResult<()> {
    let controller = ensure_managed_lifecycle(&app);
    let _ = controller.complete_activation(response);
    Ok(())
}

/// Marks the WebView ready (or not ready) to receive `desktop:web-links-open` events.
#[tauri::command]
pub fn desktop_web_links_set_ready(app: tauri::AppHandle, ready: bool) -> DesktopResult<()> {
    let controller = ensure_managed_lifecycle(&app);
    let pending = controller.set_web_links_ready(ready);
    for url in pending {
        let _ = app.emit(events::EVENT_WEB_LINKS_OPEN, &url);
    }
    Ok(())
}

/// Shows, unminimizes, and focuses the main desktop window cleanly.
#[tauri::command]
pub fn desktop_reveal_window(app: tauri::AppHandle) -> DesktopResult<()> {
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    if window.is_minimized().unwrap_or(false) {
        let _ = window.unminimize();
    }
    window.show()?;
    window.set_focus()?;
    Ok(())
}

/// Updates the stored desktop window theme and applies it to the main native window.
#[tauri::command]
pub fn desktop_set_theme(
    app: tauri::AppHandle,
    state: tauri::State<'_, DesktopState>,
    theme: DesktopTheme,
) -> DesktopResult<()> {
    state.set_window_theme(theme.as_str());
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_theme(theme.to_tauri_theme());
    }
    Ok(())
}

/// Returns whether the main desktop window is currently fullscreen.
#[tauri::command]
pub fn desktop_get_window_fullscreen_state(app: tauri::AppHandle) -> DesktopResult<bool> {
    let Some(window) = app.get_webview_window("main") else {
        return Ok(false);
    };
    Ok(window.is_fullscreen().unwrap_or(false))
}

/// Returns the current main window zoom factor.
#[tauri::command]
pub fn desktop_get_window_zoom_factor(state: tauri::State<'_, DesktopState>) -> DesktopResult<f64> {
    Ok(state.window_zoom_factor())
}

/// Starts a loopback OAuth callback listener, opens the provider sign-in URL in the browser,
/// waits for the callback redirect, and reveals the desktop window upon completion.
#[tauri::command]
pub async fn desktop_receive_provider_auth_callback(
    app: tauri::AppHandle,
    authorization_url: String,
) -> DesktopResult<String> {
    let parsed = parse_provider_auth_request(&authorization_url)?;
    let validated_open_url = validate_external_url(&parsed.authorization_url)?;
    let controller = ensure_managed_lifecycle(&app);
    let pending = controller.auth_callbacks().start_listener(parsed).await?;

    if let Err(error) = app
        .opener()
        .open_url(validated_open_url.as_str(), None::<&str>)
    {
        return Err(DesktopError::Unavailable(format!(
            "could not open sign-in browser: {error}"
        )));
    }

    let callback_url = pending
        .wait_for_callback(DEFAULT_AUTH_CALLBACK_TIMEOUT)
        .await?;

    if let Some(window) = app.get_webview_window("main") {
        if window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        let _ = window.show();
        let _ = window.set_focus();
    }

    Ok(callback_url)
}

/// Cancels an in-flight loopback OAuth callback listener for `authorization_url`.
#[tauri::command]
pub fn desktop_cancel_provider_auth_callback(
    app: tauri::AppHandle,
    authorization_url: String,
) -> DesktopResult<()> {
    let controller = ensure_managed_lifecycle(&app);
    let _ = controller
        .auth_callbacks()
        .cancel_by_authorization_url(&authorization_url)?;
    Ok(())
}

/// Probes locally installed editors supporting remote SSH/URI links via `which::which`.
#[tauri::command]
pub fn desktop_probe_remote_editors() -> DesktopResult<Vec<String>> {
    Ok(probe_installed_remote_editors())
}

/// Opens an external URL in the OS handler after enforcing the `http:`/`https:`/`mailto:` allowlist.
#[tauri::command]
pub fn desktop_open_external(app: tauri::AppHandle, url: String) -> DesktopResult<bool> {
    let validated = validate_external_url(&url)?;
    match app.opener().open_url(validated.as_str(), None::<&str>) {
        Ok(()) => Ok(true),
        Err(error) => {
            tracing::warn!(%error, scheme = validated.scheme(), "failed to open external URL");
            Ok(false)
        }
    }
}
