# Folding

A fold hides a range of lines behind one placeholder row, so you can collapse
the parts of a file you aren't reading. This chapter covers where folds come
from (`'foldmethod'`), the `z` commands that open and close them, the options
that shape them, and how a closed fold looks and behaves.

Folds belong to a window, as in vim: the same buffer can be folded differently
in two windows. A new split starts with a copy of the folds of the window it
was split from.

## Where folds come from

[`'foldmethod'`](../reference/options.md#foldmethod) (`'fdm'`) is buffer-local
and picks the source:

| Value | Folds come from |
| --- | --- |
| `manual` (default) | Folds you create with `zf`. |
| `indent` | Indentation: each `'shiftwidth'` of indent is one level deeper. |
| `marker` | `{{{` and `}}}` markers in the text (see [`'foldmarker'`](#markers)). |
| `expr` | [`'foldexpr'`](#expressions): a Lua expression, or the tree-sitter or LSP folds. |

`syntax` and `diff` are not supported. Setting one reports
`foldmethod=syntax is not supported yet` and leaves the option as it was.

Every method except `manual` computes the folds from the text and recomputes
them as you edit. All of them share the same commands, fold column and
behavior; only where the ranges come from differs.

```lua
btv.bo.foldmethod = "indent"
```

To set a method for every file, set it from a `FileType` event, the way the
[`examples/folds`](https://github.com/bemtvi/bemtvi/blob/main/examples/folds)
demo does.

### Indent

With `foldmethod=indent`, a line's fold level is its indent divided by the
effective `'shiftwidth'` (which follows `'tabstop'` by default, see
[Indentation](indentation.md)). Lines indented one step deeper than their
neighbours form a fold, two steps a fold inside it, and so on.

### Markers

With `foldmethod=marker`, a fold starts at a line containing `{{{` and ends at a
line containing `}}}`. Markers nest. A number right after a marker sets the
level instead: `{{{1` starts a level-1 fold, `{{{2` a level-2 fold inside it.

[`'foldmarker'`](../reference/options.md#foldmarker) (`'fmr'`) sets the pair,
start and end separated by a comma:

```lua
btv.bo.foldmarker = "#region,#endregion"
```

### Expressions

With `foldmethod=expr`, [`'foldexpr'`](../reference/options.md#foldexpr)
(`'fde'`) decides each line's fold level. It takes one of three things.

Tree-sitter folds, from the grammar's `folds.scm`. They fold real syntax
(functions, tables, blocks) and need the language's grammar installed
([Installing treesitter grammars](treesitter-install.md)):

```lua
btv.bo.foldmethod = "expr"
btv.bo.foldexpr = "v:lua.btv.treesitter.foldexpr()"
```

LSP folds, from the language server's `textDocument/foldingRange`, for a buffer
with a server attached:

```lua
btv.bo.foldexpr = "v:lua.btv.lsp.foldexpr()"
```

Both are computed natively. The `v:lua.` prefix and the trailing `()` are
optional, and the neovim spellings `vim.treesitter.foldexpr` and
`vim.lsp.foldexpr` mean the same thing, so a neovim config's line works as is.

Anything else is a Lua expression, evaluated per line with the line's text as
`line` and its number as `lnum`. It returns a level in vim's notation: a number,
`>N` (a level-N fold starts here), `<N` (one ends here), `aN`/`sN` (N deeper or
shallower than the line above), `=` (same as the line above) or `-1`
(undefined):

```lua
btv.bo.foldmethod = "expr"
btv.bo.foldexpr = "line:find('{%s*$') and '>1' or line:find('^%s*}') and '<1' or '='"
```

Set `'foldexpr'` through `btv.bo` rather than `:set`, since an expression
usually has spaces in it. The expression cannot read other lines or editor
state. [Expressions](expressions.md#fold-levels) covers the level notation in
full and what happens when an expression fails.

### Manual folds

With `foldmethod=manual`, you make the folds yourself with `zf`. They follow
the text as you edit: lines added above a fold push it down, and deleting lines
inside one shrinks it. bemtvi saves each file's manual folds in its
[shada](sessions.md) and restores them when you open the file again.

`zf` is meant for `manual`. Under a computed method it creates a fold, but the
next change to the buffer recomputes the folds and drops it.

## Opening and closing folds

| Key | What it does |
| --- | --- |
| `zo` | Open the fold under the cursor. |
| `zc` | Close the fold under the cursor. Again closes the fold around it. |
| `za` | Toggle the fold under the cursor. |
| `zO` | Open the fold under the cursor and every fold inside it. |
| `zC` | Close the fold under the cursor and every fold inside it. |
| `zA` | Toggle recursively: `zO` on a closed fold, else `zC`. |
| `zR` | Open every fold in the window. |
| `zM` | Close every fold in the window. |
| `{count}zr` | Add `{count}` (default 1) to [`'foldlevel'`](../reference/options.md#foldlevel), opening one more level of folds. |
| `{count}zm` | Take `{count}` from `'foldlevel'`, closing one more level. |
| `zX` | Undo every `zo`/`zc` and re-apply `'foldlevel'`, manual folds included. |
| `zx` | `zX`, then open the folds around the cursor line. |
| `zv` | Open the folds that hide the cursor line. |

In Insert mode the folds around the cursor line are drawn open, so a fold marker
you are typing doesn't fold the text away; when you leave Insert mode they show as
they are. Unlike vim, `zR` and `zM` don't change `'foldlevel'`. `{count}zo` opens that many
levels of the folds around the cursor line.

## Creating and deleting folds

| Key | What it does |
| --- | --- |
| `zf{motion}` | Fold the lines the motion covers: `zfap` folds a paragraph, `zf2j` three lines. |
| `{Visual}zf` | Fold the selected lines. |
| `{count}zF` | Fold `{count}` lines from the cursor. |
| `zd` | Delete the fold under the cursor (the lines stay). |
| `zD` | Delete the fold under the cursor and every fold nested in it. |
| `zE` | Delete every fold in the window. |

## Moving between folds

| Key | What it does |
| --- | --- |
| `zj` | Move to the start of the next fold below the cursor. |
| `zk` | Move to the end of the previous fold above the cursor. |
| `{count}[z` | Move to the start of the open fold around the cursor. On that fold's first line, move to the start of the fold around it. |
| `{count}]z` | Move to the end of the open fold around the cursor, or of the one around it. |

## Turning folding off

[`'foldenable'`](../reference/options.md#foldenable) (`'fen'`) is on by default.
With it off, every line shows and closed folds keep their state for when you
turn it back on.

| Key | What it does |
| --- | --- |
| `zn` | Turn folding off (`'nofoldenable'`). |
| `zN` | Turn folding on. |
| `zi` | Toggle it. |

### Not implemented

There are no `:fold`, `:foldopen`, `:foldclose` or `:folddoopen` commands, and no
`'foldopen'`, `'foldclose'` or `'foldtext'` options (for fold text, see
[below](#the-closed-fold-row)).

## Fold options

| Option | Scope | Default | Effect |
| --- | --- | --- | --- |
| [`'foldlevel'`](../reference/options.md#foldlevel) (`'fdl'`) | window | `0` | Computed folds deeper than this start closed. |
| [`'foldnestmax'`](../reference/options.md#foldnestmax) (`'fdn'`) | buffer | `20` | The deepest a computed fold can nest. |
| [`'foldminlines'`](../reference/options.md#foldminlines) (`'fml'`) | buffer | `1` | A fold must cover more lines than this to close. |
| [`'foldcolumn'`](../reference/options.md#foldcolumn) (`'fdc'`) | window | `0` | Width of the fold column. |

`'foldlevel'` applies to computed folds. At `0`, every fold opens closed when
the folds are computed; at `1`, the top level shows and everything nested in it
is closed. `:set foldlevel=N` re-closes the folds to match. Manual folds keep
their own open and closed state, and `'foldlevel'` doesn't touch them.

A fold always covers at least two lines, whatever `'foldminlines'` says.

### The fold column

`:set foldcolumn=1` reserves a column at the left edge of the window that shows
where folds are: `-` on the first line of an open fold, `│` on the rest of its
lines, and `+` on a closed fold. A wider column shows nested folds side by side,
the outermost on the left.

## The closed-fold row

A closed fold draws as one row. By default it reads

```
+--  5 lines: local function setup()
```

that is, the number of lines it hides and the text of its first line without
the leading indent. The same `+--` marks every level.

[`btv.fold.text`](../api/btv.fold.md) replaces it with a Lua expression that
sees the first line as `first`, the line count as `lines` and the first line's
number as `lnum`:

```lua
btv.fold.text([[ first:gsub("%s+$", "") .. "  (" .. lines .. " lines)" ]])
btv.fold.text(nil)   -- back to the built-in row
```

[Expressions](expressions.md#fold-text) has the details. In a `btv.test` spec,
`t:screen()` returns the rows as drawn, placeholder included; `t:lines()` returns
the buffer text, which a fold doesn't change.

## Editing with folds

A closed fold acts like a single line for movement and linewise commands:

- `j` and `k` step over a closed fold in one move.
- `dd`, `yy` and the other linewise operators on a closed fold take every line
  in it. `V` selects all of it.
- `o` on a closed fold opens a line below the fold's last line, `O` above its
  first.

A search that lands inside a closed fold leaves it closed. vim opens it
(`'foldopen'`); in bemtvi press `zv` to see the match.
