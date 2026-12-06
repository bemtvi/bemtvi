# Insert mode

Insert mode is where typing puts text into the buffer. This chapter covers the
keys that enter and leave it, the keys that do something other than type while
you are in it, how new lines get their indent, auto-pairs, Replace mode, the
input method, and how your typing splits into undo steps. Completion and
snippets have their own chapter, [Completion and snippets](completion.md).

## Entering Insert mode

| Key | Where typing starts |
| --- | --- |
| `i` | Before the cursor. |
| `a` | After the cursor. |
| `I` | Before the first non-blank character of the line. |
| `A` | At the end of the line. |
| `o` | On a new line below. |
| `O` | On a new line above. |
| `c{motion}`, `cc`, `C`, `s`, `S` | Where the changed text was; see [Changing text](changing.md). |

A count repeats what you type when you press `<Esc>`: `3ix<Esc>` types `xxx`,
and `3ox<Esc>` opens three lines holding `x`. Moving the cursor with an arrow
key during the insert cancels the repeat.

bemtvi has no `gi` (insert where Insert mode was last left) and no `gI` (insert
at column 0).

## Leaving Insert mode

`<Esc>` or `<C-[>` returns to Normal mode. The cursor moves back one character,
onto the last one you typed, as in vim.

`<C-c>` does not leave Insert mode. Map it if you want vim's behavior:

```lua
btv.keymap.set("i", "<C-c>", "<Esc>")
```

## Keys in Insert mode

| Key | What it does |
| --- | --- |
| `<BS>`, `<C-h>` | Delete the character before the cursor. At column 0, join the line to the one above. It also deletes text from before the insert started. |
| `<Del>` | Delete the character under the cursor. At the end of the line, join the next line. |
| `<C-w>` | Delete the word before the cursor. |
| `<C-t>`, `<C-d>` | Indent or outdent the line to the next or previous multiple of `'shiftwidth'`; see [Indentation](indentation.md). |
| `<C-u>` | Delete the text typed on this line since the insert started; pressed again, delete the rest of the line before the cursor. |
| `<CR>`, `<C-j>`, `<C-m>` | Break the line. The new line gets its indent; see [Indent on a new line](#indent-on-a-new-line). |
| `<Tab>`, `<C-i>` | Insert a tab, or spaces; see [Tabs and spaces](#tabs-and-spaces). |
| `<C-r>{reg}` | Insert the contents of register `{reg}`. |
| `<C-r><C-w>` | Insert the word under the cursor. |
| `<C-r>=` | Open a prompt for a Lua expression and insert its result; see [Expressions](expressions.md). |
| `<C-v>` | Insert the system clipboard (the `+` register). |
| `<C-o>` | Run one Normal-mode command, then return to Insert mode at the same place. |
| `<C-g>u` | End the current undo step here. |
| `<Left>` `<Right>` | Move one character. |
| `<Up>` `<Down>` | Move one line. |
| `<Home>` | Move to column 0 (not the first non-blank). |
| `<End>` | Move past the last character of the line. |
| `<PageDown>` `<PageUp>` | Scroll a page, like `<C-f>` and `<C-b>` in Normal mode. The cursor moves with the page. |

`<C-r>{reg}` takes any register name ([Registers and the
clipboard](registers.md)). A key after `<C-r>` that is not a register name
cancels and inserts nothing.

`<C-o>` takes counts and operators: `<C-o>2w` moves two words, `<C-o>dd`
deletes the line, `<C-o>0` goes to column 0.

`<C-v>` is not vim's literal-insert key. It is a default mapping, and a
config can bind it to something else:

```lua
btv.keymap.set("i", "<C-v>", function() end)   -- turn it off
```

The arrow keys, `<Home>`, `<End>`, `<PageDown>` and `<PageUp>` start a new insert where they land: a
count from `3i` stops repeating, and `<C-w>` and `<C-u>` stop at the new place.

### Vim keys bemtvi does not have

| Key | In vim |
| --- | --- |
| `<C-a>` | Insert the last inserted text. |
| `<C-@>` | Insert the last inserted text and leave Insert mode. |
| `<C-k>{a}{b}` | Insert a digraph. |
| `<C-v>`, `<C-q>` | Insert the next key literally. |
| `<C-e>`, `<C-y>` | Insert the character below or above the cursor. (With the completion popup open they abort and accept; see below.) |
| `<C-x>` submodes | `<C-x><C-l>`, `<C-x><C-f>` and the rest. Only `<C-x><C-o>`, which opens the completion popup, exists. |
| `<C-n>`, `<C-p>` | Complete from words in the buffer without setup. bemtvi needs `btv.complete.setup{}` first. |
| `<C-g>j`, `<C-g>k` | Move to the column where the insert started. bemtvi reports `i_CTRL-G_j is not implemented`. |
| `<C-c>` | Leave Insert mode. |

## Tabs and spaces

By default `<Tab>` inserts a tab character, and
[`'tabstop'`](../reference/options.md#tabstop) (default `4`) sets how wide it
looks. With [`'expandtab'`](../reference/options.md#expandtab) set, `<Tab>`
inserts spaces up to the next multiple of
[`'softtabstop'`](../reference/options.md#softtabstop). `'softtabstop'` defaults
to `-1`, which means use [`'shiftwidth'`](../reference/options.md#shiftwidth),
and `'shiftwidth'` defaults to `0`, which means use `'tabstop'`. So one setting
is often enough:

```lua
btv.bo.expandtab = true
btv.bo.shiftwidth = 2   -- <Tab> inserts two spaces, >> shifts by two
```

With `'softtabstop'` set, `<BS>` after spaces deletes back to the previous soft
tab stop, so `<Tab><Tab><BS>` leaves one stop's worth of spaces. Without
`'expandtab'`, a run of soft tabs that reaches a real tab stop becomes a tab
character.

`<S-Tab>` inserts a tab like `<Tab>`, except in a snippet (where it jumps back)
or with the completion popup open (where it moves up).

[Indentation](indentation.md) covers these options and how bemtvi detects them
from a file.

## Indent on a new line

When `<CR>`, `o` or `O` opens a line, bemtvi picks its indent from the first
rule that gives an answer:

1. Tree-sitter indent, for a language whose grammar has indent queries.
2. An indent expression set with `btv.indent.expr`.
3. [`'smartindent'`](../reference/options.md#smartindent): the previous line's
   indent, one `'shiftwidth'` deeper after a line ending in `{`, `(` or `[`.
4. [`'autoindent'`](../reference/options.md#autoindent): the previous non-blank
   line's indent. bemtvi also copies it when the language has tree-sitter indent
   that gave no answer.

With none of these, the new line starts at column 0. `'autoindent'` and
`'smartindent'` are off by default.

With `'smartindent'`, typing a closing `}` or `)` on a line that holds only
indent moves it back one level:

```
foo {        A<CR>x<CR>}<Esc>     foo {
                                    x
                                  }
```

An indent you never type after is removed when you leave the line. `o<Esc>`
leaves a truly empty line, and two `<CR>`s in a row leave the first new line
empty, not a run of spaces. Set
[`'indentemptylines'`](../reference/options.md#indentemptylines) to keep it.

[Indentation](indentation.md) explains each rule and `btv.indent.expr`.

## Auto-pairs

With [`'autopairs'`](../reference/options.md#autopairs) set, typing `(`, `[`,
`{`, `'` or `"` also types the closer, typing the closer steps over it, `<BS>`
between an empty pair deletes both, and `<CR>` between a pair puts the closer on
its own line with an indented blank line between. It is off by default.
[Changing text](changing.md#auto-pairs) has the details.

## Completion and snippets

The completion popup is off until a config calls `btv.complete.setup{}`. Then
it opens as you type, and these keys work while it is open:

| Key | What it does |
| --- | --- |
| `<C-n>`, `<Tab>`, `<Down>` | Select the next item. |
| `<C-p>`, `<S-Tab>`, `<Up>` | Select the previous item. |
| `<C-y>`, `<CR>` | Accept the selected item. `<CR>` with nothing selected breaks the line. |
| `<C-e>` | Close the popup. |
| `<C-Space>`, `<C-x><C-o>` | Open the popup on demand. |

While a snippet is expanded, `<Tab>` and `<S-Tab>` jump between its fields.
[Completion and snippets](completion.md) covers sources, keys and snippets.

## Replace mode

`R` in Normal mode starts Replace mode. Each character you type overwrites the
one under the cursor, and past the end of the line typing appends.

- `<BS>` moves back and restores the character you overwrote.
- `<CR>` breaks the line without overwriting anything.
- `{count}R` repeats the typed text when you press `<Esc>`: `2RX<Esc>` on
  `abcdef` gives `XXcdef`.
- `<Esc>` returns to Normal mode, and `u` restores the original text.

To replace a single character without entering a mode, use `r{char}`; see
[Changing text](changing.md#replacing-characters).

## The input method

In the GUI, the platform's input method (a Japanese, Chinese or Korean IME)
composes text in every mode. Set [`'imdisable'`](../reference/options.md#imdisable)
to turn it off; the terminal UI cannot control it, because the terminal owns the
input method. To have it only in Insert mode, set the option from a keymap or a
`ModeChanged` autocommand.

## Undo steps

bemtvi does not make one undo step of everything typed between entering Insert
mode and `<Esc>`. It splits typing into word-sized steps: a step ends when you
type a separator after a word, start a new line, switch between typing and
deleting, pause for a second, or move the cursor. `ifoo bar baz<Esc>u` leaves
`foo bar`. `<C-g>u` ends a step where you press it. [Undo steps](undo.md) has
the full rules.

`.` in Normal mode repeats the whole insert, with all the text typed in it,
regardless of how many undo steps it made.
