# Registers and the clipboard

A register holds text you yanked or deleted, until you paste it. bemtvi has
vim's set of registers: one that every yank and delete fills, a history of recent
deletes, 26 you name yourself, read-only ones that hold editor state, and two that
reach the system clipboard. This chapter covers which command fills which
register, how to choose one, how to read them back, and how the clipboard works
in each client.

## Choosing a register

Type `"` and the register's name before a yank, delete, change or paste:

```
"ayy      yank the line into register a
"ap       paste register a after the cursor
"_dd      delete the line without saving it anywhere
"+yiw     yank the word to the system clipboard
```

Without a prefix, a yank or delete uses the unnamed register and `p` pastes from
it. A count goes before or after the prefix's command as usual: `"a3yy`,
`3"ap`.

## The registers

| Register | What it holds |
| --- | --- |
| `""` (unnamed) | the last yank, delete or change, whichever register it also went to |
| `"0` | the last yank made without naming a register |
| `"1`–`"9` | the last nine deletes of a line or more, newest in `"1` |
| `"-` | the last delete within one line |
| `"a`–`"z` | named registers: written only when you name them |
| `"A`–`"Z` | append to `"a`–`"z` instead of replacing them |
| `"_` | the black hole: writing to it discards the text, reading gives nothing |
| `"%` | the current buffer's file name (read-only) |
| `"/` | the last search pattern (read-only) |
| `":` | the last command-line command (read-only) |
| `".` | the text last typed in Insert mode (read-only) |
| `"+`, `"*` | the system clipboard; both name the same one |
| `"=` | the expression register: prompts for a Lua expression and holds its result |

### How yanks and deletes fill them

- A yank with no register named goes to `""` and `"0`. It never touches
  `"1`–`"9`.
- A delete or change of a line or more goes to `""` and `"1`, and what was in
  `"1`–`"8` moves up one, so the oldest falls off `"9`. `dd` `dd` `"2p` pastes
  the first line you deleted.
- A delete within one line goes to `""` and `"-`. A delete over a motion such as
  `%`, `/`, `n` or `` ` `` goes to `"1` as well as `"-`, even within one line.
- Naming a register (`"add`) writes that register and `""`. A named delete of a
  line or more also shifts `"1`–`"9`.
- An uppercase name appends: `"Ayy` adds the line to what `"a` holds. If either
  part is whole lines, the result is too.
- `"_` takes nothing and changes no other register, so `"_dd` keeps the unnamed
  register for the next `p`.

A register is charwise or linewise. A linewise register (from `yy`, `dd`, `V`,
`Y`) pastes on new lines below or above the cursor; a charwise one pastes into the
line. There are no blockwise registers, as there is no blockwise Visual mode.

`p` over a Visual selection puts the replaced text in the unnamed register, and
`P` over one leaves it alone; see [Visual and Select mode](visual.md#pasting-over-a-selection).

The [`:delete`](../reference/ex-commands.md#delete) command fills registers the
way `dd` does, and takes a register name: `:3,5d a` deletes lines 3 to 5 into
`"a`.

### The expression register

`"=` opens a prompt on the command line. Type a Lua expression and `<CR>`, and the
next `p` or `P` pastes its value: `"=6*7<CR>p` pastes `42`. In Insert mode and on
the command line, `<C-r>=` does the same and inserts the value in place. The
expression runs in bemtvi's sandboxed second Lua VM, not vimscript; see
[Expressions](expressions.md).

## Inserting a register while typing

In Insert mode, `<C-r>{reg}` inserts the contents of register `{reg}` at the
cursor and you keep typing: `<C-r>"` inserts the last yank, `<C-r>a` register
`a`, `<C-r>+` the clipboard.

On the command line (`:`, `/`, `?`), `<C-r>{reg}` does the same, which is how you
put a yanked word into a substitution: `yiw` then `:s/<C-r>"/new/`. On the command
line `<C-r><C-w>` inserts the word under the cursor. vim's `<C-r><C-r>{reg}`,
`<C-r><C-o>{reg}` and `<C-r><C-p>{reg}` work too, and insert the register the
same way.

## Listing and putting registers

[`:registers`](../reference/ex-commands.md#registers) (or `:display`) opens a
listing of the registers: each one's type (`c` for charwise, `l`
for linewise), name and contents. `:registers a` lists only `"a`. `q` closes the
listing.

[`:put`](../reference/ex-commands.md#put) pastes a register on its own line,
whatever its type:

| Command | What it does |
| --- | --- |
| `:put` | put the unnamed register below the current line |
| `:put {reg}` | put register `{reg}` below the current line |
| `:{N}put` | put it below line `{N}` |
| `:0put`, `:put!` | put it above the first line, or above the current line |

## Macros are registers

A keyboard macro records into a register as key notation: `<F2>a` … `<F2>` fills
`"a`, and `<F3>a` plays it. Because it is ordinary text, `"ap` pastes the macro so
you can edit it, and yanking the edited text back into `"a` stores it again. See
[Keyboard macros](macros.md).

## The system clipboard

`"+` and `"*` both read and write the system clipboard. `"+y` yanks to it, `"+p`
pastes from it. A yank to the clipboard also fills the unnamed register, so a
plain `p` pastes it too. Text that ends in a newline pastes linewise; the
clipboard itself stores no type.

There is no `'clipboard'` option: a plain `y`, `d` or `p` never touches the
clipboard. Name `"+` when you want it, or use the default mappings:

| Mode | Keys | What they do |
| --- | --- | --- |
| Visual | `<C-c>`, `<C-S-c>` | copy the selection to the clipboard (`"+y`) |
| Normal | `<C-v>`, `<C-S-v>` | paste the clipboard at the cursor (`"+P`) |
| Insert | `<C-v>`, `<C-S-v>` | paste the clipboard at the cursor (`<C-r>+`) |
| Command-line | `<C-v>`, `<C-S-v>` | paste the clipboard into the line (`<C-r>+`) |

A mapping of your own on any of these keys replaces the default one. In
[modeless editing](modeless.md), the usual Ctrl chords cut, copy and paste.

Which clipboard bemtvi reaches depends on where it runs:

- **macOS** uses `pbcopy` and `pbpaste`.
- **Linux** uses the first that works of `wl-copy`/`wl-paste` (with
  `$WAYLAND_DISPLAY` set), `xclip` or `xsel` (with `$DISPLAY` set), and, inside
  tmux, tmux's own buffer, which tmux forwards to the outer terminal.
- **Windows** uses the Windows clipboard directly.
- **No usable tool** (an ssh session, a server with no display): bemtvi asks the
  terminal to set its own clipboard with an OSC 52 escape, when the terminal
  client supports it. That reaches the clipboard of the machine you are sitting
  at.
- **Inside zellij**, a copy goes to the terminal as an OSC 52 escape, which
  zellij passes on to the terminal it runs in, even when a tool is found. The
  tool would run from zellij's background server, and under GNOME `wl-copy`
  started from there can't get the window focus it needs: windows flash in the
  task bar, and a copy can hang. A paste still uses the tool, so it sees what
  other programs copied. tmux doesn't pass a program's OSC 52 on by default, so
  inside tmux copies keep using the tool. `BEMTVI_OSC52=0` turns OSC 52 off.
- **The browser client** uses the browser's clipboard, which the browser may ask
  you to allow.

With no clipboard at all, `"+` and `"*` fail with
`clipboard: No provider available for register '+'/'*'` instead of quietly using
another register.

A clipboard tool that fails says so, naming the tool: `clipboard: xclip failed:
…` for a read or a copy, rather than an empty paste or a silent copy. A tool
gets one second; one still running then is stopped, with `clipboard: wl-paste did
not finish within 1s and was stopped`. That happens when the tool waits for a
window it can't get, as `wl-paste` can under GNOME when bemtvi runs in a terminal
multiplexer. A yank whose copy failed still fills the unnamed register. The
clipboard is only read for a paste: the hint a which-key plugin shows after `"`
lists `+` and `*` as the system clipboard without reading them.

## Registers across sessions

The named registers, the numbered registers, the unnamed register and `"-` are
saved in the session state (shada) and are there again the next time you start
bemtvi. Macros come back with them. The read-only registers and the clipboard are
not saved. See [Sessions and workspaces](sessions.md).

## From Lua

[`btv.reg`](../api/btv.reg.md) reads and writes registers from a config or
plugin: `btv.reg.get("a")`, `btv.reg.set("a", "text")`, `btv.reg.gettype("a")`.
[`btv.clipboard`](../api/btv.clipboard.md) reads and writes the system clipboard
directly, without touching any register.
