# Modes and editing models

bemtvi is a modal editor: what a key does depends on the mode you are in. This
chapter lists every mode, how you enter and leave it, and what the keys common to
all of them (`<Esc>`, `<C-c>`, counts, `<Leader>`) do. It ends with the three
alternative editing models you can switch to: Helix mode, multi-cursor and
modeless.

## The modes

| Mode | Status line | Code | Enter with | Leave with |
| --- | --- | --- | --- | --- |
| Normal | `NORMAL` | `n` | `<Esc>` from any other mode | n/a |
| Insert | `INSERT` | `i` | `i` `a` `I` `A` `o` `O` `s` `c{motion}` … | `<Esc>`, `<C-[>` |
| Replace | `REPLACE` | `R` | `R` | `<Esc>` |
| Visual | `VISUAL` | `v` | `v` | `<Esc>` |
| Visual line | `V-LINE` | `V` | `V` | `<Esc>` |
| Select | `SELECT` | `s` | `gh`, `gH`, `<C-g>` from Visual | `<Esc>`, `<C-g>` back to Visual |
| Command-line | `COMMAND` | `c` | `:` `/` `?` | `<CR>` runs it, `<Esc>` cancels |
| Terminal | `TERMINAL` | `t` | `:terminal`, `i` in a terminal buffer | `<C-\><C-n>`, `<Esc>` three times |
| Multi-cursor placement | `MULTICURSOR` | `m` | `<A-c>` | `<Esc>` |
| Helix normal | `HELIX` | `hn` | `:helix` | `:helix` |
| Helix select | `HELIX-SEL` | `hs` | `v` in Helix normal | `<Esc>` |

The status line names the current mode on its left. The code column is what
[`btv.mode()`](../api/btv.md) returns in its `mode` field, and what a spec's
`t:mode()` reports. A config that reacts to the mode reads it there.

There is no operator-pending mode of its own. After `d`, `c`, `y` or another
operator, the editor is still in Normal mode (code `n`) and waits for a motion or
text object. For the same reason there are no operator-pending mappings: `"o"` is
not a mapping mode.

There is no blockwise Visual mode. `<C-v>` in Normal mode pastes the system
clipboard (see [Registers and the clipboard](registers.md)), and in Visual mode
`<C-v>` reports that blockwise visual is not implemented. For column edits, use
[multi-cursor](multicursor.md).

### Normal

Normal mode is where you start and where `<Esc>` brings you back. Keys are
commands: motions move the cursor ([Moving around](moving.md)), operators change
text ([Changing text](changing.md)), and `:` opens the command line.

### Insert

Typed keys go into the buffer. `<Esc>` or `<C-[>` returns to Normal mode. A count
before the command that entered Insert repeats what you typed: `3ia<Esc>` inserts
`aaa`. The keys available while typing are in [Insert mode](insert.md).

### Replace

`R` enters Replace mode: each character you type overwrites the one under the
cursor, and past the end of the line it appends. `<BS>` moves back and restores
the original character. `<CR>` breaks the line. A count repeats the replacement:
`2Rxy<Esc>` on `abcdef` gives `xyxyef`.

To replace a single character without entering a mode, use `r{char}`. With a
count it replaces that many characters: `3rz` on `abcdef` gives `zzzdef`. In
Visual mode, `r{char}` replaces every selected character. In Normal mode, `r<CR>`
replaces the character with a line break.

### Visual and Select

`v` starts a charwise selection and `V` a linewise one. Motions extend it, and an
operator acts on it at once. Select mode is a selection that typing replaces, as
in a GUI text field. Both are covered in [Visual and Select mode](visual.md).

### Command-line

`:` opens the command line for an ex command, and `/` and `?` open it for a
forward or backward search. `<CR>` runs the line and `<Esc>` cancels it. From
Visual mode, `:` starts the line with the `'<,'>` range of the selection. The
editing keys, history and completion are in [The interface](interface.md), and
search patterns in [Searching and patterns](patterns.md).

### Terminal

`:terminal` opens a terminal buffer and puts you in Terminal mode, where every key
goes to the program running in it. `<C-\><C-n>`, or `<Esc>` pressed three times,
returns to Normal mode, where the
terminal's output is ordinary read-only text you can scroll and yank. `i` goes
back to Terminal mode. See [The terminal](terminal.md).

## `<Esc>` and `<C-c>`

`<Esc>` leaves whatever mode you are in for Normal mode, and cancels a command you
have started typing: a count, a pending operator (`d<Esc>`), a register prefix.
On the command line it discards the line without running it. `<C-[>` is the same
key as `<Esc>`.

`<C-c>` is not a second `<Esc>` as it is in vim:

| Mode | `<C-c>` |
| --- | --- |
| Normal | does nothing |
| Insert | does nothing; you stay in Insert |
| Command-line | does nothing; the line stays open |
| Visual | copies the selection to the system clipboard (`"+y`) and returns to Normal |

The Visual mapping is a default one: a mapping of your own replaces it.

## Counts

Most Normal-mode commands take a count typed before them: `3j` moves down three
lines, `3x` deletes three characters, `3.` repeats the last change on three
items. A count before an operator and a count before its motion multiply:
`2d3w` deletes six words. Commands that do not use a count ignore it. Each
chapter says where a count applies.

## Multi-key commands and `'timeout'`

Built-in commands that take more than one key (`gg`, `dw`, `"ay`, `<C-w>s`) wait
for the next key as long as it takes.

A [mapping](../api/btv.keymap.md) whose left-hand side is a prefix of a longer
mapping is different: when you type the shorter one, bemtvi cannot tell yet which
you mean. It waits [`'timeoutlen'`](../reference/options.md#timeoutlen)
milliseconds (default `1000`) for the next key, then runs the shorter mapping.
With [`'timeout'`](../reference/options.md#timeout) off it waits until you type
another key. A mapping that shares only a prefix with a built-in command
(a `gh` mapping and the built-in `gg`) does not delay the built-in.
[`'showcmd'`](../reference/options.md#showcmd) shows the keys typed so far.

## `<Leader>`

`<Leader>` in a mapping's left-hand side stands for the key in `btv.g.mapleader`,
`\` when it is unset. It is replaced when the mapping is defined, so set the
leader before the mappings that use it:

```lua
btv.g.mapleader = " "
btv.keymap.set("n", "<Leader>w", "<Cmd>write<CR>")   -- <Space>w
```

`<LocalLeader>` works the same way with `btv.g.maplocalleader`.

## Alternative editing models

The modes above are vim's model. bemtvi has three others you can switch to. Each
has its own page.

### Helix mode

[Helix mode](helix-mode.md) is a selection-first model in the style of the Helix
editor. Every cursor is a selection, a motion selects what it moves over, and a
verb acts on the selection at once with no operator-pending wait: `wd` deletes the
next word. Turn it on with `:helix` or `btv.helix.enable()` in your config. The
status line then reads `HELIX` or `HELIX-SEL`.

### Multi-cursor

[Multi-cursor](multicursor.md) keeps vim's grammar and runs it at several cursors.
`<A-c>` enters a placement mode (`MULTICURSOR`) where motions move one cursor and
`c` drops another at its position. `<Esc>` ends placement, and from then on every
motion, operator, Visual selection and insert acts at all the cursors. A second
`<Esc>` goes back to one cursor.

### Modeless

[Modeless editing](modeless.md) (`:set modeless`) makes bemtvi behave like a GUI
text editor: you are always typing, Shift with an arrow selects, typing replaces
a selection, and the usual Ctrl chords copy, paste and undo. There is no Normal
mode to fall into. It works in the GUI and the browser client; the terminal client
refuses it.
