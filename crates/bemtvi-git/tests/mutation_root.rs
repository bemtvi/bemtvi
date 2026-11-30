//! The mutation verbs (`checkout`, `pull`, `fetch`, `submodule_update`) reset and
//! overwrite a worktree without looking for local changes: they serve the plugin
//! manager's own clones. So they act only on a directory that IS a repository's root,
//! never on an enclosing repository found by walking up from it. A plugin directory
//! whose `.git` is gone (a clone that died half way, a hand-deleted checkout) must not
//! turn `checkout(dir, "main")` into a hard reset of the user's dotfiles repository.

use std::path::{Path, PathBuf};
use std::process::Command;

use bemtvi_lua::GitJob;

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

/// An outer repository with one commit on `main` and an uncommitted edit to its
/// tracked `notes.txt`, plus `<outer>/<plugin>` (absent, or present without `.git`).
fn outer_repo(name: &str, plugin_exists: bool) -> Option<(PathBuf, PathBuf)> {
    let dir = std::env::temp_dir().join(format!("bemtvi-gitroot-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if !git(&dir, &["init", "-q", "-b", "main"]) {
        eprintln!("skip: the `git` CLI is not available");
        return None;
    }
    std::fs::write(dir.join("notes.txt"), "committed\n").unwrap();
    assert!(git(&dir, &["add", "-A"]) && git(&dir, &["commit", "-qm", "one"]));
    std::fs::write(dir.join("notes.txt"), "UNSAVED WORK\n").unwrap();
    let plugin = dir.join("data").join("plugin");
    if plugin_exists {
        std::fs::create_dir_all(&plugin).unwrap();
    } else {
        std::fs::create_dir_all(dir.join("data")).unwrap();
    }
    Some((dir, plugin))
}

fn run(job: GitJob) -> Result<bemtvi_lua::GitValue, bemtvi_lua::GitError> {
    bemtvi_git::run_git_job(&job)
}

#[test]
fn checkout_of_a_directory_without_a_repository_leaves_the_enclosing_one_alone() {
    for exists in [true, false] {
        let Some((outer, plugin)) = outer_repo(&format!("checkout-{exists}"), exists) else {
            return;
        };
        let dir = plugin.to_string_lossy().into_owned();
        for detach in [false, true] {
            let res = run(GitJob::Checkout {
                dir: dir.clone(),
                rev: "main".into(),
                detach,
            });
            let e = res.expect_err("checkout outside a repository root must reject");
            assert_eq!(e.code, "ENOREPO", "{e:?}");
        }
        assert_eq!(
            std::fs::read_to_string(outer.join("notes.txt")).unwrap(),
            "UNSAVED WORK\n",
            "the enclosing repository's worktree was reset (plugin dir exists: {exists})"
        );
        let _ = std::fs::remove_dir_all(&outer);
    }
}

#[test]
fn pull_fetch_and_submodule_update_reject_a_directory_that_is_not_a_repository_root() {
    let Some((outer, plugin)) = outer_repo("others", true) else {
        return;
    };
    let dir = plugin.to_string_lossy().into_owned();
    for job in [
        GitJob::Pull { dir: dir.clone() },
        GitJob::Fetch {
            dir: dir.clone(),
            unshallow: false,
        },
        GitJob::SubmoduleUpdate {
            dir: dir.clone(),
            init: true,
            recursive: true,
        },
    ] {
        let e = run(job.clone()).expect_err("must reject");
        assert_eq!(e.code, "ENOREPO", "{job:?}: {e:?}");
    }
    let _ = std::fs::remove_dir_all(&outer);
}

/// The root itself still works, reached through a symlink or with a trailing slash.
#[test]
fn checkout_at_the_repository_root_still_works() {
    let Some((outer, _)) = outer_repo("root", false) else {
        return;
    };
    let dir = format!("{}/", outer.display());
    run(GitJob::Checkout {
        dir,
        rev: "main".into(),
        detach: true,
    })
    .expect("checkout at the root");
    #[cfg(unix)]
    {
        let link = outer.with_extension("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&outer, &link).unwrap();
        run(GitJob::Checkout {
            dir: link.to_string_lossy().into_owned(),
            rev: "main".into(),
            detach: false,
        })
        .expect("checkout through a symlinked root");
        let _ = std::fs::remove_file(&link);
    }
    let _ = std::fs::remove_dir_all(&outer);
}
