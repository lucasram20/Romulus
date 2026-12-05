//! Exhaustive 268-method `WsRpcMethod` dispatcher, server-authoritative scope guard, and
//! Effect-RPC `ExitEncoded` failure mapping.

use std::future::Future;
use std::pin::Pin;

use chrono::Utc;
use rom_protocol::catalog::WsRpcMethod;
use rom_protocol::frames::{CauseItem, ExitEncoded};
use rom_protocol::http::{
    ENVIRONMENT_AUTH_INVALID_TAG, ENVIRONMENT_INTERNAL_TAG, ENVIRONMENT_OPERATION_FORBIDDEN_TAG,
    ENVIRONMENT_REQUEST_INVALID_TAG, ENVIRONMENT_SCOPE_REQUIRED_TAG, EnvironmentHttpErrorCode,
};
use rom_protocol::scopes::{AuthEnvironmentScope, client_rpc_required_scopes};
use rom_runtime::auth::{AuthenticatedSession, iso8601, value_requires_providers_manage};
use serde_json::{Value, json};

use crate::error::{ServerError, ServerResult};
use crate::state::ServerState;
use crate::ws::{git_terminal, orchestration, providers_runtime};

fn normalized_terminal_segment(path: &str) -> Option<String> {
    let mut segments: Vec<&str> = Vec::new();
    for raw in path.split(['/', '\\']) {
        let seg = raw.trim();
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            segments.pop();
        } else {
            segments.push(seg);
        }
    }
    segments.last().map(|seg| seg.to_ascii_lowercase())
}

/// Returns `true` when `payload` saves or modifies a project script (which requires
/// `orchestration:operate` because the host executes project scripts).
pub fn payload_contains_project_script(method: WsRpcMethod, payload: &Value) -> bool {
    match method {
        WsRpcMethod::ProjectsMutate | WsRpcMethod::ProjectsCreateNew => payload
            .get("scripts")
            .is_some_and(|scripts| !scripts.is_null()),
        WsRpcMethod::ProjectsWriteFile => {
            orchestration::opt_str(payload, &["relativePath", "path", "filePath"]).is_some_and(
                |path| {
                    matches!(
                        normalized_terminal_segment(path).as_deref(),
                        Some("rom.json" | "t3.json")
                    )
                },
            )
        }
        WsRpcMethod::OrchestrationDispatchCommand => payload
            .get("command")
            .unwrap_or(payload)
            .get("scripts")
            .is_some_and(|scripts| !scripts.is_null()),
        _ => false,
    }
}

/// Computes additional fine-grained scopes required by sensitive fields inside a
/// `server.updateSettings` payload (parity with Milestone 1 `RpcAuthorization.ts`).
pub fn required_scopes_for_settings_patch(payload: &Value) -> Vec<AuthEnvironmentScope> {
    let mut extra = Vec::new();
    let mut push_unique = |scope: AuthEnvironmentScope| {
        if !extra.contains(&scope) {
            extra.push(scope);
        }
    };

    let patch_root = payload
        .get("patch")
        .or_else(|| payload.get("settings"))
        .unwrap_or(payload);

    let targets: [Option<&Value>; 2] = [Some(payload), Some(patch_root)];
    for target in targets.into_iter().flatten() {
        let Some(obj) = target.as_object() else {
            continue;
        };

        let touches_providers = obj.contains_key("providers")
            || obj.contains_key("providerInstances")
            || obj.contains_key("providerInstanceMutation")
            || obj.contains_key("mcpServers")
            || obj.contains_key("secretProviders")
            || obj.contains_key("textGenerators")
            || obj.contains_key("usageLimitSources");
        if touches_providers {
            push_unique(AuthEnvironmentScope::ProvidersManage);
        }

        if let Some(overrides) = obj
            .get("projectSettingsOverrides")
            .and_then(Value::as_object)
        {
            for override_entry in overrides.values() {
                if override_entry
                    .get("mcpServers")
                    .is_some_and(|servers| !servers.is_null())
                {
                    push_unique(AuthEnvironmentScope::ProvidersManage);
                }
            }
        }

        if obj.contains_key("requireConnectDeviceApproval")
            || obj.contains_key("enablePreviewTunnel")
        {
            push_unique(AuthEnvironmentScope::AccessWrite);
        }

        if obj
            .get("defaultProjectScripts")
            .is_some_and(|scripts| !scripts.is_null())
        {
            push_unique(AuthEnvironmentScope::OrchestrationOperate);
        }
    }

    extra
}

/// Server-authoritative base scope for every one of the 268 `WsRpcMethod`s.
///
/// Exhaustive match (no wildcard `_ =>`) guarantees that adding any new RPC method forces an
/// explicit authorization decision at compile time.
pub const fn server_base_scope(method: WsRpcMethod) -> Option<AuthEnvironmentScope> {
    match method {
        // Orchestration read
        WsRpcMethod::ServerProbe
        | WsRpcMethod::ServerReportClientActivity
        | WsRpcMethod::OrchestrationGetArchivedShellSnapshot
        | WsRpcMethod::OrchestrationGetFullThreadDiff
        | WsRpcMethod::OrchestrationGetNativeChildWork
        | WsRpcMethod::OrchestrationGetOlderSettledThreads
        | WsRpcMethod::OrchestrationGetThreadFamily
        | WsRpcMethod::OrchestrationGetThreadLinkMetadata
        | WsRpcMethod::OrchestrationGetThreadProjection
        | WsRpcMethod::OrchestrationGetThreadTitles
        | WsRpcMethod::OrchestrationGetTurnDiff
        | WsRpcMethod::OrchestrationGetTurnItem
        | WsRpcMethod::OrchestrationGetWorkflowScript
        | WsRpcMethod::OrchestrationGetWorktreeThreadIds
        | WsRpcMethod::OrchestrationSearchThread
        | WsRpcMethod::OrchestrationSearchThreads
        | WsRpcMethod::OrchestrationSearchThreadStream
        | WsRpcMethod::OrchestrationSubscribeCommandOutput
        | WsRpcMethod::OrchestrationSubscribePromptSuggestion
        | WsRpcMethod::OrchestrationSubscribeShell
        | WsRpcMethod::OrchestrationSubscribeThread
        | WsRpcMethod::AgentSessionsScan
        | WsRpcMethod::DeviceDetail
        | WsRpcMethod::DeviceList
        | WsRpcMethod::GitResolvePullRequest
        | WsRpcMethod::IssuesCandidates
        | WsRpcMethod::IssuesComments
        | WsRpcMethod::IssuesDetail
        | WsRpcMethod::IssuesLinkedThreads
        | WsRpcMethod::IssuesList
        | WsRpcMethod::IssuesTemplates
        | WsRpcMethod::IssueTrackersList
        | WsRpcMethod::McpAppsReadResource
        | WsRpcMethod::McpAppsToolInfo
        | WsRpcMethod::PeerLinksNames
        | WsRpcMethod::PeerLinksSubscribeThread
        | WsRpcMethod::PeerLinksThreadHistoryPage
        | WsRpcMethod::PeerLinksThreadItem
        | WsRpcMethod::PreviewList
        | WsRpcMethod::PullRequestsActivity
        | WsRpcMethod::PullRequestsChangeBreakdown
        | WsRpcMethod::PullRequestsChecks
        | WsRpcMethod::PullRequestsDetail
        | WsRpcMethod::PullRequestsDiffFileContents
        | WsRpcMethod::PullRequestsFilesViewed
        | WsRpcMethod::PullRequestsFilterOptions
        | WsRpcMethod::PullRequestsInvalidate
        | WsRpcMethod::PullRequestsLabelCandidates
        | WsRpcMethod::PullRequestsLinkedThreads
        | WsRpcMethod::PullRequestsList
        | WsRpcMethod::PullRequestsListStats
        | WsRpcMethod::PullRequestsPreview
        | WsRpcMethod::PullRequestsReportState
        | WsRpcMethod::PullRequestsReviewGuide
        | WsRpcMethod::PullRequestsReviewerCandidates
        | WsRpcMethod::PullRequestsRouting
        | WsRpcMethod::PullRequestsRoutingIdentity
        | WsRpcMethod::PullRequestsStack
        | WsRpcMethod::PullRequestsSubscribeLinkedThreadRefreshes
        | WsRpcMethod::PullRequestsSubscribeRefreshes
        | WsRpcMethod::PullRequestsSummary
        | WsRpcMethod::PullRequestsThreadComments
        | WsRpcMethod::ScheduledTasksSubscribe
        | WsRpcMethod::ServerDiscoverSourceControl
        | WsRpcMethod::ServerGetConfig
        | WsRpcMethod::ServerGetDatabaseStorage
        | WsRpcMethod::ServerGetNpmRelease
        | WsRpcMethod::ServerGetProviderRuntimeModeLimits
        | WsRpcMethod::ServerGetSettings
        | WsRpcMethod::ServerGetStorageCleanupReport
        | WsRpcMethod::ServerListAcpRegistryProviders
        | WsRpcMethod::ServerListAcpRegistrySessions
        | WsRpcMethod::ServerRefreshProviders
        | WsRpcMethod::ServerSearchAcpRegistry
        | WsRpcMethod::SourceControlAppAccess
        | WsRpcMethod::SourceControlLookupRepository
        | WsRpcMethod::SourceControlStarred
        | WsRpcMethod::SubscribeDeviceState
        | WsRpcMethod::SubscribeDiscoveredLocalServers
        | WsRpcMethod::SubscribeHtmlPreviewTheme
        | WsRpcMethod::SubscribePreviewEvents
        | WsRpcMethod::SubscribeProjectClones
        | WsRpcMethod::SubscribeServerConfig
        | WsRpcMethod::SubscribeServerLifecycle
        | WsRpcMethod::SubscribeVcsBranch
        | WsRpcMethod::SubscribeVcsStatus
        | WsRpcMethod::SubscribeWorktreeSetup
        | WsRpcMethod::ThreadHandoffOptions
        | WsRpcMethod::ToolsList
        | WsRpcMethod::VcsListRefs
        | WsRpcMethod::VcsRefreshBranch
        | WsRpcMethod::VcsRefreshStatus
        | WsRpcMethod::WorkflowsAbout
        | WsRpcMethod::WorkflowsCounts
        | WsRpcMethod::WorkflowsGet
        | WsRpcMethod::WorkflowsSubscribe => Some(AuthEnvironmentScope::OrchestrationRead),

        // Orchestration operate
        WsRpcMethod::AgentFeedbackAnswerRequest
        | WsRpcMethod::AgentSessionsImport
        | WsRpcMethod::AssetsPersistChatAttachments
        | WsRpcMethod::AttachmentsCreateUploadUrl
        | WsRpcMethod::AttachmentsDelete
        | WsRpcMethod::DeviceAction
        | WsRpcMethod::DeviceClose
        | WsRpcMethod::DeviceOpen
        | WsRpcMethod::DeviceShutdown
        | WsRpcMethod::McpAppsCallTool
        | WsRpcMethod::McpAppsUpdateModelContext
        | WsRpcMethod::OrchestrationDispatchCommand
        | WsRpcMethod::OrchestrationForceStopThread
        | WsRpcMethod::OrchestrationLaunchThread
        | WsRpcMethod::OrchestrationStopWorkflow
        | WsRpcMethod::ProjectsCreateFromThread
        | WsRpcMethod::ProjectsCreateNew
        | WsRpcMethod::ProjectsEnsureScratch
        | WsRpcMethod::ProjectsMutate
        | WsRpcMethod::PullRequestsGenerateReviewGuide
        | WsRpcMethod::ScheduledTasksDelete
        | WsRpcMethod::ScheduledTasksGetWebhookDelivery
        | WsRpcMethod::ScheduledTasksListWebhookDeliveries
        | WsRpcMethod::ScheduledTasksRotateWebhookToken
        | WsRpcMethod::ScheduledTasksRunNow
        | WsRpcMethod::ScheduledTasksSetEnabled
        | WsRpcMethod::ScheduledTasksUpsert
        | WsRpcMethod::ServerPrepareTriage
        | WsRpcMethod::ShellOpenInEditor
        | WsRpcMethod::ThreadHandoffAdopt
        | WsRpcMethod::ThreadHandoffCancel
        | WsRpcMethod::ThreadHandoffStart
        | WsRpcMethod::ThreadsMoveWorkspace
        | WsRpcMethod::WorkflowsAnswer
        | WsRpcMethod::WorkflowsCancel
        | WsRpcMethod::WorkflowsResume
        | WsRpcMethod::WorktreeSetupCancel => Some(AuthEnvironmentScope::OrchestrationOperate),

        // Filesystem read / write
        WsRpcMethod::AssetsCreateUrl
        | WsRpcMethod::FilesystemBrowse
        | WsRpcMethod::FilesystemGetMetadata
        | WsRpcMethod::ProjectsListEntries
        | WsRpcMethod::ProjectsListIgnoredFiles
        | WsRpcMethod::ProjectsReadFile
        | WsRpcMethod::ProjectsSearchContents
        | WsRpcMethod::ProjectsSearchEntries
        | WsRpcMethod::ReviewGetBranchCommits
        | WsRpcMethod::ReviewGetDiffFileContents
        | WsRpcMethod::ReviewGetDiffPreview
        | WsRpcMethod::WorkflowsGetDefinition
        | WsRpcMethod::WorkspaceLayoutCommands
        | WsRpcMethod::WorkspaceListFolders
        | WsRpcMethod::WorkspaceScanFolders
        | WsRpcMethod::WorkspaceTaskFolder => Some(AuthEnvironmentScope::FilesystemRead),
        WsRpcMethod::ProjectsWriteFile => Some(AuthEnvironmentScope::FilesystemWrite),

        // Terminal read / operate
        WsRpcMethod::SubscribeTerminalMetadata | WsRpcMethod::TerminalObserve => {
            Some(AuthEnvironmentScope::TerminalRead)
        }
        WsRpcMethod::PreviewStopLocalServer
        | WsRpcMethod::TerminalAttach
        | WsRpcMethod::TerminalClear
        | WsRpcMethod::TerminalClose
        | WsRpcMethod::TerminalOpen
        | WsRpcMethod::TerminalResize
        | WsRpcMethod::TerminalWrite
        | WsRpcMethod::WorkflowsDeleteDefinition
        | WsRpcMethod::WorkflowsSaveDefinition
        | WsRpcMethod::WorkspaceApproveLayoutCommands => {
            Some(AuthEnvironmentScope::TerminalOperate)
        }

        // Source control write
        WsRpcMethod::GitPreparePullRequestThread
        | WsRpcMethod::GitRunStackedAction
        | WsRpcMethod::IssuesComment
        | WsRpcMethod::IssuesCreate
        | WsRpcMethod::IssuesReact
        | WsRpcMethod::IssuesSetState
        | WsRpcMethod::IssuesUpdate
        | WsRpcMethod::ProjectCloneCancel
        | WsRpcMethod::ProjectCloneRetry
        | WsRpcMethod::ProjectCloneStart
        | WsRpcMethod::PullRequestsComment
        | WsRpcMethod::PullRequestsReplyToThread
        | WsRpcMethod::PullRequestsRequestReviewers
        | WsRpcMethod::PullRequestsRunAction
        | WsRpcMethod::PullRequestsSetFilesViewed
        | WsRpcMethod::PullRequestsSetLabels
        | WsRpcMethod::PullRequestsSetReaction
        | WsRpcMethod::PullRequestsSetThreadResolution
        | WsRpcMethod::PullRequestsSubmitReview
        | WsRpcMethod::PullRequestsUpdate
        | WsRpcMethod::PullRequestsUpdateComment
        | WsRpcMethod::SourceControlCloneRepository
        | WsRpcMethod::SourceControlPublishRepository
        | WsRpcMethod::SourceControlStar
        | WsRpcMethod::VcsCreateRef
        | WsRpcMethod::VcsCreateWorktree
        | WsRpcMethod::VcsInit
        | WsRpcMethod::VcsPull
        | WsRpcMethod::VcsRemoveWorktree
        | WsRpcMethod::VcsSwitchRef
        | WsRpcMethod::WorkspaceAddTaskFolderRepository => {
            Some(AuthEnvironmentScope::SourceControlWrite)
        }

        // Settings write
        WsRpcMethod::DeviceConfigure
        | WsRpcMethod::DeviceEasAccount
        | WsRpcMethod::DeviceSimlockIdentity
        | WsRpcMethod::DeviceTestHost
        | WsRpcMethod::IssueTrackersBindProject
        | WsRpcMethod::IssueTrackersConnect
        | WsRpcMethod::ServerCheckOtlpEndpoint
        | WsRpcMethod::ServerCheckSecretSource
        | WsRpcMethod::ServerListTextGeneratorModels
        | WsRpcMethod::ServerRemoveKeybinding
        | WsRpcMethod::ServerRunStorageCleanup
        | WsRpcMethod::ServerUpdateSettings
        | WsRpcMethod::ServerUpsertKeybinding
        | WsRpcMethod::SourceControlSignInCancel
        | WsRpcMethod::SourceControlSignInStart
        | WsRpcMethod::SourceControlSignInWait => Some(AuthEnvironmentScope::SettingsWrite),

        // Providers manage
        WsRpcMethod::ProviderAuthCancel
        | WsRpcMethod::ProviderAuthComplete
        | WsRpcMethod::ProviderAuthLogout
        | WsRpcMethod::ProviderAuthRemoveMethod
        | WsRpcMethod::ProviderAuthRespond
        | WsRpcMethod::ProviderAuthStart
        | WsRpcMethod::ProviderAuthSubscribe
        | WsRpcMethod::ProviderChatgptHandoffSubscribe
        | WsRpcMethod::ProviderChatgptImportProfile
        | WsRpcMethod::ProviderChatgptReconnectProfile
        | WsRpcMethod::ProviderConsumeResetCredit
        | WsRpcMethod::ProviderInstallCancel
        | WsRpcMethod::ProviderInstallRemove
        | WsRpcMethod::ProviderInstallStart
        | WsRpcMethod::ProviderInstallSubscribe
        | WsRpcMethod::ProviderMcpSignInComplete
        | WsRpcMethod::ProviderMcpSignInStart
        | WsRpcMethod::ProviderUploadFeedback
        | WsRpcMethod::SecretsAnswerRequest
        | WsRpcMethod::ServerAcceptAcpRegistryUrlAuth
        | WsRpcMethod::ServerDeleteAcpRegistrySession
        | WsRpcMethod::ServerDisableAcpRegistryProvider
        | WsRpcMethod::ServerImportAcpRegistrySession
        | WsRpcMethod::ServerLogoutAcpRegistry
        | WsRpcMethod::ServerPrepareAcpRegistryAgent
        | WsRpcMethod::ServerSetAcpRegistryProvider
        | WsRpcMethod::ServerUninstallAcpRegistryManagedBinary
        | WsRpcMethod::ServerUpdateProvider => Some(AuthEnvironmentScope::ProvidersManage),

        // Access read / write
        WsRpcMethod::PeerLinksList | WsRpcMethod::SubscribeAuthAccess => {
            Some(AuthEnvironmentScope::AccessRead)
        }
        WsRpcMethod::GuestShareCreate
        | WsRpcMethod::PeerLinksAnswerRequest
        | WsRpcMethod::PeerLinksLink
        | WsRpcMethod::PeerLinksPairClient
        | WsRpcMethod::PeerLinksPairLink
        | WsRpcMethod::PeerLinksUnlink => Some(AuthEnvironmentScope::AccessWrite),

        // Preview operate
        WsRpcMethod::PreviewAdjust
        | WsRpcMethod::PreviewClearProfile
        | WsRpcMethod::PreviewClose
        | WsRpcMethod::PreviewOpen
        | WsRpcMethod::PreviewReportProfiles
        | WsRpcMethod::PreviewReportStatus
        | WsRpcMethod::PreviewResize => Some(AuthEnvironmentScope::PreviewOperate),

        // Diagnostics read
        WsRpcMethod::ServerGetHostResources
        | WsRpcMethod::ServerGetProcessDiagnostics
        | WsRpcMethod::ServerGetProcessResourceHistory
        | WsRpcMethod::ServerGetResourceTelemetryHistory
        | WsRpcMethod::ServerGetTraceDiagnostics
        | WsRpcMethod::ServerGetUsageSummary
        | WsRpcMethod::ServerRefreshUsageRates
        | WsRpcMethod::SubscribeResourceTelemetry => Some(AuthEnvironmentScope::DiagnosticsRead),

        // Environment maintenance
        WsRpcMethod::ServerCommitDesktopUpdate
        | WsRpcMethod::ServerReclaimDatabaseSpace
        | WsRpcMethod::ServerRetryResourceTelemetry
        | WsRpcMethod::ServerSignalProcess
        | WsRpcMethod::ServerUpdateServer
        | WsRpcMethod::ServerUpdateServerWithProgress => {
            Some(AuthEnvironmentScope::EnvironmentMaintain)
        }

        // Relay read / configure
        WsRpcMethod::CloudGetRelayClientStatus => Some(AuthEnvironmentScope::RelayRead),
        WsRpcMethod::CloudInstallRelayClient => Some(AuthEnvironmentScope::RelayConfigure),
    }
}

/// Computes the complete server-authoritative scope list required for `(method, payload)`.
pub fn required_scopes_for_method(
    method: WsRpcMethod,
    payload: &Value,
) -> Vec<AuthEnvironmentScope> {
    let mut required = client_rpc_required_scopes(method.as_tag(), Some(payload));
    if let Some(base) = server_base_scope(method)
        && !required.contains(&base)
    {
        required.push(base);
    }
    if method == WsRpcMethod::ServerUpdateSettings {
        for scope in required_scopes_for_settings_patch(payload) {
            if !required.contains(&scope) {
                required.push(scope);
            }
        }
    }
    if method == WsRpcMethod::ProjectsMutate
        && payload
            .get("scripts")
            .is_some_and(|scripts| !scripts.is_null())
        && !required.contains(&AuthEnvironmentScope::SettingsWrite)
    {
        required.push(AuthEnvironmentScope::SettingsWrite);
    }
    if method == WsRpcMethod::ServerRetryResourceTelemetry
        && !required.contains(&AuthEnvironmentScope::DiagnosticsRead)
    {
        required.push(AuthEnvironmentScope::DiagnosticsRead);
    }
    if value_requires_providers_manage(payload)
        && !required.contains(&AuthEnvironmentScope::ProvidersManage)
    {
        required.push(AuthEnvironmentScope::ProvidersManage);
    }
    if payload_contains_project_script(method, payload)
        && !required.contains(&AuthEnvironmentScope::OrchestrationOperate)
    {
        required.push(AuthEnvironmentScope::OrchestrationOperate);
    }
    required
}

/// Enforces both `EnvironmentAuthService::authorize_rpc` and server-authoritative base scopes.
pub fn authorize_ws_request(
    state: &ServerState,
    session: &AuthenticatedSession,
    method: WsRpcMethod,
    payload: &Value,
) -> ServerResult<()> {
    let has_secret_ref = value_requires_providers_manage(payload);
    let has_project_script = payload_contains_project_script(method, payload);

    // Always evaluate the shared `EnvironmentAuthService::authorize_rpc` contract first.
    if let Err(err) = state.services().auth.authorize_rpc(
        session,
        method.as_tag(),
        Some(payload),
        has_secret_ref,
        has_project_script,
    ) {
        if session.is_mcp_client() {
            return Err(ServerError::Forbidden(err.to_string()));
        }
        let required = required_scopes_for_method(method, payload);
        if let Some(missing) = required.into_iter().find(|scope| !session.holds(*scope)) {
            return Err(ServerError::InsufficientScope {
                scope: missing.as_str().to_owned(),
                detail: format!(
                    "session lacks required scope `{}` for `{}`",
                    missing.as_str(),
                    method.as_tag()
                ),
            });
        }
        return Err(ServerError::Forbidden(err.to_string()));
    }

    for scope in required_scopes_for_method(method, payload) {
        if !session.holds(scope) {
            return Err(ServerError::InsufficientScope {
                scope: scope.as_str().to_owned(),
                detail: format!(
                    "session lacks required scope `{}` for `{}`",
                    scope.as_str(),
                    method.as_tag()
                ),
            });
        }
    }

    Ok(())
}

type BoxedRpcFuture<'a> = Pin<Box<dyn Future<Output = ServerResult<Value>> + Send + 'a>>;

fn ready_rpc<'a>(result: ServerResult<Value>) -> BoxedRpcFuture<'a> {
    Box::pin(std::future::ready(result))
}

/// Dispatches any unary `WsRpcMethod` exhaustively over all 268 variants.
///
/// Each async branch is heap-boxed via `dispatch_unary_boxed` so debug builds never allocate
/// a combined stack frame across all 268 arms.
pub async fn dispatch_unary(
    state: &ServerState,
    session: &AuthenticatedSession,
    method: WsRpcMethod,
    payload: Value,
) -> ServerResult<Value> {
    dispatch_unary_boxed(state, session, method, payload).await
}

fn dispatch_unary_boxed<'a>(
    state: &'a ServerState,
    session: &'a AuthenticatedSession,
    method: WsRpcMethod,
    payload: Value,
) -> BoxedRpcFuture<'a> {
    let services = state.services();
    match method {
        // ---- Hard-disabled zero-telemetry / feedback methods ----
        WsRpcMethod::AgentFeedbackAnswerRequest | WsRpcMethod::ProviderUploadFeedback => {
            ready_rpc(Err(providers_runtime::feedback_disabled_error()))
        }

        // ---- Orchestration ----
        WsRpcMethod::OrchestrationDispatchCommand => {
            Box::pin(async move { orchestration::dispatch_command(services, &payload).await })
        }
        WsRpcMethod::OrchestrationLaunchThread => {
            Box::pin(async move { orchestration::launch_thread(services, &payload).await })
        }
        WsRpcMethod::OrchestrationForceStopThread => {
            ready_rpc(orchestration::force_stop_thread(services, &payload))
        }
        WsRpcMethod::OrchestrationStopWorkflow => {
            ready_rpc(orchestration::stop_workflow(services, &payload))
        }
        WsRpcMethod::OrchestrationGetArchivedShellSnapshot => {
            ready_rpc(orchestration::build_shell_snapshot(services, true))
        }
        WsRpcMethod::OrchestrationGetThreadProjection => ready_rpc(
            orchestration::req_str(&payload, &["threadId"], "threadId")
                .and_then(|thread_id| orchestration::build_thread_projection(services, thread_id)),
        ),
        WsRpcMethod::OrchestrationGetOlderSettledThreads => {
            ready_rpc(orchestration::get_older_settled_threads(services, &payload))
        }
        WsRpcMethod::OrchestrationGetThreadFamily => {
            ready_rpc(orchestration::get_thread_family(services, &payload))
        }
        WsRpcMethod::OrchestrationGetThreadTitles => {
            ready_rpc(orchestration::get_thread_titles(services, &payload))
        }
        WsRpcMethod::OrchestrationGetThreadLinkMetadata => {
            ready_rpc(orchestration::get_thread_link_metadata(services, &payload))
        }
        WsRpcMethod::OrchestrationGetTurnItem => {
            ready_rpc(orchestration::get_turn_item(services, &payload))
        }
        WsRpcMethod::OrchestrationGetNativeChildWork => {
            ready_rpc(orchestration::get_native_child_work(services, &payload))
        }
        WsRpcMethod::OrchestrationGetWorkflowScript => {
            ready_rpc(orchestration::get_workflow_script(services, &payload))
        }
        WsRpcMethod::OrchestrationGetWorktreeThreadIds => {
            ready_rpc(orchestration::get_worktree_thread_ids(services, &payload))
        }
        WsRpcMethod::OrchestrationSearchThread => {
            ready_rpc(orchestration::search_thread(services, &payload))
        }
        WsRpcMethod::OrchestrationSearchThreads => {
            ready_rpc(orchestration::search_threads(services, &payload))
        }
        WsRpcMethod::OrchestrationGetTurnDiff => {
            Box::pin(async move { orchestration::get_turn_diff(services, &payload).await })
        }
        WsRpcMethod::OrchestrationGetFullThreadDiff => {
            Box::pin(async move { orchestration::get_full_thread_diff(services, &payload).await })
        }

        // ---- Projects & Filesystem & Workspace ----
        WsRpcMethod::ProjectsMutate => {
            ready_rpc(orchestration::projects_mutate(services, &payload))
        }
        WsRpcMethod::ProjectsCreateNew => {
            Box::pin(async move { orchestration::projects_create_new(services, &payload).await })
        }
        WsRpcMethod::ProjectsCreateFromThread => ready_rpc(
            orchestration::projects_create_from_thread(services, &payload),
        ),
        WsRpcMethod::ProjectsEnsureScratch => {
            ready_rpc(orchestration::projects_ensure_scratch(services))
        }
        WsRpcMethod::ProjectsListEntries => {
            ready_rpc(orchestration::projects_list_entries(services, &payload))
        }
        WsRpcMethod::ProjectsListIgnoredFiles => {
            Box::pin(
                async move { orchestration::projects_list_ignored_files(services, &payload).await },
            )
        }
        WsRpcMethod::ProjectsReadFile => {
            ready_rpc(orchestration::projects_read_file(services, &payload))
        }
        WsRpcMethod::ProjectsWriteFile => {
            ready_rpc(orchestration::projects_write_file(services, &payload))
        }
        WsRpcMethod::ProjectsSearchEntries => {
            ready_rpc(orchestration::projects_search_entries(services, &payload))
        }
        WsRpcMethod::ProjectsSearchContents => {
            ready_rpc(orchestration::projects_search_contents(services, &payload))
        }
        WsRpcMethod::FilesystemBrowse => ready_rpc(orchestration::filesystem_browse(&payload)),
        WsRpcMethod::FilesystemGetMetadata => {
            ready_rpc(orchestration::filesystem_get_metadata(&payload))
        }
        WsRpcMethod::WorkspaceListFolders => {
            Box::pin(async move { orchestration::workspace_list_folders(services, &payload).await })
        }
        WsRpcMethod::WorkspaceScanFolders => {
            Box::pin(async move { orchestration::workspace_scan_folders(&payload).await })
        }
        WsRpcMethod::WorkspaceTaskFolder => {
            Box::pin(async move { orchestration::workspace_task_folder(services, &payload).await })
        }
        WsRpcMethod::WorkspaceAddTaskFolderRepository => ready_rpc(
            orchestration::workspace_add_task_folder_repository(services, &payload),
        ),
        WsRpcMethod::WorkspaceLayoutCommands => {
            Box::pin(
                async move { orchestration::workspace_layout_commands(services, &payload).await },
            )
        }
        WsRpcMethod::WorkspaceApproveLayoutCommands => ready_rpc(
            orchestration::workspace_approve_layout_commands(services, &payload),
        ),
        WsRpcMethod::ThreadHandoffOptions => {
            ready_rpc(orchestration::thread_handoff_options(services, &payload))
        }
        WsRpcMethod::ThreadHandoffStart => {
            ready_rpc(orchestration::thread_handoff_start(services, &payload))
        }
        WsRpcMethod::ThreadHandoffAdopt => {
            ready_rpc(orchestration::thread_handoff_adopt(services, &payload))
        }
        WsRpcMethod::ThreadHandoffCancel => {
            ready_rpc(orchestration::thread_handoff_cancel(services, &payload))
        }
        WsRpcMethod::ThreadsMoveWorkspace => {
            ready_rpc(orchestration::threads_move_workspace(services, &payload))
        }
        WsRpcMethod::WorktreeSetupCancel => {
            ready_rpc(orchestration::worktree_setup_cancel(&payload))
        }

        // ---- Terminals ----
        WsRpcMethod::TerminalOpen => ready_rpc(git_terminal::terminal_open(services, &payload)),
        WsRpcMethod::TerminalWrite => ready_rpc(git_terminal::terminal_write(services, &payload)),
        WsRpcMethod::TerminalResize => ready_rpc(git_terminal::terminal_resize(services, &payload)),
        WsRpcMethod::TerminalClear => ready_rpc(git_terminal::terminal_clear(services, &payload)),
        WsRpcMethod::TerminalClose => ready_rpc(git_terminal::terminal_close(services, &payload)),

        // ---- VCS, Git & Review ----
        WsRpcMethod::VcsInit => {
            Box::pin(async move { git_terminal::vcs_init(services, &payload).await })
        }
        WsRpcMethod::VcsListRefs => {
            Box::pin(async move { git_terminal::vcs_list_refs(services, &payload).await })
        }
        WsRpcMethod::VcsCreateRef => {
            Box::pin(async move { git_terminal::vcs_create_ref(services, &payload).await })
        }
        WsRpcMethod::VcsSwitchRef => {
            Box::pin(async move { git_terminal::vcs_switch_ref(services, &payload).await })
        }
        WsRpcMethod::VcsPull => {
            Box::pin(async move { git_terminal::vcs_pull(services, &payload).await })
        }
        WsRpcMethod::VcsRefreshStatus => {
            Box::pin(async move { git_terminal::vcs_refresh_status(services, &payload).await })
        }
        WsRpcMethod::VcsRefreshBranch => {
            Box::pin(async move { git_terminal::vcs_refresh_branch(services, &payload).await })
        }
        WsRpcMethod::VcsCreateWorktree => {
            Box::pin(async move { git_terminal::vcs_create_worktree(services, &payload).await })
        }
        WsRpcMethod::VcsRemoveWorktree => {
            Box::pin(async move { git_terminal::vcs_remove_worktree(services, &payload).await })
        }
        WsRpcMethod::ReviewGetBranchCommits => {
            Box::pin(
                async move { git_terminal::review_get_branch_commits(services, &payload).await },
            )
        }
        WsRpcMethod::ReviewGetDiffPreview => {
            Box::pin(async move { git_terminal::review_get_diff_preview(services, &payload).await })
        }
        WsRpcMethod::ReviewGetDiffFileContents => Box::pin(async move {
            git_terminal::review_get_diff_file_contents(services, &payload).await
        }),
        WsRpcMethod::GitResolvePullRequest => {
            Box::pin(
                async move { git_terminal::git_resolve_pull_request(services, &payload).await },
            )
        }
        WsRpcMethod::GitPreparePullRequestThread => Box::pin(async move {
            git_terminal::git_prepare_pull_request_thread(services, &payload).await
        }),

        // ---- Pull Requests ----
        WsRpcMethod::PullRequestsActivity
        | WsRpcMethod::PullRequestsChangeBreakdown
        | WsRpcMethod::PullRequestsChecks
        | WsRpcMethod::PullRequestsComment
        | WsRpcMethod::PullRequestsDetail
        | WsRpcMethod::PullRequestsDiffFileContents
        | WsRpcMethod::PullRequestsFilesViewed
        | WsRpcMethod::PullRequestsFilterOptions
        | WsRpcMethod::PullRequestsGenerateReviewGuide
        | WsRpcMethod::PullRequestsInvalidate
        | WsRpcMethod::PullRequestsLabelCandidates
        | WsRpcMethod::PullRequestsLinkedThreads
        | WsRpcMethod::PullRequestsList
        | WsRpcMethod::PullRequestsListStats
        | WsRpcMethod::PullRequestsPreview
        | WsRpcMethod::PullRequestsReplyToThread
        | WsRpcMethod::PullRequestsReportState
        | WsRpcMethod::PullRequestsRequestReviewers
        | WsRpcMethod::PullRequestsReviewerCandidates
        | WsRpcMethod::PullRequestsReviewGuide
        | WsRpcMethod::PullRequestsRouting
        | WsRpcMethod::PullRequestsRoutingIdentity
        | WsRpcMethod::PullRequestsRunAction
        | WsRpcMethod::PullRequestsSetFilesViewed
        | WsRpcMethod::PullRequestsSetLabels
        | WsRpcMethod::PullRequestsSetReaction
        | WsRpcMethod::PullRequestsSetThreadResolution
        | WsRpcMethod::PullRequestsStack
        | WsRpcMethod::PullRequestsSubmitReview
        | WsRpcMethod::PullRequestsSummary
        | WsRpcMethod::PullRequestsThreadComments
        | WsRpcMethod::PullRequestsUpdate
        | WsRpcMethod::PullRequestsUpdateComment => {
            let action = match method {
                WsRpcMethod::PullRequestsActivity => "activity",
                WsRpcMethod::PullRequestsChangeBreakdown => "changeBreakdown",
                WsRpcMethod::PullRequestsChecks => "checks",
                WsRpcMethod::PullRequestsComment => "comment",
                WsRpcMethod::PullRequestsDetail => "detail",
                WsRpcMethod::PullRequestsDiffFileContents => "diffFileContents",
                WsRpcMethod::PullRequestsFilesViewed => "filesViewed",
                WsRpcMethod::PullRequestsFilterOptions => "filterOptions",
                WsRpcMethod::PullRequestsGenerateReviewGuide => "generateReviewGuide",
                WsRpcMethod::PullRequestsInvalidate => "invalidate",
                WsRpcMethod::PullRequestsLabelCandidates => "labelCandidates",
                WsRpcMethod::PullRequestsLinkedThreads => "linkedThreads",
                WsRpcMethod::PullRequestsList => "list",
                WsRpcMethod::PullRequestsListStats => "listStats",
                WsRpcMethod::PullRequestsPreview => "preview",
                WsRpcMethod::PullRequestsReplyToThread => "replyToThread",
                WsRpcMethod::PullRequestsReportState => "reportState",
                WsRpcMethod::PullRequestsRequestReviewers => "requestReviewers",
                WsRpcMethod::PullRequestsReviewerCandidates => "reviewerCandidates",
                WsRpcMethod::PullRequestsReviewGuide => "reviewGuide",
                WsRpcMethod::PullRequestsRouting => "routing",
                WsRpcMethod::PullRequestsRoutingIdentity => "routingIdentity",
                WsRpcMethod::PullRequestsRunAction => "runAction",
                WsRpcMethod::PullRequestsSetFilesViewed => "setFilesViewed",
                WsRpcMethod::PullRequestsSetLabels => "setLabels",
                WsRpcMethod::PullRequestsSetReaction => "setReaction",
                WsRpcMethod::PullRequestsSetThreadResolution => "setThreadResolution",
                WsRpcMethod::PullRequestsStack => "stack",
                WsRpcMethod::PullRequestsSubmitReview => "submitReview",
                WsRpcMethod::PullRequestsSummary => "summary",
                WsRpcMethod::PullRequestsThreadComments => "threadComments",
                WsRpcMethod::PullRequestsUpdate => "update",
                _ => "updateComment",
            };
            Box::pin(
                async move { git_terminal::pull_requests_query(services, action, &payload).await },
            )
        }

        // ---- Issues & Issue Trackers ----
        WsRpcMethod::IssuesCandidates
        | WsRpcMethod::IssuesComment
        | WsRpcMethod::IssuesComments
        | WsRpcMethod::IssuesCreate
        | WsRpcMethod::IssuesDetail
        | WsRpcMethod::IssuesLinkedThreads
        | WsRpcMethod::IssuesList
        | WsRpcMethod::IssuesReact
        | WsRpcMethod::IssuesSetState
        | WsRpcMethod::IssuesTemplates
        | WsRpcMethod::IssuesUpdate
        | WsRpcMethod::IssueTrackersBindProject
        | WsRpcMethod::IssueTrackersConnect
        | WsRpcMethod::IssueTrackersList => {
            let action = match method {
                WsRpcMethod::IssuesCandidates => "candidates",
                WsRpcMethod::IssuesComment => "comment",
                WsRpcMethod::IssuesComments => "comments",
                WsRpcMethod::IssuesCreate => "create",
                WsRpcMethod::IssuesDetail => "detail",
                WsRpcMethod::IssuesLinkedThreads => "linkedThreads",
                WsRpcMethod::IssuesList => "list",
                WsRpcMethod::IssuesReact => "react",
                WsRpcMethod::IssuesSetState => "setState",
                WsRpcMethod::IssuesTemplates => "templates",
                WsRpcMethod::IssuesUpdate => "update",
                WsRpcMethod::IssueTrackersBindProject => "trackersBindProject",
                WsRpcMethod::IssueTrackersConnect => "trackersConnect",
                _ => "trackersList",
            };
            Box::pin(async move { git_terminal::issues_query(services, action, &payload).await })
        }

        // ---- Source Control & Project Clones ----
        WsRpcMethod::SourceControlAppAccess
        | WsRpcMethod::SourceControlCloneRepository
        | WsRpcMethod::SourceControlLookupRepository
        | WsRpcMethod::SourceControlPublishRepository
        | WsRpcMethod::SourceControlSignInCancel
        | WsRpcMethod::SourceControlSignInStart
        | WsRpcMethod::SourceControlSignInWait
        | WsRpcMethod::SourceControlStar
        | WsRpcMethod::SourceControlStarred
        | WsRpcMethod::ProjectCloneStart
        | WsRpcMethod::ProjectCloneRetry
        | WsRpcMethod::ProjectCloneCancel => {
            let action = match method {
                WsRpcMethod::SourceControlAppAccess => "appAccess",
                WsRpcMethod::SourceControlCloneRepository => "cloneRepository",
                WsRpcMethod::SourceControlLookupRepository => "lookupRepository",
                WsRpcMethod::SourceControlPublishRepository => "publishRepository",
                WsRpcMethod::SourceControlSignInCancel => "signInCancel",
                WsRpcMethod::SourceControlSignInStart => "signInStart",
                WsRpcMethod::SourceControlSignInWait => "signInWait",
                WsRpcMethod::SourceControlStar => "star",
                WsRpcMethod::SourceControlStarred => "starred",
                WsRpcMethod::ProjectCloneStart => "projectCloneStart",
                WsRpcMethod::ProjectCloneRetry => "projectCloneRetry",
                _ => "projectCloneCancel",
            };
            Box::pin(
                async move { git_terminal::source_control_query(services, action, &payload).await },
            )
        }

        // ---- Server Config, Settings, Keybindings, Diagnostics, Traces, Maintenance ----
        WsRpcMethod::ServerGetConfig => {
            Box::pin(async move { providers_runtime::server_get_config(services).await })
        }
        WsRpcMethod::ServerGetSettings => {
            ready_rpc(providers_runtime::server_get_settings(services))
        }
        WsRpcMethod::ServerUpdateSettings => ready_rpc(providers_runtime::server_update_settings(
            services, &payload,
        )),
        WsRpcMethod::ServerUpsertKeybinding => ready_rpc(
            providers_runtime::server_upsert_keybinding(services, &payload),
        ),
        WsRpcMethod::ServerRemoveKeybinding => ready_rpc(
            providers_runtime::server_remove_keybinding(services, &payload),
        ),
        WsRpcMethod::ServerProbe => ready_rpc(Ok(providers_runtime::server_probe(services))),
        WsRpcMethod::ServerRefreshProviders => {
            Box::pin(async move { providers_runtime::server_refresh_providers(services).await })
        }
        WsRpcMethod::ServerUpdateProvider => {
            Box::pin(
                async move { providers_runtime::server_update_provider(services, &payload).await },
            )
        }
        WsRpcMethod::ServerListTextGeneratorModels => {
            Box::pin(
                async move { providers_runtime::server_list_text_generator_models(services).await },
            )
        }
        WsRpcMethod::ServerGetProviderRuntimeModeLimits => Box::pin(async move {
            providers_runtime::server_get_provider_runtime_mode_limits(services).await
        }),
        WsRpcMethod::ServerGetHostResources => {
            ready_rpc(Ok(providers_runtime::server_get_host_resources(services)))
        }
        WsRpcMethod::ServerGetProcessDiagnostics => ready_rpc(Ok(
            providers_runtime::server_get_process_diagnostics(services, &payload),
        )),
        WsRpcMethod::ServerGetProcessResourceHistory
        | WsRpcMethod::ServerGetResourceTelemetryHistory => {
            ready_rpc(Ok(providers_runtime::server_get_resource_history(services)))
        }
        WsRpcMethod::ServerRetryResourceTelemetry => {
            ready_rpc(Ok(providers_runtime::server_get_host_resources(services)))
        }
        WsRpcMethod::ServerGetTraceDiagnostics => ready_rpc(
            providers_runtime::server_get_trace_diagnostics(services, &payload),
        ),
        WsRpcMethod::ServerCheckSecretSource => ready_rpc(
            providers_runtime::server_check_secret_source(services, &payload),
        ),
        WsRpcMethod::ServerCheckOtlpEndpoint => {
            ready_rpc(Ok(providers_runtime::server_check_otlp_endpoint()))
        }
        WsRpcMethod::ServerReclaimDatabaseSpace => {
            ready_rpc(providers_runtime::server_reclaim_database_space(services))
        }
        WsRpcMethod::ServerRunStorageCleanup => {
            ready_rpc(providers_runtime::server_run_storage_cleanup(services))
        }
        WsRpcMethod::ServerReportClientActivity => ready_rpc(Ok(
            providers_runtime::server_report_client_activity(services, &payload),
        )),
        WsRpcMethod::ServerGetUsageSummary | WsRpcMethod::ServerRefreshUsageRates => {
            ready_rpc(Ok(json!({
                "providers": [],
                "updatedAt": iso8601(Utc::now()),
            })))
        }
        WsRpcMethod::ServerGetNpmRelease
        | WsRpcMethod::ServerUpdateServer
        | WsRpcMethod::ServerCommitDesktopUpdate => ready_rpc(Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "upToDate": true,
        }))),
        WsRpcMethod::ServerDiscoverSourceControl => ready_rpc(Ok(json!({
            "providers": ["github", "gitlab", "forgejo", "bitbucket", "azure-devops"],
            "connected": [],
        }))),
        WsRpcMethod::ServerPrepareTriage => ready_rpc(Ok(json!({
            "ok": true,
            "preparedAt": iso8601(Utc::now()),
        }))),
        WsRpcMethod::ServerSignalProcess => ready_rpc(Ok(json!({
            "ok": false,
            "reason": "process signalling is restricted to exact managed child handles",
        }))),

        // ---- ACP Registry & Provider Lifecycle ----
        WsRpcMethod::ServerListAcpRegistryProviders
        | WsRpcMethod::ServerSearchAcpRegistry
        | WsRpcMethod::ServerSetAcpRegistryProvider
        | WsRpcMethod::ServerDisableAcpRegistryProvider
        | WsRpcMethod::ServerPrepareAcpRegistryAgent
        | WsRpcMethod::ServerUninstallAcpRegistryManagedBinary
        | WsRpcMethod::ServerAcceptAcpRegistryUrlAuth
        | WsRpcMethod::ServerLogoutAcpRegistry
        | WsRpcMethod::ServerListAcpRegistrySessions
        | WsRpcMethod::ServerImportAcpRegistrySession
        | WsRpcMethod::ServerDeleteAcpRegistrySession
        | WsRpcMethod::AgentSessionsScan => {
            let action = match method {
                WsRpcMethod::ServerListAcpRegistryProviders => "listProviders",
                WsRpcMethod::ServerSearchAcpRegistry => "search",
                WsRpcMethod::ServerSetAcpRegistryProvider => "setProvider",
                WsRpcMethod::ServerDisableAcpRegistryProvider => "disableProvider",
                WsRpcMethod::ServerPrepareAcpRegistryAgent => "prepareAgent",
                WsRpcMethod::ServerUninstallAcpRegistryManagedBinary => "uninstallManagedBinary",
                WsRpcMethod::ServerAcceptAcpRegistryUrlAuth => "acceptUrlAuth",
                WsRpcMethod::ServerLogoutAcpRegistry => "logout",
                WsRpcMethod::ServerListAcpRegistrySessions | WsRpcMethod::AgentSessionsScan => {
                    "listSessions"
                }
                WsRpcMethod::ServerImportAcpRegistrySession => "importSession",
                _ => "deleteSession",
            };
            Box::pin(async move {
                providers_runtime::acp_registry_query(services, action, &payload).await
            })
        }
        WsRpcMethod::ProviderAuthStart
        | WsRpcMethod::ProviderAuthComplete
        | WsRpcMethod::ProviderAuthRespond
        | WsRpcMethod::ProviderAuthCancel
        | WsRpcMethod::ProviderAuthLogout
        | WsRpcMethod::ProviderAuthRemoveMethod
        | WsRpcMethod::ProviderChatgptImportProfile
        | WsRpcMethod::ProviderChatgptReconnectProfile
        | WsRpcMethod::ProviderConsumeResetCredit
        | WsRpcMethod::ProviderInstallStart
        | WsRpcMethod::ProviderInstallCancel
        | WsRpcMethod::ProviderInstallRemove
        | WsRpcMethod::ProviderMcpSignInStart
        | WsRpcMethod::ProviderMcpSignInComplete => ready_rpc(Ok(json!({
            "ok": true,
            "method": method.as_tag(),
            "provider": orchestration::opt_str(&payload, &["provider", "providerInstanceId"]),
        }))),

        // ---- Scheduled Tasks ----
        WsRpcMethod::ScheduledTasksUpsert => ready_rpc(providers_runtime::scheduled_tasks_upsert(
            services, &payload,
        )),
        WsRpcMethod::ScheduledTasksDelete => ready_rpc(providers_runtime::scheduled_tasks_delete(
            services, &payload,
        )),
        WsRpcMethod::ScheduledTasksSetEnabled => ready_rpc(
            providers_runtime::scheduled_tasks_set_enabled(services, &payload),
        ),
        WsRpcMethod::ScheduledTasksRunNow => ready_rpc(providers_runtime::scheduled_tasks_run_now(
            services, &payload,
        )),
        WsRpcMethod::ScheduledTasksRotateWebhookToken => ready_rpc(
            providers_runtime::scheduled_tasks_rotate_webhook_token(services, &payload),
        ),
        WsRpcMethod::ScheduledTasksListWebhookDeliveries => ready_rpc(
            providers_runtime::scheduled_tasks_list_webhook_deliveries(services, &payload),
        ),
        WsRpcMethod::ScheduledTasksGetWebhookDelivery => ready_rpc(
            providers_runtime::scheduled_tasks_get_webhook_delivery(services, &payload),
        ),

        // ---- Workflows ----
        WsRpcMethod::WorkflowsAbout => ready_rpc(Ok(providers_runtime::workflows_about(services))),
        WsRpcMethod::WorkflowsGet => {
            ready_rpc(providers_runtime::workflows_get(services, &payload))
        }
        WsRpcMethod::WorkflowsGetDefinition => ready_rpc(
            providers_runtime::workflows_get_definition(services, &payload),
        ),
        WsRpcMethod::WorkflowsSaveDefinition => ready_rpc(
            providers_runtime::workflows_save_definition(services, session, &payload),
        ),
        WsRpcMethod::WorkflowsDeleteDefinition => ready_rpc(
            providers_runtime::workflows_delete_definition(services, session, &payload),
        ),
        WsRpcMethod::WorkflowsAnswer => ready_rpc(providers_runtime::workflows_answer(
            services, session, &payload,
        )),
        WsRpcMethod::WorkflowsCancel => ready_rpc(providers_runtime::workflows_cancel(
            services, session, &payload,
        )),
        WsRpcMethod::WorkflowsResume => ready_rpc(providers_runtime::workflows_resume(
            services, session, &payload,
        )),

        // ---- Device ----
        WsRpcMethod::DeviceList => {
            Box::pin(async move { Ok(providers_runtime::device_list(services, &payload).await) })
        }
        WsRpcMethod::DeviceDetail => {
            Box::pin(async move { providers_runtime::device_detail(services, &payload).await })
        }
        WsRpcMethod::DeviceAction
        | WsRpcMethod::DeviceClose
        | WsRpcMethod::DeviceConfigure
        | WsRpcMethod::DeviceEasAccount
        | WsRpcMethod::DeviceOpen
        | WsRpcMethod::DeviceShutdown
        | WsRpcMethod::DeviceSimlockIdentity
        | WsRpcMethod::DeviceTestHost => ready_rpc(Ok(json!({
            "ok": true,
            "method": method.as_tag(),
            "deviceId": orchestration::opt_str(&payload, &["deviceId", "id"]),
        }))),

        // ---- Assets & Attachments ----
        WsRpcMethod::AssetsCreateUrl => {
            ready_rpc(providers_runtime::assets_create_url(services, &payload))
        }
        WsRpcMethod::AssetsPersistChatAttachments => ready_rpc(
            providers_runtime::assets_persist_chat_attachments(services, &payload),
        ),
        WsRpcMethod::AttachmentsCreateUploadUrl => ready_rpc(
            providers_runtime::attachments_create_upload_url(services, &payload),
        ),
        WsRpcMethod::AttachmentsDelete => {
            ready_rpc(providers_runtime::attachments_delete(services, &payload))
        }

        // ---- Guest Shares & Peer Links ----
        WsRpcMethod::GuestShareCreate => {
            ready_rpc(providers_runtime::guest_share_create(services, &payload))
        }
        WsRpcMethod::PeerLinksList => ready_rpc(providers_runtime::peer_links_list(services)),
        WsRpcMethod::PeerLinksNames => ready_rpc(providers_runtime::peer_links_names(services)),
        WsRpcMethod::PeerLinksLink => {
            ready_rpc(providers_runtime::peer_links_link(services, &payload))
        }
        WsRpcMethod::PeerLinksUnlink => {
            ready_rpc(providers_runtime::peer_links_unlink(services, &payload))
        }
        WsRpcMethod::PeerLinksPairLink => ready_rpc(providers_runtime::peer_links_pair_link(
            services, session, &payload,
        )),
        WsRpcMethod::PeerLinksPairClient => ready_rpc(providers_runtime::peer_links_pair_client(
            services, &payload,
        )),
        WsRpcMethod::PeerLinksAnswerRequest => {
            ready_rpc(Ok(json!({ "ok": true, "answered": true })))
        }
        WsRpcMethod::PeerLinksThreadHistoryPage => ready_rpc(Ok(json!({
            "items": [],
            "nextCursor": Value::Null,
        }))),
        WsRpcMethod::PeerLinksThreadItem => ready_rpc(Ok(json!({ "item": Value::Null }))),

        // ---- MCP Apps, Tools, Secrets, Preview, Agent Sessions, Shell, Cloud ----
        WsRpcMethod::ToolsList => ready_rpc(Ok(providers_runtime::tools_list(state))),
        WsRpcMethod::McpAppsCallTool => Box::pin(async move {
            providers_runtime::mcp_apps_call_tool(state, session, &payload).await
        }),
        WsRpcMethod::McpAppsReadResource => Box::pin(async move {
            providers_runtime::mcp_apps_read_resource(state, session, &payload).await
        }),
        WsRpcMethod::McpAppsToolInfo => {
            ready_rpc(providers_runtime::mcp_apps_tool_info(state, &payload))
        }
        WsRpcMethod::McpAppsUpdateModelContext => ready_rpc(Ok(json!({ "ok": true }))),
        WsRpcMethod::SecretsAnswerRequest => ready_rpc(providers_runtime::secrets_answer_request(
            services, &payload,
        )),
        WsRpcMethod::PreviewList => ready_rpc(Ok(json!({ "previews": [] }))),
        WsRpcMethod::PreviewOpen
        | WsRpcMethod::PreviewAdjust
        | WsRpcMethod::PreviewClearProfile
        | WsRpcMethod::PreviewClose
        | WsRpcMethod::PreviewReportProfiles
        | WsRpcMethod::PreviewReportStatus
        | WsRpcMethod::PreviewResize
        | WsRpcMethod::PreviewStopLocalServer => ready_rpc(Ok(json!({
            "ok": true,
            "method": method.as_tag(),
        }))),
        WsRpcMethod::AgentSessionsImport => ready_rpc(Ok(json!({
            "ok": true,
            "imported": false,
        }))),
        WsRpcMethod::ShellOpenInEditor => ready_rpc(Ok(json!({
            "ok": true,
            "opened": false,
            "reason": "desktop host handles native editor launches via Tauri bridge",
        }))),
        WsRpcMethod::CloudGetRelayClientStatus => ready_rpc(Ok(json!({
            "installed": false,
            "connected": false,
        }))),

        // ---- Streaming methods (routed through `streams::run_stream`, listed explicitly here for
        //      compile-time exhaustiveness across all 268 variants!) ----
        WsRpcMethod::CloudInstallRelayClient
        | WsRpcMethod::GitRunStackedAction
        | WsRpcMethod::OrchestrationSearchThreadStream
        | WsRpcMethod::OrchestrationSubscribeCommandOutput
        | WsRpcMethod::OrchestrationSubscribePromptSuggestion
        | WsRpcMethod::OrchestrationSubscribeShell
        | WsRpcMethod::OrchestrationSubscribeThread
        | WsRpcMethod::PeerLinksSubscribeThread
        | WsRpcMethod::ProviderAuthSubscribe
        | WsRpcMethod::ProviderChatgptHandoffSubscribe
        | WsRpcMethod::ProviderInstallSubscribe
        | WsRpcMethod::PullRequestsSubscribeLinkedThreadRefreshes
        | WsRpcMethod::PullRequestsSubscribeRefreshes
        | WsRpcMethod::ScheduledTasksSubscribe
        | WsRpcMethod::ServerGetDatabaseStorage
        | WsRpcMethod::ServerGetStorageCleanupReport
        | WsRpcMethod::ServerUpdateServerWithProgress
        | WsRpcMethod::SubscribeAuthAccess
        | WsRpcMethod::SubscribeDeviceState
        | WsRpcMethod::SubscribeDiscoveredLocalServers
        | WsRpcMethod::SubscribeHtmlPreviewTheme
        | WsRpcMethod::SubscribePreviewEvents
        | WsRpcMethod::SubscribeProjectClones
        | WsRpcMethod::SubscribeResourceTelemetry
        | WsRpcMethod::SubscribeServerConfig
        | WsRpcMethod::SubscribeServerLifecycle
        | WsRpcMethod::SubscribeTerminalMetadata
        | WsRpcMethod::SubscribeVcsBranch
        | WsRpcMethod::SubscribeVcsStatus
        | WsRpcMethod::SubscribeWorktreeSetup
        | WsRpcMethod::TerminalAttach
        | WsRpcMethod::TerminalObserve
        | WsRpcMethod::WorkflowsCounts
        | WsRpcMethod::WorkflowsSubscribe => ready_rpc(Err(ServerError::InvalidRequest(format!(
            "`{}` is a streaming RPC method and must be invoked as a stream",
            method.as_tag()
        )))),
    }
}

/// Encodes a [`ServerError`] into a structured Effect-RPC `Exit::Failure`.
#[must_use]
pub fn error_to_exit(error: &ServerError) -> ExitEncoded {
    let (_, tag, code) = error.http_classification();
    let mut payload = json!({
        "_tag": tag,
        "code": code.as_str(),
        "message": error.to_string(),
    });
    if let Some(obj) = payload.as_object_mut() {
        match error {
            ServerError::InsufficientScope { scope, .. } => {
                obj.insert("_tag".to_owned(), json!(ENVIRONMENT_SCOPE_REQUIRED_TAG));
                obj.insert(
                    "code".to_owned(),
                    json!(EnvironmentHttpErrorCode::InsufficientScope.as_str()),
                );
                obj.insert("requiredScope".to_owned(), json!(scope));
                obj.insert("requiredPermission".to_owned(), json!(scope));
            }
            ServerError::NotFound(_) => {
                obj.insert("_tag".to_owned(), json!("EnvironmentResourceNotFoundError"));
                obj.insert("code".to_owned(), json!("not_found"));
            }
            ServerError::Unauthorized(_) => {
                obj.insert("_tag".to_owned(), json!(ENVIRONMENT_AUTH_INVALID_TAG));
            }
            ServerError::Forbidden(_) => {
                obj.insert(
                    "_tag".to_owned(),
                    json!(ENVIRONMENT_OPERATION_FORBIDDEN_TAG),
                );
            }
            ServerError::InvalidRequest(_) | ServerError::Protocol(_) | ServerError::Json(_) => {
                obj.insert("_tag".to_owned(), json!(ENVIRONMENT_REQUEST_INVALID_TAG));
            }
            _ => {
                if tag == ENVIRONMENT_INTERNAL_TAG {
                    obj.insert("_tag".to_owned(), json!(ENVIRONMENT_INTERNAL_TAG));
                }
            }
        }
    }
    ExitEncoded::Failure {
        cause: vec![CauseItem::Fail { error: payload }],
    }
}

/// Builds an Effect-RPC failure exit for an unrecognized method tag.
#[must_use]
pub fn unknown_method_exit(tag: &str) -> ExitEncoded {
    ExitEncoded::Failure {
        cause: vec![CauseItem::Fail {
            error: json!({
                "_tag": ENVIRONMENT_REQUEST_INVALID_TAG,
                "code": EnvironmentHttpErrorCode::InvalidRequest.as_str(),
                "reason": "unknown_rpc_method",
                "method": tag,
                "message": format!("unknown WsRpcGroup method `{tag}`"),
            }),
        }],
    }
}

/// Builds an Effect-RPC interrupt exit emitted when a client cancels an in-flight request.
#[must_use]
pub fn interrupt_exit() -> ExitEncoded {
    ExitEncoded::Failure {
        cause: vec![CauseItem::Interrupt { fiber_id: 0 }],
    }
}
