//! Screen-row geometry of one window: how many display rows each buffer line
//! fills (its soft-wrap segments, its `virt_lines`, a closed fold as one row),
//! and the scroll bounds that follow from it. The viewport math counts in these
//! rows, never in buffer lines, so a wrapped line scrolls as the several rows it
//! fills.
//!
//! Built for the focused window by [`Editor::row_geom`] and for any other by
//! [`Editor::window_row_geom`], so a window you are not in (the wheel scrolls one)
//! is measured exactly as the focused one is.

use super::fold::{Fold, FoldState};
use super::windows::Window;
use super::*;
use crate::extmark::VirtLines;
use crate::options::WindowOptions;
use crate::unicode;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// The soft-wrap segment starts of the lines a [`RowGeom`] has measured, by line.
/// Walking a wrapped line row by row asks for the same line's rows at every step;
/// without this each step re-wrapped the whole line, so crossing a long line cost
/// its length times its rows. Lives as long as the geometry (one motion, scroll
/// or frame), over which the buffer, width and options don't change.
type SegCache = Rc<RefCell<SegStore>>;

/// The lines a [`SegCache`] holds, and how many wrap rows they come to.
#[derive(Default)]
struct SegStore {
    lines: HashMap<usize, Rc<[unicode::WrapSeg]>>,
    rows: usize,
}

/// The most lines, and wrap rows across them, a [`SegCache`] keeps before starting
/// over, so a walk across a long file of long lines (in a narrow window, many rows
/// each) doesn't hold every line's rows at once.
const SEG_CACHE_LINES: usize = 4096;
const SEG_CACHE_ROWS: usize = 1 << 20;

pub(crate) struct RowGeom<'a> {
    buf: &'a Buffer,
    opts: &'a WindowOptions,
    folds: &'a FoldState,
    /// The text-area width in cells, the wrap width.
    width: usize,
    virt: VirtLines<'a>,
    /// Shared with the [`revealing`](Self::revealing) copies: the reveal changes
    /// which `virt_lines` show, never how a line wraps.
    segs: SegCache,
}

impl<'a> RowGeom<'a> {
    /// `cursor_line` is the window's cursor line, the one line a
    /// `virt_lines_replace` mark leaves showing its text.
    fn new(buf: &'a Buffer, w: &'a Window, width: usize, cursor_line: usize) -> Self {
        RowGeom {
            buf,
            opts: &w.options,
            folds: &w.folds,
            width,
            virt: buf.virt_lines_by_line(Some(cursor_line)),
            segs: SegCache::default(),
        }
    }

    /// The same geometry as it will be once the cursor is on `line`: that line, not
    /// the current one, shows its text where a `virt_lines_replace` mark would draw
    /// rows in its place. What a walk that is about to move the cursor measures with,
    /// so the rows it counts are the rows the frame then shows.
    pub(crate) fn revealing(&self, line: usize) -> RowGeom<'a> {
        RowGeom {
            buf: self.buf,
            opts: self.opts,
            folds: self.folds,
            width: self.width,
            virt: self.virt.with_reveal(Some(line)),
            segs: self.segs.clone(),
        }
    }

    /// The soft-wrap segments of `line` (each row's start byte and screen column),
    /// or `None` when it cannot wrap (`nowrap`, a zero-width window, or past the
    /// buffer's end). Measured once per geometry and line (see [`SegCache`]).
    fn segments(&self, line: usize) -> Option<Rc<[unicode::WrapSeg]>> {
        if !self.opts.wrap || self.width == 0 || line >= self.buf.line_count() {
            return None;
        }
        if let Some(segs) = self.segs.borrow().lines.get(&line) {
            return Some(segs.clone());
        }
        let tab = self.buf.options.effective_tabstop();
        let segs = self
            .buf
            .line_wrap_rows(line, tab, self.width, self.opts.wrap_opts());
        let mut cache = self.segs.borrow_mut();
        if cache.lines.len() >= SEG_CACHE_LINES || cache.rows + segs.len() > SEG_CACHE_ROWS {
            cache.lines.clear();
            cache.rows = 0;
        }
        cache.rows += segs.len();
        cache.lines.insert(line, segs.clone());
        Some(segs)
    }

    /// The byte where wrap row `seg` of `line` starts (`0` for its first row, or
    /// under `nowrap`).
    fn seg_start_byte(&self, line: usize, seg: usize) -> usize {
        self.segments(line)
            .and_then(|s| s.get(seg).map(|w| w.start_byte))
            .unwrap_or(0)
    }

    /// The byte column a cursor at byte `col` of `from` takes when moved onto wrap
    /// row `seg` of `line`: the same byte offset into that row as it had into its own,
    /// kept inside the row. For a window you are not in, which keeps no `curswant`.
    pub(crate) fn land_col(&self, from: usize, col: usize, line: usize, seg: usize) -> usize {
        let offset = col.saturating_sub(self.seg_start_byte(from, self.wrap_seg(from, col)));
        let cow = self.buf.line_cow(line);
        let text = cow.trim_end_matches('\n');
        let start = self.seg_start_byte(line, seg);
        let end = self
            .segments(line)
            .and_then(|s| s.get(seg + 1).map(|w| w.start_byte))
            .map_or(text.len(), |e| unicode::prev_grapheme(text, e));
        let last = unicode::prev_grapheme(text, text.len()).max(start);
        unicode::floor_grapheme(text, (start + offset).min(end).min(last))
    }

    /// The screen column wrap row `seg` of `line` begins at (`0` for its first row,
    /// or under `nowrap`): kept with the row, so no walk of the line before it.
    pub(crate) fn seg_start_col(&self, line: usize, seg: usize) -> usize {
        self.segments(line)
            .and_then(|s| s.get(seg).map(|w| w.start_col))
            .unwrap_or(0)
    }

    /// The text rows buffer `line` occupies: `1` under `nowrap` (or for a line
    /// that fits), else its soft-wrap segment count.
    pub(crate) fn line_rows(&self, line: usize) -> usize {
        self.segments(line).map_or(1, |s| s.len())
    }

    /// Which soft-wrap segment byte `col` of `line` falls in (its display-row
    /// offset within the line): `0` under `nowrap` or on the first segment.
    pub(crate) fn wrap_seg(&self, line: usize, col: usize) -> usize {
        // The rows are in byte order: the last one starting at or before `col`.
        self.segments(line).map_or(0, |s| {
            s.partition_point(|w| w.start_byte <= col).saturating_sub(1)
        })
    }

    /// The `virt_lines` rows drawn above `line`.
    pub(crate) fn virt_above(&self, line: usize) -> usize {
        self.virt.get(line).map_or(0, |r| r.above.len())
    }

    /// Every screen row `line` occupies: its text rows (or the rows a
    /// `virt_lines_replace` mark draws in their place) plus its `virt_lines`.
    pub(crate) fn line_total_rows(&self, line: usize) -> usize {
        match self.virt.get(line) {
            Some(r) if !r.replace.is_empty() => r.total_rows(0),
            Some(r) => r.total_rows(self.line_rows(line)),
            None => self.line_rows(line),
        }
    }

    /// The closed fold that collapses `line` on screen, if folding is enabled.
    pub(crate) fn fold_at(&self, line: usize) -> Option<Fold> {
        if !self.opts.foldenable {
            return None;
        }
        self.folds.collapsing_at(line)
    }

    /// One upward step of a scroll-top walk: the screen rows the buffer line just
    /// above `top` occupies, and the line the walk continues from. A closed fold is
    /// ONE screen row and the walk steps over its whole hidden range to its start —
    /// keeping the scroll math in step with the folded rendering. Caller ensures
    /// `top > 0`.
    fn rows_of_line_above(&self, top: usize) -> (usize, usize) {
        let prev = top - 1;
        match self.fold_at(prev) {
            Some(f) => (1, f.start),
            None => (self.line_total_rows(prev), prev),
        }
    }

    /// The largest `top` (≤ `target`) such that display row `seg` of buffer line
    /// `target` and every line above it down to `top` fit within `th` screen rows,
    /// i.e. that row lands on the bottom text row. The target's `virt_lines_below`
    /// (and its segments below `seg`) may spill past the bottom.
    pub(crate) fn top_for_bottom(&self, target: usize, seg: usize, th: usize) -> usize {
        let mut rows = self.virt_above(target) + seg + 1;
        let mut top = target;
        while top > 0 {
            let (p, prev_top) = self.rows_of_line_above(top);
            if rows + p > th {
                break;
            }
            rows += p;
            top = prev_top;
        }
        top
    }

    /// The largest `top` (≤ `target`) that keeps at least `above` screen rows above
    /// display row `seg` of line `target` — the top-margin (`'scrolloff'`) analogue
    /// of [`top_for_bottom`](Self::top_for_bottom). With `above == 0` it returns
    /// `target`.
    pub(crate) fn top_for_row_above(&self, target: usize, seg: usize, above: usize) -> usize {
        // The rows already above `seg` within its own line count toward the margin.
        let mut rows = self.virt_above(target) + seg;
        let mut top = target;
        while rows < above && top > 0 {
            let (p, prev_top) = self.rows_of_line_above(top);
            rows += p;
            top = prev_top;
        }
        top
    }

    /// The row-exact [`top_for_bottom`](Self::top_for_bottom): the deepest viewport
    /// position `(top, skip)` (see [`TopSkip`](super::windows::TopSkip)) that puts
    /// display row `seg` of line `target` on the bottom text row of a `th`-row window.
    /// Where a whole line no longer fits above, the window opens partway through it
    /// instead of on the next line; a line taller than the window opens partway
    /// through itself.
    pub(crate) fn pos_for_bottom(&self, target: usize, seg: usize, th: usize) -> (usize, usize) {
        let mut rows = self.virt_above(target) + seg + 1;
        if rows > th {
            return (target, rows - th);
        }
        let mut top = target;
        while top > 0 {
            let (p, prev_top) = self.rows_of_line_above(top);
            if rows + p > th {
                // The rows left over show the bottom of the line above. (A closed fold
                // is one row, so it always fits whole when any room is left.)
                let room = th - rows;
                if room > 0 {
                    return (prev_top, p - room);
                }
                break;
            }
            rows += p;
            top = prev_top;
        }
        (top, 0)
    }

    /// The row-exact [`top_for_row_above`](Self::top_for_row_above): the deepest
    /// viewport position `(top, skip)` that keeps at least `above` screen rows above
    /// display row `seg` of line `target`. With `above == 0` it opens on that row.
    pub(crate) fn pos_for_row_above(
        &self,
        target: usize,
        seg: usize,
        above: usize,
    ) -> (usize, usize) {
        let mut rows = self.virt_above(target) + seg;
        if rows >= above {
            return (target, rows - above);
        }
        let mut top = target;
        while top > 0 {
            let (p, prev_top) = self.rows_of_line_above(top);
            if rows + p >= above {
                return (prev_top, rows + p - above);
            }
            rows += p;
            top = prev_top;
        }
        (top, 0)
    }

    /// The row-exact [`band`](Self::band): the viewport positions `(top, skip)`,
    /// ordered as screen rows are (a later line, or more rows skipped, is further
    /// down), that keep display row `seg` of line `line` `so` rows in from either edge.
    /// `max_pos` caps the low end as `max_top` does there.
    pub(crate) fn band_pos(
        &self,
        line: usize,
        seg: usize,
        th: usize,
        so: usize,
        max_pos: (usize, usize),
    ) -> ((usize, usize), (usize, usize)) {
        let hi = self.pos_for_row_above(line, seg, so);
        let lo = self.pos_for_bottom(line, seg, th - so).min(max_pos);
        (lo, hi)
    }

    /// The screen rows a viewport position steps through on line `line`: one for a
    /// closed fold, else every row it draws ([`line_total_rows`](Self::line_total_rows)).
    pub(crate) fn pos_rows(&self, line: usize) -> usize {
        if self.fold_at(line).is_some() {
            1
        } else {
            self.line_total_rows(line).max(1)
        }
    }

    /// The viewport position one screen row further down than `pos`, or `None` at
    /// the buffer's last row. A closed fold is one row.
    pub(crate) fn pos_down(&self, (line, skip): (usize, usize)) -> Option<(usize, usize)> {
        if skip + 1 < self.pos_rows(line) {
            return Some((line, skip + 1));
        }
        let next = self.fold_at(line).map_or(line, |f| f.end) + 1;
        (next < self.buf.line_count()).then_some((next, 0))
    }

    /// The viewport position one screen row further up than `pos`, or `None` at the
    /// buffer's first row.
    pub(crate) fn pos_up(&self, (line, skip): (usize, usize)) -> Option<(usize, usize)> {
        if skip > 0 {
            return Some((line, skip - 1));
        }
        if line == 0 {
            return None;
        }
        let prev = self.fold_at(line - 1).map_or(line - 1, |f| f.start);
        Some((prev, self.pos_rows(prev) - 1))
    }

    /// `pos` moved `rows` screen rows down (`down`) or up, stopping at the buffer's
    /// edge and — going down — at `limit`, and never stepping back up past it from a
    /// deeper start. Returns the new position and how many rows it moved.
    pub(crate) fn step_pos(
        &self,
        pos: (usize, usize),
        rows: usize,
        down: bool,
        limit: (usize, usize),
    ) -> ((usize, usize), usize) {
        let mut p = pos;
        let mut moved = 0;
        while moved < rows {
            let next = if down {
                self.pos_down(p).filter(|n| *n <= limit)
            } else {
                self.pos_up(p)
            };
            let Some(n) = next else { break };
            p = n;
            moved += 1;
        }
        (p, moved)
    }

    /// The screen rows between viewport positions `a` and `b`, in either order,
    /// counted up to `max` (a longer distance reads as `max`).
    pub(crate) fn rows_between(&self, a: (usize, usize), b: (usize, usize), max: usize) -> usize {
        let (mut p, end) = if a <= b { (a, b) } else { (b, a) };
        let mut n = 0;
        while p < end && n < max {
            match self.pos_down(p) {
                Some(next) => p = next,
                None => break,
            }
            n += 1;
        }
        n
    }

    /// The cursor row — wrap row `seg` of `line` — drawn `k` screen rows below the
    /// top of a view at position `pos`. A `virt_lines` row stands for its line's
    /// nearest text row; past the buffer's end, its last row.
    pub(crate) fn text_row_at(&self, pos: (usize, usize), k: usize) -> (usize, usize) {
        let (line, r) = self.step_pos(pos, k, true, (usize::MAX, usize::MAX)).0;
        if self.fold_at(line).is_some() {
            return (line, 0);
        }
        let rows = self.line_rows(line);
        let seg = r
            .saturating_sub(self.virt_above(line))
            .min(rows.saturating_sub(1));
        (line, seg)
    }

    /// The cursor row (wrap row `seg` of `line`) one row down, or `None` past the last.
    fn text_row_down(&self, (line, seg): (usize, usize)) -> Option<(usize, usize)> {
        if self.fold_at(line).is_none() && seg + 1 < self.line_rows(line) {
            return Some((line, seg + 1));
        }
        let next = self.fold_at(line).map_or(line, |f| f.end) + 1;
        (next < self.buf.line_count()).then_some((next, 0))
    }

    /// The cursor row one row up, or `None` above the first.
    fn text_row_up(&self, (line, seg): (usize, usize)) -> Option<(usize, usize)> {
        if seg > 0 {
            return Some((line, seg - 1));
        }
        if line == 0 {
            return None;
        }
        let prev = self.fold_at(line - 1).map_or(line - 1, |f| f.start);
        let last = if self.fold_at(prev).is_some() {
            0
        } else {
            self.line_rows(prev).saturating_sub(1)
        };
        Some((prev, last))
    }

    /// Whether walking `rows` screen rows down from `pos` reaches the buffer's last
    /// line (or runs out of rows): only then can a cap measured from that line's last
    /// text row cut in. Reaching the line, not its last row, so the `virt_lines` hung
    /// below it don't count as rows of distance from the text.
    fn reaches_end(&self, pos: (usize, usize), rows: usize) -> bool {
        let last = self.buf.line_count().saturating_sub(1);
        let (at, moved) = self.step_pos(pos, rows, true, (usize::MAX, usize::MAX));
        moved < rows || self.fold_at(at.0).map_or(at.0, |f| f.end) >= last
    }

    /// The `max_pos` cap for a [`band_pos`](Self::band_pos) of a row near `from` in a
    /// `th`-row window: the buffer's last row on the bottom text row. It can only cut
    /// into a band within a couple of windows of the end, so anywhere else this is no
    /// cap at all, and the last line (which may be huge) is never measured.
    pub(crate) fn end_cap(&self, from: (usize, usize), th: usize) -> (usize, usize) {
        if !self.reaches_end(from, th.saturating_mul(2)) {
            return (usize::MAX, usize::MAX);
        }
        let last = self.buf.line_count().saturating_sub(1);
        self.pos_for_bottom(last, self.line_rows(last).saturating_sub(1), th)
    }

    /// The deepest view position an explicit scroll of `rows` rows from `from` may
    /// reach (`<C-e>`, the wheel): the buffer's last row kept `so` rows below the
    /// top. Like [`end_cap`](Self::end_cap), only measured when the scroll could get
    /// there.
    pub(crate) fn scroll_limit(
        &self,
        from: (usize, usize),
        rows: usize,
        so: usize,
    ) -> (usize, usize) {
        if !self.reaches_end(from, rows.saturating_add(so).saturating_add(1)) {
            return (usize::MAX, usize::MAX);
        }
        let last = self.buf.line_count().saturating_sub(1);
        self.pos_for_row_above(last, self.line_rows(last).saturating_sub(1), so)
    }

    /// The row-exact [`park`](Self::park): where a viewport-only scroll that left
    /// the view at position `pos` must move a cursor on wrap row `seg` of `line`, as
    /// a cursor row `(line, seg)`, or `None` when it is still outside the `so`-row
    /// margin and stays put. Like `park`, the walk starts at the edge of the view
    /// the cursor drifted past (its margin row there) and steps inward until the
    /// row's band holds `pos`, so its cost is the window, not the distance the view
    /// moved; `max_pos` caps the band as in [`band_pos`](Self::band_pos).
    pub(crate) fn park_pos(
        &self,
        pos: (usize, usize),
        th: usize,
        so: usize,
        max_pos: (usize, usize),
        cursor: (usize, usize),
    ) -> Option<(usize, usize)> {
        // Measured as the frame will show it with the cursor on the candidate's line
        // (see `park`).
        let band = |(l, s): (usize, usize)| self.revealing(l).band_pos(l, s, th, so, max_pos);
        let (lo, hi) = band(cursor);
        if lo <= pos && pos <= hi {
            return None;
        }
        // The view went past the cursor downward (it sits above the margin): walk down
        // from the view's top margin row; else up from its bottom margin row. Never
        // start past the cursor itself.
        let down = pos > hi;
        let edge = if down {
            self.text_row_at(pos, so)
        } else {
            self.text_row_at(pos, th.saturating_sub(1 + so))
        };
        let mut at = if down {
            edge.max(cursor)
        } else {
            edge.min(cursor)
        };
        if at != cursor {
            let (lo, hi) = band(at);
            // In the band; or already past it (the edge row was a `virt_lines` row
            // standing for the next text row), where the walk from the cursor would
            // have stopped too.
            if (lo <= pos && pos <= hi) || (down && lo > pos) || (!down && hi < pos) {
                return Some(at);
            }
        }
        // A row taller than the window can leave no row in the band: stop a window's
        // worth of rows on, at the far side.
        for _ in 0..th.saturating_add(1) {
            let next = if down {
                self.text_row_down(at)
            } else {
                self.text_row_up(at)
            };
            let Some(n) = next else { break };
            at = n;
            let (lo, hi) = band(at);
            if lo <= pos && pos <= hi {
                break;
            }
            // Past the far side of the band: a row taller than the window stops here.
            if (down && lo > pos) || (!down && hi < pos) {
                break;
            }
        }
        Some(at)
    }

    /// The band of `top` values that keeps display row `seg` of line `line` `so`
    /// screen rows in from either text edge of a `th`-row window, as
    /// `(top_min, top_max)`: `top_max` keeps `so` rows above it (else scroll up),
    /// `top_min` keeps `so` rows below it (else scroll down). With `so == 0` this is
    /// exactly "the row on screen".
    ///
    /// `top_min` is capped by `max_top`, the largest useful `top`: the bottom margin
    /// is only honored while real content sits below to justify it — never scroll
    /// past it to open blank rows under end-of-file (vim pins the last line to the
    /// bottom edge and lets the cursor sit inside the margin there).
    pub(crate) fn band(
        &self,
        line: usize,
        seg: usize,
        th: usize,
        so: usize,
        max_top: usize,
    ) -> (usize, usize) {
        let top_max = self.top_for_row_above(line, seg, so);
        let top_min = self.top_for_bottom(line, seg, th - so).min(max_top);
        (top_min, top_max)
    }

    /// Where a viewport-only scroll (`<C-e>`/`<C-y>`, the wheel) that left the
    /// view at `top` must park a cursor on `line`, or `None` when it is still
    /// outside the `so`-row margin and stays put. `col_on(line)` is the column the
    /// cursor would take on a line (its remembered desired column), since the wrap
    /// segment it lands on moves the band. `max_top` is the largest useful `top`
    /// (see [`band`](Self::band)).
    ///
    /// The band is measured in screen rows, so under `wrap` (or `virt_lines`) a
    /// count of buffer lines from the edge can land far off-screen. The walk starts
    /// at the edge the cursor drifted past and steps inward a line at a time (a
    /// closed fold as one) until `top` sits in the cursor's band; a line taller
    /// than the window stops it at the far edge.
    pub(crate) fn park(
        &self,
        top: usize,
        th: usize,
        so: usize,
        max_top: usize,
        line: usize,
        col_on: impl Fn(usize) -> usize,
    ) -> Option<usize> {
        // Each candidate is measured as the frame will show it with the cursor there:
        // the line the cursor leaves may draw a replacement of another height, and a
        // margin measured with it revealed would no longer hold, so the view would be
        // pulled back past where it started.
        let fits = |l: usize| {
            let g = self.revealing(l);
            let (lo, hi) = g.band(l, g.wrap_seg(l, col_on(l)), th, so, max_top);
            (lo..=hi).contains(&top)
        };
        if fits(line) {
            return None;
        }
        let last = self.buf.line_count().saturating_sub(1);
        let g = self.revealing(line);
        let (_, top_max) = g.band(line, g.wrap_seg(line, col_on(line)), th, so, max_top);
        let down = top > top_max;
        let mut l = if down {
            top
        } else {
            line.min(top + th).min(last)
        };
        while !fits(l) {
            let next = if down {
                self.fold_at(l).map_or(l, |f| f.end) + 1
            } else {
                let p = l.saturating_sub(1);
                self.fold_at(p).map_or(p, |f| f.start)
            };
            if (down && next > last) || (!down && next < top) || next == l {
                break;
            }
            l = next;
        }
        Some(l)
    }
}

impl Editor {
    /// Whether the focused window scrolls by screen row: `'displaymotion'` on a
    /// wrapping window with room to wrap into. Only then can its view open partway
    /// through a line ([`TopSkip`](super::windows::TopSkip)).
    pub(crate) fn scrolls_by_row(&self) -> bool {
        let o = &self.windows.cur().options;
        o.displaymotion && o.wrap && self.text_width() > 0
    }

    /// The screen rows of the focused window's top line scrolled off above it (`0`
    /// unless the view opens partway through that line).
    pub(crate) fn top_skip(&self) -> usize {
        self.windows.cur().skip_at(self.top)
    }

    /// Place the focused window's view at `(top, skip)`: its top line, and how many
    /// of that line's screen rows are scrolled off above the window.
    pub(crate) fn set_top_pos(&mut self, (top, skip): (usize, usize)) {
        self.top = top;
        let buffer = self.windows.cur().buffer;
        self.windows.cur_mut().top_skip = (skip > 0).then_some(super::windows::TopSkip {
            buffer,
            line: top,
            rows: skip,
        });
    }

    /// Window `win`'s [`top_skip`](Self::top_skip), from its live top when focused
    /// and its stashed one otherwise, as the window can show it now. `0` for an
    /// unknown window. Only the focused window's view is clamped every frame
    /// ([`ensure_visible`](Self::ensure_visible)); another keeps the skip it was left
    /// with while its top line shrinks under an edit, or its `'wrap'` or
    /// `'displaymotion'` goes off, so it is checked here, where every reader (the
    /// frame, the mirror, `WinScrolled`, a click) gets it.
    pub fn window_top_skip(&self, win: WindowId) -> usize {
        let Some((_, t)) = self.any_tab_tree_of_window(win) else {
            return 0;
        };
        let w = t.get(win);
        let top = if win == self.windows.current {
            self.top
        } else {
            w.saved_top
        };
        let skip = w.skip_at(top);
        if skip == 0 || !(w.options.displaymotion && w.options.wrap) {
            return 0;
        }
        match self.window_row_geom(win) {
            Some(g) if g.fold_at(top).is_none() => skip.min(g.pos_rows(top).saturating_sub(1)),
            _ => 0,
        }
    }

    /// How many screen columns of window `win`'s top line are scrolled off above it
    /// (vim's `winsaveview().skipcol`): the start column of the first wrap row its
    /// view shows. `0` when the view opens on the whole line, or partway through the
    /// `virt_lines` drawn above it.
    pub fn window_top_skipcol(&self, win: WindowId) -> usize {
        let skip = self.window_top_skip(win);
        if skip == 0 {
            return 0;
        }
        let Some((top, _)) = self.window_scroll(win) else {
            return 0;
        };
        let Some(g) = self.window_row_geom(win) else {
            return 0;
        };
        match skip.checked_sub(g.virt_above(top)) {
            Some(seg) if seg > 0 => g.seg_start_col(top, seg),
            _ => 0,
        }
    }

    /// The [`RowGeom`] of the focused window.
    pub(crate) fn row_geom(&self) -> RowGeom<'_> {
        RowGeom::new(
            self.buffer(),
            self.windows.cur(),
            self.text_width(),
            self.reveal_line(),
        )
    }

    /// The focused window's line a `virt_lines_replace` mark leaves showing its text:
    /// the drawn caret's (a modeless selection's head, which can be a line past the
    /// cursor), else the cursor's. The view reveals the same line.
    pub(crate) fn reveal_line(&self) -> usize {
        self.modeless_caret_head()
            .map_or(self.cursor.line, |h| h.line)
            .min(self.buffer().line_count().saturating_sub(1))
    }

    /// The [`RowGeom`] of window `win` in whichever tree holds it, or `None` for
    /// an unknown window. Measured from the window's own options, folds, buffer and
    /// width, so it agrees with [`row_geom`](Self::row_geom) for the focused one.
    pub(crate) fn window_row_geom(&self, win: WindowId) -> Option<RowGeom<'_>> {
        // Any tab's: a window in a background tab keeps its view, and is measured
        // the same as one on screen.
        let (_, tree) = self.any_tab_tree_of_window(win)?;
        let w = tree.get(win);
        let buf = &self.buffers.get(w.buffer).buffer;
        // The focused window's cursor is the editor's live one; another window's is
        // the one it stashed.
        let cursor_line = if win == self.current_window_id() {
            self.reveal_line()
        } else {
            // A stashed cursor can sit past a buffer that shrank meanwhile; the view
            // clamps it, and reveals the line it lands on.
            w.saved_cursor.line.min(buf.line_count().saturating_sub(1))
        };
        Some(RowGeom::new(
            buf,
            w,
            self.window_text_width(w, buf),
            cursor_line,
        ))
    }
}
