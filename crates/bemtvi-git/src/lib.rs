//! In-process **git** for bemtvi, via [`gix`] — the native executor behind the async
//! `btv.git.*` Lua API. Replaces every shell-out to the `git` binary (there is no
//! `git` process anywhere once this is wired): the plugin manager's clone/checkout/
//! pull/submodule, and the read verbs the bundled statusline / diff plugins used.
//!
//! Shape mirrors the fs seam ([`bemtvi_lua::run_fs_job`]): one typed [`GitJob`] in,
//! one `Result<`[`GitValue`]`, `[`GitError`]`>` out, pure and synchronous — safe to
//! run on the event-loop actor's blocking pool (native) or daemon-side (a daemon /
//! wasm session; git runs where the files are). The typed job/value/error live in the
//! wasm-safe `bemtvi-lua` crate so the Lua bridge and the daemon wire codec share them;
//! this crate is the native-only engine that turns a job into gix calls. It never
//! runs in a serverless-web session — that rejects loud upstream (no in-browser git).
//!
//! The read verbs are `discover`/`head`/`show`/`diff_file`/`status`/`blame`/`commit`; the mutation /
//! network verbs are `clone`/`checkout`/`fetch`/`pull`/`submodule_update` — the
//! plugin-manager backing. gix has no one-call `clone --filter` (partial clone — shallow
//! `depth` substitutes), `submodule update`, or `reset --hard`, so those are hand-rolled
//! here over gix's fetch / worktree-state / reference primitives; see each `fn`.
//!
//! `checkout` has two modes and both matter: DETACHING pins an exact commit, ATTACHING
//! puts HEAD back on a branch so `pull` (which fast-forwards the current *branch*) can run
//! again. `fetch` is `pull`'s half that touches no working state, and its `unshallow` drops
//! a shallow clone's boundary — the two together are what let a lockfile check out an
//! arbitrary recorded revision in place and later move off it.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use bemtvi_lua::{
    GitBlameEntry, GitCommitInfo, GitError, GitHunk, GitJob, GitStatusEntry, GitValue,
};

/// Run one [`GitJob`] against the on-disk repository discovered from its path.
/// Pure and synchronous; every error is shaped into a `{ code, message }`
/// [`GitError`] — never a panic, never a silent empty value.
pub fn run_git_job(job: &GitJob) -> Result<GitValue, GitError> {
    match job {
        GitJob::Discover { path } => discover(path),
        GitJob::Head { path } => head(path),
        GitJob::Show {
            file,
            rev,
            merge_base,
        } => show(file, rev, *merge_base),
        GitJob::DiffFile {
            path,
            file,
            rev,
            merge_base,
            text,
        } => diff_file(path, file, rev.as_deref(), *merge_base, text.as_deref()),
        GitJob::Status {
            path,
            ignored,
            untracked_all,
            rev,
            merge_base,
            mtime,
        } => status(
            path,
            *ignored,
            *untracked_all,
            rev.as_deref(),
            *merge_base,
            *mtime,
        ),
        GitJob::Blame { file, rev } => blame(file, rev.as_deref().unwrap_or("HEAD")),
        GitJob::Commit { path, rev } => commit(path, rev),
        GitJob::Clone {
            url,
            dir,
            depth,
            branch,
        } => clone(url, dir, *depth, branch.as_deref()),
        GitJob::Checkout { dir, rev, detach } => checkout(dir, rev, *detach),
        GitJob::Fetch { dir, unshallow } => fetch(dir, *unshallow),
        GitJob::Pull { dir } => pull(dir),
        GitJob::SubmoduleUpdate {
            dir,
            init,
            recursive,
        } => submodule_update(dir, *init, *recursive),
    }
}

// ----- error shaping ---------------------------------------------------------

/// Build a [`GitError`] with a stable `code` hint and a human `message`.
fn err(code: &str, message: impl Into<String>) -> GitError {
    GitError {
        code: code.into(),
        message: message.into(),
    }
}

/// Map a gix error into a `{ code, message }` under a generic `EGIT` code (callers
/// that need a finer code — `ENOREPO`, `ENOENT` — build it directly).
fn egit(context: &str, e: impl std::fmt::Display) -> GitError {
    err("EGIT", format!("{context}: {e}"))
}

// ----- repo discovery --------------------------------------------------------

/// Open the repository that contains `path` (a file or directory inside a worktree),
/// rejecting with `ENOREPO` when there is none — the discovery `git -C <dir> rev-parse`
/// did before. `gix::discover` walks up from an existing *directory*, so we discover from
/// `path` only when it is a directory; for a file — or a path that doesn't exist yet (a
/// buffer `:edit`ed for a file not on disk, still inside the repo) — we discover from its
/// parent. This keeps `btv.git.show`/`diff_file` reporting `ENOENT` ("no HEAD version") for
/// an uncommitted new file rather than `ENOREPO`.
fn open(path: &str) -> Result<gix::Repository, GitError> {
    let p = Path::new(path);
    // A bare relative name (`file.txt`) has the empty path as its parent: that is the
    // current directory, not "no parent".
    fn parent_of(q: &Path) -> Option<&Path> {
        match q.parent() {
            Some(par) if par.as_os_str().is_empty() => Some(Path::new(".")),
            par => par,
        }
    }
    let mut from = if p.is_dir() {
        p
    } else {
        parent_of(p).unwrap_or(p)
    };
    // A new file in a directory that does not exist yet either (`:e new/dir/f.txt`) is
    // still inside the repository: discover from its nearest existing ancestor. Only a
    // named component is stepped over, as `canonicalize_existing_prefix` does: going up
    // from a `..` would land somewhere the path does not mean.
    while !from.is_dir() && from.file_name().is_some() {
        match parent_of(from) {
            Some(par) => from = par,
            None => break,
        }
    }
    let repo = gix::discover(from)
        .map_err(|e| err("ENOREPO", format!("not a git repository ({path}): {e}")))?;
    with_identity(repo)
}

/// `repo`, able to move its HEAD with no identity configured. Moving HEAD (a checkout,
/// a pull, a submodule's pinned commit) writes a reflog entry signed with the committer
/// identity, and gix refuses one when none is configured, so with no `user.name` /
/// `user.email` anywhere it failed. Plain git makes one up for the reflog; so does this,
/// in memory and only when nothing is configured. Every repository handle a verb moves
/// HEAD on goes through here: [`open`]'s, and a submodule's, which is opened or cloned on
/// its own rather than discovered.
fn with_identity(mut repo: gix::Repository) -> Result<gix::Repository, GitError> {
    repo.committer_or_set_generic_fallback()
        .map_err(|e| egit("committer identity", e))?;
    Ok(repo)
}

/// Open the repository whose worktree root is `dir` itself, for the mutation verbs.
/// They reset and overwrite a worktree without looking for local changes (they serve
/// the plugin manager's own clones), so walking up from `dir` as [`open`] does would
/// aim them at whatever repository encloses it: a plugin directory whose `.git` is gone
/// (a clone that died half way, a hand-deleted checkout) would turn `checkout(dir,
/// "main")` into a hard reset of, say, a dotfiles repository at `$HOME`. A `dir` that is
/// not a root rejects `ENOREPO`.
fn open_root(dir: &str) -> Result<gix::Repository, GitError> {
    let repo = open(dir)?;
    let same = |root: &Path| match (std::fs::canonicalize(root), std::fs::canonicalize(dir)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if repo.workdir().is_some_and(same) {
        return Ok(repo);
    }
    Err(err(
        "ENOREPO",
        format!(
            "{dir} is not the root of a git repository{}",
            repo.workdir()
                .map(|w| format!(" (it is inside {})", w.display()))
                .unwrap_or_default()
        ),
    ))
}

/// The worktree root (toplevel) of `repo`, or `EGIT` for a bare repo (no worktree).
fn workdir(repo: &gix::Repository) -> Result<PathBuf, GitError> {
    repo.workdir()
        .map(Path::to_path_buf)
        .ok_or_else(|| err("EGIT", "bare repository has no worktree"))
}

/// Detach `repo`'s HEAD onto `id`: replace the symbolic `HEAD` with a direct object
/// target (`deref: false`), the state `git checkout --detach <sha>` leaves behind.
fn detach_head(repo: &gix::Repository, id: gix::ObjectId) -> Result<(), GitError> {
    use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog};
    use gix::refs::Target;
    repo.edit_reference(RefEdit {
        change: Change::Update {
            log: LogChange {
                mode: RefLog::AndReference,
                force_create_reflog: false,
                message: format!("checkout: detach HEAD at {id}").into(),
            },
            expected: PreviousValue::Any,
            new: Target::Object(id),
        },
        name: "HEAD".try_into().expect("HEAD is a valid ref name"),
        deref: false,
    })
    .map_err(|e| egit("detach HEAD", e))?;
    Ok(())
}

/// Point `repo`'s HEAD *symbolically* at `branch_ref` — the state `git checkout <branch>`
/// leaves behind, and the inverse of [`detach_head`]. Attaching is what makes a detached
/// checkout movable again: `pull` fast-forwards the current *branch*, so it rejects
/// outright while HEAD names a bare commit.
fn attach_head(repo: &gix::Repository, branch_ref: &gix::refs::FullName) -> Result<(), GitError> {
    use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog};
    use gix::refs::Target;
    repo.edit_reference(RefEdit {
        change: Change::Update {
            log: LogChange {
                mode: RefLog::AndReference,
                force_create_reflog: false,
                message: format!("checkout: moving to {}", branch_ref.as_bstr()).into(),
            },
            expected: PreviousValue::Any,
            new: Target::Symbolic(branch_ref.clone()),
        },
        name: "HEAD".try_into().expect("HEAD is a valid ref name"),
        deref: false,
    })
    .map_err(|e| egit("attach HEAD", e))?;
    Ok(())
}

/// Reset `repo`'s worktree to `commit_id` and leave HEAD detached onto it — the state
/// `git checkout --detach <sha>` produces. Shared by [`checkout`]'s detach mode and
/// [`update_submodules_of`], which already holds the opened submodule repository and
/// must not re-discover it from its path just to check it out.
fn checkout_commit(repo: &gix::Repository, commit_id: gix::ObjectId) -> Result<(), GitError> {
    let commit = repo
        .find_object(commit_id)
        .map_err(|e| egit("read object", e))?
        .peel_to_kind(gix::object::Kind::Commit)
        .map_err(|e| err("EGIT", format!("'{commit_id}' is not a commit: {e}")))?;
    // Detach at the *peeled* commit: gix's `rev_parse_single` returns an annotated
    // tag's object id verbatim (like `git rev-parse v1.0`), while `git checkout
    // --detach v1.0` writes the peeled commit into HEAD — the id `head().sha` must
    // name, since a consumer feeding it to a commit-only op (merge-base, log) needs
    // an actual commit.
    let commit_id = commit.id;
    let tree_id = commit
        .peel_to_tree()
        .map_err(|e| egit("peel to tree", e))?
        .id;
    reset_worktree_to_tree(repo, tree_id)?;
    detach_head(repo, commit_id)?;
    Ok(())
}

/// Record that the local branch `short` tracks `remote`, by writing the `branch.<short>.
/// remote` / `.merge` pair `git checkout <branch>` writes when it creates a branch from a
/// remote-tracking ref. This is not cosmetic: [`pull`] resolves the upstream tip through
/// exactly that config (gix's `branch_remote_tracking_ref_name` reads `branch.<n>.merge`),
/// so a branch materialized without it attaches fine and then rejects every pull with "no
/// upstream to pull from" — leaving a commit-pinned checkout as stuck as it was before
/// attaching existed.
///
/// The local sections are written straight back to the repository's own `config` file, the
/// way gix's clone does it for the branch it checks out.
fn set_branch_tracking(
    repo: &mut gix::Repository,
    short: &str,
    full: &gix::refs::FullName,
    remote: &str,
) -> Result<(), GitError> {
    let path = repo.common_dir().join("config");
    let mut snapshot = repo.config_snapshot_mut();
    {
        let mut section = snapshot
            .new_section("branch", Some(gix::bstr::BString::from(short)))
            .map_err(|e| egit("branch config section", e))?;
        section
            .push("remote", Some(gix::bstr::BStr::new(remote)))
            .map_err(|e| egit("write branch.remote", e))?;
        section
            .push("merge", Some(full.as_bstr()))
            .map_err(|e| egit("write branch.merge", e))?;
    }
    let mut out: Vec<u8> = Vec::new();
    snapshot
        .write_to_filter(&mut out, |s| s.meta().source == gix::config::Source::Local)
        .map_err(|e| egit("serialize config", e))?;
    std::fs::write(&path, out).map_err(|e| egit("write config", e))?;
    snapshot.commit().map_err(|e| egit("apply config", e))?;
    Ok(())
}

/// Resolve `name` to a LOCAL branch ref, creating it from its remote-tracking counterpart
/// when only that exists. A fresh clone materializes just the default branch locally —
/// every other branch arrives as `refs/remotes/<remote>/<name>` — so without this,
/// attaching to any non-default branch would fail on a normally-cloned repo, exactly where
/// `git checkout <branch>` succeeds by creating the tracking branch on demand. A branch
/// created here is also set up to TRACK the remote it came from ([`set_branch_tracking`]),
/// without which the pull that attaching exists to enable would still reject.
fn resolve_local_branch(
    repo: &mut gix::Repository,
    name: &str,
) -> Result<(gix::refs::FullName, gix::ObjectId), GitError> {
    let local: gix::refs::FullName = format!("refs/heads/{name}")
        .try_into()
        .map_err(|e| err("EGIT", format!("invalid branch name '{name}': {e}")))?;
    if let Ok(mut r) = repo.find_reference(local.as_ref()) {
        let id = r
            .peel_to_id()
            .map_err(|e| egit("resolve branch", e))?
            .detach();
        return Ok((local, id));
    }
    // No local branch: look for exactly one remote-tracking ref with this name and branch
    // from it. Ambiguity across remotes is an error rather than a guess.
    let mut found: Option<(gix::ObjectId, String)> = None;
    let platform = repo.references().map_err(|e| egit("iterate refs", e))?;
    let iter = platform
        .prefixed("refs/remotes/")
        .map_err(|e| egit("iterate remote refs", e))?;
    for r in iter {
        let mut r = r.map_err(|e| egit("read ref", e))?;
        let full = r.name().as_bstr().to_string();
        // `refs/remotes/<remote>/<name>` — match on the trailing component(s).
        let Some(remote) = full.strip_prefix("refs/remotes/").and_then(|rest| {
            rest.split_once('/')
                .filter(|(_remote, br)| *br == name)
                .map(|(remote, _br)| remote.to_string())
        }) else {
            continue;
        };
        let id = r
            .peel_to_id()
            .map_err(|e| egit("resolve remote branch", e))?
            .detach();
        if found.as_ref().is_some_and(|(prev, _)| *prev != id) {
            return Err(err(
                "EGIT",
                format!("branch '{name}' is ambiguous across remotes"),
            ));
        }
        found = Some((id, remote));
    }
    let (id, remote) = found.ok_or_else(|| {
        err(
            "ENOENT",
            format!("no such branch '{name}' (no local ref and no remote-tracking ref)"),
        )
    })?;
    drop(platform);
    repo.reference(
        local.as_ref(),
        id,
        gix::refs::transaction::PreviousValue::MustNotExist,
        format!("branch: created from remote-tracking ref at {id}"),
    )
    .map_err(|e| egit("create local branch", e))?;
    set_branch_tracking(repo, name, &local, &remote)?;
    Ok((local, id))
}

/// Hand-rolled `reset --hard`: make `repo`'s worktree and index match `tree_id`. gix has
/// no high-level reset, so: build a fresh index from the target tree, delete worktree
/// files the old index tracked but the new tree drops, then check every new entry out
/// over the worktree (overwriting). Adequate for the managed-plugin repos this serves —
/// they carry no local modifications, so there is nothing to preserve or conflict.
fn reset_worktree_to_tree(repo: &gix::Repository, tree_id: gix::ObjectId) -> Result<(), GitError> {
    use std::collections::BTreeSet;

    let workdir = workdir(repo)?;

    // Paths the current index tracks — so we can delete the ones the new tree removes
    // (a plain overwrite-checkout would leave them behind as stale files).
    let old_paths: BTreeSet<String> = {
        let idx = repo.index_or_empty().map_err(|e| egit("open index", e))?;
        idx.entries()
            .iter()
            .map(|e| e.path(&idx).to_string())
            .collect()
    };

    // The index the target tree implies (in-memory, pathed at the repo's index file).
    let mut new_index = repo
        .index_from_tree(&tree_id)
        .map_err(|e| egit("index from tree", e))?;
    let new_paths: BTreeSet<String> = new_index
        .entries()
        .iter()
        .map(|e| e.path(&new_index).to_string())
        .collect();
    // The on-disk index is attacker-influenced (a malicious repo can carry a
    // crafted index): validate every path before deleting, so nothing outside the
    // worktree can be removed. The checks close both escape routes — a `..` /
    // absolute component, and a symlinked intermediate directory redirecting the
    // path out of the worktree (canonicalize follows the links, so the resolved
    // parent must still live under the resolved workdir). A path that fails is
    // dropped rather than deleting through it; the new tree is still checked out
    // below, leaving a stale file behind is strictly safer than removing the
    // wrong one.
    let canon_workdir = std::fs::canonicalize(&workdir).unwrap_or_else(|_| workdir.clone());
    for gone in old_paths.difference(&new_paths) {
        if !is_safe_worktree_path(gone) {
            continue;
        }
        let target = workdir.join(gone);
        // Best-effort: a file already absent (or a dir) is fine — the tree is the truth.
        if let Some(parent) = target.parent() {
            if !std::fs::canonicalize(parent)
                .map(|p| p.starts_with(&canon_workdir))
                .unwrap_or(false)
            {
                continue;
            }
        }
        let _ = std::fs::remove_file(target);
    }

    // Write every entry of the new index into the worktree, overwriting what's there.
    let mut opts = repo
        .checkout_options(gix::worktree::stack::state::attributes::Source::IdMapping)
        .map_err(|e| egit("checkout options", e))?;
    opts.overwrite_existing = true;
    opts.destination_is_initially_empty = false;
    let objects = repo
        .objects
        .clone()
        .into_arc()
        .map_err(|e| egit("object db", e))?;
    let interrupt = AtomicBool::new(false);
    gix_worktree_state::checkout(
        &mut new_index,
        &workdir,
        objects,
        &gix::progress::Discard,
        &gix::progress::Discard,
        &interrupt,
        opts,
    )
    .map_err(|e| egit("checkout worktree", e))?;

    // Persist the new index so `status`/`diff` see a clean tree afterwards, with
    // the file mode `core.sharedRepository` asks for. gix keeps its own copy of that
    // policy private, so read the key the way gix does (the last value in a plain
    // `[core]` section; a bare key means `true`, absent means umask) and leave the
    // parsing to gix. A value gix rejects is an error, not a silent umask.
    let snapshot = repo.config_snapshot();
    let shared_value = snapshot
        .plumbing()
        .sections_by_name("core")
        .and_then(|sections| {
            sections
                .filter(|s| s.header().subsection_name().is_none())
                .filter_map(|s| s.value_implicit("sharedRepository"))
                .last()
        });
    let shared = match shared_value {
        None => Default::default(), // umask
        Some(value) => gix::config::tree::Core::SHARED_REPOSITORY
            .try_into_shared_repository(value)
            .map_err(|e| egit("core.sharedRepository", e))?,
    };
    new_index
        .write(Default::default(), shared)
        .map_err(|e| egit("write index", e))?;
    Ok(())
}

// ----- verbs -----------------------------------------------------------------

fn discover(path: &str) -> Result<GitValue, GitError> {
    let repo = open(path)?;
    let root = workdir(&repo)?;
    let git_dir = repo.git_dir().to_path_buf();
    // `prefix` = the repo-root→(dir of `path`) relative path, matching `--show-prefix`
    // (empty at the repo root). `path`'s directory is what git's cwd-relative prefix
    // reports; if `path` is itself a directory we use it directly.
    let abs = canonicalize_existing_prefix(Path::new(path));
    let dir = if abs.is_dir() {
        abs.as_path()
    } else {
        abs.parent().unwrap_or(abs.as_path())
    };
    let canon_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let prefix = dir
        .strip_prefix(&canon_root)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    Ok(GitValue::Discover {
        root: root.to_string_lossy().into_owned(),
        git_dir: git_dir.to_string_lossy().into_owned(),
        prefix,
    })
}

fn head(path: &str) -> Result<GitValue, GitError> {
    let repo = open(path)?;
    let head = repo.head().map_err(|e| egit("read HEAD", e))?;
    // The short branch name (`main`), or None on a detached HEAD / unborn branch.
    let branch = head.referent_name().map(|full| full.shorten().to_string());
    let detached = branch.is_none();
    // The resolved commit oid. An unborn HEAD (no commits yet) has no id — report an
    // empty sha rather than reject, so a fresh repo still yields a branch name.
    let sha = head.id().map(|id| id.to_string()).unwrap_or_default();
    Ok(GitValue::Head {
        branch,
        detached,
        sha,
    })
}

fn show(file: &str, rev: &str, merge_base: bool) -> Result<GitValue, GitError> {
    let repo = open(file)?;
    let root = workdir(&repo)?;
    let rel = repo_relative(&root, file)?;
    // The merge base of `rev` and HEAD, as a sha rev-parse reads back; it rejects
    // ENOENT itself when there is none.
    let base;
    let rev = if merge_base {
        base = match base_commit(&repo, rev, true)? {
            Some(id) => id.to_string(),
            None => return Err(err("ENOENT", format!("no merge base of {rev} and HEAD"))),
        };
        base.as_str()
    } else {
        rev
    };
    let id = blob_at_rev(&repo, rev, &rel)?;
    let blob = repo.find_object(id).map_err(|e| egit("read blob", e))?;
    Ok(GitValue::Bytes(blob.detach().data))
}

/// The blob of `rel` at `rev`, for [`show`]. The revision is resolved on its own and
/// the path looked up in the tree it names, never joined into one `<rev>:<rel>` spec:
/// a revision with a `:` of its own (`:/message`, `HEAD^{/fix: it}`) would swallow the
/// path into its search text. The index forms are the exception, being specs of their
/// own: `""` is `:<rel>` (stage 0) and `":N"` is `:N:<rel>` (a conflict stage). A
/// revision that does not resolve, or has no file at `rel`, rejects `ENOENT`.
fn blob_at_rev(repo: &gix::Repository, rev: &str, rel: &str) -> Result<gix::ObjectId, GitError> {
    let no_version =
        |e: &dyn std::fmt::Display| err("ENOENT", format!("no {rev} version of {rel}: {e}"));
    let index_stage = rev.is_empty()
        || (rev.len() == 2 && rev.starts_with(':') && matches!(rev.as_bytes()[1], b'0'..=b'3'));
    if index_stage {
        let spec = format!("{rev}:{rel}");
        let id = repo
            .rev_parse_single(spec.as_str())
            .map_err(|e| no_version(&e))?;
        let obj = id.object().map_err(|e| egit("read object", e))?;
        if obj.kind != gix::object::Kind::Blob {
            return Err(err("ENOENT", format!("{rel} at {rev} is not a file")));
        }
        return Ok(obj.id);
    }
    let tree = repo
        .rev_parse_single(rev)
        .map_err(|e| err("ENOENT", format!("unknown revision {rev}: {e}")))?
        .object()
        .map_err(|e| egit("read object", e))?
        .peel_to_kind(gix::object::Kind::Tree)
        .map_err(|e| err("ENOENT", format!("{rev} does not name a tree: {e}")))?
        .into_tree();
    let entry = tree
        .lookup_entry_by_path(rel)
        .map_err(|e| egit("read tree", e))?
        .ok_or_else(|| no_version(&"not in that tree"))?;
    if !entry.mode().is_blob_or_symlink() {
        return Err(err("ENOENT", format!("{rel} at {rev} is not a file")));
    }
    Ok(entry.object_id())
}

/// `btv.git.blame` — who last changed each line of `file` as it is at `rev`. Follows
/// renames (gix's default rewrite detection), so lines older than a `git mv` name the
/// commit that wrote them, under their old path. A file with no version at `rev`
/// rejects `ENOENT`, as `show` does.
fn blame(file: &str, rev: &str) -> Result<GitValue, GitError> {
    use gix::bstr::ByteSlice;
    let repo = open(file)?;
    let root = workdir(&repo)?;
    let rel = repo_relative(&root, file)?;
    let commit = resolve_commit(&repo, rev)?;
    // The same "no such file at rev" answer `show` gives, before gix's own error (which
    // doesn't tell a missing path from a real failure).
    if blob_id_at(&repo, commit, &rel)?.is_none() {
        return Err(err("ENOENT", format!("no {rev} version of {rel}")));
    }
    let options = gix::repository::blame_file::Options {
        rewrites: Some(gix::diff::Rewrites::default()),
        ..Default::default()
    };
    let outcome = repo
        .blame_file(rel.as_bytes().as_bstr(), commit, options)
        .map_err(|e| egit(&format!("blame {rel} at {rev}"), e))?;
    let mut commits = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut previous: HashMap<(gix::ObjectId, String), Option<String>> = HashMap::new();
    let mut entries = Vec::with_capacity(outcome.entries.len());
    for e in &outcome.entries {
        if seen.insert(e.commit_id) {
            commits.push(commit_info(&repo, e.commit_id)?);
        }
        let file = e
            .source_file_name
            .as_ref()
            .map_or_else(|| rel.clone(), |n| n.to_str_lossy().into_owned());
        let previous_file = match previous.get(&(e.commit_id, file.clone())) {
            Some(p) => p.clone(),
            None => {
                let p = previous_path(&repo, e.commit_id, &file)?;
                previous.insert((e.commit_id, file.clone()), p.clone());
                p
            }
        };
        entries.push(GitBlameEntry {
            start: e.start_in_blamed_file + 1,
            count: e.len.get(),
            orig_start: e.start_in_source_file + 1,
            sha: e.commit_id.to_string(),
            file,
            previous_file,
        });
    }
    Ok(GitValue::Blame {
        text: outcome.blob,
        entries,
        commits,
    })
}

/// Where `file` (a path in `commit`) was in `commit`'s first parent, git blame's
/// `previous`: `file` itself when the parent has it, else the source of the rename that
/// produced it, else `None` (the commit added it, or has no parent). Looking the path up
/// in the parent's tree is cheap; only a commit that does not have it there pays for a
/// tree diff with rename detection, and that is the commit that created the path.
fn previous_path(
    repo: &gix::Repository,
    commit: gix::ObjectId,
    file: &str,
) -> Result<Option<String>, GitError> {
    use gix::bstr::ByteSlice;
    use gix::object::tree::diff::ChangeDetached;
    let c = repo
        .find_commit(commit)
        .map_err(|e| egit("read commit", e))?;
    let Some(parent) = c.parent_ids().next() else {
        return Ok(None);
    };
    let parent_tree = repo
        .find_commit(parent)
        .map_err(|e| egit("read commit", e))?
        .tree()
        .map_err(|e| egit("read commit tree", e))?;
    if parent_tree
        .lookup_entry_by_path(file)
        .map_err(|e| egit("read tree", e))?
        .is_some()
    {
        return Ok(Some(file.to_string()));
    }
    let tree = c.tree().map_err(|e| egit("read commit tree", e))?;
    let mut options = gix::diff::Options::default();
    options.track_rewrites(Some(gix::diff::Rewrites::default()));
    let changes = repo
        .diff_tree_to_tree(&parent_tree, &tree, options)
        .map_err(|e| egit("diff against the parent", e))?;
    Ok(changes.into_iter().find_map(|ch| match ch {
        ChangeDetached::Rewrite {
            source_location,
            location,
            ..
        } if location == file.as_bytes().as_bstr() => {
            Some(source_location.to_str_lossy().into_owned())
        }
        _ => None,
    }))
}

/// `btv.git.commit` — `rev`'s commit metadata. `rev` is anything rev-parse takes that
/// peels to a commit (a sha, a branch, `HEAD~2`); one that doesn't rejects `ENOENT`.
fn commit(path: &str, rev: &str) -> Result<GitValue, GitError> {
    let repo = open(path)?;
    let id = resolve_commit(&repo, rev)?;
    Ok(GitValue::Commit(commit_info(&repo, id)?))
}

/// A commit's metadata as [`GitCommitInfo`]. Names and messages are decoded lossily: a
/// commit in a legacy encoding still shows, with replacement characters.
fn commit_info(repo: &gix::Repository, id: gix::ObjectId) -> Result<GitCommitInfo, GitError> {
    let c = repo.find_commit(id).map_err(|e| egit("read commit", e))?;
    let author = c.author().map_err(|e| egit("read commit author", e))?;
    let time = author
        .time()
        .map_err(|e| egit("read commit time", e))?
        .seconds;
    let message = c.message_raw_sloppy().to_string();
    let summary = c
        .message()
        .map(|m| m.summary().to_string())
        .unwrap_or_else(|_| message.lines().next().unwrap_or("").to_string());
    Ok(GitCommitInfo {
        sha: id.to_string(),
        parents: c.parent_ids().map(|p| p.to_string()).collect(),
        author: author.name.to_string().trim().to_string(),
        email: author.email.to_string().trim().to_string(),
        time,
        summary,
        message,
    })
}

/// `btv.git.diff_file` — `file` against its blob at `rev` (default `HEAD`), or at the
/// merge base of `rev` and `HEAD` with `merge_base`. The new side is `text` when given
/// (a caller diffing an unsaved buffer), else the worktree bytes.
///
/// Binary content is not line-diffed, as `git diff` does not: see [`GitValue::Diff`]'s
/// `binary`. A side over `core.bigFileThreshold` is decided on its size and hash alone,
/// so neither is loaded whole, unless the `diff` attribute forces a text diff or the
/// path has a filter driver (git-lfs stores a small pointer for a big file, and only
/// running the clean filter on the worktree file shows the two are the same).
fn diff_file(
    path: &str,
    file: &str,
    rev: Option<&str>,
    merge_base: bool,
    text: Option<&[u8]>,
) -> Result<GitValue, GitError> {
    let repo = open(path)?;
    let root = workdir(&repo)?;
    let rel = repo_relative(&root, file)?;
    let index = index_for_diff(&repo)?;
    let attrs = diff_attributes(&repo, &index, &rel)?;
    let threshold = repo
        .big_file_threshold()
        .map_err(|e| egit("core.bigFileThreshold", e))?;

    // The base blob for this path (none when the file is absent at the base — an
    // all-additions diff).
    let old_id = match base_commit(&repo, rev.unwrap_or("HEAD"), merge_base)? {
        Some(commit) => blob_id_at(&repo, commit, &rel)?,
        None => None,
    };
    let old_size = match old_id {
        Some(id) => repo
            .find_header(id)
            .map_err(|e| egit("read blob header", e))?
            .size(),
        None => 0,
    };
    // The new side's size, before anything is read. Only a file that is not there
    // reads as empty (an all-removals diff); one that is there but is not a regular file
    // rejects: a directory or a device has no content to compare, and opening a FIFO
    // waits for a writer that may never come, holding a blocking-pool thread forever.
    let disk = join(&root, &rel);
    let new_size = match text {
        Some(t) => t.len() as u64,
        None => match std::fs::metadata(&disk) {
            Ok(m) if m.is_file() => m.len(),
            Ok(_) => return Err(err("EIO", format!("read {file}: not a regular file"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(err("EIO", format!("read {file}: {e}"))),
        },
    };

    // Over the threshold a side is binary whether the attribute says so (`binary`,
    // `-diff`: the `*.psd` case the threshold is for) or the content is left to decide;
    // only `diff` set forces the text diff that needs the bytes.
    if attrs.diff != Some(true) && !attrs.filter && old_size.max(new_size) > threshold {
        let differs = match old_id {
            None => true,
            Some(_) if old_size != new_size => true,
            Some(id) => {
                let kind = repo.object_hash();
                let new_id = match text {
                    Some(t) => gix::objs::compute_hash(kind, gix::object::Kind::Blob, t),
                    None => {
                        let mut f = std::fs::File::open(&disk)
                            .map_err(|e| err("EIO", format!("read {file}: {e}")))?;
                        gix::objs::compute_stream_hash(
                            kind,
                            gix::object::Kind::Blob,
                            &mut f,
                            new_size,
                            &mut gix::progress::Discard,
                            &AtomicBool::new(false),
                        )
                    }
                }
                .map_err(|e| err("EIO", format!("hash {file}: {e}")))?;
                new_id != id
            }
        };
        let mut value = binary_diff(differs);
        if let GitValue::Diff {
            ignored, untracked, ..
        } = &mut value
        {
            (*ignored, *untracked) = tracking(&repo, &index, &rel)?;
        }
        return Ok(value);
    }

    let old = match old_id {
        Some(id) => {
            repo.find_object(id)
                .map_err(|e| egit("read blob", e))?
                .detach()
                .data
        }
        None => Vec::new(),
    };
    let on_disk;
    let new: &[u8] = match text {
        Some(t) => t,
        None => {
            on_disk = match std::fs::read(&disk) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => return Err(err("EIO", format!("read {file}: {e}"))),
            };
            &on_disk
        }
    };

    // The new side is worktree content, so it goes through the repository's to-git
    // conversion before it is compared with a blob, as `git diff` does. Without it a CRLF
    // checkout of an LF blob (Git for Windows' default) reads as every line changed.
    let (new, notice) = convert_to_git(&repo, &index, &rel, new, text.is_some())?;

    // git's rule: the `diff` attribute decides; unspecified, a side is binary when it is
    // over the threshold (after the filter, here) or has a NUL in its first 8000 bytes.
    let is_binary = |b: &[u8]| b.len() as u64 > threshold || b[..b.len().min(8000)].contains(&0);
    let binary = match attrs.diff {
        Some(text) => !text,
        None => is_binary(&old) || is_binary(&new),
    };
    let mut value = if binary {
        binary_diff(old != *new)
    } else {
        diff_counts(&old, &new)
    };
    if let GitValue::Diff {
        ignored,
        untracked,
        notice: slot,
        ..
    } = &mut value
    {
        (*ignored, *untracked) = tracking(&repo, &index, &rel)?;
        *slot = notice;
    }
    Ok(value)
}

/// The attributes that decide how [`diff_file`] compares a path: `diff` (`Some(false)`
/// when unset, as `-diff` and the `binary` macro do; `Some(true)` when set; `None`
/// unspecified or naming a diff driver, which leaves it to the content) and whether
/// `filter` names a driver.
struct DiffAttributes {
    diff: Option<bool>,
    filter: bool,
}

fn diff_attributes(
    repo: &gix::Repository,
    index: &gix::index::State,
    rel: &str,
) -> Result<DiffAttributes, GitError> {
    use gix::attrs::StateRef;
    let mut stack = repo
        .attributes_only(
            index,
            gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
        )
        .map_err(|e| egit("attributes", e))?;
    let mut out = stack.selected_attribute_matches(["diff", "filter"]);
    stack
        .at_path(rel, Some(gix::index::entry::Mode::FILE))
        .map_err(|e| egit("attributes", e))?
        .matching_attributes(&mut out);
    let mut attrs = DiffAttributes {
        diff: None,
        filter: false,
    };
    for m in out.iter_selected() {
        match (m.assignment.name.as_str(), m.assignment.state) {
            ("diff", StateRef::Set) => attrs.diff = Some(true),
            ("diff", StateRef::Unset) => attrs.diff = Some(false),
            ("filter", StateRef::Value(_)) => attrs.filter = true,
            _ => {}
        }
    }
    Ok(attrs)
}

/// The [`GitValue::Diff`] of two binary sides: no hunks or counts, `binary` set when
/// they differ (git prints nothing for identical ones).
fn binary_diff(differs: bool) -> GitValue {
    GitValue::Diff {
        added: 0,
        changed: 0,
        removed: 0,
        hunks: Vec::new(),
        ignored: false,
        untracked: false,
        notice: None,
        binary: differs,
    }
}

/// `src` (worktree content of `rel`) as git would store it: the built-in conversions
/// (`core.autocrlf` / `eol` / `text`, `ident`, `working-tree-encoding`) and, unless
/// `skip_drivers`, the clean side of the external filter driver the path's `filter`
/// attribute names.
///
/// `skip_drivers` is set for caller-supplied text (a buffer, re-diffed on every edit).
/// Running an external driver there would spawn a process per keystroke, and git-lfs'
/// clean writes a full copy of the content into `.git/lfs/objects` each time. So the
/// driver is not run, and the returned notice says so: the diff then compares the
/// unfiltered text with the stored blob, which for git-lfs is a pointer file.
///
/// An untrusted repository (see [`skipped_filters_notice`]) has its own config dropped
/// by gix, so none of its drivers can run either way; when the path names one of them,
/// the notice says that instead.
fn convert_to_git<'a>(
    repo: &gix::Repository,
    index: &gix::index::State,
    rel: &str,
    src: &'a [u8],
    skip_drivers: bool,
) -> Result<(std::borrow::Cow<'a, [u8]>, Option<String>), GitError> {
    use gix::bstr::{BString, ByteSlice};
    use gix::objs::Find as _;
    use std::io::Read as _;

    let attrs = repo
        .attributes_only(
            index,
            gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
        )
        .map_err(|e| egit("attributes", e))?;
    let (mut pipeline, mut stack) = gix::filter::Pipeline::new(repo, attrs.detach())
        .map_err(|e| egit("filter pipeline", e))?
        .into_parts();
    // `git diff` downgrades `core.safecrlf=true` to a warning (diff.c): a diff never
    // fails because the conversion would not round-trip, it just compares.
    pipeline.options_mut().crlf_roundtrip_check =
        gix::filter::plumbing::pipeline::CrlfRoundTripCheck::Skip;
    // The drivers that would run on the to-git side: one with only a `smudge` never
    // does, so skipping it skips nothing.
    let configured: Vec<BString> = pipeline
        .options_mut()
        .drivers
        .iter()
        .filter(|d| d.clean.is_some() || d.process.is_some())
        .map(|d| d.name.clone())
        .collect();
    if skip_drivers {
        pipeline.options_mut().drivers.clear();
    }
    let path = Path::new(rel);
    let entry = stack
        .at_path(path, None, &repo.objects)
        .map_err(|e| egit("attributes", e))?;
    let mut filter: Option<BString> = None;
    let mut converted = pipeline
        .convert_to_git(
            src,
            path,
            &mut |_, attrs| {
                entry.matching_attributes(attrs);
                filter = attrs
                    .iter_selected()
                    .find(|m| m.assignment.name.as_str() == "filter")
                    .and_then(|m| m.assignment.state.as_bstr().map(ToOwned::to_owned));
            },
            // `core.autocrlf` leaves CRLF alone when the indexed blob already holds it.
            &mut |buf| {
                let Some(e) = index.entry_by_path(rel.as_bytes().as_bstr()) else {
                    return Ok(None);
                };
                let obj = repo.objects.try_find(&e.id, buf)?;
                Ok(obj
                    .filter(|o| o.kind == gix::object::Kind::Blob)
                    .map(|_| ()))
            },
        )
        .map_err(|e| egit("convert to git", e))?;
    let out = if converted.is_changed() {
        let mut buf = Vec::with_capacity(src.len());
        converted
            .read_to_end(&mut buf)
            .map_err(|e| egit("convert to git", e))?;
        std::borrow::Cow::Owned(buf)
    } else {
        std::borrow::Cow::Borrowed(src)
    };
    drop(converted);

    // Worded per repository / per driver, not per file, so a caller that tells the
    // user once per message (`btv.git` does) says it once, not for every file.
    let notice = filter.and_then(|name| {
        let name = name.to_str_lossy().into_owned();
        // A driver a trusted config defines (the user's own, as `git lfs install`
        // writes) runs on disk even when an untrusted repository names it too.
        if configured.iter().any(|c| c.as_bstr() == name.as_str()) {
            skip_drivers.then(|| {
                format!(
                    "git: the filter driver {name} is not run on unsaved text, so the files \
                     it filters are compared unfiltered"
                )
            })
        } else if untrusted_filter_drivers(repo).contains(&name) {
            skipped_filters_notice(repo)
        } else {
            None
        }
    });
    Ok((out, notice))
}

/// The most recently loaded index of each repository, reused while the file is
/// unchanged. `diff_file` runs for every shown buffer after each pause in typing, and
/// reading the index (decode plus checksum) is most of its cost: about 34 ms for a
/// 5000-file index in a debug build, against about 5 ms for everything else. The diff
/// itself only needs the index for a few lookups. A hit shares the cached index (an
/// `Arc`), so a monorepo's index is neither copied per call nor under the lock.
///
/// Invalidation: git and gix never rewrite an index in place; they write `index.lock`
/// and rename it over, so every update gives the file a new inode, and with it a new
/// change time. The stamp holds the size, the modification time, the trailing checksum
/// (a hash of the whole content, so a rewrite that keeps the size and lands within the
/// clock's granularity still differs; Windows has no inode or change time to catch
/// that) and, on Unix, the device, inode and change time. The stamp is taken before the
/// read, so a replace racing the read leaves a stamp older than the content, which only
/// costs one more read next time. At most [`INDEX_CACHE_LEN`] repositories are kept.
fn index_for_diff(repo: &gix::Repository) -> Result<Arc<gix::worktree::Index>, GitError> {
    use std::sync::{Mutex, OnceLock};
    type Cache = Vec<(PathBuf, IndexStamp, Arc<gix::worktree::Index>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let path = repo.index_path();
    let Some(stamp) = index_stamp(&path, repo.object_hash().len_in_bytes()) else {
        // No index file (a fresh repository): the empty index, nothing to cache.
        return repo
            .index_or_empty()
            .map(Arc::new)
            .map_err(|e| egit("open index", e));
    };
    let cache = CACHE.get_or_init(Default::default);
    let hit = cache
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .find(|(p, s, _)| *p == path && *s == stamp)
        .map(|(_, _, index)| Arc::clone(index));
    if let Some(hit) = hit {
        return Ok(hit);
    }
    let index = Arc::new(repo.index_or_empty().map_err(|e| egit("open index", e))?);
    let mut cache = cache.lock().unwrap_or_else(|p| p.into_inner());
    cache.retain(|(p, _, _)| *p != path);
    if cache.len() >= INDEX_CACHE_LEN {
        cache.remove(0);
    }
    cache.push((path, stamp, Arc::clone(&index)));
    Ok(index)
}

/// How many repositories' indexes [`index_for_diff`] keeps.
const INDEX_CACHE_LEN: usize = 4;

/// What identifies one version of an index file; see [`index_for_diff`].
#[derive(PartialEq, Eq)]
struct IndexStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    checksum: Vec<u8>,
    #[cfg(unix)]
    unix: (u64, u64, i64, i64),
}

/// The [`IndexStamp`] of the file at `path`, whose trailing checksum is `hash_len`
/// bytes, or `None` when it cannot be read.
fn index_stamp(path: &Path, hash_len: usize) -> Option<IndexStamp> {
    use std::io::{Read as _, Seek as _};
    let mut file = std::fs::File::open(path).ok()?;
    let m = file.metadata().ok()?;
    let mut checksum = vec![0; hash_len];
    if m.len() >= hash_len as u64 {
        file.seek(std::io::SeekFrom::End(-(hash_len as i64))).ok()?;
        file.read_exact(&mut checksum).ok()?;
    }
    Some(IndexStamp {
        len: m.len(),
        modified: m.modified().ok(),
        checksum,
        #[cfg(unix)]
        unix: {
            use std::os::unix::fs::MetadataExt;
            (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
        },
    })
}

/// `(ignored, untracked)` for `rel`: git-ignored (see [`is_ignored`]), or untracked,
/// not in the index and not ignored (`git status`'s `??`). At most one is set.
fn tracking(
    repo: &gix::Repository,
    index: &gix::index::State,
    rel: &str,
) -> Result<(bool, bool), GitError> {
    use gix::bstr::ByteSlice;
    if index.entry_by_path(rel.as_bytes().as_bstr()).is_some() {
        return Ok((false, false));
    }
    let ignored = is_ignored(repo, index, rel)?;
    Ok((ignored, !ignored))
}

/// Whether `rel` is a git-ignored path: untracked, and excluded by the repository's
/// ignore rules (`.gitignore` files, `.git/info/exclude`, `core.excludesFile`) either
/// itself or through one of its directories. A tracked file is never ignored, whatever
/// the rules say, as git has it.
fn is_ignored(
    repo: &gix::Repository,
    index: &gix::index::State,
    rel: &str,
) -> Result<bool, GitError> {
    use gix::bstr::ByteSlice;
    if index.entry_by_path(rel.as_bytes().as_bstr()).is_some() {
        return Ok(false);
    }
    let mut excludes = repo
        .excludes(index, None, Default::default())
        .map_err(|e| egit("ignore rules", e))?;
    // Each directory on the way down, then the file: `target/` excludes everything
    // beneath it without naming any of it.
    let parts: Vec<&str> = rel.split('/').collect();
    for depth in 1..=parts.len() {
        let path = parts[..depth].join("/");
        let mode = if depth == parts.len() {
            gix::index::entry::Mode::FILE
        } else {
            gix::index::entry::Mode::DIR
        };
        let platform = excludes
            .at_entry(path.as_str(), Some(mode))
            .map_err(|e| egit("ignore rules", e))?;
        if platform.is_excluded() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Resolve `rev` to the commit a diff compares against. `None` only for `HEAD` in a
/// repository with no commits yet (the base is then empty, as `git diff` treats it);
/// any other revision that does not resolve rejects `ENOENT` naming it, so a mistyped
/// base fails loud instead of reading as "everything is new".
///
/// With `merge_base`, the base is instead the best common ancestor of `rev` and `HEAD`
/// (what `git diff rev...` compares against), so commits that landed on `rev` after the
/// current branch forked do not read as reverse changes. No common ancestor, or a `HEAD`
/// with no commits, rejects `ENOENT`.
fn base_commit(
    repo: &gix::Repository,
    rev: &str,
    merge_base: bool,
) -> Result<Option<gix::ObjectId>, GitError> {
    let unborn = repo.head().map(|h| h.is_unborn()).unwrap_or(false);
    if rev == "HEAD" && unborn && !merge_base {
        return Ok(None);
    }
    let commit = resolve_commit(repo, rev)?;
    if !merge_base {
        return Ok(Some(commit));
    }
    if unborn {
        return Err(err(
            "ENOENT",
            format!("no merge base of {rev} and HEAD: HEAD has no commits yet"),
        ));
    }
    let head = resolve_commit(repo, "HEAD")?;
    if let Some(base) = cached_merge_base(repo, commit, head) {
        return Ok(Some(base));
    }
    let base = repo
        .merge_base(commit, head)
        .map_err(|e| egit("merge base", e))?
        .ok_or_else(|| {
            err(
                "ENOENT",
                format!("no merge base of {rev} and HEAD: they share no history"),
            )
        })?
        .detach();
    remember_merge_base(repo, commit, head, base);
    Ok(Some(base))
}

/// Merge bases found by [`base_commit`], by repository and the two commits. Finding one
/// walks history back from both tips to the fork point, about 90 ms in a debug build
/// for two branches 2000 commits apart, and `diff_file` with `merge_base` asks again for
/// every shown buffer after each pause in typing. The answer for two given commits
/// never changes, so a moved branch or `HEAD` is simply a new key. Only a found base is
/// kept: a shallow clone that has no common ancestor yet may find one after a fetch
/// deepens it.
type MergeBaseCache = Vec<((PathBuf, gix::ObjectId, gix::ObjectId), gix::ObjectId)>;

fn merge_base_cache() -> std::sync::MutexGuard<'static, MergeBaseCache> {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<MergeBaseCache>> = OnceLock::new();
    CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// How many merge bases [`merge_base_cache`] keeps.
const MERGE_BASE_CACHE_LEN: usize = 16;

fn cached_merge_base(
    repo: &gix::Repository,
    a: gix::ObjectId,
    b: gix::ObjectId,
) -> Option<gix::ObjectId> {
    let key = (repo.common_dir().to_path_buf(), a, b);
    merge_base_cache()
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, base)| *base)
}

fn remember_merge_base(
    repo: &gix::Repository,
    a: gix::ObjectId,
    b: gix::ObjectId,
    base: gix::ObjectId,
) {
    let key = (repo.common_dir().to_path_buf(), a, b);
    let mut cache = merge_base_cache();
    cache.retain(|(k, _)| *k != key);
    if cache.len() >= MERGE_BASE_CACHE_LEN {
        cache.remove(0);
    }
    cache.push((key, base));
}

/// `rev` resolved and peeled to a commit, rejecting `ENOENT` naming it otherwise.
fn resolve_commit(repo: &gix::Repository, rev: &str) -> Result<gix::ObjectId, GitError> {
    let id = repo
        .rev_parse_single(rev)
        .map_err(|e| err("ENOENT", format!("unknown revision {rev}: {e}")))?;
    let commit = id
        .object()
        .map_err(|e| egit("read object", e))?
        .peel_to_kind(gix::object::Kind::Commit)
        .map_err(|e| err("ENOENT", format!("{rev} is not a commit: {e}")))?;
    Ok(commit.id)
}

/// The tree `commit` points at.
fn commit_tree(repo: &gix::Repository, commit: gix::ObjectId) -> Result<gix::ObjectId, GitError> {
    let c = repo
        .find_commit(commit)
        .map_err(|e| egit("read commit", e))?;
    c.tree_id()
        .map(|t| t.detach())
        .map_err(|e| egit("read commit tree", e))
}

/// `btv.git.status` — the working-tree status as ONE porcelain-`XY` entry PER PATH.
///
/// gix reports a path's staged half (`TreeIndex`) and unstaged half (`IndexWorktree`)
/// as separate items, so a file that is staged and then edited again arrives twice,
/// each carrying one filled column. Those are folded here rather than left to the
/// caller: the fold is lossless (the two item kinds can never set the same column),
/// every consumer would otherwise have to repeat it, and a consumer that forgets
/// silently reports "staged, clean worktree" for a file with unstaged edits.
///
/// Worktree rename detection is off by default in gix (git has no config for it
/// either), which makes a renamed-but-unstaged file look like an untracked new path.
/// It is enabled here so a rename reads as `R` on its destination.
///
/// `ignored` additionally emits git-ignored paths (porcelain `!!`), which the dirwalk
/// prunes by default. It is opt-in because that pruning is the whole reason a status over
/// a repo with a big `target/` is fast: asked for, the walk must descend into every
/// ignored directory. `CollapseDirectory` keeps the *result* small — a wholly-ignored
/// directory is reported as itself rather than as each file beneath it — which is what
/// makes this affordable for a file tree that refreshes on every write.
///
/// `untracked_all` lists every untracked file on its own instead of collapsing a wholly
/// untracked directory into one entry (git's `-uall`). `rev` moves the base of the index
/// column from `HEAD` to that revision's tree, so the result answers "what differs from
/// `rev`" (an unresolvable `rev` rejects `ENOENT`). With `merge_base`, the base is the
/// merge base of `rev` and `HEAD` instead (see [`base_commit`]).
fn status(
    path: &str,
    ignored: bool,
    untracked_all: bool,
    rev: Option<&str>,
    merge_base: bool,
    mtime: bool,
) -> Result<GitValue, GitError> {
    let repo = open(path)?;
    let notice = skipped_filters_notice(&repo);
    let head_tree = if rev.is_some() || merge_base {
        match base_commit(&repo, rev.unwrap_or("HEAD"), merge_base)? {
            Some(commit) => Some(commit_tree(&repo, commit)?),
            None => None,
        }
    } else {
        None
    };
    let (mut entries, conflicted) =
        status_pass(&repo, ignored, untracked_all, head_tree, Vec::new())?;
    if !conflicted.is_empty() {
        // An unmerged path with no "ours" stage (`DD`, `UA`, `DU`) is a file the dirwalk
        // finds on disk without a matching index entry, so gix also reports it untracked.
        // git does not: the path is in the index, unmerged. Drop that duplicate.
        entries.retain(|e| !(is_untracked_or_ignored(e) && conflicted.contains(&e.path)));
        // When nothing else in its directory is tracked, gix collapses that directory
        // into one untracked (or ignored) entry, which claims the unmerged file too.
        // Such a directory is listed again file by file, without the unmerged paths,
        // and (unless `untracked_all`) each file collapses back to its outermost
        // directory below the collapsed one that holds nothing in the index, which is
        // where git would have stopped.
        let mut index = None;
        let mut i = 0;
        while i < entries.len() {
            let e = &entries[i];
            let dir = format!("{}/", e.path);
            if !is_untracked_or_ignored(e) || !conflicted.iter().any(|c| c.starts_with(&dir)) {
                i += 1;
                continue;
            }
            let kind = e.index.clone();
            let files = status_pass(&repo, ignored, true, head_tree, vec![dir.as_str().into()])?.0;
            let index = match &mut index {
                Some(index) => index,
                None => index.insert(repo.index_or_empty().map_err(|e| egit("open index", e))?),
            };
            let mut inner: Vec<GitStatusEntry> = Vec::new();
            // A set, not a scan of `inner`: the directory can hold thousands of files.
            let mut kept: std::collections::HashSet<String> = Default::default();
            for mut n in files {
                if n.index != kind
                    || !is_untracked_or_ignored(&n)
                    || !n.path.starts_with(&dir)
                    || conflicted.contains(&n.path)
                {
                    continue;
                }
                if !untracked_all {
                    if let Some(outer) = outermost_unindexed_dir(index, &dir, &n.path) {
                        n.path = outer;
                    }
                }
                if kept.insert(n.path.clone()) {
                    inner.push(n);
                }
            }
            let len = inner.len();
            entries.splice(i..=i, inner);
            i += len;
        }
    }
    if mtime {
        // One `lstat` per untracked entry, here in the one off-tick op, so a caller
        // listing thousands of new files does not stat each in a round trip of its own.
        let root = workdir(&repo)?;
        for e in entries
            .iter_mut()
            .filter(|e| e.index == "?" && e.worktree == "?")
        {
            let Ok(meta) = std::fs::symlink_metadata(join(&root, &e.path)) else {
                continue; // gone since the walk
            };
            let ft = meta.file_type();
            e.kind = Some(
                if ft.is_symlink() {
                    "link"
                } else if ft.is_dir() {
                    "directory"
                } else if ft.is_file() {
                    "file"
                } else {
                    "other"
                }
                .to_string(),
            );
            e.mtime = meta
                .modified()
                .ok()
                .map(|t| match t.duration_since(std::time::UNIX_EPOCH) {
                    Ok(d) => d.as_secs_f64(),
                    Err(before) => -before.duration().as_secs_f64(),
                });
        }
    }
    Ok(GitValue::Status {
        dirty: !entries.is_empty(),
        entries,
        notice,
    })
}

/// The outermost directory of `path` below `dir` (which ends in `/`) with no index
/// entry beneath it, or `None` when every directory down to `path`'s has one.
fn outermost_unindexed_dir(index: &gix::index::State, dir: &str, path: &str) -> Option<String> {
    use gix::bstr::ByteSlice;
    let rest = &path[dir.len()..];
    let mut end = dir.len();
    for part in rest
        .split('/')
        .take(rest.split('/').count().saturating_sub(1))
    {
        end += part.len() + 1;
        let prefix = &path[..end];
        if index
            .prefixed_entries_range(prefix.as_bytes().as_bstr())
            .is_none()
        {
            return Some(path[..end - 1].to_owned());
        }
    }
    None
}

/// One status walk of `repo` limited to `patterns` (all of it when empty), folded to
/// one entry per path (see [`status`]), and the unmerged paths it met.
fn status_pass(
    repo: &gix::Repository,
    ignored: bool,
    untracked_all: bool,
    head_tree: Option<gix::ObjectId>,
    patterns: Vec<gix::bstr::BString>,
) -> Result<(Vec<GitStatusEntry>, std::collections::HashSet<String>), GitError> {
    let mut platform = repo
        .status(gix::progress::Discard)
        .map_err(|e| egit("status", e))?
        .index_worktree_rewrites(Some(gix::diff::Rewrites::default()));
    if untracked_all {
        platform = platform.untracked_files(gix::status::UntrackedFiles::Files);
    }
    if let Some(tree) = head_tree {
        platform = platform.head_tree(tree);
    }
    if ignored {
        platform = platform.dirwalk_options(|opts| {
            opts.emit_ignored(Some(gix::dir::walk::EmissionMode::CollapseDirectory))
        });
    }
    let iter = platform
        .into_iter(patterns)
        .map_err(|e| egit("status", e))?;

    // Fold by path, preserving first-seen order (`at[(path, untracked)]` indexes into
    // `entries`). An untracked or ignored entry (`??` / `!!`) is keyed apart from the
    // path's tracked entry and never folds into it: the only tracked state it can meet
    // is a staged deletion (`git rm --cached`, the file still on disk), which
    // `git status --porcelain` lists as two lines, `D ` and `??`.
    let mut entries: Vec<GitStatusEntry> = Vec::new();
    let mut at: HashMap<(String, bool), usize> = HashMap::new();
    let mut conflicted: std::collections::HashSet<String> = Default::default();
    for item in iter {
        let item = item.map_err(|e| egit("status", e))?;
        let Some(entry) = status_entry(&item) else {
            continue;
        };
        // One item fills both columns only for `??`, `!!` and an unmerged path.
        if entry.index != " " && entry.worktree != " " && !is_untracked_or_ignored(&entry) {
            conflicted.insert(entry.path.clone());
        }
        let key = (entry.path.clone(), is_untracked_or_ignored(&entry));
        match at.get(&key) {
            Some(&i) => {
                // Merge: a field is only meaningful when set, so an unmodified `" "`
                // column (or an empty `orig_path`) from this item never overwrites
                // what the other half recorded. Order-independent by construction —
                // a staged rename that is then edited in the worktree keeps its
                // source whichever item gix yields first.
                let slot: &mut GitStatusEntry = &mut entries[i];
                if entry.index != " " {
                    slot.index = entry.index;
                }
                if entry.worktree != " " {
                    slot.worktree = entry.worktree;
                }
                if !entry.orig_path.is_empty() {
                    slot.orig_path = entry.orig_path;
                }
            }
            None => {
                at.insert(key, entries.len());
                entries.push(entry);
            }
        }
    }
    Ok((entries, conflicted))
}

/// The filter drivers (`filter.<name>.clean` / `smudge` / `process`) that `repo`'s own
/// config defines but gix will not run, because the repository is not trusted — owned
/// by another user and not named by `safe.directory`, git's rule too. gix drops every
/// repository-local config section of such a repository from lookups (the
/// [`gix::config::section::is_trusted`] filter it opens with), so its filters are never
/// spawned and status compares raw worktree bytes instead. That changes the answer for
/// a repository that relies on them, so it is reported rather than silent: the message
/// names the repository and the skipped drivers. `None` for a trusted repository.
fn skipped_filters_notice(repo: &gix::Repository) -> Option<String> {
    let names = untrusted_filter_drivers(repo);
    if names.is_empty() {
        return None;
    }
    let place = repo.workdir().unwrap_or_else(|| repo.git_dir());
    Some(format!(
        "git: {} is not trusted (not owned by you, and not in safe.directory), so its \
         filter driver(s) {} were not run; files are compared unfiltered",
        place.display(),
        names.join(", ")
    ))
}

/// The names of the filter drivers `repo`'s own config defines that gix will not run,
/// sorted; empty for a trusted repository. See [`skipped_filters_notice`].
fn untrusted_filter_drivers(repo: &gix::Repository) -> Vec<String> {
    if repo.git_dir_trust() == gix::sec::Trust::Full {
        return Vec::new();
    }
    let config = repo.config_snapshot();
    let mut names: Vec<String> = config
        .plumbing()
        .sections_by_name("filter")
        .into_iter()
        .flatten()
        .filter(|s| !gix::config::section::is_trusted(s.meta()))
        .filter(|s| {
            ["clean", "smudge", "process"]
                .iter()
                .any(|k| s.value(k).is_some())
        })
        .filter_map(|s| s.header().subsection_name().map(|n| n.to_string()))
        .collect();
    names.sort();
    names.dedup();
    names
}

// ----- mutation / network verbs ----------------------------------------------

/// `btv.git_local.clone` — clone `url` into `dir` and check out its worktree. `depth`
/// makes it shallow (`Some(1)` = tip commit only); `branch` checks out a named branch
/// or tag instead of the remote's default HEAD. Resolves the canonicalized `dir`.
///
/// git's `--filter=blob:none` (partial clone) has no gix analog; shallow `depth`
/// gives the equivalent bandwidth win for the plugin-manager clone. The full flow is
/// gix's own: `prepare_clone` → `fetch_then_checkout` → `main_worktree`. After
/// `main_worktree` takes ownership of the repo, the `PrepareCheckout` no longer removes
/// the worktree on drop, so a successful clone persists.
fn clone(
    url: &str,
    dir: &str,
    depth: Option<u32>,
    branch: Option<&str>,
) -> Result<GitValue, GitError> {
    let repo = clone_at(url, Path::new(dir), depth, branch)?;
    let root = workdir(&repo)?;
    Ok(GitValue::Cloned(root.to_string_lossy().into_owned()))
}

/// The clone primitive shared by [`clone`] and [`submodule_update`] (a submodule is
/// cloned the same way, just into the gitlink's directory). Returns the opened,
/// persisted [`gix::Repository`].
fn clone_at(
    url: &str,
    dir: &Path,
    depth: Option<u32>,
    branch: Option<&str>,
) -> Result<gix::Repository, GitError> {
    use gix::remote::fetch::Shallow;

    // A clone keeps the full `+refs/heads/*:refs/remotes/origin/*` refspec, shallow or
    // not. gix (since 0.91, matching `git clone --depth`) otherwise gives a shallow clone
    // of one branch or tag a refspec for that ref alone, and every later fetch asks for
    // it only — so a plugin cloned at `tag = "v1"` could never reach `v2`, nor deepen to
    // an older pinned commit on another branch. Configuring the remote at all is what
    // turns gix's single-branch shortcut off; it has added the wildcard refspec for the
    // remote by the time this runs, so the remote itself is left as it is.
    let mut prep = gix::prepare_clone(url, dir)
        .map_err(|e| egit("prepare clone", e))?
        .configure_remote(|remote| Ok(remote));
    if let Some(nz) = depth.and_then(NonZeroU32::new) {
        prep = prep.with_shallow(Shallow::DepthAtRemote(nz));
    }
    if let Some(b) = branch {
        prep = prep
            .with_ref_name(Some(b))
            .map_err(|e| err("EGIT", format!("invalid branch/tag '{b}': {e}")))?;
    }
    let interrupt = AtomicBool::new(false);
    let (mut checkout, _) = prep
        .fetch_then_checkout(gix::progress::Discard, &interrupt)
        .map_err(|e| egit("fetch", e))?;
    let (repo, _) = checkout
        .main_worktree(gix::progress::Discard, &interrupt)
        .map_err(|e| egit("checkout", e))?;
    Ok(repo)
}

/// `btv.git_local.checkout` — point the repo at `rev` and make the worktree match it, in
/// one of two modes. DETACHING (`detach`) writes HEAD straight at the resolved commit —
/// how an exact pin is applied. ATTACHING (`!detach`) takes `rev` as a BRANCH and leaves
/// HEAD symbolic on it, creating (and setting up to track) the local branch when only a
/// remote-tracking ref exists, as `git checkout <branch>` does. Attaching is what makes a
/// commit-pinned checkout movable again, since [`pull`] fast-forwards the current *branch*
/// and refuses a detached HEAD.
fn checkout(dir: &str, rev: &str, detach: bool) -> Result<GitValue, GitError> {
    if !detach {
        // ATTACH mode: `rev` names a branch, and HEAD ends up symbolic on it with the
        // worktree at its tip — `git checkout <branch>`. This is the mode that makes a
        // detached (commit-pinned) checkout movable again, since `pull` fast-forwards the
        // current *branch* and refuses to run on a bare commit.
        let mut repo = open_root(dir)?;
        let (branch_ref, id) = resolve_local_branch(&mut repo, rev)?;
        let tree_id = repo
            .find_object(id)
            .map_err(|e| egit("read commit", e))?
            .peel_to_tree()
            .map_err(|e| egit("peel to tree", e))?
            .id;
        reset_worktree_to_tree(&repo, tree_id)?;
        attach_head(&repo, &branch_ref)?;
        return Ok(GitValue::Nil);
    }
    let repo = open_root(dir)?;
    let id = repo
        .rev_parse_single(rev)
        .map_err(|e| err("ENOENT", format!("no such revision '{rev}': {e}")))?;
    checkout_commit(&repo, id.detach())?;
    Ok(GitValue::Nil)
}

/// `btv.git_local.fetch` — fetch the repo's remote, updating remote-tracking refs but
/// touching neither HEAD nor the worktree (that is `pull`'s job). `unshallow` drops a
/// shallow clone's boundary (`git fetch --unshallow`), which is what makes an older commit
/// a `depth = 1` clone could not contain reachable — the prerequisite for checking out an
/// arbitrary pinned/locked revision in place instead of re-cloning.
fn fetch(dir: &str, unshallow: bool) -> Result<GitValue, GitError> {
    use gix::remote::Direction;

    let repo = open_root(dir)?;
    let remote = repo
        .find_fetch_remote(None)
        .map_err(|e| egit("find remote", e))?;
    let interrupt = AtomicBool::new(false);
    let connection = remote
        .connect(Direction::Fetch)
        .map_err(|e| egit("connect", e))?;
    let mut prepared = connection
        .prepare_fetch(gix::progress::Discard, Default::default())
        .map_err(|e| egit("prepare fetch", e))?;
    if unshallow {
        // `Shallow::undo()` extends the boundary past every limit — gix's spelling of
        // `--unshallow`. It is a no-op on a repo that was never shallow.
        prepared = prepared.with_shallow(gix::remote::fetch::Shallow::undo());
    }
    prepared
        .receive(gix::progress::Discard, &interrupt)
        .map_err(|e| egit("fetch", e))?;
    Ok(GitValue::Nil)
}

/// `btv.git_local.pull` — fetch the repo's remote and **fast-forward only** the current
/// branch, updating the worktree. Rejects (never merges) when the remote diverged,
/// matching `git pull --ff-only`. Resolves `{ updated, sha }` — `updated` false when the
/// branch was already at the upstream tip.
///
/// gix has no `pull`; this is the hand-rolled fetch + ref-advance the plan flagged:
/// fetch → read the branch's remote-tracking tip → require the local tip is its
/// ancestor (the ff check via `merge_base`) → move the branch ref and reset the
/// worktree to the new tree.
fn pull(dir: &str) -> Result<GitValue, GitError> {
    use gix::remote::Direction;

    let repo = open_root(dir)?;
    // Must be on a branch — a detached / unborn HEAD has no upstream to fast-forward.
    let head = repo.head().map_err(|e| egit("read HEAD", e))?;
    let branch_ref = head
        .referent_name()
        .ok_or_else(|| err("EGIT", "cannot pull a detached HEAD"))?
        .to_owned();
    let old_id = head
        .id()
        .ok_or_else(|| err("EGIT", "cannot pull an unborn branch (no commits yet)"))?
        .detach();

    // Fetch the branch's fetch remote (origin for a plugin clone). connect / fetch are
    // blocking here (the `blocking-network-client` feature).
    let remote = repo
        .find_fetch_remote(None)
        .map_err(|e| egit("find remote", e))?;
    let interrupt = AtomicBool::new(false);
    let connection = remote
        .connect(Direction::Fetch)
        .map_err(|e| egit("connect", e))?;
    connection
        .prepare_fetch(gix::progress::Discard, Default::default())
        .map_err(|e| egit("prepare fetch", e))?
        .receive(gix::progress::Discard, &interrupt)
        .map_err(|e| egit("fetch", e))?;

    // The branch's remote-tracking ref (refs/remotes/<remote>/<branch>) now holds the
    // upstream tip the fetch just wrote.
    let tracking = repo
        .branch_remote_tracking_ref_name(branch_ref.as_ref(), Direction::Fetch)
        .ok_or_else(|| err("EGIT", "branch has no upstream to pull from"))?
        .map_err(|e| egit("upstream ref", e))?;
    let new_id = repo
        .find_reference(tracking.as_ref())
        .map_err(|e| egit("find upstream ref", e))?
        .peel_to_id()
        .map_err(|e| egit("resolve upstream", e))?
        .detach();

    if new_id == old_id {
        // Already current — no ref move, no worktree touch.
        return Ok(GitValue::Pull {
            updated: false,
            sha: old_id.to_string(),
        });
    }
    // Fast-forward only: the local tip must be an ancestor of the upstream tip, i.e. the
    // merge base of the two is the local tip. Anything else is a divergence we refuse.
    let base = repo
        .merge_base(old_id, new_id)
        .map_err(|e| err("ENOTFF", format!("not a fast-forward: {e}")))?
        .ok_or_else(|| err("ENOTFF", "not a fast-forward: no common ancestor"))?
        .detach();
    if base == new_id {
        // The upstream tip is at or behind our tip (local-only commits): nothing to
        // move the branch to. `git pull --ff-only` prints "Already up to date." and
        // exits 0 in this state — resolving beats rejecting a non-divergence.
        return Ok(GitValue::Pull {
            updated: false,
            sha: old_id.to_string(),
        });
    }
    if base != old_id {
        return Err(err(
            "ENOTFF",
            "remote has diverged; refusing non-fast-forward pull",
        ));
    }

    // Advance the branch ref to the upstream tip and bring the worktree along.
    let new_tree = repo
        .find_object(new_id)
        .map_err(|e| egit("read commit", e))?
        .peel_to_tree()
        .map_err(|e| egit("peel to tree", e))?
        .id;
    reset_worktree_to_tree(&repo, new_tree)?;
    repo.reference(
        branch_ref.as_ref(),
        new_id,
        gix::refs::transaction::PreviousValue::MustExistAndMatch(gix::refs::Target::Object(old_id)),
        format!("pull: fast-forward to {new_id}"),
    )
    .map_err(|e| egit("advance branch", e))?;

    Ok(GitValue::Pull {
        updated: true,
        sha: new_id.to_string(),
    })
}

/// `btv.git_local.submodule_update` — clone-if-missing (`init`) and check out every
/// submodule to the commit its parent's gitlink records, `recursive`-ly into nested
/// submodules. Replaces `git submodule update --init --recursive`.
///
/// gix has no one-call submodule update; this walks `repo.submodules()`, and for each
/// one clones it into its worktree dir when absent (init) then [`checkout`]s it to the
/// recorded `index_id` — the same clone/reset primitives the top-level verbs use.
fn submodule_update(dir: &str, init: bool, recursive: bool) -> Result<GitValue, GitError> {
    let repo = open_root(dir)?;
    update_submodules_of(&repo, init, recursive)?;
    Ok(GitValue::Nil)
}

/// Update every submodule of `repo` (see [`submodule_update`]); factored out so the
/// `recursive` descent can call it on each freshly-checked-out submodule repo.
fn update_submodules_of(
    repo: &gix::Repository,
    init: bool,
    recursive: bool,
) -> Result<(), GitError> {
    let submodules = match repo.submodules().map_err(|e| egit("read submodules", e))? {
        Some(iter) => iter,
        None => return Ok(()), // no .gitmodules — nothing to do
    };
    // Base for resolving *relative* submodule URLs (`../dep`, common on GitHub): git
    // resolves them against the superproject's remote — see `resolve_submodule_url`. A
    // nested submodule's base is its OWN remote, which is the absolute URL we clone it
    // from below, so the `recursive` descent stays correct.
    let base_url = superproject_base_url(repo);
    for sm in submodules {
        let name = sm.name().to_string();
        // The commit the parent's index pins this submodule to (its gitlink). Without
        // one there is nothing to check out.
        let pinned = match sm.index_id().map_err(|e| egit("submodule gitlink", e))? {
            Some(id) => id,
            None => continue,
        };
        // Where the submodule's checkout goes, checked BEFORE anything is opened or
        // created there: see [`submodule_dir`].
        let rel = sm.path().map_err(|e| egit("submodule path", e))?;
        let abs = submodule_dir(repo, &name, &rel.to_string())?;
        let raw_url = sm
            .url()
            .map_err(|e| egit("submodule url", e))?
            .to_bstring()
            .to_string();
        let url = resolve_submodule_url(base_url.as_deref(), &raw_url);

        // Open the submodule if already cloned; otherwise clone it (only under `init`,
        // matching `--init`). A missing, un-init'd submodule is left alone.
        let sub_repo = match sm.open().map_err(|e| egit("open submodule", e))? {
            Some(r) => r,
            None => {
                if !init {
                    continue;
                }
                let _ = std::fs::create_dir_all(&abs);
                clone_at(&url, &abs, None, None)
                    .map_err(|e| err(&e.code, format!("submodule '{name}': {e}", e = e.message)))?
            }
        };
        // Check out the gitlink-pinned commit on the repository we already opened —
        // `checkout` would only re-discover the same repo from `abs`.
        let sub_repo = with_identity(sub_repo)?;
        checkout_commit(&sub_repo, pinned)?;

        if recursive {
            update_submodules_of(&sub_repo, init, recursive)?;
        }
    }
    Ok(())
}

/// The directory in `repo`'s worktree where the submodule `name` at `rel` (its
/// `.gitmodules` path) is checked out, refusing a path that could put it anywhere else.
/// gix rejects an absolute path and one that climbs out with `..`, but the operating
/// system resolves the path, and a symlink on the way (planted by a case-insensitive
/// name collision, as in CVE-2024-32002, or by hand) redirects the clone and the
/// checkout outside the worktree: into a dotfile directory, or into another
/// repository's `.git`. So, as git's `validate_submodule_path` does, every component
/// must be a plain name that is not `.git` in any spelling a filesystem folds onto it,
/// and every component that already exists must be a real directory, not a symlink.
fn submodule_dir(repo: &gix::Repository, name: &str, rel: &str) -> Result<PathBuf, GitError> {
    use gix::validate::path::component::Options;
    let root = workdir(repo)?;
    let refuse = |why: &str| err("EGIT", format!("submodule '{name}': path '{rel}' {why}"));
    let strict = Options {
        // A Windows device name (`aux`, `con`) is an ordinary directory elsewhere, and
        // git checks it only on Windows.
        protect_windows: cfg!(windows),
        protect_hfs: true,
        protect_ntfs: true,
    };
    let mut dir = root;
    let mut exists = true;
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(refuse("is not a plain relative path"));
        }
        gix::validate::path::component(part.into(), None, strict)
            .map_err(|e| refuse(&format!("has a component git refuses: {e}")))?;
        dir.push(part);
        if !exists {
            continue;
        }
        match std::fs::symlink_metadata(&dir) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(refuse("goes through a symbolic link"));
            }
            Ok(m) if !m.is_dir() => return Err(refuse("goes through a file")),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => exists = false,
            Err(e) => return Err(refuse(&format!("cannot be checked: {e}"))),
        }
    }
    Ok(dir)
}

/// The base URL a `repo`'s *relative* submodule URLs resolve against — git uses the
/// superproject's fetch remote, falling back to its worktree path when there is no
/// remote (a purely local superproject still resolves `../dep` against its own dir).
fn superproject_base_url(repo: &gix::Repository) -> Option<String> {
    if let Ok(remote) = repo.find_fetch_remote(None) {
        if let Some(url) = remote.url(gix::remote::Direction::Fetch) {
            return Some(url.to_bstring().to_string());
        }
    }
    repo.workdir().map(|p| p.to_string_lossy().into_owned())
}

/// Resolve a submodule's `.gitmodules` URL the way git does. A `./` / `../`-prefixed URL
/// is **relative to the superproject's remote** (`base`); anything else — a real URL,
/// scp-like `git@host:owner/repo`, or an absolute path — is used verbatim. Each `../`
/// drops the last path segment of `base`; `./` is a no-op level. Without this, gix would
/// try to clone `../dep` relative to the process CWD and fail — the exact break a GitHub
/// plugin with relative submodule URLs hit.
fn resolve_submodule_url(base: Option<&str>, raw: &str) -> String {
    if !(raw.starts_with("./") || raw.starts_with("../")) {
        return raw.to_string();
    }
    let base = match base {
        Some(b) => b.trim_end_matches(is_dir_sep),
        None => return raw.to_string(), // nothing to resolve against — let the clone fail loud
    };
    let mut base = base.to_string();
    let mut rel = raw;
    loop {
        if let Some(r) = rel.strip_prefix("../") {
            base = drop_last_path_segment(&base);
            rel = r;
        } else if let Some(r) = rel.strip_prefix("./") {
            rel = r;
        } else {
            break;
        }
    }
    let base = base.trim_end_matches(is_dir_sep);
    if base.is_empty() {
        rel.to_string()
    } else {
        format!("{base}/{rel}")
    }
}

/// Drop the final path segment of a URL/path string — `.../owner/repo` → `.../owner`.
/// Falls back to the scp-like `host:` boundary when there is no separator past it.
fn drop_last_path_segment(base: &str) -> String {
    match base.rfind(is_dir_sep) {
        Some(i) => base[..i].to_string(),
        None => match base.rfind(':') {
            Some(i) => base[..=i].to_string(), // keep `host:`
            None => String::new(),
        },
    }
}

// ----- helpers ---------------------------------------------------------------

/// Whether `c` separates path segments in a submodule base — git's own `is_dir_sep`:
/// `/` everywhere, and `\` too on Windows, where a local superproject's base is a
/// native path (`C:\src\super`). Without it the `../` walk found no `/`, fell back to
/// the scp-like `host:` split, and resolved `../dep` against the bare drive (`C:\dep`).
fn is_dir_sep(c: char) -> bool {
    c == '/' || (cfg!(windows) && c == '\\')
}

/// The repo-relative, forward-slashed path of `file` under `root`. Canonicalizes both
/// so a symlinked worktree dir (e.g. macOS `/var` → `/private/var`) still strips
/// cleanly — the exact breakage the plugins' string-prefix `--show-prefix` math hit.
///
/// A path inside a `.git` directory (the repository's own, or a nested repository's:
/// `COMMIT_EDITMSG`, `config`) is not part of the worktree: git never tracks, lists or
/// diffs it. It rejects `ENOREPO`, the answer for a file outside any repository, so a
/// caller showing a buffer's changes leaves it alone rather than marking it all added.
fn repo_relative(root: &Path, file: &str) -> Result<String, GitError> {
    let abs = canonicalize_existing_prefix(Path::new(file));
    let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let rel = abs
        .strip_prefix(&canon_root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .map_err(|_| err("ENOENT", format!("{file} is not inside the repository")))?;
    // Case-folding filesystems reach the same directory as `.GIT`.
    let is_git_dir = |c: &str| {
        if cfg!(any(windows, target_os = "macos")) {
            c.eq_ignore_ascii_case(".git")
        } else {
            c == ".git"
        }
    };
    if rel.split('/').any(is_git_dir) {
        return Err(err(
            "ENOREPO",
            format!("{file} is inside a git directory, not the worktree"),
        ));
    }
    Ok(rel)
}

/// Canonicalize `path`, or — when it doesn't exist (a deleted or not-yet-written
/// file) — its nearest existing ancestor with the missing tail re-appended, so a
/// path reached through a symlinked directory still resolves to the same place.
fn canonicalize_existing_prefix(path: &Path) -> PathBuf {
    if let Ok(p) = std::fs::canonicalize(path) {
        return p;
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while let (Some(parent), Some(name)) = (cur.parent(), cur.file_name()) {
        tail.push(name);
        let base = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(mut p) = std::fs::canonicalize(base) {
            p.extend(tail.iter().rev());
            return p;
        }
        cur = parent;
    }
    path.to_path_buf()
}

/// Join a repo-relative path back onto the worktree root.
fn join(root: &Path, rel: &str) -> PathBuf {
    root.join(rel)
}

/// Whether an index path is safe to touch under the worktree: a *relative* path
/// (`/`-separated) whose every component is a plain name — no empty, `.`, or `..`
/// component, which could escape the worktree when joined onto it. Index paths
/// come from the on-disk index, which a crafted repo can put anything into.
/// (Component-wise, the same rule `gix_validate::path::component` enforces at
/// checkout time.)
fn is_safe_worktree_path(path: &str) -> bool {
    !path.starts_with('/')
        && !path
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
}

/// The blob id of `rel` in `commit`'s tree, or `None` when it has no version there (a
/// new file, or a path that is a directory or a submodule at that commit) — the diff
/// then reads as all-additions, matching `git diff` for an untracked-then-added file.
/// A tree that is there but cannot be read (a corrupt or missing object) rejects
/// `EGIT` rather than passing for "no version".
fn blob_id_at(
    repo: &gix::Repository,
    commit: gix::ObjectId,
    rel: &str,
) -> Result<Option<gix::ObjectId>, GitError> {
    let mut tree = repo
        .find_commit(commit)
        .map_err(|e| egit("read commit", e))?
        .tree()
        .map_err(|e| egit("read commit tree", e))?;
    let parts: Vec<&str> = rel.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        let Some(entry) = tree.find_entry(part.as_bytes()) else {
            return Ok(None);
        };
        let mode = entry.mode();
        if i + 1 < parts.len() {
            // Only a tree is walked into: a submodule (gitlink) holds its files in
            // another repository, a blob holds none.
            if !mode.is_tree() {
                return Ok(None);
            }
            // `try_`: a crafted repository can label a non-tree object a tree.
            tree = entry
                .object()
                .map_err(|e| egit("read tree", e))?
                .try_into_tree()
                .map_err(|e| egit("read tree", e))?;
        } else {
            if !mode.is_blob_or_symlink() {
                return Ok(None);
            }
            return Ok(Some(entry.object_id()));
        }
    }
    Ok(None)
}

/// Line-diff `old` → `new` and fold into `{ added, changed, removed, hunks }`, the
/// same accounting the plugins did over `git diff -U0` `@@` headers: a hunk with no
/// old lines is additions, none new is removals, both is a change (counted as the
/// larger side).
fn diff_counts(old: &[u8], new: &[u8]) -> GitValue {
    use gix::diff::blob::{sources, Algorithm, Diff, InternedInput};

    let input = InternedInput::new(sources::byte_lines(old), sources::byte_lines(new));
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    // Merge/shift hunks to natural line boundaries so counts and ranges read the way
    // `git diff -U0` presents them (imara's raw hunks can over-segment).
    diff.postprocess_lines(&input);

    let mut hunks = Vec::new();
    let (mut added, mut changed, mut removed) = (0u32, 0u32, 0u32);
    for h in diff.hunks() {
        let old_count = h.before.end - h.before.start;
        let new_count = h.after.end - h.after.start;
        if old_count == 0 {
            added += new_count;
        } else if new_count == 0 {
            removed += old_count;
        } else {
            changed += old_count.max(new_count);
        }
        hunks.push(GitHunk {
            // Unified-diff headers are 1-based; imara's ranges are 0-based line indices.
            // Match `@@ -old_start,old_count +new_start,new_count @@`. The zero-count
            // side's start is the line BEFORE the hunk, printed as its 0-based index —
            // `git diff -U0` shows `@@ -0,0 +1 @@` for an insertion at the top of the
            // file and `@@ -3,0 +4 @@` for one after line 3, never `-1,0` / `-4,0`.
            old_start: if old_count == 0 {
                h.before.start
            } else {
                h.before.start + 1
            },
            old_count,
            new_start: if new_count == 0 {
                h.after.start
            } else {
                h.after.start + 1
            },
            new_count,
        });
    }
    GitValue::Diff {
        added,
        changed,
        removed,
        hunks,
        ignored: false,
        untracked: false,
        notice: None,
        binary: false,
    }
}

/// Whether `e` is an untracked (`??`) or ignored (`!!`) entry.
fn is_untracked_or_ignored(e: &GitStatusEntry) -> bool {
    (e.index == "?" && e.worktree == "?") || (e.index == "!" && e.worktree == "!")
}

/// Turn one gix status item into a porcelain-`XY` [`GitStatusEntry`], or `None` for an
/// item that carries no path change we model. Each item fills at most one column (the
/// other stays `" "`, unmodified) — except an untracked path, which porcelain spells
/// `??` in BOTH columns; [`status`] folds the two halves of a path back together.
fn status_entry(item: &gix::status::Item) -> Option<GitStatusEntry> {
    use gix::status::Item;
    match item {
        // A worktree change (unstaged / untracked): the second (`worktree`) column.
        // Untracked is porcelain's `??` and ignored is `!!` — BOTH columns, not a lone
        // worktree letter, which is neither the porcelain code nor a status letter any
        // consumer can read; an unmerged path fills both columns too.
        Item::IndexWorktree(change) => {
            let (path, index, worktree, orig_path) = index_worktree_change(change)?;
            Some(GitStatusEntry {
                path,
                index,
                worktree,
                orig_path,
                mtime: None,
                kind: None,
            })
        }
        // A staged change (index vs HEAD): the first (`index`) column.
        Item::TreeIndex(change) => {
            let (path, index, orig_path) = tree_index_change(change)?;
            Some(GitStatusEntry {
                path,
                index,
                worktree: " ".into(),
                orig_path,
                mtime: None,
                kind: None,
            })
        }
    }
}

/// The `(path, index letter, worktree letter, orig_path)` for an unstaged / untracked
/// change. The index column is `" "` except where porcelain fills both from this one
/// item: an untracked `??`, an ignored `!!`, and an unmerged path's `XY`. `orig_path`
/// is empty unless the change is a rewrite (rename / copy).
fn index_worktree_change(
    change: &gix::status::index_worktree::Item,
) -> Option<(String, String, String, String)> {
    use gix::status::index_worktree::Item;
    use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};
    match change {
        Item::Modification {
            rela_path, status, ..
        } => {
            let letter = match status {
                EntryStatus::Change(Change::Removed) => "D",
                EntryStatus::Change(Change::Modification { .. }) => "M",
                EntryStatus::Change(Change::Type { .. }) => "T",
                EntryStatus::Change(Change::SubmoduleModification(_)) => "M",
                EntryStatus::Conflict { summary, .. } => {
                    // Both columns, git's `XY` for each stage combination.
                    use gix::status::plumbing::index_as_worktree::Conflict;
                    let (x, y) = match summary {
                        Conflict::BothDeleted => ("D", "D"),
                        Conflict::AddedByUs => ("A", "U"),
                        Conflict::DeletedByThem => ("U", "D"),
                        Conflict::AddedByThem => ("U", "A"),
                        Conflict::DeletedByUs => ("D", "U"),
                        Conflict::BothAdded => ("A", "A"),
                        Conflict::BothModified => ("U", "U"),
                    };
                    return Some((rela_path.to_string(), x.into(), y.into(), String::new()));
                }
                EntryStatus::IntentToAdd => "A",
                EntryStatus::NeedsUpdate(_) => return None,
            };
            Some((
                rela_path.to_string(),
                " ".into(),
                letter.into(),
                String::new(),
            ))
        }
        // A dirwalk hit: untracked by default, and — when `status` asked for it —
        // ignored. Both are spelled by their porcelain letter here and doubled into the
        // index column by the caller. A path we can't classify is dropped rather than
        // mis-spelled as untracked: `Pruned`/`Tracked` are walk bookkeeping, not a status.
        Item::DirectoryContents { entry, .. } => {
            let letter = match entry.status {
                gix::dir::entry::Status::Untracked => "?",
                gix::dir::entry::Status::Ignored(_) => "!",
                _ => return None,
            };
            // Porcelain doubles the letter: `??` / `!!`.
            Some((
                entry.rela_path.to_string(),
                letter.into(),
                letter.into(),
                String::new(),
            ))
        }
        // A rewrite is reported against its DESTINATION (`dirwalk_entry.rela_path` is
        // where the content now lives), carrying the source as `orig_path`. Detection
        // is enabled by `index_worktree_rewrites` in [`status`]; without it gix cannot
        // tell a rename from an untracked file, so this arm never fired and a renamed
        // file read as an untracked one.
        Item::Rewrite {
            source,
            dirwalk_entry,
            copy,
            ..
        } => Some((
            dirwalk_entry.rela_path.to_string(),
            " ".into(),
            if *copy { "C".into() } else { "R".into() },
            source.rela_path().to_string(),
        )),
    }
}

/// The `(path, index-column letter, orig_path)` for a staged change (index vs HEAD
/// tree). `orig_path` is empty unless the change is a rewrite (rename / copy).
fn tree_index_change(change: &gix::diff::index::Change) -> Option<(String, String, String)> {
    use gix::diff::index::Change;
    match change {
        Change::Addition { location, .. } => {
            Some((location.to_string(), "A".into(), String::new()))
        }
        Change::Deletion { location, .. } => {
            Some((location.to_string(), "D".into(), String::new()))
        }
        Change::Modification { location, .. } => {
            Some((location.to_string(), "M".into(), String::new()))
        }
        Change::Rewrite {
            location,
            source_location,
            copy,
            ..
        } => Some((
            location.to_string(),
            if *copy { "C".into() } else { "R".into() },
            source_location.to_string(),
        )),
    }
}
