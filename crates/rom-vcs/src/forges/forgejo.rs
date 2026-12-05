//! Forgejo and Gitea: REST v1 with `token` auth, shared by every self-hosted instance.

use serde::{Deserialize, Serialize};

use super::http::{AuthScheme, ForgeConfig, HttpClient};
use super::types::{
    Actor, CommentKind, CreateIssue, CreatePullRequest, IssueComment, IssueCreation, IssueDetail,
    IssueListState, IssueState, IssueStateCategory, IssueSummary, Label, ListIssuesQuery,
    ListPullRequestsQuery, PullRequestComment, PullRequestListState, PullRequestState,
    PullRequestSummary, RepoSlug, ReviewVerdict, SubmitReview, UpdateIssue, encode_segment,
    normalize_timestamp,
};
use super::{ForgeClient, IssueTrackerClient};
use crate::error::ForgeError;

/// A Forgejo or Gitea host, addressed by its `/api/v1` base URL.
#[derive(Debug, Clone)]
pub struct ForgejoClient {
    http: HttpClient,
}

impl ForgejoClient {
    /// The provider name reported by this adapter.
    pub const PROVIDER: &'static str = "forgejo";
    /// Codeberg's API, the default the Romulus UI offers.
    pub const DEFAULT_BASE_URL: &'static str = "https://codeberg.org/api/v1";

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

    fn repository_path(repository: &RepoSlug, suffix: &str) -> String {
        format!(
            "/repos/{}/{}{suffix}",
            encode_segment(&repository.owner),
            encode_segment(&repository.name)
        )
    }
}

impl ForgeClient for ForgejoClient {
    fn provider(&self) -> &'static str {
        Self::PROVIDER
    }

    async fn list_pull_requests(
        &self,
        repository: &RepoSlug,
        query: &ListPullRequestsQuery,
    ) -> Result<Vec<PullRequestSummary>, ForgeError> {
        let limit = query.limit.clamp(1, 50);
        let state = match query.state {
            PullRequestListState::Open => "open",
            PullRequestListState::Closed => "closed",
            PullRequestListState::All => "all",
        };
        let request = self
            .http
            .get(&Self::repository_path(repository, "/pulls"))?
            .query(&[("state", state), ("limit", &limit.to_string())]);
        let pulls: Vec<ForgejoPull> = self.http.json("list_pull_requests", request).await?;
        Ok(pulls
            .into_iter()
            .map(|pull| to_summary(pull, Self::PROVIDER))
            .collect())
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
        let pull: ForgejoPull = self.http.json("get_pull_request", request).await?;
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
            body: &'a str,
            head: &'a str,
            base: &'a str,
        }
        let request = self
            .http
            .post(&Self::repository_path(repository, "/pulls"))?
            .json(&Body {
                title: &create.title,
                body: &create.body,
                head: &create.head_branch,
                base: &create.base_branch,
            });
        let pull: ForgejoPull = self.http.json("create_pull_request", request).await?;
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
        let comment: ForgejoComment = self.http.json("comment_pull_request", request).await?;
        Ok(PullRequestComment {
            id: comment.id.to_string(),
            kind: CommentKind::IssueComment,
            author: comment.user.map(to_actor),
            body: comment.body.unwrap_or_default(),
            created_at: normalize_timestamp(comment.created_at.as_deref()),
            url: comment.html_url,
        })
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
        }
        let event = match review.verdict {
            ReviewVerdict::Approve => "APPROVED",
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
            });
        self.http.empty("submit_pull_request_review", request).await
    }
}

impl IssueTrackerClient for ForgejoClient {
    fn tracker(&self) -> &'static str {
        Self::PROVIDER
    }

    async fn list_issues(
        &self,
        scope: &RepoSlug,
        query: &ListIssuesQuery,
    ) -> Result<Vec<IssueSummary>, ForgeError> {
        let limit = query.limit.clamp(1, 50);
        let state = match query.state {
            IssueListState::Open => "open",
            IssueListState::Closed => "closed",
            IssueListState::All => "all",
        };
        let mut request = self
            .http
            .get(&Self::repository_path(scope, "/issues"))?
            .query(&[("state", state), ("limit", &limit.to_string())]);
        if let Some(search) = query.search.as_deref() {
            request = request.query(&[("q", search)]);
        }
        if !query.labels.is_empty() {
            request = request.query(&[("labels", query.labels.join(","))]);
        }
        let issues: Vec<ForgejoIssue> = self.http.json("list_issues", request).await?;
        Ok(issues
            .into_iter()
            // Forgejo returns pull requests from the issues endpoint.
            .filter(|issue| issue.pull_request.is_none())
            .map(|issue| to_issue_summary(issue, Self::PROVIDER))
            .collect())
    }

    async fn get_issue(&self, scope: &RepoSlug, key: &str) -> Result<IssueDetail, ForgeError> {
        let request = self
            .http
            .get(&Self::repository_path(scope, &format!("/issues/{key}")))?;
        let issue: ForgejoIssue = self.http.json("get_issue", request).await?;
        let comments_request = self
            .http
            .get(&Self::repository_path(
                scope,
                &format!("/issues/{key}/comments"),
            ))?
            .query(&[("limit", "100")]);
        let comments: Vec<ForgejoComment> = self
            .http
            .json("get_issue_comments", comments_request)
            .await?;
        let summary = to_issue_summary(issue.clone(), Self::PROVIDER);
        Ok(IssueDetail {
            summary,
            body: issue.body.unwrap_or_default(),
            comments: comments
                .into_iter()
                .map(|comment| IssueComment {
                    id: comment.id.to_string(),
                    author: comment.user.map(to_actor),
                    body: comment.body.unwrap_or_default(),
                    created_at: normalize_timestamp(comment.created_at.as_deref()),
                    url: comment.html_url,
                    internal: false,
                })
                .collect(),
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
            #[serde(skip_serializing_if = "Vec::is_empty")]
            labels: Vec<u64>,
            assignees: &'a [String],
        }
        let request = self
            .http
            .post(&Self::repository_path(scope, "/issues"))?
            .json(&Body {
                title: &create.title,
                body: &create.body,
                labels: Vec::new(),
                assignees: &create.assignees,
            });
        let issue: ForgejoIssue = self.http.json("create_issue", request).await?;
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
        let comment: ForgejoComment = self.http.json("comment_issue", request).await?;
        Ok(IssueComment {
            id: comment.id.to_string(),
            author: comment.user.map(to_actor),
            body: comment.body.unwrap_or_default(),
            created_at: normalize_timestamp(comment.created_at.as_deref()),
            url: comment.html_url,
            internal: false,
        })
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
        if let Some(assignees) = &update.assignees {
            body.insert("assignees".to_owned(), serde_json::json!(assignees));
        }
        if let Some(state) = &update.state {
            let mapped = if state.eq_ignore_ascii_case("closed") {
                "closed"
            } else {
                "open"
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
        let issue: ForgejoIssue = self.http.json("update_issue", request).await?;
        Ok(to_issue_summary(issue, Self::PROVIDER))
    }
}

#[derive(Debug, Clone, Deserialize)]
struct ForgejoUser {
    login: String,
    #[serde(default)]
    full_name: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ForgejoLabel {
    name: String,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ForgejoBranch {
    #[serde(rename = "ref")]
    name: String,
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ForgejoPull {
    number: u64,
    title: String,
    html_url: String,
    state: String,
    #[serde(default)]
    draft: Option<bool>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    #[serde(default)]
    user: Option<ForgejoUser>,
    #[serde(default)]
    labels: Vec<ForgejoLabel>,
    head: ForgejoBranch,
    base: ForgejoBranch,
    #[serde(default)]
    additions: Option<u32>,
    #[serde(default)]
    deletions: Option<u32>,
    #[serde(default)]
    changed_files: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
struct ForgejoIssue {
    number: u64,
    title: String,
    html_url: String,
    state: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    user: Option<ForgejoUser>,
    #[serde(default)]
    labels: Vec<ForgejoLabel>,
    #[serde(default)]
    assignees: Vec<ForgejoUser>,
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
struct ForgejoComment {
    id: u64,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    user: Option<ForgejoUser>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
}

fn to_actor(user: ForgejoUser) -> Actor {
    Actor {
        login: user.login,
        display_name: user.full_name,
        avatar_url: user.avatar_url,
    }
}

fn to_labels(labels: Vec<ForgejoLabel>) -> Vec<Label> {
    labels
        .into_iter()
        .map(|label| Label {
            name: label.name,
            color: label.color,
        })
        .collect()
}

fn to_summary(pull: ForgejoPull, provider: &'static str) -> PullRequestSummary {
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
        labels: to_labels(pull.labels),
        additions: pull.additions.unwrap_or_default(),
        deletions: pull.deletions.unwrap_or_default(),
        changed_files: pull.changed_files.unwrap_or_default(),
        created_at: normalize_timestamp(pull.created_at.as_deref()),
        updated_at: normalize_timestamp(pull.updated_at.as_deref()),
        merged_at: normalize_timestamp(pull.merged_at.as_deref()),
        closed_at: normalize_timestamp(pull.closed_at.as_deref()),
    }
}

fn to_issue_summary(issue: ForgejoIssue, tracker: &'static str) -> IssueSummary {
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
