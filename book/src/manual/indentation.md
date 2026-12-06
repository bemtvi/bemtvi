# Indentation

This chapter covers how wide an indent is and what it is made of (tabs or
spaces), the commands that shift and re-indent lines, how a new line gets its
indent (`'autoindent'`, `'smartindent'`, tree-sitter, `btv.indent.expr`), and how
a file's own style and `.editorconfig` override your settings.

## Width, tabs and spaces

Four buffer-local options decide what an indent looks like:

| Option | Default | Effect |
| --- | --- | --- |
| [`'tabstop'`](../reference/options.md#tabstop) (`'ts'`) | `4` | How many columns a tab character takes. |
| [`'shiftwidth'`](../reference/options.md#shiftwidth) (`'sw'`) | `0` | Columns per indent level for `>>`, `<<` and auto-indent. `0` means "use `'tabstop'`". |
| [`'softtabstop'`](../reference/options.md#softtabstop) (`'sts'`) | `-1` | Columns `<Tab>` and `<BS>` work in while typing. `-1` means "use `'shiftwidth'`". |
| [`'expandtab'`](../reference/options.md#expandtab) (`'et'`) | off | Indent with spaces instead of tab characters. |

These defaults differ from vim's. Because `'shiftwidth'` follows `'tabstop'`
and `'softtabstop'` follows `'shiftwidth'`, one option sets the whole indent
width:

```lua
btv.o.tabstop = 2        -- every indent is 2 columns
btv.o.expandtab = true   -- made of spaces
```

With the defaults, an indent is one tab character drawn four columns wide. Set
`'shiftwidth'` or `'softtabstop'` to a number only when you want them to differ
from `'tabstop'`, for example to keep tabs drawn 8 wide while indenting by 4:

```
:set tabstop=8 shiftwidth=4 softtabstop=4 noexpandtab
```

There, one level is four spaces, two levels a tab, three a tab and four spaces.
With `'noexpandtab'`, bemtvi uses as many tabs as fit and fills the rest with
spaces; with `'expandtab'`, only spaces.

To give one filetype its own width, set the options per buffer:

```lua
btv.on("FileType", { pattern = { "lua", "yaml" } }, function(ev)
  btv.bo[ev.buf].tabstop = 2
  btv.bo[ev.buf].expandtab = true
end)
```

vim's `'smarttab'`, `'shiftround'`, `'cindent'` and `'indentexpr'` options don't
exist (`E518`). bemtvi always has a soft-tab width, so `'smarttab'` has nothing
to add; `btv.indent.expr` takes the place of `'indentexpr'`.

## Typing indentation

In Insert mode `<Tab>` moves to the next multiple of `'softtabstop'` (so, by
default, of `'tabstop'`), inserting a tab, spaces, or both, as `'expandtab'`
says. Over indentation, `<BS>` deletes back to the previous multiple: with
`'expandtab'` and a width of 4, one `<BS>` removes four spaces.

In Insert mode, `<C-t>` and `<C-d>` move the current line's indent to the next or
previous multiple of [`'shiftwidth'`](../reference/options.md#shiftwidth), keeping
the cursor on the same text. Unlike `>>`, they indent a blank line too.

## Shifting lines

| Key | What it does |
| --- | --- |
| `>>` | Indent the line by one `'shiftwidth'`. |
| `<<` | Remove one `'shiftwidth'` of indent. |
| `{count}>>`, `{count}<<` | Shift `{count}` lines starting at the cursor. |
| `>{motion}`, `<{motion}` | Shift the lines the motion covers: `>ip` indents a paragraph. |
| `{Visual}>`, `{Visual}<` | Shift the selected lines; `{Visual}3>` shifts them three levels. |

Shifting is always linewise. Blank lines are left alone. A line shifted left
loses at most one `'shiftwidth'` and stops at column 0; the indent is not
rounded to a multiple of `'shiftwidth'`. `.` repeats a shift. When more lines
move than [`'report'`](../reference/options.md#report) (default `2`), the message
line says how many (`3 lines >ed 1 time`).

There are no `:>` and `:<` ex commands.

## Re-indenting lines

`=` sets each line's indent to what the indent rules say it should be (see
[How a new line gets its indent](#how-a-new-line-gets-its-indent)):

| Key | Re-indents |
| --- | --- |
| `==` | the cursor line (`{count}==`: that many lines) |
| `={motion}` | the lines the motion covers: `=ip`, `=i{` |
| `gg=G` | the whole buffer |
| `{Visual}=` | the selected lines |

The whole run is one undo step, and a run that changes nothing leaves the buffer
unmodified. The cursor ends on the first non-blank of the first line.

`=` clears blank and whitespace-only lines to column 0.
[`'indentemptylines'`](../reference/options.md#indentemptylines) (`'iel'`,
off by default) makes it indent them like any other line. The same option
decides whether a new line's auto-indent survives when you leave the line
without typing on it: off, the line is left truly empty.

With no indent rule active (no grammar, no `btv.indent.expr`, neither
`'autoindent'` nor `'smartindent'`), `=` moves every line to column 0.

There is no `:retab`. To convert a file between tabs and spaces, set
`'expandtab'` the way you want and re-indent with `gg=G`, or substitute:
`:%s/\t/    /g`.

## How a new line gets its indent

When you press `<CR>` in Insert mode or open a line with `o` or `O`, bemtvi
indents the new line. It asks four sources in turn and takes the first answer:

1. **Tree-sitter.** If the buffer's language has a grammar with an
   `indents.scm` query, the syntax tree decides. When the query has no opinion
   about a line, the line copies the indent of the line above. Grammars are
   installed with `:TSInstall` ([Installing treesitter grammars](treesitter-install.md)).
2. **`btv.indent.expr`**, a Lua expression you install, for a filetype with no
   grammar or one whose query gets something wrong.
3. **[`'smartindent'`](../reference/options.md#smartindent)** (`'si'`).
4. **[`'autoindent'`](../reference/options.md#autoindent)** (`'ai'`).

`=` asks the same sources. With none of them active, a new line starts at
column 0, and text you split onto a new line with `<CR>` keeps its own leading
blanks.

### autoindent

`'autoindent'`, off by default, gives a new line the indent of the nearest
non-blank line above it. If you leave the line without typing anything, the
indent is removed again (see `'indentemptylines'` above).

### smartindent

`'smartindent'`, off by default, knows about brackets:

- After a line that ends in `{`, `(` or `[`, the new line is one
  `'shiftwidth'` deeper.
- A line that starts with a closing bracket gets the indent of the line with its
  opening bracket: as you type the bracket, and when `=` reindents the line.
- Otherwise the new line copies the indent above, as `'autoindent'` does, so
  `'smartindent'` doesn't need `'autoindent'` turned on as well.

```
if x {<CR>        →  if x {
                         |
work<CR>}         →  if x {
                         work
                     }
```

[`'autopairs'`](../reference/options.md#autopairs) pairs well with it: typing
`{` inserts the `}` too, and `<CR>` between the two opens an indented block. See
[Insert mode](insert.md). The
[`examples/smart-indent`](https://github.com/bemtvi/bemtvi/blob/main/examples/smart-indent)
demo shows all three options.

### btv.indent.expr

[`btv.indent.expr`](../api/btv.indent.md) installs a Lua expression that
returns a line's indent in columns, or `nil` to let `'smartindent'` and
`'autoindent'` answer:

```lua
btv.indent.expr([[
  line:match("^%s*end") and previndent - sw
    or prev:match("then%s*$") and previndent + sw
    or nil
]])
btv.indent.expr(nil)   -- remove it
```

It sees the line as `line`, the previous non-blank line as `prev`, that line's
indent as `previndent`, the effective `'shiftwidth'` as `sw` and the line number
as `lnum`. It never overrides a tree-sitter answer. An expression that fails is
reported once and removed. [Expressions](expressions.md#indentation) has the
details.

## A file's own style

[`'indentdetect'`](../reference/options.md#indentdetect) is on by default. Each
time bemtvi reads a file, it looks at the file's leading whitespace and sets that
buffer's `'expandtab'` and width to match, so a tab-indented file keeps getting
tabs and a 2-space file keeps getting 2 spaces, whatever your config says. The
width lands on `'tabstop'`, so `'shiftwidth'` and `'softtabstop'` still follow
it. Anything set after the read, by you or by a `FileType` handler, wins over the
detected style. [Indent detection](indent-detection.md) explains the rules; the
[`examples/indent-detect`](https://github.com/bemtvi/bemtvi/blob/main/examples/indent-detect)
demo shows them on three files.

## .editorconfig

bemtvi doesn't read `.editorconfig` files itself. The
[bemtvi-editorconfig](https://github.com/bemtvi/bemtvi-editorconfig) plugin
does: it applies a project's `indent_style`, `indent_size` and the rest to each
buffer after it is read, so its settings win over indent detection. Install it
with `btv.plugins`; it is one of the
[recommended plugins](../guide/recommended-plugins.md).

## Wrapped lines

How a wrapped line's continuation is indented on screen is a display setting,
not part of the text: see [`'breakindent'`](../reference/options.md#breakindent).
