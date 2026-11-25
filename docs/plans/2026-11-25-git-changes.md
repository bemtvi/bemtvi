# Git changes: a changed-files picker and per-buffer hunk marks

Status: phases 1-4 done; release pending (2026-11-25)

## Goal

A plugin, `bemtvi-git` (`~/work/bemtvi-plugins/bemtvi-git`), whose first features show
what changed against a **diff base**:

1. **A `git_changed` picker.** Every changed file (staged, unstaged, deleted, renamed)
   first, then every untracked file, the untracked ones ordered by modification time,
   newest first. Untracked files are listed one by one, never collapsed into their
   directory.
2. **Hunk marks in every buffer.** Added, changed and removed lines, drawn as a gutter
   sign **and** as a full-width line background. The marks follow the buffer as you
   type (the unsaved text is what gets diffed), not just the file on disk.

The diff base is a revision, `HEAD` by default. It is a **workspace option**: a workspace
can set it to `origin/main` and have both the picker and the marks compare against that
branch, while other sessions keep `HEAD`.

## What exists, and the gaps

- `btv.git.status(path, opts)` gives porcelain `XY` entries, but untracked directories
  collapse to one entry (gix's default `UntrackedFiles::Collapsed`), and it always
  compares against `HEAD`. gix's status platform has both knobs we need:
  `untracked_files(UntrackedFiles::Files)` and `head_tree(tree_id)`.
- `btv.git.diff_file(path, file)` diffs the **on-disk** file against the `HEAD` blob,
  with imara-diff off the editor tick (daemon-side in a remote session). It cannot see
  unsaved buffer text and cannot take another revision.
- `btv.fs.stat` gives `mtime`, which is all the untracked ordering needs.
- `btv.wso` overrides only core global options (`wso_canon` in `state.lua`,
  `option_meta` in the core). A plugin has no way to own a setting a workspace can
  override and persist.
- Gutter signs (`sign_text`) and full-width backgrounds (`line_hl_group`, the line_bg
  layer) are extmark keys already; `btv.decor.provider` paints per viewport.

## Phases

### Phase 1 — core: `btv.git` takes a revision and lists untracked files (done)

- `btv.git.status(path, { untracked = "all", rev = "<rev>" })`:
  - `untracked = "all"` lists each untracked file (`UntrackedFiles::Files`); the default
    stays collapsed, so the file tree is unaffected.
  - `rev` resolves to a tree and becomes the index column's base (`head_tree`). The
    index column then reads "index vs `rev`", the worktree column is unchanged. Default
    `HEAD`. An unresolvable `rev` rejects `ENOENT` naming the revision.
- `btv.git.diff_file(path, file, { rev = "<rev>", text = "<content>" })`:
  - `rev` picks the base blob (default `HEAD`); a file absent at `rev` diffs as all
    additions, as today.
  - `text` replaces the on-disk bytes as the new side, so a caller can diff the unsaved
    buffer. It crosses the daemon `git_op` leg like every other field.
- Wire the new fields through `gitwire.rs` / `ops.rs` / both prelude surfaces
  (`btv.git` and `btv.git_local`), document them, and cover them in the server git
  tests: untracked files inside a new directory are listed individually; `rev` against
  a second commit moves the index column; `text` diffs content that is not on disk;
  a bad `rev` rejects loud.

### Phase 2 — core: merge base, and plugin-defined options a workspace can override (done)

- `merge_base = true` on both `btv.git.status` and `btv.git.diff_file` compares against
  the merge base of `rev` and `HEAD` (what `git diff origin/main...` uses), so commits
  that landed on the base branch after the fork do not read as reverse changes. No
  common ancestor rejects `ENOENT`.

- `btv.option.define(name, { type = "string"|"number"|"boolean", default = …, desc = …,
  on_change = fn(value) })`. `name` must be namespaced with a dot (`"git.base"`),
  so it can never collide with a core option and core `:set` stays strict.
- `btv.o[name]` reads the effective value (workspace override, else the global value,
  else the default) and writes the global value; `btv.wso[name]` sets / clears the
  workspace override. Both validate the type and fail loud on an undefined name.
- The override rides the existing `WorkspaceOptions` map, so it persists in the workspace
  shada and is mirrored by the same push. The core stores a dotted key without
  `option_meta` validation (the Lua side owns the schema) and leaves it out of
  `recompute_effective_options`.
- `on_change` fires whenever the effective value changes: a global write, a workspace
  set / clear, and the override restored at load.
- Tests: the override wins over the global value; clearing reverts; it survives a
  workspace shada round-trip; type and undefined-name errors; `on_change` fires once per
  real change.

### Phase 3 — plugin: scaffold and the `git_changed` picker (done)

- New repo with the usual layout (`plugin/`, `lua/bemtvi-git/`, `test/`, `doc/`).
- `setup(opts)` defines `git.base` (default `HEAD`) and `git.merge_base`
  (default `false`).
- `btv.picker.source{ name = "git_changed", preview = "file" }`: one `btv.git.status`
  call with `untracked = "all"` and the base; tracked changes first, keeping status
  order; untracked files `btv.fs.stat`-ed in parallel and sorted by `mtime` descending.
  Rows carry the porcelain letters as a `tag` and a theme-derived `hl`. A deleted file
  is listed but cannot open; confirming it says so.
- `:GitChanges` opens it. Specs drive a real repo built in a temp dir.

### Phase 4a — core: `FocusGained` / `FocusLost` (done)

A commit or checkout made in another terminal moves the base under every buffer. Rather
than watch the repository, the marks refresh when the editor gets the focus back. The
client reports focus changes with `btv_ui_focus(gained)`, and the server fires the two
autocmds on a change: the TUI turns on terminal focus reporting (`CSI ? 1004 h`, reset on
exit and in the signal restore sequence), the GPU client reports its host's focus, and the
web page its window's `focus` / `blur`.

### Phase 4 — plugin: hunk marks in every buffer (done)

- Per buffer, a debounced `btv.git.diff_file(…, { rev = base, text = buffer })` on
  read, edit, write, `BufEnter`, `FocusGained` and base change; stale replies dropped by
  generation.
- A `btv.decor.provider` paints the visible rows from the cached hunks: added lines,
  changed lines, and a removed-lines marker on the line below the deletion (the line
  above at the end of the buffer). Each kind gets a sign and a line background, from
  `GitChangesAdd` / `GitChangesChange` / `GitChangesDelete` groups derived with
  `btv.hl.palette()` / `btv.hl.fallback()`.
- Non-file buffers (`buftype ~= ""`) and files outside a repo get no marks.
- The plugin's `examples/` config with its own spec, and its `doc/` page.

### Final step — release and recommend (once the plugin is finished)

Only after the plugin is declared ready:

- Tag the release in `bemtvi-git` (a signed annotated tag, as the other plugins do) and
  push it.
- Add it to `M._default_recommended` in `prelude/plugins.lua`, pinned to that tag. It
  ships a `plugin/` file, so the spec needs no `config`. It loads at startup, since the
  change marks have to be there for the first buffer.
- Add it to `docs/recommended-plugins.md`: the table row and a paragraph under
  "Reviewing and debugging", next to bemtvi-diff.
