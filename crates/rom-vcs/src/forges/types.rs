//! Provider-neutral pull request and issue models shared by every adapter.

use crate::error::ForgeError;

/// The `owner/name` a repository is addressed by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoSlug {
    pub owner: String,
    pub name: String,
}

impl RepoSlug {
    /// Parses `owner/name`, `group/sub/name`, or a clone URL into its parts.
    pub fn parse(value: &str) -> Result<Self, ForgeError> {
        let trimmed = value.trim().trim_end_matches('/');
        let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
        let path = match trimmed.split_once("://") {
            Some((_, rest)) => rest,
            None => trimmed,
        };
        let path = path.rsplit_once('@').map_or(path, |(_, rest)| rest);
        let segments: Vec<&str> = path
            .split(['/', '\\'])
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.len() < 2 {
            return Err(ForgeError::InvalidRepository {
                value: value.to_owned(),
                reason: "it must name an owner and a repository",
            });
        }
        let name = segments[segments.len() - 1];
        // Drop a host segment when a URL was given; a plain slug never has one.
        let mut owner_segments = segments[..segments.len() - 1].to_vec();
        if trimmed.contains("://") && owner_segments.len() > 1 {
            owner_segments.remove(0);
        }
        if trimmed.starts_with("git@") && owner_segments.len() > 1 {
            owner_segments.remove(0);
        }
        if owner_segments.is_empty() {
            return Err(ForgeError::InvalidRepository {
                value: value.to_owned(),
                reason: "it names no owner",
            });
        }
        Ok(Self {
            owner: owner_segments.join("/"),
            name: name.to_owned(),
        })
    }

    /// `owner/name`.
    pub fn name_with_owner(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

impl std::fmt::Display for RepoSlug {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.name_with_owner())
    }
}

/// Whether a pull request is still open, was closed, or was merged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PullRequestState {
    #[default]
    Open,
    Closed,
    Merged,
}

impl PullRequestState {
    /// The lowercase name the wire contracts use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
        }
    }
}

/// Which pull requests a listing asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PullRequestListState {
    #[default]
    Open,
    Closed,
    All,
}

impl PullRequestListState {
    /// The lowercase name the wire contracts use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }
}

/// Who wrote a comment or opened a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Actor {
    pub login: String,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
}

/// A label a host applies to a pull request or issue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    pub color: Option<String>,
}

/// One pull request, in the shape every provider is reduced to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestSummary {
    pub provider: &'static str,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PullRequestState,
    pub is_draft: bool,
    pub head_branch: String,
    pub base_branch: String,
    pub head_sha: Option<String>,
    pub author: Option<Actor>,
    pub labels: Vec<Label>,
    pub additions: u32,
    pub deletions: u32,
    pub changed_files: u32,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
}

/// Which kind of conversation entry a comment is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CommentKind {
    #[default]
    IssueComment,
    ReviewComment,
    Review,
}

/// One comment on a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestComment {
    pub id: String,
    pub kind: CommentKind,
    pub author: Option<Actor>,
    pub body: String,
    pub created_at: Option<String>,
    pub url: Option<String>,
}

/// How a review judges the pull request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReviewVerdict {
    #[default]
    Comment,
    Approve,
    RequestChanges,
}

/// A review to submit.
#[derive(Debug, Clone, Default)]
pub struct SubmitReview {
    pub body: String,
    pub verdict: ReviewVerdict,
    pub commit_id: Option<String>,
}

/// Which pull requests to list.
#[derive(Debug, Clone, Default)]
pub struct ListPullRequestsQuery {
    pub state: PullRequestListState,
    pub limit: u32,
    pub author: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
}

/// A pull request to open.
#[derive(Debug, Clone, Default)]
pub struct CreatePullRequest {
    pub title: String,
    pub body: String,
    pub head_branch: String,
    pub base_branch: String,
    pub draft: bool,
}

/// Whether an issue is open or closed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IssueStateCategory {
    #[default]
    Open,
    Closed,
}

impl IssueStateCategory {
    /// The lowercase name the wire contracts use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
        }
    }
}

/// An issue's tracker-specific state plus which side of open/closed it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueState {
    pub name: String,
    pub category: IssueStateCategory,
}

/// One issue, without its comments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueSummary {
    pub tracker: &'static str,
    pub key: String,
    /// How the tracker writes the key for people: `#12` or `ENG-12`.
    pub display_key: String,
    pub title: String,
    pub url: String,
    pub state: IssueState,
    pub author: Option<Actor>,
    pub labels: Vec<Label>,
    pub assignees: Vec<Actor>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    pub comment_count: u32,
}

/// One comment on an issue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueComment {
    pub id: String,
    pub author: Option<Actor>,
    pub body: String,
    pub created_at: Option<String>,
    pub url: Option<String>,
    /// Hidden from the customer, as a Jira Service Management internal note is.
    pub internal: bool,
}

/// An issue with its body and comments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueDetail {
    pub summary: IssueSummary,
    pub body: String,
    pub comments: Vec<IssueComment>,
}

/// Which issues to list.
#[derive(Debug, Clone, Default)]
pub struct ListIssuesQuery {
    pub state: IssueListState,
    pub limit: u32,
    pub search: Option<String>,
    pub labels: Vec<String>,
    pub assignee: Option<String>,
}

/// Whether a listing asks for open, closed, or both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IssueListState {
    #[default]
    Open,
    Closed,
    All,
}

impl IssueListState {
    /// The lowercase name the wire contracts use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }
}

/// An issue to file.
#[derive(Debug, Clone, Default)]
pub struct CreateIssue {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
}

/// The fields an update rewrites; `None` leaves a field alone.
#[derive(Debug, Clone, Default)]
pub struct UpdateIssue {
    pub title: Option<String>,
    pub body: Option<String>,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<String>>,
    pub state: Option<String>,
}

impl UpdateIssue {
    /// Whether this update asks for nothing.
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.body.is_none()
            && self.labels.is_none()
            && self.assignees.is_none()
            && self.state.is_none()
    }
}

/// What filing an issue produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueCreation {
    pub key: String,
    pub display_key: String,
    pub url: String,
}

/// Normalizes a host timestamp to RFC 3339 UTC, keeping unparsable text as-is.
pub fn normalize_timestamp(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(value) {
        return Some(
            parsed
                .with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        );
    }
    for format in [
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%d %H:%M:%S%.f%z",
    ] {
        if let Ok(parsed) = chrono::DateTime::parse_from_str(value, format) {
            return Some(
                parsed
                    .with_timezone(&chrono::Utc)
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            );
        }
    }
    Some(value.to_owned())
}

/// Percent-encodes one path segment, as GitLab and Bitbucket project ids require.
pub fn encode_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(byte));
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}
