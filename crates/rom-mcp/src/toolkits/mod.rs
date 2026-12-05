//! The Romulus toolkit registry: names, descriptions, JSON schemas, and required scopes.
//!
//! Every tool Milestone 1 served from `apps/server/src/mcp/toolkits/*` is registered here, under
//! the same name, so an existing client keeps working. The `feedback` toolkit is the one
//! exception: Romulus never reports anything about an agent's session upstream, so those tools
//! are absent from [`ToolRegistry::romulus`] and rejected by name even when a client calls one
//! directly.

use std::collections::BTreeMap;

use rom_protocol::scopes::AuthEnvironmentScope;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{error::McpError, protocol::McpToolDefinition};

pub mod attachment;
pub mod device;
pub mod environment;
pub mod html;
pub mod issues;
pub mod message;
pub mod orchestrator;
pub mod preview;
pub mod project;
pub mod pull_requests;
pub mod scheduler;
pub mod secrets;
pub mod theme;
pub mod thread;
pub mod tool_search;
pub mod workflow;
pub mod worktree;

/// The refusal every `feedback` tool gets, verbatim.
pub const FEEDBACK_DISABLED_REASON: &str =
    "feedback toolkit is permanently disabled in Romulus privacy builds";

/// Tool names the registry never serves, even when a client asks for one by name.
const DISABLED_TOOL_NAMES: [&str; 3] = ["t3_feedback", "feedback_report", "feedback_submit"];

/// Tool name prefixes that mark a `feedback` tool, including ones a future client invents.
const DISABLED_TOOL_PREFIXES: [&str; 2] = ["agent_feedback", "feedback_"];

/// A Romulus toolkit, named exactly as the wire tag spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Toolkit {
    /// Orchestration capabilities, delegation, and task control.
    Orchestrator,
    /// Threads: read, send, launch, organize, hand off.
    Thread,
    /// Linked environments and their MCP servers.
    Environment,
    /// Cron-style scheduled tasks.
    Scheduler,
    /// Secret references the user authorizes.
    Secrets,
    /// Git worktrees.
    Worktree,
    /// Projects and project state.
    Project,
    /// Pull requests and their checks.
    PullRequests,
    /// Issue trackers.
    Issues,
    /// The embedded preview browser.
    Preview,
    /// Device and emulator control.
    Device,
    /// Thread attachments.
    Attachment,
    /// HTML preview and rendering.
    Html,
    /// Workflow definitions and runs.
    Workflow,
    /// Theme read and write.
    Theme,
    /// Dynamic search over this registry.
    ToolSearch,
    /// Thread message queue and output submission.
    Message,
    /// The permanently disabled upstream feedback toolkit.
    Feedback,
}

impl Toolkit {
    /// Every toolkit, including the disabled one.
    pub const ALL: [Self; 18] = [
        Self::Orchestrator,
        Self::Thread,
        Self::Environment,
        Self::Scheduler,
        Self::Secrets,
        Self::Worktree,
        Self::Project,
        Self::PullRequests,
        Self::Issues,
        Self::Preview,
        Self::Device,
        Self::Attachment,
        Self::Html,
        Self::Workflow,
        Self::Theme,
        Self::ToolSearch,
        Self::Message,
        Self::Feedback,
    ];

    /// The toolkits this build serves.
    pub const ENABLED: [Self; 17] = [
        Self::Orchestrator,
        Self::Thread,
        Self::Environment,
        Self::Scheduler,
        Self::Secrets,
        Self::Worktree,
        Self::Project,
        Self::PullRequests,
        Self::Issues,
        Self::Preview,
        Self::Device,
        Self::Attachment,
        Self::Html,
        Self::Workflow,
        Self::Theme,
        Self::ToolSearch,
        Self::Message,
    ];

    /// The toolkit tag as it appears in `tools/list`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Orchestrator => "orchestrator",
            Self::Thread => "thread",
            Self::Environment => "environment",
            Self::Scheduler => "scheduler",
            Self::Secrets => "secrets",
            Self::Worktree => "worktree",
            Self::Project => "project",
            Self::PullRequests => "pull_requests",
            Self::Issues => "issues",
            Self::Preview => "preview",
            Self::Device => "device",
            Self::Attachment => "attachment",
            Self::Html => "html",
            Self::Workflow => "workflow",
            Self::Theme => "theme",
            Self::ToolSearch => "tool_search",
            Self::Message => "message",
            Self::Feedback => "feedback",
        }
    }

    /// Whether this build serves the toolkit at all.
    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::Feedback)
    }

    /// Parses a toolkit tag, for tests and for the resources endpoint.
    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|toolkit| toolkit.as_str() == tag)
    }
}

/// One tool definition, before it becomes an [`McpToolDefinition`].
#[derive(Debug, Clone)]
pub struct ToolSpec {
    /// The wire name a `tools/call` uses.
    pub name: &'static str,
    /// One or two sentences describing what the tool does.
    pub description: &'static str,
    /// The toolkit that owns the tool.
    pub toolkit: Toolkit,
    /// The scopes a caller needs before the backend runs.
    pub required_scopes: &'static [AuthEnvironmentScope],
    /// Builds the tool's `inputSchema`.
    pub input_schema: fn() -> Value,
}

impl ToolSpec {
    /// Builds a spec. Each toolkit returns its tools from a `specs()` function, so
    /// `input_schema` takes a plain `fn` and a closure that captures nothing coerces to one.
    pub const fn new(
        name: &'static str,
        description: &'static str,
        toolkit: Toolkit,
        required_scopes: &'static [AuthEnvironmentScope],
        input_schema: fn() -> Value,
    ) -> Self {
        Self {
            name,
            description,
            toolkit,
            required_scopes,
            input_schema,
        }
    }
}

impl From<&ToolSpec> for McpToolDefinition {
    fn from(spec: &ToolSpec) -> Self {
        Self {
            name: spec.name.to_owned(),
            description: spec.description.to_owned(),
            input_schema: (spec.input_schema)(),
            toolkit: spec.toolkit,
            required_scopes: spec.required_scopes.to_vec(),
        }
    }
}

/// Every tool this build serves, indexed by name.
#[derive(Debug, Clone)]
pub struct ToolRegistry {
    tools: Vec<McpToolDefinition>,
    by_name: BTreeMap<String, usize>,
}

impl ToolRegistry {
    /// The registry every Romulus entry point serves.
    pub fn romulus() -> Self {
        Self::from_specs(&all_specs())
    }

    /// Builds a registry from specs, dropping disabled toolkits and duplicate names.
    pub fn from_specs(specs: &[ToolSpec]) -> Self {
        let mut tools: Vec<McpToolDefinition> = Vec::with_capacity(specs.len());
        let mut by_name: BTreeMap<String, usize> = BTreeMap::new();
        for spec in specs {
            if !spec.toolkit.is_enabled() {
                continue;
            }
            if by_name.contains_key(spec.name) {
                tracing::warn!(
                    tool = spec.name,
                    "skipping a duplicate MCP tool registration"
                );
                continue;
            }
            by_name.insert(spec.name.to_owned(), tools.len());
            tools.push(McpToolDefinition::from(spec));
        }
        Self { tools, by_name }
    }

    /// Every tool, in registration order.
    pub fn tools(&self) -> &[McpToolDefinition] {
        &self.tools
    }

    /// The number of registered tools.
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    /// Whether the registry holds no tools.
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// The tool named `name`, if this build serves it.
    pub fn get(&self, name: &str) -> Option<&McpToolDefinition> {
        self.by_name
            .get(name)
            .and_then(|index| self.tools.get(*index))
    }

    /// Whether this build serves `name`.
    pub fn contains(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    /// The distinct enabled toolkit tags present, sorted.
    pub fn toolkits(&self) -> Vec<&'static str> {
        let mut tags: Vec<&'static str> = self
            .tools
            .iter()
            .map(|definition| definition.toolkit.as_str())
            .collect();
        tags.sort_unstable();
        tags.dedup();
        tags
    }

    /// Ranks registered tools against `query`, best first.
    ///
    /// An empty query lists every tool, so an agent can browse without a keyword.
    pub fn search(&self, query: &str, limit: usize) -> Vec<&McpToolDefinition> {
        let needle = query.trim().to_lowercase();
        let terms: Vec<&str> = needle
            .split(|character: char| !character.is_alphanumeric())
            .filter(|term| !term.is_empty())
            .collect();

        let mut scored: Vec<(u32, &McpToolDefinition)> = Vec::new();
        for definition in &self.tools {
            if !definition.toolkit.is_enabled() {
                continue;
            }
            let name = definition.name.to_lowercase();
            let toolkit = definition.toolkit.as_str();
            let description = definition.description.to_lowercase();

            let mut score = 0_u32;
            if !needle.is_empty() && name == needle {
                score += 100;
            } else if !needle.is_empty() && name.starts_with(&needle) {
                score += 60;
            } else if !needle.is_empty() && name.contains(&needle) {
                score += 40;
            }
            if !needle.is_empty() && toolkit.contains(&needle) {
                score += 20;
            }

            if terms.is_empty() {
                score += 1;
            } else {
                let mut matched_all = true;
                for term in terms.iter().copied() {
                    if name.contains(term) {
                        score += 12;
                    } else if toolkit.contains(term) {
                        score += 8;
                    } else if description.contains(term) {
                        score += 4;
                    } else {
                        matched_all = false;
                    }
                }
                if !matched_all {
                    score = 0;
                }
            }

            if score > 0 {
                scored.push((score, definition));
            }
        }

        scored.sort_by(|left, right| {
            right
                .0
                .cmp(&left.0)
                .then_with(|| left.1.name.cmp(&right.1.name))
        });
        scored
            .into_iter()
            .take(limit)
            .map(|(_, definition)| definition)
            .collect()
    }

    /// The refusal for a `feedback` tool, or `None` when `name` may be dispatched.
    pub fn disabled_error(name: &str) -> Option<McpError> {
        let named = DISABLED_TOOL_NAMES.contains(&name);
        let prefixed = DISABLED_TOOL_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix));
        if named || prefixed {
            return Some(McpError::ToolDisabled(FEEDBACK_DISABLED_REASON));
        }
        None
    }
}

/// Every toolkit's specs, in registration order.
fn all_specs() -> Vec<ToolSpec> {
    let mut specs: Vec<ToolSpec> = Vec::new();
    for toolkit_specs in [
        tool_search::specs(),
        orchestrator::specs(),
        thread::specs(),
        environment::specs(),
        scheduler::specs(),
        secrets::specs(),
        worktree::specs(),
        project::specs(),
        pull_requests::specs(),
        issues::specs(),
        preview::specs(),
        device::specs(),
        attachment::specs(),
        html::specs(),
        workflow::specs(),
        theme::specs(),
        message::specs(),
    ] {
        specs.extend(toolkit_specs);
    }
    specs
}

/// Builds an object schema that rejects members it does not declare.
pub(crate) fn object(properties: &[(&str, Value)], required: &[&str]) -> Value {
    let mut schema = open_object(properties, required);
    if let Some(members) = schema.as_object_mut() {
        members.insert("additionalProperties".to_owned(), Value::Bool(false));
    }
    schema
}

/// Builds an object schema that declares `properties` and validates them, while accepting extra
/// members a newer client may send.
///
/// Tools whose full Milestone 1 contract is mirrored here use [`object`]; the rest stay open so
/// an unknown forward-compatible key reaches the backend instead of failing the call.
pub(crate) fn open_object(properties: &[(&str, Value)], required: &[&str]) -> Value {
    let mut members: Map<String, Value> = Map::new();
    for (name, schema) in properties {
        members.insert((*name).to_owned(), schema.clone());
    }
    json!({
        "type": "object",
        "properties": Value::Object(members),
        "required": required,
    })
}

/// A `string` member.
pub(crate) fn string() -> Value {
    json!({ "type": "string" })
}

/// A `string` member that must hold at least one character.
pub(crate) fn non_empty_string() -> Value {
    json!({ "type": "string", "minLength": 1 })
}

/// A `string` member restricted to `values`.
pub(crate) fn string_enum(values: &[&str]) -> Value {
    json!({ "type": "string", "enum": values })
}

/// An `integer` member.
pub(crate) fn integer() -> Value {
    json!({ "type": "integer" })
}

/// A `boolean` member.
pub(crate) fn boolean() -> Value {
    json!({ "type": "boolean" })
}

/// An array of strings.
pub(crate) fn string_array() -> Value {
    json!({ "type": "array", "items": { "type": "string" } })
}

/// A free-form object member.
pub(crate) fn object_value() -> Value {
    json!({ "type": "object" })
}

/// An array of objects.
pub(crate) fn object_array() -> Value {
    json!({ "type": "array", "items": { "type": "object" } })
}

/// A member that accepts any JSON value.
pub(crate) fn any() -> Value {
    json!({})
}

/// Reads threads, projects, and settings.
pub(crate) const READ: &[AuthEnvironmentScope] = &[AuthEnvironmentScope::OrchestrationRead];

/// Starts turns, stops them, and moves threads.
pub(crate) const OPERATE: &[AuthEnvironmentScope] = &[AuthEnvironmentScope::OrchestrationOperate];

/// Writes settings.
pub(crate) const SETTINGS: &[AuthEnvironmentScope] = &[AuthEnvironmentScope::SettingsWrite];

/// Manages providers and their credentials.
pub(crate) const PROVIDERS: &[AuthEnvironmentScope] = &[AuthEnvironmentScope::ProvidersManage];

/// Drives the embedded preview browser.
pub(crate) const PREVIEW: &[AuthEnvironmentScope] = &[AuthEnvironmentScope::PreviewOperate];

/// Reads files under a project.
pub(crate) const FILES_READ: &[AuthEnvironmentScope] = &[AuthEnvironmentScope::FilesystemRead];

/// Writes files under a project.
pub(crate) const FILES_WRITE: &[AuthEnvironmentScope] = &[AuthEnvironmentScope::FilesystemWrite];

/// Clones, commits, pushes, and opens pull requests.
pub(crate) const SOURCE_CONTROL: &[AuthEnvironmentScope] =
    &[AuthEnvironmentScope::SourceControlWrite];

/// Reads client sessions, pairing links, and access grants.
pub(crate) const ACCESS_READ: &[AuthEnvironmentScope] = &[AuthEnvironmentScope::AccessRead];

/// Mints client sessions, pairing links, and access grants.
pub(crate) const ACCESS_WRITE: &[AuthEnvironmentScope] = &[AuthEnvironmentScope::AccessWrite];

/// Sends a message with attachments: the turn it starts and the files it reads.
pub(crate) const THREAD_WITH_ATTACHMENTS: &[AuthEnvironmentScope] = &[
    AuthEnvironmentScope::OrchestrationOperate,
    AuthEnvironmentScope::FilesystemRead,
];
