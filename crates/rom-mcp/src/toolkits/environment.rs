//! The `environment` toolkit: linked environments, their preferences, and their MCP servers.

use rom_protocol::scopes::AuthEnvironmentScope;

use super::{
    ACCESS_READ, ACCESS_WRITE, READ, SETTINGS, ToolSpec, Toolkit, object, object_value,
    open_object, string,
};

/// Configuring MCP servers requires both settings write and provider management authority.
const MCP_SERVER_MANAGE: &[AuthEnvironmentScope] = &[
    AuthEnvironmentScope::SettingsWrite,
    AuthEnvironmentScope::ProvidersManage,
];

/// Every `environment` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "t3_environment_links",
            "List the environments linked to this one, with the access each link carries.",
            Toolkit::Environment,
            ACCESS_READ,
            || object(&[], &[]),
        ),
        ToolSpec::new(
            "t3_environment_link",
            "Link another machine as an environment, by the hint the user gave. A login, token, or pairing code only the user can supply is collected through `request_secret`.",
            Toolkit::Environment,
            ACCESS_WRITE,
            || object(&[("hint", string())], &["hint"]),
        ),
        ToolSpec::new(
            "t3_environment_unlink",
            "Remove a linked environment and the access it carried.",
            Toolkit::Environment,
            ACCESS_WRITE,
            || object(&[("environmentId", string())], &["environmentId"]),
        ),
        ToolSpec::new(
            "t3_environment_read",
            "Read one environment's identity, version, and connection mode.",
            Toolkit::Environment,
            READ,
            || open_object(&[("environmentId", string())], &[]),
        ),
        ToolSpec::new(
            "t3_environment_preferences_update",
            "Update this environment's user preferences, such as permission defaults and visible toolkits.",
            Toolkit::Environment,
            SETTINGS,
            || {
                open_object(
                    &[("environmentId", string()), ("preferences", object_value())],
                    &["preferences"],
                )
            },
        ),
        ToolSpec::new(
            "t3_mcp_server_update",
            "Add, change, or remove one MCP server this environment offers its agents.",
            Toolkit::Environment,
            MCP_SERVER_MANAGE,
            || {
                open_object(
                    &[
                        ("environmentId", string()),
                        ("name", string()),
                        ("config", object_value()),
                    ],
                    &["name", "config"],
                )
            },
        ),
        ToolSpec::new(
            "t3_mcp_servers_read",
            "List the MCP servers this environment offers, with their transport and status.",
            Toolkit::Environment,
            READ,
            || open_object(&[("environmentId", string())], &[]),
        ),
    ]
}
