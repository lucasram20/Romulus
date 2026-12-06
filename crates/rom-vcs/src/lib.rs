//! Async Git, worktrees, `rom.json`/`t3.json` config, hidden-ref checkpoints, diffs, and forge clients.
//!
//! Every Git operation runs through [`git::GitClient`], which never opens a terminal, a pager,
//! or a localized message. Checkpoints live under [`checkpoints::CHECKPOINT_REF_PREFIX`], so a
//! capture never touches the user's HEAD, index, or stash. Forge and issue-tracker adapters take
//! a base URL, so they are exercised offline against a local HTTP server.

pub mod checkpoints;
pub mod diff;
pub mod error;
pub mod forges;
pub mod git;
pub mod project_config;
pub mod worktree;

pub use checkpoints::{
    CHECKPOINT_REF_PREFIX, Checkpoint, CheckpointStore, LEGACY_CHECKPOINT_REF_PREFIX,
    RollbackOutcome,
};
pub use diff::{DiffEngine, DiffOptions, DiffSummary, FileDiff, FileStatus};
pub use error::{
    CheckpointError, DiffError, ForgeError, ForgeFailureReason, GitError, ProjectConfigError,
    VcsError,
};
pub use forges::{
    Actor, AuthScheme, AzureDevOpsClient, BitbucketClient, CommentKind, CreateIssue,
    CreatePullRequest, ForgeClient, ForgeConfig, ForgejoClient, GitHubClient, GitLabClient,
    HttpClient, IssueComment, IssueCreation, IssueDetail, IssueListState, IssueState,
    IssueStateCategory, IssueSummary, IssueTrackerClient, JiraClient, JiraProject, Label,
    LinearClient, LinearTeam, ListIssuesQuery, ListPullRequestsQuery, PullRequestComment,
    PullRequestListState, PullRequestState, PullRequestSummary, RepoSlug, ReviewVerdict,
    SubmitReview, UpdateIssue, extract_created_pr_urls, shell_code_without_carried_text,
};
pub use git::{
    CommitInput, CommitOutcome, CreateRefRequest, FETCH_MAINTENANCE_CACHE_CAPACITY,
    FETCHED_OBJECTS_LOOSE_LIMIT, FETCHED_OBJECTS_PACK_LIMIT,
    FETCHED_OBJECTS_REPACK_FAILURE_COOLDOWN, FETCHED_OBJECTS_REPACK_INTERVAL,
    FETCHED_OBJECTS_REPACK_TIMEOUT, FetchMaintenanceScheduler, GitClient, GitCommit,
    GitObjectCounts, GitOutput, GitRef, GitStatus, LogInput, PullInput, PushInput, RefKind,
    RemoteEntry, RemoteLocation, RepositoryIdentity, Signature, SwitchRefRequest, canonicalize,
    parse_git_version, reject_git_internals_path, reject_overlapping_paths, validate_ref_name,
};
pub use project_config::{
    LoadedProjectFile, PROJECT_FILE_COMMAND_MAX_LENGTH, PROJECT_FILE_MAX_SCRIPTS,
    PROJECT_FILE_PATH_MAX_LENGTH, ProjectFile, ProjectFileSource, ProjectScript, ProjectScriptIcon,
    ROM_PROJECT_FILE_NAME, ROM_PROJECT_FILE_SCHEMA_URL, ResolvedProjectSettings, ThreadEnvMode,
    WorktreeLayout, WorktreeSubmodules, load_project_file,
};
pub use worktree::{
    CreateWorktreeRequest, CreatedWorktree, LayoutEnvironment, ThreadMovePlan, ThreadMoveRequest,
    Worktree, WorktreeLayoutApproval, WorktreeLayoutCommand, WorktreeLayoutPhase, create_worktree,
    list_worktrees, move_thread_worktree, parse_worktrees, prune_worktrees, remove_worktree,
    validate_thread_move,
};
