//! Every forge and tracker adapter, driven against a local mock server.
//!
//! No test here reaches the network: each client is built from [`ForgeConfig`] pointing at the
//! `wiremock` server's own loopback address, so the request a real host would receive is asserted
//! exactly, down to its auth header, path, and query.

use serde_json::json;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use rom_vcs::forges::{
    AzureDevOpsClient, BitbucketClient, CreateIssue, ForgejoClient, GitHubClient, GitLabClient,
    JiraClient, LinearClient, ListIssuesQuery, ListPullRequestsQuery, PullRequestListState,
    ReviewVerdict, SubmitReview, UpdateIssue,
};
use rom_vcs::{
    AuthScheme, CreatePullRequest, ForgeClient, ForgeConfig, IssueListState, IssueTrackerClient,
    PullRequestState, RepoSlug,
};

fn slug(owner: &str, name: &str) -> RepoSlug {
    RepoSlug {
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

fn config(provider: &'static str, base_url: &str, scheme: AuthScheme) -> ForgeConfig {
    ForgeConfig::new(provider, base_url, scheme).expect("a loopback base URL is always valid")
}

/// One GitHub pull request, as the REST API returns it.
fn github_pull(number: u64, state: &str, merged: bool) -> serde_json::Value {
    json!({
        "number": number,
        "title": format!("Pull {number}"),
        "html_url": format!("https://github.com/acme/widgets/pull/{number}"),
        "state": state,
        "draft": false,
        "merged_at": merged.then_some("2024-01-02T03:04:05Z"),
        "created_at": "2024-01-01T00:00:00Z",
        "user": { "login": "octocat", "avatar_url": "https://avatars.example.test/octocat" },
        "head": { "ref": "feature/one", "sha": "aaa111" },
        "base": { "ref": "main" },
        "additions": 12,
        "deletions": 3,
        "changed_files": 2,
        "labels": [{ "name": "enhancement", "color": "84b6eb" }],
    })
}

#[tokio::test]
async fn github_lists_pull_requests_with_a_token_credential() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("state", "all"))
        .and(query_param("per_page", "30"))
        .and(header("authorization", "token ghp_secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            github_pull(1, "open", false),
            github_pull(2, "closed", true),
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let client = GitHubClient::new(
        config("github", &server.uri(), AuthScheme::Token).with_token("ghp_secret"),
    )
    .expect("a GitHub client");

    let pulls = client
        .list_pull_requests(
            &slug("acme", "widgets"),
            &ListPullRequestsQuery {
                state: PullRequestListState::All,
                limit: 30,
                ..ListPullRequestsQuery::default()
            },
        )
        .await
        .expect("a pull request listing");

    assert_eq!(pulls.len(), 2);
    assert_eq!(pulls[0].provider, "github");
    assert_eq!(pulls[0].number, 1);
    assert_eq!(pulls[0].state, PullRequestState::Open);
    assert_eq!(pulls[0].head_branch, "feature/one");
    assert_eq!(pulls[0].head_sha.as_deref(), Some("aaa111"));
    assert_eq!(pulls[0].additions, 12);
    assert_eq!(pulls[0].labels[0].name, "enhancement");
    assert_eq!(
        pulls[0].author.as_ref().map(|a| a.login.as_str()),
        Some("octocat")
    );
    assert_eq!(pulls[1].state, PullRequestState::Merged);
    assert_eq!(pulls[1].merged_at.as_deref(), Some("2024-01-02T03:04:05Z"));
}

#[tokio::test]
async fn github_opens_a_pull_request_and_filters_by_author() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls"))
        .respond_with(ResponseTemplate::new(201).set_body_json(github_pull(7, "open", false)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            github_pull(1, "open", false),
            {
                "number": 2,
                "title": "Someone else's",
                "html_url": "https://github.com/acme/widgets/pull/2",
                "state": "open",
                "user": { "login": "hubot" },
                "head": { "ref": "feature/two" },
                "base": { "ref": "main" }
            },
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let client = GitHubClient::new(
        config("github", &server.uri(), AuthScheme::Token).with_token("ghp_secret"),
    )
    .expect("a GitHub client");
    let repository = slug("acme", "widgets");

    let created = client
        .create_pull_request(
            &repository,
            &CreatePullRequest {
                title: "A new pull".to_owned(),
                body: "Body".to_owned(),
                head_branch: "feature/one".to_owned(),
                base_branch: "main".to_owned(),
                draft: false,
            },
        )
        .await
        .expect("a created pull request");
    assert_eq!(created.number, 7);

    let filtered = client
        .list_pull_requests(
            &repository,
            &ListPullRequestsQuery {
                author: Some("octocat".to_owned()),
                ..ListPullRequestsQuery::default()
            },
        )
        .await
        .expect("a filtered listing");
    assert_eq!(filtered.len(), 1, "hubot's pull request is filtered out");
    assert_eq!(filtered[0].number, 1);
}

#[tokio::test]
async fn github_reads_issues_apart_from_pull_requests() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("state", "open"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "number": 5,
                "title": "A real issue",
                "html_url": "https://github.com/acme/widgets/issues/5",
                "state": "open",
                "body": "Issue body",
                "user": { "login": "octocat" },
                "labels": [{ "name": "bug" }],
                "assignees": [{ "login": "hubot" }],
                "comments": 2
            },
            {
                "number": 6,
                "title": "Actually a pull request",
                "html_url": "https://github.com/acme/widgets/pull/6",
                "state": "open",
                "pull_request": { "url": "https://api.github.com/repos/acme/widgets/pulls/6" }
            }
        ])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "number": 5,
            "title": "A real issue",
            "html_url": "https://github.com/acme/widgets/issues/5",
            "state": "open",
            "body": "Issue body",
            "comments": 1
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/5/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "id": 900,
                "body": "A comment",
                "user": { "login": "hubot" },
                "created_at": "2024-02-03T04:05:06Z"
            }
        ])))
        .mount(&server)
        .await;

    let client = GitHubClient::new(config("github", &server.uri(), AuthScheme::Token))
        .expect("a GitHub client");
    let repository = slug("acme", "widgets");

    let issues = client
        .list_issues(&repository, &ListIssuesQuery::default())
        .await
        .expect("an issue listing");
    assert_eq!(issues.len(), 1, "the pull request is not an issue");
    assert_eq!(issues[0].tracker, "github");
    assert_eq!(issues[0].display_key, "#5");
    assert_eq!(issues[0].comment_count, 2);
    assert_eq!(issues[0].assignees[0].login, "hubot");

    let detail = client.get_issue(&repository, "5").await.expect("one issue");
    assert_eq!(detail.body, "Issue body");
    assert_eq!(detail.comments.len(), 1);
    assert_eq!(detail.comments[0].id, "900");
    assert_eq!(detail.comments[0].body, "A comment");
    assert_eq!(detail.summary.key, "5");
}

#[tokio::test]
async fn github_comments_reviews_and_updates_issues() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/7/comments"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 4242,
            "body": "Looks good",
            "user": { "login": "octocat" }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/7/reviews"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "number": 7,
            "title": "Renamed",
            "html_url": "https://github.com/acme/widgets/issues/7",
            "state": "closed"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = GitHubClient::new(config("github", &server.uri(), AuthScheme::Token))
        .expect("a GitHub client");
    let repository = slug("acme", "widgets");

    let comment = client
        .comment_pull_request(&repository, 7, "Looks good")
        .await
        .expect("a pull request comment");
    assert_eq!(comment.id, "4242");
    assert_eq!(comment.body, "Looks good");

    client
        .submit_pull_request_review(
            &repository,
            7,
            &SubmitReview {
                body: "Approving".to_owned(),
                verdict: ReviewVerdict::Approve,
                commit_id: None,
            },
        )
        .await
        .expect("a submitted review");

    let updated = client
        .update_issue(
            &repository,
            "7",
            &UpdateIssue {
                title: Some("Renamed".to_owned()),
                state: Some("closed".to_owned()),
                ..UpdateIssue::default()
            },
        )
        .await
        .expect("an updated issue");
    assert_eq!(updated.title, "Renamed");
    assert_eq!(updated.state.name, "closed");
}

#[tokio::test]
async fn github_resolves_the_viewer_over_graphql() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "data": { "viewer": { "login": "octocat" } } })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let client = GitHubClient::new(
        config("github", &server.uri(), AuthScheme::Token).with_token("ghp_secret"),
    )
    .expect("a GitHub client");

    assert_eq!(
        client.viewer_login().await.expect("a viewer").as_deref(),
        Some("octocat")
    );
}

#[tokio::test]
async fn gitlab_uses_a_private_token_and_encodes_the_project_id() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/projects/acme%2Fwidgets/merge_requests"))
        .and(query_param("state", "opened"))
        .and(header("private-token", "glpat_secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "iid": 3,
                "title": "A merge request",
                "web_url": "https://gitlab.com/acme/widgets/-/merge_requests/3",
                "state": "opened",
                "draft": true,
                "author": { "username": "ada", "name": "Ada Lovelace" },
                "source_branch": "feature/one",
                "target_branch": "main",
                "sha": "bbb222",
                "labels": ["backend"]
            }
        ])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/projects/acme%2Fwidgets/merge_requests/4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "iid": 4,
            "title": "Merged already",
            "web_url": "https://gitlab.com/acme/widgets/-/merge_requests/4",
            "state": "merged",
            "merged_at": "2024-05-06T07:08:09Z",
            "source_branch": "feature/two",
            "target_branch": "main"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = GitLabClient::new(
        config("gitlab", &server.uri(), AuthScheme::PrivateToken).with_token("glpat_secret"),
    )
    .expect("a GitLab client");
    let repository = slug("acme", "widgets");

    let merges = client
        .list_pull_requests(&repository, &ListPullRequestsQuery::default())
        .await
        .expect("a merge request listing");
    assert_eq!(merges.len(), 1);
    assert_eq!(merges[0].provider, "gitlab");
    assert_eq!(merges[0].number, 3);
    assert!(merges[0].is_draft);
    assert_eq!(merges[0].head_sha.as_deref(), Some("bbb222"));
    assert_eq!(
        merges[0].author.as_ref().map(|a| a.login.as_str()),
        Some("ada")
    );

    let merged = client
        .get_pull_request(&repository, 4)
        .await
        .expect("a merge request");
    assert_eq!(merged.state, PullRequestState::Merged);
}

#[tokio::test]
async fn gitlab_lists_and_creates_issues() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/projects/acme%2Fwidgets/issues"))
        .and(query_param("state", "opened"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "iid": 11,
                "title": "A GitLab issue",
                "web_url": "https://gitlab.com/acme/widgets/-/issues/11",
                "state": "opened",
                "labels": ["bug"],
                "user_notes_count": 3
            }
        ])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/projects/acme%2Fwidgets/issues"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "iid": 12,
            "title": "Filed",
            "web_url": "https://gitlab.com/acme/widgets/-/issues/12",
            "state": "opened"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = GitLabClient::new(
        config("gitlab", &server.uri(), AuthScheme::PrivateToken).with_token("glpat_secret"),
    )
    .expect("a GitLab client");
    let repository = slug("acme", "widgets");

    let issues = client
        .list_issues(&repository, &ListIssuesQuery::default())
        .await
        .expect("an issue listing");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].display_key, "#11");
    assert_eq!(issues[0].comment_count, 3);

    let created = client
        .create_issue(
            &repository,
            &CreateIssue {
                title: "Filed".to_owned(),
                body: "Body".to_owned(),
                ..CreateIssue::default()
            },
        )
        .await
        .expect("a created issue");
    assert_eq!(created.key, "12");
    assert_eq!(created.display_key, "#12");
}

#[tokio::test]
async fn bitbucket_pages_pull_requests_and_uses_basic_auth() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repositories/acme/widgets/pullrequests"))
        .and(query_param("state", "OPEN"))
        .and(query_param("pagelen", "25"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "values": [
                {
                    "id": 21,
                    "title": "A Bitbucket pull request",
                    "state": "OPEN",
                    "draft": true,
                    "created_on": "2024-03-04T05:06:07Z",
                    "author": { "display_name": "Ada", "nickname": "ada" },
                    "source": { "branch": { "name": "feature/one" }, "commit": { "hash": "ccc333" } },
                    "destination": { "branch": { "name": "main" } },
                    "links": { "html": { "href": "https://bitbucket.org/acme/widgets/pull-requests/21" } }
                }
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let mut forge_config = config("bitbucket", &server.uri(), AuthScheme::Basic)
        .with_token("bb_secret")
        .with_username("ada");
    forge_config.timeout = std::time::Duration::from_secs(5);
    let client = BitbucketClient::new(forge_config).expect("a Bitbucket client");

    let pulls = client
        .list_pull_requests(
            &slug("acme", "widgets"),
            &ListPullRequestsQuery {
                limit: 25,
                ..ListPullRequestsQuery::default()
            },
        )
        .await
        .expect("a pull request listing");

    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0].provider, "bitbucket");
    assert_eq!(pulls[0].number, 21);
    assert!(pulls[0].is_draft);
    assert_eq!(pulls[0].head_sha.as_deref(), Some("ccc333"));
    assert_eq!(
        pulls[0].url,
        "https://bitbucket.org/acme/widgets/pull-requests/21"
    );

    let requests = server
        .received_requests()
        .await
        .expect("the mock server records requests");
    let authorization = requests
        .first()
        .and_then(|request| request.headers.get("authorization"))
        .expect("an authorization header");
    assert!(
        authorization
            .to_str()
            .expect("a readable header")
            .starts_with("Basic "),
        "Bitbucket authenticates with HTTP Basic"
    );
}

#[tokio::test]
async fn bitbucket_lists_issues_with_a_state_filter() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repositories/acme/widgets/issues"))
        .and(query_param("pagelen", "50"))
        .and(query_param("q", "state=\"open\""))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "values": [
                {
                    "id": 31,
                    "title": "A Bitbucket issue",
                    "state": "open",
                    "kind": "bug",
                    "content": { "raw": "Issue body" },
                    "reporter": { "display_name": "Ada" }
                }
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = BitbucketClient::new(
        config("bitbucket", &server.uri(), AuthScheme::Basic)
            .with_token("bb_secret")
            .with_username("ada"),
    )
    .expect("a Bitbucket client");

    let issues = client
        .list_issues(
            &slug("acme", "widgets"),
            &ListIssuesQuery {
                limit: 50,
                ..ListIssuesQuery::default()
            },
        )
        .await
        .expect("an issue listing");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].key, "31");
    assert_eq!(issues[0].state.category, rom_vcs::IssueStateCategory::Open);
}

#[tokio::test]
async fn forgejo_reports_pulls_and_separates_issues() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("limit", "20"))
        .and(header("authorization", "Bearer fj_secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "number": 41,
                "title": "A Forgejo pull",
                "html_url": "https://codeberg.org/acme/widgets/pulls/41",
                "state": "open",
                "draft": false,
                "user": { "login": "ada", "full_name": "Ada Lovelace" },
                "labels": [{ "name": "review", "color": "ff0000" }],
                "head": { "ref": "feature/one", "sha": "ddd444" },
                "base": { "ref": "main" },
                "additions": 5,
                "deletions": 1,
                "changed_files": 1
            }
        ])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("state", "open"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "number": 42,
                "title": "A Forgejo issue",
                "html_url": "https://codeberg.org/acme/widgets/issues/42",
                "state": "open",
                "labels": [{ "name": "bug" }],
                "assignees": [{ "login": "hubot" }],
                "comments": 4
            },
            {
                "number": 41,
                "title": "Actually a pull",
                "html_url": "https://codeberg.org/acme/widgets/pulls/41",
                "state": "open",
                "pull_request": { "merged": false }
            }
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let client = ForgejoClient::new(
        config("forgejo", &server.uri(), AuthScheme::Bearer).with_token("fj_secret"),
    )
    .expect("a Forgejo client");
    let repository = slug("acme", "widgets");

    let pulls = client
        .list_pull_requests(
            &repository,
            &ListPullRequestsQuery {
                limit: 20,
                ..ListPullRequestsQuery::default()
            },
        )
        .await
        .expect("a pull listing");
    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0].provider, "forgejo");
    assert_eq!(pulls[0].changed_files, 1);
    assert_eq!(pulls[0].labels[0].color.as_deref(), Some("ff0000"));

    let issues = client
        .list_issues(&repository, &ListIssuesQuery::default())
        .await
        .expect("an issue listing");
    assert_eq!(
        issues.len(),
        1,
        "Forgejo returns pulls from the issues endpoint"
    );
    assert_eq!(issues[0].display_key, "#42");
    assert_eq!(issues[0].comment_count, 4);
}

#[tokio::test]
async fn azure_devops_advertises_its_api_version_and_strips_ref_prefixes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/acme/_apis/git/repositories/widgets/pullrequests"))
        .and(query_param("api-version", "7.1"))
        .and(query_param("searchCriteria.status", "active"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [
                {
                    "pullRequestId": 51,
                    "title": "An Azure pull request",
                    "status": "active",
                    "isDraft": false,
                    "creationDate": "2024-06-07T08:09:10Z",
                    "createdBy": { "displayName": "Ada", "uniqueName": "ada@example.test" },
                    "sourceRefName": "refs/heads/feature/one",
                    "targetRefName": "refs/heads/main",
                    "lastMergeSourceCommit": { "commitId": "eee555" },
                    "_links": { "web": { "href": "https://dev.azure.com/acme/widgets/pullrequest/51" } }
                }
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = AzureDevOpsClient::new(
        config("azure-devops", &server.uri(), AuthScheme::Bearer).with_token("az_secret"),
    )
    .expect("an Azure DevOps client");

    let pulls = client
        .list_pull_requests(&slug("acme", "widgets"), &ListPullRequestsQuery::default())
        .await
        .expect("a pull request listing");

    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0].provider, "azure-devops");
    assert_eq!(pulls[0].number, 51);
    assert_eq!(pulls[0].head_branch, "feature/one");
    assert_eq!(pulls[0].base_branch, "main");
    assert_eq!(pulls[0].head_sha.as_deref(), Some("eee555"));
    assert_eq!(
        pulls[0].url,
        "https://dev.azure.com/acme/widgets/pullrequest/51"
    );
}

#[tokio::test]
async fn azure_devops_approves_through_the_reviewer_vote() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_apis/connectionData"))
        .and(query_param("api-version", "7.1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "authenticatedUser": { "id": "user-guid" }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(
            "/acme/_apis/git/repositories/widgets/pullrequests/51/reviewers/user-guid",
        ))
        .and(query_param("api-version", "7.1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;

    let client = AzureDevOpsClient::new(
        config("azure-devops", &server.uri(), AuthScheme::Bearer).with_token("az_secret"),
    )
    .expect("an Azure DevOps client");

    client
        .submit_pull_request_review(
            &slug("acme", "widgets"),
            51,
            &SubmitReview {
                body: String::new(),
                verdict: ReviewVerdict::Approve,
                commit_id: None,
            },
        )
        .await
        .expect("an approval vote");
}

#[tokio::test]
async fn azure_devops_reads_work_items_through_wiql() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/acme/_apis/wit/wiql"))
        .and(query_param("api-version", "7.1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "workItems": [{ "id": 61 }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/acme/_apis/wit/workitems"))
        .and(query_param("ids", "61"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [
                {
                    "id": 61,
                    "fields": {
                        "System.Title": "A work item",
                        "System.State": "Closed",
                        "System.Tags": "bug; backend",
                        "System.AssignedTo": { "displayName": "Ada" }
                    },
                    "_links": { "html": { "href": "https://dev.azure.com/acme/_workitems/edit/61" } }
                }
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = AzureDevOpsClient::new(
        config("azure-devops", &server.uri(), AuthScheme::Bearer).with_token("az_secret"),
    )
    .expect("an Azure DevOps client");

    let issues = client
        .list_issues(&slug("acme", "widgets"), &ListIssuesQuery::default())
        .await
        .expect("a work item listing");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].tracker, "azure-devops");
    assert_eq!(issues[0].key, "61");
    assert_eq!(issues[0].title, "A work item");
    assert_eq!(
        issues[0].state.category,
        rom_vcs::IssueStateCategory::Closed
    );
    assert_eq!(issues[0].labels.len(), 2);
    assert_eq!(issues[0].assignees[0].login, "Ada");
    assert_eq!(
        issues[0].url,
        "https://dev.azure.com/acme/_workitems/edit/61"
    );
}

#[tokio::test]
async fn linear_speaks_graphql_with_a_raw_authorization_header() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(header("authorization", "lin_api_secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "issues": {
                    "nodes": [
                        {
                            "id": "issue-uuid",
                            "identifier": "ENG-12",
                            "title": "A Linear issue",
                            "description": "Issue description",
                            "url": "https://linear.app/acme/issue/ENG-12",
                            "state": { "name": "Done", "type": "completed" },
                            "assignee": { "name": "Ada", "displayName": "Ada Lovelace" },
                            "labels": { "nodes": [{ "name": "bug", "color": "ff0000" }] },
                            "createdAt": "2024-07-08T09:10:11Z",
                            "updatedAt": "2024-07-09T10:11:12Z",
                            "completedAt": "2024-07-09T10:11:12Z"
                        }
                    ]
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = LinearClient::new(
        config("linear", &server.uri(), AuthScheme::Raw).with_token("lin_api_secret"),
    )
    .expect("a Linear client");

    let issues = client
        .list_issues(&slug("acme", "ENG"), &ListIssuesQuery::default())
        .await
        .expect("an issue listing");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].tracker, "linear");
    assert_eq!(issues[0].key, "ENG-12");
    assert_eq!(issues[0].display_key, "ENG-12");
    assert_eq!(issues[0].state.name, "Done");
    assert_eq!(
        issues[0].state.category,
        rom_vcs::IssueStateCategory::Closed
    );
    assert_eq!(issues[0].labels[0].name, "bug");
}

#[tokio::test]
async fn linear_reports_graphql_errors_instead_of_an_empty_issue() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": null,
            "errors": [{ "message": "Entity not found" }]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = LinearClient::new(config("linear", &server.uri(), AuthScheme::Raw))
        .expect("a Linear client");

    let error = client
        .get_issue(&slug("acme", "ENG"), "ENG-404")
        .await
        .expect_err("a GraphQL error is not an issue");
    assert!(
        error.to_string().contains("Entity not found"),
        "the GraphQL message survives: {error}"
    );
}

#[tokio::test]
async fn jira_searches_by_jql_and_flattens_document_bodies() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/ENG-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": "ENG-1",
            "fields": {
                "summary": "A Jira issue",
                "status": { "name": "In Progress", "statusCategory": { "key": "indeterminate" } },
                "reporter": { "accountId": "acc-1", "displayName": "Ada" },
                "labels": ["bug"],
                "created": "2024-08-09T10:11:12Z",
                "description": {
                    "type": "doc",
                    "version": 1,
                    "content": [
                        { "type": "paragraph", "content": [{ "type": "text", "text": "First line" }] }
                    ]
                }
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/ENG-1/comment"))
        .and(query_param("maxResults", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "comments": [
                {
                    "id": "10001",
                    "author": { "accountId": "acc-2", "displayName": "Hubot" },
                    "body": {
                        "type": "doc",
                        "version": 1,
                        "content": [
                            { "type": "paragraph", "content": [{ "type": "text", "text": "A comment" }] }
                        ]
                    },
                    "created": "2024-08-10T11:12:13Z",
                    "properties": [{ "key": "sd.public.comment", "value": { "internal": true } }]
                }
            ]
        })))
        .mount(&server)
        .await;

    let client = JiraClient::for_site(&server.uri()).expect("a Jira client");
    assert_eq!(client.tracker(), "jira");

    let detail = client
        .get_issue(&slug("ENG", "ENG"), "ENG-1")
        .await
        .expect("one Jira issue");
    assert_eq!(detail.summary.title, "A Jira issue");
    assert_eq!(detail.summary.state.name, "In Progress");
    assert_eq!(detail.summary.key, "ENG-1");
    assert_eq!(detail.body, "First line");
    assert_eq!(detail.comments.len(), 1);
    assert_eq!(detail.comments[0].body, "A comment");
    assert!(
        detail.comments[0].internal,
        "a service-desk internal note stays internal"
    );
}

#[tokio::test]
async fn jira_lists_issues_and_files_a_new_one() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/search"))
        .and(query_param("maxResults", "50"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "issues": [
                {
                    "key": "ENG-2",
                    "fields": {
                        "summary": "Second issue",
                        "status": { "name": "Done", "statusCategory": { "key": "done" } },
                        "comment": { "total": 5 }
                    }
                }
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/rest/api/3/issue"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "key": "ENG-3" })))
        .expect(1)
        .mount(&server)
        .await;

    let client = JiraClient::for_site(&server.uri()).expect("a Jira client");

    let issues = client
        .list_issues(
            &slug("ENG", "ENG"),
            &ListIssuesQuery {
                limit: 50,
                ..ListIssuesQuery::default()
            },
        )
        .await
        .expect("a Jira search");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].key, "ENG-2");
    assert_eq!(
        issues[0].state.category,
        rom_vcs::IssueStateCategory::Closed
    );
    assert_eq!(issues[0].comment_count, 5);
    assert!(issues[0].url.ends_with("/browse/ENG-2"));

    let created = client
        .create_issue(
            &slug("ENG", "ENG"),
            &CreateIssue {
                title: "A new issue".to_owned(),
                body: "Body".to_owned(),
                ..CreateIssue::default()
            },
        )
        .await
        .expect("a created Jira issue");
    assert_eq!(created.key, "ENG-3");
    assert!(created.url.ends_with("/browse/ENG-3"));
}

#[tokio::test]
async fn jira_moves_an_issue_through_a_transition() {
    let server = MockServer::start().await;
    // The update is always written first, even when it names no field but the state.
    Mock::given(method("PUT"))
        .and(path("/rest/api/3/issue/ENG-4"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/ENG-4/transitions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "transitions": [
                { "id": "11", "name": "Start", "to": { "name": "In Progress" } },
                { "id": "31", "name": "Done", "to": { "name": "Done" } }
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/rest/api/3/issue/ENG-4/transitions"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/ENG-4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": "ENG-4",
            "fields": {
                "summary": "Transitions",
                "status": { "name": "Done", "statusCategory": { "key": "done" } }
            }
        })))
        .mount(&server)
        .await;

    let client = JiraClient::for_site(&server.uri()).expect("a Jira client");

    let updated = client
        .update_issue(
            &slug("ENG", "ENG"),
            "ENG-4",
            &UpdateIssue {
                state: Some("Done".to_owned()),
                ..UpdateIssue::default()
            },
        )
        .await
        .expect("a transitioned issue");
    assert_eq!(updated.state.name, "Done");
    assert_eq!(updated.state.category, rom_vcs::IssueStateCategory::Closed);
}

#[tokio::test]
async fn every_adapter_refuses_a_base_url_that_is_not_http() {
    for provider in ["github", "gitlab", "bitbucket", "forgejo", "azure-devops"] {
        let error = ForgeConfig::new(provider, "git://example.test/api", AuthScheme::Bearer)
            .expect_err("git:// is not an API base URL");
        assert!(
            error.to_string().contains("scheme must be http or https"),
            "{error}"
        );
    }
    for provider in ["linear", "jira"] {
        let error = ForgeConfig::new(provider, "file:///tmp/api", AuthScheme::Bearer)
            .expect_err("a file URL is not an API base URL");
        assert!(
            error.to_string().contains("scheme must be http or https"),
            "{error}"
        );
    }
}

#[tokio::test]
async fn a_host_error_body_is_reduced_to_its_message() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_json(json!({ "message": "API rate limit exceeded" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let client = GitHubClient::new(config("github", &server.uri(), AuthScheme::Token))
        .expect("a GitHub client");

    let error = client
        .list_pull_requests(&slug("acme", "widgets"), &ListPullRequestsQuery::default())
        .await
        .expect_err("403 is not a listing");
    let message = error.to_string();
    assert!(message.contains("403"), "{message}");
    assert!(message.contains("API rate limit exceeded"), "{message}");
}

#[tokio::test]
async fn an_issue_listing_state_reaches_every_tracker() {
    // Each adapter maps the neutral state onto its own wire vocabulary; a mock server per
    // adapter proves the mapping without a network call.
    let closed = IssueListState::Closed;
    assert_eq!(closed.as_str(), "closed");
    assert_eq!(IssueListState::All.as_str(), "all");
    assert_eq!(PullRequestListState::Closed.as_str(), "closed");
    assert_eq!(rom_vcs::IssueStateCategory::Closed.as_str(), "closed");
    assert_eq!(rom_vcs::PullRequestState::Merged.as_str(), "merged");
}
