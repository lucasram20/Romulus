//! The `scheduler` toolkit: cron-style tasks that start a thread on their own.

use super::{OPERATE, READ, ToolSpec, Toolkit, boolean, object, object_value, open_object, string};

/// Every `scheduler` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "schedule_task",
            "Create a scheduled task, or update one when `scheduledTaskId` is given. The trigger is `schedule`: `{type: 'interval', everyMs}`, `{type: 'fixed_time', timeOfDay, weekdays?}`, `{type: 'once', runAt}`, or `{type: 'webhook'}`.",
            Toolkit::Scheduler,
            OPERATE,
            || {
                object(
                    &[
                        ("environmentId", string()),
                        ("projectId", string()),
                        ("prompt", string()),
                        ("schedule", object_value()),
                        ("title", string()),
                        ("enabled", boolean()),
                        ("bindToCurrentThread", boolean()),
                        ("freshSession", boolean()),
                        ("scheduledTaskId", string()),
                    ],
                    &["prompt", "schedule"],
                )
            },
        ),
        ToolSpec::new(
            "list_scheduled_tasks",
            "List this environment's scheduled tasks with their trigger, state, and bound thread.",
            Toolkit::Scheduler,
            READ,
            || open_object(&[("environmentId", string()), ("projectId", string())], &[]),
        ),
        ToolSpec::new(
            "delete_scheduled_task",
            "Delete one scheduled task. A run already in flight finishes.",
            Toolkit::Scheduler,
            OPERATE,
            || object(&[("scheduledTaskId", string())], &["scheduledTaskId"]),
        ),
        ToolSpec::new(
            "run_scheduled_task_now",
            "Start one scheduled task immediately without changing its trigger.",
            Toolkit::Scheduler,
            OPERATE,
            || object(&[("scheduledTaskId", string())], &["scheduledTaskId"]),
        ),
    ]
}
