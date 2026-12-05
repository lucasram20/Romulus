//! Hidden-ref checkpoints: capture the working tree into a commit no branch reaches,
//! diff two checkpoints, and roll the tree back to one without touching HEAD or the stash.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::diff::{DiffEngine, DiffOptions, DiffSummary};
use crate::error::CheckpointError;
use crate::git::{
    CHECKPOINT_IDENTITY_EMAIL, CHECKPOINT_IDENTITY_NAME, GitClient, GitInvocation,
    validate_ref_segment,
};

/// Where this crate stores checkpoint commits.
pub const CHECKPOINT_REF_PREFIX: &str = "refs/romulus/checkpoints";
/// Where Milestone 1 stored them; still read, never written.
pub const LEGACY_CHECKPOINT_REF_PREFIX: &str = "refs/t3/checkpoints";
/// Scratch indexes live in the Git directory, never in the working tree.
pub const SCRATCH_INDEX_DIRECTORY: &str = "rom-checkpoint-indexes";

/// One captured state of a working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub thread_id: String,
    pub checkpoint_id: String,
    /// The full hidden ref naming this checkpoint.
    pub refname: String,
    pub commit: String,
    /// Unix seconds, or `None` when Git reported no date.
    pub created_at: Option<i64>,
    /// True when the commit was found under the Milestone 1 prefix.
    pub legacy: bool,
}

impl Checkpoint {
    /// Whether this checkpoint predates the `refs/romulus` prefix.
    pub fn is_legacy(&self) -> bool {
        self.legacy
    }
}

/// What a rollback changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackOutcome {
    pub checkpoint_ref: String,
    pub commit: String,
    /// How many files the checkpoint carries.
    pub restored_files: u32,
    /// How many files that are not in the checkpoint were deleted.
    pub removed_files: u32,
    /// How many index entries had a stale skip-worktree bit cleared.
    pub cleared_skip_worktree: u32,
}

/// Captures, lists, diffs, restores, and prunes hidden checkpoint refs.
#[derive(Debug, Clone)]
pub struct CheckpointStore {
    git: GitClient,
    diff: DiffEngine,
}

impl CheckpointStore {
    /// Builds a store over an existing Git client.
    pub fn new(git: GitClient) -> Self {
        let diff = DiffEngine::new(git.clone());
        Self { git, diff }
    }

    /// The Git client behind this store.
    pub fn git(&self) -> &GitClient {
        &self.git
    }

    /// The diff engine behind this store.
    pub fn diff_engine(&self) -> &DiffEngine {
        &self.diff
    }

    /// `refs/romulus/checkpoints/<thread>/<checkpoint>`.
    pub fn checkpoint_ref(thread_id: &str, checkpoint_id: &str) -> Result<String, CheckpointError> {
        validate_ref_segment("thread id", thread_id).map_err(CheckpointError::Git)?;
        validate_ref_segment("checkpoint id", checkpoint_id).map_err(CheckpointError::Git)?;
        Ok(format!(
            "{CHECKPOINT_REF_PREFIX}/{thread_id}/{checkpoint_id}"
        ))
    }

    /// `refs/t3/checkpoints/<thread>/<checkpoint>`, the Milestone 1 layout.
    pub fn legacy_checkpoint_ref(
        thread_id: &str,
        checkpoint_id: &str,
    ) -> Result<String, CheckpointError> {
        validate_ref_segment("thread id", thread_id).map_err(CheckpointError::Git)?;
        validate_ref_segment("checkpoint id", checkpoint_id).map_err(CheckpointError::Git)?;
        Ok(format!(
            "{LEGACY_CHECKPOINT_REF_PREFIX}/{thread_id}/{checkpoint_id}"
        ))
    }

    /// Whether `refname` is a checkpoint ref under either prefix.
    pub fn is_checkpoint_ref(refname: &str) -> bool {
        Self::checkpoint_from_ref(refname).is_some()
    }

    fn checkpoint_from_ref(refname: &str) -> Option<(&'static str, &str, &str)> {
        let (prefix, rest) = refname
            .strip_prefix(CHECKPOINT_REF_PREFIX)
            .map(|rest| (CHECKPOINT_REF_PREFIX, rest))
            .or_else(|| {
                refname
                    .strip_prefix(LEGACY_CHECKPOINT_REF_PREFIX)
                    .map(|rest| (LEGACY_CHECKPOINT_REF_PREFIX, rest))
            })?;
        let rest = rest.strip_prefix('/')?;
        let (thread_id, checkpoint_id) = rest.split_once('/')?;
        (!thread_id.is_empty() && !checkpoint_id.is_empty()).then_some((
            prefix,
            thread_id,
            checkpoint_id,
        ))
    }

    /// Snapshots the working tree, index, and untracked files into a hidden ref.
    pub async fn capture_checkpoint(
        &self,
        cwd: &Path,
        thread_id: &str,
        checkpoint_id: &str,
    ) -> Result<Checkpoint, CheckpointError> {
        let refname = Self::checkpoint_ref(thread_id, checkpoint_id)?;
        let git_dir = self.git.git_dir(cwd).await?;
        let scratch_dir = git_dir.join(SCRATCH_INDEX_DIRECTORY);
        tokio::fs::create_dir_all(&scratch_dir)
            .await
            .map_err(|source| CheckpointError::ScratchIndex {
                path: scratch_dir.clone(),
                source,
            })?;
        // A scratch index keeps the user's own index and staging area untouched.
        let index_path = scratch_dir.join(format!("{}.index", uuid::Uuid::new_v4()));
        let result = self
            .capture_with_index(cwd, thread_id, checkpoint_id, &refname, &index_path)
            .await;
        let _ = tokio::fs::remove_file(&index_path).await;
        result
    }

    async fn capture_with_index(
        &self,
        cwd: &Path,
        thread_id: &str,
        checkpoint_id: &str,
        refname: &str,
        index_path: &Path,
    ) -> Result<Checkpoint, CheckpointError> {
        let index_env =
            |invocation: GitInvocation| invocation.env("GIT_INDEX_FILE", index_path.as_os_str());
        let head = self.git.try_rev_parse(cwd, "HEAD").await?;

        let seed = match &head {
            Some(_) => GitInvocation::new(["read-tree", "HEAD"]),
            // An unborn branch has no tree to start from.
            None => GitInvocation::new(["read-tree", "--empty"]),
        };
        self.git
            .invoke(cwd, "checkpoint_read_tree", &index_env(seed))
            .await?;

        self.git
            .invoke(
                cwd,
                "checkpoint_add",
                &index_env(GitInvocation::new(["add", "--all", "--", "."])),
            )
            .await?;

        let tree = self
            .git
            .invoke(
                cwd,
                "checkpoint_write_tree",
                &index_env(GitInvocation::new(["write-tree"])),
            )
            .await?;
        let tree = tree.stdout_trimmed().to_owned();
        if tree.is_empty() {
            return Err(CheckpointError::EmptyCommit {
                reference: refname.to_owned(),
            });
        }

        let message = format!("romulus checkpoint thread={thread_id} id={checkpoint_id}");
        let mut commit = GitInvocation::new(["commit-tree", tree.as_str()]);
        if let Some(head) = &head {
            commit = commit.args(["-p", head.as_str()]);
        }
        commit = commit
            .args(["-m", message.as_str()])
            .env("GIT_AUTHOR_NAME", CHECKPOINT_IDENTITY_NAME)
            .env("GIT_AUTHOR_EMAIL", CHECKPOINT_IDENTITY_EMAIL)
            .env("GIT_COMMITTER_NAME", CHECKPOINT_IDENTITY_NAME)
            .env("GIT_COMMITTER_EMAIL", CHECKPOINT_IDENTITY_EMAIL);
        let committed = self
            .git
            .invoke(cwd, "checkpoint_commit_tree", &commit)
            .await?;
        let sha = committed.stdout_trimmed().to_owned();
        if sha.is_empty() {
            return Err(CheckpointError::EmptyCommit {
                reference: refname.to_owned(),
            });
        }

        self.git.update_ref(cwd, refname, Some(&sha), None).await?;

        Ok(Checkpoint {
            thread_id: thread_id.to_owned(),
            checkpoint_id: checkpoint_id.to_owned(),
            refname: refname.to_owned(),
            commit: sha,
            created_at: Some(chrono::Utc::now().timestamp()),
            legacy: false,
        })
    }

    /// Lists a thread's checkpoints, newest first, honouring the legacy prefix.
    pub async fn list_checkpoints(
        &self,
        cwd: &Path,
        thread_id: &str,
    ) -> Result<Vec<Checkpoint>, CheckpointError> {
        validate_ref_segment("thread id", thread_id).map_err(CheckpointError::Git)?;
        let mut refs = Vec::new();
        for prefix in [CHECKPOINT_REF_PREFIX, LEGACY_CHECKPOINT_REF_PREFIX] {
            let scope = format!("{prefix}/{thread_id}/");
            let output = self
                .git
                .invoke(
                    cwd,
                    "list_checkpoints",
                    &GitInvocation::new([
                        "for-each-ref",
                        "--format=%(refname)%00%(objectname)%00%(committerdate:unix)",
                        scope.as_str(),
                    ]),
                )
                .await?;
            for record in output.stdout.lines() {
                if record.is_empty() {
                    continue;
                }
                let mut fields = record.split('\0');
                let refname = fields.next().unwrap_or_default();
                let commit = fields.next().unwrap_or_default();
                let created_at = fields.next().and_then(|value| value.parse::<i64>().ok());
                let Some((found_prefix, found_thread, checkpoint_id)) =
                    Self::checkpoint_from_ref(refname)
                else {
                    continue;
                };
                if found_thread != thread_id || commit.is_empty() {
                    continue;
                }
                refs.push(Checkpoint {
                    thread_id: thread_id.to_owned(),
                    checkpoint_id: checkpoint_id.to_owned(),
                    refname: refname.to_owned(),
                    commit: commit.to_owned(),
                    created_at,
                    legacy: found_prefix == LEGACY_CHECKPOINT_REF_PREFIX,
                });
            }
        }
        refs.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.checkpoint_id.cmp(&left.checkpoint_id))
        });
        Ok(refs)
    }

    /// The newest checkpoint of a thread, if it has one.
    pub async fn latest_checkpoint(
        &self,
        cwd: &Path,
        thread_id: &str,
    ) -> Result<Option<Checkpoint>, CheckpointError> {
        Ok(self
            .list_checkpoints(cwd, thread_id)
            .await?
            .into_iter()
            .next())
    }

    /// Resolves a checkpoint reference, trying the current prefix before the legacy one.
    pub async fn resolve_checkpoint(
        &self,
        cwd: &Path,
        thread_id: &str,
        checkpoint_id: &str,
    ) -> Result<Option<Checkpoint>, CheckpointError> {
        let current = Self::checkpoint_ref(thread_id, checkpoint_id)?;
        if let Some(commit) = self.git.resolve_ref(cwd, &current).await? {
            return Ok(Some(Checkpoint {
                thread_id: thread_id.to_owned(),
                checkpoint_id: checkpoint_id.to_owned(),
                refname: current,
                commit,
                created_at: None,
                legacy: false,
            }));
        }
        let legacy = Self::legacy_checkpoint_ref(thread_id, checkpoint_id)?;
        if let Some(commit) = self.git.resolve_ref(cwd, &legacy).await? {
            return Ok(Some(Checkpoint {
                thread_id: thread_id.to_owned(),
                checkpoint_id: checkpoint_id.to_owned(),
                refname: legacy,
                commit,
                created_at: None,
                legacy: true,
            }));
        }
        Ok(None)
    }

    /// Diffs two checkpoints by id, so a legacy ref is found wherever it lives.
    pub async fn diff_between_checkpoints(
        &self,
        cwd: &Path,
        thread_id: &str,
        from_checkpoint_id: &str,
        to_checkpoint_id: &str,
        options: &DiffOptions,
    ) -> Result<DiffSummary, CheckpointError> {
        let from = self
            .resolve_checkpoint(cwd, thread_id, from_checkpoint_id)
            .await?
            .ok_or_else(|| CheckpointError::NotFound {
                thread_id: thread_id.to_owned(),
                checkpoint_id: from_checkpoint_id.to_owned(),
            })?;
        let to = self
            .resolve_checkpoint(cwd, thread_id, to_checkpoint_id)
            .await?
            .ok_or_else(|| CheckpointError::NotFound {
                thread_id: thread_id.to_owned(),
                checkpoint_id: to_checkpoint_id.to_owned(),
            })?;
        Ok(self
            .diff
            .diff_refs(cwd, &from.commit, &to.commit, options)
            .await?)
    }

    /// Restores the tracked and untracked state the checkpoint captured.
    ///
    /// HEAD keeps pointing where it did and no stash entry is written, so a rollback
    /// never loses work that happened outside the captured state.
    pub async fn rollback_to_checkpoint(
        &self,
        cwd: &Path,
        thread_id: &str,
        checkpoint_id: &str,
    ) -> Result<RollbackOutcome, CheckpointError> {
        let checkpoint = self
            .resolve_checkpoint(cwd, thread_id, checkpoint_id)
            .await?
            .ok_or_else(|| CheckpointError::NotFound {
                thread_id: thread_id.to_owned(),
                checkpoint_id: checkpoint_id.to_owned(),
            })?;
        self.restore_commit(cwd, &checkpoint.refname, &checkpoint.commit)
            .await
    }

    /// Restores the tree to an explicit commit under a checkpoint ref.
    pub async fn restore_commit(
        &self,
        cwd: &Path,
        refname: &str,
        commit: &str,
    ) -> Result<RollbackOutcome, CheckpointError> {
        let root = self.git.worktree_root(cwd).await?;

        let captured = self
            .git
            .run(
                &root,
                "checkpoint_paths",
                &["ls-tree", "-r", "-z", "--name-only", commit],
            )
            .await?;
        let captured_paths: BTreeSet<String> = split_nul(&captured.stdout);
        if captured.truncated {
            return Err(CheckpointError::Truncated {
                operation: "checkpoint_paths",
            });
        }

        let present = self
            .git
            .invoke(
                &root,
                "checkpoint_current_paths",
                &GitInvocation::new([
                    "ls-files",
                    "-z",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                ]),
            )
            .await?;
        let present_paths: BTreeSet<String> = split_nul(&present.stdout);
        let extras: Vec<String> = present_paths.difference(&captured_paths).cloned().collect();

        // Reset, not plain read-tree: a captured checkpoint must win over unmerged entries.
        self.git
            .run(
                &root,
                "checkpoint_read_tree",
                &["read-tree", "--reset", commit],
            )
            .await?;

        let cleared_skip_worktree = self.clear_skip_worktree_bits(&root).await?;

        self.git
            .run(
                &root,
                "checkpoint_checkout_index",
                &["checkout-index", "-a", "-f"],
            )
            .await?;

        let removed_files = remove_paths(&root, &extras).await?;

        Ok(RollbackOutcome {
            checkpoint_ref: refname.to_owned(),
            commit: commit.to_owned(),
            restored_files: captured_paths.len() as u32,
            removed_files,
            cleared_skip_worktree,
        })
    }

    /// Deletes a thread's oldest checkpoints, keeping `keep` newest ones.
    pub async fn prune_checkpoints(
        &self,
        cwd: &Path,
        thread_id: &str,
        keep: usize,
    ) -> Result<Vec<String>, CheckpointError> {
        let checkpoints = self.list_checkpoints(cwd, thread_id).await?;
        let mut deleted = Vec::new();
        for checkpoint in checkpoints.into_iter().skip(keep) {
            self.git
                .update_ref(cwd, &checkpoint.refname, None, None)
                .await?;
            deleted.push(checkpoint.refname);
        }
        Ok(deleted)
    }

    /// Deletes one checkpoint, whichever prefix holds it.
    pub async fn delete_checkpoint(
        &self,
        cwd: &Path,
        thread_id: &str,
        checkpoint_id: &str,
    ) -> Result<bool, CheckpointError> {
        let Some(checkpoint) = self
            .resolve_checkpoint(cwd, thread_id, checkpoint_id)
            .await?
        else {
            return Ok(false);
        };
        self.git
            .update_ref(cwd, &checkpoint.refname, None, None)
            .await?;
        Ok(true)
    }

    /// Drops every checkpoint of a thread, as archiving one does.
    pub async fn prune_thread(
        &self,
        cwd: &Path,
        thread_id: &str,
    ) -> Result<Vec<String>, CheckpointError> {
        self.prune_checkpoints(cwd, thread_id, 0).await
    }

    /// Clears skip-worktree bits a non-sparse checkout may carry, so restore writes them.
    async fn clear_skip_worktree_bits(&self, root: &Path) -> Result<u32, CheckpointError> {
        let sparse = self
            .git
            .invoke(
                root,
                "checkpoint_sparse_config",
                &GitInvocation::new(["config", "--bool", "core.sparseCheckout"])
                    .allow_nonzero_exit(),
            )
            .await?;
        if sparse.stdout_trimmed() == "true" {
            return Ok(0);
        }

        let listed = self
            .git
            .run(root, "checkpoint_ls_files", &["ls-files", "-v", "-z"])
            .await?;
        let mut skipped: Vec<String> = Vec::new();
        for record in listed.stdout.split('\0') {
            let Some(tag) = record.get(0..1) else {
                continue;
            };
            if tag != "S" && tag != "s" {
                continue;
            }
            if let Some(path) = record.get(2..).filter(|path| !path.is_empty()) {
                skipped.push(path.to_owned());
            }
        }
        if skipped.is_empty() {
            return Ok(0);
        }

        let mut stdin = Vec::new();
        for path in &skipped {
            stdin.extend_from_slice(path.as_bytes());
            stdin.push(0);
        }
        self.git
            .invoke(
                root,
                "checkpoint_clear_skip_worktree",
                &GitInvocation::new(["update-index", "-z", "--stdin", "--no-skip-worktree"])
                    .stdin(stdin),
            )
            .await?;
        Ok(skipped.len() as u32)
    }
}

fn split_nul(stdout: &str) -> BTreeSet<String> {
    stdout
        .split('\0')
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

async fn remove_paths(root: &Path, paths: &[String]) -> Result<u32, CheckpointError> {
    let mut removed = 0u32;
    let mut parents: BTreeSet<PathBuf> = BTreeSet::new();
    for path in paths {
        let target: PathBuf = root.join(path);
        match tokio::fs::remove_file(&target).await {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(CheckpointError::Io {
                    path: target,
                    source,
                });
            }
        }
        if let Some(parent) = target.parent() {
            parents.insert(parent.to_path_buf());
        }
    }

    // Deepest first, so a chain of emptied directories collapses in one pass.
    let mut ordered: Vec<PathBuf> = parents.into_iter().collect();
    ordered.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for directory in ordered {
        prune_empty_directories(root, &directory).await;
    }
    Ok(removed)
}

async fn prune_empty_directories(root: &Path, start: &Path) {
    let mut current = start.to_path_buf();
    while current.starts_with(root) && current != root {
        let empty = match tokio::fs::read_dir(&current).await {
            Ok(mut entries) => match entries.next_entry().await {
                Ok(Some(_)) => return,
                Ok(None) => true,
                Err(_) => return,
            },
            Err(_) => return,
        };
        if !empty || tokio::fs::remove_dir(&current).await.is_err() {
            return;
        }
        match current.parent() {
            Some(parent) => current = parent.to_path_buf(),
            None => return,
        }
    }
}
