//! GitLab: REST v4 with `PRIVATE-TOKEN` auth and URL-encoded project ids.

use serde::{Deserialize, Serialize};

use super::http::{AuthScheme, ForgeConfig, HttpClient};
use super::types::{
    Actor, CreateIssue, CreatePullRequest, IssueComment, IssueCreation, IssueDetail,
    IssueListState, IssueState, IssueStateCategory, IssueSummary, Label, ListIssuesQuery,
    ListPullRequestsQuery, PullRequestComment, PullRequestListState, PullRequestState,
    PullRequestSummary, RepoSlug, ReviewVerdict, SubmitReview, UpdateIssue, encode_segment,
    normalize_timestamp,
};
use super::{ForgeClient, IssueTrackerClient};
use crate::error::ForgeError;

/// A GitLab host, addressed by its `/api/v4` base URL.
#[derive(Debug, Clone)]
pub struct GitLabClient {
    http: HttpClient,
}

impl GitLabClient {
    /// The provider name reported by this adapter.
    pub const PROVIDER: &'static str = "gitlab";
    /// The public GitLab API root.
    pub const DEFAULT_BASE_URL: &'static str = "https://gitlab.com/api/v4";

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
            AuthScheme::PrivateToken,
        )?)
    }

    /// The configuration this adapter was built from.
    pub fn config(&self) -> &ForgeConfig {
        self.http.config()
    }

    fn project_path(repository: &RepoSlug, suffix: &str) -> String {
        format!(
            "/projects/{}{suffix}",
            encode_segment(&repository.name_with_owner())
        )
    }
}

impl ForgeClient for GitLabClient {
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
            PullRequestListState::Open => "opened",
            PullRequestListState::Closed => "closed",
            PullRequestListState::All => "all",
        };
        let request = self
            .http
            .get(&Self::project_path(repository, "/merge_requests"))?
            .query(&[("state", state), ("per_page", &limit.to_string())]);
        let merges: Vec<GitLabMergeRequest> = self.http.json("list_pull_requests", request).await?;
        Ok(merges
            .into_iter()
            .map(|merge| to_summary(merge, Self::PROVIDER))
            .collect())
    }

    async fn get_pull_request(
        &self,
        repository: &RepoSlug,
        number: u64,
    ) -> Result<PullRequestSummary, ForgeError> {
        let request = self.http.get(&Self::project_path(
            repository,
            &format!("/merge_requests/{number}"),
        ))?;
        let merge: GitLabMergeRequest = self.http.json("get_pull_request", request).await?;
        Ok(to_summary(merge, Self::PROVIDER))
    }

    async fn create_pull_request(
        &self,
        repository: &RepoSlug,
        create: &CreatePullRequest,
    ) -> Result<PullRequestSummary, ForgeError> {
        #[derive(Serialize)]
        struct Body<'a> {
            source_branch: &'a str,
            target_branch: &'a str,
            title: &'a str,
            description: &'a str,
        }
        let request = self
            .http
            .post(&Self::project_path(repository, "/merge_requests"))?
            .json(&Body {
                source_branch: &create.head_branch,
                target_branch: &create.base_branch,
                title: &create.title,
                description: &create.body,
            });
        let merge: GitLabMergeRequest = self.http.json("create_pull_request", request).await?;
        Ok(to_summary(merge, Self::PROVIDER))
    }

    async fn comment_pull_request(
        &self,
        repository: &RepoSlug,
        number: u64,
        body: &str,
    ) -> Result<PullRequestComment, ForgeError> {
        self.note(repository, "merge_requests", number, body).await
    }

    async fn submit_pull_request_review(
        &self,
        repository: &RepoSlug,
        number: u64,
        review: &SubmitReview,
    ) -> Result<(), ForgeError> {
        match review.verdict {
            ReviewVerdict::Approve => {
                let request = self.http.post(&Self::project_path(
                    repository,
                    &format!("/merge_requests/{number}/approve"),
                ))?;
                self.http.empty("submit_pull_request_review", request).await
            }
            ReviewVerdict::RequestChanges | ReviewVerdict::Comment => {
                self.note(repository, "merge_requests", number, &review.body)
                    .await?;
                Ok(())
            }
        }
    }
}

impl GitLabClient {
    async fn note(
        &self,
        repository: &RepoSlug,
        kind: &str,
        iid: u64,
        body: &str,
    ) -> Result<PullRequestComment, ForgeError> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let request = self
            .http
            .post(&Self::project_path(
                repository,
                &format!("/{kind}/{iid}/notes"),
            ))?
            .json(&Body { body });
        let note: GitLabNote = self.http.json("create_note", request).await?;
        Ok(PullRequestComment {
            id: note.id.to_string(),
            kind: super::types::CommentKind::IssueComment,
            author: note.author.map(to_actor),
            body: note.body,
            created_at: normalize_timestamp(note.created_at.as_deref()),
            url: None,
        })
    }
}

impl IssueTrackerClient for GitLabClient {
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
            IssueListState::Open => "opened",
            IssueListState::Closed => "closed",
            IssueListState::All => "all",
        };
        let mut request = self
            .http
            .get(&Self::project_path(scope, "/issues"))?
            .query(&[("state", state), ("per_page", &limit.to_string())]);
        if let Some(search) = query.search.as_deref() {
            request = request.query(&[("search", search)]);
        }
        if !query.labels.is_empty() {
            request = request.query(&[("labels", query.labels.join(","))]);
        }
        let issues: Vec<GitLabIssue> = self.http.json("list_issues", request).await?;
        Ok(issues
            .into_iter()
            .map(|issue| to_issue_summary(issue, Self::PROVIDER))
            .collect())
    }

    async fn get_issue(&self, scope: &RepoSlug, key: &str) -> Result<IssueDetail, ForgeError> {
        let request = self
            .http
            .get(&Self::project_path(scope, &format!("/issues/{key}")))?;
        let issue: GitLabIssue = self.http.json("get_issue", request).await?;
        let notes_request = self
            .http
            .get(&Self::project_path(scope, &format!("/issues/{key}/notes")))?
            .query(&[("per_page", "100")]);
        let notes: Vec<GitLabNote> = self.http.json("get_issue_notes", notes_request).await?;
        let summary = to_issue_summary(issue.clone(), Self::PROVIDER);
        Ok(IssueDetail {
            summary,
            body: issue.description.unwrap_or_default(),
            comments: notes
                .into_iter()
                .filter(|note| !note.system)
                .map(|note| IssueComment {
                    id: note.id.to_string(),
                    author: note.author.map(to_actor),
                    body: note.body,
                    created_at: normalize_timestamp(note.created_at.as_deref()),
                    url: None,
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
            description: &'a str,
            labels: String,
        }
        let request = self
            .http
            .post(&Self::project_path(scope, "/issues"))?
            .json(&Body {
                title: &create.title,
                description: &create.body,
                labels: create.labels.join(","),
            });
        let issue: GitLabIssue = self.http.json("create_issue", request).await?;
        Ok(IssueCreation {
            key: issue.iid.to_string(),
            display_key: format!("#{}", issue.iid),
            url: issue.web_url,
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
        let iid = key.trim_start_matches('#');
        let request = self
            .http
            .post(&Self::project_path(scope, &format!("/issues/{iid}/notes")))?
            .json(&Body { body });
        let note: GitLabNote = self.http.json("comment_issue", request).await?;
        Ok(IssueComment {
            id: note.id.to_string(),
            author: note.author.map(to_actor),
            body: note.body,
            created_at: normalize_timestamp(note.created_at.as_deref()),
            url: None,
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
            body.insert("description".to_owned(), serde_json::json!(text));
        }
        if let Some(labels) = &update.labels {
            body.insert("labels".to_owned(), serde_json::json!(labels.join(",")));
        }
        if let Some(state) = &update.state {
            let event =
                if state.eq_ignore_ascii_case("closed") || state.eq_ignore_ascii_case("close") {
                    "close"
                } else {
                    "reopen"
                };
            body.insert("state_event".to_owned(), serde_json::json!(event));
        }
        let iid = key.trim_start_matches('#');
        let request = self
            .http
            .request(
                reqwest::Method::PUT,
                &Self::project_path(scope, &format!("/issues/{iid}")),
            )?
            .json(&serde_json::Value::Object(body));
        let issue: GitLabIssue = self.http.json("update_issue", request).await?;
        Ok(to_issue_summary(issue, Self::PROVIDER))
    }
}

#[derive(Debug, Clone, Deserialize)]
struct GitLabUser {
    username: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitLabMergeRequest {
    iid: u64,
    title: String,
    web_url: String,
    state: String,
    #[serde(default)]
    draft: Option<bool>,
    #[serde(default)]
    work_in_progress: Option<bool>,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    author: Option<GitLabUser>,
    source_branch: String,
    target_branch: String,
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    labels: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitLabIssue {
    iid: u64,
    title: String,
    web_url: String,
    state: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    author: Option<GitLabUser>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    assignees: Vec<GitLabUser>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    #[serde(default)]
    user_notes_count: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitLabNote {
    id: u64,
    body: String,
    #[serde(default)]
    author: Option<GitLabUser>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    system: bool,
}

fn to_actor(user: GitLabUser) -> Actor {
    Actor {
        login: user.username,
        display_name: user.name,
        avatar_url: user.avatar_url,
    }
}

fn to_labels(labels: Vec<String>) -> Vec<Label> {
    labels
        .into_iter()
        .map(|name| Label { name, color: None })
        .collect()
}

fn to_summary(merge: GitLabMergeRequest, provider: &'static str) -> PullRequestSummary {
    let state = if merge.merged_at.is_some() || merge.state.eq_ignore_ascii_case("merged") {
        PullRequestState::Merged
    } else if merge.state.eq_ignore_ascii_case("opened") {
        PullRequestState::Open
    } else {
        PullRequestState::Closed
    };
    PullRequestSummary {
        provider,
        number: merge.iid,
        title: merge.title,
        url: merge.web_url,
        state,
        is_draft: merge.draft.or(merge.work_in_progress).unwrap_or(false),
        head_branch: merge.source_branch,
        base_branch: merge.target_branch,
        head_sha: merge.sha,
        author: merge.author.map(to_actor),
        labels: to_labels(merge.labels.unwrap_or_default()),
        additions: 0,
        deletions: 0,
        changed_files: 0,
        created_at: normalize_timestamp(merge.created_at.as_deref()),
        updated_at: normalize_timestamp(merge.updated_at.as_deref()),
        merged_at: normalize_timestamp(merge.merged_at.as_deref()),
        closed_at: normalize_timestamp(merge.closed_at.as_deref()),
    }
}

fn to_issue_summary(issue: GitLabIssue, tracker: &'static str) -> IssueSummary {
    let category = if issue.state.eq_ignore_ascii_case("opened") {
        IssueStateCategory::Open
    } else {
        IssueStateCategory::Closed
    };
    IssueSummary {
        tracker,
        key: issue.iid.to_string(),
        display_key: format!("#{}", issue.iid),
        title: issue.title,
        url: issue.web_url,
        state: IssueState {
            name: issue.state,
            category,
        },
        author: issue.author.map(to_actor),
        labels: to_labels(issue.labels),
        assignees: issue.assignees.into_iter().map(to_actor).collect(),
        created_at: normalize_timestamp(issue.created_at.as_deref()),
        updated_at: normalize_timestamp(issue.updated_at.as_deref()),
        closed_at: normalize_timestamp(issue.closed_at.as_deref()),
        comment_count: issue.user_notes_count.unwrap_or_default(),
    }
}
