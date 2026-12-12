# `'cmdheight'=0`: hide the command row while it is idle

**Status:** done (2026-12-11), all five phases. Branch `cmdheight-zero`.

**Goal.** `:set cmdheight=0` gives the windows the screen row the command line
normally keeps. The row comes back while something needs it: a `:` / `/` / `?`
command line, a `btv.ui.input` prompt, a message. It is drawn over the bottom screen
row instead of re-laying out the windows, so the buffer never jumps when you press
`:` or a message arrives (except at `'laststatus'` 0/1, when the cursor sits on the
bottom text row the line covers: the view then moves up one line). A plain message fades after 5 seconds; an error stays until
the next key. The two things the idle row used to carry, the `'showcmd'` corner and
`recording @a`, move to the status line through a new `showcmd` segment (`macro`
already exists), and the built-in status line shows both while `cmdheight` is `0`.

`'cmdheight'` takes `0` or `1`. vim's taller command areas (`2` and up) have nothing
to show in bemtvi: there is no multi-line message area, no hit-enter prompt and no
`'more'`.

## Where the row lives today

The core never sees the command row. Every client cuts it off before it reports its
size: the TUI's `CHROME_ROWS = 1` (`crates/bemtvi-tui/src/lib.rs`), the GPU client's
`total_rows - 1` (`crates/bemtvi-gpu/src/client.rs`, `render.rs`), and the web
client's row below the grid. `Editor::resize(width, height)` receives the windows
area only, and `Editor::height` is that area.

## Model

- **Clients keep reporting the same height.** The reported height stays "the screen
  minus one command row", and the core adds the row back itself when `cmdheight` is
  `0`: `Editor::resize` remembers the client's height and lays the windows out over
  `client_height + 1` rows. `Editor::view` resizes every frame, so a change of the
  option (`:set`, `btv.o`, a workspace overlay) takes effect on the next frame with
  no resize round trip between client and server.
- **The core projects two fields.** `cmdheight` (`0`/`1`) tells a client whether to
  reserve the bottom row. `cmdline_shown` tells it whether to paint the bar this
  frame: always at `1`; at `0` only in command mode or while a message is up. The
  server computes `cmdline_shown` in `redraw`, after it has settled which message
  the frame carries. A client that gets neither (an older server) keeps today's
  layout.
- **At `cmdheight=0` the bar shows only real messages.** The idle-row placeholders
  (`-- TERMINAL --` with its exit hint, `recording @a`), the under-cursor diagnostic,
  the `'showcmd'` corner and the hidden-dock chips are left off the bar, because
  each would bring it up for something that isn't a message. `recording @a` and
  showcmd go to the status line (the focused window's, or the last tiled window's
  with one when focus has none). The mode segment already says `TERMINAL`. With no
  status line drawn anywhere, `recording @a` stays on the row
  (`Editor::idle_row_placeholder`); the terminal hint never shows at `0`, as it
  would cover the PTY's last row. A hidden dock comes back with its toggle key or
  command (no chip at `0`).
- **Message lifetime.** At `cmdheight=0` each typed key (both typed paths:
  `process_key` and the typed typeahead of `drain_feedkeys`) and each mouse press
  dismisses the message before it runs, except a pending prompt and except while a
  command line covers the message. That covers errors, so they stay until you act.
  A plain message (not an error, a `W###:` warning or a prompt:
  `Editor::message_is_sticky`) is also cleared 5 seconds after it appears, by an
  editor-owned one-shot timer on the timer wheel both server builds share (the
  native run loop and the wasm Worker's `fire_due_timers`, like the picker
  spinner). Each arm takes its own id in `MSG_TIMEOUT_TIMER_ID..+MSG_TIMEOUT_IDS`,
  so a stale wake can't clear a later message. The timer is keyed by a core message
  sequence number that `echo` bumps, so echoing the same text again restarts the 5
  seconds; it isn't armed while a command line covers the message.
  `ServerInit::message_timeout_ms` shortens it for tests.
- **Clicks.** A press on the shown row lands on it (with the rest of that gesture),
  not on the window row under it, unless a popup is drawn there.
- **The covered row.** A window with no status line under it reaches the frame's
  last row; while the command line covers that row, `Editor::text_height` leaves
  it out (`Editor::cmdline_covers_focused_text`), so `ensure_visible` and every
  scroll path agree on where the bottom is. A terminal's PTY keeps the full height
  (`full_text_height`), so a message coming and going doesn't resize it.
- **The wildmenu.** It anchors above the command row. At `0` that row is the last
  windows row, so the core's `cmdline_row()` (used by the menu hit-test) is
  `height - 1` instead of `height`, and the clients anchor to the overlay row.

## Phases

One commit per phase.

### Phase 1: core option, layout, wire fields and message lifetime

- `'cmdheight'` / `'ch'` in the option registry (global, number). `:set` and the
  `btv.o` / `vim.o` bridge share `set_global_option_num`. Out of range is rejected
  (`E487` below 0, `E474` above 1). `btv.o.cmdheight` reads the real value, through
  the global-option mirror instead of the fixed `1` in `state.lua`.
- `Editor::resize` keeps `client_height` and adds the row at `0`; add
  `Editor::cmdline_row()`, used by the wildmenu hit-test.
- The core View carries `cmdheight`. At `0` it drops the idle placeholders from
  the bar. The server's redraw adds `cmdheight` and `cmdline_shown` to
  the wire map, leaves out the under-cursor diagnostic and showcmd at `0`, and arms
  or stops the message timer. `bemtvi-view` parses both fields (defaults `1` /
  `true`).
- Per-key dismissal in `process_key`.
- Tests (`bemtvi-server`): option round trip and range errors, window height grows
  by one and shrinks back, `cmdline_shown` across idle / `:` / message / error,
  placeholders and diagnostic absent at `0`, the timeout clears a message (env
  override) and leaves an error alone, a key clears an error.

### Phase 2: the `showcmd` status line segment

- `StatuslineCtx` gains `showcmd`, filled by the server for the focused window only
  (vim draws one showcmd, and a segment in every split's status line would repeat
  it), with the same composed string the bar uses (core pending keys plus the
  matcher's pending mapped prefix, capped at 10 columns).
- A new built-in segment, `showcmd`, in `is_builtin_segment` and `builtin_segment`.
- The built-in default status line shows showcmd and `recording @a` on its right
  while `cmdheight` is `0`.
- Tests: the segment shows `2d` and a withheld mapped prefix, `%S` shows `"a`, only the
  focused window's status line carries it, the default status line shows showcmd
  and recording at `0` and not at `1`.

### Phase 3: TUI

- The layout reserves the command row only at `cmdheight=1`. At `0` the windows fill
  the frame, and the bar (prompt, message, cursor) is painted over the last row when
  `cmdline_shown`. The wildmenu and the editor-relative menu / float bases follow.
- Paint tests (`bemtvi-tui/tests`): the last row shows window content while idle,
  the command line and messages paint over it, the cursor goes to the bar in
  command mode.

### Phase 4: GPU and web clients

- GPU: the same rule in `client.rs` (the windows area the hit-test sees) and
  `render.rs` (`cmd_row`, the mid band, `build_cmdline`, the wildmenu anchor).
- Web: `index.html` stops reserving the row at `0` and draws the bar as an overlay;
  `verify-cmdheight.mjs` drives it in headless Chromium.
- Tests: the shared `View::cmdline_layout` (the GPU frame itself needs a GPU, so
  it has no paint test), plus the Playwright check.

### Phase 5: the example

- `examples/cmdheight/` (`init.lua`, `sample.txt`, `test/cmdheight_spec.lua`) run
  through `--test-plugin`, with a new `t:cmdline_shown()` view so a spec can tell
  the hidden row from an idle one.
- The reference and manual pages landed with phases 1 and 2 (the book's option
  guard fails on an undocumented option), with `:help` regenerated each time.

## Notes from the implementation

- `btv.test`'s keyboard (`t:feed`) feeds typed keys through `drain_feedkeys`, not
  `process_key`, so the per-key dismissal lives in one helper both paths call. A
  key a plugin feeds (untyped) leaves the message alone.
- `:echo`, a `:set` readout and the search pattern set the message line without
  `echo()`; they go through `Editor::show_message`, which bumps the sequence
  number, so repeating one restarts the timeout.
- The `:s///c` question is a prompt (`Editor::message_is_prompt`) and never times
  out.
- The GPU frame is not checked by eye: it needs a GPU and the GUI window can't be
  captured from the agent's environment. Its layout decision is the shared, tested
  `View::cmdline_layout`.

## Review rounds

Three rounds of independent review followed the five phases; each round's fixes are
one commit (`fix(cmdheight): review round N`). Round 1: the prompt erased by a
peek key, the stale-wake timer race, clicks falling through the shown row, GPU
paint order, the TUI cursor under a message, `recording @a` in every split, and
showcmd computed three times a frame. Round 2: messages hidden behind an open
command line, numbered warnings timing out, the `laststatus=0` covered row and
lost `recording @a`, the swallowed press's release, popups over the shown row, and
the test hook moved from an env var to `ServerInit`. Round 3 (a cold
read, a perf and security recheck, and a differential run of `cmdheight=1` against
`main`, which found no unintended change beyond `cmdheight=2` now failing loud):
`<C-y>`/the wheel stuck at a covered row (the covered-row rule moved into
`text_height`), the terminal hint covering a PTY's last row, showcmd doubled at
`'laststatus'` 3 with a dock of its own status lines, and `<silent>` restoring a
message without its error flag.
