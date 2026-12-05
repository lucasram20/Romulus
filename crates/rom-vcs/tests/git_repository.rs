//! Real Git, real repositories: every test drives the `git` binary against a temporary directory.

mod support;

use std::path::Path;

use rom_vcs::{
    CommitInput, CreateRefRequest, DiffEngine, DiffOptions, GitClient, GitError, LogInput, RefKind,
    RemoteLocation, SwitchRefRequest, reject_git_internals_path, reject_overlapping_paths,
    validate_ref_name,
};
use support::{
    AUTHOR_EMAIL, AUTHOR_NAME, author, commit_all, init_repository, initialized_repository,
    write_file,
};

#[tokio::test]
async fn init_leaves_the_initial_branch_unborn_and_clean() {
    let (directory, git) = init_repository().await;

    let status = git.status(directory.path()).await.expect("git status");
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert!(status.is_unborn, "a fresh repository has no first commit");
    assert_eq!(status.head_sha, None);
    assert!(!status.is_dirty);
    assert!(!status.is_detached);
    assert_eq!(status.changed_files(), 0);

    assert!(git.is_repository(directory.path()).await);
    assert_eq!(
        git.worktree_root(directory.path()).await.expect("a root"),
        rom_vcs::canonicalize(directory.path())
    );
}

#[tokio::test]
async fn a_directory_that_is_not_a_repository_has_no_root() {
    let directory = tempfile::tempdir().expect("a temporary directory");

    assert!(!GitClient::new().is_repository(directory.path()).await);

    let error = GitClient::new()
        .worktree_root(directory.path())
        .await
        .expect_err("a plain directory has no worktree root");
    assert!(matches!(error, GitError::Command { .. }), "{error}");
}

#[tokio::test]
async fn status_of_a_missing_directory_is_an_io_error() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let missing = directory.path().join("gone");

    let error = GitClient::new()
        .status(&missing)
        .await
        .expect_err("a missing directory cannot be inspected");
    assert!(matches!(error, GitError::Io { .. }), "{error}");
}

#[tokio::test]
async fn stage_all_records_a_first_commit_with_the_requested_author() {
    let (directory, git) = init_repository().await;
    write_file(directory.path(), "README.md", "# fixture\n");
    write_file(
        directory.path(),
        "src/lib.rs",
        "pub fn answer() -> u8 { 42 }\n",
    );

    git.stage_all(directory.path())
        .await
        .expect("git add --all");
    let staged = git.status(directory.path()).await.expect("git status");
    assert_eq!(staged.staged, 2, "both new files are staged");
    assert_eq!(staged.untracked, 0);
    assert!(staged.is_dirty);

    let outcome = git
        .commit(
            directory.path(),
            &CommitInput {
                message: "first commit".to_owned(),
                author: Some(author()),
                ..CommitInput::default()
            },
        )
        .await
        .expect("git commit");
    assert!(outcome.created);
    let sha = outcome.sha.expect("a commit id");
    assert_eq!(sha.len(), 40);

    let status = git.status(directory.path()).await.expect("git status");
    assert!(!status.is_dirty);
    assert!(!status.is_unborn);
    assert_eq!(status.head_sha.as_deref(), Some(sha.as_str()));

    let commits = git
        .log_commits(directory.path(), &LogInput::default())
        .await
        .expect("git log");
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].sha, sha);
    assert_eq!(commits[0].subject, "first commit");
    assert_eq!(commits[0].author_name, AUTHOR_NAME);
    assert_eq!(commits[0].author_email, AUTHOR_EMAIL);
    assert!(commits[0].authored_at.is_some());
}

#[tokio::test]
async fn a_commit_with_nothing_staged_reports_no_commit() {
    let (directory, git) = initialized_repository().await;

    let outcome = git
        .commit(
            directory.path(),
            &CommitInput {
                message: "nothing to see".to_owned(),
                author: Some(author()),
                ..CommitInput::default()
            },
        )
        .await
        .expect("a quiet commit call");
    assert!(!outcome.created);
    assert_eq!(outcome.sha, None);
    assert!(outcome.summary.contains("nothing staged"), "{outcome:?}");
}

#[tokio::test]
async fn an_empty_commit_message_is_refused() {
    let (directory, git) = initialized_repository().await;

    let error = git
        .commit(
            directory.path(),
            &CommitInput {
                message: "   ".to_owned(),
                ..CommitInput::default()
            },
        )
        .await
        .expect_err("a blank message cannot become a commit");
    assert!(matches!(error, GitError::Parse { .. }), "{error}");
}

#[tokio::test]
async fn status_counts_untracked_staged_and_deleted_paths() {
    let (directory, git) = initialized_repository().await;
    let root = directory.path();

    write_file(root, "notes/scratch.md", "untracked\n");
    let status = git.status(root).await.expect("git status");
    assert_eq!(status.untracked, 1);
    assert!(status.is_dirty);

    write_file(root, "README.md", "# fixture, edited\n");
    let status = git.status(root).await.expect("git status");
    assert_eq!(status.unstaged, 1, "the tracked edit is an unstaged change");

    git.stage_all(root).await.expect("git add --all");
    let staged = git.status(root).await.expect("git status");
    assert_eq!(staged.staged, 2, "the edit and the new file are staged");
    assert_eq!(staged.untracked, 0);
    assert_eq!(staged.changed_files(), 2);

    rm(&root.join("README.md"));
    let after_delete = git.status(root).await.expect("git status");
    assert!(after_delete.is_dirty);
    assert!(
        after_delete.staged >= 2,
        "the edited and the new file are still staged: {after_delete:?}"
    );
}

#[tokio::test]
async fn create_ref_and_switch_ref_move_head_and_flags_the_current_branch() {
    let (directory, git) = initialized_repository().await;
    let root = directory.path();

    git.create_ref(
        root,
        &CreateRefRequest {
            name: "feature/one".to_owned(),
            start_point: Some("main".to_owned()),
            force: false,
        },
    )
    .await
    .expect("git branch feature/one");

    let refs = git.list_refs(root).await.expect("git for-each-ref");
    let feature = refs
        .iter()
        .find(|entry| entry.name == "feature/one")
        .expect("the new branch is listed");
    assert_eq!(feature.kind, RefKind::LocalBranch);
    assert_eq!(feature.full_name, "refs/heads/feature/one");
    assert!(!feature.is_current, "HEAD has not moved yet");
    assert!(!feature.is_default);

    let main = refs
        .iter()
        .find(|entry| entry.name == "main")
        .expect("the repository's own branch");
    assert!(main.is_current);
    assert!(main.is_default, "main is the fallback default branch");

    git.switch_ref(
        root,
        &SwitchRefRequest {
            name: "feature/one".to_owned(),
            create: false,
            start_point: None,
            force: false,
        },
    )
    .await
    .expect("git switch feature/one");

    let status = git.status(root).await.expect("git status");
    assert_eq!(status.branch.as_deref(), Some("feature/one"));

    let refs = git.list_refs(root).await.expect("git for-each-ref");
    let feature = refs
        .iter()
        .find(|entry| entry.name == "feature/one")
        .expect("the switched branch");
    assert!(feature.is_current);
}

#[tokio::test]
async fn switch_ref_can_create_the_branch_it_switches_to() {
    let (directory, git) = initialized_repository().await;
    let root = directory.path();

    git.switch_ref(
        root,
        &SwitchRefRequest {
            name: "topic/from-head".to_owned(),
            create: true,
            start_point: None,
            force: false,
        },
    )
    .await
    .expect("git switch --create topic/from-head");

    let status = git.status(root).await.expect("git status");
    assert_eq!(status.branch.as_deref(), Some("topic/from-head"));
    assert!(!status.is_unborn);
}

#[tokio::test]
async fn refs_are_validated_before_git_runs() {
    assert!(validate_ref_name("feature/one").is_ok());
    for invalid in ["bad..name", "has space", "-leading-dash", "trailing/", ""] {
        assert!(
            validate_ref_name(invalid).is_err(),
            "`{invalid}` must not be accepted"
        );
    }

    let (directory, git) = initialized_repository().await;
    let error = git
        .create_ref(
            directory.path(),
            &CreateRefRequest {
                name: "bad..name".to_owned(),
                start_point: None,
                force: false,
            },
        )
        .await
        .expect_err("a malformed ref name never reaches git");
    assert!(matches!(error, GitError::InvalidRef { .. }), "{error}");
}

#[tokio::test]
async fn a_start_point_without_create_is_refused() {
    let (directory, git) = initialized_repository().await;

    let error = git
        .switch_ref(
            directory.path(),
            &SwitchRefRequest {
                name: "main".to_owned(),
                create: false,
                start_point: Some("HEAD~1".to_owned()),
                force: false,
            },
        )
        .await
        .expect_err("a start point only applies to --create or --detach");
    assert!(matches!(error, GitError::InvalidRef { .. }), "{error}");
}

#[tokio::test]
async fn log_commits_reads_newest_first_and_honours_the_limit() {
    let (directory, git) = initialized_repository().await;
    let root = directory.path();

    for index in 1..=3u8 {
        write_file(root, "count.txt", &format!("{index}\n"));
        commit_all(&git, root, &format!("bump {index}")).await;
    }

    let commits = git
        .log_commits(
            root,
            &LogInput {
                limit: 2,
                ..LogInput::default()
            },
        )
        .await
        .expect("git log");
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].subject, "bump 3");
    assert_eq!(commits[1].subject, "bump 2");

    let all = git
        .log_commits(
            root,
            &LogInput {
                limit: 50,
                skip: 1,
                ..LogInput::default()
            },
        )
        .await
        .expect("git log");
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].subject, "bump 2");

    let ranged = git
        .log_commits(
            root,
            &LogInput {
                limit: 50,
                revision_range: Some("HEAD~1..HEAD".to_owned()),
                ..LogInput::default()
            },
        )
        .await
        .expect("git log");
    assert_eq!(ranged.len(), 1);
    assert_eq!(ranged[0].subject, "bump 3");
}

#[tokio::test]
async fn repository_identity_normalizes_an_https_origin() {
    let (directory, git) = initialized_repository().await;
    let root = directory.path();
    git.config_set(
        root,
        "remote.origin.url",
        "https://github.com/acme/widgets.git",
    )
    .await
    .expect("git config remote.origin.url");

    let identity = git
        .repository_identity(root, None)
        .await
        .expect("repository identity");
    assert_eq!(identity.remote_name.as_deref(), Some("origin"));
    assert_eq!(identity.host.as_deref(), Some("github.com"));
    assert_eq!(identity.owner.as_deref(), Some("acme"));
    assert_eq!(identity.name.as_deref(), Some("widgets"));
    assert_eq!(identity.slug().as_deref(), Some("acme/widgets"));
    assert_eq!(
        identity.normalized_remote_url.as_deref(),
        Some("https://github.com/acme/widgets")
    );
    assert!(
        identity
            .git_dir
            .as_ref()
            .is_some_and(|dir| dir.ends_with(".git"))
    );
}

#[tokio::test]
async fn repository_identity_without_a_remote_keeps_the_root() {
    let (directory, git) = initialized_repository().await;

    let identity = git
        .repository_identity(directory.path(), None)
        .await
        .expect("repository identity");
    assert_eq!(identity.remote_name, None);
    assert_eq!(identity.host, None);
    assert_eq!(identity.slug(), None);
    assert_eq!(identity.root_path, rom_vcs::canonicalize(directory.path()));
}

#[tokio::test]
async fn a_named_remote_wins_over_origin() {
    let (directory, git) = initialized_repository().await;
    let root = directory.path();
    git.config_set(root, "remote.origin.url", "git@github.com:acme/widgets.git")
        .await
        .expect("remote.origin.url");
    git.config_set(root, "remote.upstream.url", "git@gitlab.com:acme/forks.git")
        .await
        .expect("remote.upstream.url");

    let remotes = git.remotes(root).await.expect("git config --get-regexp");
    let mut names: Vec<&str> = remotes.iter().map(|entry| entry.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, vec!["origin", "upstream"]);

    let origin = git
        .repository_identity(root, None)
        .await
        .expect("the default remote");
    assert_eq!(origin.host.as_deref(), Some("github.com"));

    let upstream = git
        .repository_identity(root, Some("upstream"))
        .await
        .expect("the named remote");
    assert_eq!(upstream.host.as_deref(), Some("gitlab.com"));
    assert_eq!(upstream.slug().as_deref(), Some("acme/forks"));
}

#[tokio::test]
async fn remote_locations_cover_the_urls_git_accepts() {
    let https = RemoteLocation::parse("https://github.com/acme/widgets.git").expect("https");
    assert_eq!(https.host, "github.com");
    assert_eq!(https.owner, "acme");
    assert_eq!(https.name, "widgets");
    assert_eq!(https.url, "https://github.com/acme/widgets");

    let scp = RemoteLocation::parse("git@gitlab.com:group/sub/project.git").expect("scp-like");
    assert_eq!(scp.host, "gitlab.com");
    assert_eq!(scp.owner, "group/sub");
    assert_eq!(scp.name, "project");

    let ssh = RemoteLocation::parse("ssh://git@codeberg.org/acme/widgets").expect("ssh");
    assert_eq!(ssh.host, "codeberg.org");
    assert_eq!(ssh.owner, "acme");
    assert_eq!(ssh.name, "widgets");

    assert_eq!(RemoteLocation::parse(""), None);
    assert_eq!(RemoteLocation::parse("/home/ada/repository"), None);
    assert_eq!(RemoteLocation::parse("https://github.com/only-owner"), None);
}

#[tokio::test]
async fn paths_into_git_metadata_are_rejected() {
    let (directory, _git) = initialized_repository().await;
    let root = rom_vcs::canonicalize(directory.path());

    for relative in [".git", ".git/config", "src/.git/hooks", ".GIT/HEAD"] {
        let candidate = root.join(relative);
        assert!(
            reject_git_internals_path(&candidate).is_err(),
            "`{relative}` must be rejected"
        );
    }
    assert!(reject_git_internals_path(&root.join("src/main.rs")).is_ok());
    assert!(
        reject_git_internals_path(Path::new("relative/.git")).is_err(),
        "a relative path is still judged by its components"
    );

    assert!(reject_overlapping_paths(&root, &root.join("src")).is_err());
    assert!(reject_overlapping_paths(&root.join("src"), &root).is_err());
    assert!(reject_overlapping_paths(&root.join("src"), &root.join("tests")).is_ok());

    let error = reject_git_internals_path(&root.join(".git/config"))
        .expect_err("Git's metadata directory is never a worktree");
    assert!(matches!(error, GitError::UnsafePath { .. }), "{error}");
}

#[tokio::test]
async fn diff_against_head_reports_one_modified_file() {
    let (directory, git) = initialized_repository().await;
    let root = directory.path();
    let engine = DiffEngine::new(git.clone());

    let summary = engine
        .diff_against_head(root, &DiffOptions::default())
        .await
        .expect("an empty diff");
    assert!(summary.is_empty());
    assert_eq!(summary.unified, "");

    write_file(root, "README.md", "# fixture\n\nmore\n");
    write_file(root, "added.txt", "new\n");
    let summary = engine
        .diff_against_head(root, &DiffOptions::default())
        .await
        .expect("a diff against HEAD");
    assert!(!summary.is_empty());
    assert!(!summary.truncated, "the patch fits the limit");

    let readme = summary
        .files
        .iter()
        .find(|file| file.path == "README.md")
        .expect("the modified file");
    assert_eq!(readme.status, rom_vcs::FileStatus::Modified);
    assert!(readme.additions >= 1);
    assert!(summary.patch().contains("+more"));

    let added = summary
        .files
        .iter()
        .find(|file| file.path == "added.txt")
        .expect("the untracked file is part of a working-tree diff");
    assert_eq!(added.status, rom_vcs::FileStatus::Added);
}

#[tokio::test]
async fn diff_refs_reports_an_added_and_a_deleted_file() {
    let (directory, git) = initialized_repository().await;
    let root = directory.path();
    let engine = DiffEngine::new(git.clone());
    let base = git.rev_parse(root, "HEAD").await.expect("HEAD");

    write_file(root, "added.txt", "one\ntwo\n");
    git.stage_all(root).await.expect("git add --all");
    rm(&root.join("README.md"));
    let head = commit_all(&git, root, "add and delete").await;
    let head = head.sha.expect("the second commit");

    let summary = engine
        .diff_refs(root, &base, &head, &DiffOptions::default())
        .await
        .expect("a diff between commits");
    let added = summary
        .files
        .iter()
        .find(|file| file.path == "added.txt")
        .expect("the added file");
    assert_eq!(added.status, rom_vcs::FileStatus::Added);
    let deleted = summary
        .files
        .iter()
        .find(|file| file.path == "README.md")
        .expect("the deleted file");
    assert_eq!(deleted.status, rom_vcs::FileStatus::Deleted);
    assert_eq!(deleted.additions, 0);
    assert!(deleted.deletions >= 1);
}

#[tokio::test]
async fn diff_options_limit_the_paths_and_ignore_whitespace() {
    let (directory, git) = initialized_repository().await;
    let root = directory.path();
    let engine = DiffEngine::new(git.clone());

    write_file(root, "README.md", "# fixture  \n");
    write_file(root, "other.txt", "other\n");

    let narrowed = engine
        .diff_against_head(
            root,
            &DiffOptions {
                paths: vec!["other.txt".to_owned()],
                ..DiffOptions::default()
            },
        )
        .await
        .expect("a path-limited diff");
    assert_eq!(narrowed.files.len(), 1);
    assert_eq!(narrowed.files[0].path, "other.txt");

    let ignoring = engine
        .diff_against_head(
            root,
            &DiffOptions {
                ignore_whitespace: true,
                paths: vec!["README.md".to_owned()],
                ..DiffOptions::default()
            },
        )
        .await
        .expect("a whitespace-insensitive diff");
    assert!(
        ignoring.is_empty(),
        "trailing whitespace alone is not a change: {ignoring:?}"
    );
}

#[tokio::test]
async fn diff_text_marks_binary_content_and_keeps_text_hunks() {
    let text = DiffEngine::diff_text("a.txt", "a.txt", "one\n", "one\ntwo\n", 3);
    assert_eq!(text.status, rom_vcs::FileStatus::Modified);
    assert!(!text.is_binary);
    assert_eq!(text.additions, 1);
    assert_eq!(text.deletions, 0);
    let patch = text.patch.expect("text gets a patch");
    assert!(patch.contains("--- a.txt"));
    assert!(patch.contains("+++ a.txt"));
    assert!(patch.contains("+two"));

    let binary = DiffEngine::diff_text("blob", "blob", "a\u{0}b", "c\u{0}d", 3);
    assert!(binary.is_binary);
    assert_eq!(binary.patch, None);
}

#[tokio::test]
async fn push_and_pull_fail_cleanly_without_a_remote() {
    let (directory, git) = initialized_repository().await;
    let root = directory.path();

    let push = git
        .push(
            root,
            &rom_vcs::PushInput {
                remote: Some("origin".to_owned()),
                branch: Some("main".to_owned()),
                ..rom_vcs::PushInput::default()
            },
        )
        .await;
    assert!(
        matches!(push, Err(GitError::Command { .. })),
        "a repository without a remote cannot push"
    );

    let pull = git
        .pull(
            root,
            &rom_vcs::PullInput {
                remote: Some("origin".to_owned()),
                branch: Some("main".to_owned()),
                ff_only: true,
                ..rom_vcs::PullInput::default()
            },
        )
        .await;
    assert!(
        matches!(pull, Err(GitError::Command { .. })),
        "a repository without a remote cannot pull"
    );
}

fn rm(path: &std::path::Path) {
    std::fs::remove_file(path).expect("the fixture file is removable");
}
