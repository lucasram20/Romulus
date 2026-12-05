//! In-process host and process resource monitor with mandatory CLI secret redaction.

pub mod redaction;

use std::collections::{HashSet, VecDeque};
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

/// Point-in-time sample for a single OS process with its command line strictly redacted.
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
    /// Full command line after mandatory [`redact_process_command`] sanitization.
    pub command: String,
    /// Resident set size (RSS) memory usage in bytes.
    pub rss_bytes: u64,
    /// Process CPU utilization percentage.
    pub cpu_percent: f32,
}

fn process_sample_from_sysinfo(pid: u32, process: &Process) -> ProcessResourceSample {
    let raw_name = process.name().to_string_lossy();
    let name = redact_process_command(&raw_name);
    let cmd = process.cmd();
    let command = if cmd.is_empty() {
        name.clone()
    } else {
        redact_process_argv(cmd)
    };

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
