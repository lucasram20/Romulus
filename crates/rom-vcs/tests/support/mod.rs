//! Fixtures shared by the integration tests: a real temporary repository, authors that do not
//! depend on the machine's Git config, and an exact snapshot of a working tree.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rom_vcs::{CommitInput, CommitOutcome, GitClient, Signature};

/// The author every fixture commit is written by.
pub const AUTHOR_NAME: &str = "Ada Lovelace";
/// The email every fixture commit is written by.
pub const AUTHOR_EMAIL: &str = "ada@example.test";

/// The identity fixture commits carry, so tests never read the machine's Git config.
pub fn author() -> Signature {
    Signature {
        name: AUTHOR_NAME.to_owned(),
        email: AUTHOR_EMAIL.to_owned(),
    }
}

/// Creates an empty repository whose initial branch is `main`, plus the client to drive it.
pub async fn init_repository() -> (tempfile::TempDir, GitClient) {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let git = GitClient::new();
    git.init(directory.path(), Some("main"))
        .await
        .expect("git init in a fresh temporary directory");
    (directory, git)
}

/// Writes `contents` to `relative` under `root`, creating parent directories.
pub fn write_file(root: &Path, relative: &str, contents: &str) -> PathBuf {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("the file's parent directory");
    }
    std::fs::write(&path, contents).expect("a writable fixture file");
    path
}

/// Stages everything and commits it as [`author`].
pub async fn commit_all(git: &GitClient, root: &Path, message: &str) -> CommitOutcome {
    git.stage_all(root).await.expect("git add --all");
    git.commit(
        root,
        &CommitInput {
            message: message.to_owned(),
            author: Some(author()),
            ..CommitInput::default()
        },
    )
    .await
    .expect("git commit")
}

/// A repository with one commit holding `README.md`.
pub async fn initialized_repository() -> (tempfile::TempDir, GitClient) {
    let (directory, git) = init_repository().await;
    write_file(directory.path(), "README.md", "# fixture\n");
    let outcome = commit_all(&git, directory.path(), "initial commit").await;
    assert!(
        outcome.created,
        "the fixture's first commit must be created"
    );
    (directory, git)
}

/// Every file under `root` with its exact bytes, ignoring Git's own metadata directory.
///
/// Paths are `/`-separated so a snapshot compares across platforms.
pub fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    collect_files(root, root, &mut files);
    files
}

fn collect_files(root: &Path, directory: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if path.file_name().is_some_and(|name| name == ".git") {
                continue;
            }
            collect_files(root, &path, files);
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        let key = relative.to_string_lossy().replace('\\', "/");
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        files.insert(key, bytes);
    }
}

/// The names under `root` as `/`-separated paths, without contents.
pub fn snapshot_names(root: &Path) -> Vec<String> {
    snapshot(root).into_keys().collect()
}
