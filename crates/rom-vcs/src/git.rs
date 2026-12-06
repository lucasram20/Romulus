//! Async Git execution: one non-interactive process runner plus the operations Romulus needs.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::error::GitError;

/// How long one Git process may run before it is killed.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
/// How much of one stream is kept before the rest is drained and dropped.
const DEFAULT_MAX_OUTPUT_BYTES: usize = 32 * 1024 * 1024;
/// Minimum interval between background fetch repack checks for one repository (1 hour).
pub const FETCHED_OBJECTS_REPACK_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Cooldown after a failed background repack, matching Git's `gc.logExpiry` (1 day).
pub const FETCHED_OBJECTS_REPACK_FAILURE_COOLDOWN: Duration = Duration::from_secs(24 * 60 * 60);
/// Upper bound for one geometric repack or `git gc --auto` hygiene run (5 minutes).
pub const FETCHED_OBJECTS_REPACK_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Packfile count threshold matching Git's default `gc.autoPackLimit`.
pub const FETCHED_OBJECTS_PACK_LIMIT: u64 = 50;
/// Loose object count threshold matching Git's default `gc.auto`.
pub const FETCHED_OBJECTS_LOOSE_LIMIT: u64 = 6_700;
/// Maximum tracked repositories in [`FetchMaintenanceScheduler`].
pub const FETCH_MAINTENANCE_CACHE_CAPACITY: usize = 256;

/// Parsed object-store counters from `git count-objects -v`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitObjectCounts {
    pub packs: u64,
    pub loose: u64,
}

impl GitObjectCounts {
    /// Parses `git count-objects -v` stdout into pack and loose-object counts.
    #[must_use]
    pub fn parse(stdout: &str) -> Self {
        let mut counts = Self::default();
        for line in stdout.lines() {
            if let Some(raw) = line.strip_prefix("packs:")
                && let Ok(val) = raw.trim().parse::<u64>()
            {
                counts.packs = val;
            } else if let Some(raw) = line.strip_prefix("count:")
                && let Ok(val) = raw.trim().parse::<u64>()
            {
                counts.loose = val;
            }
        }
        counts
    }

    /// True when either packfiles or loose objects exceed Git's auto-hygiene limits.
    #[must_use]
    pub const fn needs_repack(self) -> bool {
        self.packs > FETCHED_OBJECTS_PACK_LIMIT || self.loose > FETCHED_OBJECTS_LOOSE_LIMIT
    }
}

/// Parses `git --version` output into `(major, minor)`.
#[must_use]
pub fn parse_git_version(stdout: &str) -> Option<(u32, u32)> {
    let token = stdout
        .split_whitespace()
        .find(|part| part.chars().next().is_some_and(|c| c.is_ascii_digit()))?;
    let mut parts = token.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse::<u32>()
        .ok()?;
    Some((major, minor))
}

/// Bounded per-repository cooldown tracker for background fetch object hygiene.
#[derive(Debug, Default)]
pub struct FetchMaintenanceScheduler {
    not_before: HashMap<PathBuf, Instant>,
    capacity: usize,
}

impl FetchMaintenanceScheduler {
    /// Creates a scheduler with [`FETCH_MAINTENANCE_CACHE_CAPACITY`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(FETCH_MAINTENANCE_CACHE_CAPACITY)
    }

    /// Creates a scheduler with an explicit cache capacity.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            not_before: HashMap::new(),
            capacity: capacity.max(1),
        }
    }

    /// Claims a hygiene slot for `git_common_dir` when due, deferring the next check by
    /// [`FETCHED_OBJECTS_REPACK_INTERVAL`].
    pub fn claim_due(&mut self, git_common_dir: &Path, now: Instant) -> bool {
        if let Some(&deadline) = self.not_before.get(git_common_dir)
            && now < deadline
        {
            return false;
        }
        self.defer(git_common_dir, now, FETCHED_OBJECTS_REPACK_INTERVAL);
        true
    }

    /// Backs off after a failed repack so repeated polls do not leave broken temporary packs.
    pub fn record_failure(&mut self, git_common_dir: &Path, now: Instant) {
        self.defer(git_common_dir, now, FETCHED_OBJECTS_REPACK_FAILURE_COOLDOWN);
    }

    fn defer(&mut self, git_common_dir: &Path, now: Instant, delay: Duration) {
        self.not_before
            .insert(git_common_dir.to_path_buf(), now + delay);
        while self.not_before.len() > self.capacity {
            let oldest = self
                .not_before
                .iter()
                .min_by_key(|(_, deadline)| **deadline)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => {
                    self.not_before.remove(&key);
                }
                None => break,
            }
        }
    }
}

/// Identity on checkpoint commits, so capture never depends on the user's Git config.
pub(crate) const CHECKPOINT_IDENTITY_NAME: &str = "Romulus";
/// See [`CHECKPOINT_IDENTITY_NAME`].
pub(crate) const CHECKPOINT_IDENTITY_EMAIL: &str = "checkpoints@romulus.invalid";

/// The outcome of one Git process, with both streams decoded lossily.
#[derive(Debug, Clone)]
pub struct GitOutput {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
    /// Stderr or stdout hit [`GitClient`]'s output limit, so the text may end mid-record.
    pub truncated: bool,
}

impl GitOutput {
    /// The exit code, or `None` when a signal ended the process.
    pub fn code(&self) -> Option<i32> {
        self.status.code()
    }

    /// Whether the process exited zero.
    pub fn success(&self) -> bool {
        self.status.success()
    }

    /// Stdout without leading or trailing whitespace.
    pub fn stdout_trimmed(&self) -> &str {
        self.stdout.trim()
    }

    /// Stderr without leading or trailing whitespace.
    pub fn stderr_trimmed(&self) -> &str {
        self.stderr.trim()
    }
}

/// One Git invocation: arguments, extra environment, optional stdin, and exit policy.
#[derive(Debug, Clone, Default)]
pub struct GitInvocation {
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    stdin: Option<Vec<u8>>,
    allow_nonzero_exit: bool,
}

impl GitInvocation {
    /// Starts an invocation with `args`.
    pub fn new<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        Self {
            args: args.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// Appends one argument.
    #[must_use]
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Appends several arguments.
    #[must_use]
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Sets one environment variable for this process only.
    #[must_use]
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Writes `bytes` to the process's stdin, then closes it.
    #[must_use]
    pub fn stdin(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(bytes.into());
        self
    }

    /// Returns a non-zero exit as output instead of an error.
    #[must_use]
    pub fn allow_nonzero_exit(mut self) -> Self {
        self.allow_nonzero_exit = true;
        self
    }

    /// The arguments this invocation runs with.
    pub fn arguments(&self) -> &[OsString] {
        &self.args
    }
}

/// Runs `git` without ever waiting for a terminal, a pager, or a translated message.
#[derive(Debug, Clone)]
pub struct GitClient {
    executable: OsString,
    timeout: Duration,
    max_output_bytes: usize,
}

impl Default for GitClient {
    fn default() -> Self {
        Self::new()
    }
}

impl GitClient {
    /// Uses the `git` on `PATH`.
    pub fn new() -> Self {
        Self {
            executable: OsString::from("git"),
            timeout: DEFAULT_TIMEOUT,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }

    /// Uses a specific `git` binary.
    pub fn with_executable(executable: impl Into<OsString>) -> Self {
        Self {
            executable: executable.into(),
            ..Self::new()
        }
    }

    /// Replaces the per-process time limit.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Replaces how much of each stream is kept.
    #[must_use]
    pub fn with_max_output_bytes(mut self, max_output_bytes: usize) -> Self {
        self.max_output_bytes = max_output_bytes;
        self
    }

    /// The binary this client runs.
    pub fn executable(&self) -> &OsStr {
        &self.executable
    }

    /// Runs `git <args>` in `cwd`.
    pub async fn run(
        &self,
        cwd: &Path,
        operation: &'static str,
        args: &[&str],
    ) -> Result<GitOutput, GitError> {
        self.invoke(cwd, operation, &GitInvocation::new(args.iter().copied()))
            .await
    }

    /// Runs one prepared invocation in `cwd`.
    pub async fn invoke(
        &self,
        cwd: &Path,
        operation: &'static str,
        invocation: &GitInvocation,
    ) -> Result<GitOutput, GitError> {
        if !cwd.is_dir() {
            return Err(GitError::Io {
                operation,
                path: cwd.to_path_buf(),
                source: std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "the working directory does not exist",
                ),
            });
        }

        let mut command = Command::new(&self.executable);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
            .current_dir(cwd)
            .args(&invocation.args)
            .stdin(if invocation.stdin.is_some() {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_PAGER", "cat")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_ASKPASS", "")
            .env("LC_ALL", "C");
        for (key, value) in &invocation.env {
            command.env(key, value);
        }

        let mut child = command.spawn().map_err(|source| GitError::Spawn {
            operation,
            cwd: cwd.to_path_buf(),
            source,
        })?;

        if let Some(bytes) = &invocation.stdin {
            let mut stdin = child.stdin.take().ok_or_else(|| GitError::Spawn {
                operation,
                cwd: cwd.to_path_buf(),
                source: std::io::Error::other("stdin was not piped"),
            })?;
            stdin
                .write_all(bytes)
                .await
                .map_err(|source| GitError::Spawn {
                    operation,
                    cwd: cwd.to_path_buf(),
                    source,
                })?;
            stdin.shutdown().await.map_err(|source| GitError::Spawn {
                operation,
                cwd: cwd.to_path_buf(),
                source,
            })?;
        }

        let read = drain(&mut child, self.max_output_bytes);
        let limit = self.timeout;
        let outcome = tokio::time::timeout(limit, read)
            .await
            .map_err(|_| GitError::Timeout {
                operation,
                cwd: cwd.to_path_buf(),
                seconds: limit.as_secs(),
            })?;

        let (stdout, stderr, status, truncated) = outcome.map_err(|source| GitError::Spawn {
            operation,
            cwd: cwd.to_path_buf(),
            source,
        })?;

        let output = GitOutput {
            status,
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            truncated,
        };

        if !output.success() && !invocation.allow_nonzero_exit {
            return Err(GitError::Command {
                operation,
                cwd: cwd.to_path_buf(),
                exit_code: output.code(),
                detail: command_detail(&output),
            });
        }

        Ok(output)
    }

    /// Creates a repository at `path`, with `initial_branch` as its unborn branch.
    pub async fn init(
        &self,
        path: &Path,
        initial_branch: Option<&str>,
    ) -> Result<GitOutput, GitError> {
        let mut invocation = GitInvocation::new(["init"]);
        if let Some(branch) = initial_branch {
            invocation = invocation.args(["-b", branch]);
        }
        invocation = invocation.arg(".");
        self.invoke(path, "init", &invocation).await
    }

    /// Reads branch, upstream, ahead/behind, change counts, and HEAD in one process.
    pub async fn status(&self, cwd: &Path) -> Result<GitStatus, GitError> {
        let output = self
            .run(
                cwd,
                "status",
                &[
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "--untracked-files=normal",
                    "-z",
                ],
            )
            .await?;
        Ok(GitStatus::parse(&output.stdout))
    }

    /// Lists local branches, remote-tracking branches, and tags.
    pub async fn list_refs(&self, cwd: &Path) -> Result<Vec<GitRef>, GitError> {
        let output = self
            .run(
                cwd,
                "list_refs",
                &[
                    "for-each-ref",
                    "--format=%(refname)%00%(objectname)%00%(upstream)%00%(HEAD)%00%(symref)",
                    "refs/heads",
                    "refs/remotes",
                    "refs/tags",
                ],
            )
            .await?;
        let parsed = parse_refs(&output.stdout);
        Ok(mark_default_refs(parsed.refs, &parsed.symrefs))
    }

    /// Creates a branch, pointing at `start_point` or at the current HEAD.
    pub async fn create_ref(
        &self,
        cwd: &Path,
        request: &CreateRefRequest,
    ) -> Result<GitOutput, GitError> {
        validate_ref_name(&request.name)?;
        let mut invocation = GitInvocation::new(["branch"]);
        if request.force {
            invocation = invocation.arg("--force");
        }
        invocation = invocation.arg(&request.name);
        if let Some(start) = &request.start_point {
            invocation = invocation.arg(start);
        }
        self.invoke(cwd, "create_ref", &invocation).await
    }

    /// Switches the working tree to another ref, optionally creating it first.
    pub async fn switch_ref(
        &self,
        cwd: &Path,
        request: &SwitchRefRequest,
    ) -> Result<GitOutput, GitError> {
        validate_ref_name(&request.name)?;
        let mut invocation = GitInvocation::new(["switch"]);
        if request.force {
            invocation = invocation.arg("--force");
        }
        if request.create {
            invocation = invocation.args(["--create", request.name.as_str()]);
            if let Some(start) = &request.start_point {
                invocation = invocation.arg(start);
            }
        } else {
            if request.start_point.is_some() {
                // Without --create the start point only applies to --detach.
                return Err(GitError::InvalidRef {
                    refname: request.name.clone(),
                    reason: "a start point needs create or detach",
                });
            }
            invocation = invocation.arg(&request.name);
        }
        self.invoke(cwd, "switch_ref", &invocation).await
    }

    /// Detaches HEAD at `target`.
    pub async fn switch_detached(&self, cwd: &Path, target: &str) -> Result<GitOutput, GitError> {
        self.run(cwd, "switch_detached", &["switch", "--detach", target])
            .await
    }

    /// Fetches and integrates the upstream branch.
    pub async fn pull(&self, cwd: &Path, request: &PullInput) -> Result<GitOutput, GitError> {
        let mut invocation = GitInvocation::new(["pull"]);
        if request.ff_only {
            invocation = invocation.arg("--ff-only");
        } else if request.rebase {
            invocation = invocation.arg("--rebase");
        }
        if request.prune {
            invocation = invocation.arg("--prune");
        }
        if let Some(remote) = &request.remote {
            invocation = invocation.arg(remote);
            if let Some(branch) = &request.branch {
                invocation = invocation.arg(branch);
            }
        }
        self.invoke(cwd, "pull", &invocation).await
    }

    /// Counts packfiles and loose objects in the repository holding `cwd`.
    pub async fn count_objects(&self, cwd: &Path) -> Result<GitObjectCounts, GitError> {
        let output = self
            .run(cwd, "count_objects", &["count-objects", "-v"])
            .await?;
        Ok(GitObjectCounts::parse(&output.stdout))
    }

    /// Reads the installed Git `(major, minor)` version.
    pub async fn git_version(&self, cwd: &Path) -> Result<Option<(u32, u32)>, GitError> {
        let output = self.run(cwd, "git_version", &["--version"]).await?;
        Ok(parse_git_version(&output.stdout))
    }

    /// Runs bounded geometric repack (Git >= 2.41) or `git gc --auto` when fetched packs or loose
    /// objects exceed Git's auto thresholds, returning `true` when maintenance executed.
    pub async fn maintain_fetched_objects(&self, cwd: &Path) -> Result<bool, GitError> {
        let counts = self.count_objects(cwd).await?;
        if !counts.needs_repack() {
            return Ok(false);
        }
        let version = self.git_version(cwd).await.ok().flatten();
        let client = self.clone().with_timeout(FETCHED_OBJECTS_REPACK_TIMEOUT);
        if version.is_some_and(|(major, minor)| major > 2 || (major == 2 && minor >= 41)) {
            client
                .run(
                    cwd,
                    "repack_fetched_objects",
                    &["repack", "-d", "-l", "-q", "--geometric=2"],
                )
                .await?;
        } else {
            client
                .run(cwd, "gc_auto_fetched_objects", &["gc", "--auto", "--quiet"])
                .await?;
        }
        Ok(true)
    }

    /// Performs a non-interactive background fetch followed by bounded object hygiene when due.
    pub async fn background_fetch_with_hygiene(
        &self,
        cwd: &Path,
        remote: Option<&str>,
        scheduler: &mut FetchMaintenanceScheduler,
    ) -> Result<bool, GitError> {
        let mut invocation = GitInvocation::new(["fetch", "--no-auto-maintenance", "--prune"]);
        if let Some(remote) = remote {
            invocation = invocation.arg(remote);
        }
        self.invoke(cwd, "background_fetch", &invocation).await?;
        let git_dir = self.git_dir(cwd).await?;
        let now = Instant::now();
        if !scheduler.claim_due(&git_dir, now) {
            return Ok(false);
        }
        match self.maintain_fetched_objects(cwd).await {
            Ok(ran) => Ok(ran),
            Err(error) => {
                scheduler.record_failure(&git_dir, Instant::now());
                tracing::warn!(
                    target: "rom_vcs::git",
                    path = %git_dir.display(),
                    "background fetch object hygiene failed: {error}"
                );
                Ok(false)
            }
        }
    }

    /// Stages every change in the working tree, including deletions and new files.
    pub async fn stage_all(&self, cwd: &Path) -> Result<GitOutput, GitError> {
        self.run(cwd, "stage_all", &["add", "--all", "--", "."])
            .await
    }

    /// Commits what is staged, and reports whether a commit was written.
    pub async fn commit(
        &self,
        cwd: &Path,
        request: &CommitInput,
    ) -> Result<CommitOutcome, GitError> {
        if request.message.trim().is_empty() {
            return Err(GitError::Parse {
                operation: "commit",
                detail: "the commit message is empty".to_owned(),
            });
        }
        if !request.amend && !request.allow_empty {
            let staged = self
                .run(cwd, "commit", &["diff", "--cached", "--quiet"])
                .await;
            match staged {
                Ok(_) => {
                    return Ok(CommitOutcome {
                        created: false,
                        sha: None,
                        summary: "nothing staged to commit".to_owned(),
                    });
                }
                Err(GitError::Command {
                    exit_code: Some(1), ..
                }) => {}
                Err(error) => return Err(error),
            }
        }

        let mut invocation =
            GitInvocation::new(["commit", "--no-edit", "-m", request.message.as_str()]);
        if request.allow_empty {
            invocation = invocation.arg("--allow-empty");
        }
        if request.amend {
            invocation = invocation.arg("--amend");
        }
        if request.no_verify {
            invocation = invocation.arg("--no-verify");
        }
        if let Some(author) = &request.author {
            invocation = invocation
                .env("GIT_AUTHOR_NAME", &author.name)
                .env("GIT_AUTHOR_EMAIL", &author.email)
                .env("GIT_COMMITTER_NAME", &author.name)
                .env("GIT_COMMITTER_EMAIL", &author.email);
        }

        let output = self.invoke(cwd, "commit", &invocation).await?;
        let sha = self
            .rev_parse(cwd, "HEAD")
            .await
            .ok()
            .filter(|sha| !sha.is_empty());
        Ok(CommitOutcome {
            created: true,
            sha,
            summary: output.stdout_trimmed().to_owned(),
        })
    }

    /// Pushes a branch to a remote.
    pub async fn push(&self, cwd: &Path, request: &PushInput) -> Result<GitOutput, GitError> {
        let mut invocation = GitInvocation::new(["push"]);
        if request.set_upstream {
            invocation = invocation.arg("--set-upstream");
        }
        if request.force_with_lease {
            invocation = invocation.arg("--force-with-lease");
        }
        if request.tags {
            invocation = invocation.arg("--tags");
        }
        match (&request.remote, &request.branch) {
            (Some(remote), Some(branch)) => {
                invocation = invocation.args([remote.as_str(), branch.as_str()]);
            }
            (Some(remote), None) => {
                invocation = invocation.arg(remote);
            }
            (None, Some(branch)) => {
                invocation = invocation.args(["origin", branch.as_str()]);
            }
            (None, None) => {}
        }
        self.invoke(cwd, "push", &invocation).await
    }

    /// Reads commits newest first.
    pub async fn log_commits(
        &self,
        cwd: &Path,
        request: &LogInput,
    ) -> Result<Vec<GitCommit>, GitError> {
        let format = "--format=%H%x00%h%x00%an%x00%ae%x00%at%x00%ct%x00%s%x00%b%x1e";
        let max_count = format!("--max-count={}", request.limit);
        let skip = format!("--skip={}", request.skip);
        let mut invocation = GitInvocation::new(["log", format, max_count.as_str()]);
        if request.skip > 0 {
            invocation = invocation.arg(skip.as_str());
        }
        if let Some(reference) = &request.revision_range {
            invocation = invocation.arg(reference);
        }
        invocation = invocation.arg("--");
        if let Some(path) = &request.path {
            invocation = invocation.arg(path);
        }
        let output = self.invoke(cwd, "log_commits", &invocation).await?;
        Ok(parse_commits(&output.stdout))
    }

    /// Resolves a revision to a commit id.
    pub async fn rev_parse(&self, cwd: &Path, revision: &str) -> Result<String, GitError> {
        let output = self
            .run(cwd, "rev_parse", &["rev-parse", "--verify", revision])
            .await?;
        Ok(output.stdout_trimmed().to_owned())
    }

    /// Resolves `revision` to a commit id, or `None` when it does not exist.
    pub async fn try_rev_parse(
        &self,
        cwd: &Path,
        revision: &str,
    ) -> Result<Option<String>, GitError> {
        let output = self
            .invoke(
                cwd,
                "try_rev_parse",
                &GitInvocation::new(["rev-parse", "--verify", "--quiet", revision])
                    .allow_nonzero_exit(),
            )
            .await?;
        if !output.success() {
            return Ok(None);
        }
        let sha = output.stdout_trimmed();
        Ok((!sha.is_empty()).then(|| sha.to_owned()))
    }

    /// Resolves any reference, including hidden checkpoint refs, to a commit id.
    pub async fn resolve_ref(&self, cwd: &Path, refname: &str) -> Result<Option<String>, GitError> {
        self.try_rev_parse(cwd, &format!("{refname}^{{commit}}"))
            .await
    }

    /// Points `refname` at `target`, optionally only when it still holds `expected`.
    pub async fn update_ref(
        &self,
        cwd: &Path,
        refname: &str,
        target: Option<&str>,
        expected: Option<&str>,
    ) -> Result<GitOutput, GitError> {
        validate_ref_name(refname)?;
        let mut invocation = GitInvocation::new(["update-ref"]);
        match target {
            Some(target) => {
                invocation = invocation.args(["-m", "romulus checkpoint", refname, target]);
                if let Some(expected) = expected {
                    invocation = invocation.arg(expected);
                }
            }
            None => {
                invocation = invocation.args(["--delete", refname]);
                if let Some(expected) = expected {
                    invocation = invocation.arg(expected);
                }
            }
        }
        self.invoke(cwd, "update_ref", &invocation).await
    }

    /// Reads a single configuration value.
    pub async fn config_get(&self, cwd: &Path, key: &str) -> Result<Option<String>, GitError> {
        let output = self
            .invoke(
                cwd,
                "config_get",
                &GitInvocation::new(["config", "--get", key]).allow_nonzero_exit(),
            )
            .await?;
        if !output.success() {
            return Ok(None);
        }
        let value = output.stdout_trimmed();
        Ok((!value.is_empty()).then(|| value.to_owned()))
    }

    /// Writes a configuration value into the repository's own config.
    pub async fn config_set(
        &self,
        cwd: &Path,
        key: &str,
        value: &str,
    ) -> Result<GitOutput, GitError> {
        self.run(cwd, "config_set", &["config", key, value]).await
    }

    /// The absolute Git directory of the repository holding `cwd`.
    pub async fn git_dir(&self, cwd: &Path) -> Result<PathBuf, GitError> {
        let output = self
            .run(cwd, "git_dir", &["rev-parse", "--absolute-git-dir"])
            .await?;
        Ok(canonicalize(Path::new(output.stdout_trimmed())))
    }

    /// The working tree root holding `cwd`.
    pub async fn worktree_root(&self, cwd: &Path) -> Result<PathBuf, GitError> {
        let output = self
            .run(cwd, "worktree_root", &["rev-parse", "--show-toplevel"])
            .await?;
        let path = Path::new(output.stdout_trimmed());
        if path.as_os_str().is_empty() {
            return Err(GitError::NotARepository {
                path: cwd.to_path_buf(),
            });
        }
        Ok(canonicalize(path))
    }

    /// Whether `cwd` is inside a Git repository at all.
    pub async fn is_repository(&self, cwd: &Path) -> bool {
        self.invoke(
            cwd,
            "is_repository",
            &GitInvocation::new(["rev-parse", "--git-dir"]).allow_nonzero_exit(),
        )
        .await
        .map(|output| output.success())
        .unwrap_or(false)
    }

    /// The repository's root, metadata directory, and normalized origin.
    pub async fn repository_identity(
        &self,
        cwd: &Path,
        remote: Option<&str>,
    ) -> Result<RepositoryIdentity, GitError> {
        let root_path = self.worktree_root(cwd).await?;
        let git_dir = self.git_dir(cwd).await.ok();
        let remotes = self.remotes(cwd).await?;
        let preferred = remote.unwrap_or("origin");
        let chosen = remotes
            .iter()
            .find(|entry| entry.name == preferred)
            .or_else(|| remotes.first());

        let (remote_name, remote_url) = match chosen {
            Some(entry) => (Some(entry.name.clone()), Some(entry.url.clone())),
            None => (None, None),
        };
        let location = remote_url.as_deref().and_then(RemoteLocation::parse);

        Ok(RepositoryIdentity {
            root_path,
            git_dir,
            remote_name,
            remote_url,
            normalized_remote_url: location.as_ref().map(|value| value.url.clone()),
            host: location.as_ref().map(|value| value.host.clone()),
            owner: location.as_ref().map(|value| value.owner.clone()),
            name: location.as_ref().map(|value| value.name.clone()),
        })
    }

    /// Every configured remote, in configuration order.
    pub async fn remotes(&self, cwd: &Path) -> Result<Vec<RemoteEntry>, GitError> {
        let output = self
            .invoke(
                cwd,
                "remotes",
                &GitInvocation::new(["config", "--get-regexp", r"^remote\..*\.url$"])
                    .allow_nonzero_exit(),
            )
            .await?;
        if !output.success() {
            return Ok(Vec::new());
        }
        let mut remotes: Vec<RemoteEntry> = Vec::new();
        for line in output.stdout.lines() {
            let Some((key, url)) = line.split_once(' ') else {
                continue;
            };
            let Some(name) = key
                .strip_prefix("remote.")
                .and_then(|rest| rest.strip_suffix(".url"))
            else {
                continue;
            };
            // Later values win, as Git reads config files in order.
            match remotes.iter_mut().find(|entry| entry.name == name) {
                Some(entry) => entry.url = url.to_owned(),
                None => remotes.push(RemoteEntry {
                    name: name.to_owned(),
                    url: url.to_owned(),
                }),
            }
        }
        Ok(remotes)
    }
}

/// One configured remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub url: String,
}

/// A remote URL reduced to the host and repository it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteLocation {
    pub url: String,
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl RemoteLocation {
    /// Parses HTTPS, SSH, `git://`, and scp-like remotes; local paths yield `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (host, path) = if let Some((scheme, rest)) = trimmed.split_once("://") {
            if scheme.eq_ignore_ascii_case("file") {
                return None;
            }
            let authority_end = rest.find('/').unwrap_or(rest.len());
            let authority = &rest[..authority_end];
            let path = rest.get(authority_end..).unwrap_or("");
            let host = authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host)
                .split(':')
                .next()
                .unwrap_or_default();
            (host.to_owned(), path.to_owned())
        } else if let Some((authority, path)) = trimmed.split_once(':') {
            if authority.contains('/') || authority.contains('\\') {
                return None;
            }
            let host = authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host);
            (host.to_owned(), path.to_owned())
        } else {
            return None;
        };

        let cleaned = path.trim_matches('/');
        let cleaned = cleaned.strip_suffix(".git").unwrap_or(cleaned);
        let mut segments: Vec<&str> = cleaned
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.len() < 2 {
            return None;
        }
        let name = segments.pop()?;
        let owner = segments.join("/");
        if host.is_empty() || owner.is_empty() || name.is_empty() {
            return None;
        }

        Some(Self {
            url: format!("https://{host}/{owner}/{name}"),
            host: host.to_ascii_lowercase(),
            owner,
            name: name.to_owned(),
        })
    }
}

/// What a repository is, in terms both the UI and forge clients can use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryIdentity {
    pub root_path: PathBuf,
    pub git_dir: Option<PathBuf>,
    pub remote_name: Option<String>,
    pub remote_url: Option<String>,
    pub normalized_remote_url: Option<String>,
    pub host: Option<String>,
    pub owner: Option<String>,
    pub name: Option<String>,
}

impl RepositoryIdentity {
    /// `owner/name`, when the remote names a repository.
    pub fn slug(&self) -> Option<String> {
        match (&self.owner, &self.name) {
            (Some(owner), Some(name)) => Some(format!("{owner}/{name}")),
            _ => None,
        }
    }
}

/// The branch, upstream, change counts, and HEAD of one working tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatus {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub staged: u32,
    pub unstaged: u32,
    pub untracked: u32,
    pub files: Vec<String>,
    pub head_sha: Option<String>,
    pub is_dirty: bool,
    pub is_detached: bool,
    pub is_unborn: bool,
}

impl GitStatus {
    /// Every tracked path with staged or unstaged changes.
    pub fn changed_files(&self) -> u32 {
        self.staged + self.unstaged
    }

    /// Parses `git status --porcelain=v2 --branch -z` output.
    pub fn parse(stdout: &str) -> Self {
        let mut status = Self::default();
        let mut seen_entry = false;
        let fields: Vec<&str> = stdout.split('\0').collect();
        let mut index = 0;
        while index < fields.len() {
            let record = fields[index];
            index += 1;
            if record.is_empty() {
                continue;
            }
            let Some((kind, rest)) = record.split_once(' ') else {
                continue;
            };
            match kind {
                "#" => status.apply_header(rest),
                "1" | "2" | "u" => {
                    seen_entry = true;
                    let mut bytes = rest.bytes();
                    let staged = bytes.next().is_some_and(|byte| byte != b'.');
                    let unstaged = bytes.next().is_some_and(|byte| byte != b'.');
                    if staged {
                        status.staged += 1;
                    }
                    if unstaged || kind == "u" {
                        status.unstaged += 1;
                    }
                    let path = match kind {
                        "1" => rest.splitn(8, ' ').nth(7),
                        "2" => rest.splitn(9, ' ').nth(8),
                        "u" => rest.splitn(10, ' ').nth(9),
                        _ => None,
                    };
                    if let Some(path) = path.filter(|p| !p.trim().is_empty()) {
                        status.files.push(path.to_owned());
                    }
                    // A rename record carries the original path as its own field.
                    if kind == "2" {
                        index += 1;
                    }
                }
                "?" => {
                    seen_entry = true;
                    status.untracked += 1;
                    if !rest.trim().is_empty() {
                        status.files.push(rest.to_owned());
                    }
                }
                "!" => {}
                _ => {}
            }
        }
        status.is_dirty = seen_entry;
        status
    }

    fn apply_header(&mut self, header: &str) {
        let (key, value) = match header.split_once(' ') {
            Some(pair) => pair,
            None => return,
        };
        match key {
            "branch.oid" => {
                if value == "(initial)" {
                    self.is_unborn = true;
                    self.head_sha = None;
                } else {
                    self.head_sha = Some(value.to_owned());
                }
            }
            "branch.head" => {
                if value == "(detached)" {
                    self.is_detached = true;
                    self.branch = None;
                } else {
                    self.branch = Some(value.to_owned());
                }
            }
            "branch.upstream" => self.upstream = Some(value.to_owned()),
            "branch.ab" => {
                for token in value.split(' ') {
                    let parsed = token
                        .get(1..)
                        .and_then(|digits| digits.parse::<u32>().ok())
                        .unwrap_or_default();
                    match token.as_bytes().first() {
                        Some(b'+') => self.ahead = parsed,
                        Some(b'-') => self.behind = parsed,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// What a ref points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    LocalBranch,
    RemoteBranch,
    Tag,
}

/// One branch or tag, as `git for-each-ref` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRef {
    /// `refs/heads/main`, `refs/remotes/origin/main`, or `refs/tags/v1`.
    pub full_name: String,
    /// `main`, `origin/main`, or `v1`.
    pub name: String,
    pub kind: RefKind,
    pub target: String,
    pub upstream: Option<String>,
    pub is_current: bool,
    pub is_default: bool,
}

/// A branch to create.
#[derive(Debug, Clone, Default)]
pub struct CreateRefRequest {
    pub name: String,
    pub start_point: Option<String>,
    pub force: bool,
}

/// A working-tree switch.
#[derive(Debug, Clone, Default)]
pub struct SwitchRefRequest {
    pub name: String,
    pub create: bool,
    pub start_point: Option<String>,
    pub force: bool,
}

/// A pull with the integration strategy spelled out.
#[derive(Debug, Clone, Default)]
pub struct PullInput {
    pub remote: Option<String>,
    pub branch: Option<String>,
    pub ff_only: bool,
    pub rebase: bool,
    pub prune: bool,
}

/// Who wrote a commit, for repositories whose Git config names nobody.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub email: String,
}

/// A commit to write.
#[derive(Debug, Clone, Default)]
pub struct CommitInput {
    pub message: String,
    pub allow_empty: bool,
    pub amend: bool,
    pub no_verify: bool,
    pub author: Option<Signature>,
}

/// Whether a commit was written, and which one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitOutcome {
    pub created: bool,
    pub sha: Option<String>,
    pub summary: String,
}

/// A branch to publish.
#[derive(Debug, Clone, Default)]
pub struct PushInput {
    pub remote: Option<String>,
    pub branch: Option<String>,
    pub set_upstream: bool,
    pub force_with_lease: bool,
    pub tags: bool,
}

/// Which commits to read.
#[derive(Debug, Clone)]
pub struct LogInput {
    pub limit: u32,
    pub skip: u32,
    pub revision_range: Option<String>,
    pub path: Option<String>,
}

impl Default for LogInput {
    fn default() -> Self {
        Self {
            limit: 50,
            skip: 0,
            revision_range: None,
            path: None,
        }
    }
}

/// One commit from [`GitClient::log_commits`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommit {
    pub sha: String,
    pub short_sha: String,
    pub author_name: String,
    pub author_email: String,
    pub authored_at: Option<i64>,
    pub committed_at: Option<i64>,
    pub subject: String,
    pub body: String,
}

/// Canonicalizes a path, dropping the Windows verbatim prefix when present.
pub fn canonicalize(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| normalize_lexically(path))
}

/// Resolves `.` and `..` without touching the filesystem.
pub fn normalize_lexically(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !output.pop() {
                    output.push(Component::ParentDir);
                }
            }
            other => output.push(other),
        }
    }
    output
}

/// Rejects any path that would land inside Git's own metadata.
///
/// A worktree created under `.git/` corrupts the repository it comes from, so the
/// `.git/hooks` style request that `packages/contracts/src/rpc.test.ts` rejects is
/// refused here too, before any command runs.
pub fn reject_git_internals_path(path: &Path) -> Result<(), GitError> {
    if path.as_os_str().is_empty() {
        return Err(GitError::UnsafePath {
            path: path.to_path_buf(),
            reason: "the path is empty",
        });
    }
    if !path.is_absolute() {
        return Err(GitError::UnsafePath {
            path: path.to_path_buf(),
            reason: "the path must be absolute",
        });
    }
    for component in path.components() {
        if let Component::Normal(part) = component
            && part.eq_ignore_ascii_case(".git")
        {
            return Err(GitError::UnsafePath {
                path: path.to_path_buf(),
                reason: "the path targets Git's own metadata directory",
            });
        }
    }
    Ok(())
}

/// Rejects a path that is, contains, or sits inside another path.
pub fn reject_overlapping_paths(path: &Path, other: &Path) -> Result<(), GitError> {
    let left = normalize_lexically(path);
    let right = normalize_lexically(other);
    if left == right || left.starts_with(&right) || right.starts_with(&left) {
        return Err(GitError::UnsafePath {
            path: path.to_path_buf(),
            reason: "the path overlaps the repository or its worktrees",
        });
    }
    Ok(())
}

/// Checks a full ref name against the rules Git enforces on refs.
pub fn validate_ref_name(refname: &str) -> Result<(), GitError> {
    let invalid = |reason: &'static str| GitError::InvalidRef {
        refname: refname.to_owned(),
        reason,
    };
    if refname.is_empty() {
        return Err(invalid("it is empty"));
    }
    if refname.starts_with('/') || refname.ends_with('/') {
        return Err(invalid("it starts or ends with a slash"));
    }
    // A leading dash would reach Git as an option rather than as a reference.
    if refname.starts_with('-') {
        return Err(invalid("it starts with a dash"));
    }
    if refname.ends_with(".lock") {
        return Err(invalid("it ends with .lock"));
    }
    if refname.starts_with('.') || refname.contains("..") || refname.contains("//") {
        return Err(invalid("it contains a relative or empty path segment"));
    }
    if refname.contains("@{") {
        return Err(invalid("it contains @{"));
    }
    for segment in refname.split('/') {
        if segment.is_empty() || segment.starts_with('.') || segment.ends_with('.') {
            return Err(invalid(
                "one of its segments is empty or starts or ends with a dot",
            ));
        }
    }
    for byte in refname.bytes() {
        if byte.is_ascii_control()
            || matches!(
                byte,
                b' ' | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\' | 0x7f
            )
        {
            return Err(invalid("it contains a character Git forbids in refs"));
        }
    }
    Ok(())
}

/// Validates one `/`-separated component of a hidden checkpoint ref.
pub fn validate_ref_segment(kind: &'static str, value: &str) -> Result<(), GitError> {
    if value.is_empty() {
        return Err(GitError::InvalidRef {
            refname: value.to_owned(),
            reason: "it is empty",
        });
    }
    if value.starts_with('/') || value.ends_with('/') {
        return Err(GitError::InvalidRef {
            refname: value.to_owned(),
            reason: "it starts or ends with a slash",
        });
    }
    for segment in value.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.starts_with('.')
            || segment.ends_with('.')
            || segment.ends_with(".lock")
        {
            return Err(GitError::InvalidRef {
                refname: format!("{kind} {value}"),
                reason: "one of its segments is empty, relative, or ends with .lock",
            });
        }
        for byte in segment.bytes() {
            if byte.is_ascii_control()
                || matches!(
                    byte,
                    b' ' | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\' | 0x7f
                )
            {
                return Err(GitError::InvalidRef {
                    refname: format!("{kind} {value}"),
                    reason: "it contains a character Git forbids in refs",
                });
            }
        }
    }
    Ok(())
}

fn command_detail(output: &GitOutput) -> String {
    let stderr = output.stderr_trimmed();
    if !stderr.is_empty() {
        return truncate(stderr, 2000);
    }
    let stdout = output.stdout_trimmed();
    if !stdout.is_empty() {
        return truncate(stdout, 2000);
    }
    "git exited without a message".to_owned()
}

pub(crate) fn truncate(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

async fn drain(
    child: &mut tokio::process::Child,
    max_output_bytes: usize,
) -> std::io::Result<(Vec<u8>, Vec<u8>, ExitStatus, bool)> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("stdout was not captured"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("stderr was not captured"))?;
    let (stdout, stderr) = tokio::join!(
        read_capped(stdout, max_output_bytes),
        read_capped(stderr, max_output_bytes)
    );
    let (stdout, stdout_truncated) = stdout?;
    let (stderr, stderr_truncated) = stderr?;
    let status = child.wait().await?;
    Ok((stdout, stderr, status, stdout_truncated || stderr_truncated))
}

async fn read_capped<R: AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        if kept.len() >= max_bytes {
            truncated = true;
            continue;
        }
        let take = (max_bytes - kept.len()).min(read);
        kept.extend_from_slice(&chunk[..take]);
        if take < read {
            truncated = true;
        }
    }
    Ok((kept, truncated))
}

/// The refs of one repository, plus the symbolic refs that name its defaults.
struct ParsedRefs {
    refs: Vec<GitRef>,
    symrefs: Vec<(String, String)>,
}

fn parse_refs(stdout: &str) -> ParsedRefs {
    let mut refs = Vec::new();
    let mut symrefs = Vec::new();
    for record in stdout.lines() {
        if record.is_empty() {
            continue;
        }
        let mut fields = record.split('\0');
        let full_name = fields.next().unwrap_or_default();
        let target = fields.next().unwrap_or_default();
        let upstream = fields.next().unwrap_or_default();
        let is_current = fields.next().is_some_and(|marker| marker == "*");
        let symref = fields.next().unwrap_or_default();
        if full_name.is_empty() {
            continue;
        }
        if !symref.is_empty() {
            symrefs.push((full_name.to_owned(), symref.to_owned()));
            continue;
        }
        if target.is_empty() {
            continue;
        }

        let (kind, name) = if let Some(name) = full_name.strip_prefix("refs/heads/") {
            (RefKind::LocalBranch, name)
        } else if let Some(name) = full_name.strip_prefix("refs/remotes/") {
            (RefKind::RemoteBranch, name)
        } else if let Some(name) = full_name.strip_prefix("refs/tags/") {
            (RefKind::Tag, name)
        } else {
            continue;
        };

        refs.push(GitRef {
            full_name: full_name.to_owned(),
            name: name.to_owned(),
            kind,
            target: target.to_owned(),
            upstream: (!upstream.is_empty()).then(|| upstream.to_owned()),
            is_current,
            is_default: false,
        });
    }
    ParsedRefs { refs, symrefs }
}

/// Marks the branch each remote's `HEAD` names, falling back to `main` then `master`.
fn mark_default_refs(mut refs: Vec<GitRef>, symrefs: &[(String, String)]) -> Vec<GitRef> {
    let mut default_branches: Vec<String> = Vec::new();
    for (name, target) in symrefs {
        if !name.starts_with("refs/remotes/") {
            continue;
        }
        if let Some(branch) = target.strip_prefix("refs/remotes/")
            && let Some((_, branch)) = branch.split_once('/')
        {
            default_branches.push(branch.to_owned());
        }
    }
    if default_branches.is_empty() {
        for preferred in ["main", "master"] {
            if refs
                .iter()
                .any(|entry| entry.kind == RefKind::LocalBranch && entry.name == preferred)
            {
                default_branches.push(preferred.to_owned());
                break;
            }
        }
    }

    for entry in &mut refs {
        entry.is_default = match entry.kind {
            RefKind::LocalBranch => default_branches.iter().any(|name| name == &entry.name),
            RefKind::RemoteBranch => default_branches
                .iter()
                .any(|name| entry.name.ends_with(&format!("/{name}"))),
            RefKind::Tag => false,
        };
    }
    refs
}

fn parse_commits(stdout: &str) -> Vec<GitCommit> {
    let mut commits = Vec::new();
    for record in stdout.split('\u{1e}') {
        let record = record.trim_start_matches('\n');
        if record.is_empty() {
            continue;
        }
        let mut fields = record.split('\0');
        let sha = fields.next().unwrap_or_default().to_owned();
        if sha.is_empty() {
            continue;
        }
        commits.push(GitCommit {
            sha,
            short_sha: fields.next().unwrap_or_default().to_owned(),
            author_name: fields.next().unwrap_or_default().to_owned(),
            author_email: fields.next().unwrap_or_default().to_owned(),
            authored_at: fields.next().and_then(|value| value.parse::<i64>().ok()),
            committed_at: fields.next().and_then(|value| value.parse::<i64>().ok()),
            subject: fields.next().unwrap_or_default().to_owned(),
            body: fields.next().unwrap_or_default().trim().to_owned(),
        });
    }
    commits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_counts_and_maintenance_scheduler_enforce_bounds_and_cooldowns() {
        let healthy = GitObjectCounts::parse("count: 12\nsize: 48\nin-pack: 500\npacks: 3\n");
        assert_eq!(healthy.loose, 12);
        assert_eq!(healthy.packs, 3);
        assert!(!healthy.needs_repack());

        let too_many_packs = GitObjectCounts::parse("count: 10\npacks: 51\n");
        assert!(too_many_packs.needs_repack());

        let too_many_loose = GitObjectCounts::parse("count: 6701\npacks: 1\n");
        assert!(too_many_loose.needs_repack());

        assert_eq!(
            parse_git_version("git version 2.45.2.windows.1"),
            Some((2, 45))
        );
        assert_eq!(
            parse_git_version("git version 2.39.3 (Apple Git-146)"),
            Some((2, 39))
        );

        let mut scheduler = FetchMaintenanceScheduler::with_capacity(2);
        let repo = Path::new("/tmp/repo/.git");
        let start = Instant::now();
        assert!(scheduler.claim_due(repo, start));
        assert!(!scheduler.claim_due(repo, start + Duration::from_secs(60)));
        assert!(scheduler.claim_due(repo, start + FETCHED_OBJECTS_REPACK_INTERVAL));

        scheduler.record_failure(repo, start + FETCHED_OBJECTS_REPACK_INTERVAL);
        assert!(
            !scheduler.claim_due(repo, start + FETCHED_OBJECTS_REPACK_INTERVAL * 2),
            "failure cooldown must wait a full day before retrying"
        );
        assert!(scheduler.claim_due(
            repo,
            start + FETCHED_OBJECTS_REPACK_INTERVAL + FETCHED_OBJECTS_REPACK_FAILURE_COOLDOWN
        ));
    }
}
