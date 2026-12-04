//! Auth scopes and the client guard table.
//!
//! Mirrors `packages/contracts/src/auth.ts` and `clientRpcPermissions.ts`. The
//! table is a client's incremental enforcement only: the server authorizes every
//! request with the same scopes, so a stale or hostile client cannot widen its
//! own reach by skipping this check.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::ProtocolError;

/// The RPC method tags the guard table names, so call sites do not spell them.
pub mod methods {
    /// Prepares a thread for a pull request, optionally in a new worktree.
    pub const GIT_PREPARE_PULL_REQUEST_THREAD: &str = "git.preparePullRequestThread";
    /// Runs a stacked git action, optionally opening a pull request.
    pub const GIT_RUN_STACKED_ACTION: &str = "git.runStackedAction";
    /// Links another environment, handing out the access it asks for.
    pub const PEER_LINKS_PAIR_LINK: &str = "peerLinks.pairLink";
    /// Creates a guest share.
    pub const GUEST_SHARE_CREATE: &str = "guestShare.create";
    /// Resolves a caller-named secret reference and applies it to providers.
    pub const SERVER_CHECK_SECRET_SOURCE: &str = "server.checkSecretSource";
}

/// What a credential may do on one environment.
///
/// The wire strings are the `Authorization` scope names, so they never change
/// without a protocol bump.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AuthEnvironmentScope {
    /// Reads threads, projects and settings.
    #[serde(rename = "orchestration:read")]
    OrchestrationRead,
    /// Starts turns, stops them, and moves threads.
    #[serde(rename = "orchestration:operate")]
    OrchestrationOperate,
    /// Writes settings, including credentials saved in them.
    #[serde(rename = "settings:write")]
    SettingsWrite,
    /// Manages providers and their credentials.
    #[serde(rename = "providers:manage")]
    ProvidersManage,
    /// Restarts and maintains the environment itself.
    #[serde(rename = "environment:maintain")]
    EnvironmentMaintain,
    /// Drives the embedded preview browser.
    #[serde(rename = "preview:operate")]
    PreviewOperate,
    /// Reads local diagnostics.
    #[serde(rename = "diagnostics:read")]
    DiagnosticsRead,
    /// Reads terminal output.
    #[serde(rename = "terminal:read")]
    TerminalRead,
    /// Opens terminals and signals their processes.
    #[serde(rename = "terminal:operate")]
    TerminalOperate,
    /// Reads files under a project.
    #[serde(rename = "filesystem:read")]
    FilesystemRead,
    /// Writes files under a project.
    #[serde(rename = "filesystem:write")]
    FilesystemWrite,
    /// Retained for decoding existing credentials; grants no current RPC access.
    #[serde(rename = "review:write")]
    ReviewWrite,
    /// Clones, commits, pushes and opens pull requests.
    #[serde(rename = "source-control:write")]
    SourceControlWrite,
    /// Reads client sessions, pairing links and access grants.
    #[serde(rename = "access:read")]
    AccessRead,
    /// Mints client sessions, pairing links and access grants.
    #[serde(rename = "access:write")]
    AccessWrite,
    /// Reads relay configuration.
    #[serde(rename = "relay:read")]
    RelayRead,
    /// Writes relay configuration.
    #[serde(rename = "relay:write")]
    RelayWrite,
    /// Connects and disconnects this environment's relay.
    #[serde(rename = "relay:configure")]
    RelayConfigure,
}

impl AuthEnvironmentScope {
    /// Every scope, in the order `auth.ts` declares them.
    pub const ALL: [Self; 18] = [
        Self::OrchestrationRead,
        Self::OrchestrationOperate,
        Self::SettingsWrite,
        Self::ProvidersManage,
        Self::EnvironmentMaintain,
        Self::PreviewOperate,
        Self::DiagnosticsRead,
        Self::TerminalRead,
        Self::TerminalOperate,
        Self::FilesystemRead,
        Self::FilesystemWrite,
        Self::ReviewWrite,
        Self::SourceControlWrite,
        Self::AccessRead,
        Self::AccessWrite,
        Self::RelayRead,
        Self::RelayWrite,
        Self::RelayConfigure,
    ];

    /// Every scope a grant may carry, which excludes [`Self::ReviewWrite`].
    pub const GRANTABLE: [Self; 17] = [
        Self::OrchestrationRead,
        Self::OrchestrationOperate,
        Self::SettingsWrite,
        Self::ProvidersManage,
        Self::EnvironmentMaintain,
        Self::PreviewOperate,
        Self::DiagnosticsRead,
        Self::TerminalRead,
        Self::TerminalOperate,
        Self::FilesystemRead,
        Self::FilesystemWrite,
        Self::SourceControlWrite,
        Self::AccessRead,
        Self::AccessWrite,
        Self::RelayRead,
        Self::RelayWrite,
        Self::RelayConfigure,
    ];

    /// The scope as it appears in `Authorization` headers, tokens and errors.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OrchestrationRead => "orchestration:read",
            Self::OrchestrationOperate => "orchestration:operate",
            Self::SettingsWrite => "settings:write",
            Self::ProvidersManage => "providers:manage",
            Self::EnvironmentMaintain => "environment:maintain",
            Self::PreviewOperate => "preview:operate",
            Self::DiagnosticsRead => "diagnostics:read",
            Self::TerminalRead => "terminal:read",
            Self::TerminalOperate => "terminal:operate",
            Self::FilesystemRead => "filesystem:read",
            Self::FilesystemWrite => "filesystem:write",
            Self::ReviewWrite => "review:write",
            Self::SourceControlWrite => "source-control:write",
            Self::AccessRead => "access:read",
            Self::AccessWrite => "access:write",
            Self::RelayRead => "relay:read",
            Self::RelayWrite => "relay:write",
            Self::RelayConfigure => "relay:configure",
        }
    }

    /// Whether a grant may carry this scope.
    pub const fn is_grantable(self) -> bool {
        !matches!(self, Self::ReviewWrite)
    }
}

impl fmt::Display for AuthEnvironmentScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for AuthEnvironmentScope {
    type Err = ProtocolError;

    fn from_str(scope: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|candidate| candidate.as_str() == scope)
            .ok_or_else(|| ProtocolError::UnknownAuthScope {
                scope: scope.to_owned(),
            })
    }
}

/// How much an agent session, or the link that carries one, may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AuthMcpClientAccess {
    /// Read threads without starting work.
    #[serde(rename = "read-only")]
    ReadOnly,
    /// Ask before each action.
    #[serde(rename = "approval-required")]
    ApprovalRequired,
    /// Apply edits without asking, but ask before anything else.
    #[serde(rename = "auto-accept-edits")]
    AutoAcceptEdits,
    /// Accept its own edits without asking.
    #[serde(rename = "auto")]
    Auto,
    /// Act without asking at all.
    #[serde(rename = "full-access")]
    FullAccess,
}

impl AuthMcpClientAccess {
    /// Every access level, widest last.
    pub const ALL: [Self; 5] = [
        Self::ReadOnly,
        Self::ApprovalRequired,
        Self::AutoAcceptEdits,
        Self::Auto,
        Self::FullAccess,
    ];

    /// The level as it appears on the wire.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::ApprovalRequired => "approval-required",
            Self::AutoAcceptEdits => "auto-accept-edits",
            Self::Auto => "auto",
            Self::FullAccess => "full-access",
        }
    }
}

impl fmt::Display for AuthMcpClientAccess {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for AuthMcpClientAccess {
    type Err = ProtocolError;

    fn from_str(access: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|candidate| candidate.as_str() == access)
            .ok_or_else(|| ProtocolError::UnknownAuthScope {
                scope: access.to_owned(),
            })
    }
}

/// The scopes an agent session gets for an access level, and a pairing code must carry.
pub fn mcp_client_scopes(access: AuthMcpClientAccess) -> Vec<AuthEnvironmentScope> {
    match access {
        AuthMcpClientAccess::ReadOnly => vec![AuthEnvironmentScope::OrchestrationRead],
        AuthMcpClientAccess::FullAccess => vec![
            AuthEnvironmentScope::OrchestrationRead,
            AuthEnvironmentScope::OrchestrationOperate,
            AuthEnvironmentScope::SettingsWrite,
            AuthEnvironmentScope::SourceControlWrite,
        ],
        AuthMcpClientAccess::ApprovalRequired
        | AuthMcpClientAccess::AutoAcceptEdits
        | AuthMcpClientAccess::Auto => vec![
            AuthEnvironmentScope::OrchestrationRead,
            AuthEnvironmentScope::OrchestrationOperate,
        ],
    }
}

/// RPC methods a client hides behind a scope, and the scope it requires.
///
/// Sorted by tag so [`client_guarded_scope`] can binary-search it; the guard test
/// asserts both the sort order and that every entry matches `ws-rpc-catalog.json`.
pub const CLIENT_GUARDED_RPC_SCOPES: &[(&str, AuthEnvironmentScope)] = &[
    (
        "agentFeedback.answerRequest",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "git.preparePullRequestThread",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "git.runStackedAction",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    ("guestShare.create", AuthEnvironmentScope::AccessWrite),
    (
        "issueTrackers.bindProject",
        AuthEnvironmentScope::SettingsWrite,
    ),
    ("issueTrackers.connect", AuthEnvironmentScope::SettingsWrite),
    ("issues.comment", AuthEnvironmentScope::SourceControlWrite),
    ("issues.create", AuthEnvironmentScope::SourceControlWrite),
    ("issues.react", AuthEnvironmentScope::SourceControlWrite),
    ("issues.setState", AuthEnvironmentScope::SourceControlWrite),
    ("issues.update", AuthEnvironmentScope::SourceControlWrite),
    (
        "orchestration.forceStopThread",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "orchestration.stopWorkflow",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    ("peerLinks.answerRequest", AuthEnvironmentScope::AccessWrite),
    ("peerLinks.link", AuthEnvironmentScope::AccessWrite),
    ("peerLinks.pairClient", AuthEnvironmentScope::AccessWrite),
    ("peerLinks.pairLink", AuthEnvironmentScope::AccessWrite),
    ("peerLinks.unlink", AuthEnvironmentScope::AccessWrite),
    ("preview.close", AuthEnvironmentScope::PreviewOperate),
    (
        "preview.stopLocalServer",
        AuthEnvironmentScope::TerminalOperate,
    ),
    (
        "projectClone.cancel",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "projectClone.retry",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "projectClone.start",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "projects.createFromThread",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "provider.auth.removeMethod",
        AuthEnvironmentScope::ProvidersManage,
    ),
    (
        "provider.mcpSignIn.complete",
        AuthEnvironmentScope::ProvidersManage,
    ),
    (
        "provider.mcpSignIn.start",
        AuthEnvironmentScope::ProvidersManage,
    ),
    (
        "pullRequests.comment",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "pullRequests.generateReviewGuide",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "pullRequests.replyToThread",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "pullRequests.requestReviewers",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "pullRequests.runAction",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "pullRequests.setFilesViewed",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "pullRequests.setLabels",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "pullRequests.setReaction",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "pullRequests.setThreadResolution",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "pullRequests.submitReview",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "pullRequests.update",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "pullRequests.updateComment",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "scheduledTasks.delete",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "scheduledTasks.rotateWebhookToken",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "scheduledTasks.runNow",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "scheduledTasks.setEnabled",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "scheduledTasks.upsert",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "server.checkOtlpEndpoint",
        AuthEnvironmentScope::SettingsWrite,
    ),
    (
        "server.checkSecretSource",
        AuthEnvironmentScope::SettingsWrite,
    ),
    (
        "server.listTextGeneratorModels",
        AuthEnvironmentScope::SettingsWrite,
    ),
    (
        "server.prepareTriage",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "server.reclaimDatabaseSpace",
        AuthEnvironmentScope::EnvironmentMaintain,
    ),
    (
        "server.refreshProviders",
        AuthEnvironmentScope::OrchestrationRead,
    ),
    (
        "server.runStorageCleanup",
        AuthEnvironmentScope::SettingsWrite,
    ),
    (
        "sourceControl.cloneRepository",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "sourceControl.publishRepository",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "sourceControl.signInCancel",
        AuthEnvironmentScope::SettingsWrite,
    ),
    (
        "sourceControl.signInStart",
        AuthEnvironmentScope::SettingsWrite,
    ),
    (
        "sourceControl.signInWait",
        AuthEnvironmentScope::SettingsWrite,
    ),
    (
        "sourceControl.star",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "threadHandoff.adopt",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "threadHandoff.cancel",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "threadHandoff.start",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "threads.moveWorkspace",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    ("vcs.createRef", AuthEnvironmentScope::SourceControlWrite),
    (
        "vcs.createWorktree",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    ("vcs.init", AuthEnvironmentScope::SourceControlWrite),
    ("vcs.pull", AuthEnvironmentScope::SourceControlWrite),
    (
        "vcs.removeWorktree",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    ("vcs.switchRef", AuthEnvironmentScope::SourceControlWrite),
    (
        "workflows.answer",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "workflows.cancel",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "workflows.deleteDefinition",
        AuthEnvironmentScope::TerminalOperate,
    ),
    (
        "workflows.resume",
        AuthEnvironmentScope::OrchestrationOperate,
    ),
    (
        "workflows.saveDefinition",
        AuthEnvironmentScope::TerminalOperate,
    ),
    (
        "workspace.addTaskFolderRepository",
        AuthEnvironmentScope::SourceControlWrite,
    ),
    (
        "workspace.approveLayoutCommands",
        AuthEnvironmentScope::TerminalOperate,
    ),
];

/// The scope a guarded method requires, or `None` for an unguarded method.
pub fn client_guarded_scope(method: &str) -> Option<AuthEnvironmentScope> {
    CLIENT_GUARDED_RPC_SCOPES
        .binary_search_by(|(tag, _)| (*tag).cmp(method))
        .ok()
        .map(|index| CLIENT_GUARDED_RPC_SCOPES[index].1)
}

/// Whether the guard table names `method` at all.
pub fn is_client_guarded(method: &str) -> bool {
    client_guarded_scope(method).is_some()
}

/// Every scope `method` needs for this `input`, mirroring `clientRpcRequiredScopes`.
///
/// A conditional rule only escalates when the fields it reads are well formed, as
/// Effect's decoders would accept them. A malformed payload keeps the base scope
/// and is rejected by payload validation before any effect runs, so this never
/// authorizes work the caller could not otherwise do.
pub fn client_rpc_required_scopes(
    method: &str,
    input: Option<&Value>,
) -> Vec<AuthEnvironmentScope> {
    let input = input.filter(|value| !value.is_null());

    match method {
        methods::GIT_PREPARE_PULL_REQUEST_THREAD => {
            if let Some(input) = input {
                let in_worktree = input.get("mode").and_then(Value::as_str) == Some("worktree");
                let names_thread = input
                    .get("threadId")
                    .is_some_and(|thread_id| !thread_id.is_null());
                if in_worktree && names_thread {
                    return vec![
                        AuthEnvironmentScope::SourceControlWrite,
                        AuthEnvironmentScope::OrchestrationOperate,
                    ];
                }
            }
        }
        methods::GIT_RUN_STACKED_ACTION => {
            if let Some(input) = input {
                let names_thread = input
                    .get("threadId")
                    .is_some_and(|thread_id| !thread_id.is_null());
                let opens_pull_request = matches!(
                    input.get("action").and_then(Value::as_str),
                    Some("create_pr" | "commit_push_pr")
                );
                if names_thread && opens_pull_request {
                    return vec![
                        AuthEnvironmentScope::SourceControlWrite,
                        AuthEnvironmentScope::OrchestrationRead,
                    ];
                }
            }
        }
        methods::PEER_LINKS_PAIR_LINK => {
            if let Some(access) = input
                .and_then(|input| input.get("access"))
                .and_then(Value::as_str)
            {
                // Handing out access takes holding it: the caller gets back a
                // credential it can spend itself. An access level this build
                // does not know escalates to the widest requirement, so the
                // request is refused rather than answered with an unknown grant.
                let held = access
                    .parse()
                    .map_or_else(unknown_access_requirement, mcp_client_scopes);
                let mut required = vec![AuthEnvironmentScope::AccessWrite];
                required.extend(held);
                return required;
            }
        }
        methods::GUEST_SHARE_CREATE => {
            return vec![
                AuthEnvironmentScope::AccessWrite,
                AuthEnvironmentScope::OrchestrationRead,
            ];
        }
        methods::SERVER_CHECK_SECRET_SOURCE => {
            return vec![
                AuthEnvironmentScope::SettingsWrite,
                AuthEnvironmentScope::ProvidersManage,
            ];
        }
        _ => {}
    }

    client_guarded_scope(method).map_or_else(Vec::new, |scope| vec![scope])
}

fn unknown_access_requirement(_error: ProtocolError) -> Vec<AuthEnvironmentScope> {
    mcp_client_scopes(AuthMcpClientAccess::FullAccess)
}
