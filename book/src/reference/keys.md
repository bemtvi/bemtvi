# Default keys

This page lists every key bemtvi binds out of the box, by mode, one line each. It is
bemtvi's counterpart of vim's `index.txt`: look a key up here, then follow the link
in the last column to the chapter that explains it.

Most keys are built into the editor's key grammar. Some are **Lua-defined**: the
prelude installs them with [`btv.keymap.set`](../api/btv.keymap.md) and
`default = true`. Those are marked *(Lua)*. A map of your own on the same key wins
over them, and mapping the key to an empty function turns it off:

```lua
btv.keymap.set("n", "<C-v>", function() end)   -- drop the clipboard-paste default
```

`btv.keymap.get(mode)` returns the Lua-defined maps of a mode, and `<Leader>fk` opens
them in the picker. `{count}` marks a key that takes a count. `<Leader>` is `\`
unless your config sets `vim.g.mapleader`.

## Normal mode

### Moving

| Key | What it does | Documented in |
| --- | --- | --- |
| `{count}h` `{count}<Left>` `{count}<BS>` | Left | [Moving](../manual/moving.md) |
| `{count}l` `{count}<Right>` `{count}<Space>` | Right | [Moving](../manual/moving.md) |
| `{count}j` `{count}<Down>` | Down a line (a screen row under `'displaymotion'`, without a count) | [Moving](../manual/moving.md) |
| `{count}k` `{count}<Up>` | Up a line (a screen row under `'displaymotion'`, without a count) | [Moving](../manual/moving.md) |
| `0` `<Home>` | First column | [Moving](../manual/moving.md) |
| `^` | First non-blank character | [Moving](../manual/moving.md) |
| `{count}$` `<End>` | End of line (`{count}` lines down) | [Moving](../manual/moving.md) |
| `{count}<CR>` `{count}+` | First non-blank of the next line | [Moving](../manual/moving.md) |
| `{count}-` | First non-blank of the previous line | [Moving](../manual/moving.md) |
| `{count}_` | First non-blank, `{count} - 1` lines down | [Moving](../manual/moving.md) |
| `{count}\|` | Column `{count}` | [Moving](../manual/moving.md) |
| `{count}G` | Last line, or line `{count}` | [Moving](../manual/moving.md) |
| `{count}%` | Without a count: the matching bracket. With one: `{count}` percent into the file | [Moving](../manual/moving.md) |
| `H` `M` `L` | Top, middle, bottom line of the window (screen row under `'displaymotion'`) | [Moving](../manual/moving.md) |
| `{count}w` `{count}W` | Next word / WORD | [Moving](../manual/moving.md) |
| `{count}b` `{count}B` | Back a word / WORD | [Moving](../manual/moving.md) |
| `{count}e` `{count}E` | End of word / WORD | [Moving](../manual/moving.md) |
| `{count}f{char}` `{count}F{char}` | To the next / previous `{char}` on the line | [Moving](../manual/moving.md) |
| `{count}t{char}` `{count}T{char}` | Till (just before) the next / previous `{char}` | [Moving](../manual/moving.md) |
| `{count};` `{count},` | Repeat the last `f`/`t`/`F`/`T`, same / opposite direction | [Moving](../manual/moving.md) |
| `{count})` `{count}(` | Next / previous sentence | [Moving](../manual/moving.md) |
| `{count}}` `{count}{` | Next / previous paragraph | [Moving](../manual/moving.md) |

### Scrolling

| Key | What it does | Documented in |
| --- | --- | --- |
| `{count}<C-d>` | Scroll half a page down, or `{count}` lines (remembered for the window) | [Windows, tabs and docks](../manual/windows.md) |
| `{count}<C-u>` | Scroll half a page up, or `{count}` lines | [Windows, tabs and docks](../manual/windows.md) |
| `{count}<C-f>` `{count}<C-b>` `<PageDown>` `<PageUp>` | Scroll `{count}` pages down / up | [Windows, tabs and docks](../manual/windows.md) |
| `{count}<C-e>` `{count}<C-y>` | Scroll the text up / down by lines (screen rows under `'displaymotion'`) | [Windows, tabs and docks](../manual/windows.md) |

### Searching

| Key | What it does | Documented in |
| --- | --- | --- |
| `/` `?` | Search forward / backward (opens the command line) | [Searching and patterns](../manual/patterns.md) |
| `{count}n` `{count}N` | Repeat the last search, same / opposite direction | [Searching and patterns](../manual/patterns.md) |
| `{count}*` `{count}#` | Search forward / backward for the whole word under the cursor | [Searching and patterns](../manual/patterns.md) |
| `&` | Repeat the last `:s` on the current line | [Searching and patterns](../manual/patterns.md) |

### Marks and jumps

| Key | What it does | Documented in |
| --- | --- | --- |
| `m{a-zA-Z}` | Set a mark | [Marks and jumps](../manual/marks.md) |
| `` `{mark} `` | Jump to the mark's position | [Marks and jumps](../manual/marks.md) |
| `'{mark}` | Jump to the first non-blank of the mark's line | [Marks and jumps](../manual/marks.md) |
| `{count}<C-o>` | Back in the jump list | [Marks and jumps](../manual/marks.md) |
| `{count}<C-i>` `{count}<Tab>` | Forward in the jump list | [Marks and jumps](../manual/marks.md) |

### Changing text

| Key | What it does | Documented in |
| --- | --- | --- |
| `{count}x` | Delete characters under and after the cursor | [Changing text](../manual/changing.md) |
| `{count}X` | Delete characters before the cursor | [Changing text](../manual/changing.md) |
| `D` | Delete to the end of the line | [Changing text](../manual/changing.md) |
| `C` | Change to the end of the line | [Changing text](../manual/changing.md) |
| `s` | Delete the character and start Insert | [Changing text](../manual/changing.md) |
| `{count}S` | Change `{count}` whole lines (same as `cc`) | [Changing text](../manual/changing.md) |
| `r{char}` | Replace the character under the cursor | [Changing text](../manual/changing.md) |
| `R` | Enter Replace mode | [Insert mode](../manual/insert.md) |
| `J` | Join lines, adjusting the space between them | [Changing text](../manual/changing.md) |
| `{count}~` | Toggle the case of characters and move right | [Changing text](../manual/changing.md) |
| `Y` | Yank to the end of the line (neovim's `y$`, not vim's `yy`) | [Registers](../manual/registers.md) |
| `p` `P` | Put after / before the cursor | [Registers](../manual/registers.md) |
| `"{reg}` | Use register `{reg}` for the next yank, delete or put | [Registers](../manual/registers.md) |
| `"=` | Open the expression prompt; the following put inserts its result | [Registers](../manual/registers.md) |
| `<C-v>` `<C-S-v>` | *(Lua)* Put the system clipboard at the cursor (`"+P`) | [Registers](../manual/registers.md) |

### Entering other modes

| Key | What it does | Documented in |
| --- | --- | --- |
| `i` `a` | Insert before / after the cursor | [Insert mode](../manual/insert.md) |
| `I` `A` | Insert at the first non-blank / end of the line | [Insert mode](../manual/insert.md) |
| `o` `O` | Open a line below / above and insert | [Insert mode](../manual/insert.md) |
| `v` `V` | Charwise / linewise Visual mode | [Visual and Select mode](../manual/visual.md) |
| `:` | Command-line mode | [Modes](../manual/modes.md) |
| `<A-c>` | Multi-cursor placement mode, dropping a cursor | [Multi-cursor](../manual/multicursor.md) |

### Undo, repeat and macros

| Key | What it does | Documented in |
| --- | --- | --- |
| `{count}u` | Undo | [Undo and repeat](../manual/undo-repeat.md) |
| `{count}<C-r>` | Redo | [Undo and repeat](../manual/undo-repeat.md) |
| `.` | Repeat the last change | [Undo and repeat](../manual/undo-repeat.md) |
| `<F2>{reg}` | Start recording a macro into `{reg}` (`A`–`Z` appends) | [Macros](../manual/macros.md) |
| `<F2>` | Stop recording | [Macros](../manual/macros.md) |
| `{count}<F3>{reg}` | Play register `{reg}` `{count}` times | [Macros](../manual/macros.md) |
| `<F3><F3>` | Play the last played register again | [Macros](../manual/macros.md) |
| `<F3>:` | Run the last ex command again | [Macros](../manual/macros.md) |

### Buffers, tabs and the rest

| Key | What it does | Documented in |
| --- | --- | --- |
| `{count}<C-^>` `<C-6>` | Edit the alternate buffer, or buffer `{count}` | [Files and buffers](../manual/files.md) |
| `<Esc>` | Cancel a half-typed command; with extra cursors placed, drop them | [Modes](../manual/modes.md) |
| `]d` `[d` | *(Lua)* Next / previous diagnostic | [Language features](../manual/language.md) |
| `]e` `[e` | *(Lua)* Next / previous error | [Language features](../manual/language.md) |
| `<Leader>ff` `<Leader>fF` | *(Lua)* Find files (`.gitignore` respected / every file) | [The picker](../manual/picker.md) |
| `<Leader>fg` `<Leader>fG` | *(Lua)* Live grep (`.gitignore` respected / every file) | [The picker](../manual/picker.md) |
| `<Leader>fb` `<Leader>f/` | *(Lua)* Find buffers / fuzzy find in the current buffer | [The picker](../manual/picker.md) |
| `<Leader>fk` `<Leader>fd` | *(Lua)* Find keymaps / diagnostics | [The picker](../manual/picker.md) |
| `<Leader>fm` `<Leader>fj` | *(Lua)* Find marks / jump-list entries | [The picker](../manual/picker.md) |
| `<Leader>fi` `<Leader>fr` | *(Lua)* List the pickers / resume the last picker | [The picker](../manual/picker.md) |
| `<Leader>fh` | *(Lua)* Find a help topic | [Getting help](../manual/help.md) |

When a language server attaches to a buffer, it gets these buffer-local *(Lua)*
maps, removed again when the last server detaches:

| Key | What it does | Documented in |
| --- | --- | --- |
| `gd` `gD` | Go to definition / declaration | [Language features](../manual/language.md) |
| `gr` | Find references | [Language features](../manual/language.md) |
| `K` | Hover documentation | [Language features](../manual/language.md) |

### The `g` family

| Key | What it does | Documented in |
| --- | --- | --- |
| `{count}gg` | First line, or line `{count}` | [Moving](../manual/moving.md) |
| `{count}gj` `{count}gk` | Down / up one display line (wrapped lines) | [Moving](../manual/moving.md) |
| `g0` `g^` `g$` | First column / first non-blank / last column of the display line | [Moving](../manual/moving.md) |
| `{count}go` | Byte `{count}` of the buffer | [Moving](../manual/moving.md) |
| `{count}g*` `{count}g#` | Like `*` / `#`, without the word boundaries | [Searching and patterns](../manual/patterns.md) |
| `gn` `gN` | Select the next / previous search match (an operator's range after `d`, `c`, …) | [Searching and patterns](../manual/patterns.md) |
| `g&` | Repeat the last `:s` on every line | [Searching and patterns](../manual/patterns.md) |
| `` g`{mark} `` `g'{mark}` | Jump to a mark without changing the jump list | [Marks and jumps](../manual/marks.md) |
| `{count}g;` `{count}g,` | Older / newer position in the change list | [Marks and jumps](../manual/marks.md) |
| `gJ` | Join lines without inserting or removing spaces | [Changing text](../manual/changing.md) |
| `{count}g-` `{count}g+` | Older / newer text state, in time order | [Undo and repeat](../manual/undo-repeat.md) |
| `gv` | Reselect the last Visual area | [Visual and Select mode](../manual/visual.md) |
| `gh` `gH` | Charwise / linewise Select mode | [Visual and Select mode](../manual/visual.md) |
| `gt` | Next tab; `{count}gt` goes to tab `{count}` | [Windows, tabs and docks](../manual/windows.md) |
| `{count}gT` | Previous tab | [Windows, tabs and docks](../manual/windows.md) |
| `gc` `gu` `gU` `g~` | Operators, see [Operators](#operators) | [Changing text](../manual/changing.md) |

Any other `g{char}` is refused rather than run as its unprefixed key.

### The `z` family

| Key | What it does | Documented in |
| --- | --- | --- |
| `{count}zt` `{count}z<CR>` | Line at the top of the window (`z<CR>` also to the first non-blank) | [Moving](../manual/moving.md) |
| `{count}zz` `{count}z.` | Line at the center (`z.` also to the first non-blank) | [Moving](../manual/moving.md) |
| `{count}zb` `{count}z-` | Line at the bottom (`z-` also to the first non-blank) | [Moving](../manual/moving.md) |
| `zf{motion}` | Create a fold over the motion's lines (an operator) | [Folding](../manual/folding.md) |
| `{count}zF` | Create a fold over `{count}` lines | [Folding](../manual/folding.md) |
| `{count}zo` `zv` | Open the fold under the cursor (`{count}` levels) | [Folding](../manual/folding.md) |
| `zc` | Close the fold under the cursor | [Folding](../manual/folding.md) |
| `za` | Toggle the fold under the cursor | [Folding](../manual/folding.md) |
| `zO` `zC` | Open / close the fold under the cursor recursively | [Folding](../manual/folding.md) |
| `zA` | Toggle the fold under the cursor recursively | [Folding](../manual/folding.md) |
| `zR` `zM` | Open / close every fold | [Folding](../manual/folding.md) |
| `{count}zr` `{count}zm` | Raise / lower `'foldlevel'` | [Folding](../manual/folding.md) |
| `zx` `zX` | Re-apply `'foldlevel'` (`zx` then reveals the cursor line) | [Folding](../manual/folding.md) |
| `zd` `zD` `zE` | Delete the fold under the cursor / it and its nested folds / every fold | [Folding](../manual/folding.md) |
| `zj` `zk` | Move to the start of the next fold / end of the previous one | [Folding](../manual/folding.md) |
| `{count}[z` `{count}]z` | Move to the start / end of the open fold around the cursor | [Folding](../manual/folding.md) |
| `zn` `zN` `zi` | Turn folding off / on / toggle it (`'foldenable'`) | [Folding](../manual/folding.md) |

In the `z<CR>`-style commands, `{count}` names the line to place instead of the
cursor's.

### The `[` and `]` family

The core binds `[z` and `]z` (the fold edges, listed with the `z` family above).
The rest are the Lua-defined diagnostic jumps above: `]d` `[d` `]e` `[e`. Vim's
`[[`, `]]`, `[(`, `[{` and the others do nothing.

### The `<C-w>` family

| Key | What it does | Documented in |
| --- | --- | --- |
| `<C-w>s` `<C-w>v` | Split the window horizontally / vertically | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w>w` `<C-w>W` | Focus the next / previous window; `{count}<C-w>w` focuses window `{count}` | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w>h` `<C-w>j` `<C-w>k` `<C-w>l` | Focus the window to the left / below / above / right | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w>H` `<C-w>J` `<C-w>K` `<C-w>L` | Swap buffers with the neighbor on that side and follow | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w>c` | Close the window (refuses the last one) | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w>q` | Quit the window (`:quit`) | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w>o` | Keep only this window | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w>T` | Move the window to a new tab | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w>=` | Make every window the same size | [Windows, tabs and docks](../manual/windows.md) |
| `{count}<C-w>+` `{count}<C-w>-` | Taller / shorter | [Windows, tabs and docks](../manual/windows.md) |
| `{count}<C-w>>` `{count}<C-w><` | Wider / narrower | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w>_` `<C-w>\|` | Maximize height / width | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w>d` `<C-w><C-d>` | Show the diagnostics on the cursor line in a float | [Language features](../manual/language.md) |
| `<C-w><C-w>h` `j` `k` `l` | Cross focus to the dock on that side, or back to the main area | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w><C-w>H` `J` `K` `L` | Move the buffer to the dock on that side, or back to the main area | [Windows, tabs and docks](../manual/windows.md) |
| `<C-w><C-w>{cmd}` | Cross to the other layer, then run `<C-w>{cmd}` there | [Windows, tabs and docks](../manual/windows.md) |

`<C-w><C-w>` is bemtvi's dock-layer prefix, not "next window" as in vim. It works
from every mode: Insert, Visual, Select, Command-line and Terminal as well as Normal.
`<C-w>H`/`J`/`K`/`L` swap buffers with the neighbor instead of moving the window to
the far edge as vim does. Only `<C-w><C-w>` and `<C-w><C-d>` have a control-key form;
`<C-w><C-j>` and the like do nothing.

### Operators

An operator waits for a motion or text object, then acts on the text it covers.
Typing the operator twice acts on whole lines. `{count}` can go before the
operator, before the motion, or both (`2d3w` deletes six words).

| Key | Doubled | What it does | Documented in |
| --- | --- | --- | --- |
| `d` | `{count}dd` | Delete | [Changing text](../manual/changing.md) |
| `c` | `{count}cc` | Change: delete, then Insert | [Changing text](../manual/changing.md) |
| `y` | `{count}yy` | Yank | [Registers](../manual/registers.md) |
| `=` | `{count}==` | Reindent | [Changing text](../manual/changing.md) |
| `>` `<` | `{count}>>` `{count}<<` | Shift right / left by `'shiftwidth'` | [Changing text](../manual/changing.md) |
| `gc` | `{count}gcc` | Toggle comments (`'commentstring'`) | [Changing text](../manual/changing.md) |
| `gu` `gU` `g~` | `guu` `gUU` `g~~` (or `gugu` …) | Lowercase / uppercase / toggle case | [Changing text](../manual/changing.md) |
| `zf` | | Create a fold over the lines | [Folding](../manual/folding.md) |

## Operator-pending mode

After an operator, every motion in the [Moving](#moving), [Searching](#searching) and
[Marks and jumps](#marks-and-jumps) tables above works, and so do `gg`, `gj`, `gk`,
`g0`, `g^`, `g$`, `` g` `` and `g'`. A search can be the motion too: `d/foo<CR>`
deletes up to the next `foo`, and `dn`, `dN`, `d*` and `d#` take the next match.

Text objects select a span around the cursor. `i` takes the inside, `a` takes the
object with its surroundings (the delimiters, or the trailing space of a word). They
work after an operator and in Visual mode.

| Key | Object | Documented in |
| --- | --- | --- |
| `iw` `aw` | Word | [Text objects](../manual/text-objects.md) |
| `iW` `aW` | WORD | [Text objects](../manual/text-objects.md) |
| `is` `as` | Sentence | [Text objects](../manual/text-objects.md) |
| `ip` `ap` | Paragraph | [Text objects](../manual/text-objects.md) |
| `i(` `i)` `ib` / `a(` `a)` `ab` | Parentheses | [Text objects](../manual/text-objects.md) |
| `i{` `i}` `iB` / `a{` `a}` `aB` | Braces | [Text objects](../manual/text-objects.md) |
| `i[` `i]` / `a[` `a]` | Brackets | [Text objects](../manual/text-objects.md) |
| `i<` `i>` / `a<` `a>` | Angle brackets | [Text objects](../manual/text-objects.md) |
| `i"` `a"`, `i'` `a'`, ``i` `` ``a` `` | Quoted string | [Text objects](../manual/text-objects.md) |
| `if` `af` | Function (tree-sitter) | [Text objects](../manual/text-objects.md) |
| `ia` `aa` | Argument / parameter (tree-sitter) | [Text objects](../manual/text-objects.md) |
| `ic` `ac` | Comment (tree-sitter) | [Text objects](../manual/text-objects.md) |
| `it` `at` | Class / type (tree-sitter) | [Text objects](../manual/text-objects.md) |

The tree-sitter objects need a grammar with a `textobjects.scm` query for the
buffer's language; without one they select nothing. `it`/`at` is the class object,
not vim's XML tag block. [`btv.textobject.map`](../api/btv.textobject.md) adds your
own.

Forcing a motion's type (`dvw`, `dVj`, `d<C-v>j`) is not implemented and says so.

## Visual mode

Every motion and text object from the tables above moves the cursor and extends the
selection. These keys act on the selection:

| Key | What it does | Documented in |
| --- | --- | --- |
| `d` `x` | Delete the selection | [Visual and Select mode](../manual/visual.md) |
| `D` `X` | Delete the selected lines | [Visual and Select mode](../manual/visual.md) |
| `c` `s` | Change the selection | [Visual and Select mode](../manual/visual.md) |
| `C` `S` `R` | Change the selected lines | [Visual and Select mode](../manual/visual.md) |
| `y` | Yank the selection | [Visual and Select mode](../manual/visual.md) |
| `Y` | Yank the selected lines | [Visual and Select mode](../manual/visual.md) |
| `p` `P` | Replace the selection with a register (`P` leaves the register unchanged) | [Registers](../manual/registers.md) |
| `r{char}` | Replace every selected character with `{char}` | [Visual and Select mode](../manual/visual.md) |
| `J` `gJ` | Join the selected lines (`gJ` without adjusting spaces) | [Changing text](../manual/changing.md) |
| `>` `<` `=` | Shift right / left, reindent | [Changing text](../manual/changing.md) |
| `u` `gu` | Lowercase | [Changing text](../manual/changing.md) |
| `U` `gU` | Uppercase | [Changing text](../manual/changing.md) |
| `~` `g~` | Toggle case | [Changing text](../manual/changing.md) |
| `gc` | Toggle comments | [Changing text](../manual/changing.md) |
| `zf` | Create a fold over the selected lines | [Folding](../manual/folding.md) |
| `o` `O` | Move the cursor to the other end of the selection | [Visual and Select mode](../manual/visual.md) |
| `I` `A` | Leave Visual and insert at the start / end of the cursor's line | [Visual and Select mode](../manual/visual.md) |
| `v` `V` | Switch to charwise / linewise Visual; the key of the current Visual mode leaves it | [Visual and Select mode](../manual/visual.md) |
| `<C-g>` | Switch to Select mode, keeping the selection | [Visual and Select mode](../manual/visual.md) |
| `:` | Command line with the `'<,'>` range | [Visual and Select mode](../manual/visual.md) |
| `<Esc>` | Leave Visual mode | [Visual and Select mode](../manual/visual.md) |
| `<C-c>` `<C-S-c>` | *(Lua)* Copy the selection to the system clipboard (`"+y`) | [Registers](../manual/registers.md) |

`u` in Visual lowercases instead of undoing, and `<C-r>` does nothing. Pressing `v`
in charwise Visual (or `V` in linewise) keeps the selection; leave with `<Esc>`. `<C-w>` alone
is not a window prefix here. `<C-v>` and `<C-q>` report that blockwise Visual is not
implemented.

## Select mode

Enter Select mode with `gh` or `gH` from Normal, or `<C-g>` from Visual. Snippet
placeholders also open in Select mode.

| Key | What it does | Documented in |
| --- | --- | --- |
| any printable key | Replace the selection and type the key | [Visual and Select mode](../manual/visual.md) |
| `<CR>` | Replace the selection with a line break | [Visual and Select mode](../manual/visual.md) |
| `<BS>` `<Del>` | Delete the selection | [Visual and Select mode](../manual/visual.md) |
| `<C-g>` | Switch back to Visual mode | [Visual and Select mode](../manual/visual.md) |
| `<Esc>` | Keep the text and leave (to Normal, or to Insert for a snippet placeholder) | [Visual and Select mode](../manual/visual.md) |
| `<Tab>` `<S-Tab>` | In a snippet, jump to the next / previous placeholder | [Completion and snippets](../manual/completion.md) |

Any other key ends Select mode and runs as a Normal-mode key from the end of the
selection.

## Insert mode

| Key | What it does | Documented in |
| --- | --- | --- |
| `<Esc>` | Back to Normal mode | [Insert mode](../manual/insert.md) |
| `<CR>` | Break the line | [Insert mode](../manual/insert.md) |
| `<Tab>` | Insert a tab, or spaces per `'expandtab'` / `'softtabstop'` | [Insert mode](../manual/insert.md) |
| `<BS>` | Delete before the cursor (joins lines at column 0) | [Insert mode](../manual/insert.md) |
| `<Del>` | Delete under the cursor (joins the next line at the end) | [Insert mode](../manual/insert.md) |
| `<Left>` `<Right>` `<Up>` `<Down>` | Move the cursor | [Insert mode](../manual/insert.md) |
| `<Home>` `<End>` | First column / end of the line | [Insert mode](../manual/insert.md) |
| `<PageDown>` `<PageUp>` | Scroll a page down / up | [Insert mode](../manual/insert.md) |
| `<C-w>` | Delete the word before the cursor | [Insert mode](../manual/insert.md) |
| `<C-t>` `<C-d>` | Indent / outdent the line by `'shiftwidth'` | [Insert mode](../manual/insert.md) |
| `<C-u>` | Delete everything before the cursor on the line | [Insert mode](../manual/insert.md) |
| `<C-r>{reg}` | Insert register `{reg}` | [Registers](../manual/registers.md) |
| `<C-r><C-w>` | Insert the word under the cursor | [Insert mode](../manual/insert.md) |
| `<C-r>=` | Insert the result of an expression | [Registers](../manual/registers.md) |
| `<C-o>` | Run one Normal-mode command, then return to Insert | [Insert mode](../manual/insert.md) |
| `<C-g>u` | Start a new undo step here | [Undo and repeat](../manual/undo-repeat.md) |
| `<C-v>` `<C-S-v>` | *(Lua)* Insert the system clipboard (`<C-r>+`) | [Registers](../manual/registers.md) |
| `<C-k>` | *(Lua, buffer-local when a language server is attached)* Signature help | [Language features](../manual/language.md) |
| `<C-Space>` `<C-x><C-o>` | *(Lua, installed by `btv.complete.setup{}`)* Open the completion popup | [Completion and snippets](../manual/completion.md) |

While the completion popup is open:

| Key | What it does | Documented in |
| --- | --- | --- |
| `<C-n>` `<Tab>` `<Down>` | Highlight the next item | [Completion and snippets](../manual/completion.md) |
| `<C-p>` `<S-Tab>` `<Up>` | Highlight the previous item | [Completion and snippets](../manual/completion.md) |
| `<C-y>` `<CR>` | Accept the highlighted item (`<CR>` breaks the line when none is) | [Completion and snippets](../manual/completion.md) |
| `<C-e>` | Close the popup | [Completion and snippets](../manual/completion.md) |

`btv.complete.setup{ keys = … }` rebinds these. While a snippet is being filled,
`<Tab>` and `<S-Tab>` jump between its placeholders, ahead of the popup.

In Replace mode (`R`), typed characters overwrite and `<BS>` puts the original
characters back.

`<C-c>` does not leave Insert mode. `<C-a>`, `<C-e>` and `<C-y>`
(outside the popup) and the `<C-g>` commands other than `<C-g>u` are not bound, and
`<C-n>` / `<C-p>` do nothing until a popup is open.

## Command-line mode

These apply on the `:` line, the `/` and `?` search lines and `btv.ui.input`
prompts. All but the register keys are Lua-defined in the `cmdline` keymap mode, so
`btv.keymap.set("cmdline", lhs, btv.cmdline.actions.<name>)` rebinds them.

| Key | What it does | Documented in |
| --- | --- | --- |
| `<CR>` | *(Lua)* Run the line | [Modes](../manual/modes.md) |
| `<Esc>` | *(Lua)* Cancel | [Modes](../manual/modes.md) |
| `<BS>` `<Del>` | *(Lua)* Delete before / under the cursor | [Modes](../manual/modes.md) |
| `<Left>` `<Right>` | *(Lua)* Move the cursor | [Modes](../manual/modes.md) |
| `<Home>` `<C-b>` | *(Lua)* To the start of the line | [Modes](../manual/modes.md) |
| `<End>` `<C-e>` | *(Lua)* To the end of the line | [Modes](../manual/modes.md) |
| `<Up>` `<C-p>` | *(Lua)* Older history entry | [Modes](../manual/modes.md) |
| `<Down>` `<C-n>` | *(Lua)* Newer history entry | [Modes](../manual/modes.md) |
| `<Tab>` `<S-Tab>` | *(Lua)* Open the completion popup, then cycle forward / backward | [Completion and snippets](../manual/completion.md) |
| `<C-r>{reg}` | Insert register `{reg}` | [Registers](../manual/registers.md) |
| `<C-r><C-w>` | Insert the word under the buffer cursor | [Modes](../manual/modes.md) |
| `<C-r>=` | Insert the result of an expression | [Registers](../manual/registers.md) |
| `<C-v>` `<C-S-v>` | *(Lua)* Insert the system clipboard | [Registers](../manual/registers.md) |

While the completion popup is open, `<C-n>` / `<C-p>` move through it instead of
the history, `<CR>` accepts the highlighted item and runs the line, and `<Esc>`
closes the popup before it cancels the line. There is no `<C-w>` or `<C-u>` on the
command line.

## Terminal mode

In a terminal buffer, every key goes to the running program except these:

| Key | What it does | Documented in |
| --- | --- | --- |
| `<C-\><C-n>` | Leave to Normal mode | [The terminal](../manual/terminal.md) |
| `<Esc><Esc><Esc>` | Leave to Normal mode, when pressed in quick succession (the first two still reach the program) | [The terminal](../manual/terminal.md) |
| `<C-\><C-r>{reg}` `<C-S-r>{reg}` | Type register `{reg}` into the program (`<C-w>` for the word under the cursor) | [The terminal](../manual/terminal.md) |
| `<C-w><C-w>…` | The dock-layer chord (see [The `<C-w>` family](#the-c-w-family)) | [Windows, tabs and docks](../manual/windows.md) |

`<C-\>` followed by any other key sends both to the program. In Normal mode on a
terminal buffer, `i`, `a`, `I`, `A`, `o` and `O` return to Terminal mode instead of
editing.

## Mouse

| Key | What it does | Documented in |
| --- | --- | --- |
| `<LeftMouse>` | Focus the window and place the cursor; on a tab, switch to it; on a divider or dock edge, start a resize | [The interface](../manual/interface.md) |
| `<2-LeftMouse>` `<3-LeftMouse>` | Select the word / line | [The interface](../manual/interface.md) |
| `<LeftDrag>` | Extend the selection (or resize, after a press on a divider) | [The interface](../manual/interface.md) |
| `<S-LeftMouse>` | Extend the selection to the click | [The interface](../manual/interface.md) |
| `<RightMouse>` | Open the context menu (`'mousemodel'` is `popup_setpos`) | [The context menu](../manual/context-menu.md) |
| `<MiddleMouse>` | Put the `"*` register at the click | [Registers](../manual/registers.md) |
| `<ScrollWheelUp>` `<ScrollWheelDown>` | Scroll the window under the pointer by `'mousescroll'`; with `<S-…>`, by a page | [The interface](../manual/interface.md) |

Each of these is a mappable key name. In multi-cursor placement mode a left click
toggles a cursor at the clicked spot instead. A click on an open menu or picker acts
on that widget.

## Read-only buffers and panels

These are *(Lua)* buffer-local maps on the editor's own special buffers. They bind
in Normal mode and in the modeless layer.

| Buffer | Key | What it does | Documented in |
| --- | --- | --- | --- |
| File explorer | `<CR>` `<2-LeftMouse>` | Open the entry | [Files and buffers](../manual/files.md) |
| File explorer | `-` | Parent directory | [Files and buffers](../manual/files.md) |
| Quickfix / location list | `<CR>` | Jump to the entry | [Quickfix and location lists](../manual/lists.md) |
| `:ls` list | `<CR>` | Switch to the buffer | [Files and buffers](../manual/files.md) |
| `:lspanels` list | `<CR>` | Show that panel | [The interface](../manual/interface.md) |
| `:messages` | `C` | Clear the message log | [The interface](../manual/interface.md) |
| Any panel | `q` `<Esc>` | Close the panel | [The interface](../manual/interface.md) |
| A `btv.view` pane | `<CR>` `<2-LeftMouse>` | Select the entry | [Windows, tabs and docks](../manual/windows.md) |
| Help window | `<C-]>` `<CR>` | Follow the tag under the cursor | [Getting help](../manual/help.md) |
| Help window | `<C-t>` | Back along the tag stack | [Getting help](../manual/help.md) |
| Help window | `q` | Close the help window | [Getting help](../manual/help.md) |

The picker has its own keys (`<C-n>`, `<C-p>`, `<CR>`, `<C-x>`, `<C-v>`, `<C-t>`,
`<Tab>`, …), listed in [The picker](../manual/picker.md). A `btv.ui.select` menu
takes `j` / `k` / `<C-n>` / `<C-p>` / `<Down>` / `<Up>` to move, `gg` / `<Home>` and
`G` / `<End>` for the first and last item, `<CR>` to choose and `<Esc>` / `q` to
cancel.

## Multi-cursor placement mode

`<A-c>` enters placement mode and drops a cursor. There, `c` drops another cursor,
`{count}c{motion}` drops one at each step of the motion, and `<Esc>` finishes
placement. The full key list is in [Multi-cursor](../manual/multicursor.md).

## Helix mode

`:helix` toggles the selection-first editing model, and `btv.helix.enable()` turns it
on from a config. Its keys replace Normal mode's while it is on; they are listed in
[Helix mode](../manual/helix-mode.md).

## Modeless editing

`:set modeless` (GUI and browser only) keeps every buffer in Insert mode and adds
desktop-style keys: Shift-arrow selection, `<C-c>`, `<C-x>`, `<C-v>`, `<C-z>`, and
more. They are listed in [Modeless editing](../manual/modeless.md).

## Vim keys bemtvi doesn't bind

These vim keys do nothing in bemtvi, or do something else:

- `q` and `@`: macros record on `<F2>` and play on `<F3>`. `q` stays free for
  closing panels. `btv.keymap.set("n", "q", "<F2>")` and
  `btv.keymap.set("n", "@", "<F3>")` bring vim's keys back.
- `<C-v>` and `<C-q>`: there is no blockwise Visual mode. In Normal, Insert and on
  the command line `<C-v>` pastes the system clipboard.
- `gq`, `gw`: no formatting operator.
- `ge`, `gE`: no backward-to-word-end motion.
- `gi`, `gp`, `gP`, `gf`, `gx`, `ga`, `g8`, `g?`: not bound. `gd`, `gD` and `gr` exist
  only while a language server is attached.
- `K`: hover documentation, only with a language server. For help on the word
  under the cursor, map `btv.help.keyword` ([Getting help](../manual/help.md)).
- `U` (undo line), `ZZ`, `ZQ`, `!` (filter), `<Del>` in Normal: not bound.
- `<C-a>`, `<C-x>`: no increment or decrement.
- `<C-l>`, `<C-g>` in Normal: not bound. `<C-]>` follows a tag only in the help
  window.
- `[[`, `]]`, `[(`, `[{` and the other bracket motions: not bound.
- `zh`, `zl`, `zs`, `ze`: not bound.
- `<C-w>n`, `<C-w>x`, `<C-w>r`, `<C-w>p`, and `<C-w><C-h>`-style control-key forms
  other than `<C-w><C-w>` and `<C-w><C-d>`: not bound. `<C-w><C-w>` is the dock
  prefix, not "next window".
- `it` / `at`: the tree-sitter class object, not the XML tag block.
- `dv`, `dV`, `d<C-v>`: forced motions are not implemented.
- In Insert mode: `<C-c>` does not leave Insert; `<C-a>` and the `<C-g>` commands
  other than `<C-g>u` are not bound.
- On the command line: `<C-w>` and `<C-u>` are not bound.
