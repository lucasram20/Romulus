//! GitHub: REST v3 for pull requests and issues, GraphQL for viewer reads.

use serde::{Deserialize, Serialize};

use super::http::{AuthScheme, ForgeConfig, HttpClient};
use super::types::{
    Actor, CreateIssue, CreatePullRequest, IssueComment, IssueCreation, IssueDetail,
    IssueListState, IssueState, IssueStateCategory, IssueSummary, Label, ListIssuesQuery,
    ListPullRequestsQuery, PullRequestComment, PullRequestListState, PullRequestState,
    PullRequestSummary, RepoSlug, ReviewVerdict, SubmitReview, UpdateIssue, normalize_timestamp,
};
use super::{ForgeClient, IssueTrackerClient};
use crate::error::ForgeError;

/// A GitHub host, REST API or GraphQL, addressed by its API base URL.
#[derive(Debug, Clone)]
pub struct GitHubClient {
    http: HttpClient,
}

impl GitHubClient {
    /// The provider name reported by this adapter.
    pub const PROVIDER: &'static str = "github";
    /// The public GitHub API.
    pub const DEFAULT_BASE_URL: &'static str = "https://api.github.com";

    /// Builds the adapter from an explicit configuration.
    pub fn new(config: ForgeConfig) -> Result<Self, ForgeError> {
        Ok(Self {
            http: HttpClient::new(Self::PROVIDER, config)?,
        })
    }

    /// Builds the adapter against `base_url` with no credential yet.
    pub fn with_base_url(base_url: &str) -> Result<Self, ForgeError> {
        Self::new(ForgeConfig::new(
            Self::PROVIDER,
            base_url,
            AuthScheme::Token,
        )?)
    }

    /// The configuration this adapter was built from.
    pub fn config(&self) -> &ForgeConfig {
        self.http.config()
    }

    /// Reads the signed-in account through GitHub's GraphQL endpoint.
    pub async fn viewer_login(&self) -> Result<Option<String>, ForgeError> {
        #[derive(Serialize)]
        struct GraphQlRequest<'a> {
            query: &'a str,
        }
        #[derive(Deserialize)]
        struct GraphQlResponse {
            data: Option<GraphQlData>,
        }
        #[derive(Deserialize)]
        struct GraphQlData {
            viewer: Option<GraphQlViewer>,
        }
        #[derive(Deserialize)]
        struct GraphQlViewer {
            login: String,
        }

        let request = self.http.post("/graphql")?.json(&GraphQlRequest {
            query: "query { viewer { login } }",
        });
        let response: GraphQlResponse = self.http.json("viewer_login", request).await?;
        Ok(response
            .data
            .and_then(|data| data.viewer)
            .map(|viewer| viewer.login))
    }

    fn repository_path(repository: &RepoSlug, suffix: &str) -> String {
        format!(
            "/repos/{}/{}{suffix}",
            encode_path(&repository.owner),
            encode_path(&repository.name)
        )
    }
}

impl ForgeClient for GitHubClient {
    fn provider(&self) -> &'static str {
        Self::PROVIDER
    }

    async fn list_pull_requests(
        &self,
        repository: &RepoSlug,
        query: &ListPullRequestsQuery,
    ) -> Result<Vec<PullRequestSummary>, ForgeError> {
        let limit = query.limit.clamp(1, 100);
        let state = match query.state {
            PullRequestListState::Open => "open",
            PullRequestListState::Closed => "closed",
            PullRequestListState::All => "all",
        };
        let request = self
            .http
            .get(&Self::repository_path(repository, "/pulls"))?
            .query(&[("state", state), ("per_page", &limit.to_string())]);
        let pulls: Vec<GitHubPull> = self.http.json("list_pull_requests", request).await?;
        let mut summaries: Vec<PullRequestSummary> = pulls
            .into_iter()
            .map(|pull| to_summary(pull, Self::PROVIDER))
            .collect();
        summaries.retain(|pull| {
            query
                .author
                .as_deref()
                .is_none_or(|author| pull.author.as_ref().is_some_and(|a| a.login == author))
        });
        Ok(summaries)
    }

    async fn get_pull_request(
        &self,
        repository: &RepoSlug,
        number: u64,
    ) -> Result<PullRequestSummary, ForgeError> {
        let request = self.http.get(&Self::repository_path(
            repository,
            &format!("/pulls/{number}"),
        ))?;
        let pull: GitHubPull = self.http.json("get_pull_request", request).await?;
        Ok(to_summary(pull, Self::PROVIDER))
    }

    async fn create_pull_request(
        &self,
        repository: &RepoSlug,
        create: &CreatePullRequest,
    ) -> Result<PullRequestSummary, ForgeError> {
        #[derive(Serialize)]
        struct Body<'a> {
            title: &'a str,
            head: &'a str,
            base: &'a str,
            body: &'a str,
            draft: bool,
        }
        let request = self
            .http
            .post(&Self::repository_path(repository, "/pulls"))?
            .json(&Body {
                title: &create.title,
                head: &create.head_branch,
                base: &create.base_branch,
                body: &create.body,
                draft: create.draft,
            });
        let pull: GitHubPull = self.http.json("create_pull_request", request).await?;
        Ok(to_summary(pull, Self::PROVIDER))
    }

    async fn comment_pull_request(
        &self,
        repository: &RepoSlug,
        number: u64,
        body: &str,
    ) -> Result<PullRequestComment, ForgeError> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let request = self
            .http
            .post(&Self::repository_path(
                repository,
                &format!("/issues/{number}/comments"),
            ))?
            .json(&Body { body });
        let comment: GitHubIssueComment = self.http.json("comment_pull_request", request).await?;
        Ok(to_pull_request_comment(comment))
    }

    async fn submit_pull_request_review(
        &self,
        repository: &RepoSlug,
        number: u64,
        review: &SubmitReview,
    ) -> Result<(), ForgeError> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
            event: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            commit_id: Option<&'a str>,
        }
        let event = match review.verdict {
            ReviewVerdict::Approve => "APPROVE",
            ReviewVerdict::RequestChanges => "REQUEST_CHANGES",
            ReviewVerdict::Comment => "COMMENT",
        };
        let request = self
            .http
            .post(&Self::repository_path(
                repository,
                &format!("/pulls/{number}/reviews"),
            ))?
            .json(&Body {
                body: &review.body,
                event,
                commit_id: review.commit_id.as_deref(),
            });
        self.http.empty("submit_pull_request_review", request).await
    }
}

impl IssueTrackerClient for GitHubClient {
    fn tracker(&self) -> &'static str {
        Self::PROVIDER
    }

    async fn list_issues(
        &self,
        scope: &RepoSlug,
        query: &ListIssuesQuery,
    ) -> Result<Vec<IssueSummary>, ForgeError> {
        let limit = query.limit.clamp(1, 100);
        let state = match query.state {
            IssueListState::Open => "open",
            IssueListState::Closed => "closed",
            IssueListState::All => "all",
        };
        let mut request = self
            .http
            .get(&Self::repository_path(scope, "/issues"))?
            .query(&[("state", state), ("per_page", &limit.to_string())]);
        if let Some(search) = query.search.as_deref() {
            request = request.query(&[("q", search)]);
        }
        if !query.labels.is_empty() {
            request = request.query(&[("labels", query.labels.join(","))]);
        }
        if let Some(assignee) = query.assignee.as_deref() {
            request = request.query(&[("assignee", assignee)]);
        }
        let issues: Vec<GitHubIssue> = self.http.json("list_issues", request).await?;
        // GitHub returns pull requests from the issues endpoint; they are not issues here.
        Ok(issues
            .into_iter()
            .filter(|issue| issue.pull_request.is_none())
            .map(|issue| to_issue_summary(issue, Self::PROVIDER, &scope.name))
            .collect())
    }

    async fn get_issue(&self, scope: &RepoSlug, key: &str) -> Result<IssueDetail, ForgeError> {
        let request = self
            .http
            .get(&Self::repository_path(scope, &format!("/issues/{key}")))?;
        let issue: GitHubIssue = self.http.json("get_issue", request).await?;
        let comments_request = self
            .http
            .get(&Self::repository_path(
                scope,
                &format!("/issues/{key}/comments"),
            ))?
            .query(&[("per_page", "100")]);
        let comments: Vec<GitHubIssueComment> = self
            .http
            .json("get_issue_comments", comments_request)
            .await?;
        let summary = to_issue_summary(issue.clone(), Self::PROVIDER, &scope.name);
        Ok(IssueDetail {
            summary,
            body: issue.body.unwrap_or_default(),
            comments: comments.into_iter().map(to_issue_comment).collect(),
        })
    }

    async fn create_issue(
        &self,
        scope: &RepoSlug,
        create: &CreateIssue,
    ) -> Result<IssueCreation, ForgeError> {
        #[derive(Serialize)]
        struct Body<'a> {
            title: &'a str,
            body: &'a str,
            labels: &'a [String],
            assignees: &'a [String],
        }
        let request = self
            .http
            .post(&Self::repository_path(scope, "/issues"))?
            .json(&Body {
                title: &create.title,
                body: &create.body,
                labels: &create.labels,
                assignees: &create.assignees,
            });
        let issue: GitHubIssue = self.http.json("create_issue", request).await?;
        Ok(IssueCreation {
            display_key: format!("#{}", issue.number),
            key: issue.number.to_string(),
            url: issue.html_url,
        })
    }

    async fn comment_issue(
        &self,
        scope: &RepoSlug,
        key: &str,
        body: &str,
    ) -> Result<IssueComment, ForgeError> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let request = self
            .http
            .post(&Self::repository_path(
                scope,
                &format!("/issues/{key}/comments"),
            ))?
            .json(&Body { body });
        let comment: GitHubIssueComment = self.http.json("comment_issue", request).await?;
        Ok(to_issue_comment(comment))
    }

    async fn update_issue(
        &self,
        scope: &RepoSlug,
        key: &str,
        update: &UpdateIssue,
    ) -> Result<IssueSummary, ForgeError> {
        let mut body = serde_json::Map::new();
        if let Some(title) = &update.title {
            body.insert("title".to_owned(), serde_json::json!(title));
        }
        if let Some(text) = &update.body {
            body.insert("body".to_owned(), serde_json::json!(text));
        }
        if let Some(labels) = &update.labels {
            body.insert("labels".to_owned(), serde_json::json!(labels));
        }
        if let Some(assignees) = &update.assignees {
            body.insert("assignees".to_owned(), serde_json::json!(assignees));
        }
        if let Some(state) = &update.state {
            let mapped = match state.to_ascii_lowercase().as_str() {
                "closed" => "closed",
                _ => "open",
            };
            body.insert("state".to_owned(), serde_json::json!(mapped));
        }
        let request = self
            .http
            .request(
                reqwest::Method::PATCH,
                &Self::repository_path(scope, &format!("/issues/{key}")),
            )?
            .json(&serde_json::Value::Object(body));
        let issue: GitHubIssue = self.http.json("update_issue", request).await?;
        Ok(to_issue_summary(issue, Self::PROVIDER, &scope.name))
    }
}

fn encode_path(value: &str) -> String {
    value
        .split('/')
        .map(super::types::encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubUser {
    login: String,
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubLabel {
    name: String,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubBranch {
    #[serde(rename = "ref")]
    name: String,
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubPull {
    number: u64,
    title: String,
    html_url: String,
    state: String,
    #[serde(default)]
    draft: Option<bool>,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    user: Option<GitHubUser>,
    head: GitHubBranch,
    base: GitHubBranch,
    #[serde(default)]
    additions: Option<u32>,
    #[serde(default)]
    deletions: Option<u32>,
    #[serde(default)]
    changed_files: Option<u32>,
    #[serde(default)]
    labels: Option<Vec<GitHubLabel>>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubIssue {
    number: u64,
    title: String,
    html_url: String,
    state: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    user: Option<GitHubUser>,
    #[serde(default)]
    labels: Vec<GitHubLabel>,
    #[serde(default)]
    assignees: Vec<GitHubUser>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    #[serde(default)]
    comments: Option<u32>,
    #[serde(default)]
    pull_request: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubIssueComment {
    id: serde_json::Value,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    user: Option<GitHubUser>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
}

fn to_actor(user: GitHubUser) -> Actor {
    Actor {
        login: user.login,
        display_name: None,
        avatar_url: user.avatar_url,
    }
}

fn to_labels(labels: Vec<GitHubLabel>) -> Vec<Label> {
    labels
        .into_iter()
        .map(|label| Label {
            name: label.name,
            color: label.color,
        })
        .collect()
}

fn to_summary(pull: GitHubPull, provider: &'static str) -> PullRequestSummary {
    let state = if pull.merged_at.is_some() {
        PullRequestState::Merged
    } else if pull.state.eq_ignore_ascii_case("open") {
        PullRequestState::Open
    } else {
        PullRequestState::Closed
    };
    PullRequestSummary {
        provider,
        number: pull.number,
        title: pull.title,
        url: pull.html_url,
        state,
        is_draft: pull.draft.unwrap_or(false),
        head_branch: pull.head.name,
        base_branch: pull.base.name,
        head_sha: pull.head.sha,
        author: pull.user.map(to_actor),
        labels: to_labels(pull.labels.unwrap_or_default()),
        additions: pull.additions.unwrap_or_default(),
        deletions: pull.deletions.unwrap_or_default(),
        changed_files: pull.changed_files.unwrap_or_default(),
        created_at: normalize_timestamp(pull.created_at.as_deref()),
        updated_at: normalize_timestamp(pull.updated_at.as_deref()),
        merged_at: normalize_timestamp(pull.merged_at.as_deref()),
        closed_at: normalize_timestamp(pull.closed_at.as_deref()),
    }
}

fn to_issue_summary(issue: GitHubIssue, tracker: &'static str, _scope: &str) -> IssueSummary {
    let category = if issue.state.eq_ignore_ascii_case("open") {
        IssueStateCategory::Open
    } else {
        IssueStateCategory::Closed
    };
    IssueSummary {
        tracker,
        key: issue.number.to_string(),
        display_key: format!("#{}", issue.number),
        title: issue.title,
        url: issue.html_url,
        state: IssueState {
            name: issue.state,
            category,
        },
        author: issue.user.map(to_actor),
        labels: to_labels(issue.labels),
        assignees: issue.assignees.into_iter().map(to_actor).collect(),
        created_at: normalize_timestamp(issue.created_at.as_deref()),
        updated_at: normalize_timestamp(issue.updated_at.as_deref()),
        closed_at: normalize_timestamp(issue.closed_at.as_deref()),
        comment_count: issue.comments.unwrap_or_default(),
    }
}

fn to_issue_comment(comment: GitHubIssueComment) -> IssueComment {
    IssueComment {
        id: json_id(&comment.id),
        author: comment.user.map(to_actor),
        body: comment.body.unwrap_or_default(),
        created_at: normalize_timestamp(comment.created_at.as_deref()),
        url: comment.html_url,
        internal: false,
    }
}

fn to_pull_request_comment(comment: GitHubIssueComment) -> PullRequestComment {
    PullRequestComment {
        id: json_id(&comment.id),
        kind: super::types::CommentKind::IssueComment,
        author: comment.user.map(to_actor),
        body: comment.body.unwrap_or_default(),
        created_at: normalize_timestamp(comment.created_at.as_deref()),
        url: comment.html_url,
    }
}

/// Hosts disagree on whether ids are numbers or strings; both become text.
fn json_id(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
