//! The `issues` toolkit: create, read, comment on, and link issue-tracker issues.

use serde_json::Value;

use super::{
    OPERATE, READ, SOURCE_CONTROL, ToolSpec, Toolkit, open_object, string, string_array,
    string_enum,
};

/// Every `issues` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "create_issue",
            "Create an issue in the project's tracker.",
            Toolkit::Issues,
            SOURCE_CONTROL,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("projectId", string()),
                        ("title", string()),
                        ("body", string()),
                        ("labels", string_array()),
                    ],
                    &["title"],
                )
            },
        ),
        ToolSpec::new(
            "list_issues",
            "List a project's issues, newest first.",
            Toolkit::Issues,
            READ,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("projectId", string()),
                        ("state", string_enum(&["open", "closed", "all"])),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "read_issue",
            "Read an issue: body, state, labels, assignees, recent comments, and linked pull requests. Pass its `url`, or its `key`.",
            Toolkit::Issues,
            READ,
            || target(&[], &[]),
        ),
        ToolSpec::new(
            "comment_on_issue",
            "Comment on an issue.",
            Toolkit::Issues,
            SOURCE_CONTROL,
            || target(&[("body", string())], &["body"]),
        ),
        ToolSpec::new(
            "set_issue_state",
            "Open or close an issue.",
            Toolkit::Issues,
            SOURCE_CONTROL,
            || target(&[("state", string_enum(&["open", "closed"]))], &["state"]),
        ),
        ToolSpec::new(
            "link_issue",
            "Link an issue to a thread so the agent and the list both see it.",
            Toolkit::Issues,
            OPERATE,
            || target(&[], &[]),
        ),
        ToolSpec::new(
            "unlink_issue",
            "Remove an issue's link from a thread.",
            Toolkit::Issues,
            OPERATE,
            || target(&[], &[]),
        ),
        ToolSpec::new(
            "list_thread_issues",
            "List the issues linked to a thread.",
            Toolkit::Issues,
            READ,
            || {
                open_object(
                    &[("environmentId", string()), ("threadId", string())],
                    &["threadId"],
                )
            },
        ),
    ]
}

/// The issue target every read, write, and link tool shares.
fn target(extra: &[(&str, Value)], required: &[&str]) -> Value {
    let mut properties: Vec<(&str, Value)> = vec![
        ("environmentId", string()),
        ("threadId", string()),
        ("url", string()),
        ("key", string()),
        ("projectId", string()),
    ];
    properties.extend_from_slice(extra);
    open_object(&properties, required)
}
