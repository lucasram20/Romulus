//! Forge and issue-tracker adapters, one per host family.
//!
//! Every adapter reaches its host through an [`http::HttpClient`] built from an explicit
//! [`http::ForgeConfig`], so a test points it at a local server and a user points it at a
//! self-hosted instance without touching the adapter. [`ForgeClient`] is the pull-request surface
//! a git host implements and [`IssueTrackerClient`] is the issue surface; a git host implements
//! both, while a standalone tracker such as Linear or Jira implements only the issue surface.

pub mod azure_devops;
pub mod bitbucket;
pub mod forgejo;
pub mod github;
pub mod gitlab;
pub mod http;
pub mod jira;
pub mod linear;
pub mod types;

pub use azure_devops::AzureDevOpsClient;
pub use bitbucket::BitbucketClient;
pub use forgejo::ForgejoClient;
pub use github::GitHubClient;
pub use gitlab::GitLabClient;
pub use http::{AuthScheme, ForgeConfig, HttpClient};
pub use jira::{JiraClient, JiraProject};
pub use linear::{LinearClient, LinearTeam};
pub use types::{
    Actor, CommentKind, CreateIssue, CreatePullRequest, IssueComment, IssueCreation, IssueDetail,
    IssueListState, IssueState, IssueStateCategory, IssueSummary, Label, ListIssuesQuery,
    ListPullRequestsQuery, PullRequestComment, PullRequestListState, PullRequestState,
    PullRequestSummary, RepoSlug, ReviewVerdict, SubmitReview, UpdateIssue, encode_segment,
    extract_created_pr_urls, normalize_timestamp, shell_code_without_carried_text,
};

use crate::error::ForgeError;

/// The pull-request surface every git host adapter provides.
///
/// `async fn` in a public trait leaves the returned future's `Send`-ness unnameable, and these
/// adapters are stored concretely rather than dispatched through `dyn`, so the readability is
/// worth more than the ability to box them.
#[allow(async_fn_in_trait)]
pub trait ForgeClient {
    /// The provider name this adapter reports, matching `SourceControlProviderKind`.
    fn provider(&self) -> &'static str;

    /// The repository's pull requests, newest first.
    async fn list_pull_requests(
        &self,
        repository: &RepoSlug,
        query: &ListPullRequestsQuery,
    ) -> Result<Vec<PullRequestSummary>, ForgeError>;

    /// One pull request by its number.
    async fn get_pull_request(
        &self,
        repository: &RepoSlug,
        number: u64,
    ) -> Result<PullRequestSummary, ForgeError>;

    /// Opens a pull request and returns it as the host stored it.
    async fn create_pull_request(
        &self,
        repository: &RepoSlug,
        create: &CreatePullRequest,
    ) -> Result<PullRequestSummary, ForgeError>;

    /// Adds a conversation comment to a pull request.
    async fn comment_pull_request(
        &self,
        repository: &RepoSlug,
        number: u64,
        body: &str,
    ) -> Result<PullRequestComment, ForgeError>;

    /// Submits a review: a comment, an approval, or a change request.
    async fn submit_pull_request_review(
        &self,
        repository: &RepoSlug,
        number: u64,
        review: &SubmitReview,
    ) -> Result<(), ForgeError>;
}

/// The issue surface every tracker adapter provides.
///
/// See [`ForgeClient`] for why the futures are not boxed.
#[allow(async_fn_in_trait)]
pub trait IssueTrackerClient {
    /// The tracker name this adapter reports, matching `IssueTrackerKind`.
    fn tracker(&self) -> &'static str;

    /// Issues matching `query`.
    ///
    /// `scope` names the container the issues live in: `owner/name` on a git host, `name` alone
    /// for a standalone tracker, whose own project or team key a caller passes there.
    async fn list_issues(
        &self,
        scope: &RepoSlug,
        query: &ListIssuesQuery,
    ) -> Result<Vec<IssueSummary>, ForgeError>;

    /// One issue with its body and comments.
    async fn get_issue(&self, scope: &RepoSlug, key: &str) -> Result<IssueDetail, ForgeError>;

    /// Files an issue and reports the key the tracker gave it.
    async fn create_issue(
        &self,
        scope: &RepoSlug,
        create: &CreateIssue,
    ) -> Result<IssueCreation, ForgeError>;

    /// Adds a comment to an issue.
    async fn comment_issue(
        &self,
        scope: &RepoSlug,
        key: &str,
        body: &str,
    ) -> Result<IssueComment, ForgeError>;

    /// Rewrites the fields an update names and leaves the rest alone.
    async fn update_issue(
        &self,
        scope: &RepoSlug,
        key: &str,
        update: &UpdateIssue,
    ) -> Result<IssueSummary, ForgeError>;
}
