# Moving around

This chapter covers the motions: the Normal-mode keys that move the cursor within
a line, between lines, by words, sentences and paragraphs, to a matching bracket,
to a line number and to the next diagnostic. Every motion also works after an
operator (`d`, `c`, `y`, …, see [Changing text](changing.md)) and in Visual mode,
where it extends the selection. Searching with `/`, `?`, `n` and `*` is in
[Searching and patterns](patterns.md). Scrolling the view without moving through
the text (`<C-e>`, `<C-d>`, `zz`, …) is in [Windows, tabs and docks](windows.md).
Text objects (`iw`, `a(`, `if`, …) have their own chapter,
[Text objects](text-objects.md), and marks and the jumplist are in
[Marks and jumps](marks.md).

## Counts

Most motions take a count typed before them: `3j` moves down three lines, `2w`
two words, `3fx` to the third `x`. With an operator the count can go before the
operator, after it, or both, and the two multiply: `3dw`, `d3w` and, for six
words, `2d3w`. The tables below say where a count changes the meaning (`5G` goes
to line 5, not five lines down).

## Left and right

| Key | Moves to |
| --- | --- |
| `h`, `<Left>`, `<BS>` | `{count}` characters left |
| `l`, `<Right>`, `<Space>` | `{count}` characters right |
| `0`, `<Home>` | the first character of the line |
| `^` | the first non-blank character of the line |
| `$`, `<End>` | the last character of the line; `{count}$` goes `{count} - 1` lines down first |
| `{count}\|` | screen column `{count}` of the line (a tab counts as its width) |
| `f{char}` | the `{count}`th `{char}` to the right |
| `F{char}` | the `{count}`th `{char}` to the left |
| `t{char}` | just before the `{count}`th `{char}` to the right |
| `T{char}` | just after the `{count}`th `{char}` to the left |
| `;` | repeats the last `f`, `F`, `t` or `T` |
| `,` | repeats it in the opposite direction |

Apart from `{count}$`, these stay on the cursor's line. `h` and `<BS>` stop at
the first column and `l` and `<Space>` at the last: none of them wraps to the
line above or below, and there is no `'whichwrap'` option to make them. A count
larger than the line moves as far as it can.

`;` after `t` does not get stuck on the character it stopped before: `tb;` moves
on to just before the next `b`.

Motions move by whole characters as you see them, so a letter with a combining
accent, or an emoji built from several code points, is one step.

`<C-Home>` and `<C-End>` act as `<Home>` and `<End>`, and `<S-Right>`,
`<C-Right>`, `<S-Left>` and `<C-Left>` act as `<Right>` and `<Left>`. In vim
they go to the first or last line and move by words.

## Up and down

| Key | Moves to |
| --- | --- |
| `j`, `<Down>` | `{count}` lines down, same column |
| `k`, `<Up>` | `{count}` lines up, same column |
| `+`, `<CR>` | `{count}` lines down, on the first non-blank |
| `-` | `{count}` lines up, on the first non-blank |
| `_` | `{count} - 1` lines down, on the first non-blank (so `d_` is `dd`) |
| `G` | line `{count}`, default the last line, on the first non-blank |
| `gg` | line `{count}`, default the first line, on the first non-blank |
| `{count}%` | `{count}` percent of the way through the file (`50%` is the middle) |
| `{count}go` | byte `{count}` of the buffer, counting from 1 |
| `H` | the `{count}`th line from the top of the window |
| `M` | the middle line of the window |
| `L` | the `{count}`th line from the bottom of the window |

`j` and `k` remember the column you started in. Moving through a shorter line
puts the cursor at that line's end, and the next longer line puts it back in the
original column. After `$`, `j` and `k` keep the cursor at the end of each line
until a sideways motion clears it.

A closed fold counts as one line: `j` steps over it in one move and never lands
inside it. See [Folding](folding.md).

`j` on the last line and `k` on the first line fail rather than doing nothing,
which stops a macro or a count that runs past the end of the buffer.

`<PageDown>` and `<PageUp>` scroll a page, like `<C-f>` and `<C-b>` (see
[Windows, tabs and docks](windows.md)). `<C-n>`, `<C-p>` and `<C-j>` are not
motions in bemtvi; in vim they move down and up a line.

### Going to a line

Three ways go to line 42: `42G`, `42gg`, and the ex command `:42<CR>`. The ex
form takes any line address: `:$` is the last line, `:+3` three lines down,
`:-3` three lines up. All of them land on the first non-blank of the line and
count as a jump (see [the jumplist](marks.md#the-jumplist)).

## Lines that wrap

With [`'wrap'`](../reference/options.md#wrap) on, a line longer than the window
continues on the rows below it. `'wrap'` is off by default; turn it on per window
with `:set wrap`. `j` and `k` move by buffer lines, so on a wrapped line they jump
over all its rows. These keys move by the rows you see instead:

| Key | Moves to |
| --- | --- |
| `gj` | `{count}` screen rows down |
| `gk` | `{count}` screen rows up |
| `g0` | the first character of the cursor's screen row |
| `g^` | the first non-blank character of the screen row |
| `g$` | the last character of the screen row |

`gj` and `gk` keep the cursor's column across short rows, step over a closed
fold as one row, and stop at the first and last line of the buffer as `j` and
`k` do. With `'wrap'` off they behave like `j`, `k`, `0`, `^` and `$`.

To make plain `j` and `k` move by screen row, set
[`'displaymotion'`](../reference/options.md#displaymotion) (`:set dmo`). Then
`j`, `k`, `<Down>` and `<Up>` step rows like `gj` and `gk`, while a count and an
operator still count buffer lines: `2j` moves two lines and `dj` deletes two
lines, which a `j`→`gj` mapping would break. The option also makes scrolling
move by screen row (see [Scrolling](windows.md#scrolling)) and makes `H`, `M` and
`L` count the rows on screen.

Scrolling sideways when `'wrap'` is off is covered in
[Windows, tabs and docks](windows.md).

## Words

| Key | Moves to |
| --- | --- |
| `w` | the start of the `{count}`th next word |
| `b` | the start of the `{count}`th previous word |
| `e` | the end of the `{count}`th next word |
| `W` | the start of the `{count}`th next WORD |
| `B` | the start of the `{count}`th previous WORD |
| `E` | the end of the `{count}`th next WORD |

A **word** is a run of letters, digits and underscores, or a run of other
non-blank characters. Letters and digits include every script: `héllo`, `wörld_x`
and `ñ` are words. So `foo bar.baz(qux)` has the words `foo`, `bar`, `.`, `baz`,
`(`, `qux` and `)`. A **WORD** is any run of non-blank characters, so the same
text has two WORDs, `foo` and `bar.baz(qux)`. The set of word characters is fixed:
bemtvi has no `'iskeyword'` option.

`w`, `b` and `e` cross line ends. `w` from the last word of a line goes to the
first non-blank of the next line, skipping the indentation. An empty line counts
as a word: `w`, `W`, `b` and `B` stop on it, while `e` and `E` pass over it.

Two operator cases follow vim:

- `cw` on a word changes to the end of the word, like `ce`, and leaves the space
  after it alone. On blanks it changes the blanks, like `dw`.
- `dw` on the last word of a line deletes to the end of the line and does not
  join the next line.

There is no `ge` or `gE` (backward to the end of a word).

## Sentences and paragraphs

| Key | Moves to |
| --- | --- |
| `)` | the start of the `{count}`th next sentence |
| `(` | the start of the `{count}`th previous sentence |
| `}` | the `{count}`th next paragraph boundary |
| `{` | the `{count}`th previous paragraph boundary |

A sentence ends at a `.`, `!` or `?`, optionally followed by closing `)`, `]`,
`"` or `'`, and then by a space or the end of the line. An empty line also ends
a sentence. A paragraph boundary is an empty line; `}` from the last paragraph
goes to the end of the buffer. A count that runs past the end of the buffer
fails and the cursor stays put.

The sentence and paragraph objects (`is`, `as`, `ip`, `ap`) are in
[Text objects](text-objects.md#sentences-and-paragraphs).

There are no section motions: `[[`, `]]`, `[]`, `][`, `[(`, `])`, `[{` and `]}`
do nothing.

## Matching brackets: `%`

`%` without a count finds the first `(`, `)`, `[`, `]`, `{` or `}` at or after the
cursor on the current line and jumps to its partner, across lines if needed. On
`(` it goes forward to the matching `)`; on `)` it goes back to the `(`. If the
line has no bracket from the cursor on, or the bracket has no partner, `%` fails.

`%` counts every bracket of the same kind, including ones inside strings and
comments. Angle brackets are not matched, and there is no `'matchpairs'` option
to add them.

With a count, `%` goes to that percentage of the file instead (see
[Up and down](#up-and-down)).

## Searching

`/pattern<CR>` and `?pattern<CR>` move to the next or previous match, `n` and
`N` repeat the search, and `*` and `#` search for the word under the cursor. They
are motions, so `d/foo<CR>` deletes up to the next `foo`. The patterns are PCRE
by default, not vim regex. See [Searching and patterns](patterns.md).

## Diagnostics

When a language server or a plugin reports diagnostics (errors, warnings, hints)
for the buffer, four default keys walk them:

| Key | Moves to |
| --- | --- |
| `]d` | the next diagnostic |
| `[d` | the previous diagnostic |
| `]e` | the next error |
| `[e` | the previous error |

They wrap around at either end of the buffer. `<C-w>d` shows the diagnostics on
the cursor's line in a float. The four bracket keys are ordinary default mappings
calling [`btv.diagnostic.goto_next()`](../api/btv.diagnostic.md) and
`goto_prev()`, so your own mapping on one of them wins, and an empty function
turns one off:

```lua
btv.keymap.set("n", "]e", function() end)
```

Neovim has `]d`, `[d` and `<C-w>d` as defaults but not `]e` and `[e`. See
[Language features](language.md) for where diagnostics come from.

## Language server jumps

When a language server is attached to the buffer, `gd` goes to the definition of
the symbol under the cursor, `gD` to its declaration, and `gr` lists its
references. These maps exist only in buffers a server serves; elsewhere `gd`
and `gD` do nothing. Vim's search-based `gd` (go to the local declaration by
text search) does not exist. See [Language features](language.md).

There are no tree-sitter motions (jumping to the next function or class). The
tree-sitter objects `if`, `af` and the rest select by syntax instead; see
[Text objects](text-objects.md#tree-sitter-objects).

## The mouse

A left click in a window puts the cursor on the character you clicked, when
[`'mouse'`](../reference/options.md#mouse) includes the current mode. The default
is `nvi`: Normal, Visual and Insert. The scroll wheel scrolls the view without
moving through the text; see [Windows, tabs and docks](windows.md).

## How motions act under an operator

A motion has two properties that decide what an operator does with it.

**Exclusive or inclusive.** An exclusive motion leaves out the character it lands
on; an inclusive motion takes it. `dw` on `one two` deletes `one ` and keeps the
`t`, while `de` deletes `one` including the `e`.

**Charwise or linewise.** A linewise motion makes the operator act on whole
lines, whatever the columns. `dj` deletes the current and the next line; `dG`
deletes from the current line to the end.

| Kind | Motions |
| --- | --- |
| Charwise, exclusive | `h` `l` `0` `^` `\|` `w` `b` `W` `B` `F` `T` `(` `)` `{` `}` `` `{mark} `` `/` `?` `n` `N` |
| Charwise, inclusive | `e` `E` `$` `f` `t` `%` |
| Linewise | `j` `k` `gj` `gk` `+` `-` `_` `<CR>` `G` `gg` `{count}%` `H` `M` `L` `'{mark}` |

`;` and `,` take the kind of the search they repeat: `;` after `f` is
inclusive, `,` after `f` searches backward like `F` and is exclusive. `}` from
the last paragraph is inclusive, so `d}` there deletes to the end of the buffer,
last character included.

`d` and `c` over `%`, `(`, `)`, `{`, `}` or a `` `{mark} `` jump always fill the
numbered register `"1`, even within one line, as in vim. See
[Registers and the clipboard](registers.md).

Vim lets you force a motion's kind by typing `v`, `V` or `<C-v>` after the
operator (`dvj`). bemtvi does not support this and reports an error.

## Missing from vim

These vim motions do not exist in bemtvi:

- `g_` (last non-blank of the line), `gm` and `gM` (middle of the screen line or
  of the text).
- `ge` and `gE` (backward to the end of a word).
- The section and unmatched-bracket motions: `[[`, `]]`, `[]`, `][`, `[(`, `[{`,
  `])`, `]}`, `[m`, `]m` and the rest of the `[` and `]` family. Only the
  diagnostic keys `]d`, `[d`, `]e` and `[e` use the brackets.
- `<C-n>`, `<C-p>` and `<C-j>` as up and down.
- The options `'whichwrap'`, `'iskeyword'`, `'matchpairs'` and `'startofline'`.
- Forcing a motion with `v`, `V` or `<C-v>` after an operator.
