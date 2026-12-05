//! Linear: one GraphQL endpoint, with API keys sent raw in `Authorization`.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::IssueTrackerClient;
use super::http::{AuthScheme, ForgeConfig, HttpClient};
use super::types::{
    Actor, CreateIssue, IssueComment, IssueCreation, IssueDetail, IssueListState, IssueState,
    IssueStateCategory, IssueSummary, Label, ListIssuesQuery, RepoSlug, UpdateIssue,
    normalize_timestamp,
};
use crate::error::ForgeError;

const ISSUE_FIELDS: &str = r#"
  id
  identifier
  title
  description
  url
  state { name type }
  assignee { id name displayName avatarUrl }
  labels { nodes { name color } }
  createdAt
  updatedAt
  completedAt
  canceledAt
"#;

/// A Linear workspace, addressed by its GraphQL host.
#[derive(Debug, Clone)]
pub struct LinearClient {
    http: HttpClient,
}

impl LinearClient {
    /// The tracker name reported by this adapter.
    pub const TRACKER: &'static str = "linear";
    /// The public Linear host.
    pub const DEFAULT_BASE_URL: &'static str = "https://api.linear.app";

    /// Builds the adapter from an explicit configuration.
    pub fn new(config: ForgeConfig) -> Result<Self, ForgeError> {
        Ok(Self {
            http: HttpClient::new(Self::TRACKER, config)?,
        })
    }

    /// Builds the adapter against `base_url` with no credential yet.
    pub fn with_base_url(base_url: &str) -> Result<Self, ForgeError> {
        Self::new(ForgeConfig::new(Self::TRACKER, base_url, AuthScheme::Raw)?)
    }

    /// The configuration this adapter was built from.
    pub fn config(&self) -> &ForgeConfig {
        self.http.config()
    }

    async fn query<T: serde::de::DeserializeOwned>(
        &self,
        operation: &'static str,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<T, ForgeError> {
        #[derive(Serialize)]
        struct Body<'a> {
            query: &'a str,
            variables: serde_json::Value,
        }
        #[derive(Deserialize)]
        struct Envelope<T> {
            data: Option<T>,
            #[serde(default)]
            errors: Vec<GraphQlError>,
        }
        #[derive(Deserialize)]
        struct GraphQlError {
            #[serde(default)]
            message: String,
        }

        let request = self.http.post("/graphql")?.json(&Body { query, variables });
        let envelope: Envelope<T> = self.http.json(operation, request).await?;
        match envelope.data {
            Some(data) => Ok(data),
            None => Err(ForgeError::Decode {
                provider: Self::TRACKER,
                operation,
                detail: envelope
                    .errors
                    .into_iter()
                    .map(|error| error.message)
                    .collect::<Vec<_>>()
                    .join("; "),
            }),
        }
    }

    /// The workspace's teams, so a caller can resolve the team an issue belongs to.
    pub async fn list_teams(&self) -> Result<Vec<LinearTeam>, ForgeError> {
        #[derive(Deserialize)]
        struct Data {
            teams: Nodes<LinearTeam>,
        }
        let data: Data = self
            .query(
                "list_teams",
                "query Teams { teams { nodes { id key name } } }",
                serde_json::Value::Null,
            )
            .await?;
        Ok(data.teams.nodes)
    }

    /// One issue, read raw so a caller can address it by its internal id.
    async fn issue(&self, key: &str) -> Result<LinearIssue, ForgeError> {
        #[derive(Deserialize)]
        struct Data {
            issue: Option<LinearIssue>,
        }
        let document =
            format!("query Issue($id: String!) {{ issue(id: $id) {{ {ISSUE_FIELDS} }} }}");
        let data: Data = self
            .query("get_issue", &document, json!({ "id": key }))
            .await?;
        data.issue.ok_or_else(|| ForgeError::Decode {
            provider: Self::TRACKER,
            operation: "get_issue",
            detail: format!("Linear returned no issue for `{key}`"),
        })
    }
}

impl IssueTrackerClient for LinearClient {
    fn tracker(&self) -> &'static str {
        Self::TRACKER
    }

    async fn list_issues(
        &self,
        scope: &RepoSlug,
        query: &ListIssuesQuery,
    ) -> Result<Vec<IssueSummary>, ForgeError> {
        let mut filter = serde_json::Map::new();
        filter.insert("team".to_owned(), json!({ "key": { "eq": scope.name } }));
        if let Some(search) = query.search.as_deref() {
            filter.insert("title".to_owned(), json!({ "containsIgnoreCase": search }));
        }
        if let Some(assignee) = query.assignee.as_deref() {
            filter.insert("assignee".to_owned(), json!({ "name": { "eq": assignee } }));
        }
        match query.state {
            IssueListState::Open => {
                filter.insert(
                    "state".to_owned(),
                    json!({ "type": { "nin": ["completed", "canceled"] } }),
                );
            }
            IssueListState::Closed => {
                filter.insert(
                    "state".to_owned(),
                    json!({ "type": { "in": ["completed", "canceled"] } }),
                );
            }
            IssueListState::All => {}
        }

        #[derive(Deserialize)]
        struct Data {
            issues: Nodes<LinearIssue>,
        }
        let document = format!(
            "query Issues($filter: IssueFilter, $first: Int) {{ issues(filter: $filter, first: $first) {{ nodes {{ {ISSUE_FIELDS} }} }} }}"
        );
        let data: Data = self
            .query(
                "list_issues",
                &document,
                json!({
                    "filter": serde_json::Value::Object(filter),
                    "first": query.limit.clamp(1, 100),
                }),
            )
            .await?;
        Ok(data
            .issues
            .nodes
            .into_iter()
            .map(|issue| to_summary(issue, Self::TRACKER))
            .collect())
    }

    async fn get_issue(&self, _scope: &RepoSlug, key: &str) -> Result<IssueDetail, ForgeError> {
        #[derive(Deserialize)]
        struct Data {
            issue: Option<LinearIssue>,
        }
        let document = format!(
            "query Issue($id: String!) {{ issue(id: $id) {{ {ISSUE_FIELDS} comments {{ nodes {{ id body createdAt url user {{ id name displayName avatarUrl }} }} }} }} }}"
        );
        let data: Data = self
            .query("get_issue", &document, json!({ "id": key }))
            .await?;
        let issue = data.issue.ok_or_else(|| ForgeError::Decode {
            provider: Self::TRACKER,
            operation: "get_issue",
            detail: format!("Linear returned no issue for `{key}`"),
        })?;
        let summary = to_summary(issue.clone(), Self::TRACKER);
        let comments = issue
            .comments
            .map(|nodes| {
                nodes
                    .nodes
                    .into_iter()
                    .map(|comment| IssueComment {
                        id: comment.id,
                        author: comment.user.map(to_actor),
                        body: comment.body,
                        created_at: normalize_timestamp(comment.created_at.as_deref()),
                        url: comment.url,
                        internal: false,
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(IssueDetail {
            summary,
            body: issue.description.unwrap_or_default(),
            comments,
        })
    }

    async fn create_issue(
        &self,
        scope: &RepoSlug,
        create: &CreateIssue,
    ) -> Result<IssueCreation, ForgeError> {
        #[derive(Deserialize)]
        struct Data {
            #[serde(rename = "issueCreate")]
            issue_create: MutationResult<LinearIssueCreation>,
        }
        let document = "mutation IssueCreate($input: IssueCreateInput!) { issueCreate(input: $input) { success issue { id identifier url } } }";
        let data: Data = self
            .query(
                "create_issue",
                document,
                json!({
                    "input": {
                        "teamId": scope.name,
                        "title": create.title,
                        "description": create.body,
                    }
                }),
            )
            .await?;
        let created = data
            .issue_create
            .into_issue(Self::TRACKER, "create_issue")?;
        Ok(IssueCreation {
            key: created.identifier.clone(),
            display_key: created.identifier,
            url: created.url.unwrap_or_default(),
        })
    }

    async fn comment_issue(
        &self,
        _scope: &RepoSlug,
        key: &str,
        body: &str,
    ) -> Result<IssueComment, ForgeError> {
        #[derive(Deserialize)]
        struct Data {
            #[serde(rename = "commentCreate")]
            comment_create: MutationResult<LinearComment>,
        }
        // Linear addresses a comment target by its internal id, so the issue is read first.
        let issue = self.issue(key).await?;
        let document = "mutation CommentCreate($input: CommentCreateInput!) { commentCreate(input: $input) { success comment { id body createdAt url user { id name displayName avatarUrl } } } }";
        let data: Data = self
            .query(
                "comment_issue",
                document,
                json!({
                    "input": {
                        "issueId": issue.id,
                        "body": body,
                    }
                }),
            )
            .await?;
        let comment = data
            .comment_create
            .into_value(Self::TRACKER, "comment_issue")?;
        Ok(IssueComment {
            id: comment.id,
            author: comment.user.map(to_actor),
            body: comment.body,
            created_at: normalize_timestamp(comment.created_at.as_deref()),
            url: comment.url,
            internal: false,
        })
    }

    async fn update_issue(
        &self,
        scope: &RepoSlug,
        key: &str,
        update: &UpdateIssue,
    ) -> Result<IssueSummary, ForgeError> {
        #[derive(Deserialize)]
        struct Data {
            #[serde(rename = "issueUpdate")]
            issue_update: MutationResult<LinearIssue>,
        }
        let issue = self.get_issue(scope, key).await?;
        let mut input = serde_json::Map::new();
        if let Some(title) = &update.title {
            input.insert("title".to_owned(), json!(title));
        }
        if let Some(body) = &update.body {
            input.insert("description".to_owned(), json!(body));
        }
        if let Some(state) = &update.state {
            input.insert("stateId".to_owned(), json!(state));
        }
        let document = format!(
            "mutation IssueUpdate($id: String!, $input: IssueUpdateInput!) {{ issueUpdate(id: $id, input: $input) {{ success issue {{ {ISSUE_FIELDS} }} }} }}"
        );
        let data: Data = self
            .query(
                "update_issue",
                &document,
                json!({
                    "id": issue.summary.key,
                    "input": serde_json::Value::Object(input),
                }),
            )
            .await?;
        let issue = data
            .issue_update
            .into_value(Self::TRACKER, "update_issue")?;
        Ok(to_summary(issue, Self::TRACKER))
    }
}

#[derive(Debug, Clone, Deserialize)]
struct Nodes<T> {
    #[serde(default = "Vec::new")]
    nodes: Vec<T>,
}

#[derive(Debug, Clone, Deserialize)]
struct MutationResult<T> {
    #[serde(default)]
    success: bool,
    // A missing `Option` is already `None`; a `#[serde(default)]` here would make serde demand
    // `T: Default` from every payload type.
    issue: Option<T>,
    comment: Option<T>,
}

impl<T> MutationResult<T> {
    fn into_issue(self, provider: &'static str, operation: &'static str) -> Result<T, ForgeError> {
        match (self.success, self.issue) {
            (true, Some(issue)) => Ok(issue),
            _ => Err(ForgeError::Decode {
                provider,
                operation,
                detail: "the mutation reported no issue".to_owned(),
            }),
        }
    }

    fn into_value(self, provider: &'static str, operation: &'static str) -> Result<T, ForgeError> {
        match (self.success, self.issue.or(self.comment)) {
            (true, Some(value)) => Ok(value),
            _ => Err(ForgeError::Decode {
                provider,
                operation,
                detail: "the mutation reported no value".to_owned(),
            }),
        }
    }
}

/// One Linear team.
#[derive(Debug, Clone, Deserialize)]
pub struct LinearTeam {
    pub id: String,
    pub key: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
struct LinearUser {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "displayName", alias = "display_name")]
    display_name: Option<String>,
    #[serde(default, rename = "avatarUrl")]
    avatar_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct LinearState {
    name: String,
    #[serde(rename = "type")]
    state_type: String,
}

#[derive(Debug, Clone, Deserialize)]
struct LinearLabel {
    name: String,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct LinearLabels {
    #[serde(default = "Vec::new")]
    nodes: Vec<LinearLabel>,
}

#[derive(Debug, Clone, Deserialize)]
struct LinearComment {
    id: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    user: Option<LinearUser>,
    #[serde(default, rename = "createdAt")]
    created_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct LinearComments {
    #[serde(default = "Vec::new")]
    nodes: Vec<LinearComment>,
}

#[derive(Debug, Clone, Deserialize)]
struct LinearIssue {
    id: String,
    identifier: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    state: Option<LinearState>,
    #[serde(default)]
    assignee: Option<LinearUser>,
    #[serde(default)]
    labels: Option<LinearLabels>,
    #[serde(default, rename = "createdAt")]
    created_at: Option<String>,
    #[serde(default, rename = "updatedAt")]
    updated_at: Option<String>,
    #[serde(default, rename = "completedAt")]
    completed_at: Option<String>,
    #[serde(default, rename = "canceledAt")]
    canceled_at: Option<String>,
    #[serde(default)]
    comments: Option<LinearComments>,
}

#[derive(Debug, Clone, Deserialize)]
struct LinearIssueCreation {
    identifier: String,
    #[serde(default)]
    url: Option<String>,
}

fn to_actor(user: LinearUser) -> Actor {
    Actor {
        login: if user.name.is_empty() {
            user.display_name.clone().unwrap_or_default()
        } else {
            user.name
        },
        display_name: user.display_name,
        avatar_url: user.avatar_url,
    }
}

fn to_summary(issue: LinearIssue, tracker: &'static str) -> IssueSummary {
    let state = issue.state.unwrap_or(LinearState {
        name: "Unknown".to_owned(),
        state_type: "unstarted".to_owned(),
    });
    let category = match state.state_type.as_str() {
        "completed" | "canceled" => IssueStateCategory::Closed,
        _ => IssueStateCategory::Open,
    };
    IssueSummary {
        tracker,
        key: issue.identifier.clone(),
        display_key: issue.identifier.clone(),
        title: issue.title,
        url: issue.url.unwrap_or_default(),
        state: IssueState {
            name: state.name,
            category,
        },
        author: issue.assignee.map(to_actor),
        labels: issue
            .labels
            .map(|labels| {
                labels
                    .nodes
                    .into_iter()
                    .map(|label| Label {
                        name: label.name,
                        color: label.color,
                    })
                    .collect()
            })
            .unwrap_or_default(),
        assignees: Vec::new(),
        created_at: normalize_timestamp(issue.created_at.as_deref()),
        updated_at: normalize_timestamp(issue.updated_at.as_deref()),
        closed_at: normalize_timestamp(issue.completed_at.or(issue.canceled_at).as_deref()),
        comment_count: issue
            .comments
            .map(|comments| comments.nodes.len() as u32)
            .unwrap_or_default(),
    }
}
