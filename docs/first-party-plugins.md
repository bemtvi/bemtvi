# First-party plugins

The surest way to learn the `btv.*` API is to read code that already ships on it.
bemtvi is its own plugin API's first and most demanding consumer: its first-party
plugins use the **same public `btv.*` surface a third party would**, with no
privileged access. That makes them honest reference implementations — if a
behavior can be built in one of these, it can be built in yours.

They live in their own repositories under
[`github.com/bemtvi`](https://github.com/bemtvi) and are each installable
with the [built-in manager](plugin-authoring.md):

```lua
btv.plugins({
  { "bemtvi/bemtvi-lspconfig",
    config = function() require("bemtvi-lspconfig").setup({}) end },
})
```

## The catalogue

Each is paired below with the neovim plugin it echoes and the `btv.*` surfaces
worth studying it for.

| Plugin | What it is | Read it to learn |
| ------ | ---------- | ---------------- |
| [**bemtvi-lspconfig**](https://github.com/bemtvi/bemtvi-lspconfig) | Ready-made language-server configs (port of `nvim-lspconfig`) | The smallest, most data-driven plugin: curated config tables driven onto `btv.lsp.config` / `btv.lsp.enable`, inlay hints, and the LSP buffer verbs — no neovim compat layer. Start here. |
| [**bemtvi-tree**](https://github.com/bemtvi/bemtvi-tree) | Dockable file explorer — the official tree (sibling of `nvim-tree`) | A read-only `btv.view` surface, docking via `btv.layer.main` / `btv.open`, async filesystem walks with a per-directory watch (`btv.fs` + `btv.async` / `btv.await`), and glyphs / guides / git signs painted as extmarks. |
| [**bemtvi-line**](https://github.com/bemtvi/bemtvi-line) | Lualine-style statusline (sections `a`–`z`, themes, powerline separators) | Composing a rich statusline from `btv.statusline` components, recolour-by-mode themes (`btv.mode` + `btv.hl.define`), branch and diff counts read off the tick through the native `btv.git` and cached per file, LSP progress from `btv.lsp.progress`, buffer options through `btv.bo`, and refresh on a `btv.timer`. |
| [**bemtvi-keys-helper**](https://github.com/bemtvi/bemtvi-keys-helper) | Live popup of the keys that can follow what you've typed (a which-key) | Subscribing to the pending-key *oracle* (`btv.on_key_pending`) instead of intercepting input, rendering a popup with `btv.component`, debounce (`btv.utils.debounce`), and width-aware layout (`btv.str.displaywidth`). No blocking key reads. |
| [**bemtvi-dap**](https://github.com/bemtvi/bemtvi-dap) | Debug Adapter Protocol client (sibling of `nvim-dap`) | The richest example: a Content-Length-framed JSON protocol over the duplex `btv.process` primitive, breakpoint / stopped signs as extmarks, a scopes-and-stack sidebar plus REPL on read-only `btv.view` docks, and cross-tick scheduling (`btv.on_next_tick`). |
| [**bemtvi-git**](https://github.com/bemtvi/bemtvi-git) | Git: changed files, change marks, and diff, conflict and blame views | Promise-only `btv.git` reads, a picker source with an alternate action (`alt`), a `btv.decor` provider over cached hunks, plugin options a workspace overrides (`btv.option.define` + `btv.wso`), and read-only `btv.view` panes kept in lockstep through `WinScrolled` + `btv.win.set_topline` / `set_cursor`. |
| [**bemtvi-md-table**](https://github.com/bemtvi/bemtvi-md-table) | Markdown tables drawn as aligned grids while you type | Painting without editing: a `btv.decor` provider pads cells with inline virtual text and, under `'wrap'`, replaces a row with a wrapped grid (`virt_lines_replace`), fitted to the window width the provider's `ctx` reports. Plugin options with workspace overrides (`btv.option.define` + `btv.wso`), widths from `btv.str.displaywidth`. |
| [**bemtvi-snippets**](https://github.com/bemtvi/bemtvi-snippets) | Snippet engine + VSCode-format collections such as friendly-snippets | A completion source (`btv.complete.source`) with choice menus (`btv.complete.choice`), buffer edits through `btv.buf.set_text`, placeholders selected with `btv.win.select_range`, and regex transforms with `btv.regex`. |
| [**bemtvi-markdown-preview**](https://github.com/bemtvi/bemtvi-markdown-preview) | Live markdown preview in the browser | Serving pages from the editor's own HTTP mount (`btv.http.mount`) instead of binding a port, so it works in every session kind, and opening them with `btv.ui.open`. |
| [**bemtvi-efmls-configs**](https://github.com/bemtvi/bemtvi-efmls-configs) | ~150 linter and formatter presets for `efm-langserver` (port of `efmls-configs-nvim`) | Presets as `btv.async` factories that resolve their tool's binary with `btv.fs.exists` while building its command (on the daemon's machine in a remote session), and one efm server restarted with `btv.lsp.restart` whenever opening a filetype changes its languages map. |
| [**bemtvi-workspaces**](https://github.com/bemtvi/bemtvi-workspaces) | Per-project config as a committable `.bemtvi/config.json` | Configuration as data, never code: JSON decoded with `btv.json` and applied through `btv.lsp.enable`, `btv.o` and keymaps, located by `btv.workspace.dir`. |
| [**bemtvi-remotes**](https://github.com/bemtvi/bemtvi-remotes) | `:connect` to `ssh://` and `container://` remotes | Registering a connector (`btv.connect.register`), provisioning with the local-side `btv.run_local` / `btv.fs_local` / `btv.http.fetch_local` while a session may already be remote, and moving the window onto the remote's daemon (`btv.session.reconnect`). |
| [**catppuccin-bemtvi**](https://github.com/bemtvi/catppuccin-bemtvi) | The Catppuccin colorscheme, four flavours | A colorscheme as a plugin: `colors/` files found on the runtimepath, groups defined directly with `btv.hl.define`, no compile step. |
| [**bemtvi-editorconfig**](https://github.com/bemtvi/bemtvi-editorconfig) | `.editorconfig` support (port of neovim's built-in `editorconfig.lua`) | The smallest *behavioral* plugin: an async upward directory walk on `btv.fs` inside `btv.async` / `btv.await` (`btv.utils.ancestors` + `btv.fname.modify`), option application through `btv.bo[bufnr]`, and a whole feature driven by four `btv.on` autocmds — including live reload off `BufWritePost`. |

Every one ships its own integration-test suite (most run a real server over the
black-box harness, exactly as [Testing plugins](plugin-testing.md) describes) —
those tests double as worked, runnable usage examples for the surfaces above.

## Bundled in the editor

Plugins that ship *inside* bemtvi and load by default — also pure `btv.*`, and
browsable in this repository under
[`crates/bemtvi-lua/src/prelude/`](../crates/bemtvi-lua/src/prelude):

- [`plugins.lua`](../crates/bemtvi-lua/src/prelude/plugins.lua) +
  [`plugins_ui.lua`](../crates/bemtvi-lua/src/prelude/plugins_ui.lua) — the
  `btv.plugins` package manager and its dashboard: declarative specs, async `git`
  over `btv.process`, lazy-loading on command/event/filetype/keys, and a full
  floating UI.
- [`help.lua`](../crates/bemtvi-lua/src/prelude/help.lua) — `:help`: a navigable
  read-only `btv.view` split, a tag index merged across the runtimepath
  (`btv.runtime_file`), files read with the promise `btv.fs` API, extmark highlighting
  with tree-sitter tokens in code blocks, and topic search as a `btv.picker` source.
  It was the `bemtvi-help` plugin until it moved in.

## See also

- [Recommended plugins](recommended-plugins.md) — the same plugins from the *user's*
  side: what bemtvi offers on first run, what each gives you, and how to pick a subset.
- [Writing plugins](plugin-authoring.md) — the authoring guide these implement.
- [Testing plugins](plugin-testing.md) — how their test suites are structured.
- [The btv.* model](btv-model.md) — the five rules they all obey; the **btv.\* API
  Reference** chapter lists every surface named above.
