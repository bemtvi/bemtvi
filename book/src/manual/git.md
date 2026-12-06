# Git

bemtvi reads git repositories itself, with no `git` program needed. This chapter
covers that built-in engine, [`btv.git`](../api/btv.git.md), what the editor uses
it for, and the plugins that build a git interface on it. The commands you'd use
day to day (changed files, diffs, blame, change marks in the gutter) come from the
[bemtvi-git](https://github.com/bemtvi/bemtvi-git) plugin, which documents them.

## The engine

`btv.git` is a Lua API over a git implementation compiled into the editor (the
`gix` library). It reads the repository directly, so it works on a machine with no
`git` installed and never starts a process. Every call returns a promise and runs
off the editor thread, so a large repository never freezes the editor.

```lua
btv.async(function()
  local head = btv.await(btv.git.head(btv.buf.name(0)))
  btv.notify(head.branch or ("detached at " .. head.sha:sub(1, 8)))
end)()
```

A path passed to `btv.git` can be any file or directory inside the repository. A
relative path is taken against the editor's working directory. A path outside any
repository rejects with `code = "ENOREPO"`.

What it reads:

| Function | Answers |
| --- | --- |
| `btv.git.discover(path)` | The repository's root, its git directory, and the path's place in it |
| `btv.git.head(path)` | The current branch (or a detached HEAD) and its commit |
| `btv.git.status(path, opts)` | Every changed, staged and untracked file, in `git status --porcelain` terms, against `HEAD` or any revision |
| `btv.git.diff_file(path, file, opts)` | A file's changed hunks and line counts against a revision, from the file on disk, from a string, or from a buffer's unsaved text |
| `btv.git.show(file, rev)` | A file's contents at a revision, or at a stage of the index (a conflict's base, ours, theirs) |
| `btv.git.blame(file, opts)` | Which commit last changed each line, following renames |
| `btv.git.commit(path, rev)` | A commit's author, date, parents and message |

`status`, `diff_file` and `show` take `merge_base = true` to compare against the
point where your branch forked from a revision, so `{ rev = "origin/main",
merge_base = true }` shows only your branch's own changes. `diff_file` and
`status` convert files the way `git diff` does (line endings, `.gitattributes`,
filter drivers such as git-lfs). A repository owned by another user and not listed
in `safe.directory` has its own config ignored, as git does, and bemtvi warns once
that its filter drivers were skipped.

It also writes, for the plugin manager's needs: `clone`, `fetch`, `pull`
(fast-forward only), `checkout` and `submodule_update`. There is no verb to stage,
commit or push.

The [API page](../api/btv.git.md) has every option and result field.

## Where the editor uses it

The plugin manager ([`btv.plugins`](../api/btv.plugins.md), `:PluginSync`) clones,
updates and pins plugins with it, which is why installing plugins needs no `git`
program.

The core shows no git information of its own: the built-in statusline has no
branch segment and the gutter no change marks. Those come from plugins (below),
or from your own config through `btv.git` and a
[statusline segment](../api/btv.statusline.md).

The `files_git` and `live_grep_git` pickers are a separate matter: they respect
`.gitignore` through `rg`, and fall back to the `git` program when `rg` is
missing. See [The picker](picker.md).

## Remote sessions

In a session connected to a daemon, `btv.git` runs on the daemon, where the files
are, so it describes the repository you're editing.
[`btv.git_local`](../api/btv.git_local.md) has the same functions but always acts
on the local machine; the plugin manager uses it because plugins load from the
local disk. A plugin showing the state of the files you edit uses `btv.git`.

In the browser with no daemon there is no git engine: every `btv.git` call
rejects.

## Plugins

- **[bemtvi-git](https://github.com/bemtvi/bemtvi-git)** is the git interface: a
  picker of changed files (`:GitChanges`), every changed file's diff in one view
  (`:GitDiffAll`), a file's diff unified or side by side (`:GitDiff`), a vimdiff-style
  split that follows your edits (`:GitDiffSplit`), a conflict resolver
  (`:GitConflict`), blame (`:GitBlame`), and added, changed and removed lines marked
  in the gutter, with `]c`/`[c` to move between them. It compares against `HEAD`
  by default, or a base you choose per workspace, such as `origin/main`.
- **[bemtvi-line](https://github.com/bemtvi/bemtvi-line)**, a statusline, shows
  the branch and the file's added, changed and removed line counts.
- **[bemtvi-tree](https://github.com/bemtvi/bemtvi-tree)**, a file tree, colors
  each entry by its git status and marks directories that contain changes.
- **[bemtvi-diff](https://github.com/bemtvi/bemtvi-diff)**, a side-by-side diff
  viewer, is deprecated: its views live on in bemtvi-git.

bemtvi-git, bemtvi-line and bemtvi-tree read the repository through `btv.git`, so
they work in a remote session too.
