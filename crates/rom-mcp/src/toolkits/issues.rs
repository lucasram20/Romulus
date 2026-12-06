//! The `issues` toolkit: create, read, comment on, and link issue-tracker issues.

use serde_json::Value;

use crate::error::{McpError, McpResult};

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

/// Resolved tracker metadata for an issue being linked to a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedIssueLinkTarget {
    /// Project that owns the tracker used to resolve the issue.
    pub project_id: String,
    /// Whether the target project's tracker is writable for this link operation.
    pub writable: bool,
    /// Issue tracker host (e.g. `github.com`, `linear.app`).
    pub host: String,
    /// Tracker repository/team scope (e.g. `org/repo`, `ENG`).
    pub scope: String,
}

/// Validates that `link_issue` scopes the link strictly under the thread's project and refuses
/// to store an issue link under an unrelated project that only lent its tracker for reading.
pub fn validate_link_issue_project_scope(
    thread_project_id: &str,
    requested_project_id: Option<&str>,
    target: &ResolvedIssueLinkTarget,
) -> McpResult<String> {
    let thread_project = thread_project_id.trim();
    if thread_project.is_empty() {
        return Err(McpError::backend(
            "link_issue",
            "Thread has no associated project for issue linking.",
        ));
    }
    let expected_project = requested_project_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(thread_project);

    if expected_project != thread_project {
        return Err(McpError::backend(
            "link_issue",
            format!(
                "Cannot link issue under unrelated project {expected_project}; thread belongs to project {thread_project}."
            ),
        ));
    }
    if !target.writable && target.project_id != expected_project {
        return Err(McpError::backend(
            "link_issue",
            format!(
                "Project {expected_project} has no {} issue tracker for {}.",
                target.host, target.scope
            ),
        ));
    }
    Ok(expected_project.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_issue_refuses_unrelated_project_and_borrowed_read_only_tracker() {
        let borrowed = ResolvedIssueLinkTarget {
            project_id: "proj-other".to_owned(),
            writable: false,
            host: "github.com".to_owned(),
            scope: "acme/other".to_owned(),
        };
        let err = validate_link_issue_project_scope("proj-thread", None, &borrowed)
            .expect_err("must refuse storing link under unrelated project");
        assert!(
            err.to_string()
                .contains("Project proj-thread has no github.com issue tracker")
        );

        let explicit_mismatch = ResolvedIssueLinkTarget {
            project_id: "proj-other".to_owned(),
            writable: true,
            host: "github.com".to_owned(),
            scope: "acme/other".to_owned(),
        };
        let err = validate_link_issue_project_scope(
            "proj-thread",
            Some("proj-other"),
            &explicit_mismatch,
        )
        .expect_err("must reject explicit unrelated projectId");
        assert!(err.to_string().contains("unrelated project proj-other"));

        let own_target = ResolvedIssueLinkTarget {
            project_id: "proj-thread".to_owned(),
            writable: false,
            host: "github.com".to_owned(),
            scope: "acme/app".to_owned(),
        };
        assert_eq!(
            validate_link_issue_project_scope("proj-thread", None, &own_target).expect("allowed"),
            "proj-thread"
        );
    }
}
