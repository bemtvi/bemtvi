//! The server's view, mirrored client-side for rendering, and the `redraw`
//! notification parsing that fills it in. Frontend-agnostic: styles are the
//! neutral [`Style`], so a TUI and a GUI share this model and each converts to
//! its own toolkit at paint time.

use std::time::Duration;

use rmpv::Value;

use crate::parse::{
    chrome_style, map_get, map_str, map_str_array, map_u16, map_u64, parse_bools, parse_border,
    parse_cursor_list, parse_diagnostics, parse_diagnostics_signs, parse_diagnostics_virt,
    parse_float_lines, parse_highlights, parse_inlay_hints, parse_line_bg, parse_multi_spans,
    parse_numbers, parse_padding, parse_pair, parse_pmenu_items, parse_spans, parse_status,
    parse_styles, parse_triple, parse_virt_lines, parse_virt_text, DiagSign, DiagSpan, DiagVirt,
    HlSpan, IncSearchSpans, InlayHint, PmenuItem, SearchSpans, StatusSegment, VirtChunk,
    VirtPlacement,
};
use crate::style::{Border, Style};

/// The scroll gesture mirrored from the server's redraw, ready to animate. The
/// band is **screen-row based**: `lines` and the parallel overlay arrays are the
/// over-scanned screen rows the slide reveals (one entry per row), and the slide
/// is expressed as screen-row offsets *into the band* (`from_row`/`to_row`), kept
/// as `f32` for interpolation. The client interpolates the offset and slices
/// `rows[off .. off + height]` per frame. A client that animates scrolling drives
/// this; one that doesn't can ignore it. Because the band is screen rows,
/// interleaved `virt_lines` slide correctly (they are just more rows).
#[derive(Clone, Default)]
pub struct ScrollData {
    /// Screen-row offset of the viewport's top row into the band at slide start /
    /// end (`rows[0]` is the topmost line's first screen row).
    pub from_row: f32,
    pub to_row: f32,
    /// Screen-row offset of the cursor's row into the band at slide start / end.
    pub from_cursor_row: f32,
    pub to_cursor_row: f32,
    /// Whether the cursor's line has no row in the band, its `*_cursor_row` only an
    /// edge it was pinned to: a caret a modeless wheel left off screen. Read the
    /// cursor's line through [`ScrollData::cursor_line_at`], which knows.
    pub cursor_off_band: bool,
    /// The horizontal scroll (`leftcol`) the slide pans from / to under `nowrap`;
    /// the client paints the band's rows from the interpolated column. Equal for a
    /// purely vertical slide.
    pub from_leftcol: f32,
    pub to_leftcol: f32,
    pub duration: Duration,
    pub lines: Vec<String>,
    pub selection: Vec<Option<(u16, u16)>>,
    /// Per band row, the secondary multi-cursors' selection spans (the primary's
    /// is in `selection`), so multi-cursor selections slide with the text.
    pub secondary_selection: SearchSpans,
    /// Orientation of the visual selection sliding with the band: `Some(true)` the
    /// anchor is at/above the cursor (selection extends downward), `Some(false)`
    /// upward, `None` when no visual selection is sliding. The client clips the
    /// highlight's moving edge to the interpolated cursor accordingly — rows past
    /// the cursor on the growing side aren't selected yet.
    pub sel_extends_down: Option<bool>,
    pub numbers: Vec<Option<usize>>,
    /// Per band row, `true` on a soft-wrap continuation row — the band sibling of
    /// [`WindowView::continuation`], so the gutter blanks the wrapped rows while the
    /// slide animates exactly as it does when settled.
    pub continuation: Vec<bool>,
    /// `hlsearch` match spans for the band (aligned with `lines`), so the search
    /// highlight slides with the text rather than vanishing until the slide
    /// settles. Empty inner vec for rows with no match.
    pub search: SearchSpans,
    /// The live `incsearch` preview match per band row, or `None` — carried for the
    /// same reason as [`search`](ScrollData::search).
    pub incsearch: Vec<Option<(u16, u16)>>,
    /// Syntax highlights for the band (aligned with `lines`), so the slide is
    /// colored frame by frame instead of flashing white until it settles. Style
    /// ids index `styles` below.
    pub highlights: Vec<Vec<HlSpan>>,
    /// Inline LSP inlay hints for the band (aligned with `lines`), so they slide
    /// with the text rather than vanishing until the slide settles. Like the
    /// per-window `inlay_hints`, each entry is `[col, text, style_id]`.
    pub inlay_hints: Vec<Vec<InlayHint>>,
    /// Extmark `virt_text` placements for the band (aligned with `lines`), so eol /
    /// inline / overlay / win_col / right_align text slides with the line instead of
    /// flashing out and back when the slide settles. Same shape as the per-window
    /// `virt_text`.
    pub virt_text: Vec<Vec<VirtPlacement>>,
    /// Extmark `virt_lines` content per band row (`Some(chunks)` for a virtual
    /// row, else `None`) — the interleaved whole virtual rows now ride the band, so
    /// they slide with the text instead of only appearing once the slide settles.
    pub virt_lines: Vec<Option<Vec<VirtChunk>>>,
    /// Inline diagnostic virtual text per band row, so it slides with the line.
    pub diagnostics_virt: Vec<Option<DiagVirt>>,
    /// Diagnostic underline spans per band row (aligned with `lines`), so the
    /// squiggles slide with the text instead of blanking out for the slide. Same
    /// shape as the per-window `diagnostics`.
    pub diagnostics: Vec<Vec<DiagSpan>>,
    /// Diagnostic sign-column glyph per band row (`Some` on a row with a sign), so
    /// the signs slide with the text. Same shape as the per-window
    /// `diagnostics_signs`.
    pub diagnostics_signs: Vec<Option<DiagSign>>,
    /// The gutter text column per band row (`Some(chunks)` on a row with some), so
    /// a diff's numbers slide with their lines. Same shape as the per-window
    /// [`WindowView::gutter_text`].
    pub gutter_text: Vec<Option<Vec<VirtChunk>>>,
    /// The line-background layer for the band as `(band_row, style)` — the sibling
    /// of [`WindowView::line_bg`], so a code block's tint slides *with* the text
    /// instead of jumping to the settled position (or vanishing) during the slide.
    /// Band-row indexed, resolved against this gesture's snapshot palette.
    pub line_bg: Vec<(u16, Style)>,
    /// The style palette captured with this gesture. Snapshotted (not read live
    /// from [`View::styles`]) because a delayed highlight redraw arriving
    /// mid-slide replaces the live palette, which would leave the band's frozen
    /// style ids pointing at the wrong entries.
    pub styles: Vec<Style>,
}

impl ScrollData {
    /// The 1-based buffer line the slide's cursor is on when it sits at band row
    /// `row` (its interpolated `*_cursor_row`), for the gutter's `CursorLineNr` and
    /// relative numbers. `None` when the cursor has no row in the band: the caller
    /// falls back to the window's own `cursor_line`, which no band row matches.
    pub fn cursor_line_at(&self, row: usize) -> Option<usize> {
        if self.cursor_off_band {
            return None;
        }
        self.numbers.get(row).copied().flatten()
    }
}

/// A window's per-side blank margin (cells) mirrored from the redraw `padding`
/// array (`[top, right, bottom, left]`, CSS order). The renderer insets the
/// content box by it; all-zero (the default) renders flush as before.
#[derive(Default, Clone, Copy)]
pub struct Padding {
    pub top: u16,
    pub right: u16,
    pub bottom: u16,
    pub left: u16,
}

impl Padding {
    /// Total cells consumed horizontally (left + right). Saturating: the operands
    /// come off the wire, so a malformed/oversized pair must not overflow-panic.
    pub fn horizontal(&self) -> u16 {
        self.left.saturating_add(self.right)
    }

    /// Total cells consumed vertically (top + bottom). Saturating for the same
    /// wire-safety reason as [`horizontal`](Self::horizontal).
    pub fn vertical(&self) -> u16 {
        self.top.saturating_add(self.bottom)
    }
}

/// A window's scroll position on both axes (the redraw's `scrollbars`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scrollbars {
    /// In buffer lines.
    pub vertical: ScrollSpan,
    /// In screen columns; `None` under `'wrap'`.
    pub horizontal: Option<ScrollSpan>,
}

/// The part of a length a view shows: `shown` units from `start`, of `total`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollSpan {
    pub start: u64,
    pub shown: u64,
    pub total: u64,
}

impl ScrollSpan {
    /// The thumb as `(offset, length)` along a track `track` long, or `None` when
    /// everything is in view. The thumb keeps at least `min` of length, and a view
    /// scrolled past the end keeps its thumb at the track's end.
    pub fn thumb(&self, track: f32, min: f32) -> Option<(f32, f32)> {
        if self.total == 0 || (self.start == 0 && self.shown >= self.total) || track <= 0.0 {
            return None;
        }
        let total = self.total.max(self.start.saturating_add(self.shown)) as f32;
        let len = (self.shown as f32 / total * track).clamp(min.min(track), track);
        let off = (self.start as f32 / total * track).min(track - len);
        Some((off, len))
    }
}

/// One window's content mirrored from a redraw `windows[i]` sub-map: its screen
/// rect, focus flag, and all the per-window fields (text, cursor, selection,
/// search, syntax/diagnostics, gutter, and status-line data). The client paints
/// each of these at its `rect` with its own gutter, text body, and status line.
#[derive(Default)]
pub struct WindowView {
    /// The window's rect in **windows-area** cells, or `None` for the legacy flat
    /// redraw (a single window that fills the whole windows area — the synthetic
    /// paint fixtures). The renderer offsets a `Some` rect by the windows-area
    /// origin; a `None` rect takes the whole area.
    pub rect: Option<WinRect>,
    /// Which screen region (main area or a dock) this window belongs to. Its
    /// `rect` is relative to that region's origin; the renderer offsets by the
    /// region's absolute screen origin (derived from the [`View`] dock bands).
    pub region: WindowRegion,
    pub focused: bool,
    pub lines: Vec<String>,
    pub cursor_row: u16,
    pub cursor_screen_col: u16,
    /// Cells of inline `virt_text` at the cursor's own column that the cursor paints
    /// before (in Insert mode, the right-gravity text a typed character lands in front
    /// of). A renderer shifts the cursor right past every inline placement at or
    /// before `cursor_screen_col`, then takes this many cells back off. `0` from an
    /// older server that omits the key.
    pub cursor_inline_before: u16,
    /// Display width (screen cells) of the grapheme under the cursor. `1` for an
    /// ordinary char or end-of-line; wider for a tab, a wide CJK/emoji glyph, or a
    /// `^X` / `<xx>` control-char token. The renderer's block cursor envelops this
    /// many cells. Defaults to `1` from an older server that omits the key.
    pub cursor_width: u16,
    /// Secondary multi-cursor positions as `(row, screen_col)` within this
    /// window's text body — the terminal's one real cursor is the primary
    /// (`cursor_row`/`cursor_screen_col`); the renderer paints these as
    /// reverse-video block cells. Empty for an unfocused window or with no
    /// multi-cursors active (also empty from an older server that omits the key).
    pub secondary_cursors: Vec<(u16, u16)>,
    /// Whether the pointer over this window's text is the text I-beam (a modeless
    /// session over a buffer it types into) rather than the arrow.
    pub text_pointer: bool,
    /// Whether the cursor is scrolled off this window's screen (a modeless session's
    /// wheel leaves the caret where it was): draw no cursor.
    pub cursor_hidden: bool,
    /// Where the view sits in its buffer, for the scroll markers a modeless session
    /// paints over the text's right and bottom edges. `None` without markers.
    pub scrollbars: Option<Scrollbars>,
    /// First visible screen column (horizontal scroll offset) under `nowrap`. The
    /// renderer drops this many leading screen cells from each text row and shifts
    /// the cursor and every span left by it; the number gutter is not offset.
    pub leftcol: u16,
    /// The text column each row paints from, where it isn't `leftcol`: `leftcol` counts
    /// inline cells too, so a row whose inline text scrolled off starts further left.
    /// Empty when no row differs. Read through [`row_leftcol`](Self::row_leftcol).
    pub row_leftcol: Vec<u16>,
    /// This window's status line as rendered segments (`text` + resolved
    /// `style`), projected by the server's `%`-format engine. The client paints
    /// them left-to-right; an empty vec (an older server) falls back to a bare
    /// reverse-video status row.
    pub status: Vec<StatusSegment>,
    /// Whether this window paints its own status row (per `'laststatus'`). False
    /// (modes 0/3, or 1 with one window) gives the freed bottom row to text. An
    /// older server omits the flag; defaults to `true` (the historical
    /// every-window-has-a-status look).
    pub status_visible: bool,
    pub cursor_line: usize,
    /// Per visible row, the half-open screen-column span `[start, end)` to paint
    /// as the visual selection, or `None`.
    pub selection: Vec<Option<(u16, u16)>>,
    /// Per visible row, the half-open screen-column spans of every **secondary**
    /// multi-cursor's visual selection (the primary's lives in `selection`).
    /// Painted with the same `Visual` style; empty rows carry empty vecs.
    pub secondary_selection: SearchSpans,
    /// Per visible row, the half-open screen-column spans of every search match
    /// (`hlsearch`). Empty inner vecs for rows with no match.
    pub search: SearchSpans,
    /// Per visible row, the single span the live `incsearch` preview rests on.
    pub incsearch: IncSearchSpans,
    /// Per visible row, the treesitter highlight spans `(start_col, end_col,
    /// group, style_id)` in screen columns. `style_id` indexes [`View::styles`]
    /// (the global palette) when resolved through a colorscheme; `None` leaves
    /// the client to fall back to its own per-group theme.
    pub highlights: Vec<Vec<HlSpan>>,
    /// Per visible row, the LSP diagnostic underline spans `(start_col, end_col,
    /// severity, style_id)` in screen columns.
    pub diagnostics: Vec<Vec<DiagSpan>>,
    /// Per visible row, the inline diagnostic virtual text painted after the
    /// line's end-of-text (`Some((text, severity, style_id))`), or `None`.
    pub diagnostics_virt: Vec<Option<DiagVirt>>,
    /// Per visible row, the gutter diagnostic sign painted in the reserved sign
    /// column (`Some((glyph, severity, style_id))`), or `None` for a blank cell.
    pub diagnostics_signs: Vec<Option<DiagSign>>,
    /// Width in cells of the sign column reserved left of the number gutter (vim's
    /// `signcolumn`). `0` keeps the old gutter layout; otherwise it is a multiple of
    /// 2 (each sign column is 2 cells). The server resolves the `signcolumn` policy
    /// against the signs present, so the client just reserves this many cells.
    pub sign_width: u16,
    /// Width in cells of the gutter text column, between the number gutter and the
    /// text: the buffer's widest `gutter_text` extmark, `0` when it has none.
    pub gutter_text_width: u16,
    /// Per visible row, the gutter text column's chunks (`Some(chunks)`), or `None`
    /// for a blank cell. A chunk with no style paints in the number column's
    /// colours; [`fit_gutter_text`](crate::fit_gutter_text) fits a run to the width.
    pub gutter_text: Vec<Option<Vec<VirtChunk>>>,
    /// Per visible row, the inline LSP inlay hints `(col, text, style_id)` in
    /// screen columns, sorted left to right. The renderer inserts each hint's text
    /// at its column, shifting the real glyphs (and the cursor) right. Empty inner
    /// vecs for rows with no hints (and for a buffer with inlay hints disabled).
    pub inlay_hints: Vec<Vec<InlayHint>>,
    /// Per visible row, the extmark virtual-text placements (`virt_text`): each is a
    /// position + screen column + hl-mode + chunk run. Empty inner vecs for rows
    /// with no virtual text. The renderer paints eol placements after end-of-text
    /// and inline ones spliced into the row (later positions: overlay / right_align
    /// / win_col).
    pub virt_text: Vec<Vec<VirtPlacement>>,
    /// Per visible row, the extmark `virt_lines` content (`virt_lines`): `Some(chunks)`
    /// when the row is a **virtual line** (a whole extra screen row interleaved above /
    /// below its buffer line), else `None`. A virtual row also has `numbers[i] == None`
    /// and an empty `lines` entry; this `Some` is what distinguishes it from a `~`
    /// filler, so the renderer paints the chunks (no gutter number, no cursor) there.
    pub virt_lines: Vec<Option<Vec<VirtChunk>>>,
    /// A scroll gesture for this window, when its viewport just moved.
    pub scroll: Option<ScrollData>,
    /// Per visible row, the 1-based buffer line number (`None` for `~` fillers).
    /// A soft-wrap continuation row keeps its line's number here (so it stays the
    /// row→line mapping for highlights / diagnostics, and stays distinct from a
    /// `~` filler whose number is `None`); the renderer blanks the *gutter* on it
    /// using the parallel [`continuation`](WindowView::continuation) flag instead.
    pub numbers: Vec<Option<usize>>,
    /// Per visible row, `true` on a soft-wrap continuation row (a buffer line's
    /// 2nd+ display row). The renderer shows the line number on the line's first
    /// row only — a continuation's gutter is blank, matching vim. Empty / all-false
    /// from an older server that omits the key (every wrapped row then shows its
    /// number, the prior behavior).
    pub continuation: Vec<bool>,
    pub number: bool,
    pub relativenumber: bool,
    /// `'cursorline'` — when set, the renderer paints the cursor's screen row
    /// (`cursor_row`) with the [`View::cursor_line`] background. `false` from an
    /// older server that omits the key.
    pub cursorline: bool,
    /// `'colorcolumn'` — the 1-based text columns to tint with the
    /// [`View::color_column`] background (a vertical ruler down the text body, the
    /// column analogue of [`cursorline`](Self::cursorline)). Sorted ascending, empty
    /// (no ruler) by default / from a server that omits the key. The renderer paints
    /// each column at text-origin `+ (col - 1) - leftcol`, when that lands within the
    /// text area, across every text row.
    pub colorcolumn: Vec<u16>,
    /// The **line-background** layer (neovim's `line_hl_group`, `hl_eol` semantics):
    /// per screen row that carries a line background, the pair `(row, style)`. The
    /// renderer paints each row's background across the full text-area width *before*
    /// the text — the `'cursorline'` model — so the gutter, text spans, and overlays
    /// draw on top and syntax colouring composes with the tint. Used by the rendered
    /// markdown doc floats to back fenced code blocks. Empty from an older server (no
    /// key) or when no visible line carries a background.
    pub line_bg: Vec<(u16, Style)>,
    pub number_width: u16,
    /// `'foldcolumn'` width in cells (`0` when off): how many cells the renderer
    /// reserves for the fold-marker gutter, to the left of the sign / number
    /// columns. `0` from a server that omits the key.
    pub foldcolumn_width: u16,
    /// Per visible row, the fold-marker string to paint in the fold gutter (`-`/`│`
    /// for open folds, `+` for a closed one, spaces elsewhere), each
    /// [`foldcolumn_width`](Self::foldcolumn_width) cells wide. Empty when the fold
    /// column is off or from a server that omits the key.
    pub foldcolumn: Vec<String>,
    /// This window's `'padding'` — a per-side blank margin (cells) the renderer
    /// leaves around the content box (gutter + text + status), inside any float
    /// border. All-zero (no margin) from a server that omits the key. The window's
    /// projected `rows`/`cursor` already assume this inset, so the renderer only has
    /// to shift the content origin in and shrink the box by it.
    pub padding: Padding,
    /// This window's buffer `tabstop`: how many cells to expand a `\t` to when
    /// painting, mirrored from the server so the text lines up with the server's
    /// `cursor_screen_col` (computed with the same value). Defaults to 8.
    pub tabstop: u16,
    /// Whether this window is a **float**: the renderer paints it in a second,
    /// on-top pass (over the tiled windows) rather than tiling it. Tiled windows
    /// and the legacy flat redraw are `false`.
    pub floating: bool,
    /// The float's border type, or `None` for a borderless float / tiled window.
    /// When set the renderer draws a bordered box around the window's rect and
    /// paints the content one cell inside it.
    pub border: Option<Border>,
    /// The float's title, drawn on the top border. `None` when untitled.
    pub title: Option<String>,
    /// Whether this window's buffer has no file path yet (a fresh `[No Name]`
    /// buffer), so a write needs a target. An explicit flag from the server, so a
    /// client need not match the displayed name; an older server omitting it
    /// defaults to `false`.
    pub unnamed: bool,
    /// When `Some`, this window's buffer is an image opened for preview
    /// (`'imagepreview'`): the client renders the picture at [`ImageData::path`]
    /// instead of the (empty) `lines`. `None` for an ordinary buffer (and from an
    /// older server that omits the key).
    pub image: Option<ImageData>,
    /// This window's `'winhighlight'` chrome overrides — the chrome groups it
    /// renames (`Normal:NormalSB`, `EndOfBuffer:Hidden`, …), already resolved to
    /// styles against this frame's palette. Each field is `None` (fall back to the
    /// global [`View`] chrome) unless the window's remap touches that group; an
    /// all-`None` bundle is the common case (any window without `winhighlight`).
    /// The renderer reads it through the `WindowView::normal`/`line_nr`/… resolvers.
    pub chrome: WinChrome,
}

/// A window's per-window chrome, resolved from its `'winhighlight'` remap: the
/// chrome groups it renames, looked up in the window's `chrome` redraw override and
/// resolved to styles. A `None` field means "this window doesn't rename that group"
/// — the renderer falls back to the global [`View`] chrome. Mirrors the subset of
/// chrome groups the renderer paints per window (background, gutter, cursor line,
/// end-of-buffer, status line, float background).
#[derive(Clone, Default)]
pub struct WinChrome {
    pub normal: Option<Style>,
    pub line_nr: Option<Style>,
    pub cursor_line_nr: Option<Style>,
    pub cursor_line: Option<Style>,
    pub color_column: Option<Style>,
    pub end_of_buffer: Option<Style>,
    pub status_line: Option<Style>,
    pub status_line_nc: Option<Style>,
    pub normal_float: Option<Style>,
}

impl WindowView {
    /// This window's effective chrome style for each region the renderer paints
    /// per window: the window's own `'winhighlight'` override when it renames the
    /// group, otherwise the global [`View`] chrome. A window with no `winhighlight`
    /// always returns the global value, so non-`winhighlight` windows are unchanged.
    pub fn normal(&self, view: &View) -> Option<Style> {
        self.chrome.normal.or(view.normal)
    }
    pub fn line_nr(&self, view: &View) -> Option<Style> {
        self.chrome.line_nr.or(view.line_nr)
    }
    pub fn cursor_line_nr(&self, view: &View) -> Option<Style> {
        self.chrome.cursor_line_nr.or(view.cursor_line_nr)
    }
    pub fn cursor_line_bg(&self, view: &View) -> Option<Style> {
        self.chrome.cursor_line.or(view.cursor_line)
    }
    /// The `'colorcolumn'` ruler background — the window's `'winhighlight'` override
    /// of `ColorColumn` when it renames the group, otherwise the global
    /// [`View::color_column`]. `None` when no theme defines `ColorColumn` (the
    /// renderer then falls back to a built-in tint).
    pub fn color_column_bg(&self, view: &View) -> Option<Style> {
        self.chrome.color_column.or(view.color_column)
    }
    pub fn end_of_buffer(&self, view: &View) -> Option<Style> {
        self.chrome.end_of_buffer.or(view.end_of_buffer)
    }
    pub fn status_line(&self, view: &View) -> Option<Style> {
        self.chrome.status_line.or(view.status_line)
    }
    /// The UNFOCUSED status bar's look (`StatusLineNC`). `None` when neither this
    /// window's `winhighlight` nor the colorscheme defines it — the client then
    /// falls back to [`status_line`](Self::status_line), so a theme that models only
    /// `StatusLine` still paints both bars.
    pub fn status_line_nc(&self, view: &View) -> Option<Style> {
        self.chrome.status_line_nc.or(view.status_line_nc)
    }
    pub fn normal_float(&self, view: &View) -> Option<Style> {
        self.chrome.normal_float.or(view.normal_float)
    }
}

/// An image-preview window's payload (mirrors `bemtvi_core::view::ImageView`): the
/// filesystem path of the image to render. The client reads and decodes it,
/// caching the decoded result.
///
/// **Where the bytes live** depends on [`remote`](ImageData::remote): an *embedded*
/// (local-disk) session shares the filesystem, so the client opens `path` directly;
/// a *daemon* (`:connect`) session keeps the bytes on the remote host, so the client
/// must fetch them out-of-band over the editor RPC (`bemtvi_image_read`) — `path` is a
/// reference into the daemon's filesystem the client can't open itself.
#[derive(Clone)]
pub struct ImageData {
    pub path: String,
    /// The file's on-disk version — size in bytes and mtime as Unix milliseconds —
    /// so the client re-decodes its cached picture when the file changes on disk
    /// (rather than showing a stale image). `0` from an older server that omits them.
    pub size: u64,
    pub mtime_ms: u64,
    /// Whether the image's bytes live on a **remote daemon** rather than the client's
    /// local disk. `true` for a daemon (`:connect`) session: the client fetches the
    /// bytes over the editor RPC (`bemtvi_image_read [path]`) instead of opening `path`
    /// locally. `false` (the default, and from an older server that omits the key) for
    /// an embedded session whose client shares the filesystem.
    pub remote: bool,
}

/// Which screen region a window/separator belongs to (mirrors
/// `bemtvi_core::view::WindowRegion`). Its `rect`/coords are relative to the
/// region's own origin; the renderer maps the region to an absolute screen origin
/// using the [`View`]'s dock band sizes. `Main` is the default and the only region
/// when no dock is open.
///
/// `Screen` is the whole **windows area** (the frame minus the command line) rather
/// than a layout band: an `editor`-relative float is placed there so it can span the
/// dock bands, and its origin is the windows area's own.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowRegion {
    #[default]
    Main,
    DockLeft,
    DockRight,
    DockTop,
    DockBottom,
    Screen,
}

impl WindowRegion {
    /// Decode the wire string (`"main"`/`"dock_left"`/`"screen"`/…); unknown ⇒ `Main`.
    fn from_wire(s: &str) -> WindowRegion {
        match s {
            "dock_left" => WindowRegion::DockLeft,
            "dock_right" => WindowRegion::DockRight,
            "dock_top" => WindowRegion::DockTop,
            "dock_bottom" => WindowRegion::DockBottom,
            "screen" => WindowRegion::Screen,
            _ => WindowRegion::Main,
        }
    }
}

/// A window's rect in windows-area cells (mirrors `bemtvi_core::ViewRect`).
#[derive(Default, Clone, Copy)]
pub struct WinRect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

/// A split separator the client draws between windows: a vertical `│` or
/// horizontal `─` run of `length` cells anchored at `(x, y)` in windows-area
/// cells. Empty with a single window.
#[derive(Clone, Copy)]
pub struct Separator {
    pub vertical: bool,
    pub x: u16,
    pub y: u16,
    pub length: u16,
    /// The region this separator's `(x, y)` is relative to.
    pub region: WindowRegion,
}

/// `'guifont'`, parsed by the server (see `bemtvi_core::guifont`): the fonts to try
/// in order for each character, and the size in points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuiFontSpec {
    pub fonts: Vec<FontSpec>,
    pub size: Option<f32>,
}

/// One font in a [`GuiFontSpec`] list, with its own options.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontSpec {
    pub family: String,
    /// The weight of its regular (non-bold) text, 1–1000.
    pub weight: Option<u16>,
    /// A factor on the size its glyphs are drawn at.
    pub scale: Option<f32>,
    /// OpenType features as `(tag, value)`: 1 on, 0 off, or an alternate's number.
    pub features: Vec<(String, u16)>,
}

impl FontSpec {
    /// A font with no options of its own.
    pub fn named(family: &str) -> Self {
        Self {
            family: family.to_string(),
            ..Self::default()
        }
    }
}

impl GuiFontSpec {
    /// Decode the redraw's `guifont_spec` map. Missing (an older server) is the
    /// default: no list, so the client's own font.
    pub fn from_value(v: Option<&Value>) -> Self {
        let Some(Value::Map(m)) = v else {
            return Self::default();
        };
        let size = map_get(m, "size").and_then(Value::as_f64).map(|s| s as f32);
        let fonts = match map_get(m, "fonts") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|f| {
                    let f = f.as_map()?;
                    let family = map_get(f, "family")?.as_str()?.to_string();
                    let features = match map_get(f, "features") {
                        Some(Value::Array(fs)) => fs
                            .iter()
                            .filter_map(|p| {
                                let p = p.as_array()?;
                                let tag = p.first()?.as_str()?.to_string();
                                let val = p.get(1)?.as_u64()? as u16;
                                Some((tag, val))
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    Some(FontSpec {
                        family,
                        weight: map_get(f, "weight")
                            .and_then(Value::as_u64)
                            .map(|w| w as u16),
                        scale: map_get(f, "scale")
                            .and_then(Value::as_f64)
                            .map(|s| s as f32),
                        features,
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        Self { fonts, size }
    }
}

/// The server's view, mirrored client-side for rendering: the **global** chrome
/// (mode, command line, message, panel, popup, style palette) plus the list of
/// [`WindowView`]s to paint and the split [`Separator`]s between them.
#[derive(Default)]
pub struct View {
    /// The windows to paint, in layout order. Always at least one.
    pub windows: Vec<WindowView>,
    /// The split separators between windows (empty with one window).
    pub separators: Vec<Separator>,
    /// The left dock's content width in cells, `0` when closed. The client reserves
    /// `width + 1` columns on the left (the `+1` a separator) and renders
    /// `WindowRegion::DockLeft` windows there. See [`WindowRegion`].
    pub dock_left: u16,
    /// The right dock's content width in cells, `0` when closed.
    pub dock_right: u16,
    /// The top dock's content height in rows, `0` when closed. Sits **above** the
    /// tabline.
    pub dock_top: u16,
    /// The bottom dock's content height in rows, `0` when closed (above the panel).
    pub dock_bottom: u16,
    /// The tab pages, in tabline order — empty when only one tab is open (no
    /// tabline is drawn). When non-empty, `current_tab` indexes the active cell.
    pub tabline: Vec<TabData>,
    /// A custom `'tabline'` rendered by the server's `%`-format engine into styled
    /// segments spanning the editor width. Empty when no `'tabline'` is set (the
    /// client then formats the [`TabData`] cells itself); when non-empty it is
    /// painted in place of those cells on the same reserved top row.
    pub tabline_segments: Vec<StatusSegment>,
    /// Index into `tabline` of the active tab (meaningful only when `tabline` is
    /// non-empty).
    pub current_tab: usize,
    /// Per-region tablines — each region (main + each open dock) carries its own
    /// independent tab pages. `tabline`/`current_tab` above mirror `main`; the dock
    /// entries are the per-dock tablines a client draws at the top of each dock's
    /// band. Empty `tabs` ⇒ that region draws no tabline. See [`RegionTablines`].
    pub region_tablines: RegionTablines,
    pub mode_label: String,
    pub command_mode: bool,
    /// True while `r` waits for its replacement character (a one-shot replace
    /// that stays in normal mode). Drives the replace cursor shape.
    pub pending_replace: bool,
    /// Whether the focused window's cursor is a modeless caret (`'modeless'`,
    /// typing or selecting): a thin bar that blinks, rather than vim's mode shapes.
    /// In a selection the server places the cursor at the selection's head.
    pub caret: bool,
    pub cmdline: String,
    /// The command-line prompt char (`:` ex, `/` / `?` search). Defaults to `:`.
    pub cmdline_prefix: char,
    /// The multi-char `vim.ui.input` prompt label, rendered ahead of the editable
    /// line in place of `cmdline_prefix`. Empty for `:`/`/`/`?`.
    pub cmdline_prompt: String,
    /// Command cursor position as a character offset into `cmdline`, for placing
    /// the terminal cursor mid-line after `<Left>`/`<Right>` edits.
    pub cmdline_cursor: usize,
    pub message: String,
    /// The `'showcmd'` corner: the partly-typed command (`2`, `d`, `"a3d`, a
    /// half-typed mapped prefix) or, while a selection is up, its size. Painted
    /// right-aligned on the command-line row. Empty when nothing is pending or
    /// `'showcmd'` is off.
    pub showcmd: String,
    /// Whether `message` is an error — the client paints the message line with the
    /// theme's red `ErrorMsg` highlight rather than the default foreground.
    pub message_error: bool,
    /// `'cmdheight'` is `0`: the bottom screen row belongs to the windows, and the
    /// command line is painted *over* it (not reserved below the windows) while
    /// [`cmdline_hidden`](Self::cmdline_hidden) is false. `false` — the default, and
    /// what an older server that sends no `cmdheight` gets — is the reserved row.
    pub cmdline_overlay: bool,
    /// The command row has nothing to show this frame (`'cmdheight'` `0`, no command
    /// line, no message): the client paints no command row at all and the windows'
    /// bottom row shows through. Always `false` at `'cmdheight'` `1`.
    pub cmdline_hidden: bool,
    /// The `'guifont'` value (`"Fira Code,Symbols Nerd Font:h14"`), relayed from the
    /// server verbatim, so a client can tell when it changed. Empty means the client's
    /// own default. The TUI ignores it.
    pub guifont: String,
    /// `'guifont'` as the server parsed it: the font list, tried in order for each
    /// character, and the `:h` size. What a client applies.
    pub guifont_spec: GuiFontSpec,
    /// The `'guiglyphoverflow'` value (`"never"` / `"always"` /
    /// `"when-followed-by-space"`), relayed from the server: whether a square one-cell
    /// glyph — a Nerd Font icon — may be drawn at its natural size over the cell to its
    /// right instead of being shrunk into its own. Empty means the client's own setting.
    /// Frontend-agnostic — the TUI ignores it (the terminal draws its own glyphs).
    pub guiglyphoverflow: String,
    /// `'guimaximize'`, relayed from the server: whether the native GUI's window opens
    /// maximized (`"remember"` / `"always"` / `"never"`). Empty until a server relays
    /// it (and from an older server that doesn't). Only the native GUI reads it.
    pub guimaximize: String,
    /// `'guiposition'` (`"remember"` / `"centered"`) and `'guisize'` (`"remember"` /
    /// `"{W}%x{H}%"`), relayed like `guimaximize`: where and how large the native
    /// GUI's window opens. Empty until a server relays them.
    pub guiposition: String,
    pub guisize: String,
    /// `'guiopacity'`, relayed from the server: how opaque (`0`–`100`) the native GUI
    /// paints the `Normal` background, letting the window's backdrop (Windows' Mica,
    /// macOS's vibrancy) show through below `100`. The TUI and the web client ignore it — neither has a
    /// backdrop behind its cells. `None` until a server relays it (and from an older
    /// server that doesn't), which a client paints fully opaque.
    pub guiopacity: Option<u8>,
    /// `'guihlopacity'`, relayed from the server: how opaque the native GUI paints
    /// every background other than `Normal` — selections, status lines, line tints,
    /// floats and popups (a float clears what's under it, so below `100` only the
    /// backdrop shows behind its text). `None` until a server relays it: opaque.
    pub guihlopacity: Option<u8>,
    /// `'imdisable'`, relayed from the server: whether a GUI keeps the platform's
    /// input method (IME) off. Off by default, so input methods compose in every
    /// mode until a config turns them off. The TUI ignores it (the terminal owns
    /// the IME).
    pub imdisable: bool,
    /// `'timeout'` — whether an ambiguous mapped prefix resolves on idle (the
    /// client arms its `timeoutlen` flush timer) or waits forever for the next key
    /// (`notimeout` → the client never arms it, so a which-key popup stays up).
    /// Relayed each frame; an older server that omits it falls back to `true`
    /// (vim's default). The struct's own `Default` is `false` — a safe pre-redraw
    /// state (no flush armed until the first frame carries the real value).
    pub timeout: bool,
    /// `'timeoutlen'` — how long (ms) the client waits after the last key before
    /// firing the idle flush, when [`View::timeout`] is on. Relayed each frame; an
    /// omitted field falls back to `1000` (vim's default).
    pub timeoutlen: u64,
    /// The per-frame style palette the server resolved from the active
    /// colorscheme; per-window `highlights`/chrome ids index into it. Global.
    pub styles: Vec<Style>,
    /// Resolved editor-chrome styles (`None` when the theme leaves the group
    /// undefined — the client then keeps its built-in look for that region).
    pub normal: Option<Style>,
    /// The `Cursor` look — what the text cursor itself is painted with. Its `bg` is
    /// the block's colour and its `fg` the colour the covered glyph is re-drawn in;
    /// `None` (or either half unset) falls back to reverse video against `Normal`,
    /// which is what a theme that writes `hi Cursor gui=reverse` means anyway. Only a
    /// client that draws its own cursor uses it — the TUI hands the job to the
    /// terminal.
    pub cursor: Option<Style>,
    pub line_nr: Option<Style>,
    pub cursor_line_nr: Option<Style>,
    /// The `CursorLine` background, painted behind the cursor's screen row when a
    /// window has `'cursorline'` set. `None` when the colorscheme leaves it
    /// undefined — the client then uses its own subtle fallback.
    pub cursor_line: Option<Style>,
    /// The `ColorColumn` background, painted down each `'colorcolumn'` ruler column.
    /// `None` when the colorscheme leaves it undefined — the client then uses its own
    /// subtle fallback tint.
    pub color_column: Option<Style>,
    pub visual: Option<Style>,
    pub search_style: Option<Style>,
    pub incsearch_style: Option<Style>,
    pub status_line: Option<Style>,
    /// The `StatusLineNC` look — the status bar of every window that does NOT hold
    /// focus, which is vim's cue for which split is active. `None` when the
    /// colorscheme leaves it undefined, so the client falls back to `status_line`
    /// (a theme that models only `StatusLine` keeps both bars themed). Global.
    pub status_line_nc: Option<Style>,
    /// The `WinSeparator` look — the split / dock border glyphs (`│` / `─`). `None`
    /// when the colorscheme leaves it undefined, so the client falls back to the
    /// status-line tint (vim's out-of-the-box separator look). Global.
    pub win_separator: Option<Style>,
    /// Tabline chrome (`TabLine` / `TabLineSel` / `TabLineFill`): the inactive tab
    /// cells, the active tab cell, and the bar's fill (the strip past the last cell,
    /// plus a dock's title). `None` when the colorscheme leaves the group undefined —
    /// the client then keeps its built-in tabline look (the status-line tint / a
    /// reverse-video active cell). Global — one tabline theme for the whole editor.
    pub tabline_style: Option<Style>,
    pub tabline_sel: Option<Style>,
    pub tabline_fill: Option<Style>,
    /// The `ErrorMsg` look — the red foreground the client paints an error message
    /// line with (`message_error`). `None` when the colorscheme leaves it undefined,
    /// so the client falls back to a plain red foreground.
    pub error_msg: Option<Style>,
    /// The `MsgArea` look — the command line / message row (vim's message area).
    /// `None` when the colorscheme leaves it undefined, so the client paints the
    /// row with `Normal` (vim's default: the message area tracks `Normal`). Global.
    pub msg_area: Option<Style>,
    pub end_of_buffer: Option<Style>,
    /// Float chrome (`FloatBorder` / `NormalFloat` / `FloatTitle`). `None` when
    /// the colorscheme leaves the group undefined — the client then keeps its
    /// built-in look (the terminal-default border, a `Normal`-derived bg). These
    /// are global: every float shares one theme, not a per-window style.
    pub float_border: Option<Style>,
    pub normal_float: Option<Style>,
    pub float_title: Option<Style>,
    /// The `BtvImePreedit` look — an input method's composition, which a GUI
    /// splices into the line at the cursor until it's committed. The server falls
    /// back to `Visual` when no theme defines it; `None` only when neither is.
    pub preedit: Option<Style>,
    /// The single global status line (`laststatus=3`) as rendered segments,
    /// spanning the full editor width and showing the focused window's facts.
    /// Empty for modes 0/1/2 (status lines are per-window, or hidden); when
    /// non-empty the renderer docks it on one row just above the command line and
    /// no window paints its own status row. Global — one per editor.
    pub global_status: Vec<StatusSegment>,
    /// The insert-mode completion popup, or `None` when none is open. Drawn last,
    /// over the focused window's text area. Global.
    pub pmenu: Option<PmenuData>,
    /// The floating selectable-list menu (`btv.ui.select`; later the picker), or
    /// `None` when none is open. Drawn over the focused window's text area with
    /// input focus, like the popup. Global.
    pub menu: Option<MenuData>,
    /// The list-less **content float** (`btv.ui.float`; LSP hover / signature help),
    /// or `None` when none is open. A transient, non-grabbing overlay drawn over the
    /// focused window's text area — the sibling of [`menu`](Self::menu). Global.
    pub content_float: Option<ContentFloatData>,
    /// Labels for each **hidden** dock (toggle / auto-hide collapsed), in dock-side
    /// order. The client paints these as clickable `▸{label}` chips on the
    /// command-line row while it is idle (`message` empty and not `command_mode`),
    /// so a collapsed dock still shows it exists; a click re-shows it. Empty when no
    /// dock is hidden.
    pub hidden_docks: Vec<String>,
}

/// The insert-mode completion popup mirrored from the server's redraw: the ranked
/// items, the selected index (`None` until the user navigates), and the overlay's
/// anchor and content size in **text-area cells** (the client adds the gutter and
/// text-area origin, then draws a bordered box around the content).
#[derive(Clone)]
pub struct PmenuData {
    pub items: Vec<PmenuItem>,
    pub selected: Option<usize>,
    pub row: u16,
    pub col: u16,
    pub width: u16,
    pub height: u16,
    /// The selected item's documentation lines, drawn in a preview box beside the
    /// popup. Empty ⇒ no preview (nothing selected, or the item has no docs).
    pub doc: Vec<String>,
}

/// The floating selectable-list menu mirrored from the server's redraw: the
/// choice labels, the highlighted index, and the overlay's anchor and content
/// size in **text-area cells** (the client adds the gutter and text-area origin,
/// then draws a bordered box) — the same convention as [`PmenuData`], but the
/// rows are plain labels (no kind / detail). A picker may also carry a side
/// [`preview`](Self::preview) pane. (A completion popup's docs render in a separate
/// doc-float window, not as part of this menu data.)
#[derive(Clone)]
pub struct MenuData {
    pub items: Vec<String>,
    /// The widget's themeable colors, resolved server-side from nvim-cmp /
    /// telescope highlight groups (see [`MenuStyles`]). Each region is `None` when
    /// the colorscheme leaves its group chain undefined — the client then keeps its
    /// built-in look for that region.
    pub styles: MenuStyles,
    pub selected: usize,
    /// Whether `selected` is an active selection to highlight. `false` for a
    /// freshly opened completion popup (noselect) — no row is highlighted until the
    /// user navigates. Absent in the map ⇒ `true` (the `select` / picker default).
    pub selected_active: bool,
    pub row: u16,
    pub col: u16,
    pub width: u16,
    pub height: u16,
    /// The picker prompt query — `Some` (even when empty) for a `btv.picker`,
    /// `None` for a promptless `btv.ui.select`. Presence tells the client to draw a
    /// prompt row, a separator, and the caret.
    pub query: Option<String>,
    /// The prompt caret's column — a count of chars before it within the **focused**
    /// line ([`MenuFilters::focus`] names it; without filters it is always the query).
    /// `0` for a promptless `btv.ui.select`.
    pub query_cursor: u16,
    /// The include/exclude glob filter boxes, for a picker whose source declared
    /// `filter = true`. `None` for every other menu — the client then draws exactly
    /// the single-prompt box it always has.
    pub filters: Option<MenuFilters>,
    /// Whether the prompt sits **below** the results list (telescope-style) rather
    /// than above it (the default). `false` for a promptless `btv.ui.select`.
    pub prompt_bottom: bool,
    /// Whether to draw the box's **top** border. `false` for the completion popup,
    /// which sits flush against the line below the cursor; `true` (the default,
    /// when the key is absent) for a `select` / picker.
    pub border_top: bool,
    /// The picker box's optional title (`btv.picker.open{ title = … }`), rendered on
    /// the top border. `None` (key absent) for the wildmenu / completion / select.
    pub title: Option<String>,
    /// The picker's progress readout, right-aligned on the prompt row beside the
    /// filter [`badge`](MenuFilters::badge): the result count (`"128"`, or
    /// `"12/3480"` once the local matcher has narrowed the candidates), led by a
    /// spinner frame while the source is still running. Already composed by the
    /// server — the client places the string and counts nothing itself. `None` (key
    /// absent) for a promptless `select` / completion / cmdline menu.
    pub status: Option<String>,
    /// Whether this is the **command-line** completion wildmenu
    /// (`btv.cmdline_complete`). When set, the client anchors the box to the
    /// command-line area (frame-bottom, no number gutter) rather than the focused
    /// window's text inner — `col` is then a column within the command line and the
    /// box floats just above it. `false` (key absent) for every other menu.
    pub cmdline: bool,
    /// Whether [`row`](Self::row)/[`col`](Self::col) are **editor-absolute**
    /// (windows-area cells) rather than focused-window-relative. `true` for the
    /// `btv.picker` overlay (an `Editor` / `Bottom` placement): the client anchors the
    /// box to the windows-area origin so it floats over the whole editor instead of
    /// being squeezed into the active split. `false` (key absent) for the
    /// cursor-anchored completion popup / `btv.ui.select`. Mirrors
    /// [`ContentFloatData::editor_relative`].
    pub editor_relative: bool,
    /// Whether this is a context menu at the pointer (`btv.ui.menu { anchor = "mouse" }`),
    /// which tracks the pointer like a GUI menu: a client reports pointer moves over the
    /// screen only while one is open, so the row under it lights. `false` (key absent)
    /// for every other menu.
    pub pointer: bool,
    /// Per visible row (parallel to `items`), the matched-character spans to
    /// highlight as half-open **char** ranges (empty for rows with no match).
    pub match_spans: Vec<Vec<(u16, u16)>>,
    /// Per visible row (parallel to `items`), the two-column layout the source
    /// declared for a `path:line:col: <line>` row (live_grep): the
    /// `(head, match start, match end, tag)` char offsets into the label — the length
    /// of the location column, the source's own match (which the body column keeps on
    /// screen and the client highlights), and the pinned classification at the head's
    /// start that survives a head too narrow to fit. `None` for a plain row (which truncates
    /// path-tail-first); empty when no row declares one — the server omits the
    /// `layouts` key entirely then. Fed to [`fit_row`](crate::fit_row).
    pub layouts: Vec<Option<(u32, u32, u32, u32)>>,
    /// Per visible row (parallel to `items`), the **highlight** the source painted the
    /// row with (`ctx.push { hl = … }`), already resolved against the colorscheme
    /// server-side — the severity color of a diagnostics row. It paints the row's HEAD
    /// column when the row declares a [`layout`](Self::layouts), else the whole label;
    /// matched chars keep the match style over it. `None` for an unpainted row (or a
    /// group this colorscheme doesn't define); empty when no row paints — the server
    /// omits the `row_hls` key entirely then.
    pub row_hls: Vec<Option<Style>>,
    /// Per visible row (parallel to `items`), whether the row is **marked** by the
    /// picker's multi-select (`<Tab>`). All-false (or empty) when nothing is marked.
    pub marked: Vec<bool>,
    /// Per visible row (parallel to `items`), the short **kind** label the client
    /// draws in the kind column — `"Snippet"`, `"Function"`, `"Variable"`, … `None`
    /// for a kind-less row (a `buffer` word). Empty when no row carries a kind (every
    /// non-completion menu): the server omits the `kinds` key entirely then.
    pub kinds: Vec<Option<String>>,
    /// Per visible row (parallel to `items`), whether the row is a **separator**
    /// (`btv.ui.menu`): drawn as a rule across the list in the border color, with no
    /// label or kind. Empty when no row is one — the server omits the key then.
    pub separators: Vec<bool>,
    /// The content column just past the widest label — the label-truncation boundary
    /// and the start of the widest kind. Clients right-align each row's kind flush to
    /// the box's right edge; this column keeps even the widest kind clear of the label.
    /// `None` ⇒ no kind column projected (kind-less menu, or a box too narrow for one).
    pub kind_col: Option<u16>,
    /// The picker preview pane (Phase 3), present when the source declared a
    /// `preview` kind. `None` for a `select` / preview-less picker — then the box is
    /// the list alone, exactly as before.
    pub preview: Option<MenuPreview>,
}

impl MenuData {
    /// How many rows the include/exclude boxes take inside the box — `2` when
    /// revealed, `0` otherwise. Every client computes its list height as
    /// `inner - (prompt + filter_rows + separator)`; the server sized the box with the
    /// identical sum (`MenuView::filter_rows`), and a client counting for itself would
    /// push the list — and every mouse click on it — off by the difference.
    pub fn filter_rows(&self) -> usize {
        match &self.filters {
            Some(f) if f.expanded => 2,
            _ => 0,
        }
    }
}

/// Which of a picker's three editable lines has the caret.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuField {
    #[default]
    Query,
    Include,
    Exclude,
}

/// A picker's include / exclude glob boxes, mirrored from the `menu.filters` redraw
/// submap — VSCode's "files to include" / "files to exclude".
///
/// The two lines are raw text the client paints verbatim; it never has to know what a
/// glob is. When [`expanded`](Self::expanded) they occupy two rows between the prompt
/// and the separator — **exactly the count [`MenuData::filter_rows`] reports**, which
/// is what keeps the client's layout in step with the box height the server sized.
/// Collapsed, the picker keeps its ordinary shape and [`badge`](Self::badge) is drawn
/// on the prompt row instead, so an active filter is never invisible.
#[derive(Clone, Default)]
pub struct MenuFilters {
    pub include: String,
    pub exclude: String,
    /// Which line [`MenuData::query_cursor`] belongs to.
    pub focus: MenuField,
    /// Whether the two rows are drawn. They filter either way.
    pub expanded: bool,
    /// The collapsed-state indicator (`[+2 -1]`), composed server-side. `None` when
    /// expanded or when nothing is filtering.
    pub badge: Option<String>,
}

/// The menu/picker widget's themeable colors, resolved server-side from the
/// well-known plugin highlight groups (nvim-cmp's `Pmenu`/`PmenuSel`/
/// `CmpItemAbbrMatch` for the completion popup; telescope's `Telescope*` for a
/// picker / `select` list), each with a fallback chain ending in a core chrome
/// group. A field is `None` when the whole chain is undefined, so the client paints
/// that region with its built-in look. Mirrors the `menu.styles` redraw submap.
#[derive(Clone, Default)]
pub struct MenuStyles {
    /// The popup background (`Pmenu` / `TelescopeNormal` → `NormalFloat`).
    pub bg: Option<Style>,
    /// The selected row's background (`PmenuSel` / `TelescopeSelection` → `Visual`).
    pub sel: Option<Style>,
    /// The matched (fuzzy-hit) characters (`CmpItemAbbrMatch` / `TelescopeMatching`).
    pub matched: Option<Style>,
    /// The box border (`FloatBorder` / `TelescopeBorder`).
    pub border: Option<Style>,
    /// The picker prompt prefix (`TelescopePromptPrefix`); `None` for completion.
    pub prompt: Option<Style>,
    /// The picker title (`TelescopeTitle` → `FloatTitle`); `None` for completion.
    pub title: Option<Style>,
    /// The docs sidebar's body (`CmpDocumentation` → `Pmenu` → `NormalFloat`) — the
    /// float beside the completion popup / cmdline wildmenu showing documentation.
    pub doc: Option<Style>,
    /// The docs sidebar's border (`CmpDocumentationBorder` → `FloatBorder`).
    pub doc_border: Option<Style>,
}

/// The list-less content float mirrored from the redraw (`btv.ui.float`; LSP hover
/// / signature help): the content lines, the float's absolute geometry (text-area
/// content coordinates, same convention as [`MenuData::row`]/`col`), its border
/// style keyword, and an optional title drawn on the top border. Rendered as its
/// own bordered box. See [`View::content_float`].
#[derive(Clone)]
pub struct ContentFloatData {
    /// The content lines (already windowed to `height`), each a run of styled
    /// [`VirtChunk`]s (`(text, style_id)`, the `virt_lines` wire form): a plain
    /// caller is one un-styled chunk per line, while a styled caller (which-key)
    /// colours keys vs. descriptions. `style_id` indexes [`View::styles`].
    pub lines: Vec<Vec<VirtChunk>>,
    /// The float's content top-left, **text-area-relative**.
    pub row: u16,
    pub col: u16,
    /// The float's content width / height in cells (the client adds its border).
    pub width: u16,
    pub height: u16,
    /// The border style, or `None` for a borderless float (the `"none"` keyword).
    pub border: Option<Border>,
    /// Which base [`row`](Self::row)/[`col`](Self::col) are relative to: `false`
    /// (the default) anchors over the focused window's text area — a cursor-anchored
    /// hover / signature float — while `true` anchors over the whole editor's
    /// windows area (an `editor`/`bottom`-relative float, the which-key surface), so
    /// a split doesn't drag it into the focused pane.
    pub editor_relative: bool,
    /// An optional title drawn on the top border (`None` when untitled).
    pub title: Option<String>,
}

/// The picker preview pane mirrored from the redraw: the windowed file content for
/// the selected row, the column width the pane occupies (so the list keeps `width −
/// preview.width − 1`), a title, and the match location to highlight. A column on
/// the right of an editor-placement picker box. See [`MenuData::preview`].
#[derive(Clone)]
pub struct MenuPreview {
    /// The windowed file lines (already sliced to the pane height). A single line
    /// like `"<path>: <err>"` / `"No preview"` is a visible placeholder.
    pub lines: Vec<String>,
    /// 1-based file line of `lines[0]` — context for an optional line-number gutter.
    pub first_line: u32,
    /// The previewed file's path, drawn as the pane's title.
    pub title: String,
    /// The pane's column width (cells). The list column is `MenuData::width −
    /// width − 1` (the `1` is the vertical separator).
    pub width: u16,
    /// The match position to range-highlight, as `(row, col)` **relative to
    /// `lines[0]`**; `None` for a file-kind preview (no location) or a placeholder.
    pub loc: Option<(u16, u16)>,
    /// Per-line native tree-sitter highlight spans (Phase 3b) — same shape as a
    /// window's text highlights (`[start_col, end_col, group, style_id]`), so a
    /// client reuses its span renderer. Empty inner vecs for unhighlighted lines
    /// (and for a preview the server couldn't highlight, e.g. an unknown filetype).
    pub highlights: Vec<Vec<HlSpan>>,
    /// The line-background layer — `(row, Style)` for each windowed row backing a
    /// fenced code block (`@markup.raw.block`). Painted under the text (like a
    /// window's [`WindowView::line_bg`]) so the block background survives the token
    /// spans instead of showing only on the whitespace between them. Empty when the
    /// colorscheme leaves the group undefined.
    pub line_bg: Vec<(u16, Style)>,
}

/// One tabline cell mirrored from the server's redraw: the buffer label, its
/// modified flag, and the tab's window count. The client formats the rendered
/// text (vim's default `{count}{+} {label}`).
#[derive(Clone)]
pub struct TabData {
    pub label: String,
    pub modified: bool,
    pub window_count: usize,
}

/// One region's tabline mirrored from the redraw: its tab cells plus the active
/// cell index. Empty `tabs` ⇒ that region draws no tabline (its `showtabline`
/// gate hid it, or — for a dock — it is closed).
#[derive(Clone, Default)]
pub struct RegionTabline {
    pub tabs: Vec<TabData>,
    pub current: usize,
    /// A fixed dock title shown at the start of the strip (the `btv.dock` `title`
    /// option). Empty for the main region and untitled docks.
    pub title: String,
}

/// Every region's independent tabline (see [`RegionTabline`]): the main editor
/// area plus the four docks. A client draws each region's tabline at the top of
/// that region's band.
#[derive(Clone, Default)]
pub struct RegionTablines {
    pub main: RegionTabline,
    pub left: RegionTabline,
    pub right: RegionTabline,
    pub top: RegionTabline,
    pub bottom: RegionTabline,
}

/// Where the command line goes in a frame, from [`View::cmdline_layout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CmdlineLayout {
    /// Rows above the reserved command row: the windows area, chrome included.
    /// The whole frame at `'cmdheight'` `0`.
    pub windows_rows: u16,
    /// The frame row the command line is painted on: always the last one.
    pub row: u16,
    /// Whether to paint the command row this frame (false only while it is hidden).
    pub paint: bool,
    /// Whether it is painted *over* the windows' bottom row (`'cmdheight'` `0`), so
    /// it must cover what is under it, rather than on a row of its own.
    pub overlay: bool,
}

impl View {
    /// Screen rows the client keeps below the windows for the command line: `1`, or
    /// `0` at `'cmdheight'` `0` (the command line is then painted over the windows'
    /// bottom row while it is in use). The windows area is the frame minus this.
    pub fn cmdline_rows(&self) -> u16 {
        u16::from(!self.cmdline_overlay)
    }

    /// The command line's place in a frame `total_rows` tall: the rows the windows
    /// get, the row it is painted on, and whether and how to paint it this frame.
    pub fn cmdline_layout(&self, total_rows: u16) -> CmdlineLayout {
        CmdlineLayout {
            windows_rows: total_rows.saturating_sub(self.cmdline_rows()),
            row: total_rows.saturating_sub(1),
            paint: !self.cmdline_hidden,
            overlay: self.cmdline_overlay,
        }
    }

    pub fn update(&mut self, params: &[Value]) {
        let Some(Value::Map(map)) = params.first() else {
            return;
        };
        self.mode_label = map_str(map, "mode_label");
        self.command_mode = map_get(map, "command_mode")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.pending_replace = map_get(map, "pending_replace")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.caret = map_get(map, "caret").and_then(Value::as_bool) == Some(true);
        self.cmdline = map_str(map, "cmdline");
        self.cmdline_prefix = map_get(map, "cmdline_prefix")
            .and_then(Value::as_str)
            .and_then(|s| s.chars().next())
            .unwrap_or(':');
        self.cmdline_prompt = map_str(map, "cmdline_prompt");
        self.cmdline_cursor = map_u64(map, "cmdline_cursor") as usize;
        self.message = map_str(map, "message");
        self.showcmd = map_str(map, "showcmd");
        self.message_error = map_get(map, "message_error").and_then(Value::as_bool) == Some(true);
        self.cmdline_overlay = map_get(map, "cmdheight").and_then(Value::as_u64) == Some(0);
        self.cmdline_hidden = map_get(map, "cmdline_shown").and_then(Value::as_bool) == Some(false);
        self.guifont = map_str(map, "guifont");
        self.guifont_spec = GuiFontSpec::from_value(map_get(map, "guifont_spec"));
        self.guiglyphoverflow = map_str(map, "guiglyphoverflow");
        self.guimaximize = map_str(map, "guimaximize");
        self.guiposition = map_str(map, "guiposition");
        self.guisize = map_str(map, "guisize");
        self.guiopacity = map_get(map, "guiopacity")
            .and_then(Value::as_u64)
            .map(|v| v.min(100) as u8);
        self.guihlopacity = map_get(map, "guihlopacity")
            .and_then(Value::as_u64)
            .map(|v| v.min(100) as u8);
        self.imdisable = map_get(map, "imdisable").and_then(Value::as_bool) == Some(true);
        // The mapping-timeout config drives the client's idle-flush timer (below).
        // An older server omits these — fall back to vim's defaults (timeout on,
        // 1000ms) so the flush still fires; `notimeout` (false) disarms it entirely.
        self.timeout = map_get(map, "timeout")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        self.timeoutlen = map_get(map, "timeoutlen")
            .and_then(Value::as_u64)
            .unwrap_or(1000);
        // The style palette must land before windows (their scroll bands snapshot
        // it) and chrome (which indexes into it).
        self.styles = parse_styles(map_get(map, "styles"));
        // Hoist the single `chrome` submap lookup out of the per-region closure
        // below: it is read once for all ~17 regions instead of re-scanning the
        // top-level redraw map for the same key on every call.
        let chrome_map = map_get(map, "chrome");
        let chrome = |key| chrome_style(chrome_map, key, &self.styles);
        self.normal = chrome("normal");
        self.cursor = chrome("cursor");
        self.line_nr = chrome("line_nr");
        self.cursor_line_nr = chrome("cursor_line_nr");
        self.cursor_line = chrome("cursorline");
        self.color_column = chrome("colorcolumn");
        self.visual = chrome("visual");
        self.search_style = chrome("search");
        self.incsearch_style = chrome("incsearch");
        self.status_line = chrome("status_line");
        self.status_line_nc = chrome("status_line_nc");
        self.win_separator = chrome("win_separator");
        self.tabline_style = chrome("tabline");
        self.tabline_sel = chrome("tabline_sel");
        self.tabline_fill = chrome("tabline_fill");
        self.error_msg = chrome("error_msg");
        self.msg_area = chrome("msg_area");
        self.end_of_buffer = chrome("end_of_buffer");
        self.float_border = chrome("float_border");
        self.normal_float = chrome("normal_float");
        self.float_title = chrome("float_title");
        self.preedit = chrome("preedit");
        // The window list (the multi-window form), or a single window built from
        // the legacy flat top-level fields (the synthetic paint fixtures).
        self.windows = match map_get(map, "windows") {
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|w| match w {
                    Value::Map(wm) => Some(parse_window(wm, &self.styles)),
                    _ => None,
                })
                .collect(),
            _ => vec![parse_window(map, &self.styles)],
        };
        self.separators = parse_separators(map_get(map, "separators"));
        // The permanent dock band sizes (0 = closed); absent on an older server.
        self.dock_left = map_u16(map, "dock_left");
        self.dock_right = map_u16(map, "dock_right");
        self.dock_top = map_u16(map, "dock_top");
        self.dock_bottom = map_u16(map, "dock_bottom");
        // The global status line (`laststatus=3`); empty/absent for per-window modes.
        self.global_status = parse_status(map_get(map, "global_status"), &self.styles);
        self.tabline = parse_tabline(map_get(map, "tabline"));
        self.tabline_segments = parse_status(map_get(map, "tabline_segments"), &self.styles);
        self.current_tab = map_u64(map, "current_tab") as usize;
        self.region_tablines = parse_region_tablines(map_get(map, "region_tablines"));
        self.pmenu = match map_get(map, "pmenu") {
            Some(Value::Map(p)) => Some(PmenuData {
                items: parse_pmenu_items(map_get(p, "items")),
                selected: map_get(p, "selected")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize),
                row: map_u16(p, "row"),
                col: map_u16(p, "col"),
                width: map_u16(p, "width"),
                height: map_u16(p, "height"),
                doc: map_str_array(p, "doc"),
            }),
            _ => None,
        };
        self.menu = match map_get(map, "menu") {
            Some(Value::Map(m)) => Some(MenuData {
                items: map_str_array(m, "items"),
                styles: {
                    let s = map_get(m, "styles");
                    let region = |key| chrome_style(s, key, &self.styles);
                    MenuStyles {
                        bg: region("bg"),
                        sel: region("sel"),
                        matched: region("match"),
                        border: region("border"),
                        prompt: region("prompt"),
                        title: region("title"),
                        doc: region("doc"),
                        doc_border: region("doc_border"),
                    }
                },
                selected: map_u64(m, "selected") as usize,
                selected_active: map_get(m, "selected_active").and_then(Value::as_bool)
                    != Some(false),
                row: map_u16(m, "row"),
                col: map_u16(m, "col"),
                width: map_u16(m, "width"),
                height: map_u16(m, "height"),
                query: map_get(m, "query")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                query_cursor: map_u16(m, "query_cursor"),
                filters: match map_get(m, "filters") {
                    Some(Value::Map(f)) => Some(MenuFilters {
                        include: map_get(f, "include")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        exclude: map_get(f, "exclude")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        focus: match map_get(f, "focus").and_then(Value::as_str) {
                            Some("include") => MenuField::Include,
                            Some("exclude") => MenuField::Exclude,
                            _ => MenuField::Query,
                        },
                        expanded: map_get(f, "expanded").and_then(Value::as_bool) == Some(true),
                        badge: map_get(f, "badge")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    }),
                    _ => None,
                },
                prompt_bottom: map_get(m, "prompt_pos").and_then(Value::as_str) == Some("bottom"),
                border_top: map_get(m, "border_top").and_then(Value::as_bool) != Some(false),
                title: map_get(m, "title")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                status: map_get(m, "status")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                cmdline: map_get(m, "cmdline").and_then(Value::as_bool) == Some(true),
                editor_relative: map_get(m, "editor_relative").and_then(Value::as_bool)
                    == Some(true),
                pointer: map_get(m, "pointer").and_then(Value::as_bool) == Some(true),
                match_spans: parse_multi_spans(map_get(m, "match_spans")),
                layouts: match map_get(m, "layouts") {
                    Some(Value::Array(a)) => a.iter().map(parse_triple).collect(),
                    _ => Vec::new(),
                },
                row_hls: match map_get(m, "row_hls") {
                    Some(Value::Array(a)) => a
                        .iter()
                        .map(|v| {
                            v.as_u64()
                                .and_then(|id| self.styles.get(id as usize).copied())
                        })
                        .collect(),
                    _ => Vec::new(),
                },
                marked: match map_get(m, "marked") {
                    Some(Value::Array(a)) => {
                        a.iter().map(|v| v.as_bool().unwrap_or(false)).collect()
                    }
                    _ => Vec::new(),
                },
                kinds: match map_get(m, "kinds") {
                    Some(Value::Array(a)) => {
                        a.iter().map(|v| v.as_str().map(str::to_string)).collect()
                    }
                    _ => Vec::new(),
                },
                separators: match map_get(m, "separators") {
                    Some(Value::Array(a)) => {
                        a.iter().map(|v| v.as_bool().unwrap_or(false)).collect()
                    }
                    _ => Vec::new(),
                },
                kind_col: map_get(m, "kind_col")
                    .and_then(Value::as_u64)
                    .map(|n| n as u16),
                preview: match map_get(m, "preview") {
                    Some(Value::Map(p)) => Some(MenuPreview {
                        lines: map_str_array(p, "lines"),
                        first_line: map_u64(p, "first_line") as u32,
                        title: map_str(p, "title"),
                        width: map_u16(p, "width"),
                        loc: parse_pair(map_get(p, "loc")),
                        highlights: parse_highlights(map_get(p, "highlights")),
                        line_bg: parse_line_bg(map_get(p, "line_bg"), &self.styles),
                    }),
                    _ => None,
                },
            }),
            _ => None,
        };
        self.content_float = match map_get(map, "float") {
            Some(Value::Map(f)) => Some(ContentFloatData {
                lines: parse_float_lines(map_get(f, "lines")),
                row: map_u16(f, "row"),
                col: map_u16(f, "col"),
                width: map_u16(f, "width"),
                height: map_u16(f, "height"),
                border: parse_border(map_get(f, "border")),
                editor_relative: map_get(f, "editor_relative").and_then(Value::as_bool)
                    == Some(true),
                title: map_get(f, "title")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            }),
            _ => None,
        };
        // Collapsed-dock chips (toggle / auto-hide); absent on an older server.
        self.hidden_docks = map_str_array(map, "hidden_docks");
    }

    /// The focused window — where the terminal cursor is drawn and the reference
    /// point for the completion popup — or `None` before the first redraw (a
    /// default `View` has no windows). A real redraw always carries at least one
    /// window, with one flagged focused; falls back to the first if none is.
    pub fn focused(&self) -> Option<&WindowView> {
        self.windows
            .iter()
            .find(|w| w.focused)
            .or_else(|| self.windows.first())
    }

    /// Whether the editor is in insert mode, mirrored from the server's
    /// `mode_label`. Drives the thin-bar "edit cursor" shape.
    pub fn is_insert(&self) -> bool {
        self.mode_label == "INSERT"
    }

    /// Whether the editor is replacing: either `R` replace mode (`mode_label`)
    /// or `r` waiting for its one replacement char. Both drive the underline
    /// cursor shape, matching vim's replace/operator-pending feedback.
    pub fn is_replace(&self) -> bool {
        self.mode_label == "REPLACE" || self.pending_replace
    }

    /// Whether the editor is in multi-cursor *placement* mode, mirrored from the
    /// server's `mode_label`. The renderer recolors the active (primary) cursor
    /// while it's here, signaling that motions drop cursors rather than edit.
    pub fn is_multicursor(&self) -> bool {
        self.mode_label == "MULTICURSOR"
    }

    /// Whether the cursor is a thin bar rather than a block: Insert, or a modeless
    /// caret ([`View::caret`]), which is a bar in Select too.
    pub fn bar_cursor(&self) -> bool {
        self.is_insert() || self.caret
    }

    /// Build a view from a `redraw` notification's params — the client's own
    /// parsing path — so tests and tools can paint a known view.
    pub fn from_redraw(params: &[Value]) -> Self {
        let mut view = View::default();
        view.update(params);
        view
    }
}

/// Parse one window from a map slice — either a `windows[i]` sub-map (with a
/// `rect`) or the legacy flat top-level redraw (no `rect`, so the renderer gives
/// the single window the whole windows area). `styles` is the global palette the
/// window's scroll band snapshots.
/// A redraw window's `scrollbars` (`{ v = [start, shown, total], h = [...] }`).
fn parse_scrollbars(v: Option<&Value>) -> Option<Scrollbars> {
    let m = v?.as_map()?;
    let span = |key| {
        let a = map_get(m, key)?.as_array()?;
        let n = |i: usize| a.get(i).and_then(Value::as_u64);
        Some(ScrollSpan {
            start: n(0)?,
            shown: n(1)?,
            total: n(2)?,
        })
    };
    Some(Scrollbars {
        vertical: span("v")?,
        horizontal: span("h"),
    })
}

impl WindowView {
    /// The text column screen row `row` of this window paints from.
    pub fn row_leftcol(&self, row: usize) -> u16 {
        self.row_leftcol.get(row).copied().unwrap_or(self.leftcol)
    }
}

fn parse_window(m: &[(Value, Value)], styles: &[Style]) -> WindowView {
    let rect = match map_get(m, "rect") {
        Some(Value::Map(r)) => Some(WinRect {
            x: map_u16(r, "x"),
            y: map_u16(r, "y"),
            width: map_u16(r, "width"),
            height: map_u16(r, "height"),
        }),
        _ => None,
    };
    let region =
        WindowRegion::from_wire(map_get(m, "region").and_then(Value::as_str).unwrap_or(""));
    let scroll = match map_get(m, "scroll") {
        Some(Value::Map(s)) => Some(ScrollData {
            from_row: map_u64(s, "from_row") as f32,
            to_row: map_u64(s, "to_row") as f32,
            from_cursor_row: map_u64(s, "from_cursor_row") as f32,
            to_cursor_row: map_u64(s, "to_cursor_row") as f32,
            cursor_off_band: map_get(s, "cursor_off_band").and_then(Value::as_bool) == Some(true),
            // A gesture without the keys pans nowhere: it rests at the window's own.
            from_leftcol: map_get(s, "from_leftcol")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| map_u64(m, "leftcol")) as f32,
            to_leftcol: map_get(s, "to_leftcol")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| map_u64(m, "leftcol")) as f32,
            duration: Duration::from_millis(map_u64(s, "duration_ms")),
            lines: map_str_array(s, "lines"),
            selection: parse_spans(map_get(s, "selection")),
            secondary_selection: parse_multi_spans(map_get(s, "secondary_selection")),
            sel_extends_down: map_get(s, "sel_extends_down").and_then(Value::as_bool),
            search: parse_multi_spans(map_get(s, "search")),
            incsearch: parse_spans(map_get(s, "incsearch")),
            numbers: parse_numbers(map_get(s, "numbers")),
            continuation: parse_bools(map_get(s, "continuation")),
            highlights: parse_highlights(map_get(s, "highlights")),
            inlay_hints: parse_inlay_hints(map_get(s, "inlay_hints")),
            virt_text: parse_virt_text(map_get(s, "virt_text")),
            virt_lines: parse_virt_lines(map_get(s, "virt_lines")),
            diagnostics: parse_diagnostics(map_get(s, "diagnostics")),
            diagnostics_signs: parse_diagnostics_signs(map_get(s, "diagnostics_signs")),
            gutter_text: parse_virt_lines(map_get(s, "gutter_text")),
            diagnostics_virt: parse_diagnostics_virt(map_get(s, "diagnostics_virt")),
            line_bg: parse_line_bg(map_get(s, "line_bg"), styles),
            // The band's ids index this redraw's palette — snapshot it now, since
            // a later redraw will replace the live `styles`.
            styles: styles.to_vec(),
        }),
        _ => None,
    };
    WindowView {
        rect,
        region,
        // A flat redraw has no `focused` flag; its sole window is always focused.
        focused: map_get(m, "focused")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        lines: map_str_array(m, "lines"),
        cursor_row: map_u16(m, "cursor_row"),
        cursor_screen_col: map_u16(m, "cursor_screen_col"),
        cursor_inline_before: map_u16(m, "cursor_inline_before"),
        // Default 1 so an older server (no key) gives an ordinary one-cell cursor.
        cursor_width: map_get(m, "cursor_width")
            .and_then(Value::as_u64)
            .map(|n| n as u16)
            .unwrap_or(1)
            .max(1),
        secondary_cursors: parse_cursor_list(map_get(m, "cursors")),
        text_pointer: map_get(m, "text_pointer").and_then(Value::as_bool) == Some(true),
        cursor_hidden: map_get(m, "cursor_hidden").and_then(Value::as_bool) == Some(true),
        scrollbars: parse_scrollbars(map_get(m, "scrollbars")),
        leftcol: map_u16(m, "leftcol"),
        row_leftcol: map_get(m, "row_leftcol")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .map(|v| v.as_u64().unwrap_or(0) as u16)
                    .collect()
            })
            .unwrap_or_default(),
        status: parse_status(map_get(m, "status"), styles),
        // Default true so an older server (no flag) keeps the per-window status.
        status_visible: map_get(m, "status_visible")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        cursor_line: map_u64(m, "cursor_line") as usize,
        selection: parse_spans(map_get(m, "selection")),
        secondary_selection: parse_multi_spans(map_get(m, "secondary_selection")),
        search: parse_multi_spans(map_get(m, "search")),
        incsearch: parse_spans(map_get(m, "incsearch")),
        highlights: parse_highlights(map_get(m, "highlights")),
        diagnostics: parse_diagnostics(map_get(m, "diagnostics")),
        diagnostics_virt: parse_diagnostics_virt(map_get(m, "diagnostics_virt")),
        virt_text: parse_virt_text(map_get(m, "virt_text")),
        virt_lines: parse_virt_lines(map_get(m, "virt_lines")),
        diagnostics_signs: parse_diagnostics_signs(map_get(m, "diagnostics_signs")),
        sign_width: map_u16(m, "sign_width"),
        gutter_text_width: map_u16(m, "gutter_text_width"),
        gutter_text: parse_virt_lines(map_get(m, "gutter_text")),
        inlay_hints: parse_inlay_hints(map_get(m, "inlay_hints")),
        scroll,
        numbers: parse_numbers(map_get(m, "numbers")),
        continuation: parse_bools(map_get(m, "continuation")),
        number: map_get(m, "number")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        relativenumber: map_get(m, "relativenumber")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        cursorline: map_get(m, "cursorline")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        // `'colorcolumn'` as a plain array of 1-based columns; absent ⇒ no ruler.
        colorcolumn: map_get(m, "colorcolumn")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_u64().map(|n| n as u16))
                    .collect()
            })
            .unwrap_or_default(),
        line_bg: parse_line_bg(map_get(m, "line_bg"), styles),
        number_width: map_u16(m, "number_width"),
        foldcolumn_width: map_u16(m, "foldcolumn_width"),
        foldcolumn: map_str_array(m, "foldcolumn"),
        // `'padding'` as `[top, right, bottom, left]` cells (CSS order); absent ⇒
        // no margin (an older server, or the default).
        padding: parse_padding(map_get(m, "padding")),
        // The server always sends a tabstop ≥ 1; treat a missing/0 value as the
        // historical default of 8 so an older server still renders sanely.
        tabstop: match map_u16(m, "tabstop") {
            0 => 8,
            ts => ts,
        },
        floating: map_get(m, "floating")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        border: parse_border(map_get(m, "border")),
        title: {
            let t = map_str(m, "title");
            (!t.is_empty()).then_some(t)
        },
        unnamed: map_get(m, "unnamed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        chrome: {
            // The window's `winhighlight` chrome override map (`key -> style_id`),
            // resolved against this frame's palette. Absent / empty for a window
            // with no remap, so every field stays `None` (global-chrome fallback).
            let c = map_get(m, "chrome");
            WinChrome {
                normal: chrome_style(c, "normal", styles),
                line_nr: chrome_style(c, "line_nr", styles),
                cursor_line_nr: chrome_style(c, "cursor_line_nr", styles),
                cursor_line: chrome_style(c, "cursorline", styles),
                color_column: chrome_style(c, "colorcolumn", styles),
                end_of_buffer: chrome_style(c, "end_of_buffer", styles),
                status_line: chrome_style(c, "status_line", styles),
                status_line_nc: chrome_style(c, "status_line_nc", styles),
                normal_float: chrome_style(c, "normal_float", styles),
            }
        },
        image: match map_get(m, "image") {
            Some(Value::Map(im)) => Some(ImageData {
                path: map_str(im, "path"),
                size: map_u64(im, "size"),
                mtime_ms: map_u64(im, "mtime_ms"),
                remote: map_get(im, "remote")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }),
            _ => None,
        },
    }
}

/// Parse the `tabline` array: each entry a `{ label, modified, window_count }`
/// map. Empty (so no tabline drawn) when only one tab is open.
fn parse_tabline(value: Option<&Value>) -> Vec<TabData> {
    let Some(Value::Array(arr)) = value else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| match v {
            Value::Map(t) => Some(TabData {
                label: map_str(t, "label"),
                modified: map_get(t, "modified")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                window_count: map_u64(t, "window_count") as usize,
            }),
            _ => None,
        })
        .collect()
}

/// Parse the `region_tablines` map (`{ main, left, right, top, bottom }`, each a
/// `{ tabs, current, title }`). Absent on an older server ⇒ all-empty (no
/// per-region tablines drawn).
fn parse_region_tablines(value: Option<&Value>) -> RegionTablines {
    let Some(Value::Map(m)) = value else {
        return RegionTablines::default();
    };
    let region = |key: &str| -> RegionTabline {
        match map_get(m, key) {
            Some(Value::Map(r)) => RegionTabline {
                tabs: parse_tabline(map_get(r, "tabs")),
                current: map_u64(r, "current") as usize,
                title: map_str(r, "title"),
            },
            _ => RegionTabline::default(),
        }
    };
    RegionTablines {
        main: region("main"),
        left: region("left"),
        right: region("right"),
        top: region("top"),
        bottom: region("bottom"),
    }
}

/// Parse the `separators` array: each entry a `{ vertical, x, y, length }` map.
fn parse_separators(value: Option<&Value>) -> Vec<Separator> {
    let Some(Value::Array(arr)) = value else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| match v {
            Value::Map(s) => Some(Separator {
                vertical: map_get(s, "vertical")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                x: map_u16(s, "x"),
                y: map_u16(s, "y"),
                length: map_u16(s, "length"),
                region: WindowRegion::from_wire(
                    map_get(s, "region").and_then(Value::as_str).unwrap_or(""),
                ),
            }),
            _ => None,
        })
        .collect()
}
