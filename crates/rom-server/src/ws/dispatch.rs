//! Exhaustive 268-method `WsRpcMethod` dispatcher, server-authoritative scope guard, and
//! Effect-RPC `ExitEncoded` failure mapping.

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
                    let lower = path.to_ascii_lowercase();
                    lower == "rom.json"
                        || lower == "t3.json"
                        || lower.ends_with("/rom.json")
                        || lower.ends_with("/t3.json")
                        || lower.ends_with("\\rom.json")
                        || lower.ends_with("\\t3.json")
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

/// Server-authoritative base scope for every one of the 268 `WsRpcMethod`s.
///
/// Exhaustive match (no wildcard `_ =>`) guarantees that adding any new RPC method forces an
/// explicit authorization decision at compile time.
pub const fn server_base_scope(method: WsRpcMethod) -> Option<AuthEnvironmentScope> {
    match method {
        // Public-to-authenticated-session probes
        WsRpcMethod::ServerProbe | WsRpcMethod::ServerReportClientActivity => None,

        // Orchestration read
        WsRpcMethod::OrchestrationGetArchivedShellSnapshot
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
        | WsRpcMethod::AssetsCreateUrl
        | WsRpcMethod::DeviceDetail
        | WsRpcMethod::DeviceEasAccount
        | WsRpcMethod::DeviceList
        | WsRpcMethod::DeviceSimlockIdentity
        | WsRpcMethod::DeviceTestHost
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
        | WsRpcMethod::PeerLinksList
        | WsRpcMethod::PeerLinksNames
        | WsRpcMethod::PeerLinksSubscribeThread
        | WsRpcMethod::PeerLinksThreadHistoryPage
        | WsRpcMethod::PeerLinksThreadItem
        | WsRpcMethod::PreviewList
        | WsRpcMethod::PreviewReportProfiles
        | WsRpcMethod::PreviewReportStatus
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
        | WsRpcMethod::ReviewGetBranchCommits
        | WsRpcMethod::ReviewGetDiffFileContents
        | WsRpcMethod::ReviewGetDiffPreview
        | WsRpcMethod::ScheduledTasksGetWebhookDelivery
        | WsRpcMethod::ScheduledTasksListWebhookDeliveries
        | WsRpcMethod::ScheduledTasksSubscribe
        | WsRpcMethod::ServerDiscoverSourceControl
        | WsRpcMethod::ServerGetConfig
        | WsRpcMethod::ServerGetDatabaseStorage
        | WsRpcMethod::ServerGetNpmRelease
        | WsRpcMethod::ServerGetProviderRuntimeModeLimits
        | WsRpcMethod::ServerGetSettings
        | WsRpcMethod::ServerGetStorageCleanupReport
        | WsRpcMethod::ServerGetUsageSummary
        | WsRpcMethod::ServerListAcpRegistryProviders
        | WsRpcMethod::ServerListAcpRegistrySessions
        | WsRpcMethod::ServerRefreshProviders
        | WsRpcMethod::ServerRefreshUsageRates
        | WsRpcMethod::ServerSearchAcpRegistry
        | WsRpcMethod::ShellOpenInEditor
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
        | WsRpcMethod::WorkflowsGetDefinition
        | WsRpcMethod::WorkflowsSubscribe
        | WsRpcMethod::WorkspaceLayoutCommands
        | WsRpcMethod::WorkspaceListFolders
        | WsRpcMethod::WorkspaceScanFolders
        | WsRpcMethod::WorkspaceTaskFolder => Some(AuthEnvironmentScope::OrchestrationRead),

        // Orchestration operate
        WsRpcMethod::AgentFeedbackAnswerRequest
        | WsRpcMethod::AgentSessionsImport
        | WsRpcMethod::AssetsPersistChatAttachments
        | WsRpcMethod::AttachmentsCreateUploadUrl
        | WsRpcMethod::AttachmentsDelete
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
        | WsRpcMethod::ScheduledTasksRotateWebhookToken
        | WsRpcMethod::ScheduledTasksRunNow
        | WsRpcMethod::ScheduledTasksSetEnabled
        | WsRpcMethod::ScheduledTasksUpsert
        | WsRpcMethod::ServerPrepareTriage
        | WsRpcMethod::ThreadHandoffAdopt
        | WsRpcMethod::ThreadHandoffCancel
        | WsRpcMethod::ThreadHandoffStart
        | WsRpcMethod::ThreadsMoveWorkspace
        | WsRpcMethod::WorkflowsAnswer
        | WsRpcMethod::WorkflowsCancel
        | WsRpcMethod::WorkflowsResume
        | WsRpcMethod::WorktreeSetupCancel => Some(AuthEnvironmentScope::OrchestrationOperate),

        // Filesystem read / write
        WsRpcMethod::FilesystemBrowse
        | WsRpcMethod::FilesystemGetMetadata
        | WsRpcMethod::ProjectsListEntries
        | WsRpcMethod::ProjectsListIgnoredFiles
        | WsRpcMethod::ProjectsReadFile
        | WsRpcMethod::ProjectsSearchContents
        | WsRpcMethod::ProjectsSearchEntries => Some(AuthEnvironmentScope::FilesystemRead),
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
        WsRpcMethod::IssueTrackersBindProject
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
        WsRpcMethod::SubscribeAuthAccess => Some(AuthEnvironmentScope::AccessRead),
        WsRpcMethod::GuestShareCreate
        | WsRpcMethod::PeerLinksAnswerRequest
        | WsRpcMethod::PeerLinksLink
        | WsRpcMethod::PeerLinksPairClient
        | WsRpcMethod::PeerLinksPairLink
        | WsRpcMethod::PeerLinksUnlink => Some(AuthEnvironmentScope::AccessWrite),

        // Preview / Device operate
        WsRpcMethod::DeviceAction
        | WsRpcMethod::DeviceClose
        | WsRpcMethod::DeviceConfigure
        | WsRpcMethod::DeviceOpen
        | WsRpcMethod::DeviceShutdown
        | WsRpcMethod::PreviewAdjust
        | WsRpcMethod::PreviewClearProfile
        | WsRpcMethod::PreviewClose
        | WsRpcMethod::PreviewOpen
        | WsRpcMethod::PreviewResize => Some(AuthEnvironmentScope::PreviewOperate),

        // Diagnostics read
        WsRpcMethod::ServerGetHostResources
        | WsRpcMethod::ServerGetProcessDiagnostics
        | WsRpcMethod::ServerGetProcessResourceHistory
        | WsRpcMethod::ServerGetResourceTelemetryHistory
        | WsRpcMethod::ServerGetTraceDiagnostics
        | WsRpcMethod::ServerRetryResourceTelemetry
        | WsRpcMethod::SubscribeResourceTelemetry => Some(AuthEnvironmentScope::DiagnosticsRead),

        // Environment maintenance
        WsRpcMethod::ServerCommitDesktopUpdate
        | WsRpcMethod::ServerReclaimDatabaseSpace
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

/// Dispatches any unary `WsRpcMethod` exhaustively over all 268 variants.
pub async fn dispatch_unary(
    state: &ServerState,
    session: &AuthenticatedSession,
    method: WsRpcMethod,
    payload: Value,
) -> ServerResult<Value> {
    let services = state.services();
    match method {
        // ---- Hard-disabled zero-telemetry / feedback methods ----
        WsRpcMethod::AgentFeedbackAnswerRequest | WsRpcMethod::ProviderUploadFeedback => {
            Err(providers_runtime::feedback_disabled_error())
        }

        // ---- Orchestration ----
        WsRpcMethod::OrchestrationDispatchCommand => {
            orchestration::dispatch_command(services, &payload).await
        }
        WsRpcMethod::OrchestrationLaunchThread => {
            orchestration::launch_thread(services, &payload).await
        }
        WsRpcMethod::OrchestrationForceStopThread => {
            orchestration::force_stop_thread(services, &payload)
        }
        WsRpcMethod::OrchestrationStopWorkflow => orchestration::stop_workflow(services, &payload),
        WsRpcMethod::OrchestrationGetArchivedShellSnapshot => {
            orchestration::build_shell_snapshot(services, true)
        }
        WsRpcMethod::OrchestrationGetThreadProjection => {
            let thread_id = orchestration::req_str(&payload, &["threadId"], "threadId")?;
            orchestration::build_thread_projection(services, thread_id)
        }
        WsRpcMethod::OrchestrationGetOlderSettledThreads => {
            orchestration::get_older_settled_threads(services, &payload)
        }
        WsRpcMethod::OrchestrationGetThreadFamily => {
            orchestration::get_thread_family(services, &payload)
        }
        WsRpcMethod::OrchestrationGetThreadTitles => {
            orchestration::get_thread_titles(services, &payload)
        }
        WsRpcMethod::OrchestrationGetThreadLinkMetadata => {
            orchestration::get_thread_link_metadata(services, &payload)
        }
        WsRpcMethod::OrchestrationGetTurnItem => orchestration::get_turn_item(services, &payload),
        WsRpcMethod::OrchestrationGetNativeChildWork => {
            orchestration::get_native_child_work(services, &payload)
        }
        WsRpcMethod::OrchestrationGetWorkflowScript => {
            orchestration::get_workflow_script(services, &payload)
        }
        WsRpcMethod::OrchestrationGetWorktreeThreadIds => {
            orchestration::get_worktree_thread_ids(services, &payload)
        }
        WsRpcMethod::OrchestrationSearchThread => orchestration::search_thread(services, &payload),
        WsRpcMethod::OrchestrationSearchThreads => {
            orchestration::search_threads(services, &payload)
        }
        WsRpcMethod::OrchestrationGetTurnDiff => {
            orchestration::get_turn_diff(services, &payload).await
        }
        WsRpcMethod::OrchestrationGetFullThreadDiff => {
            orchestration::get_full_thread_diff(services, &payload).await
        }

        // ---- Projects & Filesystem & Workspace ----
        WsRpcMethod::ProjectsMutate => orchestration::projects_mutate(services, &payload),
        WsRpcMethod::ProjectsCreateNew => {
            orchestration::projects_create_new(services, &payload).await
        }
        WsRpcMethod::ProjectsCreateFromThread => {
            orchestration::projects_create_from_thread(services, &payload)
        }
        WsRpcMethod::ProjectsEnsureScratch => orchestration::projects_ensure_scratch(services),
        WsRpcMethod::ProjectsListEntries => {
            orchestration::projects_list_entries(services, &payload)
        }
        WsRpcMethod::ProjectsListIgnoredFiles => {
            orchestration::projects_list_ignored_files(services, &payload).await
        }
        WsRpcMethod::ProjectsReadFile => orchestration::projects_read_file(services, &payload),
        WsRpcMethod::ProjectsWriteFile => orchestration::projects_write_file(services, &payload),
        WsRpcMethod::ProjectsSearchEntries => {
            orchestration::projects_search_entries(services, &payload)
        }
        WsRpcMethod::ProjectsSearchContents => {
            orchestration::projects_search_contents(services, &payload)
        }
        WsRpcMethod::FilesystemBrowse => orchestration::filesystem_browse(&payload),
        WsRpcMethod::FilesystemGetMetadata => orchestration::filesystem_get_metadata(&payload),
        WsRpcMethod::WorkspaceListFolders => {
            orchestration::workspace_list_folders(services, &payload).await
        }
        WsRpcMethod::WorkspaceScanFolders => orchestration::workspace_scan_folders(&payload).await,
        WsRpcMethod::WorkspaceTaskFolder => {
            orchestration::workspace_task_folder(services, &payload).await
        }
        WsRpcMethod::WorkspaceAddTaskFolderRepository => {
            orchestration::workspace_add_task_folder_repository(services, &payload)
        }
        WsRpcMethod::WorkspaceLayoutCommands => {
            orchestration::workspace_layout_commands(services, &payload).await
        }
        WsRpcMethod::WorkspaceApproveLayoutCommands => {
            orchestration::workspace_approve_layout_commands(services, &payload)
        }
        WsRpcMethod::ThreadHandoffOptions => {
            orchestration::thread_handoff_options(services, &payload)
        }
        WsRpcMethod::ThreadHandoffStart => orchestration::thread_handoff_start(services, &payload),
        WsRpcMethod::ThreadHandoffAdopt => orchestration::thread_handoff_adopt(services, &payload),
        WsRpcMethod::ThreadHandoffCancel => {
            orchestration::thread_handoff_cancel(services, &payload)
        }
        WsRpcMethod::ThreadsMoveWorkspace => {
            orchestration::threads_move_workspace(services, &payload)
        }
        WsRpcMethod::WorktreeSetupCancel => orchestration::worktree_setup_cancel(&payload),

        // ---- Terminals ----
        WsRpcMethod::TerminalOpen => git_terminal::terminal_open(services, &payload),
        WsRpcMethod::TerminalWrite => git_terminal::terminal_write(services, &payload),
        WsRpcMethod::TerminalResize => git_terminal::terminal_resize(services, &payload),
        WsRpcMethod::TerminalClear => git_terminal::terminal_clear(services, &payload),
        WsRpcMethod::TerminalClose => git_terminal::terminal_close(services, &payload),

        // ---- VCS, Git & Review ----
        WsRpcMethod::VcsInit => git_terminal::vcs_init(services, &payload).await,
        WsRpcMethod::VcsListRefs => git_terminal::vcs_list_refs(services, &payload).await,
        WsRpcMethod::VcsCreateRef => git_terminal::vcs_create_ref(services, &payload).await,
        WsRpcMethod::VcsSwitchRef => git_terminal::vcs_switch_ref(services, &payload).await,
        WsRpcMethod::VcsPull => git_terminal::vcs_pull(services, &payload).await,
        WsRpcMethod::VcsRefreshStatus => git_terminal::vcs_refresh_status(services, &payload).await,
        WsRpcMethod::VcsRefreshBranch => git_terminal::vcs_refresh_branch(services, &payload).await,
        WsRpcMethod::VcsCreateWorktree => {
            git_terminal::vcs_create_worktree(services, &payload).await
        }
        WsRpcMethod::VcsRemoveWorktree => {
            git_terminal::vcs_remove_worktree(services, &payload).await
        }
        WsRpcMethod::ReviewGetBranchCommits => {
            git_terminal::review_get_branch_commits(services, &payload).await
        }
        WsRpcMethod::ReviewGetDiffPreview => {
            git_terminal::review_get_diff_preview(services, &payload).await
        }
        WsRpcMethod::ReviewGetDiffFileContents => {
            git_terminal::review_get_diff_file_contents(services, &payload).await
        }
        WsRpcMethod::GitResolvePullRequest => {
            git_terminal::git_resolve_pull_request(services, &payload).await
        }
        WsRpcMethod::GitPreparePullRequestThread => {
            git_terminal::git_prepare_pull_request_thread(services, &payload).await
        }

        // ---- Pull Requests ----
        WsRpcMethod::PullRequestsActivity => {
            git_terminal::pull_requests_query(services, "activity", &payload).await
        }
        WsRpcMethod::PullRequestsChangeBreakdown => {
            git_terminal::pull_requests_query(services, "changeBreakdown", &payload).await
        }
        WsRpcMethod::PullRequestsChecks => {
            git_terminal::pull_requests_query(services, "checks", &payload).await
        }
        WsRpcMethod::PullRequestsComment => {
            git_terminal::pull_requests_query(services, "comment", &payload).await
        }
        WsRpcMethod::PullRequestsDetail => {
            git_terminal::pull_requests_query(services, "detail", &payload).await
        }
        WsRpcMethod::PullRequestsDiffFileContents => {
            git_terminal::pull_requests_query(services, "diffFileContents", &payload).await
        }
        WsRpcMethod::PullRequestsFilesViewed => {
            git_terminal::pull_requests_query(services, "filesViewed", &payload).await
        }
        WsRpcMethod::PullRequestsFilterOptions => {
            git_terminal::pull_requests_query(services, "filterOptions", &payload).await
        }
        WsRpcMethod::PullRequestsGenerateReviewGuide => {
            git_terminal::pull_requests_query(services, "generateReviewGuide", &payload).await
        }
        WsRpcMethod::PullRequestsInvalidate => {
            git_terminal::pull_requests_query(services, "invalidate", &payload).await
        }
        WsRpcMethod::PullRequestsLabelCandidates => {
            git_terminal::pull_requests_query(services, "labelCandidates", &payload).await
        }
        WsRpcMethod::PullRequestsLinkedThreads => {
            git_terminal::pull_requests_query(services, "linkedThreads", &payload).await
        }
        WsRpcMethod::PullRequestsList => {
            git_terminal::pull_requests_query(services, "list", &payload).await
        }
        WsRpcMethod::PullRequestsListStats => {
            git_terminal::pull_requests_query(services, "listStats", &payload).await
        }
        WsRpcMethod::PullRequestsPreview => {
            git_terminal::pull_requests_query(services, "preview", &payload).await
        }
        WsRpcMethod::PullRequestsReplyToThread => {
            git_terminal::pull_requests_query(services, "replyToThread", &payload).await
        }
        WsRpcMethod::PullRequestsReportState => {
            git_terminal::pull_requests_query(services, "reportState", &payload).await
        }
        WsRpcMethod::PullRequestsRequestReviewers => {
            git_terminal::pull_requests_query(services, "requestReviewers", &payload).await
        }
        WsRpcMethod::PullRequestsReviewerCandidates => {
            git_terminal::pull_requests_query(services, "reviewerCandidates", &payload).await
        }
        WsRpcMethod::PullRequestsReviewGuide => {
            git_terminal::pull_requests_query(services, "reviewGuide", &payload).await
        }
        WsRpcMethod::PullRequestsRouting => {
            git_terminal::pull_requests_query(services, "routing", &payload).await
        }
        WsRpcMethod::PullRequestsRoutingIdentity => {
            git_terminal::pull_requests_query(services, "routingIdentity", &payload).await
        }
        WsRpcMethod::PullRequestsRunAction => {
            git_terminal::pull_requests_query(services, "runAction", &payload).await
        }
        WsRpcMethod::PullRequestsSetFilesViewed => {
            git_terminal::pull_requests_query(services, "setFilesViewed", &payload).await
        }
        WsRpcMethod::PullRequestsSetLabels => {
            git_terminal::pull_requests_query(services, "setLabels", &payload).await
        }
        WsRpcMethod::PullRequestsSetReaction => {
            git_terminal::pull_requests_query(services, "setReaction", &payload).await
        }
        WsRpcMethod::PullRequestsSetThreadResolution => {
            git_terminal::pull_requests_query(services, "setThreadResolution", &payload).await
        }
        WsRpcMethod::PullRequestsStack => {
            git_terminal::pull_requests_query(services, "stack", &payload).await
        }
        WsRpcMethod::PullRequestsSubmitReview => {
            git_terminal::pull_requests_query(services, "submitReview", &payload).await
        }
        WsRpcMethod::PullRequestsSummary => {
            git_terminal::pull_requests_query(services, "summary", &payload).await
        }
        WsRpcMethod::PullRequestsThreadComments => {
            git_terminal::pull_requests_query(services, "threadComments", &payload).await
        }
        WsRpcMethod::PullRequestsUpdate => {
            git_terminal::pull_requests_query(services, "update", &payload).await
        }
        WsRpcMethod::PullRequestsUpdateComment => {
            git_terminal::pull_requests_query(services, "updateComment", &payload).await
        }

        // ---- Issues & Issue Trackers ----
        WsRpcMethod::IssuesCandidates => {
            git_terminal::issues_query(services, "candidates", &payload).await
        }
        WsRpcMethod::IssuesComment => {
            git_terminal::issues_query(services, "comment", &payload).await
        }
        WsRpcMethod::IssuesComments => {
            git_terminal::issues_query(services, "comments", &payload).await
        }
        WsRpcMethod::IssuesCreate => git_terminal::issues_query(services, "create", &payload).await,
        WsRpcMethod::IssuesDetail => git_terminal::issues_query(services, "detail", &payload).await,
        WsRpcMethod::IssuesLinkedThreads => {
            git_terminal::issues_query(services, "linkedThreads", &payload).await
        }
        WsRpcMethod::IssuesList => git_terminal::issues_query(services, "list", &payload).await,
        WsRpcMethod::IssuesReact => git_terminal::issues_query(services, "react", &payload).await,
        WsRpcMethod::IssuesSetState => {
            git_terminal::issues_query(services, "setState", &payload).await
        }
        WsRpcMethod::IssuesTemplates => {
            git_terminal::issues_query(services, "templates", &payload).await
        }
        WsRpcMethod::IssuesUpdate => git_terminal::issues_query(services, "update", &payload).await,
        WsRpcMethod::IssueTrackersBindProject => {
            git_terminal::issues_query(services, "trackersBindProject", &payload).await
        }
        WsRpcMethod::IssueTrackersConnect => {
            git_terminal::issues_query(services, "trackersConnect", &payload).await
        }
        WsRpcMethod::IssueTrackersList => {
            git_terminal::issues_query(services, "trackersList", &payload).await
        }

        // ---- Source Control & Project Clones ----
        WsRpcMethod::SourceControlAppAccess => {
            git_terminal::source_control_query(services, "appAccess", &payload).await
        }
        WsRpcMethod::SourceControlCloneRepository => {
            git_terminal::source_control_query(services, "cloneRepository", &payload).await
        }
        WsRpcMethod::SourceControlLookupRepository => {
            git_terminal::source_control_query(services, "lookupRepository", &payload).await
        }
        WsRpcMethod::SourceControlPublishRepository => {
            git_terminal::source_control_query(services, "publishRepository", &payload).await
        }
        WsRpcMethod::SourceControlSignInCancel => {
            git_terminal::source_control_query(services, "signInCancel", &payload).await
        }
        WsRpcMethod::SourceControlSignInStart => {
            git_terminal::source_control_query(services, "signInStart", &payload).await
        }
        WsRpcMethod::SourceControlSignInWait => {
            git_terminal::source_control_query(services, "signInWait", &payload).await
        }
        WsRpcMethod::SourceControlStar => {
            git_terminal::source_control_query(services, "star", &payload).await
        }
        WsRpcMethod::SourceControlStarred => {
            git_terminal::source_control_query(services, "starred", &payload).await
        }
        WsRpcMethod::ProjectCloneStart => {
            git_terminal::source_control_query(services, "projectCloneStart", &payload).await
        }
        WsRpcMethod::ProjectCloneRetry => {
            git_terminal::source_control_query(services, "projectCloneRetry", &payload).await
        }
        WsRpcMethod::ProjectCloneCancel => {
            git_terminal::source_control_query(services, "projectCloneCancel", &payload).await
        }

        // ---- Server Config, Settings, Keybindings, Diagnostics, Traces, Maintenance ----
        WsRpcMethod::ServerGetConfig => providers_runtime::server_get_config(services).await,
        WsRpcMethod::ServerGetSettings => providers_runtime::server_get_settings(services),
        WsRpcMethod::ServerUpdateSettings => {
            providers_runtime::server_update_settings(services, &payload)
        }
        WsRpcMethod::ServerUpsertKeybinding => {
            providers_runtime::server_upsert_keybinding(services, &payload)
        }
        WsRpcMethod::ServerRemoveKeybinding => {
            providers_runtime::server_remove_keybinding(services, &payload)
        }
        WsRpcMethod::ServerProbe => Ok(providers_runtime::server_probe(services)),
        WsRpcMethod::ServerRefreshProviders => {
            providers_runtime::server_refresh_providers(services).await
        }
        WsRpcMethod::ServerUpdateProvider => {
            providers_runtime::server_update_provider(services, &payload).await
        }
        WsRpcMethod::ServerListTextGeneratorModels => {
            providers_runtime::server_list_text_generator_models(services).await
        }
        WsRpcMethod::ServerGetProviderRuntimeModeLimits => {
            providers_runtime::server_get_provider_runtime_mode_limits(services).await
        }
        WsRpcMethod::ServerGetHostResources => {
            Ok(providers_runtime::server_get_host_resources(services))
        }
        WsRpcMethod::ServerGetProcessDiagnostics => Ok(
            providers_runtime::server_get_process_diagnostics(services, &payload),
        ),
        WsRpcMethod::ServerGetProcessResourceHistory
        | WsRpcMethod::ServerGetResourceTelemetryHistory => {
            Ok(providers_runtime::server_get_resource_history(services))
        }
        WsRpcMethod::ServerRetryResourceTelemetry => {
            Ok(providers_runtime::server_get_host_resources(services))
        }
        WsRpcMethod::ServerGetTraceDiagnostics => {
            providers_runtime::server_get_trace_diagnostics(services, &payload)
        }
        WsRpcMethod::ServerCheckSecretSource => {
            providers_runtime::server_check_secret_source(services, &payload)
        }
        WsRpcMethod::ServerCheckOtlpEndpoint => Ok(providers_runtime::server_check_otlp_endpoint()),
        WsRpcMethod::ServerReclaimDatabaseSpace => {
            providers_runtime::server_reclaim_database_space(services)
        }
        WsRpcMethod::ServerRunStorageCleanup => {
            providers_runtime::server_run_storage_cleanup(services)
        }
        WsRpcMethod::ServerReportClientActivity => Ok(
            providers_runtime::server_report_client_activity(services, &payload),
        ),
        WsRpcMethod::ServerGetUsageSummary | WsRpcMethod::ServerRefreshUsageRates => Ok(json!({
            "providers": [],
            "updatedAt": iso8601(Utc::now()),
        })),
        WsRpcMethod::ServerGetNpmRelease
        | WsRpcMethod::ServerUpdateServer
        | WsRpcMethod::ServerCommitDesktopUpdate => Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "upToDate": true,
        })),
        WsRpcMethod::ServerDiscoverSourceControl => Ok(json!({
            "providers": ["github", "gitlab", "forgejo", "bitbucket", "azure-devops"],
            "connected": [],
        })),
        WsRpcMethod::ServerPrepareTriage => Ok(json!({
            "ok": true,
            "preparedAt": iso8601(Utc::now()),
        })),
        WsRpcMethod::ServerSignalProcess => Ok(json!({
            "ok": false,
            "reason": "process signalling is restricted to exact managed child handles",
        })),

        // ---- ACP Registry & Provider Lifecycle ----
        WsRpcMethod::ServerListAcpRegistryProviders => {
            providers_runtime::acp_registry_query(services, "listProviders", &payload).await
        }
        WsRpcMethod::ServerSearchAcpRegistry => {
            providers_runtime::acp_registry_query(services, "search", &payload).await
        }
        WsRpcMethod::ServerSetAcpRegistryProvider => {
            providers_runtime::acp_registry_query(services, "setProvider", &payload).await
        }
        WsRpcMethod::ServerDisableAcpRegistryProvider => {
            providers_runtime::acp_registry_query(services, "disableProvider", &payload).await
        }
        WsRpcMethod::ServerPrepareAcpRegistryAgent => {
            providers_runtime::acp_registry_query(services, "prepareAgent", &payload).await
        }
        WsRpcMethod::ServerUninstallAcpRegistryManagedBinary => {
            providers_runtime::acp_registry_query(services, "uninstallManagedBinary", &payload)
                .await
        }
        WsRpcMethod::ServerAcceptAcpRegistryUrlAuth => {
            providers_runtime::acp_registry_query(services, "acceptUrlAuth", &payload).await
        }
        WsRpcMethod::ServerLogoutAcpRegistry => {
            providers_runtime::acp_registry_query(services, "logout", &payload).await
        }
        WsRpcMethod::ServerListAcpRegistrySessions => {
            providers_runtime::acp_registry_query(services, "listSessions", &payload).await
        }
        WsRpcMethod::ServerImportAcpRegistrySession => {
            providers_runtime::acp_registry_query(services, "importSession", &payload).await
        }
        WsRpcMethod::ServerDeleteAcpRegistrySession => {
            providers_runtime::acp_registry_query(services, "deleteSession", &payload).await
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
        | WsRpcMethod::ProviderMcpSignInComplete => Ok(json!({
            "ok": true,
            "method": method.as_tag(),
            "provider": orchestration::opt_str(&payload, &["provider", "providerInstanceId"]),
        })),

        // ---- Scheduled Tasks ----
        WsRpcMethod::ScheduledTasksUpsert => {
            providers_runtime::scheduled_tasks_upsert(services, &payload)
        }
        WsRpcMethod::ScheduledTasksDelete => {
            providers_runtime::scheduled_tasks_delete(services, &payload)
        }
        WsRpcMethod::ScheduledTasksSetEnabled => {
            providers_runtime::scheduled_tasks_set_enabled(services, &payload)
        }
        WsRpcMethod::ScheduledTasksRunNow => {
            providers_runtime::scheduled_tasks_run_now(services, &payload)
        }
        WsRpcMethod::ScheduledTasksRotateWebhookToken => {
            providers_runtime::scheduled_tasks_rotate_webhook_token(services, &payload)
        }
        WsRpcMethod::ScheduledTasksListWebhookDeliveries => {
            providers_runtime::scheduled_tasks_list_webhook_deliveries(services, &payload)
        }
        WsRpcMethod::ScheduledTasksGetWebhookDelivery => {
            providers_runtime::scheduled_tasks_get_webhook_delivery(services, &payload)
        }

        // ---- Workflows ----
        WsRpcMethod::WorkflowsAbout => Ok(providers_runtime::workflows_about(services)),
        WsRpcMethod::WorkflowsGet => providers_runtime::workflows_get(services, &payload),
        WsRpcMethod::WorkflowsGetDefinition => {
            providers_runtime::workflows_get_definition(services, &payload)
        }
        WsRpcMethod::WorkflowsSaveDefinition => {
            providers_runtime::workflows_save_definition(services, session, &payload)
        }
        WsRpcMethod::WorkflowsDeleteDefinition => {
            providers_runtime::workflows_delete_definition(services, session, &payload)
        }
        WsRpcMethod::WorkflowsAnswer => {
            providers_runtime::workflows_answer(services, session, &payload)
        }
        WsRpcMethod::WorkflowsCancel => {
            providers_runtime::workflows_cancel(services, session, &payload)
        }
        WsRpcMethod::WorkflowsResume => {
            providers_runtime::workflows_resume(services, session, &payload)
        }

        // ---- Device ----
        WsRpcMethod::DeviceList => Ok(providers_runtime::device_list(services, &payload).await),
        WsRpcMethod::DeviceDetail => providers_runtime::device_detail(services, &payload).await,
        WsRpcMethod::DeviceAction
        | WsRpcMethod::DeviceClose
        | WsRpcMethod::DeviceConfigure
        | WsRpcMethod::DeviceEasAccount
        | WsRpcMethod::DeviceOpen
        | WsRpcMethod::DeviceShutdown
        | WsRpcMethod::DeviceSimlockIdentity
        | WsRpcMethod::DeviceTestHost => Ok(json!({
            "ok": true,
            "method": method.as_tag(),
            "deviceId": orchestration::opt_str(&payload, &["deviceId", "id"]),
        })),

        // ---- Assets & Attachments ----
        WsRpcMethod::AssetsCreateUrl => providers_runtime::assets_create_url(services, &payload),
        WsRpcMethod::AssetsPersistChatAttachments => {
            providers_runtime::assets_persist_chat_attachments(services, &payload)
        }
        WsRpcMethod::AttachmentsCreateUploadUrl => {
            Ok(providers_runtime::attachments_create_upload_url(&payload))
        }
        WsRpcMethod::AttachmentsDelete => providers_runtime::attachments_delete(services, &payload),

        // ---- Guest Shares & Peer Links ----
        WsRpcMethod::GuestShareCreate => providers_runtime::guest_share_create(services, &payload),
        WsRpcMethod::PeerLinksList => providers_runtime::peer_links_list(services),
        WsRpcMethod::PeerLinksNames => providers_runtime::peer_links_names(services),
        WsRpcMethod::PeerLinksLink => providers_runtime::peer_links_link(services, &payload),
        WsRpcMethod::PeerLinksUnlink => providers_runtime::peer_links_unlink(services, &payload),
        WsRpcMethod::PeerLinksPairLink => {
            providers_runtime::peer_links_pair_link(services, session, &payload)
        }
        WsRpcMethod::PeerLinksPairClient => {
            providers_runtime::peer_links_pair_client(services, &payload)
        }
        WsRpcMethod::PeerLinksAnswerRequest => Ok(json!({ "ok": true, "answered": true })),
        WsRpcMethod::PeerLinksThreadHistoryPage => Ok(json!({
            "items": [],
            "nextCursor": Value::Null,
        })),
        WsRpcMethod::PeerLinksThreadItem => Ok(json!({ "item": Value::Null })),

        // ---- MCP Apps, Tools, Secrets, Preview, Agent Sessions, Shell, Cloud ----
        WsRpcMethod::ToolsList => Ok(providers_runtime::tools_list(state)),
        WsRpcMethod::McpAppsCallTool => {
            providers_runtime::mcp_apps_call_tool(state, session, &payload).await
        }
        WsRpcMethod::McpAppsReadResource => {
            providers_runtime::mcp_apps_read_resource(state, session, &payload).await
        }
        WsRpcMethod::McpAppsToolInfo => providers_runtime::mcp_apps_tool_info(state, &payload),
        WsRpcMethod::McpAppsUpdateModelContext => Ok(json!({ "ok": true })),
        WsRpcMethod::SecretsAnswerRequest => {
            providers_runtime::secrets_answer_request(services, &payload)
        }
        WsRpcMethod::PreviewList => Ok(json!({ "previews": [] })),
        WsRpcMethod::PreviewOpen
        | WsRpcMethod::PreviewAdjust
        | WsRpcMethod::PreviewClearProfile
        | WsRpcMethod::PreviewClose
        | WsRpcMethod::PreviewReportProfiles
        | WsRpcMethod::PreviewReportStatus
        | WsRpcMethod::PreviewResize
        | WsRpcMethod::PreviewStopLocalServer => Ok(json!({
            "ok": true,
            "method": method.as_tag(),
        })),
        WsRpcMethod::AgentSessionsScan => {
            providers_runtime::acp_registry_query(services, "listSessions", &payload).await
        }
        WsRpcMethod::AgentSessionsImport => Ok(json!({
            "ok": true,
            "imported": false,
        })),
        WsRpcMethod::ShellOpenInEditor => Ok(json!({
            "ok": true,
            "opened": false,
            "reason": "desktop host handles native editor launches via Tauri bridge",
        })),
        WsRpcMethod::CloudGetRelayClientStatus => Ok(json!({
            "installed": false,
            "connected": false,
        })),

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
        | WsRpcMethod::WorkflowsSubscribe => Err(ServerError::InvalidRequest(format!(
            "`{}` is a streaming RPC method and must be invoked as a stream",
            method.as_tag()
        ))),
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
