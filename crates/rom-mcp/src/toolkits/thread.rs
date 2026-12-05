//! The `thread` toolkit: read, launch, message, organize, and move Romulus threads.

use super::{
    OPERATE, READ, THREAD_WITH_ATTACHMENTS, ToolSpec, Toolkit, boolean, integer, object,
    object_array, open_object, string, string_array, string_enum,
};

/// Every `thread` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "t3_thread_list",
            "List threads with their project, provider, model, and status.",
            Toolkit::Thread,
            READ,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("projectId", string()),
                        ("status", string()),
                        ("limit", integer()),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_read",
            "Read one thread: its detail plus the turn items the window selects. `view` picks messages or activity.",
            Toolkit::Thread,
            READ,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("itemId", string()),
                        ("textOffset", integer()),
                        ("view", string_enum(&["messages", "activity"])),
                        ("afterPosition", integer()),
                        ("beforePosition", integer()),
                        ("limit", integer()),
                        ("runLimit", integer()),
                        ("maxCharsPerItem", integer()),
                    ],
                    &["threadId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_launch",
            "Open a new thread and start its first turn. `workspaceStrategy: \"worktree\"` gives it its own checkout.",
            Toolkit::Thread,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("projectId", string()),
                        ("prompt", string()),
                        ("title", string()),
                        ("workspaceStrategy", string_enum(&["shared", "worktree"])),
                        ("providerInstanceId", string()),
                        ("model", string()),
                    ],
                    &["prompt"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_send",
            "Send a message to an existing thread and start its turn.",
            Toolkit::Thread,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("prompt", string()),
                    ],
                    &["threadId", "prompt"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_organize",
            "Settle a thread's place in the list: its title, pin, and archive state.",
            Toolkit::Thread,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("title", string()),
                        ("pinned", boolean()),
                        ("archived", boolean()),
                    ],
                    &["threadId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_handoff",
            "Hand this thread to another linked environment so work continues there. Not for starting a child: use `delegate_task` for that.",
            Toolkit::Thread,
            OPERATE,
            || {
                open_object(
                    &[("environmentId", string()), ("threadId", string())],
                    &["environmentId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_update",
            "Update a thread's title or status.",
            Toolkit::Thread,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("title", string()),
                        ("status", string()),
                    ],
                    &["threadId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_interrupt",
            "Interrupt a thread's running turn. The turn ends; the thread and its worktree stay.",
            Toolkit::Thread,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("reason", string()),
                    ],
                    &["threadId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_wait",
            "Block until a thread's turn reaches a terminal state. Prefer ending the turn: completion wakes this thread.",
            Toolkit::Thread,
            READ,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("timeoutMs", integer()),
                    ],
                    &["threadId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_configure",
            "Change a thread's provider, model, runtime mode, or interaction mode for its next turn.",
            Toolkit::Thread,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("providerInstanceId", string()),
                        ("model", string()),
                        ("runtimeMode", string()),
                        ("interactionMode", string()),
                    ],
                    &["threadId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_search",
            "Search threads by title and message text.",
            Toolkit::Thread,
            READ,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("query", string()),
                        ("projectId", string()),
                        ("limit", integer()),
                    ],
                    &["query"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_import",
            "Import a provider session, such as a Claude Code or Codex transcript, as a new thread.",
            Toolkit::Thread,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("path", string()),
                        ("projectId", string()),
                        ("title", string()),
                    ],
                    &["path"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_transfer",
            "Move a thread to another project in this environment.",
            Toolkit::Thread,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("projectId", string()),
                    ],
                    &["threadId", "projectId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_thread_send_attachments",
            "Attach files to a thread from paths under its project, then send the message that uses them.",
            Toolkit::Thread,
            THREAD_WITH_ATTACHMENTS,
            || {
                object(
                    &[
                        ("environmentId", string()),
                        ("threadId", string()),
                        ("attachments", string_array()),
                    ],
                    &["threadId", "attachments"],
                )
            },
        ),
        ToolSpec::new(
            "create_threads",
            "Create several threads in one call, each with its own prompt and optional worktree.",
            Toolkit::Thread,
            OPERATE,
            || {
                object(
                    &[
                        ("environmentId", string()),
                        ("projectId", string()),
                        ("threads", object_array()),
                    ],
                    &["projectId", "threads"],
                )
            },
        ),
    ]
}
