//! The `secrets` toolkit: ask the user for a value only they hold.
//!
//! `request_secret` is the one path a credential enters Romulus. The value never comes back to
//! the agent: the result is a one-use `secretRef`, or a file path for a command.

use super::{PROVIDERS, ToolSpec, Toolkit, integer, object, object_value, string, string_enum};

/// Every `secrets` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![ToolSpec::new(
        "request_secret",
        "Ask the user for a secret only they hold, in one card. Returns a one-use `secretRef` (or `files` for `delivery: \"file\"`); the agent never sees the value.",
        Toolkit::Secrets,
        PROVIDERS,
        || {
            object(
                &[
                    ("label", string()),
                    ("reason", string()),
                    ("url", string()),
                    ("placeholder", string()),
                    ("delivery", string_enum(&["secretRef", "file"])),
                    ("fields", object_value()),
                    ("value", string()),
                    ("timeoutMs", integer()),
                    ("clientRequestId", string()),
                ],
                &["label", "reason"],
            )
        },
    )]
}
