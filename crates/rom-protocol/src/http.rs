//! `EnvironmentHttpApi` error envelopes and the platform primitives they sit beside.
//!
//! Each error is a `_tag`ged envelope whose `code` repeats the HTTP status class,
//! as `Schema.TaggedError` serializes it in `packages/contracts/src/environmentHttp.ts`.
//! Decoding tolerates unknown *reason* strings from a newer server only where the
//! reason is open-ended; every enum here is closed, so a mismatch is an error.

use std::collections::BTreeMap;
use std::fmt;

use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use serde_json::Value;

use crate::scopes::AuthEnvironmentScope;

/// The `_tag` of [`EnvironmentRequestInvalidError`].
pub const ENVIRONMENT_REQUEST_INVALID_TAG: &str = "EnvironmentRequestInvalidError";
/// The `_tag` of [`EnvironmentAuthInvalidError`].
pub const ENVIRONMENT_AUTH_INVALID_TAG: &str = "EnvironmentAuthInvalidError";
/// The `_tag` of [`EnvironmentScopeRequiredError`].
pub const ENVIRONMENT_SCOPE_REQUIRED_TAG: &str = "EnvironmentScopeRequiredError";
/// The `_tag` of [`EnvironmentOperationForbiddenError`].
pub const ENVIRONMENT_OPERATION_FORBIDDEN_TAG: &str = "EnvironmentOperationForbiddenError";
/// The `_tag` of [`EnvironmentInternalError`].
pub const ENVIRONMENT_INTERNAL_TAG: &str = "EnvironmentInternalError";

/// The `code` every envelope of this family carries, one per HTTP status class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentHttpErrorCode {
    /// 400: the request did not make sense.
    InvalidRequest,
    /// 401: the credentials did not make sense.
    AuthInvalid,
    /// 403: the credentials did not reach far enough.
    InsufficientScope,
    /// 403: the operation is refused outright.
    OperationForbidden,
    /// 500: the environment failed.
    InternalError,
}

impl EnvironmentHttpErrorCode {
    /// The code as it appears on the wire.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::AuthInvalid => "auth_invalid",
            Self::InsufficientScope => "insufficient_scope",
            Self::OperationForbidden => "operation_forbidden",
            Self::InternalError => "internal_error",
        }
    }

    /// The HTTP status this code answers with.
    pub const fn status(self) -> u16 {
        match self {
            Self::InvalidRequest => 400,
            Self::AuthInvalid => 401,
            Self::InsufficientScope | Self::OperationForbidden => 403,
            Self::InternalError => 500,
        }
    }
}

impl fmt::Display for EnvironmentHttpErrorCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A repeated-value macro for the closed reason enums below.
macro_rules! wire_enum {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$variant_meta:meta])* $variant:ident => $wire:literal ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum $name {
            $( $(#[$variant_meta])* #[serde(rename = $wire)] $variant, )*
        }

        impl $name {
            /// Every reason, in wire order.
            pub const ALL: &'static [Self] = &[ $( Self::$variant ),* ];

            /// The reason as it appears on the wire.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $( Self::$variant => $wire, )*
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

wire_enum! {
    /// Why a request was rejected with a 400.
    EnvironmentRequestInvalidReason {
        /// A scope string the caller named is not one this server knows.
        InvalidScope => "invalid_scope",
        /// The scope is known but the caller's grant does not cover it.
        ScopeNotGranted => "scope_not_granted",
        /// A command, or its arguments, made no sense.
        InvalidCommand => "invalid_command",
        /// A history cursor no longer addresses anything.
        InvalidHistoryCursor => "invalid_history_cursor",
        /// The transcript would not fit the transfer budget.
        ThreadTranscriptTooLarge => "thread_transcript_too_large",
        /// The uploaded audio was not decodable.
        InvalidAudio => "invalid_audio",
        /// Speech recognition is unavailable on this host.
        SpeechUnavailable => "speech_unavailable",
        /// Speech recognition is busy with another request.
        SpeechBusy => "speech_busy",
    }
}

wire_enum! {
    /// Why credentials were rejected with a 401.
    EnvironmentAuthInvalidReason {
        /// No credential was presented at all.
        MissingCredential => "missing_credential",
        /// A credential was presented and did not verify.
        InvalidCredential => "invalid_credential",
    }
}

wire_enum! {
    /// Why a DPoP proof was rejected.
    DpopFailureReason {
        /// The proof's `iat` is outside the accepted window.
        TimeWindow => "time_window",
        /// The proof was not signed by the key the token binds.
        KeyMismatch => "key_mismatch",
        /// The proof's `htm` or `htu` names another request.
        RequestMismatch => "request_mismatch",
        /// The proof's `ath` does not hash this access token.
        TokenMismatch => "token_mismatch",
        /// This `jti` was already spent.
        Replay => "replay",
        /// The proof was not a usable JWT.
        InvalidProof => "invalid_proof",
    }
}

wire_enum! {
    /// Why an operation was refused with a 403.
    EnvironmentOperationForbiddenReason {
        /// A session may not end itself.
        CurrentSessionRevokeNotAllowed => "current_session_revoke_not_allowed",
    }
}

wire_enum! {
    /// Why the environment failed with a 500.
    EnvironmentInternalErrorReason {
        /// The bootstrap descriptor did not validate.
        BootstrapValidationFailed => "bootstrap_validation_failed",
        /// The browser session could not be issued.
        BrowserSessionIssuanceFailed => "browser_session_issuance_failed",
        /// The browser session cookie could not be set.
        BrowserSessionCookieFailed => "browser_session_cookie_failed",
        /// The access token could not be issued.
        AccessTokenIssuanceFailed => "access_token_issuance_failed",
        /// The single-use WebSocket ticket could not be issued.
        WebsocketTicketIssuanceFailed => "websocket_ticket_issuance_failed",
        /// The pairing credential could not be issued.
        PairingCredentialIssuanceFailed => "pairing_credential_issuance_failed",
        /// Pairing links could not be loaded.
        PairingLinksLoadFailed => "pairing_links_load_failed",
        /// A pairing link could not be revoked.
        PairingLinkRevokeFailed => "pairing_link_revoke_failed",
        /// Client sessions could not be loaded.
        ClientSessionsLoadFailed => "client_sessions_load_failed",
        /// A client session could not be revoked.
        ClientSessionRevokeFailed => "client_session_revoke_failed",
        /// A T3 Connect device could not be approved.
        ConnectDeviceApproveFailed => "connect_device_approve_failed",
        /// A T3 Connect device could not be revoked.
        ConnectDeviceRevokeFailed => "connect_device_revoke_failed",
        /// The project snapshot could not be built.
        ProjectSnapshotFailed => "project_snapshot_failed",
        /// A project mutation failed.
        ProjectMutationFailed => "project_mutation_failed",
        /// The orchestration snapshot could not be built.
        OrchestrationSnapshotFailed => "orchestration_snapshot_failed",
        /// A thread snapshot could not be built.
        OrchestrationThreadSnapshotFailed => "orchestration_thread_snapshot_failed",
        /// A bounded thread snapshot could not be built.
        OrchestrationThreadBoundedSnapshotFailed => "orchestration_thread_bounded_snapshot_failed",
        /// A thread history page could not be built.
        OrchestrationThreadHistoryFailed => "orchestration_thread_history_failed",
        /// Something else failed.
        InternalError => "internal_error",
    }
}

/// 400: the environment rejected the request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentRequestInvalidError {
    /// Always [`EnvironmentHttpErrorCode::InvalidRequest`].
    pub code: EnvironmentHttpErrorCode,
    /// What was wrong with the request.
    pub reason: EnvironmentRequestInvalidReason,
    /// The local trace that recorded the rejection.
    pub trace_id: String,
}

impl EnvironmentRequestInvalidError {
    /// The `_tag` this envelope serializes with.
    pub const TAG: &'static str = ENVIRONMENT_REQUEST_INVALID_TAG;

    /// Builds the envelope for `reason`, recorded under `trace_id`.
    pub fn new(reason: EnvironmentRequestInvalidReason, trace_id: impl Into<String>) -> Self {
        Self {
            code: EnvironmentHttpErrorCode::InvalidRequest,
            reason,
            trace_id: trace_id.into(),
        }
    }

    /// The `_tag` this envelope serializes with.
    pub fn tag(&self) -> &'static str {
        Self::TAG
    }

    /// The HTTP status this envelope answers with.
    pub fn status(&self) -> u16 {
        self.code.status()
    }

    /// The sentence Effect derives for this envelope.
    pub fn message(&self) -> String {
        format!("The environment rejected the request ({}).", self.reason)
    }
}

impl Serialize for EnvironmentRequestInvalidError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(4))?;
        map.serialize_entry("_tag", Self::TAG)?;
        map.serialize_entry("code", &self.code)?;
        map.serialize_entry("reason", &self.reason)?;
        map.serialize_entry("traceId", &self.trace_id)?;
        map.end()
    }
}

/// 401: the environment rejected the client's credentials.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentAuthInvalidError {
    /// Always [`EnvironmentHttpErrorCode::AuthInvalid`].
    pub code: EnvironmentHttpErrorCode,
    /// What was wrong with the credentials.
    pub reason: EnvironmentAuthInvalidReason,
    /// Why a DPoP proof was refused, when one was presented.
    #[serde(default)]
    pub dpop_failure_reason: Option<DpopFailureReason>,
    /// The local trace that recorded the rejection.
    pub trace_id: String,
}

impl EnvironmentAuthInvalidError {
    /// The `_tag` this envelope serializes with.
    pub const TAG: &'static str = ENVIRONMENT_AUTH_INVALID_TAG;

    /// Builds the envelope for `reason`, recorded under `trace_id`.
    pub fn new(reason: EnvironmentAuthInvalidReason, trace_id: impl Into<String>) -> Self {
        Self {
            code: EnvironmentHttpErrorCode::AuthInvalid,
            reason,
            dpop_failure_reason: None,
            trace_id: trace_id.into(),
        }
    }

    /// Records why a DPoP proof was refused.
    pub fn with_dpop_failure(mut self, reason: DpopFailureReason) -> Self {
        self.dpop_failure_reason = Some(reason);
        self
    }

    /// The `_tag` this envelope serializes with.
    pub fn tag(&self) -> &'static str {
        Self::TAG
    }

    /// The HTTP status this envelope answers with.
    pub fn status(&self) -> u16 {
        self.code.status()
    }

    /// The sentence Effect derives for this envelope.
    pub fn message(&self) -> String {
        format!(
            "The environment rejected this client's credentials ({}).",
            self.reason
        )
    }
}

impl Serialize for EnvironmentAuthInvalidError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let entries = if self.dpop_failure_reason.is_some() {
            5
        } else {
            4
        };
        let mut map = serializer.serialize_map(Some(entries))?;
        map.serialize_entry("_tag", Self::TAG)?;
        map.serialize_entry("code", &self.code)?;
        map.serialize_entry("reason", &self.reason)?;
        if let Some(reason) = &self.dpop_failure_reason {
            map.serialize_entry("dpopFailureReason", reason)?;
        }
        map.serialize_entry("traceId", &self.trace_id)?;
        map.end()
    }
}

/// 403: the caller holds a credential without the scope this request needs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentScopeRequiredError {
    /// Always [`EnvironmentHttpErrorCode::InsufficientScope`].
    pub code: EnvironmentHttpErrorCode,
    /// The scope that would have allowed the request.
    pub required_scope: AuthEnvironmentScope,
    /// A user-facing name for `required_scope`, when one is clearer.
    #[serde(default)]
    pub required_permission: Option<String>,
    /// The local trace that recorded the rejection.
    pub trace_id: String,
}

impl EnvironmentScopeRequiredError {
    /// The `_tag` this envelope serializes with.
    pub const TAG: &'static str = ENVIRONMENT_SCOPE_REQUIRED_TAG;

    /// Builds the envelope for `required_scope`, recorded under `trace_id`.
    pub fn new(required_scope: AuthEnvironmentScope, trace_id: impl Into<String>) -> Self {
        Self {
            code: EnvironmentHttpErrorCode::InsufficientScope,
            required_scope,
            required_permission: None,
            trace_id: trace_id.into(),
        }
    }

    /// Names the capability the scope stands for, in the user's words.
    pub fn with_required_permission(mut self, permission: impl Into<String>) -> Self {
        self.required_permission = Some(permission.into());
        self
    }

    /// The `_tag` this envelope serializes with.
    pub fn tag(&self) -> &'static str {
        Self::TAG
    }

    /// The HTTP status this envelope answers with.
    pub fn status(&self) -> u16 {
        self.code.status()
    }

    /// The sentence Effect derives for this envelope.
    pub fn message(&self) -> String {
        let scope = self
            .required_permission
            .as_deref()
            .unwrap_or_else(|| self.required_scope.as_str());
        format!("This request needs the {scope} scope, which this client does not have.")
    }
}

impl Serialize for EnvironmentScopeRequiredError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let entries = if self.required_permission.is_some() {
            5
        } else {
            4
        };
        let mut map = serializer.serialize_map(Some(entries))?;
        map.serialize_entry("_tag", Self::TAG)?;
        map.serialize_entry("code", &self.code)?;
        map.serialize_entry("requiredScope", &self.required_scope)?;
        if let Some(permission) = &self.required_permission {
            map.serialize_entry("requiredPermission", permission)?;
        }
        map.serialize_entry("traceId", &self.trace_id)?;
        map.end()
    }
}

/// 403: the environment refuses this operation whoever asks.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentOperationForbiddenError {
    /// Always [`EnvironmentHttpErrorCode::OperationForbidden`].
    pub code: EnvironmentHttpErrorCode,
    /// Why the operation is refused.
    pub reason: EnvironmentOperationForbiddenReason,
    /// The local trace that recorded the refusal.
    pub trace_id: String,
}

impl EnvironmentOperationForbiddenError {
    /// The `_tag` this envelope serializes with.
    pub const TAG: &'static str = ENVIRONMENT_OPERATION_FORBIDDEN_TAG;

    /// Builds the envelope for `reason`, recorded under `trace_id`.
    pub fn new(reason: EnvironmentOperationForbiddenReason, trace_id: impl Into<String>) -> Self {
        Self {
            code: EnvironmentHttpErrorCode::OperationForbidden,
            reason,
            trace_id: trace_id.into(),
        }
    }

    /// The `_tag` this envelope serializes with.
    pub fn tag(&self) -> &'static str {
        Self::TAG
    }

    /// The HTTP status this envelope answers with.
    pub fn status(&self) -> u16 {
        self.code.status()
    }

    /// The sentence Effect derives for this envelope.
    pub fn message(&self) -> String {
        format!("The environment refused this operation ({}).", self.reason)
    }
}

impl Serialize for EnvironmentOperationForbiddenError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(4))?;
        map.serialize_entry("_tag", Self::TAG)?;
        map.serialize_entry("code", &self.code)?;
        map.serialize_entry("reason", &self.reason)?;
        map.serialize_entry("traceId", &self.trace_id)?;
        map.end()
    }
}

/// 500: the environment failed to answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentInternalError {
    /// Always [`EnvironmentHttpErrorCode::InternalError`].
    pub code: EnvironmentHttpErrorCode,
    /// What failed.
    pub reason: EnvironmentInternalErrorReason,
    /// A reason safe to show the user, when the failure has one.
    #[serde(default)]
    pub detail: Option<String>,
    /// The local trace that recorded the failure.
    pub trace_id: String,
}

impl EnvironmentInternalError {
    /// The `_tag` this envelope serializes with.
    pub const TAG: &'static str = ENVIRONMENT_INTERNAL_TAG;

    /// Builds the envelope for `reason`, recorded under `trace_id`.
    pub fn new(reason: EnvironmentInternalErrorReason, trace_id: impl Into<String>) -> Self {
        Self {
            code: EnvironmentHttpErrorCode::InternalError,
            reason,
            detail: None,
            trace_id: trace_id.into(),
        }
    }

    /// Records a reason that is safe to show the user.
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// The `_tag` this envelope serializes with.
    pub fn tag(&self) -> &'static str {
        Self::TAG
    }

    /// The HTTP status this envelope answers with.
    pub fn status(&self) -> u16 {
        self.code.status()
    }

    /// The sentence Effect derives for this envelope.
    pub fn message(&self) -> String {
        format!(
            "The environment failed to answer this request ({}).",
            self.reason
        )
    }
}

impl Serialize for EnvironmentInternalError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let entries = if self.detail.is_some() { 5 } else { 4 };
        let mut map = serializer.serialize_map(Some(entries))?;
        map.serialize_entry("_tag", Self::TAG)?;
        map.serialize_entry("code", &self.code)?;
        map.serialize_entry("reason", &self.reason)?;
        if let Some(detail) = &self.detail {
            map.serialize_entry("detail", detail)?;
        }
        map.serialize_entry("traceId", &self.trace_id)?;
        map.end()
    }
}

/// The platform an environment runs on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionEnvironmentPlatform {
    /// The operating system family.
    pub os: ExecutionEnvironmentPlatformOs,
    /// The CPU architecture.
    pub arch: ExecutionEnvironmentPlatformArch,
    /// What kind of machine this is, when the server says.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "drop_unreadable"
    )]
    pub machine: Option<EnvironmentMachineKind>,
}

wire_enum! {
    /// The operating system family an environment reports.
    ExecutionEnvironmentPlatformOs {
        /// macOS.
        Darwin => "darwin",
        /// Linux.
        Linux => "linux",
        /// Windows.
        Windows => "windows",
        /// A host that would not say.
        Unknown => "unknown",
    }
}

wire_enum! {
    /// The CPU architecture an environment reports.
    ExecutionEnvironmentPlatformArch {
        /// 64-bit ARM.
        Arm64 => "arm64",
        /// x86-64.
        X64 => "x64",
        /// Anything else.
        Other => "other",
    }
}

wire_enum! {
    /// The kind of machine an environment runs on.
    EnvironmentMachineKind {
        /// A server.
        Server => "server",
        /// A cloud machine.
        Cloud => "cloud",
        /// A Linux desktop or box.
        Linux => "linux",
        /// A desktop machine.
        Desktop => "desktop",
        /// A laptop.
        Laptop => "laptop",
        /// A Mac mini.
        MacMini => "mac-mini",
        /// A Mac Studio.
        MacStudio => "mac-studio",
    }
}

/// Where a server install lives, so a manual update writes to the right prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInstallation {
    /// How the server was installed.
    pub kind: ServerInstallationKind,
    /// The npm prefix, for [`ServerInstallationKind::NpmGlobal`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// The launcher script, for [`ServerInstallationKind::T3Launcher`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<String>,
    /// The runtime directory the launcher points into.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_dir: Option<String>,
}

wire_enum! {
    /// How a server install was laid down.
    ServerInstallationKind {
        /// Run through `npx`.
        Npx => "npx",
        /// Run through `pnpm dlx`.
        PnpmDlx => "pnpm-dlx",
        /// Run through `bunx`.
        Bunx => "bunx",
        /// Installed into a global npm prefix.
        NpmGlobal => "npm-global",
        /// Launched from a downloaded runtime.
        T3Launcher => "t3-launcher",
    }
}

wire_enum! {
    /// How this server can update itself.
    ServerSelfUpdateCapability {
        /// It restarts its own boot service.
        BootService => "boot-service",
        /// It respawns itself.
        Respawn => "respawn",
        /// The desktop app updates it.
        DesktopManaged => "desktop-managed",
    }
}

/// What an environment says it can do.
///
/// A capability is absent when the server predates it, and `Some(false)` when the
/// server has the feature but it is switched off here. Unknown keys from a newer
/// server are kept in [`Self::extra`] so a decode/re-encode round trip is lossless.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionEnvironmentCapabilities {
    /// Whether projects report a repository identity; absent decodes as `false`.
    #[serde(default)]
    pub repository_identity: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_probe: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token_renewal: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_uploads: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_attachments: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_requests: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request_checks: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issues: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_chats: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vcs_branch_status: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_message_context: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_worktree_bootstrap: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_settlement: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_auto_settlement: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_cleanup: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_cleanup_run: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database_storage: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otlp_endpoint_check: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_source_check: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_worktree_cleanup: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_worktree_cleanup: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktrees_directory: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_worktree_checkout: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_auto_settlement_scope: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_restart_continuation: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_settings_overrides: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_provider_instance_overrides: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_snooze: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_force_stop: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_pressure: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_themes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_limit_sources: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_workspace_snapshots_on_demand: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_catalog_refresh: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_price_overrides: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_model_aliases: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_pinning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_pin_reorder: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_active_reorder: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_auto_settle_opt_out: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_project_from_scratch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_title_regeneration: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_visited_tracking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_pull_request_linking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_resolved_command_context: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_stop: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_server_stop: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_tunnel_setting: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_pull_requests: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_pull_request_watch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request_stack_actions: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm_release_lookup: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_self_update_progress: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_update_staging: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_update_thread_continuation: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_activity_publishing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_clone_tracking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_organization: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_workspace_moves: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_file_listing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_file_search: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_icon: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_app_update: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_app_channel_switch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_output_streaming: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_browser: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_links: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_mode_limit_header: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_fence: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_thread_stream: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_client_pairing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_pairing_for_link: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_import: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_approval_codes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_link_pairing_codes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_hosted_approval: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triage: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one_time_schedules: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_context: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_task_thread_modes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_transcription: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_voice_transcription: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_thread_families: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_older_settled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_preview_theme: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_thread_refreshes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_feedback: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_linked_threads: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_tracker_accounts: Option<bool>,
    /// Upload limits for chat attachments, when the server accepts them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_attachments: Option<FileAttachmentCapability>,
    /// How this server can update itself, when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_self_update: Option<ServerSelfUpdateCapability>,
    /// Where this server is installed, when it says.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "drop_unreadable"
    )]
    pub server_installation: Option<ServerInstallation>,
    /// Capabilities this build does not know, kept for a lossless round trip.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Upload limits for chat attachments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileAttachmentCapability {
    /// The largest single upload accepted, in bytes.
    pub max_upload_bytes: u64,
}

/// Decodes `T`, reporting an unreadable value as absent rather than as an error.
///
/// Mirrors `ForwardCompatibleOptional`: a newer server's shape drops the key here
/// instead of failing the whole descriptor parse.
fn drop_unreadable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    Ok(raw.and_then(|value| serde_json::from_value(value).ok()))
}
