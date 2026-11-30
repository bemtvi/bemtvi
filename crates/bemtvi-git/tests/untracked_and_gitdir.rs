//! `diff_file` says whether a file is untracked, and a path inside a repository's
//! `.git` directory is not part of its worktree: `diff_file`, `show` and `blame`
//! reject it `ENOREPO`, as they do a file outside any repository.

use std::path::{Path, PathBuf};
use std::process::Command;

use bemtvi_lua::{GitError, GitJob, GitValue};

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

/// A fresh repository with one committed file, `a.txt`, or `None` (skip) without
/// the `git` CLI.
fn repo(name: &str) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(format!(
        "bemtvi-untracked-gitdir-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if !git(&dir, &["init", "-q", "-b", "main"]) {
        eprintln!("skip: the `git` CLI is not available");
        return None;
    }
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    assert!(git(&dir, &["add", "a.txt"]));
    assert!(git(&dir, &["commit", "-q", "-m", "one"]));
    Some(dir)
}

fn diff_file(repo: &Path, file: &str) -> Result<GitValue, GitError> {
    bemtvi_git::run_git_job(&GitJob::DiffFile {
        path: repo.join(file).to_string_lossy().into_owned(),
        file: repo.join(file).to_string_lossy().into_owned(),
        rev: None,
        merge_base: false,
        text: None,
    })
}

/// `(untracked, ignored, added)` of a diff that must succeed.
fn flags(v: Result<GitValue, GitError>) -> (bool, bool, u32) {
    match v {
        Ok(GitValue::Diff {
            untracked,
            ignored,
            added,
            ..
        }) => (untracked, ignored, added),
        other => panic!("diff_file should succeed: {other:?}"),
    }
}

#[test]
fn diff_file_says_whether_a_file_is_untracked() {
    let Some(repo) = repo("flag") else { return };
    std::fs::write(repo.join("a.txt"), "a\nb\n").unwrap();
    std::fs::write(repo.join("new.txt"), "x\ny\n").unwrap();
    std::fs::write(repo.join("staged.txt"), "s\n").unwrap();
    assert!(git(&repo, &["add", "staged.txt"]));
    std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    std::fs::write(repo.join("out.log"), "l\n").unwrap();

    // Tracked and changed.
    assert_eq!(flags(diff_file(&repo, "a.txt")), (false, false, 1));
    // Untracked: all additions, and said so.
    assert_eq!(flags(diff_file(&repo, "new.txt")), (true, false, 2));
    // Staged but absent at HEAD: all additions, but tracked.
    assert_eq!(flags(diff_file(&repo, "staged.txt")), (false, false, 1));
    // Ignored is not untracked: the two never hold together.
    assert_eq!(flags(diff_file(&repo, "out.log")), (false, true, 1));
    let _ = std::fs::remove_dir_all(&repo);
}

fn code(v: Result<GitValue, GitError>) -> String {
    match v {
        Ok(v) => panic!("expected a rejection, got {v:?}"),
        Err(e) => e.code,
    }
}

#[test]
fn a_path_inside_the_git_directory_is_not_in_the_worktree() {
    let Some(repo) = repo("gitdir") else { return };
    // A nested repository's git directory is just as much not a worktree file.
    let nested = repo.join("vendor/x");
    std::fs::create_dir_all(&nested).unwrap();
    assert!(git(&nested, &["init", "-q", "-b", "main"]));

    for file in [
        ".git/config",
        ".git/HEAD",
        ".git/COMMIT_EDITMSG",
        ".git/info/exclude",
        "vendor/x/.git/config",
    ] {
        let abs = repo.join(file);
        if file.ends_with("COMMIT_EDITMSG") {
            std::fs::write(&abs, "msg\n").unwrap();
        }
        assert_eq!(code(diff_file(&repo, file)), "ENOREPO", "diff_file {file}");
        let show = bemtvi_git::run_git_job(&GitJob::Show {
            file: abs.to_string_lossy().into_owned(),
            rev: "HEAD".into(),
            merge_base: false,
        });
        assert_eq!(code(show), "ENOREPO", "show {file}");
        let blame = bemtvi_git::run_git_job(&GitJob::Blame {
            file: abs.to_string_lossy().into_owned(),
            rev: None,
        });
        assert_eq!(code(blame), "ENOREPO", "blame {file}");
    }
    // A file merely named like it is still a worktree file.
    std::fs::write(repo.join(".gitkeep"), "").unwrap();
    assert_eq!(flags(diff_file(&repo, ".gitkeep")), (true, false, 0));
    let _ = std::fs::remove_dir_all(&repo);
}
