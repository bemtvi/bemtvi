# `'displaymotion'` scrolling: `<C-e>`/`<C-y>` by screen row inside wrapped lines

**Status:** done (2026-12-03), all four phases and three review rounds. Branch
`displaymotion-scroll`.

**Goal.** With `'displaymotion'` on and `'wrap'` on, `<C-e>`/`<C-y>` (and the page
scrolls and the wheel) scroll the view
one *screen row* at a time, including the continuation rows of a wrapped line, so the
top of the window can start partway through a long paragraph. This is what vim's
`'smoothscroll'` does (Vim 9.0.0640+, Neovim 0.10+). bemtvi puts it on the same
window-local option that already makes `j`/`k` step display rows (`gj`/`gk`), so a
single switch turns on display-row movement for both the cursor and the view.

## Why it needs a core change

The viewport's top is a buffer line: `Window::top` / `Editor::top` (`usize`), and
`RowGeom` (`crates/bemtvi-core/src/editor/rows.rs`) measures every scroll bound
(`band`, `top_for_bottom`, `top_for_row_above`, `park`) as the first row of some
line. A wrapped line can be off screen entirely or on screen from its first row, but
nothing can show it starting at its second row. Today `<C-e>` on a 6-row paragraph
at the top jumps all 6 rows at once (`scroll_view_line` steps `top` to the next
line).

`docs/plans/2026-12-01-scrollbind-smooth-panes.md` names the same gap from the other
side (it needs vim's `topfill`, a top that starts partway through a line's
`virt_lines`). The model below is meant to serve both.

## Model

Add a sub-line offset to the viewport, `top_row: usize`: how many of the `top`
line's screen rows are scrolled off above the window (vim's `w_skipcol`, counted in
rows instead of columns). The viewport becomes the pair `(top, top_row)`.

- `top_row` is always `< line_total_rows(top)` and is 0 under `nowrap`, for a
  closed fold, and whenever `'displaymotion'` is off. Any code that sets `top`
  directly (`gg`, `zt`, a jump, `btv.win.set_topline`, a session restore) resets
  it to 0, so the old line-only paths stay correct without knowing it exists.
- Only `<C-e>`/`<C-y>` (and the ensure-visible clamp that follows them) ever make
  it non-zero.
- The cursor is never left on a hidden row. When `<C-e>` scrolls the cursor's row
  off the top, it moves to the first visible row at its wanted display column, as
  vim does (`'scrolloff'` still applies, counted in rows).
- vim draws `<<<` over the first cells of a partial top line so it doesn't pass for
  the start of the line. bemtvi does the same (styled `NonText`), and also draws the
  `'showbreak'` marker there when one is set.

## Phases

Each phase is committed separately and paused for review.

### Phase 1: the sub-line top in the core and the frame

- `Window`/`Editor` get `top_row`; the window stash/restore that carries `top`
  carries it too.
- `RowGeom`: the row walks (`band`, `top_for_bottom`, `top_for_row_above`, `park`,
  `max_scroll_top`) take and return `(line, row)`. With `top_row == 0` everywhere,
  every result must equal today's. The existing scroll and `scrolloff` suites are
  the regression guard.
- `ensure_visible` clamps the pair. A cursor above the visible part of `top`
  pulls `top_row` back to the cursor's own row, or to 0.
- `view.rs` `render_rows` skips the first `top_row` rows of `top` and draws the
  `<<<` marker. `top_line` on the wire stays the line number.
- Server-side mouse hit-testing (`mouse.rs` `hit_test`) maps screen rows through
  the same offset, so a click on the partial line lands on the row it shows.
- The ensure-visible clamp is row-exact under the option, so `j`/`k` already
  produce a partial top: `j` past the bottom of a line taller than the window
  scrolls one row (it used to leave the cursor off screen), and the view can open
  partway through the line above. That is what this phase's tests drive.
- Until Phase 3 a scroll under the option snaps instead of sliding, since the
  slide is laid out from whole lines.

*As built:* the offset lives on `Window` as `top_skip: Option<TopSkip>`, a
`{ buffer, line, rows }` that applies only while the window's top is still that
line of that buffer (`Window::skip_at`). Any code that moves `top` elsewhere
leaves it behind, so the 33 stash/restore sites didn't change.

### Phase 2: `<C-e>` / `<C-y>`, the page scrolls and the wheel by screen row

- `scroll_view_line` steps one row when `'displaymotion'` and `'wrap'` are on,
  and steps the whole line (today's behaviour) otherwise. A count steps that many
  rows. A closed fold is still one row.
- `scroll_by` (`<C-d>`/`<C-u>`/`<C-f>`/`<C-b>`) moves the view and the cursor by
  rows instead of lines under the option, and the wheel's viewport scroll takes the
  same row step.
- `keep_cursor_in_scroll_margin` parks the cursor by row, at its display column,
  on the same `DisplayKeep` column memory that `j`/`k` now use.
- Tests in `tests/editing/rendering.rs`: `<C-e>` through a 3-row line walks
  `t:screen()` one row at a time; `<C-y>` back; the cursor is pulled to the first
  visible row; `'scrolloff'` keeps its margin in rows; off, `<C-e>` still steps
  whole lines.
- The `examples/word-wrap` note and spec gain the scroll.

*As built:* the scrolls step a viewport position `(top, skip)` a screen row at a
time (`RowGeom::pos_down` / `pos_up` / `step_pos`, a closed fold one row) and
park a cursor the scroll left inside the margin with `RowGeom::park_pos`, which
walks cursor rows inward from the cursor until the row's band holds the view.
The focused window lands the parked cursor through the same
`display_want` / `display_landing` pair `j`/`k` use, so it keeps its display
column. A window you are not in keeps no `curswant`, so it keeps its byte offset
into the row (`RowGeom::land_col`). `<C-e>` and the wheel stop with the buffer's
last row `'scrolloff'` rows below the top (`max_scroll_pos`). The page scrolls
stop with that row at the top, and move the cursor as many display rows as the
view moved (the whole count at the buffer's edge, where the view can't move).

### Phase 3: the slide, and every world

- `PendingScroll` gets `from_row`/`to_row` next to `from_top`/`to_top`, and the
  scroll band in `view.rs` starts at the offset row, so a one-row `<C-e>` slides
  one row instead of snapping. Client `bemtvi-view/src/anim.rs` reads the
  destination top off the band's first row number. That number is ambiguous once
  two band rows carry the same line, so the wire grows a `top_row`. The TUI, the
  GUI and `bemtvi-edithost/web/index.html` all read it.
- Verify over `--connect-daemon` and the wasm edit-host (`verify-*.mjs`): the
  viewport is core-side, so this should need no daemon work. It is checked rather
  than assumed.

*As built, and where it differs:* the gesture snapshot is a `ScrollFrom` struct
that also carries the partial-top rows and the cursor's wrap row. `PendingScroll`
gains `from_skip`/`to_skip` and `from_cursor_seg`/`to_cursor_seg`. Under the
option the slide's travel, its cap and its duration count screen rows
(`RowGeom::rows_between`), so a one-row `<C-e>` stays crisp like a one-line one.
The band is still laid out from whole lines. An end with a partial top is that
many rows further into it, and a cursor on a later wrap row of its line is that
many rows further down, so the cursor slides within a tall line too.

**The wire did not grow a `top_row`.** The client only needs to tell a partial
top from a whole one with the same top line, and the band already carries the
per-row `continuation` flag: a partial top starts on a continuation row. So
`repaints_destination` (`bemtvi-view/src/anim.rs`, shared by the TUI and the
GUI) and its copy in `web/index.html` compare that flag at the settle row as
well as the line number. A partial top that opens inside a line's
`virt_lines`-above rows is still ambiguous (those rows are not continuations).
At worst a repaint cuts that slide short.

Checked in every world: the core suites (the daemon suites included), the
`--no-default-features` build, and `web/verify-displaymotion-scroll.mjs` against
a rebuilt wasm edit-host. That script fails with the Phase 1 snap put back.

### Phase 4: the edges

- `btv.win.get_view`/`set_view` (the `winsaveview` shape) carry `skiprow`.
  `WinScrolled` fires on a `top_row` change. Shada/session layout restore keeps
  `top_row` or resets it to 0 (decide in review; resetting is the simpler
  choice).
- The `<<<` marker over a partial top row (moved here from Phase 1: the row text
  still carries raw tabs and inline cells at that stage, so overwriting its first
  three cells is not a plain string edit). Until then a partial top row reads as
  the continuation row it is: no line number, and the `'showbreak'` marker if set.
- `H`/`M`/`L` count buffer lines from `top` (wrap rows are not counted, before or
  after this work); with a skipped top, `H` lands on the top line's first,
  hidden row and the view scrolls back to it. Make them land on visible rows.
- Docs: the option's docstring, `architecture.md`, `known-approximations.md`.

*As built:* the view surface is `btv.win.saveview` / `restview` / `set_topline`
(there is no `get_view` / `set_view`). `saveview` reports vim's `skipcol` (the
start column of the first row shown, previously always 0) and bemtvi's `skiprow`.
`set_topline(win, topline, skiprow)` and `restview{ skiprow = }` set one, and a
window without the option ignores it. `WinScrolled`'s snapshot is
`(topline, skipped rows)`. The review decided restores reset to the whole line.
Sessions and shada never stored a skip, and a buffer switch back can't revive
one: while the other buffer is shown, every frame's visibility pass replaces or
clears the window's skip. A test guards that. The `<<<` is drawn in the core frame
(`mark_skipped_top`): it expands the top row's tabs from the row's start, as the
clients do, overwrites three cells and paints them `NonText` through the row's
`'showbreak'` marker span. Under the option `H`/`M`/`L` count screen rows from the
view's real top (`window_row_motion`). Without it they keep their old line
counting, which was never wrap-aware.

## Decisions (2026-12-02 review)

1. **The wheel** follows `'displaymotion'`: it scrolls by screen row, as under
   vim's `'smoothscroll'`. Phase 2.
2. **`<C-d>`/`<C-u>`/`<C-f>`/`<C-b>`** are row-exact too, all together with
   `<C-e>`/`<C-y>`, so a line taller than the window pages through its rows
   instead of skipping them. Phase 2.
3. **The name stays `'displaymotion'`** (`dmo`).

## Review rounds (2026-12-03)

### Round 1

Three independent reviews (correctness, performance, security/robustness) of
`main..displaymotion-scroll`. Each finding was checked against the code; each fix
has a test that failed before it (the performance ones are timing-bounded flood
tests, mutation-checked against each mechanism on its own).

- **Row walks were quadratic on a long line.** Every one-row step re-wrapped the
  whole line, so `500<C-e>` on a 300 KB line took 82 s (debug). Fixed in two
  layers:
  - `RowGeom` caches each line's segments for its lifetime.
  - `unicode::window_wrap_segments` memoizes the last two long lines' wraps
    (8 KiB and up). It compares the whole input, the text by equality, so a hit
    is exact. One key used to wrap the same line about six times across the
    motion, the clamp, the frame, the slide and the mirror.
- **The end-of-buffer cap wrapped the last line on every key**, wherever the
  cursor was. `RowGeom::end_cap` / `scroll_limit` now measure it only when a walk
  from the given position can reach the end. The page scrolls and `H`/`M`/`L`
  no longer need it at all.
- **`park_pos` walked from the cursor**, re-measuring a window of rows at each
  step, so `restview` to line 190000 froze for most of a minute. It now starts at
  the view's margin row and is bounded by a window.
- **The slide band carried the whole skipped part of the line**: a 3-row slide
  deep in a 1 MB line shipped 1 MB. The band now starts at the higher view's own
  `(line, skip)`.
- **Frames deep inside a huge line cost the line once per row**: 2.6 s per key
  on a 1 MB line in release. The causes:
  - the frame built and then dropped the skipped rows;
  - the server's per-row overlays (highlights, virtual text, diagnostics,
    inlay hints, `'list'`) walked each row's line from its start;
  - the drawn cursor's column and `relayout`'s cursor offset (computed even with
    no cursor-relative float) walked the cursor's line.

  Rows now carry their segment's byte range (`RenderRow::seg_bytes`, `RowSeg`).
  `LineVirtcol::from_seg`, `byte_at_virtcol_from` and
  `unprintable_positions_from` walk from a row's start. `'list'` substitutions
  are computed once per line per frame, and highlight intervals that end before
  a row are dropped before merging. Deep frames now cost about as much as frames
  at the line's start.
- **An unfocused window kept a stale skip** after its top line shrank, or its
  `'wrap'`/`'displaymotion'` went off, so it drew the wrong lines.
  `window_top_skip` now validates the skip at read time for every reader.
- **With several cursors, `gj` (option off) and `j` (on) handed each cursor the
  previous one's column.** Each now takes its own, as on `main`.
- **`zt`/`zz`/`zb` kept a partial top.** They now open on the whole line.
- **`set_topline` accepted a NaN, negative or fractional `skiprow`.** It now
  fails loud.
- **Skipped:** the window mirror computes `skipcol` per push. It is now O(1),
  read from the cached segment. `<CR>` (a `'\r'` char) follows the option
  through the existing `classify_motion` mapping, which predates this branch.

### Round 2

Three fresh reviews of the branch, focused on round 1's changes to shared code. A
differential run confirmed that, off the option, every overlay paints exactly as
before round 1. Each fix below has a test that failed first.

- **Three regressions from round 1:**
  - A window in a background tab read `skiprow` 0, and coming back fired
    `WinScrolled`. `window_row_geom` now finds the window in any tab.
  - The "can reach the end" test counted the last line's `virt_lines` below as
    distance. That let the unfocused-window wheel scroll the last line off the
    top, and let `G` honor `'scrolloff'` into the virtual rows. It now asks
    whether the walk reaches the last *line*.
  - `park_pos` overshot one row when its edge start was already past the band.
- **`'list'` on a huge line walked it three times per frame** (1.2 s at 10 MB).
  `unicode::list_subs_in` works out one row's bytes, replaying only the run of
  blanks the row starts in. The core calls it per visible row, the server per
  row, and `ListMemo` is gone. Its `eol` cell is also measured from the row's
  start.
- **The wrap memo moved into the buffer** (`Buffer::line_wrap_rows`), keyed on
  exact content compared against the rope in place.
  - A hit no longer copies the line out first, which was 32 full-line copies per
    key on 10 MB, and the rows it returns are shared (`Rc<[WrapSeg]>`).
  - It holds 8 lines and at most 64 MB of text, and skips lines over 32 MB. That
    stops three windows on three long lines from evicting one another on every
    frame (1.6 s per key), and stops the memo amplifying memory.
  - `buffer.changedtick` can't key it, because `Buffer::text` is public.
- **Each deep row copied its line's whole prefix**, once per row per pass.
  `RowSeg::text_in` serves a long line's rows from one copy per projection pass.
- **Smaller fixes:**
  - The geometry cache is capped by total rows (with a running count), not only
    by lines.
  - A shebang is sniffed from a 1 KiB head, not a copy of line 0 on every call
    (this predates the branch).
  - On wasm32, row counts and `skiprow` saturate instead of truncating or
    failing to convert.
- **Left alone, with the reason:**
  - A non-vertical key re-derives the column memory with `cursor_virtcol`, and
    any edit re-wraps the edited line. Both are O(line) per key with the cursor
    deep in a huge line, exactly as on `main` (which is slower overall).
  - A diagnostic ending mid-grapheme at a row's start could underline that row's
    first cell. That needs a range that splits a grapheme.

### Round 3

The final round of reviews. The correctness review checked round 2's
exactness-critical code differentially against the whole-line computations it
replaced: 100k random lines × `'listchars'` × wraps for `list_subs_in`, every
row boundary for the seeded walkers, and 3000 random edits for the buffer memo.
Everything matched except the first item below.

- **`list_subs_in` replayed the run of blanks before a row**, which was O(run) per
  row: 21 s per frame 9 MB into a 10 MB run of spaces, release. It also started
  that replay mid-grapheme after a Prepend character (U+0600 …), putting
  `multispace` glyphs out of phase. Inside a run of plain spaces every space is
  part of the run and the counter never resets, so the counter is now computed
  arithmetically from where the leading and trailing runs start. A space merged
  into a Prepend cluster is not counted. The run's start is found with a
  block-at-a-time `memcmp` scan. The fuzz is clean at 600k cases, and the frame
  is now about 100 ms.
- **Lines over 32 MB fell off a cliff.** Round 2's memo skipped them, so they were
  re-wrapped tens of times per key (21–32 s at 33 MB). A 33 MB line is back to
  about 0.6 s per key, the O(line) baseline.
- **The memo itself was reworked.** A first fix that charged rows to the memo's
  64 MB budget made thrash worse: five windows on 10 MB lines went to 8.6 s per
  key. The final form:
  - An entry holds a clone of the buffer's rope plus the line's byte range, not a
    copy of the text. The text costs nothing to keep.
  - A hit compares chunk pointers first and falls back to bytes, so it costs
    microseconds instead of a 10 MB `memcmp`, and is still exact.
  - It holds 16 lines, bounded by 256 MB of rows, and always keeps the newest.
- **`'list'` still walked blank runs per row in two places.**
  - `trailing_blank_start` is now worked out once per line per pass
    (`LineTextCache::trailing_blank_start`).
  - The leading run's end is scanned for only when that run reaches the row, and
    then from the row, a block at a time.
- **`RowSeg::text_in` copied a whole long line per pass, even at its start.** The
  cache is now a head that grows as rows further in ask for more. The diagnostics
  pass doesn't read a line with no diagnostics.
- **The continuation indent** returns 0 straight away when neither
  `'breakindent'` nor `'showbreak'` is set. Previously every short line paid a
  head read for it.
- **`line_cont_indent` copied a line out whole** whenever its 4 KiB head was all
  blank. The indent is clamped below the window width, so it now reads a head of
  `max(4096, width + 1)` bytes and nothing more.
- **Kept as is, with the reason:**
  - `byte_at_virtcol_from` answers a target at the row's own start column with
    the row's first byte. When a zero-width grapheme ends a full row, that
    differs from the whole-line walk, which lands on the previous row. The
    branch's answer is the one `gj` wants: `main` did not move down there.
  - A background tab's window is measured with its stashed rect, which can be
    stale after a resize. It is no worse than the resize itself.
  - Huge counts (`999999999<C-e>`) walk at most the buffer's rows.
