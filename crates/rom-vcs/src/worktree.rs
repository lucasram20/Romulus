//! Worktree lifecycle: listing, creation under a managed directory, removal, and the
//! approval manifest for project-defined layout commands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::GitError;
use crate::git::{
    GitClient, GitInvocation, GitOutput, canonicalize, normalize_lexically,
    reject_git_internals_path, reject_overlapping_paths, validate_ref_name,
};
use crate::project_config::{LoadedProjectFile, ProjectFile, WorktreeSubmodules};

/// Environment variable carrying the folder a layout command must fill.
pub const WORKTREE_LAYOUT_ROOT_ENV: &str = "T3_WORKTREE_ROOT";
/// Environment variable carrying where the project folder goes inside the root.
pub const WORKTREE_LAYOUT_PROJECT_PATH_ENV: &str = "T3_WORKTREE_PROJECT_PATH";
/// Environment variable carrying the thread's branch.
pub const WORKTREE_LAYOUT_BRANCH_ENV: &str = "T3_WORKTREE_BRANCH";
/// Environment variable carrying the ref the thread's branch starts from.
pub const WORKTREE_LAYOUT_BASE_ENV: &str = "T3_WORKTREE_BASE";
/// Environment variable carrying the chosen repositories, one path per line.
pub const WORKTREE_LAYOUT_REPOSITORIES_ENV: &str = "T3_WORKTREE_REPOSITORIES";
/// Environment variable carrying the project folder itself.
pub const WORKTREE_LAYOUT_PROJECT_ROOT_ENV: &str = "T3_PROJECT_ROOT";
/// How long a layout command may run.
pub const WORKTREE_LAYOUT_TIMEOUT: Duration = Duration::from_secs(600);

/// One checked-out worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: Option<String>,
    /// `refs/heads/feature/x`, or `None` when detached.
    pub branch_ref: Option<String>,
    pub is_bare: bool,
    pub is_detached: bool,
    pub is_locked: bool,
    pub lock_reason: Option<String>,
    pub is_prunable: bool,
    pub prune_reason: Option<String>,
}

impl Worktree {
    /// `feature/x` rather than `refs/heads/feature/x`.
    pub fn branch_name(&self) -> Option<&str> {
        self.branch_ref
            .as_deref()
            .and_then(|name| name.strip_prefix("refs/heads/"))
    }
}

/// Lists every worktree Git knows about for the repository holding `cwd`.
pub async fn list_worktrees(git: &GitClient, cwd: &Path) -> Result<Vec<Worktree>, GitError> {
    let output = git
        .run(
            cwd,
            "list_worktrees",
            &["worktree", "list", "--porcelain", "-z"],
        )
        .await?;
    Ok(parse_worktrees(&output.stdout))
}

/// Parses `git worktree list --porcelain -z` into records.
pub fn parse_worktrees(stdout: &str) -> Vec<Worktree> {
    let mut worktrees = Vec::new();
    let mut current: Option<Worktree> = None;

    for field in stdout.split('\0') {
        if field.is_empty() {
            if let Some(worktree) = current.take() {
                worktrees.push(worktree);
            }
            continue;
        }
        let (key, value) = match field.split_once(' ') {
            Some(pair) => pair,
            None => (field, ""),
        };
        match key {
            "worktree" => {
                if let Some(worktree) = current.take() {
                    worktrees.push(worktree);
                }
                current = Some(Worktree {
                    path: PathBuf::from(value),
                    head: None,
                    branch_ref: None,
                    is_bare: false,
                    is_detached: false,
                    is_locked: false,
                    lock_reason: None,
                    is_prunable: false,
                    prune_reason: None,
                });
            }
            "HEAD" => {
                if let Some(worktree) = current.as_mut()
                    && value != "0000000000000000000000000000000000000000"
                {
                    worktree.head = Some(value.to_owned());
                }
            }
            "branch" => {
                if let Some(worktree) = current.as_mut() {
                    worktree.branch_ref = Some(value.to_owned());
                }
            }
            "bare" => {
                if let Some(worktree) = current.as_mut() {
                    worktree.is_bare = true;
                }
            }
            "detached" => {
                if let Some(worktree) = current.as_mut() {
                    worktree.is_detached = true;
                }
            }
            "locked" => {
                if let Some(worktree) = current.as_mut() {
                    worktree.is_locked = true;
                    worktree.lock_reason = (!value.is_empty()).then(|| value.to_owned());
                }
            }
            "prunable" => {
                if let Some(worktree) = current.as_mut() {
                    worktree.is_prunable = true;
                    worktree.prune_reason = (!value.is_empty()).then(|| value.to_owned());
                }
            }
            _ => {}
        }
    }
    if let Some(worktree) = current {
        worktrees.push(worktree);
    }
    worktrees
}

/// What to create, and where.
#[derive(Debug, Clone, Default)]
pub struct CreateWorktreeRequest {
    /// The repository to branch from; any path inside it works.
    pub repository: PathBuf,
    /// An explicit folder, or `None` to let Romulus choose one.
    pub path: Option<PathBuf>,
    /// The managed directory new folders go under; required when `path` is `None`.
    pub worktrees_directory: Option<PathBuf>,
    /// The folder whose name prefixes the chosen worktree directory.
    pub anchor: Option<PathBuf>,
    /// Project and branch identifying the folder, so two creations never share one.
    pub project_id: Option<String>,
    /// The commit-ish the worktree starts at; defaults to HEAD.
    pub ref_name: Option<String>,
    /// A branch to create at `ref_name` and check out.
    pub new_branch: Option<String>,
    /// Check out the commit-ish itself instead of a branch.
    pub detach: bool,
    /// Replace a folder Git already holds at this path.
    pub force: bool,
    /// How submodules are populated.
    pub submodules: WorktreeSubmodules,
}

/// The worktree a creation produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedWorktree {
    pub worktree: Worktree,
    /// False when the path came from the request rather than Romulus.
    pub path_was_chosen: bool,
}

/// Creates a worktree, choosing its folder under the managed directory when none is given.
pub async fn create_worktree(
    git: &GitClient,
    request: &CreateWorktreeRequest,
) -> Result<CreatedWorktree, GitError> {
    let repository = git.worktree_root(&request.repository).await?;
    let (path, path_was_chosen) = match &request.path {
        Some(path) => (validated_explicit_path(path, &repository)?, false),
        None => (choose_worktree_path(request)?, true),
    };

    if let Some(branch) = &request.new_branch {
        validate_ref_name(branch)?;
    }

    let mut invocation = GitInvocation::new(["worktree", "add"]);
    if request.force {
        invocation = invocation.arg("--force");
    }
    if request.detach {
        invocation = invocation.arg("--detach");
    } else if let Some(branch) = &request.new_branch {
        invocation = invocation.args(["--create", branch.as_str()]);
    }
    invocation = invocation.arg(&path);
    let start_point = request
        .ref_name
        .clone()
        .unwrap_or_else(|| "HEAD".to_owned());
    if request.new_branch.is_some() || request.detach {
        invocation = invocation.arg(&start_point);
    }

    git.invoke(&repository, "create_worktree", &invocation)
        .await?;
    initialize_submodules(git, &path, request.submodules).await?;

    let worktrees = list_worktrees(git, &repository).await?;
    let created = worktrees
        .iter()
        .find(|worktree| same_path(&worktree.path, &path))
        .cloned();

    match created {
        Some(worktree) => Ok(CreatedWorktree {
            worktree,
            path_was_chosen,
        }),
        None => Err(GitError::NotARepository { path }),
    }
}

/// Removes a worktree and prunes the metadata Git leaves behind.
pub async fn remove_worktree(
    git: &GitClient,
    repository: &Path,
    path: &Path,
    force: bool,
) -> Result<GitOutput, GitError> {
    reject_git_internals_path(path)?;
    let root = git.worktree_root(repository).await?;
    let mut invocation = GitInvocation::new(["worktree", "remove"]);
    if force {
        invocation = invocation.arg("--force");
    }
    // Git refuses the main worktree, which is the repository itself.
    if same_path(path, &root) {
        return Err(GitError::UnsafePath {
            path: path.to_path_buf(),
            reason: "the repository's own checkout cannot be removed as a worktree",
        });
    }
    invocation = invocation.arg(path);
    let output = git.invoke(&root, "remove_worktree", &invocation).await?;
    prune_worktrees(git, &root).await?;
    Ok(output)
}

/// Drops metadata for worktrees whose folders are gone.
pub async fn prune_worktrees(git: &GitClient, repository: &Path) -> Result<GitOutput, GitError> {
    git.run(repository, "prune_worktrees", &["worktree", "prune"])
        .await
}

fn validated_explicit_path(path: &Path, repository: &Path) -> Result<PathBuf, GitError> {
    reject_git_internals_path(path)?;
    let normalized = normalize_lexically(path);
    reject_overlapping_paths(&normalized, repository)?;
    Ok(normalized)
}

/// Builds `<worktrees>/<anchor>/<branch>-<key>` and takes the first free suffix.
fn choose_worktree_path(request: &CreateWorktreeRequest) -> Result<PathBuf, GitError> {
    let parent = request
        .worktrees_directory
        .as_ref()
        .ok_or_else(|| GitError::UnsafePath {
            path: request.repository.clone(),
            reason: "a server-chosen worktree path needs a managed worktrees directory",
        })?;
    reject_git_internals_path(parent)?;
    let parent = normalize_lexically(parent);
    if parent.parent().is_none() {
        return Err(GitError::UnsafePath {
            path: parent,
            reason: "the worktrees directory cannot be a filesystem root",
        });
    }

    let anchor_name = request
        .anchor
        .as_ref()
        .and_then(|anchor| anchor.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "workspace".to_owned());
    let branch = request
        .new_branch
        .clone()
        .or_else(|| request.ref_name.clone())
        .unwrap_or_else(|| "HEAD".to_owned());

    let base = parent.join(sanitize_component(&anchor_name)).join(format!(
        "{}-{}",
        branch_prefix(&branch),
        allocation_key(
            request.project_id.as_deref().unwrap_or_default(),
            request
                .anchor
                .as_deref()
                .map(|anchor| anchor.to_string_lossy().into_owned())
                .unwrap_or_default()
                .as_str(),
            &branch,
        )
    ));

    for suffix in 1..=u32::MAX {
        let candidate = if suffix == 1 {
            base.clone()
        } else {
            base.with_file_name(format!(
                "{}-{suffix}",
                base.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ))
        };
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(GitError::UnsafePath {
        path: base,
        reason: "no free worktree folder could be allocated",
    })
}

/// Keeps the branch readable in the folder name, bounded to fit Windows path limits.
fn branch_prefix(branch: &str) -> String {
    let mut prefix = String::new();
    for character in branch.replace('/', "-").chars() {
        if prefix.len() + character.len_utf8() > 23 {
            break;
        }
        prefix.push(character);
    }
    if prefix.is_empty() {
        "worktree".to_owned()
    } else {
        prefix
    }
}

fn sanitize_component(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
            {
                '-'
            } else {
                character
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_owned();
    if cleaned.is_empty() {
        "workspace".to_owned()
    } else {
        cleaned
    }
}

/// A stable 16-digit folder key; it only needs to separate projects, not authenticate.
fn allocation_key(project_id: &str, anchor: &str, branch: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in format!("{project_id}\0{anchor}\0{branch}").bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

async fn initialize_submodules(
    git: &GitClient,
    worktree: &Path,
    mode: WorktreeSubmodules,
) -> Result<(), GitError> {
    if mode == WorktreeSubmodules::None || !worktree.join(".gitmodules").is_file() {
        return Ok(());
    }
    let mut invocation = GitInvocation::new(["submodule", "update", "--init"]);
    if mode == WorktreeSubmodules::Recursive {
        invocation = invocation.arg("--recursive");
    }
    git.invoke(worktree, "initialize_submodules", &invocation)
        .await?;
    Ok(())
}

/// Which half of a project's layout a command belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeLayoutPhase {
    /// Runs to build the thread's folder.
    Create,
    /// Runs to take it down again.
    Remove,
}

impl WorktreeLayoutPhase {
    /// The name the project file uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Remove => "remove",
        }
    }
}

/// One shell command a project asks Romulus to run before it may be trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeLayoutCommand {
    pub phase: WorktreeLayoutPhase,
    pub command: String,
}

/// The exact set of layout commands a user approved, identified by its fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeLayoutApproval {
    commands: Vec<WorktreeLayoutCommand>,
    fingerprint: String,
}

impl WorktreeLayoutApproval {
    /// Builds the manifest a project file declares, or `None` when it declares no layout.
    pub fn from_project_file(file: &ProjectFile) -> Option<Self> {
        let layout = file.worktree_layout.as_ref()?;
        let mut commands = Vec::new();
        if !layout.create.trim().is_empty() {
            commands.push(WorktreeLayoutCommand {
                phase: WorktreeLayoutPhase::Create,
                command: layout.create.trim().to_owned(),
            });
        }
        if let Some(remove) = layout.remove.as_ref()
            && !remove.trim().is_empty()
        {
            commands.push(WorktreeLayoutCommand {
                phase: WorktreeLayoutPhase::Remove,
                command: remove.trim().to_owned(),
            });
        }
        if commands.is_empty() {
            return None;
        }
        let fingerprint = fingerprint_commands(&commands);
        Some(Self {
            commands,
            fingerprint,
        })
    }

    /// Builds the manifest from a loaded project file.
    pub fn from_loaded(loaded: &LoadedProjectFile) -> Option<Self> {
        Self::from_project_file(loaded.file.as_ref()?)
    }

    /// Every command the user must approve, in the order they run.
    pub fn commands(&self) -> &[WorktreeLayoutCommand] {
        &self.commands
    }

    /// The stable id of this exact command set.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Whether an earlier approval still covers this project file.
    pub fn is_approved_by(&self, approved_fingerprint: Option<&str>) -> bool {
        approved_fingerprint.is_some_and(|approved| approved == self.fingerprint)
    }

    /// The command for one phase, when the project declares it.
    pub fn command_for(&self, phase: WorktreeLayoutPhase) -> Option<&str> {
        self.commands
            .iter()
            .find(|command| command.phase == phase)
            .map(|command| command.command.as_str())
    }
}

fn fingerprint_commands(commands: &[WorktreeLayoutCommand]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for command in commands {
        for byte in command
            .phase
            .as_str()
            .bytes()
            .chain(std::iter::once(0u8))
            .chain(command.command.bytes())
        {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("fnv1a64:{hash:016x}")
}

/// Compares two paths the way the platform does, whatever separators Git reported.
fn same_path(left: &Path, right: &Path) -> bool {
    fn key(path: &Path) -> String {
        let resolved = canonicalize(path);
        let slashed = resolved.to_string_lossy().replace('\\', "/");
        let trimmed = slashed.trim_end_matches('/').to_owned();
        if cfg!(windows) {
            trimmed.to_ascii_lowercase()
        } else {
            trimmed
        }
    }
    key(left) == key(right)
}

/// Everything a layout command needs to know about the folder it must build.
#[derive(Debug, Clone, Default)]
pub struct LayoutEnvironment {
    pub worktree_root: PathBuf,
    pub project_path: PathBuf,
    pub branch: String,
    pub base: String,
    pub repositories: Vec<String>,
    pub project_root: PathBuf,
}

impl LayoutEnvironment {
    /// The variables a layout command runs with, matching the documented contract.
    pub fn variables(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            (
                WORKTREE_LAYOUT_ROOT_ENV.to_owned(),
                self.worktree_root.to_string_lossy().into_owned(),
            ),
            (
                WORKTREE_LAYOUT_PROJECT_PATH_ENV.to_owned(),
                self.project_path.to_string_lossy().into_owned(),
            ),
            (WORKTREE_LAYOUT_BRANCH_ENV.to_owned(), self.branch.clone()),
            (WORKTREE_LAYOUT_BASE_ENV.to_owned(), self.base.clone()),
            (
                WORKTREE_LAYOUT_REPOSITORIES_ENV.to_owned(),
                self.repositories.join("\n"),
            ),
            (
                WORKTREE_LAYOUT_PROJECT_ROOT_ENV.to_owned(),
                self.project_root.to_string_lossy().into_owned(),
            ),
        ])
    }
}

/// The repository root behind `cwd`, for callers that already hold a [`GitClient`].
pub async fn worktree_root_of(git: &GitClient, cwd: &Path) -> Result<PathBuf, GitError> {
    git.worktree_root(cwd).await
}

/// Canonicalizes a worktree path the same way the client will store it.
pub fn canonical_worktree_path(path: &Path) -> PathBuf {
    canonicalize(path)
}

/// Request to validate or execute a thread workspace move into a target repository worktree.
#[derive(Debug, Clone)]
pub struct ThreadMoveRequest {
    /// Current workspace folder of the thread being moved.
    pub source_cwd: PathBuf,
    /// Destination repository checkout root.
    pub target_repo: PathBuf,
    /// Optional explicit destination worktree directory.
    pub target_worktree: Option<PathBuf>,
    /// Managed worktrees parent directory when `target_worktree` is `None`.
    pub worktrees_directory: Option<PathBuf>,
    /// Optional branch name to check out in the destination worktree.
    pub branch: Option<String>,
    /// Submodule checkout mode configured on the destination environment.
    pub submodules: WorktreeSubmodules,
    /// Whether the source thread has uncommitted submodule or parent gitlink modifications.
    pub has_dirty_submodules: bool,
}

/// Validated preflight plan for a thread workspace move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadMovePlan {
    pub source_root: PathBuf,
    pub target_repo_root: PathBuf,
    pub has_submodules: bool,
    pub submodules: WorktreeSubmodules,
}

/// Preflight check for moving a thread workspace.
///
/// - Refuses folders outside a Git repository (or unborn repositories without at least one commit)
///   so moving never leaves files behind or creates orphan destination folders.
/// - Permits repositories containing Git submodules and validates submodule checkout policy
///   before any destination files are written.
pub async fn validate_thread_move(
    git: &GitClient,
    request: &ThreadMoveRequest,
) -> Result<ThreadMovePlan, GitError> {
    if !git.is_repository(&request.source_cwd).await {
        return Err(GitError::NotARepository {
            path: request.source_cwd.clone(),
        });
    }
    let source_root = git.worktree_root(&request.source_cwd).await?;
    if git.try_rev_parse(&source_root, "HEAD").await?.is_none() {
        return Err(GitError::NotARepository {
            path: request.source_cwd.clone(),
        });
    }

    if !git.is_repository(&request.target_repo).await {
        return Err(GitError::NotARepository {
            path: request.target_repo.clone(),
        });
    }
    let target_repo_root = git.worktree_root(&request.target_repo).await?;
    let has_submodules =
        source_root.join(".gitmodules").is_file() || target_repo_root.join(".gitmodules").is_file();

    if has_submodules
        && request.has_dirty_submodules
        && request.submodules == WorktreeSubmodules::None
    {
        return Err(GitError::UnsafePath {
            path: source_root,
            reason: "cannot move uncommitted submodule or parent gitlink changes when worktree submodules are skipped",
        });
    }

    Ok(ThreadMovePlan {
        source_root,
        target_repo_root,
        has_submodules,
        submodules: request.submodules,
    })
}

/// Moves a thread workspace into a new destination worktree after validating Git repository and
/// submodule preconditions so failures never leave orphan worktree folders behind.
pub async fn move_thread_worktree(
    git: &GitClient,
    request: &ThreadMoveRequest,
) -> Result<CreatedWorktree, GitError> {
    let plan = validate_thread_move(git, request).await?;
    let create_req = CreateWorktreeRequest {
        repository: plan.target_repo_root,
        path: request.target_worktree.clone(),
        worktrees_directory: request.worktrees_directory.clone(),
        anchor: None,
        project_id: None,
        ref_name: Some("HEAD".to_owned()),
        new_branch: request.branch.clone(),
        detach: request.branch.is_none(),
        force: false,
        submodules: plan.submodules,
    };
    create_worktree(git, &create_req).await
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[tokio::test]
    async fn thread_move_refuses_non_git_folder_without_creating_orphan_files() {
        let non_git = tempdir().expect("non-git source");
        let target = tempdir().expect("target dir");
        let dest_worktree = target.path().join("orphan-check");
        let git = GitClient::new();

        let err = move_thread_worktree(
            &git,
            &ThreadMoveRequest {
                source_cwd: non_git.path().to_path_buf(),
                target_repo: target.path().to_path_buf(),
                target_worktree: Some(dest_worktree.clone()),
                worktrees_directory: None,
                branch: None,
                submodules: WorktreeSubmodules::TopLevel,
                has_dirty_submodules: false,
            },
        )
        .await
        .expect_err("non-git source must be refused");

        assert!(matches!(err, GitError::NotARepository { .. }));
        assert!(
            !dest_worktree.exists(),
            "refused move must not leave orphan destination directory behind"
        );
    }

    #[tokio::test]
    async fn thread_move_allows_clean_submodule_repo_and_guards_dirty_skip_mode() {
        let repo = tempdir().expect("git repo");
        let git = GitClient::new();
        git.init(repo.path(), Some("main")).await.expect("git init");
        git.config_set(repo.path(), "user.name", "Romulus Test")
            .await
            .expect("user.name");
        git.config_set(repo.path(), "user.email", "test@romulus.invalid")
            .await
            .expect("user.email");
        std::fs::write(repo.path().join(".gitmodules"), "[submodule \"libs/a\"]\n")
            .expect("write .gitmodules");
        git.stage_all(repo.path()).await.expect("stage");
        git.commit(
            repo.path(),
            &crate::git::CommitInput {
                message: "init with submodules".to_owned(),
                allow_empty: false,
                amend: false,
                no_verify: true,
                author: None,
            },
        )
        .await
        .expect("commit");

        let plan = validate_thread_move(
            &git,
            &ThreadMoveRequest {
                source_cwd: repo.path().to_path_buf(),
                target_repo: repo.path().to_path_buf(),
                target_worktree: None,
                worktrees_directory: None,
                branch: None,
                submodules: WorktreeSubmodules::TopLevel,
                has_dirty_submodules: false,
            },
        )
        .await
        .expect("clean submodule repository move should be allowed");
        assert!(plan.has_submodules);
        assert_eq!(plan.submodules, WorktreeSubmodules::TopLevel);

        let dirty_skip = validate_thread_move(
            &git,
            &ThreadMoveRequest {
                source_cwd: repo.path().to_path_buf(),
                target_repo: repo.path().to_path_buf(),
                target_worktree: None,
                worktrees_directory: None,
                branch: None,
                submodules: WorktreeSubmodules::None,
                has_dirty_submodules: true,
            },
        )
        .await;
        assert!(matches!(dirty_skip, Err(GitError::UnsafePath { .. })));
    }
}
