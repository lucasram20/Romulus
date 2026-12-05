//! `linkOrigin` fencing for work a peer link started.
//!
//! A thread launched through a peer link carries an immutable stamp naming the link's session.
//! Below full access that stamp is the only thing the work may touch:
//!
//! - it may read any thread this environment shows it, but mutate only threads with the same stamp;
//! - it may not touch projects, settings, scheduled tasks, or further links;
//! - it runs no project setup script and no worktree layout command, because those run as this
//!   machine's OS user.
//!
//! Full-access links are not fenced: their agents already run as the receiving OS user, so a fence
//! would answer nothing. Being unfenced is not an approval: a layout command still runs only with a
//! person's approval of its text, checked where those commands run.

use rom_protocol::AuthMcpClientAccess;
use serde::{Deserialize, Serialize};

use crate::error::{RuntimeError, RuntimeResult};

/// Header a forwarded call names its `linkOrigin` in.
pub const LINK_ORIGIN_HEADER: &str = "x-t3-link-origin";

/// The immutable stamp work a peer link starts carries.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkOrigin {
    /// Environment id of the linking side.
    pub environment_id: String,
    /// Session id the linked side's `/mcp` issued for that link.
    pub session_id: String,
}

impl LinkOrigin {
    /// A stamp for work `session_id` started on behalf of `environment_id`.
    pub fn new(environment_id: impl Into<String>, session_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            session_id: session_id.into(),
        }
    }

    /// The stamp as a header value: `<environment_id>/<session_id>`.
    pub fn header_value(&self) -> String {
        format!("{}/{}", self.environment_id, self.session_id)
    }

    /// Parses a header value, refusing anything that is not two non-empty halves.
    pub fn parse_header_value(value: &str) -> RuntimeResult<Self> {
        let trimmed = value.trim();
        let Some((environment_id, session_id)) = trimmed.split_once('/') else {
            return Err(RuntimeError::InvalidInput(
                "a link origin is `<environment_id>/<session_id>`".to_owned(),
            ));
        };
        if environment_id.is_empty() || session_id.is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a link origin needs an environment and a session".to_owned(),
            ));
        }
        Ok(Self::new(environment_id, session_id))
    }
}

/// Whether an access level is the unfenced one.
pub const fn is_full_access(access: AuthMcpClientAccess) -> bool {
    matches!(access, AuthMcpClientAccess::FullAccess)
}

/// The stamp this access level fences with, or `None` when it is not fenced at all.
pub fn fencing_link_origin(access: AuthMcpClientAccess, origin: &LinkOrigin) -> Option<LinkOrigin> {
    if is_full_access(access) {
        return None;
    }
    Some(origin.clone())
}

/// What a fenced caller is trying to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FencedOperation {
    /// Read a thread.
    ReadThread,
    /// Change a thread: start a turn, rename, archive, move.
    MutateThread,
    /// Change a project.
    MutateProject,
    /// Change settings, including saved credentials.
    MutateSettings,
    /// Change a scheduled task.
    MutateScheduledTask,
    /// Link, unlink, or re-link another environment.
    MutateLink,
    /// Run a project's setup script.
    RunSetupScript,
    /// Run a project's worktree layout command.
    RunWorktreeLayoutCommand,
}

impl FencedOperation {
    /// The operation as it appears in a refusal.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadThread => "read thread",
            Self::MutateThread => "mutate thread",
            Self::MutateProject => "mutate project",
            Self::MutateSettings => "mutate settings",
            Self::MutateScheduledTask => "mutate scheduled task",
            Self::MutateLink => "mutate link",
            Self::RunSetupScript => "run setup script",
            Self::RunWorktreeLayoutCommand => "run worktree layout command",
        }
    }

    /// Whether the operation is allowed to change a thread only with the same origin.
    pub const fn needs_same_origin(self) -> bool {
        matches!(self, Self::MutateThread)
    }

    /// Whether the operation is outside what a fenced caller may reach at all.
    pub const fn is_out_of_reach(self) -> bool {
        matches!(
            self,
            Self::MutateProject
                | Self::MutateSettings
                | Self::MutateScheduledTask
                | Self::MutateLink
        )
    }

    /// Whether the operation runs on this machine as the server's OS user.
    pub const fn is_host_command(self) -> bool {
        matches!(self, Self::RunSetupScript | Self::RunWorktreeLayoutCommand)
    }
}

/// What a fence decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FenceDecision {
    /// The operation may run.
    Allow,
    /// The operation is skipped rather than refused, as setup scripts are for fenced work.
    Skip,
}

impl FenceDecision {
    /// Whether the operation was allowed.
    pub const fn is_allowed(self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// Enforces the fence, or says the operation is skipped.
///
/// `link_origin` is the stamp of the caller's own work, `target_thread_origin` the stamp of the
/// thread it wants to change. A caller with no stamp is local work and is not fenced.
pub fn enforce_link_origin_fence(
    link_origin: Option<&LinkOrigin>,
    target_thread_origin: Option<&LinkOrigin>,
    is_full_access: bool,
    operation: FencedOperation,
) -> RuntimeResult<FenceDecision> {
    let Some(origin) = link_origin else {
        return Ok(FenceDecision::Allow);
    };
    if is_full_access {
        return Ok(FenceDecision::Allow);
    }
    if operation.is_host_command() {
        // A fenced launch gets neither the setup script nor the layout commands.
        return Ok(FenceDecision::Skip);
    }
    if operation.is_out_of_reach() {
        return Err(RuntimeError::Forbidden(format!(
            "a non-full-access peer link cannot {}",
            operation.as_str()
        )));
    }
    if operation.needs_same_origin() {
        return match target_thread_origin {
            Some(target) if target == origin => Ok(FenceDecision::Allow),
            Some(_) => Err(RuntimeError::Forbidden(
                "a non-full-access peer link can only change threads it started".to_owned(),
            )),
            None => Err(RuntimeError::Forbidden(
                "a non-full-access peer link cannot change a thread it did not start".to_owned(),
            )),
        };
    }
    Ok(FenceDecision::Allow)
}
