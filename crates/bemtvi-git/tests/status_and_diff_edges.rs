//! `diff_file` and `status` against git on edge cases: `core.safecrlf`, a conflict
//! inside a directory the current branch deleted, and a merge base that moves.

use std::path::{Path, PathBuf};
use std::process::Command;

use bemtvi_lua::{GitJob, GitValue};

fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "bemtvi test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "bemtvi test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bemtvi-gitedges-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// A fresh repository at `<scratch>/repo`, or `None` (skip) without the `git` CLI.
fn repo(name: &str) -> Option<PathBuf> {
    let dir = scratch(name);
    if !git(&dir, &["init", "-q", "-b", "main"]) {
        eprintln!("skip: the `git` CLI is not available");
        return None;
    }
    Some(dir)
}

fn diff_file(
    repo: &Path,
    file: &str,
    text: Option<&[u8]>,
) -> Result<GitValue, bemtvi_lua::GitError> {
    bemtvi_git::run_git_job(&GitJob::DiffFile {
        path: repo.to_string_lossy().into_owned(),
        file: repo.join(file).to_string_lossy().into_owned(),
        rev: None,
        merge_base: false,
        text: text.map(<[u8]>::to_vec),
    })
}

/// `git diff` never fails over `core.safecrlf=true`: it downgrades the round-trip
/// check to a warning. A buffer with mixed line endings under `core.autocrlf` must
/// still diff instead of rejecting.
#[test]
fn safecrlf_does_not_make_diff_file_reject() {
    let Some(repo) = repo("safecrlf") else {
        return;
    };
    std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-qm", "one"]));
    assert!(git(&repo, &["config", "core.autocrlf", "true"]));
    assert!(git(&repo, &["config", "core.safecrlf", "true"]));
    let mixed = b"one\r\ntwo\nTHREE\r\n";
    std::fs::write(repo.join("a.txt"), mixed).unwrap();
    for text in [None, Some(&mixed[..])] {
        match diff_file(&repo, "a.txt", text) {
            Ok(GitValue::Diff { .. }) => {}
            other => panic!(
                "diff_file (text {}) should diff, got {other:?}",
                text.is_some()
            ),
        }
    }
    let _ = std::fs::remove_dir_all(&repo);
}

fn status(
    repo: &Path,
    untracked_all: bool,
    ignored: bool,
) -> Result<GitValue, bemtvi_lua::GitError> {
    bemtvi_git::run_git_job(&GitJob::Status {
        path: repo.to_string_lossy().into_owned(),
        ignored,
        untracked_all,
        rev: None,
        merge_base: false,
        mtime: false,
    })
}

fn xy(v: Result<GitValue, bemtvi_lua::GitError>) -> Vec<String> {
    match v {
        Ok(GitValue::Status { entries, .. }) => entries
            .into_iter()
            .map(|e| format!("{}{} {}", e.index, e.worktree, e.path))
            .collect(),
        other => panic!("status should succeed, got {other:?}"),
    }
}

fn porcelain(repo: &Path, extra: &[&str]) -> Vec<String> {
    let out = Command::new("git")
        .current_dir(repo)
        .args(["status", "--porcelain", "--no-renames"])
        .args(extra)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    let mut v: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim_end_matches('/').to_string())
        .collect();
    v.sort();
    v
}

/// A delete/modify conflict on the only file of a directory the current branch
/// deleted: git lists `DU dir/f` and nothing untracked.
#[test]
fn a_conflict_in_a_directory_ours_deleted_has_no_untracked_twin() {
    let Some(repo) = repo("du-dir") else {
        return;
    };
    std::fs::create_dir_all(repo.join("dir")).unwrap();
    std::fs::write(repo.join("dir/f"), "base\n").unwrap();
    std::fs::write(repo.join("keep"), "k\n").unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-qm", "base"]));
    assert!(git(&repo, &["checkout", "-qb", "other"]));
    std::fs::write(repo.join("dir/f"), "theirs\n").unwrap();
    assert!(git(&repo, &["commit", "-qam", "theirs"]));
    assert!(git(&repo, &["checkout", "-q", "main"]));
    assert!(git(&repo, &["rm", "-q", "dir/f"]) && git(&repo, &["commit", "-qm", "ours"]));
    let _ = git(&repo, &["merge", "-q", "other"]);
    for all in [false, true] {
        let mut ours = xy(status(&repo, all, false));
        ours.sort();
        let theirs = porcelain(&repo, if all { &["-uall"] } else { &[] });
        assert_eq!(ours, theirs, "untracked_all={all}");
    }
    let _ = std::fs::remove_dir_all(&repo);
}

/// The same, with untracked files beside the unmerged one: they stay listed, and a
/// wholly untracked subdirectory still collapses, as git has it.
#[test]
fn a_conflict_in_a_directory_ours_deleted_keeps_its_untracked_neighbours() {
    let Some(repo) = repo("du-dir-neighbours") else {
        return;
    };
    std::fs::create_dir_all(repo.join("dir")).unwrap();
    std::fs::write(repo.join("dir/f"), "base\n").unwrap();
    std::fs::write(repo.join("keep"), "k\n").unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-qm", "base"]));
    assert!(git(&repo, &["checkout", "-qb", "other"]));
    std::fs::write(repo.join("dir/f"), "theirs\n").unwrap();
    assert!(git(&repo, &["commit", "-qam", "theirs"]));
    assert!(git(&repo, &["checkout", "-q", "main"]));
    assert!(git(&repo, &["rm", "-q", "dir/f"]) && git(&repo, &["commit", "-qm", "ours"]));
    let _ = git(&repo, &["merge", "-q", "other"]);
    std::fs::write(repo.join("dir/g"), "g\n").unwrap();
    std::fs::create_dir_all(repo.join("dir/sub")).unwrap();
    std::fs::write(repo.join("dir/sub/x"), "x\n").unwrap();
    std::fs::write(repo.join("dir/sub/y"), "y\n").unwrap();
    for all in [false, true] {
        let mut ours = xy(status(&repo, all, false));
        ours.sort();
        let theirs = porcelain(&repo, if all { &["-uall"] } else { &[] });
        assert_eq!(ours, theirs, "untracked_all={all}");
    }
    let _ = std::fs::remove_dir_all(&repo);
}

/// The merge base is remembered between calls; once `HEAD` moves (here, by merging the
/// branch), the next diff compares against the new merge base, not the remembered one.
#[test]
fn diff_file_merge_base_follows_a_moved_head() {
    let Some(repo) = repo("mb-moves") else {
        return;
    };
    std::fs::write(repo.join("a.txt"), "1\n").unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-qm", "base"]));
    assert!(git(&repo, &["checkout", "-qb", "side"]));
    std::fs::write(repo.join("a.txt"), "2\n").unwrap();
    assert!(git(&repo, &["commit", "-qam", "side"]));
    assert!(git(&repo, &["checkout", "-q", "main"]));
    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-qm", "main"]));
    let changed = |repo: &Path| match bemtvi_git::run_git_job(&GitJob::DiffFile {
        path: repo.to_string_lossy().into_owned(),
        file: repo.join("a.txt").to_string_lossy().into_owned(),
        rev: Some("side".into()),
        merge_base: true,
        text: None,
    }) {
        Ok(GitValue::Diff { changed, .. }) => changed,
        other => panic!("diff_file should diff, got {other:?}"),
    };
    assert_eq!(changed(&repo), 0, "a.txt matches the fork point");
    assert!(git(&repo, &["merge", "-q", "--no-edit", "side"]));
    assert_eq!(changed(&repo), 0, "after the merge the base is side itself");
    let _ = std::fs::remove_dir_all(&repo);
}

/// A buffer for a new file in a directory that does not exist yet (`:e new/dir/f.txt`)
/// is still inside the repository: `head` names the branch and `show` rejects
/// `ENOENT` ("no version at HEAD"), not `ENOREPO`.
#[test]
fn a_new_file_in_a_new_directory_is_inside_the_repository() {
    let Some(repo) = repo("newdir") else {
        return;
    };
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-qm", "one"]));
    let file = repo
        .join("new")
        .join("dir")
        .join("f.txt")
        .to_string_lossy()
        .into_owned();
    match bemtvi_git::run_git_job(&GitJob::Head { path: file.clone() }) {
        Ok(GitValue::Head { branch, .. }) => assert_eq!(branch.as_deref(), Some("main")),
        other => panic!("head of a new file in a new directory: {other:?}"),
    }
    match bemtvi_git::run_git_job(&GitJob::Show {
        file: file.clone(),
        rev: "HEAD".into(),
        merge_base: false,
    }) {
        Err(e) => assert_eq!(e.code, "ENOENT", "{e:?}"),
        other => panic!("show of a new file should reject ENOENT: {other:?}"),
    }
    match diff_file(&repo, "new/dir/f.txt", Some(b"x\n")) {
        Ok(GitValue::Diff { added, .. }) => assert_eq!(added, 1),
        other => panic!("diff_file of a new file: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&repo);
}
