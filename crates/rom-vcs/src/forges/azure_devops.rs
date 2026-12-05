//! Azure DevOps: REST 7.1 pull requests, reviewer votes, and work items as issues.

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

const API_VERSION: &str = "7.1";
const JSON_PATCH: &str = "application/json-patch+json";

/// An Azure DevOps organization, treated as `owner` = project and `name` = repository.
#[derive(Debug, Clone)]
pub struct AzureDevOpsClient {
    http: HttpClient,
}

impl AzureDevOpsClient {
    /// The provider name reported by this adapter.
    pub const PROVIDER: &'static str = "azure-devops";
    /// The public Azure DevOps host; the organization goes in the base URL.
    pub const DEFAULT_BASE_URL: &'static str = "https://dev.azure.com";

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
            AuthScheme::Basic,
        )?)
    }

    /// The configuration this adapter was built from.
    pub fn config(&self) -> &ForgeConfig {
        self.http.config()
    }

    fn pull_path(repository: &RepoSlug, suffix: &str) -> String {
        format!(
            "/{}/_apis/git/repositories/{}/pullrequests{suffix}",
            encode_segment(&repository.owner),
            encode_segment(&repository.name)
        )
    }

    fn work_item_path(repository: &RepoSlug, suffix: &str) -> String {
        format!(
            "/{}/_apis/wit/workitems{suffix}",
            encode_segment(&repository.owner)
        )
    }

    /// The reviewer id votes are cast against, which is the signed-in identity.
    async fn reviewer_id(&self) -> Result<Option<String>, ForgeError> {
        let request = self
            .http
            .get("/_apis/connectionData")?
            .query(&[("api-version", API_VERSION)]);
        let response: AzureConnectionData = self.http.json("reviewer_id", request).await?;
        Ok(response.authenticated_user.map(|user| user.id))
    }
}

impl ForgeClient for AzureDevOpsClient {
    fn provider(&self) -> &'static str {
        Self::PROVIDER
    }

    async fn list_pull_requests(
        &self,
        repository: &RepoSlug,
        query: &ListPullRequestsQuery,
    ) -> Result<Vec<PullRequestSummary>, ForgeError> {
        let status = match query.state {
            PullRequestListState::Open => "active",
            PullRequestListState::Closed => "abandoned",
            PullRequestListState::All => "all",
        };
        let limit = query.limit.clamp(1, 100).to_string();
        let request = self.http.get(&Self::pull_path(repository, ""))?.query(&[
            ("api-version", API_VERSION),
            ("searchCriteria.status", status),
            ("$top", limit.as_str()),
        ]);
        let page: AzurePullPage = self.http.json("list_pull_requests", request).await?;
        Ok(page
            .value
            .into_iter()
            .map(|pull| to_summary(pull, Self::PROVIDER))
            .collect())
    }

    async fn get_pull_request(
        &self,
        repository: &RepoSlug,
        number: u64,
    ) -> Result<PullRequestSummary, ForgeError> {
        let request = self
            .http
            .get(&Self::pull_path(repository, &format!("/{number}")))?
            .query(&[("api-version", API_VERSION)]);
        let pull: AzurePull = self.http.json("get_pull_request", request).await?;
        Ok(to_summary(pull, Self::PROVIDER))
    }

    async fn create_pull_request(
        &self,
        repository: &RepoSlug,
        create: &CreatePullRequest,
    ) -> Result<PullRequestSummary, ForgeError> {
        #[derive(Serialize)]
        struct Body<'a> {
            source_ref_name: &'a str,
            target_ref_name: &'a str,
            title: &'a str,
            description: &'a str,
            is_draft: bool,
        }
        let source = format!("refs/heads/{}", create.head_branch);
        let target = format!("refs/heads/{}", create.base_branch);
        let request = self
            .http
            .post(&Self::pull_path(repository, ""))?
            .query(&[("api-version", API_VERSION)])
            .json(&Body {
                source_ref_name: &source,
                target_ref_name: &target,
                title: &create.title,
                description: &create.body,
                is_draft: create.draft,
            });
        let pull: AzurePull = self.http.json("create_pull_request", request).await?;
        Ok(to_summary(pull, Self::PROVIDER))
    }

    async fn comment_pull_request(
        &self,
        repository: &RepoSlug,
        number: u64,
        body: &str,
    ) -> Result<PullRequestComment, ForgeError> {
        let thread = self.create_thread(repository, number, body).await?;
        let comment = thread.comments.into_iter().next();
        let id = comment
            .as_ref()
            .map_or_else(|| thread.id.to_string(), |value| value.id.to_string());
        let author = comment
            .as_ref()
            .and_then(|value| value.created_by.clone())
            .map(to_actor);
        let body = comment
            .and_then(|value| value.content.or(value.text))
            .unwrap_or_else(|| body.to_owned());
        Ok(PullRequestComment {
            id,
            kind: CommentKind::IssueComment,
            author,
            body,
            created_at: None,
            url: None,
        })
    }

    async fn submit_pull_request_review(
        &self,
        repository: &RepoSlug,
        number: u64,
        review: &SubmitReview,
    ) -> Result<(), ForgeError> {
        let vote = match review.verdict {
            ReviewVerdict::Approve => Some(10),
            ReviewVerdict::RequestChanges => Some(-10),
            ReviewVerdict::Comment => None,
        };
        if let Some(vote) = vote
            && let Some(reviewer_id) = self.reviewer_id().await?
        {
            let request = self
                .http
                .request(
                    reqwest::Method::PUT,
                    &Self::pull_path(repository, &format!("/{number}/reviewers/{reviewer_id}")),
                )?
                .query(&[("api-version", API_VERSION)])
                .json(&serde_json::json!({ "vote": vote, "id": reviewer_id }));
            self.http
                .empty("submit_pull_request_review", request)
                .await?;
            if review.body.trim().is_empty() {
                return Ok(());
            }
        }
        self.create_thread(repository, number, &review.body).await?;
        Ok(())
    }
}

impl AzureDevOpsClient {
    async fn create_thread(
        &self,
        repository: &RepoSlug,
        number: u64,
        body: &str,
    ) -> Result<AzureThread, ForgeError> {
        #[derive(Serialize)]
        struct NewComment<'a> {
            parent_comment_id: u32,
            content: &'a str,
            comment_type: u32,
        }
        #[derive(Serialize)]
        struct Body<'a> {
            comments: [NewComment<'a>; 1],
            status: &'a str,
        }
        let request = self
            .http
            .post(&Self::pull_path(repository, &format!("/{number}/threads")))?
            .query(&[("api-version", API_VERSION)])
            .json(&Body {
                comments: [NewComment {
                    parent_comment_id: 0,
                    content: body,
                    comment_type: 1,
                }],
                status: "active",
            });
        self.http.json("create_thread", request).await
    }
}

impl IssueTrackerClient for AzureDevOpsClient {
    fn tracker(&self) -> &'static str {
        Self::PROVIDER
    }

    async fn list_issues(
        &self,
        scope: &RepoSlug,
        query: &ListIssuesQuery,
    ) -> Result<Vec<IssueSummary>, ForgeError> {
        let mut clause = String::from("[System.TeamProject] = @project");
        match query.state {
            IssueListState::Open => clause.push_str(" AND [System.State] <> 'Closed' AND [System.State] <> 'Done' AND [System.State] <> 'Removed'"),
            IssueListState::Closed => clause.push_str(" AND ([System.State] = 'Closed' OR [System.State] = 'Done' OR [System.State] = 'Removed')"),
            IssueListState::All => {}
        }
        if let Some(assignee) = query.assignee.as_deref() {
            clause.push_str(&format!(" AND [System.AssignedTo] = '{assignee}'"));
        }
        let wiql = format!(
            "SELECT [System.Id] FROM WorkItems WHERE {clause} ORDER BY [System.ChangedDate] DESC"
        );
        let limit = query.limit.clamp(1, 200);
        let request = self
            .http
            .post(&format!("/{}/_apis/wit/wiql", encode_segment(&scope.owner)))?
            .query(&[("api-version", API_VERSION), ("$top", &limit.to_string())])
            .json(&serde_json::json!({ "query": wiql }));
        let result: AzureWiqlResult = self.http.json("list_issues", request).await?;
        let ids: Vec<String> = result
            .work_items
            .into_iter()
            .take(limit as usize)
            .map(|item| item.id.to_string())
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let detail_request = self
            .http
            .get(&Self::work_item_path(scope, ""))?
            .query(&[("api-version", API_VERSION), ("ids", &ids.join(","))]);
        let page: AzureWorkItemPage = self.http.json("list_issue_details", detail_request).await?;
        Ok(page
            .value
            .into_iter()
            .map(|item| to_issue_summary(item, Self::PROVIDER))
            .collect())
    }

    async fn get_issue(&self, scope: &RepoSlug, key: &str) -> Result<IssueDetail, ForgeError> {
        let request = self
            .http
            .get(&Self::work_item_path(scope, &format!("/{key}")))?;
        let item: AzureWorkItem = self.http.json("get_issue", request).await?;
        let comments_request = self.http.get(&format!(
            "/{}/_apis/wit/workItems/{key}/comments",
            encode_segment(&scope.owner)
        ))?;
        let page: AzureCommentPage = self
            .http
            .json("get_issue_comments", comments_request)
            .await?;
        let summary = to_issue_summary(item.clone(), Self::PROVIDER);
        Ok(IssueDetail {
            summary,
            body: item.field("System.Description").unwrap_or_default(),
            comments: page
                .comments
                .into_iter()
                .map(|comment| IssueComment {
                    id: comment.id.to_string(),
                    author: comment.created_by.map(to_actor),
                    body: comment.text.unwrap_or_default(),
                    created_at: normalize_timestamp(comment.created_date.as_deref()),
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
        let mut patch = vec![json_patch("System.Title", create.title.clone())];
        if !create.body.is_empty() {
            patch.push(json_patch("System.Description", create.body.clone()));
        }
        if !create.labels.is_empty() {
            patch.push(json_patch("System.Tags", create.labels.join("; ")));
        }
        // Azure answers a JSON-Patch create with the work item itself.
        let request = self
            .http
            .post(&Self::work_item_path(scope, "/$Issue"))?
            .query(&[("api-version", API_VERSION)])
            .header(reqwest::header::CONTENT_TYPE, JSON_PATCH)
            .json(&serde_json::Value::Array(patch));
        let item: AzureWorkItem = self.http.json("create_issue", request).await?;
        Ok(IssueCreation {
            key: item.id.to_string(),
            display_key: format!("#{}", item.id),
            url: item.html_url().unwrap_or_default(),
        })
    }

    async fn comment_issue(
        &self,
        scope: &RepoSlug,
        key: &str,
        body: &str,
    ) -> Result<IssueComment, ForgeError> {
        let request = self
            .http
            .post(&format!(
                "/{}/_apis/wit/workItems/{key}/comments",
                encode_segment(&scope.owner)
            ))?
            .query(&[("api-version", "7.1-preview.3")])
            .json(&serde_json::json!({ "text": body }));
        let comment: AzureComment = self.http.json("comment_issue", request).await?;
        Ok(IssueComment {
            id: comment.id.to_string(),
            author: comment.created_by.map(to_actor),
            body: comment.text.unwrap_or_else(|| body.to_owned()),
            created_at: normalize_timestamp(comment.created_date.as_deref()),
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
        let mut patch = Vec::new();
        if let Some(title) = &update.title {
            patch.push(json_patch("System.Title", title.clone()));
        }
        if let Some(text) = &update.body {
            patch.push(json_patch("System.Description", text.clone()));
        }
        if let Some(labels) = &update.labels {
            patch.push(json_patch("System.Tags", labels.join("; ")));
        }
        if let Some(state) = &update.state {
            patch.push(json_patch("System.State", state.clone()));
        }
        let request = self
            .http
            .request(
                reqwest::Method::PATCH,
                &Self::work_item_path(scope, &format!("/{key}")),
            )?
            .query(&[("api-version", API_VERSION)])
            .header(reqwest::header::CONTENT_TYPE, JSON_PATCH)
            .json(&serde_json::Value::Array(patch));
        let item: AzureWorkItem = self.http.json("update_issue", request).await?;
        Ok(to_issue_summary(item, Self::PROVIDER))
    }
}

fn json_patch(path: &str, value: String) -> serde_json::Value {
    serde_json::json!({
        "op": "add",
        "path": format!("/fields/{path}"),
        "value": value,
    })
}

#[derive(Debug, Clone, Deserialize)]
struct AzureIdentity {
    #[serde(default, rename = "displayName")]
    display_name: Option<String>,
    #[serde(default, rename = "uniqueName")]
    unique_name: Option<String>,
    #[serde(default, rename = "imageUrl")]
    image_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct AzureAuthenticatedUser {
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
struct AzureConnectionData {
    #[serde(default, rename = "authenticatedUser")]
    authenticated_user: Option<AzureAuthenticatedUser>,
}

#[derive(Debug, Clone, Deserialize)]
struct AzureCommit {
    #[serde(default, rename = "commitId")]
    commit_id: String,
}

#[derive(Debug, Clone, Deserialize)]
struct AzurePull {
    #[serde(default, rename = "pullRequestId")]
    pull_request_id: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    status: String,
    #[serde(default, rename = "creationDate")]
    creation_date: Option<String>,
    #[serde(default, rename = "closedDate")]
    closed_date: Option<String>,
    #[serde(default, rename = "createdBy")]
    created_by: Option<AzureIdentity>,
    #[serde(default, rename = "sourceRefName")]
    source_ref_name: String,
    #[serde(default, rename = "targetRefName")]
    target_ref_name: String,
    #[serde(default, rename = "isDraft")]
    is_draft: bool,
    #[serde(default, rename = "lastMergeSourceCommit")]
    last_merge_source_commit: Option<AzureCommit>,
    #[serde(default, rename = "_links")]
    links: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct AzurePullPage {
    #[serde(default = "Vec::new")]
    value: Vec<AzurePull>,
}

#[derive(Debug, Clone, Deserialize)]
struct AzureComment {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default, rename = "createdBy")]
    created_by: Option<AzureIdentity>,
    #[serde(default, rename = "createdDate")]
    created_date: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct AzureThread {
    #[serde(default)]
    id: u64,
    #[serde(default = "Vec::new")]
    comments: Vec<AzureComment>,
}

#[derive(Debug, Clone, Deserialize)]
struct AzureWiqlWorkItem {
    #[serde(default)]
    id: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct AzureWiqlResult {
    #[serde(default, rename = "workItems")]
    work_items: Vec<AzureWiqlWorkItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct AzureWorkItem {
    #[serde(default)]
    id: u64,
    #[serde(default = "serde_json::Map::new")]
    fields: serde_json::Map<String, serde_json::Value>,
    #[serde(default, rename = "_links")]
    links: Option<serde_json::Value>,
}

impl AzureWorkItem {
    fn field(&self, key: &str) -> Option<String> {
        self.fields
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    }

    fn identity(&self, key: &str) -> Option<AzureIdentity> {
        self.fields
            .get(key)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
    }

    fn html_url(&self) -> Option<String> {
        let links = self.links.as_ref()?;
        let html = links.get("html")?;
        html.get("href")?.as_str().map(str::to_owned)
    }
}

#[derive(Debug, Clone, Deserialize)]
struct AzureWorkItemPage {
    #[serde(default = "Vec::new")]
    value: Vec<AzureWorkItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct AzureCommentPage {
    #[serde(default = "Vec::new")]
    comments: Vec<AzureComment>,
}

fn to_actor(identity: AzureIdentity) -> Actor {
    Actor {
        login: identity
            .unique_name
            .clone()
            .unwrap_or_else(|| identity.display_name.clone().unwrap_or_default()),
        display_name: identity.display_name,
        avatar_url: identity.image_url,
    }
}

fn strip_ref(refname: &str) -> String {
    refname
        .strip_prefix("refs/heads/")
        .unwrap_or(refname)
        .to_owned()
}

fn to_summary(pull: AzurePull, provider: &'static str) -> PullRequestSummary {
    let state = match pull.status.to_ascii_lowercase().as_str() {
        "completed" => PullRequestState::Merged,
        "abandoned" => PullRequestState::Closed,
        _ => PullRequestState::Open,
    };
    let url = pull
        .links
        .as_ref()
        .and_then(|links| links.get("web"))
        .and_then(|web| web.get("href"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .unwrap_or_default();
    PullRequestSummary {
        provider,
        number: pull.pull_request_id,
        title: pull.title,
        url,
        state,
        is_draft: pull.is_draft,
        head_branch: strip_ref(&pull.source_ref_name),
        base_branch: strip_ref(&pull.target_ref_name),
        head_sha: pull.last_merge_source_commit.map(|commit| commit.commit_id),
        author: pull.created_by.map(to_actor),
        labels: Vec::new(),
        additions: 0,
        deletions: 0,
        changed_files: 0,
        created_at: normalize_timestamp(pull.creation_date.as_deref()),
        updated_at: normalize_timestamp(pull.creation_date.as_deref()),
        merged_at: if state == PullRequestState::Merged {
            normalize_timestamp(pull.closed_date.as_deref())
        } else {
            None
        },
        closed_at: normalize_timestamp(pull.closed_date.as_deref()),
    }
}

fn to_issue_summary(item: AzureWorkItem, tracker: &'static str) -> IssueSummary {
    let state_name = item
        .field("System.State")
        .unwrap_or_else(|| "Active".to_owned());
    let category = match state_name.to_ascii_lowercase().as_str() {
        "closed" | "done" | "removed" | "resolved" => IssueStateCategory::Closed,
        _ => IssueStateCategory::Open,
    };
    let labels: Vec<Label> = item
        .field("System.Tags")
        .map(|tags| {
            tags.split(';')
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
                .map(|tag| Label {
                    name: tag.to_owned(),
                    color: None,
                })
                .collect()
        })
        .unwrap_or_default();
    let assignee = item.identity("System.AssignedTo");
    IssueSummary {
        tracker,
        key: item.id.to_string(),
        display_key: format!("#{}", item.id),
        title: item.field("System.Title").unwrap_or_default(),
        url: item.html_url().unwrap_or_default(),
        state: IssueState {
            name: state_name,
            category,
        },
        author: item.identity("System.CreatedBy").map(to_actor),
        labels,
        assignees: assignee.map(to_actor).into_iter().collect(),
        created_at: normalize_timestamp(item.field("System.CreatedDate").as_deref()),
        updated_at: normalize_timestamp(item.field("System.ChangedDate").as_deref()),
        closed_at: normalize_timestamp(item.field("System.ClosedDate").as_deref()),
        comment_count: 0,
    }
}
