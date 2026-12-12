# Options

Every option bemtvi has, in alphabetical order. The index below lists them with a
one-line summary; each entry gives the option's other spellings, its type, where
its value lives, and its default.

## Setting options

From the command line:

| Form | Effect |
| --- | --- |
| `:set {name}` | turn a boolean on |
| `:set no{name}`, `:set {name}!`, `:set inv{name}` | turn it off, toggle it |
| `:set {name}={value}` | set a number or string |
| `:set {name}?` | show the current value |
| `:setlocal …`, `:setglobal …` | the same, for only the local or only the global value |

Several settings can share one line: `:set ts=2 nonu`. A space inside a value is
escaped with a backslash (`:set statusline=%f\ %l`).

From Lua, `btv.o.{name}` reads and writes the effective value, `btv.bo[buf]` and
`btv.wo[win]` a buffer's or window's own, and `btv.go` the global one. The `vim.o`,
`vim.opt`, `vim.bo`, `vim.wo` and `vim.go` aliases do the same (see
[Configuration](../guide/configuration.md)). A workspace can override options for
one project with `btv.wso` (see [Workspaces](../manual/workspaces.md)).

Where bemtvi differs from vim:

- `:set` knows only the options on this page. Any other name fails with `E518`,
  and so do the forms `:set {name}&` (reset to default), `:set {name}+=…`, `-=`
  and `^=`, `:set {name}:{value}` and `:set all`. In Lua, `vim.opt.{name}:append()`
  works.
- The Lua surface is lenient on purpose, so a vim config loads: writing an unknown
  name through `btv.o` or `vim.o` stores the value and warns once, but the value
  has no effect.

Every buffer-local and window-local option has two values: the **local** one each buffer or window carries, and a **global** one that new buffers and windows are born from. `:set` writes both, `:setlocal` writes only the local value, and `:setglobal` writes only the global one. Queries split the same way: `:set x?` reads the current buffer's or window's value, `:setglobal x?` reads the global value. In Lua, `btv.o` (and `vim.o`, `vim.opt`) writes both, `btv.bo` / `btv.wo` write the local value, and `btv.go` (and `vim.go`, `vim.opt_global`) writes the global value. A new buffer copies the global values when it is created, so a `:setglobal tabstop=2` reaches files opened afterwards, never one already open. Three buffer options, `'commentstring'`, `'foldexpr'` and `'foldmarker'`, read the global value as a fallback whenever the buffer has none of its own, so their global value also reaches buffers that are already open. A split copies the window it was split from; the global window values seed a window that has no window to copy, such as a dock or the quickfix tab. Seven buffer options have no global value, because the file read or the buffer itself decides them: `'fileencoding'`, `'fileformat'`, `'bomb'`, `'endofline'`, `'modifiable'`, `'filetype'` and `'ts_highlight'`. `:setglobal` on one of them fails with `E5100: {name} has no global value`, and a `btv.go` write warns the same way and stores nothing. [Configuration](../guide/configuration.md) explains the tiers with examples.

## Index

| Option | Scope | What it does |
| --- | --- | --- |
| [`'autoindent'`](#autoindent) | buffer | Copy the indent of the previous line onto a new line. |
| [`'autopairs'`](#autopairs) | buffer | Auto-close and pair-edit brackets and quotes: ( [ { ' \". |
| [`'autoread'`](#autoread) | global | Reread a file when it changes on disk and was not modified here. |
| [`'background'`](#background) | global | Whether the colorscheme uses its light or dark palette; changing it reloads the scheme. |
| [`'bdclosetab'`](#bdclosetab) | global | Closing a tab's last buffer with :bd closes the tab (bemtvi). |
| [`'bomb'`](#bomb) | buffer | Write a byte-order mark (BOM) at the start of the file. |
| [`'breakindent'`](#breakindent) | window | Indent wrapped lines to line up with the start of the line. |
| [`'breakindentopt'`](#breakindentopt) | window | Tuning for 'breakindent' (e.g. shift:n, min:n, sbr). |
| [`'cmdheight'`](#cmdheight) | global | Rows the command line keeps: 1, or 0 to show it only while in use. |
| [`'colorcolumn'`](#colorcolumn) | window | Comma-separated text columns to highlight (a vertical ruler). |
| [`'commentstring'`](#commentstring) | buffer | Template for a line comment, where %s is the comment text. |
| [`'cursorline'`](#cursorline) | window | Highlight the screen line the cursor is on. |
| [`'displaymotion'`](#displaymotion) | window | Move j/k and scroll by display row on wrapped lines (gj/gk, smoothscroll). |
| [`'endofline'`](#endofline) | buffer | Whether the file's last line ends with a line break. |
| [`'equalalways'`](#equalalways) | global | Opening/closing a window re-equalizes all windows to even sizes. |
| [`'errorformat'`](#errorformat) | global | Scanf-like patterns used to parse :make / quickfix output. |
| [`'expandtab'`](#expandtab) | buffer | Insert spaces instead of a real &lt;Tab&gt; character. |
| [`'fileencoding'`](#fileencoding) | buffer | Character encoding written when the buffer is saved. |
| [`'fileencodings'`](#fileencodings) | global | Encodings tried, in order, when reading a file. |
| [`'fileformat'`](#fileformat) | buffer | Line-ending style written when saved: unix, dos, or mac. |
| [`'filetype'`](#filetype) | buffer | The buffer's filetype; drives syntax, indent, and plugins. |
| [`'fillchars'`](#fillchars) | window | Characters used to fill status lines and the end-of-buffer area. |
| [`'fixendofline'`](#fixendofline) | buffer | Add a missing line break to the last line when writing. |
| [`'foldcolumn'`](#foldcolumn) | window | Width of the gutter column that shows fold markers. |
| [`'foldenable'`](#foldenable) | window | Display closed folds collapsed; off shows every line. |
| [`'foldexpr'`](#foldexpr) | buffer | Expression folds are computed by (foldmethod=expr). |
| [`'foldlevel'`](#foldlevel) | window | Folds deeper than this display closed; 0 closes all. |
| [`'foldmarker'`](#foldmarker) | buffer | The start,end marker pair for foldmethod=marker. |
| [`'foldmethod'`](#foldmethod) | buffer | How folds are defined: manual, indent, expr, or marker. |
| [`'foldminlines'`](#foldminlines) | buffer | Minimum line span for a fold to display closed. |
| [`'foldnestmax'`](#foldnestmax) | buffer | Maximum nesting depth for computed (indent) folds. |
| [`'grepformat'`](#grepformat) | global | Format of :grep output (like 'errorformat'). |
| [`'grepprg'`](#grepprg) | global | Program run by :grep. |
| [`'guifont'`](#guifont) | global | Font and size used by GUI clients (e.g. \"Iosevka:h14\"). |
| [`'guiglyphoverflow'`](#guiglyphoverflow) | global | When a square one-cell glyph (a Nerd Font icon) may render at full size over the next cell: never, always, when-followed-by-space. |
| [`'guihlopacity'`](#guihlopacity) | global | Opacity (0-100) of the GUI's other backgrounds (selections, status lines, floats, ...); a float shows only the backdrop behind it. |
| [`'guimaximize'`](#guimaximize) | global | Whether the GUI's window opens maximized: remember (as it was when the GUI last closed), always, never. |
| [`'guiopacity'`](#guiopacity) | global | Opacity (0-100) of the GUI's Normal background; below 100 the window's backdrop (Mica, macOS vibrancy) shows through. |
| [`'guiposition'`](#guiposition) | global | Where the GUI's window opens: remember (where it was when the GUI last closed), centered. |
| [`'guisize'`](#guisize) | global | How large the GUI's window opens: remember (as it was when the GUI last closed), or a share of its screen, e.g. 60%x70%. |
| [`'history'`](#history) | global | Maximum number of entries kept in each command-line / search history ring. |
| [`'hlsearch'`](#hlsearch) | global | Highlight all matches of the last search pattern. |
| [`'httphost'`](#httphost) | global | Interface btv.http plugin mounts listen on; 0.0.0.0 exposes them to the LAN. |
| [`'httpport'`](#httpport) | global | Port btv.http plugin mounts listen on; 0 picks a free one. |
| [`'ignorecase'`](#ignorecase) | global | Ignore case when searching. |
| [`'imagepreview'`](#imagepreview) | global | Render image files as images instead of raw bytes. |
| [`'imdisable'`](#imdisable) | global | Keep the GUI's input method (IME) off. |
| [`'incsearch'`](#incsearch) | global | Show where the search pattern matches as you type it (also previews a `:s` / `:g` pattern on its command line). |
| [`'indentdetect'`](#indentdetect) | global | Let an opened file's own indentation set 'expandtab' and 'shiftwidth'. |
| [`'indentemptylines'`](#indentemptylines) | buffer | Let = indent blank lines instead of clearing them to column 0. |
| [`'laststatus'`](#laststatus) | global | When to show the status line: 0 never, 1 when &gt;1, 2 always, 3 global. |
| [`'linebreak'`](#linebreak) | window | Wrap long lines at a blank instead of cutting a word in half. |
| [`'list'`](#list) | window | Draw tabs, trailing blanks and other invisible characters visibly. |
| [`'listchars'`](#listchars) | window | Glyphs 'list' draws, as key:chars pairs (tab, space, trail, eol, …). |
| [`'makeprg'`](#makeprg) | global | Program run by :make. |
| [`'modeless'`](#modeless) | global | Edit like a GUI editor: type to insert, no Normal mode (GUI and web only). |
| [`'modifiable'`](#modifiable) | buffer | Allow the buffer's contents to be changed. |
| [`'mouse'`](#mouse) | global | Modes in which the mouse is enabled (e.g. a for all). |
| [`'mousemodel'`](#mousemodel) | global | What the mouse buttons do: popup, popup_setpos, or extend. |
| [`'mousescroll'`](#mousescroll) | global | Lines/columns scrolled per mouse-wheel step (ver:n,hor:n). |
| [`'mousetime'`](#mousetime) | global | Maximum time in ms between clicks for a multi-click. |
| [`'number'`](#number) | window | Show the absolute line number in front of each line. |
| [`'numberwidth'`](#numberwidth) | window | Minimum number of columns reserved for the line-number column. |
| [`'padding'`](#padding) | window | Per-window content margin, CSS shorthand (bemtvi extension). |
| [`'persisthistory'`](#persisthistory) | global | Where command-line / search history persists: none, workspace, global (comma list). |
| [`'pummaxwidth'`](#pummaxwidth) | global | Maximum width of the popup menu in columns; 0 is no maximum. |
| [`'qfdock'`](#qfdock) | global | Open quickfix/loclist as bottom-dock tabs (bemtvi) vs a split (vim). |
| [`'regexsyntax'`](#regexsyntax) | buffer | Regex dialect for search and substitute: pcre or vim. |
| [`'relativedocks'`](#relativedocks) | global | Save session dock sizes as % of the screen (vs absolute cells). |
| [`'relativenumber'`](#relativenumber) | window | Show line numbers relative to the cursor line. |
| [`'relativesplits'`](#relativesplits) | global | Save session split sizes as proportional % (scale with the terminal). |
| [`'report'`](#report) | global | Report a message when a command changes more than this many lines. |
| [`'scrollanim'`](#scrollanim) | global | Animate scrolling smoothly instead of jumping. |
| [`'scrollanimduration'`](#scrollanimduration) | global | Duration in ms of a smooth-scroll animation. |
| [`'scrollback'`](#scrollback) | global | Maximum number of lines kept in a terminal buffer's scrollback. |
| [`'scrolloff'`](#scrolloff) | window | Minimum screen lines to keep above and below the cursor. |
| [`'shiftwidth'`](#shiftwidth) | buffer | Number of spaces used for each step of (auto)indent. |
| [`'showbreak'`](#showbreak) | window | String shown at the start of each wrapped (continuation) line. |
| [`'showcmd'`](#showcmd) | global | Show the partly-typed command (or the selection size) in the last line. |
| [`'showtabline'`](#showtabline) | global | When to show the tab line: 0 never, 1 when &gt;1 tab, 2 always. |
| [`'sidescroll'`](#sidescroll) | window | Minimum number of columns to scroll horizontally at a time. |
| [`'sidescrolloff'`](#sidescrolloff) | window | Minimum columns to keep to the left and right of the cursor. |
| [`'signcolumn'`](#signcolumn) | window | When to draw the sign column: auto, yes, or no (with an optional width). |
| [`'smartcase'`](#smartcase) | global | Override 'ignorecase' when the search pattern has uppercase. |
| [`'smartindent'`](#smartindent) | buffer | Bracket-aware autoindent: deeper after { ( [, dedent on closers. |
| [`'softtabstop'`](#softtabstop) | buffer | Spaces a &lt;Tab&gt; feels like while editing (-1 follows 'shiftwidth'). |
| [`'statusline'`](#statusline) | global | Format string controlling the status line's contents. |
| [`'switchbuf'`](#switchbuf) | global | How a jump picks its window (useopen, usetab, split, …). |
| [`'tabline'`](#tabline) | global | Format string controlling the tab line's contents. |
| [`'tabstop'`](#tabstop) | buffer | Number of spaces a &lt;Tab&gt; in the file is displayed as. |
| [`'timeout'`](#timeout) | global | Wait timeoutlen for a mapped sequence to complete (off: forever). |
| [`'timeoutlen'`](#timeoutlen) | global | Time in ms to wait for a mapped sequence to complete. |
| [`'ts_highlight'`](#ts_highlight) | buffer | Enable tree-sitter highlighting for this buffer. |
| [`'undolevels'`](#undolevels) | buffer | How many undo states the history keeps (-1 records none). |
| [`'winhighlight'`](#winhighlight) | window | Per-window highlight-group remap, e.g. \"Normal:NormalSB\". |
| [`'workspacepersistunnamed'`](#workspacepersistunnamed) | global | Persist modified [No Name] buffers (with contents) in a workspace session. |
| [`'wrap'`](#wrap) | window | Wrap long lines to the window width instead of scrolling off-screen. |
| [`'wrapscan'`](#wrapscan) | global | Searches wrap around the end of the file. |

## All options

### 'autoindent' {#autoindent}

`'ai'` · boolean · buffer · default: off

When on, a new line opened with `o`, `O` or `<CR>` in Insert mode copies the indent of the previous non-blank line. It is the plainest of the indent sources, and the last one consulted: a tree-sitter indent verdict wins first, then a `btv.indent.expr` rule, then [`'smartindent'`](#smartindent), and only then `'autoindent'`. With all of them off, a new line starts at column 0. A buffer whose filetype has tree-sitter indent queries copies the previous indent even with `'autoindent'` off, wherever the query has no verdict for the line. See [Indentation](../manual/indentation.md).

### 'autopairs' {#autopairs}

boolean · buffer · default: off

bemtvi-only. When on, typing an opening `(`, `[`, `{`, `'` or `"` inserts its closer too and leaves the cursor between them. Typing the closer over one that was inserted this way steps past it instead of adding another, `<BS>` between an empty pair deletes both characters, and `<CR>` between a pair puts the closer on its own line, dedented. Vim has no built-in equivalent; this replaces an auto-pairs plugin. See [Insert mode](../manual/insert.md).

### 'autoread' {#autoread}

`'ar'` · boolean · global · default: on

Reloads a buffer from disk when its file changed outside bemtvi and the buffer has
no unsaved edits. bemtvi watches every file-backed buffer and runs
[`:checktime`](ex-commands.md#checktime) by itself when the file changes, so with
`'autoread'` on an untouched buffer follows the file without a prompt. With it off,
the change is reported (`W11`) and the buffer is left alone until you reload it with
`:edit!`. A buffer with unsaved edits is never reloaded, whatever this option says:
that is the `W12` conflict, and you decide which side wins.

Vim's default is off; bemtvi's, like neovim's, is on. See
[Files and buffers](../manual/files.md).

### 'background' {#background}

`'bg'` · string · global · default: `dark`

Tells the colorscheme whether to use its `light` or its `dark` palette. Those are
the only two values; anything else is refused with `E474`. bemtvi draws nothing
from it itself. Changing it reloads the loaded colorscheme, as vim does, so a scheme
that has both palettes switches at once.

### 'bdclosetab' {#bdclosetab}

`'bdct'` · boolean · global · default: on

When on, [`:bdelete`](ex-commands.md#bdelete) of the only buffer a tab page shows
closes that tab instead of loading another buffer into its window. It applies to
every tab the deleted buffer was the only buffer of, not just the current one, so
`:%bd` in a session with one buffer per tab leaves only the tabs whose buffers
survived. A tab whose windows still show other buffers is never closed, and the last
tab always stays. With it off, `:bd` behaves the vim way and the tab stays with
another buffer in it. bemtvi-only.

### 'bomb' {#bomb}

boolean · buffer · default: off

Whether a write puts a byte-order mark at the start of the file. Reading a file that starts with a BOM turns it on for that buffer, so the BOM survives a save; turn it off to drop the BOM on the next write. Has no global value: `:setglobal bomb` fails with `E5100`. See [Files and buffers](../manual/files.md).

### 'breakindent' {#breakindent}

`'bri'` · boolean · window · default: off

When on, each continuation row of a wrapped line starts at the line's own indent, so the wrapped text hangs under the line instead of starting at the window's left edge. The indent, plus any [`'showbreak'`](#showbreak), takes cells from the continuation row. Only has an effect with [`'wrap'`](#wrap) on; [`'breakindentopt'`](#breakindentopt) tunes it.

### 'breakindentopt' {#breakindentopt}

`'briopt'` · string · window · default: empty

A comma-separated list of tweaks to [`'breakindent'`](#breakindent). bemtvi honors one item:

| Item | Effect |
| --- | --- |
| `sbr` | Draw [`'showbreak'`](#showbreak) inside the indent, so the wrapped text still lines up under the line's indent. Without it, `'showbreak'` is added after the indent. |

Vim's other items (`shift:{n}`, `min:{n}`, `list:{n}`, `column:{n}`) are accepted and stored but have no effect.

### 'cmdheight' {#cmdheight}

`'ch'` · number · global · default: `1`

How many screen rows the command line keeps. At `1` the bottom row is always the
command line. At `0` the windows get that row too, and the command line is drawn
over the bottom row only while it is in use: while you type a `:`, `/` or `?` line
or answer a prompt, and while a message is up. It is drawn on top rather than
making room, so the text doesn't jump when you press `:` (the one exception is
below: a cursor on a covered text row).

At `0` a message comes down when you press the next key or click (a click needs
[`'mouse'`](#mouse) on for the mode). A plain message also comes down by itself
after 5 seconds; an error, a numbered warning such as `W12` and a question waiting
for its answer stay until you act. A message that arrives while you are typing a command line waits
behind it, and its time starts once the line closes. A click on the command line
or a message lands on it, not on the window row underneath. When a window has no
status line below it (`'laststatus'` `0`, or `1` with one window), its bottom text
row is the covered one, and the view keeps the cursor above it while it is covered:
with the cursor on that row, the text scrolls up one line when the row appears.

The partly typed command ([`'showcmd'`](#showcmd)) and `recording @a` move to the
status line: the built-in one shows both at its right while `'cmdheight'` is `0`,
in the current window's line only. A [`'statusline'`](#statusline) format places
the partly typed command with `%S` (it has no item for the recording), and a
[`btv.statusline`](../api/btv.statusline.md) layout places both with the `showcmd`
and `macro` segments. With no status line drawn at all, `recording @a` stays on the
command row. The `-- TERMINAL --` hint, the under-cursor diagnostic message and the
chips of hidden docks aren't shown, since each would bring the row up for something
that isn't a message (and the hint would cover a terminal's last row).

Values above `1` are refused with `E474`: bemtvi has no taller message area.

### 'colorcolumn' {#colorcolumn}

`'cc'` · string · window · default: empty

A comma-separated list of screen columns to highlight with the `ColorColumn` group, as vertical rulers down the text: `:set colorcolumn=80,120`. Only absolute column numbers count. Vim's `+{n}` and `-{n}` entries, which are relative to `'textwidth'`, are kept in the value but draw nothing, because bemtvi has no `'textwidth'`. Other entries that are not numbers are ignored the same way, without an error.

### 'commentstring' {#commentstring}

`'cms'` · string · buffer · default: empty

The template the comment operator wraps lines with, where `%s` stands for the line's text: `-- %s` for Lua, `// %s` for Rust. When the buffer has no value of its own, bemtvi uses the global value if one is set, and otherwise the default for the buffer's [`'filetype'`](#filetype). `:set commentstring?` shows the template in effect, wherever it came from; `:setglobal commentstring?` shows only the global value. Setting it to empty, or `:set commentstring&`, clears the buffer's own value. The global value is a fallback that applies at the moment the template is read, so `:setglobal commentstring=…` reaches buffers that are already open, unlike vim, where every buffer holds its own copy. Write a value with spaces through Lua (`btv.bo.commentstring = "# %s"`) or escape the space on the `:set` line (`:set cms=#\ %s`). See [Changing text](../manual/changing.md).

### 'cursorline' {#cursorline}

`'cul'` · boolean · window · default: off

When on, the screen line the cursor is on is drawn with the `CursorLine` highlight group.

### 'displaymotion' {#displaymotion}

`'dmo'` · boolean · window · default: off

bemtvi-only. Makes a window move by screen row on wrapped lines, for the cursor and for the view. Only matters with [`'wrap'`](#wrap) on.

- `j`, `k`, `<Down>` and `<Up>` step display rows, like `gj` and `gk`, and keep the cursor's column across short rows. A count and an operator still count buffer lines: `2j` moves two lines down and `dj` deletes two lines, so `'relativenumber'` jumps keep working.
- Every scroll moves the view by screen row: `<C-e>` and `<C-y>`, `<C-d>`, `<C-u>`, `<C-f>` and `<C-b>`, the mouse wheel, and the scroll that keeps the cursor in view. The window can open partway through its top line, and `<<<` over the top row's first cells marks that the row is not the start of its line.
- `H`, `M` and `L` count the rows on screen instead of buffer lines.

This is vim's `'smoothscroll'` together with the usual `j`→`gj` mapping, without the mapping's broken counts. Where it differs from vim: a partial top line is counted in screen rows, and [`btv.win.saveview()`](../api/btv.win.md) reports both vim's `skipcol` and bemtvi's `skiprow`; `btv.win.restview()` and `btv.win.set_topline()` take `skiprow`. A restored session, shada or buffer switch opens the view on its whole top line. See [Moving around](../manual/moving.md#lines-that-wrap) and [Scrolling](../manual/windows.md#scrolling).

### 'endofline' {#endofline}

`'eol'` · boolean · buffer · default: off

Whether the buffer's text ends with a line break. bemtvi sets it from the file when it reads one, and a write leaves the final line unterminated when it is off and [`'fixendofline'`](#fixendofline) is off too. Under the default `'fixendofline'`, a write always ends the last line, so this option only matters when you opt out. It differs from vim for a buffer with no file behind it: vim reports `'endofline'` on for one, bemtvi reports it off, because the empty text has no line break. Has no global value: `:setglobal endofline` fails with `E5100`. See [Files and buffers](../manual/files.md).

### 'equalalways' {#equalalways}

`'ea'` · boolean · global · default: on

When on, opening or closing a window makes all windows the same size again, the
same pass `<C-w>=` runs. So three `:split`s give three equal windows. With it off, a
new window takes its space from the window it split, a closed window's space goes
to a neighbor, and the sizes only even out when you press `<C-w>=`. See
[Windows, tabs and docks](../manual/windows.md).

### 'errorformat' {#errorformat}

`'efm'` · string · global · default: formats for GCC-style compilers and `make` (below)

The patterns [`:make`](ex-commands.md#make), [`:cbuffer`](ex-commands.md#cbuffer)
and the other quickfix commands that read compiler output use to turn lines into
quickfix entries. [`:grep`](ex-commands.md#grep) uses [`'grepformat'`](#grepformat)
instead. The value is a comma-separated list of formats, tried in order on each
line. The grammar is vim's, ported in full:

| Item | Matches |
| --- | --- |
| `%f` | a file name |
| `%l`, `%e` | the line number, the end line number |
| `%c`, `%k` | the column, the end column |
| `%v` | a screen column |
| `%t` | the error type, one character (`E`, `W`, `I`, `N`) |
| `%n` | an error number |
| `%m` | the message |
| `%r` | the rest of a single-line message, for the `%O`/`%P`/`%Q` prefixes |
| `%p` | a pointer line (`---^`): its length gives the column |
| `%s` | a search pattern to find the line |
| `%o` | a module name |
| `%b` | a buffer number |
| `%*{conv}` | like `%{conv}` but not stored (`%*\d` skips a number) |
| `%%` | a literal `%` |

A format can start with a prefix that says how the line is used: `%E`, `%W`, `%I`,
`%N` start a multi-line error, warning, info or note; `%A` starts a multi-line
message of no type; `%C` continues one and `%Z` ends it; `%G` is a general message;
`%D` and `%X` enter and leave a directory (so later `%f` names resolve in it); `%O`,
`%P` and `%Q` handle a file stack. `%-` before a prefix drops the matched line,
`%+` keeps the whole line as the message. A bad prefix fails with `E376`.

Inside a format the pattern items are vim's (`%*\d`, `%\?`, `\,` for a literal
comma), whatever [`'regexsyntax'`](#regexsyntax) says. An empty value leaves the
parser with nothing to match; `:set errorformat&` restores the default, which is:

```
%*[^"]"%f"%*\D%l: %m,"%f"%*\D%l: %m,%-Gg%\?make[%*\d]: *** [%f:%l:%m,%-Gg%\?make: *** [%f:%l:%m,%-G%f:%l: (Each undeclared identifier is reported only once,%-G%f:%l: for each function it appears in.),%-GIn file included from %f:%l:%c:,%-GIn file included from %f:%l:%c\,,%-GIn file included from %f:%l:%c,%-GIn file included from %f:%l,%-G%*[ ]from %f:%l:%c,%-G%*[ ]from %f:%l:,%-G%*[ ]from %f:%l\,,%-G%*[ ]from %f:%l,%f:%l:%c:%m,%f(%l):%m,%f:%l:%m,"%f"\, line %l%*\D%c%*[^ ] %m,%D%*\a[%*\d]: Entering directory %*[`']%f',%X%*\a[%*\d]: Leaving directory %*[`']%f',%D%*\a: Entering directory %*[`']%f',%X%*\a: Leaving directory %*[`']%f',%DMaking %*\a in %f,%f|%l| %m
```

Unlike vim, `'errorformat'` is global only: there is no buffer-local value. See
[Quickfix and location lists](../manual/lists.md).

### 'expandtab' {#expandtab}

`'et'` · boolean · buffer · default: off

When on, `<Tab>` in Insert mode inserts spaces instead of a tab character, and the shift operators `>>` and `<<` indent with spaces. How many spaces `<Tab>` inserts comes from [`'softtabstop'`](#softtabstop). The global `'indentdetect'` option, on by default, sets `'expandtab'` per buffer from the indentation a file already uses when it is read, so a file indented with tabs keeps tabs even if your config turns `'expandtab'` on. See [Indentation](../manual/indentation.md) and [Indent detection](../manual/indent-detection.md).

### 'fileencoding' {#fileencoding}

`'fenc'` · string · buffer · default: `utf-8`

The character encoding the buffer is written in. The text in the editor is always UTF-8; this names the encoding the file is converted to on write. Reading a file sets it to the encoding detected from the file (see the global `'fileencodings'`). It accepts the encoding labels of the WHATWG Encoding Standard (`utf-8`, `utf-16le`, `latin1`, `shift_jis`, `windows-1251`, …) plus vim's names for the CJK encodings; an empty value means `utf-8`, and an unknown name fails with `E474`. `latin1` is read and written as `windows-1252`. Changing it marks the buffer modified, since the next write will produce different bytes. To re-read a file in a different encoding, use `:edit ++enc={encoding}`. Has no global value: `:setglobal fileencoding` fails with `E5100`. See [Files and buffers](../manual/files.md).

### 'fileencodings' {#fileencodings}

`'fencs'` · string · global · default: `ucs-bom,utf-8,latin1`

The encodings tried, in order, when a file is read. The first that decodes the file
wins and becomes the buffer's [`'fileencoding'`](#fileencoding). `ucs-bom` means
"look for a byte-order mark"; the other entries are encoding names. Keep a fallback
that never fails, such as `latin1`, last. Every entry is checked when you set it,
and an unknown name is refused with `E474`. `:edit ++enc={name}` reads one file in
a given encoding regardless of this list. See [Files and buffers](../manual/files.md).

### 'fileformat' {#fileformat}

`'ff'` · string · buffer · default: `unix`

The line ending a write uses. Reading a file sets it from the line endings found in the file.

| Value | Line ending |
| --- | --- |
| `unix` | `\n` |
| `dos` | `\r\n` |
| `mac` | `\r` |

Any other value fails with `E474`. Changing it marks the buffer modified. Has no global value: `:setglobal fileformat` fails with `E5100`. See [Files and buffers](../manual/files.md).

### 'filetype' {#filetype}

`'ft'` · string · buffer · default: empty

The buffer's file type, which picks the tree-sitter language for highlighting, folding and indent, the default [`'commentstring'`](#commentstring), and which `FileType` autocommands and language servers attach. bemtvi detects it when a file is opened; setting it forces a different language onto the buffer (`:set filetype=python`), and setting it to empty clears it. `:set filetype&` goes back to the detected filetype, where vim resets it to empty. `:setfiletype {type}` does the same as `:set filetype={type}` but requires an argument. Has no global value: `:setglobal filetype` fails with `E5100`. Whether tree-sitter highlighting is drawn is the separate [`'ts_highlight'`](#ts_highlight). See [Language features](../manual/language.md).

### 'fillchars' {#fillchars}

`'fcs'` · string · window · default: empty

A comma-separated list of `{item}:{char}` pairs choosing the characters drawn in structural spots. Each `{char}` is exactly one character. bemtvi draws one item:

| Item | Default | Used for |
| --- | --- | --- |
| `eob` | `~` | rows past the end of the buffer |

`:set fillchars=eob:\ ` blanks those rows. Vim's other items (`vert`, `fold`, `foldopen`, `foldclose`, `foldsep`, `diff`, `msgsep`, `horiz`, `horizup`, `horizdown`, `vertleft`, `vertright`, `verthoriz`, `stl`, `stlnc`) are accepted, so a vim config sets cleanly, but have no effect. An unknown item or a value longer than one character fails with `E474`.

### 'fixendofline' {#fixendofline}

`'fixeol'` · boolean · buffer · default: on

When on, a write adds a line break after the last line if the file did not have one. Turn it off to write a file that lacks a final line break back byte for byte, as [`'endofline'`](#endofline) recorded it. An empty buffer is never given a line break. Same default as vim.

### 'foldcolumn' {#foldcolumn}

`'fdc'` · number · window · default: 0

The width, in cells, of a gutter column to the left of the sign and number columns that shows the folds: `-` and `│` for an open fold, `+` for a closed one. `0` hides it. The maximum is 12; a larger value fails with `E474`. See [Folding](../manual/folding.md).

### 'foldenable' {#foldenable}

`'fen'` · boolean · window · default: on

When off, every line is shown and closed folds stay closed but don't collapse; turning it back on collapses them again. `zn` turns it off, `zN` turns it on, and `zi` toggles it. See [Folding](../manual/folding.md).

### 'foldexpr' {#foldexpr}

`'fde'` · string · buffer · default: empty

The expression that gives each line's fold level when [`'foldmethod'`](#foldmethod) is `expr`. It is a Lua expression, evaluated in bemtvi's expression sandbox, that sees the line's text as `line` and its number as `lnum` and returns a vim fold level (`1`, `'>1'`, `'<1'`, `'='`, …); it is not a vimscript expression. Two values need no expression: `v:lua.btv.treesitter.foldexpr()` folds by the tree-sitter syntax tree and `v:lua.btv.lsp.foldexpr()` by the language server's folding ranges (the spellings without `v:lua.` or `()`, and `vim.treesitter.foldexpr`, work too). Set it through Lua, since an expression contains spaces: `btv.bo.foldexpr = "…"`. Like [`'commentstring'`](#commentstring), a buffer with no value of its own reads the global value at the time it is used, so `:setglobal foldexpr=…` reaches open buffers. See [Folding](../manual/folding.md) and [Expressions](../manual/expressions.md).

### 'foldlevel' {#foldlevel}

`'fdl'` · number · window · default: 0

Folds nested deeper than this level are shown closed, and folds at this level or shallower are open. `0` closes every fold, `1` shows the outermost level open, and a large value opens them all. Changing it re-applies to the folds computed from [`'foldmethod'`](#foldmethod) `indent`, `expr` and `marker`; folds made by hand under `manual` keep their own open or closed state and ignore it. See [Folding](../manual/folding.md).

### 'foldmarker' {#foldmarker}

`'fmr'` · string · buffer · default: `{{{,}}}`

The start and end markers, separated by a comma, that bound a fold when [`'foldmethod'`](#foldmethod) is `marker`. A line containing the start marker opens a fold and a line containing the end marker closes it; folds nest by counting markers, or take an explicit level from a number after the marker (`{{{2`). The value must be two different, non-empty markers, or it fails with `E474`. Like [`'commentstring'`](#commentstring), a buffer with no value of its own reads the global value at the time it is used, so `:setglobal foldmarker=…` reaches open buffers. See [Folding](../manual/folding.md).

### 'foldmethod' {#foldmethod}

`'fdm'` · string · buffer · default: `manual`

How the buffer's folds are made. Changing it rebuilds the folds.

| Value | Folds come from |
| --- | --- |
| `manual` | `zf`, `:fold` and the other fold commands |
| `indent` | each line's indent, in steps of [`'shiftwidth'`](#shiftwidth) |
| `expr` | [`'foldexpr'`](#foldexpr) |
| `marker` | the [`'foldmarker'`](#foldmarker) strings in the text |

Vim's `syntax` and `diff` are not supported and say so when set; any other value fails with `E474`. See [Folding](../manual/folding.md).

### 'foldminlines' {#foldminlines}

`'fml'` · number · buffer · default: 1

A computed fold is shown closed only when it spans more than this many lines; a smaller fold stays open whatever its level. The default `1` means a fold needs at least two lines to collapse. Folds made by hand under `manual` ignore it. See [Folding](../manual/folding.md).

### 'foldnestmax' {#foldnestmax}

`'fdn'` · number · buffer · default: 20

The deepest nesting a computed [`'foldmethod'`](#foldmethod) produces; deeper levels are folded into this one. `0` is allowed. Folds made by hand under `manual` ignore it. See [Folding](../manual/folding.md).

### 'grepformat' {#grepformat}

`'gfm'` · string · global · default: `%f:%l:%c:%m,%f:%l:%m,%f:%l%m,%f %l%m`

The formats that turn [`:grep`](ex-commands.md#grep) and `:lgrep` output into
quickfix entries. The grammar is [`'errorformat'`](#errorformat)'s. The default reads
`file:line:col:text` and `file:line:text`. `:set grepformat&` restores it.

### 'grepprg' {#grepprg}

`'gp'` · string · global · default: `grep -n $* /dev/null`

The command [`:grep`](ex-commands.md#grep) and `:lgrep` run. `$*` is replaced by the
command's arguments; with no `$*`, the arguments are appended. The command runs
through `sh -c` with its error output merged into its output, and the result is
parsed with [`'grepformat'`](#grepformat). An empty value fails with `E91`, and
`:set grepprg&` restores the default. To use ripgrep:

```lua
btv.o.grepprg = "rg --vimgrep $*"
```

[`:vimgrep`](ex-commands.md#vimgrep) searches inside the editor and doesn't use this
option. The browser build without a daemon can't start processes, so `:grep` fails
there with an error.

### 'guifont' {#guifont}

`'gfn'` · string · global · default: empty

The fonts the GUI and the browser draw text with: a comma-separated fallback list,
then the size. For each character, the first font in the list that has it is used.

```vim
:set guifont=JetBrains\ Mono,Symbols\ Nerd\ Font\ Mono[scale=0.9]:h14
```

Each font name can take options in brackets, separated by `;`: `weight` (1–1000 or a
name such as `bold`), `scale` (a factor up to 4) and `features` (OpenType features
such as `+ss01 -calt`). `:h{size}` after the list sets the size. A
malformed value is refused with `E474` and the current font stays; a font that isn't
installed is skipped and named on the message line. Empty means the client's own
default font. [`btv.ui.font()`](../api/btv.ui.md) writes this option from a Lua
table. The terminal client draws with the terminal's font and ignores it.

[Fonts](../manual/fonts.md) covers the syntax, the per-font options, the default
fonts and what the browser supports. bemtvi's list syntax is Neovide's, not vim's
(vim's `'guifont'` takes no fallback list or per-font options).

### 'guiglyphoverflow' {#guiglyphoverflow}

string · global · default: empty

Whether a square glyph that takes one cell, such as a Nerd Font icon, is drawn at
its natural size and spills into the next cell, or shrunk to fit its cell:

| Value | The icon |
| --- | --- |
| `never` | is always shrunk to one cell |
| `always` | always draws at full size over the next cell |
| `when-followed-by-space` | draws at full size only when the next cell is a space |

`space` and `whenfollowedbyspace` are accepted for the third, and `_` for `-`. Any
other value is refused with `E474`. Empty uses the client's own setting, which in
the GUI is its `--glyph-overflow` flag. The GUI and the browser honor it; the
terminal client can't, because the terminal draws the glyphs. bemtvi-only (the modes
are wezterm's). See [Fonts](../manual/fonts.md).

### 'guihlopacity' {#guihlopacity}

number · global · default: `100`

How opaque, in percent (0–100), the native GUI paints every background other than
`Normal`'s: the selection, search matches, the cursor line, status lines,
highlight-group backgrounds, a dock's own background, floats and popups. A float
clears what is under it first, so below `100` only the window backdrop shows behind
it. A value above `100` is refused with `E474`, a negative one with `E487`. Goes with
[`'guiopacity'`](#guiopacity); the terminal client and the browser ignore it.
bemtvi-only.

### 'guimaximize' {#guimaximize}

string · global · default: `remember`

Whether the native GUI's window opens maximized:

| Value | The window |
| --- | --- |
| `remember` | opens as it was when the GUI last closed |
| `always` | opens maximized; setting it also maximizes the window now |
| `never` | opens restored; setting it also restores the window now |

The value is not case-sensitive. Anything else is refused with `E474`. The window
opens before your config runs, so the GUI saves its state when it closes and opens
that way the next time. Only the native GUI reads it. bemtvi-only. See
[Clients](../manual/clients.md).

### 'guiopacity' {#guiopacity}

number · global · default: `100`

How opaque, in percent (0–100), the native GUI paints the `Normal` background. Below
`100` the window's backdrop shows through: Mica on Windows, the vibrancy behind the
window on macOS. Text and the other backgrounds stay opaque; set
[`'guihlopacity'`](#guihlopacity) to thin those too. A value above `100` is refused
with `E474`, a negative one with `E487`. The terminal client and the browser have no
backdrop and ignore it. bemtvi-only.

### 'guiposition' {#guiposition}

string · global · default: `remember`

Where the native GUI's window opens: `remember` (where it was when the GUI last
closed) or `centered` (centered on its screen; setting it also centers the window
now). Anything else is refused with `E474`. Where the platform places windows itself
(GTK, Wayland), the GUI can't move the window and says so. Only the native GUI reads
it. bemtvi-only.

### 'guisize' {#guisize}

string · global · default: `remember`

How large the native GUI's window opens: `remember` (as it was when the GUI last
closed), or a share of the screen's work area written `{W}%x{H}%`, each a whole
percentage from 1 to 100:

```vim
:set guisize=60%x70%
```

Setting a share also resizes the window now. Anything else is refused with `E474`.
Only the native GUI reads it. bemtvi-only.

### 'history' {#history}

`'hi'` · number · global · default: `10000`

How many entries each history keeps: the `:` command-line history, the `/` search
history, and each [`btv.ui.input`](../api/btv.ui.md) prompt's history. The newest
entries are kept, and lowering the value trims the histories at once. `0` keeps no
history. At most 10000 entries per history survive a restart, even when the value is
higher. Where history is saved is [`'persisthistory'`](#persisthistory).

### 'hlsearch' {#hlsearch}

`'hls'` · boolean · global · default: on

Highlights every match of the last search pattern, in every window, with the
`Search` highlight group. [`:nohlsearch`](ex-commands.md#nohlsearch) hides the
highlighting until the next search; the option stays on. Vim's default is off;
bemtvi's, like neovim's, is on. See [Searching and patterns](../manual/patterns.md).

### 'httphost' {#httphost}

string · global · default: `127.0.0.1`

The network interface that [`btv.http.mount`](../api/btv.http.md) serves plugin
pages on. The default is loopback only: the pages a plugin mounts are reachable from
this machine and nowhere else. `0.0.0.0` exposes every mounted plugin to your local
network. A mount's handler is Lua running with the editor's full authority, so only
do that on a network you trust. It is a user option so that this decision stays
yours: a plugin can't make it by being loaded.

Nothing listens until the first mount. Changing the option while mounts are live
moves them to the new address. bemtvi-only.

### 'httpport' {#httpport}

number · global · default: `0`

The port [`btv.http.mount`](../api/btv.http.md) serves plugin pages on. `0` picks a
free port, so two editors never collide; set a port for a stable URL you can
bookmark. A value outside 0–65535 is refused with `E474`. If the port is taken, the
mount fails rather than moving to another port. Nothing listens until a plugin
mounts, and changing the option while mounts are live moves them to the new port.
bemtvi-only. See [`'httphost'`](#httphost).

### 'ignorecase' {#ignorecase}

`'ic'` · boolean · global · default: off

Makes searches ignore case: `/`, `?`, `n`, `N`, `*`, `#`, the pattern of
[`:substitute`](ex-commands.md#substitute) and [`:global`](ex-commands.md#global),
and [`:vimgrep`](ex-commands.md#vimgrep). [`'smartcase'`](#smartcase) turns it back
off for a pattern with an uppercase letter. [Helix mode](../manual/helix-mode.md)
searches use their own smart case and ignore both options. See
[Searching and patterns](../manual/patterns.md).

### 'imagepreview' {#imagepreview}

`'imgp'` · boolean · global · default: off

When on, opening an image file (`png`, `jpg`, `gif`, `webp`, and the other formats
[Image previews](../manual/image-previews.md) lists) shows the picture instead of its
bytes as text. The buffer stays empty and keeps the file's name. When off, an image
opens as ordinary binary text. Every client draws the image: the terminal with the
terminal's graphics protocol where it has one, the GUI and the browser natively.
bemtvi-only.

### 'imdisable' {#imdisable}

`'imd'` · boolean · global · default: off

Keeps the platform's input method (a Japanese, Chinese or Korean IME) off while it is
set. Off by default, so input methods compose in every mode. To turn the IME off in
Normal mode only, set it from a `ModeChanged` autocmd; to toggle it, map
`:set imdisable!`. Only the native GUI (and an app embedding it) honors it: in the
terminal client the terminal owns the input method.

### 'incsearch' {#incsearch}

`'is'` · boolean · global · default: on

Shows the match while you type a search: the cursor and the view move to where the
pattern would land, and the matches light up, without changing the last search
until you press `<CR>`. It also previews a `:s`, `:g` or `:v` command line: while you
type the pattern its matches light up on the lines the command would act on, and once
you type the replacement of a `:s`, each match shows struck out with its replacement
next to it. bemtvi has no separate `'inccommand'`; this option governs both. Vim's
default is off; bemtvi's, like neovim's, is on. See
[Searching and patterns](../manual/patterns.md).

### 'indentdetect' {#indentdetect}

`'idt'` · boolean · global · default: on

Lets a file's own indentation set the buffer's [`'expandtab'`](#expandtab) and
[`'shiftwidth'`](#shiftwidth) when it is read. A file indented with tabs gets
`noexpandtab` and a `'shiftwidth'` of `0` (follow `'tabstop'`); a file indented with
spaces gets `expandtab` and the step its lines use. A file that shows no clear style
keeps your settings. Detection runs before `BufReadPost`, so an autocmd or an
`.editorconfig` plugin still has the last word. With it off, every buffer uses the
values your config set. bemtvi-only (vim-sleuth's behavior, built in). See
[Indent detection](../manual/indent-detection.md).

### 'indentemptylines' {#indentemptylines}

`'iel'` · boolean · buffer · default: off

bemtvi-only. Decides what the `=` operator does to blank lines. Off, `=` clears them to column 0, as vim and neovim do. On, `=` gives a blank line the indent of the block it sits in. Lines opened with `o` or `<CR>` are indented either way. See [Indentation](../manual/indentation.md).

### 'laststatus' {#laststatus}

`'ls'` · number · global · default: `2`

When windows have a status line:

| Value | Status lines |
| --- | --- |
| `0` | never |
| `1` | only when there are at least two windows |
| `2` | always, one per window |
| `3` | one global status line at the bottom, for the current window |

A value above `3` is refused with `E474`. What the line shows is
[`'statusline'`](#statusline) or a [`btv.statusline`](../api/btv.statusline.md)
layout. See [The interface](../manual/interface.md).

### 'linebreak' {#linebreak}

`'lbr'` · boolean · window · default: off

When on, a wrapped line breaks at a space or tab instead of in the middle of a word. A word too long to fit a row on its own still breaks at the window edge. Only has an effect with [`'wrap'`](#wrap) on. bemtvi breaks only at blanks: there is no `'breakat'` option, so it does not also break after `-`, `.`, `/` or `,` as vim does.

### 'list' {#list}

`'showwhitespace'` · boolean · window · default: off

When on, tabs, spaces, trailing blanks, non-breaking spaces and line ends are drawn with the glyphs [`'listchars'`](#listchars) names. Only the display changes: the text is untouched and each glyph takes the width of the character it stands for, so cursor columns stay where they were. `'showwhitespace'` is a bemtvi alias.

### 'listchars' {#listchars}

`'lcs'`, `'whitespacechars'` · string · window · default: `tab:→ ,space:·,trail:•,nbsp:◦,eol:¬`

The glyphs [`'list'`](#list) draws, as a comma-separated list of `{item}:{chars}` pairs. Each glyph must be a single printable character one cell wide.

| Item | Glyphs | Drawn for |
| --- | --- | --- |
| `tab:xy[z]` | two or three | a tab: `x`, then `y` for the cells after it, with `z` on the last cell when given |
| `space:c` | one | every space no more specific item claims |
| `multispace:c…` | one or more | a run of two or more spaces, the glyphs repeating; wins over `space` |
| `lead:c` | one | the spaces at the start of a line; wins over `space` and `multispace` |
| `leadmultispace:c…` | one or more | a leading run of two or more spaces; wins over `lead` |
| `trail:c` | one | the blanks at the end of a line; wins over every other space item |
| `nbsp:c` | one | a non-breaking space |
| `eol:c` | one | the end of each line |
| `extends:c` | one | the last column, when [`'wrap'`](#wrap) is off and the line runs past the right edge |
| `precedes:c` | one | the first column, when [`'wrap'`](#wrap) is off and text is scrolled off the left edge |

`conceal` is accepted but draws nothing. An unknown item or a bad glyph fails with `E474`, and an item that is left out draws its character normally. The default differs from neovim's `tab:> ,trail:-,nbsp:+`: it marks ordinary spaces and line ends, and uses glyphs that don't occur in ordinary text. `:set listchars&` restores bemtvi's default. `'whitespacechars'` is a bemtvi alias.

### 'makeprg' {#makeprg}

`'mp'` · string · global · default: `make`

The command [`:make`](ex-commands.md#make) and `:lmake` run. `$*` is replaced by the
command's arguments; with no `$*`, the arguments are appended. The command runs
through `sh -c` with its error output merged into its output, so `make`'s directory
messages and the compiler's errors arrive in order. The output is parsed with
[`'errorformat'`](#errorformat) into the quickfix list (the location list for
`:lmake`), and the cursor jumps to the first error unless you write `:make!`. An
empty value fails with `E91`, and `:set makeprg&` restores `make`. The browser build
without a daemon can't start processes, so `:make` fails there with an error. See
[Quickfix and location lists](../manual/lists.md).

### 'modeless' {#modeless}

`'nm'` · boolean · global · default: off

Edits the way a GUI editor does: typing inserts, Shift with an arrow selects, `<C-c>`,
`<C-x>`, `<C-v>` and `<C-z>` copy, cut, paste and undo, and there is no Normal mode
to fall into. Every buffer rests in Insert mode; a read-only buffer rests there too
but refuses edits.

It is for the GUI and the browser. Setting it fails while a terminal client is
attached (`modeless: not available in the terminal client`), and a terminal client
attaching to a session that has it on turns it off. It can't be on together with
[Helix mode](../manual/helix-mode.md) (`modeless: leave Helix mode (:helix) first`),
and it takes no per-workspace override. bemtvi-only. See
[Modeless editing](../manual/modeless.md).

### 'modifiable' {#modifiable}

`'ma'` · boolean · buffer · default: on

When off, every change to the buffer's text is refused with `E21: Cannot make changes, 'modifiable' is off`. bemtvi's read-only listings, such as `:messages` and `:registers`, are ordinary buffers with `'modifiable'` off; `:setlocal nomodifiable` does the same to any buffer. Has no global value: `:setglobal modifiable` fails with `E5100`.

### 'mouse' {#mouse}

string · global · default: `nvi`

The modes in which the mouse works. The value is a set of flags:

| Flag | Mode |
| --- | --- |
| `n` | Normal (and multi-cursor placement, Helix normal) |
| `v` | Visual and Select (and Helix select) |
| `i` | Insert and Replace |
| `c` | the command line |
| `t` | a terminal buffer's job mode |
| `a` | all of the above |

In a mode whose flag is missing, a click, drag or wheel does nothing. Empty turns
the mouse off. The default leaves it off on the command line and in a running
terminal; `:set mouse=a` turns it on everywhere. Any other flag fails with `E474`
(vim's `h` and `r` included) and leaves the option as it was. See
[The interface](../manual/interface.md).

### 'mousemodel' {#mousemodel}

`'mousem'` · string · global · default: `popup_setpos`

What the right mouse button does:

| Value | Right click |
| --- | --- |
| `popup_setpos` | moves the cursor to the click (keeping a selection the click lands inside), then opens the [context menu](../manual/context-menu.md) |
| `popup` | opens the context menu without moving the cursor |
| `extend` | extends the selection to the click |

With `popup` and `popup_setpos`, `<S-LeftMouse>` extends the selection instead. Any
other value fails with `E474`.

### 'mousescroll' {#mousescroll}

string · global · default: `ver:3,hor:6`

How far one step of the mouse wheel scrolls: `ver:{n}` lines vertically and
`hor:{n}` columns horizontally. `0` turns that direction off (`ver:0`). Scrolls the
wheel makes slide when [`'scrollanim'`](#scrollanim) is on. Any other item fails with
`E474`.

### 'mousetime' {#mousetime}

`'mouset'` · number · global · default: `500`

The longest time in milliseconds between two clicks on the same cell for the second
to count as a double click (and so on for triple and quadruple clicks). A double
click selects a word, a triple click the line. Negative values are refused with
`E487`.

### 'number' {#number}

`'nu'` · boolean · window · default: on

When on, the line number is shown in a column before each line. Together with [`'relativenumber'`](#relativenumber), which is also on by default, the cursor line shows its own number and every other line shows its distance from the cursor. Both are off by default in vim; `:set nonumber norelativenumber` gives vim's look. The column's width comes from [`'numberwidth'`](#numberwidth).

### 'numberwidth' {#numberwidth}

`'nuw'` · number · window · default: 4

The minimum width of the line-number column, including the space after the number. The column grows past it to fit the largest line number. Only used when [`'number'`](#number) or [`'relativenumber'`](#relativenumber) is on. Takes 1 to 20; a value outside that range fails with `E487` or `E474`.

### 'padding' {#padding}

`'pad'` · string · window · default: `0`

bemtvi-only. A blank margin, in cells, around the window's content: the number column, the text and the status line all sit inside it. The value is a CSS-style shorthand of one, two or four numbers, separated by commas or escaped spaces:

| Value | Margin |
| --- | --- |
| `2` | 2 cells on every side |
| `1,2` | 1 at top and bottom, 2 at left and right |
| `1,2,3,4` | top, right, bottom, left |

An empty value means no margin; any other form fails with `E474`. `:set padding?` shows the shortest equivalent form, space-separated.

### 'persisthistory' {#persisthistory}

`'phisto'` · string · global · default: `workspace,global`

Where the command-line and search histories are saved between sessions. The value is
a list in priority order, and the first store that is available is used:

| Entry | Saves to |
| --- | --- |
| `workspace` | the open [workspace](../manual/workspaces.md)'s own store; skipped when no workspace is open |
| `global` | the store shared by every session |
| `none` | nowhere: history is not saved (must be the only entry) |

So the default saves to the workspace when one is open and to the global store
otherwise, and `global` alone shares one history across all workspaces. Any other
value is refused with `E474`. The size of each history is [`'history'`](#history).
bemtvi-only. See [Sessions and workspaces](../manual/sessions.md).

### 'pummaxwidth' {#pummaxwidth}

`'pmw'` · number · global · default: `50`

The widest, in columns, the popup menu at the cursor may grow: the completion popup
and [`btv.ui.select`](../api/btv.ui.md). The popup is otherwise as wide as its widest
row, so one very long candidate would stretch it across the window. With the cap, a
row that doesn't fit ends in `…`. The cap covers the whole box, including the kind
column. A popup whose rows are all short is unaffected. `0` means no maximum, which is
neovim's default. See [Completion and snippets](../manual/completion.md).

### 'qfdock' {#qfdock}

`'qfd'` · boolean · global · default: on

Where the quickfix list and named lists open. On, [`:copen`](ex-commands.md#copen)
and a named list open as tabs in the bottom dock, side by side, and jumping to an
entry lands in the main editing area while the dock stays. Off, the quickfix list
opens the vim way, as a bottom split of the current window. Location lists
([`:lopen`](ex-commands.md#lopen)) always open as a split owned by their window,
whatever this says. bemtvi-only. See
[Quickfix and named-list dock tabs](../manual/quickfix-dock-lists.md).

### 'regexsyntax' {#regexsyntax}

`'rxs'` · string · buffer · default: `pcre`

bemtvi-only. The regular expression dialect `/`, `?`, `:substitute` and the other pattern commands use in this buffer.

| Value | Dialect |
| --- | --- |
| `pcre` | Perl-style syntax: `+`, `?`, `(…)`, `\|`, `{n,m}` and `\b` work unescaped |
| `vim` | vim's own engine and magic syntax: `\+`, `\?`, `\(…\)`, `\\|`, `\<`, `\>` |

Any other value fails with `E474`. The difference catches vim users: under the default, `\+` is a literal `+`, so `:%s/\s\+$//` does not remove trailing blanks and `:%s/\s+$//` does. It is global-local in vim's sense: a buffer without a value of its own follows the global value, and `:set regexsyntax&` puts the buffer back to following it. `:set` writes both, `:setlocal regexsyntax=vim` pins one buffer, and `:setglobal` changes the dialect for every buffer that has no value of its own. `:set regexsyntax?` and `btv.bo.regexsyntax` show the dialect in effect. See [Searching and patterns](../manual/patterns.md).

### 'relativedocks' {#relativedocks}

boolean · global · default: off

When on, a saved session stores each dock's size as a share of the screen, so the
dock grows and shrinks with the window when restored. When off, docks keep their size
in cells. [`'relativesplits'`](#relativesplits) is the same choice for splits.
bemtvi-only. See [Sessions and workspaces](../manual/sessions.md).

### 'relativenumber' {#relativenumber}

`'rnu'` · boolean · window · default: on

When on, the number column shows each line's distance from the cursor line. With [`'number'`](#number) on too, which is the default, the cursor line shows its absolute number; with `'number'` off, it shows `0`. Off by default in vim. The distances are the counts a vertical motion takes: a line marked `5` is `5j` or `5k` away.

### 'relativesplits' {#relativesplits}

boolean · global · default: on

When on, a saved session stores split sizes as proportions, so a 30/70 vertical split
comes back 30/70 at any window width. When off, splits keep their size in cells. It
applies to any session the editor saves, a [workspace](../manual/workspaces.md) or a
layout a plugin saves with [`btv.shada.save_layout`](../api/btv.shada.md).
bemtvi-only.

### 'report' {#report}

number · global · default: `2`

The number of changed lines a command must exceed before it reports on the message
line. With the default, `2dd` is quiet and `3dd` says `3 fewer lines`; a paste says
`N more lines` and a yank `N lines yanked`. `0` reports every change that adds or
removes a line. A yank inside one line never reports. Commands run by
[`:global`](ex-commands.md#global) don't report one by one.

### 'scrollanim' {#scrollanim}

`'sca'` · boolean · global · default: on

Makes the view slide instead of jumping when it scrolls more than a step: `<C-d>`,
`<C-u>`, `<C-f>`, `<C-b>`, the mouse wheel, and jumps that land off the screen such
as `G` or a search. The client runs the animation, so it stays smooth over a slow
[remote](../manual/remote.md) link, and the next key ends it at once. A window can
override it with `btv.wo.scrollanim` (`false` to snap, `true` to slide when the
global is off). The longest slide is [`'scrollanimduration'`](#scrollanimduration).
bemtvi-only. See [Smooth scrolling](../manual/smooth-scrolling.md).

### 'scrollanimduration' {#scrollanimduration}

`'scad'` · number · global · default: `160`

The longest a scroll animation may last, in milliseconds. A slide's length grows with
the distance and stops at this value. `0` turns the animation off, like
`noscrollanim`. bemtvi-only. See [Smooth scrolling](../manual/smooth-scrolling.md).

### 'scrollback' {#scrollback}

`'scbk'` · number · global · default: `10000`

How many lines that scrolled off the top a [terminal](../manual/terminal.md) buffer
keeps. `0` keeps none; the most is 1000000, and a larger value is refused with
`E474`. It is read when a terminal opens, so a change applies to terminals opened
afterwards. Unlike neovim's, the option is global, not local to each terminal buffer.

### 'scrolloff' {#scrolloff}

`'so'` · number · window · default: 0

The minimum number of screen lines to keep above and below the cursor. The window scrolls before the cursor reaches the top or bottom edge. A value larger than half the window height keeps the cursor in the middle. The default `0` is neovim's; vim's `defaults.vim` sets 5. See [Moving around](../manual/moving.md).

### 'shiftwidth' {#shiftwidth}

`'sw'` · number · buffer · default: 0

The width of one indent level, used by `>>`, `<<`, `>` and `<`, by computed indent, by [`'foldmethod'`](#foldmethod) `indent`, and, through [`'softtabstop'`](#softtabstop), by `<Tab>` in Insert mode. `0` means "use [`'tabstop'`](#tabstop)", which is the default, so `'tabstop'` alone sets the indent width until you set this one. Vim's default is 8. Takes 0 to 10000. The global `'indentdetect'` option sets it per buffer from the indentation a file uses when it is read. See [Indentation](../manual/indentation.md).

### 'showbreak' {#showbreak}

`'sbr'` · string · window · default: empty

A string drawn at the start of every continuation row of a wrapped line, such as `↪ `. Its cells come out of the row's width. Only has an effect with [`'wrap'`](#wrap) on. With [`'breakindent'`](#breakindent) on it is drawn after the indent, or inside it when [`'breakindentopt'`](#breakindentopt) has `sbr`.

### 'showcmd' {#showcmd}

`'sc'` · boolean · global · default: on

Shows the command you are typing in the right of the last line: the `2`, the `d`,
the `"a3d` you have typed but not finished. While a selection is up it shows its
size. A status line can show it too, with `%S` in [`'statusline'`](#statusline) or
the `showcmd` segment of a [`btv.statusline`](../api/btv.statusline.md) layout; with
[`'cmdheight'`](#cmdheight) at `0` that is the only place it shows.

### 'showtabline' {#showtabline}

`'stal'` · number · global · default: `1`

When the tab line shows: `0` never, `1` only when there are at least two tab pages,
`2` always. A value above `2` is refused with `E474`. What it shows is
[`'tabline'`](#tabline). Docks have tab lines of their own; see
[Permanent docks](../manual/docks.md).

### 'sidescroll' {#sidescroll}

`'ss'` · number · window · default: 1

With [`'wrap'`](#wrap) off, the minimum number of columns the window scrolls sideways when the cursor moves past its left or right edge. `0` scrolls far enough to put the cursor in the middle of the window. The default `1` is neovim's; vim's is 0.

### 'sidescrolloff' {#sidescrolloff}

`'siso'` · number · window · default: 0

With [`'wrap'`](#wrap) off, the minimum number of columns to keep to the left and right of the cursor; the window scrolls sideways before the cursor reaches the edge. A value larger than half the window width keeps the cursor in the middle.

### 'signcolumn' {#signcolumn}

`'scl'` · string · window · default: `auto`

When to draw the sign column, where diagnostics and other gutter signs appear. Widths count sign columns, each two cells wide.

| Value | Sign column |
| --- | --- |
| `auto` | shown, one column wide, only while a line on screen has a sign |
| `auto:{min}-{max}` | shown only while a line on screen has a sign, between `{min}` and `{max}` columns wide to fit the signs |
| `yes` | always shown, one column wide |
| `yes:{n}` | always shown, `{n}` columns wide |
| `yes:{min}-{max}` | always shown, at least `{min}` columns, growing to `{max}` |
| `no` | never shown |

The numbers range from 1 to 9. Neovim's `number`, which draws signs in the number column, is not supported and fails with `E474`, as does any other value.

### 'smartcase' {#smartcase}

`'scs'` · boolean · global · default: off

With [`'ignorecase'`](#ignorecase) on, makes a search case-sensitive when its pattern
contains an uppercase letter: `/foo` finds `Foo`, `/Foo` does not find `foo`. It has
no effect with `'ignorecase'` off. Unlike vim, it also applies to `*` and `#`: on a
word with an uppercase letter, they match its case exactly.

### 'smartindent' {#smartindent}

`'si'` · boolean · buffer · default: off

A bracket-aware indent for buffers that have no tree-sitter indent. A line opened after one that ends in `{`, `(` or `[` is indented one [`'shiftwidth'`](#shiftwidth) deeper than it, and a line that starts with a closing bracket gets the indent of the line with the matching opener, when you type it and when `=` reindents it. Other lines copy the previous indent, like [`'autoindent'`](#autoindent), which it takes precedence over. A tree-sitter indent verdict or a `btv.indent.expr` rule wins over it. It does not recognize brackets inside strings or comments, and has none of vim's `'cinwords'` keywords. See [Indentation](../manual/indentation.md).

### 'softtabstop' {#softtabstop}

`'sts'` · number · buffer · default: -1

How many columns `<Tab>` moves while editing in Insert mode, and how many `<BS>` takes back over the spaces it inserted, independent of how wide a real tab character is drawn. `-1`, the default, means "use [`'shiftwidth'`](#shiftwidth)", which itself defaults to following [`'tabstop'`](#tabstop); `0` turns it off, so `<Tab>` uses `'tabstop'`. With [`'expandtab'`](#expandtab) off, the columns are filled with tabs and spaces. Vim's default is 0. Takes -1 to 10000.

### 'statusline' {#statusline}

`'stl'` · string · global · default: empty

What the status line shows, as a `%`-format string. Empty draws bemtvi's built-in
status line. A layout set with [`btv.statusline.setup`](../api/btv.statusline.md)
takes precedence over this option for every window without its own layout.

| Item | Shows |
| --- | --- |
| `%f`, `%F`, `%t` | the file name as typed, the full path, the name alone |
| `%m`, `%M` | `[+]` when modified (`[-]` when not modifiable), or `+`/`-` without brackets |
| `%r`, `%h` | `[RO]` for a read-only buffer, `[Help]` for a help buffer |
| `%y` | the filetype in brackets |
| `%n` | the buffer number |
| `%l`, `%L` | the cursor line, the number of lines |
| `%c`, `%v` | the cursor's byte column, its screen column |
| `%p`, `%P` | the percentage through the file, or `Top`/`Bot`/`All`/`N%` of the view |
| `%S` | the command you are partway through ([`'showcmd'`](#showcmd)), in the current window's line only |
| `%=` | a point where the free space goes; text after it is pushed right |
| `%<` | where to cut the line when it is too wide |
| `%#Group#`, `%1*`…`%9*`, `%*` | switch to highlight group `Group`, to `User1`…`User9`, back to `StatusLine` |
| `%{expr}` | the value of `expr` as text |
| `%{%expr%}` | the value of `expr`, read as more `%` items |
| `%!expr` | the value of `expr` is the whole status line |
| `%@handler@`…`%X` | a region that calls the Lua `handler` when clicked |
| `%%` | a literal `%` |

An expression is either `v:lua.` followed by a Lua expression
(`%{v:lua.require'mine'.mode()}`), or a small expression over literals, operators,
`?:` and `&option` (`%{&fileencoding}`, `%{&bomb?"[bom]":""}`). bemtvi has no
Vimscript, so `%{expand('%')}` and other function calls don't work.

A value that doesn't parse, such as an unknown item, is refused with `E474` and
the option keeps its old value. An expression that fails when it runs shows its
error on the status line itself. Unlike vim, items take no width or alignment
prefix (`%5l`, `%-10f` are refused), and the option is global only: there is no
window-local value. Set a window's own line with
`btv.statusline.setup({ win = 0, … })`. When status lines show is
[`'laststatus'`](#laststatus). See [The interface](../manual/interface.md).

### 'switchbuf' {#switchbuf}

`'swb'` · string · global · default: `usetab`

How a jump picks the window it lands in. A jump is a quickfix `<CR>`,
[`:cc`](ex-commands.md#cc), [`:cnext`](ex-commands.md#cnext) and the like, an LSP
go-to-definition, a picker or mark jump, and [`:buffer`](ex-commands.md#buffer). The
value is a comma-separated list:

| Entry | Effect |
| --- | --- |
| `useopen` | when a window in the current tab already shows the target buffer, go there |
| `usetab` | the same, in any tab: switch to the tab and window that show it |
| `split` | a quickfix jump opens a new horizontal split for the target |
| `vsplit` | a quickfix jump opens a new vertical split for the target |

Empty means the jump always lands in the current window. bemtvi's default is
`usetab`; vim's is empty. Unlike vim, `:buffer` follows the option too. vim's
`uselast` and `newtab` entries aren't supported: they, like any other unknown entry,
fail with `E474`. Opening in a new tab or split from the picker (`<C-t>`,
`<C-x>`, `<C-v>`) ignores this option.

### 'tabline' {#tabline}

`'tal'` · string · global · default: empty

What the tab line shows, as a `%`-format string with the same items as
[`'statusline'`](#statusline), plus `%nT` … `%T`: the text between them selects tab
page `n` when clicked. Empty draws bemtvi's built-in tab labels. The usual form is a
whole-line Lua function, `%!v:lua.MyTabline()`. When the tab line shows is
[`'showtabline'`](#showtabline).

### 'tabstop' {#tabstop}

`'ts'` · number · buffer · default: 4

How many columns a tab character in the file takes on screen. It is the one setting the indent options follow by default: [`'shiftwidth'`](#shiftwidth) `0` and [`'softtabstop'`](#softtabstop) `-1` both resolve to it, so `:set tabstop=2` makes indent two columns wide everywhere. Vim's default is 8. Takes 1 to 10000; a larger value fails with `E474`, where vim's limit is 9999. See [Indentation](../manual/indentation.md).

### 'timeout' {#timeout}

`'to'` · boolean · global · default: on

When a key you typed is both a mapping and the start of a longer one, decides
whether bemtvi stops waiting for the rest. On, it waits [`'timeoutlen'`](#timeoutlen)
milliseconds for the next key, then runs the shorter mapping. Off, it waits until you
press another key, which is what keeps a key-hint popup open while you decide.
bemtvi has no `'ttimeout'`: key codes from the terminal aren't timed by this option.

### 'timeoutlen' {#timeoutlen}

`'tm'` · number · global · default: `1000`

How long, in milliseconds, to wait for the rest of a mapped key sequence when
[`'timeout'`](#timeout) is on. `0` resolves the sequence as soon as you stop typing.
Negative values are refused with `E487`. The client runs the timer.

### 'ts_highlight' {#ts_highlight}

boolean · buffer · default: on

bemtvi-only. Whether tree-sitter highlighting is drawn in this buffer. `:set nots_highlight` turns it off for the buffer without changing its [`'filetype'`](#filetype); `:set ts_highlight` turns it back on. It has an effect only in a buffer whose filetype has a tree-sitter grammar. Has no global value: `:setglobal ts_highlight` fails with `E5100`. See [Language features](../manual/language.md).

### 'undolevels' {#undolevels}

`'ul'` · number · buffer · default: 1000

How many undo states the buffer's history keeps. Past that, the oldest states are dropped, along with any branches that start from them. `0` keeps a single level, and `-1` records no undo history at all, so `u` reports `Already at oldest change`. See [Undo](../manual/undo.md).

### 'winhighlight' {#winhighlight}

`'winhl'` · string · window · default: empty

Replaces highlight groups in this window only, as a comma-separated list of `{from}:{to}` pairs: `:set winhighlight=Normal:NormalFloat,EndOfBuffer:Hidden` draws everything that would use `Normal` with `NormalFloat` here, leaving other windows alone. The replacement happens once: in `Normal:A,A:B`, `Normal` becomes `A`, not `B`. A pair for a group that doesn't exist matches nothing, and an entry with no `:` or an empty side is dropped. A window in a dock with no value of its own uses the dock's `winhighlight` (see [Docks](../manual/docks.md)).

### 'workspacepersistunnamed' {#workspacepersistunnamed}

boolean · global · default: on

When on, a saved [workspace](../manual/workspaces.md) session keeps the `[No Name]`
buffers you typed into but never saved, with their text, and brings them back on the
next launch. Only modified unnamed buffers are kept; the empty buffer you start with
is not. Terminals, file trees and other plugin buffers are never saved this way.
bemtvi-only.

### 'wrap' {#wrap}

boolean · window · default: off

When on, a line wider than the window continues on the next screen rows. When off, each line takes one row and the window scrolls sideways to follow the cursor, governed by [`'sidescroll'`](#sidescroll) and [`'sidescrolloff'`](#sidescrolloff). bemtvi defaults to off, where vim defaults to on. [`'linebreak'`](#linebreak), [`'breakindent'`](#breakindent) and [`'showbreak'`](#showbreak) shape the wrapped rows. With wrapping on, [`'displaymotion'`](#displaymotion) makes `j`, `k` and scrolling move by screen row.

### 'wrapscan' {#wrapscan}

`'ws'` · boolean · global · default: on

Lets a search continue from the other end of the buffer. On, a search that runs past
the last match starts again at the top and says
`search hit BOTTOM, continuing at TOP`. Off, it stops with
`E385: search hit BOTTOM without match for: {pattern}` (`E384` searching backward
past the top). See [Searching and patterns](../manual/patterns.md).
