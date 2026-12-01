//! `btv.git.blame` names, for each run, where the lines' file was in the parent of the
//! commit that wrote them (`previous_file`, git's porcelain `previous`), so a caller
//! can step to the parent across a rename.

use std::path::{Path, PathBuf};
use std::process::Command;

use bemtvi_lua::{GitJob, GitValue};

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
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
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn git(dir: &Path, args: &[&str]) -> bool {
    git_out(dir, args).is_some()
}

fn repo(name: &str) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(format!("bemtvi-gitprev-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if !git(&dir, &["init", "-q", "-b", "main"]) {
        eprintln!("skip: the `git` CLI is not available");
        return None;
    }
    Some(dir)
}

fn lines(n: usize, edit: Option<(usize, &str)>) -> String {
    (1..=n)
        .map(|i| match edit {
            Some((at, s)) if at == i => format!("{s}\n"),
            _ => format!("line number {i} of the file\n"),
        })
        .collect()
}

#[test]
fn blame_names_the_previous_path_across_a_rename() {
    let Some(repo) = repo("rename") else {
        return;
    };
    std::fs::write(repo.join("a.txt"), lines(10, None)).unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-qm", "one"]));
    let one = git_out(&repo, &["rev-parse", "HEAD"]).unwrap();
    // Renamed and edited in the same commit: line 2 is that commit's.
    assert!(git(&repo, &["mv", "a.txt", "b.txt"]));
    std::fs::write(repo.join("b.txt"), lines(10, Some((2, "renamed here")))).unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-qm", "two"]));
    let two = git_out(&repo, &["rev-parse", "HEAD"]).unwrap();
    // A plain edit after the rename: line 5.
    std::fs::write(
        repo.join("b.txt"),
        lines(10, Some((2, "renamed here"))).replace("line number 5 of the file", "edited after"),
    )
    .unwrap();
    assert!(git(&repo, &["commit", "-qam", "three"]));
    let three = git_out(&repo, &["rev-parse", "HEAD"]).unwrap();

    let v = bemtvi_git::run_git_job(&GitJob::Blame {
        file: repo.join("b.txt").to_string_lossy().into_owned(),
        rev: None,
    });
    let Ok(GitValue::Blame { entries, .. }) = v else {
        panic!("blame should succeed: {v:?}");
    };
    let at = |line: u32| {
        entries
            .iter()
            .find(|e| e.start <= line && line < e.start + e.count)
            .unwrap_or_else(|| panic!("no run covers line {line}: {entries:?}"))
    };
    let (l1, l2, l5) = (at(1), at(2), at(5));
    assert_eq!((l1.sha.as_str(), l1.file.as_str()), (one.as_str(), "a.txt"));
    assert_eq!(l1.previous_file, None, "a root commit has no parent");
    assert_eq!((l2.sha.as_str(), l2.file.as_str()), (two.as_str(), "b.txt"));
    assert_eq!(
        l2.previous_file.as_deref(),
        Some("a.txt"),
        "the rename commit's parent has the file as a.txt"
    );
    assert_eq!(
        (l5.sha.as_str(), l5.file.as_str()),
        (three.as_str(), "b.txt")
    );
    assert_eq!(l5.previous_file.as_deref(), Some("b.txt"));
    let _ = std::fs::remove_dir_all(&repo);
}

/// A commit that added the file (without a rename source) has no previous path, even
/// when it is not a root commit.
#[test]
fn blame_has_no_previous_path_for_the_commit_that_added_the_file() {
    let Some(repo) = repo("added") else {
        return;
    };
    std::fs::write(repo.join("other.txt"), "unrelated\n").unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-qm", "one"]));
    std::fs::write(repo.join("new.txt"), "fresh\n").unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-qm", "two"]));
    let v = bemtvi_git::run_git_job(&GitJob::Blame {
        file: repo.join("new.txt").to_string_lossy().into_owned(),
        rev: None,
    });
    let Ok(GitValue::Blame { entries, .. }) = v else {
        panic!("blame should succeed: {v:?}");
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].previous_file, None);
    let _ = std::fs::remove_dir_all(&repo);
}
