# Windows, tabs and docks

This chapter covers how the screen is divided: splitting it into windows, moving
between them and resizing them, tab pages, docks, floating windows, and scrolling
the text inside a window.

A **window** is a view onto a buffer. Two windows can show the same buffer, each with
its own cursor and scroll position. A **tab page** is a set of windows laid out
together; only one tab page's windows are on screen at a time. A **dock** is a
region pinned to a screen edge that stays put while you switch tabs.

`:wincmd` is not an ex command in bemtvi (`E492`). Use the `<C-w>` keys below. To
put a window command on a key of your own, map it to the keys
(`btv.keymap.set("n", "<A-h>", "<C-w>h")`). From Lua, `btv.win.set_current()` moves
focus to a window by id.

## Splitting

| Key | Command | What it does |
| --- | --- | --- |
| `<C-w>s` | [`:sp [file]`](../reference/ex-commands.md#split) | Split the window in two, one above the other. With `[file]`, the new window edits it. |
| `<C-w>v` | [`:vs [file]`](../reference/ex-commands.md#vsplit) | Split side by side. |
| | [`:new`](../reference/ex-commands.md#new) | Split, with a new empty buffer in the new window; `:new {file}` edits the file there. |
| | [`:vnew`](../reference/ex-commands.md#vnew) | The same, side by side. |
| | [`:vertical {cmd}`](../reference/ex-commands.md#vertical) | Run `:split`, `:new` or `:resize` in its side-by-side form: `:vertical new`, `:vertical resize 30`. |

The new window always opens **above** (for `:sp`) or **to the left** (for `:vs`) of
the current one, and takes focus. There is no `'splitbelow'` or `'splitright'`.

A new window copies the current one's window options (line numbers, `'wrap'`, …),
its jump list, its location list and its folds, and then they go their own ways.

There is no `<C-w>n`; use `:new`.

## Moving between windows

| Key | What it does |
| --- | --- |
| `<C-w>h` `<C-w>j` `<C-w>k` `<C-w>l` | Go to the window to the left, below, above, or to the right. |
| `<C-w>w` | Go to the next window, wrapping around. Floating windows you can focus come after the tiled ones. |
| `<C-w>W` | Go to the previous window. |

With a count, `<C-w>w` goes to that window: `3<C-w>w` focuses the third.
There is no `<C-w>p` (previous window), `<C-w>t` (top) or `<C-w>b` (bottom).

`<C-w><C-w>` does not cycle windows as it does in vim. It is the prefix that crosses
between the main area and the docks; see [Docks](#docks).

A mouse click in a window focuses it.

## Moving windows

| Key | What it does |
| --- | --- |
| `<C-w>H` `<C-w>J` `<C-w>K` `<C-w>L` | Swap this window's buffer and view with the nearest window to the left, below, above, or to the right, and follow it there. |
| `<C-w>T` | Move the window to a new tab page. |

`<C-w>H`/`J`/`K`/`L` differ from vim. vim moves the window to the far edge of the
screen and changes the layout. bemtvi leaves the layout alone and trades what two
neighbouring windows show (the buffer, cursor and scroll position), so the buffer
appears to move one window over. With no window on that side, nothing happens.

There is no `<C-w>r`, `<C-w>R` or `<C-w>x`.

## Resizing

| Key or command | What it does |
| --- | --- |
| `{N}<C-w>+` / `{N}<C-w>-` | Make the window `{N}` rows taller / shorter (default 1). |
| `{N}<C-w>>` / `{N}<C-w><` | Make the window `{N}` columns wider / narrower. |
| `<C-w>_` | Make the window as tall as it can be. |
| `<C-w>\|` | Make the window as wide as it can be. |
| `<C-w>=` | Make all windows the same size. |
| [`:resize {N}`](../reference/ex-commands.md#resize) | Set the window's height to `{N}` text rows. |
| `:resize +{N}` / `:resize -{N}` | Change the height by `{N}` rows. |
| `:resize` | Make the window as tall as it can be. |
| `:vertical resize {N}` | Set the width to `{N}` columns (also `+{N}`, `-{N}`, no argument). |

`<C-w>_` and `<C-w>|` take no count; use `:resize {N}` to set a size. There is no
`'winminheight'` or `'winminwidth'`: maximizing a window can leave the others with
only their status line.

With the mouse, drag a separator between windows, or a window's status line, to
resize it.

[`'equalalways'`](../reference/options.md#equalalways) (on by default) makes every
split share the space evenly again whenever a window opens or closes. With it off, a
new split takes half of the window it was split from, and the other windows keep
their size.

## Closing windows

| Key | Command | What it does |
| --- | --- | --- |
| `<C-w>c` | [`:close`](../reference/ex-commands.md#close) | Close the window. Refused on the last window (`E444: Cannot close last window`). |
| | [`:hide`](../reference/ex-commands.md#hide) | The same as `:close`. |
| `<C-w>q` | [`:q`](../reference/ex-commands.md#quit) | Close the window; on the last window of the last tab, quit the editor. |
| `<C-w>o` | [`:only`](../reference/ex-commands.md#only) | Close every other window, floating windows included. |

The buffer of a closed window stays loaded, so closing a window never asks about
unsaved changes, even with `:q` (see [Quitting](files.md#quitting)). `:q` on the last
window of a tab closes the tab when there are others.

## Tab pages

| Key or command | What it does |
| --- | --- |
| [`:tabe [file]`](../reference/ex-commands.md#tabedit) / `:tabnew [file]` | Open a new tab page after the current one, editing `[file]` or a new empty buffer. |
| [`:tabc [N]`](../reference/ex-commands.md#tabclose) | Close the current tab, or tab `{N}`. |
| [`:tabo`](../reference/ex-commands.md#tabonly) | Close every other tab. |
| `gt` / [`:tabn`](../reference/ex-commands.md#tabnext) | Go to the next tab, wrapping around. |
| `{N}gt` / `:tabn {N}` | Go to tab `{N}`. |
| `gT` / [`:tabp`](../reference/ex-commands.md#tabprevious) | Go to the previous tab. `{N}gT` and `:tabp {N}` go back `{N}` tabs. |
| [`:tabfirst`](../reference/ex-commands.md#tabfirst) / [`:tablast`](../reference/ex-commands.md#tablast) | Go to the first / last tab. `:tabrewind` is `:tabfirst`. |
| [`:tabm {N}`](../reference/ex-commands.md#tabmove) | Move the current tab after tab `{N}`. `:tabm 0` makes it first; `:tabm` or `:tabm $` makes it last; `:tabm +{N}` and `:tabm -{N}` move it by `{N}` places. |
| `<C-w>T` | Move the current window to a new tab. |

[`:tab {cmd}`](../reference/ex-commands.md#tab) opens what `{cmd}` opens in a new tab
instead of the current window: `:tab split` (the current buffer), `:tab edit {file}`,
`:tab new`, `:tab enew`, and `:tab drop {file}` (go to `{file}` if a window shows
it, else open it in a new tab). `:tab vsplit` and other window commands are not
supported.

The last tab can't be closed: `:tabclose` there is `E784: Cannot close last tab
page`. Closing a tab keeps its buffers loaded, so it never asks about unsaved
changes.

[`'bdclosetab'`](../reference/options.md#bdclosetab) (on by default) makes `:bd`
close the tab too when it deletes the last buffer shown there. With it off, the tab
stays and shows another buffer.

[`'showtabline'`](../reference/options.md#showtabline) sets when the tab line is
drawn: `0` never, `1` when there are two or more tabs (the default), `2` always.
[`'tabline'`](../reference/options.md#tabline) sets what it shows; see
[The interface](interface.md). Click a tab in the tab line to go to it.

### Each region has its own tabs

The main area and each dock have their own, independent tab pages and tab line. Tab
commands and keys act on the region that has focus: focus a dock and `:tabnew` adds a
tab to that dock, and `gt` cycles that dock's tabs. Closing a dock's last tab closes
the dock. The demo is
[`examples/per-region-tabs`](https://github.com/bemtvi/bemtvi/tree/main/examples/per-region-tabs).

## Docks

A dock is a window region pinned to the left, right, top or bottom edge, like an IDE's
side bars and bottom panel. It holds ordinary windows that you can edit and split,
shows on every tab, and isn't affected by splits and tab changes in the main area.
`<C-w><C-w>h`/`j`/`k`/`l` cross from the main area into the dock on that side, and
`<C-w><C-w>` with the direction of the main area (`l` from the left dock) crosses
back. Once you're in a dock, the plain
`<C-w>` keys work inside it. Open docks with `:DockOpen {side}` or `btv.dock.open()`.
The full guide is [Permanent docks](docks.md).

The quickfix list opens as a tab in the bottom dock by default
([`'qfdock'`](../reference/options.md#qfdock)); a location list opens as a split. See
[Quickfix and location lists](lists.md).

## Floating windows

Plugins and the editor open floating windows over the layout: hover documentation,
diagnostics (`<C-w>d`), prompts and menus. From your side:

- `<C-w>w` and `<C-w>W` step into a float that accepts focus, after the tiled
  windows.
- `:q`, `:close` and `<C-w>c` in a float close just the float, never the editor.
- `:only` closes every float along with the other windows. Run in a float, it is
  refused (`E5601`), since only a float would be left.

## Scrolling

| Key | What it does |
| --- | --- |
| `{N}<C-e>` / `{N}<C-y>` | Scroll the text up / down `{N}` lines (default 1). The cursor stays on screen. |
| `<C-d>` / `<C-u>` | Scroll down / up half a window, moving the cursor the same amount. |
| `<C-f>` / `<C-b>` | Scroll down / up a window's height, keeping two lines of overlap. |
| `<PageDown>` / `<PageUp>` | The same as `<C-f>` / `<C-b>`. |
| `zt` / `zz` / `zb` | Put the cursor line at the top / middle / bottom of the window. The cursor keeps its column. |
| `z<CR>` / `z.` / `z-` | The same, and the cursor goes to the first non-blank character. |
| `{N}zt`, `{N}z<CR>`, … | The same for line `{N}`, moving the cursor there. |

Differences from vim:

- There is no `'scroll'` option, but a count does what it does in vim:
  `{N}<C-d>` and `{N}<C-u>` scroll `{N}` lines and the window remembers `{N}` for
  its next `<C-d>` and `<C-u>`, and `{N}<C-f>` / `{N}<C-b>` scroll `{N}` pages.
- There is no `zh`, `zl`, `zs`, `ze`, `zH` or `zL`. With `'nowrap'`, the view scrolls
  sideways when the cursor moves past the edge, or with the horizontal mouse wheel.
- There is no `'scrollbind'` or `'scrolljump'`. vim's `'smoothscroll'` is part of
  [`'displaymotion'`](../reference/options.md#displaymotion), below.

| Option | Scope | Default | Meaning |
| --- | --- | --- | --- |
| [`'scrolloff'`](../reference/options.md#scrolloff) (`'so'`) | window | `0` | Lines kept visible above and below the cursor. A large value such as `999` keeps the cursor line in the middle. |
| [`'sidescroll'`](../reference/options.md#sidescroll) (`'ss'`) | window | `1` | With `'nowrap'`, the fewest columns to scroll sideways at a time. `0` puts the cursor in the middle of the window when it runs off an edge. |
| [`'sidescrolloff'`](../reference/options.md#sidescrolloff) (`'siso'`) | window | `0` | Columns kept visible to the left and right of the cursor. |

### Long lines

| Option | Scope | Default | Meaning |
| --- | --- | --- | --- |
| [`'wrap'`](../reference/options.md#wrap) | window | off | Wrap lines longer than the window onto the next screen rows. Off, they run past the right edge and the view scrolls sideways. |
| [`'linebreak'`](../reference/options.md#linebreak) (`'lbr'`) | window | off | Wrap at a blank instead of in the middle of a word. |
| [`'breakindent'`](../reference/options.md#breakindent) (`'bri'`) | window | off | Indent the wrapped rows to match the start of the line. Tune with [`'breakindentopt'`](../reference/options.md#breakindentopt). |
| [`'showbreak'`](../reference/options.md#showbreak) (`'sbr'`) | window | `""` | Text drawn at the start of each wrapped row, such as `>>`. |

With `'wrap'` on, `gj`, `gk`, `g0`, `g^` and `g$` move by screen row; see
[Moving around](moving.md#lines-that-wrap).

### Scrolling by screen row

By default every scroll moves the view by whole buffer lines, so a long wrapped
line comes and goes in one step, and a line taller than the window can't be paged
through. [`'displaymotion'`](../reference/options.md#displaymotion) (`:set dmo`,
window-local, off by default) makes `<C-e>`, `<C-y>`, `<C-d>`, `<C-u>`, `<C-f>`,
`<C-b>`, the mouse wheel and the scroll that keeps the cursor in view move by screen
row instead. The window can then open partway through its top line; `<<<` over the
top row's first cells marks that the row isn't the start of its line. The same
option makes `j` and `k` move by screen row (see
[Moving around](moving.md#lines-that-wrap)) and `H`, `M` and `L` count rows. A
restored session or a buffer switch opens the view on the whole top line.

### Padding

[`'padding'`](../reference/options.md#padding) is a bemtvi option with no vim
equivalent: a blank margin, in cells, around everything in the window (the number
column, the text and the status line). It is window-local and `0` by default. The
value is CSS shorthand: `2` for every side, `1,4` for top and bottom 1 and left and
right 4, `1,2,3,4` for top, right, bottom, left. Separate the numbers with commas in
`:set padding=1,4`, since `:set` splits its argument at spaces; from Lua a string
with spaces works too (`btv.wo.padding = "1 4"`).

### Smooth scrolling

Scrolls of more than a line or a column slide into place instead of jumping. This is
on by default; `:set noscrollanim` turns it off. See
[Smooth scrolling](smooth-scrolling.md).

### The mouse wheel

The wheel scrolls the text. [`'mousescroll'`](../reference/options.md#mousescroll)
sets how far each step goes: the default `ver:3,hor:6` is 3 lines vertically and 6
columns horizontally. The mouse is enabled in the modes listed in
[`'mouse'`](../reference/options.md#mouse) (default `nvi`).

## The status line

Each window has a status line at its bottom.
[`'laststatus'`](../reference/options.md#laststatus) sets when: `0` never, `1` only
with two or more windows, `2` always (the default), `3` one status line for the whole
screen. See [The interface](interface.md).

## Sizes in a saved session

[`'relativesplits'`](../reference/options.md#relativesplits) and
[`'relativedocks'`](../reference/options.md#relativedocks) don't change where windows
go. They decide how a saved session records sizes: as a percentage of the screen, so
the layout scales to a different terminal size when it's restored, or as fixed cell
counts. `'relativesplits'` is on by default and `'relativedocks'` off. See
[Sessions and workspaces](sessions.md).
