# Completion and snippets

bemtvi has one completion engine. It draws a popup under the cursor while you type
in Insert mode and fills it from **sources**: words in the buffer, a language
server, snippets, and whatever plugins add. This chapter covers turning it on,
the keys, the built-in sources and their settings, snippets, and in one section,
completion on the command line.

Writing a completion source or a snippet engine is plugin work: see
[`btv.complete`](../api/btv.complete.md) and [`btv.snippet`](../api/btv.snippet.md).

## Turning it on

Insert-mode completion is off until your config calls `btv.complete.setup{}`. With
no arguments it completes words from the buffer as you type:

```lua
btv.complete.setup({})
```

Without that call there is no popup, and `<C-n>`/`<C-p>` in Insert mode do
nothing: bemtvi has no vim-style keyword completion (`i_CTRL-N`, `i_CTRL-X_CTRL-N`)
outside the engine.

A fuller setup, with a language server first and buffer words after two
characters:

```lua
btv.complete.setup({
  sources = {
    { "lsp" },
    { "snippets" },
    { "buffer", min_chars = 2 },
  },
})
```

## The popup

With `auto` on (the default), the popup opens as soon as the word before the cursor
matches something, and it narrows as you type. It opens with **nothing selected**,
so typing and `<CR>` go on as if the popup weren't there until you pick a row.

```
alpha alphabet alpine
al                    the popup lists  alpha  alphabet  alpine  (nothing selected)
al<C-n>               alpha is selected
al<C-n><C-y>          the line reads  alpha
```

| Key | What it does |
| --- | --- |
| `<C-n>`, `<Tab>`, `<Down>` | select the next row |
| `<C-p>`, `<S-Tab>`, `<Up>` | select the previous row |
| `<C-y>`, `<CR>` | accept the selected row; with nothing selected, `<CR>` inserts a line break |
| `<C-e>` | close the popup and keep what you typed |
| `<C-Space>`, `<C-x><C-o>` | open the popup now (a manual trigger) |

Accepting replaces the whole word the cursor is in, so with the cursor in the middle
of `al|xyz`, accepting `alphabet` gives `alphabet`, not `alphabetxyz`. Set
`accept = "insert"` to replace only the text before the cursor.

The candidates are ranked by how well they match what you typed (fuzzy, so `abt`
finds `alphabet`), and a source's priority breaks near-ties: `lsp` above `snippets`
above `buffer` by default.

### Opening it by hand

A manual trigger (`<C-Space>` or `<C-x><C-o>`) ignores `auto` and `min_chars`: it
opens the popup with whatever is before the cursor, even nothing. It also selects
the first row, so `<C-y>` or `<CR>` accepts it straight away. The popup then follows
your typing, narrowing and widening, until you accept, press `<C-e>` or `<Esc>`, or
type something nothing matches.

To complete only on request, turn `auto` off:

```lua
btv.complete.setup({ auto = false })
```

`btv.complete.trigger()` is the function behind the trigger keys, for a mapping of
your own. `keys.trigger` in `setup{}` replaces the two default trigger keys.

### The kind column and the docs float

Each row carries a dimmed, right-aligned **kind**: `Text` for a buffer word,
`Snippet` for a snippet, and the language server's own kinds (`Function`,
`Variable`, …) for LSP items. When you select a row that has documentation (an LSP
item, or a snippet, which shows its body), a float opens beside the popup with it.
`docs = false` turns the float off, and `docs_wrap = false` cuts long lines at its
edge instead of wrapping them.

The popup is at most [`'pummaxwidth'`](../reference/options.md#pummaxwidth) columns
wide (default 50; 0 means no limit). bemtvi has no `'completeopt'` and no
`'pumheight'`: the `setup{}` options below cover what they do in vim.

## Sources

| Source | Offers |
| --- | --- |
| `buffer` | words from the current buffer (letters, digits and `_`) |
| `lsp` | completion items from every language server attached to the buffer |
| `snippets` | snippets registered for the buffer's filetype with `btv.snippet.add` |

`sources` lists the built-in sources to use. Leaving it out means
`{ { "buffer" } }`. A source a plugin registers with `btv.complete.source{}` joins on
its own, without being listed: list it only to change its options. Set
`exclusive = true` to use only the sources you list.

Each entry takes options after the name:

| Option | What it sets |
| --- | --- |
| `min_chars` | how many characters you must type before this source contributes (default 1) |
| `priority` | the tie-break weight against other sources; higher wins |
| `debounce` | for a plugin source, milliseconds to wait after a keystroke before asking it again |
| `enabled` | `false` turns a plugin source off |

`min_chars` is honored per source. With `{ "snippets", min_chars = 1 }` and
`{ "buffer", min_chars = 3 }`, snippets show from the first character and buffer
words join at the third. A top-level `min_chars` sets the default for every entry
that doesn't name its own.

An LSP item that is a snippet (a function call with argument placeholders, say)
expands into a [snippet session](#snippets) when you accept it. An item that
carries extra edits, such as an auto-import, applies them too.

### `setup{}` options

| Option | Default | What it does |
| --- | --- | --- |
| `sources` | `{ { "buffer" } }` | the sources and their options, above |
| `exclusive` | `false` | use only the listed sources |
| `min_chars` | `1` | the default `min_chars` for every source |
| `auto` | `true` | open the popup as you type |
| `keys` | the table above | `next`, `prev`, `confirm`, `abort`, `trigger`: a key or a list of keys for each |
| `accept` | `"replace"` | `"replace"` swaps the whole word under the cursor, `"insert"` keeps the text after the cursor |
| `confirm` | `"selected"` | `"first"` makes `<C-y>`/`<CR>` accept the top row even when you haven't selected one |
| `docs` | `true` | show the docs float |
| `docs_wrap` | `true` | wrap long lines in the docs float |

`btv.complete.accept("insert")` and `btv.complete.accept("replace")` accept the
selected row one way or the other, whatever `accept` says, so you can bind both:

```lua
btv.keymap.set("i", "<C-l>", function() btv.complete.accept("insert") end)
```

To change how rows are ranked, `btv.complete.scorer` takes a small Lua expression;
see [Expressions](expressions.md#picker-and-completion-ranking).

Runnable demos:
[`examples/ui-complete`](https://github.com/bemtvi/bemtvi/tree/main/examples/ui-complete),
[`examples/ui-complete-lsp`](https://github.com/bemtvi/bemtvi/tree/main/examples/ui-complete-lsp)
and
[`examples/complete-on-demand`](https://github.com/bemtvi/bemtvi/tree/main/examples/complete-on-demand).

## Snippets

A snippet is a short trigger word that expands into a template with places to fill
in: **tabstops**. bemtvi's snippet engine is built in. It reads the LSP snippet
syntax that VS Code also uses:

| Syntax | Meaning |
| --- | --- |
| `$1`, `$2`, … | tabstops, visited in order |
| `${1:default}` | a tabstop with default text |
| `$0` | where the cursor ends up |
| `${1\|a,b,c\|}` | a choice between alternatives |
| `$1` … `$1` | the same number twice: a mirror, kept in sync as you type |

Variables (`$TM_FILENAME`) and regex transforms are not supported by the built-in
engine: a snippet that uses one reports an error when you expand it, rather than
inserting the raw text.

### Where snippets come from

bemtvi ships no snippet collection. Your config registers snippets per filetype:

```lua
btv.snippet.add("lua", {
  { trigger = "fn", body = "function ${1:name}(${2})\n\t$0\nend" },
  { trigger = "loc", body = "local ${1:x} = ${1:x}" },
})
```

Adding a trigger that already exists for the filetype replaces it. To offer them in
the popup, list the `snippets` source in `btv.complete.setup{}`.

For a large library, the
[bemtvi-snippets](https://github.com/bemtvi/bemtvi-snippets) plugin loads
VS Code-format collections such as friendly-snippets, with variables and
transforms. It is a separate engine with its own jump keys; see its documentation.

### Expanding and moving between tabstops

Type the trigger, select its row (the kind column says `Snippet`), and accept it.
The body is inserted and the cursor lands on the first tabstop.

With the `fn` snippet above:

```
fn<C-n><C-y>   function name()     the default  name  is selected
go             function go()       typing replaces it
<Tab>x         function go(x)      <Tab> jumps to $2
<Tab>y         the cursor moves to $0 inside the body, and  y  is typed there
```

| Key | What it does |
| --- | --- |
| `<Tab>` | jump to the next tabstop |
| `<S-Tab>` | jump to the previous tabstop |

A tabstop with default text lands **selected**, in Select mode, so the first key
you type replaces it. Press `<Esc>` to keep the default and edit it, or `<Tab>` to
leave it as it is and move on. A choice tabstop opens a dropdown of its
alternatives: `<C-n>`/`<C-p>` move, `<C-y>` picks, and `<Tab>` keeps the current
one. While the completion popup is open, `<Tab>` and `<S-Tab>` move in the popup
instead.

`btv.snippet.setup{ jump_next = …, jump_prev = … }` changes the jump keys.
`btv.snippet.expand(body)` expands a body at the cursor, for a mapping:

```lua
btv.keymap.set("i", "<C-s>", function()
  btv.snippet.expand("print(${1:value})$0")
end)
```

`u` after typing into a placeholder puts the placeholder back first, then removes the
snippet ([Undo steps](undo.md#what-stays-one-step)).

Runnable demo:
[`examples/snippets`](https://github.com/bemtvi/bemtvi/tree/main/examples/snippets).

## Command-line completion

On the `:` line, `<Tab>` opens a popup of matching command names, with a pane
showing each command's synopsis. After `:set` it completes option names, after
`:buffer` buffer names and after `:colorscheme` scheme names. A file argument
(`:e <Tab>`, `:split <Tab>`, `:cd <Tab>`) opens the file picker instead. See
[The interface](interface.md#completing-on-the-command-line).
