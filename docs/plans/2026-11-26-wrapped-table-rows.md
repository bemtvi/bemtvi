# Wrapped markdown tables: replacing a line's rows

**Status:** done (2026-11-26). Core on branch `line-conceal` (`316e5052`, `9e6a4a35`),
the plugin on a branch of the same name in `bemtvi-md-table` (`48f795d`, `e8c6b12`,
`2ded162`). Three deviations from the design below:

- **A second core change.** A provider had no way to know its window's text width, and
  wasn't re-run when it changed (the viewport key was buffer, top, bot, changedtick and
  `'tabstop'`). `ctx.width` / `ctx.wrap` now come from the core at dispatch and join
  the key, so a resize or `:set number` re-fits the grid. The mirrored
  `btv.win.textoff` wasn't enough: it is the last frame's, one frame late.
- **A gridded table gets no inline padding.** The plan kept the padding for the row the
  cursor reveals; padded to the natural widths that row soft-wrapped across the window,
  with no other row drawn as typed to line up with.
- **The grid's padding is plain spaces**, whatever the fill chars: in the grid every
  space is added, and a `·` in each empty cell only cluttered it.

**Goal.** Under `'wrap'`, a markdown table wider than its window is drawn as a grid that
fits the window, with each cell's text breaking inside its own column:

```
| Queue  | Upstream             | Notes                 |
|--------|----------------------|-----------------------|
| ingest | kafka://events.prod. | replayed nightly from |
|        | example.com/ingest   | the cold archive      |
```

instead of one soft-wrapped row that runs across the whole width and breaks the grid.

## Why the plugin can't do it today

bemtvi-md-table draws its grid with **inline** `virt_text`: it only adds padding cells
between the characters already on the row, and the buffer still holds what was typed. A
grid that wraps inside columns needs each screen row to show a *slice of every cell*, so
row 1 has the head of cell 1 and then the head of cell 2. In the buffer the tail of cell 1
sits between those two heads. Inserting virtual cells can't reorder text, so the only
layout it can produce is a staircase (cell 1 wraps fully, cell 2 starts where it ends).

What the layout needs is for the line's own text rows to be **hidden** and other rows
drawn **in their place**. `virt_lines` already draws whole rows; nothing hides a line.
`conceal` is accepted on an extmark but never painted (`MARK_RENDERS` in
`prelude/decor.lua`; *known approximations*), and per-character conceal would not be
enough anyway: the replacement has more rows than the text.

## Decision: `virt_lines_replace`

A new extmark key, valid alongside `virt_lines`:

```lua
btv.buf.set_extmark(buf, ns, row, 0, {
  virt_lines = { { { "| ingest | kafka://events.prod. |", "MdTableCell" } },
                 { { "|        | example.com/ingest   |", "MdTableCell" } } },
  virt_lines_replace = true,
})
```

The mark's `virt_lines` are drawn **in place of the line's text rows** (all its soft-wrap
segments), in every window showing the buffer, **except on that window's cursor line**,
where the line's real text is drawn as usual and the replacement is not. That is how the
cursor always sits on text it can see and edit: moving onto a table row shows the row as
typed, moving off it shows the grid again. The reveal is the core's, recomputed every
frame from the window's cursor, so it costs no provider round trip and never lags a key.

Why this shape, and not a neovim-style `conceal_lines` plus separate `virt_lines`:

- **One fact, one mark.** "These rows stand for this line" is a single statement. Split
  across two keys (hide here, draw there) a plugin can publish half of it and lose the
  line, and the core would have to decide whether a hidden line's own `virt_lines` still
  draw. With one key, the replacement *is* the mark's `virt_lines`.
- **The cursor rule lives with the hiding.** A hidden line under the cursor is a bug in
  every plugin that forgets to handle it; making the exemption part of the primitive
  means no plugin can forget.
- bemtvi's extmark vocabulary follows neovim's where neovim has the concept. Neovim has
  no "replace the line with these rows" key, so this one is bemtvi's own, named in the
  `virt_lines_*` family it modifies.

Semantics in detail:

- `virt_lines_replace = true` with no (or empty) `virt_lines` fails loud. Combined with
  `virt_lines_above = true` it fails loud (the rows go *in place of* the text, not above).
- Several replace marks on one line: their rows stack in `(start, priority, id)` order,
  as stacked `virt_lines` already do.
- Other marks' `virt_lines` above/below the line still draw around the replacement.
- A closed fold wins over a replacement, as it already wins over `virt_lines`.
- The replaced line's **first** row shows the line's number in the gutter (relative
  numbers count it as one line); its continuation rows show none, like soft-wrap rows.
  The per-row overlay projections (treesitter, diagnostics, inlay hints, the line's own
  `virt_text`, signs) key on a row's buffer segment, which a replacement row does not
  have, so they do not paint on it. Highlighting is the replacement's own chunks.
- A mouse click on a replacement row moves the cursor to the replaced line (column 0),
  which reveals it.
- The geometry (scroll, `scrolloff`, `<C-e>`/`<C-y>`, the wheel) counts a replaced line
  as `len(replacement)` rows, or its wrapped text rows on the cursor line. (`H`/`M`/`L`,
  `zz`/`zt`/`zb` and `<C-d>`/`<C-f>` count buffer lines, as they already did under
  `'wrap'` and `virt_lines`; that is outside this work.) The line revealed is the
  window's drawn caret: in a modeless selection, its head, which can be a line past
  the cursor.
  A line that grows when the cursor lands on it moves what is below it; that is the
  expected cost of the reveal (render-markdown.nvim behaves the same).
- `'nowrap'` does not disable it: replacement is the mark's choice. The plugin publishes
  replace marks only under `'wrap'`.

`btv.decor.expr` spans don't gain the key in this work. A provider is the right surface
for a multi-row layout; the expression surface can follow if a use appears.

## Phases

### Phase 1: the core primitive

- `VirtDecor.virt_lines_replace` (core), parsed on both extmark legs
  (`bemtvi-lua/src/install.rs`, `ops.rs`, `bemtvi-server/src/effects.rs`), validated in
  the Lua splitter (`btv._extmark_split_opts`) with the two loud errors above.
- `Buffer::virt_lines_by_line(reveal)` returns `VirtLineRows { above, below, replace }`,
  with `replace` left empty for the `reveal` line. Every caller passes its window's
  cursor line: `RowGeom` (focused: live cursor; other windows: their own),
  `row_skeleton`, `screen_rows_between` / `cursor_band_row` (the scroll band), and the
  mouse hit-test.
- `row_skeleton` emits a replaced line as a `RowKind::Replaced { line, first }` run in
  the text slot; `RenderRow::number()` gives the first row the line number, and the
  segment the server projects overlays through stays `None`. Clients draw the row like a
  virtual row (its chunk run on the existing `virt_lines` wire array), with the number in
  the gutter: check all three clients (TUI, GPU, web) paint a row that has both.
- Tests (`bemtvi-server/tests/extmark_render.rs` and the mouse/scroll suites): the
  replacement draws instead of the wrapped text; the cursor line shows its text; moving
  the cursor swaps them in the same frame; scrolling and `scrolloff` count the replaced
  rows; a click on a replacement row lands on its line; the number gutter; an unfocused
  window reveals its own cursor line; the two loud errors; a mark deleted restores the
  text. Native and `--no-default-features` builds.
- Docs: the extmark key in the `btv.buf.set_extmark` docstring and the decor provider
  doc; `known-approximations.md` unchanged (`conceal` still isn't painted).

### Phase 2: the plugin's fitted layout (bemtvi-md-table, pure functions)

In `layout.lua`, tested in `test/layout_spec.lua` without an editor:

- `layout.fit(measured, avail)` → column widths that fit `avail` cells, borders
  included. Columns at or under their fair share keep their natural width; the
  remaining space is split among the wider ones in proportion to their natural width,
  each down to a minimum (the header's longest word, capped at a small floor such as
  `3`). When even the minimums don't fit, the table is not wrapped (it draws as today).
- `layout.wrap_cell(text, width)` → the cell's lines: break at spaces, a word longer
  than the column breaks by display width (wide characters never split), alignment
  applied per line.
- `layout.grid_rows(measured, row, widths, opts)` → the screen rows of one table row as
  chunk runs (pipes, padding, cell text), and the delimiter row at the fitted widths.

### Phase 3: the plugin draws it

- When the window wraps and a table's natural width exceeds the text area (window width
  minus the gutter, read through `btv.win` for `ctx.win`), each visible row publishes a
  replace mark with its grid rows. The inline padding marks stay too: they are what the
  revealed cursor row shows.
- A table that fits draws exactly as today, so the common case does not change.
- The layout is cached per table and width, so a resize re-fits once and an edit
  re-wraps only the rows it touched (the incremental measure already finds them).
- `setup({ wrap = true })`, on by default, with `btv.g` / `btv.b` overrides like
  `align`. Highlight groups `MdTableCell` / `MdTableHeader` / `MdTableBorder` linked by
  `default` to `Normal` / `Title` / `NonText`.
- The plugin requires a bemtvi with `virt_lines_replace`. An older core rejects the key
  when the mark is published, which surfaces as a provider error rather than a silently
  wrong layout. The README states the minimum version once it's released.

### Phase 4: example, docs

- `examples/` in the plugin: a wide table, `:set wrap`, notes for resizing, moving onto
  a row, `:set nowrap`; its spec drives those keys and asserts on `t:screen()`.
- `doc/bemtvi-md-table.md` (regenerate the help file).
- Release steps (tag, version bump) only after the maintainer says it is finished.

## Limits, stated up front

- A replaced row loses the treesitter highlighting of its cell text (inline code, bold):
  it is drawn from the plugin's chunks. Carrying captures into the chunks is possible
  later through `btv.treesitter`, and isn't in this work.
- Width is measured on the raw markup (`**bold**` counts its asterisks), as today.
- A visual selection across replaced rows is not drawn on them; the selection is still
  there and the cursor line shows its part. Likewise a secondary multi-cursor on a
  replaced line isn't drawn (edits still apply there): one line per window is revealed.
- A provider's marks belong to the buffer, not the window, so a provider fitting content
  to `ctx.width` has to publish the same thing from every window: bemtvi-md-table fits
  the narrowest wrapping window on the buffer (`btv.win.text_width` gives the others').
  A `'nowrap'` window on the same buffer shows the grid too.
- A scroll animation's band reveals its destination line from the first frame, so a
  slide that starts on a revealed replaced line shows its stand-in at once.
- Search matches (`'hlsearch'`, `'incsearch'`, the `:s` preview) on a replaced line show
  only when the line is revealed.
- A provider's own publish can change a window's text width (signs, `gutter_text`), and
  with it the viewport key, so a window can be dispatched once or twice more before it
  settles. It converges; a provider must not make its gutter depend on `ctx.width`.

## Follow-up: move the plugin's settings to `btv.option.define` (done)

**Done** (2026-12-01, bemtvi-md-table `afa0714`), once the git work was on `main`: all four
settings became options (`md_table.enabled` / `.align` / `.wrap` / `.fillchars`), with
`:MdTableToggle`'s per-buffer state kept as `btv.b.md_table_enabled`. The plugin had no tagged
release, so the old variables went without a deprecation path. What was planned:

The plugin's new `wrap` setting reads `btv.g.md_table_wrap` / `btv.b[buf].md_table_wrap`,
copying the plugin's older `md_table_align` / `md_table_fillchars` variables. The
`nxvim-wt1` branch (not yet on `main`) adds plugin-defined options
(`btv.option.define`, `1bd2015c` and its review rounds), which `bemtvi-git` already uses,
and that is the right shape for a setting: type-checked writes (`btv.g.md_table_wrap = 0`
silently reads as on today), `on_change` to repaint instead of a manual `refresh()`, and a
`btv.wso` workspace override that persists.

Once both branches are on `main`:

- `md_table.wrap` (boolean) via `btv.option.define`, `setup({ wrap = … })` feeding its
  `default` and `on_change` repainting, as `bemtvi-git`'s `setup` does. Drop
  `btv.g.md_table_wrap` and `btv.b.md_table_wrap` (never released, so nothing breaks;
  plugin options have no per-buffer value, and none was asked for).
- Decide separately, since it breaks existing configs: `btv.g.md_table_align` →
  `md_table.align` (the per-buffer `btv.b.md_table_align` behind `:MdTableToggle` is
  buffer state and can stay), and `md_table_fillchars` → a string option `md_table.fillchars`
  (losing its per-buffer layer).
