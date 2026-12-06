# Language features

This chapter covers what bemtvi knows about the language of a file: how it
decides the filetype, tree-sitter highlighting and the other features a grammar
drives, language servers (LSP), and diagnostics. Highlighting, indentation,
folds and text objects come from tree-sitter, in the editor itself. Completion,
go-to-definition, rename and the rest come from a language server you install
and enable.

## Filetype

Every buffer has a filetype, `btv.bo.filetype` (`'filetype'`), decided when the
file is read: from its name, a path pattern, or its extension. The filetype picks
the tree-sitter grammar and which language servers start. bemtvi does not guess
from content where the name is ambiguous (`.h`, `.m`, `.pl`); a config answers
those with [`btv.filetype.detect`](../api/btv.filetype.md). See
[Files and buffers](files.md) for the details.

## Tree-sitter highlighting

bemtvi has no regex syntax files. Highlighting is tree-sitter only, and it runs
in the editor: a buffer is parsed incrementally as you type, and the highlights
come from the language's `highlights` query.

A buffer is highlighted when two things hold:

- a grammar for its filetype is installed, and
- `btv.bo.ts_highlight` ([`'ts_highlight'`](../reference/options.md#ts_highlight))
  is on. It is on by default in every buffer.

`:set nots_highlight` (or `btv.bo.ts_highlight = false`) turns highlighting off
for the current buffer and leaves the filetype alone. To highlight a buffer whose
name gives no filetype, a scratch buffer or a `.txt` holding code, set both:

```lua
btv.bo.filetype = "rust"
btv.bo.ts_highlight = true
```

### Getting grammars

The native editor ships no grammars. You install each language once with
[`:TSInstall`](../reference/ex-commands.md#TSInstall):

```vim
:TSInstall rust lua     " install these languages
:TSInstall              " install the grammar for the current file
:TSUpdate rust          " reinstall
:TSInstallInfo          " list what's installed, with its queries and where it lives
```

An install brings the parser and its queries: highlights, injections, indents,
folds and text objects. It needs no toolchain of your own. If you already use
nvim-treesitter in neovim, bemtvi also reads the grammars in neovim's data
directory (`site/parser/`), without writing to it, so those languages work with
no `:TSInstall`.

The browser editor can't compile grammars, so it installs prebuilt ones, and it
bundles a few (rust, lua, json, javascript, typescript, python, markdown) for
offline use.

[Installing treesitter grammars](treesitter-install.md) explains where grammars
come from, following an upstream ref (`:TSInstall lua@HEAD`), installing from a
GitHub repository, and the browser build.
[`btv.treesitter.installed()`](../api/btv.treesitter.md) lists the installed
languages from Lua.

### Injections

A language embedded in another is highlighted in its own grammar when the outer
language's `injections` query names it: a fenced code block in markdown, a
`<script>` in HTML, a code example in a help file. The injected language needs
its own grammar installed.

### Changing a query

Queries are looked up on the runtimepath, as in neovim. A file at
`queries/<lang>/<name>.scm` in your config directory (or any runtimepath
directory, `after/` included) customizes that language's query:

- A file that starts with the line `;; extends` is **added** to the installed
  query. Use this to add a pattern or two.
- A file without it **replaces** the installed query.

```scheme
;; extends
; after/queries/rust/textobjects.scm: a closure counts as a function for vif/vaf
(closure_expression) @function.outer
```

`<name>` is `highlights`, `injections`, `indents`, `folds` or `textobjects`.
[`btv.treesitter.set_query()`](../api/btv.treesitter.md) sets a query from Lua
for the rest of the session.

### Indentation, text objects and folds

The same grammar drives three more features:

- **Indentation.** When the grammar has an `indents` query, a new line gets
  tree-sitter's indent. `'autoindent'` and `'smartindent'` apply only where
  tree-sitter has no answer. See [Indentation](indentation.md).
- **Text objects.** `if`/`af` (function), `ia`/`aa` (argument), `ic`/`ac`
  (comment) and `it`/`at` (type) select by syntax, after an operator or in
  Visual mode: `daf`, `vic`, `c2if`. See [Text objects](text-objects.md).
- **Folds.** Set `'foldexpr'` to the tree-sitter fold source and folds follow the
  `folds` query:

  ```lua
  btv.bo.foldmethod = "expr"
  btv.bo.foldexpr = "v:lua.btv.treesitter.foldexpr()"
  ```

  See [Folding](folding.md).

## Language servers

bemtvi has a built-in LSP client. You configure a server with
[`btv.lsp.config`](../api/btv.lsp.md) and turn it on with `btv.lsp.enable`. When
you open a file whose filetype the server lists, bemtvi finds the project root,
starts the server (one per server and root) and attaches the buffer.

```lua
btv.lsp.config("rust_analyzer", {
  cmd = { "rust-analyzer" },
  filetypes = { "rust" },
  root_markers = { "Cargo.toml", ".git" },
})
btv.lsp.enable("rust_analyzer")
```

- `root_markers` are names to look for, walking up from the file. The nearest
  directory holding any of them is the root. A list of lists sets priorities:
  with `{ { "package-lock.json" }, { ".git" } }` a lockfile anywhere above wins
  over a nearer `.git`. With no root found, the server runs without one, and
  every rootless file shares that one server. `workspace_required = true` skips
  such a file instead.
- Calls to `btv.lsp.config` for the same name merge, so a later call overrides
  only the keys it names. `btv.lsp.config("*", { … })` sets defaults every server
  inherits, such as an `on_attach`.
- `priority` ranks servers on one buffer when several answer the same request.
- `btv.lsp.enable` can run before or after the config, and an enable later in the
  session attaches buffers already open.

You rarely write `cmd` and `filetypes` yourself. bemtvi reads a server's base
config from `lsp/<name>.lua` on the runtimepath, and the
[bemtvi-lspconfig](https://github.com/bemtvi/bemtvi-lspconfig) plugin supplies
those files for about 400 servers. With it installed, enabling is one line:

```lua
btv.plugins({ { "bemtvi/bemtvi-lspconfig" } })
btv.lsp.enable({ "lua_ls", "gopls", "rust_analyzer" })
```

The plugin configures servers; it doesn't install them. A server whose binary is
missing fails with an error rather than doing nothing.

`btv.lsp.restart(name)` restarts a running server with the config in force now,
for a setting the server reads only at startup. `btv.lsp.stop(name)` shuts it
down, and `btv.lsp.disable(name)` keeps it from starting for new buffers.

In a remote session, language servers run on the daemon, beside the files. For
the browser, see [The browser editor](browser-editor.md).

### What you get

Once a server attaches, these work in the buffer, each where the server supports
it:

| Feature | How |
| --- | --- |
| Completion | Server items join the completion popup. See [Completion and snippets](completion.md). |
| Hover | `K` shows the documentation for the symbol under the cursor in a float, with markdown rendered. |
| Signature help | `<C-k>` in Insert mode shows the signature of the call you're typing. |
| Definition, declaration | `gd`, `gD`. One result jumps; several open the [picker](picker.md). |
| Type definition, implementation | `btv.lsp.type_definition()`, `btv.lsp.implementation()`, or the ex commands below. |
| References | `gr` lists them in the picker. |
| Rename | `btv.lsp.rename()` or `:LspRename`. With no new name, it prompts with the current one filled in. |
| Code actions | `btv.lsp.code_action()` or `:LspCodeAction` opens a menu of fixes and refactors; picking one applies it. |
| Formatting | `btv.lsp.format()` or `:LspFormat` formats the buffer. |
| Symbols | `btv.lsp.document_symbol()` lists the file's symbols in the picker; `btv.lsp.workspace_symbol()` searches the project. |
| Semantic tokens | On by default: the server's token types color over tree-sitter's. |
| Inlay hints | Off by default. `btv.lsp.inlay_hint.enable(true)` turns them on for the current buffer. |
| Progress | `btv.lsp.progress()` and the `LspProgress` event report a server's background work, such as indexing. The core draws none of it; a statusline plugin such as bemtvi-line shows it. |
| Folds | `foldexpr` set to `v:lua.btv.lsp.foldexpr()` folds from the server's folding ranges. |

When a buffer has several servers, hover, references, symbols and code actions
ask all of them and merge the answers. Rename and formatting use one server, the
highest `priority` among those that can. Every verb takes `{ name = "…" }` to ask
one server only, and the ex commands take the server name as an argument
(`:LspHover pyright`).

Signature help opens only on `<C-k>` until you opt in to showing it as you type a
call:

```lua
btv.lsp.signature_help_autotrigger(true)
```

A code action is asked about a range. From a Visual-mode mapping that calls
`btv.lsp.code_action()`, the selection is the range, which is what the refactor
actions (extract, inline) need. `:'<,'>LspCodeAction` acts on the addressed
whole lines.

```lua
btv.keymap.set({ "n", "v" }, "<Leader>ca", function() btv.lsp.code_action() end)
```

To format on save, return the format promise from a `BufWritePre` handler. The
write waits for it, so the formatted text is what's saved:

```lua
btv.on("BufWritePre", { pattern = "*.rs" }, function()
  return btv.lsp.format()
end)
```

To turn inlay hints on for every buffer a server attaches to:

```lua
btv.on("LspAttach", function(ev)
  btv.lsp.inlay_hint.enable(true, { bufnr = ev.buf })
end)
```

### Keys

bemtvi maps these keys in a buffer when its first server attaches, and removes
them when the last one leaves, so a buffer without a server has none of them.
bemtvi has no vim `gd`/`gD` (go to local declaration) and no `'keywordprg'` for
`K`: without a server, these keys do nothing.

| Mode | Key | Does |
| --- | --- | --- |
| Normal | `gd` | Go to definition |
| Normal | `gD` | Go to declaration |
| Normal | `gr` | Find references |
| Normal | `K` | Hover documentation |
| Insert | `<C-k>` | Signature help |

They are defaults, so your own mapping of the same key wins. The rest have no
built-in key. bemtvi-lspconfig's `setup({ keymaps = true })` adds neovim's set:
`grn` rename, `gra` code action, `grr` references, `gri` implementation, `grt`
type definition, `gO` document symbols, and `<Leader>ls` workspace symbols,
`<Leader>lf` format, `<Leader>lh` toggle inlay hints. The right-click
[context menu](context-menu.md) also lists the LSP verbs.

### Commands

| Command | Does |
| --- | --- |
| [`:LspInfo`](../reference/ex-commands.md#LspInfo) | List the servers attached to the buffer and every running server, with the log path |
| [`:LspDefinition`](../reference/ex-commands.md#LspDefinition) | Go to definition |
| [`:LspDeclaration`](../reference/ex-commands.md#LspDeclaration) | Go to declaration |
| [`:LspTypeDefinition`](../reference/ex-commands.md#LspTypeDefinition) | Go to the type's definition |
| [`:LspImplementation`](../reference/ex-commands.md#LspImplementation) | Go to implementation |
| [`:LspReferences`](../reference/ex-commands.md#LspReferences) | List references |
| [`:LspHover`](../reference/ex-commands.md#LspHover) | Show hover documentation |
| [`:LspSignatureHelp`](../reference/ex-commands.md#LspSignatureHelp) | Show signature help |
| [`:LspRename [name]`](../reference/ex-commands.md#LspRename) | Rename the symbol under the cursor |
| [`:[range]LspCodeAction`](../reference/ex-commands.md#LspCodeAction) | Choose a code action |
| [`:LspFormat`](../reference/ex-commands.md#LspFormat) | Format the buffer |
| [`:LspDiagnostics`](../reference/ex-commands.md#LspDiagnostics) | Put the buffer's diagnostics in the location list |

Every command but `:LspInfo` and `:LspDiagnostics` takes an optional server
name as its last argument. bemtvi-lspconfig adds
`:LspStart`, `:LspStop`, `:LspRestart` and `:LspLog`.

LSP behavior that differs from neovim is listed under
[approximations and missing features](../reference/differences.md#approximations-and-missing-features).

## Diagnostics

Errors and warnings from a language server, or from a plugin that publishes them
with [`btv.diagnostic.set`](../api/btv.diagnostic.md), show three ways:

- **Signs** in the sign column: `E`, `W`, `I`, `H` by severity. On by default.
- **Underline** under the flagged text. On by default.
- **Virtual text**: the message at the end of the line. Off by default.

`btv.diagnostic.config` turns each on or off and sets the sign letters:

```lua
btv.diagnostic.config({
  virtual_text = true,
  signs = { text = { [btv.diagnostic.severity.ERROR] = "✗" } },
})
```

Only `signs`, `underline`, `virtual_text` and `update_in_insert` have an effect;
any other key is stored and warns once that nothing reads it.

### Moving between diagnostics

| Key | Does |
| --- | --- |
| `]d` / `[d` | Next / previous diagnostic, any severity |
| `]e` / `[e` | Next / previous error |
| `<C-w>d`, `<C-w><C-d>` | Open the cursor line's diagnostics in full in a `[Diagnostics]` window |

The motions wrap around the ends of the buffer. `<C-w>d` shows every diagnostic
on the line, wherever the cursor sits on it, with the whole message, which
virtual text may cut short. On a clean line it says "No diagnostics on this
line". These keys are built in and need no server; `]e` and `[e` are bemtvi's,
not neovim's.

### While you type

A language server re-checks the file after every change, so while you type,
diagnostics would flicker over code you haven't finished. bemtvi holds an update
that arrives in Insert mode until you stop typing for 3 seconds, and applies it at
once when you leave Insert mode. `update_in_insert` takes the delay in
milliseconds, as well as neovim's two booleans:

```lua
btv.diagnostic.config({ update_in_insert = 1000 })  -- apply after 1s without typing
btv.diagnostic.config({ update_in_insert = true })   -- apply every update at once
btv.diagnostic.config({ update_in_insert = false })  -- wait for InsertLeave
```

Held updates are not lost: the newest one is kept. A diagnostic already shown
stays on the text it flags as you edit around it.

### Lists

`:LspDiagnostics` fills the current window's location list with the buffer's
diagnostics; `<CR>` on a row jumps to it. From Lua,
`btv.diagnostic.setloclist()` does the same and `btv.diagnostic.setqflist()`
puts every buffer's diagnostics in the quickfix list. Both take a `severity`
filter. See [Quickfix and location lists](lists.md).
