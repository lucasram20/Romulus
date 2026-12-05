//! Bitbucket Cloud: REST 2.0 with app-password Basic auth.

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

/// A Bitbucket Cloud host.
#[derive(Debug, Clone)]
pub struct BitbucketClient {
    http: HttpClient,
}

impl BitbucketClient {
    /// The provider name reported by this adapter.
    pub const PROVIDER: &'static str = "bitbucket";
    /// The public Bitbucket Cloud API.
    pub const DEFAULT_BASE_URL: &'static str = "https://api.bitbucket.org/2.0";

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

    fn repository_path(repository: &RepoSlug, suffix: &str) -> String {
        format!(
            "/repositories/{}/{}{suffix}",
            encode_segment(&repository.owner),
            encode_segment(&repository.name)
        )
    }
}

impl ForgeClient for BitbucketClient {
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
            PullRequestListState::Open => "OPEN",
            PullRequestListState::Closed => "CLOSED",
            PullRequestListState::All => "ALL",
        };
        let request = self
            .http
            .get(&Self::repository_path(repository, "/pullrequests"))?
            .query(&[("state", state), ("pagelen", &limit.to_string())]);
        let page: BitbucketPage<BitbucketPull> =
            self.http.json("list_pull_requests", request).await?;
        Ok(page
            .values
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
            &format!("/pullrequests/{number}"),
        ))?;
        let pull: BitbucketPull = self.http.json("get_pull_request", request).await?;
        Ok(to_summary(pull, Self::PROVIDER))
    }

    async fn create_pull_request(
        &self,
        repository: &RepoSlug,
        create: &CreatePullRequest,
    ) -> Result<PullRequestSummary, ForgeError> {
        #[derive(Serialize)]
        struct Branch<'a> {
            name: &'a str,
        }
        #[derive(Serialize)]
        struct Side<'a> {
            branch: Branch<'a>,
        }
        #[derive(Serialize)]
        struct Body<'a> {
            title: &'a str,
            description: &'a str,
            source: Side<'a>,
            destination: Side<'a>,
        }
        let request = self
            .http
            .post(&Self::repository_path(repository, "/pullrequests"))?
            .json(&Body {
                title: &create.title,
                description: &create.body,
                source: Side {
                    branch: Branch {
                        name: &create.head_branch,
                    },
                },
                destination: Side {
                    branch: Branch {
                        name: &create.base_branch,
                    },
                },
            });
        let pull: BitbucketPull = self.http.json("create_pull_request", request).await?;
        Ok(to_summary(pull, Self::PROVIDER))
    }

    async fn comment_pull_request(
        &self,
        repository: &RepoSlug,
        number: u64,
        body: &str,
    ) -> Result<PullRequestComment, ForgeError> {
        #[derive(Serialize)]
        struct Raw<'a> {
            raw: &'a str,
        }
        #[derive(Serialize)]
        struct Content<'a> {
            content: Raw<'a>,
        }
        let request = self
            .http
            .post(&Self::repository_path(
                repository,
                &format!("/pullrequests/{number}/comments"),
            ))?
            .json(&Content {
                content: Raw { raw: body },
            });
        let comment: BitbucketComment = self.http.json("comment_pull_request", request).await?;
        Ok(PullRequestComment {
            id: comment.id.to_string(),
            kind: CommentKind::IssueComment,
            author: comment.user.map(to_actor),
            body: comment.content.map(|value| value.raw).unwrap_or_default(),
            created_at: normalize_timestamp(comment.created_on.as_deref()),
            url: comment
                .links
                .and_then(|links| links.html)
                .map(|link| link.href),
        })
    }

    async fn submit_pull_request_review(
        &self,
        repository: &RepoSlug,
        number: u64,
        review: &SubmitReview,
    ) -> Result<(), ForgeError> {
        match review.verdict {
            ReviewVerdict::Approve => {
                let request = self.http.post(&Self::repository_path(
                    repository,
                    &format!("/pullrequests/{number}/approve"),
                ))?;
                self.http.empty("submit_pull_request_review", request).await
            }
            // Bitbucket Cloud has no request-changes verdict, so it lands as a comment.
            ReviewVerdict::RequestChanges | ReviewVerdict::Comment => {
                self.comment_pull_request(repository, number, &review.body)
                    .await?;
                Ok(())
            }
        }
    }
}

impl IssueTrackerClient for BitbucketClient {
    fn tracker(&self) -> &'static str {
        Self::PROVIDER
    }

    async fn list_issues(
        &self,
        scope: &RepoSlug,
        query: &ListIssuesQuery,
    ) -> Result<Vec<IssueSummary>, ForgeError> {
        let limit = query.limit.clamp(1, 50);
        let mut request = self
            .http
            .get(&Self::repository_path(scope, "/issues"))?
            .query(&[("pagelen", &limit.to_string())]);
        let state_filter = match query.state {
            IssueListState::Open => Some("open"),
            IssueListState::Closed => Some("closed"),
            IssueListState::All => None,
        };
        if let Some(state) = state_filter {
            request = request.query(&[("q", format!("state=\"{state}\""))]);
        }
        let page: BitbucketPage<BitbucketIssue> = self.http.json("list_issues", request).await?;
        Ok(page
            .values
            .into_iter()
            .map(|issue| to_issue_summary(issue, Self::PROVIDER))
            .collect())
    }

    async fn get_issue(&self, scope: &RepoSlug, key: &str) -> Result<IssueDetail, ForgeError> {
        let request = self
            .http
            .get(&Self::repository_path(scope, &format!("/issues/{key}")))?;
        let issue: BitbucketIssue = self.http.json("get_issue", request).await?;
        let comments_request = self
            .http
            .get(&Self::repository_path(
                scope,
                &format!("/issues/{key}/comments"),
            ))?
            .query(&[("pagelen", "100")]);
        let page: BitbucketPage<BitbucketComment> = self
            .http
            .json("get_issue_comments", comments_request)
            .await?;
        let summary = to_issue_summary(issue.clone(), Self::PROVIDER);
        Ok(IssueDetail {
            summary,
            body: issue
                .content
                .as_ref()
                .map(|content| content.raw.clone())
                .unwrap_or_default(),
            comments: page
                .values
                .into_iter()
                .map(|comment| IssueComment {
                    id: comment.id.to_string(),
                    author: comment.user.map(to_actor),
                    body: comment.content.map(|value| value.raw).unwrap_or_default(),
                    created_at: normalize_timestamp(comment.created_on.as_deref()),
                    url: comment
                        .links
                        .and_then(|links| links.html)
                        .map(|link| link.href),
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
        struct Raw<'a> {
            raw: &'a str,
        }
        #[derive(Serialize)]
        struct Body<'a> {
            title: &'a str,
            content: Raw<'a>,
            kind: &'a str,
        }
        let request = self
            .http
            .post(&Self::repository_path(scope, "/issues"))?
            .json(&Body {
                title: &create.title,
                content: Raw { raw: &create.body },
                kind: "task",
            });
        let issue: BitbucketIssue = self.http.json("create_issue", request).await?;
        Ok(IssueCreation {
            display_key: format!("#{}", issue.id),
            key: issue.id.to_string(),
            url: issue
                .links
                .and_then(|links| links.html)
                .map(|link| link.href)
                .unwrap_or_default(),
        })
    }

    async fn comment_issue(
        &self,
        scope: &RepoSlug,
        key: &str,
        body: &str,
    ) -> Result<IssueComment, ForgeError> {
        #[derive(Serialize)]
        struct Raw<'a> {
            raw: &'a str,
        }
        #[derive(Serialize)]
        struct Content<'a> {
            content: Raw<'a>,
        }
        let request = self
            .http
            .post(&Self::repository_path(
                scope,
                &format!("/issues/{key}/comments"),
            ))?
            .json(&Content {
                content: Raw { raw: body },
            });
        let comment: BitbucketComment = self.http.json("comment_issue", request).await?;
        Ok(IssueComment {
            id: comment.id.to_string(),
            author: comment.user.map(to_actor),
            body: comment.content.map(|value| value.raw).unwrap_or_default(),
            created_at: normalize_timestamp(comment.created_on.as_deref()),
            url: comment
                .links
                .and_then(|links| links.html)
                .map(|link| link.href),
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
            body.insert("content".to_owned(), serde_json::json!({ "raw": text }));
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
                reqwest::Method::PUT,
                &Self::repository_path(scope, &format!("/issues/{key}")),
            )?
            .json(&serde_json::Value::Object(body));
        let issue: BitbucketIssue = self.http.json("update_issue", request).await?;
        Ok(to_issue_summary(issue, Self::PROVIDER))
    }
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketPage<T> {
    #[serde(default = "Vec::new")]
    values: Vec<T>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketLink {
    href: String,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketLinks {
    #[serde(default)]
    html: Option<BitbucketLink>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketUser {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    nickname: Option<String>,
    #[serde(default)]
    links: Option<BitbucketLinks>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketRaw {
    raw: String,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketBranch {
    name: String,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketCommitRef {
    hash: String,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketSource {
    branch: BitbucketBranch,
    #[serde(default)]
    commit: Option<BitbucketCommitRef>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketDestination {
    branch: BitbucketBranch,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketPull {
    id: u64,
    title: String,
    state: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    created_on: Option<String>,
    #[serde(default)]
    updated_on: Option<String>,
    #[serde(default)]
    merged_on: Option<String>,
    #[serde(default)]
    closed_on: Option<String>,
    #[serde(default)]
    author: Option<BitbucketUser>,
    source: BitbucketSource,
    destination: BitbucketDestination,
    #[serde(default)]
    links: Option<BitbucketLinks>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketComment {
    id: u64,
    #[serde(default)]
    content: Option<BitbucketRaw>,
    #[serde(default)]
    user: Option<BitbucketUser>,
    #[serde(default)]
    created_on: Option<String>,
    #[serde(default)]
    links: Option<BitbucketLinks>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitbucketIssue {
    id: u64,
    title: String,
    state: String,
    #[serde(default)]
    content: Option<BitbucketRaw>,
    #[serde(default)]
    reporter: Option<BitbucketUser>,
    #[serde(default)]
    assignee: Option<BitbucketUser>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    created_on: Option<String>,
    #[serde(default)]
    updated_on: Option<String>,
    #[serde(default)]
    links: Option<BitbucketLinks>,
}

fn to_actor(user: BitbucketUser) -> Actor {
    Actor {
        login: user
            .nickname
            .clone()
            .or_else(|| user.display_name.clone())
            .unwrap_or_default(),
        display_name: user.display_name,
        avatar_url: user
            .links
            .and_then(|links| links.html)
            .map(|link| link.href),
    }
}

fn to_summary(pull: BitbucketPull, provider: &'static str) -> PullRequestSummary {
    let state = if pull.merged_on.is_some() || pull.state.eq_ignore_ascii_case("merged") {
        PullRequestState::Merged
    } else if pull.state.eq_ignore_ascii_case("open") {
        PullRequestState::Open
    } else {
        PullRequestState::Closed
    };
    PullRequestSummary {
        provider,
        number: pull.id,
        title: pull.title,
        url: pull
            .links
            .and_then(|links| links.html)
            .map(|link| link.href)
            .unwrap_or_default(),
        state,
        is_draft: pull.draft,
        head_branch: pull.source.branch.name,
        base_branch: pull.destination.branch.name,
        head_sha: pull.source.commit.map(|commit| commit.hash),
        author: pull.author.map(to_actor),
        labels: Vec::new(),
        additions: 0,
        deletions: 0,
        changed_files: 0,
        created_at: normalize_timestamp(pull.created_on.as_deref()),
        updated_at: normalize_timestamp(pull.updated_on.as_deref()),
        merged_at: normalize_timestamp(pull.merged_on.as_deref()),
        closed_at: normalize_timestamp(pull.closed_on.as_deref()),
    }
}

fn to_issue_summary(issue: BitbucketIssue, tracker: &'static str) -> IssueSummary {
    let category = if issue.state.eq_ignore_ascii_case("closed")
        || issue.state.eq_ignore_ascii_case("resolved")
    {
        IssueStateCategory::Closed
    } else {
        IssueStateCategory::Open
    };
    let labels: Vec<Label> = issue
        .kind
        .iter()
        .map(|kind| Label {
            name: kind.clone(),
            color: None,
        })
        .collect();
    IssueSummary {
        tracker,
        key: issue.id.to_string(),
        display_key: format!("#{}", issue.id),
        title: issue.title,
        url: issue
            .links
            .and_then(|links| links.html)
            .map(|link| link.href)
            .unwrap_or_default(),
        state: IssueState {
            name: issue.state,
            category,
        },
        author: issue.reporter.map(to_actor),
        labels,
        assignees: issue.assignee.map(to_actor).into_iter().collect(),
        created_at: normalize_timestamp(issue.created_on.as_deref()),
        updated_at: normalize_timestamp(issue.updated_on.as_deref()),
        closed_at: None,
        comment_count: 0,
    }
}
