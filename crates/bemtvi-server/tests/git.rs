//! End-to-end coverage of the native `btv.git.*` API (docs/plans/2026-07-24-native-git-gix.md).
//!
//! Black-box, per project conventions: a real server over RPC, driven with
//! `nvim_exec_lua`, exercising the promise-always git verbs against a throwaway
//! on-disk git repo. The EDITOR uses no `git` binary (it runs gix in-process via
//! `bemtvi-git`); only the test's fixture setup shells out to `git` to build the repo,
//! the same convention as `tests/plugins.rs`. `git` must be on PATH (dev/CI have it);
//! absent, the test skips loud rather than failing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use bemtvi_rpc::{Incoming, Rpc};
use bemtvi_server::ServerInit;
use bemtvi_test_harness::{exec_lua, feed, start_attached, temp_dir};
use tokio::sync::mpsc::UnboundedReceiver;

async fn start() -> (Rpc, UnboundedReceiver<Incoming>) {
    isolate_host_git_config();
    start_attached(ServerInit::default(), 80, 24).await
}

/// Keep the host's git config out of the editor's in-process gix, exactly as `git()`
/// keeps it out of the fixture CLI. Without this the two sides of a test read different
/// configs: e.g. Git for Windows ships `core.autocrlf=true` in its system gitconfig, so
/// gix checks files out with CRLF while the isolated fixture `git` writes LF. gix reads
/// these variables through `std::env`, so setting them in-process (once, to the same
/// values for every test) reaches the server. The stand-in global config carries only
/// the fixed identity `git()` uses, which gix needs to write reflogs.
fn isolate_host_git_config() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let global = temp_dir("git_global_config").join("gitconfig");
        std::fs::write(
            &global,
            "[user]\n\tname = bemtvi test\n\temail = test@bemtvi\n",
        )
        .expect("write isolated gitconfig");
        // Every test sets the same values, before its server starts.
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("GIT_CONFIG_GLOBAL", &global);
    });
}

/// Block until one of `sentinels` (Lua expressions, typically a `_G.x` a promise arm
/// assigns) goes non-nil — i.e. the op under test settled — polling between server ticks
/// up to a 30s ceiling.
///
/// Every git verb is a promise, so a fixed `tokio::time::sleep` is a bet that a clone /
/// fetch / status finishes inside a hardcoded budget. Under a loaded
/// `cargo test --workspace` that bet loses and the assertions then read a half-finished
/// worktree — the flake this suite showed. Nil-checked rather than truthiness-checked so
/// a sentinel that legitimately settles to `false` (`_G.pulled = r.updated`) counts as
/// settled. `tests/daemon_git.rs` already polls; this is the same shape.
async fn settle(rpc: &Rpc, sentinels: &[&str]) {
    let cond = sentinels
        .iter()
        .map(|s| format!("({s}) ~= nil"))
        .collect::<Vec<_>>()
        .join(" or ");
    let code = format!("return {cond}");
    for _ in 0..1200 {
        if exec_lua(rpc, &code).await.as_bool() == Some(true) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out after 30s waiting for one of {sentinels:?} to settle");
}

/// Whether `git` is available; skip-if-missing is the convention for an external
/// fixture dependency (the editor itself never shells out to git).
fn have_git() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Run `git` in `cwd` with a fixed identity and no host config bleeding in. Test
/// plumbing only.
fn git(cwd: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "bemtvi test")
        .env("GIT_AUTHOR_EMAIL", "test@bemtvi")
        .env("GIT_COMMITTER_NAME", "bemtvi test")
        .env("GIT_COMMITTER_EMAIL", "test@bemtvi")
        .status()
        .expect("spawn git");
    assert!(status.success(), "git {args:?} failed in {cwd:?}");
}

/// Build a repo at `<tmp>/repo` on branch `main` with a committed `file.txt`
/// ("a\nb\nc\n"). Returns the repo dir.
fn make_repo(tag: &str) -> PathBuf {
    let repo = temp_dir(tag).join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("file.txt"), "a\nb\nc\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "initial"]);
    repo
}

/// `btv.git.head` reports the branch, a full sha, and detached=false.
#[tokio::test]
async fn head_reports_branch_and_sha() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_head");
    let file = repo.join("file.txt");
    exec_lua(
        &rpc,
        &format!(
            "_G.h = nil\n\
             btv.git.head({file:?}):next(function(r) _G.h = r end, function(e) _G.err = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.h", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.h and _G.h.branch").await.as_str(),
        Some("main")
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.h and _G.h.detached")
            .await
            .as_bool(),
        Some(false)
    );
    // A full 40-hex sha (real commit id, not a placeholder).
    assert_eq!(
        exec_lua(&rpc, "return _G.h and #_G.h.sha").await.as_u64(),
        Some(40)
    );
}

/// `btv.git.diff_file` folds working-tree-vs-HEAD line changes into counts. Editing
/// one of three lines is one changed line, nothing added / removed.
#[tokio::test]
async fn diff_file_counts_a_modified_line() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_diff");
    let file = repo.join("file.txt");
    // Change the middle line in the working tree (HEAD still has "a\nb\nc\n").
    std::fs::write(&file, "a\nB\nc\n").unwrap();
    exec_lua(
        &rpc,
        &format!(
            "_G.d = nil\n\
             btv.git.diff_file({repo:?}, {file:?}):next(function(r) _G.d = r end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.d"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.d and _G.d.changed")
            .await
            .as_u64(),
        Some(1)
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.d and _G.d.added").await.as_u64(),
        Some(0)
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.d and _G.d.removed")
            .await
            .as_u64(),
        Some(0)
    );
}

/// `btv.git.show` returns the HEAD blob bytes (the committed content), NOT the edited
/// working-tree content — proving it reads the object store, not the file.
#[tokio::test]
async fn show_returns_head_blob_not_worktree() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_show");
    let file = repo.join("file.txt");
    std::fs::write(&file, "EDITED\n").unwrap(); // working tree diverges from HEAD
    exec_lua(
        &rpc,
        &format!(
            "_G.s = nil\n\
             btv.git.show({file:?}, 'HEAD'):next(function(r) _G.s = r end, function(e) _G.serr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.s", "_G.serr"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.s").await.as_str(),
        Some("a\nb\nc\n")
    );
}

/// `btv.git.status` reports a modified tracked file with a worktree-column `M`.
#[tokio::test]
async fn status_reports_a_modified_file() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status");
    std::fs::write(repo.join("file.txt"), "a\nb\nc\nd\n").unwrap();
    exec_lua(
        &rpc,
        &format!(
            "_G.st = nil\n\
             btv.git.status({repo:?}):next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.st and _G.st.dirty")
            .await
            .as_bool(),
        Some(true)
    );
    assert_eq!(
        exec_lua(
            &rpc,
            "return _G.st and _G.st.entries[1] and _G.st.entries[1].path"
        )
        .await
        .as_str(),
        Some("file.txt")
    );
    assert_eq!(
        exec_lua(
            &rpc,
            "return _G.st and _G.st.entries[1] and _G.st.entries[1].worktree"
        )
        .await
        .as_str(),
        Some("M")
    );
}

/// `show` of a file that is *inside* a repo but has no HEAD version — including a path
/// that doesn't exist on disk yet (a buffer `:edit`ed for a not-yet-created file) —
/// rejects with `ENOENT` ("no HEAD version"), NOT `ENOREPO`. This is the canonical
/// behavior bemtvi-git's diff view relies on: `open()` discovers from the parent dir when the path
/// isn't a directory, so a non-existent file still resolves its repo.
#[tokio::test]
async fn show_uncommitted_file_rejects_enoent_not_enorepo() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_uncommitted");
    // A path INSIDE the repo that was never created on disk or committed.
    let ghost = repo.join("never-existed.txt");
    exec_lua(
        &rpc,
        &format!(
            "_G.code = nil\n\
             btv.git.show({ghost:?}, 'HEAD'):next(function() _G.code = 'RESOLVED' end, function(e) _G.code = e.code end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.code"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.code").await.as_str(),
        Some("ENOENT")
    );
}

// ===== Phase 2: mutation / network verbs (clone / checkout / pull / submodule) =====

/// Capture `git`'s stdout in `cwd` (test plumbing — e.g. resolve a commit sha).
fn git_out(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("spawn git");
    assert!(out.status.success(), "git {args:?} failed in {cwd:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A content snapshot of a worktree: every file's repo-relative path → its bytes, with
/// all `.git` metadata (dirs *and* the `.git` file a submodule uses) excluded. Two
/// worktrees with the same snapshot hold byte-identical checked-out content — the
/// property the oracle tests assert (my hand-rolled op == real `git`'s result).
fn snapshot_worktree(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if name == ".git" {
                continue; // skip repo metadata (dir in a normal repo, file in a submodule)
            }
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Clone `src` into a fresh `<tmp>/<tag>/wt` with real `git` — the oracle side of a
/// differential test. Returns the clone dir.
fn git_clone(src: &Path, tag: &str) -> PathBuf {
    let dest = temp_dir(tag).join("wt");
    git(
        dest.parent().unwrap(),
        &[
            "clone",
            "-q",
            &src.to_string_lossy(),
            &dest.to_string_lossy(),
        ],
    );
    dest
}

/// Commit `contents` to `name` in `repo` with message `msg`; returns the new HEAD sha.
fn commit_file(repo: &Path, name: &str, contents: &str, msg: &str) -> String {
    std::fs::write(repo.join(name), contents).unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", msg]);
    git_out(repo, &["rev-parse", "HEAD"])
}

/// `btv.git_local.clone` clones a (local) source repo into a fresh dir and checks out its
/// worktree — the committed file lands with its content, and `head` resolves.
#[tokio::test]
async fn clone_creates_worktree() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_clone_src");
    let dest = temp_dir("git_clone_dest").join("cloned");
    exec_lua(
        &rpc,
        &format!(
            "_G.dir = nil\n\
             btv.git_local.clone({src:?}, {dest:?}, {{ depth = 1 }})\
               :next(function(d) _G.dir = d end, function(e) _G.err = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.dir", "_G.err"]).await;
    // Resolved the dir, no error, and the committed file is really on disk.
    assert_eq!(
        exec_lua(&rpc, "return _G.err and _G.err.message")
            .await
            .as_str(),
        None,
        "clone rejected"
    );
    assert!(
        dest.join("file.txt").exists(),
        "cloned worktree missing file"
    );
    assert_eq!(
        std::fs::read_to_string(dest.join("file.txt")).unwrap(),
        "a\nb\nc\n"
    );
}

/// `btv.git_local.checkout(dir, sha, {detach=true})` detaches HEAD onto an older commit
/// AND resets the worktree to that commit's tree — a file added in a later commit is
/// removed (proving the hand-rolled `reset --hard` deletes dropped paths, not just
/// overwrites).
#[tokio::test]
async fn checkout_detach_resets_worktree() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_co_src");
    let first = git_out(&src, &["rev-parse", "HEAD"]); // has only file.txt
    commit_file(&src, "added.txt", "second\n", "add another file"); // now has added.txt too

    let dest = temp_dir("git_co_dest").join("cloned");
    let dest_s = dest.to_string_lossy().to_string();
    // Full clone (need history to reach `first`), then detach onto the first commit.
    exec_lua(
        &rpc,
        &format!(
            "_G.done = nil\n\
             btv.async(function()\n\
               btv.await(btv.git_local.clone({src:?}, {dest:?}))\n\
               btv.await(btv.git_local.checkout({dest:?}, {first:?}, {{ detach = true }}))\n\
               _G.done = true\n\
             end)():catch(function(e) _G.err = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.done", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.err and _G.err.message")
            .await
            .as_str(),
        None,
        "checkout flow rejected"
    );
    // added.txt (from the second commit) is gone after resetting to `first`.
    assert!(
        !Path::new(&dest_s).join("added.txt").exists(),
        "reset --hard did not delete the file the target tree lacks"
    );
    assert!(Path::new(&dest_s).join("file.txt").exists());
    // HEAD is detached at `first`.
    exec_lua(
        &rpc,
        &format!(
            "_G.h = nil\n\
             btv.git.head({dest:?}):next(function(r) _G.h = r end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.h"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.h and _G.h.detached")
            .await
            .as_bool(),
        Some(true)
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.h and _G.h.sha").await.as_str(),
        Some(first.as_str())
    );
}

/// `btv.git_local.pull` fast-forwards the branch to a new upstream commit (updating the
/// worktree), and reports `updated=false` when already current.
#[tokio::test]
async fn pull_fast_forwards_then_reports_noop() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_pull_src");
    let dest = temp_dir("git_pull_dest").join("cloned");
    let dest_s = dest.to_string_lossy().to_string();
    // Clone, then advance the source with a new commit.
    exec_lua(
        &rpc,
        &format!("btv.git_local.clone({src:?}, {dest:?}):next(function() _G.cloned = true end, function(e) _G.err = e end)"),
    )
    .await;
    settle(&rpc, &["_G.cloned", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.cloned").await.as_bool(),
        Some(true),
        "clone failed"
    );
    let new_sha = commit_file(&src, "file.txt", "a\nb\nc\nd\n", "advance");

    // First pull: a real fast-forward.
    exec_lua(
        &rpc,
        &format!("_G.p = nil\nbtv.git_local.pull({dest:?}):next(function(r) _G.p = r end, function(e) _G.perr = e end)"),
    )
    .await;
    settle(&rpc, &["_G.p", "_G.perr"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.perr and _G.perr.message")
            .await
            .as_str(),
        None,
        "pull rejected"
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.p and _G.p.updated")
            .await
            .as_bool(),
        Some(true)
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.p and _G.p.sha").await.as_str(),
        Some(new_sha.as_str())
    );
    // The worktree picked up the upstream change.
    assert_eq!(
        std::fs::read_to_string(Path::new(&dest_s).join("file.txt")).unwrap(),
        "a\nb\nc\nd\n"
    );

    // Second pull: nothing new → updated=false.
    exec_lua(
        &rpc,
        &format!("_G.p2 = nil\nbtv.git_local.pull({dest:?}):next(function(r) _G.p2 = r end)"),
    )
    .await;
    settle(&rpc, &["_G.p2"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.p2 and _G.p2.updated")
            .await
            .as_bool(),
        Some(false)
    );
}

/// `btv.git_local.pull` refuses a non-fast-forward (the branches diverged) with `ENOTFF`,
/// never silently merging or resetting.
#[tokio::test]
async fn pull_rejects_non_fast_forward() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_nff_src");
    let dest = temp_dir("git_nff_dest").join("cloned");
    let dest_s = dest.to_string_lossy().to_string();
    exec_lua(
        &rpc,
        &format!("btv.git_local.clone({src:?}, {dest:?}):next(function() _G.cloned = true end)"),
    )
    .await;
    settle(&rpc, &["_G.cloned"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.cloned").await.as_bool(),
        Some(true),
        "clone failed"
    );
    // Diverge: the clone commits locally, and the source commits differently.
    commit_file(
        Path::new(&dest_s),
        "local.txt",
        "local\n",
        "local-only commit",
    );
    commit_file(&src, "remote.txt", "remote\n", "remote-only commit");

    exec_lua(
        &rpc,
        &format!(
            "_G.code = nil\n\
             btv.git_local.pull({dest:?}):next(function() _G.code = 'RESOLVED' end, function(e) _G.code = e.code end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.code"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.code").await.as_str(),
        Some("ENOTFF")
    );
}

/// `btv.git_local.submodule_update{init, recursive}` clones a missing submodule and checks
/// it out to the recorded commit — the submodule's file lands in the parent worktree.
#[tokio::test]
async fn submodule_update_inits_and_checks_out() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    // A standalone sub-repo with a file.
    let sub = temp_dir("git_sm_sub").join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    git(&sub, &["init", "-q", "-b", "main"]);
    commit_file(&sub, "subfile.txt", "hello from submodule\n", "sub initial");
    // A super-repo that embeds it as a submodule at `vendored/`.
    let super_repo = make_repo("git_sm_super");
    let sub_s = sub.to_string_lossy().to_string();
    git(
        &super_repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &sub_s,
            "vendored",
        ],
    );
    git(&super_repo, &["commit", "-q", "-m", "add submodule"]);

    // Clone the super-repo WITHOUT recursing, then update submodules.
    let dest = temp_dir("git_sm_dest").join("cloned");
    let dest_s = dest.to_string_lossy().to_string();
    exec_lua(
        &rpc,
        &format!(
            "_G.done = nil\n\
             btv.async(function()\n\
               btv.await(btv.git_local.clone({super_repo:?}, {dest:?}))\n\
               btv.await(btv.git_local.submodule_update({dest:?}, {{ init = true, recursive = true }}))\n\
               _G.done = true\n\
             end)():catch(function(e) _G.err = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.done", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.err and _G.err.message")
            .await
            .as_str(),
        None,
        "submodule_update flow rejected"
    );
    let subfile = Path::new(&dest_s).join("vendored").join("subfile.txt");
    assert!(subfile.exists(), "submodule file not checked out");
    assert_eq!(
        std::fs::read_to_string(&subfile).unwrap(),
        "hello from submodule\n"
    );
}

// ----- differential (oracle) tests: hand-rolled op vs real `git` -----
//
// For each manually-implemented verb, run the SAME operation two ways — real `git` in
// one clone, `btv.git_local.*` in a parallel clone of the same source — and assert the
// resulting worktrees are byte-identical. This pins the hand-rolled reset --hard /
// ff-pull / submodule-update to git's actual behavior, not just "it did something".

/// Oracle: `btv.git_local.checkout(dir, sha, {detach})` produces the same worktree as
/// `git checkout --detach <sha>` — including deleting files the target commit lacks.
#[tokio::test]
async fn checkout_matches_git_oracle() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_co_oracle_src");
    let first = git_out(&src, &["rev-parse", "HEAD"]);
    // Later commits add, then delete, then re-add files so the reset has real work.
    commit_file(&src, "b.txt", "beta\n", "add b");
    commit_file(&src, "file.txt", "a\nb\nc\nCHANGED\n", "change file");

    // Oracle side: real git checkout --detach.
    let git_wt = git_clone(&src, "git_co_oracle_git");
    git(&git_wt, &["checkout", "-q", "--detach", &first]);

    // My side: clone + btv.git_local.checkout.
    let mine = temp_dir("git_co_oracle_mine").join("wt");
    let mine_s = mine.to_string_lossy().to_string();
    exec_lua(
        &rpc,
        &format!(
            "btv.async(function()\n\
               btv.await(btv.git_local.clone({src:?}, {mine:?}))\n\
               btv.await(btv.git_local.checkout({mine:?}, {first:?}, {{ detach = true }}))\n\
               _G.done = true\n\
             end)():catch(function(e) _G.err = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.done", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.err and _G.err.message")
            .await
            .as_str(),
        None
    );
    assert_eq!(
        snapshot_worktree(&git_wt),
        snapshot_worktree(Path::new(&mine_s)),
        "checkout worktree differs from `git checkout --detach`"
    );
}

/// Oracle: `btv.git_local.pull` fast-forwards to exactly the same worktree as `git pull
/// --ff-only`.
#[tokio::test]
async fn pull_matches_git_oracle() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_pull_oracle_src");

    let git_wt = git_clone(&src, "git_pull_oracle_git");
    let mine = temp_dir("git_pull_oracle_mine").join("wt");
    let mine_s = mine.to_string_lossy().to_string();
    exec_lua(
        &rpc,
        &format!("btv.git_local.clone({src:?}, {mine:?}):next(function() _G.cloned = true end)"),
    )
    .await;
    settle(&rpc, &["_G.cloned"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.cloned").await.as_bool(),
        Some(true)
    );

    // Advance the source (a modify + a new file), then pull both clones.
    commit_file(&src, "file.txt", "a\nb\nc\nd\n", "advance");
    commit_file(&src, "extra.txt", "extra\n", "add extra");

    git(&git_wt, &["pull", "-q", "--ff-only"]);
    exec_lua(
        &rpc,
        &format!("btv.git_local.pull({mine:?}):next(function() _G.pulled = true end, function(e) _G.err = e end)"),
    )
    .await;
    settle(&rpc, &["_G.pulled", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.err and _G.err.message")
            .await
            .as_str(),
        None
    );
    assert_eq!(
        snapshot_worktree(&git_wt),
        snapshot_worktree(Path::new(&mine_s)),
        "pulled worktree differs from `git pull --ff-only`"
    );
}

/// Oracle: `btv.git_local.submodule_update{init,recursive}` checks out the submodule to
/// the same content as `git submodule update --init --recursive`.
#[tokio::test]
async fn submodule_update_matches_git_oracle() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let sub = temp_dir("git_sm_oracle_sub").join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    git(&sub, &["init", "-q", "-b", "main"]);
    commit_file(&sub, "subfile.txt", "hello from submodule\n", "sub initial");
    commit_file(&sub, "more.txt", "more\n", "sub second");

    let super_repo = make_repo("git_sm_oracle_super");
    let sub_s = sub.to_string_lossy().to_string();
    git(
        &super_repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &sub_s,
            "vendored",
        ],
    );
    git(&super_repo, &["commit", "-q", "-m", "add submodule"]);

    // Oracle: git clone (no recurse) + submodule update --init --recursive.
    let git_wt = git_clone(&super_repo, "git_sm_oracle_git");
    git(
        &git_wt,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
            "--recursive",
        ],
    );

    // Mine: btv.git_local.clone + submodule_update.
    let mine = temp_dir("git_sm_oracle_mine").join("wt");
    let mine_s = mine.to_string_lossy().to_string();
    exec_lua(
        &rpc,
        &format!(
            "btv.async(function()\n\
               btv.await(btv.git_local.clone({super_repo:?}, {mine:?}))\n\
               btv.await(btv.git_local.submodule_update({mine:?}, {{ init = true, recursive = true }}))\n\
               _G.done = true\n\
             end)():catch(function(e) _G.err = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.done", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.err and _G.err.message")
            .await
            .as_str(),
        None
    );
    // Compare the checked-out submodule content on both sides.
    assert_eq!(
        snapshot_worktree(&git_wt.join("vendored")),
        snapshot_worktree(&Path::new(&mine_s).join("vendored")),
        "submodule worktree differs from `git submodule update`"
    );
}

/// Oracle: a submodule declared with a RELATIVE url (`../dep` — common on GitHub, where
/// a repo's submodules live under the same owner) resolves against the superproject's
/// remote. `btv.git_local.submodule_update` must check it out to the same content as `git
/// submodule update --init --recursive` (which resolves the relative url too). Guards the
/// relative-URL resolution gix's `sm.url()` does NOT do for us.
#[tokio::test]
async fn submodule_relative_url_matches_git_oracle() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let base = temp_dir("git_sm_rel");
    // A sibling `dep` repo the super references *relatively*.
    let dep = base.join("dep");
    std::fs::create_dir_all(&dep).unwrap();
    git(&dep, &["init", "-q", "-b", "main"]);
    commit_file(
        &dep,
        "reldep.txt",
        "relative submodule content\n",
        "dep initial",
    );

    // The super embeds dep at vendored/, then rewrites the committed `.gitmodules` url to
    // a RELATIVE `../dep`, so a cloner must resolve it against the super's origin.
    let super_repo = base.join("super");
    std::fs::create_dir_all(&super_repo).unwrap();
    git(&super_repo, &["init", "-q", "-b", "main"]);
    std::fs::write(super_repo.join("file.txt"), "super\n").unwrap();
    git(&super_repo, &["add", "-A"]);
    git(&super_repo, &["commit", "-q", "-m", "super initial"]);
    let dep_s = dep.to_string_lossy().to_string();
    git(
        &super_repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &dep_s,
            "vendored",
        ],
    );
    git(
        &super_repo,
        &[
            "config",
            "-f",
            ".gitmodules",
            "submodule.vendored.url",
            "../dep",
        ],
    );
    git(&super_repo, &["add", ".gitmodules"]);
    git(
        &super_repo,
        &["commit", "-q", "-m", "relative submodule url"],
    );

    // Oracle: git clone (no recurse) + recursive submodule update (git resolves `../dep`).
    let git_wt = git_clone(&super_repo, "git_sm_rel_git");
    git(
        &git_wt,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
            "--recursive",
        ],
    );

    // Mine: btv.git_local.clone + submodule_update (my resolver resolves `../dep`).
    let mine = temp_dir("git_sm_rel_mine").join("wt");
    let mine_s = mine.to_string_lossy().to_string();
    exec_lua(
        &rpc,
        &format!(
            "btv.async(function()\n\
               btv.await(btv.git_local.clone({super_repo:?}, {mine:?}))\n\
               btv.await(btv.git_local.submodule_update({mine:?}, {{ init = true, recursive = true }}))\n\
               _G.done = true\n\
             end)():catch(function(e) _G.err = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.done", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.err and _G.err.message")
            .await
            .as_str(),
        None,
        "relative-url submodule_update rejected"
    );
    // The relative-url submodule was really checked out (non-empty) AND matches git.
    let mine_dep = Path::new(&mine_s).join("vendored").join("reldep.txt");
    assert!(
        mine_dep.exists(),
        "relative-url submodule not checked out at {mine_dep:?}"
    );
    assert_eq!(
        snapshot_worktree(&git_wt.join("vendored")),
        snapshot_worktree(&Path::new(&mine_s).join("vendored")),
        "relative-url submodule worktree differs from `git submodule update`"
    );
}

/// A non-repo path rejects loud with `ENOREPO` (never a silent empty result).
#[tokio::test]
async fn discover_rejects_outside_a_repo() {
    let (rpc, _incoming) = start().await;
    let dir = temp_dir("git_norepo");
    exec_lua(
        &rpc,
        &format!(
            "_G.code = nil\n\
             btv.git.discover({dir:?}):next(function() _G.code = 'RESOLVED' end, function(e) _G.code = e.code end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.code"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.code").await.as_str(),
        Some("ENOREPO")
    );
}

/// A file that is BOTH staged and then modified again is ONE entry carrying both
/// porcelain columns (`M` / `M`), not two half-filled ones. gix reports the staged
/// half (`TreeIndex`) and the unstaged half (`IndexWorktree`) as separate items; the
/// engine folds them per path, because otherwise every consumer must fold them
/// identically and a consumer that doesn't silently reports "staged, clean worktree"
/// for a file with unstaged edits.
#[tokio::test]
async fn status_folds_a_staged_and_modified_file_into_one_entry() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_fold");
    // Stage a change, then dirty the worktree again on top of it.
    std::fs::write(repo.join("file.txt"), "a\nb\nc\nstaged\n").unwrap();
    git(&repo, &["add", "-A"]);
    std::fs::write(repo.join("file.txt"), "a\nb\nc\nstaged\nunstaged\n").unwrap();

    exec_lua(
        &rpc,
        &format!(
            "_G.st = nil\n\
             btv.git.status({repo:?}):next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;

    assert_eq!(
        exec_lua(&rpc, "return _G.st and #_G.st.entries").await,
        rmpv::Value::from(1),
        "one path, one entry"
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.st.entries[1].index")
            .await
            .as_str(),
        Some("M"),
        "the staged column survives the fold"
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.st.entries[1].worktree")
            .await
            .as_str(),
        Some("M"),
        "the unstaged column survives the fold"
    );
}

/// An untracked file is porcelain's `??` — BOTH columns, not a bare worktree `?`.
/// Read literally, a lone `?` is neither `??` nor a known status letter, so every
/// consumer has to special-case it back into porcelain's spelling.
#[tokio::test]
async fn status_spells_untracked_as_both_columns() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_untracked");
    std::fs::write(repo.join("new.txt"), "fresh\n").unwrap();

    exec_lua(
        &rpc,
        &format!(
            "_G.st = nil\n\
             btv.git.status({repo:?}):next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;

    assert_eq!(
        exec_lua(&rpc, "return _G.st and _G.st.entries[1].path")
            .await
            .as_str(),
        Some("new.txt")
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.st.entries[1].index")
            .await
            .as_str(),
        Some("?")
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.st.entries[1].worktree")
            .await
            .as_str(),
        Some("?")
    );
}

/// A file renamed in the WORKTREE (not staged) is reported, as `R` on the worktree
/// column against its new path. gix surfaces this as an `index_worktree::Item::Rewrite`,
/// which the engine used to drop on the floor — so a rename showed no status at all.
#[tokio::test]
async fn status_reports_an_unstaged_rename() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_rename");
    // Rename on disk only — nothing staged, so gix must detect it as a worktree rewrite.
    std::fs::rename(repo.join("file.txt"), repo.join("renamed.txt")).unwrap();

    exec_lua(
        &rpc,
        &format!(
            "_G.st = nil\n\
             btv.git.status({repo:?}):next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;

    // One entry: the destination, marked `R` on the worktree column, carrying the path
    // it came from. (git's own porcelain does not detect unstaged renames — it prints
    // ` D file.txt` + `?? renamed.txt` — so this is deliberately more informative.)
    assert_eq!(
        exec_lua(&rpc, "return _G.st and #_G.st.entries").await,
        rmpv::Value::from(1)
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.st.entries[1].path")
            .await
            .as_str(),
        Some("renamed.txt")
    );
    assert_eq!(
        exec_lua(
            &rpc,
            "return _G.st.entries[1].index .. _G.st.entries[1].worktree"
        )
        .await
        .as_str(),
        Some(" R")
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.st.entries[1].orig_path")
            .await
            .as_str(),
        Some("file.txt"),
        "a rename carries the path it came from — porcelain's `R old -> new`"
    );
}

/// A non-rename entry's `orig_path` is empty, not nil — so a consumer can read the
/// field unconditionally.
#[tokio::test]
async fn status_leaves_orig_path_empty_for_a_plain_change() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_origpath");
    std::fs::write(repo.join("file.txt"), "a\nb\nc\nd\n").unwrap();
    exec_lua(
        &rpc,
        &format!(
            "_G.st = nil\n\
             btv.git.status({repo:?}):next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.st and _G.st.entries[1].orig_path")
            .await
            .as_str(),
        Some("")
    );
}

/// A file renamed AND staged, then edited again in the worktree, folds into one `RM`
/// entry that still knows where it came from. The rename source arrives on the
/// `TreeIndex` half and the modification on the `IndexWorktree` half, so a fold that
/// only merged the two columns would drop `orig_path` whenever gix happened to yield
/// the worktree half first.
#[tokio::test]
async fn status_keeps_the_rename_source_when_folding_a_later_edit() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_rename_edit");
    git(&repo, &["mv", "file.txt", "moved.txt"]);
    std::fs::write(repo.join("moved.txt"), "a\nb\nc\nedited\n").unwrap();

    exec_lua(
        &rpc,
        &format!(
            "_G.st = nil\n\
             btv.git.status({repo:?}):next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;

    assert_eq!(
        exec_lua(&rpc, "return _G.st and #_G.st.entries").await,
        rmpv::Value::from(1),
        "the staged rename and the later edit are one path, one entry"
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.st.entries[1].path")
            .await
            .as_str(),
        Some("moved.txt")
    );
    assert_eq!(
        exec_lua(
            &rpc,
            "return _G.st.entries[1].index .. _G.st.entries[1].worktree"
        )
        .await
        .as_str(),
        Some("RM")
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.st.entries[1].orig_path")
            .await
            .as_str(),
        Some("file.txt"),
        "the rename source survives the fold with the worktree edit"
    );
}

// ----- checkout (attach) + fetch ---------------------------------------------
//
// Two gaps the plugin lockfile ran into: `checkout` implemented only the DETACHING
// mode, so nothing could re-attach a detached checkout to its branch; and there was no
// `fetch`, so a shallow clone could never be deepened to reach an older commit. See
// docs/plans/2026-07-25-plugin-lockfile.md.

/// `checkout(dir, branch)` (no `detach`) attaches HEAD to a branch: HEAD becomes
/// symbolic again and the worktree matches that branch's tip. The inverse of the
/// detaching mode, and what makes a lock-pinned checkout movable again.
#[tokio::test]
async fn checkout_attaches_head_to_a_branch() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_attach_src");
    let first = git_out(&src, &["rev-parse", "HEAD"]);
    commit_file(&src, "added.txt", "second\n", "add another file");
    let tip = git_out(&src, &["rev-parse", "HEAD"]);

    let dest = temp_dir("git_attach_dest").join("cloned");
    let dest_s = dest.to_string_lossy().to_string();
    // Full clone, detach onto the older commit, then re-attach to `main`.
    exec_lua(
        &rpc,
        &format!(
            "_G.done, _G.err = nil, nil\n\
             btv.async(function()\n\
               btv.await(btv.git_local.clone({src:?}, {dest:?}))\n\
               btv.await(btv.git_local.checkout({dest:?}, {first:?}, {{ detach = true }}))\n\
               btv.await(btv.git_local.checkout({dest:?}, \"main\"))\n\
               _G.done = true\n\
             end)():catch(function(e) _G.err = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.done", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.err and _G.err.message")
            .await
            .as_str(),
        None,
        "attach flow rejected"
    );

    // HEAD is on the branch again (not detached) at its tip, and the worktree came along.
    exec_lua(
        &rpc,
        &format!("_G.h = nil\nbtv.git.head({dest:?}):next(function(r) _G.h = r end)"),
    )
    .await;
    settle(&rpc, &["_G.h"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.h and _G.h.detached")
            .await
            .as_bool(),
        Some(false),
        "HEAD should be attached to a branch"
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.h and _G.h.branch").await.as_str(),
        Some("main")
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.h and _G.h.sha").await.as_str(),
        Some(tip.as_str())
    );
    assert!(
        Path::new(&dest_s).join("added.txt").exists(),
        "attaching to the branch tip must bring the worktree along"
    );
    // The git oracle agrees HEAD is symbolic.
    assert_eq!(
        git_out(Path::new(&dest_s), &["symbolic-ref", "HEAD"]),
        "refs/heads/main"
    );
}

/// Attaching to a branch that exists only on the remote (a fresh clone tracks just the
/// default branch) creates the local branch from its remote-tracking ref, like
/// `git checkout <branch>` does.
#[tokio::test]
async fn checkout_attaches_to_a_remote_only_branch() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_remotebr_src");
    git(&src, &["checkout", "-q", "-b", "side"]);
    commit_file(&src, "side.txt", "on the side\n", "side commit");
    git(&src, &["checkout", "-q", "main"]);

    let dest = temp_dir("git_remotebr_dest").join("cloned");
    let dest_s = dest.to_string_lossy().to_string();
    exec_lua(
        &rpc,
        &format!(
            "_G.done, _G.err = nil, nil\n\
             btv.async(function()\n\
               btv.await(btv.git_local.clone({src:?}, {dest:?}))\n\
               btv.await(btv.git_local.checkout({dest:?}, \"side\"))\n\
               _G.done = true\n\
             end)():catch(function(e) _G.err = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.done", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.err and _G.err.message")
            .await
            .as_str(),
        None,
        "attach-to-remote-branch rejected"
    );
    assert_eq!(
        git_out(Path::new(&dest_s), &["symbolic-ref", "HEAD"]),
        "refs/heads/side"
    );
    assert!(Path::new(&dest_s).join("side.txt").exists());
}

/// Attaching to a ref that is nowhere (no local branch, no remote-tracking ref) fails
/// loud rather than silently leaving HEAD where it was.
#[tokio::test]
async fn checkout_attach_rejects_an_unknown_branch() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_nobr_src");
    let dest = temp_dir("git_nobr_dest").join("cloned");
    exec_lua(
        &rpc,
        &format!(
            "_G.done, _G.err = nil, nil\n\
             btv.async(function()\n\
               btv.await(btv.git_local.clone({src:?}, {dest:?}))\n\
               btv.await(btv.git_local.checkout({dest:?}, \"no-such-branch\"))\n\
               _G.done = true\n\
             end)():catch(function(e) _G.err = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.done", "_G.err"]).await;
    let msg = exec_lua(&rpc, "return _G.err and _G.err.message").await;
    let msg = msg.as_str().unwrap_or("");
    assert!(
        msg.contains("no-such-branch"),
        "must name the missing branch: {msg}"
    );
}

/// `fetch(dir, { unshallow = true })` removes a shallow clone's boundary, so an older
/// commit the `depth = 1` clone could not contain becomes reachable. This is what lets a
/// lockfile restore an earlier revision in place instead of re-cloning.
#[tokio::test]
async fn fetch_unshallow_makes_older_history_reachable() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_unshallow_src");
    let first = git_out(&src, &["rev-parse", "HEAD"]);
    commit_file(&src, "added.txt", "second\n", "second commit");

    let dest = temp_dir("git_unshallow_dest").join("cloned");
    let dest_s = dest.to_string_lossy().to_string();
    // A depth-1 clone cannot contain `first` — checking it out must fail...
    exec_lua(
        &rpc,
        &format!(
            "_G.err1, _G.ok2 = nil, nil\n\
             btv.async(function()\n\
               btv.await(btv.git_local.clone({src:?}, {dest:?}, {{ depth = 1 }}))\n\
               local ok, e = pcall(btv.await, btv.git_local.checkout({dest:?}, {first:?}, {{ detach = true }}))\n\
               if not ok then _G.err1 = tostring(e and e.message or e) end\n\
               -- ...until the clone is unshallowed, after which it succeeds.\n\
               btv.await(btv.git_local.fetch({dest:?}, {{ unshallow = true }}))\n\
               btv.await(btv.git_local.checkout({dest:?}, {first:?}, {{ detach = true }}))\n\
               _G.ok2 = true\n\
             end)():catch(function(e) _G.err2 = tostring(e and e.message or e) end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.ok2", "_G.err2"]).await;
    assert!(
        exec_lua(&rpc, "return _G.err1").await.as_str().is_some(),
        "a depth-1 clone should not be able to reach the parent commit"
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.ok2").await.as_bool(),
        Some(true),
        "after unshallow the older commit must be reachable; err2={:?}",
        exec_lua(&rpc, "return _G.err2").await
    );
    assert_eq!(
        git_out(Path::new(&dest_s), &["rev-parse", "HEAD"]),
        first,
        "HEAD should sit on the previously-unreachable commit"
    );
    // The shallow marker is gone — the oracle agrees it is a full repo now.
    assert!(
        !Path::new(&dest_s).join(".git").join("shallow").exists(),
        "unshallow should remove .git/shallow"
    );
}

/// A plain `fetch(dir)` updates remote-tracking refs without touching the worktree or
/// the shallow boundary.
#[tokio::test]
async fn fetch_updates_tracking_refs_without_touching_the_worktree() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_fetch_src");
    let dest = temp_dir("git_fetch_dest").join("cloned");
    let dest_s = dest.to_string_lossy().to_string();
    exec_lua(
        &rpc,
        &format!(
            "_G.cloned, _G.cerr = nil, nil\n\
             btv.async(function()\n\
               btv.await(btv.git_local.clone({src:?}, {dest:?}))\n\
               _G.cloned = true\n\
             end)():catch(function(e) _G.cerr = tostring(e and e.message or e) end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.cloned", "_G.cerr"]).await;
    let before = git_out(Path::new(&dest_s), &["rev-parse", "HEAD"]);

    // The remote moves on; a fetch brings the tracking ref forward but leaves HEAD and
    // the worktree exactly where they were (that is `pull`'s job, not `fetch`'s).
    commit_file(&src, "added.txt", "second\n", "second commit");
    let tip = git_out(&src, &["rev-parse", "HEAD"]);
    exec_lua(
        &rpc,
        &format!(
            "_G.done, _G.err = nil, nil\n\
             btv.git_local.fetch({dest:?}):next(function() _G.done = true end)\n\
               :catch(function(e) _G.err = tostring(e and e.message or e) end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.done", "_G.err"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.done").await.as_bool(),
        Some(true),
        "fetch rejected: {:?}",
        exec_lua(&rpc, "return _G.err").await
    );
    assert_eq!(
        git_out(Path::new(&dest_s), &["rev-parse", "HEAD"]),
        before,
        "fetch must not move HEAD"
    );
    assert!(
        !Path::new(&dest_s).join("added.txt").exists(),
        "fetch must not touch the worktree"
    );
    assert_eq!(
        git_out(
            Path::new(&dest_s),
            &["rev-parse", "refs/remotes/origin/main"]
        ),
        tip,
        "fetch must advance the remote-tracking ref"
    );
}

/// Attaching to a branch that exists only as a remote-tracking ref must set that branch
/// up to track its remote, exactly as `git checkout <branch>` does — otherwise the very
/// thing attaching exists for (making `pull` runnable again on a commit-pinned checkout)
/// fails on the next call with "branch has no upstream to pull from".
#[tokio::test]
async fn attaching_to_a_remote_only_branch_tracks_its_upstream_so_pull_works() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let src = make_repo("git_track_src");
    git(&src, &["checkout", "-q", "-b", "side"]);
    commit_file(&src, "side.txt", "on the side\n", "side commit");
    git(&src, &["checkout", "-q", "main"]);

    let dest = temp_dir("git_track_dest").join("cloned");
    let dest_s = dest.to_string_lossy().to_string();
    // Clone (HEAD lands on main, so `side` arrives only as refs/remotes/origin/side),
    // then attach to `side`.
    exec_lua(
        &rpc,
        &format!(
            "_G.attached, _G.aerr = nil, nil\n\
             btv.async(function()\n\
               btv.await(btv.git_local.clone({src:?}, {dest:?}))\n\
               btv.await(btv.git_local.checkout({dest:?}, \"side\"))\n\
               _G.attached = true\n\
             end)():catch(function(e) _G.aerr = tostring(e and e.message or e) end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.attached", "_G.aerr"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.attached").await.as_bool(),
        Some(true),
        "attach failed: {:?}",
        exec_lua(&rpc, "return _G.aerr").await
    );

    // The remote's `side` moves on, and a pull must fast-forward onto it. This is the
    // assertion that fails without the tracking config: `pull` resolves the upstream
    // through `branch.<name>.merge` / `.remote`, which a hand-created ref does not have.
    git(&src, &["checkout", "-q", "side"]);
    commit_file(&src, "side2.txt", "more\n", "second side commit");
    let tip = git_out(&src, &["rev-parse", "HEAD"]);
    git(&src, &["checkout", "-q", "main"]);

    exec_lua(
        &rpc,
        &format!(
            "_G.pulled, _G.perr = nil, nil\n\
             btv.git_local.pull({dest:?}):next(function(r) _G.pulled = r.updated end)\n\
               :catch(function(e) _G.perr = tostring(e and e.message or e) end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.pulled", "_G.perr"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.pulled").await.as_bool(),
        Some(true),
        "pull after attach must fast-forward, not reject: {:?}",
        exec_lua(&rpc, "return _G.perr").await
    );
    assert_eq!(
        git_out(Path::new(&dest_s), &["rev-parse", "HEAD"]),
        tip,
        "the attached branch should have advanced to the remote tip"
    );
}

/// `btv.git.status(path, { ignored = true })` reports git-ignored paths as porcelain's
/// `!!` — both columns — and reports them ONLY when asked. The default (no opts, or
/// `ignored = false`) must stay byte-identical to what every existing consumer sees,
/// because emitting ignored costs a full dirwalk of directories git otherwise prunes.
///
/// A file tree needs this: `.gitignore` parsing in a plugin is a heuristic that rots on
/// nested ignore files, negations, and `core.excludesFile`. The engine already knows.
#[tokio::test]
async fn status_reports_ignored_paths_only_when_asked() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_ignored");
    std::fs::write(repo.join(".gitignore"), "ignored.log\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "ignore"]);
    std::fs::write(repo.join("ignored.log"), "noise\n").unwrap();

    // A helper that collects "<path>=<XY>" for every entry, sorted, so one assertion
    // reads the whole status set.
    let collect = "return (function()\n\
           if not _G.st then return nil end\n\
           local out = {}\n\
           for _, e in ipairs(_G.st.entries) do\n\
             out[#out + 1] = e.path .. \"=\" .. e.index .. e.worktree\n\
           end\n\
           table.sort(out)\n\
           return table.concat(out, \",\")\n\
         end)()";

    // Default: the ignored file is invisible (the repo is otherwise clean).
    exec_lua(
        &rpc,
        &format!(
            "_G.st, _G.sterr = nil, nil\n\
             btv.git.status({repo:?}):next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;
    assert_eq!(
        exec_lua(&rpc, collect).await.as_str(),
        Some(""),
        "an ignored file must not show without opts.ignored: {:?}",
        exec_lua(&rpc, "return _G.sterr").await
    );

    // Asked for: it arrives as `!!`.
    exec_lua(
        &rpc,
        &format!(
            "_G.st, _G.sterr = nil, nil\n\
             btv.git.status({repo:?}, {{ ignored = true }})\n\
               :next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;
    assert_eq!(
        exec_lua(&rpc, collect).await.as_str(),
        Some("ignored.log=!!"),
        "opts.ignored must report the ignored file as `!!`: {:?}",
        exec_lua(&rpc, "return _G.sterr").await
    );
}

/// An ignored DIRECTORY collapses to ONE entry (`target`), not one per file inside it —
/// the property that makes this usable in a file tree at all (a `target/` or
/// `node_modules/` can hold tens of thousands of paths). A consumer resolves
/// directory-ness from its own model and matches descendants by path prefix, so the
/// entry carries the plain path, exactly like a collapsed *untracked* directory already
/// does.
#[tokio::test]
async fn status_collapses_an_ignored_directory_into_one_entry() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_ignored_dir");
    std::fs::write(repo.join(".gitignore"), "target\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "ignore"]);
    let target = repo.join("target");
    std::fs::create_dir_all(target.join("deep/deeper")).unwrap();
    for name in ["a.o", "b.o", "c.o"] {
        std::fs::write(target.join(name), "x").unwrap();
        std::fs::write(target.join("deep").join(name), "x").unwrap();
        std::fs::write(target.join("deep/deeper").join(name), "x").unwrap();
    }
    exec_lua(
        &rpc,
        &format!(
            "_G.st, _G.sterr = nil, nil\n\
             btv.git.status({repo:?}, {{ ignored = true }})\n\
               :next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;
    // Exactly one entry, naming the directory — not the 9 files under it.
    assert_eq!(
        exec_lua(&rpc, "return _G.st and #_G.st.entries")
            .await
            .as_u64(),
        Some(1),
        "an ignored directory must collapse to one entry: {:?} / {:?}",
        exec_lua(&rpc, "return _G.sterr").await,
        exec_lua(
            &rpc,
            "return _G.st and table.concat((function() local t = {} \
               for _, e in ipairs(_G.st.entries) do t[#t + 1] = e.path end return t end)(), \",\")"
        )
        .await,
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.st.entries[1].path")
            .await
            .as_str(),
        Some("target")
    );
    assert_eq!(
        exec_lua(
            &rpc,
            "return _G.st.entries[1].index .. _G.st.entries[1].worktree"
        )
        .await
        .as_str(),
        Some("!!")
    );
}

/// Ignored reporting must not swallow the ordinary statuses: with `ignored = true` a
/// modified tracked file still reads `M` and an untracked one still reads `??`, beside
/// the `!!` entries. (A dirwalk that reclassified untracked paths as ignored would pass
/// the tests above and still break every consumer.)
#[tokio::test]
async fn status_with_ignored_keeps_modified_and_untracked_intact() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_ignored_mix");
    std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "ignore"]);
    std::fs::write(repo.join("file.txt"), "a\nb\nc\nd\n").unwrap(); // tracked, modified
    std::fs::write(repo.join("fresh.txt"), "new\n").unwrap(); // untracked
    std::fs::write(repo.join("noise.log"), "noise\n").unwrap(); // ignored

    exec_lua(
        &rpc,
        &format!(
            "_G.st, _G.sterr = nil, nil\n\
             btv.git.status({repo:?}, {{ ignored = true }})\n\
               :next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;
    assert_eq!(
        exec_lua(
            &rpc,
            "return (function()\n\
               if not _G.st then return nil end\n\
               local out = {}\n\
               for _, e in ipairs(_G.st.entries) do\n\
                 out[#out + 1] = e.path .. \"=\" .. e.index .. e.worktree\n\
               end\n\
               table.sort(out)\n\
               return table.concat(out, \",\")\n\
             end)()"
        )
        .await
        .as_str(),
        Some("file.txt= M,fresh.txt=??,noise.log=!!"),
        "ignored reporting must leave M / ?? alone: {:?}",
        exec_lua(&rpc, "return _G.sterr").await
    );
}

/// Run `args` as root of a fresh user namespace mapping the caller's subordinate uids,
/// so a `chown` inside lands on a uid outside that is not ours. `false` if unavailable.
#[cfg(unix)]
fn in_userns(args: &[&str]) -> bool {
    Command::new("unshare")
        .args(["--map-auto", "--map-root-user"])
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Hand `dir` (recursively) to another uid, making the repository in it untrusted.
/// `false` when the platform can't (no `unshare --map-auto` / subordinate uid range).
#[cfg(unix)]
fn disown(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let ours = std::fs::metadata(dir).map(|m| m.uid()).ok();
    in_userns(&["chown", "-R", "1:1", &dir.to_string_lossy()])
        && std::fs::metadata(dir).map(|m| m.uid()).ok() != ours
}

/// Remove a tree [`disown`] may have handed to another uid.
#[cfg(unix)]
fn remove_tree(dir: &Path) {
    if std::fs::remove_dir_all(dir).is_err() && dir.exists() {
        in_userns(&["rm", "-rf", &dir.to_string_lossy()]);
    }
}

/// A repo whose `.gitattributes` puts `file.txt` through the `evil` filter, and whose
/// `.git/config` (written after the commit, so the fixture's own git never runs it)
/// makes that filter's `clean` command touch the returned marker, outside the repo.
/// `file.txt` is then edited at the same size, so status must hash it — through the
/// filter, when the filter runs.
fn make_filter_repo(tag: &str) -> (PathBuf, PathBuf) {
    let repo = temp_dir(tag).join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
    std::fs::write(repo.join("file.txt"), "a\nb\nc\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "initial"]);
    let marker = repo.parent().unwrap().join("FILTER-RAN");
    let _ = std::fs::remove_file(&marker);
    let mut config = std::fs::read_to_string(repo.join(".git/config")).unwrap();
    config.push_str(&format!(
        "[filter \"evil\"]\n\tclean = \"touch '{}'; cat\"\n",
        // Forward slashes: a `\` inside a quoted git-config value starts an escape
        // (`C:\Users` is an invalid `\U`, failing the whole config), while `sh` —
        // which runs the filter, Git for Windows' too — takes `C:/Users/…` as-is.
        marker.to_string_lossy().replace('\\', "/")
    ));
    std::fs::write(repo.join(".git/config"), config).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(repo.join("file.txt"), "a\nB\nc\n").unwrap();
    (repo, marker)
}

/// Lua that runs `btv.git.status` on `repo` twice, in sequence, recording every
/// `btv.notify` message in `_G.__notes` and the second result as `<path>=<XY>` pairs
/// in `_G.__st` (or `err:<code>`).
fn status_twice_lua(repo: &Path) -> String {
    let repo = repo.to_string_lossy().replace('\\', "\\\\");
    format!(
        r#"_G.__st = nil
           _G.__notes = {{}}
           local orig = btv.notify
           btv.notify = function(m, ...)
             table.insert(_G.__notes, m)
             return orig(m, ...)
           end
           local function fmt(r)
             local out = {{}}
             for _, e in ipairs(r.entries) do
               out[#out + 1] = e.path .. "=" .. e.index .. e.worktree
             end
             table.sort(out)
             return table.concat(out, ",")
           end
           btv.git.status("{repo}"):next(function()
             return btv.git.status("{repo}")
           end):next(
             function(r) _G.__st = fmt(r) end,
             function(e) _G.__st = "err:" .. tostring(e.code) end)
           return 1"#,
    )
}

/// git parity: a repository you own is trusted, so the filter its own config defines
/// runs when status compares an edited file — as `git status` would run it.
#[tokio::test]
async fn status_runs_a_trusted_repos_clean_filter() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (repo, marker) = make_filter_repo("git_filter_trusted");
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, &status_twice_lua(&repo)).await;
    settle(&rpc, &["_G.__st"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.__st").await.as_str(),
        Some("file.txt= M")
    );
    assert!(
        marker.exists(),
        "a trusted repository's clean filter must run"
    );
    assert_eq!(
        exec_lua(&rpc, "return #_G.__notes").await.as_i64(),
        Some(0),
        "nothing was skipped, so nothing is reported"
    );
}

/// A repository owned by another user is untrusted (git's `safe.directory` rule):
/// statusing it must not run the filter its `.git/config` defines — opening a file in
/// someone else's checkout must not execute their commands — yet status still reports
/// the edit, compared unfiltered, and the user is told ONCE that the filter was skipped.
#[cfg(unix)]
#[tokio::test]
async fn status_of_an_untrusted_repo_skips_its_filter_and_says_so_once() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (repo, marker) = make_filter_repo("git_filter_untrusted");
    if !disown(&repo) {
        eprintln!("skip: cannot hand the fixture to another uid (no `unshare --map-auto`)");
        remove_tree(&repo);
        return;
    }
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, &status_twice_lua(&repo)).await;
    settle(&rpc, &["_G.__st"]).await;
    let st = exec_lua(&rpc, "return _G.__st").await;
    let notes = exec_lua(&rpc, "return table.concat(_G.__notes, '\\n')").await;
    let count = exec_lua(&rpc, "return #_G.__notes").await.as_i64();
    remove_tree(&repo);
    assert!(
        !marker.exists(),
        "an untrusted repository's filter driver ran"
    );
    assert_eq!(st.as_str(), Some("file.txt= M"));
    assert_eq!(count, Some(1), "told once across two statuses: {notes:?}");
    let notes = notes.as_str().unwrap_or_default().to_string();
    assert!(
        notes.contains("evil") && notes.contains("not trusted"),
        "the notice names the skipped filter: {notes}"
    );
}

// ----- diff base (`rev`), untracked listing, and buffer text ------------------------

/// Run `btv.git.status(repo, <opts>)` and return its entries as sorted `<path>=<XY>`
/// pairs joined by `,`, or `err:<code>` when it rejects.
async fn status_pairs(rpc: &Rpc, repo: &Path, opts: &str) -> String {
    exec_lua(
        rpc,
        &format!(
            r#"_G.__st = nil
               btv.git.status({repo:?}, {opts}):next(
                 function(r)
                   local out = {{}}
                   for _, e in ipairs(r.entries) do
                     out[#out + 1] = e.path .. "=" .. e.index .. e.worktree
                   end
                   table.sort(out)
                   _G.__st = table.concat(out, ",")
                 end,
                 function(e) _G.__st = "err:" .. tostring(e.code) end)"#,
        ),
    )
    .await;
    settle(rpc, &["_G.__st"]).await;
    exec_lua(rpc, "return _G.__st")
        .await
        .as_str()
        .unwrap()
        .to_string()
}

/// Run `btv.git.diff_file(repo, file, <opts>)` and return `added/changed/removed` plus
/// each hunk as `o_start,o_count,n_start,n_count`, or `err:<code>` when it rejects.
async fn diff_summary(rpc: &Rpc, repo: &Path, file: &Path, opts: &str) -> String {
    exec_lua(
        rpc,
        &format!(
            r#"_G.__d = nil
               btv.git.diff_file({repo:?}, {file:?}, {opts}):next(
                 function(r)
                   local out = {{ r.added .. "/" .. r.changed .. "/" .. r.removed }}
                   for _, h in ipairs(r.hunks) do
                     out[#out + 1] = h.old_start .. "," .. h.old_count .. ","
                       .. h.new_start .. "," .. h.new_count
                   end
                   _G.__d = table.concat(out, " ")
                 end,
                 function(e) _G.__d = "err:" .. tostring(e.code) end)"#,
        ),
    )
    .await;
    settle(rpc, &["_G.__d"]).await;
    exec_lua(rpc, "return _G.__d")
        .await
        .as_str()
        .unwrap()
        .to_string()
}

/// `untracked = "all"` lists every file inside a new directory; the default still
/// collapses the directory into one entry (the file tree depends on that).
#[tokio::test]
async fn status_untracked_all_lists_each_file_of_a_new_directory() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_untracked_all");
    std::fs::create_dir_all(repo.join("fresh/deep")).unwrap();
    std::fs::write(repo.join("fresh/a.txt"), "a\n").unwrap();
    std::fs::write(repo.join("fresh/deep/b.txt"), "b\n").unwrap();

    assert_eq!(status_pairs(&rpc, &repo, "{}").await, "fresh=??");
    assert_eq!(
        status_pairs(&rpc, &repo, r#"{ untracked = "all" }"#).await,
        "fresh/a.txt=??,fresh/deep/b.txt=??"
    );
    assert_eq!(
        status_pairs(&rpc, &repo, r#"{ untracked = "normal" }"#).await,
        "fresh=??"
    );
}

/// An unknown `untracked` value fails loud at the call rather than defaulting.
#[tokio::test]
async fn status_rejects_an_unknown_untracked_mode() {
    let (rpc, _incoming) = start().await;
    let r = exec_lua(
        &rpc,
        r#"local ok, e = pcall(btv.git.status, ".", { untracked = "every" })
           return tostring(ok) .. ":" .. tostring(e)"#,
    )
    .await;
    let r = r.as_str().unwrap();
    assert!(
        r.starts_with("false:") && r.contains("'normal' or 'all'"),
        "got {r}"
    );
}

/// `rev` moves the index column's base: after a second commit, the default status is
/// clean, but against the first commit the committed change reads as `M`, a file added
/// since reads as `A`, and an uncommitted edit on top still shows in the worktree column.
#[tokio::test]
async fn status_rev_compares_against_that_revision() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_rev");
    let first = git_out(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["branch", "base"]);
    std::fs::write(repo.join("file.txt"), "a\nB\nc\n").unwrap();
    std::fs::write(repo.join("added.txt"), "new\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "second"]);

    assert_eq!(status_pairs(&rpc, &repo, "{}").await, "");
    assert_eq!(
        status_pairs(&rpc, &repo, &format!("{{ rev = {first:?} }}")).await,
        "added.txt=A ,file.txt=M "
    );
    // A branch name resolves the same way, and the worktree column is unaffected.
    std::fs::write(repo.join("added.txt"), "newer\n").unwrap();
    assert_eq!(
        status_pairs(&rpc, &repo, r#"{ rev = "base" }"#).await,
        "added.txt=AM,file.txt=M "
    );
    assert_eq!(
        status_pairs(&rpc, &repo, r#"{ rev = "HEAD" }"#).await,
        "added.txt= M"
    );
}

/// A base that does not resolve rejects `ENOENT` instead of reporting a bogus status.
#[tokio::test]
async fn status_rev_rejects_an_unknown_revision() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_bad_rev");
    assert_eq!(
        status_pairs(&rpc, &repo, r#"{ rev = "origin/nope" }"#).await,
        "err:ENOENT"
    );
}

/// `text` is diffed instead of the file on disk, so a caller sees a buffer's unsaved
/// edits: the disk still matches HEAD, yet the change and the appended line show up.
#[tokio::test]
async fn diff_file_text_diffs_content_that_is_not_on_disk() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_diff_text");
    let file = repo.join("file.txt");
    assert_eq!(diff_summary(&rpc, &repo, &file, "{}").await, "0/0/0");
    assert_eq!(
        diff_summary(&rpc, &repo, &file, r#"{ text = "a\nB\nc\nd\n" }"#).await,
        "1/1/0 2,1,2,1 3,0,4,1"
    );
    // An empty text is a real (all-removed) side, not "use the disk".
    assert_eq!(
        diff_summary(&rpc, &repo, &file, r#"{ text = "" }"#).await,
        "0/0/3 1,3,0,0"
    );
}

/// `rev` picks the base blob; a file that did not exist there is all additions; an
/// unknown `rev` rejects `ENOENT`.
#[tokio::test]
async fn diff_file_rev_picks_the_base_blob() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_diff_rev");
    git(&repo, &["branch", "base"]);
    let file = repo.join("file.txt");
    std::fs::write(&file, "a\nB\nc\n").unwrap();
    std::fs::write(repo.join("added.txt"), "x\ny\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "second"]);

    assert_eq!(diff_summary(&rpc, &repo, &file, "{}").await, "0/0/0");
    assert_eq!(
        diff_summary(&rpc, &repo, &file, r#"{ rev = "base" }"#).await,
        "0/1/0 2,1,2,1"
    );
    assert_eq!(
        diff_summary(&rpc, &repo, &repo.join("added.txt"), r#"{ rev = "base" }"#).await,
        "2/0/0 0,0,1,2"
    );
    assert_eq!(
        diff_summary(&rpc, &repo, &file, r#"{ rev = "nope" }"#).await,
        "err:ENOENT"
    );
}

/// `HEAD` in a repository with no commits is an empty base, not an error: every line
/// of the buffer is an addition.
#[tokio::test]
async fn diff_file_head_of_an_unborn_repo_is_an_empty_base() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = temp_dir("git_diff_unborn").join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    let file = repo.join("f.txt");
    std::fs::write(&file, "1\n2\n").unwrap();
    assert_eq!(
        diff_summary(&rpc, &repo, &file, r#"{ rev = "HEAD" }"#).await,
        "2/0/0 0,0,1,2"
    );
}

/// `merge_base = true` compares against where the current branch forked from `rev`:
/// a commit that landed on `main` after the fork shows up against `main` itself (as a
/// reverse change), but not against the merge base. Branches with no shared history
/// reject `ENOENT`.
#[tokio::test]
async fn merge_base_ignores_commits_that_landed_on_the_base_after_the_fork() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_merge_base");
    std::fs::write(repo.join("other.txt"), "1\n2\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "other"]);
    git(&repo, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(repo.join("file.txt"), "a\nB\nc\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "feature work"]);
    git(&repo, &["checkout", "-q", "main"]);
    std::fs::write(repo.join("other.txt"), "1\n2\n3\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "upstream work"]);
    git(&repo, &["checkout", "-q", "feature"]);

    assert_eq!(
        status_pairs(&rpc, &repo, r#"{ rev = "main" }"#).await,
        "file.txt=M ,other.txt=M "
    );
    assert_eq!(
        status_pairs(&rpc, &repo, r#"{ rev = "main", merge_base = true }"#).await,
        "file.txt=M "
    );
    let other = repo.join("other.txt");
    assert_eq!(
        diff_summary(&rpc, &repo, &other, r#"{ rev = "main" }"#).await,
        "0/0/1 3,1,2,0"
    );
    assert_eq!(
        diff_summary(
            &rpc,
            &repo,
            &other,
            r#"{ rev = "main", merge_base = true }"#
        )
        .await,
        "0/0/0"
    );
    assert_eq!(
        diff_summary(
            &rpc,
            &repo,
            &repo.join("file.txt"),
            r#"{ rev = "main", merge_base = true }"#
        )
        .await,
        "0/1/0 2,1,2,1"
    );

    // An orphan branch shares no history with `feature`.
    git(&repo, &["checkout", "-q", "--orphan", "lonely"]);
    git(&repo, &["commit", "-q", "-m", "lonely root"]);
    git(&repo, &["checkout", "-q", "feature"]);
    assert_eq!(
        status_pairs(&rpc, &repo, r#"{ rev = "lonely", merge_base = true }"#).await,
        "err:ENOENT"
    );
}

/// A bare relative file name (`file.txt`, what a buffer opened as `bemtvi file.txt` is
/// named) resolves against the editor's working directory, at the call: the op runs on
/// another thread, where the process directory is shared and not the editor's to rely
/// on (every server in this test binary shares one). It used to reject `ENOREPO`.
#[tokio::test]
async fn a_bare_relative_file_name_resolves_against_the_cwd() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_relative_name");
    std::fs::write(repo.join("file.txt"), "a\nB\nc\n").unwrap();
    bemtvi_test_harness::command(&rpc, &format!("cd {}", repo.display())).await;
    let rel = Path::new("file.txt");
    assert_eq!(diff_summary(&rpc, rel, rel, "{}").await, "0/1/0 2,1,2,1");
    exec_lua(
        &rpc,
        r#"_G.__show = nil
           btv.git.show("file.txt", "HEAD"):next(
             function(b) _G.__show = b end,
             function(e) _G.__show = "err:" .. tostring(e.code) end)"#,
    )
    .await;
    settle(&rpc, &["_G.__show"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.__show").await.as_str(),
        Some("a\nb\nc\n")
    );
}

/// `diff_file` says whether the file is git-ignored: untracked and excluded, itself or
/// through a directory. A tracked file never is, even one an ignore rule matches, and
/// neither is a plain untracked file.
#[tokio::test]
async fn diff_file_reports_a_git_ignored_file() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_diff_ignored");
    std::fs::write(repo.join(".gitignore"), "*.log\nbuild/\n").unwrap();
    std::fs::write(repo.join("kept.log"), "tracked anyway\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["add", "-f", "kept.log"]);
    git(&repo, &["commit", "-q", "-m", "ignore rules"]);
    std::fs::write(repo.join("noise.log"), "x\n").unwrap();
    std::fs::create_dir_all(repo.join("build/deep")).unwrap();
    std::fs::write(repo.join("build/deep/out.txt"), "x\n").unwrap();
    std::fs::write(repo.join("new.txt"), "x\n").unwrap();

    for (file, want) in [
        ("noise.log", "true"),
        ("build/deep/out.txt", "true"),
        ("new.txt", "false"),
        ("file.txt", "false"),
        ("kept.log", "false"),
    ] {
        let path = repo.join(file);
        exec_lua(
            &rpc,
            &format!(
                r#"_G.__ig = nil
                   btv.git.diff_file({repo:?}, {path:?}):next(
                     function(r) _G.__ig = tostring(r.ignored) end,
                     function(e) _G.__ig = "err:" .. tostring(e.code) end)"#,
            ),
        )
        .await;
        settle(&rpc, &["_G.__ig"]).await;
        assert_eq!(
            exec_lua(&rpc, "return _G.__ig").await.as_str(),
            Some(want),
            "{file}"
        );
    }
}

/// A worktree file that exists but cannot be read rejects instead of reading as empty:
/// an unreadable file is not a deleted one, and "every line removed" would be a lie.
#[cfg(unix)]
#[tokio::test]
async fn diff_file_rejects_an_unreadable_worktree_file() {
    use std::os::unix::fs::PermissionsExt;
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_diff_unreadable");
    let file = repo.join("file.txt");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&file).is_ok() {
        // Running as root: permissions do not stop the read.
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        eprintln!("skip: permissions do not restrict this user");
        return;
    }
    let got = diff_summary(&rpc, &repo, &file, "{}").await;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(got, "err:EIO");
    // A file that is really gone is still all removals.
    std::fs::remove_file(&file).unwrap();
    assert_eq!(
        diff_summary(&rpc, &repo, &file, "{}").await,
        "0/0/3 1,3,0,0"
    );
}

/// A base blob that cannot be read (a corrupt object) rejects instead of reading as
/// "the file is new": every line showing as added would hide the corruption.
#[tokio::test]
async fn diff_file_rejects_a_base_blob_it_cannot_read() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_diff_corrupt_blob");
    let file = repo.join("file.txt");
    let blob = git_out(&repo, &["rev-parse", "HEAD:file.txt"]);
    let obj = repo.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
    let mut perms = std::fs::metadata(&obj).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&obj, perms).unwrap();
    std::fs::write(&obj, b"not a zlib stream").unwrap();
    assert_eq!(diff_summary(&rpc, &repo, &file, "{}").await, "err:EGIT");
}

/// The new side goes through the repository's to-git conversion before the diff, as
/// `git diff` does: with `core.autocrlf=true` (Git for Windows' default) a checkout
/// holds CRLF while the blob holds LF, and an untouched file is unchanged, not
/// every line changed. The same holds for a buffer's `text`.
#[tokio::test]
async fn diff_file_applies_the_repos_eol_conversion_to_the_new_side() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_diff_autocrlf");
    git(&repo, &["config", "core.autocrlf", "true"]);
    let file = repo.join("file.txt");
    std::fs::write(&file, "a\r\nb\r\nc\r\n").unwrap();
    assert_eq!(diff_summary(&rpc, &repo, &file, "{}").await, "0/0/0");
    assert_eq!(
        diff_summary(&rpc, &repo, &file, r#"{ text = "a\r\nB\r\nc\r\n" }"#).await,
        "0/1/0 2,1,2,1"
    );
}

/// Unmerged paths read as git spells them: each of the seven stage combinations gets
/// its own `XY` (`DD AU UD UA DU AA UU`), and a path whose deletion is staged while the
/// file stays on disk (`git rm --cached`) is two entries, `D ` and `??`, as
/// `git status --porcelain` lists it. Checked against git itself on the same repo.
#[tokio::test]
async fn status_spells_conflicts_and_a_staged_delete_like_git() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_conflicts");
    let names = ["dd", "au", "ud", "ua", "du", "aa", "uu"];
    for n in names {
        std::fs::write(repo.join(format!("{n}.txt")), format!("{n}\n")).unwrap();
    }
    std::fs::write(repo.join("keep.txt"), "keep\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "paths"]);
    let blob = |s: &str| {
        let out = Command::new("git")
            .args(["hash-object", "-w", "--stdin"])
            .current_dir(&repo)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut c| {
                use std::io::Write as _;
                c.stdin.take().unwrap().write_all(s.as_bytes())?;
                c.wait_with_output()
            })
            .expect("hash-object");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let (b, o, t) = (blob("base\n"), blob("ours\n"), blob("theirs\n"));
    let mut rm = vec!["rm", "-q", "--cached"];
    let files: Vec<String> = names.iter().map(|n| format!("{n}.txt")).collect();
    rm.extend(files.iter().map(String::as_str));
    git(&repo, &rm);
    // Stage 1 = base, 2 = ours, 3 = theirs: one combination per path.
    let stages: &[(&str, &[(u8, &str)])] = &[
        ("dd", &[(1, &b)]),
        ("au", &[(2, &o)]),
        ("ud", &[(1, &b), (2, &o)]),
        ("ua", &[(3, &t)]),
        ("du", &[(1, &b), (3, &t)]),
        ("aa", &[(2, &o), (3, &t)]),
        ("uu", &[(1, &b), (2, &o), (3, &t)]),
    ];
    let mut info = String::new();
    for (n, ss) in stages {
        for (stage, id) in *ss {
            info.push_str(&format!("100644 {id} {stage}\t{n}.txt\n"));
        }
    }
    let info_file = repo.parent().unwrap().join("index-info");
    std::fs::write(&info_file, info).unwrap();
    let status = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "git update-index --index-info < {}",
            info_file.display()
        ))
        .current_dir(&repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .unwrap();
    assert!(status.success());
    git(&repo, &["rm", "-q", "--cached", "keep.txt"]);

    let mut want: Vec<String> = git_out(&repo, &["status", "--porcelain"])
        .lines()
        .map(|l| format!("{}={}", &l[3..], &l[..2]))
        .collect();
    want.sort();
    let want = want.join(",");
    assert_eq!(
        want,
        "aa.txt=AA,au.txt=AU,dd.txt=DD,du.txt=DU,keep.txt=??,keep.txt=D ,\
         ua.txt=UA,ud.txt=UD,uu.txt=UU",
        "the git oracle itself"
    );
    assert_eq!(status_pairs(&rpc, &repo, "{}").await, want);
}

/// `diff_file` reuses a repository's index between calls (reading it is most of a
/// call's cost), so it must notice when the index changes: an ignored file reads as
/// ignored until it is added, and as tracked straight after.
#[tokio::test]
async fn diff_file_sees_the_index_change_between_calls() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_diff_index_change");
    std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    std::fs::write(repo.join("noise.log"), "x\n").unwrap();
    let file = repo.join("noise.log");
    let ignored = |rpc: &Rpc| {
        let (rpc, repo, file) = (rpc.clone(), repo.clone(), file.clone());
        async move {
            exec_lua(
                &rpc,
                &format!(
                    r#"_G.__ig = nil
                       btv.git.diff_file({repo:?}, {file:?}, {{ text = "x\n" }}):next(
                         function(r) _G.__ig = tostring(r.ignored) .. " " .. r.added end,
                         function(e) _G.__ig = "err:" .. tostring(e.code) end)"#,
                ),
            )
            .await;
            settle(&rpc, &["_G.__ig"]).await;
            exec_lua(&rpc, "return _G.__ig")
                .await
                .as_str()
                .unwrap()
                .to_string()
        }
    };
    assert_eq!(ignored(&rpc).await, "true 1");
    git(&repo, &["add", "-f", "noise.log"]);
    assert_eq!(ignored(&rpc).await, "false 1");
    git(&repo, &["commit", "-q", "-m", "noise"]);
    assert_eq!(ignored(&rpc).await, "false 0");
    // Untracked again (the deletion staged); HEAD still holds the same text.
    git(&repo, &["rm", "-q", "--cached", "noise.log"]);
    assert_eq!(ignored(&rpc).await, "true 0");
}

/// A buffer's text is not put through the file's external filter driver (it would
/// run on every edit), and the user is told once that such files compare unfiltered.
#[tokio::test]
async fn diff_file_text_skips_the_filter_driver_and_says_so_once() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (repo, marker) = make_filter_repo("git_diff_text_filter");
    let (rpc, _incoming) = start().await;
    let file = repo.join("file.txt");
    exec_lua(
        &rpc,
        &format!(
            r#"_G.__d = nil
               _G.__notes = {{}}
               local orig = btv.notify
               btv.notify = function(m, ...)
                 table.insert(_G.__notes, m)
                 return orig(m, ...)
               end
               local opts = {{ text = "a\nB\nc\n" }}
               btv.git.diff_file({repo:?}, {file:?}, opts):next(function()
                 return btv.git.diff_file({repo:?}, {file:?}, opts)
               end):next(
                 function(r) _G.__d = r.changed .. " " .. tostring(r.notice) end,
                 function(e) _G.__d = "err:" .. tostring(e.code) end)"#,
        ),
    )
    .await;
    settle(&rpc, &["_G.__d"]).await;
    let d = exec_lua(&rpc, "return _G.__d").await;
    let d = d.as_str().unwrap();
    assert!(!marker.exists(), "the filter driver ran on a buffer's text");
    assert!(d.starts_with("1 ") && d.contains("evil"), "{d}");
    assert_eq!(
        exec_lua(&rpc, "return #_G.__notes").await.as_i64(),
        Some(1),
        "told once across two diffs"
    );
}

/// `opts.mtime` puts each untracked entry's modification time and type on the entry,
/// so a picker over thousands of new files does not stat each one in its own op. Only
/// `??` entries carry them, and only when asked.
#[tokio::test]
async fn status_mtime_dates_and_types_untracked_entries() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_status_mtime");
    std::fs::write(repo.join("file.txt"), "changed\n").unwrap(); // ` M`
    std::fs::write(repo.join("new.txt"), "n\n").unwrap();
    std::fs::create_dir_all(repo.join("newdir")).unwrap();
    std::fs::write(repo.join("newdir/inner.txt"), "i\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("does-not-exist", repo.join("link")).unwrap();
    // A known, distinct mtime on new.txt, to tell a real stat from any clock value.
    let when = std::time::UNIX_EPOCH + Duration::from_millis(1_500_000_000_250);
    std::fs::File::options()
        .write(true)
        .open(repo.join("new.txt"))
        .unwrap()
        .set_modified(when)
        .unwrap();

    let run = |opts: &str| {
        format!(
            "_G.st, _G.sterr = nil, nil\n\
             btv.git.status({repo:?}, {opts})\n\
               :next(function(r) _G.st = r end, function(e) _G.sterr = e end)",
        )
    };
    let collect = "return (function()\n\
           if not _G.st then return tostring(_G.sterr and _G.sterr.message) end\n\
           local out = {}\n\
           for _, e in ipairs(_G.st.entries) do\n\
             out[#out + 1] = e.path .. '=' .. e.index .. e.worktree .. ':'\n\
               .. tostring(e.type) .. ':' .. (e.mtime and string.format('%.3f', e.mtime) or 'nil')\n\
           end\n\
           table.sort(out)\n\
           return table.concat(out, ',')\n\
         end)()";

    // Not asked: no entry carries either field.
    exec_lua(&rpc, &run("{ untracked = 'all' }")).await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;
    let plain = exec_lua(&rpc, collect).await;
    let plain = plain.as_str().unwrap_or_default();
    assert!(
        plain.contains("new.txt=??:nil:nil") && plain.contains("file.txt= M:nil:nil"),
        "{plain}"
    );

    // Asked, every file listed: each `??` has its own type and time.
    exec_lua(&rpc, &run("{ untracked = 'all', mtime = true }")).await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;
    let all = exec_lua(&rpc, collect).await;
    let all = all.as_str().unwrap_or_default().to_string();
    assert!(all.contains("new.txt=??:file:1500000000.250"), "{all}");
    assert!(all.contains("newdir/inner.txt=??:file:"), "{all}");
    assert!(all.contains("file.txt= M:nil:nil"), "{all}");
    #[cfg(unix)]
    assert!(
        all.contains("link=??:link:"),
        "a dangling link is the link: {all}"
    );

    // Collapsed: the untracked directory is one entry, typed as a directory.
    exec_lua(&rpc, &run("{ mtime = true }")).await;
    settle(&rpc, &["_G.st", "_G.sterr"]).await;
    let collapsed = exec_lua(&rpc, collect).await;
    let collapsed = collapsed.as_str().unwrap_or_default().to_string();
    assert!(collapsed.contains("newdir=??:directory:"), "{collapsed}");
}

/// `diff_file(..., { buf = n })` diffs the buffer's content as a write would save it,
/// built by the server from the buffer itself: unsaved edits, its line endings, and
/// its file encoding. A caller no longer copies the whole buffer into Lua to send it.
#[tokio::test]
async fn diff_file_buf_diffs_the_buffers_unsaved_content() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_diff_buf");
    let file = repo.join("file.txt");
    bemtvi_test_harness::command(&rpc, &format!("edit {}", file.display())).await;
    feed(&rpc, "jcwB<Esc>Gox<Esc>");
    let buf_diff = |opts: &'static str| {
        let rpc = &rpc;
        let repo = repo.clone();
        let file = file.clone();
        async move {
            exec_lua(
                rpc,
                &format!(
                    r#"_G.__b = nil
                       btv.git.diff_file({repo:?}, {file:?}, {opts}):next(
                         function(r) _G.__b = r.added .. "/" .. r.changed .. "/" .. r.removed end,
                         function(e) _G.__b = "err:" .. tostring(e.code) .. ":" .. tostring(e.message) end)"#,
                ),
            )
            .await;
            settle(rpc, &["_G.__b"]).await;
            exec_lua(rpc, "return _G.__b")
                .await
                .as_str()
                .unwrap()
                .to_string()
        }
    };
    // The file on disk still matches HEAD; the buffer has one changed and one added line.
    assert_eq!(buf_diff("{ buf = 0 }").await, "1/1/0");
    assert_eq!(
        buf_diff("{}").await,
        "0/0/0",
        "without buf the disk is diffed"
    );

    // A dos buffer of an LF-committed file reads as all changed, exactly as its write would.
    bemtvi_test_harness::command(&rpc, "setlocal fileformat=dos").await;
    exec_lua(&rpc, "return 1").await;
    assert_eq!(buf_diff("{ buf = 0 }").await, "0/4/0");

    let bad = buf_diff("{ buf = 9999 }").await;
    assert!(
        bad.starts_with("err:EINVAL"),
        "an unknown buffer rejects: {bad}"
    );
    let r = exec_lua(
        &rpc,
        r#"local ok, e = pcall(btv.git.diff_file, ".", "x", { buf = 0, text = "y" })
           return tostring(ok) .. ":" .. tostring(e)"#,
    )
    .await;
    let r = r.as_str().unwrap();
    assert!(
        r.starts_with("false:") && r.contains("opts.buf or text"),
        "got {r}"
    );
}

/// A latin1 file's buffer is diffed through its own encoding: an edit to one line is one
/// changed line, where comparing its UTF-8 text would also count every other accented
/// line.
#[tokio::test]
async fn diff_file_buf_compares_a_latin1_buffer_in_its_encoding() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_diff_buf_latin1");
    let file = repo.join("l1.txt");
    std::fs::write(&file, b"caf\xe9\nna\xefve\n").unwrap();
    git(&repo, &["add", "l1.txt"]);
    git(&repo, &["commit", "-q", "-m", "latin1"]);
    bemtvi_test_harness::command(&rpc, &format!("edit ++enc=latin1 {}", file.display())).await;
    // Edit the first line only: in latin1 bytes the accented second line is untouched,
    // where comparing its UTF-8 text would count it as changed too.
    feed(&rpc, "ggA!<Esc>");
    exec_lua(&rpc, "return 1").await;
    let file_s = file.to_string_lossy().into_owned();
    exec_lua(
        &rpc,
        &format!(
            r#"_G.__l = nil
               btv.git.diff_file({repo:?}, {file_s:?}, {{ buf = 0 }}):next(
                 function(r) _G.__l = r.added .. "/" .. r.changed .. "/" .. r.removed end,
                 function(e) _G.__l = "err:" .. tostring(e.code) end)"#,
        ),
    )
    .await;
    settle(&rpc, &["_G.__l"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.__l").await.as_str(),
        Some("0/1/0"),
        "only the edited line differs, compared in the file's own encoding"
    );
}

/// Run `git` in `cwd` as `git()` does, but with a fixed author date too, so commits made
/// a second apart still get distinct, known times. Returns HEAD's sha.
fn commit_at(repo: &Path, msg: &str, date: &str) -> String {
    let status = Command::new("git")
        .args(["commit", "-q", "-m", msg])
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Ana Autora")
        .env("GIT_AUTHOR_EMAIL", "ana@bemtvi")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_NAME", "bemtvi test")
        .env("GIT_COMMITTER_EMAIL", "test@bemtvi")
        .env("GIT_COMMITTER_DATE", date)
        .status()
        .expect("spawn git");
    assert!(status.success(), "git commit failed in {repo:?}");
    git_out(repo, &["rev-parse", "HEAD"])
}

/// A history to blame: three commits touching different lines of `old.txt`, then a
/// rename to `new.txt` with one more edit. Returns the repo.
fn make_blame_repo(tag: &str) -> PathBuf {
    let repo = temp_dir(tag).join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("old.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
    git(&repo, &["add", "-A"]);
    commit_at(&repo, "first", "2026-01-01T10:00:00Z");
    std::fs::write(repo.join("old.txt"), "one\nTWO\nthree\nfour\nfive\n").unwrap();
    git(&repo, &["add", "-A"]);
    commit_at(&repo, "second\n\nwith a body", "2026-01-02T10:00:00Z");
    std::fs::write(repo.join("old.txt"), "one\nTWO\nthree\nFOUR\nfive\nsix\n").unwrap();
    git(&repo, &["add", "-A"]);
    commit_at(&repo, "third", "2026-01-03T10:00:00Z");
    git(&repo, &["mv", "old.txt", "new.txt"]);
    git(&repo, &["add", "-A"]);
    commit_at(&repo, "rename", "2026-01-04T10:00:00Z");
    std::fs::write(repo.join("new.txt"), "ONE\nTWO\nthree\nFOUR\nfive\nsix\n").unwrap();
    git(&repo, &["add", "-A"]);
    commit_at(&repo, "fifth", "2026-01-05T10:00:00Z");
    repo
}

/// Each line's full sha, as `git blame --line-porcelain` names it: the oracle
/// `btv.git.blame` must match line for line. (The plain format shortens a boundary
/// commit's sha by one character to fit its `^`.)
fn git_blame_shas(repo: &Path, file: &str, rev: &str) -> Vec<String> {
    git_out(repo, &["blame", "--line-porcelain", rev, "--", file])
        .lines()
        .filter_map(|l| {
            let sha = l.split(' ').next()?;
            (sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) && l.contains(' '))
                .then(|| sha.to_string())
        })
        .collect()
}

/// `btv.git.blame` names, for every line, the commit `git blame` names, across a rename;
/// the runs cover every line once, in order; and each commit's metadata rides along.
#[tokio::test]
async fn blame_matches_git_oracle_across_a_rename() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_blame_repo("git_blame_oracle");
    let file = repo.join("new.txt");
    exec_lua(
        &rpc,
        &format!(
            "_G.b = nil\n\
             btv.git.blame({file:?}):next(function(r) _G.b = r end, function(e) _G.berr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.b", "_G.berr"]).await;
    let got = exec_lua(
        &rpc,
        "if _G.berr then return 'ERR ' .. _G.berr.message end\n\
         local out, next_line = {}, 1\n\
         for _, e in ipairs(_G.b.entries) do\n\
           assert(e.start == next_line, 'runs leave a gap at ' .. next_line)\n\
           for i = 1, e.count do out[#out + 1] = e.sha end\n\
           next_line = e.start + e.count\n\
         end\n\
         return table.concat(out, ' ')",
    )
    .await;
    let want = git_blame_shas(&repo, "new.txt", "HEAD").join(" ");
    assert_eq!(got.as_str(), Some(want.as_str()));
    assert_eq!(
        exec_lua(&rpc, "return _G.b.text").await.as_str(),
        Some("ONE\nTWO\nthree\nFOUR\nfive\nsix\n")
    );
    // The lines written before the rename name the old path in their commit.
    assert_eq!(
        exec_lua(
            &rpc,
            "for _, e in ipairs(_G.b.entries) do if e.start == 2 then return e.file end end",
        )
        .await
        .as_str(),
        Some("old.txt")
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.b.entries[1].file").await.as_str(),
        Some("new.txt")
    );
    // Metadata for the commit of line 2 ("second"), keyed by sha.
    let meta = exec_lua(
        &rpc,
        "local sha\n\
         for _, e in ipairs(_G.b.entries) do if e.start == 2 then sha = e.sha end end\n\
         local c = _G.b.commits[sha]\n\
         return table.concat({ c.author, c.email, c.summary, tostring(c.time), #c.parents }, '|')",
    )
    .await;
    assert_eq!(
        meta.as_str(),
        Some("Ana Autora|ana@bemtvi|second|1767348000|1")
    );
}

/// `opts.rev` blames the file as it was at that revision, and its text is that version.
#[tokio::test]
async fn blame_at_an_older_revision() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_blame_repo("git_blame_rev");
    let file = repo.join("new.txt");
    exec_lua(
        &rpc,
        &format!(
            "_G.b = nil\n\
             btv.git.blame({file:?}, {{ rev = 'HEAD~1' }}):next(function(r) _G.b = r end, function(e) _G.berr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.b", "_G.berr"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.b and _G.b.text").await.as_str(),
        Some("one\nTWO\nthree\nFOUR\nfive\nsix\n")
    );
    let got = exec_lua(
        &rpc,
        "local out = {}\n\
         for _, e in ipairs(_G.b.entries) do for i = 1, e.count do out[#out + 1] = e.sha end end\n\
         return table.concat(out, ' ')",
    )
    .await;
    let want = git_blame_shas(&repo, "new.txt", "HEAD~1").join(" ");
    assert_eq!(got.as_str(), Some(want.as_str()));
}

/// A file with no version at the revision, and a revision that doesn't resolve, both
/// reject `ENOENT` naming what's missing.
#[tokio::test]
async fn blame_rejects_a_missing_file_or_revision() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_blame_repo("git_blame_missing");
    let untracked = repo.join("untracked.txt");
    std::fs::write(&untracked, "x\n").unwrap();
    let file = repo.join("new.txt");
    exec_lua(
        &rpc,
        &format!(
            "_G.e1, _G.e2 = nil, nil\n\
             btv.git.blame({untracked:?}):next(nil, function(e) _G.e1 = e end)\n\
             btv.git.blame({file:?}, {{ rev = 'no-such-branch' }}):next(nil, function(e) _G.e2 = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.e1 and _G.e2"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.e1.code .. ' ' .. tostring(_G.e1.message:find('untracked.txt', 1, true) ~= nil)")
            .await
            .as_str(),
        Some("ENOENT true")
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.e2.code .. ' ' .. tostring(_G.e2.message:find('no-such-branch', 1, true) ~= nil)")
            .await
            .as_str(),
        Some("ENOENT true")
    );
}

/// `btv.git.commit` reads a commit's metadata: the parent chain, the summary and whole
/// message, and the author time `git log` reports.
#[tokio::test]
async fn commit_reads_metadata() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_blame_repo("git_commit_meta");
    let first = git_out(&repo, &["rev-parse", "HEAD~4"]);
    let second = git_out(&repo, &["rev-parse", "HEAD~3"]);
    let time = git_out(&repo, &["log", "-1", "--format=%at", "HEAD~3"]);
    exec_lua(
        &rpc,
        &format!(
            "_G.c1, _G.c2, _G.cerr = nil, nil, nil\n\
             btv.git.commit({repo:?}, 'HEAD~3'):next(function(r) _G.c2 = r end, function(e) _G.cerr = e end)\n\
             btv.git.commit({repo:?}, {first:?}):next(function(r) _G.c1 = r end, function(e) _G.cerr = e end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.c1 and _G.c2", "_G.cerr"]).await;
    assert_eq!(
        exec_lua(
            &rpc,
            "local c = _G.c2\n\
             return table.concat({ c.sha, c.parents[1], #c.parents, c.summary, c.message, c.time, c.author }, '|')",
        )
        .await
        .as_str(),
        Some(format!("{second}|{first}|1|second|second\n\nwith a body\n|{time}|Ana Autora").as_str())
    );
    assert_eq!(
        exec_lua(&rpc, "return #_G.c1.parents").await.as_u64(),
        Some(0)
    );
    exec_lua(
        &rpc,
        &format!("btv.git.commit({repo:?}, 'nope'):next(nil, function(e) _G.cerr2 = e end)"),
    )
    .await;
    settle(&rpc, &["_G.cerr2"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.cerr2.code").await.as_str(),
        Some("ENOENT")
    );
}

/// `btv.git.show` reads the index too: `":2"` / `":3"` / `":1"` are a conflicted file's
/// ours / theirs / base stages, and `""` a clean file's staged version (stage 0).
#[tokio::test]
async fn show_reads_index_stages_of_a_conflict() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_show_stages");
    git(&repo, &["checkout", "-q", "-b", "theirs"]);
    commit_file(&repo, "file.txt", "a\nTHEIRS\nc\n", "theirs");
    git(&repo, &["checkout", "-q", "main"]);
    commit_file(&repo, "file.txt", "a\nOURS\nc\n", "ours");
    // The merge stops on the conflict; that's the state under test.
    let _ = Command::new("git")
        .args(["merge", "-q", "theirs"])
        .current_dir(&repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_COMMITTER_NAME", "bemtvi test")
        .env("GIT_COMMITTER_EMAIL", "test@bemtvi")
        .output()
        .expect("spawn git");
    std::fs::write(repo.join("clean.txt"), "staged\n").unwrap();
    git(&repo, &["add", "clean.txt"]);
    std::fs::write(repo.join("clean.txt"), "worktree\n").unwrap();
    let file = repo.join("file.txt");
    let clean = repo.join("clean.txt");
    exec_lua(
        &rpc,
        &format!(
            "_G.st = {{}}\n\
             for _, rev in ipairs({{ ':1', ':2', ':3' }}) do\n\
               btv.git.show({file:?}, rev):next(function(r) _G.st[rev] = r end, function(e) _G.st[rev] = 'ERR ' .. e.message end)\n\
             end\n\
             btv.git.show({clean:?}, ''):next(function(r) _G.st.zero = r end, function(e) _G.st.zero = 'ERR ' .. e.message end)",
        ),
    )
    .await;
    settle(
        &rpc,
        &["_G.st[':1'] and _G.st[':2'] and _G.st[':3'] and _G.st.zero"],
    )
    .await;
    let got = exec_lua(
        &rpc,
        "return table.concat({ _G.st[':1'], _G.st[':2'], _G.st[':3'], _G.st.zero }, '|')",
    )
    .await;
    assert_eq!(
        got.as_str(),
        Some("a\nb\nc\n|a\nOURS\nc\n|a\nTHEIRS\nc\n|staged\n")
    );
}

/// `show(file, rev, { merge_base = true })` reads the file where the current branch
/// forked from `rev`, not `rev`'s own later version.
#[tokio::test]
async fn show_reads_the_merge_base() {
    if !have_git() {
        eprintln!("skip: git not on PATH");
        return;
    }
    let (rpc, _incoming) = start().await;
    let repo = make_repo("git_show_merge_base");
    git(&repo, &["checkout", "-q", "-b", "feature"]);
    commit_file(&repo, "other.txt", "feature work\n", "feature");
    git(&repo, &["checkout", "-q", "main"]);
    commit_file(&repo, "file.txt", "a\nLANDED LATER\nc\n", "main moves on");
    git(&repo, &["checkout", "-q", "feature"]);
    let file = repo.join("file.txt");
    exec_lua(
        &rpc,
        &format!(
            "_G.mb, _G.tip = nil, nil\n\
             btv.git.show({file:?}, 'main', {{ merge_base = true }}):next(function(r) _G.mb = r end, function(e) _G.mb = 'ERR ' .. e.message end)\n\
             btv.git.show({file:?}, 'main'):next(function(r) _G.tip = r end, function(e) _G.tip = 'ERR ' .. e.message end)",
        ),
    )
    .await;
    settle(&rpc, &["_G.mb and _G.tip"]).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.mb .. '|' .. _G.tip")
            .await
            .as_str(),
        Some("a\nb\nc\n|a\nLANDED LATER\nc\n")
    );
}
