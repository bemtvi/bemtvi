# Undo and repeat

This chapter covers taking changes back and doing them again: undo and redo, the
undo tree and moving through it by count or by time, the `.` command that repeats
your last change, and the commands that repeat a change over many lines. How big
one undo step is has its own page, [Undo steps](undo.md), and recording key
sequences has [Keyboard macros](macros.md).

## Undo and redo

| Key or command | What it does |
| --- | --- |
| `u`, [`:undo`](../reference/ex-commands.md#undo) | undo one step; `{count}u` undoes `{count}` |
| `<C-r>`, [`:redo`](../reference/ex-commands.md#redo) | redo one step; `{count}<C-r>` redoes `{count}` |
| `:undo {N}` | go to the state numbered `{N}`, wherever it is in the tree |
| `:undo 0` | go back to the state before the first change |

`u` at the oldest state says `Already at oldest change`. There is no `U` (vim's
undo-all-changes-on-the-line). In Visual mode `u` makes the selection lowercase
and `<C-r>` does nothing, so leave the selection before undoing.

A step is smaller in bemtvi than in vim: typing undoes about a word at a time,
not everything typed since entering Insert. [Undo steps](undo.md) lists where a
step ends and what stays in one piece (a paste, a mapping, a `.` repeat).

## The undo tree

If you undo and then make a new change, vim and bemtvi keep the undone changes
as a branch instead of throwing them away. `u` and `<C-r>` move up and down the
current branch. To reach the others, move through the states in the order you
made them:

| Key or command | What it does |
| --- | --- |
| `g-` | go to the previous state in time, across branches |
| `g+` | go to the next state in time |
| [`:earlier {N}`](../reference/ex-commands.md#earlier) | go `{N}` states back in time |
| [`:later {N}`](../reference/ex-commands.md#later) | go `{N}` states forward |
| `:earlier {N}s` | go to the state of `{N}` seconds ago; also `m`, `h` and `d` for minutes, hours and days |
| `:later {N}s` | the same, forward |
| `:earlier {N}f` | go back `{N}` file writes; `:earlier 1f` in a modified buffer returns to the text on disk |
| `:later {N}f` | go forward `{N}` file writes |
| [`:undolist`](../reference/ex-commands.md#undolist) | list the tip of each branch |

`:earlier` and `:later` with no argument move one state. Any other suffix is an
error (`E475: Invalid argument`). `g-` and `g+` work in Normal mode only.

```
x u x     →  two branches: one where the first x happened, one where the second did
g-        →  the first x's state, which u and <C-r> cannot reach from here
g-        →  the text before either x
```

`:undolist` shows one row per branch tip: its state number, how many changes lead
to it, and when it was made. A config or plugin reads the whole tree with
[`btv.undotree.get()`](../api/btv.undotree.md).

[`'undolevels'`](../reference/options.md#undolevels) is how many states a buffer
keeps (default `1000`). It is buffer-local. `-1` records nothing, so `u` has
nothing to take back. With bemtvi's word-sized steps, 1000 states cover less
typing than they do in vim.

Undo history lasts as long as the editor session. There is no `'undofile'`: the
history is not saved, so after a restart `u` starts from the text as it was read.

## Repeating the last change: `.`

`.` repeats the last change at the cursor: an operator with its motion or text
object, an Insert with what you typed, `x`, `r`, `~`, `J`, a paste, a Visual
operation.

```
dw..        →  deletes three words
cwX<Esc>w.  →  changes the next word to X too
yyp.        →  pastes the line twice
```

A count replaces the original count: after `dw`, `3.` deletes three words; after
`2x`, `.` deletes two characters again. After a Visual operation, `.` acts on the
same amount of text from the cursor.

`.` does not repeat an ex command or a motion. `u` after `.` undoes the whole
repeat in one step.

## Repeating `:substitute`

| Key or command | What it does |
| --- | --- |
| `&`, [`:&`](../reference/ex-commands.md#amp) | repeat the last `:s` on the current line, without its flags |
| `:&&` | repeat it on the current line with the same flags |
| `g&` | repeat it on every line with the same flags (`:%&&`) |

```
:s/a/b/<CR>  j  &      →  replaces the first a on the next line too
:s/a/b/g<CR> g&        →  replaces every a on every line
```

`:&` takes a range like `:s`. See [Searching and patterns](patterns.md) for
`:substitute` itself.

## Repeating over many lines

[`:normal`](../reference/ex-commands.md#normal) runs Normal-mode keys from the
command line, once per line of its range:

```
:%normal Ax<CR>      →  appends x to every line
```

[`:global`](../reference/ex-commands.md#global) runs a command on every line that
matches a pattern, and pairs with `:normal`:

```
:g/TODO/normal A!<CR>   →  appends ! to every line containing TODO
```

`:v` (or `:g!`) runs it on the lines that don't match. Patterns are PCRE by
default; see [Searching and patterns](patterns.md). A `:normal` or `:g` run is one
undo step.

## Keyboard macros

A macro records the keys you type into a register and plays them back. bemtvi
puts this on `<F2>` and `<F3>` instead of vim's `q` and `@`: `<F2>a` starts
recording into `"a`, `<F2>` stops, `<F3>a` plays it, `{count}<F3>a` plays it
`{count}` times and `<F3><F3>` plays the last one again. A macro is ordinary
key notation in a register, so you can paste it, edit it and yank it back. The
details, including how to put the vim keys back, are in
[Keyboard macros](macros.md).
