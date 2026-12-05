//! The `message` toolkit: queue a message for a thread and submit an agent's output.

use super::{OPERATE, ToolSpec, Toolkit, object, string};

/// Every `message` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "t3_queue",
            "Queue a message for a thread, delivered when its running turn ends.",
            Toolkit::Message,
            OPERATE,
            || {
                object(
                    &[("threadId", string()), ("message", string())],
                    &["threadId", "message"],
                )
            },
        ),
        ToolSpec::new(
            "t3_submit_output",
            "Submit this agent's output for a thread, when the client drives the turn itself.",
            Toolkit::Message,
            OPERATE,
            || {
                object(
                    &[("threadId", string()), ("output", string())],
                    &["threadId", "output"],
                )
            },
        ),
    ]
}
