# Quickfix and location lists

A quickfix list is a list of positions in files: compiler errors, search matches,
diagnostics. You fill it once, then step through it with one key per entry, and
each step opens the file at the right line and column. This chapter covers
filling the lists, showing them, moving through them, and the options and Lua
hooks a config uses to shape them.

There are two kinds of list:

- The **quickfix list** is global. There is one, shared by every window.
- A **location list** belongs to one window. Each window can have its own, and
  closing the window drops it. Every quickfix command that starts with `:c` has a
  location-list twin that starts with `:l` (`:copen` and `:lopen`, `:cnext` and
  `:lnext`).

bemtvi also has **named lists**, which the quickfix list doesn't cover: any number
of lists addressed by name, each in its own dock tab. See
[below](#dock-tabs-and-named-lists).

## Filling a list

| Command | Fills the list from |
| --- | --- |
| [`:make [args]`](../reference/ex-commands.md#make) | the output of `'makeprg'`, parsed with `'errorformat'` |
| [`:grep {args}`](../reference/ex-commands.md#grep) | the output of `'grepprg'`, parsed with `'grepformat'` |
| [`:vimgrep /{pattern}/[g][j] {file}…`](../reference/ex-commands.md#vimgrep) | matches of `{pattern}` in the named files, searched in-process |
| [`:vimgrepadd`](../reference/ex-commands.md#vimgrepadd) | the same, appended to the current list |
| [`:cfile {file}`](../reference/ex-commands.md#cfile) | the lines of `{file}`, parsed with `'errorformat'` |
| [`:cgetfile {file}`](../reference/ex-commands.md#cgetfile) | the same, without opening the list or jumping |
| [`:caddfile {file}`](../reference/ex-commands.md#caddfile) | the same, appended to the current list |
| [`:cbuffer [N]`](../reference/ex-commands.md#cbuffer) | the lines of buffer `N` (default: the current buffer), parsed with `'errorformat'` |
| [`:caddbuffer [N]`](../reference/ex-commands.md#caddbuffer) | the same, appended |

The location-list twins are [`:lmake`](../reference/ex-commands.md#lmake),
[`:lgrep`](../reference/ex-commands.md#lgrep),
[`:lvimgrep`](../reference/ex-commands.md#lvimgrep),
[`:lvimgrepadd`](../reference/ex-commands.md#lvimgrepadd),
[`:lfile`](../reference/ex-commands.md#lfile),
[`:lgetfile`](../reference/ex-commands.md#lgetfile),
[`:laddfile`](../reference/ex-commands.md#laddfile),
[`:lbuffer`](../reference/ex-commands.md#lbuffer) and
[`:laddbuffer`](../reference/ex-commands.md#laddbuffer). They fill the current
window's location list.

`:make`, `:grep` and `:cfile` open the list when it has entries (as `:cwindow`
does) and jump to the first valid entry. With `!`, `:make` and `:grep` open the list
but don't jump, so the cursor stays in the list. A run that finds nothing opens nothing.

`:cbuffer` only fills the list: unlike vim's, it opens nothing and doesn't jump.
`:cgetbuffer` is another spelling of `:cbuffer`. `:cfile` needs a file name: there
is no `'errorfile'` default. `%` and `#` expand, so `:cfile %` reads the current
file.

### `:make` and `:grep`

`:make` runs `'makeprg'` through `sh -c`, with stderr merged into stdout so the
parser sees the output in the order the program wrote it. A `$*` in the program is
replaced by the arguments; without one, the arguments are appended. `:grep` does
the same with `'grepprg'`. Both run in the background, so the editor stays
responsive while the build runs.

```
:make            runs  make 2>&1
:make test       runs  make test 2>&1
:grep TODO src   runs  grep -n TODO src /dev/null 2>&1
```

| Option | Default | Used by |
| --- | --- | --- |
| [`'makeprg'`](../reference/options.md#makeprg) | `make` | `:make`, `:lmake` |
| [`'grepprg'`](../reference/options.md#grepprg) | `grep -n $* /dev/null` | `:grep`, `:lgrep` |
| [`'errorformat'`](../reference/options.md#errorformat) | gcc- and make-aware patterns | `:make`, `:cfile`, `:cbuffer` |
| [`'grepformat'`](../reference/options.md#grepformat) | `%f:%l:%c:%m,%f:%l:%m,%f:%l%m,%f %l%m` | `:grep` |

`'errorformat'` uses vim's scanf-like patterns: `%f` file, `%l` line, `%c` column,
`%m` message, the multi-line `%A`/`%C`/`%Z` family, and the directory stack
`%D`/`%X` that follows make's "Entering directory" lines. A line no pattern matches
stays in the list as an entry you can't jump to, carrying its raw text, so `:copen`
shows a build's prose alongside its errors.

To use ripgrep for `:grep`:

```lua
btv.o.grepprg = "rg --vimgrep $*"
btv.o.grepformat = "%f:%l:%c:%m"
```

`:make` and `:grep` need to start a process, so they report an error in the
browser editor when it runs without a daemon. `:vimgrep` works everywhere.

### `:vimgrep`

`:vimgrep` searches the files itself, with no external program. The pattern is
written between delimiters and uses the same engine and case rules as `/`:
PCRE by default ([Searching and patterns](patterns.md)), honoring `'ignorecase'`
and `'smartcase'`.

```
:vimgrep /foo/ a.txt b.txt       one entry per matching line, jump to the first
:vimgrep /foo/g a.txt            one entry per match
:vimgrep /foo/j a.txt            fill the list, don't jump
```

File globs are not supported yet: `:vimgrep /foo/ *.txt` reports an error instead
of searching. Name the files, or use `:grep`.

### From the picker, LSP and diagnostics

- In any [picker](picker.md), `<C-q>` sends the results to a named list in a dock
  tab: the marked rows if you marked any with `<Tab>`, else every row that matches.
- LSP references (`gr`, `:LspReferences`) and multi-result go-to-definition open in
  the picker, so `<C-q>` turns them into a list.
- `:LspDiagnostics` puts the current buffer's diagnostics in the window's location
  list. From Lua, `btv.diagnostic.setloclist()` does the same and
  `btv.diagnostic.setqflist()` fills the quickfix list with every buffer's
  diagnostics. See [`btv.diagnostic`](../api/btv.diagnostic.md).
- A config or plugin fills a list with `btv.qf.send_to_qflist(items, opts)` and its
  siblings. See [`btv.qf`](../api/btv.qf.md).

## Showing the list

| Command | Does |
| --- | --- |
| [`:copen [height]`](../reference/ex-commands.md#copen) | open the list (or focus it when open); `height` defaults to 10 |
| [`:cclose`](../reference/ex-commands.md#cclose) | close it |
| [`:cwindow [height]`](../reference/ex-commands.md#cwindow) | open it when it has entries, close it when it's empty |

The twins are [`:lopen`](../reference/ex-commands.md#lopen),
[`:lclose`](../reference/ex-commands.md#lclose) and
[`:lwindow`](../reference/ex-commands.md#lwindow).

Each row shows one entry as `file|line col N| message`:

```
a.txt|1 col 7| alpha foo
a.txt|3 col 1| foo gamma foo
b.txt|2 col 1| foo epsilon
```

The list's buffer has `filetype=qf` and is read-only. `<CR>` on a row jumps to that
entry. The jump lands in the window you opened the list from (for a location list,
the window that owns it), not inside the list. `<CR>` is a buffer-local default
mapping, so a mapping of your own on `<CR>` for `qf` buffers replaces it.

By default the quickfix list opens as a tab in the bottom dock, not as a split.
Location lists always open as a split at the bottom of their window, as in vim.

### Dock tabs and named lists

With [`'qfdock'`](../reference/options.md#qfdock) on (the default), the quickfix
list and each named list are tabs in the bottom dock. Several searches stay open
side by side, `gt`/`gT` flip between them while the dock is focused, and `<CR>`
opens the file in the main editing area while the dock stays. `:set noqfdock`
gives vim's behavior: one quickfix list in a full-width split at the bottom. Named
lists (`btv.qf.list(name, items)` and `btv.qf.show(name)`) are the surface the
picker's `<C-q>` uses, and a plugin's home for a persistent panel such as a
debugger's breakpoint list. [Quickfix & named-list dock tabs](quickfix-dock-lists.md)
covers both.

## Moving through the list

| Command | Jumps to |
| --- | --- |
| [`:cc [N]`](../reference/ex-commands.md#cc) | entry `N`, or the current entry when `N` is left out |
| [`:cnext`](../reference/ex-commands.md#cnext), `:cn` | the next valid entry; `:cn {count}` or `:{count}cn` moves `count` entries |
| [`:cprevious`](../reference/ex-commands.md#cprevious), `:cp`, `:cN` | the previous valid entry; `:cp {count}` moves `count` entries |
| [`:cfirst`](../reference/ex-commands.md#cfirst), `:crewind` | the first valid entry |
| [`:clast`](../reference/ex-commands.md#clast) | the last valid entry |
| [`:cnfile`](../reference/ex-commands.md#cnfile) | the first entry in the next file |
| [`:cpfile`](../reference/ex-commands.md#cpfile) | the last entry in the previous file |

The location-list twins are [`:ll`](../reference/ex-commands.md#ll),
[`:lnext`](../reference/ex-commands.md#lnext),
[`:lprevious`](../reference/ex-commands.md#lprevious),
[`:lfirst`](../reference/ex-commands.md#lfirst),
[`:llast`](../reference/ex-commands.md#llast),
[`:lnfile`](../reference/ex-commands.md#lnfile) and
[`:lpfile`](../reference/ex-commands.md#lpfile).

"Valid" means the entry has a place to jump to; the prose lines a parser kept are
skipped. Past either end, `:cnext` and `:cprevious` report `E553`. bemtvi has no
default keys for these commands; map them in your config:

```lua
btv.keymap.set("n", "]q", "<Cmd>cnext<CR>", { desc = "Next quickfix entry" })
btv.keymap.set("n", "[q", "<Cmd>cprevious<CR>", { desc = "Previous quickfix entry" })
```

### Which window a jump uses

[`'switchbuf'`](../reference/options.md#switchbuf) picks the window a jump lands
in. It is a comma-separated list:

| Value | Effect |
| --- | --- |
| `usetab` | if the file is shown in a window in any tab, go to that window (the default) |
| `useopen` | the same, but only in the current tab |
| `split` | open a new horizontal split for the jump |
| `vsplit` | open a new vertical split for the jump |
| (empty) | vim's default: always use the current window |

## List history

Each new list is pushed onto a stack that keeps the last 10 lists. A new `:make`
or `:vimgrep` doesn't destroy the previous results: step back to them.

| Command | Does |
| --- | --- |
| [`:colder [count]`](../reference/ex-commands.md#colder) | show an older list |
| [`:cnewer [count]`](../reference/ex-commands.md#cnewer) | show a newer list |

Each step reports where you are, as in
`:vimgrep /foo/ a.txt (quickfix list 1 of 2); 2 items`. The ends report `E380` and
`E381`. Location lists have their own stack per window:
[`:lolder`](../reference/ex-commands.md#lolder) and
[`:lnewer`](../reference/ex-commands.md#lnewer).

## Missing from vim

There is no `:cexpr`/`:lexpr`, no `:clist`/`:llist` (open the list instead), no
`:chistory`, no `:cdo`/`:cfdo`, and no `'errorfile'`. From Lua,
`btv.qf.setqflist({}, " ", { lines = … })` parses lines the way `:cexpr` would.

## Shaping lists from a config

Two settings take a small Lua expression instead of a function. They run in a
pure, sandboxed Lua VM ([Expressions](expressions.md) explains the rules):

- [`btv.qf.text`](expressions.md#quickfix-rows) renders the rows of every list
  (vim's `'quickfixtextfunc'`):

  ```lua
  -- the message first, the location trailing
  btv.qf.text([[ item.text .. "  (" .. item.filename .. ":" .. item.lnum .. ")" ]])
  ```

- [`btv.qf.parse`](expressions.md#parsing-build-output) parses build output in Lua
  instead of `'errorformat'`, for output a format string can't describe:

  ```lua
  btv.qf.parse([[
    local file, ln, col, msg = line:match("^(%S+)%((%d+),(%d+)%): (.*)$")
    if not file then return nil end
    return { filename = file, lnum = tonumber(ln), col = tonumber(col), text = msg }
  ]])
  ```

Pass `nil` to either to go back to the built-in behavior. The rest of the Lua
surface (reading and setting lists, the open and navigation verbs, named lists) is
in [`btv.qf`](../api/btv.qf.md).
