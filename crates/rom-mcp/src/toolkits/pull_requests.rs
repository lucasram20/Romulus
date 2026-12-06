//! The `pull_requests` toolkit: read, open, review, merge, link, watch, and check pull requests.

use serde_json::{Value, json};

use crate::error::{McpError, McpResult};

use super::{
    OPERATE, READ, SOURCE_CONTROL, ToolSpec, Toolkit, integer, object_array, open_object, string,
    string_array, string_enum,
};

/// Every `pull_requests` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "pull_request_create",
            "Open a pull request for this thread's branch and answer with its URL.",
            Toolkit::PullRequests,
            SOURCE_CONTROL,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("title", string()),
                        ("body", string()),
                        ("base", string()),
                        ("draft", string_enum(&["true", "false"])),
                    ],
                    &["title"],
                )
            },
        ),
        ToolSpec::new(
            "pull_request_list",
            "List a project's pull requests, newest first.",
            Toolkit::PullRequests,
            READ,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("projectId", string()),
                        ("state", string_enum(&["open", "closed", "merged", "all"])),
                        ("limit", integer()),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "pull_request_read",
            "Read a pull request's state and check counts. `include` adds detail the client fetches on demand.",
            Toolkit::PullRequests,
            READ,
            || target(&[("include", string_array())], &[]),
        ),
        ToolSpec::new(
            "pull_request_update",
            "Change a pull request's title, body, state, or draft flag.",
            Toolkit::PullRequests,
            SOURCE_CONTROL,
            || {
                target(
                    &[
                        ("title", string()),
                        ("body", string()),
                        ("state", string_enum(&["open", "closed"])),
                        ("draft", string_enum(&["true", "false"])),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "pull_request_merge",
            "Merge a pull request with the method the repository allows.",
            Toolkit::PullRequests,
            SOURCE_CONTROL,
            || {
                target(
                    &[("method", string_enum(&["merge", "squash", "rebase"]))],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "pull_request_review",
            "Submit a review on a pull request.",
            Toolkit::PullRequests,
            SOURCE_CONTROL,
            || {
                target(
                    &[
                        (
                            "verdict",
                            string_enum(&["approve", "request-changes", "comment"]),
                        ),
                        ("body", string()),
                        ("comments", object_array()),
                    ],
                    &["verdict"],
                )
            },
        ),
        ToolSpec::new(
            "pull_request_respond",
            "Answer one review comment on a pull request.",
            Toolkit::PullRequests,
            SOURCE_CONTROL,
            || {
                target(
                    &[("commentId", string()), ("body", string())],
                    &["commentId", "body"],
                )
            },
        ),
        ToolSpec::new(
            "link_pull_request",
            "Link a pull request URL to a thread so the agent and the list both see it.",
            Toolkit::PullRequests,
            OPERATE,
            || target(&[], &[]),
        ),
        ToolSpec::new(
            "link_pull_requests",
            "Link several pull request URLs to a thread in one call.",
            Toolkit::PullRequests,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("urls", string_array()),
                    ],
                    &["urls"],
                )
            },
        ),
        ToolSpec::new(
            "unlink_pull_request",
            "Remove a pull request's link from a thread.",
            Toolkit::PullRequests,
            OPERATE,
            || target(&[], &[]),
        ),
        ToolSpec::new(
            "unlink_pull_requests",
            "Remove several pull request links from a thread in one call.",
            Toolkit::PullRequests,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("urls", string_array()),
                    ],
                    &["urls"],
                )
            },
        ),
        ToolSpec::new(
            "watch_pull_request",
            "Watch a pull request's checks and reviews, and wake this thread when they settle.",
            Toolkit::PullRequests,
            READ,
            || target(&[], &[]),
        ),
        ToolSpec::new(
            "unwatch_pull_request",
            "Stop watching a pull request.",
            Toolkit::PullRequests,
            READ,
            || target(&[], &[]),
        ),
        ToolSpec::new(
            "read_pull_request_guide",
            "Read the review guide Romulus wrote for a pull request.",
            Toolkit::PullRequests,
            READ,
            || target(&[], &[]),
        ),
        ToolSpec::new(
            "write_pull_request_guides",
            "Save review guides for the pull requests of a thread.",
            Toolkit::PullRequests,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("guides", string_array()),
                    ],
                    &["guides"],
                )
            },
        ),
        ToolSpec::new(
            "list_thread_pull_requests",
            "List the pull requests linked to a thread, newest first.",
            Toolkit::PullRequests,
            READ,
            || {
                open_object(
                    &[("environmentId", string()), ("threadId", string())],
                    &["threadId"],
                )
            },
        ),
        ToolSpec::new(
            "ci_logs",
            "Read the tail of a pull request's failing check logs, or one named check's.",
            Toolkit::PullRequests,
            READ,
            || target(&[("check", string())], &[]),
        ),
        ToolSpec::new(
            "ci_rerun",
            "Re-run a pull request's failing checks, or one named check.",
            Toolkit::PullRequests,
            SOURCE_CONTROL,
            || target(&[("check", string())], &[]),
        ),
    ]
}

/// The pull request target every read, write, and link tool shares.
fn target(extra: &[(&str, Value)], required: &[&str]) -> Value {
    let mut properties: Vec<(&str, Value)> = vec![
        ("environmentId", string()),
        ("threadId", string()),
        (
            "url",
            json!({
                "type": "string",
                "description": "Custom HTTP(S) URLs also need repository and number.",
            }),
        ),
        ("repository", string()),
        ("number", integer()),
        ("host", string()),
    ];
    properties.extend_from_slice(extra);
    open_object(&properties, required)
}

/// Error message surfaced when a pull request URL cannot be recognized or validated.
pub const PULL_REQUEST_URL_INVALID_MESSAGE: &str = "This is not a recognised pull request URL. For other HTTP(S) URLs, also pass repository and number.";

/// Pull request target parameters provided by an MCP tool call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestTargetInput {
    pub url: Option<String>,
    pub repository: Option<String>,
    pub number: Option<u64>,
    pub host: Option<String>,
}

/// Normalized pull request identity resolved from a standard forge URL or custom review URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPullRequestTarget {
    pub host: String,
    pub repository: String,
    pub number: u64,
    pub url: Option<String>,
}

fn parse_http_url(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    if rest.is_empty() || rest.chars().any(char::is_whitespace) {
        return None;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return None;
    }
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let after_auth = &rest[authority_end..];
    let path_end = after_auth.find(['?', '#']).unwrap_or(after_auth.len());
    let path = after_auth[..path_end].to_owned();
    Some((host, path))
}

fn is_known_forge_host(host: &str, project_known_forge_host: Option<&str>) -> bool {
    let host_no_port = host.split(':').next().unwrap_or(host);
    if matches!(
        host_no_port,
        "github.com" | "gitlab.com" | "bitbucket.org" | "codeberg.org" | "dev.azure.com"
    ) || host_no_port.ends_with(".visualstudio.com")
    {
        return true;
    }
    project_known_forge_host.is_some_and(|known| known.eq_ignore_ascii_case(host))
}

fn parse_known_forge_pr_path(path: &str) -> Option<(String, u64)> {
    let segments: Vec<&str> = path.split('/').filter(|seg| !seg.is_empty()).collect();
    if segments.len() >= 4 {
        // GitHub / Forgejo: /<owner>/<repo>/pull/<n> or /pulls/<n>
        // Bitbucket: /<workspace>/<repo>/pull-requests/<n>
        if matches!(segments[2], "pull" | "pulls" | "pull-requests")
            && let Ok(number) = segments[3].parse::<u64>()
            && number > 0
        {
            return Some((format!("{}/{}", segments[0], segments[1]), number));
        }
        // GitLab: /<group...>/<repo>/-/merge_requests/<n>
        if let Some(dash_idx) = segments.iter().position(|&seg| seg == "-")
            && dash_idx >= 2
            && segments.get(dash_idx + 1) == Some(&"merge_requests")
            && let Some(num_str) = segments.get(dash_idx + 2)
            && let Ok(number) = num_str.parse::<u64>()
            && number > 0
        {
            return Some((segments[..dash_idx].join("/"), number));
        }
        // Azure DevOps: /<org>/<project>/_git/<repo>/pullrequest/<n>
        if let Some(pr_idx) = segments.iter().position(|&seg| seg == "pullrequest")
            && pr_idx >= 2
            && let Some(num_str) = segments.get(pr_idx + 1)
            && let Ok(number) = num_str.parse::<u64>()
            && number > 0
        {
            let repo = segments[..pr_idx]
                .iter()
                .copied()
                .filter(|&seg| seg != "_git")
                .collect::<Vec<_>>()
                .join("/");
            if !repo.is_empty() {
                return Some((repo, number));
            }
        }
    }
    None
}

/// Resolves a pull request target from either a known forge URL, explicit `repository` + `number`,
/// or a custom HTTP(S) review URL accompanied by explicit `repository` and `number`.
pub fn resolve_pull_request_target(
    input: &PullRequestTargetInput,
    project_known_forge_host: Option<&str>,
) -> McpResult<ResolvedPullRequestTarget> {
    if let Some(raw_url) = input
        .url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
    {
        let Some((host, path)) = parse_http_url(raw_url) else {
            return Err(McpError::backend(
                "pull_request",
                PULL_REQUEST_URL_INVALID_MESSAGE,
            ));
        };
        if let Some((repository, number)) = parse_known_forge_pr_path(&path) {
            return Ok(ResolvedPullRequestTarget {
                host,
                repository,
                number,
                url: Some(raw_url.to_owned()),
            });
        }
        // Custom review URLs (e.g. Gerrit / ReviewBoard / internal hosts) are preserved when the
        // host is not a known forge and the caller supplies explicit repository + positive number.
        let repo = input
            .repository
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty());
        let number = input.number.filter(|&n| n > 0);
        let (Some(repository), Some(number)) = (repo, number) else {
            return Err(McpError::backend(
                "pull_request",
                PULL_REQUEST_URL_INVALID_MESSAGE,
            ));
        };
        if is_known_forge_host(&host, project_known_forge_host) {
            return Err(McpError::backend(
                "pull_request",
                PULL_REQUEST_URL_INVALID_MESSAGE,
            ));
        }
        return Ok(ResolvedPullRequestTarget {
            host,
            repository: repository.to_owned(),
            number,
            url: Some(raw_url.to_owned()),
        });
    }

    let repository = input
        .repository
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .ok_or_else(|| {
            McpError::backend(
                "pull_request",
                "Pass a pull request `url`, or both `repository` and `number`.",
            )
        })?;
    let number = input.number.filter(|&n| n > 0).ok_or_else(|| {
        McpError::backend(
            "pull_request",
            "Pass a positive pull request `number` alongside `repository`.",
        )
    })?;
    let host = input
        .host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .or(project_known_forge_host)
        .unwrap_or("github.com")
        .to_ascii_lowercase();
    Ok(ResolvedPullRequestTarget {
        host,
        repository: repository.to_owned(),
        number,
        url: None,
    })
}

/// Side of a unified diff a review comment anchors to (`new` = head, `old` = base).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewLineSide {
    New,
    Old,
}

/// Exact line anchor inside a pull request unified patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestReviewPosition {
    Added {
        new_line: u32,
    },
    Deleted {
        old_line: u32,
    },
    Context {
        old_line: u32,
        new_line: u32,
        side: ReviewLineSide,
    },
}

/// Resolved line position inside a patch, preserving `old_path` when the file was renamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewPatchPosition {
    pub position: PullRequestReviewPosition,
    /// Base path when the file was renamed; omitted (`None`) otherwise.
    pub old_path: Option<String>,
}

/// Placed PR review comment payload ready to submit to a forge API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedReviewComment {
    pub path: String,
    pub old_path: Option<String>,
    pub position: PullRequestReviewPosition,
    pub start_position: Option<PullRequestReviewPosition>,
    pub body: String,
}

fn parse_diff_header_path(line: &str, prefix: &str) -> Option<String> {
    let rest = line.get(4..)?.split('\t').next()?.trim();
    if rest == "/dev/null" {
        return None;
    }
    let unquoted = rest
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(rest);
    Some(unquoted.strip_prefix(prefix).unwrap_or(unquoted).to_owned())
}

fn parse_hunk_starts(line: &str) -> Option<(u32, u32)> {
    let body = line.strip_prefix("@@ ")?;
    let range = body.split(" @@").next()?;
    let mut parts = range.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part.split(',').next()?.parse::<u32>().ok()?;
    let new_start = new_part.split(',').next()?.parse::<u32>().ok()?;
    Some((old_start, new_start))
}

/// Locates `path:line` on `side` inside a unified `patch`, preserving `old_path` when the file
/// was renamed so forge review APIs attach the comment cleanly to the renamed diff hunk.
pub fn review_position_in_patch(
    patch: &str,
    path: &str,
    line: u32,
    side: ReviewLineSide,
) -> Option<ReviewPatchPosition> {
    let mut old_path: Option<String> = None;
    let mut renamed_from: Option<String> = None;
    let mut in_file = false;
    let mut in_hunks = false;
    let mut old_line = 0u32;
    let mut new_line = 0u32;

    for raw in patch.lines() {
        let text = raw.strip_suffix('\r').unwrap_or(raw);
        if text.starts_with("diff --git ") {
            old_path = None;
            renamed_from = None;
            in_file = false;
            in_hunks = false;
        } else if !in_hunks && text.starts_with("--- ") {
            old_path = parse_diff_header_path(text, "a/");
        } else if !in_hunks && text.starts_with("+++ ") {
            let new_path = parse_diff_header_path(text, "b/");
            let effective_path = new_path.as_deref().or(old_path.as_deref());
            in_file = effective_path == Some(path);
            renamed_from = if in_file {
                old_path
                    .as_deref()
                    .filter(|old| *old != path)
                    .map(str::to_owned)
            } else {
                None
            };
        } else if text.starts_with("@@")
            && let Some((old_start, new_start)) = parse_hunk_starts(text)
        {
            in_hunks = true;
            old_line = old_start;
            new_line = new_start;
        } else if in_file && in_hunks {
            if text.starts_with('+') {
                if side == ReviewLineSide::New && new_line == line {
                    return Some(ReviewPatchPosition {
                        position: PullRequestReviewPosition::Added { new_line },
                        old_path: renamed_from,
                    });
                }
                new_line = new_line.saturating_add(1);
            } else if text.starts_with('-') {
                if side == ReviewLineSide::Old && old_line == line {
                    return Some(ReviewPatchPosition {
                        position: PullRequestReviewPosition::Deleted { old_line },
                        old_path: renamed_from,
                    });
                }
                old_line = old_line.saturating_add(1);
            } else if text.starts_with(' ') {
                let matches_line = match side {
                    ReviewLineSide::New => new_line == line,
                    ReviewLineSide::Old => old_line == line,
                };
                if matches_line {
                    return Some(ReviewPatchPosition {
                        position: PullRequestReviewPosition::Context {
                            old_line,
                            new_line,
                            side,
                        },
                        old_path: renamed_from,
                    });
                }
                old_line = old_line.saturating_add(1);
                new_line = new_line.saturating_add(1);
            }
        }
    }
    None
}

/// Places a review comment against a unified patch, preserving `old_path` on renamed files.
pub fn place_review_comment(
    patch: &str,
    path: &str,
    line: u32,
    start_line: Option<u32>,
    side: ReviewLineSide,
    body: impl Into<String>,
) -> Option<PlacedReviewComment> {
    let end = review_position_in_patch(patch, path, line, side)?;
    let start_position = match start_line {
        Some(start) => Some(review_position_in_patch(patch, path, start, side)?.position),
        None => None,
    };
    Some(PlacedReviewComment {
        path: path.to_owned(),
        old_path: end.old_path,
        position: end.position,
        start_position,
        body: body.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_custom_review_urls_with_explicit_identifiers() {
        let custom = resolve_pull_request_target(
            &PullRequestTargetInput {
                url: Some("https://reviews.internal.example/c/platform/+/4210".to_owned()),
                repository: Some("platform/core".to_owned()),
                number: Some(4210),
                host: None,
            },
            Some("github.com"),
        )
        .expect("custom review URL with repository and number should resolve");
        assert_eq!(custom.host, "reviews.internal.example");
        assert_eq!(custom.repository, "platform/core");
        assert_eq!(custom.number, 4210);
        assert_eq!(
            custom.url.as_deref(),
            Some("https://reviews.internal.example/c/platform/+/4210")
        );

        // Missing repository/number must fail with guidance.
        let missing = resolve_pull_request_target(
            &PullRequestTargetInput {
                url: Some("https://reviews.internal.example/c/platform/+/4210".to_owned()),
                repository: None,
                number: None,
                host: None,
            },
            None,
        )
        .expect_err("custom URL without identifiers must fail");
        assert!(
            missing
                .to_string()
                .contains("also pass repository and number")
        );

        // Unrecognized URL on a known forge host must still be rejected even with identifiers.
        let known_forge = resolve_pull_request_target(
            &PullRequestTargetInput {
                url: Some("https://github.com/acme/app/issues/42".to_owned()),
                repository: Some("acme/app".to_owned()),
                number: Some(42),
                host: None,
            },
            Some("github.com"),
        );
        assert!(known_forge.is_err());
    }

    #[test]
    fn pr_review_comments_preserve_old_path_on_renamed_files() {
        let patch = "\
diff --git a/src/old_name.rs b/src/new_name.rs
similarity index 80%
rename from src/old_name.rs
rename to src/new_name.rs
--- a/src/old_name.rs
+++ b/src/new_name.rs
@@ -1,3 +1,4 @@
 fn a() {}
+fn added() {}
 fn b() {}
-fn removed() {}
";
        let added = place_review_comment(
            patch,
            "src/new_name.rs",
            2,
            None,
            ReviewLineSide::New,
            "nice",
        )
        .expect("placed comment on renamed file");
        assert_eq!(added.path, "src/new_name.rs");
        assert_eq!(added.old_path.as_deref(), Some("src/old_name.rs"));
        assert_eq!(
            added.position,
            PullRequestReviewPosition::Added { new_line: 2 }
        );

        let deleted = place_review_comment(
            patch,
            "src/new_name.rs",
            3,
            None,
            ReviewLineSide::Old,
            "why?",
        )
        .expect("placed comment on deleted line of renamed file");
        assert_eq!(deleted.old_path.as_deref(), Some("src/old_name.rs"));
        assert_eq!(
            deleted.position,
            PullRequestReviewPosition::Deleted { old_line: 3 }
        );

        let normal_patch = "\
diff --git a/src/same.rs b/src/same.rs
--- a/src/same.rs
+++ b/src/same.rs
@@ -1,1 +1,2 @@
 fn a() {}
+fn b() {}
";
        let normal = place_review_comment(
            normal_patch,
            "src/same.rs",
            2,
            None,
            ReviewLineSide::New,
            "ok",
        )
        .expect("normal comment");
        assert!(normal.old_path.is_none());
    }
}
