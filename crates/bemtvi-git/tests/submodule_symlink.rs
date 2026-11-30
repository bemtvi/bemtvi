//! `submodule_update` must not write a submodule's checkout through a symlink in its
//! path. `.gitmodules` and the gitlink only say `evil/sub`; when `evil` on disk is a
//! symlink (planted by a case-insensitive collision, as in CVE-2024-32002, or by
//! anything else), joining the path onto the worktree and creating / checking out there
//! lands wherever the link points, outside the repository. git refuses such a path
//! ("expected submodule path not to be a symbolic link"); so does this.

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

/// `(base, superproject, outside)`: a superproject with a submodule at `evil/sub`,
/// whose `evil` directory has been replaced by a symlink to the empty `outside`.
/// With `forget_clone`, the submodule's git dir is gone too, so the update clones.
fn fixture(name: &str, forget_clone: bool) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let base = std::env::temp_dir().join(format!("bemtvi-gitsmlink-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (dep, sup, outside) = (base.join("dep"), base.join("super"), base.join("outside"));
    for d in [&dep, &sup, &outside] {
        std::fs::create_dir_all(d).unwrap();
    }
    if !git(&dep, &["init", "-q", "-b", "main"]) {
        eprintln!("skip: the `git` CLI is not available");
        return None;
    }
    std::fs::write(dep.join("payload.txt"), "dep\n").unwrap();
    assert!(git(&dep, &["add", "-A"]) && git(&dep, &["commit", "-qm", "dep"]));
    assert!(git(&sup, &["init", "-q", "-b", "main"]));
    let dep_url = dep.to_string_lossy().into_owned();
    assert!(git(
        &sup,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &dep_url,
            "evil/sub"
        ]
    ));
    assert!(git(&sup, &["commit", "-qm", "super"]));
    std::fs::remove_dir_all(sup.join("evil")).unwrap();
    if forget_clone {
        std::fs::remove_dir_all(sup.join(".git").join("modules")).unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, sup.join("evil")).unwrap();
    Some((base, sup, outside))
}

#[cfg(unix)]
#[test]
fn submodule_update_refuses_a_path_through_a_symlink() {
    for forget_clone in [true, false] {
        let Some((base, sup, outside)) = fixture(&format!("f{forget_clone}"), forget_clone) else {
            return;
        };
        let res = bemtvi_git::run_git_job(&GitJob::SubmoduleUpdate {
            dir: sup.to_string_lossy().into_owned(),
            init: true,
            recursive: true,
        });
        let listing: Vec<_> = std::fs::read_dir(&outside)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(
            listing.is_empty(),
            "the update wrote outside the worktree through the symlink (clone forgotten: \
             {forget_clone}): {listing:?}, result {res:?}"
        );
        let e = res.expect_err("a submodule path through a symlink must reject");
        assert_eq!(e.code, "EGIT", "{e:?}");
        assert!(e.message.contains("symbolic link"), "{e:?}");
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// The path check refuses only what could escape the worktree. A name that is a
/// device only on Windows (`aux`, `con`, `nul`) is an ordinary directory elsewhere, and
/// git clones a submodule there; so must this, nested submodules included.
#[cfg(not(windows))]
#[test]
fn submodule_update_accepts_a_windows_device_name_off_windows() {
    let base = std::env::temp_dir().join(format!("bemtvi-gitsmaux-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (leaf, mid, top) = (base.join("leaf"), base.join("mid"), base.join("top"));
    for d in [&leaf, &mid, &top] {
        std::fs::create_dir_all(d).unwrap();
    }
    if !git(&leaf, &["init", "-q", "-b", "main"]) {
        eprintln!("skip: the `git` CLI is not available");
        return;
    }
    std::fs::write(leaf.join("payload.txt"), "leaf\n").unwrap();
    assert!(git(&leaf, &["add", "-A"]) && git(&leaf, &["commit", "-qm", "leaf"]));
    let add = |dir: &Path, url: &Path, at: &str| {
        assert!(git(dir, &["init", "-q", "-b", "main"]));
        let url = url.to_string_lossy().into_owned();
        assert!(git(
            dir,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                &url,
                at
            ]
        ));
        assert!(git(dir, &["commit", "-qm", "add"]));
    };
    add(&mid, &leaf, "deps/aux");
    add(&top, &mid, "lib/con");
    for pass in ["first", "second"] {
        bemtvi_git::run_git_job(&GitJob::SubmoduleUpdate {
            dir: top.to_string_lossy().into_owned(),
            init: true,
            recursive: true,
        })
        .unwrap_or_else(|e| panic!("{pass} update: {e:?}"));
    }
    assert_eq!(
        std::fs::read_to_string(top.join("lib/con/deps/aux/payload.txt")).unwrap(),
        "leaf\n"
    );
    let _ = std::fs::remove_dir_all(&base);
}
