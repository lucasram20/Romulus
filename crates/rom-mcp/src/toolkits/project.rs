//! The `project` toolkit: register, read, update, and clone project folders.

use super::{
    OPERATE, READ, SOURCE_CONTROL, ToolSpec, Toolkit, boolean, object, object_value, open_object,
    string,
};

/// Every `project` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "t3_project_list",
            "List projects with their workspace root and latest activity. Pages can shift.",
            Toolkit::Project,
            READ,
            || open_object(&[("environmentId", string())], &[]),
        ),
        ToolSpec::new(
            "t3_project_read",
            "Read one project: its workspace and saved scripts.",
            Toolkit::Project,
            READ,
            || {
                open_object(
                    &[("environmentId", string()), ("projectId", string())],
                    &["projectId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_project_create",
            "Register a project folder, or make a git repository from `title` when no `workspaceRoot` is given. A folder that is already registered is rejected.",
            Toolkit::Project,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("workspaceRoot", string()),
                        ("title", string()),
                        ("createWorkspaceRootIfMissing", boolean()),
                        ("icon", string()),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "t3_project_update",
            "Update a project's title, color, icon, or saved scripts.",
            Toolkit::Project,
            OPERATE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("projectId", string()),
                        ("title", string()),
                        ("color", string()),
                        ("icon", string()),
                        ("scripts", object_value()),
                    ],
                    &["projectId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_project_delete",
            "Remove a project from Romulus. The files on disk stay.",
            Toolkit::Project,
            OPERATE,
            || {
                object(
                    &[("environmentId", string()), ("projectId", string())],
                    &["projectId"],
                )
            },
        ),
        ToolSpec::new(
            "t3_project_clone",
            "Clone a repository and register the clone as a project.",
            Toolkit::Project,
            SOURCE_CONTROL,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("url", string()),
                        ("destination", string()),
                        ("title", string()),
                    ],
                    &["url"],
                )
            },
        ),
    ]
}
