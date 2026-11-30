-- btv.git — a promise-always git API (docs/plans/2026-07-24-native-git-gix.md).
-- Part of the pure-Lua `btv.*` prelude (see runtime.rs); the Lua half over the
-- `btv._git_op` Rust bridge in install.rs, backed natively by the `gix` engine in the
-- `bemtvi-git` crate. Loaded AFTER promise.lua — every op builds on `btv.promise`.
--
-- Shape mirrors `btv.fs`: one-shot ops return a PROMISE of the result; there are NO
-- callbacks. A failed op REJECTS with a `{ code, message }` table — `code` a short
-- stable hint (`ENOREPO` / `ENOENT` / `EGIT`):
--
--   btv.async(function()
--     local h = btv.await(btv.git.head(btv.buf.name(0)))         -- { branch, detached, sha }
--     local ok, err = pcall(btv.await, btv.git.discover(dir))   -- err.code == "ENOREPO" / …
--   end)()
--
-- The bridge runs each op OFF the editor tick (`btv._git_op` queues a LoopOp::Git and
-- returns immediately, so the promise stays pending and SETTLES ON A LATER TICK): the
-- event-loop actor runs it on its blocking pool natively, the daemon `git_op` leg runs
-- it daemon-side (a daemon / web session — git runs where the files are). A serverless
-- web session with no daemon REJECTS loud (there is no in-browser git engine).
--
-- `btv.git_local.*` is the LOCAL-always twin (the git sibling of `btv.fs_local` /
-- `btv.run_local`): its ops act on the client machine's disk even in a daemon session.
-- The plugin manager (`btv.plugins`) uses it — its repos live on the local disk that
-- plugins load from.

btv.git = btv.git or {}
btv.git_local = btv.git_local or {}

-- Queue an off-tick git op described by `job` ({ op = "<name>", … }) via `bridge`
-- (`btv._git_op` or `btv._local_git_op`) and return a pending promise. A callback id is
-- registered in `btv._cb_fns`; the server fires `btv._run_cb(id, false, err, value)` when
-- the op settles — `err` the { code, message } table (then `value` nil) on failure,
-- else `err` nil with the resolved value.
--
-- A relative path in `path` / `file` / `dir` is resolved here, against the editor's
-- working directory at the moment of the call: the op runs later on another thread (or
-- on the daemon), where the process directory is not the editor's to rely on. A buffer
-- opened as `bemtvi README.md` is named `README.md`.
local PATH_FIELDS = { "path", "file", "dir" }
local function run_git(bridge, job)
  for _, key in ipairs(PATH_FIELDS) do
    local v = job[key]
    if type(v) == "string" and v ~= "" and not btv.utils.is_absolute(v) then
      job[key] = btv.fname.modify(v, ":p")
    end
  end
  return btv.promise.new(function(resolve, reject)
    local id = btv._next_cb_id()
    btv._cb_fns[id] = function(err, value)
      if err ~= nil then
        reject(err)
      else
        resolve(value)
      end
    end
    btv._bridge(id, function()
      bridge(job, id)
    end)
  end)
end

-- The `notice` strings already shown this session: a skipped filter driver is reported
-- once, not on every statusline refresh or every edit.
local told = {}

-- Show a result's `notice` the first time it is seen, and pass the result on.
local function tell_notice(r)
  if r.notice and not told[r.notice] then
    told[r.notice] = true
    btv.notify(r.notice, btv.log.levels.WARN)
  end
  return r
end

-- Build the two parallel surfaces (`btv.git` over `btv._git_op`, `btv.git_local` over
-- `btv._local_git_op`) from one verb table, so the twins never drift.
local function define(surface, bridge)
  -- `discover(path)` -> promise of { root, git_dir, prefix }. `path` is any path
  -- inside the repo. Replaces `rev-parse --show-toplevel / --absolute-git-dir /
  -- --show-prefix`. Rejects (`ENOREPO`) when `path` is not inside a repository.
  function surface.discover(path)
    return run_git(bridge, { op = "discover", path = path })
  end

  -- `head(path)` -> promise of { branch, detached, sha }. `branch` is nil on a
  -- detached HEAD (`detached` then true); `sha` is the full resolved commit oid (empty
  -- on an unborn HEAD). Replaces `rev-parse --abbrev-ref HEAD`.
  function surface.head(path)
    return run_git(bridge, { op = "head", path = path })
  end

  -- `show(file, rev)` -> promise of the RAW bytes of `file` (an absolute path) as it
  -- was at `rev` (e.g. `"HEAD"`). Replaces `git show HEAD:<rel>`, but you pass the
  -- plain file path — the repo-relative path is computed for you (symlink-safe).
  -- Rejects (`ENOENT`) when the file has no version at `rev` (new / untracked file).
  --
  -- `rev` can name the index too: `":2"` reads `:2:<file>`, so a conflicted file's base,
  -- ours and theirs are `":1"`, `":2"` and `":3"`, and `""` is a clean file's staged
  -- version. `opts.merge_base = true` reads the file at the merge base of `rev` and
  -- `HEAD` instead, the base `diff_file` and `status` compare against with the same
  -- option.
  function surface.show(file, rev, opts)
    opts = opts or {}
    return run_git(bridge, {
      op = "show",
      file = file,
      rev = rev or "HEAD",
      merge_base = opts.merge_base == true,
    })
  end

  -- `diff_file(path, file, opts)` -> promise of
  -- `{ added, changed, removed, hunks, ignored, untracked, binary }` for `file` against its blob at
  -- `opts.rev`, each hunk `{ old_start, old_count, new_start, new_count }`. Replaces
  -- `git diff -U0 -- <file>` plus hunk parsing.
  -- `path` locates the repo (any path inside it); `file` is the file to diff.
  --
  -- ```
  -- opts.rev          the base revision, default "HEAD" (a branch, tag, sha, "origin/main")
  -- opts.merge_base   compare against the merge base of rev and HEAD instead of rev
  -- opts.text         the new side, instead of the file on disk (a buffer's unsaved text)
  -- opts.buf          the new side is this buffer (0 = the current one), as a write of it
  --                   would save it: unsaved edits, its line endings, its file encoding
  -- ```
  --
  -- `opts.buf` is the way to diff a buffer: the editor builds the bytes from the buffer
  -- itself, so the caller does not copy the whole text into Lua on every edit, and a
  -- buffer in another encoding (latin1, a BOM) compares in that encoding. It rejects
  -- (`EINVAL`) for a buffer that does not exist. Give `opts.buf` or `opts.text`, not
  -- both.
  --
  -- The result also carries `ignored`: true when the file is git-ignored (untracked
  -- and excluded by the ignore rules, itself or through a directory), so a caller can
  -- leave such a file alone rather than show it as all additions. `untracked` is true
  -- when the file is neither in the index nor ignored (`git status`'s `??`); the two are
  -- never both set. A staged new file is tracked, though it too diffs as all additions.
  --
  -- A path inside a `.git` directory (the repository's own or a nested one's, such as
  -- `.git/COMMIT_EDITMSG`) is not part of the worktree: it rejects (`ENOREPO`), as a
  -- file outside any repository does. `show` and `blame` reject it the same way.
  --
  -- Binary content is not diffed by line, as in `git diff`: when the two sides differ
  -- and either is binary, `binary` is true, `hunks` is empty and the counts are 0
  -- (git's "Binary files differ"); identical binary sides are a plain empty diff. The
  -- `diff` attribute decides first (`-diff` or the `binary` macro make a file binary,
  -- `diff` makes it text); otherwise a side is binary when its first 8000 bytes hold a
  -- NUL, or when it is larger than `core.bigFileThreshold` (512 MiB by default), which
  -- is then compared by size and hash without being loaded. A path on disk that is not
  -- a regular file (a directory, a FIFO, a device) rejects (`EIO`).
  --
  -- A file with no version at `rev` diffs as all additions. A `rev` that does not
  -- resolve rejects (`ENOENT`) naming it, except `HEAD` in a repository with no commits
  -- yet, which is an empty base.
  --
  -- The new side is converted the way `git diff` converts a worktree file before
  -- comparing: `core.autocrlf` and the `eol`/`text` attributes, `ident`, and
  -- `working-tree-encoding`. A file's external filter driver (`filter=<name>` with a
  -- `filter.<name>.clean` command, as git-lfs and git-crypt use) runs on the file read
  -- from disk, but NOT on `opts.text`: that would start the driver on every edit, and
  -- git-lfs would store a copy of the text in the repository each time. Such a text is
  -- compared unfiltered, which differs from git, and the result then carries `notice`
  -- saying so. An untrusted repository's drivers never run (see `status`), and the
  -- notice says that instead. Each distinct notice is also shown once per session with
  -- `btv.notify` at `WARN`.
  function surface.diff_file(path, file, opts)
    opts = opts or {}
    if opts.text ~= nil and type(opts.text) ~= "string" then
      error("btv.git.diff_file: opts.text must be a string", 2)
    end
    local buf = opts.buf
    if buf ~= nil then
      if type(buf) ~= "number" then
        error("btv.git.diff_file: opts.buf must be a buffer number", 2)
      end
      if opts.text ~= nil then
        error("btv.git.diff_file: give opts.buf or text, not both", 2)
      end
      if buf == 0 then
        buf = btv.buf.current()
      end
    end
    return run_git(bridge, {
      op = "diff_file",
      path = path,
      file = file,
      rev = opts.rev,
      merge_base = opts.merge_base == true,
      text = opts.text,
      buf = buf,
    }):next(tell_notice)
  end

  -- `status(path, opts)` -> promise of `{ dirty, entries }` in `git status --porcelain`
  -- XY terms. Each entry is `{ path, index, worktree, orig_path }`:
  --
  -- ```
  -- path       repo-relative path of the changed file
  -- index      the staged (index-vs-HEAD) column, one letter
  -- worktree   the unstaged (worktree-vs-index) column, one letter
  -- orig_path  where the content came from, for a rename/copy; "" otherwise
  -- ```
  --
  -- A column is `" "` when the file is unmodified in it. There is ONE entry per path:
  -- a file that is staged and then edited again arrives once with both columns set
  -- (porcelain's `MM`), never as two entries carrying one column each. An untracked
  -- file is porcelain's `??` — both columns. The one exception is git's own: a staged
  -- deletion of a file still on disk (`git rm --cached`) is two entries, `D ` and
  -- `??`, as `git status --porcelain` lists it.
  --
  -- An unmerged path (a conflict) carries git's two letters for it: `UU` both
  -- modified, `AA` both added, `DD` both deleted, `AU`/`UA` added by us/them, `DU`/`UD`
  -- deleted by us/them.
  --
  -- Unlike `git status`, an unstaged rename IS detected: it reads `R` on the
  -- destination with `orig_path` set, where git prints a deletion plus an untracked
  -- file.
  --
  -- `opts.ignored` (default `false`) additionally reports git-**ignored** paths as
  -- porcelain's `!!` — both columns — like `git status --porcelain --ignored`. It is
  -- opt-in because the default walk PRUNES ignored directories, which is what keeps a
  -- status over a repo with a large `target/` fast; asked for, the walk must descend
  -- into them. A wholly-ignored directory collapses to ONE entry naming the directory
  -- (`target`, not its 50k files), exactly like a collapsed untracked directory — so a
  -- consumer resolves directory-ness from its own model and matches descendants by path
  -- prefix:
  --
  -- ```lua
  -- local st = btv.await(btv.git.status(root, { ignored = true }))
  -- for _, e in ipairs(st.entries) do
  --   if e.index == "!" then ignored[e.path] = true end   -- a file OR a directory
  -- end
  -- ```
  --
  -- `opts.untracked` is `"normal"` (the default: a wholly-untracked directory is ONE
  -- entry naming the directory, like `git status`) or `"all"` (every untracked file on
  -- its own, like `git status -uall`). Any other value fails loud.
  --
  -- `opts.mtime = true` adds two fields to each untracked (`??`) entry, read with one
  -- `lstat` per entry inside the same off-tick op, so a picker listing thousands of new
  -- files need not stat each one itself: `mtime`, the modification time in seconds
  -- since the Unix epoch (a float), and `type`, one of `"file"`, `"directory"` (a
  -- collapsed untracked directory), `"link"` (the link itself, not its target) or
  -- `"other"`. Both are `nil` on every other entry, and on an untracked one that was
  -- deleted between the walk and the stat.
  --
  -- `opts.rev` (default `"HEAD"`) is the revision the index column compares against, so
  -- `{ rev = "origin/main" }` reports every path that differs from that branch, whether
  -- the difference is committed, staged or only in the worktree. The worktree column
  -- still compares against the index. A `rev` that does not resolve rejects (`ENOENT`).
  --
  -- `opts.merge_base = true` compares against the merge base of `rev` and `HEAD` instead
  -- of `rev` itself, the base `git diff origin/main...` uses: commits that landed on
  -- `origin/main` after the current branch forked off it do not show up as changes. No
  -- common ancestor rejects (`ENOENT`). `diff_file` takes the same option.
  --
  -- A repository that is not trusted — owned by another user and not listed in
  -- `safe.directory`, git's rule — has its own config ignored, so the filter drivers
  -- it defines (`filter.<name>.clean` and friends) do not run and files are compared
  -- unfiltered. The result then carries `notice`, a message naming the repository and
  -- the skipped drivers, and the first such notice per repository is also shown with
  -- `btv.notify` at `WARN`.
  function surface.status(path, opts)
    opts = opts or {}
    local untracked = opts.untracked or "normal"
    if untracked ~= "normal" and untracked ~= "all" then
      error(
        "btv.git.status: opts.untracked must be 'normal' or 'all', got " .. tostring(untracked),
        2
      )
    end
    return run_git(bridge, {
      op = "status",
      path = path,
      ignored = opts.ignored == true,
      untracked_all = untracked == "all",
      rev = opts.rev,
      merge_base = opts.merge_base == true,
      mtime = opts.mtime == true,
    }):next(tell_notice)
  end

  -- `blame(file, opts)` -> promise of `{ text, entries, commits }`: who last changed
  -- each line of `file` (an absolute path) as it is at `opts.rev` (default `"HEAD"`).
  --
  -- ```
  -- text      the file's bytes at the revision (the lines the entries number)
  -- entries   runs of lines from one commit, in order, covering every line once:
  --           { start, count, orig_start, sha, file, previous_file }
  -- commits   each named commit's metadata, keyed by sha (see `commit`)
  -- ```
  --
  -- `start` is the run's first line (1-based) in `text`, `orig_start` where those lines
  -- started in the commit that wrote them, and `file` the repo-relative path there,
  -- which differs from the blamed one across a rename (renames are followed).
  -- `previous_file` is where that file was in the commit's first parent (git's
  -- porcelain `previous`), the path to blame or show at `commits[sha].parents[1]`: it
  -- differs from `file` when the commit renamed it, and is `nil` when the commit added
  -- the file (or has no parent). Only committed content is blamed: the worktree and a
  -- buffer's unsaved edits are not.
  -- Rejects (`ENOENT`) when the file has no version at the revision or the revision
  -- does not resolve.
  function surface.blame(file, opts)
    opts = opts or {}
    return run_git(bridge, { op = "blame", file = file, rev = opts.rev })
  end

  -- `commit(path, rev)` -> promise of a commit's metadata. `path` is any path inside the
  -- repo, and `rev` anything that resolves to a commit (a sha, a branch, `"HEAD~2"`).
  --
  -- ```
  -- sha       the full oid
  -- parents   the parents' full oids, in order (empty for a root commit)
  -- author    the author's name
  -- email     the author's email
  -- time      the author time, in seconds since the Unix epoch
  -- summary   the message's first line
  -- message   the whole message
  -- ```
  --
  -- Rejects (`ENOENT`) when `rev` does not resolve to a commit.
  function surface.commit(path, rev)
    return run_git(bridge, { op = "commit", path = path, rev = rev or "HEAD" })
  end

  -- ----- mutation / network verbs (plugin-manager backing) -----

  -- `clone(url, dir, opts)` -> promise of the created `dir`. `opts.depth` makes it a
  -- shallow clone (`1` = only the tip commit); `opts.branch` checks out a named branch
  -- or tag instead of the remote default. Replaces `git clone`. (git's
  -- `--filter=blob:none` has no `gix` analog — a shallow `depth` supplies the same
  -- speed-up.) Rejects (`EGIT`) on any clone/fetch failure.
  function surface.clone(url, dir, opts)
    opts = opts or {}
    return run_git(bridge, {
      op = "clone",
      url = url,
      dir = dir,
      depth = opts.depth,
      branch = opts.branch,
    })
  end

  -- `checkout(dir, rev, opts)` -> promise resolving nil. Checks out `rev` in the repo at
  -- `dir`, updating the worktree to match. Two modes:
  --
  -- ```lua
  -- btv.git.checkout(dir, sha, { detach = true })  -- git checkout --detach <sha>
  -- btv.git.checkout(dir, "main")                  -- git checkout main
  -- ```
  --
  -- With `opts.detach` the `rev` is any revision (a sha, tag, or ref) and HEAD is left
  -- pointing straight at that commit — how an exact pin is applied. Without it, `rev`
  -- names a BRANCH and HEAD stays symbolic on it; a branch that exists only as a
  -- remote-tracking ref (the usual case for anything but the default branch of a fresh
  -- clone) is created locally from it first, as `git checkout <branch>` does.
  --
  -- Attaching is what makes a detached checkout movable again: `pull` fast-forwards the
  -- current *branch*, so it rejects outright while HEAD names a bare commit. Rejects
  -- (`ENOENT`) when an attach target is neither a local nor a remote-tracking branch.
  function surface.checkout(dir, rev, opts)
    opts = opts or {}
    return run_git(bridge, { op = "checkout", dir = dir, rev = rev, detach = opts.detach })
  end

  -- `fetch(dir, opts)` -> promise resolving nil. Fetches the repo's remote, updating the
  -- remote-tracking refs and leaving HEAD and the worktree alone — the half of `pull`
  -- that touches no working state. Replaces `git fetch`.
  --
  -- `opts.unshallow` drops a shallow clone's boundary (`git fetch --unshallow`), so
  -- history a `depth = 1` clone omitted becomes reachable. That is the prerequisite for
  -- checking out an arbitrary older revision *in place* — without it, a shallow clone
  -- simply does not contain the commit and the checkout rejects. A no-op on a repo that
  -- was never shallow.
  function surface.fetch(dir, opts)
    opts = opts or {}
    return run_git(bridge, { op = "fetch", dir = dir, unshallow = opts.unshallow })
  end

  -- `pull(dir)` -> promise of { updated, sha }. Fetches the repo's remote and
  -- **fast-forwards only** the current branch (rejecting `ENOTFF` on a divergence,
  -- never merging). `updated` is false when already current. Replaces `git pull
  -- --ff-only`.
  function surface.pull(dir)
    return run_git(bridge, { op = "pull", dir = dir })
  end

  -- `submodule_update(dir, opts)` -> promise resolving nil. Clones-if-missing
  -- (`opts.init`) and checks out every submodule to its recorded commit,
  -- `opts.recursive`-ly into nested ones. Replaces `git submodule update --init
  -- --recursive`.
  function surface.submodule_update(dir, opts)
    opts = opts or {}
    return run_git(
      bridge,
      { op = "submodule_update", dir = dir, init = opts.init, recursive = opts.recursive }
    )
  end
end

define(btv.git, btv._git_op)
define(btv.git_local, btv._local_git_op)
