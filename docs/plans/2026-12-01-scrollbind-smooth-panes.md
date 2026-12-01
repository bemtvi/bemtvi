# Smooth scrolling in synced panes: per-window slides and a native `'scrollbind'`

**Status:** plan (2026-12-01). Nothing started.

**Goal.** The panes of bemtvi-git's synced views (`:GitDiff` side by side,
`:GitConflict`, later `:GitDiffSplit`) slide together when they scroll, instead of
snapping. Today they snap because each one sets `btv.wo[win].scrollanim = false`.

## Why the panes snap today

Two limits, one in the core and one in how the plugin syncs:

1. **Only the focused window can slide.** `Editor` holds one
   `pending_scroll: Option<PendingScroll>`. `finalize_scroll_gesture`
   (`crates/bemtvi-core/src/editor/mod.rs`) builds it from the focused window's
   `scroll_from` snapshot, and `View::from_editor` attaches it only to the focused
   window (`w.focused.then(|| ed.pending_scroll())` in `crates/bemtvi-core/src/view.rs`).
   The wire format already has a `scroll` field on every `WindowView`, but the core
   only ever fills one.
2. **The other panes follow a tick late, from Lua.** `bemtvi-git/sync.lua` copies a
   scroll in a `WinScrolled` handler, which fires after the tick that scrolled, and
   moves the other panes with `btv.win.set_topline` / `set_leftcol`. Those are plain
   stashed-state writes with no slide. With animation on, the focused pane eases over
   up to `'scrollanimduration'` while the others have already jumped, so rows don't
   line up mid-slide. The echo bookkeeping in `sync.lua` (dropping the `WinScrolled`
   a copied scroll fires back) exists for the same reason: the copy happens after
   the fact.

The clients match the core: `bemtvi_view::arm_scroll` reads the gesture off
`view.focused()` only, and the TUI (`anim: Option<ScrollAnim>` in
`crates/bemtvi-tui/src/lib.rs`), the GPU client (`scroll: Option<ScrollAnim>` in
`crates/bemtvi-gpu/src/client.rs`) and the web client (`let scrollAnim = null` in
`crates/bemtvi-edithost/web/index.html`) each hold one slide.

A Lua-side fix can't work: the follower moves a tick after the leader's frame went
out, so its slide would start late. Moving bound windows together has to happen in
the core, in the same tick, so one redraw carries every pane's slide and the client
arms them all at the same instant.

## Design

### Per-window slides

- `pending_scroll: Option<PendingScroll>` becomes a small map keyed by `WindowId`
  (the focused window's entry is the one every existing call site writes). A
  `PendingScroll` gains nothing else; each window's band is projected from its own
  `top`/`cursor`/`leftcol`.
- `View::from_editor` looks the window's entry up instead of testing `w.focused`.
  The band projection there reads `ed.cursor` for the selection head; for a
  non-focused window it uses `w.cursor` and no selection (an inactive window paints
  no selection today either: `render_rows` returns the bare skeleton when
  `!focused`).
- `view()` clears the whole map after projecting ("animate exactly once", as now).
- Anything that clears `pending_scroll` today (a buffer/tab/window switch, a dock
  operation) clears the map.

### `'scrollbind'`

vim's option, window-local, default off. When a window's viewport moves, every
other `'scrollbind'` window **in the same tab** moves by the same amount, vim's
rule: the same line delta vertically, the same column delta horizontally (vim gates
horizontal binding behind `'scrollopt'`'s `hor`; bemtvi binds both axes and has no
`'scrollopt'`, since its only user wants both. Adding `'scrollopt'` later is
additive). Each follower is clamped to its own buffer, so binding windows that
started at different tops keeps their offset, as in vim.

- **Where it propagates.** One core function, `sync_scrollbind(leader, d_top,
  d_leftcol)`, called from the points that already know a viewport moved:
  `finalize_scroll_gesture` (keys, Lua-driven gestures via
  `begin/end_scroll_gesture`), the wheel paths in `editor/mouse.rs` (both the
  focused and the inactive-window branch, so a wheel over the *other* pane drives
  the leader), and `set_window_topline` / `set_window_leftcol`. Propagation is not
  re-entrant: followers moved by it don't propagate.
- **Small moves too.** A one-line move doesn't slide, but it still has to propagate
  (holding `j` at the edge must keep the panes together). So propagation runs on
  every move, and only the slide is subject to the existing more-than-one-line rule.
- **Followers slide with the leader.** When the leader gets a `PendingScroll`, each
  follower that moved gets one too, with the **leader's `duration_ms`**, so all
  panes ease over the same curve and settle on the same frame. When the leader has
  `'scrollanim'` off, so do the followers.
- **The cursor.** A follower's cursor is pulled into its new view the way an
  inactive window's wheel scroll does today (`keep_cursor_in_scroll_margin` on the
  stashed state; left alone in a modeless session).
- `WinScrolled` still fires for every window that moved, followers included.

Wired through the usual window-option touchpoints (see the "adding a window option"
checklist): `options.rs::canonical()` and the `apply_set_*` arm, the guard test
`every_known_option_is_wired_not_silent`, the `btv.wo` mirror, `:set scrollbind?`.
No client needs to know the option.

### Clients: one slide per window

- `arm_scroll` becomes per window: it walks every window in the redraw, arms a
  slide for each one carrying `scroll` (all with **one** `Instant` taken per redraw,
  so panes armed together stay in lockstep), and keeps a window's in-flight slide
  only while that window's own `repaints_destination` holds. A window absent from
  the new redraw drops its slide.
- The TUI, the GPU client and the web client hold a map from window id to slide
  and paint each window from its own (each already paints the focused window from
  `ScrollAnim`; that code moves from "the focused window" to "this window's slide,
  if any"). Frame pacing keeps ticking while any slide is live.
- The cursor and relative-number gutter keep tracking the moving text in the
  focused pane, as now; an unfocused pane draws no cursor.

## Phases

Each phase ends with fmt, clippy, `cargo test --workspace` (to a file, not piped)
and a commit, then a pause for review.

### Phase 1: per-window slides in the core

- The `pending_scroll` map and per-window band projection described above.
- Visible change: a wheel scroll over an **unfocused** window now emits a `scroll`
  descriptor for that window (today its `else` branch in `wheel_scroll_vertical`
  moves the stashed top with no slide). This gives the phase a behavior to test
  and is consistent with "genuine viewport jumps animate".
- Tests (`crates/bemtvi-server/tests/editing/rendering.rs`, beside the existing
  `scroll_after` cases): a wheel over the unfocused split carries `scroll` on that
  window and not on the focused one; the focused window's existing slide tests stay
  green unchanged; `noscrollanim` on the unfocused window suppresses its slide.

### Phase 2: clients slide every window that has a gesture

- `bemtvi-view::arm_scroll` per window, then the TUI, GPU and web clients.
- Tests: `bemtvi-gpu/tests/scroll_band.rs` and the TUI's render driver get a
  two-window redraw with two gestures and assert both bands advance at the same
  progress; a scroll-less redraw that moves one window interrupts that window's
  slide only. Web: a `verify-*.mjs` check that the unfocused pane's wheel scroll
  slides (in-flight frame differs from both endpoints).

### Phase 3: `'scrollbind'`

- The option, `sync_scrollbind`, and follower slides as designed.
- Tests: two bound vsplits, `<C-d>` in one moves both by the same delta and the
  redraw carries a `scroll` on both with equal `duration_ms`; `j` at the edge moves
  both by one line with no slide; a wheel over the unfocused bound pane moves the
  focused one; a shorter buffer clamps its follower; unbound windows don't move;
  windows in another tab don't move; `btv.win.set_topline` on a bound window moves
  its partners; `'scrollanim'` off on the leader means no follower slide. Mutation
  check: disable the propagation call and watch the multi-window cases fail.
- Daemon: one case in `--test daemon_edit` (bound panes over the daemon), and the
  `--no-default-features` build stays green. The feature is core-side, so this is a
  check, not new plumbing.
- Docs: `docs/features/smooth-scrolling.md` gains a `'scrollbind'` section (regenerate
  the book). Example: a new section in `examples/smooth-scroll/init.lua` (two bound
  splits of `sample.txt`, *type `<C-d>` / see both slide*) plus a case in its spec.

### Phase 4: bemtvi-git uses it

In `~/work/bemtvi-plugins/bemtvi-git`:

- `:GitDiff` (side by side) and `:GitConflict` set `btv.wo[win].scrollbind = true` on
  their panes and stop forcing `scrollanim` off.
- `sync.lua` loses its `WinScrolled` handler and the echo bookkeeping; the
  `CursorMoved` half stays (cursor binding is out of scope here; vim's
  `'cursorbind'` would be the native follow-up).
- The specs that assert pane alignment after a scroll keep passing; add one that
  asserts both panes carry a slide after `<C-d>`.
- Needs a core release with `'scrollbind'` before the plugin can depend on it.
  Tagging and pinning come last, once the user says it's done.

### Later: `:GitDiffSplit`

Its two panes aren't row for row: the left is the user's buffer with `virt_lines`
fillers, the right a `btv.view` of the base, and `split.lua` maps between them
(`top_row_of`, `rest_for`). Equal line deltas would drift as soon as a filler
scrolls past. Options, to settle when this phase is picked up:

- **Bind by screen row.** Followers move by the same number of *screen rows*
  (counting `virt_lines` and wrapped rows) rather than buffer lines. The fillers
  are there to make the two panes' screen rows line up, so this would keep them
  aligned without the plugin's mapping. It needs a sub-line top (vim's `topfill`:
  a view can start partway through a line's `virt_lines`), which the core doesn't
  model today.
- **Keep it snapping.** Leave `:GitDiffSplit` on its Lua sync with `scrollanim` off.

Until then `:GitDiffSplit` keeps its current behavior.

## Out of scope

- `'cursorbind'` (the plugin keeps its cursor sync).
- `'scrollopt'` and `:syncbind`.
- Animating scrolls in other non-focused windows beyond the wheel case and bound
  followers (e.g. a Lua `set_topline` on an unbound inactive window stays a snap).
