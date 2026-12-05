//! Structured command output shared by terminal printing and offline CLI tests.

use serde_json::{Value, json};

/// Result returned by every CLI command handler.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandOutput {
    /// Human-readable output printed when `--json` is not enabled.
    pub text: String,
    /// Machine-readable JSON payload printed when `--json` is enabled.
    pub json: Option<Value>,
    /// Process exit code (`0` on success, non-zero for intentional refusal/status exit).
    pub exit_code: i32,
}

impl CommandOutput {
    /// Creates a successful plain-text output with no custom JSON payload.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            json: None,
            exit_code: 0,
        }
    }

    /// Creates a successful output carrying both human-readable text and structured JSON.
    #[must_use]
    pub fn with_json(text: impl Into<String>, json: Value) -> Self {
        Self {
            text: text.into(),
            json: Some(json),
            exit_code: 0,
        }
    }

    /// Overrides the process exit code for this output.
    #[must_use]
    pub const fn with_exit_code(mut self, exit_code: i32) -> Self {
        self.exit_code = exit_code;
        self
    }

    /// Renders this output either as pretty JSON or plain text.
    #[must_use]
    pub fn render(&self, as_json: bool) -> String {
        if as_json {
            let payload = self.json.clone().unwrap_or_else(|| {
                json!({
                    "message": self.text.trim_end(),
                    "exitCode": self.exit_code,
                })
            });
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
        } else {
            self.text.clone()
        }
    }
}
