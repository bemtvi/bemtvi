# Searching and patterns

This chapter covers finding text: the search commands, the options that shape
them, the pattern language, and the commands built on patterns (`:substitute`,
`:global`, `:vimgrep`). The pattern language is where bemtvi differs most from
vim: patterns are PCRE by default, not vim's escaped "magic" dialect.

## Searching

| Key | What it does |
| --- | --- |
| `/{pattern}<CR>` | Search forward for `{pattern}`. |
| `?{pattern}<CR>` | Search backward. |
| `n` | Repeat the last search in the same direction. |
| `N` | Repeat it in the opposite direction. |
| `*` | Search forward for the whole word under the cursor. |
| `#` | Search backward for the whole word under the cursor. |
| `g*` | Like `*`, but also matches the word inside longer words. |
| `g#` | Like `#`, but also matches the word inside longer words. |

All of them take a count: `3n` goes to the third match, `2*` to the second
occurrence of the word. A search is a motion, so it works after an operator:
`d/foo<CR>` deletes up to the match.

The cursor lands on the first match after it, not on a match it is already
sitting on. `*` and `#` use the keyword (letters, digits, `_`) under the cursor,
or the next one to its right on the line. On a line with no keyword after the
cursor they fail with `E348: No string under cursor`. `*` searches for
`\bword\b`, so `n` afterwards keeps skipping `word` inside `password`. You can
see the pattern it built on the message line.

An empty pattern reuses the last one: `/<CR>` searches forward for it again and
`?<CR>` backward. `//e<CR>` reuses it with a new [offset](#search-offsets).

When a search runs off the end of the buffer it continues from the other end and
says `search hit BOTTOM, continuing at TOP` (or `TOP ... BOTTOM`). With
[`'nowrapscan'`](../reference/options.md#wrapscan) it stops there instead,
with `E385: search hit BOTTOM without match for: {pattern}`. A pattern that
matches nothing at all reports `E486: Pattern not found`.

Matching is line by line, so a pattern cannot span a line break: `a\nb` never
matches.

`gn` selects the next match of the last search (the one under the cursor, if any)
in Visual mode, and `gN` the previous one. After an operator it acts on the match:
`cgn` changes it, and `.` then changes the next one, a quick way to edit matches one
at a time. There is no `q/` command-line window.

### Search offsets

A search can end with an offset after a second `/` (or `?`). It moves the
cursor relative to the match:

| Offset | Lands on |
| --- | --- |
| `/foo/e` | the last character of the match |
| `/foo/e-1`, `/foo/e+2` | that many characters from the end |
| `/foo/s+1`, `/foo/b-1` | that many characters from the start (`s` and `b` are the same) |
| `/foo/+1`, `/foo/-2` | that many lines below or above the match, in column 0 |

With an operator, an `e` offset includes the last character (`d/foo/e<CR>`
deletes through the `o`), and a line offset makes the motion linewise. `n` and
`N` keep the offset. vim's `;` that chains a second search (`/foo/;/bar`) is not
supported.

### Case

| Option | Default | Effect |
| --- | --- | --- |
| [`'ignorecase'`](../reference/options.md#ignorecase) | off | Ignore case in search and `:s` patterns. |
| [`'smartcase'`](../reference/options.md#smartcase) | off | With `'ignorecase'` on, a pattern that has an uppercase letter is case-sensitive. |

`:set ignorecase smartcase` makes `/foo` find `Foo` and `FOO`, while `/Foo`
finds only `Foo`. To override the options for one pattern, start it with `(?i)`
(ignore case) or `(?-i)` (match case). vim's `\c` and `\C` work only with the
[vim engine](#the-vim-engine); in the default engine `\c` is an error.

### Highlighting and the live preview

[`'hlsearch'`](../reference/options.md#hlsearch) is on by default: every match
of the last pattern is highlighted. [`:nohlsearch`](../reference/ex-commands.md#nohlsearch)
(`:noh`) hides the highlight until the next search, `n` or `N`. The option
itself stays on.

[`'incsearch'`](../reference/options.md#incsearch) is also on by default. While
you type a `/` or `?` pattern, the cursor jumps to the first match and `<Esc>`
puts it back. The same preview runs for the pattern of a `:s`, `:g` or `:v`
command line as you type it, and `:s` goes further with a
[diff preview](#the-live-preview) of the replacement.

### The search history

Every search you submit is kept in the search history, and so is the pattern of
each `:s` and `:g`. In a `/` or `?` command line, `<Up>` or `<C-p>` steps back
through it and `<Down>` or `<C-n>` forward. Unlike vim, `<Up>` does not filter by
what you have typed: it always recalls the previous entry. The `:` command line
has its own history. [`'history'`](../reference/options.md#history) sets how many
entries each keeps (10000 by default).

The last pattern is in the `/` register, so `<C-r>/` inserts it on a command
line.

### Words from the buffer

On the command line, `<C-r><C-w>` inserts the word under the cursor:

```
:%s/<C-r><C-w>/new/g     replace every copy of the word under the cursor
```

`<C-r>{register}` inserts a register, as in Insert mode. See
[Registers and the clipboard](registers.md).

## The pattern language

[`'regexsyntax'`](../reference/options.md#regexsyntax) (`'rxs'`) picks the
dialect that `/`, `?`, `*`, `:s`, `:g` and `:v` speak:

| Value | Engine |
| --- | --- |
| `pcre` (default) | The Rust [`regex`](https://docs.rs/regex) crate: Perl-style syntax. |
| `vim` | vim's own regexp engine, embedded: vim's "magic" syntax. |

Any other value fails with `E474: Invalid argument`. `'regexsyntax'` is
global-local: `:set` changes the default for every buffer and the current one,
`:setlocal` (or `btv.bo.regexsyntax`) only the current buffer. `:set rxs?` shows
the value in effect.

### PCRE, the default

In the default dialect the operators are bare characters and a backslash makes
them literal, as in Perl, Python or JavaScript:

| You want | Write |
| --- | --- |
| one or more, zero or one, zero or more | `+`, `?`, `*` |
| the same, matching as little as possible | `+?`, `??`, `*?` |
| between `n` and `m` | `{n,m}` |
| a group | `(…)` |
| a named group | `(?P<name>…)` |
| a group that doesn't capture | `(?:…)` |
| alternatives | `a\|b` |
| word boundary | `\b`, or `\<` and `\>` for the start and end of a word |
| digit, word character, whitespace | `\d`, `\w`, `\s` (and `\D`, `\W`, `\S`) |
| a literal `+`, `(`, `.`, `\|` | `\+`, `\(`, `\.`, `\\|` |
| ignore case | `(?i)` at the start |

Two things vim users reach for are missing: backreferences inside the pattern
(`(a)\1`) and lookaround (`(?=…)`, `(?<!…)`). Both fail with
`E383: Invalid search string`. Use the [vim engine](#the-vim-engine) for them.

### From vim's syntax

Most vim habits carry over once you drop the backslash in front of an operator:

| vim (magic) | PCRE |
| --- | --- |
| `\+` | `+` |
| `\=` or `\?` | `?` |
| `\{n,m}` | `{n,m}` |
| `\{-}` | `*?` |
| `\(…\)` | `(…)` |
| `\%(…\)` | `(?:…)` |
| `a\\|b` | `a\|b` |
| `\<word\>` | `\<word\>` or `\bword\b` |
| `\c` | `(?i)` |
| `\zs`, `\ze` | no equivalent: capture the part you want and use `$1` |
| `\v` | no equivalent and not needed: PCRE already reads that way |

`.`, `*`, `^`, `$`, `[…]`, `\s`, `\d` and `\w` spell the same in both. That is
what makes a vim-escaped pattern easy to get wrong, because it is still a valid
pattern that matches something else. In PCRE `\+` is a literal `+`, so

```
:%s/\s\+$//     does not trim trailing whitespace: it looks for blank-then-plus
:%s/\s+$//      does
```

When a pattern that works in vim finds nothing, look for vim escapes first. `\v`
is a different trap: in PCRE it means a vertical-tab character, so `\va+` looks
for one.

### The vim engine

`:set regexsyntax=vim` switches to vim's own regexp engine, compiled into
bemtvi. You get vim's syntax exactly: `\(…\)` groups, `\1` backreferences in the
pattern, `\{-}`, `\zs`/`\ze`, `\@=` lookaround, `\v` very-magic, `\c`/`\C`. `*`
and `#` build `\<word\>` in this dialect.

```
:set regexsyntax=vim
:s/\(\w\+\) \(\w\+\)/\2 \1/        hello world  ->  world hello
:s/zipfile:\/\/\(.\{-}\)::.*/\1/    stop at the first "::"
```

Every bemtvi build ships the vim engine: the terminal UI, the GUI and the
browser editor. An application that embeds the `bemtvi-core` crate without its
`vim-regex` feature fails instead with `E319: the vim regex engine is not
available in this build`.

To use vim's dialect for some filetypes only, set it per buffer:

```lua
btv.on("FileType", { pattern = "vim" }, function(ev)
  btv.bo[ev.buf].regexsyntax = "vim"
end)
```

The [`examples/regexsyntax`](https://github.com/bemtvi/bemtvi/blob/main/examples/regexsyntax)
demo walks through both dialects.

`'regexsyntax'` covers the editor's own pattern commands. In Lua, `btv.regex()`
takes the engine as an option (`{ engine = "vim" }`) and defaults to PCRE; see
[`btv.regex`](../api/btv.md) and the
[`examples/regex`](https://github.com/bemtvi/bemtvi/blob/main/examples/regex) demo.

## Substitute

```
:[range]s[ubstitute]/{pattern}/{replacement}/[flags] [count]
```

[`:s`](../reference/ex-commands.md#substitute) replaces matches of `{pattern}`
with `{replacement}`. With no range it works on the cursor line; `%` is the whole
buffer, `2,5` a line span, `.,+3` the cursor line and the three below it, and
`'<,'>` the last Visual selection (typing `:` in Visual mode fills it in). Line
numbers, `.`, `$`, `'{mark}`, `+n`/`-n` and `;` work as addresses. A pattern
address (`:/start/,/end/s…`) does not: it fails with `E492`.

Any character other than a letter, a digit, `\` or `"` can stand in for `/`, which
saves escaping when the pattern has slashes in it: `:s#/usr/local#/opt#`.

An empty pattern reuses the last search or substitute pattern, so you can work
out a pattern with `/` and its highlight, then run `:%s//new/g`. After a `:s` the
pattern becomes the last search pattern: `n` finds the next one.

The whole command is one undo step. The cursor ends on the first non-blank of
the last line changed. A run that changes more than one match reports
`N substitutions on M lines`.

### Flags

| Flag | Effect |
| --- | --- |
| `g` | Replace every match on each line, not only the first. |
| `c` | Ask before each replacement (see [Confirming](#confirming-each-match)). |
| `n` | Count the matches and change nothing. |
| `i` | Ignore case for this pattern. |
| `I` | Match case for this pattern. |

A count after the flags works on that many lines starting with the last line of
the range: `:s/a/b/g 3` changes the cursor line and the two below it.

vim's `e`, `&`, `r`, `p`, `#` and `l` flags are not supported; each fails with
`E488: Trailing characters`. There is no `'gdefault'` option.

### The replacement

The replacement speaks the same dialect as the pattern.

| With `pcre` | With `vim` | Inserts |
| --- | --- | --- |
| `$0` | `&` or `\0` | the whole match |
| `$1` … `$9`, `${12}` | `\1` … `\9` | a numbered group |
| `${name}` or `$name` | | a named group |
| `$$` | | a literal `$` |
| `\r` or `\n` | `\r` | a line break |
| `\t` | `\t` | a tab |
| `\\` | `\\` | a backslash |
| `~` | `~` | the previous replacement (`\~` for a literal `~`) |
| | `\u`, `\l` | the next character in upper / lower case |
| | `\U`, `\L` … `\e` or `\E` | everything up to `\e`/`\E` in upper / lower case |

```
:s/(\w+) (\w+)/$2 $1/           hello world  ->  world hello
:s/(\w+)_(\w+)/${2}_${1}/       left_right   ->  right_left
:s/, /,\r/g                     put each item of a list on its own line
```

In the default dialect `&` is a literal `&`, `\0` a literal `0`, and there are no
case modifiers: for those, use an expression or the vim engine. Use `${1}` rather
than `$1` when a letter, digit or `_` follows, since `$1_` reads as a group named
`1_`.

### Expressions

A replacement that starts with `\=` is a Lua expression, evaluated once per
match. `m[0]` is the whole match, `m[1]`, `m[2]`… the groups, and `lnum` the line
number:

```
:%s/\d+/\=tonumber(m[0]) * 2/g      double every number
:%s/\w+/\=m[0]:upper()/g            upper-case every word
:%s/^/\=lnum .. ". "/               number the lines
```

It works with either engine, with the `c` flag and in the live preview.
[Expressions](expressions.md#substitutions) explains what the expression can see
and what happens when it fails; the
[`examples/subst-expr`](https://github.com/bemtvi/bemtvi/blob/main/examples/subst-expr)
demo has more.

### The live preview

While you type a `:s` command, the buffer previews the result: each match is
struck through and the replacement appears right after it. Before you type the
second `/`, the matches are highlighted as for a search. `<Esc>` drops the
preview and leaves the buffer as it was; `<CR>` applies it. The preview needs
no configuration and follows [`'incsearch'`](../reference/options.md#incsearch):
`:set noincsearch` turns it off along with the search preview. There is no
separate `'inccommand'` option.

The two halves are drawn with the `BtvSubstituteDelete` and `BtvSubstituteAdd`
highlight groups, which a colorscheme or your config can set. See the
[`examples/substitute-preview`](https://github.com/bemtvi/bemtvi/blob/main/examples/substitute-preview)
demo.

### Confirming each match

With the `c` flag, `:s` stops at each match, shows it with the same diff, and
asks `replace with … (y/n/a/l/q/^E/^Y)?`:

| Key | Does |
| --- | --- |
| `y` | Replace this match and go to the next. |
| `n` | Skip this match. |
| `a` | Replace this match and all the rest without asking. |
| `l` | Replace this match and stop. |
| `q` or `<Esc>` | Stop. |
| `<C-e>`, `<C-y>` | Scroll the window a line to see around the match. |

### Repeating a substitute

| Command | Repeats the last `:s` |
| --- | --- |
| `:s` or [`:&`](../reference/ex-commands.md#amp) | on the range given (the cursor line by default), without its flags |
| `:&&` | keeping its flags |
| `:s g`, `:& g` | with new flags (and an optional count) |
| `&` | on the cursor line, without its flags |
| `g&` | on every line, keeping its flags (`:%&&`) |

A repeat with no earlier substitute fails with `E33`. There is no `:~` and no
`:smagic`/`:snomagic`.

## Global commands

```
:[range]g[lobal]/{pattern}/{command}
:[range]g!/{pattern}/{command}
:[range]v[global]/{pattern}/{command}
```

[`:g`](../reference/ex-commands.md#global) runs an ex command on every line that
matches `{pattern}`; `:g!` and [`:v`](../reference/ex-commands.md#vglobal) run it
on every line that doesn't. The range defaults to the whole buffer. With no
command, the matching lines are printed.

```
:g/TODO/d               delete every line containing TODO
:v/\S/d                 delete every blank line
:g/^/m0                 reverse the buffer
:g/error/normal A;      append ";" to every line containing "error"
:g/^#/s/foo/bar/g       substitute on comment lines only
```

bemtvi marks the matching lines first and then runs the command on each, so a
command that deletes or moves lines does not upset which lines are visited. The
whole `:g` is one undo step. A `:g` inside a `:g` fails with
`E147: Cannot do :global recursive`. An empty pattern reuses the last one, and
the pattern becomes the last search pattern afterwards.

## Searching files

[`:vimgrep`](../reference/ex-commands.md#vimgrep) searches files with the same
pattern dialect and puts the matches in the quickfix list; `:lvimgrep` uses the
window's location list. `:grep` runs an external program instead. See
[Quickfix and location lists](lists.md).
