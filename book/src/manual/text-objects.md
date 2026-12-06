# Text objects

A text object names a piece of text around the cursor: a word, a sentence, the
inside of a pair of quotes, a function. You type one after an operator, as in
`diw` (delete the word) or `ci"` (change inside the quotes), or in Visual mode,
as in `vap` (select the paragraph). This chapter lists every text object bemtvi
has, including the ones that read the syntax tree. Operators are in
[Changing text](changing.md) and Visual mode in
[Visual and Select mode](visual.md).

## Inner and around

Every object starts with `i` or `a`:

- `i` (inner) takes the object alone: `iw` is the word, `i(` is what is between
  the parentheses.
- `a` (around) takes the object and what surrounds it: `aw` is the word plus the
  blanks next to it, `a(` includes the parentheses.

The cursor can be anywhere in the object. `diw` deletes the whole word whether
the cursor is on its first letter or its last.

## Objects in Visual mode

In Visual mode an object selects the text. If you are already selecting more
than one character, the object extends the selection instead: `viwiw` selects a
word and then the blank after it, and `vi(i(` grows from the inside of one pair of
parentheses to the inside of the pair around it. `vip` switches to linewise
Visual, because a paragraph is made of whole lines.

## Words

| Object | Selects |
| --- | --- |
| `iw` | the word under the cursor |
| `aw` | the word and the blanks after it (or before it, at the end of a line) |
| `iW` | the WORD under the cursor |
| `aW` | the WORD and the blanks after it (or before it) |

Words and WORDs are defined in [Moving around](moving.md#words): a word is a run
of letters, digits and underscores, or a run of other non-blank characters; a
WORD is any run of non-blank characters.

On blanks, `iw` takes the blanks and `aw` takes the blanks and the word after
them. With a count, `iw` counts the blank runs as words too: on `foo bar.baz`,
`d3iw` deletes `foo`, the space and `bar`, leaving `.baz`. `3daw` deletes three
words with their blanks.

## Sentences and paragraphs

| Object | Selects |
| --- | --- |
| `is` | the sentence under the cursor |
| `as` | the sentence and the blanks after it |
| `ip` | the paragraph under the cursor, linewise |
| `ap` | the paragraph and the empty lines after it, linewise |

Sentences and paragraphs are defined in
[Moving around](moving.md#sentences-and-paragraphs). On an empty line, `ip`
takes the run of empty lines and `ap` takes them plus the paragraph after. On
the last paragraph of the buffer, with no empty lines after it, `ap` takes the
empty lines before it instead. A count takes that many paragraphs: `d2ap`
deletes two.

## Quotes

| Object | Selects |
| --- | --- |
| `i"` `i'` `` i` `` | the text between the quotes |
| `a"` `a'` `` a` `` | the quotes, the text between them and the blanks after them |
| `2i"` `2i'` `` 2i` `` | the quotes and the text, without the blanks |

A quoted string has to start and end on the same line. A backslash escapes a
quote, so in `"esc\"aped"` the string is the whole of `esc\"aped`. If the cursor
is before the first quote on the line, the object takes the first quoted string
after it: `ci"` at the start of `x = "hello"` changes `hello`.

## Brackets

| Object | Also typed as | Selects |
| --- | --- | --- |
| `i(` | `i)`, `ib` | the text inside `( )` |
| `a(` | `a)`, `ab` | the text and the parentheses |
| `i{` | `i}`, `iB` | the text inside `{ }` |
| `a{` | `a}`, `aB` | the text and the braces |
| `i[` | `i]` | the text inside `[ ]` |
| `a[` | `a]` | the text and the brackets |
| `i<` | `i>` | the text inside `< >` |
| `a<` | `a>` | the text and the angle brackets |

The pair can span lines. When the brackets sit on their own lines, `i{` takes the
lines between them, so `di{` on a function body empties the body and keeps the
`{` and `}` lines. The cursor can be on a bracket itself. A count reaches out to
an enclosing pair: on `b` in `f(a, (b, c))`, `di(` empties `(b, c)` and `d2i(`
empties the outer parentheses. If the cursor is not inside a pair of the kind
you named, nothing happens.

## Tree-sitter objects

These objects select by the syntax tree of the buffer's language, so they work
however the code is bracketed or spaced:

| Object | Selects |
| --- | --- |
| `if` | the body of the function around the cursor |
| `af` | the whole function, signature included |
| `ia` | the argument or parameter under the cursor |
| `aa` | the argument and its separating comma |
| `ic` | the inside of the comment under the cursor |
| `ac` | the whole comment |
| `it` | the inside of the type around the cursor (struct, enum, class, impl) |
| `at` | the whole type definition |

`it` and `at` are the **type** object here, not vim's HTML tag object. bemtvi
has no tag objects.

A count reaches an enclosing scope: inside a closure nested in a function, `vif`
takes the closure's body and `v2if` the function's. Put the count after `v` or
after the operator (`d2if`). Repeating the object in Visual mode (`vifif`) does
not grow the selection; use a count.

What counts as a function, argument, comment or type comes from the language's
`textobjects.scm` query, from the captures `@function.inner` / `@function.outer`,
`@parameter.inner` / `@parameter.outer`, `@comment.inner` / `@comment.outer` and
`@class.inner` / `@class.outer`. `:TSInstall {language}` installs the grammar and
its queries together; see [Installing tree-sitter grammars](treesitter-install.md).

Without a grammar, or when the cursor is not inside such a node, the object
selects nothing and the operator does nothing. There is no error message.

To change what a query captures, add a file under `after/queries/{language}/`
in your config directory that starts with `;; extends`: its patterns are added
to the installed query instead of replacing it. The
[treesitter-textobjects example](https://github.com/bemtvi/bemtvi/blob/main/examples/treesitter-textobjects)
adds Rust closures to `if` / `af` this way.

### Your own objects

[`btv.textobject.map()`](../api/btv.textobject.md) binds a two-key object to any
capture a `textobjects.scm` query defines. Most queries also capture loops,
calls, returns and conditionals:

```lua
btv.textobject.map({
  il = "@loop.inner",  al = "@loop.outer",   -- vil, dal
  ik = "@call.inner",  ak = "@call.outer",   -- vik, dak
})
```

The first key must be `i` or `a`. The capture name is used as written, so a
query that uses Helix's `.inside` / `.around` names works too. Mapping one of the
built-in keys (`if`, `af`, …) replaces it, and `btv.textobject.unmap("if")`
restores it.
