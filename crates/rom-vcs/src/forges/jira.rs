//! Jira: one REST v3 site for issues, with Jira Service Management internal notes.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use super::IssueTrackerClient;
use super::http::{AuthScheme, ForgeConfig, HttpClient};
use super::types::{
    Actor, CreateIssue, IssueComment, IssueCreation, IssueDetail, IssueListState, IssueState,
    IssueStateCategory, IssueSummary, Label, ListIssuesQuery, RepoSlug, UpdateIssue,
    encode_segment, normalize_timestamp,
};
use crate::error::ForgeError;

/// The fields every read asks for, so one shape serves both a listing and a single issue.
const ISSUE_FIELDS: &str =
    "summary,status,assignee,reporter,creator,labels,created,updated,resolutiondate,comment";
/// What Jira calls an issue out of the box; a project that renames it still accepts `Task`.
const DEFAULT_ISSUE_TYPE: &str = "Task";
/// The Jira Service Management property that marks a note customers cannot see.
const INTERNAL_COMMENT_PROPERTY: &str = "sd.public.comment";

/// A Jira site, addressed by its REST API root.
#[derive(Debug, Clone)]
pub struct JiraClient {
    http: HttpClient,
}

impl JiraClient {
    /// The tracker name reported by this adapter.
    pub const TRACKER: &'static str = "jira";
    /// The REST prefix Jira Cloud serves; [`JiraClient::for_site`] appends it to a site.
    pub const DEFAULT_API_PATH: &'static str = "rest/api/3";

    /// Builds the adapter from an explicit configuration whose base URL ends with the API prefix.
    pub fn new(config: ForgeConfig) -> Result<Self, ForgeError> {
        Ok(Self {
            http: HttpClient::new(Self::TRACKER, config)?,
        })
    }

    /// Builds the adapter against a base URL that already ends with the REST prefix.
    ///
    /// Jira Cloud expects the account's email as the basic-auth username and an API token as the
    /// password, so the credential is read from [`ForgeConfig::with_token`] and
    /// [`ForgeConfig::with_username`].
    pub fn with_base_url(base_url: &str) -> Result<Self, ForgeError> {
        Self::new(ForgeConfig::new(
            Self::TRACKER,
            base_url,
            AuthScheme::Basic,
        )?)
    }

    /// Builds the adapter against a Jira site such as `https://acme.atlassian.net`.
    pub fn for_site(site_url: &str) -> Result<Self, ForgeError> {
        let site = site_url.trim().trim_end_matches('/');
        Self::with_base_url(&format!("{site}/{}", Self::DEFAULT_API_PATH))
    }

    /// The configuration this adapter was built from.
    pub fn config(&self) -> &ForgeConfig {
        self.http.config()
    }

    /// The site a person opens in a browser, with the REST prefix removed.
    pub fn site_root(&self) -> String {
        let base = self.http.base_url();
        let path = base.path().trim_end_matches('/');
        let site_path = ["/rest/api/3", "/rest/api/2"]
            .iter()
            .find_map(|suffix| path.strip_suffix(suffix))
            .unwrap_or(path);
        let mut root = format!(
            "{}://{}",
            base.scheme(),
            base.host_str().unwrap_or_default()
        );
        if let Some(port) = base.port() {
            root.push(':');
            root.push_str(&port.to_string());
        }
        root.push_str(site_path);
        root
    }

    /// The browser address of one issue.
    pub fn browse_url(&self, key: &str) -> String {
        format!("{}/browse/{key}", self.site_root())
    }

    /// The site's projects, so a caller can resolve the project an issue belongs to.
    pub async fn list_projects(&self) -> Result<Vec<JiraProject>, ForgeError> {
        let request = self.http.get("/project")?.query(&[("maxResults", "100")]);
        self.http.json("list_projects", request).await
    }

    async fn issue(&self, key: &str) -> Result<JiraIssue, ForgeError> {
        let path = format!("/issue/{}", encode_segment(key));
        let request = self.http.get(&path)?.query(&[("fields", ISSUE_FIELDS)]);
        self.http.json("get_issue", request).await
    }

    async fn comments(&self, key: &str) -> Result<Vec<IssueComment>, ForgeError> {
        let path = format!("/issue/{}/comment", encode_segment(key));
        let request = self.http.get(&path)?.query(&[("maxResults", "100")]);
        let page: JiraCommentPage = self.http.json("get_issue_comments", request).await?;
        Ok(page
            .comments
            .into_iter()
            .map(|comment| self.to_comment(comment, key))
            .collect())
    }

    /// Moves an issue to `state`, named by the transition, its id, or the status it reaches.
    async fn transition(&self, key: &str, state: &str) -> Result<(), ForgeError> {
        let path = format!("/issue/{}/transitions", encode_segment(key));
        let page: JiraTransitionPage = self
            .http
            .json("list_transitions", self.http.get(&path)?)
            .await?;
        let wanted = state.trim();
        let available = page
            .transitions
            .iter()
            .map(|candidate| candidate.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let chosen = page
            .transitions
            .iter()
            .find(|candidate| {
                candidate.id == wanted
                    || candidate.name.eq_ignore_ascii_case(wanted)
                    || candidate
                        .to
                        .as_ref()
                        .is_some_and(|status| status.name.eq_ignore_ascii_case(wanted))
            })
            .ok_or_else(|| ForgeError::InvalidRequest {
                provider: Self::TRACKER,
                operation: "update_issue",
                detail: format!(
                    "`{wanted}` is not a transition available for `{key}` (available: {available})"
                ),
            })?;
        let request = self
            .http
            .post(&path)?
            .json(&json!({ "transition": { "id": chosen.id } }));
        self.http.empty("transition_issue", request).await
    }

    fn to_summary(&self, issue: &JiraIssue) -> IssueSummary {
        let fields = &issue.fields;
        let status = fields.status.as_ref();
        let category = match status
            .and_then(|status| status.status_category.as_ref())
            .map(|status_category| status_category.key.as_str())
        {
            Some("done") => IssueStateCategory::Closed,
            _ => IssueStateCategory::Open,
        };
        let state_name = status
            .map(|status| status.name.trim())
            .filter(|name| !name.is_empty())
            .map_or_else(|| category.as_str().to_owned(), str::to_owned);
        IssueSummary {
            tracker: Self::TRACKER,
            key: issue.key.clone(),
            display_key: issue.key.clone(),
            title: fields.summary.trim().to_owned(),
            url: self.browse_url(&issue.key),
            state: IssueState {
                name: state_name,
                category,
            },
            author: fields
                .reporter
                .as_ref()
                .or(fields.creator.as_ref())
                .map(to_actor),
            labels: fields
                .labels
                .iter()
                .map(|name| Label {
                    name: name.clone(),
                    color: None,
                })
                .collect(),
            assignees: fields.assignee.iter().map(to_actor).collect(),
            created_at: normalize_timestamp(fields.created.as_deref()),
            updated_at: normalize_timestamp(fields.updated.as_deref()),
            closed_at: normalize_timestamp(fields.resolutiondate.as_deref()),
            comment_count: fields
                .comment
                .as_ref()
                .map_or(0, |page| page.total.unwrap_or(page.comments.len() as u32)),
        }
    }

    fn to_comment(&self, comment: JiraComment, key: &str) -> IssueComment {
        let internal = is_internal(&comment);
        let author = comment.author.as_ref().map(to_actor);
        let body = comment.body.as_ref().map_or_else(String::new, adf_to_text);
        let created_at = normalize_timestamp(comment.created.as_deref());
        let url = if comment.id.is_empty() {
            None
        } else {
            Some(format!(
                "{}?focusedCommentId={}",
                self.browse_url(key),
                comment.id
            ))
        };
        IssueComment {
            id: comment.id,
            author,
            body,
            created_at,
            url,
            internal,
        }
    }
}

impl IssueTrackerClient for JiraClient {
    fn tracker(&self) -> &'static str {
        Self::TRACKER
    }

    async fn list_issues(
        &self,
        scope: &RepoSlug,
        query: &ListIssuesQuery,
    ) -> Result<Vec<IssueSummary>, ForgeError> {
        let limit = query.limit.clamp(1, 100).to_string();
        let jql = build_jql(project_key(scope), query);
        let request = self.http.get("/search")?.query(&[
            ("jql", jql.as_str()),
            ("maxResults", limit.as_str()),
            ("fields", ISSUE_FIELDS),
        ]);
        let page: JiraSearchPage = self.http.json("list_issues", request).await?;
        Ok(page
            .issues
            .iter()
            .map(|issue| self.to_summary(issue))
            .collect())
    }

    async fn get_issue(&self, _scope: &RepoSlug, key: &str) -> Result<IssueDetail, ForgeError> {
        let issue = self.issue(key).await?;
        let comments = self.comments(key).await?;
        let summary = self.to_summary(&issue);
        Ok(IssueDetail {
            summary,
            body: issue
                .fields
                .description
                .as_ref()
                .map_or_else(String::new, adf_to_text),
            comments,
        })
    }

    async fn create_issue(
        &self,
        scope: &RepoSlug,
        create: &CreateIssue,
    ) -> Result<IssueCreation, ForgeError> {
        let mut fields = serde_json::Map::new();
        fields.insert("project".to_owned(), json!({ "key": project_key(scope) }));
        fields.insert("summary".to_owned(), json!(create.title));
        fields.insert(
            "issuetype".to_owned(),
            json!({ "name": DEFAULT_ISSUE_TYPE }),
        );
        if !create.body.trim().is_empty() {
            fields.insert("description".to_owned(), text_to_adf(&create.body));
        }
        if !create.labels.is_empty() {
            fields.insert("labels".to_owned(), json!(create.labels));
        }
        if let Some(assignee) = create.assignees.first() {
            fields.insert("assignee".to_owned(), assignee_field(assignee));
        }
        let request = self.http.post("/issue")?.json(&json!({ "fields": fields }));
        let created: JiraCreatedIssue = self.http.json("create_issue", request).await?;
        Ok(IssueCreation {
            display_key: created.key.clone(),
            url: self.browse_url(&created.key),
            key: created.key,
        })
    }

    async fn comment_issue(
        &self,
        _scope: &RepoSlug,
        key: &str,
        body: &str,
    ) -> Result<IssueComment, ForgeError> {
        let path = format!("/issue/{}/comment", encode_segment(key));
        let request = self
            .http
            .post(&path)?
            .json(&json!({ "body": text_to_adf(body) }));
        let comment: JiraComment = self.http.json("comment_issue", request).await?;
        Ok(self.to_comment(comment, key))
    }

    async fn update_issue(
        &self,
        _scope: &RepoSlug,
        key: &str,
        update: &UpdateIssue,
    ) -> Result<IssueSummary, ForgeError> {
        if !update.is_empty() {
            let mut fields = serde_json::Map::new();
            if let Some(title) = &update.title {
                fields.insert("summary".to_owned(), json!(title));
            }
            if let Some(body) = &update.body {
                fields.insert(
                    "description".to_owned(),
                    if body.trim().is_empty() {
                        Value::Null
                    } else {
                        text_to_adf(body)
                    },
                );
            }
            if let Some(labels) = &update.labels {
                fields.insert("labels".to_owned(), json!(labels));
            }
            if let Some(assignees) = &update.assignees {
                // `null` is how Jira unassigns.
                fields.insert(
                    "assignee".to_owned(),
                    assignees
                        .first()
                        .map_or(Value::Null, |assignee| assignee_field(assignee)),
                );
            }
            let path = format!("/issue/{}", encode_segment(key));
            let request = self
                .http
                .request(reqwest::Method::PUT, &path)?
                .json(&json!({ "fields": fields }));
            self.http.empty("update_issue", request).await?;
        }
        if let Some(state) = update
            .state
            .as_deref()
            .map(str::trim)
            .filter(|state| !state.is_empty())
        {
            self.transition(key, state).await?;
        }
        let issue = self.issue(key).await?;
        Ok(self.to_summary(&issue))
    }
}

/// One Jira project, which is what an issue listing is scoped to.
#[derive(Debug, Clone, Deserialize)]
pub struct JiraProject {
    pub id: String,
    pub key: String,
    pub name: String,
}

/// The project an issue call is scoped to, taken from either part of a single-token slug.
///
/// Jira names a project by its key alone, so a caller passes it as `RepoSlug.name` (or `owner`
/// when it is the only part set).
fn project_key(scope: &RepoSlug) -> &str {
    if scope.name.trim().is_empty() {
        scope.owner.trim()
    } else {
        scope.name.trim()
    }
}

fn assignee_field(assignee: &str) -> Value {
    json!({ "accountId": assignee })
}

/// Builds the JQL a listing asks for, newest first.
fn build_jql(project: &str, query: &ListIssuesQuery) -> String {
    let mut clauses = vec![format!("project = \"{}\"", escape_jql(project))];
    match query.state {
        IssueListState::Open => clauses.push("statusCategory != Done".to_owned()),
        IssueListState::Closed => clauses.push("statusCategory = Done".to_owned()),
        IssueListState::All => {}
    }
    if let Some(search) = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty())
    {
        let escaped = escape_jql(search);
        clauses.push(format!(
            "(summary ~ \"{escaped}\" OR description ~ \"{escaped}\")"
        ));
    }
    if !query.labels.is_empty() {
        let labels = query
            .labels
            .iter()
            .map(|label| format!("\"{}\"", escape_jql(label)))
            .collect::<Vec<_>>()
            .join(", ");
        clauses.push(format!("labels IN ({labels})"));
    }
    if let Some(assignee) = query
        .assignee
        .as_deref()
        .map(str::trim)
        .filter(|assignee| !assignee.is_empty())
    {
        clauses.push(format!("assignee = \"{}\"", escape_jql(assignee)));
    }
    format!("{} ORDER BY updated DESC", clauses.join(" AND "))
}

fn escape_jql(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn to_actor(user: &JiraUser) -> Actor {
    let login = user
        .account_id
        .as_deref()
        .filter(|account| !account.is_empty())
        .or_else(|| user.name.as_deref().filter(|name| !name.is_empty()))
        .or_else(|| user.display_name.as_deref().filter(|name| !name.is_empty()))
        .unwrap_or_default()
        .to_owned();
    Actor {
        login,
        display_name: user
            .display_name
            .clone()
            .or_else(|| user.email_address.clone()),
        avatar_url: user
            .avatar_urls
            .get("48x48")
            .or_else(|| user.avatar_urls.get("32x32"))
            .cloned(),
    }
}

/// Whether a comment is hidden from the customer, as a service-desk internal note is.
fn is_internal(comment: &JiraComment) -> bool {
    if comment.visibility.is_some() {
        return true;
    }
    let internal_flag = |value: &Value| {
        value
            .get("internal")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    match comment.properties.as_ref() {
        Some(Value::Array(entries)) => entries.iter().any(|entry| {
            entry.get("key").and_then(Value::as_str) == Some(INTERNAL_COMMENT_PROPERTY)
                && entry.get("value").is_some_and(internal_flag)
        }),
        Some(Value::Object(map)) => map
            .get(INTERNAL_COMMENT_PROPERTY)
            .is_some_and(internal_flag),
        _ => false,
    }
}

/// Flattens Jira's document format into plain text, passing a v2 string body through.
fn adf_to_text(value: &Value) -> String {
    let mut text = String::new();
    collect_adf(value, &mut text);
    text.trim_end().to_owned()
}

fn collect_adf(value: &Value, text: &mut String) {
    match value {
        Value::String(literal) => text.push_str(literal),
        Value::Array(items) => {
            for item in items {
                collect_adf(item, text);
            }
        }
        Value::Object(node) => {
            let kind = node.get("type").and_then(Value::as_str).unwrap_or_default();
            match kind {
                "text" => {
                    if let Some(literal) = node.get("text").and_then(Value::as_str) {
                        text.push_str(literal);
                    }
                }
                "hardBreak" => text.push('\n'),
                "listItem" => {
                    text.push_str("- ");
                    collect_children(node, text);
                }
                "paragraph" | "heading" | "codeBlock" | "blockquote" | "panel" | "tableRow" => {
                    collect_children(node, text);
                    text.push('\n');
                }
                _ => collect_children(node, text),
            }
        }
        _ => {}
    }
}

fn collect_children(node: &serde_json::Map<String, Value>, text: &mut String) {
    if let Some(children) = node.get("content") {
        collect_adf(children, text);
    }
}

/// Turns plain text into the document format Jira's v3 API accepts.
fn text_to_adf(text: &str) -> Value {
    let paragraphs = text
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                json!({ "type": "paragraph", "content": [] })
            } else {
                json!({ "type": "paragraph", "content": [{ "type": "text", "text": line }] })
            }
        })
        .collect::<Vec<_>>();
    json!({ "type": "doc", "version": 1, "content": paragraphs })
}

#[derive(Debug, Deserialize)]
struct JiraSearchPage {
    #[serde(default)]
    issues: Vec<JiraIssue>,
}

#[derive(Debug, Deserialize)]
struct JiraIssue {
    #[serde(default)]
    key: String,
    #[serde(default)]
    fields: JiraFields,
}

#[derive(Debug, Default, Deserialize)]
struct JiraFields {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    status: Option<JiraStatus>,
    #[serde(default)]
    assignee: Option<JiraUser>,
    #[serde(default)]
    reporter: Option<JiraUser>,
    #[serde(default)]
    creator: Option<JiraUser>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    created: Option<String>,
    #[serde(default)]
    updated: Option<String>,
    #[serde(default)]
    resolutiondate: Option<String>,
    #[serde(default)]
    comment: Option<JiraCommentPage>,
    #[serde(default)]
    description: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct JiraStatus {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "statusCategory")]
    status_category: Option<JiraStatusCategory>,
}

#[derive(Debug, Deserialize)]
struct JiraStatusCategory {
    #[serde(default)]
    key: String,
}

#[derive(Debug, Deserialize)]
struct JiraUser {
    #[serde(default, rename = "accountId")]
    account_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, rename = "displayName")]
    display_name: Option<String>,
    #[serde(default, rename = "emailAddress")]
    email_address: Option<String>,
    #[serde(default, rename = "avatarUrls")]
    avatar_urls: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct JiraCommentPage {
    #[serde(default)]
    comments: Vec<JiraComment>,
    #[serde(default)]
    total: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct JiraComment {
    #[serde(default)]
    id: String,
    #[serde(default)]
    author: Option<JiraUser>,
    #[serde(default)]
    body: Option<Value>,
    #[serde(default)]
    created: Option<String>,
    #[serde(default)]
    visibility: Option<Value>,
    #[serde(default)]
    properties: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct JiraTransitionPage {
    #[serde(default)]
    transitions: Vec<JiraTransition>,
}

#[derive(Debug, Deserialize)]
struct JiraTransition {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    to: Option<JiraStatus>,
}

#[derive(Debug, Deserialize)]
struct JiraCreatedIssue {
    #[serde(default)]
    key: String,
}
