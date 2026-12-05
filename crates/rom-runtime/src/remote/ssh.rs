//! SSH tunnel descriptors and remote server ownership policy.
//!
//! Access and process ownership are separate: an SSH tunnel always closes its own local port
//! forward on disconnect, while the remote Romulus server is stopped **only** if this launcher
//! started it (`started_by_launcher == true`). A server discovered already running (or started by
//! another launcher) must outlive client disconnects.

use serde::{Deserialize, Serialize};

use crate::error::{RuntimeError, RuntimeResult};

use super::endpoint::ShareableEndpoint;

/// Standard OpenSSH port used when a target omits an explicit port.
pub const DEFAULT_SSH_PORT: u16 = 22;

/// Default loopback port the remote Romulus server binds on the remote host.
pub const DEFAULT_REMOTE_SERVER_PORT: u16 = 3773;

/// Whether the remote Romulus server was started by this launcher or discovered already running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RemoteServerOwnership {
    /// Started by this launcher for the tunnel; disconnect cleanup stops it.
    StartedByLauncher,
    /// Discovered already running (or owned by another launcher); disconnect cleanup leaves it up.
    DiscoveredExisting,
}

impl RemoteServerOwnership {
    /// Converts the `started_by_launcher` flag into a typed ownership state.
    pub const fn from_started_by_launcher(started_by_launcher: bool) -> Self {
        if started_by_launcher {
            Self::StartedByLauncher
        } else {
            Self::DiscoveredExisting
        }
    }

    /// True when this launcher started the remote server.
    pub const fn started_by_launcher(self) -> bool {
        matches!(self, Self::StartedByLauncher)
    }

    /// True when disconnect cleanup is permitted to stop the remote server.
    pub const fn should_stop_on_cleanup(self) -> bool {
        self.started_by_launcher()
    }
}

/// Describes one active SSH loopback-forwarded tunnel to a remote Romulus server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelDescriptor {
    /// Remote SSH host name or address (never starts with `-`, never contains whitespace).
    pub host: String,
    /// Optional SSH login username.
    pub user: Option<String>,
    /// Remote SSH daemon port (defaults to [`DEFAULT_SSH_PORT`]).
    pub ssh_port: u16,
    /// Local loopback port forwarded by `ssh -L`.
    pub local_port: u16,
    /// Remote loopback port the Romulus server listens on.
    pub remote_port: u16,
    /// True only when this launcher started the remote server process.
    pub started_by_launcher: bool,
    /// Remote server PID recorded at launch, when known.
    pub remote_pid: Option<u32>,
    /// Identifier of the launcher instance that started the remote server, when known.
    pub launcher_id: Option<String>,
}

impl SshTunnelDescriptor {
    /// Validates and builds an SSH tunnel descriptor.
    pub fn new(
        host: impl Into<String>,
        local_port: u16,
        remote_port: u16,
        started_by_launcher: bool,
    ) -> RuntimeResult<Self> {
        let host = validate_ssh_token(&host.into(), "SSH host")?;
        if local_port == 0 {
            return Err(RuntimeError::InvalidInput(
                "an SSH tunnel requires a non-zero local port".to_owned(),
            ));
        }
        if remote_port == 0 {
            return Err(RuntimeError::InvalidInput(
                "an SSH tunnel requires a non-zero remote port".to_owned(),
            ));
        }
        Ok(Self {
            host,
            user: None,
            ssh_port: DEFAULT_SSH_PORT,
            local_port,
            remote_port,
            started_by_launcher,
            remote_pid: None,
            launcher_id: None,
        })
    }

    /// Sets the SSH login username, rejecting empty values, whitespace, and option-like prefixes.
    pub fn with_user(mut self, user: impl Into<String>) -> RuntimeResult<Self> {
        self.user = Some(validate_ssh_token(&user.into(), "SSH user")?);
        Ok(self)
    }

    /// Overrides the remote SSH port.
    pub fn with_ssh_port(mut self, ssh_port: u16) -> RuntimeResult<Self> {
        if ssh_port == 0 {
            return Err(RuntimeError::InvalidInput(
                "an SSH port must be non-zero".to_owned(),
            ));
        }
        self.ssh_port = ssh_port;
        Ok(self)
    }

    /// Records the PID of the remote server process.
    #[must_use]
    pub fn with_remote_pid(mut self, pid: u32) -> Self {
        self.remote_pid = Some(pid);
        self
    }

    /// Records the launcher identity that started the remote server.
    #[must_use]
    pub fn with_launcher_id(mut self, launcher_id: impl Into<String>) -> Self {
        let trimmed = launcher_id.into().trim().to_owned();
        if !trimmed.is_empty() {
            self.launcher_id = Some(trimmed);
        }
        self
    }

    /// The typed ownership state of the remote server.
    pub const fn ownership(&self) -> RemoteServerOwnership {
        RemoteServerOwnership::from_started_by_launcher(self.started_by_launcher)
    }

    /// Whether disconnect cleanup may stop the remote server.
    pub const fn should_stop_remote_server(&self) -> bool {
        self.started_by_launcher
    }

    /// Whether disconnect cleanup by `caller_launcher_id` may stop the remote server.
    ///
    /// A server started by a different launcher is treated as borrowed and left running.
    pub fn should_stop_for_launcher(&self, caller_launcher_id: Option<&str>) -> bool {
        if !self.started_by_launcher {
            return false;
        }
        match (
            self.launcher_id.as_deref(),
            caller_launcher_id
                .map(str::trim)
                .filter(|id| !id.is_empty()),
        ) {
            (Some(owner), Some(caller)) => owner == caller,
            (Some(_), None) => false,
            (None, _) => true,
        }
    }

    /// Computes the disconnect cleanup plan for this tunnel.
    pub fn cleanup_plan(&self) -> SshCleanupPlan {
        SshCleanupPlan::for_descriptor(self, self.should_stop_remote_server())
    }

    /// Computes the disconnect cleanup plan for a specific calling launcher instance.
    pub fn cleanup_plan_for_launcher(&self, caller_launcher_id: Option<&str>) -> SshCleanupPlan {
        SshCleanupPlan::for_descriptor(self, self.should_stop_for_launcher(caller_launcher_id))
    }

    /// The local loopback endpoint clients connect to through this tunnel.
    pub fn local_endpoint(&self) -> RuntimeResult<ShareableEndpoint> {
        ShareableEndpoint::for_loopback(self.local_port)
    }

    /// Safe `ssh` arguments that forward `127.0.0.1:<local_port>` to `127.0.0.1:<remote_port>`.
    pub fn ssh_forward_args(&self) -> Vec<String> {
        let destination = match self.user.as_deref() {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        };
        vec![
            "-N".to_owned(),
            "-T".to_owned(),
            "-o".to_owned(),
            "ExitOnForwardFailure=yes".to_owned(),
            "-L".to_owned(),
            format!(
                "127.0.0.1:{}:127.0.0.1:{}",
                self.local_port, self.remote_port
            ),
            "-p".to_owned(),
            self.ssh_port.to_string(),
            "--".to_owned(),
            destination,
        ]
    }
}

/// Actions disconnect cleanup must take for an SSH tunnel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshCleanupPlan {
    /// Always true: the local `ssh -L` port forward process is closed on disconnect.
    pub close_local_tunnel: bool,
    /// True **only** when the launcher owns the remote server; false for discovered servers.
    pub stop_remote_server: bool,
    /// Remote PID to stop, populated only when `stop_remote_server` is true.
    pub remote_pid: Option<u32>,
}

impl SshCleanupPlan {
    fn for_descriptor(descriptor: &SshTunnelDescriptor, stop_remote_server: bool) -> Self {
        Self {
            close_local_tunnel: true,
            stop_remote_server,
            remote_pid: if stop_remote_server {
                descriptor.remote_pid
            } else {
                None
            },
        }
    }

    /// True when the remote Romulus server will be left running after disconnect.
    pub const fn leaves_remote_server_running(&self) -> bool {
        !self.stop_remote_server
    }
}

fn validate_ssh_token(raw: &str, field: &str) -> RuntimeResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(RuntimeError::InvalidInput(format!(
            "{field} cannot be empty"
        )));
    }
    if trimmed.starts_with('-') {
        return Err(RuntimeError::InvalidInput(format!(
            "{field} cannot start with `-`"
        )));
    }
    if trimmed
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(RuntimeError::InvalidInput(format!(
            "{field} cannot contain whitespace or control characters"
        )));
    }
    Ok(trimmed.to_owned())
}
