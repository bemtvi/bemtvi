//! `diff_file` on worktree entries that are not plain text files: a binary file, a
//! file over `core.bigFileThreshold`, and a FIFO standing where a tracked file was.
//! Each is compared with what `git diff` says about it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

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

/// A fresh repository, or `None` (skip) without the `git` CLI.
fn repo(name: &str) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(format!("bemtvi-gitkinds-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if !git(&dir, &["init", "-q", "-b", "main"]) {
        eprintln!("skip: the `git` CLI is not available");
        return None;
    }
    Some(dir)
}

fn commit_all(repo: &Path) {
    assert!(git(repo, &["add", "-A"]) && git(repo, &["commit", "-qm", "c"]));
}

fn diff_file(repo: &Path, file: &str, text: Option<&[u8]>) -> Result<GitValue, GitError> {
    bemtvi_git::run_git_job(&GitJob::DiffFile {
        path: repo.to_string_lossy().into_owned(),
        file: repo.join(file).to_string_lossy().into_owned(),
        rev: None,
        merge_base: false,
        text: text.map(<[u8]>::to_vec),
    })
}

/// `(binary, added, changed, removed, hunk count)` of a diff that must succeed.
fn summary(v: Result<GitValue, GitError>) -> (bool, u32, u32, u32, usize) {
    match v {
        Ok(GitValue::Diff {
            binary,
            added,
            changed,
            removed,
            hunks,
            ..
        }) => (binary, added, changed, removed, hunks.len()),
        other => panic!("diff_file should succeed: {other:?}"),
    }
}

/// A binary file (a NUL in its first 8000 bytes, git's rule) that changed reads as
/// git's "Binary files differ": `binary` set and no line hunks, from disk and from
/// caller text alike. An unchanged one is no change at all.
#[test]
fn a_changed_binary_file_is_flagged_not_line_diffed() {
    let Some(repo) = repo("binary") else {
        return;
    };
    std::fs::write(repo.join("b.bin"), b"head\0one\ntwo\n").unwrap();
    commit_all(&repo);
    assert_eq!(
        summary(diff_file(&repo, "b.bin", None)),
        (false, 0, 0, 0, 0)
    );
    std::fs::write(repo.join("b.bin"), b"head\0one\nTWO\nthree\n").unwrap();
    assert_eq!(summary(diff_file(&repo, "b.bin", None)), (true, 0, 0, 0, 0));
    assert_eq!(
        summary(diff_file(&repo, "b.bin", Some(b"head\0x\n"))),
        (true, 0, 0, 0, 0)
    );
    // Binary on the new side only (a text file overwritten with binary content).
    std::fs::write(repo.join("t.txt"), "one\n").unwrap();
    commit_all(&repo);
    assert_eq!(
        summary(diff_file(&repo, "t.txt", Some(b"one\0\n"))),
        (true, 0, 0, 0, 0)
    );
    let _ = std::fs::remove_dir_all(&repo);
}

/// The `diff` attribute decides before the content does: `-diff` (or the `binary`
/// macro) makes a text file binary, `diff` makes a file with a NUL text.
#[test]
fn the_diff_attribute_overrides_the_content_check() {
    let Some(repo) = repo("diffattr") else {
        return;
    };
    std::fs::write(repo.join(".gitattributes"), "*.dat binary\n*.nul diff\n").unwrap();
    std::fs::write(repo.join("a.dat"), "one\n").unwrap();
    std::fs::write(repo.join("a.nul"), b"one\0\n").unwrap();
    commit_all(&repo);
    std::fs::write(repo.join("a.dat"), "two\n").unwrap();
    std::fs::write(repo.join("a.nul"), b"two\0\n").unwrap();
    assert_eq!(summary(diff_file(&repo, "a.dat", None)), (true, 0, 0, 0, 0));
    assert_eq!(
        summary(diff_file(&repo, "a.nul", None)),
        (false, 0, 1, 0, 1)
    );
    let _ = std::fs::remove_dir_all(&repo);
}

/// A file over `core.bigFileThreshold` is binary to git and is not line-diffed; an
/// unchanged one still reads as no change.
#[test]
fn a_file_over_the_big_file_threshold_is_binary() {
    let Some(repo) = repo("bigfile") else {
        return;
    };
    let body = "line\n".repeat(20);
    std::fs::write(repo.join("big.txt"), &body).unwrap();
    commit_all(&repo);
    assert!(git(&repo, &["config", "core.bigFileThreshold", "32"]));
    assert_eq!(
        summary(diff_file(&repo, "big.txt", None)),
        (false, 0, 0, 0, 0)
    );
    assert_eq!(
        summary(diff_file(&repo, "big.txt", Some(body.as_bytes()))),
        (false, 0, 0, 0, 0)
    );
    // Same size, different content: still found, by hash.
    std::fs::write(repo.join("big.txt"), body.replacen("line", "LINE", 1)).unwrap();
    assert_eq!(
        summary(diff_file(&repo, "big.txt", None)),
        (true, 0, 0, 0, 0)
    );
    std::fs::write(repo.join("big.txt"), format!("{body}more\n")).unwrap();
    assert_eq!(
        summary(diff_file(&repo, "big.txt", None)),
        (true, 0, 0, 0, 0)
    );
    let _ = std::fs::remove_dir_all(&repo);
}

/// A FIFO where a tracked file was must not block the job forever (reading one waits
/// for a writer that never comes): it rejects, like any path that is not a file.
#[cfg(unix)]
#[test]
fn a_fifo_in_place_of_a_tracked_file_rejects_instead_of_hanging() {
    let Some(repo) = repo("fifo") else {
        return;
    };
    std::fs::write(repo.join("p"), "one\n").unwrap();
    commit_all(&repo);
    std::fs::remove_file(repo.join("p")).unwrap();
    assert!(Command::new("mkfifo")
        .arg(repo.join("p"))
        .status()
        .unwrap()
        .success());
    let (tx, rx) = std::sync::mpsc::channel();
    let r = repo.clone();
    std::thread::spawn(move || {
        let _ = tx.send(diff_file(&r, "p", None));
    });
    let res = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("diff_file of a FIFO hung");
    let e = res.expect_err("a FIFO is not a file to diff");
    assert_eq!(e.code, "EIO", "{e:?}");
    let _ = std::fs::remove_dir_all(&repo);
}

/// A file the `diff` attribute marks binary (`binary`, `-diff`) over
/// `core.bigFileThreshold` is decided on size and hash like any other big file, not
/// read whole: the case the threshold exists for (`*.psd binary`). Unreadable here, a
/// read would reject; the sizes differ, so nothing needs to be read.
#[cfg(unix)]
#[test]
fn a_big_file_marked_binary_is_not_read_whole() {
    use std::os::unix::fs::PermissionsExt;
    let Some(repo) = repo("bigbinattr") else {
        return;
    };
    std::fs::write(repo.join(".gitattributes"), "*.psd binary\n").unwrap();
    std::fs::write(repo.join("a.psd"), "x".repeat(100)).unwrap();
    commit_all(&repo);
    assert!(git(&repo, &["config", "core.bigFileThreshold", "32"]));
    std::fs::write(repo.join("a.psd"), "y".repeat(200)).unwrap();
    std::fs::set_permissions(repo.join("a.psd"), std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads anything: the probe proves nothing there.
    if std::fs::read(repo.join("a.psd")).is_ok() {
        eprintln!("skip: running with permission to read a mode-000 file");
        let _ = std::fs::remove_dir_all(&repo);
        return;
    }
    assert_eq!(summary(diff_file(&repo, "a.psd", None)), (true, 0, 0, 0, 0));
    std::fs::set_permissions(repo.join("a.psd"), std::fs::Permissions::from_mode(0o644)).unwrap();
    let _ = std::fs::remove_dir_all(&repo);
}
