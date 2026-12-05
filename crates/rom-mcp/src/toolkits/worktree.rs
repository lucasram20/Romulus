//! The `worktree` toolkit: read worktree state and move a thread into its own checkout.

use super::{READ, SOURCE_CONTROL, ToolSpec, Toolkit, boolean, object, open_object, string};

/// Every `worktree` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "t3_worktree_list",
            "List the worktrees this environment knows, with their branch and owning thread.",
            Toolkit::Worktree,
            READ,
            || open_object(&[("environmentId", string())], &[]),
        ),
        ToolSpec::new(
            "t3_worktree_status",
            "Report this thread's worktree: attached or not, path, branch, project root, and the `startFromOrigin` default. Check it before `t3_worktree_handoff`.",
            Toolkit::Worktree,
            READ,
            || object(&[], &[]),
        ),
        ToolSpec::new(
            "t3_worktree_handoff",
            "Move THIS thread into a new git worktree on a new branch, running the setup script by default. Call it last in the turn: the move ends the live session. `continuationPrompt` resumes work there; without it the thread waits.",
            Toolkit::Worktree,
            SOURCE_CONTROL,
            || {
                object(
                    &[
                        ("continuationPrompt", string()),
                        ("startFromOrigin", boolean()),
                        ("setupScript", string()),
                    ],
                    &[],
                )
            },
        ),
    ]
}
