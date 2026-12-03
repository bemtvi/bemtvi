//! Unicode-aware column math over a single line of text.
//!
//! Cursor columns are stored as byte offsets (the rope's native metric and
//! vim's column model), but *movement* steps by grapheme cluster and *display*
//! accounts for wide characters and tabs. These pure helpers convert between
//! byte offset, grapheme boundary, and virtual (screen) column over a line
//! `&str`. ASCII is handled correctly either way (each ASCII char is its own
//! single-byte grapheme); [`floor_grapheme`] additionally takes an ASCII-neighbour
//! fast path to skip grapheme segmentation on the cursor hot path.

use std::borrow::Cow;
use std::iter::Peekable;

use unicode_segmentation::{GraphemeCursor, GraphemeIndices, UnicodeSegmentation};
use unicode_width::UnicodeWidthStr;

/// Default tab-stop width in cells — the fallback used where no buffer-local
/// `tabstop` is in scope (e.g. panel rendering, some LSP column math). Buffer
/// text uses [`crate::options::BufferOptions::effective_tabstop`] instead.
pub const TABSTOP: usize = 8;

/// Whether every byte is printable ASCII (`0x20..0x7f`): one single-cell grapheme each.
fn all_printable_ascii(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| (0x20..0x7f).contains(&b))
}

/// [`all_printable_ascii`], also admitting tabs — nothing [`control_width`] substitutes.
fn all_printable_ascii_or_tab(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|&b| (0x20..0x7f).contains(&b) || b == b'\t')
}

/// Byte offset of the grapheme boundary immediately after `byte` (clamped to
/// the end of `line`). Returns `line.len()` when there is no following grapheme.
pub fn next_grapheme(line: &str, byte: usize) -> usize {
    let byte = floor_grapheme(line, byte);
    line[byte..]
        .grapheme_indices(true)
        .nth(1)
        .map_or(line.len(), |(i, _)| byte + i)
}

/// Byte offset of the grapheme boundary immediately before `byte` (clamped to 0).
pub fn prev_grapheme(line: &str, byte: usize) -> usize {
    let byte = floor_grapheme(line, byte);
    line[..byte]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i)
}

/// Snap `byte` down to the nearest grapheme-cluster boundary (a no-op for ASCII
/// or when already on a boundary). Returns `line.len()` for `byte >= line.len()`.
pub fn floor_grapheme(line: &str, byte: usize) -> usize {
    if byte >= line.len() {
        return line.len();
    }
    // Fast path (the common case, and this is on the cursor hot path): between two
    // ASCII characters there is always a grapheme boundary except inside a CRLF, so
    // `byte` is one. Looking at the two neighbours keeps this O(1) — a scan of the
    // whole line here made every cursor step on a huge line cost the line.
    let b = line.as_bytes();
    if b[byte].is_ascii()
        && (byte == 0 || (b[byte - 1].is_ascii() && !(b[byte - 1] == b'\r' && b[byte] == b'\n')))
    {
        return byte;
    }
    let mut byte = byte;
    while !line.is_char_boundary(byte) {
        byte -= 1;
    }
    // Otherwise ask the segmenter about this one spot; it reads only the context
    // the boundary rules need, not the line from its start.
    let mut cursor = GraphemeCursor::new(byte, line.len(), true);
    if cursor.is_boundary(line, 0).unwrap_or(false) {
        return byte;
    }
    cursor.prev_boundary(line, 0).ok().flatten().unwrap_or(0)
}

/// [`floor_grapheme`] over bytes that may not be UTF-8. A malformed sequence (what
/// `String::from_utf8_lossy` turns into one U+FFFD) is a character of its own, so an
/// offset inside one snaps to its start. Offsets are `bytes`' own, never shifted by a
/// lossy conversion. Returns `bytes.len()` for `byte >= bytes.len()`.
pub fn floor_grapheme_bytes(bytes: &[u8], byte: usize) -> usize {
    let mut start = 0;
    for chunk in bytes.utf8_chunks() {
        let valid_end = start + chunk.valid().len();
        if byte < valid_end {
            return start + floor_grapheme(chunk.valid(), byte - start);
        }
        let end = valid_end + chunk.invalid().len();
        if byte < end {
            return valid_end;
        }
        start = end;
    }
    bytes.len()
}

/// [`next_grapheme`] over bytes that may not be UTF-8, a malformed sequence being one
/// character (see [`floor_grapheme_bytes`]). Returns `bytes.len()` when there is no
/// following grapheme.
pub fn next_grapheme_bytes(bytes: &[u8], byte: usize) -> usize {
    let mut start = 0;
    for chunk in bytes.utf8_chunks() {
        let valid_end = start + chunk.valid().len();
        if byte < valid_end {
            // The end of a valid run is a boundary: a malformed sequence or the end
            // of `bytes` follows it.
            return start + next_grapheme(chunk.valid(), byte - start);
        }
        let end = valid_end + chunk.invalid().len();
        if byte < end {
            return end;
        }
        start = end;
    }
    bytes.len()
}

/// The grapheme clusters in `bytes`, a malformed sequence counting as one (see
/// [`floor_grapheme_bytes`]).
pub fn grapheme_count_bytes(bytes: &[u8]) -> usize {
    bytes
        .utf8_chunks()
        .map(|c| c.valid().graphemes(true).count() + usize::from(!c.invalid().is_empty()))
        .sum()
}

/// Display width of `s` in screen cells — wide characters count as two (via
/// `unicode-width`), with no tab handling (callers use it for short tab-free
/// strings like tabline cells, where there are no tabs to expand).
pub fn display_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// Cells `s` takes on the clients' grapheme grid: each cluster measured on its own,
/// which is how they lay out spliced text such as inline `virt_text`.
pub fn grapheme_cells(s: &str) -> usize {
    s.graphemes(true).map(UnicodeWidthStr::width).sum()
}

/// The column text column `col` paints at once a line's inline cells are counted:
/// `splices` are `(anchor, width)` ascending by anchor, and a splice comes right before
/// the text at its anchor. The line's one screen-column space, which `leftcol` counts in.
pub fn painted_col(col: usize, splices: &[(usize, usize)]) -> usize {
    col + splices
        .iter()
        .take_while(|s| s.0 <= col)
        .map(|s| s.1)
        .sum::<usize>()
}

/// The column the cells of text column `col` start at, its own inline text included:
/// [`painted_col`] less the splices anchored on it. Neovim sizes a character with its
/// inline text, so this is the left edge a scroll must reach to show it whole.
pub fn painted_start(col: usize, splices: &[(usize, usize)]) -> usize {
    col + splices
        .iter()
        .take_while(|s| s.0 < col)
        .map(|s| s.1)
        .sum::<usize>()
}

/// Where a horizontal scroll leaves one row. See [`row_scroll`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowScroll {
    /// The text column the row's visible part starts from: `leftcol` less every inline
    /// cell the scroll hides. A row with nothing spliced left of it has `leftcol`.
    pub left: usize,
    /// How many leading splices are entirely hidden.
    pub hidden: usize,
    /// Cells hidden of the splice after those, the one the scroll falls inside.
    pub skip: usize,
}

/// Apply `leftcol`, a column of the line's text and inline cells together, to a row's
/// `splices` (`(anchor, width)` in paint order). Neovim's `w_leftcol` model: a splice
/// the scroll falls inside shows the rest of its cells, and past a whole one the text
/// after it stays where its cells put it.
pub fn row_scroll(leftcol: usize, splices: &[(usize, usize)]) -> RowScroll {
    let mut shift = 0;
    for (i, &(anchor, width)) in splices.iter().enumerate() {
        let start = anchor + shift;
        if leftcol <= start {
            return RowScroll {
                left: leftcol - shift,
                hidden: i,
                skip: 0,
            };
        }
        if leftcol < start + width {
            let skip = leftcol - start;
            return RowScroll {
                left: leftcol - shift - skip,
                hidden: i,
                skip,
            };
        }
        shift += width;
    }
    RowScroll {
        left: leftcol - shift,
        hidden: splices.len(),
        skip: 0,
    }
}

/// `s` without its first `cells` cells. A wide character the cut falls inside leaves a
/// blank for its remaining cell, so what follows keeps its column.
pub fn skip_cells(s: &str, cells: usize) -> String {
    let mut left = cells;
    let mut out = String::new();
    for g in s.graphemes(true) {
        let w = UnicodeWidthStr::width(g);
        if left == 0 {
            out.push_str(g);
        } else if left >= w {
            left -= w;
        } else {
            out.extend(std::iter::repeat_n(' ', w - left));
            left = 0;
        }
    }
    out
}

/// The number of display **rows** `lines` occupy when soft-wrapped to `width` columns
/// — the height a `wrap`ped float needs to show the content without clipping, since a
/// single long line (a reflowed markdown paragraph) spans several rows. Each line is
/// segmented by [`wrap_segments_indented`], the same function that lays the rows out,
/// so the count matches the paint exactly: `tabstop` expands tabs as the window will,
/// and under `linebreak` a row that ends early to keep a word whole is still a row.
/// (Counting `ceil(cells / width)` instead would under-count every such row and clip
/// the tail of the float.) A blank line still costs its row. With `wrap` off, or a
/// zero width, it is just the line count — each line truncates to one row.
pub fn wrapped_row_count(
    lines: &[String],
    width: usize,
    tabstop: usize,
    wrap: bool,
    linebreak: bool,
) -> usize {
    if !wrap || width == 0 {
        return lines.len();
    }
    lines
        .iter()
        .map(|l| wrap_segments_indented(l, tabstop, width, 0, linebreak, &[]).len())
        .sum()
}

/// Virtual (screen-cell) column of byte offset `byte`: the cells occupied by
/// `line[..byte]`, with tabs expanding to the next multiple of `tabstop` and
/// wide characters counting as two (via `unicode-width`). If `byte` is not on a
/// grapheme boundary it is first snapped down to the nearest one.
pub fn virtcol(line: &str, byte: usize, tabstop: usize) -> usize {
    // Printable ASCII through `byte` (inclusive, so no combining mark follows it) is
    // one cell per byte: skip the grapheme walk, which dominated a frame scrolled far
    // into a huge line.
    let byte = byte.min(line.len());
    if all_printable_ascii(&line.as_bytes()[..(byte + 1).min(line.len())]) {
        return byte;
    }
    let byte = floor_grapheme(line, byte);
    let mut col = 0;
    for g in line[..byte].graphemes(true) {
        col += grapheme_width(g, col, tabstop);
    }
    col
}

/// Display cells `s` takes when it starts at screen column `start_col`: what the
/// window paints for it, tabs expanding to the next multiple of `tabstop` (counted from
/// `start_col`), wide characters as two, combining marks as none, and control
/// characters at the width of their `^X` / `<xx>` substitution. The width of `s`
/// itself, not the column it ends at. vim's `strdisplaywidth`.
pub fn str_display_width(s: &str, start_col: usize, tabstop: usize) -> usize {
    if all_printable_ascii(s.as_bytes()) {
        return s.len();
    }
    let tabstop = tabstop.max(1);
    let mut col = start_col;
    for g in s.graphemes(true) {
        col += grapheme_width(g, col, tabstop);
    }
    col - start_col
}

/// Display width of the grapheme the cursor sits on at byte offset `byte` — how
/// many screen cells a block cursor should cover. A tab, a wide (CJK / emoji)
/// grapheme, and the `^X` / `<xx>` control-char substitutions all report their
/// full cell span, so the cursor envelops the whole token rather than its first
/// cell. At or past end-of-line (no grapheme there) the width is `1` — the
/// cursor's own empty cell. Never returns `0`, so a zero-width combining grapheme
/// still gets a one-cell cursor.
pub fn cursor_cell_width(line: &str, byte: usize, tabstop: usize) -> usize {
    let start = floor_grapheme(line, byte);
    cursor_cell_width_at(line, byte, virtcol(line, start, tabstop), tabstop)
}

/// [`cursor_cell_width`] for a cursor whose (floored) column `col` is already known,
/// sparing the walk from the line's start that only a tab's width needs.
pub fn cursor_cell_width_at(line: &str, byte: usize, col: usize, tabstop: usize) -> usize {
    let start = floor_grapheme(line, byte);
    match line[start..].graphemes(true).next() {
        Some(g) => grapheme_width(g, col, tabstop).max(1),
        None => 1,
    }
}

/// One soft-wrap display segment of a line: the byte range it covers and the
/// screen column where it begins within the (continuous) line. The first segment
/// always starts at byte 0 / column 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrapSeg {
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_col: usize,
}

/// Split `line` into soft-wrap display segments for a `width`-cell text area: each
/// holds at most `width` screen cells, broken on grapheme boundaries with tab- and
/// wide-char-aware widths (vim wraps on display columns). With `width == 0` or a
/// line that fits in `width` cells, a single segment spans the whole line.
///
/// A grapheme wider than `width` (a wide char in a 1-cell window) still gets its
/// own segment rather than an empty one. (Tabs inside a *continuation* segment use
/// the original column grid for the break math; a client re-expanding the raw
/// segment text from screen column 0 may drift on tab-heavy wrapped lines — a
/// documented v1 limitation. Leading indentation, the common case, sits on the
/// first segment and is unaffected.)
pub fn wrap_segments(line: &str, tabstop: usize, width: usize) -> Vec<WrapSeg> {
    wrap_segments_indented(line, tabstop, width, 0, false, &[])
}

/// A window's soft-wrap config — where a row may break (`'linebreak'`) and the
/// continuation prefix drawn once it does (`'breakindent'`, `'showbreak'`, and the
/// `'breakindentopt'` `sbr` flag) — bundled so the wrap helpers thread one `Copy`
/// value. Borrows the showbreak string.
#[derive(Clone, Copy, Default)]
pub struct WrapOpts<'a> {
    /// `'linebreak'`: break a wrapped row at a blank rather than mid-word (see
    /// [`wrap_segments_indented`]).
    pub linebreak: bool,
    /// `'breakindent'`: indent continuation rows to the wrapped line's own indent.
    pub breakindent: bool,
    /// `'showbreak'`: the marker drawn at the start of each continuation row.
    pub showbreak: &'a str,
    /// `'breakindentopt'` contains `sbr`: draw `'showbreak'` *within* the breakindent
    /// (subtract its width from the indent) so the wrapped text still aligns under the
    /// line's indent. Default (`false`) is vim's additive prefix: breakindent then the
    /// marker, so the text sits one marker-width past the indent.
    pub sbr: bool,
    /// `'list'` draws an `eol` glyph one cell past the end of every line, so a line
    /// takes one cell more than its text (see [`window_wrap_segments`]).
    pub eol: bool,
}

/// The `'breakindent'`/`'showbreak'` continuation prefix for `line`: the string drawn
/// at the start of every soft-wrap continuation row, and its display width in cells.
/// Matches vim's draw order (`drawline.c`): by default the breakindent (the line's
/// own indent) is laid down first and `'showbreak'` follows right before the wrapped
/// text — so the text sits `showbreak`-width past the indent. With `'breakindentopt'`
/// `sbr` the marker is drawn first and the breakindent is reduced by its width, so the
/// text aligns exactly under the indent. The total width is clamped to `width - 1` so
/// a continuation row always keeps at least one text cell. Returns `("", 0)` when
/// neither option applies (the common case), so callers add no prefix.
pub fn break_prefix(line: &str, tabstop: usize, width: usize, wo: WrapOpts) -> (String, usize) {
    let (prefix, total, _) = break_prefix_parts(line, tabstop, width, wo);
    (prefix, total)
}

/// The row-local `[start, end)` cells the `'showbreak'` marker takes in the
/// continuation prefix [`break_prefix`] builds for `line`, or `None` when it draws none:
/// the cells to paint in `NonText`, as vim does, so the marker reads as chrome.
pub fn break_marker_cells(
    line: &str,
    tabstop: usize,
    width: usize,
    wo: WrapOpts,
) -> Option<(usize, usize)> {
    break_prefix_parts(line, tabstop, width, wo).2
}

/// [`break_prefix`] and, beside it, where in the prefix the marker sits.
fn break_prefix_parts(
    line: &str,
    tabstop: usize,
    width: usize,
    wo: WrapOpts,
) -> (String, usize, Option<(usize, usize)>) {
    if width == 0 || (!wo.breakindent && wo.showbreak.is_empty()) {
        return (String::new(), 0, None);
    }
    let sbr_w = display_width(wo.showbreak);
    let indent = if wo.breakindent {
        // Display width of the line's leading whitespace (the breakindent amount).
        let fnb = line.len() - line.trim_start_matches([' ', '\t']).len();
        virtcol(line, fnb, tabstop)
    } else {
        0
    };
    // vim's `bri`: the breakindent amount, reduced by the marker width under `sbr`.
    let bri = if wo.sbr {
        indent.saturating_sub(sbr_w)
    } else {
        indent
    };
    let total = (bri + sbr_w).min(width.saturating_sub(1));
    if total == 0 {
        return (String::new(), 0, None);
    }
    // The marker fitted to at most `total` cells (truncated if it alone overflows),
    // and the breakindent spaces filling the rest.
    let marker = truncate_to_width(wo.showbreak, tabstop, total);
    let marker_w = display_width(&marker);
    let spaces = " ".repeat(total - marker_w);
    // Draw order (see the doc / `drawline.c`): `sbr` → marker then indent; default →
    // indent then marker (the marker sits right before the wrapped text).
    let (prefix, at) = if wo.sbr {
        (format!("{marker}{spaces}"), 0)
    } else {
        (format!("{spaces}{marker}"), total - marker_w)
    };
    let cells = (marker_w > 0).then_some((at, at + marker_w));
    (prefix, total, cells)
}

/// `s` truncated to at most `width` display cells, on a grapheme boundary.
fn truncate_to_width(s: &str, tabstop: usize, width: usize) -> String {
    let mut out = String::new();
    let mut w = 0;
    for g in s.graphemes(true) {
        let gw = grapheme_width(g, w, tabstop);
        if w + gw > width {
            break;
        }
        out.push_str(g);
        w += gw;
    }
    out
}

/// The continuation-indent width [`wrap_segments_indented`] takes — the prefix cells
/// reserved on each continuation row (see [`break_prefix`]).
pub fn cont_indent(line: &str, tabstop: usize, width: usize, wo: WrapOpts) -> usize {
    break_prefix(line, tabstop, width, wo).1
}

/// [`wrap_segments`] with a `'breakindent'` / `'showbreak'` **continuation indent**
/// and vim's `'linebreak'` word-aware breaking.
///
/// `cont_indent` leading cells of every continuation row are reserved for the
/// indent / marker prefix, so a continuation segment wraps into `width -
/// cont_indent` text cells rather than the full `width`. The first segment keeps the
/// full `width` (its row has no prefix). `cont_indent` is clamped so a continuation
/// row always keeps at least one text cell. `start_col` stays the segment's column
/// in the original line grid (the prefix is not part of it — the caller bakes the
/// prefix onto the row text and shifts overlays by `cont_indent` separately).
///
/// With `linebreak`, a row that would break mid-word backs up to the start of that
/// word instead: the break lands right after the last **blank** run (space / tab) of
/// the row, so the blanks stay on the row they ended and the whole word moves down
/// together. bemtvi breaks on WORD boundaries — blanks only — where vim consults its
/// `'breakat'` set (which also splits on `-`, `.`, `/`, … mid-word); a word with no
/// blank before it in the row still hard-breaks at the edge, so an over-long word
/// (a URL, a path) — or one that an indent alone precedes — fills its rows rather
/// than leaving them empty.
///
/// `splices` are the line's inline cells ([`Buffer::inline_splices`]): `(anchor text
/// column, width)` ascending by anchor. Each takes room on the row holding its anchor,
/// so that row covers fewer text columns; `start_col` stays a text column. A splice
/// that doesn't fit what's left of its row moves down whole with its anchor character,
/// so a label is never split. One wider than a whole row starts a row and is clipped
/// there. One anchored past the text, without room, gets a final row of its own.
///
/// [`Buffer::inline_splices`]: crate::buffer::Buffer::inline_splices
pub fn wrap_segments_indented(
    line: &str,
    tabstop: usize,
    width: usize,
    cont_indent: usize,
    linebreak: bool,
    splices: &[(usize, usize)],
) -> Vec<WrapSeg> {
    if width == 0 {
        return vec![WrapSeg {
            start_byte: 0,
            end_byte: line.len(),
            start_col: 0,
        }];
    }
    // Keep ≥ 1 text cell per continuation row even with a wide prefix.
    let cont_indent = cont_indent.min(width.saturating_sub(1));
    let mut segs = Vec::new();
    let mut seg_start_byte = 0;
    let mut seg_start_col = 0;
    let mut col = 0;
    let mut byte = 0;
    // `'linebreak'` bookkeeping, maintained as the walk goes so a break costs O(1)
    // instead of re-scanning the row backwards (a long line wraps into many rows, and
    // a backwards scan per row would make laying one out quadratic in its length):
    // `word_start` is the first grapheme of the row's last word — the byte/column a
    // break backs up to — `after_blank` remembers that the previous grapheme was a
    // blank, so the *next* non-blank opens a new word, and `seen_word` gates the
    // candidate on the row already holding a word, so backing up never leaves a row
    // of nothing but the line's indent.
    let mut word_start: Option<(usize, usize)> = None;
    let mut after_blank = false;
    let mut seen_word = false;
    // The next splice not yet placed, and the inline cells on the current row.
    let mut next_splice = 0;
    let mut row_inline = 0;
    for g in line.graphemes(true) {
        let w = grapheme_width(g, col, tabstop);
        let reached = next_splice;
        while next_splice < splices.len() && splices[next_splice].0 <= col {
            next_splice += 1;
        }
        let pending: usize = splices[reached..next_splice].iter().map(|s| s.1).sum();
        // The current row's usable width: full for the first segment, reduced by the
        // continuation indent for every later one.
        let avail = if seg_start_byte == 0 {
            width
        } else {
            width - cont_indent
        };
        // Break *before* a grapheme that would overflow the current row, but never
        // emit an empty row (so an over-wide grapheme still occupies its own row).
        if col + row_inline + pending + w > seg_start_col + avail && byte > seg_start_byte {
            // Under `'linebreak'`, back the break up to the start of the word being
            // split — but only when that word actually started inside this row, else
            // there is nothing to move down and the row breaks at the edge.
            let (brk_byte, brk_col) = match word_start {
                Some(ws) if linebreak && ws.0 > seg_start_byte => ws,
                _ => (byte, col),
            };
            segs.push(WrapSeg {
                start_byte: seg_start_byte,
                end_byte: brk_byte,
                start_col: seg_start_col,
            });
            seg_start_byte = brk_byte;
            seg_start_col = brk_col;
            // Only the splices anchored in a word that moved down come along.
            row_inline = splices[..reached]
                .iter()
                .filter(|s| s.0 >= brk_col)
                .map(|s| s.1)
                .sum();
            // The word that moved down starts the new row, so it is no longer a break
            // candidate; the next blank run opens the next one.
            word_start = None;
            seen_word = false;
        }
        if is_blank(g) {
            after_blank = true;
        } else {
            if after_blank && seen_word {
                word_start = Some((byte, col));
            }
            after_blank = false;
            seen_word = true;
        }
        row_inline += pending;
        col += w;
        byte += g.len();
    }
    // Splices anchored past the text sit after it, on a row of their own if need be.
    let pending: usize = splices[next_splice..].iter().map(|s| s.1).sum();
    let avail = if seg_start_byte == 0 {
        width
    } else {
        width - cont_indent
    };
    if pending > 0 && col + row_inline + pending > seg_start_col + avail && byte > seg_start_byte {
        segs.push(WrapSeg {
            start_byte: seg_start_byte,
            end_byte: byte,
            start_col: seg_start_col,
        });
        seg_start_byte = byte;
        seg_start_col = col;
    }
    segs.push(WrapSeg {
        start_byte: seg_start_byte,
        end_byte: line.len(),
        start_col: seg_start_col,
    });
    segs
}

/// A window's soft-wrap rows for `line`: [`wrap_segments_indented`] under the window's
/// [`WrapOpts`], plus — when `'list'` draws an `eol` glyph and the line's last row has
/// no cell left for it — one more, empty row at the line's end for the glyph, as vim
/// does. Every caller that counts a window's rows (layout, cursor row, scrolling,
/// `gj`/`gk`, the mouse) goes through this, so the extra row is real to all of them,
/// not just drawn.
pub fn window_wrap_segments(
    line: &str,
    tabstop: usize,
    width: usize,
    cont_indent: usize,
    wo: WrapOpts,
    splices: &[(usize, usize)],
) -> Vec<WrapSeg> {
    let mut segs = wrap_segments_indented(line, tabstop, width, cont_indent, wo.linebreak, splices);
    if !wo.eol || width == 0 {
        return segs;
    }
    let last = *segs.last().expect("at least one segment");
    let avail = if last.start_byte == 0 {
        width
    } else {
        width - cont_indent.min(width.saturating_sub(1))
    };
    let cols = virtcol(line, line.len(), tabstop);
    let inline: usize = splices
        .iter()
        .filter(|s| s.0 >= last.start_col)
        .map(|s| s.1)
        .sum();
    if cols - last.start_col + inline >= avail {
        segs.push(WrapSeg {
            start_byte: line.len(),
            end_byte: line.len(),
            start_col: cols,
        });
    }
    segs
}

/// Whether `g` is a blank — a space or a tab, vim's WORD separators. Judged on the
/// grapheme's first char, so a space carrying combining marks still separates.
fn is_blank(g: &str) -> bool {
    matches!(g.chars().next(), Some(' ') | Some('\t'))
}

/// A byte-offset → virtual-column mapper for a single line that answers a
/// **non-decreasing** sequence of queries by walking the line's graphemes at
/// most once across all of them — amortized O(1) per query, versus
/// [`virtcol`]'s O(byte) re-walk from column 0 on every call.
///
/// This is the projection hot path: per redraw, each visible row maps the
/// `(start, end)` byte offsets of every syntax span / search match / selection
/// to screen columns. Those offsets arrive sorted (spans are non-overlapping
/// and left-to-right), so a single forward walk serves them all instead of the
/// O(line_len × spans) re-scan a bare `virtcol` per offset would cost.
///
/// Correctness does not depend on the ordering: a query that moves *backwards*
/// transparently restarts the walk from the start of the line, so any order
/// yields the same result `virtcol` would — only the amortization is lost.
/// Pure-ASCII tab-free lines (the common case) skip the walk entirely, since
/// there `virtcol == byte`.
pub struct LineVirtcol<'a> {
    line: &'a str,
    tabstop: usize,
    /// Pure ASCII with no tab ⇒ every byte is one cell, so `virtcol == byte`.
    simple: bool,
    /// Grapheme walk state for the general path: the iterator's front sits at
    /// byte `walked_byte`, which is at virtual column `walked_col`.
    graphemes: Peekable<GraphemeIndices<'a>>,
    /// Where the walk starts (see [`from_seg`](Self::from_seg)); `0`, `0` for a
    /// whole-line mapper.
    seed_byte: usize,
    seed_col: usize,
    walked_byte: usize,
    walked_col: usize,
}

impl<'a> LineVirtcol<'a> {
    /// Build a mapper for `line`. The O(line_len) `simple` scan is paid once per
    /// line, replacing the per-offset re-walk.
    pub fn new(line: &'a str, tabstop: usize) -> Self {
        Self::from_seg(line, tabstop, 0, 0)
    }

    /// A mapper that starts walking at byte `start_byte` of `line`, known to sit at
    /// virtual column `start_col` (a wrap row's start), so a row deep inside a huge
    /// line costs the row rather than everything before it. Any byte up to
    /// `start_byte` maps to `start_col`: a span or anchor before the row clips to the
    /// row's start, which is where a caller clipping to the row puts it anyway.
    /// `start_byte` must be a grapheme boundary.
    pub fn from_seg(line: &'a str, tabstop: usize, start_byte: usize, start_col: usize) -> Self {
        let start_byte = start_byte.min(line.len());
        // The 1-byte-1-cell shortcut holds only for printable ASCII: a tab expands,
        // and C0 controls / DEL are ASCII yet render as 2-cell `^X` tokens (see
        // [`grapheme_width`] / [`control_width`]). `is_ascii_control` covers both the
        // C0 range and DEL, so excluding it (plus the high bytes) keeps the fast path
        // correct on lines with embedded control chars.
        let rest = &line[start_byte..];
        let simple = rest.bytes().all(|b| b.is_ascii() && !b.is_ascii_control());
        LineVirtcol {
            line,
            tabstop,
            simple,
            graphemes: rest.grapheme_indices(true).peekable(),
            seed_byte: start_byte,
            seed_col: start_col,
            walked_byte: start_byte,
            walked_col: start_col,
        }
    }

    /// Virtual column of byte offset `byte` (snapped down to a grapheme boundary,
    /// exactly as [`virtcol`] does). Cheapest when called with non-decreasing
    /// `byte` values.
    pub fn at(&mut self, byte: usize) -> usize {
        if byte <= self.seed_byte {
            return self.seed_col;
        }
        if self.simple {
            return self.seed_col + byte.min(self.line.len()) - self.seed_byte;
        }
        // A backward query can't be served by the forward walk — restart it.
        if byte < self.walked_byte {
            self.graphemes = self.line[self.seed_byte..]
                .grapheme_indices(true)
                .peekable();
            self.walked_byte = self.seed_byte;
            self.walked_col = self.seed_col;
        }
        // Consume every grapheme that ends at or before `byte` (one extending
        // past `byte` would be the grapheme `byte` floors into — excluded, matching
        // `virtcol`/`floor_grapheme`). The walk's offsets are relative to the seed.
        while let Some(&(rel, g)) = self.graphemes.peek() {
            let start = self.seed_byte + rel;
            if start + g.len() > byte {
                break;
            }
            self.walked_col += grapheme_width(g, self.walked_col, self.tabstop);
            self.walked_byte = start + g.len();
            self.graphemes.next();
        }
        self.walked_col
    }
}

/// Byte offset of the grapheme whose cell span covers virtual column `target`
/// (or `line.len()` when `target` is at or past the end). Used to land vertical
/// motion on the column nearest the remembered one.
pub fn byte_at_virtcol(line: &str, target: usize, tabstop: usize) -> usize {
    // One cell per byte over a printable-ASCII head (see `virtcol`).
    let n = target.saturating_add(1).min(line.len());
    if all_printable_ascii(&line.as_bytes()[..n]) {
        return target.min(line.len());
    }
    let mut col = 0;
    for (i, g) in line.grapheme_indices(true) {
        let w = grapheme_width(g, col, tabstop);
        if col + w > target || (w == 0 && col == target) {
            return i;
        }
        col += w;
    }
    line.len()
}

/// [`byte_at_virtcol`] walking from byte `start_byte` of `line`, known to sit at
/// column `start_col` (a wrap row's start, a grapheme boundary), so a target on a row
/// deep inside a huge line costs the row. A `target` before `start_col` answers
/// `start_byte`.
pub fn byte_at_virtcol_from(
    line: &str,
    tabstop: usize,
    start_byte: usize,
    start_col: usize,
    target: usize,
) -> usize {
    let start_byte = start_byte.min(line.len());
    if target <= start_col {
        return start_byte;
    }
    start_byte + byte_at_virtcol_seeded(&line[start_byte..], start_col, target, tabstop)
}

/// The walk of [`byte_at_virtcol`] over `rest`, whose first byte sits at column
/// `col`; the answer is relative to `rest`.
fn byte_at_virtcol_seeded(rest: &str, mut col: usize, target: usize, tabstop: usize) -> usize {
    let n = (target - col).saturating_add(1).min(rest.len());
    if all_printable_ascii(&rest.as_bytes()[..n]) {
        return (target - col).min(rest.len());
    }
    for (i, g) in rest.grapheme_indices(true) {
        let w = grapheme_width(g, col, tabstop);
        if col + w > target || (w == 0 && col == target) {
            return i;
        }
        col += w;
    }
    rest.len()
}

/// One invisible character `'list'` draws visibly: the byte range `[start, end)` of
/// the line it covers and the glyphs drawn in its place. The glyphs always cover as
/// many cells as the original did (a tab's full width, one cell for a space or nbsp),
/// so every column computed from the buffer text stays valid on the drawn row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListSub {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// The `'list'` substitutions for `line` under `lcs`, in byte order. `line` is the
/// line from its start, possibly only a head of it (a `nowrap` row's visible part);
/// `trail_start` is the byte where the *whole* line's trailing run of blanks begins
/// (see [`Buffer::trailing_blank_start`](crate::Buffer::trailing_blank_start)), since
/// a head can't tell whether the blanks it ends on are trailing.
///
/// Precedence, as in neovim: a non-breaking space is `nbsp`; a tab is `tab`; a space
/// in the trailing run is `trail`; a space in the leading run (of a line that isn't
/// all blank) is `leadmultispace` when it is part of a run of two or more, else
/// `lead`, else `space`; any other space is `multispace` when part of a run of two or
/// more, else `space`. A character whose key is absent is not substituted.
pub fn list_subs(
    line: &str,
    trail_start: usize,
    tabstop: usize,
    lcs: &crate::options::ListChars,
) -> Vec<ListSub> {
    list_subs_in(line, 0, line.len(), 0, trail_start, tabstop, lcs)
}

/// Where the run of spaces ending at byte `to` of `bytes` starts (`to` itself when
/// the byte before it is no space). Compared a block at a time against a block of
/// spaces, then byte by byte, so a megabyte-long run costs a few hundred `memcmp`s.
fn space_run_start(bytes: &[u8], to: usize) -> usize {
    const BLOCK: usize = 4096;
    static SPACES: [u8; BLOCK] = [b' '; BLOCK];
    let mut at = to;
    while at >= BLOCK && bytes[at - BLOCK..at] == SPACES {
        at -= BLOCK;
    }
    while at > 0 && bytes[at - 1] == b' ' {
        at -= 1;
    }
    at
}

/// Where the run of blanks (spaces and tabs) starting at byte `from` of `bytes` ends,
/// spaces a block at a time (see [`space_run_start`]).
fn blank_run_end(bytes: &[u8], from: usize) -> usize {
    const BLOCK: usize = 4096;
    static SPACES: [u8; BLOCK] = [b' '; BLOCK];
    let mut at = from.min(bytes.len());
    loop {
        while at + BLOCK <= bytes.len() && bytes[at..at + BLOCK] == SPACES {
            at += BLOCK;
        }
        match bytes.get(at) {
            Some(b' ' | b'\t') => at += 1,
            _ => return at,
        }
    }
}

/// [`list_subs`] for the bytes `[from, to)` of `line` only — one wrap row, whose
/// first byte `from` (a grapheme boundary) sits at column `start_col` — so a row
/// deep inside a huge line costs the row. `line` holds at least the line through
/// `to` (and a byte past it when there is one, which decides whether a last blank
/// is part of a run). The one piece of state the walk carries from earlier in the
/// line, the position inside a run of blanks, is counted rather than replayed: every
/// space of a run is part of it, so the counter advances once per space that takes a
/// repeating glyph, which only where the leading and trailing runs start decides.
pub fn list_subs_in(
    line: &str,
    from: usize,
    to: usize,
    start_col: usize,
    trail_start: usize,
    tabstop: usize,
    lcs: &crate::options::ListChars,
) -> Vec<ListSub> {
    let bytes = line.as_bytes();
    let to = to.min(bytes.len());
    let from = from.min(to);
    let mut out = Vec::new();
    if !bytes[from..to]
        .iter()
        .any(|&b| b == b' ' || b == b'\t' || b >= 0x80)
    {
        return out;
    }
    // The run of spaces `from` falls in starts here (a byte scan, never a grapheme
    // walk). A Prepend character before it (U+0600, …) joins its first space into
    // one grapheme that is no space at all, so the run proper starts one later.
    let mut run_start = space_run_start(bytes, from);
    if run_start < from {
        if let Some(prev) = line[..run_start].chars().next_back() {
            let mut pair = String::with_capacity(8);
            pair.push(prev);
            pair.push(' ');
            if pair.graphemes(true).nth(1).is_none() {
                run_start += 1;
            }
        }
    }
    // The leading run ends at the first non-blank; a line that is blank throughout
    // (its trailing run starts at 0) has no leading run, only a trailing one.
    let lead_on = lcs.lead.is_some() || lcs.leadmultispace.is_some();
    // Where the line's leading run of blanks ends, as far as this row can tell it
    // apart: only rows the leading run reaches need the exact place, so it isn't
    // scanned for from the line's start on every row of a huge line.
    let lead_end = if trail_start == 0 || !lead_on {
        0
    } else if run_start > 0 && bytes[run_start - 1] != b'\t' {
        // A non-blank sits before this row's run of spaces: the leading run ended
        // before it, so to this row it might as well end at 0.
        0
    } else if run_start == 0 {
        // Every byte before `from` is a space: the leading run goes on from here.
        blank_run_end(bytes, from)
    } else {
        bytes
            .iter()
            .position(|&b| b != b' ' && b != b'\t')
            .unwrap_or(bytes.len())
    };
    // Position in the current space run, for the repeating `*multispace` glyphs: the
    // spaces of the run before `from` that took one. None in the trailing run (it
    // takes `trail`); in the leading run, a `leadmultispace` glyph; elsewhere, a
    // `multispace` one.
    let mut run_pos = {
        let untrailed = if lcs.trail.is_some() {
            from.min(trail_start).max(run_start)
        } else {
            from
        };
        let (lead, rest) = if lead_on {
            let split = lead_end.clamp(run_start, untrailed);
            (split - run_start, untrailed - split)
        } else {
            (0, untrailed - run_start)
        };
        lead * usize::from(lcs.leadmultispace.is_some())
            + rest * usize::from(lcs.multispace.is_some())
    };
    let mut col = start_col;
    for (rel, g) in line[from..to].grapheme_indices(true) {
        let i = from + rel;
        let w = grapheme_width(g, col, tabstop);
        col += w;
        let glyph = match g {
            "\t" => {
                run_pos = 0;
                lcs.tab.map(|(x, y, z)| tab_glyphs(x, y, z, w))
            }
            " " => {
                let in_run = bytes.get(i + 1) == Some(&b' ') || (i > 0 && bytes[i - 1] == b' ');
                if !in_run {
                    run_pos = 0;
                }
                let mut cycle = |glyphs: &[char]| {
                    let c = glyphs[run_pos % glyphs.len()];
                    run_pos += 1;
                    c
                };
                let c = if lcs.trail.is_some() && i >= trail_start {
                    lcs.trail
                } else if lead_on && i < lead_end {
                    match &lcs.leadmultispace {
                        Some(ms) if in_run => Some(cycle(ms)),
                        _ => lcs.lead.or(lcs.space),
                    }
                } else {
                    match &lcs.multispace {
                        Some(ms) if in_run => Some(cycle(ms)),
                        _ => lcs.space,
                    }
                };
                c.map(String::from)
            }
            "\u{a0}" | "\u{202f}" => {
                run_pos = 0;
                lcs.nbsp.map(String::from)
            }
            _ => {
                run_pos = 0;
                None
            }
        };
        if let Some(text) = glyph {
            out.push(ListSub {
                start: i,
                end: i + g.len(),
                text,
            });
        }
    }
    out
}

/// A `w`-cell tab drawn with `'listchars'`' `tab:xy[z]`: `x`, then `y` to fill, with
/// `z` on the last cell when given (a one-cell tab is then just `z`).
fn tab_glyphs(x: char, y: char, z: Option<char>, w: usize) -> String {
    let mut s = String::with_capacity(w);
    match z {
        Some(z) if w == 1 => s.push(z),
        Some(z) => {
            s.push(x);
            s.extend(std::iter::repeat_n(y, w - 2));
            s.push(z);
        }
        None => {
            s.push(x);
            s.extend(std::iter::repeat_n(y, w.saturating_sub(1)));
        }
    }
    s
}

/// The edges of a `nowrap` window that `'listchars'`' `extends` / `precedes` markers
/// sit on: it shows columns `[leftcol, leftcol + width)`, and its drawn cursor is at
/// `(line, virtual column)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListEdges {
    pub leftcol: usize,
    pub width: usize,
    pub cursor: (usize, usize),
}

/// Where `'listchars'`' `extends` / `precedes` markers go on buffer line `line`'s
/// `nowrap` row: `(column, glyph)` pairs, `extends` first so a `precedes` on the same
/// column (a one-cell window) wins. `text` is the row's head of the line; `clipped`
/// says the head stops before the line does, and `eol` that an `eol` glyph follows
/// the text (it is a cell of the line like any other).
///
/// `extends` goes on the last visible column when the line has a cell past it;
/// `precedes` on the first when `leftcol` hides text and the line still reaches the
/// window (vim draws no marker on a line scrolled entirely out of view). Neither goes
/// on the cursor's cell: vim draws them there, which hides the character the cursor
/// is on whenever it rides an edge (after `$`, or stepping right along a long line).
pub fn list_edge_marks(
    text: &str,
    clipped: bool,
    eol: bool,
    tabstop: usize,
    lcs: &crate::options::ListChars,
    edges: ListEdges,
    line: usize,
) -> Vec<(usize, char)> {
    let ListEdges {
        leftcol,
        width,
        cursor,
    } = edges;
    let mut marks = Vec::new();
    if width == 0 || (lcs.extends.is_none() && lcs.precedes.is_none()) {
        return marks;
    }
    let cells = virtcol(text, text.len(), tabstop) + usize::from(eol);
    if let Some(c) = lcs.extends {
        if clipped || cells > leftcol + width {
            marks.push((leftcol + width - 1, c));
        }
    }
    if let Some(c) = lcs.precedes {
        if leftcol > 0 && (clipped || cells > leftcol) {
            marks.push((leftcol, c));
        }
    }
    marks.retain(|&(col, _)| (line, col) != cursor);
    marks
}

/// `row` (a `nowrap` row's drawn text, which starts at column 0) with each
/// [`list_edge_marks`] marker drawn over the cell it lands on. A marker inside a
/// multi-cell grapheme (a raw tab, a wide char) takes only its own cell; the
/// grapheme's other cells become blanks, so every column keeps its place.
pub fn apply_list_edge_marks(row: &str, tabstop: usize, marks: &[(usize, char)]) -> String {
    let mut out = row.to_string();
    for &(col, mark) in marks {
        let at = byte_at_virtcol(&out, col, tabstop);
        if at >= out.len() {
            continue;
        }
        let end = next_grapheme(&out, at);
        let start_col = virtcol(&out, at, tabstop);
        let w = grapheme_width(&out[at..end], start_col, tabstop).max(1);
        let mut cell = " ".repeat(col - start_col);
        cell.push(mark);
        cell.push_str(&" ".repeat(start_col + w - col - 1));
        out.replace_range(at..end, &cell);
    }
    out
}

/// `line[from..to]` with every [`ListSub`] inside that range drawn in place of the
/// bytes it covers. `subs` is in byte order (as [`list_subs`] returns it).
pub fn apply_list_subs(line: &str, from: usize, to: usize, subs: &[ListSub]) -> String {
    let mut out = String::with_capacity(to - from);
    let mut at = from;
    let first = subs.partition_point(|s| s.start < from);
    for sub in subs[first..].iter().take_while(|s| s.end <= to) {
        out.push_str(&line[at..sub.start]);
        out.push_str(&sub.text);
        at = sub.end;
    }
    out.push_str(&line[at..to]);
    out
}

/// Cells occupied by a single grapheme starting at virtual column `col`.
///
/// An unprintable control character is displayed vim-style — `^X` caret notation
/// (2 cells) or `<xx>` hex (4 cells), see [`control_width`] — rather than the
/// font's tofu box, so its width here is that of the substitution. `unicode-width`
/// reports control chars as zero-width, which is correct only if they're hidden;
/// bemtvi shows them, so this is the authoritative width that cursor / span /
/// scroll column math all key off (it must match the text [`display_line`] emits).
fn grapheme_width(g: &str, col: usize, tabstop: usize) -> usize {
    if g == "\t" {
        return tabstop - (col % tabstop);
    }
    if let Some(w) = single_char(g).and_then(control_width) {
        return w;
    }
    UnicodeWidthStr::width(g)
}

/// The single `char` of `g` when it is exactly one, else `None`. Control
/// characters never combine, so an unprintable byte is always its own one-char
/// grapheme — this lets the width / display helpers classify it cheaply.
fn single_char(g: &str) -> Option<char> {
    let mut it = g.chars();
    let c = it.next()?;
    it.next().is_none().then_some(c)
}

/// Display width of an unprintable control char's vim-style substitution, or
/// `None` when `c` renders as itself (any printable char, or a tab — tabs expand
/// separately). C0 controls (`U+0000..=U+001F`) and DEL (`U+007F`) use caret
/// notation `^@`..`^_` / `^?` (2 cells); the C1 controls (`U+0080..=U+009F`,
/// where the latin1 fallback's undefined high bytes land) use `<xx>` hex (4
/// cells). Newlines never reach here — lines are stored EOL-stripped.
pub fn control_width(c: char) -> Option<usize> {
    match c {
        '\t' => None,
        '\u{00}'..='\u{1f}' | '\u{7f}' => Some(2),
        '\u{80}'..='\u{9f}' => Some(4),
        _ => None,
    }
}

/// The vim-style display text for an unprintable control char (the substitution
/// whose width [`control_width`] reports), or `None` when `c` renders as itself.
/// This is display-only: the buffer/rope keeps the original char, so the on-disk
/// bytes round-trip exactly regardless of how they're shown.
pub fn control_repr(c: char) -> Option<String> {
    match c {
        '\t' => None,
        '\u{00}'..='\u{1f}' => Some(format!("^{}", (b'@' + c as u8) as char)),
        '\u{7f}' => Some("^?".to_string()),
        '\u{80}'..='\u{9f}' => Some(format!("<{:02x}>", c as u32)),
        _ => None,
    }
}

/// Render `line` for display: every unprintable control char replaced by its
/// vim-style `^X` / `<xx>` text ([`control_repr`]), tabs and printables passing
/// through untouched. Returns the input borrowed when nothing needs substituting
/// (the overwhelmingly common case — no allocation). The substituted text's
/// per-char widths sum to what [`grapheme_width`] reports for the originals, so a
/// client that measures the returned string lands every cell where the server's
/// column math expects it.
pub fn display_line(line: &str) -> Cow<'_, str> {
    if all_printable_ascii_or_tab(line.as_bytes())
        || !line.chars().any(|c| control_width(c).is_some())
    {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len() + 8);
    for c in line.chars() {
        match control_repr(c) {
            Some(rep) => out.push_str(&rep),
            None => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Translate a **char offset** into `line` to the equivalent char offset into
/// [`display_line`]`(line)` — the substituted `^X` / `<xx>` tokens are 2/4 chars
/// wide, so every offset past a control char shifts. Wire payloads that pair a
/// display-scrubbed string with a cursor/match offset (the cmdline cursor, pmenu
/// match spans) must run their offsets through this so the client's index lands
/// on the same character. Clamps to the display string's end past the last char.
pub fn display_char_offset(line: &str, char_idx: usize) -> usize {
    let mut disp_chars = 0;
    for (raw_chars, c) in line.chars().enumerate() {
        if raw_chars >= char_idx {
            break;
        }
        disp_chars += match control_repr(c) {
            Some(rep) => rep.chars().count(),
            None => 1,
        };
    }
    disp_chars
}

/// Byte ranges `[start, end)` of each unprintable control char in `line` (the
/// chars [`display_line`] substitutes), in order. Used to overlay a `SpecialKey`
/// highlight on the `^X` / `<xx>` tokens. Empty for the common all-printable line.
pub fn unprintable_positions(line: &str) -> Vec<(usize, usize)> {
    unprintable_positions_from(line, 0)
}

/// [`unprintable_positions`] from byte `from` on (a char boundary), offsets still
/// relative to the line: what one wrap row starting there needs.
pub fn unprintable_positions_from(line: &str, from: usize) -> Vec<(usize, usize)> {
    let from = from.min(line.len());
    let rest = &line[from..];
    if all_printable_ascii_or_tab(rest.as_bytes()) {
        return Vec::new();
    }
    rest.char_indices()
        .filter(|&(_, c)| control_width(c).is_some())
        .map(|(i, c)| (from + i, from + i + c.len_utf8()))
        .collect()
}

/// Number of UTF-16 code units in `line[..byte]` — i.e. the LSP
/// `Position.character` for the byte offset `byte`, under the protocol's default
/// UTF-16 position encoding. bemtvi columns are byte offsets; this is the
/// conversion that keeps a position correct the moment a line holds a non-ASCII
/// character. ASCII is 1:1; a non-BMP scalar value (a surrogate pair) counts as
/// two units. `byte` is clamped to `line.len()`, and a `byte` landing inside a
/// multi-byte char counts the whole chars strictly before it (never panics).
///
/// UTF-8 is the identity on byte offsets, so the server applies this only when
/// the negotiated encoding is UTF-16 (Decision 4).
pub fn byte_to_utf16(line: &str, byte: usize) -> usize {
    let mut units = 0;
    for (i, ch) in line.char_indices() {
        if i >= byte {
            return units;
        }
        units += ch.len_utf16();
    }
    units
}

/// Inverse of [`byte_to_utf16`]: the byte offset `u16_units` UTF-16 code units
/// into `line` (clamped to `line.len()`). A `u16_units` that would land in the
/// middle of a surrogate pair snaps to the start of that character's next
/// boundary's char — i.e. it stops at the first char whose cumulative unit count
/// reaches the target, so the result is always a char boundary.
pub fn utf16_to_byte(line: &str, u16_units: usize) -> usize {
    let mut units = 0;
    for (i, ch) in line.char_indices() {
        if units >= u16_units {
            return i;
        }
        units += ch.len_utf16();
    }
    line.len()
}

/// Upper-case one character the way vim's `utf_toupper` does: a one-to-one
/// mapping, so a case operator never changes the text's length. `ß` becomes
/// `ẞ`, and a character whose full uppercase is several (`ﬁ` → `FI`) stays as is.
pub fn simple_upper(c: char) -> char {
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u,
        _ if c == 'ß' => 'ẞ',
        _ => c,
    }
}

/// Lower-case one character one-to-one, as vim's `utf_tolower`: `İ` becomes a
/// plain `i` rather than `i` plus a combining dot.
pub fn simple_lower(c: char) -> char {
    let mut low = c.to_lowercase();
    match (low.next(), low.next()) {
        (Some(l), None) => l,
        _ if c == 'İ' => 'i',
        _ => c,
    }
}
