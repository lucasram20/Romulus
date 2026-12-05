//! Catalog of every `WsRpcGroup` method carried over the Effect-RPC `/ws` channel.
//!
//! Ground truth: `crates/rom-protocol/fixtures/rpc-golden/ws-rpc-catalog.json`, exported from
//! `packages/contracts/src/rpc.ts` (`WS_METHODS` -> `WsRpcGroup`). This module is the single
//! Rust-side authority for a method's wire tag, its stream shape, the domain that owns it, and the
//! static client-guarded scope a caller must hold before the server dispatches it.

use std::fmt;
use std::str::FromStr;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A functional family of `WsRpcGroup` methods.
///
/// Domains let handlers, logs, and metrics group the wire methods without re-deriving families from
/// tag prefixes at every call site. `OrchestrationV2`, `Speech`, and `Other` have no `/ws` methods
/// today (speech is served over `EnvironmentHttpApi`); they stay declared so the catalog covers the
/// whole contract surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RpcDomain {
    Server,
    Orchestration,
    OrchestrationV2,
    Project,
    Thread,
    Terminal,
    Vcs,
    Git,
    PullRequest,
    Issue,
    SourceControl,
    Provider,
    AcpRegistry,
    Auth,
    PeerLink,
    GuestShare,
    Preview,
    Device,
    Asset,
    Filesystem,
    Workspace,
    ScheduledTask,
    Workflow,
    McpApp,
    AgentSession,
    AgentTool,
    AgentFeedback,
    Review,
    Speech,
    Background,
    Keybindings,
    Editor,
    Other,
}

impl RpcDomain {
    /// Every domain, in declaration order.
    pub const ALL: &'static [RpcDomain] = &[
        Self::Server,
        Self::Orchestration,
        Self::OrchestrationV2,
        Self::Project,
        Self::Thread,
        Self::Terminal,
        Self::Vcs,
        Self::Git,
        Self::PullRequest,
        Self::Issue,
        Self::SourceControl,
        Self::Provider,
        Self::AcpRegistry,
        Self::Auth,
        Self::PeerLink,
        Self::GuestShare,
        Self::Preview,
        Self::Device,
        Self::Asset,
        Self::Filesystem,
        Self::Workspace,
        Self::ScheduledTask,
        Self::Workflow,
        Self::McpApp,
        Self::AgentSession,
        Self::AgentTool,
        Self::AgentFeedback,
        Self::Review,
        Self::Speech,
        Self::Background,
        Self::Keybindings,
        Self::Editor,
        Self::Other,
    ];

    /// The domain's stable lowerCamelCase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            RpcDomain::Server => "server",
            RpcDomain::Orchestration => "orchestration",
            RpcDomain::OrchestrationV2 => "orchestrationV2",
            RpcDomain::Project => "project",
            RpcDomain::Thread => "thread",
            RpcDomain::Terminal => "terminal",
            RpcDomain::Vcs => "vcs",
            RpcDomain::Git => "git",
            RpcDomain::PullRequest => "pullRequest",
            RpcDomain::Issue => "issue",
            RpcDomain::SourceControl => "sourceControl",
            RpcDomain::Provider => "provider",
            RpcDomain::AcpRegistry => "acpRegistry",
            RpcDomain::Auth => "auth",
            RpcDomain::PeerLink => "peerLink",
            RpcDomain::GuestShare => "guestShare",
            RpcDomain::Preview => "preview",
            RpcDomain::Device => "device",
            RpcDomain::Asset => "asset",
            RpcDomain::Filesystem => "filesystem",
            RpcDomain::Workspace => "workspace",
            RpcDomain::ScheduledTask => "scheduledTask",
            RpcDomain::Workflow => "workflow",
            RpcDomain::McpApp => "mcpApp",
            RpcDomain::AgentSession => "agentSession",
            RpcDomain::AgentTool => "agentTool",
            RpcDomain::AgentFeedback => "agentFeedback",
            RpcDomain::Review => "review",
            RpcDomain::Speech => "speech",
            RpcDomain::Background => "background",
            RpcDomain::Keybindings => "keybindings",
            RpcDomain::Editor => "editor",
            RpcDomain::Other => "other",
        }
    }
}

impl fmt::Display for RpcDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One `WsRpcGroup` method and its static wire shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WsRpcMethodSpec {
    /// The strongly typed method.
    pub method: WsRpcMethod,
    /// Exact wire tag, such as `orchestration.dispatchCommand`.
    pub tag: &'static str,
    /// Whether the method streams, so the server keeps sending chunks until the stream ends.
    pub is_stream: bool,
    /// Functional family the method belongs to.
    pub domain: RpcDomain,
    /// Scope a client must hold before the call is authorized, when the method is guarded.
    pub static_guarded_scope: Option<&'static str>,
}

/// A strongly typed `WsRpcGroup` method.
///
/// Variants are declared in the same order as [`ALL_WS_RPC_METHODS`]: a variant's own discriminant
/// indexes its row, and the fixture parity tests reject any drift between the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum WsRpcMethod {
    AgentFeedbackAnswerRequest,
    AgentSessionsImport,
    AgentSessionsScan,
    AssetsCreateUrl,
    AssetsPersistChatAttachments,
    AttachmentsCreateUploadUrl,
    AttachmentsDelete,
    CloudGetRelayClientStatus,
    CloudInstallRelayClient,
    DeviceAction,
    DeviceClose,
    DeviceConfigure,
    DeviceDetail,
    DeviceEasAccount,
    DeviceList,
    DeviceOpen,
    DeviceShutdown,
    DeviceSimlockIdentity,
    DeviceTestHost,
    FilesystemBrowse,
    FilesystemGetMetadata,
    GitPreparePullRequestThread,
    GitResolvePullRequest,
    GitRunStackedAction,
    GuestShareCreate,
    IssuesCandidates,
    IssuesComment,
    IssuesComments,
    IssuesCreate,
    IssuesDetail,
    IssuesLinkedThreads,
    IssuesList,
    IssuesReact,
    IssuesSetState,
    IssuesTemplates,
    IssuesUpdate,
    IssueTrackersBindProject,
    IssueTrackersConnect,
    IssueTrackersList,
    McpAppsCallTool,
    McpAppsReadResource,
    McpAppsToolInfo,
    McpAppsUpdateModelContext,
    OrchestrationDispatchCommand,
    OrchestrationForceStopThread,
    OrchestrationGetArchivedShellSnapshot,
    OrchestrationGetFullThreadDiff,
    OrchestrationGetNativeChildWork,
    OrchestrationGetOlderSettledThreads,
    OrchestrationGetThreadFamily,
    OrchestrationGetThreadLinkMetadata,
    OrchestrationGetThreadProjection,
    OrchestrationGetThreadTitles,
    OrchestrationGetTurnDiff,
    OrchestrationGetTurnItem,
    OrchestrationGetWorkflowScript,
    OrchestrationGetWorktreeThreadIds,
    OrchestrationLaunchThread,
    OrchestrationSearchThread,
    OrchestrationSearchThreads,
    OrchestrationSearchThreadStream,
    OrchestrationStopWorkflow,
    OrchestrationSubscribeCommandOutput,
    OrchestrationSubscribePromptSuggestion,
    OrchestrationSubscribeShell,
    OrchestrationSubscribeThread,
    PeerLinksAnswerRequest,
    PeerLinksLink,
    PeerLinksList,
    PeerLinksNames,
    PeerLinksPairClient,
    PeerLinksPairLink,
    PeerLinksSubscribeThread,
    PeerLinksThreadHistoryPage,
    PeerLinksThreadItem,
    PeerLinksUnlink,
    PreviewAdjust,
    PreviewClearProfile,
    PreviewClose,
    PreviewList,
    PreviewOpen,
    PreviewReportProfiles,
    PreviewReportStatus,
    PreviewResize,
    PreviewStopLocalServer,
    ProjectCloneCancel,
    ProjectCloneRetry,
    ProjectCloneStart,
    ProjectsCreateFromThread,
    ProjectsCreateNew,
    ProjectsEnsureScratch,
    ProjectsListEntries,
    ProjectsListIgnoredFiles,
    ProjectsMutate,
    ProjectsReadFile,
    ProjectsSearchContents,
    ProjectsSearchEntries,
    ProjectsWriteFile,
    ProviderAuthCancel,
    ProviderAuthComplete,
    ProviderAuthLogout,
    ProviderAuthRemoveMethod,
    ProviderAuthRespond,
    ProviderAuthStart,
    ProviderAuthSubscribe,
    ProviderChatgptHandoffSubscribe,
    ProviderChatgptImportProfile,
    ProviderChatgptReconnectProfile,
    ProviderConsumeResetCredit,
    ProviderInstallCancel,
    ProviderInstallRemove,
    ProviderInstallStart,
    ProviderInstallSubscribe,
    ProviderMcpSignInComplete,
    ProviderMcpSignInStart,
    ProviderUploadFeedback,
    PullRequestsActivity,
    PullRequestsChangeBreakdown,
    PullRequestsChecks,
    PullRequestsComment,
    PullRequestsDetail,
    PullRequestsDiffFileContents,
    PullRequestsFilesViewed,
    PullRequestsFilterOptions,
    PullRequestsGenerateReviewGuide,
    PullRequestsInvalidate,
    PullRequestsLabelCandidates,
    PullRequestsLinkedThreads,
    PullRequestsList,
    PullRequestsListStats,
    PullRequestsPreview,
    PullRequestsReplyToThread,
    PullRequestsReportState,
    PullRequestsRequestReviewers,
    PullRequestsReviewerCandidates,
    PullRequestsReviewGuide,
    PullRequestsRouting,
    PullRequestsRoutingIdentity,
    PullRequestsRunAction,
    PullRequestsSetFilesViewed,
    PullRequestsSetLabels,
    PullRequestsSetReaction,
    PullRequestsSetThreadResolution,
    PullRequestsStack,
    PullRequestsSubmitReview,
    PullRequestsSubscribeLinkedThreadRefreshes,
    PullRequestsSubscribeRefreshes,
    PullRequestsSummary,
    PullRequestsThreadComments,
    PullRequestsUpdate,
    PullRequestsUpdateComment,
    ReviewGetBranchCommits,
    ReviewGetDiffFileContents,
    ReviewGetDiffPreview,
    ScheduledTasksDelete,
    ScheduledTasksGetWebhookDelivery,
    ScheduledTasksListWebhookDeliveries,
    ScheduledTasksRotateWebhookToken,
    ScheduledTasksRunNow,
    ScheduledTasksSetEnabled,
    ScheduledTasksSubscribe,
    ScheduledTasksUpsert,
    SecretsAnswerRequest,
    ServerAcceptAcpRegistryUrlAuth,
    ServerCheckOtlpEndpoint,
    ServerCheckSecretSource,
    ServerCommitDesktopUpdate,
    ServerDeleteAcpRegistrySession,
    ServerDisableAcpRegistryProvider,
    ServerDiscoverSourceControl,
    ServerGetConfig,
    ServerGetDatabaseStorage,
    ServerGetHostResources,
    ServerGetNpmRelease,
    ServerGetProcessDiagnostics,
    ServerGetProcessResourceHistory,
    ServerGetProviderRuntimeModeLimits,
    ServerGetResourceTelemetryHistory,
    ServerGetSettings,
    ServerGetStorageCleanupReport,
    ServerGetTraceDiagnostics,
    ServerGetUsageSummary,
    ServerImportAcpRegistrySession,
    ServerListAcpRegistryProviders,
    ServerListAcpRegistrySessions,
    ServerListTextGeneratorModels,
    ServerLogoutAcpRegistry,
    ServerPrepareAcpRegistryAgent,
    ServerPrepareTriage,
    ServerProbe,
    ServerReclaimDatabaseSpace,
    ServerRefreshProviders,
    ServerRefreshUsageRates,
    ServerRemoveKeybinding,
    ServerReportClientActivity,
    ServerRetryResourceTelemetry,
    ServerRunStorageCleanup,
    ServerSearchAcpRegistry,
    ServerSetAcpRegistryProvider,
    ServerSignalProcess,
    ServerUninstallAcpRegistryManagedBinary,
    ServerUpdateProvider,
    ServerUpdateServer,
    ServerUpdateServerWithProgress,
    ServerUpdateSettings,
    ServerUpsertKeybinding,
    ShellOpenInEditor,
    SourceControlAppAccess,
    SourceControlCloneRepository,
    SourceControlLookupRepository,
    SourceControlPublishRepository,
    SourceControlSignInCancel,
    SourceControlSignInStart,
    SourceControlSignInWait,
    SourceControlStar,
    SourceControlStarred,
    SubscribeAuthAccess,
    SubscribeDeviceState,
    SubscribeDiscoveredLocalServers,
    SubscribeHtmlPreviewTheme,
    SubscribePreviewEvents,
    SubscribeProjectClones,
    SubscribeResourceTelemetry,
    SubscribeServerConfig,
    SubscribeServerLifecycle,
    SubscribeTerminalMetadata,
    SubscribeVcsBranch,
    SubscribeVcsStatus,
    SubscribeWorktreeSetup,
    TerminalAttach,
    TerminalClear,
    TerminalClose,
    TerminalObserve,
    TerminalOpen,
    TerminalResize,
    TerminalWrite,
    ThreadHandoffAdopt,
    ThreadHandoffCancel,
    ThreadHandoffOptions,
    ThreadHandoffStart,
    ThreadsMoveWorkspace,
    ToolsList,
    VcsCreateRef,
    VcsCreateWorktree,
    VcsInit,
    VcsListRefs,
    VcsPull,
    VcsRefreshBranch,
    VcsRefreshStatus,
    VcsRemoveWorktree,
    VcsSwitchRef,
    WorkflowsAbout,
    WorkflowsAnswer,
    WorkflowsCancel,
    WorkflowsCounts,
    WorkflowsDeleteDefinition,
    WorkflowsGet,
    WorkflowsGetDefinition,
    WorkflowsResume,
    WorkflowsSaveDefinition,
    WorkflowsSubscribe,
    WorkspaceAddTaskFolderRepository,
    WorkspaceApproveLayoutCommands,
    WorkspaceLayoutCommands,
    WorkspaceListFolders,
    WorkspaceScanFolders,
    WorkspaceTaskFolder,
    WorktreeSetupCancel,
}

/// Every `WsRpcGroup` method, in wire-tag order.
pub static ALL_WS_RPC_METHODS: &[WsRpcMethodSpec] = &[
    WsRpcMethodSpec {
        method: WsRpcMethod::AgentFeedbackAnswerRequest,
        tag: "agentFeedback.answerRequest",
        is_stream: false,
        domain: RpcDomain::AgentFeedback,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::AgentSessionsImport,
        tag: "agentSessions.import",
        is_stream: false,
        domain: RpcDomain::AgentSession,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::AgentSessionsScan,
        tag: "agentSessions.scan",
        is_stream: false,
        domain: RpcDomain::AgentSession,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::AssetsCreateUrl,
        tag: "assets.createUrl",
        is_stream: false,
        domain: RpcDomain::Asset,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::AssetsPersistChatAttachments,
        tag: "assets.persistChatAttachments",
        is_stream: false,
        domain: RpcDomain::Asset,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::AttachmentsCreateUploadUrl,
        tag: "attachments.createUploadUrl",
        is_stream: false,
        domain: RpcDomain::Asset,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::AttachmentsDelete,
        tag: "attachments.delete",
        is_stream: false,
        domain: RpcDomain::Asset,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::CloudGetRelayClientStatus,
        tag: "cloud.getRelayClientStatus",
        is_stream: false,
        domain: RpcDomain::Background,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::CloudInstallRelayClient,
        tag: "cloud.installRelayClient",
        is_stream: true,
        domain: RpcDomain::Background,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::DeviceAction,
        tag: "device.action",
        is_stream: false,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::DeviceClose,
        tag: "device.close",
        is_stream: false,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::DeviceConfigure,
        tag: "device.configure",
        is_stream: false,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::DeviceDetail,
        tag: "device.detail",
        is_stream: false,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::DeviceEasAccount,
        tag: "device.easAccount",
        is_stream: false,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::DeviceList,
        tag: "device.list",
        is_stream: false,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::DeviceOpen,
        tag: "device.open",
        is_stream: false,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::DeviceShutdown,
        tag: "device.shutdown",
        is_stream: false,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::DeviceSimlockIdentity,
        tag: "device.simlockIdentity",
        is_stream: false,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::DeviceTestHost,
        tag: "device.testHost",
        is_stream: false,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::FilesystemBrowse,
        tag: "filesystem.browse",
        is_stream: false,
        domain: RpcDomain::Filesystem,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::FilesystemGetMetadata,
        tag: "filesystem.getMetadata",
        is_stream: false,
        domain: RpcDomain::Filesystem,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::GitPreparePullRequestThread,
        tag: "git.preparePullRequestThread",
        is_stream: false,
        domain: RpcDomain::Git,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::GitResolvePullRequest,
        tag: "git.resolvePullRequest",
        is_stream: false,
        domain: RpcDomain::Git,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::GitRunStackedAction,
        tag: "git.runStackedAction",
        is_stream: true,
        domain: RpcDomain::Git,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::GuestShareCreate,
        tag: "guestShare.create",
        is_stream: false,
        domain: RpcDomain::GuestShare,
        static_guarded_scope: Some("access:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesCandidates,
        tag: "issues.candidates",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesComment,
        tag: "issues.comment",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesComments,
        tag: "issues.comments",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesCreate,
        tag: "issues.create",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesDetail,
        tag: "issues.detail",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesLinkedThreads,
        tag: "issues.linkedThreads",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesList,
        tag: "issues.list",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesReact,
        tag: "issues.react",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesSetState,
        tag: "issues.setState",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesTemplates,
        tag: "issues.templates",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssuesUpdate,
        tag: "issues.update",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssueTrackersBindProject,
        tag: "issueTrackers.bindProject",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: Some("settings:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssueTrackersConnect,
        tag: "issueTrackers.connect",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: Some("settings:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::IssueTrackersList,
        tag: "issueTrackers.list",
        is_stream: false,
        domain: RpcDomain::Issue,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::McpAppsCallTool,
        tag: "mcpApps.callTool",
        is_stream: false,
        domain: RpcDomain::McpApp,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::McpAppsReadResource,
        tag: "mcpApps.readResource",
        is_stream: false,
        domain: RpcDomain::McpApp,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::McpAppsToolInfo,
        tag: "mcpApps.toolInfo",
        is_stream: false,
        domain: RpcDomain::McpApp,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::McpAppsUpdateModelContext,
        tag: "mcpApps.updateModelContext",
        is_stream: false,
        domain: RpcDomain::McpApp,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationDispatchCommand,
        tag: "orchestration.dispatchCommand",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationForceStopThread,
        tag: "orchestration.forceStopThread",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetArchivedShellSnapshot,
        tag: "orchestration.getArchivedShellSnapshot",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetFullThreadDiff,
        tag: "orchestration.getFullThreadDiff",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetNativeChildWork,
        tag: "orchestration.getNativeChildWork",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetOlderSettledThreads,
        tag: "orchestration.getOlderSettledThreads",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetThreadFamily,
        tag: "orchestration.getThreadFamily",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetThreadLinkMetadata,
        tag: "orchestration.getThreadLinkMetadata",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetThreadProjection,
        tag: "orchestration.getThreadProjection",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetThreadTitles,
        tag: "orchestration.getThreadTitles",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetTurnDiff,
        tag: "orchestration.getTurnDiff",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetTurnItem,
        tag: "orchestration.getTurnItem",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetWorkflowScript,
        tag: "orchestration.getWorkflowScript",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationGetWorktreeThreadIds,
        tag: "orchestration.getWorktreeThreadIds",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationLaunchThread,
        tag: "orchestration.launchThread",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationSearchThread,
        tag: "orchestration.searchThread",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationSearchThreads,
        tag: "orchestration.searchThreads",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationSearchThreadStream,
        tag: "orchestration.searchThreadStream",
        is_stream: true,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationStopWorkflow,
        tag: "orchestration.stopWorkflow",
        is_stream: false,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationSubscribeCommandOutput,
        tag: "orchestration.subscribeCommandOutput",
        is_stream: true,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationSubscribePromptSuggestion,
        tag: "orchestration.subscribePromptSuggestion",
        is_stream: true,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationSubscribeShell,
        tag: "orchestration.subscribeShell",
        is_stream: true,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::OrchestrationSubscribeThread,
        tag: "orchestration.subscribeThread",
        is_stream: true,
        domain: RpcDomain::Orchestration,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PeerLinksAnswerRequest,
        tag: "peerLinks.answerRequest",
        is_stream: false,
        domain: RpcDomain::PeerLink,
        static_guarded_scope: Some("access:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PeerLinksLink,
        tag: "peerLinks.link",
        is_stream: false,
        domain: RpcDomain::PeerLink,
        static_guarded_scope: Some("access:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PeerLinksList,
        tag: "peerLinks.list",
        is_stream: false,
        domain: RpcDomain::PeerLink,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PeerLinksNames,
        tag: "peerLinks.names",
        is_stream: false,
        domain: RpcDomain::PeerLink,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PeerLinksPairClient,
        tag: "peerLinks.pairClient",
        is_stream: false,
        domain: RpcDomain::PeerLink,
        static_guarded_scope: Some("access:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PeerLinksPairLink,
        tag: "peerLinks.pairLink",
        is_stream: false,
        domain: RpcDomain::PeerLink,
        static_guarded_scope: Some("access:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PeerLinksSubscribeThread,
        tag: "peerLinks.subscribeThread",
        is_stream: true,
        domain: RpcDomain::PeerLink,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PeerLinksThreadHistoryPage,
        tag: "peerLinks.threadHistoryPage",
        is_stream: false,
        domain: RpcDomain::PeerLink,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PeerLinksThreadItem,
        tag: "peerLinks.threadItem",
        is_stream: false,
        domain: RpcDomain::PeerLink,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PeerLinksUnlink,
        tag: "peerLinks.unlink",
        is_stream: false,
        domain: RpcDomain::PeerLink,
        static_guarded_scope: Some("access:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PreviewAdjust,
        tag: "preview.adjust",
        is_stream: false,
        domain: RpcDomain::Preview,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PreviewClearProfile,
        tag: "preview.clearProfile",
        is_stream: false,
        domain: RpcDomain::Preview,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PreviewClose,
        tag: "preview.close",
        is_stream: false,
        domain: RpcDomain::Preview,
        static_guarded_scope: Some("preview:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PreviewList,
        tag: "preview.list",
        is_stream: false,
        domain: RpcDomain::Preview,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PreviewOpen,
        tag: "preview.open",
        is_stream: false,
        domain: RpcDomain::Preview,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PreviewReportProfiles,
        tag: "preview.reportProfiles",
        is_stream: false,
        domain: RpcDomain::Preview,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PreviewReportStatus,
        tag: "preview.reportStatus",
        is_stream: false,
        domain: RpcDomain::Preview,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PreviewResize,
        tag: "preview.resize",
        is_stream: false,
        domain: RpcDomain::Preview,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PreviewStopLocalServer,
        tag: "preview.stopLocalServer",
        is_stream: false,
        domain: RpcDomain::Preview,
        static_guarded_scope: Some("terminal:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectCloneCancel,
        tag: "projectClone.cancel",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectCloneRetry,
        tag: "projectClone.retry",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectCloneStart,
        tag: "projectClone.start",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectsCreateFromThread,
        tag: "projects.createFromThread",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectsCreateNew,
        tag: "projects.createNew",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectsEnsureScratch,
        tag: "projects.ensureScratch",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectsListEntries,
        tag: "projects.listEntries",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectsListIgnoredFiles,
        tag: "projects.listIgnoredFiles",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectsMutate,
        tag: "projects.mutate",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectsReadFile,
        tag: "projects.readFile",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectsSearchContents,
        tag: "projects.searchContents",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectsSearchEntries,
        tag: "projects.searchEntries",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProjectsWriteFile,
        tag: "projects.writeFile",
        is_stream: false,
        domain: RpcDomain::Project,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderAuthCancel,
        tag: "provider.auth.cancel",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderAuthComplete,
        tag: "provider.auth.complete",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderAuthLogout,
        tag: "provider.auth.logout",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderAuthRemoveMethod,
        tag: "provider.auth.removeMethod",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: Some("providers:manage"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderAuthRespond,
        tag: "provider.auth.respond",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderAuthStart,
        tag: "provider.auth.start",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderAuthSubscribe,
        tag: "provider.auth.subscribe",
        is_stream: true,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderChatgptHandoffSubscribe,
        tag: "provider.chatgpt.handoff.subscribe",
        is_stream: true,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderChatgptImportProfile,
        tag: "provider.chatgpt.import-profile",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderChatgptReconnectProfile,
        tag: "provider.chatgpt.reconnect-profile",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderConsumeResetCredit,
        tag: "provider.consumeResetCredit",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderInstallCancel,
        tag: "provider.install.cancel",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderInstallRemove,
        tag: "provider.install.remove",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderInstallStart,
        tag: "provider.install.start",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderInstallSubscribe,
        tag: "provider.install.subscribe",
        is_stream: true,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderMcpSignInComplete,
        tag: "provider.mcpSignIn.complete",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: Some("providers:manage"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderMcpSignInStart,
        tag: "provider.mcpSignIn.start",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: Some("providers:manage"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ProviderUploadFeedback,
        tag: "provider.uploadFeedback",
        is_stream: false,
        domain: RpcDomain::Provider,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsActivity,
        tag: "pullRequests.activity",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsChangeBreakdown,
        tag: "pullRequests.changeBreakdown",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsChecks,
        tag: "pullRequests.checks",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsComment,
        tag: "pullRequests.comment",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsDetail,
        tag: "pullRequests.detail",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsDiffFileContents,
        tag: "pullRequests.diffFileContents",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsFilesViewed,
        tag: "pullRequests.filesViewed",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsFilterOptions,
        tag: "pullRequests.filterOptions",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsGenerateReviewGuide,
        tag: "pullRequests.generateReviewGuide",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsInvalidate,
        tag: "pullRequests.invalidate",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsLabelCandidates,
        tag: "pullRequests.labelCandidates",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsLinkedThreads,
        tag: "pullRequests.linkedThreads",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsList,
        tag: "pullRequests.list",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsListStats,
        tag: "pullRequests.listStats",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsPreview,
        tag: "pullRequests.preview",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsReplyToThread,
        tag: "pullRequests.replyToThread",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsReportState,
        tag: "pullRequests.reportState",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsRequestReviewers,
        tag: "pullRequests.requestReviewers",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsReviewerCandidates,
        tag: "pullRequests.reviewerCandidates",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsReviewGuide,
        tag: "pullRequests.reviewGuide",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsRouting,
        tag: "pullRequests.routing",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsRoutingIdentity,
        tag: "pullRequests.routingIdentity",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsRunAction,
        tag: "pullRequests.runAction",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsSetFilesViewed,
        tag: "pullRequests.setFilesViewed",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsSetLabels,
        tag: "pullRequests.setLabels",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsSetReaction,
        tag: "pullRequests.setReaction",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsSetThreadResolution,
        tag: "pullRequests.setThreadResolution",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsStack,
        tag: "pullRequests.stack",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsSubmitReview,
        tag: "pullRequests.submitReview",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsSubscribeLinkedThreadRefreshes,
        tag: "pullRequests.subscribeLinkedThreadRefreshes",
        is_stream: true,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsSubscribeRefreshes,
        tag: "pullRequests.subscribeRefreshes",
        is_stream: true,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsSummary,
        tag: "pullRequests.summary",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsThreadComments,
        tag: "pullRequests.threadComments",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsUpdate,
        tag: "pullRequests.update",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::PullRequestsUpdateComment,
        tag: "pullRequests.updateComment",
        is_stream: false,
        domain: RpcDomain::PullRequest,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ReviewGetBranchCommits,
        tag: "review.getBranchCommits",
        is_stream: false,
        domain: RpcDomain::Review,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ReviewGetDiffFileContents,
        tag: "review.getDiffFileContents",
        is_stream: false,
        domain: RpcDomain::Review,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ReviewGetDiffPreview,
        tag: "review.getDiffPreview",
        is_stream: false,
        domain: RpcDomain::Review,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ScheduledTasksDelete,
        tag: "scheduledTasks.delete",
        is_stream: false,
        domain: RpcDomain::ScheduledTask,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ScheduledTasksGetWebhookDelivery,
        tag: "scheduledTasks.getWebhookDelivery",
        is_stream: false,
        domain: RpcDomain::ScheduledTask,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ScheduledTasksListWebhookDeliveries,
        tag: "scheduledTasks.listWebhookDeliveries",
        is_stream: false,
        domain: RpcDomain::ScheduledTask,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ScheduledTasksRotateWebhookToken,
        tag: "scheduledTasks.rotateWebhookToken",
        is_stream: false,
        domain: RpcDomain::ScheduledTask,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ScheduledTasksRunNow,
        tag: "scheduledTasks.runNow",
        is_stream: false,
        domain: RpcDomain::ScheduledTask,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ScheduledTasksSetEnabled,
        tag: "scheduledTasks.setEnabled",
        is_stream: false,
        domain: RpcDomain::ScheduledTask,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ScheduledTasksSubscribe,
        tag: "scheduledTasks.subscribe",
        is_stream: true,
        domain: RpcDomain::ScheduledTask,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ScheduledTasksUpsert,
        tag: "scheduledTasks.upsert",
        is_stream: false,
        domain: RpcDomain::ScheduledTask,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SecretsAnswerRequest,
        tag: "secrets.answerRequest",
        is_stream: false,
        domain: RpcDomain::Auth,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerAcceptAcpRegistryUrlAuth,
        tag: "server.acceptAcpRegistryUrlAuth",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerCheckOtlpEndpoint,
        tag: "server.checkOtlpEndpoint",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: Some("settings:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerCheckSecretSource,
        tag: "server.checkSecretSource",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: Some("settings:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerCommitDesktopUpdate,
        tag: "server.commitDesktopUpdate",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerDeleteAcpRegistrySession,
        tag: "server.deleteAcpRegistrySession",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerDisableAcpRegistryProvider,
        tag: "server.disableAcpRegistryProvider",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerDiscoverSourceControl,
        tag: "server.discoverSourceControl",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetConfig,
        tag: "server.getConfig",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetDatabaseStorage,
        tag: "server.getDatabaseStorage",
        is_stream: true,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetHostResources,
        tag: "server.getHostResources",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetNpmRelease,
        tag: "server.getNpmRelease",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetProcessDiagnostics,
        tag: "server.getProcessDiagnostics",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetProcessResourceHistory,
        tag: "server.getProcessResourceHistory",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetProviderRuntimeModeLimits,
        tag: "server.getProviderRuntimeModeLimits",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetResourceTelemetryHistory,
        tag: "server.getResourceTelemetryHistory",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetSettings,
        tag: "server.getSettings",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetStorageCleanupReport,
        tag: "server.getStorageCleanupReport",
        is_stream: true,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetTraceDiagnostics,
        tag: "server.getTraceDiagnostics",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerGetUsageSummary,
        tag: "server.getUsageSummary",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerImportAcpRegistrySession,
        tag: "server.importAcpRegistrySession",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerListAcpRegistryProviders,
        tag: "server.listAcpRegistryProviders",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerListAcpRegistrySessions,
        tag: "server.listAcpRegistrySessions",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerListTextGeneratorModels,
        tag: "server.listTextGeneratorModels",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: Some("settings:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerLogoutAcpRegistry,
        tag: "server.logoutAcpRegistry",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerPrepareAcpRegistryAgent,
        tag: "server.prepareAcpRegistryAgent",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerPrepareTriage,
        tag: "server.prepareTriage",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerProbe,
        tag: "server.probe",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerReclaimDatabaseSpace,
        tag: "server.reclaimDatabaseSpace",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: Some("environment:maintain"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerRefreshProviders,
        tag: "server.refreshProviders",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: Some("orchestration:read"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerRefreshUsageRates,
        tag: "server.refreshUsageRates",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerRemoveKeybinding,
        tag: "server.removeKeybinding",
        is_stream: false,
        domain: RpcDomain::Keybindings,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerReportClientActivity,
        tag: "server.reportClientActivity",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerRetryResourceTelemetry,
        tag: "server.retryResourceTelemetry",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerRunStorageCleanup,
        tag: "server.runStorageCleanup",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: Some("settings:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerSearchAcpRegistry,
        tag: "server.searchAcpRegistry",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerSetAcpRegistryProvider,
        tag: "server.setAcpRegistryProvider",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerSignalProcess,
        tag: "server.signalProcess",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerUninstallAcpRegistryManagedBinary,
        tag: "server.uninstallAcpRegistryManagedBinary",
        is_stream: false,
        domain: RpcDomain::AcpRegistry,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerUpdateProvider,
        tag: "server.updateProvider",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerUpdateServer,
        tag: "server.updateServer",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerUpdateServerWithProgress,
        tag: "server.updateServerWithProgress",
        is_stream: true,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerUpdateSettings,
        tag: "server.updateSettings",
        is_stream: false,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ServerUpsertKeybinding,
        tag: "server.upsertKeybinding",
        is_stream: false,
        domain: RpcDomain::Keybindings,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ShellOpenInEditor,
        tag: "shell.openInEditor",
        is_stream: false,
        domain: RpcDomain::Editor,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SourceControlAppAccess,
        tag: "sourceControl.appAccess",
        is_stream: false,
        domain: RpcDomain::SourceControl,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SourceControlCloneRepository,
        tag: "sourceControl.cloneRepository",
        is_stream: false,
        domain: RpcDomain::SourceControl,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SourceControlLookupRepository,
        tag: "sourceControl.lookupRepository",
        is_stream: false,
        domain: RpcDomain::SourceControl,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SourceControlPublishRepository,
        tag: "sourceControl.publishRepository",
        is_stream: false,
        domain: RpcDomain::SourceControl,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SourceControlSignInCancel,
        tag: "sourceControl.signInCancel",
        is_stream: false,
        domain: RpcDomain::SourceControl,
        static_guarded_scope: Some("settings:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SourceControlSignInStart,
        tag: "sourceControl.signInStart",
        is_stream: false,
        domain: RpcDomain::SourceControl,
        static_guarded_scope: Some("settings:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SourceControlSignInWait,
        tag: "sourceControl.signInWait",
        is_stream: false,
        domain: RpcDomain::SourceControl,
        static_guarded_scope: Some("settings:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SourceControlStar,
        tag: "sourceControl.star",
        is_stream: false,
        domain: RpcDomain::SourceControl,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SourceControlStarred,
        tag: "sourceControl.starred",
        is_stream: false,
        domain: RpcDomain::SourceControl,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeAuthAccess,
        tag: "subscribeAuthAccess",
        is_stream: true,
        domain: RpcDomain::Auth,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeDeviceState,
        tag: "subscribeDeviceState",
        is_stream: true,
        domain: RpcDomain::Device,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeDiscoveredLocalServers,
        tag: "subscribeDiscoveredLocalServers",
        is_stream: true,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeHtmlPreviewTheme,
        tag: "subscribeHtmlPreviewTheme",
        is_stream: true,
        domain: RpcDomain::Preview,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribePreviewEvents,
        tag: "subscribePreviewEvents",
        is_stream: true,
        domain: RpcDomain::Preview,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeProjectClones,
        tag: "subscribeProjectClones",
        is_stream: true,
        domain: RpcDomain::Project,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeResourceTelemetry,
        tag: "subscribeResourceTelemetry",
        is_stream: true,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeServerConfig,
        tag: "subscribeServerConfig",
        is_stream: true,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeServerLifecycle,
        tag: "subscribeServerLifecycle",
        is_stream: true,
        domain: RpcDomain::Server,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeTerminalMetadata,
        tag: "subscribeTerminalMetadata",
        is_stream: true,
        domain: RpcDomain::Terminal,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeVcsBranch,
        tag: "subscribeVcsBranch",
        is_stream: true,
        domain: RpcDomain::Vcs,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeVcsStatus,
        tag: "subscribeVcsStatus",
        is_stream: true,
        domain: RpcDomain::Vcs,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::SubscribeWorktreeSetup,
        tag: "subscribeWorktreeSetup",
        is_stream: true,
        domain: RpcDomain::Workspace,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::TerminalAttach,
        tag: "terminal.attach",
        is_stream: true,
        domain: RpcDomain::Terminal,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::TerminalClear,
        tag: "terminal.clear",
        is_stream: false,
        domain: RpcDomain::Terminal,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::TerminalClose,
        tag: "terminal.close",
        is_stream: false,
        domain: RpcDomain::Terminal,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::TerminalObserve,
        tag: "terminal.observe",
        is_stream: true,
        domain: RpcDomain::Terminal,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::TerminalOpen,
        tag: "terminal.open",
        is_stream: false,
        domain: RpcDomain::Terminal,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::TerminalResize,
        tag: "terminal.resize",
        is_stream: false,
        domain: RpcDomain::Terminal,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::TerminalWrite,
        tag: "terminal.write",
        is_stream: false,
        domain: RpcDomain::Terminal,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ThreadHandoffAdopt,
        tag: "threadHandoff.adopt",
        is_stream: false,
        domain: RpcDomain::Thread,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ThreadHandoffCancel,
        tag: "threadHandoff.cancel",
        is_stream: false,
        domain: RpcDomain::Thread,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ThreadHandoffOptions,
        tag: "threadHandoff.options",
        is_stream: false,
        domain: RpcDomain::Thread,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ThreadHandoffStart,
        tag: "threadHandoff.start",
        is_stream: false,
        domain: RpcDomain::Thread,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ThreadsMoveWorkspace,
        tag: "threads.moveWorkspace",
        is_stream: false,
        domain: RpcDomain::Thread,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::ToolsList,
        tag: "tools.list",
        is_stream: false,
        domain: RpcDomain::AgentTool,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::VcsCreateRef,
        tag: "vcs.createRef",
        is_stream: false,
        domain: RpcDomain::Vcs,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::VcsCreateWorktree,
        tag: "vcs.createWorktree",
        is_stream: false,
        domain: RpcDomain::Vcs,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::VcsInit,
        tag: "vcs.init",
        is_stream: false,
        domain: RpcDomain::Vcs,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::VcsListRefs,
        tag: "vcs.listRefs",
        is_stream: false,
        domain: RpcDomain::Vcs,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::VcsPull,
        tag: "vcs.pull",
        is_stream: false,
        domain: RpcDomain::Vcs,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::VcsRefreshBranch,
        tag: "vcs.refreshBranch",
        is_stream: false,
        domain: RpcDomain::Vcs,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::VcsRefreshStatus,
        tag: "vcs.refreshStatus",
        is_stream: false,
        domain: RpcDomain::Vcs,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::VcsRemoveWorktree,
        tag: "vcs.removeWorktree",
        is_stream: false,
        domain: RpcDomain::Vcs,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::VcsSwitchRef,
        tag: "vcs.switchRef",
        is_stream: false,
        domain: RpcDomain::Vcs,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkflowsAbout,
        tag: "workflows.about",
        is_stream: false,
        domain: RpcDomain::Workflow,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkflowsAnswer,
        tag: "workflows.answer",
        is_stream: false,
        domain: RpcDomain::Workflow,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkflowsCancel,
        tag: "workflows.cancel",
        is_stream: false,
        domain: RpcDomain::Workflow,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkflowsCounts,
        tag: "workflows.counts",
        is_stream: true,
        domain: RpcDomain::Workflow,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkflowsDeleteDefinition,
        tag: "workflows.deleteDefinition",
        is_stream: false,
        domain: RpcDomain::Workflow,
        static_guarded_scope: Some("terminal:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkflowsGet,
        tag: "workflows.get",
        is_stream: false,
        domain: RpcDomain::Workflow,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkflowsGetDefinition,
        tag: "workflows.getDefinition",
        is_stream: false,
        domain: RpcDomain::Workflow,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkflowsResume,
        tag: "workflows.resume",
        is_stream: false,
        domain: RpcDomain::Workflow,
        static_guarded_scope: Some("orchestration:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkflowsSaveDefinition,
        tag: "workflows.saveDefinition",
        is_stream: false,
        domain: RpcDomain::Workflow,
        static_guarded_scope: Some("terminal:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkflowsSubscribe,
        tag: "workflows.subscribe",
        is_stream: true,
        domain: RpcDomain::Workflow,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkspaceAddTaskFolderRepository,
        tag: "workspace.addTaskFolderRepository",
        is_stream: false,
        domain: RpcDomain::Workspace,
        static_guarded_scope: Some("source-control:write"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkspaceApproveLayoutCommands,
        tag: "workspace.approveLayoutCommands",
        is_stream: false,
        domain: RpcDomain::Workspace,
        static_guarded_scope: Some("terminal:operate"),
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkspaceLayoutCommands,
        tag: "workspace.layoutCommands",
        is_stream: false,
        domain: RpcDomain::Workspace,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkspaceListFolders,
        tag: "workspace.listFolders",
        is_stream: false,
        domain: RpcDomain::Workspace,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkspaceScanFolders,
        tag: "workspace.scanFolders",
        is_stream: false,
        domain: RpcDomain::Workspace,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorkspaceTaskFolder,
        tag: "workspace.taskFolder",
        is_stream: false,
        domain: RpcDomain::Workspace,
        static_guarded_scope: None,
    },
    WsRpcMethodSpec {
        method: WsRpcMethod::WorktreeSetupCancel,
        tag: "worktreeSetup.cancel",
        is_stream: false,
        domain: RpcDomain::Workspace,
        static_guarded_scope: None,
    },
];

impl WsRpcMethod {
    /// Every method, in wire-tag order.
    pub fn all() -> impl Iterator<Item = &'static WsRpcMethodSpec> {
        ALL_WS_RPC_METHODS.iter()
    }

    /// This method's catalog row.
    pub fn spec(self) -> &'static WsRpcMethodSpec {
        &ALL_WS_RPC_METHODS[usize::from(self as u16)]
    }

    /// Exact wire tag, such as `orchestration.dispatchCommand`.
    pub fn as_tag(self) -> &'static str {
        self.spec().tag
    }

    /// Looks a method up by its exact wire tag.
    pub fn from_tag(tag: &str) -> Option<Self> {
        ALL_WS_RPC_METHODS
            .iter()
            .find(|spec| spec.tag == tag)
            .map(|spec| spec.method)
    }

    /// Whether the method streams.
    pub fn is_stream(self) -> bool {
        self.spec().is_stream
    }

    /// Functional family the method belongs to.
    pub fn domain(self) -> RpcDomain {
        self.spec().domain
    }

    /// Scope a client must hold before the call is authorized, when the method is guarded.
    pub fn static_guarded_scope(self) -> Option<&'static str> {
        self.spec().static_guarded_scope
    }
}

impl fmt::Display for WsRpcMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_tag())
    }
}

/// Returned when a string is not a known `WsRpcGroup` method tag.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown WsRpcGroup method tag: {tag}")]
pub struct UnknownWsRpcMethod {
    /// The tag that matched no catalog entry.
    pub tag: String,
}

impl FromStr for WsRpcMethod {
    type Err = UnknownWsRpcMethod;

    fn from_str(tag: &str) -> Result<Self, Self::Err> {
        Self::from_tag(tag).ok_or_else(|| UnknownWsRpcMethod {
            tag: tag.to_owned(),
        })
    }
}

impl Serialize for WsRpcMethod {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_tag())
    }
}

struct WsRpcMethodVisitor;

impl Visitor<'_> for WsRpcMethodVisitor {
    type Value = WsRpcMethod;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a WsRpcGroup method tag")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        WsRpcMethod::from_tag(value).ok_or_else(|| {
            E::custom(UnknownWsRpcMethod {
                tag: value.to_owned(),
            })
        })
    }
}

impl<'de> Deserialize<'de> for WsRpcMethod {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(WsRpcMethodVisitor)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use pretty_assertions::assert_eq;
    use serde_json::Value;

    use super::*;

    const FIXTURE: &str = include_str!("../../fixtures/rpc-golden/ws-rpc-catalog.json");

    struct FixtureRow {
        is_stream: bool,
        scope: Option<String>,
    }

    fn fixture_tags() -> Vec<String> {
        let root: Value = serde_json::from_str(FIXTURE).unwrap();
        root["methods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|method| method["tag"].as_str().unwrap().to_owned())
            .collect()
    }

    fn fixture() -> (u64, u64, u64, u64, BTreeMap<String, FixtureRow>) {
        let root: Value = serde_json::from_str(FIXTURE).unwrap();
        let mut rows = BTreeMap::new();
        for method in root["methods"].as_array().unwrap() {
            let tag = method["tag"].as_str().unwrap().to_owned();
            let row = FixtureRow {
                is_stream: method["isStream"].as_bool().unwrap(),
                scope: method["clientGuardedScope"].as_str().map(str::to_owned),
            };
            assert!(rows.insert(tag, row).is_none(), "duplicate fixture tag");
        }
        (
            root["count"].as_u64().unwrap(),
            root["streamCount"].as_u64().unwrap(),
            root["unaryCount"].as_u64().unwrap(),
            root["guardedCount"].as_u64().unwrap(),
            rows,
        )
    }

    #[test]
    fn catalog_count_matches_fixture() {
        let (count, stream_count, unary_count, guarded_count, rows) = fixture();
        assert_eq!(ALL_WS_RPC_METHODS.len(), 268);
        assert_eq!(u64::try_from(ALL_WS_RPC_METHODS.len()).unwrap(), count);
        assert_eq!(u64::try_from(rows.len()).unwrap(), count);
        assert_eq!(
            u64::try_from(
                ALL_WS_RPC_METHODS
                    .iter()
                    .filter(|spec| spec.is_stream)
                    .count()
            )
            .unwrap(),
            stream_count
        );
        assert_eq!(
            u64::try_from(
                ALL_WS_RPC_METHODS
                    .iter()
                    .filter(|spec| !spec.is_stream)
                    .count()
            )
            .unwrap(),
            unary_count
        );
        assert_eq!(
            u64::try_from(
                ALL_WS_RPC_METHODS
                    .iter()
                    .filter(|spec| spec.static_guarded_scope.is_some())
                    .count()
            )
            .unwrap(),
            guarded_count
        );
    }

    #[test]
    fn catalog_matches_fixture_without_drift() {
        let (_, _, _, _, rows) = fixture();
        let catalog: BTreeSet<&str> = ALL_WS_RPC_METHODS.iter().map(|spec| spec.tag).collect();
        let expected: BTreeSet<&str> = rows.keys().map(String::as_str).collect();
        assert_eq!(catalog, expected, "tag sets differ");

        // Declaration order is part of the contract: a variant's discriminant indexes its row.
        let fixture_order: Vec<String> = fixture_tags();
        let catalog_order: Vec<String> = ALL_WS_RPC_METHODS
            .iter()
            .map(|spec| spec.tag.to_owned())
            .collect();
        assert_eq!(catalog_order, fixture_order, "catalog order drifted");

        for spec in ALL_WS_RPC_METHODS {
            let row = rows
                .get(spec.tag)
                .expect("fixture is missing a catalog tag");
            assert_eq!(
                spec.is_stream, row.is_stream,
                "isStream drift for {}",
                spec.tag
            );
            assert_eq!(
                spec.static_guarded_scope.map(str::to_owned),
                row.scope,
                "clientGuardedScope drift for {}",
                spec.tag
            );
            assert_eq!(spec.method.as_tag(), spec.tag, "variant/tag mismatch");
            assert_eq!(spec.method.spec().tag, spec.tag, "discriminant mismatch");
        }
    }

    #[test]
    fn from_tag_roundtrips_every_method() {
        let (_, _, _, _, rows) = fixture();
        for tag in rows.keys() {
            let method = WsRpcMethod::from_tag(tag).expect("fixture tag must resolve");
            assert_eq!(method.as_tag(), tag);
            assert_eq!(WsRpcMethod::from_tag(method.as_tag()), Some(method));
        }
        for spec in ALL_WS_RPC_METHODS {
            assert_eq!(WsRpcMethod::from_tag(spec.tag), Some(spec.method));
            assert_eq!(spec.method.to_string(), spec.tag);
            assert_eq!(spec.tag.parse::<WsRpcMethod>(), Ok(spec.method));
        }
    }

    #[test]
    fn catalog_is_sorted_and_unique() {
        // The fixture orders tags case-insensitively, which differs from byte order where
        // `issues.*` and `issueTrackers.*` meet, so the catalog follows the same rule.
        let mut previous: Option<&str> = None;
        for spec in ALL_WS_RPC_METHODS {
            if let Some(previous) = previous {
                assert!(
                    previous.to_lowercase() < spec.tag.to_lowercase(),
                    "{} is out of order after {}",
                    spec.tag,
                    previous
                );
            }
            previous = Some(spec.tag);
        }

        let unique: BTreeSet<&str> = ALL_WS_RPC_METHODS.iter().map(|spec| spec.tag).collect();
        assert_eq!(
            unique.len(),
            ALL_WS_RPC_METHODS.len(),
            "tags must be unique"
        );
    }

    #[test]
    fn every_method_has_a_specific_domain() {
        for spec in ALL_WS_RPC_METHODS {
            assert_ne!(spec.domain, RpcDomain::Other, "{} has no domain", spec.tag);
            assert_eq!(spec.method.domain(), spec.domain);
            assert_eq!(spec.method.is_stream(), spec.is_stream);
            assert_eq!(
                spec.method.static_guarded_scope(),
                spec.static_guarded_scope
            );
        }
        assert_eq!(RpcDomain::ALL.len(), 33);
        for domain in RpcDomain::ALL {
            assert!(!domain.as_str().is_empty());
        }
        assert_eq!(RpcDomain::OrchestrationV2.as_str(), "orchestrationV2");
        assert_eq!(RpcDomain::AcpRegistry.as_str(), "acpRegistry");
        assert_eq!(RpcDomain::Server.to_string(), "server");
    }

    #[test]
    fn unknown_tags_are_rejected() {
        assert_eq!(WsRpcMethod::from_tag("not.aMethod"), None);
        assert_eq!(WsRpcMethod::from_tag(""), None);
        assert_eq!(
            "not.aMethod".parse::<WsRpcMethod>(),
            Err(UnknownWsRpcMethod {
                tag: "not.aMethod".to_owned()
            })
        );
        let error = serde_json::from_str::<WsRpcMethod>(r#""nope""#).unwrap_err();
        assert!(error.to_string().contains("nope"), "{error}");
    }

    #[test]
    fn serde_uses_the_wire_tag() {
        for spec in ALL_WS_RPC_METHODS {
            let encoded = serde_json::to_string(&spec.method).unwrap();
            assert_eq!(encoded, format!("\"{}\"", spec.tag));
            assert_eq!(
                serde_json::from_str::<WsRpcMethod>(&encoded).unwrap(),
                spec.method
            );
        }
    }
}
