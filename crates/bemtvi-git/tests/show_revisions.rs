//! `show` and `blame` take any revision rev-parse does, the path being looked up in the
//! tree that revision names. Joining the two into one `<rev>:<path>` spec breaks every
//! revision that has a `:` of its own: `:/message` (search) and `HEAD^{/fix: it}` read
//! the path as part of the search text. The index forms (`""`, `":0"`..`":3"`) still
//! read the staged versions.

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

/// Three commits of `f.txt` (`one`, `two`, `three`), the second with a `:` in its
/// message, and `staged` in the index.
fn repo(name: &str) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(format!("bemtvi-gitrevs-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if !git(&dir, &["init", "-q", "-b", "main"]) {
        eprintln!("skip: the `git` CLI is not available");
        return None;
    }
    for (body, msg) in [
        ("one\n", "first f"),
        ("two\n", "fix: it, second f"),
        ("three\n", "third f"),
    ] {
        std::fs::write(dir.join("f.txt"), body).unwrap();
        assert!(git(&dir, &["add", "-A"]) && git(&dir, &["commit", "-qm", msg]));
    }
    std::fs::write(dir.join("f.txt"), "staged\n").unwrap();
    assert!(git(&dir, &["add", "f.txt"]));
    std::fs::write(dir.join("f.txt"), "worktree\n").unwrap();
    Some(dir)
}

fn show(repo: &Path, rev: &str) -> Result<String, String> {
    match bemtvi_git::run_git_job(&GitJob::Show {
        file: repo.join("f.txt").to_string_lossy().into_owned(),
        rev: rev.into(),
        merge_base: false,
    }) {
        Ok(GitValue::Bytes(b)) => Ok(String::from_utf8(b).unwrap()),
        Ok(other) => panic!("show returned {other:?}"),
        Err(e) => Err(e.code),
    }
}

#[test]
fn show_reads_the_path_at_a_revision_that_contains_a_colon() {
    let Some(repo) = repo("show") else {
        return;
    };
    assert_eq!(show(&repo, ":/second f").as_deref(), Ok("two\n"));
    assert_eq!(show(&repo, "HEAD^{/fix: it}").as_deref(), Ok("two\n"));
    assert_eq!(show(&repo, "HEAD~2").as_deref(), Ok("one\n"));
    assert_eq!(show(&repo, "HEAD^{tree}").as_deref(), Ok("three\n"));
    // The index forms.
    assert_eq!(show(&repo, "").as_deref(), Ok("staged\n"));
    assert_eq!(show(&repo, ":0").as_deref(), Ok("staged\n"));
    // A revision that does not resolve, and one without the file, reject ENOENT.
    assert_eq!(
        show(&repo, ":/no such message").err().as_deref(),
        Some("ENOENT")
    );
    assert_eq!(show(&repo, "nosuchbranch").err().as_deref(), Some("ENOENT"));
    let _ = std::fs::remove_dir_all(&repo);
}

#[test]
fn blame_takes_a_revision_that_contains_a_colon() {
    let Some(repo) = repo("blame") else {
        return;
    };
    let v = bemtvi_git::run_git_job(&GitJob::Blame {
        file: repo.join("f.txt").to_string_lossy().into_owned(),
        rev: Some(":/second f".into()),
    });
    match v {
        Ok(GitValue::Blame { text, commits, .. }) => {
            assert_eq!(text, b"two\n");
            assert_eq!(commits.len(), 1);
            assert_eq!(commits[0].summary, "fix: it, second f");
        }
        other => panic!("blame at :/second f: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&repo);
}
