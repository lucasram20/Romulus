//! The `pull_requests` toolkit: read, open, review, merge, link, watch, and check pull requests.

use serde_json::Value;

use super::{
    OPERATE, READ, SOURCE_CONTROL, ToolSpec, Toolkit, integer, open_object, string, string_array,
    string_enum,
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
        ("url", string()),
        ("repository", string()),
        ("number", integer()),
    ];
    properties.extend_from_slice(extra);
    open_object(&properties, required)
}
