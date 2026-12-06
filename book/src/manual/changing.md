# Changing text

This chapter covers the Normal-mode commands that delete, change, copy, shift,
reindent, comment and recase text: the operators and the motions and text
objects they combine with, the one-key shortcuts, replacing and joining, putting
text back, and repeating a change with `.`. It ends with the ex commands that
edit whole lines and with auto-pairs. Typing text is in [Insert mode](insert.md);
changing a selection is in [Visual and Select mode](visual.md).

## Operators

An operator says what to do; the motion or text object after it says where.
`d` deletes, `w` moves a word, so `dw` deletes to the start of the next word.
`diw` deletes the word under the cursor, whatever part of it the cursor is on.

| Operator | What it does |
| --- | --- |
| `d` | Delete. The text goes to a register. |
| `c` | Delete, then start Insert mode where the text was. |
| `y` | Yank (copy) into a register. |
| `>` | Shift lines right by `'shiftwidth'`. |
| `<` | Shift lines left by `'shiftwidth'`. |
| `=` | Reindent lines. |
| `gc` | Toggle line comments. |
| `gu` | Make lowercase. |
| `gU` | Make uppercase. |
| `g~` | Toggle case. |

Any motion from [Moving around](moving.md) works after an operator: `d$`, `cG`,
`yfx`, `>}`, `d/foo<CR>`, `dn`, `` d`a ``. So does any text object from
[Text objects](text-objects.md): `ci"`, `dap`, `yi(`, `gUiw`, `=ip`, `gcip`.

### Doubling an operator

Pressing an operator twice applies it to the whole line: `dd`, `cc`, `yy`, `>>`,
`<<`, `==`. The comment and case operators double on their last key: `gcc`,
`guu`, `gUU`, `g~~`. Repeating both keys works too: `gugu`, `gUgU`, `g~g~`.

### Counts

A count before the operator, before the motion, or both multiplies:

```
3dw     delete three words
d3w     the same
2d2w    delete four words
3dd     delete three lines
5>>     shift five lines right
2gcc    toggle comments on two lines
```

### Linewise and charwise

The motion decides the shape. `j`, `k`, `G`, `gg` and `'a` are linewise, so
`dj` deletes two whole lines and `yj` yanks two lines. `w`, `e`, `f`, `$` and
`` `a `` are charwise. `>`, `<`, `=` and `gc` always act on whole lines, whatever
the motion. The case operators follow the motion: `gUw` changes one word, `gUj`
two lines.

You cannot force a motion's shape with `v`, `V` or `<C-v>` after the operator
(`dvj`): bemtvi reports that forcing a motion's type is not implemented.

`<Esc>` after an operator cancels it.

### Shifting

`>` and `<` move lines by `'shiftwidth'` columns
([`'shiftwidth'`](../reference/options.md#shiftwidth); `0`, the default, means
use [`'tabstop'`](../reference/options.md#tabstop), which defaults to `4`). The
new indent is made of tabs unless
[`'expandtab'`](../reference/options.md#expandtab) is set. Shifting more than two
lines reports how many moved, for example `3 lines >ed 1 time`.

### Reindenting

`=` sets each line's indent from the buffer's indent rule: tree-sitter indent
when the language has it, then `btv.indent.expr`, then `'smartindent'`, then
`'autoindent'`. `gg=G` reindents the whole buffer and `=ip` a paragraph. Blank
lines are cleared to column 0 unless
[`'indentemptylines'`](../reference/options.md#indentemptylines) is set.
[Indentation](indentation.md) covers the rules.

### Commenting

`gc{motion}` comments the lines the motion covers, or uncomments them when every
non-blank line in the range is already commented. A range that mixes commented
and plain lines gets commented as a whole, so the commented lines gain a second
marker. `gcc` toggles the current line and `{count}gcc` that many lines. In
Visual mode `gc` toggles the selected lines.

The marker is aligned to the least-indented line in the range, and blank lines
are left out of the decision:

```
  a                gcj      -- a
    b              ──→        --   b
```

The comment template is
[`'commentstring'`](../reference/options.md#commentstring), with `%s` where the
text goes. When the buffer has no value of its own and there is no global value,
bemtvi uses a default for the filetype:

| Filetypes | Default |
| --- | --- |
| `rust` `c` `cpp` `java` `javascript` `typescript` `tsx` `go` `kotlin` `swift` `scala` `dart` `php` `zig` | `// %s` |
| `python` `ruby` `shell` `bash` `perl` `yaml` `toml` `make` `dockerfile` `r` `elixir` | `# %s` |
| `lua` `sql` `haskell` | `-- %s` |
| `lisp` `clojure` `scheme` | `; %s` |
| `html` `xml` `markdown` | `<!-- %s -->` |
| `css` `scss` | `/* %s */` |
| `vim` | `" %s` |

For any other filetype, or a buffer with none, `gc` reports
`Option 'commentstring' is empty or invalid`. Set it for that filetype:

```lua
btv.autocmd.create("FileType", {
  pattern = "nix",
  callback = function() btv.bo.commentstring = "# %s" end,
})
```

### Changing case

| Keys | What it does |
| --- | --- |
| `~` | Toggle the case of the character under the cursor and move right. `{count}~` does that many. |
| `g~{motion}` | Toggle case over the motion. |
| `gu{motion}` | Lowercase over the motion. |
| `gU{motion}` | Uppercase over the motion. |
| `g~~` `guu` `gUU` | The same, on the current line. |

`~` is never an operator: there is no `'tildeop'`. There is no `g?` (rot13).

### Missing operators

- There is no `!` filter operator.
- There is no `gq` or `gw`: bemtvi has no `'textwidth'` to format to.

## Shortcuts

These one-key commands stand for a common operator and motion.

| Key | Same as | What it does |
| --- | --- | --- |
| `x` | `dl` | Delete `{count}` characters under and after the cursor. |
| `X` | `dh` | Delete `{count}` characters before the cursor. |
| `D` | `d$` | Delete to the end of the line. `{count}D` also deletes `count - 1` more lines. |
| `C` | `c$` | Change to the end of the line, with the same count. |
| `s` | `cl` | Change `{count}` characters. |
| `S` | `cc` | Change `{count}` whole lines. |
| `Y` | `y$` | Yank to the end of the line. |

`Y` follows neovim, not vim: it yanks to the end of the line, not the whole line.
Use `yy` for the line.

`cc` and `S` replace the whole line. With
[`'autoindent'`](../reference/options.md#autoindent) set they keep its indent, and
an indent you type nothing after is removed when you leave Insert mode.

Two classic combinations: `xp` swaps two characters and `ddp` swaps two lines.

## Replacing characters

`r{char}` replaces the character under the cursor with `{char}` and stays in
Normal mode. `{count}r{char}` replaces that many characters with `{char}` and
leaves the cursor on the last one. `r<CR>` breaks the line there instead: the
character (or `{count}` characters) becomes one line break, and under
[`'autoindent'`](../reference/options.md#autoindent) the new line takes the old
one's indent.

`R` starts Replace mode, where each character you type overwrites one in the
line. Past the end of the line, typing appends. `<BS>` restores the characters
you overwrote, and `<CR>` breaks the line without overwriting anything.
`{count}R` repeats the typed text when you press `<Esc>`. [Insert
mode](insert.md#replace-mode) has more.

## Joining lines

| Keys | What it does |
| --- | --- |
| `J` | Join `{count}` lines (at least two) into one. |
| `gJ` | The same, without changing any whitespace. |

`J` removes the next line's leading whitespace and puts one space between the
two, except before a `)`: `a(` and `)` join to `a()`. It never inserts two
spaces after a period. `gJ` keeps the next line's indent and adds nothing:

```
a          J  →  a b
   b       gJ →  a   b
```

To join the lines of a selection, see [Visual and Select mode](visual.md).
There is no `:join` ex command.

## Putting text

| Keys | What it does |
| --- | --- |
| `p` | Put the register's text after the cursor (below the line for linewise text). |
| `P` | Put it before the cursor (above the line). |
| `{count}p` | Put it `count` times. |

`"{reg}` before `p` or `P` picks the register; see [Registers and the
clipboard](registers.md). bemtvi has no `gp`, `gP`, `]p` or `[p`. `<C-v>` in
Normal mode puts the system clipboard before the cursor (`"+P`).

## Numbers

bemtvi has no `<C-a>` or `<C-x>` to add to or subtract from a number.

## Repeating a change

`.` repeats the last change at the cursor: an operator with its motion or text
object, a shortcut such as `x` or `J`, `r{char}`, a put, a comment toggle, or a
whole Insert-mode session with the text typed in it.

```
dw..        delete three words, one at a time
cwnew<Esc>  then on another word  .   changes it to "new" too
Ax<Esc>j.   append "x" to two lines
```

A count before `.` replaces the original count: after `dw`, `3.` deletes three
words. [Undo and repeat](undo-repeat.md) covers `.` with macros and undo.

## Ex commands that edit lines

These ex commands work on line ranges. [Ex commands](../reference/ex-commands.md)
has their full forms; [Searching and patterns](patterns.md) covers `:s` and
`:g`.

| Command | What it does |
| --- | --- |
| [`:[range]d`](../reference/ex-commands.md#delete) | Delete the lines. `:2,3d` deletes lines 2 and 3. |
| [`:[range]m {address}`](../reference/ex-commands.md#move) | Move the lines below `{address}`. `:1m$` moves line 1 to the end, `:3m0` to the top. |
| [`:[range]t {address}`](../reference/ex-commands.md#copy), `:co` | Copy the lines below `{address}`. `:1t.` copies line 1 below the cursor. |
| [`:[line]put [x]`](../reference/ex-commands.md#put) | Put register `x` (default the unnamed register) as whole lines below the line. `:put!` puts above; `:0put` at the top. |
| [`:[range]normal {keys}`](../reference/ex-commands.md#normal) | Run Normal-mode keys on each line. `:%normal Ax` appends `x` to every line. |
| [`:[range]s/{pattern}/{text}/`](../reference/ex-commands.md#substitute) | Substitute. Patterns are PCRE by default. |
| [`:&`](../reference/ex-commands.md#amp), `&` | Repeat the last `:s` on the current line. `g&` repeats it on every line. |
| [`:g/{pattern}/{cmd}`](../reference/ex-commands.md#global) | Run `{cmd}` on every line that matches. `:g/TODO/d` deletes them. |
| [`:v/{pattern}/{cmd}`](../reference/ex-commands.md#vglobal) | Run `{cmd}` on every line that does not match. |

bemtvi has no `:yank`, `:join`, `:>`, `:<` or `:sort`.

## Auto-pairs

With [`'autopairs'`](../reference/options.md#autopairs) set (it is off by
default), typing an opening bracket or quote in Insert mode also types its
closer, with the cursor between the two. It pairs `(`, `[`, `{`, `'` and `"`;
`<` is not paired.

```lua
btv.bo.autopairs = true   -- this buffer
btv.o.autopairs = true    -- this buffer and every new one
```

What it does as you type (`|` marks the cursor):

| You type | Before | After |
| --- | --- | --- |
| `(` | `\|` | `(\|)` |
| `)` with a `)` after the cursor | `(x\|)` | `(x)\|` |
| `<BS>` between an empty pair | `(\|)` | `\|` |
| `<CR>` between a pair | `{\|}` | `{`, an indented blank line with the cursor, then `}` |
| `(` before a word | `\|abc` | `(\|abc` |
| `(` after a word | `abc\|` | `abc(\|)` |
| `'` after a word | `don\|` | `don'\|` |

Typing a closer when the same closer is right after the cursor steps over it
instead of inserting a second one. This applies to any `)`, `]`, `}` or quote
there, including one already in the file. An opening bracket or quote right
before a word, and a quote right after one (an apostrophe), are typed alone.
