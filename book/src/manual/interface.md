# The interface

This chapter covers what surrounds the text: the command line, messages, the
status line and tab line, the gutter at the left of each window, the visual aids
drawn over the text, colorschemes, the mouse, the intro screen, and hints for
pending keys.

## The command line

`:` opens the command line for an ex command, `/` and `?` for a search. `<CR>` runs
the line, `<Esc>` abandons it, and `<BS>` on an empty line closes it.

| Key | What it does |
| --- | --- |
| `<Left>`, `<Right>` | move the cursor one character |
| `<Home>`, `<C-b>` | move to the start of the line |
| `<End>`, `<C-e>` | move to the end of the line |
| `<BS>`, `<Del>` | delete the character before / under the cursor |
| `<C-r>{reg}` | insert the contents of register `{reg}` |
| `<C-r>=` | insert the result of a Lua expression ([The expression register](expressions.md#the-expression-register)) |
| `<C-v>` | paste the system clipboard |
| `<Up>`, `<C-p>` | recall an older line from the history |
| `<Down>`, `<C-n>` | recall a newer line |
| `<Tab>`, `<S-Tab>` | complete (below) |

There is no `<C-w>` (delete a word) or `<C-u>` (delete to the start) on the command
line, and no command-line window (`q:`). Every one of these keys is a default
mapping in the `cmdline` mode, so `btv.keymap.set("cmdline", …)` can add keys or
replace them.

### History

The `:` line and the search line each keep their own history. `<Up>` recalls the
newest entry whatever you have typed so far: unlike vim, the text before the cursor
does not filter the history.

| Option | Default | What it sets |
| --- | --- | --- |
| [`'history'`](../reference/options.md#history) | `10000` | how many entries each history keeps |
| [`'persisthistory'`](../reference/options.md#persisthistory) | `workspace,global` | where history is saved between sessions: `none`, or a comma list of `workspace` and `global` |

### Completing on the command line

`<Tab>` opens a popup of completions for the word before the cursor, and pressing it
again moves down the list; `<S-Tab>` moves up. While the popup is open, `<C-n>`/
`<C-p>` and `<Down>`/`<Up>` move in it instead of in the history, `<CR>` accepts the
selected row and runs the line, and `<Esc>` closes the popup (a second `<Esc>`
abandons the line). Typing narrows the popup.

| After | `<Tab>` completes |
| --- | --- |
| `:` | command names, including user commands, with a pane showing each one's synopsis |
| `:set` | option names |
| `:buffer` | buffer names |
| `:colorscheme` | colorscheme names |
| a file argument (`:e`, `:split`, `:cd`, …) | opens the file picker |

The file picker is the full [picker](picker.md), seeded with the path typed so far
and listing one directory at a time. Choosing a file puts it in the command and runs
it, so `:vsplit <Tab>` then a file opens it in a vertical split.

`btv.cmdline_complete.setup{ docs = false }` hides the synopsis pane. See
[`btv.cmdline_complete`](../api/btv.cmdline_complete.md).

### Ranges

An ex command that works on lines takes a range in front of it:

| Range | Lines |
| --- | --- |
| `3` | line 3 |
| `.` | the cursor line |
| `$` | the last line |
| `%` | every line |
| `.,+2` | the cursor line and the two after it |
| `'a,'b` | from mark `a` to mark `b` |
| `'<,'>` | the last Visual selection; `:` in Visual mode types it for you |
| `2;+1` | line 2 and the line after it (`;` moves the cursor before reading the second address) |

A search pattern as an address (`:/foo/d`) is not supported, and a count before `:`
does not become a range.

## Messages

The last line of the screen shows messages: the result of a command, an error, a
`:echo`. Errors are drawn in the error color.

| Command | What it does |
| --- | --- |
| [`:messages`](../reference/ex-commands.md#messages) | open the message history in a `[Messages]` buffer |
| [`:echo {expr}`](../reference/ex-commands.md#echo) | show the value of an expression, without keeping it in the history |
| [`:echomsg {expr}`](../reference/ex-commands.md#echomsg) | the same, and keep it in the history |
| [`:echoerr {expr}`](../reference/ex-commands.md#echoerr) | the same, as an error |
| [`:= {expr}`](../reference/ex-commands.md#equal) | evaluate a Lua expression and show the result in `[Messages]` |

[`'report'`](../reference/options.md#report) (default `2`) is the number of lines a
command must change before bemtvi reports it: `3dd` shows `3 fewer lines`, `2dd`
shows nothing. [`'showcmd'`](../reference/options.md#showcmd) (on by default) shows
the keys of a command you are partway through, such as `2d`, in the right corner of
the last line, and the size of the selection in Visual mode.

From Lua, `btv.notify(msg, level)` shows a message. A level of
`btv.log.levels.ERROR` (or `"error"`) draws it as an error; every other level is a
plain message. `vim.notify` is the same function. bemtvi has no `'shortmess'` or
`'more'`.

### Hiding the command line

`:set cmdheight=0` gives the last line to the windows while nothing is using it. The
command line is drawn over the bottom row when you press `:`, `/` or `?`, when a
prompt asks you something, and while a message is up, and it goes away again after.
It is drawn on top, so the windows don't move when it appears (unless the cursor is
on a bottom text row it would cover, with no status line between). A message comes down at your next key or
click, and one that isn't an error or a warning also comes down by itself after 5
seconds. The command you are partway through and `recording @a` show at the right
of the built-in status line instead; a custom one places them with `%S` or the
`showcmd` and `macro` segments. See
[`'cmdheight'`](../reference/options.md#cmdheight).

## The status line

Each window has a status line along its bottom edge. The built-in one shows the
mode, the file name and its modified flag on the left, and the encoding and the
cursor position on the right:

```
 NORMAL  notes.txt[+]                                  utf-8  12,4
```

[`'laststatus'`](../reference/options.md#laststatus) decides which windows get one:

| Value | Status lines |
| --- | --- |
| `0` | none |
| `1` | only when there are two or more windows |
| `2` | every window (the default) |
| `3` | one status line across the bottom, for the focused window |

There is no `'ruler'`: the position is in the status line.

### `'statusline'`

Setting [`'statusline'`](../reference/options.md#statusline) replaces the built-in
line with a `%`-format string, as in vim:

```lua
btv.o.statusline = "%f %m%=%l/%L %p%% %y"
```

| Item | Shows |
| --- | --- |
| `%f`, `%F`, `%t` | the file path as typed, the full path, the file name only |
| `%m`, `%M` | the modified flag (`[+]`, or `[-]` when not modifiable), without brackets |
| `%r`, `%h`, `%y` | `[RO]`, `[Help]`, the filetype in brackets |
| `%n` | the buffer number |
| `%l`, `%L`, `%c`, `%v` | the line, the line count, the byte column, the screen column |
| `%p`, `%P` | the percentage through the file, `Top`/`Bot`/`All`/`nn%` |
| `%S` | the command you are partway through (`'showcmd'`), in the current window only |
| `%=` | separates the left part from the right-aligned part |
| `%<` | where to cut when the line is too long |
| `%#Group#`, `%*`, `%1*`…`%9*` | switch highlight group, back to the default, to `User1`…`User9` |
| `%{expr}` | the value of an expression |
| `%{%expr%}` | an expression whose value is itself a format string |
| `%!expr` | the whole line is the expression's value |
| `%@v:lua.fn@…%X` | a click region that calls the Lua function `fn` |
| `%%` | a literal `%` |

An expression is either `v:lua.` followed by Lua (`%{v:lua.MyStatus()}`), or a small
vim-style expression: literals, arithmetic, comparisons, `?:`, and `&option` reads
(`%{&filetype}`). Width fields such as `%-20f` are not supported yet; the line shows
an error instead.

### Statusline segments

A config that wants more than `'statusline'` uses `btv.statusline`: it names
segments for the left and right halves, and the editor draws them without calling
Lua each frame.

```lua
btv.statusline.setup({
  left = { "mode", "filename", "modified" },
  right = { "diagnostics", "location" },
})
```

The built-in segments are `mode`, `filename`, `filepath`, `filetype`, `encoding`,
`location`, `modified`, `readonly`, `diagnostics`, `macro` (`recording @a` while a
macro records) and `showcmd` (the command you are partway through, in the current
window only). A config or plugin
adds its own with `btv.statusline.segment{}`. See
[`btv.statusline`](../api/btv.statusline.md). The
[bemtvi-line](https://github.com/bemtvi/bemtvi-line) plugin builds a lualine-style
line on this.

## The tab line

With more than one tab page, a tab line across the top shows a label for each.
[`'showtabline'`](../reference/options.md#showtabline) sets when it appears: `0`
never, `1` with two or more tabs (the default), `2` always.
[`'tabline'`](../reference/options.md#tabline) replaces the labels with a `%`-format
string, using the same items as `'statusline'` plus `%1T`, `%2T`, … (a region that
selects that tab when clicked) and `%X` (the end of a region).

## The gutter

The columns at the left of a window, before the text:

| Option | Default | What it shows |
| --- | --- | --- |
| [`'number'`](../reference/options.md#number) | on | the line number |
| [`'relativenumber'`](../reference/options.md#relativenumber) | on | each line's distance from the cursor line |
| [`'numberwidth'`](../reference/options.md#numberwidth) | `4` | the least number of columns the number column takes |
| [`'signcolumn'`](../reference/options.md#signcolumn) | `auto` | signs (diagnostics, git changes, breakpoints) |
| [`'foldcolumn'`](../reference/options.md#foldcolumn) | `0` | a column of fold markers, this many wide |

With both `'number'` and `'relativenumber'` on, which is bemtvi's default, the
cursor line shows its own number and the others their distance from it, so `5j`
is easy to read off. `:set nonu nornu` hides the column.

`'signcolumn'` takes `yes` (always drawn), `no` (never), `auto` (only while the
buffer has signs), and `yes:N` or `auto:N` for a column N signs wide. Vim's
`number` value (signs drawn over the line numbers) is not supported.

## Drawing over the text

| Option | Default | What it does |
| --- | --- | --- |
| [`'cursorline'`](../reference/options.md#cursorline) | off | highlight the line the cursor is on |
| [`'colorcolumn'`](../reference/options.md#colorcolumn) | empty | highlight these columns, as a comma list: `80,100` |
| [`'list'`](../reference/options.md#list) | off | draw tabs, spaces and line ends visibly |
| [`'listchars'`](../reference/options.md#listchars) | `tab:→ ,space:·,trail:•,nbsp:◦,eol:¬` | the glyphs `'list'` draws |
| [`'fillchars'`](../reference/options.md#fillchars) | empty | filler characters |
| [`'winhighlight'`](../reference/options.md#winhighlight) | empty | swap highlight groups in one window |

bemtvi's default `'listchars'` differs from vim's: it marks every space, not only
trailing ones, with glyphs that can't be mistaken for typed text. The keys are
`tab`, `space`, `multispace`, `lead`, `leadmultispace`, `trail`, `nbsp`, `eol`,
`extends` and `precedes`, as in vim. With it, a tab followed by `x` and two
trailing spaces draws as:

```
→   x••¬
```

Of `'fillchars'`, only `eob` (the `~` on rows past the end of the buffer) has an
effect: `:set fillchars=eob:\ ` blanks those rows. The other keys vim knows are
accepted and ignored.

`'winhighlight'` takes `From:To` pairs: `:setlocal winhighlight=Normal:NormalFloat`
draws this window's text with `NormalFloat`'s colors. Docks and sidebars use it to
look different from editing windows.

## Colorschemes

[`:colorscheme {name}`](../reference/ex-commands.md#colorscheme) loads a scheme;
with no name it shows the current one. `<Tab>` completes the names. bemtvi starts on
its own scheme, `bemtvi` (also called `default`), unless your config picks another.

These schemes are built in, so they work with no files on disk, in the browser too:
`bemtvi` and `neutral` (bemtvi's own), and ports of the schemes neovim ships:
`blue`, `catppuccin`, `darkblue`, `delek`, `desert`, `elflord`, `evening`,
`habamax`, `industry`, `koehler`, `lunaperche`, `morning`, `murphy`, `neovim`,
`pablo`, `peachpuff`, `quiet`, `retrobox`, `ron`, `shine`, `slate`, `sorbet`,
`torte`, `unokai`, `vim`, `wildcharm`, `zaibatsu` and `zellner`.

A file `colors/{name}.lua` on the runtimepath (in your config directory, or in a
plugin) is loaded in preference to a built-in scheme of the same name. A neovim
colorscheme written in Lua runs unmodified: install it as a plugin and
`:colorscheme` it. Colorschemes written in Vimscript (`colors/*.vim`) don't work,
since bemtvi has no Vimscript.

[`'background'`](../reference/options.md#background) (`dark` by default) tells a
scheme which palette to use. Changing it reloads the current scheme, so
`:set background=light` switches a scheme that has both to its light side.

### Highlight groups

Colors are set per highlight group (`Normal`, `Comment`, `CursorLine`, …). From a
config, define or change a group with `btv.hl.define`; `vim.api.nvim_set_hl` is the
same function:

```lua
btv.hl.define(0, "CursorLine", { bg = "#2a2a3a" })
btv.hl.define(0, "MyTodo", { fg = "#ff8800", bold = true })
btv.hl.define(0, "TodoAlias", { link = "MyTodo" })
```

Set groups after the colorscheme, or from a `ColorScheme` autocmd so they survive a
scheme change. The [`:highlight`](../reference/ex-commands.md#highlight) command
does the same from the command line: `:hi CursorLine guibg=#2a2a3a`,
`:hi link TodoAlias MyTodo`, `:hi clear`, and a bare `:hi` lists every group. A plugin
choosing its own default colors reads them from the active scheme with
`btv.hl.palette()` and `btv.hl.fallback()`. See [`btv.hl`](../api/btv.hl.md).

## The mouse

| Option | Default | What it sets |
| --- | --- | --- |
| [`'mouse'`](../reference/options.md#mouse) | `nvi` | the modes the mouse works in: `n` Normal, `v` Visual and Select, `i` Insert, `c` the command line, `a` all |
| [`'mousemodel'`](../reference/options.md#mousemodel) | `popup_setpos` | what the right button does |
| [`'mousetime'`](../reference/options.md#mousetime) | `500` | the most milliseconds between clicks of a double or triple click |
| [`'mousescroll'`](../reference/options.md#mousescroll) | `ver:3,hor:6` | lines and columns per wheel step; `0` turns a direction off |

| Gesture | What it does |
| --- | --- |
| click | move the cursor there, focusing the window |
| double-click | select the word (Visual mode) |
| triple-click | select the line (Visual line mode) |
| drag | select from where you pressed |
| `<S-LeftMouse>` | extend the selection to the click |
| right-click | open the context menu (below) |
| middle-click | paste the `"*` register |
| wheel | scroll |

`'mousemodel'` takes `popup_setpos` (move the cursor to the click, keeping a
selection you clicked inside, then open the menu), `popup` (open the menu where the
cursor is) or `extend` (extend the selection, with no menu). `:set mouse=` turns
the mouse off.

Mouse buttons are keys you can map: `<LeftMouse>`, `<2-LeftMouse>` (a double
click), `<RightMouse>` and so on. A mapping replaces the built-in action.

### The context menu

A right-click opens a menu at the pointer, in every client. In an editable buffer
it offers Undo and Redo, Cut, Copy, Paste and Select All, the LSP actions while a
language server is attached, and the command palette; a read-only buffer offers
less. The menu is built from groups a config or plugin can add to, remove, or
reorder per buffer. [The context menu](context-menu.md) covers it.

## The intro screen

Started with no file, bemtvi shows its logo, version, and the first commands to try
on the empty buffer. It goes away as soon as you use the editor, and the buffer is
untouched. `:intro` shows it again on an empty buffer. To never see it, put this in
your config:

```lua
btv.g.intro = false
```

## Pending-key hints

bemtvi has no built-in which-key popup. What it has is the signal one needs:
`btv.on_key_pending(fn)` calls `fn` each time a key sequence you are typing grows or
ends, with the keys typed so far and the keys that can follow, each with its
description. Mappings, `<Leader>` groups and the built-in prefixes (`g`, `z`,
`<C-w>`) are all included.

The [bemtvi-keys-helper](https://github.com/bemtvi/bemtvi-keys-helper) plugin draws
it: press `<Leader>` or `g` and pause, and a popup lists what can come next. Give
your mappings a `desc` so the popup has something to say:

```lua
btv.keymap.set("n", "<Leader>w", "<Cmd>write<CR>", { desc = "Write the file" })
```

Without a plugin, `'showcmd'` still shows the keys typed so far.
