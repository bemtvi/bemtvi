# Visual and Select mode

Visual mode selects text first and then acts on it. Select mode is a selection
that typing replaces, the way a GUI text field works. This chapter covers both:
starting and shaping a selection, the commands that act on one, and how the mouse
selects.

## Starting a selection

| Key | What it does |
| --- | --- |
| `v` | start a charwise selection at the cursor |
| `V` | start a linewise selection |
| `gv` | select the last Visual selection again, with its shape |
| `v` in `V-LINE` | switch the selection to charwise |
| `V` in `VISUAL` | switch the selection to linewise |
| `<Esc>` | end the selection, leaving the cursor where it is |
| `v` in `VISUAL`, `V` in `V-LINE` | end the selection, like `<Esc>` |

Once a selection is open, every motion extends it: `vjj` selects three lines'
worth of characters, `v3l` four characters, `V}` to the end of the paragraph.
`o` (or `O`) moves the cursor to the other end of the selection, so you can
extend the side you started from.

There is no blockwise Visual mode: `<C-v>` in Visual mode reports
`blockwise visual (<C-v>) is not implemented`. To edit a column, use
[multi-cursor](multicursor.md) instead.

## Text objects

In Visual mode, `i` and `a` followed by an object key select a
[text object](text-objects.md): `viw` selects the word under the cursor, `vi(`
the inside of the parentheses, `vap` a paragraph.

## Acting on the selection

An operator applies to the selection at once and returns to Normal mode. There is
no motion to type.

| Key | What it does |
| --- | --- |
| `d`, `x` | delete the selection |
| `y` | yank it |
| `c`, `s` | delete it and start Insert |
| `D`, `X` | delete the selected lines, whole |
| `Y` | yank the selected lines, whole |
| `C`, `R` | change the selected lines, whole |
| `r{char}` | replace every selected character with `{char}` |
| `p` | replace the selection with the register's text |
| `P` | the same, without overwriting the register |
| `>`, `<` | shift the selected lines right or left one `'shiftwidth'` |
| `=` | reindent the selected lines |
| `J` | join the selected lines, with spaces |
| `gJ` | join them without inserting spaces |
| `u` | make the selection lowercase |
| `U` | make it uppercase |
| `~` | toggle its case |
| `gu`, `gU`, `g~` | the same three, by their Normal-mode names |
| `gc` | comment or uncomment the selected lines (needs `'commentstring'`) |
| `:` | open the command line with the `'<,'>` range filled in |

Two of these differ from what `u` and `<C-r>` do in Normal mode: in Visual mode
`u` changes case instead of undoing, and `<C-r>` does nothing. Leave the
selection with `<Esc>` first to undo or redo. `g-` and `g+` do nothing in Visual
mode either.

A register prefix works as in Normal mode: `"ay` yanks the selection into `"a`,
`"_d` deletes it without touching any register. See
[Registers and the clipboard](registers.md).

`.` repeats the last Visual operation on the same amount of text from the cursor:
`vld` deletes two characters, and each `.` after it deletes two more.

### Pasting over a selection

`p` replaces the selection with the contents of the register (the unnamed register
unless you name one) and puts the text it replaced in the unnamed register. So a
second `p` elsewhere pastes what you just replaced. `P` replaces the selection the
same way but leaves the register alone, so you can paste the same text over
several selections:

```
yiw  w  viwp    →  "one two"  becomes  "one one";  the register now holds "two"
yiw  w  viwP    →  "one two"  becomes  "one one";  the register still holds "one"
```

## Ranges and the `'<` `'>` marks

Leaving a selection sets two marks: `'<` at its first line and `'>` at its last
(`` `< `` and `` `> `` for the exact characters). `gv` reads them back. Any ex
command takes them as a range, which is what `:` from Visual mode fills in:

```
Vj:s/$/!/<CR>     →  appends ! to the two selected lines
:'<,'>d<CR>       →  later, deletes the lines of the last selection
```

See [Marks and jumps](marks.md) for the marks themselves.

## Select mode

In Select mode a selection is highlighted like a Visual one, but typing replaces
it: a printable character, `<CR>`, `<BS>` or `<Del>` deletes the selected text and
starts Insert with that key. This is what a snippet placeholder uses, and what
you would expect from a selected word in a GUI editor.

| Key | What it does |
| --- | --- |
| `gh` | start a charwise Select at the cursor |
| `gH` | start a linewise Select on the current line |
| `<C-g>` in Visual | switch the selection to Select mode, keeping it |
| `<C-g>` in Select | switch back to Visual mode |
| printable, `<CR>` | replace the selection, then type the key |
| `<BS>`, `<Del>` | delete the selection and start Insert |
| `<Esc>` | keep the text and return to Normal mode |

Any other key (an arrow, a motion, a Ctrl key) ends Select and runs as a
Normal-mode key from the cursor's end of the selection. Motions do not extend a Select
selection; select with Visual mode and press `<C-g>` to switch. The replaced text
goes to the unnamed register, as with `c`.

A plugin or config enters Select mode over a range with
[`btv.win.select_range()`](../api/btv.win.md), whose `on_escape` option decides
whether `<Esc>` returns to Normal mode or stays in Insert after the text.

[Modeless editing](modeless.md) uses its own selection, extended with Shift and
the arrow keys. Outside modeless, Shift with an arrow does not start a selection.

## Selecting with the mouse

With the mouse enabled in Visual mode (the default
[`'mouse'`](../reference/options.md#mouse) value `nvi` enables it in Normal,
Visual and Insert), dragging with the left button selects charwise. A
double-click selects the word under the pointer and a triple-click the line,
both in Visual mode. Clicks in the same cell within
[`'mousetime'`](../reference/options.md#mousetime) milliseconds count as a double
or triple click. A click elsewhere ends the selection.
