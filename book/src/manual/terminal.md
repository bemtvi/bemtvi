# The terminal

`:terminal` runs a shell or another program inside a buffer. This chapter
covers opening one, typing into it, reading and copying its output, and what
happens when the program exits. It also covers terminals in docks and terminals
in remote and browser sessions.

## Opening a terminal

[`:terminal`](../reference/ex-commands.md#terminal) (`:ter`, `:term`) opens a
terminal in the current window, in place of the buffer shown there. It doesn't
split; to get one beside your file, split first (`<C-w>s`, `<C-w>v`) or open it
in a [dock](#terminals-in-docks).

```vim
:terminal              " your default shell
:terminal htop         " run a program directly
:terminal cargo test   " a program and its arguments
```

With no argument it starts your login shell (`$SHELL` on Unix). With arguments,
the words are split on whitespace and run as a program with its arguments, with
no shell in between: quotes, pipes and `$VAR` are passed through literally. To
run a shell pipeline, or an argument that contains a space, use
[`btv.terminal.open`](../api/btv.terminal.md) with a list:

```lua
btv.terminal.open({ cmd = { "sh", "-c", "make 2>&1 | less" } })
btv.terminal.open({ cmd = "lazygit", cwd = "/path/to/repo" })
```

The terminal starts in the editor's working directory (`:cd`, `:lcd` and `:tcd`
count). The program inherits the editor's environment, with `TERM` set to
`xterm-256color` and `COLORTERM` to `truecolor`, so colors and full-screen
programs work. The terminal is sized to its window and resizes with it.

The buffer is named after the command (`shell` with no argument), and takes the
program's window title once the program sets one.

## Terminal mode and Normal mode

A new terminal starts in **Terminal mode**: every key you type goes to the
program, including `<Esc>`, `<C-w>` and `:`. To use editor keys you leave
Terminal mode for Normal mode in the same buffer.

| Key (Terminal mode) | Does |
| --- | --- |
| `<C-\><C-n>` | Go to Normal mode |
| `<Esc><Esc><Esc>` | Go to Normal mode, when typed quickly (each within half a second) |
| `<C-\><C-r>{reg}` | Type the contents of register `{reg}` into the program |
| `<C-\><C-r><C-w>` | Type the word under the cursor |
| `<C-S-r>{reg}` | Same as `<C-\><C-r>{reg}`, in a client that can send Ctrl+Shift |
| `<C-\>` then any other key | Send both keys to the program |

The first two `<Esc>` presses of the triple still reach the program, so `<Esc>`
keeps working in vim, `less` or a shell's vi mode. A slow `<Esc>` starts the count
over. `<C-\>` is also recognized as `<C-4>`, which is how some terminals send it.
In a pasted register, line breaks are sent as `<CR>`, so each line runs like typed
input.

In Normal mode the terminal buffer reads like any other buffer: move, search,
scroll, start a Visual selection, use `<C-w>` and `:` commands. The program keeps
running and its output keeps arriving, but it doesn't move your cursor. The buffer
is read-only while the program runs: an edit fails with `E21`.

`i`, `a`, `I`, `A`, `o` or `O` returns to Terminal mode, with the cursor back at
the program's input position.

With [`'modeless'`](modeless.md) on, a terminal has no Normal mode to rest in:
`<C-\><C-n>` leaves you in Terminal mode.

## Scrollback

The buffer holds the lines that scrolled off the top of the screen, followed by
the screen itself. [`'scrollback'`](../reference/options.md#scrollback) sets how
many scrolled-off lines a terminal keeps: 10000 by default, at most 1000000. Set
it before you open the terminal; a terminal keeps the value it started with.
Unlike neovim's, the option is global, not per buffer.

A full-screen program that uses the alternate screen (`htop`, `vim`, `less`)
shows only its screen while it runs.

Pressing `<C-c>` while a command floods the terminal with output trims the
scrollback to the most recent lines and marks the cut with an "earlier lines
trimmed" line, so the buffer stays readable after you interrupt a runaway command.
A `<C-c>` at an idle prompt, or to a program that only redraws its screen, trims
nothing.

## Copying from a terminal

Go to Normal mode and yank as in any buffer: `yy`, `y}` or a Visual selection and
`y`, into any register or the clipboard (see
[Registers and the clipboard](registers.md)). To send text the other way, use
`<C-\><C-r>{reg}` in Terminal mode, or paste with your client's paste key.

## When the program exits

When the program exits, bemtvi appends `[Process exited N]` with its exit code,
and the buffer drops to Normal mode. The buffer is then an ordinary scratch
buffer holding the final output, with its colors kept: you can edit it, and since
nothing saved it, it counts as modified. `:q` and `:qa` warn with `E37` before
discarding it; use `:q!` or `:bd!`.

Deleting a terminal buffer while its program runs (`:bd`) kills the program. A
live terminal never counts as modified, so it doesn't block `:q` or `:qa` either;
quitting the editor ends its programs.

## Terminals in docks

A [dock](docks.md) is a good home for a terminal you want to keep around: it
stays put across tabs, and hiding the dock keeps the terminal running.

```vim
:DockOpen bottom 12    " open a dock at the bottom, 12 rows high
:DockFocus bottom
:terminal
```

`:DockToggle bottom` hides the dock with the terminal still running, and shows it
again as you left it. `:DockClose bottom` discards it.

## Remote sessions and the browser

In a session connected to a daemon, the program runs on the daemon's machine, in
the daemon's working directory, and its output streams back to you. Everything
above works the same.

The [browser editor](browser-editor.md) has no terminal of its own. Connected to a
daemon, `:terminal` runs the program on the daemon as above. Without one,
`:terminal` fails with `E: :terminal requires a daemon connection in this build`.
