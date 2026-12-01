# Git views from the SourceGit code view, in bemtvi-git

Status: phases 1-5 done; release pending (2026-11-27)

## Goal

The SourceGit port's code view (`~/work/sourcegit/mitsuami/codeview/editor/pack/sourcegit/start/`)
ships seven plugins. Its git views are more polished than bemtvi-diff, which was an
experiment. This plan moves their behaviour into **bemtvi-git**, which becomes bemtvi's only
git plugin, and deprecates bemtvi-diff.

What comes over:

1. **A diff view** (from sourcegit-diff): unified and side-by-side layouts of the same lines,
   context collapsed into `⋯ N unchanged lines` rows with a toggle for every line, syntax
   colours for both versions, a stronger tint on the change under the cursor, hunk
   navigation and position, and the place kept per file.
2. **A merge-conflict view** (from sourcegit-conflict): ours and theirs over the result, each
   conflict resolved or not, with undo; `]c`/`[c` visit only the open ones; the active
   conflict is tinted across the panes.
3. **Blame** (from sourcegit-blame): the file with a gutter heading on each run of one
   commit's lines, the commit under the cursor lit up, and keys to see that commit's change
   or blame the file before it.
4. **A file at a revision** (from sourcegit-file): read-only, with its filetype.

## Ground rules

- **Nothing writes the repository.** gix is not yet trusted for writes here, so staging,
  unstaging, discarding to the index and committing are out. Every new `btv.git` op is a
  read.
- **Editing a buffer is not a repository write.** Resolving a conflict edits the
  conflicted file's buffer, as typing would; the user saves it and runs `git add`
  themselves. The plugin never saves for them.
- The SourceGit plugins render what an app hands them and send events back over
  `btv.host`. Here there is no app: every piece of data comes from `btv.git`, and every
  event becomes a local action.
- Conflict keys stay vim-fugitive style: `co`, `ct`, `cb`, plus `cB` (both, theirs first)
  and `cu` (undo).
- Every view binds its keys in `n`, `helix` and `modeless` (and `x` where a selection
  matters), and puts its actions in a right-click menu group (`btv.contextmenu.groups`),
  as the SourceGit plugins do.
- Every new op works in all three worlds (native, daemon, browser), proven by the daemon
  tests and `verify-git-op.mjs`.

## Not ported

| From | What | Why |
|---|---|---|
| sourcegit-diff | stage / unstage / discard a change (`gs`/`gu`/`gx`) | writes the index or the worktree |
| sourcegit-message | the commit message buffer | committing writes the repo |
| sourcegit-diff | the "right-click to stage" hint float | it advertises staging |
| sourcegit-settings | the app's preferences | app glue |
| sourcegit-grammars | install a missing grammar on first sight | not git; could become its own core feature |

## What exists, and the gaps

- `btv.git.show(file, rev)` reads a blob. It resolves `"<rev>:<rel>"`, so `rev = ":2"`
  should already read the index's stage 2 (`:2:<rel>`) and `rev = ""` stage 0 (`:<rel>`),
  if gix's rev-parse handles those forms. Unverified.
- `btv.git.diff_file` gives hunk ranges (`old_start/old_count/new_start/new_count`), not
  lines. With the base text from `show` and the new text from the buffer, the hunks are
  enough to build the full line list a diff view needs (kind, text, old and new numbers)
  in O(N), once per diff shown, not per keystroke.
- Intra-line spans: bemtvi-diff's `diff.inline(a, b)` is a pure-Lua character diff with a
  cell cap. It moves into bemtvi-git with its specs; the rest of bemtvi-diff's LCS engine
  is not needed, since git does the line diff.
- No blame op, and no op that reads a commit's metadata.
- gix 0.89 has a `blame` feature (`gix-blame`), not enabled in the workspace.
- The picker's actions are a fixed native set (`btv.picker.actions`); whether a source
  can add its own (to open a diff from `:GitChanges`) needs checking.

## Phases

### Phase 1: core reads (done)

Done as planned. `show` reads the index as it was: `rev = ":2"` is `:2:<rel>`, so no
`opts.stage` was needed. Blame returns `text` too (gix hands back the blamed blob), so the
view needs no second `show`.


- `btv.git.blame(file, { rev })` returns a promise of `{ lines = { { sha, line, orig_line,
  author, time, summary, file } } }`, one entry per line, with `file` the path at that
  commit (renames). It's computed off the editor tick via `gix-blame`. Enable the `blame`
  feature and accept any new license in `licenses/about.toml`.
- `btv.git.commit(dir, rev)` returns a promise of `{ sha, parents, author, email, time,
  summary, message }`. Blame's `<CR>` needs the parent to diff against.
- Verify `show` with `:N:` stages, and test it: stage 0 and the three stages of a conflict.
  If gix doesn't take the forms, add an explicit `opts.stage`.
- Tests: `crates/bemtvi-server/tests/git.rs`, the daemon leg and `verify-git-op.mjs`.
  Blame cases: a file edited over several commits, a rename, an uncommitted change (the
  "not committed yet" lines), and a rev that doesn't resolve (fails loud).

### Phase 2: the diff view, `:GitDiff` (done)

Done, with three changes to the plan. The core gained `btv.git.show(file, rev, {
merge_base })`, because a diff against the merge base needs that version's text. The
picker gained a generic alternate action, `confirm_alt` on `<C-o>`, calling a source's
`alt(item, layer)`: a source had no way to add its own confirm, and that is a core gap,
not a plugin's. The position (`change 2/5`) goes to the message line, as there is no
toolbar. The panes open in a new tab, so `q` puts the layout back.


Port sourcegit-diff's model and view into `lua/bemtvi-git/diff/`.

- `:GitDiff [file]` diffs the file (default: the current buffer, unsaved text included)
  against the diff base (`git.base`, `git.merge_base`). `require("bemtvi-git").diff(spec)`
  takes `{ file, buf?, rev?, merge_base?, old_rev? }` for the other callers (blame,
  picker).
- Line list from `diff_file` hunks + `show` + the buffer; intra-line spans from the ported
  `inline`.
- Layouts: unified (one pane, both numbers in the gutter) and side by side (old | new, with
  filler rows). `context` lines around each change with gap rows, and a toggle to show
  every line. Switching rebuilds from the lines already in hand. Keys and options are
  settled in the phase.
- Syntax: each version parsed whole with `btv.treesitter.highlight` and copied onto its
  rows, capped by `max_colored_bytes`.
- Current-change tint across panes; `]c`/`[c`/`[C`/`]C`; position shown on the statusline
  or the winbar (decided in the phase).
- Pane sync with sourcegit's echo memory: a pane remembers the scroll it was just given, so
  the delayed `WinScrolled` echo can't undo a later wheel notch. The cursor column syncs
  too.
- The view refreshes when the source buffer changes (debounced) or is written. `q` closes
  every pane and restores the layout.
- From `:GitChanges`: a key that opens the diff instead of the file. This needs a
  source-level picker action, or the gap is closed in the core picker.

### Phase 3: the conflict view, `:GitConflict` (done)

Done, with one change: the sides come from the markers alone, not the index stages. The
markers give every line of both sides with the common lines between them, which is what
three aligned panes need; stage 2 and 3 are whole files that git has already merged the
clean hunks into, so they wouldn't line up with the result. It also works in a file git
didn't write (a patch's `.rej` turned into markers, a non-git merge tool). The pane sync
moved to `sync.lua`, shared with the diff view, and `<C-o>` on a conflicted file in
`:GitChanges` opens this view.


- Opens on a buffer with conflict markers: ours | theirs over the result, aligned row for
  row. Regions come from the markers in the buffer (bemtvi-diff's parser, diff3 style
  included). The full sides come from index stages 2 and 3 when present.
- `co`/`ct`/`cb`/`cB` replace the region in the buffer, and `cu` puts the markers back.
  A region knows whether it's resolved; a choice on a resolved one says to undo it first.
- `]c`/`[c` visit open conflicts only; the active one is tinted in every pane; a
  right-click menu group holds the choices.
- When the last conflict is resolved, say so. Saving and `git add` stay the user's job.

### Phase 4: blame and show, `:GitBlame` and `:GitShow` (done)

Done as planned, with no core change: blame's `commits` carry each commit's parents,
so `btv.git.commit` wasn't needed by the view after all (it stays, as a general read).
`gb` on the commit that created the file says there is nothing before it, rather than
failing to blame a path that didn't exist.


- `:GitBlame [file]`: the file at `HEAD` (or a rev) in a read-only view, with
  `gutter_text` headings (sha, author fitted by display width, time) on each run of a
  commit's lines. The commit's other lines are lit up, recomputed only when the commit
  under the cursor changes.
- `<CR>` opens `:GitDiff` of that commit's change to the file (parent → commit, at the
  file's path in that commit); `gb` re-blames at the commit's parent.
- `:GitShow [rev:]path`: a file at a revision, read-only, with its filetype; the place is
  kept per revision.

### Phase 5: deprecate bemtvi-diff (done)

Done, with one leftover: the web demo (`crates/bemtvi-edithost/build-plugins.sh`,
`web/demo-seed/init.lua` and its `shapes.py` conflict sample) still bundles bemtvi-diff
at its pinned commit. It runs serverless, where `btv.git` has no engine, and it pins
plugins by commit, so moving it to bemtvi-git waits for bemtvi-git's release; the pinned
bemtvi-diff keeps working until then. In the first-party catalogue bemtvi-git takes
bemtvi-diff's row.


- Remove it from `_default_recommended` (`prelude/plugins.lua`),
  `docs/recommended-plugins.md`, `book/src/guide/recommended-plugins.md`,
  `docs/first-party-plugins.md` and the web demo seed (`demo-seed/init.lua`).
- Comments in core code that cite bemtvi-diff as the example (`effects.rs`,
  `windows.rs`, `editor/mod.rs`, `tests/key_pending.rs`, `tests/git.rs`) are reworded to
  cite bemtvi-git.
- The bemtvi-diff repo gets a deprecation note in its README pointing to bemtvi-git.
  Pushing that and archiving the repo are David's call.

### Final step: release (only when David says the plugin is finished)

The step already in `2026-11-25-git-changes.md`: tag bemtvi-git, pin it in
`_default_recommended`, document it.

## Decided

- Buffer edits are fine (conflict resolution edits the conflicted file's buffer).
- No "reset this hunk" key: not planned.
- All phases run back to back, one commit each.
