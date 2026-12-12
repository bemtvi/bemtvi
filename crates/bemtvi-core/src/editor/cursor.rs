//! Cursor placement, grapheme stepping, `curswant` column memory, and viewport
//! scrolling helpers.

use super::*;
use crate::unicode;

/// The effective `'scrolloff'` margin for a `th`-row text area: the option clamped
/// to half the height so a top *and* a bottom margin can both fit (vim clamps the
/// same way). `0` (the default) reduces every caller to the historical no-margin
/// behavior. Shared by the viewport math and every scroll that has to leave the
/// cursor where [`Editor::ensure_visible`] will accept it, so the two never disagree
/// about where the band is.
pub(crate) fn scroll_margin(scrolloff: usize, th: usize) -> usize {
    scrolloff.min(th.saturating_sub(1) / 2)
}

impl Editor {
    /// The `'scrolloff'` margin in force for the focused window *right now*:
    /// [`scroll_margin`] normally, but **0** while a left-button mouse gesture is
    /// driving the viewport ([`mouse_dragging`](Editor::mouse_dragging)).
    ///
    /// Suspending it is what lets the mouse select from anywhere on screen: the
    /// pointer, not the margin, decides where the cursor goes, so a press / drag
    /// inside the band leaves `top` alone. Enforcing it there instead scrolls the
    /// view the moment the cursor enters the band — and since the drag cell is
    /// resolved against the *new* viewport, the next drag event at the same screen
    /// row lands further in and scrolls again: the selection tears through the
    /// buffer. Auto-scroll during a drag stays the business of the real window edges
    /// ([`mouse_drag_target`](Editor::mouse_drag_target)), a line per drag event.
    ///
    /// Only [`ensure_visible`](Self::ensure_visible) needs this: the other margin
    /// readers are the explicit scrolls (`<C-e>` / the wheel), and every one of those
    /// paths clears the flag first (a key through [`input`](Editor::input), a wheel
    /// through [`mouse`](Editor::mouse)) — so they always see the real `'scrolloff'`.
    ///
    /// Mirrors neovim's `update_topline`, which zeroes the value the same way while
    /// `mouse_dragging` is set (`move.c`).
    pub(crate) fn scroll_margin_now(&self, th: usize) -> usize {
        if self.mouse_dragging {
            return 0;
        }
        scroll_margin(self.windows.cur().options.scrolloff, th)
    }

    /// The focused window's text rows the *view* may keep the cursor in: its
    /// [`full_text_height`](Self::full_text_height), less the bottom row while the
    /// command line is painted over it (`'cmdheight'` `0`, a window with no status
    /// line under it — [`Editor::cmdline_covers_focused_text`]). Every scroll and
    /// cursor-visibility path reads this one, so `ensure_visible`, `<C-y>`, the
    /// wheel, `L` and `zb` all agree on where the bottom is; were they to disagree,
    /// a scroll would park the cursor where `ensure_visible` snaps it back.
    pub(crate) fn text_height(&self) -> usize {
        self.full_text_height()
            .saturating_sub(usize::from(self.cmdline_covers_focused_text()))
            .max(1)
    }

    /// The focused window's text rows as drawn, the covered row included — what a
    /// terminal's PTY is sized to, so a message coming and going doesn't resize the
    /// program running in it.
    pub(crate) fn full_text_height(&self) -> usize {
        // The window's own rows minus a bordered float's one-cell inset (top and
        // bottom) and its status line *when it has one*. The vertical analog of
        // `text_width`: it must match the `height` `view::window_view` projects so
        // the cursor-visibility math scrolls at the real bottom of the text area.
        // The status line is gated on `window_statusline_visible` — exactly as the
        // view projection is — so a float (no status line) uses its full inset
        // height, and a tiled window subtracts its status row only when one shows.
        // The panel is already excluded from the window rect by `relayout`, so it
        // is not subtracted again here.
        let w = self.windows.cur();
        let inset = matches!(&w.float, Some(cfg) if cfg.border != BorderStyle::None) as usize;
        // The focused window lives in the focused layer, so its statusline gate uses
        // that layer's region (which carries any per-dock `'laststatus'` override).
        let status =
            usize::from(self.window_statusline_visible(self.focused_region(), w.float.is_some()));
        // `'padding'` insets the whole content box (top + bottom), matching
        // `window_view`; subtract it before the status line so the math agrees.
        w.rect
            .height
            .saturating_sub(2 * inset)
            .saturating_sub(w.options.padding.vertical())
            .saturating_sub(status)
            .max(1)
    }

    /// The focused window's text-area width in screen cells: its rect width minus a
    /// bordered float's one-cell inset (on each side) and every gutter — the fold
    /// column, the sign column, the number gutter, and the gutter text column. The
    /// horizontal analog of [`text_height`], feeding the `leftcol` scroll math.
    /// Subtracts exactly what the `width` `view::window_view` projects does, so
    /// on-screen and policy agree.
    pub(crate) fn text_width(&self) -> usize {
        self.window_text_width(self.windows.cur(), self.buffer())
    }

    /// [`text_width`](Self::text_width) for any window `w`, showing `buf`.
    /// Window `id`'s text area in cells, past every gutter and `'padding'`: the width
    /// its lines wrap into, and what a decor provider is handed as `ctx.width`. `None`
    /// for an unknown window.
    pub fn window_text_cells(&self, id: WindowId) -> Option<usize> {
        let (_, tree) = self.tree_of_window(id)?;
        let w = tree.get(id);
        let buf = &self.buffers.get(w.buffer).buffer;
        Some(self.window_text_width(w, buf))
    }

    pub(crate) fn window_text_width(&self, w: &super::windows::Window, buf: &Buffer) -> usize {
        let inset = matches!(&w.float, Some(cfg) if cfg.border != BorderStyle::None) as usize;
        let options = &w.options;
        let number_width = self.number_width_for(options, buf.line_count());
        // `'padding'` insets the whole content box (left + right), matching
        // `window_view`, before the gutter is carved off.
        w.rect
            .width
            .saturating_sub(2 * inset)
            .saturating_sub(options.padding.horizontal())
            .saturating_sub(options.foldcolumn)
            .saturating_sub(super::windows::signcol_cells(w.sign_width, options))
            .saturating_sub(number_width)
            .saturating_sub(buf.extmarks.gutter_text_width())
    }

    /// The last real line index (`line_count - 1`, saturating). The rope's phantom
    /// trailing line is never included.
    pub(crate) fn last_line(&self) -> usize {
        self.buffer().line_count().saturating_sub(1)
    }

    pub(crate) fn cursor_char(&self) -> usize {
        self.buffer().byte_at(self.cursor.line, self.cursor.col)
    }

    pub(crate) fn char_at(&self, idx: usize) -> char {
        // Non-boundary bytes (inside a multi-byte char) read as blank rather
        // than panicking; cursor/operator positions are kept on boundaries.
        self.buffer().text.get_char(idx).unwrap_or(' ')
    }

    /// Byte offset one grapheme-cluster forward from `idx` over the whole buffer.
    /// The trailing `\n` of each line is itself a single-byte grapheme.
    pub(crate) fn next_grapheme_idx(&self, idx: usize) -> usize {
        let buf = self.buffer();
        // Two ASCII bytes always have a boundary between them except a CRLF, so the
        // common step needs no line lookup at all (word motions take one per char).
        if idx + 1 < buf.len_bytes() {
            let (a, b) = (buf.text.byte(idx), buf.text.byte(idx + 1));
            if a.is_ascii() && b.is_ascii() && !(a == b'\r' && b == b'\n') {
                return idx + 1;
            }
        }
        let line = buf.byte_to_line(idx);
        let start = buf.line_start(line);
        let rel = idx - start;
        if rel < buf.line_len(line) {
            start + buf.next_grapheme_in_line(line, rel)
        } else {
            (idx + 1).min(self.buffer().len_bytes())
        }
    }

    /// Byte offset one grapheme-cluster backward from `idx` over the whole buffer.
    pub(crate) fn prev_grapheme_idx(&self, idx: usize) -> usize {
        if idx == 0 {
            return 0;
        }
        let buf = self.buffer();
        // The mirror of `next_grapheme_idx`'s shortcut: `idx` and `idx - 1` are both
        // boundaries when the bytes either side of each are ASCII and no CRLF straddles.
        if idx >= 2 && idx < buf.len_bytes() {
            let (a, b, c) = (
                buf.text.byte(idx - 2),
                buf.text.byte(idx - 1),
                buf.text.byte(idx),
            );
            if a.is_ascii()
                && b.is_ascii()
                && c.is_ascii()
                && !(a == b'\r' && b == b'\n')
                && !(b == b'\r' && c == b'\n')
            {
                return idx - 1;
            }
        }
        let line = buf.byte_to_line(idx);
        let start = buf.line_start(line);
        let rel = idx - start;
        if rel == 0 {
            idx - 1
        } else {
            start + buf.prev_grapheme_in_line(line, rel.min(buf.line_len(line)))
        }
    }

    /// Snap an absolute byte offset down to a grapheme boundary.
    pub(crate) fn grapheme_floor_abs(&self, idx: usize) -> usize {
        let buf = self.buffer();
        let line = buf.byte_to_line(idx);
        let start = buf.line_start(line);
        let rel = idx.saturating_sub(start).min(buf.line_len(line));
        start + buf.floor_grapheme_in_line(line, rel)
    }

    /// Snap an absolute byte offset up to a grapheme boundary.
    pub(crate) fn grapheme_ceil_abs(&self, idx: usize) -> usize {
        let floored = self.grapheme_floor_abs(idx);
        if floored >= idx {
            floored
        } else {
            self.next_grapheme_idx(floored)
        }
    }

    /// The current buffer's `tabstop`: cells a tab expands to, the grid tabs
    /// render on and the cursor snaps to. Floored at 1 so a degenerate `0`
    /// (set via `:set tabstop=0`) never divides by zero.
    pub fn tabstop(&self) -> usize {
        self.buffer().options.effective_tabstop()
    }

    /// Virtual (screen) column of the cursor on its current line.
    pub(crate) fn cursor_virtcol(&self) -> usize {
        let s = self.buffer().line_cow(self.cursor.line);
        unicode::virtcol(&s, self.cursor.col, self.tabstop())
    }

    /// Where the cursor's character sits under `nowrap`, in the space `leftcol` counts:
    /// the column its cells start at, its own inline text included, and the column the
    /// character itself paints at. In Insert mode the cursor paints before the
    /// right-gravity inline text at its column (see
    /// [`Buffer::inline_cells_after_insert_at`]), so those cells come back off.
    pub(crate) fn cursor_painted_span(&self) -> (usize, usize) {
        let tab = self.tabstop();
        let splices = self
            .buffer()
            .inline_splices_upto(self.cursor.line, tab, self.cursor.col);
        let vc = self.cursor_virtcol();
        let before = if self.mode.is_insert() {
            self.buffer()
                .inline_cells_after_insert_at(self.cursor.line, self.cursor.col)
        } else {
            0
        };
        (
            unicode::painted_start(vc, &splices),
            unicode::painted_col(vc, &splices) - before,
        )
    }

    /// Advance `count` grapheme clusters forward from byte offset `from`, never
    /// passing `limit`. Returns the new offset and how many clusters were crossed.
    pub(crate) fn advance_graphemes(
        &self,
        mut from: usize,
        count: usize,
        limit: usize,
    ) -> (usize, usize) {
        let mut crossed = 0;
        while crossed < count && from < limit {
            let next = self.next_grapheme_idx(from).min(limit);
            if next == from {
                break;
            }
            from = next;
            crossed += 1;
        }
        (from, crossed)
    }

    /// Snap the cursor column down to the nearest grapheme boundary (a no-op for
    /// ASCII), so byte offsets handed to the rope are always valid.
    pub(crate) fn snap_cursor(&mut self) {
        let buf = self.buffer();
        let line = self.cursor.line;
        self.cursor.col = buf.floor_grapheme_in_line(line, self.cursor.col.min(buf.line_len(line)));
    }

    pub(crate) fn last_char_idx(&self) -> usize {
        // The trailing '\n' is never a valid cursor position.
        self.buffer().len_bytes().saturating_sub(1)
    }

    pub(crate) fn line_len(&self) -> usize {
        self.buffer().line_len(self.cursor.line)
    }

    pub(crate) fn first_non_blank(&self, line: usize) -> usize {
        let s = self.buffer().line_cow(line);
        s.bytes().take_while(|b| *b == b' ' || *b == b'\t').count()
    }

    /// Place the cursor at byte `idx`, first clamping it to `max` and snapping to
    /// a char boundary. The shared body behind `set_cursor_char` (clamps to the
    /// last addressable char) and `set_cursor_char_insert` (allows the
    /// past-the-end insert column).
    fn set_cursor_clamped(&mut self, idx: usize, max: usize) {
        let idx = self.buffer().text.floor_char_boundary(idx.min(max));
        let line = self.buffer().byte_to_line(idx);
        self.cursor.line = line;
        self.cursor.col = idx - self.buffer().line_start(line);
        self.snap_cursor();
    }

    pub(crate) fn set_cursor_char(&mut self, idx: usize) {
        let max = self.last_char_idx();
        self.set_cursor_clamped(idx, max);
    }

    pub(crate) fn set_cursor_char_insert(&mut self, idx: usize) {
        // The past-the-end insert column of the last line is the trailing `\n`
        // itself; one byte further is the phantom line, never a cursor position.
        let max = self.buffer().len_bytes().saturating_sub(1);
        self.set_cursor_clamped(idx, max);
    }

    /// Settle the cursor on byte `byte`: place it there, refresh the desired
    /// (virtual) column, clear the keep-at-EOL flag, and scroll it into view.
    /// The shared landing tail used by jump/change/mark navigation.
    pub(crate) fn settle_cursor_byte(&mut self, byte: usize) {
        self.set_cursor_char(byte);
        self.clamp_cursor();
        self.desired_col = self.cursor_virtcol();
        self.desired_eol = false;
        self.ensure_visible();
    }

    /// Land the cursor at `(line, col)`, clamping the line to the last line and
    /// the column to that line's last real character (the trailing `\n` excluded),
    /// then run the shared settle tail. Used by jumplist / change-list navigation,
    /// which store raw `(line, col)` pairs that may be stale against an edited
    /// buffer. (Distinct from [`Editor::land_cursor`], which clamps to the full
    /// line length and threads deferred-open landing.)
    pub(crate) fn settle_cursor_at(&mut self, line: usize, col: usize) {
        let line = line.min(self.last_line());
        let max_col = self.buffer().line(line).trim_end_matches('\n').len();
        let col = col.min(max_col);
        self.settle_cursor_byte(self.buffer().byte_at(line, col));
    }

    pub(crate) fn move_vertical(&mut self, delta: i64, allow_eol: bool) {
        let new = (self.cursor.line as i64 + delta).max(0) as usize;
        self.cursor.line = new.min(self.last_line());
        self.settle_desired_col(allow_eol);
        self.preserve_desired = true;
    }

    /// Place the cursor on the current line at the remembered desired *virtual*
    /// column (or end-of-line when `$`-sticky), clamped to the line and a grapheme
    /// boundary.
    pub(crate) fn settle_desired_col(&mut self, allow_eol: bool) {
        self.cursor.col = self.desired_col_on(self.cursor.line, allow_eol);
    }

    /// The byte column [`settle_desired_col`](Self::settle_desired_col) would give
    /// the cursor on `line`, without moving it there.
    pub(crate) fn desired_col_on(&self, line: usize, allow_eol: bool) -> usize {
        let s = self.buffer().line_cow(line);
        // Furthest valid resting byte: past-end for insert/allow_eol, otherwise
        // the start of the last grapheme (normal mode can't rest past EOL).
        let max_byte = if allow_eol {
            s.len()
        } else {
            unicode::prev_grapheme(&s, s.len())
        };
        let target = if self.desired_eol {
            max_byte
        } else {
            unicode::byte_at_virtcol(&s, self.desired_col, self.tabstop()).min(max_byte)
        };
        unicode::floor_grapheme(&s, target)
    }

    pub(crate) fn clamp_cursor(&mut self) {
        let last_line = self.last_line();
        if self.cursor.line > last_line {
            self.cursor.line = last_line;
        }
        let len = self.line_len();
        // Insert mode and terminal-job mode both let the cursor sit one past the last
        // char — in a terminal that "next write position" is exactly where the child's
        // cursor is (after the last typed char), not on top of it. An `i_CTRL-O`
        // one-shot (`insert_normal`) does too, behaving like `virtualedit=onemore` so
        // an EOL-append column survives the Normal command and resuming Insert lands
        // past the last char.
        let max_col = if self.mode.is_insert()
            || self.mode == crate::mode::Mode::Terminal
            || self.insert_normal.is_some()
        {
            len
        } else {
            len.saturating_sub(1)
        };
        if self.cursor.col > max_col {
            self.cursor.col = max_col;
        }
        self.snap_cursor();
    }

    /// `<C-d>` / `<C-u>` with an optional count: a count sets how many lines this
    /// window's half-page scrolls move from now on (vim's 'scroll'), and without one the
    /// window's remembered amount, or half the window, is used.
    pub(crate) fn scroll_half_count(&mut self, down: bool, count: Option<usize>) {
        let win = self.windows.current;
        if let Some(n) = count {
            self.scroll_amounts.insert(win, n.max(1));
        }
        match self.scroll_amounts.get(&win).copied() {
            Some(n) => self.scroll_by(if down { n as i64 } else { -(n as i64) }),
            None => self.scroll_half(down),
        }
    }

    pub(crate) fn scroll_half(&mut self, down: bool) {
        let half = (self.text_height() / 2).max(1) as i64;
        self.scroll_by(if down { half } else { -half });
    }

    pub(crate) fn scroll_page(&mut self, down: bool) {
        let page = self.text_height().saturating_sub(2).max(1) as i64;
        self.scroll_by(if down { page } else { -page });
    }

    /// Move the viewport one line — `<C-e>` (down) / `<C-y>` (up) — *without*
    /// touching the cursor, returning whether `top` actually moved. `<C-e>` can
    /// scroll until the last buffer line reaches its `'scrolloff'` margin from the
    /// top row ([`max_scroll_top`](Self::max_scroll_top) — the last row itself when
    /// the margin is off); `<C-y>` stops at the first. The pure-viewport primitive
    /// behind [`Self::scroll_line`].
    fn scroll_view_line(&mut self, down: bool) -> bool {
        let new_top = if down {
            // At (or past) the limit the scroll simply stops — never step *back* up,
            // which is what a bare `.min(limit)` would do from a deeper `top`.
            if self.top >= self.max_scroll_top(self.text_height()) {
                return false;
            }
            // A closed fold scrolls as one line: step past its last line.
            (self.fold_line_end(self.top) + 1).min(self.last_line())
        } else {
            self.fold_line_start(self.top.saturating_sub(1))
        };
        if new_top == self.top {
            return false;
        }
        self.top = new_top;
        true
    }

    /// `<C-e>` / `<C-y>`: scroll the viewport one line, keeping the cursor on its
    /// buffer line unless the scroll pushes it within the `'scrolloff'` margin of the
    /// edge — then pull it back to the margin boundary
    /// ([`keep_cursor_in_scroll_margin`](Self::keep_cursor_in_scroll_margin)). Unlike
    /// [`Self::scroll_by`] (`<C-d>`/`<C-f>`), the cursor does *not* travel with the
    /// view while it stays outside the margin.
    /// A count scrolls that many lines, stopping where the view can go no further.
    pub(crate) fn scroll_line(&mut self, down: bool, count: usize) {
        if self.scrolls_by_row() {
            let th = self.text_height();
            if self.scroll_view_rows(count.max(1), down) > 0 {
                self.keep_cursor_by_row(th);
            }
            return;
        }
        let mut moved = false;
        for _ in 0..count.max(1) {
            if !self.scroll_view_line(down) {
                break;
            }
            moved = true;
        }
        if !moved {
            return;
        }
        let th = self.text_height();
        self.keep_cursor_in_scroll_margin(th);
    }

    /// Move the focused window's view `rows` screen rows down (`down`) or up under
    /// `'displaymotion'`, leaving the cursor where it is, so a wrapped line scrolls
    /// through a row at a time and the window can open partway through it. Down stops
    /// with the buffer's last row `'scrolloff'` rows below the top
    /// ([`RowGeom::scroll_limit`](super::rows::RowGeom::scroll_limit)), never stepping
    /// back up from a deeper start; up at the first row. Returns the rows it moved.
    pub(crate) fn scroll_view_rows(&mut self, rows: usize, down: bool) -> usize {
        let th = self.text_height();
        let so = scroll_margin(self.windows.cur().options.scrolloff, th);
        let cur = (self.top, self.top_skip());
        let g = self.row_geom();
        let limit = g.scroll_limit(cur, rows, so).max(cur);
        let (pos, moved) = g.step_pos(cur, rows, down, limit);
        self.set_top_pos(pos);
        moved
    }

    /// [`keep_cursor_in_scroll_margin`](Self::keep_cursor_in_scroll_margin) under
    /// `'displaymotion'`: a cursor the view-only scroll left inside the margin (or off
    /// screen) moves a row at a time to the margin's edge, onto the row the view now
    /// shows there, at its remembered display column as `j`/`k` would land it.
    pub(crate) fn keep_cursor_by_row(&mut self, th: usize) {
        let so = scroll_margin(self.windows.cur().options.scrolloff, th);
        let g = self.row_geom();
        let pos = (self.top, self.top_skip());
        let max_pos = g.end_cap(pos, th);
        let cursor = (
            self.cursor.line,
            g.wrap_seg(self.cursor.line, self.cursor.col),
        );
        let Some((line, seg)) = g.park_pos(pos, th, so, max_pos, cursor) else {
            return; // still outside the margin: leave it (and its curswant) put
        };
        let want = self.display_want();
        let landing = self.display_landing(line, seg, want);
        self.apply_movement(landing);
    }

    /// `<C-d>`/`<C-u>`/`<C-f>`/`<C-b>` under `'displaymotion'`: move the view and
    /// the cursor together by `delta` screen rows, so a line taller than the window
    /// pages through its rows instead of being skipped whole, and the cursor keeps
    /// its screen row where it can.
    fn scroll_by_rows(&mut self, delta: i64) {
        let down = delta > 0;
        let rows = usize::try_from(delta.unsigned_abs()).unwrap_or(usize::MAX);
        let g = self.row_geom();
        let cur = (self.top, self.top_skip());
        // As far as the buffer's last row at the top of the window, where the walk
        // stops by itself.
        let (pos, moved) = g.step_pos(cur, rows, down, (usize::MAX, usize::MAX));
        self.set_top_pos(pos);
        // The cursor travels as far as the view did, when the view moved at all; at
        // the buffer's edge (the view can't move) it goes the whole way, as in vim.
        let travel = if moved > 0 { moved } else { rows };
        if let Some(m) = self.display_motion(down, travel) {
            self.apply_movement(m);
        }
    }

    /// Pull the cursor into the focused window's `'scrolloff'` band after a
    /// viewport-only scroll moved `top` under it (`<C-e>`/`<C-y>`, the mouse wheel):
    /// a cursor left inside the margin — or scrolled off-screen entirely — is parked
    /// exactly `scrolloff` rows in from the edge it drifted toward, at its remembered
    /// desired column. A no-op while the cursor is still outside the margin, which
    /// leaves it (and its `curswant`) put.
    ///
    /// Parking it on the *margin boundary* rather than the visible edge is
    /// load-bearing, not cosmetic: the per-redraw
    /// [`ensure_visible`](Self::ensure_visible) enforces the same margin, so a cursor
    /// left inside it snaps `top` straight back — the viewport visibly bounces and
    /// the window stops scrolling altogether once the cursor is within `scrolloff`
    /// rows of the edge.
    pub(crate) fn keep_cursor_in_scroll_margin(&mut self, th: usize) {
        let so = scroll_margin(self.windows.cur().options.scrolloff, th);
        let max_top = self.scroll_top_for_bottom(self.last_line(), th);
        let parked = self
            .row_geom()
            .park(self.top, th, so, max_top, self.cursor.line, |l| {
                self.desired_col_on(l, false)
            });
        let Some(line) = parked else {
            return; // cursor still outside the margin — leave it (and its curswant) put
        };
        self.cursor.line = line;
        self.settle_desired_col(false);
        self.preserve_desired = true;
    }

    /// Scroll the viewport by `delta` lines, vim-style: move both `top` and the
    /// cursor together so the cursor keeps its screen row. The pre-move viewport is
    /// snapshotted by [`input`](Self::input), which turns it into a `PendingScroll`
    /// once `top` has moved more than a line.
    fn scroll_by(&mut self, delta: i64) {
        if self.scrolls_by_row() {
            self.scroll_by_rows(delta);
            return;
        }
        let last = self.last_line() as i64;
        self.top = (self.top as i64 + delta).clamp(0, last) as usize;
        self.move_vertical(delta, false);
        self.clamp_cursor();
    }

    /// The `z`-family viewport repositioning (`zt`/`zz`/`zb` and the
    /// first-non-blank `z<CR>`/`z.`/`z-`). With a `count` the cursor first moves to
    /// that line (1-based), as in vim; then `top` is set so the cursor's line sits
    /// at the top, center, or bottom of the text area. The pre-move `top` is
    /// snapshotted by [`input`](Editor::input), so a move of more than a line
    /// animates like the other scrolls.
    pub(crate) fn view_reposition(
        &mut self,
        place: super::command::ViewPlace,
        first_nonblank: bool,
        count: Option<usize>,
    ) {
        use super::command::ViewPlace;

        if let Some(n) = count {
            self.cursor.line = n.saturating_sub(1).min(self.last_line());
        }
        if first_nonblank {
            // `z<CR>`/`z.`/`z-` land on the line's first non-blank; leaving
            // `preserve_desired` false lets `input` reset curswant to that column.
            self.cursor.col = self.first_non_blank(self.cursor.line);
            self.clamp_cursor();
        } else {
            // `zt`/`zz`/`zb` keep the cursor's remembered column — settling it onto
            // the new line when a count moved there, and leaving it put otherwise.
            if count.is_some() {
                self.settle_desired_col(false);
            }
            self.preserve_desired = true;
        }

        let th = self.text_height();
        let line = self.cursor.line;
        let top = match place {
            ViewPlace::Top => line,
            ViewPlace::Center => line.saturating_sub(th / 2),
            ViewPlace::Bottom => (line + 1).saturating_sub(th),
        }
        .min(self.last_line());
        // On the whole line, even when it was already the top one, opened partway.
        self.set_top_pos((top, 0));
    }

    pub(crate) fn ensure_visible(&mut self) {
        // A modeless view the wheel scrolled away from the caret stays where it is
        // until the caret, the text or the mode changes.
        if self.view_stays_detached() {
            return;
        }
        // At `'cmdheight'` `0` a shown command line may cover the window's bottom text
        // row; `text_height` leaves it out, so the cursor is kept above it.
        let th = self.text_height();
        // `'scrolloff'`: keep at least this many text rows above and below the cursor
        // — suspended while the mouse is driving the view, so a click / drag inside
        // the margin selects where the pointer is instead of scrolling the buffer.
        let so = self.scroll_margin_now(th);

        if self.scrolls_by_row() {
            self.ensure_visible_by_row(th, so);
            self.ensure_visible_horizontal();
            return;
        }
        // Off the row-exact path the view always opens on a whole line.
        self.windows.cur_mut().top_skip = None;
        let (top_min, top_max) = self.scroll_band(th, so);
        // Panic-safe clamp: a pathological `virt_lines` layout could invert the
        // bounds, in which case keeping the cursor visible (the bottom target) wins.
        self.top = if top_min <= top_max {
            self.top.clamp(top_min, top_max)
        } else {
            top_min
        };

        // Horizontal scroll follows the cursor on the same beat as the vertical
        // one, so every motion that calls `ensure_visible` also keeps the cursor's
        // column on screen under `nowrap`.
        self.ensure_visible_horizontal();
    }

    /// [`ensure_visible`](Self::ensure_visible) under `'displaymotion'`: the same
    /// band, measured in screen rows, so the view follows the caret a row at a time
    /// and may open partway through its top line ([`TopSkip`](super::windows::TopSkip))
    /// rather than dropping a whole wrapped line off the top at once.
    fn ensure_visible_by_row(&mut self, th: usize, so: usize) {
        let g = self.row_geom();
        let line = self.reveal_line();
        let col = match self.modeless_caret_head() {
            Some(head) if head.line == line => head.col,
            _ => self.cursor.col,
        };
        let seg = g.wrap_seg(line, col);
        // The deepest useful position: the buffer's last row on the bottom text row
        // (measured only when the caret is near enough the end for it to matter).
        let max_pos = g.end_cap((line, g.virt_above(line) + seg), th);
        let (lo, hi) = g.band_pos(line, seg, th, so, max_pos);
        // A skip left over from before an edit may now overrun its (shorter) line.
        // A closed fold is one row, with nothing to skip.
        let skip = if g.fold_at(self.top).is_some() {
            0
        } else {
            self.top_skip()
                .min(g.line_total_rows(self.top).saturating_sub(1))
        };
        let cur = (self.top, skip);
        // As in `ensure_visible`, an inverted band keeps the caret on screen.
        let pos = if lo <= hi { cur.clamp(lo, hi) } else { lo };
        self.set_top_pos(pos);
    }

    /// The band of `top` values that keeps the drawn caret `so` screen rows in from
    /// either text edge of a `th`-row window, as `(top_min, top_max)` — see
    /// [`RowGeom::band`](super::rows::RowGeom::band). The drawn caret is the cursor,
    /// or a modeless selection's head, which can sit a line past it: the line the
    /// view reveals ([`reveal_line`](Self::reveal_line)) and so the one to keep on
    /// screen. Banding on the cursor instead let the head scroll off the bottom when
    /// the cursor's line, not revealed, drew a taller stand-in.
    fn scroll_band(&self, th: usize, so: usize) -> (usize, usize) {
        let g = self.row_geom();
        let line = self.reveal_line();
        let col = match self.modeless_caret_head() {
            Some(head) if head.line == line => head.col,
            _ => self.cursor.col,
        };
        let seg = g.wrap_seg(line, col);
        // The deepest useful top, measured at the drawn caret's wrap row too: at the
        // cursor's, a head a row further along the last line sat just below the window.
        let max_top = g.top_for_bottom(self.last_line(), seg, th);
        g.band(line, seg, th, so, max_top)
    }

    /// Scroll the focused window to show as much of the current Visual selection
    /// as possible — used by `gv`. The plain [`ensure_visible`](Self::ensure_visible)
    /// only keeps the live *cursor* on screen, so after scrolling away a `gv`
    /// would land with the selection's far end pinned to the top edge and the
    /// whole body scrolled off above it. Instead: when the selection fits, reveal
    /// it whole (its first line at the top of the window); when it is taller than
    /// the window, brim the window with its tail (the cursor end on the last row).
    /// A no-op when the selection is already wholly on screen, so a `gv` that
    /// needs no scroll never jerks the viewport. The cursor end stays visible
    /// either way, so the [`ensure_visible`](Self::ensure_visible) that follows in
    /// [`input`](Editor::input) leaves the chosen `top` untouched.
    pub(crate) fn reveal_selection(&mut self) {
        let th = self.text_height();
        if th == 0 {
            return;
        }
        // `gv` pins the live cursor to the selection's far end (`` `> ``), so the
        // span runs from the anchor's line down to the cursor's.
        let start = self.visual_anchor.line.min(self.cursor.line);
        // Already wholly on screen — don't yank the viewport around.
        if start >= self.top && self.cursor_screen_row() < th {
            return;
        }
        // Reveal the whole selection with its first line at the top; if that still
        // leaves the cursor end past the bottom the selection out-sizes the window,
        // so pin the cursor end to the last row (the window then brims with its
        // tail), exactly as a scroll-to-bottom would.
        self.top = start;
        if self.cursor_screen_row() >= th {
            self.top = self.scroll_top_for_bottom(self.cursor.line, th);
        }
    }

    /// Which soft-wrap segment the cursor's column falls in (its display-row offset
    /// within its buffer line): `0` under `nowrap` or on the first segment.
    pub(crate) fn cursor_wrap_seg(&self) -> usize {
        self.row_geom().wrap_seg(self.cursor.line, self.cursor.col)
    }

    /// The cursor's text row within the focused window's text body, counting the
    /// `virt_lines` and soft-wrap rows of every buffer line from `top` up to the
    /// cursor (and the cursor line's own `virt_lines_above` + wrap segment). Equals
    /// `cursor.line - top` with no virtual lines or wrapping. Saturates past the
    /// bottom (the caller compares it against the text height to decide to scroll).
    pub(crate) fn cursor_screen_row(&self) -> usize {
        if self.cursor.line < self.top {
            return 0;
        }
        let g = self.row_geom();
        let mut rows = 0;
        let mut line = self.top;
        while line < self.cursor.line {
            // A closed fold between `top` and the cursor occupies a single screen
            // row; skip its hidden interior so the count matches the rendered rows.
            if let Some(f) = g.fold_at(line) {
                rows += 1;
                line = f.end + 1;
                continue;
            }
            rows += g.line_total_rows(line);
            line += 1;
        }
        // The cursor's own row sits *after* its `virt_lines_above` and the wrap
        // segments of its line above the cursor's segment; the rows of the top line
        // scrolled off above the window are not on screen.
        (rows + g.virt_above(self.cursor.line) + g.wrap_seg(self.cursor.line, self.cursor.col))
            .saturating_sub(self.top_skip())
    }

    /// The largest `top` (≤ `target`) such that buffer line `target`'s cursor row
    /// and every line above it down to `top` fit within `th` screen rows, i.e. the
    /// cursor lands on the bottom text row (measured at the cursor's wrap segment).
    /// Used to scroll down just enough to reveal a cursor below the fold.
    fn scroll_top_for_bottom(&self, target: usize, th: usize) -> usize {
        self.row_geom()
            .top_for_bottom(target, self.cursor_wrap_seg(), th)
    }

    /// The deepest `top` an explicit viewport scroll (`<C-e>`, the mouse wheel) may
    /// reach in the focused window: far enough down that the **last** buffer line
    /// still keeps its `'scrolloff'` rows above it. Scrolling stops there rather than
    /// walking the last line up to the top row — past this point the cursor is pinned
    /// to the last line with no room left to carry it down, so
    /// [`ensure_visible`](Self::ensure_visible) would enforce the same margin and drag
    /// `top` straight back, turning every further notch into a bounce.
    ///
    /// Measured from the last line's first display row (`seg = 0`), so it is never
    /// deeper than the bound `ensure_visible` computes from the cursor's actual wrap
    /// segment. With `scrolloff` 0 it is the last line itself — vim's `<C-e>` walking
    /// the buffer's end to the top row, unchanged.
    pub(crate) fn max_scroll_top(&self, th: usize) -> usize {
        let so = scroll_margin(self.windows.cur().options.scrolloff, th);
        self.row_geom().top_for_row_above(self.last_line(), 0, so)
    }

    /// Keep the cursor's screen column within the focused window's text area by
    /// adjusting [`Editor::leftcol`] — the horizontal analog of [`ensure_visible`]
    /// (vim's `nowrap` `w_leftcol`). Honors `sidescroll` (the scroll step: `0`
    /// recenters the cursor, `> 0` scrolls just enough to bring it to the edge) and
    /// `sidescrolloff` (the margin kept between the cursor and the edge). A no-op
    /// for a degenerate (zero-width) text area.
    fn ensure_visible_horizontal(&mut self) {
        if self.view_stays_detached() {
            return;
        }
        // Soft-wrap lays long lines across rows instead of panning, so there is no
        // horizontal scroll: keep `leftcol` pinned at the left edge.
        if self.windows.cur().options.wrap {
            self.leftcol = 0;
            return;
        }
        let tw = self.text_width();
        if tw == 0 {
            return;
        }
        let opts = &self.windows.cur().options;
        // The margin can't claim more than half the window, or the left and right
        // bounds would cross. Suspended while the mouse drives the view, as
        // `'scrolloff'` is ([`scroll_margin_now`](Self::scroll_margin_now)), so a drag
        // at a side edge pans one column rather than the margin's worth.
        let so = if self.mouse_dragging {
            0
        } else {
            opts.sidescrolloff.min(tw.saturating_sub(1) / 2)
        };
        let recenter = opts.sidescroll == 0;
        let (start, vc) = self.cursor_painted_span();
        let left = self.leftcol;
        // The right edge wins a conflict: a placement wider than the window can't all
        // show, and the character it's drawn before is the one that must.
        let furthest_left = (vc + so + 1).saturating_sub(tw);

        if start < left + so {
            // Cursor's cells at/past the left margin: scroll left.
            self.leftcol = if recenter {
                start.saturating_sub(tw / 2)
            } else {
                start.saturating_sub(so)
            }
            .max(furthest_left);
        } else if vc + so + 1 > left + tw {
            // Cursor at/past the right margin: scroll right.
            self.leftcol = if recenter {
                vc.saturating_sub(tw / 2)
            } else {
                furthest_left
            };
        }
    }
}
