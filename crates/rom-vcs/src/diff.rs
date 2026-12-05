//! Diffs: unified patches, per-file stats and statuses from Git, plus an in-memory fallback.

use std::path::Path;

use similar::{ChangeTag, TextDiff};

use crate::error::{DiffError, GitError};
use crate::git::{GitClient, GitInvocation};

/// What happened to one path between two revisions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    #[default]
    Modified,
    Deleted,
    Renamed,
    Copied,
    /// The file's mode changed, for example a symlink replacing a regular file.
    TypeChanged,
    Unmerged,
    Unknown,
}

impl FileStatus {
    /// The single letter Git prints for this status.
    pub fn letter(self) -> char {
        match self {
            Self::Added => 'A',
            Self::Modified => 'M',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
            Self::Copied => 'C',
            Self::TypeChanged => 'T',
            Self::Unmerged => 'U',
            Self::Unknown => '?',
        }
    }

    /// Reads a `git diff --name-status` code, ignoring any similarity score.
    pub fn from_code(code: &str) -> Self {
        match code.chars().next() {
            Some('A') => Self::Added,
            Some('M') => Self::Modified,
            Some('D') => Self::Deleted,
            Some('R') => Self::Renamed,
            Some('C') => Self::Copied,
            Some('T') => Self::TypeChanged,
            Some('U') => Self::Unmerged,
            _ => Self::Unknown,
        }
    }
}

/// One path's part of a diff.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileDiff {
    /// The path as it is on the newer side; the deleted path for a deletion.
    pub path: String,
    /// The older path, present only for renames and copies.
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub additions: u32,
    pub deletions: u32,
    pub is_binary: bool,
    /// This path's own patch text, when Git printed one.
    pub patch: Option<String>,
}

impl FileDiff {
    /// `old -> new` for a rename, otherwise the path.
    pub fn display_path(&self) -> String {
        match &self.old_path {
            Some(old) => format!("{old} -> {}", self.path),
            None => self.path.clone(),
        }
    }
}

/// A whole diff: the raw patch plus the per-file breakdown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffSummary {
    pub unified: String,
    pub files: Vec<FileDiff>,
    pub additions: u32,
    pub deletions: u32,
    /// The patch hit the output limit, so it may end mid-file.
    pub truncated: bool,
}

impl DiffSummary {
    /// Whether the diff touches no path.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The patch text a caller shows when it wants one blob.
    pub fn patch(&self) -> &str {
        &self.unified
    }
}

/// How to compute a diff.
#[derive(Debug, Clone)]
pub struct DiffOptions {
    pub ignore_whitespace: bool,
    pub context_lines: u32,
    /// Limits the diff to these repository-relative paths; empty means everything.
    pub paths: Vec<String>,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            ignore_whitespace: false,
            context_lines: 3,
            paths: Vec::new(),
        }
    }
}

/// Computes diffs from Git, with an in-memory fallback for text that is not committed.
#[derive(Debug, Clone)]
pub struct DiffEngine {
    git: GitClient,
}

impl DiffEngine {
    /// Builds an engine over an existing Git client.
    pub fn new(git: GitClient) -> Self {
        Self { git }
    }

    /// The Git client behind this engine.
    pub fn git(&self) -> &GitClient {
        &self.git
    }

    /// Diffs two revisions.
    pub async fn diff_refs(
        &self,
        cwd: &Path,
        from: &str,
        to: &str,
        options: &DiffOptions,
    ) -> Result<DiffSummary, DiffError> {
        self.compute(cwd, DiffTarget::Between(from, to), options)
            .await
    }

    /// Diffs one revision against the working tree, index included.
    pub async fn diff_against_commit(
        &self,
        cwd: &Path,
        base: &str,
        options: &DiffOptions,
    ) -> Result<DiffSummary, DiffError> {
        self.compute(cwd, DiffTarget::AgainstWorktree(base), options)
            .await
    }

    /// Diffs HEAD against the working tree, index included.
    pub async fn diff_against_head(
        &self,
        cwd: &Path,
        options: &DiffOptions,
    ) -> Result<DiffSummary, DiffError> {
        self.diff_against_commit(cwd, "HEAD", options).await
    }

    async fn compute(
        &self,
        cwd: &Path,
        target: DiffTarget<'_>,
        options: &DiffOptions,
    ) -> Result<DiffSummary, DiffError> {
        let patch_args = self.diff_args(target, options, &["--patch"]);
        let patch = self
            .git
            .invoke(cwd, "diff", &GitInvocation::new(patch_args))
            .await?;

        let status_args = self.diff_args(target, options, &["--name-status", "-z"]);
        let statuses = self
            .git
            .invoke(cwd, "diff", &GitInvocation::new(status_args))
            .await?;

        let stat_args = self.diff_args(target, options, &["--numstat", "-z"]);
        let stats = self
            .git
            .invoke(cwd, "diff", &GitInvocation::new(stat_args))
            .await?;

        let entries = parse_name_status(&statuses.stdout);
        let counts = parse_numstat(&stats.stdout);
        let sections = split_patch_sections(&patch.stdout);

        let mut files = Vec::with_capacity(entries.len());
        for (index, entry) in entries.into_iter().enumerate() {
            let count = counts.get(index);
            let patch_text = (sections.len() == counts.len())
                .then(|| sections.get(index).cloned())
                .flatten();
            files.push(FileDiff {
                path: entry.path,
                old_path: entry.old_path,
                status: entry.status,
                additions: count.map_or(0, |value| value.additions),
                deletions: count.map_or(0, |value| value.deletions),
                is_binary: count.is_some_and(|value| value.is_binary),
                patch: patch_text,
            });
        }

        // `git diff <base>` reports tracked paths only. An untracked file is absent from `base`
        // too, so a working-tree diff shows it as an addition.
        let mut unified = patch.stdout;
        if matches!(target, DiffTarget::AgainstWorktree(_)) {
            for relative in self.untracked_paths(cwd, options).await? {
                let file = read_untracked_file(cwd, &relative, options)?;
                unified.push_str(file.patch.as_deref().unwrap_or_default());
                files.push(file);
            }
        }

        let additions: u32 = files.iter().map(|file| file.additions).sum();
        let deletions: u32 = files.iter().map(|file| file.deletions).sum();

        Ok(DiffSummary {
            unified,
            files,
            additions,
            deletions,
            truncated: patch.truncated || statuses.truncated || stats.truncated,
        })
    }

    /// The repository-relative paths Git reports as untracked and not ignored.
    async fn untracked_paths(
        &self,
        cwd: &Path,
        options: &DiffOptions,
    ) -> Result<Vec<String>, DiffError> {
        let mut args = vec![
            "-c".to_owned(),
            "core.quotepath=false".to_owned(),
            "ls-files".to_owned(),
            "--others".to_owned(),
            "--exclude-standard".to_owned(),
            "-z".to_owned(),
            "--".to_owned(),
        ];
        args.extend(options.paths.iter().cloned());
        let output = self
            .git
            .invoke(cwd, "ls-files", &GitInvocation::new(args))
            .await?;
        Ok(output
            .stdout
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect())
    }

    fn diff_args(
        &self,
        target: DiffTarget<'_>,
        options: &DiffOptions,
        extra: &[&str],
    ) -> Vec<String> {
        let mut args = vec![
            "-c".to_owned(),
            "core.quotepath=false".to_owned(),
            "diff".to_owned(),
        ];
        args.extend(
            [
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--find-renames",
            ]
            .iter()
            .map(|value| (*value).to_owned()),
        );
        for value in extra {
            args.push((*value).to_owned());
        }
        if options.ignore_whitespace {
            args.push("--ignore-all-space".to_owned());
        }
        args.push(format!("--unified={}", options.context_lines));
        match target {
            DiffTarget::Between(from, to) => {
                args.push(from.to_owned());
                args.push(to.to_owned());
            }
            DiffTarget::AgainstWorktree(base) => args.push(base.to_owned()),
        }
        args.push("--".to_owned());
        args.extend(options.paths.iter().cloned());
        args
    }

    /// Diffs two strings in memory, for files Git does not have yet.
    pub fn diff_text(
        old_path: &str,
        new_path: &str,
        old_text: &str,
        new_text: &str,
        context_lines: u32,
    ) -> FileDiff {
        let old_binary = looks_binary(old_text.as_bytes());
        let new_binary = looks_binary(new_text.as_bytes());
        if old_binary || new_binary {
            return FileDiff {
                path: new_path.to_owned(),
                old_path: None,
                status: if old_binary && new_binary {
                    FileStatus::Modified
                } else {
                    FileStatus::Added
                },
                additions: 0,
                deletions: 0,
                is_binary: true,
                patch: None,
            };
        }

        let text_diff = TextDiff::from_lines(old_text, new_text);
        let patch = text_diff
            .unified_diff()
            .context_radius(context_lines as usize)
            .header(old_path, new_path)
            .to_string();
        let mut additions = 0;
        let mut deletions = 0;
        for change in text_diff.iter_all_changes() {
            match change.tag() {
                ChangeTag::Insert => additions += 1,
                ChangeTag::Delete => deletions += 1,
                ChangeTag::Equal => {}
            }
        }

        FileDiff {
            path: new_path.to_owned(),
            old_path: (old_path != new_path).then(|| old_path.to_owned()),
            status: if old_text.is_empty() && !new_text.is_empty() {
                FileStatus::Added
            } else if new_text.is_empty() && !old_text.is_empty() {
                FileStatus::Deleted
            } else {
                FileStatus::Modified
            },
            additions,
            deletions,
            is_binary: false,
            patch: Some(patch),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum DiffTarget<'a> {
    Between(&'a str, &'a str),
    AgainstWorktree(&'a str),
}

struct DiffEntry {
    status: FileStatus,
    path: String,
    old_path: Option<String>,
}

struct DiffCount {
    additions: u32,
    deletions: u32,
    is_binary: bool,
}

fn parse_name_status(stdout: &str) -> Vec<DiffEntry> {
    let fields: Vec<&str> = stdout.split('\0').collect();
    let mut entries = Vec::new();
    let mut index = 0;
    while index < fields.len() {
        let field = fields[index];
        index += 1;
        if field.is_empty() {
            continue;
        }
        let status = FileStatus::from_code(field);
        let renames = matches!(status, FileStatus::Renamed | FileStatus::Copied);
        if renames {
            let old_path = fields.get(index).copied().unwrap_or_default();
            let new_path = fields.get(index + 1).copied().unwrap_or_default();
            index += 2;
            if new_path.is_empty() {
                continue;
            }
            entries.push(DiffEntry {
                status,
                path: new_path.to_owned(),
                old_path: Some(old_path.to_owned()),
            });
        } else {
            let path = fields.get(index).copied().unwrap_or_default();
            index += 1;
            if path.is_empty() {
                continue;
            }
            entries.push(DiffEntry {
                status,
                path: path.to_owned(),
                old_path: None,
            });
        }
    }
    entries
}

fn parse_numstat(stdout: &str) -> Vec<DiffCount> {
    let fields: Vec<&str> = stdout.split('\0').collect();
    let mut counts = Vec::new();
    let mut index = 0;
    while index < fields.len() {
        let field = fields[index];
        index += 1;
        if field.is_empty() {
            continue;
        }
        let mut parts = field.splitn(3, '\t');
        let additions = parts.next().unwrap_or_default();
        let deletions = parts.next().unwrap_or_default();
        let path = parts.next().unwrap_or_default();
        let is_binary = additions == "-" || deletions == "-";
        // A rename record leaves the path field empty and names both paths next.
        if path.is_empty() {
            index += 2;
        }
        counts.push(DiffCount {
            additions: additions.parse::<u32>().unwrap_or_default(),
            deletions: deletions.parse::<u32>().unwrap_or_default(),
            is_binary,
        });
    }
    counts
}

/// Splits a patch at its `diff --git` headers, in the order Git printed them.
fn split_patch_sections(patch: &str) -> Vec<String> {
    let mut sections: Vec<String> = Vec::new();
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            sections.push(String::new());
        }
        if let Some(section) = sections.last_mut() {
            section.push_str(line);
        }
    }
    sections
}

fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|byte| *byte == 0)
}

/// Builds the `Added` entry an untracked path contributes to a working-tree diff.
///
/// `git diff` never reports an untracked path, so its patch is rendered here from the file's
/// bytes, in the shape Git prints for a new file.
fn read_untracked_file(
    cwd: &Path,
    relative: &str,
    options: &DiffOptions,
) -> Result<FileDiff, DiffError> {
    let path = cwd.join(relative);
    let bytes = std::fs::read(&path).map_err(|source| {
        DiffError::Git(GitError::Io {
            operation: "read_untracked_file",
            path: path.clone(),
            source,
        })
    })?;
    if looks_binary(&bytes) {
        return Ok(FileDiff {
            path: relative.to_owned(),
            old_path: None,
            status: FileStatus::Added,
            additions: 0,
            deletions: 0,
            is_binary: true,
            patch: None,
        });
    }
    let text = String::from_utf8_lossy(&bytes);
    let text_diff = TextDiff::from_lines("", text.as_ref());
    let body = text_diff
        .unified_diff()
        .context_radius(options.context_lines as usize)
        .header("/dev/null", &format!("b/{relative}"))
        .to_string();
    let additions = text_diff
        .iter_all_changes()
        .filter(|change| matches!(change.tag(), ChangeTag::Insert))
        .count() as u32;
    Ok(FileDiff {
        path: relative.to_owned(),
        old_path: None,
        status: FileStatus::Added,
        additions,
        deletions: 0,
        is_binary: false,
        patch: Some(format!(
            "diff --git a/{relative} b/{relative}\nnew file mode 100644\n{body}"
        )),
    })
}
