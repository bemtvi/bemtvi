# The recommended plugins

bemtvi ships **minimal by design** — the editor core has no bundled plugins. Everything
below is optional, installed only if you say so, and removable with one line in your
config.

On a brand-new setup bemtvi offers this set once, at startup:

```
╭──  Welcome to bemtvi  ────────────────────────────────────────╮
│  bemtvi ships minimal by design — no bundled plugins.         │
│                                                              │
│  Install the recommended set? 11 plugins from github.com/…   │
│                                                              │
│    <CR>    Install all of them                               │
│    c       Customize — see every plugin and pick individually │
│    ?       What's in the set — opens this page in a browser  │
│    <Esc>   Skip — :PluginsWelcome reopens this any time      │
╰──────────────────────────────────────────────────────────────╯
```

- `<CR>` installs the whole set.
- `c` opens the checklist: every plugin with its **exact source**, pre-ticked, untickable
  with `<Space>` (`a` toggles all). Only what stays ticked gets installed.
- `?` opens this page.
- `<Esc>` skips. bemtvi asks **at most once** ever — a marker under the data dir records
  that it asked — but `:PluginsWelcome` reopens the offer whenever you want it, and
  `:Plugins` opens the manager dashboard.

Whatever you accept is written to a managed `lua/plugins.lua` next to your `init.lua`,
as ordinary [`btv.plugins`](plugin-authoring.md) specs. From then on it is **your** config:
edit, extend, or delete any of it by hand.

Each bemtvi plugin in the set is pinned to a release (`tag = "v1.0.0"`), so a fresh setup
gets the version this editor was tested against, not whatever the plugin's default branch
holds that day. `:PluginUpdate` leaves a pinned plugin where it is. To move to a newer
release, change its `tag`. To follow the default branch instead, delete the `tag` line.

## The set

Every one of these is a first-party plugin built on the public `btv.*` API — no
compatibility layer, no privileged access ([The btv.* model](btv-model.md)). Each links to
its own repository, where the full documentation lives; once `bemtvi-help` is installed,
the same docs are in the editor as `:help <plugin-name>`.

| Plugin | What you get | Loaded |
| ------ | ------------ | ------ |
| [bemtvi-line](https://github.com/bemtvi/bemtvi-line) | A lualine-style statusline | at startup |
| [bemtvi-tree](https://github.com/bemtvi/bemtvi-tree) | The file-explorer sidebar | on `<leader>e` |
| [bemtvi-keys-helper](https://github.com/bemtvi/bemtvi-keys-helper) | A which-key popup of what can follow the keys you typed | at startup |
| [bemtvi-help](https://github.com/bemtvi/bemtvi-help) | Vim-style `:help`, including every plugin's own docs | at startup |
| [bemtvi-lspconfig](https://github.com/bemtvi/bemtvi-lspconfig) | Ready-made configs for 407 language servers | at startup |
| [bemtvi-efmls-configs](https://github.com/bemtvi/bemtvi-efmls-configs) | ~150 linters & formatters, via `efm-langserver` | at startup |
| [bemtvi-snippets](https://github.com/bemtvi/bemtvi-snippets) | A snippet engine + the friendly-snippets collection | at startup |
| [bemtvi-editorconfig](https://github.com/bemtvi/bemtvi-editorconfig) | A project's `.editorconfig` applied to its buffers | at startup |
| [bemtvi-git](https://github.com/bemtvi/bemtvi-git) | Changed files, change marks in the gutter, and diff, conflict and blame views | at startup |
| [bemtvi-markdown-preview](https://github.com/bemtvi/bemtvi-markdown-preview) | Live markdown preview in your browser | at startup |
| [bemtvi-dap](https://github.com/bemtvi/bemtvi-dap) | A debugger front end (DAP) | on `<F5>` |

"Loaded" is when the plugin's code actually runs: the lazy ones cost nothing until you
press the key or run the command that triggers them.

The plugins with views of their own (the tree, the help window, git's diff, conflict and
blame views, the debugger's sidebar and REPL) bind their keys for both editing models, so
they work the same in a [modeless](features/modeless.md) session.

### Appearance

The colours need no plugin. bemtvi's own colorscheme, `bemtvi`, is built in and loads by
default in the GUI, the browser and any truecolor terminal; `:colorscheme neutral` switches
to the bundled One Dark. Every scheme neovim ships is built in too, ported to bemtvi:
`habamax`, `retrobox`, `sorbet`, `catppuccin`, `lunaperche`, `morning` and the rest, plus
neovim's own theme as `neovim` and vim's as `vim` (`:colorscheme <Tab>` lists them).
`:colorscheme default` is the same as `:colorscheme bemtvi`. Their authors are credited in
[`runtime/colors/README.md`](https://github.com/bemtvi/bemtvi/blob/main/crates/bemtvi-server/runtime/colors/README.md).
Any scheme a plugin installs is a `:colorscheme` away as well.

**[bemtvi-line](https://github.com/bemtvi/bemtvi-line)** — configure it the way you'd
configure `lualine.nvim`: sections `a`–`z`, a component library (mode, branch, diff,
diagnostics, filename, filetype, progress, location, LSP, …), themes that recolour by
mode, powerline separators. It compiles that config down onto bemtvi's native
`btv.statusline` registry, so the hot path stays in Rust.

### Getting around

**[bemtvi-tree](https://github.com/bemtvi/bemtvi-tree)** — a lazy, watched file tree in a
dock: `<leader>e` toggles it. Full file operations, git status per entry, glob filters,
mouse support, Nerd-Font icons with an ASCII fallback.

**[bemtvi-keys-helper](https://github.com/bemtvi/bemtvi-keys-helper)** — press a prefix
(`<leader>`, `g`, `z`, `<C-w>`) and pause: a popup lists every key that can follow, with
descriptions. It subscribes to bemtvi's pending-key oracle rather than intercepting input,
so it never disturbs the sequence you're typing.

**[bemtvi-help](https://github.com/bemtvi/bemtvi-help)** — `:help {topic}` in a read-only
split, with a fuzzy topic picker on `<leader>fh`. Its tag index is merged across the
runtimepath, which is what makes every other plugin's documentation readable in the
editor: install this one and `:help bemtvi-tree` works.

### Writing code

**[bemtvi-lspconfig](https://github.com/bemtvi/bemtvi-lspconfig)** — curated `btv.lsp`
configs for 407 language servers, driven onto bemtvi's own LSP control surface. It
*configures* servers; it does **not** install them — you still install `gopls`,
`rust-analyzer`, `pyright`, and friends yourself.

**[bemtvi-efmls-configs](https://github.com/bemtvi/bemtvi-efmls-configs)** — presets for
~150 linters and formatters (eslint, stylua, black, luacheck, …) run through
[`efm-langserver`](https://github.com/mattn/efm-langserver), which speaks their output
back over LSP. Installed with `languages = "*defaults"`, so the bundled default tool per
filetype is wired lazily on first open. Needs the `efm-langserver` binary, plus whichever
tools you want it to run.

**[bemtvi-snippets](https://github.com/bemtvi/bemtvi-snippets)** — the LSP snippet grammar
(tabstops, placeholders, choices, mirrors, transforms) with VSCode-format collection
loading. It installs
[friendly-snippets](https://github.com/rafamadriz/friendly-snippets) as a dependency, so
there are snippets for most languages from the start: type a trigger, accept the
completion row with `<C-y>`, jump between tabstops with `<C-j>` / `<C-k>`.

**[bemtvi-editorconfig](https://github.com/bemtvi/bemtvi-editorconfig)** — reads the
`.editorconfig` files above each file you open and applies indentation, line-ending and
charset settings to that buffer. No configuration; switch it off per buffer or globally
with `btv.g.editorconfig = false`.

### Reviewing and debugging

**[bemtvi-git](https://github.com/bemtvi/bemtvi-git)** — git without leaving the editor,
read through bemtvi's native `btv.git` rather than a `git` binary. `:GitChanges` picks from
every changed file, `:GitDiffAll` shows all their diffs in one dock, `:GitDiff` opens a
file's diff unified or side by side, `:GitDiffSplit` edits the buffer beside the file as the
base has it, `:GitConflict` resolves a conflicted file side by side, and `:GitBlame` heads
each change with its commit. Every buffer's added, changed and removed lines are marked in
the gutter as you edit, with `]c` / `[c` to move between them. The set installs it with the
`<leader>g` keys mapped (`gc` changed files, `ga` all diffs, `gd` diff, `gs` split, `gx`
conflicts, `gl` blame). It compares against `HEAD` unless you set a base, per workspace if
you like (`origin/main`, or where you branched from it).

**[bemtvi-markdown-preview](https://github.com/bemtvi/bemtvi-markdown-preview)** —
`:MarkdownPreview` serves your open markdown buffers over the editor's own HTTP mount and
opens them in your browser, re-rendering as you type (no `:w` needed), with highlighted
code fences and mermaid diagrams. Because it's a mount rather than a bound port, it works
the same in the [browser build](browser-editor.md).

**[bemtvi-dap](https://github.com/bemtvi/bemtvi-dap)** — a Debug Adapter Protocol client:
breakpoints (conditional / hit / log), stepping, a scopes-stack-watches sidebar with
inline value editing, a REPL, and multiple concurrent sessions. `<F5>` or
`:DapToggleBreakpoint` loads it. You supply the adapter (debugpy, codelldb, …) and a
configuration per filetype — its README shows both.

## What you still need to install yourself

Plugins configure tools; they don't ship them. Depending on what you accepted:

- **Language servers** for bemtvi-lspconfig (`gopls`, `rust-analyzer`, `lua-language-server`, …).
- **`efm-langserver`** plus the linters/formatters you want, for bemtvi-efmls-configs.
- **Debug adapters** for bemtvi-dap.
- A **Nerd Font** for the tree's file icons (it falls back to ASCII without one).

Everything else — the picker, completion, tree-sitter highlighting, LSP itself,
quickfix, terminals, docks — is already in bemtvi. See
[What bemtvi adds](features.md).

## Changing your mind

The set is not special after installation: it is ordinary spec data in your own
`lua/plugins.lua`.

To drop one, delete its entry from `lua/plugins.lua` and run `:PluginClean` (which
removes the checkouts nothing declares any more). To add anything else, declare it the
same way and run `:PluginSync`:

```lua
btv.plugins({
  { "owner/repo", config = function() require("repo").setup() end },
})
```

- `:Plugins` — the dashboard: what's declared, installed, loaded, or drifted, with
  install / update / sync / restore / clean.
- `:PluginsWelcome` — reopen the offer and re-pick from the recommended set. Note it
  **overwrites** the managed `lua/plugins.lua` with your new choice.

To start from nothing, skip the offer (`<Esc>`) — or, if you're writing a config for
others, register your own set with `btv.plugins.recommend{...}`, which replaces bemtvi's
default one; `btv.plugins.recommend({})` suppresses the offer entirely.

## Beyond the set

Not offered on first run, but first-party and worth knowing about:

- [**bemtvi-workspaces**](https://github.com/bemtvi/bemtvi-workspaces) — per-project editor
  configuration as a committable `.bemtvi/config.json` (language servers, save actions,
  options) instead of hand-written rc Lua. See [Workspaces](features/workspaces.md).
- [**bemtvi-remotes**](https://github.com/bemtvi/bemtvi-remotes) — teaches `:connect` the
  `ssh://` and `container://` schemes, so the filesystem, processes and language servers
  live on a remote while the editing stays local.
- [**bemtvi-md-table**](https://github.com/bemtvi/bemtvi-md-table) — draws markdown
  tables as aligned grids while you type, with the padding as virtual text, so the file
  keeps exactly what you wrote. With `'wrap'` on, a table wider than the window wraps
  inside its columns.
- [**catppuccin-bemtvi**](https://github.com/bemtvi/catppuccin-bemtvi) — the Catppuccin
  theme in its four flavours (`:colorscheme catppuccin-mocha`, …), ported to `btv.*`.

## See also

- [First-party plugins](first-party-plugins.md) — the same plugins read as reference
  implementations: which `btv.*` surfaces each one is worth studying for.
- [Writing plugins](plugin-authoring.md) — the manager's full spec vocabulary
  (lazy triggers, dependencies, pinning, the lockfile) and the authoring guide.
