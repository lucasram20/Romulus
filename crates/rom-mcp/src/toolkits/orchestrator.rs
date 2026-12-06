//! The `orchestrator` toolkit: capabilities, delegation, and task control.

use super::{
    OPERATE, READ, ToolSpec, Toolkit, integer, non_empty_string, object, object_value, open_object,
    string, string_enum,
};

/// Every `orchestrator` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "orchestrator_capabilities",
            "Report what this environment offers the calling agent: providers and models, tools, and the scopes behind them. Call it once per thread before the first `delegate_task`.",
            Toolkit::Orchestrator,
            READ,
            || object(&[], &[]),
        ),
        ToolSpec::new(
            "delegate_task",
            "Run one task on another provider, model, or linked environment and answer with its result. Use it for a different provider, user-asked settings, a separate checkout (`isolation: \"worktree\"`), or delegation by name. Pass `parentThreadId` so the delegating thread lists the task as a subagent. A running task wakes this thread when it ends.",
            Toolkit::Orchestrator,
            OPERATE,
            || {
                object(
                    &[
                        ("task", non_empty_string()),
                        (
                            "target",
                            object(
                                &[
                                    ("providerInstanceId", string()),
                                    ("driverKind", string()),
                                    ("model", string()),
                                    ("options", object_value()),
                                    ("environmentId", string()),
                                    ("projectId", string()),
                                ],
                                &[],
                            ),
                        ),
                        ("title", string()),
                        (
                            "role",
                            string_enum(&[
                                "implementation",
                                "research",
                                "review",
                                "design",
                                "test",
                                "general",
                            ]),
                        ),
                        ("isolation", string_enum(&["shared", "worktree"])),
                        ("mode", string_enum(&["async", "sync"])),
                        ("parentThreadId", string()),
                    ],
                    &["task"],
                )
            },
        ),
        ToolSpec::new(
            "task_status",
            "Report one delegated task: its status, thread, and result when it finished.",
            Toolkit::Orchestrator,
            READ,
            || object(&[("taskId", string())], &["taskId"]),
        ),
        ToolSpec::new(
            "task_cancel",
            "Cancel a delegated task. Its worktree and thread stay; only the run stops.",
            Toolkit::Orchestrator,
            OPERATE,
            || {
                object(
                    &[
                        ("taskId", string()),
                        ("reason", string()),
                        ("clientRequestId", string()),
                    ],
                    &["taskId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_background_wait",
            "Wait for a running background task to reach a terminal state before answering. Prefer ending the turn: completion wakes this thread on its own.",
            Toolkit::Orchestrator,
            READ,
            || {
                open_object(
                    &[
                        ("taskId", string()),
                        ("threadId", string()),
                        ("timeoutMs", integer()),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "t3_pending_request",
            "Read the request this thread is waiting on, such as an approval or a secret card, and answer it.",
            Toolkit::Orchestrator,
            READ,
            || open_object(&[("threadId", string())], &[]),
        ),
    ]
}
