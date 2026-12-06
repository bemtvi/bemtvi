# Getting help

`:help {topic}` opens a topic in a read-only split. This chapter covers what
help there is, looking topics up, moving between them, and how a plugin ships
help of its own.

## What help there is

This manual is built into bemtvi as help: the guide, every chapter, the
reference and the `btv.*` API pages, the same text as the book. It's compiled
into the editor, so it works offline, in the browser and over a remote session,
and it always describes the version you're running. `:help bemtvi` opens the
contents.

The tags follow vim's conventions:

| Topic | Opens |
| --- | --- |
| `:help 'scrolloff'`, `:help 'so'` | an option, by any of its names |
| `:help :substitute`, `:help :s` | an ex command, by its name or its shortest spelling |
| `:help btv.buf.lines()` | a `btv.*` function |
| `:help btv.buf` | a `btv.*` namespace |
| `:help gg`, `:help <C-o>`, `:help CTRL-O` | a key in Normal mode, in bemtvi's notation or vim's |
| `:help i_<C-t>`, `:help i_CTRL-T` | a key in another mode, behind vim's prefix: `i_` Insert, `v_` Visual, `s_` Select, `c_` command line, `t_` terminal |
| `:help BufReadPost` | an autocommand event |
| `:help marks` | a chapter, by its file name |
| `:help motion`, `:help pattern`, `:help quickfix`, `:help index` | a chapter, by the name of vim's help file or topic for the same ground |
| `:help the-jumplist` | a section, by its heading |

A section heading that more than one chapter uses gets the chapter's name too,
like `picker-try-it`, and so does one spelled like another tag. The sections of the
chapters on other editing models always do (`helix-mode-motions`), so a word you
know from vim never lands in Helix mode, multi-cursor or modeless editing. The
`btv.*` overview is `:help api`.

Every plugin's own help is there as well, from its `doc/` directory (see
[Writing help for a plugin](#writing-help-for-a-plugin)). vim's own help files
(`:help usr_01`, `:help quickref`) are not.

`:help` used to be the bemtvi-help plugin. A config that still declares it
loses nothing: [`btv.plugins`](../api/btv.plugins.md) leaves that spec out and
says once that it can go.

## Looking up a topic

`:help {topic}` (or `:h {topic}`) opens the help split with the cursor on the
topic's tag, when a tag is spelled exactly like `{topic}`.

Otherwise `:help` opens the help picker with `{topic}` already typed into its
prompt: every known tag, matched fuzzily, so the closest ones lead (`:help scrollof`
lists `'scrolloff'` first). `:help` with no topic opens the same picker with an empty prompt. Each row shows the tag
and the file it lives in, the filter matches both, and a preview shows the help
file scrolled to the tag. `<CR>` opens the topic. `<leader>fh` opens the same picker from Normal mode. Like the
other [picker maps](picker.md), it is a default that your own map for the same
key replaces.

The help split is one window. Another `:help` reuses it rather than opening a
second split.

## Inside the help window

| Key | What it does |
| --- | --- |
| `<C-]>` `<CR>` | Follow the tag under the cursor |
| `<C-t>` | Go back to where the last follow started |
| `q` | Close the help window |

The cursor doesn't have to be on a `|link|`: on plain text, `<C-]>` takes the
word under the cursor, without trailing punctuation such as a full stop or a
closing bracket.

Each follow remembers where it started, so `<C-t>` walks back the way you came,
to the same line and column. The stack holds 20 entries. Past that, the oldest
one is dropped.

The help buffer is highlighted: headings, `*tags*`, `|links|`, `` `code` `` and
the `===` and `---` rules. A code block that names its language (`>lua`) gets
the token colours of that language's tree-sitter grammar, if it's installed.
Otherwise the block keeps a single code colour.

| Group | Linked to | Paints |
| --- | --- | --- |
| `btvHelpHeadline` | `Title` | a section heading |
| `btvHelpDelim` | `Comment` | the `====` and `----` rules |
| `btvHelpTag` | `Label` | a tag's definition |
| `btvHelpLink` | `Identifier` | a link to a tag |
| `btvHelpCode` | `String` | inline code, and code-block text |
| `btvHelpCodeBlock` | `@markup.raw.block` | a code block's background |
| `btvHelpBold` | bold | bold text, in a file that marks it (below) |
| `btvHelpItalic` | italic | italic text, in a file that marks it |

In a [modeless](modeless.md) session the window's keys work the same, and
typing into the help buffer is refused with `E21`. `/` would type, so search
with `<C-f>`.

## Help for the word under the cursor

vim's `K` looks the word under the cursor up in help. bemtvi leaves `K` to
language-server hover, and offers the lookup as `btv.help.keyword` to map
yourself:

```lua
btv.keymap.set("n", "<leader>K", btv.help.keyword, { desc = "Help for the word under the cursor" })
```

It takes the whole non-blank token under the cursor, since tags contain `.` and
`-`, and tries it as written before trying it with surrounding punctuation
removed. That order matters: an option's tag keeps its quotes (`'number'`) and
a key's keeps its brackets (`CTRL-]`). A cursor on nothing is a notice, not a
lookup.

## Writing help for a plugin

A plugin's help is a `doc/` directory of vim help files (`*.txt`). Nothing
registers it: every plugin [`btv.plugins`](../api/btv.plugins.md) installs is on
the runtimepath, and `:help` reads the `doc/` of every runtimepath entry. When
two define the same tag, the one earlier on the runtimepath wins, and a tag on
the runtimepath wins over bemtvi's own.

A `*tag*` defines a topic. bemtvi reads tags the way vim does, which matters
when a help file talks *about* tags:

- The opening `*` is at the start of the line or after a space or tab, and the
  closing `*` is followed by a space, a tab or the end of the line. So bold text,
  a backticked mention and `int *p*` are not tags.
- The text between the stars has no space, tab or `|`.
- A `*tag*` inside a code block isn't one.

A code block starts on a line that ends in `>` (or `>lua`, `>vim`, naming its
language) and ends at a line starting with `<`, or at the next line that starts
in the first column. bemtvi hides the `>` and `<` markers and removes the
block's shared indentation.

Inline code is written between backticks, `` `like this` ``, and the help window
colours it. That can't hold code that contains a backtick itself, such as the
mark jump `` `a ``. So a help file can mark its inline styles with characters of
its own, and say which with a line near its end, before the modeline:

```
bemtvi: inline-code=‹› bold=«» italic=⟨⟩
```

Each entry names a style and the two characters that open and close it. In a
file with that line, the help window and the help picker's preview hide the
marks and the line itself, and show what's between them as code, bold or
italic. A backtick there is an
ordinary character, and tags and links inside code are code, not tags or links.
A file without the line keeps the backtick rule. bemtvi's own help uses the
marks, so its prose can't hold a literal mark character; in another editor the
marks show as written.

`:helptags {dir}` writes `{dir}/tags`, the sorted index vim reads, and reports
any duplicate tag by name. `:helptags` with no directory, or `:helptags ALL`,
rewrites the tags file of every `doc/` on the runtimepath. The tags file is
optional: for a `doc/` that has none, `:help` finds the tags in the `.txt`
files.

Every first-party plugin writes its help in markdown and generates the `.txt`
with [panvimdoc](https://github.com/kdheepak/panvimdoc), which does the vimdoc
layout (the right-aligned tags, the table of contents, the 78-column wrap).
