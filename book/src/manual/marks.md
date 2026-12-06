# Marks and jumps

A mark is a named position you can return to. This chapter covers the marks you
set yourself, the marks bemtvi sets for you (the last change, the last insert,
the last selection), file marks that cross buffers, and two histories of
positions: the jumplist, which `<C-o>` walks back through, and the changelist,
which `g;` walks. Motions in general are in [Moving around](moving.md).

## Setting a mark

`m{a-z}` sets a mark at the cursor. Lowercase marks belong to the buffer: each
buffer has its own `a` to `z`, and `` `a `` in another buffer is a different
mark (or reports `E20: Mark not set`).

`m{A-Z}` sets a **file mark**. There is one of each for the whole editor, and it
remembers the buffer as well as the position, so jumping to it from any buffer
switches to that file.

`m` with any other name, such as `m.` or `m1`, fails with `E191`: the other marks
are set by bemtvi, not by `m`.

## Jumping to a mark

There are two ways to jump to a mark:

| Keys | Goes to |
| --- | --- |
| `` `{mark} `` | the exact line and column of the mark |
| `'{mark}` | the first non-blank of the mark's line |
| `` g`{mark} `` | like `` `{mark} ``, but not recorded as a jump |
| `g'{mark}` | like `'{mark}`, but not recorded as a jump |

Both work after an operator. `` d`a `` is charwise and exclusive: it deletes from
the cursor up to the mark's column, not including it. `d'a` is linewise and
deletes every line from the cursor's to the mark's.

A mark that is not set reports `E20: Mark not set`.

## Marks follow the text

A mark stays on its text as you edit. Insert lines above a mark and it moves
down with its line; delete lines above it and it moves up. Delete the line the
mark is on and the mark is gone. Undo puts marks back where they were, along
with the text.

## Marks bemtvi sets

These marks are set automatically. You can jump to them but not set them with
`m`.

| Mark | Position |
| --- | --- |
| `` ` `` or `'` | where the cursor was before the latest jump (see [the jumplist](#the-jumplist)) |
| `.` | the last change |
| `^` | where the cursor was when Insert mode last ended |
| `[` | the start of the last changed or yanked text |
| `]` | the end of the last changed or yanked text |
| `<` | the start of the last Visual selection |
| `>` | the end of the last Visual selection |
| `"` | where the cursor was when you last left the buffer |
| `0` to `9` | positions from earlier sessions (see below) |

``` `` ``` and `''` swap between the current position and the one before the
last jump: press ``` `` ``` twice to come back.

`gv` reselects the area between `` `< `` and `` `> `` (see
[Visual and Select mode](visual.md)).

A plugin or config can move the `'`, `"`, `[`, `]`, `<` and `>` marks with
[`btv.pos.set()`](../api/btv.pos.md), as vim's `setpos()` can.

## Listing marks: `:marks`

[`:marks`](../reference/ex-commands.md#marks) lists every mark that is set, with
its line, column and the text of its line (or the file, for a file mark in
another buffer). `:marks aB` lists only the named marks. The list opens in a
panel; `q` or `<Esc>` closes it.

From Lua, [`btv.mark.list()`](../api/btv.mark.md) returns the same list as a
table, and [`btv.pos.get()`](../api/btv.pos.md) reads one mark.

There is no `:delmarks`, `:mark` or `:k`. A lowercase mark goes away when its
line is deleted; otherwise you replace a mark by setting it again.

## Marks across sessions

bemtvi saves marks in its session store (shada) when you quit and restores them
the next time it starts:

- The lowercase marks and the automatic marks of each file come back when you
  open that file again.
- The file marks `A` to `Z` come back too. Jumping to one whose file is not open
  opens it.
- `'0` is where the cursor was when you last quit, `'1` the time before, up to
  `'9`. Jumping to one opens its file.

The `"` mark is how a reopened file can start where you left it. bemtvi does not
do this by default; turn it on with:

```lua
btv.o.restorecursor = true
```

See [Sessions and workspaces](sessions.md) for where the store lives.

## The jumplist

Some motions are **jumps**: they can take you far from where you were. Before
each jump, bemtvi records where the cursor was in the window's jumplist, and
`<C-o>` takes you back.

| Key | Does |
| --- | --- |
| `<C-o>` | go to the `{count}`th older position in the jumplist |
| `<C-i>`, `<Tab>` | go to the `{count}`th newer position |

`<C-o>` and then `<C-i>` brings you back to where you started. An entry can be in
another buffer, so `<C-o>` after opening a file goes back to the file you came
from.

These count as jumps:

- `G`, `gg`, `{count}%` and `{count}go`
- `%`, `(`, `)`, `{` and `}`
- `` `{mark} `` and `'{mark}` (not `` g` `` and `g'`)
- searches: `/`, `?`, `n`, `N`, `*`, `#`
- `:{line}`, such as `:42` or `:$`
- switching buffers: `:edit` with another file, `:enew`, `:bnext`, `:buffer` and
  the other buffer commands, and `<C-^>`
- language-server jumps such as `gd`

Ordinary motions are not jumps: `h`, `j`, `w`, `f` and the like. Neither are
`H`, `M` and `L`, which are jumps in vim.

A motion used after an operator (`dG`) does not record a jump.

Each window has its own jumplist of up to 100 positions; a new split starts with
a copy of its parent's. Jumping again from a line already in the list moves that
entry to the newest end instead of adding a second one.

[`:jumps`](../reference/ex-commands.md#jumps) lists the jumplist in a panel,
newest first, with a `>` at your place in it. There is no `:clearjumps` or
`:keepjumps`. [`btv.jumplist.get()`](../api/btv.jumplist.md) returns the list as
a table, like vim's `getjumplist()`.

The focused window's jumplist is saved in the session store and restored at the
next start.

## The changelist

Each buffer keeps a list of the positions where you changed text. Several
changes in a row on the same line make one entry, and the list holds the last
100.

| Key | Does |
| --- | --- |
| `g;` | go to the `{count}`th older change |
| `g,` | go to the `{count}`th newer change |

The first `g;` goes to the most recent change, but skips it if the cursor is
already on that line, so `g;` right after an edit takes you to the change before.
At either end of the list `g;` reports `E662: At start of changelist` and `g,`
reports `E663: At end of changelist`.

[`:changes`](../reference/ex-commands.md#changes) lists the changelist in a
panel. The newest entry is the `` `. `` mark. Each file's changelist is saved in
the session store along with its marks.
