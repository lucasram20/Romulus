//! `tool_search`: dynamic search over the tools this server registered.
//!
//! An agent that does not know the catalog calls this instead of guessing a name. The answer is
//! the ranked subset of [`crate::toolkits::ToolRegistry`], so a disabled toolkit can never appear.

use super::{READ, ToolSpec, Toolkit, integer, object, string};

/// The tool name this server answers from its own registry.
pub const TOOL_SEARCH_TOOL: &str = "tool_search";

/// Every `tool_search` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![ToolSpec::new(
        TOOL_SEARCH_TOOL,
        "Search the registered Romulus tools by name, toolkit, or description. Returns each match with the toolkit that owns it and the scopes it needs. An empty query lists everything.",
        Toolkit::ToolSearch,
        READ,
        || object(&[("query", string()), ("limit", integer())], &["query"]),
    )]
}
