//! Frontend-agnostic client model for bemtvi.
//!
//! Every UI is a client of the server's own RPC: it sends keystrokes as vim
//! key-notation and renders the [`View`] the server pushes in each `redraw`
//! notification (see the *View protocol* in `docs/architecture.md`). The parts of
//! that contract that don't depend on a rendering toolkit live here, so the
//! terminal client (`bemtvi-tui`) and a native GUI client share them rather than
//! re-implementing the wire decode and input encoding:
//!
//! - [`View`] and its sub-models ([`WindowView`], [`Separator`], [`PmenuData`],
//!   [`TabData`], [`ScrollData`]) plus the redraw decoder
//!   ([`View::from_redraw`] / [`View::update`]).
//! - A neutral [`Style`] / [`Border`] each client converts to its own toolkit.
//! - Input encoding: the [`Key`] enum, [`notation`], [`encode_text`], and
//!   [`encode_paste`].
//! - The scroll-slide state machine ([`ScrollAnim`], [`arm_scroll`]) every
//!   animating client drives from its own clock.

mod anim;
mod band;
mod fit;
mod hit_test;
pub mod images;
mod keys;
mod parse;
pub mod signals;
mod style;
mod view;

pub use anim::{arm_scroll, lerp, ScrollAnim};
pub use band::{clip_band_row, BandRow};
pub use fit::{
    doc_box, elide_keep_tail, elide_middle, fit_gutter_text, fit_row, gutter_cell, pmenu_row,
    pmenu_start, row_head_col, row_hl_extent, wrap_chars, CellRect,
};
pub use hit_test::{resize_handle_at, text_pointer_at, Geometry, ResizeCursor};
pub use keys::{encode_paste, encode_text, mouse_modifier, notation, notation_cmd, Key};
pub use parse::{
    DiagSign, DiagSpan, DiagVirt, HlSpan, IncSearchSpans, InlayHint, PmenuItem, SearchSpans,
    StatusSegment, VirtChunk, VirtPlacement,
};
pub use style::{Border, Style};
pub use view::{
    CmdlineLayout, ContentFloatData, FontSpec, GuiFontSpec, ImageData, MenuData, MenuField,
    MenuFilters, MenuPreview, MenuStyles, Padding, PmenuData, RegionTabline, RegionTablines,
    ScrollData, ScrollSpan, Scrollbars, Separator, TabData, View, WinRect, WindowRegion,
    WindowView,
};
