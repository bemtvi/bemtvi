# Ex commands

Every built-in ex command, by the name it is listed under. A command answers to
the spellings in its usage line: `:e[dit]` means `:e`, `:ed`, `:edi` and `:edit`.
Ranges, counts, `!` and arguments are shown where the command takes them.

The commands with capitalized names (`:LspInfo`, `:TSInstall`, `:Plugins`,
`:DockOpen`, …) have one spelling each. Some of them are defined by bemtvi's Lua
prelude, so a config can replace them like any user command.

Patterns in `:substitute`, `:global` and `:vimgrep` are PCRE by default (see
[Searching and patterns](../manual/patterns.md)). There is no `:map` family:
key mappings are set from Lua (see [Configuration](../guide/configuration.md)).
A command that isn't here fails with `E492: Not an editor command`.

## Ranges

A command that takes a range accepts these addresses before its name:

| Address | Line |
| --- | --- |
| `{n}` | line `{n}` |
| `.` | the cursor line |
| `$` | the last line |
| `%` | the whole buffer (`1,$`) |
| `'{mark}` | the line of a mark; an unset mark fails with `E20` |
| `+{n}`, `-{n}` | relative to the cursor line, or to the address before it |

Two addresses are joined with `,` or `;` (`:2,5d`, `:.,+3d`), and a range that
runs backwards fails with `E493`. Search addresses (`:/pat/`, `:?pat?`) are not
supported.

## Index

[`:&`](#amp) · [`:=`](#equal) · [`:augroup`](#augroup) · [`:autocmd`](#autocmd) · [`:bdelete`](#bdelete) · [`:bfirst`](#bfirst) · [`:blast`](#blast) · [`:bnext`](#bnext) · [`:bprevious`](#bprevious) · [`:buffer`](#buffer) · [`:buffers`](#buffers) · [`:caddbuffer`](#caddbuffer) · [`:caddfile`](#caddfile) · [`:cbuffer`](#cbuffer) · [`:cc`](#cc) · [`:cclose`](#cclose) · [`:cd`](#cd) · [`:cfile`](#cfile) · [`:cfirst`](#cfirst) · [`:cgetfile`](#cgetfile) · [`:changes`](#changes) · [`:checktime`](#checktime) · [`:clast`](#clast) · [`:close`](#close) · [`:cnewer`](#cnewer) · [`:cnext`](#cnext) · [`:cnfile`](#cnfile) · [`:colder`](#colder) · [`:colorscheme`](#colorscheme) · [`:command`](#command) · [`:connect`](#connect) · [`:copen`](#copen) · [`:copy`](#copy) · [`:cpfile`](#cpfile) · [`:cprevious`](#cprevious) · [`:cwindow`](#cwindow) · [`:delete`](#delete) · [`:disconnect`](#disconnect) · [`:doautocmd`](#doautocmd) · [`:DockClose`](#DockClose) · [`:DockFocus`](#DockFocus) · [`:DockHide`](#DockHide) · [`:DockOpen`](#DockOpen) · [`:DockShow`](#DockShow) · [`:DockToggle`](#DockToggle) · [`:drop`](#drop) · [`:earlier`](#earlier) · [`:echo`](#echo) · [`:echoerr`](#echoerr) · [`:echomsg`](#echomsg) · [`:edit`](#edit) · [`:enew`](#enew) · [`:global`](#global) · [`:grep`](#grep) · [`:helix`](#helix) · [`:help`](#help) · [`:helptags`](#helptags) · [`:hide`](#hide) · [`:highlight`](#highlight) · [`:intro`](#intro) · [`:jumps`](#jumps) · [`:laddbuffer`](#laddbuffer) · [`:laddfile`](#laddfile) · [`:later`](#later) · [`:lbuffer`](#lbuffer) · [`:lcd`](#lcd) · [`:lclose`](#lclose) · [`:lfile`](#lfile) · [`:lfirst`](#lfirst) · [`:lgetfile`](#lgetfile) · [`:lgrep`](#lgrep) · [`:ll`](#ll) · [`:llast`](#llast) · [`:lmake`](#lmake) · [`:lnewer`](#lnewer) · [`:lnext`](#lnext) · [`:lnfile`](#lnfile) · [`:lolder`](#lolder) · [`:lopen`](#lopen) · [`:lpfile`](#lpfile) · [`:lprevious`](#lprevious) · [`:lspanels`](#lspanels) · [`:LspCodeAction`](#LspCodeAction) · [`:LspDeclaration`](#LspDeclaration) · [`:LspDefinition`](#LspDefinition) · [`:LspDiagnostics`](#LspDiagnostics) · [`:LspFormat`](#LspFormat) · [`:LspHover`](#LspHover) · [`:LspImplementation`](#LspImplementation) · [`:LspInfo`](#LspInfo) · [`:LspReferences`](#LspReferences) · [`:LspRename`](#LspRename) · [`:LspSignatureHelp`](#LspSignatureHelp) · [`:LspTypeDefinition`](#LspTypeDefinition) · [`:lua`](#lua) · [`:lvimgrep`](#lvimgrep) · [`:lvimgrepadd`](#lvimgrepadd) · [`:lwindow`](#lwindow) · [`:make`](#make) · [`:marks`](#marks) · [`:messages`](#messages) · [`:move`](#move) · [`:new`](#new) · [`:nohlsearch`](#nohlsearch) · [`:normal`](#normal) · [`:only`](#only) · [`:PluginClean`](#PluginClean) · [`:PluginInstall`](#PluginInstall) · [`:PluginList`](#PluginList) · [`:PluginLock`](#PluginLock) · [`:PluginRestore`](#PluginRestore) · [`:Plugins`](#Plugins) · [`:PluginsWelcome`](#PluginsWelcome) · [`:PluginSync`](#PluginSync) · [`:PluginUpdate`](#PluginUpdate) · [`:print`](#print) · [`:put`](#put) · [`:pwd`](#pwd) · [`:quit`](#quit) · [`:quitall`](#quitall) · [`:reconnect`](#reconnect) · [`:redo`](#redo) · [`:RegisterFileTypes`](#RegisterFileTypes) · [`:registers`](#registers) · [`:resize`](#resize) · [`:rshada`](#rshada) · [`:set`](#set) · [`:setfiletype`](#setfiletype) · [`:setglobal`](#setglobal) · [`:setlocal`](#setlocal) · [`:silent`](#silent) · [`:sleep`](#sleep) · [`:source`](#source) · [`:split`](#split) · [`:substitute`](#substitute) · [`:tab`](#tab) · [`:tabclose`](#tabclose) · [`:tabedit`](#tabedit) · [`:tabfirst`](#tabfirst) · [`:tablast`](#tablast) · [`:tabmove`](#tabmove) · [`:tabnext`](#tabnext) · [`:tabonly`](#tabonly) · [`:tabprevious`](#tabprevious) · [`:tcd`](#tcd) · [`:terminal`](#terminal) · [`:TSInstall`](#TSInstall) · [`:TSInstallInfo`](#TSInstallInfo) · [`:TSUpdate`](#TSUpdate) · [`:undo`](#undo) · [`:undolist`](#undolist) · [`:UnregisterFileTypes`](#UnregisterFileTypes) · [`:version`](#version) · [`:vertical`](#vertical) · [`:vglobal`](#vglobal) · [`:vimgrep`](#vimgrep) · [`:vimgrepadd`](#vimgrepadd) · [`:vnew`](#vnew) · [`:vsplit`](#vsplit) · [`:wall`](#wall) · [`:wq`](#wq) · [`:write`](#write) · [`:wshada`](#wshada) · [`:xall`](#xall)

## All commands

### :& {#amp}

`:[range]&[flags] [count]`\
`:[range]&&[flags] [count]`

Repeats the last substitute on `[range]` (default: the current line), with the same
pattern and replacement. `:&` drops the previous flags, so only the flags you type
now apply (`:&g`). `:&&` keeps the previous flags and adds any you type. A trailing
`[count]` works as it does for [`:substitute`](#substitute). With no substitute done
yet: `E33: No previous substitute regular expression`.

A bare `:s` (no pattern) does the same as `:&`.

### := {#equal}

`:={expr}`

Evaluates `{expr}` as Lua and pretty-prints the value, then opens the
[`:messages`](#messages) panel so a multi-line result is visible. It is the same as
`:lua= {expr}` (see [`:lua`](#lua)). A `|` in `{expr}` is part of the expression
(Lua's bitwise or), not a command separator.

This differs from vim, where `:=` prints a line number. A bare `:=` does nothing,
and a range before it is ignored.

### :augroup {#augroup}

`:aug[roup] {name}`\
`:aug[roup] END`\
`:aug[roup]`\
`:aug[roup]! {name}`

`:augroup {name}` makes `{name}` the current group, creating it if needed. Every
[`:autocmd`](#autocmd) you define until `:augroup END` lands in that group. Entering
an existing group doesn't clear it; to start a group fresh, follow `:augroup {name}`
with `:autocmd!`. A bare `:augroup` echoes the current group's name.

`:augroup! {name}` deletes the group and every autocmd in it. Without a name:
`E471: Argument required`.

The group is the same one [`btv.augroup.create()`](../api/btv.augroup.md) makes, so
groups defined from Lua and from the command line are interchangeable.

### :autocmd {#autocmd}

`:au[tocmd] [group] {event}[,{event}…] {pat}[,{pat}…] [++once] [++nested] {cmd}`\
`:au[tocmd] [group] {event} <buffer> [++once] [++nested] {cmd}`\
`:au[tocmd][!] [group] [{event}[,…] [{pat}[,…]]]`

Defines an autocmd that runs the ex command `{cmd}` when `{event}` fires for a file
matching `{pat}`. `<buffer>` in place of a pattern makes it local to the current
buffer. `++once` removes the autocmd after it first runs. `++nested` is accepted and
changes nothing: autocmds can always trigger other autocmds. The leading `[group]`
is read as a group only when it names an existing [`:augroup`](#augroup); otherwise
the current `:augroup` applies.

With `!`, the autocmds that match the group, events and patterns you name are
removed first, then `{cmd}` (if any) is defined. Without a group, `!` works on
the current group, as in vim: inside an `:augroup` that group, outside one the
autocmds that belong to no group. Autocmds in a named group, and bemtvi's own
(which live in the `bemtvi` group), are left alone; `:au! MyGroup` clears a named
one.

With no `{cmd}` and no `!`, it lists the matching autocmds in a panel, one per row:
group, events, pattern, and the command or, for a Lua callback, the file and line
that registered it.

Event names are the ones listed in [Autocommand events](autocmd-events.md), and
vim's aliases (`BufRead` for `BufReadPost`) work. The registry is the one
[`btv.autocmd`](../api/btv.autocmd.md) uses: `:autocmd` and Lua autocmds list,
clear and fire together. A `|` in `{cmd}` belongs to the autocmd's command.

### :bdelete {#bdelete}

`:bd[!] [{N}|{name}|#]`\
`:[N,M]bd[!]`\
`:%bd[!]`\
Also `:bdel`, `:bdelete`, `:bw`, `:bwipe`, `:bwipeout`.

Removes a buffer: the current one, buffer number `{N}`, the one whose path contains
`{name}`, or the alternate buffer `#`. A range before the command counts **buffer
numbers**, not lines: `:3,5bd` removes buffers 3 to 5, `:%bd` every listed buffer,
and `$` / `.` are the last and the current buffer.

A modified buffer is refused with `E89: No write since last change for buffer {N}
(add ! to override)`; `!` removes it and drops the changes. Other errors: `E86`
(no buffer with that number), `E94` (no name matches), `E93` (more than one does),
`E23` (no alternate buffer), `E16` (a malformed range).

`:bdelete` and `:bwipeout` are the same command: the buffer is removed entirely, as
vim's `:bwipeout` does. There is no unlisted state to come back from. What survives
is the file's marks (reopening the file brings them back) and its name as the
alternate file, so `:e #` reopens it (the `:%bd|e#` idiom works).

Windows that showed the buffer stay open and switch to another buffer; vim closes
them instead. When the last buffer goes, the window gets a fresh `[No Name]`. With
[`'bdclosetab'`](options.md#bdclosetab) on, a tab page that showed nothing but the
removed buffer closes. Removing a terminal buffer stops its process.

It takes one buffer argument: `:bd 1 2 3` looks for a buffer named `1 2 3`. Use a
range for several.

### :bfirst {#bfirst}

`:bf`, `:bfirst`, `:br`, `:brewind`

Goes to the lowest-numbered buffer of the focused layer: the main area, or the dock
you are in. The move is recorded in the jumplist.

### :blast {#blast}

`:bl`, `:blast`

Goes to the highest-numbered buffer of the focused layer. The move is recorded in the
jumplist.

### :bnext {#bnext}

`:bn [N]`\
Also `:bnext`.

Goes to the buffer `[N]` places later in buffer-number order (default 1), wrapping
from the last buffer to the first. Only buffers of the focused layer count, the same
ones [`:buffers`](#buffers) lists. The move is recorded in the jumplist.

### :bprevious {#bprevious}

`:bp [N]`\
Also `:bprev`, `:bprevious`, `:bN`, `:bNext`.

Goes to the buffer `[N]` places earlier (default 1), wrapping from the first buffer
to the last. Scoped to the focused layer like [`:bnext`](#bnext).

### :buffer {#buffer}

`:b [{N}|{name}|#]`\
`:{N}b`\
Also `:bu`, `:buf`, `:buffer`.

Shows buffer `{N}` (given as the argument or in front), the buffer whose path
contains `{name}`, or the alternate buffer `#`. With no argument it stays on the current buffer.

The buffer you leave stays loaded, modified or not. Where the buffer opens follows
[`'switchbuf'`](options.md#switchbuf): with the default, a buffer already shown in
another tab page is focused there; with `'switchbuf'` empty it replaces the current
window's buffer.

Errors: `E86: Buffer {N} does not exist`, `E94: No matching buffer for {name}`,
`E93: More than one match for {name}`, `E23: No alternate file`. A count before the
command (`:3b`) is not read: give the number as the argument. There is no
`:sbuffer`; split first, then `:b`.

### :buffers {#buffers}

`:ls`, `:buffers`, `:files`

Lists the buffers of the focused layer (the main area, or the dock you are in) in a
panel, one row per buffer:

```
  3 %a + "src/main.rs" line 12
  5 #h   "README.md" line 1
```

The columns are the buffer number; `%` for the current buffer or `#` for the
alternate; `a` for the buffer in the current window and `h` for the others; `+` when
modified; the name (`[No Name]` for an unnamed buffer); and the line the cursor was
last on. `<CR>` on a row opens that buffer, `q` or `<Esc>` closes the panel.

Panels and listings don't appear here: [`:lspanels`](#lspanels) lists those. There is
no `:ls!` and no filter flags.

### :caddbuffer {#caddbuffer}

`:cad[dbuffer] [N]`

Like [`:cbuffer`](#cbuffer), but appends the parsed entries to the current quickfix list instead of starting a new one.

### :caddfile {#caddfile}

`:caddf[ile] {file}`

Reads `{file}`, parses it with [`'errorformat'`](options.md#errorformat) and appends the entries to the current quickfix list. It doesn't open the list or jump.

### :cbuffer {#cbuffer}

`:cb[uffer] [N]`\
`:cgetb[uffer] [N]`

Parses the lines of buffer `[N]` (the current buffer by default) with [`'errorformat'`](options.md#errorformat) and makes them a new quickfix list. `:cgetbuffer` is the same command. Unlike vim, `:cbuffer` doesn't jump to the first error: run [`:cfirst`](#cfirst) or [`:copen`](#copen) after it. A buffer number that doesn't exist fails with `E86`. A [`btv.qf.parse`](../api/btv.qf.md) parser, if you installed one, replaces the `'errorformat'` pass here and in every command that parses output. See [Quickfix and location lists](../manual/lists.md).

### :cc {#cc}

`:cc [N]`

Jumps to entry `[N]` of the quickfix list (1-based), or to the current entry when `[N]` is omitted. A number past the end jumps to the last entry. The jump picks its window by [`'switchbuf'`](options.md#switchbuf); from inside the list window it lands in the window the list was opened from. With an empty list it fails with `E42: No Errors`. A number before the command is the same: `:3cc` is `:cc 3`.

### :cclose {#cclose}

`:ccl[ose]`

Closes the quickfix list. When the list is a bottom-dock tab ([`'qfdock'`](options.md#qfdock)), that closes the tab, and the dock with it if it was the last one; otherwise it closes the split. Does nothing when the list isn't shown. See [Quickfix and named-list dock tabs](../manual/quickfix-dock-lists.md#closing-a-list).

### :cd {#cd}

`:cd [{dir}]`\
`:cd -`\
Also `:chd`, `:chdi`, `:chdir`.

Changes the global working directory. With no argument it goes to your home
directory; `-` goes back to the previous global directory (`E186: No previous
directory` when there is none); a leading `~` is your home. A relative `{dir}` is
taken from the current directory. A directory that doesn't exist or can't be
entered: `E344: Can't change directory to "{dir}"`.

A window-local directory ([`:lcd`](#lcd)) or tab-local one ([`:tcd`](#tcd)) still
wins where it is set. `DirChanged` fires after a change. In a remote session the
directory is the daemon's. See [The working
directory](../manual/files.md#the-working-directory).

### :cfile {#cfile}

`:cf[ile] {file}`

Reads `{file}`, parses it with [`'errorformat'`](options.md#errorformat) into a new quickfix list, opens the list if it has entries, and jumps to the first error. `{file}` is required: bemtvi has no `'errorfile'`, so a bare `:cfile` fails with `E471: Argument required`. `%` and `#` expand to the current and alternate file. If the file is loaded in a buffer, its current text is read, unsaved changes included.

### :cfirst {#cfirst}

`:cfir[st]`\
`:cr[ewind]`

Jumps to the first valid entry of the quickfix list. Entries without a file location are skipped. With no valid entry it fails with `E42: No Errors`. The only spellings are `:cfir`, `:cfirst`, `:cr` and `:crewind`. Unlike vim, it takes no entry number.

### :cgetfile {#cgetfile}

`:cgetf[ile] {file}`

Like [`:cfile`](#cfile), but only fills the new quickfix list: it doesn't open the list or jump.

### :changes {#changes}

`:changes`

Lists the current buffer's change list in a panel: the entry number, line, column
and the line's text. `>` marks where `g;` and `g,` will move from. See
[Marks and jumps](../manual/marks.md).

### :checktime {#checktime}

`:checkt[ime] [{N}|{name}]`

Checks loaded buffers (or just the one named) against their files on disk. A buffer
whose file changed and that you haven't modified is reloaded when
[`'autoread'`](options.md#autoread) is on, and warned about (`W11`) when it is off.
A buffer changed both on disk and in bemtvi gets a `W12` warning and is left alone;
a file that was deleted gets `E211`. The `FileChangedShell` autocmd runs before
the default handling.

You rarely need to type it: bemtvi watches the file of every file-backed buffer and
runs the same check when it changes. In a remote session the daemon's watch does the
checking and `:checktime` does nothing. See [When a file changes on
disk](../manual/files.md#when-a-file-changes-on-disk).

### :clast {#clast}

`:cla[st]`

Jumps to the last valid entry of the quickfix list. With no valid entry it fails with `E42: No Errors`. The only spellings are `:cla` and `:clast`. Unlike vim, it takes no entry number.

### :close {#close}

`:clo`, `:close`

Closes the current window; a neighbour takes its space. The buffer stays loaded, so
a modified buffer doesn't block it. In a panel or listing, it closes the panel.

On the last window it fails with `E444: Cannot close last window`, unless floating
windows are open, in which case it closes those instead. Closing a window of a
plugin view tells the plugin, which may close related windows too. To quit the editor
from the last window, use [`:quit`](#quit).

### :cnewer {#cnewer}

`:cnew[er] [count]`

Goes `[count]` lists newer (default 1) in the quickfix stack and shows that list. The message line shows its title, its place in the stack and how many items it has. At the newest list it fails with `E381: At top of quickfix stack`. The stack keeps the last 10 lists.

### :cnext {#cnext}

`:cn[ext] [count]`

Jumps to the `[count]`th next valid entry of the quickfix list (default 1), skipping entries without a file location. Past the last entry it fails with `E553: No more items`; with no valid entries, `E42: No Errors`. From inside the list window it jumps into the window the list was opened from, leaving the list open. The count can also come before the command: `:3cnext` is `:cnext 3`.

### :cnfile {#cnfile}

`:cnf[ile] [count]`

Jumps to the first entry in the `[count]`th next file of the quickfix list (default 1). Entries are grouped by consecutive runs of the same file. Past the end it fails with `E553: No more items`.

### :colder {#colder}

`:col[der] [count]`

Goes `[count]` lists older (default 1) in the quickfix stack and shows that list. Every command that makes a new list (`:vimgrep`, `:make`, `:cfile`, …) pushes it onto the stack, and the stack keeps the last 10. At the oldest list, or with no list at all, it fails with `E380: At bottom of quickfix stack`. Making a new list after going back drops the newer ones.

### :colorscheme {#colorscheme}

`:colo [{name}]`\
Also `:colorscheme`.

Loads the colorscheme `{name}`. bemtvi looks for `colors/{name}.lua` on the
runtimepath first, so a file in your config overrides a bundled scheme of the same
name, then falls back to the schemes built into the binary: `bemtvi` (the default),
`neutral`, `catppuccin`, and neovim's bundled set (`blue`, `darkblue`, `delek`,
`desert`, `elflord`, `evening`, `habamax`, `industry`, `koehler`, `lunaperche`,
`morning`, `murphy`, `neovim`, `pablo`, `peachpuff`, `quiet`, `retrobox`, `ron`,
`shine`, `slate`, `sorbet`, `torte`, `unokai`, `vim`, `wildcharm`, `zaibatsu`,
`zellner`). `default` is another name for `bemtvi`; neovim's own default scheme is
`neovim` here.

The groups the previous scheme defined are cleared first, so two schemes never
blend. Then the `ColorScheme` autocmd fires. Changing
[`'background'`](options.md#background) reloads the current scheme.

With no argument it echoes the name of the scheme in use. An unknown name:
`E185: Cannot find color scheme '{name}'`. Only Lua colorschemes load: a neovim
colorscheme written in Lua runs unmodified, a `.vim` one doesn't. See
[The interface](../manual/interface.md).

### :command {#command}

`:com[mand][!] [-buffer] [-{attr}…] {Name} {replacement}`\
`:com[mand]`

Defines the user command `:{Name}`, which runs `{replacement}` as an ex command. The
name must start with an uppercase letter (`E182: Invalid command name`). Redefining
an existing command needs `!` (`E174: Command already exists: add ! to replace it`).
`-buffer` makes the command local to the current buffer.

These escapes in `{replacement}` are expanded on each call:

| Escape | Becomes |
| --- | --- |
| `<args>` | the arguments as typed |
| `<q-args>` | the arguments as one quoted string |
| `<f-args>` | each argument quoted, separated by commas |
| `<bang>` | `!` when the command was called with `!`, else nothing |
| `<line1>`, `<line2>` | the range's first and last line (the cursor line without a range) |
| `<count>` | nothing yet |

Attributes other than `-buffer` (`-nargs`, `-range`, `-complete`, `-bang`, …) are
accepted and ignored: the command takes any arguments, any range and a `!`.

A bare `:command` lists the names of the defined user commands in a panel.

For completion, argument checking or a Lua function as the body, define the command
from Lua with [`btv.command()`](../api/btv.md) or
[`btv.user_command.create()`](../api/btv.user_command.md); both kinds share one table.

### :connect {#connect}

`:connect {url}`

Moves this editor onto a remote session. `{url}` is one of:

| Form | Connects to |
| --- | --- |
| `bemtvi://HOST:PORT/TOKEN?cert=HASH` | a daemon started with `bemtvi --daemon --listen`, over QUIC |
| `[user@]host[:port]` | a daemon started over ssh (`ssh … bemtvi --daemon`) |
| `[user@]host[:port]/file` | the same, then opens `file` (GUI only) |
| `scheme://…` | whatever a connector registered for `scheme` with [`btv.connect.register()`](../api/btv.connect.md) |

A registered connector is tried first and may provision the remote end before the swap. If connecting fails, the current session stays as it was and the error is reported. Without an argument the command prints its usage. An app that embeds the editor can turn session switching off, and then `:connect` refuses. See [The edit-host split](../manual/edit-host-split.md).

### :copen {#copen}

`:cope[n] [height]`

Opens the quickfix list and moves the cursor into it, or focuses it if it is already shown. With [`'qfdock'`](options.md#qfdock) on (the default) it opens as a tab in the bottom dock; with it off, as a full-width split at the bottom, `[height]` rows high (default 10). The list buffer has `filetype=qf`, can't be edited, and `<CR>` on a row jumps to that entry. See [Quickfix and named-list dock tabs](../manual/quickfix-dock-lists.md).

### :copy {#copy}

`:[range]co[py] {address}`\
`:[range]t {address}`

Copies the lines of `[range]` (default: the current line) to below the line at
`{address}`; `0` puts them above the first line. The originals stay; copying a range
into itself is allowed. The cursor ends on the last copied line.

`{address}` is one address (`$`, `.`, `'a`, `-2`, `'>+1`, …). Without one:
`E14: Invalid address`; anything after it: `E488: Trailing characters`.

### :cpfile {#cpfile}

`:cpf[ile] [count]`

Jumps to the last entry in the `[count]`th previous file of the quickfix list (default 1). Before the first file it fails with `E553: No more items`.

### :cprevious {#cprevious}

`:cp[r[ev[ious]]] [count]`\
`:cN [count]`\
`:cNext [count]`

Jumps to the `[count]`th previous valid entry of the quickfix list (default 1). Before the first entry it fails with `E553: No more items`. The only spellings are `:cp`, `:cpr`, `:cprev`, `:cprevious`, `:cN` and `:cNext`. The count can also come before the command, as with [`:cnext`](#cnext).

### :cwindow {#cwindow}

`:cw[in[dow]] [height]`

Opens the quickfix list as [`:copen`](#copen) does when it has entries, and closes it when it is empty. The only spellings are `:cw`, `:cwin` and `:cwindow`.

### :delete {#delete}

`:[range]d[elete] [x] [count]`

Deletes the lines of `[range]` (default: the current line) into register `x`, or,
without one, into the unnamed register and the `"1`–`"9` ring, as `dd` does. With
`[count]`, deletes that many lines starting at the last line of `[range]`: `:2d 3`
deletes lines 2 to 4. The cursor lands on the line that takes their place.

A zero count fails with `E939`, a read-only register (`"%`, `":`, …) with `E354`,
and anything after the count with `E488`. In a buffer with
[`'modifiable'`](options.md#modifiable) off: `E21`.

### :disconnect {#disconnect}

`:disconnect`

Drops the link to the remote daemon in a remote session and stays disconnected until [`:reconnect`](#reconnect). Your buffers, undo and windows stay; you keep editing locally, and remote operations (saving, LSP, file watching, terminals) fail with an error until you reconnect. It works the same in the browser editor connected to a daemon. In a local session (a serverless browser session included) it reports that it needs a daemon session. See [The edit-host split](../manual/edit-host-split.md#staying-connected-auto-reconnect).

### :doautocmd {#doautocmd}

`:doau[tocmd] [group] {event} [{file}]`

Fires `{event}` now, as if it had happened, running the matching autocmds. A
`{file}` is matched against the autocmds' patterns. A first word that names an
existing [`:augroup`](#augroup), followed by another word, limits it to that group's
autocmds. Without an event: `E217: Can't execute autocommands for ALL events`. A
leading `<nomodeline>` is accepted and ignored.

The Lua form is [`btv.autocmd.exec()`](../api/btv.autocmd.md).

### :DockClose {#DockClose}

`:DockClose {side}`

Closes the dock on `{side}` (`left`, `right`, `top` or `bottom`) and discards its windows, tabs and content. To put a dock away and get it back later as it was, use [`:DockHide`](#DockHide) or [`:DockToggle`](#DockToggle) instead. Closing a side that has no dock does nothing. Without an argument the command prints its usage. See [Permanent docks](../manual/docks.md).

### :DockFocus {#DockFocus}

`:DockFocus {side}`

Moves the cursor into the dock on `{side}` (`left`, `right`, `top` or `bottom`). See [Permanent docks](../manual/docks.md).

### :DockHide {#DockHide}

`:DockHide {side}`

Hides the dock on `{side}` from view and keeps everything in it: its splits, tabs, cursor and text come back with [`:DockShow`](#DockShow). A hidden dock leaves a `▸LABEL` chip on the command-line row; clicking it shows the dock again. See [Permanent docks](../manual/docks.md#toggle-vs-close).

### :DockOpen {#DockOpen}

`:DockOpen {side} [size]`

Opens a dock on `{side}` (`left`, `right`, `top` or `bottom`) and moves the cursor into it. A new dock holds an empty scratch buffer. `[size]` is a width in columns for `left` and `right`, a height in rows for `top` and `bottom`. If the dock is already open, `:DockOpen` focuses it and applies `[size]`. An unknown side fails with `E474: Invalid dock side`. A config opens docks with [`btv.dock.open()`](../api/btv.dock.md), which also takes an existing buffer. See [Permanent docks](../manual/docks.md).

### :DockShow {#DockShow}

`:DockShow {side}`

Shows the dock on `{side}` that [`:DockHide`](#DockHide) or [`:DockToggle`](#DockToggle) hid, exactly as it was. See [Permanent docks](../manual/docks.md#toggle-vs-close).

### :DockToggle {#DockToggle}

`:DockToggle {side}`

Hides the dock on `{side}` if it is shown, and shows it if it is hidden, keeping its content either way. It reports an error when there is no dock on that side. See [Permanent docks](../manual/docks.md#toggle-vs-close).

### :drop {#drop}

`:dr[op] {file}`\
`:tab drop {file}`

Goes to the window that shows `{file}`, in any tab page, if there is one. Otherwise
it edits `{file}` in the current window, like [`:edit`](#edit). `:tab drop` opens it
in a new tab page instead. Without a file: `E471: Argument required`.

### :earlier {#earlier}

`:ea[rlier] [N]`\
`:ea[rlier] {N}s`, `{N}m`, `{N}h`, `{N}d`\
`:ea[rlier] {N}f`

Moves the buffer back through its undo states in time order, the ex form of `g-`:
`N` states (default 1), or as far as it was `N` seconds, minutes, hours or days ago,
or to `N` file writes ago (`1f` is the text as last written). Time order crosses
undo branches. An argument in any other form: `E475: Invalid argument`. See
[Undo and repeat](../manual/undo-repeat.md).

### :echo {#echo}

`:ec[ho] {expr} …`

Evaluates each `{expr}` and shows the results on the message line, separated by
spaces. The text is not recorded in [`:messages`](#messages).

The expressions are a small subset of vim's: string literals, numbers,
concatenation (`.` or `..`), arithmetic, comparisons (`==`, `!=`, `<`, `<=`, `>`,
`>=`), `&&`, `||`, `!`, `a ? b : c`, and parentheses. There are no variables, no
function calls and no `&option`: those fail with `E121: Undefined variable` or
`E15`. To show a Lua value, use [`:=`](#equal) or `:lua print(…)`.

### :echoerr {#echoerr}

`:echoe[rr] {expr} …`

Like [`:echo`](#echo), but the text is shown as an error and recorded in
[`:messages`](#messages).

### :echomsg {#echomsg}

`:echom[sg] {expr} …`

Like [`:echo`](#echo), and the text is also recorded in [`:messages`](#messages).

### :edit {#edit}

`:e[!] [++enc={encoding}] [{file}]`\
Also `:edit`.

With `{file}`, opens it in the current window, or switches to it if it is already
loaded. The buffer you leave stays loaded, so a modified buffer doesn't block the
switch (vim's `'hidden'` behavior). An empty `[No Name]` buffer in the window is
reused rather than left behind. The move is recorded in the jumplist. A directory
opens the file explorer listing in the window.

With no `{file}`, it reloads the current file from disk. If the buffer is modified:
`E37: No write since last change (add ! to override)`; `:e!` reloads anyway and
drops your changes. On an unnamed buffer: `E32: No file name`.

`++enc={encoding}` (or `++encoding=`) reads the file with that encoding instead of
detecting it through [`'fileencodings'`](options.md#fileencodings). `:e
++enc=shift_jis` reloads the current file that way. The names are the ones
[`'fileencoding'`](options.md#fileencoding) accepts; another is `E474: Invalid
argument`. The option must come before the file name.

In `{file}`, `%` is the current file's name and `#` the alternate file's, each
optionally followed by `:h` (directory), `:t` (last component), `:r` (without the
extension) or `:e` (the extension): `:e %:h/other.rs`. A leading `~` is your home
directory. A backslash makes the next character literal (`\%`, `\ `). `:p`, `:~`
and `:.` are not supported (`E499`); a `%` with no current file name is `E499: Empty
file name for '%'`, a `#` with no alternate `E194`. `#{N}` is buffer `{N}`'s file
name (`:e #3`), `E194` when that buffer has none.

In the GUI, on a session whose files are on your machine, a typed `:e` or `:edit`
with no file, and `:eo`, show the system's open dialog and edit the file you pick;
`:e {dir}` shows the dialog in `{dir}` instead of the directory listing. Use `:e!`
to reload there. In the terminal UI, `:eo` is `E492: Not an editor command`. See
[File dialogs in the GUI](../manual/files.md#file-dialogs-in-the-gui).

### :enew {#enew}

`:ene[w]`

Opens a new, empty `[No Name]` buffer in the current window. The buffer you leave
stays loaded, modified or not. If the current buffer is already an empty
`[No Name]`, it does nothing. The move is recorded in the jumplist. It takes no
argument: `:enew foo` fails with `E488` (use [`:edit {file}`](#edit)).

### :global {#global}

`:[range]g[lobal][!]/{pattern}/[{cmd}]`

Runs the ex command `{cmd}` on every line in `[range]` (default: the whole buffer)
that matches `{pattern}`. With `!` it runs on the lines that don't match, like
[`:vglobal`](#vglobal). Without `{cmd}` it runs [`:print`](#print).

`{pattern}` is a regex in the dialect [`'regexsyntax'`](options.md#regexsyntax)
selects: PCRE by default, so `:g/^\s+$/d` (not vim's `\s\+`). Case follows
[`'ignorecase'`](options.md#ignorecase) and [`'smartcase'`](options.md#smartcase).
An empty pattern reuses the last search. Any character other than a letter, digit,
`\` or `"` can stand in for `/`.

The matching lines are marked first and the command runs on each afterwards, so
lines the command adds or moves don't change which lines it visits, and a marked
line the command deletes is skipped. `{cmd}` can be any ex command, including
[`:normal`](#normal) and [`:substitute`](#substitute), and a `|` in it belongs to
`{cmd}`: `:g/x/s/a/b/|s/c/d/` runs both substitutes on each line. The whole run is
one undo step, and a line-count change is reported once at the end.

The pattern becomes the last search pattern, so `n` and the search highlight follow
it. Errors: `E486: Pattern not found` (`:g!` with nothing to do is silent),
`E147: Cannot do :global recursive`, `E471: Argument required`, `E146` for a letter
as the delimiter. See [Global commands](../manual/patterns.md#global-commands).

### :grep {#grep}

`:gr[ep][!] [args]`

Runs [`'grepprg'`](options.md#grepprg) and parses its output with [`'grepformat'`](options.md#grepformat) into a new quickfix list; otherwise it works like [`:make`](#make). The default `'grepprg'` is `grep -n $* /dev/null`, so `:grep TODO src/*.rs` searches with your system grep. The command runs asynchronously: the list fills when it exits. For a search that runs no external program, use [`:vimgrep`](#vimgrep).

### :helix {#helix}

`:helix`

Turns Helix's selection-first editing model on, or off if it is on. See
[Helix mode](../manual/helix-mode.md).

### :help {#help}

`:h [{topic}]`\
Also `:help`.

Opens help for `{topic}` in a read-only split, the cursor on the topic's tag, when
`{topic}` is exactly a tag of the built-in help or of a `doc/` directory on the
runtimepath. Otherwise it opens the help-topic picker searching for `{topic}`. With
no `{topic}`, it opens the picker empty (also `<leader>fh`). See
[Getting help](../manual/help.md).

### :helptags {#helptags}

`:helpt[ags] [{dir}]`

Writes `{dir}/tags` from the `*tags*` in `{dir}/*.txt`. With no `{dir}`, or `ALL`,
it rewrites every `doc/` directory on the runtimepath. A duplicate tag is reported
by name. A tags file is optional: `:help` reads the `.txt` files of a `doc/` that
has none. See [Getting help](../manual/help.md#writing-help-for-a-plugin).

### :hide {#hide}

`:hid[e]`

The same as [`:close`](#close). Every buffer stays loaded when its window closes, so
there is nothing extra to hide.

### :highlight {#highlight}

`:hi[ghlight]`\
`:hi[ghlight] {group}`\
`:hi[ghlight] [default] {group} {key}={value} …`\
`:hi[ghlight] [default] link {from} {to}`\
`:hi[ghlight] clear [{group}]`

Works on the highlight groups a colorscheme defines. A bare `:hi` lists every
group in a panel; `:hi {group}` shows one (`E411` for an unknown group).

`:hi {group} {key}={value} …` sets attributes, keeping the ones you don't name
(`:hi Normal guifg=#c0c0c0` leaves the background alone). The keys:

| Key | Value |
| --- | --- |
| `guifg`, `guibg`, `guisp` | a color: `#rrggbb`, one of the names `black`, `white`, `red`, `green`, `blue`, `yellow`, `cyan`, `magenta`, `gray`, or `NONE` |
| `gui` | a comma list of `bold`, `italic`, `underline`, `undercurl`, `strikethrough`, `reverse` (or `inverse`), or `NONE` |

Every client paints true color, so `cterm`, `ctermfg`, `ctermbg`, `ctermul`, `term`,
`start`, `stop`, `font` and `blend` are accepted and ignored. Any other key fails
with `E423`, a missing `=` with `E416`, an unknown color with `E254` and an unknown
`gui` attribute with `E418`. Setting attributes on a linked group ends the link.

`:hi link {from} {to}` makes `{from}` an alias of `{to}`; `{to}` = `NONE` removes the
link. With `default`, `:hi` changes nothing when the group is already defined, which
is how a colorscheme lets a config's choice stand. `:hi clear` removes every group
definition, back to the editor's defaults; `:hi clear {group}` removes one.

From Lua the same registry is `btv.hl.define(0, "Name", { fg = "#…", bold = true })`
(see [`btv.hl`](../api/btv.hl.md)); a colorscheme can use `vim.api.nvim_set_hl`.

### :intro {#intro}

`:intro`

Shows the intro screen (the logo, the version and a few starting commands) on the current buffer. It needs an empty, unnamed buffer, which [`:enew`](#enew) gives you; otherwise it reports an error. Set `btv.g.intro = false` to keep the intro from showing at startup. See [`btv.intro`](../api/btv.intro.md).

### :jumps {#jumps}

`:ju[mps]`

Lists the current window's jumplist in a panel: the entry number, line, column, and
the line's text (or the file name for an entry in another buffer). `>` marks where
`<C-o>` and `<C-i>` move from. See [Marks and jumps](../manual/marks.md).

### :laddbuffer {#laddbuffer}

`:lad[dbuffer] [N]`

Like [`:caddbuffer`](#caddbuffer), for the current window's location list.

### :laddfile {#laddfile}

`:laddf[ile] {file}`

Like [`:caddfile`](#caddfile), for the current window's location list.

### :later {#later}

`:lat[er] [N]`\
`:lat[er] {N}s`, `{N}m`, `{N}h`, `{N}d`\
`:lat[er] {N}f`

The forward twin of [`:earlier`](#earlier), the ex form of `g+`: `N` states later
(default 1), the state `N` seconds, minutes, hours or days later, or `N` file writes
later.

### :lbuffer {#lbuffer}

`:lb[uffer] [N]`\
`:lgetb[uffer] [N]`

Like [`:cbuffer`](#cbuffer), but makes a new location list for the current window. `:lgetbuffer` is the same command.

### :lcd {#lcd}

`:lc[hdir] [{dir}]`\
`:lc[hdir] -`\
Also `:lcd`.

Sets the working directory for the current window only. It wins over
[`:tcd`](#tcd) and [`:cd`](#cd) in that window. Arguments and errors are those of
`:cd`; `-` returns to this window's previous local directory.

### :lclose {#lclose}

`:lcl[ose]`

Closes the current window's location list window.

### :lfile {#lfile}

`:lf[ile] {file}`

Like [`:cfile`](#cfile), for the current window's location list.

### :lfirst {#lfirst}

`:lfir[st]`\
`:lr[ewind]`

Like [`:cfirst`](#cfirst), for the current window's location list. The only spellings are `:lfir`, `:lfirst`, `:lr` and `:lrewind`.

### :lgetfile {#lgetfile}

`:lgetf[ile] {file}`

Like [`:cgetfile`](#cgetfile), for the current window's location list.

### :lgrep {#lgrep}

`:lgr[ep][!] [args]`

Like [`:grep`](#grep), but the results go to the location list of the window that is current when the search finishes.

### :ll {#ll}

`:ll [N]`

Like [`:cc`](#cc), for the current window's location list. Run from inside a location list window, it acts on the list that window shows.

### :llast {#llast}

`:lla[st]`

Like [`:clast`](#clast), for the current window's location list. The only spellings are `:lla` and `:llast`.

### :lmake {#lmake}

`:lmak[e][!] [args]`

Like [`:make`](#make), but the results go to the location list of the window that is current when the build finishes.

### :lnewer {#lnewer}

`:lnew[er] [count]`

Like [`:cnewer`](#cnewer), for the current window's location list stack.

### :lnext {#lnext}

`:lne[xt] [count]`

Like [`:cnext`](#cnext), for the current window's location list. Run from inside a location list window, it steps the list that window shows and jumps into the window that owns it.

### :lnfile {#lnfile}

`:lnf[ile] [count]`

Like [`:cnfile`](#cnfile), for the current window's location list.

### :lolder {#lolder}

`:lol[der] [count]`

Like [`:colder`](#colder), for the current window's location list stack.

### :lopen {#lopen}

`:lop[en] [height]`

Opens the current window's location list in a full-width split at the bottom, `[height]` rows high (default 10), and moves the cursor into it. Location lists keep vim's split and never open in the dock, whatever [`'qfdock'`](options.md#qfdock) says. `<CR>` on a row jumps into the window that owns the list. See [Quickfix and named-list dock tabs](../manual/quickfix-dock-lists.md).

### :lpfile {#lpfile}

`:lpf[ile] [count]`

Like [`:cpfile`](#cpfile), for the current window's location list.

### :lprevious {#lprevious}

`:lp[r[ev[ious]]] [count]`\
`:lN [count]`\
`:lNext [count]`

Like [`:cprevious`](#cprevious), for the current window's location list. The only spellings are `:lp`, `:lpr`, `:lprev`, `:lprevious`, `:lN` and `:lNext`.

### :lspanels {#lspanels}

`:lspanels`, `:panels`

Lists the named panels (`[Buffers]`, `[Messages]`, `[Registers]`, …) that
[`:buffers`](#buffers) leaves out, one per row as `{bufnr} {name}`. `<CR>` on a row
shows that panel again with its last content, without running its command again.

### :LspCodeAction {#LspCodeAction}

`:[range]LspCodeAction [server]`

Asks the language servers for code actions and opens a menu to pick one; choosing an entry applies it. With a range (`:'<,'>LspCodeAction`, which you get by typing `:` from Visual mode, or `:5,10LspCodeAction`), the request covers those whole lines. Without one it covers the cursor position. `[server]` is the config name of an attached client (`:LspCodeAction ruff`) and asks only that one; otherwise every capable server's actions are merged into one menu. With no server attached it reports `No language server attached`. The Lua equivalent, [`btv.lsp.code_action()`](../api/btv.lsp.md), adds a kind filter and one-shot apply. See [Language features](../manual/language.md).

### :LspDeclaration {#LspDeclaration}

`:LspDeclaration [server]`

Jumps to the declaration of the symbol under the cursor. When the servers return several places, a picker lists them. `[server]` routes the request to one attached client by its config name. Lua: [`btv.lsp.declaration()`](../api/btv.lsp.md). See [Language features](../manual/language.md).

### :LspDefinition {#LspDefinition}

`:LspDefinition [server]`

Jumps to the definition of the symbol under the cursor. One result jumps straight there; several open a picker. `[server]` routes the request to one attached client by its config name. With no server attached it reports `No language server attached`, and with no result `No definition found`. Lua: [`btv.lsp.definition()`](../api/btv.lsp.md). See [Language features](../manual/language.md).

### :LspDiagnostics {#LspDiagnostics}

`:LspDiagnostics`

Puts the current buffer's diagnostics, from every attached server and sorted by position, into the current window's location list and opens it. `<CR>` on a row jumps to that diagnostic. When the buffer has none it reports `No diagnostics`. See [Language features](../manual/language.md) and [`btv.diagnostic`](../api/btv.diagnostic.md).

### :LspFormat {#LspFormat}

`:LspFormat [server]`

Formats the current buffer with a language server. `[server]` picks which attached client formats, by its config name; without it the default server for the buffer does. Lua: [`btv.lsp.format()`](../api/btv.lsp.md). See [Language features](../manual/language.md).

### :LspHover {#LspHover}

`:LspHover [server]`

Shows the hover documentation for the symbol under the cursor in a floating window. `[server]` asks one attached client by its config name; otherwise the servers' answers are merged. A second word fails with `E488: Trailing characters`. Lua: [`btv.lsp.hover()`](../api/btv.lsp.md). See [Language features](../manual/language.md).

### :LspImplementation {#LspImplementation}

`:LspImplementation [server]`

Jumps to the implementation of the symbol under the cursor, or opens a picker when there are several. `[server]` routes the request to one attached client. Lua: [`btv.lsp.implementation()`](../api/btv.lsp.md). See [Language features](../manual/language.md).

### :LspInfo {#LspInfo}

`:LspInfo`

Opens a read-only listing of the language servers: the ones attached to the current buffer, every running server, and the path of the LSP log file. Use it to check whether a server started and attached. See [Language features](../manual/language.md).

### :LspReferences {#LspReferences}

`:LspReferences [server]`

Lists every reference to the symbol under the cursor in a picker, even when there is only one. `[server]` asks one attached client by its config name; otherwise the servers' results are merged. Lua: [`btv.lsp.references()`](../api/btv.lsp.md). See [Language features](../manual/language.md).

### :LspRename {#LspRename}

`:LspRename [newname] [server]`

Renames the symbol under the cursor to `[newname]` across the project, through the language server. Without `[newname]` it prompts for the new name. A second word is the config name of the attached client to ask. Lua: [`btv.lsp.rename()`](../api/btv.lsp.md). See [Language features](../manual/language.md).

### :LspSignatureHelp {#LspSignatureHelp}

`:LspSignatureHelp [server]`

Shows the signature of the function call the cursor is in, in a floating window. `[server]` asks one attached client by its config name. Lua: [`btv.lsp.signature_help()`](../api/btv.lsp.md); [`btv.lsp.signature_help_autotrigger(true)`](../api/btv.lsp.md) shows it as you type a call's trigger characters. See [Language features](../manual/language.md).

### :LspTypeDefinition {#LspTypeDefinition}

`:LspTypeDefinition [server]`

Jumps to the definition of the type of the symbol under the cursor, or opens a picker when there are several. `[server]` routes the request to one attached client. Lua: [`btv.lsp.type_definition()`](../api/btv.lsp.md). See [Language features](../manual/language.md).

### :lua {#lua}

`:lua {chunk}`\
`:lua= {expr}`

Runs `{chunk}` as Lua in the editor's runtime, with the whole `btv.*` API
available: `:lua btv.o.number = true`. `print()` writes to the message line. An
error is reported as `E5108: Error executing lua: …`. The rest of the line is the
chunk, `|` included.

`:lua= {expr}` evaluates `{expr}`, pretty-prints the value and opens the
[`:messages`](#messages) panel; [`:=`](#equal) is the short form. A range before
`:lua` is ignored. There is no `:luafile` (use [`:source`](#source)) and no `:luado`.

### :lvimgrep {#lvimgrep}

`:lvim[grep] /{pattern}/[g][j] {file} ...`\
`:lvim[grep] {pattern} {file} ...`

Like [`:vimgrep`](#vimgrep), but makes a new location list for the current window.

### :lvimgrepadd {#lvimgrepadd}

`:lvimgrepa[dd] /{pattern}/[g][j] {file} ...`\
`:lvimgrepa[dd] {pattern} {file} ...`

Like [`:vimgrepadd`](#vimgrepadd), for the current window's location list.

### :lwindow {#lwindow}

`:lw[in[dow]] [height]`

Like [`:cwindow`](#cwindow), for the current window's location list: opens it as [`:lopen`](#lopen) does when it has entries, closes it when empty. The only spellings are `:lw`, `:lwin` and `:lwindow`.

### :make {#make}

`:mak[e][!] [args]`

Runs [`'makeprg'`](options.md#makeprg) (default `make`) and parses its output with [`'errorformat'`](options.md#errorformat) into a new quickfix list. `$*` in `'makeprg'` is replaced by `[args]`; without `$*`, `[args]` is appended. The command runs through `sh -c` with stderr merged into stdout, and asynchronously: you keep editing while it runs, and the list fills when it exits. Then the list opens if it has entries (as [`:cwindow`](#cwindow) does) and the cursor jumps to the first valid error; with `!` it opens the list but doesn't jump, so the cursor stays in the list. Output with no lines opens nothing. An empty `'makeprg'` fails with `E91`. The browser editor without a daemon has no processes to run, and `:make` fails there with an error.

### :marks {#marks}

`:marks [{names}]`

Lists the set marks in a panel: name, line, column and the line's text (or the file
for a mark in another buffer). The current buffer's special marks and `a`–`z` come
first, then the global `A`–`Z`, then `0`–`9`. `:marks aB` lists only those marks.
See [Marks and jumps](../manual/marks.md).

### :messages {#messages}

`:mes`, `:message`, `:messages`\
`:messages clear`

Opens the message history in a panel, scrolled to the newest message. Lines wrap,
and errors are shown in the `ErrorMsg` color. In the panel, `C` clears the history;
`q` or `<Esc>` closes it.

`:messages clear` empties the history. Any other argument: `E474: Invalid argument`.

### :move {#move}

`:[range]m[ove] {address}`

Moves the lines of `[range]` (default: the current line) to below the line at
`{address}`; `0` moves them to the top. The cursor ends on the last moved line.
Marks inside the moved lines move with them, so `'<` and `'>` still cover a moved
Visual selection: the `:m '>+1` then `gv` idiom works.

`{address}` is one address. Moving a range into itself is `E134: Cannot move a range
of lines into itself`; a missing address `E14`, trailing text `E488`.

### :new {#new}

`:new [{file}]`

Splits the current window horizontally and opens a new, empty `[No Name]` buffer in
the new window, or with `{file}` edits that file there, like
[`:split {file}`](#split). `:vertical new` is [`:vnew`](#vnew).

In the GUI, on a session whose files are on your machine, a typed `:newo` shows the
system's open dialog and runs `:new` with the file you pick. In the terminal UI,
`:newo` is `E492`.

### :nohlsearch {#nohlsearch}

`:noh`, `:nohlsearch`

Removes the search highlight until the next search. [`'hlsearch'`](options.md#hlsearch)
stays on.

### :normal {#normal}

`:[range]norm[al][!] {keys}`

Runs `{keys}` as Normal-mode commands, as if typed. The keys are literal: `<CR>` is
the four characters `<`, `C`, `R`, `>`, a space is a space, and a `|` is a key, not a
command separator. To send a special key, put the control character itself in the
string from Lua: `btv.cmd("normal! Afoo\27")` (`\27` is `<Esc>`).

Mappings are never applied, with or without `!`: both forms run the built-in
commands only, as vim's `:normal!` does. The `!` is accepted for vim compatibility.

If the keys stop partway through a command, it ends as if you pressed `<Esc>`: an
Insert you started is finished, a half-typed command line is dropped. Called from
Insert mode (through `<C-o>` or a mapping), the keys run in Normal mode and Insert
resumes afterwards.

With a range, the keys run once per line, starting at column 0 of each, and the
whole run is one undo step: `:%norm A;` appends `;` to every line. Without keys:
`E471: Argument required`.

### :only {#only}

`:on`, `:only`

Closes every other window in the tab page, floating windows included; the current
window takes the whole area. Buffers stay loaded. From a floating window it refuses:
`E5601: Cannot close window, only floating window would remain`.

### :PluginClean {#PluginClean}

`:PluginClean [plugin ...]`

Without arguments, deletes every cloned plugin directory under the install root that no spec declares any more. With names, deletes exactly those clones, declared or not, and nothing else: run [`:PluginInstall`](#PluginInstall) after it to get a fresh copy of a broken checkout. A local `dir` plugin (your own working tree) is never deleted; naming one is an error. `<Tab>` completes plugin names. See [`btv.plugins`](../api/btv.plugins.md).

### :PluginInstall {#PluginInstall}

`:PluginInstall [plugin ...]`

Clones every declared plugin that isn't on disk yet, at the commit its spec pins or the lockfile records, and loads the ones that aren't lazy. With names, installs only those plugins and their dependencies. The fresh clones are recorded in the lockfile, `<config>/bemtvi-lock.json`; plugins already present keep their lockfile entries. A failed clone stops the run with an error. `<Tab>` completes plugin names. See [`btv.plugins`](../api/btv.plugins.md).

### :PluginList {#PluginList}

`:PluginList`

Prints each declared plugin with its state: `installed` or `MISSING`, and `loaded`, `lazy`, `pinned` and `DRIFTED` (checked out at a commit other than the one the lockfile records) where they apply. [`:Plugins`](#Plugins) shows the same in a dashboard. See [`btv.plugins`](../api/btv.plugins.md).

### :PluginLock {#PluginLock}

`:PluginLock [plugin ...]`

Writes the commit every installed plugin is checked out at to the lockfile, `<config>/bemtvi-lock.json`. With names, re-records only those plugins (and their dependencies) and keeps every other entry as it is, so you can lock the one plugin you finished testing. The file is left untouched when nothing changed. Commit the lockfile with your config to reproduce the same plugin tree on another machine. `<Tab>` completes plugin names. See [`btv.plugins`](../api/btv.plugins.md).

### :PluginRestore {#PluginRestore}

`:PluginRestore [plugin ...]`

Checks out every plugin at the commit the lockfile records: the way to undo an update that broke something. With names, rolls back only those plugins and their dependencies. Plugins already at their locked commit, local `dir` plugins, uninstalled ones and ones with no lockfile entry are left alone. It reports how many it restored, and names any plugin whose commit can't be reached, leaving that checkout as it was. `<Tab>` completes plugin names. See [`btv.plugins`](../api/btv.plugins.md).

### :Plugins {#Plugins}

`:Plugins`

Opens the plugin manager dashboard in a centered floating window. It lists every declared plugin under `Loaded`, `Not loaded` and `Missing`, with flags (`lazy`, `pinned`, `drifted`) and a live spinner while git runs. Upper-case keys act on every plugin, lower-case keys on the plugin under the cursor:

| Key | Does |
| --- | --- |
| `I` / `i` | install ([`:PluginInstall`](#PluginInstall)) |
| `U` / `u` | update ([`:PluginUpdate`](#PluginUpdate)) |
| `S` / `s` | sync ([`:PluginSync`](#PluginSync)) |
| `R` / `r` | restore to the lockfile ([`:PluginRestore`](#PluginRestore)) |
| `X` | delete clones nothing declares ([`:PluginClean`](#PluginClean)) |
| `x` | delete this plugin's clone |
| `<CR>` | show or hide the plugin's details (description, url, pins, lazy triggers, the last error) |
| `<C-r>` | refresh |
| `q`, `<Esc>` | close |

See [`btv.plugins`](../api/btv.plugins.md) and [Recommended plugins](../guide/recommended-plugins.md).

### :PluginsWelcome {#PluginsWelcome}

`:PluginsWelcome`

Opens the first-run offer of the recommended plugin set again, even if you answered it before. Accepting it writes the chosen set to `<config>/lua/plugins.lua`, replacing what that file held, makes `init.lua` require it, and syncs. When no recommended set is registered it says so. See [Recommended plugins](../guide/recommended-plugins.md).

### :PluginSync {#PluginSync}

`:PluginSync [plugin ...]`

Makes the plugin tree match your declarations and the lockfile: installs what is missing, moves an existing checkout onto the commit the lockfile records when it has drifted, applies a `commit` or `tag` pin you changed in a spec, and fast-forwards only the plugins nothing pins. It does not advance past the lockfile; that is [`:PluginUpdate`](#PluginUpdate). With names, syncs only those plugins and their dependencies. Run it after pulling a newer lockfile. `<Tab>` completes plugin names. See [`btv.plugins`](../api/btv.plugins.md).

### :PluginUpdate {#PluginUpdate}

`:PluginUpdate [plugin ...]`

Fast-forwards every installed plugin that has no `commit` or `tag` pin, past the commit the lockfile records, then records the new commits in the lockfile. With names, updates only those plugins and their dependencies, and every other plugin keeps its checkout and its lockfile entry. Use [`:PluginRestore`](#PluginRestore) to go back. `<Tab>` completes plugin names. See [`btv.plugins`](../api/btv.plugins.md).

### :print {#print}

`:[range]p[rint]`

Echoes the lines of `[range]` (default: the current line). The message line shows
the last one, and every line is recorded in [`:messages`](#messages). It is
[`:global`](#global)'s default command. There are no `#` or `l` flags.

### :put {#put}

`:[line]pu[t][!] [{register}]`\
`:[line]pu[t][!] ={expr}`

Puts the contents of `{register}` (default: the unnamed register) as whole lines
below `[line]` (default: the current line), or above it with `!`. `:0put` puts them
above the first line. The text goes in linewise even when it was yanked
characterwise. The cursor ends on the first non-blank of the last inserted line.

`:put ={expr}` evaluates the Lua expression, as the expression register does (see
[Expressions](../manual/expressions.md)), stores the value in `"=` and puts it:
`:put =1+1` adds a line `2`. A bare `:put =` puts the value stored last.

An empty or unset register: `E353: Nothing in register {x}`. See
[Registers and the clipboard](../manual/registers.md).

### :pwd {#pwd}

`:pw[d]`

Echoes the current window's working directory: its [`:lcd`](#lcd) directory, else
its tab's [`:tcd`](#tcd) directory, else the global one. In a remote session it is
the daemon's directory.

### :quit {#quit}

`:q[!]`\
Also `:quit`.

Closes the current window. The buffer stays loaded, so a modified buffer doesn't
block closing a window that isn't the last. On a floating window, only the float
closes. On the last window of a tab page, with other tab pages open, the tab page
closes. In a dock, it closes the dock's tab, or the dock.

On the last window of the last tab page, `:quit` quits the editor, as
[`:quitall`](#quitall) does: if any buffer has unsaved changes it refuses with
`E37: No write since last change` and shows that buffer. `:q!` quits anyway and
discards them.

### :quitall {#quitall}

`:qa[!]`\
Also `:qall`, `:quita`, `:quitall`.

Quits the editor. If a buffer has unsaved changes, it refuses with `E37: No write
since last change (add ! to override)`; when the modified buffer isn't the current
one, it switches to it (crossing into its dock if it lives in one) and names it:
`E37: No write since last change for buffer {N}`. `:qa!` quits and discards every
change.

In a workspace session with
[`'workspacepersistunnamed'`](options.md#workspacepersistunnamed) on, a modified
`[No Name]` buffer that is shown in a window doesn't block the quit: the session
saves it. The exit autocmds (`QuitPre`, `ExitPre`, `VimLeavePre`, `VimLeave`) run
before the editor exits.

### :reconnect {#reconnect}

`:reconnect`

Re-dials the remote daemon now in a remote session, and resets the automatic retry budget. A dropped link is retried on its own a few times; use `:reconnect` once it has given up, after [`:disconnect`](#disconnect), or to retry sooner. Buffers, undo and windows stay as they are. It works the same in the browser editor connected to a daemon. In a local session (a serverless browser session included) it reports that it needs a daemon session. See [The edit-host split](../manual/edit-host-split.md#staying-connected-auto-reconnect).

### :redo {#redo}

`:red[o]`

Redoes one undone change, like `<C-r>`. It takes no argument (`E488`); for a count
use `{count}<C-r>`. At the newest change: `Already at newest change`.

### :RegisterFileTypes {#RegisterFileTypes}

`:RegisterFileTypes`

Windows only, and only in `bemtvi-gui`: adds bemtvi to Explorer's "Open with" list for every file type it recognizes, with its file icon. The keys go under `HKEY_CURRENT_USER`, so no administrator rights are needed. Windows doesn't let a program make itself the default; pick bemtvi once per type in "Open with". Anywhere else the command reports an error. [`:UnregisterFileTypes`](#UnregisterFileTypes) undoes it. See [`btv.file_associations`](../api/btv.file_associations.md).

### :registers {#registers}

`:reg [{names}]`\
Also `:registers`, `:di`, `:dis`, `:display`.

Lists the non-empty registers in a panel with the columns `Type Name Content`: `c`
or `l` for characterwise or linewise, the register, and its text with newlines shown
as `^J`. The order is `"`, `0`–`9`, `-`, `a`–`z`, then the read-only `%`, `/` and
`:`, then the clipboard registers `+` and `*`, read from the system clipboard.
`:reg a0+` lists only those. See [Registers and the
clipboard](../manual/registers.md).

### :resize {#resize}

`:res [{N}|+{N}|-{N}]`\
Also `:resize`.

Sets the current window's height to `{N}` text rows (the status line not counted),
or grows or shrinks it by `{N}` with `+` or `-`. With no argument it makes the
window as tall as it can. Something other than a number: `E487: Argument must be a
number`. `:vertical resize` sets the width in columns instead.

### :rshada {#rshada}

`:rsh[ada][!]`

Reads the shada store back into the running session. Registers that already hold
something keep it; with `!`, the stored values replace them. A file name argument is
not supported (`E474`): it always reads this instance's store. When shada is turned
off it says so (`E: shada is disabled — :rshada read nothing`). See
[Sessions and workspaces](../manual/sessions.md).

### :set {#set}

`:se[t] {arg} …`

Sets or shows options. Each `{arg}` is one of:

| `{arg}` | Effect |
| --- | --- |
| `{option}` | Turns a boolean option on; shows a number or string option's value. |
| `no{option}` | Turns a boolean option off. |
| `inv{option}`, `{option}!` | Toggles a boolean option. |
| `{option}?` | Shows the value. |
| `{option}={value}` | Sets a number or string option. |
| `{option}&` | Resets a string option to its default. |

Several `{arg}`s can follow one `:set`; the values asked for are shown together on
one line (`:set ts? sw?`). A backslash escapes the next character, so `\ ` puts a
space in a value.

For a buffer-local or window-local option, `:set` writes both the current
buffer's or window's value and the global value new buffers and windows start from.
[`:setlocal`](#setlocal) writes only the first, [`:setglobal`](#setglobal) only the
second. Each option's scope is in [Options](options.md).

An unknown option, a malformed value, or a form the option's type doesn't take is
`E518: Unknown option`. There is no `+=`, `-=` or `^=`, `{option}&` works only for
string options, and a bare `:set` or `:set all` doesn't list options. Lua's
`btv.o` / `btv.opt` set the same options (see
[Configuration](../guide/configuration.md)).

### :setfiletype {#setfiletype}

`:setf[iletype] {filetype}`

Sets the current buffer's filetype, and with it the tree-sitter language and the
`FileType` autocmds, the same as `:set filetype={filetype}`. Unlike vim's `:setf`,
it replaces a filetype that is already set. Without an argument: `E471: Argument
required`.

### :setglobal {#setglobal}

`:setg[lobal] {arg} …`

Like [`:set`](#set), but for a buffer-local or window-local option it writes only the
global value: the one new buffers and windows start from. The current buffer and
window keep theirs. `:setglobal {option}?` shows the global value. An option that has
no global value (one decided per buffer, like [`'filetype'`](options.md#filetype)) is
`E5100: {option} has no global value`.

### :setlocal {#setlocal}

`:setl[ocal] {arg} …`

Like [`:set`](#set), but for a buffer-local or window-local option it writes only the
current buffer's or window's value; the global value new buffers and windows start
from is unchanged. For a global option it is the same as `:set`.

### :silent {#silent}

`:sil[ent][!] {cmd}`

Runs `{cmd}` without its messages: nothing it echoes reaches the message line or
the [`:messages`](#messages) history.

Without `!`, errors still show: from the first error on, that error and anything
after it are kept. `:silent!` hides errors too, so a command that fails or doesn't
exist passes quietly. `btv.cmd(cmd, { silent = true })` is the Lua form.

### :sleep {#sleep}

`:sl [{N}]`, `:sl {N}m`\
Also `:sleep`.

Pauses the editor for `{N}` seconds (default 1), or `{N}` milliseconds with `m`.
Keys you type meanwhile are held and run when it ends, and `<C-c>` ends it early.
The client stays responsive. Anything other than a whole number: `E475: Invalid
argument`.

### :source {#source}

`:so[urce] {file}`

Runs the Lua file `{file}`. An error in it is reported as `E5113: Error while
sourcing {file}: …`. A file that can't be read: `E484: Can't open file {file}`.
Without an argument: `E471: Argument required`.

Vimscript can't be sourced: a file that doesn't end in `.lua` is refused with a
message saying so. The file name is taken as typed, so `%` and `~` are not
expanded.

### :split {#split}

`:sp [++enc={encoding}] [{file}]`\
Also `:spl`, `:split`.

Splits the current window horizontally. With no file both windows show the current
buffer; with `{file}`, the new window edits it as [`:edit`](#edit) does (the same
`%`, `#` and `++enc` handling). `:split` of the file you are already editing doesn't
read it again. `:vertical split` is [`:vsplit`](#vsplit).

In the GUI, on a session whose files are on your machine, a typed `:spo` shows the
open dialog and splits to the file you pick, and `:sp {dir}` shows the dialog in
`{dir}`. In the terminal UI, `:spo` is `E492`. See [Windows, tabs and
docks](../manual/windows.md).

### :substitute {#substitute}

`:[range]s[ubstitute]/{pattern}/{replacement}/[flags] [count]`\
`:[range]s[ubstitute] [flags] [count]`

Replaces matches of `{pattern}` with `{replacement}` on each line of `[range]`
(default: the current line). Without `g`, only the first match on each line.

`{pattern}` is a regex in the dialect [`'regexsyntax'`](options.md#regexsyntax)
selects: **PCRE by default**. One-or-more is a bare `+`, groups are `(…)`,
alternation is `|`: `:%s/\s+$//` trims trailing whitespace, where vim's `\s\+` would
look for a literal `+`. An empty pattern reuses the last search (`E35: No previous
regular expression` when there is none). Case follows
[`'ignorecase'`](options.md#ignorecase) and [`'smartcase'`](options.md#smartcase)
unless a flag says otherwise.

Any character other than a letter, digit, `\` or `"` can stand in for `/`
(`:s#/usr#/opt#`); a backslash before it makes it literal. A `|` inside the pattern
or the replacement is part of them (PCRE alternation); one after the last delimiter
starts the next command: `:s/a|b/c/g|w`.

Flags:

| Flag | Meaning |
| --- | --- |
| `g` | Replace every match on the line. |
| `c` | Ask before each match. |
| `i` | Ignore case. |
| `I` | Match case. |
| `n` | Count the matches and report them; change nothing. |

Any other flag is `E488: Trailing characters`: there is no `e`, `&`, `r`, `p`, `#`
or `l`. A `[count]` after the flags acts on `[count]` lines starting at the last line
of the range: `:s/a/b/ 3` changes the current line and the two below.

In the default PCRE dialect, the replacement understands:

| In `{replacement}` | Inserts |
| --- | --- |
| `$0`, `$1` … | the whole match, the first group, … |
| `${name}`, `${1}` | a named or numbered group (`${1}x` keeps the `x` apart from the number) |
| `$$` | a literal `$` |
| `\r`, `\n` | a line break, splitting the line |
| `\t` | a tab |
| `\\` | a backslash; `\` before any other character inserts that character |
| `~` | the previous replacement (`\~` is a literal `~`) |
| `\=` at the start | the value of a Lua expression: see [Expressions](../manual/expressions.md#substitutions) |

`&` is a literal `&` and `\1` is a literal `1` in this dialect. With
`'regexsyntax'` set to `vim`, the pattern and the replacement are vim's instead:
`\(…\)`, `\+`, `&`, `\1`, and the case modifiers `\u`, `\U`, `\l`, `\L`, `\e`,
`\E`.

With `c`, each match is highlighted and the prompt reads
`replace with {text} (y/n/a/l/q/^E/^Y)?`: `y` replaces it, `n` skips it, `a` replaces
it and every remaining match, `l` replaces it and stops, `q` or `<Esc>` stops, and
`<C-e>` / `<C-y>` scroll the window.

While you type the command, with [`'incsearch'`](options.md#incsearch) on, the
matches are highlighted, and once you start the replacement each match shows struck
through with the replacement beside it.

The whole substitute is one undo step. The cursor ends on the last changed line, the
pattern becomes the last search pattern (for `n` and the highlight), and the
command reports `{N} substitutions on {M} lines` unless it made a single
substitution. No match: `E486: Pattern not found`. A bare `:s`, optionally with new
flags and a count, repeats the last substitute with only those flags, like
[`:&`](#amp). In a buffer with [`'modifiable'`](options.md#modifiable) off: `E21`.
See [Substitute](../manual/patterns.md#substitute).

### :tab {#tab}

`:tab split`\
`:tab edit [{file}]`, `:tab new`, `:tab enew`\
`:tab drop {file}`

Makes the command after it open a new tab page instead of a window. `:tab split`
opens the current buffer in a new tab page with the same cursor and scroll position.
`:tab edit {file}` is [`:tabedit {file}`](#tabedit); `:tab new` and `:tab enew` open
an empty buffer in a new tab page. `:tab drop` is described under [`:drop`](#drop).

Only these commands take `:tab`; any other is `E492: Not an editor command: tab`.
Without a command: `E471: Argument required`.

### :tabclose {#tabclose}

`:tabc [{N}|+{N}|-{N}|$]`\
Also `:tabclo`, `:tabclose`.

Closes the current tab page, tab page `{N}`, the one `{N}` places to the right or
left, or the last one. Its windows close; its buffers stay loaded, so modified
buffers don't block it. On the only tab page: `E784: Cannot close last tab page`.
In a dock, closing its last tab closes the dock. A target that doesn't exist:
`E474: Invalid argument`.

Like every tab page command, it acts on the focused layer: the main area, or the
dock you are in. See [Permanent docks](../manual/docks.md).

### :tabedit {#tabedit}

`:tabe [{file}]`\
`:tabnew [{file}]`\
Also `:tabed`, `:tabedit`.

Opens a new tab page after the current one. With `{file}` it edits that file there
(reusing its buffer if it is already loaded); without one it opens an empty
`[No Name]` buffer. The new tab's window starts with the current window's local
options.

In the GUI, on a session whose files are on your machine, a typed `:tabeo` shows the
open dialog and opens the file you pick in a new tab page, and `:tabe {dir}` shows
the dialog in `{dir}`. In the terminal UI, `:tabeo` is `E492`.

### :tabfirst {#tabfirst}

`:tabfir`, `:tabfirst`, `:tabr`, `:tabrewind`

Goes to the first tab page of the focused layer.

### :tablast {#tablast}

`:tabl`, `:tablast`

Goes to the last tab page of the focused layer.

### :tabmove {#tabmove}

`:tabm [{N}|+{N}|-{N}|0|$]`\
Also `:tabmo`, `:tabmove`.

Moves the current tab page: to after tab page `{N}` (counted before the move), `{N}`
places right or left, to the front with `0`, or to the end with `$` or no argument.
A relative move stops at either end rather than wrapping. A malformed argument:
`E474: Invalid argument`.

### :tabnext {#tabnext}

`:tabn [{N}|+{N}|-{N}|$]`\
Also `:tabnext`.

Goes to the next tab page, wrapping from the last to the first, or to tab page `{N}`
(counting from 1), `{N}` tab pages on or back, or the last. `gt` and `{N}gt` do the
same. Anything else fails with `E474`.

### :tabonly {#tabonly}

`:tabo`, `:tabonly`

Closes every other tab page of the focused layer. Their buffers stay loaded.

### :tabprevious {#tabprevious}

`:tabp [{N}]`\
Also `:tabprevious`, `:tabN`, `:tabNext`.

Goes `{N}` tab pages back (default 1), wrapping from the first to the last. `gT`
does the same. A non-number fails with `E474`.

### :tcd {#tcd}

`:tc[hdir] [{dir}]`\
`:tc[hdir] -`\
Also `:tcd`.

Sets the working directory for the current tab page. It wins over [`:cd`](#cd), and
a window's [`:lcd`](#lcd) wins over it. Arguments and errors are those of `:cd`.

### :terminal {#terminal}

`:ter[minal] [{cmd} [{arg} …]]`

Opens a terminal in the current window: a new terminal buffer running your shell
(`$SHELL`), or `{cmd}` with its arguments. The words are split on spaces and run
directly, without a shell, so pipes and quotes in `{cmd}` aren't interpreted; run
`:terminal sh -c …` for those. The window enters Terminal mode, where keys go to the
program; `<C-\><C-n>` (or `<Esc>` three times) returns to Normal mode. See
[The terminal](../manual/terminal.md).

### :TSInstall {#TSInstall}

`:TSInstall [{lang} ...]`\
`:TSInstall {lang}@{ref}`\
`:TSInstall {owner}/{repo}[@{ref}]`\
`:TSUpdate [{lang} ...]`

Installs the treesitter grammar for each `{lang}`: its parser and the queries for highlighting, indentation, folds and text objects. Without an argument it installs the grammar for the current buffer's filetype. The install runs off the editor thread; the message line says when it starts and when it finishes. `{lang}@{ref}` builds the grammar's repository at a branch, tag or commit and remembers the ref; `{owner}/{repo}` installs straight from a GitHub repository (not in the browser build, which can't compile C). `:TSUpdate` reinstalls, at the remembered ref if there is one. It is a separate spelling handled by the same command, not an abbreviation. See [Installing treesitter grammars](../manual/treesitter-install.md).

### :TSInstallInfo {#TSInstallInfo}

`:TSInstallInfo`

Opens a listing of the installed treesitter parsers: for each, the queries it ships and the directory it was found in, and the ref it follows when it was installed with `@{ref}`. The search covers bemtvi's data directory and neovim's `site` directory. In the browser it lists the grammars the browser editor can load. See [Installing treesitter grammars](../manual/treesitter-install.md).

### :TSUpdate {#TSUpdate}

`:TSUpdate [{lang} ...]`

Reinstalls the treesitter grammar for each `{lang}`, or for the current buffer's filetype, at the ref it was installed with when there is one. It is handled by the same code as [`:TSInstall`](#TSInstall), which documents the arguments.

### :undo {#undo}

`:u[ndo] [{N}]`

Undoes one change, like `u`. With `{N}`, jumps to the undo state numbered `{N}`,
on any branch of the undo tree; `:undo 0` goes back to the text as it was first
loaded. A state that doesn't exist: `E830: Undo number {N} not found`; a
non-number: `E488: Trailing characters`. See [Undo and
repeat](../manual/undo-repeat.md) and [Undo steps](../manual/undo.md).

### :undolist {#undolist}

`:undol[ist]`

Lists the tips of the undo tree's branches in a panel, with vim's columns: the state
number, the number of changes from the start, how long ago it was made, and the
write number for a state that was written to disk. With no undo history: `Nothing
to undo`.

### :UnregisterFileTypes {#UnregisterFileTypes}

`:UnregisterFileTypes`

Windows only, and only in `bemtvi-gui`: removes what [`:RegisterFileTypes`](#RegisterFileTypes) added to Explorer, including the icon it gave a type. A type you made bemtvi's default through its "Open with" entry loses that default. See [`btv.file_associations`](../api/btv.file_associations.md).

### :version {#version}

`:ve`, `:vers`, `:versi`, `:versio`, `:version`

Shows bemtvi's version in a panel, with the license notices the build carries. `:ver`
is not `:version` here: it is [`:vertical`](#vertical).

### :vertical {#vertical}

`:vert {cmd}`\
Also `:ver`, `:vertical`.

Makes the command after it work on the vertical axis: `:vertical split` is
[`:vsplit`](#vsplit), `:vertical new` is [`:vnew`](#vnew), and
`:vertical resize {N}` sets the window's width instead of its height. Only these
take `:vertical`; any other command is `E492: Not an editor command: vertical`.
Without a command: `E471: Argument required`.

### :vglobal {#vglobal}

`:[range]v[global]/{pattern}/[{cmd}]`

Runs `{cmd}` on every line in `[range]` (default: the whole buffer) that does
**not** match `{pattern}`: the same as `:global!`. Everything else is as for
[`:global`](#global). `:v/x/d` keeps only the lines that contain `x`.

### :vimgrep {#vimgrep}

`:vim[grep] /{pattern}/[g][j] {file} ...`\
`:vim[grep] {pattern} {file} ...`

Searches each `{file}` for `{pattern}` and makes a new quickfix list with an entry for the first match on each line, or for every match with the `g` flag. Then it jumps to the first match, unless the `j` flag is given. It doesn't open the list window; use [`:copen`](#copen). The delimiter can be any non-word character (`#…#` works like `/…/`); a pattern that starts with a word character can go without delimiters and ends at the first blank.

The pattern uses the search engine of [`'regexsyntax'`](options.md#regexsyntax), which is PCRE by default, so `+`, `?`, `(…)` and `|` need no backslash: `:vimgrep /fo+ (bar|baz)/ %`. [`'ignorecase'`](options.md#ignorecase) and [`'smartcase'`](options.md#smartcase) apply as they do to `/`. No external program runs, so `:vimgrep` works in every build, the browser included. A file that is loaded in a buffer is searched with its current text, unsaved changes included. `%` and `#` expand to the current and alternate file.

File arguments must be file names: globs are not supported yet, and an argument such as `*.rs` fails with an error rather than matching nothing. No match fails with `E480: No match`. A `!` is accepted and ignored.

### :vimgrepadd {#vimgrepadd}

`:vimgrepa[dd] /{pattern}/[g][j] {file} ...`\
`:vimgrepa[dd] {pattern} {file} ...`

Like [`:vimgrep`](#vimgrep), but appends the matches to the current quickfix list instead of starting a new one.

### :vnew {#vnew}

`:vne[w] [{file}]`

Splits the current window vertically and opens a new, empty `[No Name]` buffer in
the new window, or with `{file}` edits that file there, like
[`:vsplit {file}`](#vsplit). Same as `:vertical new`.

In the GUI, a typed `:vnewo` shows the open dialog and runs `:vnew` with the file you
pick. In the terminal UI, `:vnewo` is `E492`.

### :vsplit {#vsplit}

`:vs [++enc={encoding}] [{file}]`\
Also `:vsp`, `:vspl`, `:vsplit`.

Splits the current window vertically, side by side; otherwise the same as
[`:split`](#split).

In the GUI, on a session whose files are on your machine, a typed `:vso` shows the
open dialog and splits to the file you pick, and `:vs {dir}` shows the dialog in
`{dir}`. In the terminal UI, `:vso` is `E492`.

### :wall {#wall}

`:wa[!]`\
Also `:wall`.

Writes every modified buffer that has a file name, and reports `{N} buffer(s)
written`. Modified buffers without a name are skipped. A buffer whose file changed
on disk since you read it is not overwritten: the others are written, bemtvi
switches to the first one it skipped and warns `WARNING: The file has changed on
disk since editing started (add ! to override)`. `:wa!` writes those too.

Each buffer's `BufWritePre` autocmds run before it is written, with that buffer
current.

### :wq {#wq}

`:wq[!] [{file}]`\
`:x[!] [{file}]`\
Also `:xit`, `:exit`.

Writes the current buffer, as [`:write`](#write) does, then closes the window as
[`:quit`](#quit) does once the write has landed. `!` is passed to both: it writes
over a file changed on disk, and on the last window it quits even if other buffers
have unsaved changes. If the write fails the buffer stays modified, so on the last
window the quit then stops with `E37`.

`:x`, `:xit` and `:exit` are the same command as `:wq`. Unlike vim's `:x`, they
write even when the buffer has no changes.

### :write {#write}

`:[range]w[!] [{file}]`\
Also `:write`.

Writes the whole buffer to its file. With `{file}`, writes it there and the buffer
takes that name: later `:w`s go to `{file}`, and the old file is left as it was. In
vim, `:w {file}` writes a copy and the buffer keeps its name. A `{file}` that already
exists, other than the buffer's own, is refused with `E13: File exists (add ! to
override)`; `:w! {file}` replaces it.

A buffer with no name: `E32: No file name`. If the file changed on disk since you
read or last wrote it, `:w` refuses with `WARNING: The file has changed on disk since
editing started (add ! to override)`, and a file with no write permission with
`E505: "{file}" is read-only (add ! to override)`; `:w!` writes anyway, and a
read-only file keeps its permissions. The `BufWritePre`
autocmds run first, so a format-on-save handler changes what is written, then
`BufWritePost`. The message reports the name, lines and bytes written. In a remote
session the bytes go to the daemon without blocking the editor.

With a range that isn't the whole buffer, only those lines are written, and the
buffer keeps its name and its modified state: `:1,5w {file}` writes lines 1 to 5 to
`{file}`. Writing part of a buffer over its own file needs `!` (`:1,5w!`), or it
fails with `E140: Use ! to write partial buffer`. `:w >> {file}` and `:w !{cmd}`
fail with an error saying they aren't supported, and there is no `:saveas` (use
`:w {file}`) and no `:update`.

In the GUI, on a session whose files are on your machine, a typed `:wo`, or `:w` on
an unnamed buffer, shows the system's save dialog and writes the buffer to the path
you choose. In the terminal UI, `:wo` is `E492`. See [Writing](../manual/files.md#writing).

### :wshada {#wshada}

`:wsh[ada]`

Writes the session state (registers, marks, history and the rest of shada) to the
store now, instead of waiting for the next automatic save. A file name argument is
not supported (`E474`): it always writes this instance's store. When shada is turned
off it says so (`E: shada is disabled — :wshada wrote nothing`). See
[Sessions and workspaces](../manual/sessions.md).

### :xall {#xall}

`:xa[!]`\
Also `:xall`, `:wqa`.

Writes every modified buffer, as [`:wall`](#wall) does, then quits once all the
writes have finished. If any write fails, the editor stays open. With nothing to
write it quits straight away, as [`:quitall`](#quitall) does, so a modified buffer
with no name stops it with `E37`. `!` is passed to the writes and the quit.
