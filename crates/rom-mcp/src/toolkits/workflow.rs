//! The `workflow` toolkit: run, stop, and list Romulus workflows.

use super::{OPERATE, READ, ToolSpec, Toolkit, any, object, open_object, string};

/// Every `workflow` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "t3_workflow",
            "Start a workflow in this thread with its input, and answer with the run id.",
            Toolkit::Workflow,
            OPERATE,
            || {
                object(
                    &[("workflowId", string()), ("input", any())],
                    &["workflowId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_workflow_stop",
            "Stop a running workflow. Steps already finished stay finished.",
            Toolkit::Workflow,
            OPERATE,
            || object(&[("workflowId", string())], &["workflowId"]),
        ),
        ToolSpec::new(
            "t3_workflow_list",
            "List the workflows this environment defines, with their status in the given thread.",
            Toolkit::Workflow,
            READ,
            || open_object(&[("threadId", string()), ("status", string())], &[]),
        ),
    ]
}
