//! `rom feedback`: permanently disabled in Romulus (zero telemetry, zero outbound network I/O).

use rom_mcp::FEEDBACK_DISABLED_REASON;
use serde_json::json;

use crate::cli::FeedbackArgs;
use crate::context::ROMULUS_ISSUES_URL;
use crate::output::CommandOutput;

/// Always refuses remote feedback submission without making any network call.
#[must_use]
pub fn run(_args: FeedbackArgs) -> CommandOutput {
    let message = format!(
        "{FEEDBACK_DISABLED_REASON}\nRomulus never sends remote feedback or telemetry. To file a voluntary issue, visit {ROMULUS_ISSUES_URL}."
    );

    CommandOutput::with_json(
        message.clone(),
        json!({
            "enabled": false,
            "telemetryDisabled": true,
            "reason": FEEDBACK_DISABLED_REASON,
            "message": message,
            "issuesUrl": ROMULUS_ISSUES_URL,
        }),
    )
    .with_exit_code(1)
}
