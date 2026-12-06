//! In-process host and process resource monitor with mandatory CLI secret redaction.

pub mod redaction;

use std::collections::{HashSet, VecDeque};
use std::ffi::OsStr;
use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub use redaction::{REDACTED, redact_process_argv, redact_process_command};

/// Point-in-time host CPU, memory, and process-count snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostResourceSnapshot {
    /// UTC timestamp when the sample was recorded.
    pub sampled_at: DateTime<Utc>,
    /// Aggregate host CPU utilization percentage (`0.0..=100.0`).
    pub cpu_usage_percent: f32,
    /// Total physical host memory in bytes.
    pub total_memory_bytes: u64,
    /// Used physical host memory in bytes.
    pub used_memory_bytes: u64,
    /// Total number of processes observed on the host.
    pub process_count: usize,
}

/// Point-in-time sample for a single OS process with raw CLI arguments omitted from diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessResourceSample {
    /// Operating system process identifier.
    pub pid: u32,
    /// Parent process identifier, if reported by the OS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_pid: Option<u32>,
    /// Process short name (redacted).
    pub name: String,
    /// Fixed process label (`name`, or a known provider group for JS script runtimes) with raw
    /// command-line arguments omitted.
    pub command: String,
    /// Resident set size (RSS) memory usage in bytes.
    pub rss_bytes: u64,
    /// Process CPU utilization percentage.
    pub cpu_percent: f32,
}

const SCRIPT_RUNTIMES: [&str; 3] = ["node", "bun", "deno"];
const SCRIPT_PROVIDER_LABELS: [&str; 6] = [
    "codex",
    "claude",
    "cursor",
    "opencode",
    "grok",
    "antigravity",
];

fn is_script_runtime(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    SCRIPT_RUNTIMES.contains(&stem)
}

fn match_provider_label(haystack_lower: &str) -> Option<&'static str> {
    SCRIPT_PROVIDER_LABELS.into_iter().find(|provider| {
        haystack_lower.contains(*provider)
            || (*provider == "antigravity" && haystack_lower.contains("gemini"))
    })
}

/// Derives a fixed provider label for script-hosted agent CLIs (`node`, `bun`, `deno`), returning
/// `None` for non-script processes so raw CLI arguments are never exposed in diagnostics.
#[must_use]
pub fn script_provider_label<S: AsRef<OsStr>>(name: &str, args: &[S]) -> Option<&'static str> {
    if !is_script_runtime(name) {
        return None;
    }
    let lowered: Vec<String> = args
        .iter()
        .map(|arg| arg.as_ref().to_string_lossy().to_ascii_lowercase())
        .collect();
    SCRIPT_PROVIDER_LABELS.into_iter().find(|provider| {
        lowered.iter().any(|arg| {
            arg.contains(*provider) || (*provider == "antigravity" && arg.contains("gemini"))
        })
    })
}

/// Computes the argument-free diagnostic command label for a process from its name and argv.
#[must_use]
pub fn diagnostic_process_command<S: AsRef<OsStr>>(name: &str, args: &[S]) -> String {
    script_provider_label(name, args).map_or_else(|| name.to_owned(), str::to_owned)
}

/// Sanitizes a command string reported by an external monitor so diagnostics expose only the
/// process name or a fixed provider group label—never raw process arguments.
#[must_use]
pub fn sanitize_diagnostic_command(name: &str, command: &str) -> String {
    if is_script_runtime(name) {
        match_provider_label(&command.to_ascii_lowercase())
            .map_or_else(|| name.to_owned(), str::to_owned)
    } else {
        name.to_owned()
    }
}

fn process_sample_from_sysinfo(pid: u32, process: &Process) -> ProcessResourceSample {
    let raw_name = process.name().to_string_lossy();
    let name = redact_process_command(&raw_name);
    // Derive fixed labels in-place so snapshots and exported diagnostics never hold raw argv.
    let command = diagnostic_process_command(&name, process.cmd());

    ProcessResourceSample {
        pid,
        parent_pid: process.parent().map(Pid::as_u32),
        name,
        command,
        rss_bytes: process.memory(),
        cpu_percent: process.cpu_usage(),
    }
}

/// In-process resource monitor built on `sysinfo` 0.39.
///
/// Every sampled process command line is unconditionally passed through
/// [`redact_process_command`] / [`redact_process_argv`] so secrets never leave the monitor.
pub struct ResourceMonitor {
    system: System,
}

impl fmt::Debug for ResourceMonitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResourceMonitor")
            .field("tracked_processes", &self.system.processes().len())
            .finish()
    }
}

impl Default for ResourceMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceMonitor {
    /// Initializes the underlying `sysinfo::System` with a full baseline snapshot.
    pub fn new() -> Self {
        Self {
            system: System::new_all(),
        }
    }

    /// Samples aggregate host CPU usage, physical memory usage, and process count.
    pub fn sample_host(&mut self) -> HostResourceSnapshot {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().without_tasks(),
        );

        HostResourceSnapshot {
            sampled_at: Utc::now(),
            cpu_usage_percent: self.system.global_cpu_usage(),
            total_memory_bytes: self.system.total_memory(),
            used_memory_bytes: self.system.used_memory(),
            process_count: self.system.processes().len(),
        }
    }

    /// Samples resource usage and redacted command lines for the specified process IDs.
    ///
    /// Missing or exited PIDs are omitted; duplicate input PIDs are returned once in caller order.
    pub fn sample_processes(&mut self, pids: &[u32]) -> Vec<ProcessResourceSample> {
        if pids.is_empty() {
            return Vec::new();
        }

        let mut unique_pids = Vec::with_capacity(pids.len());
        let mut seen = HashSet::with_capacity(pids.len());
        for &pid in pids {
            if seen.insert(pid) {
                unique_pids.push(pid);
            }
        }

        let sysinfo_pids: Vec<Pid> = unique_pids.iter().copied().map(Pid::from_u32).collect();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&sysinfo_pids),
            true,
            ProcessRefreshKind::nothing()
                .with_memory()
                .with_cpu()
                .with_cmd(UpdateKind::Always)
                .without_tasks(),
        );

        let mut samples = Vec::with_capacity(unique_pids.len());
        for pid_u32 in unique_pids {
            if let Some(process) = self.system.process(Pid::from_u32(pid_u32)) {
                samples.push(process_sample_from_sysinfo(pid_u32, process));
            }
        }
        samples
    }

    /// Samples all visible host processes with redacted command lines, sorted by PID.
    pub fn sample_all_processes(&mut self) -> Vec<ProcessResourceSample> {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_memory()
                .with_cpu()
                .with_cmd(UpdateKind::OnlyIfNotSet)
                .without_tasks(),
        );

        let mut samples: Vec<ProcessResourceSample> = self
            .system
            .processes()
            .iter()
            .map(|(pid, process)| process_sample_from_sysinfo(pid.as_u32(), process))
            .collect();
        samples.sort_by_key(|sample| sample.pid);
        samples
    }
}

/// Bounded FIFO ring buffer of recent [`HostResourceSnapshot`] samples.
#[derive(Debug, Clone)]
pub struct ResourceHistory {
    capacity: usize,
    snapshots: VecDeque<HostResourceSnapshot>,
}

impl ResourceHistory {
    /// Creates a ring buffer retaining at most `capacity` host snapshots.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            snapshots: VecDeque::with_capacity(capacity),
        }
    }

    /// Appends `snapshot`, evicting the oldest snapshot when at capacity.
    pub fn record(&mut self, snapshot: HostResourceSnapshot) {
        if self.capacity == 0 {
            return;
        }
        while self.snapshots.len() >= self.capacity {
            self.snapshots.pop_front();
        }
        self.snapshots.push_back(snapshot);
    }

    /// Returns the most recently recorded snapshot, if any.
    pub fn latest(&self) -> Option<&HostResourceSnapshot> {
        self.snapshots.back()
    }

    /// Returns all retained snapshots ordered oldest to newest.
    pub fn snapshots(&self) -> &VecDeque<HostResourceSnapshot> {
        &self.snapshots
    }

    /// Returns the maximum number of snapshots retained.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the current number of retained snapshots.
    pub fn len(&self) -> usize {
        self.snapshots.len()
    }

    /// Returns `true` when no snapshots are retained.
    pub fn is_empty(&self) -> bool {
        self.snapshots.is_empty()
    }

    /// Clears all retained snapshots.
    pub fn clear(&mut self) {
        self.snapshots.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_omit_raw_process_arguments_and_keep_fixed_provider_labels() {
        let claude_argv = [
            "node",
            "/opt/node_modules/@anthropic-ai/claude-code/cli.js",
            "--prompt",
            "sensitive repository details",
            "--token",
            "sk-secret-value",
        ];
        assert_eq!(
            script_provider_label("node.exe", &claude_argv),
            Some("claude")
        );
        assert_eq!(
            diagnostic_process_command("node.exe", &claude_argv),
            "claude"
        );

        let generic_node_argv = ["node", "/private/customer/app.js", "--secret-flag=abc"];
        assert_eq!(
            diagnostic_process_command("node", &generic_node_argv),
            "node"
        );

        let shell_argv = ["sh", "-c", "claude --api-key super-secret /home/alice/repo"];
        assert_eq!(script_provider_label("sh", &shell_argv), None);
        assert_eq!(diagnostic_process_command("sh", &shell_argv), "sh");

        assert_eq!(
            sanitize_diagnostic_command(
                "bun",
                "bun /Users/dev/gemini-cli/index.js --password hunter2"
            ),
            "antigravity"
        );
        assert_eq!(
            sanitize_diagnostic_command("git", "git clone https://internal.corp/secret.git"),
            "git"
        );
    }
}
