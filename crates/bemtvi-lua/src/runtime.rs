//! The embedded Lua VM and its Rust-facing API. [`LuaRuntime`] owns the `mlua`
//! state and the [`Shared`] effect buffer; its methods are the only way the
//! server talks to Lua — running chunks / callbacks, pushing the Rust→Lua state
//! mirrors (buffers, diagnostics, clients), and draining the queued effects. The
//! `vim.*` surface it drives is installed by [`crate::install`] and layered with
//! the `src/prelude/` Lua modules in [`LuaRuntime::new`].

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mlua::{Lua, LuaOptions, LuaSerdeExt, StdLib, Table};
use serde::Serialize;

use crate::convert::{json_to_lua, lua_int, lua_to_rmpv};
use crate::host::seed_package_path;
use crate::install::fs_stat_table;
use crate::install::{install_runtime_api, install_vim};
use crate::ops::{
    BufOp, CallbackArgs, ChoiceMenuReq, ClipboardOp, CompletePush, CompleteSetupReq, ConfirmReq,
    DecorInvalidate, DecorPublish, DiagnosticData, DockOp, ExtmarkOp, FeedKeysOp, FsValue,
    GitValue, GlobalOptionOp, HlSet, HttpServerRequest, InlayHintMirrorData, LayerOp, LoopOp,
    LspClientData, LspOp, LspPickerItem, LspProgressData, MouseOp, PanelOp, PickerOpenReq,
    PickerPush, RawKeymap, RawRhs, RegisterSetOp, SemanticTokenData, Sequenced, SnippetAddReq,
    SnippetSetupReq, StatuslinePublishReq, StatuslineSetupReq, TabOp, TerminalOpenReq,
    TextObjectOp, TsOp, UiFloatReq, UiInputReq, UiSelectReq, ViewOp, WindowOp, WorkspaceOptionOp,
};

/// `skip_serializing_if` predicate: drop a `false` flag from the serialized
/// table so an unset attribute is *absent*, not `false` — matching how neovim's
/// API (`nvim_get_hl`) reports only the attributes that are set.
fn is_false(b: &bool) -> bool {
    !*b
}

/// Serde skip helper: omit a `true`-valued field (e.g. the default `right_gravity`),
/// so only the non-default gravity rides the extmark-mirror wire.
fn is_true(b: &bool) -> bool {
    *b
}

/// `skip_serializing_if` predicate for the float's `win`: omit it when `0` (no
/// parent), the sentinel the server uses for a non-`relative="win"` float.
fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The outcome of resolving a command-line completion request
/// (`Runtime::run_cmdline_complete`): either inline catalog candidates for the
/// wildmenu, or a signal that the Lua source launched the file picker instead
/// (`:e <Tab>` and the other file-taking commands) — the server then dismisses
/// the command line and lets the queued picker take over.
#[derive(Clone, Debug)]
pub enum CmdlineComplete {
    /// `(label, insert, doc)` rows for the wildmenu (command names / `:set` options).
    Candidates(Vec<(String, String, String)>),
    /// The source opened the file picker; there is no wildmenu to render.
    PickerLaunched,
}

/// One window's row in the Rust→Lua window mirror, in layout order. The
/// number/relativenumber flags back `vim.wo`'s wired window-local options;
/// `float` carries a floating window's placement so `nvim_win_get_config` reads
/// it from Lua (`None` for a tiled window). Serialized into its Lua table by
/// `to_value`; the field names are the table keys, so they match the shape the
/// `nvim_win_*` getters expect.
#[derive(Clone, Debug, Default, Serialize)]
pub struct WindowMirror {
    pub id: u64,
    pub buffer: u64,
    /// 1-based cursor row, neovim convention.
    pub row: u64,
    /// 0-based cursor column.
    pub col: u64,
    pub width: u64,
    /// The cells the left gutter takes before the text: the fold column, the sign
    /// column and the number gutter (`getwininfo().textoff` in neovim), so
    /// `width - textoff` is the text area a plugin can centre content in.
    pub textoff: u64,
    /// The text area in cells, past every gutter and the window's `'padding'`: the
    /// width its lines wrap into, as the core computes it (what a decor provider gets
    /// as `ctx.width`). `width - textoff` leaves `'padding'` in.
    pub text_width: u64,
    /// Text rows (the rect height minus the status line).
    pub height: u64,
    pub number: bool,
    pub relativenumber: bool,
    /// `'cursorline'` — whether the cursor's screen line is highlighted (so
    /// `vim.wo`/`vim.o` read it back).
    pub cursorline: bool,
    /// `'wrap'` — whether long lines soft-wrap (so `vim.wo`/`vim.o` read it back;
    /// also what makes a programmatic `vim.wo.wrap = true` reach the core).
    pub wrap: bool,
    /// `'scrollanim'` — whether this window's viewport scrolls animate, **resolved**
    /// (the window-local override or, when unset, the global default), so
    /// `vim.wo[win].scrollanim` reads back the value in effect.
    pub scrollanim: bool,
    /// `numberwidth` — the minimum number-gutter width (so `vim.wo`/`vim.o` read it
    /// back).
    pub numberwidth: u64,
    /// `'scrolloff'` — the vertical scroll margin kept above/below the cursor (so
    /// `vim.wo`/`vim.o` read it back; the write path reaches the core through the
    /// `btv._win_set_option` bridge like the other window options).
    pub scrolloff: u64,
    /// `'colorcolumn'` as its raw comma-separated column list (empty ⇒ no ruler),
    /// for `vim.wo`/`vim.o` read-back.
    pub colorcolumn: String,
    /// `signcolumn` in its string form (`no`/`auto`/`auto:1-3`/`yes`/`yes:2`),
    /// for `vim.wo`/`vim.o` read-back.
    pub signcolumn: String,
    /// `'fillchars'` as the raw `key:char` list string (empty ⇒ vim's default
    /// look), for `vim.wo`/`vim.o` read-back.
    pub fillchars: String,
    /// `'list'` — whether invisible characters are drawn (so `vim.wo`/`vim.o` read
    /// it back).
    pub list: bool,
    /// `'listchars'` as the raw `key:chars` list string, for `vim.wo`/`vim.o`
    /// read-back.
    pub listchars: String,
    /// `'linebreak'` — whether a soft-wrapped row breaks at a blank instead of
    /// mid-word (so `vim.wo`/`vim.o` read it back).
    pub linebreak: bool,
    /// `'displaymotion'` — whether `j`/`k` step display rows on a wrapped line (so
    /// `vim.wo`/`vim.o` read it back).
    pub displaymotion: bool,
    /// `'breakindent'` — whether soft-wrap continuation rows keep the wrapped line's
    /// indent (so `vim.wo`/`vim.o` read it back).
    pub breakindent: bool,
    /// `'showbreak'` — the marker drawn at the start of a continuation row (empty ⇒
    /// none), for `vim.wo`/`vim.o` read-back.
    pub showbreak: String,
    /// `'breakindentopt'` as its raw comma-separated flag list, for `vim.wo`/`vim.o`
    /// read-back.
    pub breakindentopt: String,
    /// `'sidescroll'` — the minimum horizontal scroll step, for `vim.wo`/`vim.o`
    /// read-back.
    pub sidescroll: u64,
    /// `'sidescrolloff'` — the horizontal margin kept beside the cursor, for
    /// `vim.wo`/`vim.o` read-back.
    pub sidescrolloff: u64,
    /// `'foldcolumn'` — the width of the fold-marker gutter, for `vim.wo`/`vim.o`
    /// read-back.
    pub foldcolumn: u64,
    /// `'foldenable'` — whether closed folds collapse on screen, for `vim.wo`/`vim.o`
    /// read-back.
    pub foldenable: bool,
    /// `'foldlevel'` — the depth below which computed folds display closed, for
    /// `vim.wo`/`vim.o` read-back.
    pub foldlevel: u64,
    /// `'winhighlight'` as its raw `Group:Group` remap list (empty ⇒ no remap), for
    /// `vim.wo`/`vim.o` read-back.
    pub winhighlight: String,
    /// `'padding'` in its canonical shorthand string (`""` ⇒ no margin; `"2"`
    /// uniform; `"1 2"` vert/horiz; `"1 2 3 4"` top/right/bottom/left), for
    /// `vim.wo`/`vim.o` read-back.
    pub padding: String,
    /// First visible buffer line, 1-based (neovim's `winsaveview().topline`).
    pub topline: u64,
    /// First visible screen column (`winsaveview().leftcol`).
    pub leftcol: u64,
    /// Screen rows of the top line scrolled off above the window (`'displaymotion'`
    /// scrolling opens a view partway through a wrapped line); `0` otherwise.
    pub skiprow: u64,
    /// The same as screen columns (`winsaveview().skipcol`): where the first wrap row
    /// the view shows begins.
    pub skipcol: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub float: Option<FloatMirror>,
    /// This window's jumplist for `vim.fn.getjumplist`, oldest-first. Omitted from
    /// the table when empty (the common case), so an unused jumplist costs nothing
    /// across the mirror.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub jumps: Vec<JumpMirror>,
    /// The jumplist navigation pointer (`getjumplist`'s `curidx`): a 0-based index
    /// into `jumps`, equal to `jumps.len()` when sitting at the present (not
    /// navigating with `<C-o>`/`<C-i>`).
    pub jump_idx: u64,
    /// The jumplist's **generation** — bumped by the core whenever the entries or
    /// the pointer change. The server pushes the full [`jumps`](Self::jumps) list
    /// only when this moved; when it matches the last push, `jumps` is omitted and
    /// the Lua side carries the old list over, so a repaint never re-serializes a
    /// whole jumplist.
    pub jump_gen: u64,
}

/// One jumplist entry's row in a [`WindowMirror`], pre-shaped into the dict
/// `vim.fn.getjumplist` returns: `bufnr`, `lnum` (1-based, the server adds the
/// `+1`), `col` (0-based byte), and `coladd` (always `0` — bemtvi has no
/// `virtualedit`). Serialized by `to_value`, so the field names are the table keys.
#[derive(Clone, Debug, Serialize)]
pub struct JumpMirror {
    pub bufnr: u64,
    pub lnum: u64,
    pub col: u64,
    pub coladd: u64,
}

/// A floating window's placement for the [`WindowMirror`], pre-formatted into the
/// strings `nvim_win_get_config` returns (the server translates the core's
/// `FloatConfig` enums into these so bemtvi-lua stays free of the core's types).
#[derive(Clone, Debug, Serialize)]
pub struct FloatMirror {
    /// `"editor"` / `"win"` / `"cursor"`.
    pub relative: String,
    /// The parent window for `relative == "win"`, else `0` (omitted).
    #[serde(skip_serializing_if = "is_zero")]
    pub win: u64,
    /// `"NW"` / `"NE"` / `"SW"` / `"SE"`.
    pub anchor: String,
    pub row: i64,
    pub col: i64,
    pub width: u64,
    pub height: u64,
    /// The high-level alignment word (`"top-right"` / `"center"` / …) when the float
    /// is aligned, omitted for the low-level `anchor`/`row`/`col` form.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    pub zindex: u64,
    pub focusable: bool,
    /// `"none"` / `"single"` / `"rounded"` / `"double"` / `"solid"`.
    pub border: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// One tab page's row in the Rust→Lua tab mirror, in tabline order. Backs the
/// `vim.api.nvim_tabpage_*` reads (`list_wins`/`get_win`/`is_valid`/`get_number`)
/// the same way [`WindowMirror`] backs the window getters, so they resolve from
/// Lua without an RPC round-trip.
#[derive(Clone, Debug, Default, Serialize)]
pub struct TabMirror {
    pub id: u64,
    /// The tab's window ids, in its in-tab layout order.
    pub windows: Vec<u64>,
    /// The buffer shown in each window, parallel to `windows`. Lets
    /// `vim.fn.tabpagebuflist` resolve an inactive tab's buffers (the global
    /// window mirror only carries the current tab's windows).
    pub buffers: Vec<u64>,
    /// The tab's focused window id (`nvim_tabpage_get_win`).
    pub current_window: u64,
}

/// One quickfix entry's row in the Rust→Lua `btv._qflist` mirror, pushed before
/// each chunk so `vim.fn.getqflist()` reads the live list. Fields mirror the dict
/// vim's `getqflist()` returns (minus the buffer-resolved extras Phase 1 omits).
#[derive(Clone, Debug, Default)]
pub struct QfMirror {
    pub filename: String,
    pub bufnr: i32,
    pub module: String,
    pub lnum: i64,
    pub end_lnum: i64,
    pub col: i64,
    pub end_col: i64,
    pub vcol: bool,
    pub nr: i32,
    pub pattern: String,
    pub text: String,
    /// Type char as a string (`"E"`/`"W"`/`"I"`/`"N"`), empty if none.
    pub typ: String,
    pub valid: bool,
}

/// One buffer's entry in an extmark mirror push: `None` when no namespace changed
/// (Lua keeps every row it holds), otherwise the namespaces that did, each with its
/// new rows (`Some`) or dropped (`None`). Namespaces left out keep their rows.
pub type ExtmarkPatch = Option<Vec<(u32, Option<Vec<ExtmarkMirror>>)>>;

/// One extmark's row in the Rust→Lua extmark mirror, pushed before each chunk so
/// `nvim_buf_get_extmarks` reads positions current with the buffer. `(row, col)`
/// are 0-based, the server having converted the byte anchors against the rope.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ExtmarkMirror {
    pub ns: u32,
    pub id: u64,
    pub row: u64,
    pub col: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_row: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_col: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hl_group: Option<String>,
    pub priority: u32,
    /// The mark's gutter sign glyph (`sign_text`), if any — round-tripped so a
    /// `get_extmarks(details=true)` AFTER the tick (when the server refreshes this
    /// mirror) still surfaces it, not just the same-chunk write-through.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_hl_group: Option<String>,
    /// The `line_fill` text / hl (round-tripped like the signs, so a details read
    /// after the tick still surfaces the whole-line fill the mark carries).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_fill_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_fill_hl: Option<String>,
    /// The full-line background group (`line_hl_group`) — round-tripped like the
    /// signs / line-fill so a `get_extmarks(details=true)` AFTER the tick (once the
    /// server refreshes this mirror) still surfaces it, not just the same-chunk
    /// write-through. It RENDERS via the per-window `line_bg` layer, so it is real
    /// state a details read must keep returning.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_hl_group: Option<String>,
    /// The gutter text column's chunks, each `[text]` or `[text, hl_group]` —
    /// round-tripped like the signs. A chunk is a list rather than a pair with an
    /// optional group so an absent group reads back `nil`, not a `null` sentinel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gutter_text: Option<Vec<Vec<String>>>,
    /// The virtual lines (`virt_lines`), each a list of `[text]` / `[text, hl_group]`
    /// chunks, and whether they sit above the line (`virt_lines_above`) — round-tripped
    /// like the signs, so a details read after the tick still sees what the mark draws
    /// (a plugin reading back its own alignment fillers found them gone).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub virt_lines: Option<Vec<Vec<Vec<String>>>>,
    #[serde(skip_serializing_if = "is_false")]
    pub virt_lines_above: bool,
    /// Anchor gravity — round-tripped so a `get_extmarks(details=true)` after the tick
    /// surfaces the same flags the write-through stored. Only the *non-default* value
    /// rides the wire (start defaults right-gravity `true`, end defaults left-gravity,
    /// i.e. `end_right_gravity == false`); the Lua rebuilder fills the default when a
    /// field is absent.
    #[serde(skip_serializing_if = "is_true")]
    pub right_gravity: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub end_right_gravity: bool,
}

/// One highlight group's row in the Rust→Lua highlight mirror (`btv._hl_defs`),
/// pushed when the core registry changes so `nvim_get_hl` reads live definitions.
/// Colors ride as the `0xRRGGBB` integers neovim's API reports; a `link` group
/// carries only `link` (its attrs are ignored, matching neovim), and the Lua side
/// follows the chain when asked for the resolved form (`{ link = false }`).
#[derive(Clone, Debug, Default, Serialize)]
pub struct HlDefMirror {
    /// The namespace this group lives in (`0` is global). Keys the per-namespace
    /// mirror push, so it isn't part of the serialized row.
    #[serde(skip)]
    pub ns: u32,
    /// The group name keys the mirror table (`btv._hl_defs[name]`), so it isn't a
    /// field of the serialized entry.
    #[serde(skip)]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fg: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sp: Option<u32>,
    #[serde(skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub underline: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub undercurl: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub strikethrough: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub reverse: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// One buffer's **line-range delta** for the Rust→Lua mirror: replace mirror rows
/// `[start, old_end)` with `lines`. Rows are 0-based and the range is end-exclusive
/// (the `nvim_buf_set_lines` convention the whole buffer surface uses); `lines` is
/// read from the rope *after* the batch landed, so it is the final content of the
/// span. A pure insertion has `start == old_end`; a pure deletion has empty `lines`.
#[derive(Clone, Debug, Serialize)]
pub struct LinesDelta {
    pub start: u64,
    pub old_end: u64,
    pub lines: Vec<String>,
}

/// One buffer's row in the Rust→Lua buffer mirror (`btv._buffers[bufnr]`). `lines`
/// rides only on the ticks where the buffer changed (the server passes `None` to
/// reuse the table already in Lua, the bulk the per-chunk push otherwise skips);
/// `bufnr` is both the mirror key and a field the entry carries.
#[derive(Clone, Debug, Serialize)]
pub struct BufMirror {
    pub bufnr: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<String>>,
    /// The **incremental** alternative to `lines`: the rows that changed since the
    /// last push, as one replaced line span. Present only when `lines` is absent and
    /// the buffer's text moved — the Lua side splices it into the array it already
    /// holds, so an edit costs O(changed rows) instead of re-serializing the whole
    /// buffer. Both absent ⇒ the buffer's text did not change and the prior array
    /// carries over unchanged. See
    /// `docs/plans/2026-08-07-incremental-buffer-mirror.md`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta: Option<LinesDelta>,
    pub name: String,
    /// The buffer's `changedtick` — the monotonic counter the core bumps on every
    /// text change. Backs `btv.buf.changedtick` (neovim's `nvim_buf_get_changedtick`),
    /// the canonical "did this buffer's text change" signal a plugin caches derived
    /// state against (an enumerated match list, a parse, a computed count) instead of
    /// recomputing it on every event. Always carried — it is one integer, and it is
    /// precisely the field a consumer needs on the ticks where `lines` is *omitted*.
    pub changedtick: u64,
    /// Whether this buffer belongs to the **focused** window layer (the main area
    /// or whichever dock currently holds focus). Backs `btv.buf.list{ focused = true }`,
    /// the per-region buffer list — the buffer list is scoped per layer (see
    /// `OpenBuffer::layer` in core).
    pub focused: bool,
    /// The buffer's **last-known cursor line** (1-based) — the live cursor when it is
    /// the current buffer, the position stashed on switch otherwise. Exactly what `:ls`
    /// prints as `line N` (both read the core's
    /// [`buffer_last_line`](bemtvi_core::Editor::buffer_last_line)), so `btv.bufinfo.get`
    /// and the `buffers` picker report the same line the listing does instead of a
    /// placeholder. Always carried — one integer, and the buffer whose line a caller
    /// wants is usually one whose text did *not* change this tick.
    pub lnum: u64,
    /// Whether the LSP protocol's lines differ from the buffer's rows: whether it holds
    /// a lone `\r`, a line end to the protocol and a character to the editor
    /// ([`Buffer::lsp_lines_differ`](bemtvi_core::Buffer::lsp_lines_differ)). Lets the
    /// Lua LSP helpers convert positions only in such a buffer, and keep the identity
    /// (no scan of the lines) everywhere else. One flag, O(1) to compute.
    pub lsp_lines_differ: bool,
}

/// One buffer's wired buffer-local options (`btv._bo_mirror[bufnr]`) read by
/// `vim.bo` / `nvim_get_option_value`. `bufnr` keys the table, so it isn't a
/// field of the serialized entry.
#[derive(Clone, Debug, Serialize)]
pub struct BoMirror {
    #[serde(skip)]
    pub bufnr: u64,
    pub tabstop: usize,
    pub shiftwidth: usize,
    pub softtabstop: isize,
    pub expandtab: bool,
    /// The buffer's `'autoindent'` / `'smartindent'` flags (the grammar-free
    /// indent fallbacks) and `'autopairs'` flag (bracket/quote auto-pairing),
    /// mirrored so `vim.bo.autoindent` / `.smartindent` / `.autopairs` read the
    /// core's value regardless of who set it (`:set`, `vim.bo`).
    pub autoindent: bool,
    pub smartindent: bool,
    pub autopairs: bool,
    /// Whether `=` reindents blank lines (`'indentemptylines'`), mirrored so
    /// `btv.bo.indentemptylines` / `vim.bo.indentemptylines` read the core value.
    pub indentemptylines: bool,
    /// The buffer's *effective* `'regexsyntax'` dialect (`"pcre"`/`"vim"`) — its
    /// local override resolved against the global, so `vim.bo.regexsyntax` reads
    /// what `/`/`:s` actually use in this buffer.
    pub regexsyntax: String,
    /// The buffer's `'fileencoding'` (the on-disk charset, e.g. `"utf-8"` /
    /// `"latin1"`), mirrored so `vim.bo.fileencoding` reads the core's value
    /// regardless of who set it (`:set fenc`, `vim.bo`, read-detection).
    pub fileencoding: String,
    /// The buffer's `'bomb'` flag (whether a BOM is written), mirrored for
    /// `vim.bo.bomb`.
    pub bomb: bool,
    /// The buffer's `'fileformat'` (`"unix"`/`"dos"`/`"mac"`), mirrored so
    /// `btv.bo.fileformat` / `vim.bo.fileformat` read the core's value (set from the
    /// bytes on read or by `:set ff=`).
    pub fileformat: String,
    /// The buffer's `'endofline'` (whether its document ends with a line break) and
    /// `'fixendofline'` (whether a write supplies a missing one), mirrored so
    /// `btv.bo.endofline` / `vim.bo.fixendofline` read the core's values (set from the
    /// bytes on read, by `:set [no]eol` / `:set [no]fixeol`, or here).
    pub endofline: bool,
    pub fixendofline: bool,
    pub modified: bool,
    /// The buffer's filetype (the treesitter language noun) — explicit override
    /// or extension-derived, mirrored so `btv.bo.filetype` / `vim.bo.filetype` read
    /// the core's value regardless of who set it (`:set`, `btv.bo`, `:setf`). Empty
    /// when the buffer has no filetype.
    pub filetype: String,
    /// Whether treesitter highlighting is enabled for the buffer (the
    /// `ts_highlight` noun); mirrored so `btv.bo.ts_highlight` reads the core flag.
    pub ts_highlight: bool,
    /// The buffer's *effective* `'commentstring'` — its explicit override, or the
    /// filetype's built-in default when none — mirrored so `btv.bo.commentstring`
    /// reads what `gc`/`gcc` actually wrap lines with.
    pub commentstring: String,
    /// Whether the buffer accepts edits — its `'modifiable'` flag, and `false` for a
    /// read-only kind (a `btv.view`, a live terminal, the quickfix list) whatever the
    /// flag says — mirrored so `vim.bo.modifiable` reads it and `btv.buf.set_lines`
    /// can fail loud *before* queueing an edit the buffer would refuse.
    pub modifiable: bool,
    /// The buffer's `'buftype'` (`""` ordinary, `"nofile"` scratch surface,
    /// `"quickfix"`, `"terminal"`), mirrored so `vim.bo.buftype` / `btv.bo.buftype`
    /// read the core's value — the neovim-idiomatic "is this a real file buffer"
    /// signal a plugin filters on (e.g. skip git/statusline work on a scratch panel).
    pub buftype: String,
    /// The buffer's `'foldmethod'` (`"manual"` / `"indent"` / `"expr"` / `"marker"`),
    /// mirrored so `vim.bo.foldmethod` reads the core's value however it was set.
    pub foldmethod: String,
    /// The buffer's *effective* `'foldexpr'` — its own expression, or the global value
    /// when it has none — mirrored for `vim.bo.foldexpr`. Empty ⇒ no expression.
    pub foldexpr: String,
    /// The buffer's *effective* `'foldmarker'` pair as the `open,close` string `:set`
    /// echoes (vim's `{{{,}}}` when neither the buffer nor the global value sets one),
    /// mirrored for `vim.bo.foldmarker`.
    pub foldmarker: String,
    /// The buffer's `'foldnestmax'` and `'foldminlines'` — the structural bounds on
    /// computed folds — mirrored for `vim.bo` read-back.
    pub foldnestmax: usize,
    pub foldminlines: usize,
    /// The buffer's `'undolevels'` — how many undo states its history keeps —
    /// mirrored for `vim.bo` read-back.
    pub undolevels: i64,
}

/// One buffer change projected into neovim's `nvim_buf_attach` `on_bytes`
/// argument tuple, fired through [`LuaRuntime::fire_buf_bytes`] so an attached
/// `on_bytes` callback can edit its state and reparse incrementally. The
/// row/col fields are *relative* deltas exactly as neovim's `on_bytes` reports
/// them (see the server's `on_bytes_edit`, which builds these); the runtime
/// forwards them verbatim to the prelude's `btv._buf_bytes_changed`.
#[derive(Clone, Debug)]
pub struct BufBytesEdit {
    pub bufnr: u64,
    pub tick: u64,
    pub start_row: u64,
    pub start_col: u64,
    pub start_byte: u64,
    pub old_row: u64,
    pub old_col: u64,
    pub old_byte: u64,
    pub new_row: u64,
    pub new_col: u64,
    pub new_byte: u64,
}

/// The **global values** of the buffer-local options (`btv._bo_global`) — the tier a new
/// buffer is born from, read by `vim.go` / `vim.opt_global`. Exactly the slots that have
/// a tier and no more: the read-derived ones (`fileencoding`, `bomb`, `fileformat`,
/// `endofline`) and `modifiable` have no global value, so mirroring them here would invite
/// a `vim.go` read of something that does not exist. `'regexsyntax'` is absent for the
/// opposite reason — its global value is the *editor-wide* option (`btv._go_mirror`), which
/// an inheriting buffer already resolves through. See
/// `docs/plans/2026-08-01-global-local-options.md`.
#[derive(Clone, Debug, Serialize)]
pub struct BoGlobalMirror {
    pub tabstop: usize,
    pub shiftwidth: usize,
    pub softtabstop: isize,
    pub expandtab: bool,
    pub autoindent: bool,
    pub smartindent: bool,
    pub autopairs: bool,
    pub indentemptylines: bool,
    pub fixendofline: bool,
    pub foldmethod: String,
    pub foldnestmax: usize,
    pub foldminlines: usize,
    pub undolevels: i64,
    /// The three buffer options stored in a per-buffer map rather than an options slot.
    /// Empty ⇒ no global value: `commentstring` then falls through to the filetype
    /// default, `foldexpr` to "no expression", `foldmarker` reads vim's `{{{,}}}`.
    pub commentstring: String,
    pub foldexpr: String,
    pub foldmarker: String,
}

/// The **global values** of the window-local options (`btv._wo_global`) — the tier
/// `:setglobal` / `vim.go` read and write, and what a window minted with no source window
/// to copy (a dock, the quickfix tab) is born from. A split still copies the window it
/// came from, as in vim.
///
/// Every window option in the catalog belongs here — `has_global_tier` says `true` for all
/// of them — and `every_tiered_option_is_carried_by_the_go_mirror` walks the catalog to
/// prove it. A field missing here is not a missing *write* (the core tier still moves) but
/// a permanently stale *read*: the prelude's own echo is wiped by the next push of this
/// struct, so `vim.go.<name>` falls back to the built-in default forever.
#[derive(Clone, Debug, Serialize)]
pub struct WoGlobalMirror {
    pub number: bool,
    pub relativenumber: bool,
    pub cursorline: bool,
    pub wrap: bool,
    pub linebreak: bool,
    pub displaymotion: bool,
    pub breakindent: bool,
    pub foldenable: bool,
    pub scrolloff: usize,
    pub sidescroll: usize,
    pub sidescrolloff: usize,
    pub numberwidth: usize,
    pub foldcolumn: usize,
    pub foldlevel: usize,
    pub signcolumn: String,
    pub colorcolumn: String,
    pub showbreak: String,
    pub breakindentopt: String,
    pub fillchars: String,
    pub list: bool,
    pub listchars: String,
    pub padding: String,
    pub winhighlight: String,
}

/// The wired global options (`btv._go_mirror`) read by `vim.o`. Serialized as one
/// flat table, so the awkward positional signature the hand-rolled setter carried
/// becomes a single struct the caller fills by field name.
#[derive(Clone, Debug, Serialize)]
pub struct GoMirror {
    pub ignorecase: bool,
    pub smartcase: bool,
    pub wrapscan: bool,
    pub hlsearch: bool,
    pub incsearch: bool,
    pub showtabline: u8,
    pub laststatus: u8,
    /// `'cmdheight'` — `1` keeps the bottom row for the command line, `0` hides it
    /// while idle. Backs `vim.o.cmdheight` / `btv.o.cmdheight`.
    pub cmdheight: u8,
    /// `'pummaxwidth'` — the popup menu's width cap in columns (`0` = no maximum).
    /// Backs `vim.o.pummaxwidth` / `btv.o.pummaxwidth`.
    pub pummaxwidth: u64,
    /// `'report'` — how many changed lines a command must exceed before it says so
    /// on the message line. Backs `vim.o.report` / `btv.o.report`.
    pub report: u64,
    /// `'showcmd'` — whether the partly-typed command shows in the last line's
    /// corner. Backs `vim.o.showcmd` / `btv.o.showcmd`.
    pub showcmd: bool,
    pub statusline: String,
    pub tabline: String,
    pub guifont: String,
    /// `'guiglyphoverflow'` — when a square one-cell glyph may render over the cell to
    /// its right. Backs `vim.o.guiglyphoverflow` / `btv.o.guiglyphoverflow`.
    pub guiglyphoverflow: String,
    /// `'guimaximize'` — whether the native GUI's window opens maximized
    /// (`remember`/`always`/`never`). Backs `vim.o.guimaximize` / `btv.o.guimaximize`.
    pub guimaximize: String,
    /// `'guiposition'` — where the native GUI's window opens (`remember`/`centered`).
    pub guiposition: String,
    /// `'guisize'` — how large it opens (`remember` or `{W}%x{H}%`).
    pub guisize: String,
    /// `'guiopacity'` — how opaque (`0`–`100`) the GUI paints the `Normal` background.
    /// Backs `vim.o.guiopacity` / `btv.o.guiopacity`.
    pub guiopacity: u8,
    /// `'guihlopacity'` — how opaque (`0`–`100`) the GUI paints every other
    /// background, floats included. Backs `vim.o.guihlopacity` / `btv.o.guihlopacity`.
    pub guihlopacity: u8,
    /// `'imdisable'` — whether the GUI keeps its input method (IME) off. Backs
    /// `vim.o.imdisable` / `btv.o.imdisable`.
    pub imdisable: bool,
    /// The mouse options: `'mouse'` (the modes it is enabled in), `'mousemodel'`
    /// (what right-click does), `'mousescroll'` (the wheel step) and `'mousetime'` (the
    /// multi-click interval in ms). Back `btv.o.mouse` & co., and `OptionSet` for them.
    pub mouse: String,
    pub mousemodel: String,
    pub mousescroll: String,
    pub mousetime: u64,
    /// The `'regexsyntax'` dialect (`"pcre"`/`"vim"`) backing `vim.o.regexsyntax`.
    pub regexsyntax: String,
    /// The `'fileencodings'` read-detection list (comma-separated) backing
    /// `vim.o.fileencodings`.
    pub fileencodings: String,
    /// `'autoread'` — whether `:checktime` silently reloads an externally-changed,
    /// unmodified buffer. Backs `vim.o.autoread`.
    pub autoread: bool,
    /// `'indentdetect'` — whether an opened file's own indentation sets that buffer's
    /// `'expandtab'` / `'shiftwidth'`. Backs `vim.o.indentdetect` / `btv.o.indentdetect`.
    pub indentdetect: bool,
    /// `'imagepreview'` — whether image files open as rendered previews rather than
    /// raw bytes. Backs `vim.o.imagepreview` / `btv.o.imagepreview`.
    pub imagepreview: bool,
    /// `'modeless'` — whether the session edits like a GUI editor (no Normal mode
    /// over a modifiable buffer). Backs `btv.o.modeless`.
    pub modeless: bool,
    /// `'httphost'` — the interface `btv.http.mount` binds its listener on. Backs
    /// `vim.o.httphost` / `btv.o.httphost`.
    pub httphost: String,
    /// `'httpport'` — the port `btv.http.mount` binds its listener on (`0` picks a free
    /// one). Backs `vim.o.httpport` / `btv.o.httpport`.
    pub httpport: u16,
    /// `'scrollanim'` — whether viewport scrolls animate as a slide. Backs
    /// `vim.o.scrollanim`.
    pub scrollanim: bool,
    /// `'scrollanimduration'` — the scroll-animation duration ceiling in ms (`0`
    /// disables). Backs `vim.o.scrollanimduration`.
    pub scrollanimduration: u64,
    /// `'scrollback'` — the terminal scrollback cap in rows. Backs `vim.o.scrollback`.
    pub scrollback: u64,
    /// `'history'` — the per-ring history cap. Backs `vim.o.history` / `btv.o.history`.
    pub history: u64,
    /// `'persisthistory'` — where history persists (`none`/`workspace`/`global`, comma
    /// list). Backs `vim.o.persisthistory` / `btv.o.persisthistory`.
    pub persisthistory: String,
    /// `'background'` — `"light"` or `"dark"`, the palette a colorscheme picks. Backs
    /// `vim.o.background` / `btv.o.background`.
    pub background: String,
    /// `'timeout'` — whether a mapped sequence waits `timeoutlen` to resolve (on) or
    /// is held forever for the next key (off). Backs `vim.o.timeout` / `btv.o.timeout`.
    pub timeout: bool,
    /// `'timeoutlen'` — the mapped-sequence wait in ms. Backs `vim.o.timeoutlen`.
    pub timeoutlen: u64,
    /// The editor screen extent backing `vim.o.columns` / `vim.o.lines`, so a
    /// float-positioning plugin can center its windows.
    pub columns: u64,
    pub lines: u64,
    /// The quickfix `'errorformat'` / `'switchbuf'` and the `:make`/`:grep`
    /// programs + grep parser, so a config reading them through `vim.o` sees the
    /// live value (and a `vim.o.makeprg = …` write round-trips).
    pub errorformat: String,
    pub switchbuf: String,
    pub makeprg: String,
    pub grepprg: String,
    pub grepformat: String,
    /// `'qfdock'` — whether quickfix/location lists open as bottom-dock tabs (bemtvi)
    /// vs a split (vim/telescope). Backs `vim.o.qfdock` / `btv.o.qfdock`.
    pub qfdock: bool,
    /// `'bdclosetab'` — whether `:bd` of a tab's last buffer closes the tab (bemtvi)
    /// rather than loading a sibling. Backs `vim.o.bdclosetab` / `btv.o.bdclosetab`.
    pub bdclosetab: bool,
    /// `'relativesplits'` — whether a saved session stores split sizes as proportional
    /// percentages (default true). Backs `btv.o.relativesplits`. The serialized Lua mirror
    /// key must equal the canonical option name (squashed, no `_`), which the snake_case
    /// Rust field doesn't — so it's renamed for the `btv._go_mirror` table.
    #[serde(rename = "relativesplits")]
    pub relative_splits: bool,
    /// `'relativedocks'` — whether a saved session stores dock sizes as a percentage
    /// of the screen (default false). Backs `btv.o.relativedocks`.
    #[serde(rename = "relativedocks")]
    pub relative_docks: bool,
    /// `'equalalways'` — whether opening/closing a window re-equalizes all windows
    /// to even sizes (default true). Backs `vim.o.equalalways` / `btv.o.equalalways`.
    pub equalalways: bool,
    /// `'workspacepersistunnamed'` — whether a workspace session persists modified
    /// `[No Name]` buffers with their contents (default true). Backs
    /// `btv.o.workspacepersistunnamed`.
    #[serde(rename = "workspacepersistunnamed")]
    pub workspace_persist_unnamed: bool,
}

/// The pure-Lua `vim.*` prelude, split into focused modules under `src/prelude/`
/// and loaded in this order at VM init — the order is significant (a later module
/// reads `vim.*` an earlier one installed), so it mirrors the original single
/// file top to bottom: the core stdlib first, the runtime/registry services, then
/// the editor-facing surfaces. `(chunk name, source)`; the name shows up in Lua
/// tracebacks.
const PRELUDE_MODULES: &[(&str, &str)] = &[
    // Pure helpers first (btv.tbl / btv.list / btv.str / btv.iter + bit), then the VM
    // runtime services (schedule / notify / callbacks).
    ("bemtvi:prelude/stdlib", include_str!("prelude/stdlib.lua")),
    (
        "bemtvi:prelude/runtime",
        include_str!("prelude/runtime.lua"),
    ),
    // btv.promise / btv.async — Promises/A+ over the deferral primitives (btv.schedule
    // for microtasks, btv.timer for btv.promise.delay), both from runtime.lua just
    // above. It is the async FOUNDATION every later surface builds on (process /
    // picker / complete / btv.ui), so it loads early — right after the runtime
    // services it needs and before any of them.
    (
        "bemtvi:prelude/promise",
        include_str!("prelude/promise.lua"),
    ),
    // btv.utils: the general helper namespace (btv.utils.debounce, the path helpers,
    // …) — builds on the timer and promise surfaces just above, and loads before
    // every editor-facing surface so any of them can lean on a util.
    ("bemtvi:prelude/utils", include_str!("prelude/utils.lua")),
    // btv.glob: shell/gitignore-style path patterns over the btv._glob* bridges (the
    // canonical engine is bemtvi_core::glob — globset parses, the translated regex is
    // compiled and cached). Pure string math, no editor state, so it sits with the
    // other utilities — and BEFORE autocmd.lua, whose pattern matcher is built on it.
    ("bemtvi:prelude/glob", include_str!("prelude/glob.lua")),
    // The Rust↔Lua mirror state, shared resolvers, context lock, and the scalar
    // surfaces (variables / options / registers) the entity API reads.
    ("bemtvi:prelude/state", include_str!("prelude/state.lua")),
    // The shared window-geometry normalizer (`btv._geom`): one place that validates
    // size specs / alignment words / margin and emits the wire shape every surface
    // (floats, `btv.view`, pickers, the panel) sends. Loaded before its consumers.
    (
        "bemtvi:prelude/geometry",
        include_str!("prelude/geometry.lua"),
    ),
    // The namespace / highlight / extmark surface (`btv.ns` / `btv.hl` / the extmark
    // decoration layer) and the two current-handle getters the option/variable
    // scopes read. Reads the mirror state / resolvers from state.lua above.
    ("bemtvi:prelude/api", include_str!("prelude/api.lua")),
    // Autocmds / augroups / user commands / ex-command drivers / vim.cmd.
    (
        "bemtvi:prelude/autocmd",
        include_str!("prelude/autocmd.lua"),
    ),
    ("bemtvi:prelude/keymap", include_str!("prelude/keymap.lua")),
    // btv.view: plugin-owned, dockable read-only content surfaces (the file-tree /
    // list widget). Loads after keymap (which seeds `btv.view.actions` + the `view`
    // bucket defaults) over the `btv.view._*` Rust bridges.
    ("bemtvi:prelude/view", include_str!("prelude/view.lua")),
    // The async btv.ui.* primitives (input / select / confirm return promises; float
    // is fire-and-forget). The deferral primitives btv.schedule / btv.timer live in
    // runtime.lua; this module is the UI surface only.
    ("bemtvi:prelude/ui", include_str!("prelude/ui.lua")),
    // btv.component / btv.view.component: the Vue-shaped component model (reactive state +
    // computed + pure render + lifecycle) with pluggable backends — the "view" backend
    // (focus-taking btv.view buffer) and the "float" backend (non-focus btv.ui.float). Loads
    // after view + ui so both surfaces it dispatches to exist; uses promise/async (above).
    (
        "bemtvi:prelude/component",
        include_str!("prelude/component.lua"),
    ),
    // btv.run / btv.run_stream / btv.await_each: promise-only process API (replaces the
    // callback-shaped btv.spawn). After promise.lua (builds on btv.promise/async).
    (
        "bemtvi:prelude/process",
        include_str!("prelude/process.lua"),
    ),
    // btv.fs: promise-always filesystem API over the btv._fs_* bridge. After
    // promise.lua (every op returns a promise).
    ("bemtvi:prelude/fs", include_str!("prelude/fs.lua")),
    // btv.git: promise-always git API (discover/head/show/diff_file/status) over the
    // btv._git_op bridge, plus the btv.git_local twin. After promise.lua (every op
    // returns a promise); modeled on fs.lua.
    ("bemtvi:prelude/git", include_str!("prelude/git.lua")),
    // btv.http: promise-always HTTP client (fetch-modeled) over the btv._http_fetch
    // bridge. After promise.lua (returns a promise) and stdlib.lua (uses btv.json for
    // JSON bodies / `res:json()`).
    ("bemtvi:prelude/http", include_str!("prelude/http.lua")),
    // btv.http.mount: the plugin HTTP *server* surface — the inbound twin of the fetch
    // client just above, which it extends the `btv.http` table with (so it must load
    // after it). Promise for the one-shot mount, handler for the request stream.
    (
        "bemtvi:prelude/httpmount",
        include_str!("prelude/httpmount.lua"),
    ),
    // The local-always seam: btv.run_local / btv.fs_local, the twins of btv.run / btv.fs that
    // always act on the client machine even in a daemon session (btv.http.fetch_local is the
    // HTTP twin, in http.lua above). After promise.lua (every op returns a promise); before
    // plugins.lua and any connector, which build on it. Backs the plugin manager + remote
    // connectors' client-side machinery.
    (
        "bemtvi:prelude/localseam",
        include_str!("prelude/localseam.lua"),
    ),
    // btv.hash: the hashing surface (one-shot string digests + the incremental
    // btv.hash.new) over the btv._hash / btv._hash_new bridges. After fs.lua, which
    // defines the sibling btv.hash.file (the streamed file digest, an fs op).
    ("bemtvi:prelude/hash", include_str!("prelude/hash.lua")),
    // btv.markdown: the CommonMark+GFM renderer surface (btv.markdown.render) over the
    // pure btv._markdown_render bridge. Self-contained — needs only the native bridge.
    (
        "bemtvi:prelude/markdown",
        include_str!("prelude/markdown.lua"),
    ),
    // btv.rst: the reStructuredText renderer surface (btv.rst.render) over the pure
    // btv._rst_render bridge — the format LSP has no `MarkupKind` for, so a server
    // sends it as `plaintext`. Self-contained, like its markdown sibling above.
    ("bemtvi:prelude/rst", include_str!("prelude/rst.lua")),
    // btv.test: the plugin test framework (describe/it/expect + an async-aware test
    // context). Inert until a spec registers tests and the `--test-plugin` runner
    // calls `btv.test._run()`; builds on btv.async/await/wait_for/on_next_tick (promise
    // + runtime, above) and the btv.buf/cursor/keymap reads (api/keymap, above).
    ("bemtvi:prelude/test", include_str!("prelude/test.lua")),
    // btv.picker: the fuzzy finder (sources + open) over the float-list widget.
    ("bemtvi:prelude/picker", include_str!("prelude/picker.lua")),
    // btv.complete: the native completion engine (Phase 4-A, buffer source).
    (
        "bemtvi:prelude/complete",
        include_str!("prelude/complete.lua"),
    ),
    // btv.cmdline_complete: command-line completion (the widget's fifth orchestration
    // — `<Tab>` command-name suggestions with a docs pane).
    (
        "bemtvi:prelude/cmdline_complete",
        include_str!("prelude/cmdline_complete.lua"),
    ),
    // btv.snippet: the native snippet engine (tabstop session + snippets source).
    (
        "bemtvi:prelude/snippet",
        include_str!("prelude/snippet.lua"),
    ),
    // btv.statusline: the declarative segment registry (lualine shape). Loads after
    // autocmd (it registers invalidation autocmds) and picker/complete.
    (
        "bemtvi:prelude/statusline",
        include_str!("prelude/statusline.lua"),
    ),
    // btv.decor: viewport-scoped decoration providers (the registry + off-tick
    // dispatch; needs btv.ns from api and btv.notify from runtime, both above).
    ("bemtvi:prelude/decor", include_str!("prelude/decor.lua")),
    // `btv.fold.*` — the customizable `'foldtext'` expression.
    ("bemtvi:prelude/fold", include_str!("prelude/fold.lua")),
    // `btv.filetype.*` — content-based detection.
    (
        "bemtvi:prelude/filetype",
        include_str!("prelude/filetype.lua"),
    ),
    // `btv.indent.*` — the `'indentexpr'` escape hatch.
    ("bemtvi:prelude/indent", include_str!("prelude/indent.lua")),
    // The file-explorer's visual layer (directory-row highlighting), authored as an
    // `btv.decor` provider — so it loads AFTER decor.lua, whose `btv.decor.provider`
    // it registers against.
    (
        "bemtvi:prelude/explorer",
        include_str!("prelude/explorer.lua"),
    ),
    (
        "bemtvi:prelude/diagnostic",
        include_str!("prelude/diagnostic.lua"),
    ),
    // btv.lsp.buf.hover / signature_help — the position-family verbs whose replies
    // render through the content float (over the guarded btv._lsp_buf bridge).
    ("bemtvi:prelude/lsp", include_str!("prelude/lsp.lua")),
    // vim.fn editor-query read builtins (line / col / expand / pos / …) that read
    // the state mirror; loads after the surfaces they build on.
    ("bemtvi:prelude/vimfn", include_str!("prelude/vimfn.lua")),
    // Loads last: the `btv.*` namespace's remaining surface (events, commands,
    // async). The variable/option/dispatch/keymap nouns are authored as `btv.*`
    // directly in the chunks above, each aliasing `vim.*` onto itself.
    ("bemtvi:prelude/btv", include_str!("prelude/btv.lua")),
    // btv.connect: the connect-provider registry + live `:connect` routing (§C of the
    // remote-connectors plan). Loads AFTER btv.lua (needs `btv.session.reconnect` /
    // `btv.command` / `btv.notify`) and after promise.lua (a resolver may be async). A
    // connector registers a scheme resolver here; `:connect` routes through the VM and
    // swaps the window via `btv.session.reconnect`, or falls back to the client's direct dial.
    (
        "bemtvi:prelude/connect",
        include_str!("prelude/connect.lua"),
    ),
    // btv.host: the app embedding this editor (`btv.host.name` / `send` / `forward`).
    // Loads after btv.lua (`btv.on` / `btv.off`) and utils.lua (`btv.utils.debounce`).
    ("bemtvi:prelude/host", include_str!("prelude/host.lua")),
    // The Helix selection-first keymap plugin (opt-in — `btv.helix.enable`). Loads
    // AFTER btv.lua / lsp.lua / picker.lua: it registers `helix`-bucket default maps
    // that defer to `btv.lsp.*` / `btv.picker.open` (resolved at call time) and drive
    // the native selection engine through the `btv._helix_action` seam. Inert until a
    // Helix mode is entered. See docs/plans/2026-07-21-helix-editing-model.md (Phase 5).
    ("bemtvi:prelude/helix", include_str!("prelude/helix.lua")),
    // The modeless key layout (opt-in — `'modeless'`, GUI and web only). Loads after
    // helix.lua for the same reasons: its `modeless`-layer default maps defer to
    // `btv.picker.open` / `btv.cmdline.open` / `btv.cmd` (resolved at call time) and
    // drive the core verbs through the `btv._modeless_action` seam. Inert until the
    // option is on. See docs/plans/2026-10-22-modeless-editing.md.
    (
        "bemtvi:prelude/modeless",
        include_str!("prelude/modeless.lua"),
    ),
    // The context menu (`btv.contextmenu`): the group registry, per-buffer group lists
    // and the `MenuPopup` handler that opens them, in every session. Loads after
    // modeless.lua: its default groups run the modeless verbs and read their key hints
    // (`btv.modeless.key_hint`), all resolved at click time like the `btv.lsp.*` /
    // `btv.picker.open` verbs. See docs/plans/2026-10-25-context-menu-groups.md.
    (
        "bemtvi:prelude/contextmenu",
        include_str!("prelude/contextmenu.lua"),
    ),
    // `:help` (`btv.help`): the tag index, the read-only help split, the tag stack and
    // the `help` picker source. Loads after btv.lua (`btv.command`), picker.lua
    // (`btv.picker.source`) and view.lua / api.lua (`btv.view`, extmarks, `btv.hl`).
    ("bemtvi:prelude/help", include_str!("prelude/help.lua")),
    // The package manager (`btv.plugins`) — declarative install + lazy/eager load
    // over `git` (`btv.run`) and `btv.fs`. Loads AFTER btv.lua: it builds on
    // `btv.command` / `btv.on` (defined there) plus btv.run / btv.fs / btv.promise /
    // btv.keymap / btv.notify (all above), and the `btv._add_rtp` Rust bridge.
    (
        "bemtvi:prelude/plugins",
        include_str!("prelude/plugins.lua"),
    ),
    // The package manager's UI (`btv.plugins.ui` / `:Plugins`) — the lazy-style
    // dashboard and the first-run welcome offer. Loads AFTER plugins.lua (it reads
    // the manager state and subscribes via `M.on_change`) and after component.lua /
    // view.lua / api.lua (btv.view.component / btv.hl), all above.
    (
        "bemtvi:prelude/plugins_ui",
        include_str!("prelude/plugins_ui.lua"),
    ),
    // The intro screen (`btv.intro`): the logo, name and first commands an editor
    // started with no file shows. `intro_logo.lua` is its pixel data (generated from
    // the icon by gen-icons.py); intro.lua builds on btv.on / btv.buf / btv.hl / btv.ui,
    // all above. Inert until the interactive binary arms it (`ServerInit.show_intro`).
    (
        "bemtvi:prelude/intro_logo",
        include_str!("prelude/intro_logo.lua"),
    ),
    ("bemtvi:prelude/intro", include_str!("prelude/intro.lua")),
    // Windows file associations (`btv.file_associations`, `:RegisterFileTypes`) and the
    // GUI's one-time offer to register. Loads after plugins.lua (the offer waits for the
    // plugin welcome, `btv.plugins._bootstrapping`) and view.lua / component.lua (its
    // float). Inert until the GUI's launch arms it (`ServerInit.offer_file_associations`).
    (
        "bemtvi:prelude/fileassoc",
        include_str!("prelude/fileassoc.lua"),
    ),
];

/// A generated stub declaring the two root globals bemtvi injects from **Rust**
/// (`install_vim` / `install_runtime_api`), so the Lua language server has a
/// definition site for them. Without it, `btv` still resolves (the prelude does
/// `btv = btv or {}`), but `vim` is only ever read via `local vim = vim` and never
/// assigned at global scope — so LuaLS reports `undefined global 'vim'` for every
/// `vim.*` alias. Declaring `vim` here gives the prelude's `vim.keymap`/`vim.g`/…
/// field writes a global to attach to (verified against lua-language-server 3.18).
const GLOBALS_STUB: &str = "\
-- Generated by `bemtvi --extract-lua-runtime` — DO NOT EDIT.
-- Declares the globals bemtvi injects from Rust so the Lua language server has a
-- definition site for them; the prelude modules alongside decorate these.
vim = vim or {}
btv = btv or {}
";

/// Write every embedded prelude Lua module to `dir` as a real file, so the Lua
/// language server can index bemtvi's `btv.*` / `vim.*` API from source (point its
/// `workspace.library` at `dir`). Each `bemtvi:prelude/<name>` chunk is written to
/// `<dir>/prelude/<name>.lua`, preserving the sub-path in the chunk name; a generated
/// `<dir>/bemtvi-globals.lua` ([`GLOBALS_STUB`]) declares the Rust-injected globals so
/// `vim.*` resolves too. `dir` (and any parent it names) is created if absent. Returns
/// the written file paths.
pub fn extract_prelude(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut written = Vec::with_capacity(PRELUDE_MODULES.len() + 1);
    for (name, src) in PRELUDE_MODULES {
        // Chunk names are `bemtvi:prelude/<name>`; drop the `bemtvi:` scheme prefix
        // and lay the rest out as directories under `dir` (so `prelude/` is a real
        // subdir), then add the `.lua` extension.
        let rel = name.strip_prefix("bemtvi:").unwrap_or(name);
        let path = dir.join(rel).with_extension("lua");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, src)?;
        written.push(path);
    }
    // The globals stub sits at the extraction root (create_dir_all above only made the
    // `prelude/` subdir; `dir` itself may still be missing if the tree was empty).
    std::fs::create_dir_all(dir)?;
    let stub = dir.join("bemtvi-globals.lua");
    std::fs::write(&stub, GLOBALS_STUB)?;
    written.push(stub);
    Ok(written)
}

/// One line of captured Lua message output plus whether it was emitted as an
/// *error* (`btv.err_write*`) — so the server paints it red rather than routing it
/// through the plain message path.
pub struct OutputLine {
    pub text: String,
    pub error: bool,
}

/// One `btv.ui.input` completion candidate resolved by a prompt source: `(label,
/// insert, doc, range)` where `range` is the optional `(start_char, len_char)`
/// adapter-specified replace span (DAP `CompletionItem.start`/`length`).
pub(crate) type PromptCompleteCands = Vec<(String, String, String, Option<(usize, usize)>)>;

/// Side effects produced by running Lua, drained by the server.
#[derive(Default)]
pub(crate) struct Shared {
    /// The **program-ordered** effect queue: ex-commands from `vim.cmd`, the
    /// `setqflist`/`setloclist` writes, and the named-list show/drop ops, in the
    /// order the chunk wrote them. They share one queue precisely because their
    /// relative order is meaningful — see [`Sequenced`].
    pub(crate) sequenced: Vec<Sequenced>,
    /// Text emitted via `print(...)` / `vim.api.nvim_echo(...)` / the error writers
    /// (`btv.err_write*`), each carrying whether it was an error so the server can
    /// route it through the red `echo_err` path.
    pub(crate) output: Vec<OutputLine>,
    /// Dock requests from `btv.dock.*`, applied to the core after the chunk.
    pub(crate) dock_ops: Vec<DockOp>,
    /// Layer crosses from `btv.open` / `btv.layer.*`, applied to the core after the
    /// chunk.
    pub(crate) layer_ops: Vec<LayerOp>,
    /// Client-directed session-swap requests from `btv.session.reconnect(spec)`. Unlike
    /// every other bucket (which mutates the editor), the server drains these into a
    /// `btv_session_reconnect` notification pushed OUT to the client (`fx.notify`), which
    /// owns the window + transport and performs the actual reload. The spec is carried
    /// verbatim as an `rmpv::Value` map (transport / config_source / keep_buffers) — the
    /// server and Lua stay agnostic to the transport semantics the client interprets. See
    /// docs/plans/2026-07-05-remote-connectors-and-system-plugins.md → §B.
    pub(crate) session_reconnects: Vec<rmpv::Value>,
    /// Fallback connect requests from `btv._connect_fallback(url)` (§C): a `:connect <url>`
    /// with no matching connect-provider. Like [`Self::session_reconnects`] these do not
    /// touch the editor — the server drains them into a `btv_connect_fallback` notification
    /// carrying the URL string, and the client performs its built-in direct dial (QUIC URI /
    /// ssh host). See docs/plans/2026-07-05-remote-connectors-and-system-plugins.md → §C.
    pub(crate) connect_fallbacks: Vec<rmpv::Value>,
    /// Directories a GUI's `:workspace [dir]` asked to swap onto, from
    /// `btv._gui_workspace(dir)`: like [`Self::connect_fallbacks`], drained into a
    /// `btv_workspace` notification for the client, which builds the session.
    pub(crate) workspaces: Vec<rmpv::Value>,
    /// Messages for the app embedding the editor, from `btv.host.send(name, payload)`:
    /// each `[name, payload]`. Like [`Self::connect_fallbacks`] they don't touch the
    /// editor — the server drains them into a `bemtvi_host` notification for the client,
    /// which hands them to its host.
    pub(crate) host_messages: Vec<rmpv::Value>,
    /// Answers to `btv_exec_lua` requests whose chunk returned a promise, queued by
    /// `btv._exec_answer` as each promise settles, for the server to send as the RPC
    /// replies it held back.
    pub(crate) exec_answers: Vec<ExecAnswer>,
    /// `btv.view` content / mount / lifecycle requests, applied to the core after the
    /// chunk.
    pub(crate) view_ops: Vec<ViewOp>,
    /// `btv.panel` open / close requests, applied to the core after the chunk.
    pub(crate) panel_ops: Vec<PanelOp>,
    /// Terminal-open requests from `btv.terminal.open`, applied to the core
    /// (`Editor::open_terminal`) after the chunk.
    pub(crate) terminal_ops: Vec<TerminalOpenReq>,
    /// Server-start requests from `btv.lsp.start` (driven by `btv.lsp.enable`),
    /// drained by the server into its `LspManager` after the chunk.
    pub(crate) lsp_ops: Vec<LspOp>,
    /// Async-runtime requests from `btv.schedule` / `btv.timer` (`vim.schedule` /
    /// `vim.defer_fn`) / async `vim.system` (`btv.run`), drained by the server into
    /// its scheduled-work queue and event-loop actor after the chunk.
    pub(crate) loop_ops: Vec<LoopOp>,
    /// Buffer-local option writes (`vim.bo`), drained by the server into the live
    /// editor after the chunk. (Buffer text/lifecycle mutation is not part of the API.)
    pub(crate) buf_ops: Vec<BufOp>,
    /// Extmark mutations from `nvim_buf_set_extmark` / `_del_extmark` /
    /// `_clear_namespace`, drained by the server into the target buffer's
    /// [`ExtmarkStore`](bemtvi_core::ExtmarkStore) after the chunk.
    pub(crate) extmark_ops: Vec<ExtmarkOp>,
    /// Window mutations from the `vim.api.nvim_win_*` / `nvim_open_win` /
    /// `nvim_set_current_win` API, drained by the server into the live editor
    /// after the chunk (Phase 5).
    pub(crate) window_ops: Vec<WindowOp>,
    /// Tab-page mutations from `vim.api.nvim_set_current_tabpage`, drained by the
    /// server into the live editor after the chunk (Phase 3). Reads resolve from
    /// the `btv._tabs` mirror, so only the switch needs an op.
    pub(crate) tab_ops: Vec<TabOp>,
    /// Global-option writes from `vim.o` for a wired search option, drained by
    /// the server into the editor's global options after the chunk.
    pub(crate) global_ops: Vec<GlobalOptionOp>,
    /// Per-workspace option overrides from `btv.wso`, drained by the server into the
    /// editor's workspace overlay after the chunk (`Some` = set, `None` = clear).
    pub(crate) workspace_option_ops: Vec<WorkspaceOptionOp>,
    /// Treesitter bridge requests from `vim.treesitter.start` / `stop`, drained
    /// by the server into the editor's per-buffer treesitter override.
    pub(crate) ts_ops: Vec<TsOp>,
    /// A pending `btv.picker.scorer(src | nil)` — the picker re-ranker's sandbox
    /// source, drained by the server into the editor. Two levels of option: the
    /// outer says a change was *requested*, the inner carries `nil` for "clear".
    /// A single slot, not a queue: last write in a chunk wins, as for any setter.
    pub(crate) picker_scorer: Option<Option<String>>,
    /// A pending `btv.decor.expr(src | nil)` — the frame-time paint block's
    /// sandbox source. Same two-level shape as [`Shared::picker_scorer`].
    pub(crate) decor_expr: Option<Option<String>>,
    /// A pending `btv.complete.scorer(src | nil)` — the completion re-ranker's
    /// sandbox source. Same two-level shape as [`Shared::picker_scorer`].
    pub(crate) complete_scorer: Option<Option<String>>,
    /// A pending `btv.qf.text(src | nil)` — the quickfix render expression's
    /// sandbox source. Same two-level shape as [`Shared::picker_scorer`].
    pub(crate) qf_text: Option<Option<String>>,
    /// A pending `btv.qf.parse(src | nil)` — the quickfix line parser's sandbox
    /// source. Same two-level shape as [`Shared::picker_scorer`].
    pub(crate) qf_parse: Option<Option<String>>,
    /// A pending `btv.fold.text(src | nil)` — the `'foldtext'` sandbox source.
    /// Same two-level shape as [`Shared::picker_scorer`].
    pub(crate) fold_text: Option<Option<String>>,
    /// A pending `btv.filetype.detect(src | nil)` — the content sniffer.
    pub(crate) filetype_detect: Option<Option<String>>,
    /// A pending `btv.indent.expr(src | nil)` — the `'indentexpr'`.
    pub(crate) indent_expr: Option<Option<String>>,
    /// Register writes from `vim.fn.setreg`, drained by the server into the
    /// editor's register file after the chunk. Reads resolve from the
    /// `btv._registers` mirror, so only the write needs an op.
    pub(crate) reg_ops: Vec<RegisterSetOp>,
    /// `btv.clipboard.read` / `write` ops, drained by the server against the clipboard
    /// provider (natively) or the page (in the browser), each settling a callback.
    pub(crate) clipboard_ops: Vec<ClipboardOp>,
    /// User tree-sitter text-object bindings from `btv.textobject.map`, drained by the
    /// server into the editor's text-object registry (`Some` = bind, `None` = unbind).
    pub(crate) textobject_ops: Vec<TextObjectOp>,
    /// Clipboard seeds from `btv.test.clipboard.seed` (plugin-test seam), drained by
    /// the server into the editor's clipboard provider — `(text, linewise)`.
    pub(crate) clipboard_seeds: Vec<(String, bool)>,
    /// `vim.ui.input` prompt requests, drained by the server into the editor's
    /// command line (`Editor::open_prompt`) after the chunk (Phase 8).
    pub(crate) ui_inputs: Vec<UiInputReq>,
    /// Candidate lists resolved by an `btv.ui.input{ complete = fn }` prompt source,
    /// drained by the server into the prompt wildmenu
    /// (`Editor::open_prompt_complete_menu`). Each candidate is `(label, insert, doc,
    /// range)`, where `range` is the adapter-specified replace span `(start_char,
    /// len_char)` (the DAP `CompletionItem.start`/`length`, 0-based char offset + char
    /// count) or `None`. The source may resolve a promise first, so an entry can land a
    /// tick after the request was stamped.
    pub(crate) prompt_complete_results: Vec<PromptCompleteCands>,
    /// `btv.ui.select` requests, drained by the server into the editor's floating
    /// selectable-list widget (`Editor::open_menu`) after the chunk.
    pub(crate) ui_selects: Vec<UiSelectReq>,
    /// `btv.complete.choice` requests, drained by the server into the non-grabbing
    /// cursor choice popup (`Editor::open_choice_menu`) after the chunk.
    pub(crate) choice_menus: Vec<ChoiceMenuReq>,
    /// `btv.ui.float` requests, drained by the server into the editor's list-less
    /// content float (`Editor::open_content_float`) after the chunk.
    pub(crate) ui_floats: Vec<UiFloatReq>,
    /// `btv.picker.open` requests, drained by the server into the editor's fuzzy
    /// finder (`Editor::open_picker`) after the chunk.
    pub(crate) picker_opens: Vec<PickerOpenReq>,
    /// `btv.picker.resume()` request: reopen the last resumable picker from its frozen
    /// snapshot (`Editor::restore_picker_snapshot`). A bare flag — at most one resume
    /// per chunk — drained by the server after re-arming `btv._picker` Lua-side.
    pub(crate) picker_resume: bool,
    /// `btv.complete.setup{}` configurations, drained by the server into
    /// `Editor::configure_complete` (the native completion engine, Phase 4-A).
    pub(crate) complete_setups: Vec<CompleteSetupReq>,
    /// `btv.cmdline_complete.setup{}` configurations (the command-line completion
    /// engine — the float-list widget's fifth orchestration). Each carries the
    /// `docs` flag; the server drains it into `Editor::configure_cmdline_complete`.
    /// Empty until a config arrives, so command-line completion is off by default.
    pub(crate) cmdline_complete_setups: Vec<bool>,
    /// Pending `btv._cmdline_set_arg(path)` requests — the file picker confirm pasting
    /// the chosen path into the still-open command line's argument token. The server
    /// drains each into `Editor::cmdline_replace_arg`.
    pub(crate) cmdline_set_args: Vec<String>,
    /// Pending `btv.complete.trigger()` requests (a manual completion open). Each is
    /// payload-free; the server runs `Editor::complete_manual_trigger` once if any
    /// arrived since the last drain.
    pub(crate) complete_triggers: Vec<()>,
    /// Pending `btv.complete.accept{ behavior = … }` requests: each is the behavior
    /// string (`"insert"` / `"replace"`, or `""` to use the configured default). The
    /// server accepts the highlighted row under that behavior — the remappable
    /// alternate to the default confirm key.
    pub(crate) complete_accepts: Vec<String>,
    /// Streamed **async** completion candidates (`btv.complete` source `push`),
    /// drained by the server (generation-gated) into `Editor::menu_push` to append
    /// to the open completion popup. Empty for a buffer-only config. Phase 4-B.
    pub(crate) complete_pushes: Vec<CompletePush>,
    /// Generations whose async completion sources have *all* finished streaming
    /// (`done()` reduced to zero pending sources, Lua-side), drained by the server
    /// into `Editor::complete_finish` so a prefix that matched nothing closes the
    /// confirmed-empty popup. Phase 4-B.
    pub(crate) complete_finishes: Vec<u64>,
    /// Resolved lazy docs for a plugin completion row (`btv._complete_resolve_done`):
    /// `(resolve id, doc text)`. The server issued `btv._complete_resolve(id)` for the
    /// selected row; the source's `resolve` callback responded, and this carries the
    /// docs back to the server's resolve cache for the sidebar. Phase 4-E.
    pub(crate) complete_resolve_dones: Vec<(u64, String)>,
    /// `btv.statusline.setup{}` segment layouts, drained by the server into its
    /// active `SegmentLayout` (which takes precedence over `'statusline'`).
    pub(crate) statusline_setups: Vec<StatuslineSetupReq>,
    /// Published custom-segment cells (`btv._statusline_publish`), drained by the
    /// server into its per-`(win, name)` statusline-segment cell cache.
    pub(crate) statusline_publishes: Vec<StatuslinePublishReq>,
    /// Custom-segment names marked dirty by `btv.statusline.invalidate(name)` (and
    /// the autocmd callbacks a declared `events` list installs). The server folds
    /// these into its pending-re-render set and re-renders them — per window, with
    /// a fresh window mirror — after the current input settles (`run_pending`), so
    /// a segment invalidated from an autocmd that fired with a stale mirror still
    /// renders against the post-transition window/focus state.
    pub(crate) statusline_invalidates: Vec<String>,
    /// `btv.snippet.setup{}` jump-key configurations, drained by the server into
    /// `Editor::set_snippet_keys`.
    pub(crate) snippet_setups: Vec<SnippetSetupReq>,
    /// `btv.snippet.add(ft, …)` registrations, drained by the server into its
    /// per-filetype snippet store for the `snippets` completion source.
    pub(crate) snippet_adds: Vec<SnippetAddReq>,
    /// `btv.snippet.expand(body)` requests — a snippet body to expand at the cursor,
    /// drained by the server which parses and expands it via `Editor::expand_snippet`.
    pub(crate) snippet_expands: Vec<String>,
    /// Streamed picker candidates (`btv.picker` source `push`), drained by the
    /// server (generation-gated) into `Editor::menu_push` after the chunk / a
    /// streaming `on_stdout`.
    pub(crate) picker_pushes: Vec<PickerPush>,
    /// Generations whose source run has completed (`done()`), drained by the server
    /// into `Editor::menu_finish` so a query that matched nothing clears the now
    /// stale results (one that matched swaps them via `picker_pushes` instead).
    pub(crate) picker_finishes: Vec<u64>,
    /// Named picker actions a `picker`-bucket keymap fired (`btv._picker_action`),
    /// drained by the server into `Editor::apply_picker_action` — the rebindable
    /// picker keys (next / prev / confirm / cancel / preview scroll / query edit).
    pub(crate) picker_actions: Vec<String>,
    /// Named `select` actions a `select`-bucket keymap fired (`btv._select_action`),
    /// drained by the server into `Editor::apply_select_action` — the rebindable
    /// `btv.ui.select` keys (next / prev / first / last / confirm / cancel).
    pub(crate) select_actions: Vec<String>,
    /// Named `view` actions a view buffer-local keymap fired (`btv._view_action`),
    /// drained by the server into `Editor::apply_view_action` — the `btv.view`
    /// activation key (`confirm`).
    pub(crate) view_actions: Vec<String>,
    /// Named `qf` actions a `FileType qf` buffer-local keymap fired
    /// (`btv._qf_action`), drained by the server into `Editor::apply_qf_action` — the
    /// quickfix / loclist activation key (`jump`).
    pub(crate) qf_actions: Vec<String>,
    /// Named `cmdline` actions a `cmdline`-bucket (`'c'`) keymap fired
    /// (`btv._cmdline_action`), drained by the server into `Editor::apply_cmdline_action`
    /// — the rebindable command-line keys (cancel / submit / backspace / delete /
    /// cursor motion / history / `<C-r>` register arm).
    pub(crate) cmdline_actions: Vec<String>,
    /// Named Helix actions a `helix`-bucket (`'h'`) keymap fired (`btv._helix_action`),
    /// drained by the server into `Editor::apply_helix_action` — the named-verb seam
    /// the Helix-keymap plugin binds (goto/space menus, insert entry, the selection
    /// verbs). Each carries the optional count the map passed (usually `None`, so the
    /// verb reads the digits typed before it).
    pub(crate) helix_actions: Vec<(String, Option<usize>)>,
    /// Named modeless verbs a key fired (`btv._modeless_action`), drained by the
    /// server into `Editor::apply_modeless_action`.
    pub(crate) modeless_actions: Vec<String>,
    /// Command lines to open from Lua (`btv._cmdline_open`): `(kind, text)`, drained
    /// by the server into `Editor::open_cmdline`.
    pub(crate) cmdline_opens: Vec<(String, String)>,
    /// Marks a `btv.decor` provider published for a window's viewport
    /// (`btv._decor_publish`), drained by the server (generation-gated) into the
    /// provider's namespace in the extmark layer. Empty for a no-provider config.
    /// Phase 3 of `btv.decor`.
    pub(crate) decor_publishes: Vec<DecorPublish>,
    /// Re-dispatch requests a plugin raised through `btv.decor.invalidate`
    /// (`btv._decor_invalidate`) — "the data I draw from changed, wake my provider"
    /// — drained by the server onto `Editor::invalidate_decor`. Scoped to a window,
    /// a buffer, or unscoped; see [`DecorInvalidate`].
    pub(crate) decor_invalidations: Vec<DecorInvalidate>,
    /// Whether any `btv.decor` provider has been registered (`btv._decor_register`).
    /// The gate the server checks before dispatching a viewport-change signal: while
    /// no provider is set it skips the whole off-tick decor path (never slices the
    /// visible lines, never re-enters Lua). Phase 2 of `btv.decor`.
    pub(crate) decor_active: bool,
    /// Whether the workspace session should CAPTURE the window/tab layout into the
    /// (namespaced) shada. Default `false`; a workspace plugin flips it on via
    /// `btv.shada.save_layout(true)` once it knows this is the right namespace. The
    /// server reads it at flush ([`LuaRuntime::session_save_layout`]). How sizes are
    /// stored (proportional vs absolute) is the native `'relativesplits'` /
    /// `'relativedocks'` options, read straight off the editor at capture — not
    /// mirrored here, so layout sizing isn't coupled to this plugin opt-in.
    pub(crate) session_save_layout: bool,
    /// The shada namespace this launch is scoped to (the `--shada-namespace` value, or a
    /// `--workspace`-derived token), surfaced read-only to Lua via `btv.shada.namespace()`.
    /// Seeded by the server from [`ServerInit`](bemtvi_server) before any config runs — a
    /// *daemon* session derives it from the daemon's cwd, which the binary can't know up
    /// front, so this is a runtime value, not an env var. `None` = the global store.
    pub(crate) shada_namespace: Option<String>,
    /// The absolute workspace root for a `--workspace` launch (the daemon's directory for a
    /// remote session), surfaced via `btv.workspace.dir()` / `btv.workspace.active()`. `None`
    /// outside a workspace launch. Seeded alongside [`shada_namespace`](Self::shada_namespace).
    pub(crate) workspace_dir: Option<String>,
    /// The id of the app embedding this editor (`btv.host.name()`), or `None` when nothing
    /// does. Seeded by the server from `ServerInit` before any config runs.
    pub(crate) host: Option<String>,
    /// Every spelling of every command the editor refuses (`btv.command_disabled`).
    /// Seeded by the server before any config runs; fixed for the session.
    pub(crate) disabled_commands: std::collections::HashSet<String>,
    /// Whether user commands may only come from the config and the plugins loaded at
    /// startup (`btv._user_commands_startup_only`). Seeded before any config runs.
    pub(crate) startup_user_commands_only: bool,
    /// The file the editor is locked to (`ServerInit::single_file`), as it was given, or
    /// `None`: `btv._locked_file()`. Seeded before any config runs.
    pub(crate) locked_file: Option<String>,
    /// Per-plugin isolated shada data: `namespace -> (key -> value)`, where each
    /// value is the plugin's serialized blob (JSON, from `btv.shada.plugin`). The
    /// live home of an opted-in plugin's cross-session store: the `btv._shada_plugin_*`
    /// bridges read/write it, the server seeds it at shada load
    /// ([`LuaRuntime::plugin_shada_seed`]) and harvests it at flush
    /// ([`LuaRuntime::plugin_shada_export`]). A `BTreeMap` so `:keys` and the
    /// exported order are deterministic. Empty for a config with no opted-in plugin.
    pub(crate) plugin_shada:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    /// Whether any `btv.on_key_pending` listener has been registered
    /// (`btv._key_pending_register`). The gate the server checks before computing /
    /// pushing the pending-key signal: while no listener is set it never walks the
    /// trie for continuations or re-enters Lua, so a no-which-key config pays nothing
    /// per keystroke.
    pub(crate) key_pending_active: bool,
    /// `vim.fn.confirm` button-dialog requests, drained by the server into the
    /// editor's command line (`Editor::open_confirm`) after the chunk.
    pub(crate) confirms: Vec<ConfirmReq>,
    /// `nvim_feedkeys` typeahead requests, drained by the server into its feed
    /// buffer and processed (through the mapping engine, or straight to the
    /// editor) after the chunk / off-tick settle.
    pub(crate) feedkeys: Vec<FeedKeysOp>,
    /// Whether the `btv.test` framework has been installed (plugin-test mode). The
    /// `btv._test_*` primitives the framework drives refuse to queue anything until
    /// it is: they are the user's pointer and the user's idle pause, and a
    /// capability that is only *documented* as test-only is not gated at all. Set by
    /// [`LuaRuntime::install_test_api`], which the server calls when the
    /// `--test-plugin` runner enables test mode.
    pub(crate) test_api_installed: bool,
    /// Mouse gestures queued by the `btv.test` harness (`t:mouse`), replayed by the
    /// server at the same seam a client's `btv_input_mouse` lands on.
    pub(crate) test_mouse: Vec<MouseOp>,
    /// Idle-flush requests from the `btv.test` harness (`t:idle`), replayed by the
    /// server at the seam the client's `timeoutlen` timer lands on.
    pub(crate) test_idle: usize,
    /// Whether the harness asked to forget the last scroll gesture (`t:scroll`'s
    /// per-input reset). The mirrored gesture is sticky — it rides one frame only,
    /// and the settle after an input would otherwise wipe it before a spec looks.
    pub(crate) test_scroll_clear: bool,
}

impl Shared {
    /// Reset every server-drained effect queue to empty, throwing the queued
    /// effects away unapplied — the `<expr>` sandbox's backstop. The server calls
    /// this (via [`LuaRuntime::discard_all_effects`]) after running an `<expr>`
    /// mapping RHS: only the keys the RHS *returned* may reach the editor, so
    /// anything it queued anyway is dropped here before the next drain would
    /// apply it.
    ///
    /// Exhaustive destructuring, deliberately no `..`: adding a field to
    /// [`Shared`] fails to compile here until it is classified — a drained
    /// effect queue joins the cleared bindings, anything else joins the ignored
    /// (`: _`) list below with a reason. That is what keeps this discard from
    /// silently drifting out of sync with the `take_*` drains (it once covered 7
    /// of them while `apply_lua_effects` drained 50-odd, leaking the rest
    /// through the textlock).
    pub(crate) fn discard_effects(&mut self) {
        let Shared {
            sequenced,
            output,
            dock_ops,
            layer_ops,
            session_reconnects,
            connect_fallbacks,
            workspaces,
            host_messages,
            exec_answers,
            view_ops,
            panel_ops,
            terminal_ops,
            lsp_ops,
            buf_ops,
            extmark_ops,
            window_ops,
            tab_ops,
            global_ops,
            workspace_option_ops,
            ts_ops,
            picker_scorer,
            complete_scorer,
            qf_text,
            qf_parse,
            decor_expr,
            fold_text,
            filetype_detect,
            indent_expr,
            reg_ops,
            clipboard_ops,
            textobject_ops,
            clipboard_seeds,
            ui_inputs,
            prompt_complete_results,
            ui_selects,
            choice_menus,
            test_mouse,
            test_idle,
            test_scroll_clear,
            ui_floats,
            picker_opens,
            picker_resume,
            complete_setups,
            cmdline_complete_setups,
            cmdline_set_args,
            complete_triggers,
            complete_accepts,
            complete_pushes,
            complete_finishes,
            complete_resolve_dones,
            statusline_setups,
            statusline_publishes,
            statusline_invalidates,
            snippet_setups,
            snippet_adds,
            snippet_expands,
            picker_pushes,
            picker_finishes,
            picker_actions,
            select_actions,
            view_actions,
            qf_actions,
            cmdline_actions,
            helix_actions,
            modeless_actions,
            cmdline_opens,
            decor_publishes,
            decor_invalidations,
            confirms,
            feedkeys,
            // `btv.schedule` / `btv.timer` / `btv.run` requests survive the discard:
            // deferring work to after the lock lifts is vim.schedule's documented
            // job in a textlocked context, so an `<expr>` RHS may legitimately
            // queue here — the deferred callback runs outside the sandbox and its
            // own effects apply normally.
            loop_ops: _,
            // Persistent state, not per-drain effect queues:
            decor_active: _,
            session_save_layout: _,
            shada_namespace: _,
            workspace_dir: _,
            host: _,
            disabled_commands: _,
            startup_user_commands_only: _,
            locked_file: _,
            plugin_shada: _,
            key_pending_active: _,
            test_api_installed: _,
        } = self;
        *sequenced = Default::default();
        *output = Default::default();
        *dock_ops = Default::default();
        *layer_ops = Default::default();
        *session_reconnects = Default::default();
        *connect_fallbacks = Default::default();
        *workspaces = Default::default();
        *host_messages = Default::default();
        *exec_answers = Default::default();
        *view_ops = Default::default();
        *panel_ops = Default::default();
        *terminal_ops = Default::default();
        *lsp_ops = Default::default();
        *buf_ops = Default::default();
        *extmark_ops = Default::default();
        *window_ops = Default::default();
        *tab_ops = Default::default();
        *global_ops = Default::default();
        *workspace_option_ops = Default::default();
        *ts_ops = Default::default();
        *picker_scorer = Default::default();
        *complete_scorer = Default::default();
        *qf_text = Default::default();
        *qf_parse = Default::default();
        *decor_expr = Default::default();
        *fold_text = Default::default();
        *filetype_detect = Default::default();
        *indent_expr = Default::default();
        *reg_ops = Default::default();
        *clipboard_ops = Default::default();
        *textobject_ops = Default::default();
        *clipboard_seeds = Default::default();
        *ui_inputs = Default::default();
        *prompt_complete_results = Default::default();
        *ui_selects = Default::default();
        *test_mouse = Default::default();
        *test_idle = Default::default();
        *test_scroll_clear = Default::default();
        *choice_menus = Default::default();
        *ui_floats = Default::default();
        *picker_opens = Default::default();
        *picker_resume = false;
        *complete_setups = Default::default();
        *cmdline_complete_setups = Default::default();
        *cmdline_set_args = Default::default();
        *complete_triggers = Default::default();
        *complete_accepts = Default::default();
        *complete_pushes = Default::default();
        *complete_finishes = Default::default();
        *complete_resolve_dones = Default::default();
        *statusline_setups = Default::default();
        *statusline_publishes = Default::default();
        *statusline_invalidates = Default::default();
        *snippet_setups = Default::default();
        *snippet_adds = Default::default();
        *snippet_expands = Default::default();
        *picker_pushes = Default::default();
        *picker_finishes = Default::default();
        *picker_actions = Default::default();
        *select_actions = Default::default();
        *view_actions = Default::default();
        *qf_actions = Default::default();
        *cmdline_actions = Default::default();
        *helix_actions = Default::default();
        *modeless_actions = Default::default();
        *cmdline_opens = Default::default();
        *decor_publishes = Default::default();
        *decor_invalidations = Default::default();
        *confirms = Default::default();
        *feedkeys = Default::default();
    }
}

/// Marshal a settled [`FsValue`] (the success payload of an off-tick `btv.fs` op)
/// into the Lua value the promise resolves with. The per-op shape that used to live
/// in the inline `btv._fs_*` bridges now lives here, run once on the result whether it
/// came from the native actor or the wasm daemon leg. `Bytes` (raw `btv.fs.read`) and
/// `Text` (decoded `read_text` / `realpath`) both become a Lua string; `Dir` becomes
/// the `{ { name=, type= }, … }` list a single `scandir` round-trip produced.
fn fs_value_to_lua(lua: &Lua, value: FsValue) -> mlua::Result<mlua::Value> {
    Ok(match value {
        FsValue::Nil => mlua::Value::Nil,
        FsValue::Bool(b) => mlua::Value::Boolean(b),
        FsValue::Bytes(b) => mlua::Value::String(lua.create_string(b)?),
        FsValue::Text(t) => mlua::Value::String(lua.create_string(t)?),
        FsValue::Stat(st) => mlua::Value::Table(fs_stat_table(lua, &st)?),
        FsValue::Dir(entries) => {
            let list = lua.create_table()?;
            for e in entries {
                let t = lua.create_table()?;
                t.set("name", e.name)?;
                t.set("type", e.kind.as_str())?;
                list.push(t)?;
            }
            mlua::Value::Table(list)
        }
    })
}

/// Marshal a settled [`GitValue`] (the success payload of an off-tick `btv.git` op)
/// into the Lua value the promise resolves with. One place, so a native-actor result
/// and a daemon-leg result reach Lua identically. `show`'s bytes stay a raw Lua
/// byte-string; the structured verbs become `{ … }` tables shaped like the docs.
fn git_value_to_lua(lua: &Lua, value: GitValue) -> mlua::Result<mlua::Value> {
    Ok(match value {
        GitValue::Nil => mlua::Value::Nil,
        GitValue::Cloned(dir) => mlua::Value::String(lua.create_string(dir)?),
        GitValue::Pull { updated, sha } => {
            let t = lua.create_table()?;
            t.set("updated", updated)?;
            t.set("sha", sha)?;
            mlua::Value::Table(t)
        }
        GitValue::Bytes(b) => mlua::Value::String(lua.create_string(b)?),
        GitValue::Discover {
            root,
            git_dir,
            prefix,
        } => {
            let t = lua.create_table()?;
            t.set("root", root)?;
            t.set("git_dir", git_dir)?;
            t.set("prefix", prefix)?;
            mlua::Value::Table(t)
        }
        GitValue::Head {
            branch,
            detached,
            sha,
        } => {
            let t = lua.create_table()?;
            // `branch` is nil on a detached HEAD (we simply omit the key, so Lua reads
            // `head.branch == nil` the neovim way).
            if let Some(b) = branch {
                t.set("branch", b)?;
            }
            t.set("detached", detached)?;
            t.set("sha", sha)?;
            mlua::Value::Table(t)
        }
        GitValue::Diff {
            added,
            changed,
            removed,
            hunks,
            ignored,
            untracked,
            notice,
            binary,
        } => {
            let t = lua.create_table()?;
            t.set("ignored", ignored)?;
            t.set("untracked", untracked)?;
            t.set("binary", binary)?;
            if let Some(n) = notice {
                t.set("notice", n)?;
            }
            t.set("added", added)?;
            t.set("changed", changed)?;
            t.set("removed", removed)?;
            let list = lua.create_table()?;
            for h in hunks {
                let ht = lua.create_table()?;
                ht.set("old_start", h.old_start)?;
                ht.set("old_count", h.old_count)?;
                ht.set("new_start", h.new_start)?;
                ht.set("new_count", h.new_count)?;
                list.push(ht)?;
            }
            t.set("hunks", list)?;
            mlua::Value::Table(t)
        }
        GitValue::Status {
            dirty,
            entries,
            notice,
        } => {
            let t = lua.create_table()?;
            t.set("dirty", dirty)?;
            if let Some(n) = notice {
                t.set("notice", n)?;
            }
            let list = lua.create_table()?;
            for e in entries {
                let et = lua.create_table()?;
                et.set("path", e.path)?;
                et.set("index", e.index)?;
                et.set("worktree", e.worktree)?;
                et.set("orig_path", e.orig_path)?;
                if let Some(m) = e.mtime {
                    et.set("mtime", m)?;
                }
                if let Some(k) = e.kind {
                    et.set("type", k)?;
                }
                list.push(et)?;
            }
            t.set("entries", list)?;
            mlua::Value::Table(t)
        }
        GitValue::Blame {
            text,
            entries,
            commits,
        } => {
            let t = lua.create_table()?;
            t.set("text", lua.create_string(text)?)?;
            let list = lua.create_table()?;
            for e in entries {
                let et = lua.create_table()?;
                et.set("start", e.start)?;
                et.set("count", e.count)?;
                et.set("orig_start", e.orig_start)?;
                et.set("sha", e.sha)?;
                et.set("file", e.file)?;
                if let Some(p) = e.previous_file {
                    et.set("previous_file", p)?;
                }
                list.push(et)?;
            }
            t.set("entries", list)?;
            // Keyed by sha: a run looks its commit up as `commits[entry.sha]`.
            let by_sha = lua.create_table()?;
            for c in commits {
                let sha = c.sha.clone();
                by_sha.set(sha, git_commit_to_lua(lua, c)?)?;
            }
            t.set("commits", by_sha)?;
            mlua::Value::Table(t)
        }
        GitValue::Commit(c) => mlua::Value::Table(git_commit_to_lua(lua, c)?),
    })
}

/// A [`GitCommitInfo`](crate::ops::GitCommitInfo) as the `{ sha, parents, author, email,
/// time, summary, message }` table `btv.git.commit` and blame's `commits` hold.
fn git_commit_to_lua(lua: &Lua, c: crate::ops::GitCommitInfo) -> mlua::Result<mlua::Table> {
    let t = lua.create_table()?;
    t.set("sha", c.sha)?;
    t.set("parents", lua.create_sequence_from(c.parents)?)?;
    t.set("author", c.author)?;
    t.set("email", c.email)?;
    t.set("time", c.time)?;
    t.set("summary", c.summary)?;
    t.set("message", c.message)?;
    Ok(t)
}

/// One option's documented metadata, as plain strings for
/// [`LuaRuntime::set_options_catalog`]. The server builds these from core's
/// `bemtvi_core::options::options_catalog()` (the single source of truth) and hands
/// them in, keeping bemtvi-lua decoupled from the editor-core types.
#[derive(Clone, Debug)]
pub struct OptionCatalogRow {
    /// Canonical spelling, e.g. `"number"`.
    pub name: String,
    /// Standard abbreviation, e.g. `Some("nu")`, or `None`.
    pub abbrev: Option<String>,
    /// bemtvi's own clearer spelling, e.g. `Some("showwhitespace")` for `list`.
    pub alias: Option<String>,
    /// `"bool"` / `"number"` / `"string"`.
    pub kind: String,
    /// `"global"` / `"window"` / `"buffer"`.
    pub scope: String,
    /// Whether the option has a **global value** — vim's `:setglobal` tier. Core's
    /// `bemtvi_core::options::has_global_tier` is the single source of truth; the prelude
    /// routes `vim.go` / `vim.opt_global` by this rather than by a name list of its own.
    pub global_tier: bool,
    /// One-line help shown in the `:set` completion docs pane.
    pub doc: String,
}

/// An embedded Lua VM with bemtvi's `vim` global installed.
///
/// `!Send` (Lua state is thread-local); it lives on the server's single thread.
pub struct LuaRuntime {
    lua: Lua,
    shared: Rc<RefCell<Shared>>,
    /// The directories Lua searches: their `lua/` feeds `package.path` (so
    /// `require` resolves plugin modules), and their roots hold `colors/`,
    /// `after/`, … for later phases. bemtvi's analogue of neovim's runtimepath.
    ///
    /// Shared + mutable (`Rc<RefCell<…>>`) because the package manager
    /// (`btv.plugins`) adds a freshly-installed plugin's directory to it *at
    /// runtime* (`btv._add_rtp`), and the `nvim_get_runtime_file` closure reads the
    /// live list so the new plugin's `colors/` / `queries/` / `lsp/` resolve
    /// without a restart. The Rc is cloned into those FFI closures in
    /// [`install_runtime_api`].
    runtimepath: Rc<RefCell<Vec<PathBuf>>>,
}

/// Generate a `take_*` accessor that drains one [`Shared`] queue with
/// `mem::take`. Every queue is filled by the Lua FFI closures and emptied once
/// per turn by the server's effect drain; all seventeen have the identical body, so
/// it lives here once rather than being hand-copied (where it is easy to drain the
/// wrong field). Each invocation still carries its own doc comment.
/// A `btv_exec_lua` request's answer, once the promise its chunk returned settled.
#[derive(Debug, Clone, PartialEq)]
pub struct ExecAnswer {
    /// The token [`LuaRuntime::eval_settling`] was given for the request.
    pub token: u64,
    /// `Ok` with the promise's value, `Err` with its rejection, as text.
    pub result: Result<rmpv::Value, String>,
}

/// What a `btv_exec_lua` chunk gave: its value now, or a promise whose answer comes
/// as an [`ExecAnswer`] once it settles.
#[derive(Debug, Clone, PartialEq)]
pub enum Settling {
    Now(rmpv::Value),
    Later,
}

macro_rules! take_queue {
    ($(#[$doc:meta])* $method:ident -> $ty:ty = $field:ident) => {
        $(#[$doc])*
        pub fn $method(&self) -> $ty {
            std::mem::take(&mut self.shared.borrow_mut().$field)
        }
    };
}

/// One frame's worth of UI, mirrored into `btv._ui` for the plugin test framework.
///
/// A struct rather than eight parameters: every field is a different projection of
/// the same frame, and the test framework's accessors map onto them one for one.
pub struct UiMirror<'a> {
    /// The projected content float (`rmpv` map, `Nil` when none is open).
    pub float: &'a rmpv::Value,
    /// The message line.
    pub message: &'a str,
    /// The command line's text.
    pub cmdline: &'a str,
    /// The `:` / `/` prefix character, and the prompt LABEL an `btv.ui.input` /
    /// `btv.ui.confirm` draws ahead of the editable line (`t:cmdline()`).
    pub cmdline_prefix: &'a str,
    pub cmdline_prompt: &'a str,
    /// The status line, flattened out of its chunk runs.
    pub statusline: &'a str,
    /// A custom `'tabline'`, flattened out of its chunk runs; empty when the option
    /// is unset (the client draws the structured cells) or no tabline is shown
    /// (`t:tabline()`).
    pub tabline: &'a str,
    /// The focused window's painted rows (`t:screen()`).
    pub screen: &'a [String],
    /// The highlight spans over those rows (`t:highlights()`).
    pub highlights: &'a rmpv::Value,
    /// The virtual-text placements on those rows (`t:decor()`).
    pub virt_text: &'a rmpv::Value,
    /// The virtual *lines* interleaved between those rows (`t:decor()`): a whole
    /// screen row whose text is in this layer rather than in `screen`.
    pub virt_lines: &'a rmpv::Value,
    /// The gutter signs on those rows (`t:decor()`).
    pub signs: &'a rmpv::Value,
    /// The focused window's resolved `'colorcolumn'` ruler columns (`t:rulers()`).
    pub colorcolumn: &'a rmpv::Value,
    /// The projected float-list menu — completion popup / wildmenu / picker /
    /// `btv.ui.select` (`rmpv` map, `Nil` when none is open, read by `t:menu()`).
    pub menu: &'a rmpv::Value,
    /// The full-width row tints (`line_hl_group`) over the focused window's rows
    /// (`t:decor()`).
    pub line_bg: &'a rmpv::Value,
    /// The end-of-line diagnostic messages over those rows (`t:decor()`).
    pub diagnostics_virt: &'a rmpv::Value,
    /// The focused window's reserved gutter widths, and whether the number column
    /// is drawn at all (`t:gutter()`).
    pub number_width: &'a rmpv::Value,
    pub sign_width: &'a rmpv::Value,
    /// The gutter text column: its per-row chunk runs (`t:decor()`) and its width
    /// (`t:gutter()`).
    pub gutter_text: &'a rmpv::Value,
    pub gutter_text_width: &'a rmpv::Value,
    pub number_shown: bool,
    /// The focused window's scroll position: its horizontal offset, and the buffer
    /// line number of each painted row (`t:view()`).
    pub leftcol: &'a rmpv::Value,
    pub numbers: &'a rmpv::Value,
    /// The per-region tablines — main plus each dock, each with its own tabs and
    /// current index (`t:tabs()`).
    pub region_tabs: &'a rmpv::Value,
    /// The `'showcmd'` corner — the partly-typed command, already truncated to
    /// vim's 10 columns (`t:showcmd()`).
    pub showcmd: &'a str,
    /// Whether the client paints the command row this frame: always at
    /// `'cmdheight'` `1`, and at `0` only for a command line or a message
    /// (`t:cmdline_shown()`).
    pub cmdline_shown: bool,
    /// The focused window's one-shot scroll-animation descriptor, `Nil` on a frame
    /// that started no slide (`t:scroll()`).
    pub scroll: &'a rmpv::Value,
    /// The search-match spans over the focused window's rows, and the one match the
    /// cursor is being walked onto (`t:matches()`).
    pub search: &'a rmpv::Value,
    pub incsearch: &'a rmpv::Value,
    /// The clipboard contents, or `None` when empty.
    pub clipboard: Option<(&'a str, bool)>,
}

/// Replace PUC Lua's `os.getenv` with one that reads the environment the rest of the
/// process writes. The stock one calls the C runtime's `getenv`, which on Windows reads
/// the CRT's private copy of the environment taken at startup — so a variable the
/// editor exports to its own process later (`$BEMTVI_RUNTIME`, `$BEMTVI_ARGV`, through
/// `std::env::set_var` → `SetEnvironmentVariableW`) was `nil` to every config and
/// plugin, while the children they spawn inherited it fine. `std::env::var_os` reads the
/// live process environment on every platform (on unix the same `environ` libc's
/// `getenv` reads, so nothing changes there). Same contract as the stock function: a
/// string (or number, coerced) name in, the value or `nil` out.
fn install_getenv(lua: &Lua) -> mlua::Result<()> {
    let getenv = lua.create_function(|lua, name: mlua::LuaString| {
        #[cfg(unix)]
        let value = {
            use std::os::unix::ffi::{OsStrExt, OsStringExt};
            std::env::var_os(std::ffi::OsStr::from_bytes(&name.as_bytes()))
                .map(OsStringExt::into_vec)
        };
        #[cfg(not(unix))]
        let value = match name.to_str() {
            Ok(name) if !name.is_empty() && !name.contains(['=', '\0']) => {
                std::env::var_os(&*name).map(|v| v.to_string_lossy().into_owned().into_bytes())
            }
            _ => None,
        };
        value.map(|v| lua.create_string(v)).transpose()
    })?;
    lua.globals().get::<Table>("os")?.set("getenv", getenv)
}

/// One decor provider's query answer ([`LuaRuntime::run_decor_dispatch`]).
pub type DecorQueryResult = Result<Vec<bemtvi_core::QueryMatch>, bemtvi_core::QueryError>;

impl LuaRuntime {
    /// Build the VM and point `require` at `runtimepath`: each entry's `lua/`
    /// subdirectory is prepended to `package.path` as `<rt>/lua/?.lua` and
    /// `<rt>/lua/?/init.lua` (the layout neovim plugins ship), so a plugin
    /// dropped on the runtimepath is `require`-able by module name.
    pub fn new(runtimepath: Vec<PathBuf>) -> mlua::Result<Self> {
        // Load the full safe stdlib *plus* `debug`. Real plugins (catppuccin
        // among them) call `debug.getinfo` to locate their own install path, and
        // neovim exposes the full `debug` library to its trusted user config —
        // so bemtvi does the same. mlua only permits `debug` via its unsafe
        // constructor (it also re-enables C-module loading, which a user config
        // is already trusted to do); the VM is otherwise the standard safe set.
        // bemtvi runs vendored PUC Lua 5.4, which has no `ffi` library (that is a
        // LuaJIT extension), so the safe set + `debug` is the whole VM.
        let libs = StdLib::ALL_SAFE | StdLib::DEBUG;
        let lua = unsafe { Lua::unsafe_new_with(libs, LuaOptions::default()) };
        // `loadstring` was folded into `load` in 5.2; restore the 5.1 spelling so
        // plugin/colorscheme code that compiles chunks at runtime (e.g. a colorscheme
        // caching itself via `loadstring` + `string.dump`) keeps working.
        lua.load("loadstring = loadstring or load").exec()?;
        install_getenv(&lua)?;
        // GOTCHA — `require` returns TWO values under 5.4. PUC Lua 5.4 added a second
        // return to `require`: the searcher's *loader data*, which for the file
        // searcher is the resolved FILE PATH (`.../lua/foo.lua`). LuaJIT / 5.1 (the old
        // bemtvi backend) returned only the module, so this bites 5.1-era plugin code.
        // Crucially it appears ONLY on the *first* (uncached) load — `ll_require`
        // `return 1`s a cached module but `return 2`s a freshly-loaded one — so it is
        // load-order dependent and easy to miss. In an assignment the extra value is
        // discarded (`local m = require(x)` is fine), but in a multi-value position it
        // splices in: `{ require("a"), require("b") }` becomes `{ a, b, "<path-b>" }`
        // (the LAST item expands to all results), and `f(require(x))` passes the path
        // as a second argument. Wrap in parens — `(require(x))` — to truncate to one
        // value, or have the consumer tolerate a stray string. See the plugin-side
        // handling in bemtvi-efmls-configs `load()`.
        let shared = Rc::new(RefCell::new(Shared::default()));
        let runtimepath = Rc::new(RefCell::new(runtimepath));
        install_vim(&lua, &shared)?;
        install_runtime_api(&lua, &shared, &runtimepath)?;
        seed_package_path(&lua, &runtimepath.borrow())?;
        // The pure-Lua half of `vim.*` + the `btv.*` namespace, layered over the Rust
        // bridge above. Split across focused modules but loaded in source order —
        // each is its own chunk (its own `local` scope), so the order is what one big
        // chunk's was. Their chunk names carry into Lua tracebacks
        // (`bemtvi:prelude/lsp:42`).
        // While the prelude loads, `btv._prelude_loading` marks what it registers as
        // bemtvi's own (its autocmds go in the `bemtvi` group, out of reach of a
        // config's `:autocmd!`).
        let btv: Table = lua.globals().get("btv")?;
        btv.set("_prelude_loading", true)?;
        for (name, src) in PRELUDE_MODULES {
            lua.load(*src).set_name(*name).exec()?;
        }
        btv.set("_prelude_loading", mlua::Value::Nil)?;
        Ok(LuaRuntime {
            lua,
            shared,
            runtimepath,
        })
    }

    /// The `vim` global table — the root every bridge method reaches through.
    fn vim(&self) -> mlua::Result<Table> {
        self.lua.globals().get("vim")
    }

    /// The `btv` global table — home of bemtvi's private native bridge (`btv._*`).
    fn btv(&self) -> mlua::Result<Table> {
        self.lua.globals().get("btv")
    }

    /// The runtimepath this VM searches (read by the colorscheme/`require`
    /// machinery to locate `colors/<name>.lua` and friends). A snapshot clone —
    /// the live list is shared+mutable (`btv._add_rtp` appends to it), so callers
    /// that iterate get a stable view for the duration of their borrow.
    pub fn runtimepath(&self) -> Vec<PathBuf> {
        self.runtimepath.borrow().clone()
    }

    /// Append `dir` to the live runtimepath and rebuild `package.path` from it, so the
    /// directory's modules are `require`-able and its `colors/` / `queries/` / `lsp/`
    /// resolve through `nvim_get_runtime_file` — the typed Rust twin of the `btv._add_rtp`
    /// Lua bridge. The rebuild keeps runtimepath order (config dir first), so a plugin
    /// never shadows a user config module. Idempotent: a dir already on the path is a
    /// no-op (no duplicate `package.path` entries). Used to seed a remote session's
    /// runtimepath after the VM is built (the edit-host fetches the daemon's config +
    /// plugins, materializes them locally, then points the path at the copy).
    pub fn add_runtimepath(&self, dir: &Path) -> mlua::Result<()> {
        let mut paths = self.runtimepath.borrow_mut();
        if paths.iter().any(|p| p == dir) {
            return Ok(());
        }
        paths.push(dir.to_path_buf());
        seed_package_path(&self.lua, &paths)
    }

    /// Run a Lua chunk. Errors are returned for the server to surface.
    pub fn exec(&self, chunk: &str) -> mlua::Result<()> {
        self.lua.load(chunk).exec()
    }

    /// Run a Lua chunk read from a file, naming it `name` (use `@<path>`) so an
    /// error/traceback points at the source file — the entry for sourcing the
    /// package `plugin/` scripts at startup.
    /// The chunk is bytes, not `&str`: Lua source is byte-clean, so a script saved in a
    /// non-UTF-8 encoding runs as it would under `require`.
    pub fn exec_named(&self, chunk: impl AsRef<[u8]>, name: &str) -> mlua::Result<()> {
        self.lua.load(chunk.as_ref()).set_name(name).exec()
    }

    /// Evaluate a Lua chunk and convert its return value to an RPC [`rmpv::Value`]
    /// — the `nvim_exec_lua` entry point. The chunk is loaded as an expression
    /// when it is one, else as statements with an explicit `return` (mlua's
    /// `eval` tries both), so `vim.diagnostic.get(0)` and `return …` both work.
    /// Exposes synchronous getters to RPC and to the black-box tests; effects the
    /// chunk queued (ops, panel, commands) are drained by the caller afterward,
    /// exactly like a `:lua` chunk.
    pub fn eval_to_value(&self, chunk: &str) -> mlua::Result<rmpv::Value> {
        // Named for what it is, the client's (the app embedding the editor, a test):
        // otherwise mlua names it after this call site, which reads like a file.
        let value: mlua::Value = self.lua.load(chunk).set_name("=nvim_exec_lua").eval()?;
        lua_to_rmpv(&value)
    }

    /// [`Self::eval_to_value`], with `args` as the chunk's `...`. A chunk taking some is
    /// statements (`local a = ...; return a`), not an expression.
    pub fn eval_to_value_with(
        &self,
        chunk: &str,
        args: &[rmpv::Value],
    ) -> mlua::Result<rmpv::Value> {
        if args.is_empty() {
            return self.eval_to_value(chunk);
        }
        let args = args
            .iter()
            .map(|arg| crate::convert::rmpv_to_lua(&self.lua, arg))
            .collect::<mlua::Result<mlua::MultiValue>>()?;
        let function = self
            .lua
            .load(chunk)
            .set_name("=nvim_exec_lua")
            .into_function()?;
        let value: mlua::Value = function.call(args)?;
        lua_to_rmpv(&value)
    }

    /// [`Self::eval_to_value_with`] for `btv_exec_lua`, which awaits: a chunk that
    /// returns one of `btv`'s promises answers once the promise settles, as an
    /// [`ExecAnswer`] with `token` ([`Self::take_exec_answers`]), and this returns
    /// [`Settling::Later`]. Any other value is the answer now.
    pub fn eval_settling(
        &self,
        chunk: &str,
        args: &[rmpv::Value],
        token: u64,
    ) -> mlua::Result<Settling> {
        let args = args
            .iter()
            .map(|arg| crate::convert::rmpv_to_lua(&self.lua, arg))
            .collect::<mlua::Result<mlua::MultiValue>>()?;
        let function = self
            .lua
            .load(chunk)
            .set_name("=btv_exec_lua")
            .into_function()?;
        let value: mlua::Value = function.call(args)?;
        let settle: mlua::Function = self.btv()?.get("_exec_settle")?;
        if settle.call::<bool>((token, value.clone()))? {
            Ok(Settling::Later)
        } else {
            Ok(Settling::Now(lua_to_rmpv(&value)?))
        }
    }

    /// Mirror a buffer's diagnostics into `btv._diagnostics[bufnr]` as the plain
    /// data `vim.diagnostic.get` reads back (the Rust→Lua state mirror). Called on
    /// every `publishDiagnostics`; keyed by `bufnr`, so it never goes stale on a
    /// buffer switch (the getter resolves `0` → current via `btv._cur_buf`).
    pub fn set_diagnostics(&self, bufnr: u64, diags: &[DiagnosticData]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let set: mlua::Function = btv.get("_set_diagnostics")?;
        let list = self.lua.create_table()?;
        for (i, d) in diags.iter().enumerate() {
            let t = self.lua.create_table()?;
            t.set("lnum", d.lnum)?;
            t.set("col", d.col)?;
            t.set("end_lnum", d.end_lnum)?;
            t.set("end_col", d.end_col)?;
            t.set("severity", d.severity)?;
            t.set("message", d.message.clone())?;
            if let Some(src) = &d.source {
                t.set("source", src.clone())?;
            }
            // Absent (rather than nil-valued) for a client-set diagnostic, which has
            // no server behind it — `d.client_id and get_client_by_id(...)` then
            // short-circuits the same way for both spellings.
            if let Some(id) = d.client_id {
                t.set("client_id", id)?;
            }
            list.set(i + 1, t)?;
        }
        set.call((bufnr, list))
    }

    /// Mirror a buffer's decoded semantic tokens into `btv._semantic_tokens[bufnr]`
    /// as the plain data `vim.lsp.semantic_tokens.get_at_pos` reads back (Phase 3,
    /// the diagnostics-mirror analogue). Called on every `semanticTokens/full`(/delta)
    /// reply; keyed by `bufnr`. Each entry's `modifiers` is both a list (legend
    /// order) and a set (`modifiers[name] == true`), matching neovim's shape.
    pub fn set_semantic_tokens(
        &self,
        bufnr: u64,
        tokens: &[SemanticTokenData],
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let set: mlua::Function = btv.get("_set_semantic_tokens")?;
        let list = self.lua.create_table()?;
        for (i, tok) in tokens.iter().enumerate() {
            let t = self.lua.create_table()?;
            t.set("line", tok.line)?;
            t.set("start_col", tok.start_col)?;
            t.set("end_col", tok.end_col)?;
            t.set("type", tok.token_type.clone())?;
            t.set("client_id", tok.client_id)?;
            let mods = self.lua.create_table()?;
            for (j, m) in tok.modifiers.iter().enumerate() {
                mods.set(j + 1, m.clone())?;
                mods.set(m.clone(), true)?;
            }
            t.set("modifiers", mods)?;
            list.set(i + 1, t)?;
        }
        set.call((bufnr, list))
    }

    /// Mirror a buffer's decoded inlay hints into `btv._inlay_hints[bufnr]` as the
    /// plain data `vim.lsp.inlay_hint.get` reads back (the semantic-tokens-mirror
    /// analogue). Called on every `textDocument/inlayHint` reply (and after a lazy
    /// hint resolves, or when hints are disabled — an empty list clears the mirror);
    /// keyed by `bufnr`. `col` is a 0-based byte column.
    pub fn set_inlay_hints(&self, bufnr: u64, hints: &[InlayHintMirrorData]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let set: mlua::Function = btv.get("_set_inlay_hints")?;
        let list = self.lua.create_table()?;
        for (i, h) in hints.iter().enumerate() {
            let t = self.lua.create_table()?;
            t.set("line", h.line)?;
            t.set("col", h.col)?;
            t.set("label", h.label.clone())?;
            t.set("kind", h.kind)?;
            t.set("client_id", h.client_id)?;
            list.set(i + 1, t)?;
        }
        set.call((bufnr, list))
    }

    /// Hand a server-resolved LSP location list to `btv.lsp._show_locations`, which
    /// opens `btv.picker` with the built-in "location" preview (design principle 4:
    /// goto-with-many-hits / references / symbols dogfood the picker, not a bespoke
    /// loclist). Each item is `(text, path, 1-based row, 1-based col)`; the picker's
    /// `confirm` jumps via `btv.picker.edit`. The caller drains the queued picker-open
    /// effect (`apply_lua_effects`), exactly as `fire_lsp_attach` does for `on_attach`.
    pub fn show_lsp_locations(&self, items: &[LspPickerItem]) -> mlua::Result<()> {
        let lsp: Table = self.btv()?.get("lsp")?;
        let show: mlua::Function = lsp.get("_show_locations")?;
        let list = self.lua.create_table()?;
        for (i, item) in items.iter().enumerate() {
            let t = self.lua.create_table()?;
            t.set("text", item.text.clone())?;
            t.set("path", item.path.clone())?;
            t.set("row", item.row)?;
            t.set("col", item.col)?;
            // The row's column declarations, when the caller shaped it (symbols).
            // Absent keys leave a plain single-column row, exactly as before.
            if let Some(tag) = &item.tag {
                t.set("tag", tag.clone())?;
            }
            if let Some(head) = &item.head {
                t.set("head", head.clone())?;
            }
            list.set(i + 1, t)?;
        }
        show.call(list)
    }

    /// Mirror one LSP client into `btv.lsp._clients[id]` (the Rust→Lua client
    /// registry) so `client_by_id` — and the `LspAttach` `on_attach` it feeds
    /// — can read `client.server_capabilities` and `client.offset_encoding`.
    /// Pushed once per server when it finishes `initialize`. The provider flags
    /// become the camelCase `*Provider` keys neovim configs probe.
    pub fn set_lsp_client(&self, client: &LspClientData) -> mlua::Result<()> {
        let lsp: Table = self.btv()?.get("lsp")?;
        let set: mlua::Function = lsp.get("_set_client")?;
        let caps = self.lua.create_table()?;
        let c = &client.capabilities;
        caps.set("definitionProvider", c.definition)?;
        caps.set("declarationProvider", c.declaration)?;
        caps.set("typeDefinitionProvider", c.type_definition)?;
        caps.set("implementationProvider", c.implementation)?;
        caps.set("referencesProvider", c.references)?;
        caps.set("hoverProvider", c.hover)?;
        caps.set("signatureHelpProvider", c.signature_help)?;
        caps.set("completionProvider", c.completion)?;
        caps.set("documentFormattingProvider", c.document_formatting)?;
        caps.set(
            "documentRangeFormattingProvider",
            c.document_range_formatting,
        )?;
        caps.set("renameProvider", c.rename)?;
        caps.set("codeActionProvider", c.code_action)?;
        caps.set("semanticTokensProvider", c.semantic_tokens)?;
        caps.set("inlayHintProvider", c.inlay_hints)?;
        caps.set("documentSymbolProvider", c.document_symbol)?;
        caps.set("workspaceSymbolProvider", c.workspace_symbol)?;
        set.call((
            client.id,
            client.name.clone(),
            caps,
            client.offset_encoding.clone(),
        ))
    }

    /// Mirror one client's live `$/progress` tasks into `btv.lsp._progress[id]` —
    /// the whole list, replacing whatever was there, so a task that ended simply
    /// isn't in the new list. An empty list clears the slot, which is what makes
    /// `btv.lsp.progress()` mean "busy right now" rather than "was busy once".
    pub fn set_lsp_progress(&self, id: u64, tasks: &[LspProgressData]) -> mlua::Result<()> {
        let lsp: Table = self.btv()?.get("lsp")?;
        let set: mlua::Function = lsp.get("_set_progress")?;
        let list = self.lua.create_table()?;
        for (i, t) in tasks.iter().enumerate() {
            let e = self.lua.create_table()?;
            e.set("token", t.token.clone())?;
            e.set("title", t.title.clone())?;
            // `nil` rather than `""`/`0` for an unsent field: a renderer has to tell
            // "no detail line" from an empty one, and an indeterminate task (no
            // percentage) from one genuinely sitting at 0%.
            e.set("message", t.message.clone())?;
            e.set("percentage", t.percentage)?;
            e.set("cancellable", t.cancellable)?;
            list.set(i + 1, e)?;
        }
        set.call((id, list))
    }

    /// Fire `LspProgress` for one `$/progress` update, with the update's `kind` as
    /// the autocmd **pattern** (`"begin"` / `"report"` / `"end"`) and the whole
    /// payload as `args.data`. Neovim's `LspProgress` uses the kind as the pattern
    /// exactly this way, so `btv.autocmd.create("LspProgress", { pattern = "end", … })`
    /// — and `btv.statusline`'s `"LspProgress end"` two-word event spelling — narrow
    /// as a config author expects.
    ///
    /// Distinct from [`Self::fire_autocmd_data`], which can only carry a `client_id`.
    /// `buf` is the current buffer so a handler has the usual `args.buf` context;
    /// progress is a *server*-wide fact, not a buffer's, so it is context rather than
    /// the subject.
    #[allow(clippy::too_many_arguments)]
    pub fn fire_lsp_progress(
        &self,
        client_id: u64,
        token: &str,
        kind: &str,
        title: Option<&str>,
        message: Option<&str>,
        percentage: Option<u32>,
        cancellable: bool,
        buf: u64,
    ) -> mlua::Result<()> {
        let fire: mlua::Function = self.btv()?.get("_fire")?;
        let data = self.lua.create_table()?;
        data.set("client_id", client_id)?;
        data.set("token", token)?;
        data.set("kind", kind)?;
        data.set("title", title)?;
        data.set("message", message)?;
        data.set("percentage", percentage)?;
        data.set("cancellable", cancellable)?;
        fire.call(("LspProgress", kind, buf, "", data))
    }

    /// Fire `TSInstalled` as a `:TSInstall` ends, with the language as the pattern. `error`
    /// is why it failed, or `None` when it worked. `buf` is only the usual `args.buf`
    /// context: a grammar belongs to no buffer.
    pub fn fire_ts_installed(&self, lang: &str, error: Option<&str>, buf: u64) -> mlua::Result<()> {
        let fire: mlua::Function = self.btv()?.get("_fire")?;
        let data = self.lua.create_table()?;
        data.set("lang", lang)?;
        data.set("ok", error.is_none())?;
        data.set("error", error)?;
        fire.call(("TSInstalled", lang, buf, "", data))
    }

    /// Forget an LSP client (`btv.lsp._clients[id] = nil`) when its server exits,
    /// so a stale `get_client_by_id` after a `LspDetach` returns `nil`.
    pub fn remove_lsp_client(&self, id: u64) -> mlua::Result<()> {
        let lsp: Table = self.btv()?.get("lsp")?;
        let remove: mlua::Function = lsp.get("_remove_client")?;
        remove.call(id)
    }

    /// Run the config's `on_init(client, result)` hook for client `id` (Phase 3),
    /// passing the raw `initialize` result as a Lua table. Called when the server
    /// finishes `initialize`, right after the client is mirrored — so the hook can
    /// read `result.capabilities` / `result.offsetEncoding` and tweak the client.
    pub fn run_lsp_on_init(&self, id: u64, result: &serde_json::Value) -> mlua::Result<()> {
        let lsp: Table = self.btv()?.get("lsp")?;
        let run: mlua::Function = lsp.get("_run_on_init")?;
        let result = json_to_lua(&self.lua, result)?;
        run.call((id, result))
    }

    /// Hand a server→client `client/registerCapability` to
    /// `btv.lsp._register_capability(id, root, registrations)`, where honoring it lives:
    /// a `workspace/didChangeWatchedFiles` registration arms one `btv.fs.watch` per
    /// resolved base directory and notifies the server on a matching change.
    ///
    /// `root` is the client's workspace root, needed because a registration's glob may
    /// be relative with no `baseUri` ("relative to the workspace") and the Lua client
    /// mirror carries no root. `None` — a rootless client — crosses as Lua `nil`, and
    /// a relative pattern is then skipped with a message saying why. Each registration
    /// is the protocol's `{ id, method, registerOptions }` verbatim — the options'
    /// shape is per-method, so the JSON crosses as a plain table rather than a
    /// distilled struct.
    pub fn lsp_register_capability(
        &self,
        id: u64,
        root: Option<&str>,
        registrations: &[serde_json::Value],
    ) -> mlua::Result<()> {
        let lsp: Table = self.btv()?.get("lsp")?;
        let run: mlua::Function = lsp.get("_register_capability")?;
        let list = self.lua.create_table()?;
        for (i, reg) in registrations.iter().enumerate() {
            list.set(i + 1, json_to_lua(&self.lua, reg)?)?;
        }
        run.call((id, root, list))
    }

    /// The twin of [`Self::lsp_register_capability`]: retire the registration `ids`
    /// (`client/unregisterCapability`), tearing down whatever they armed.
    pub fn lsp_unregister_capability(&self, id: u64, ids: &[String]) -> mlua::Result<()> {
        let lsp: Table = self.btv()?.get("lsp")?;
        let run: mlua::Function = lsp.get("_unregister_capability")?;
        let list = self.lua.create_table()?;
        for (i, reg_id) in ids.iter().enumerate() {
            list.set(i + 1, reg_id.as_str())?;
        }
        run.call((id, list))
    }

    /// Run the config's `on_exit(code, signal, client)` hook for client `id`
    /// (Phase 3), when its server exits. Called while the client is still in
    /// `btv.lsp._clients` (before [`Self::remove_lsp_client`]). `code`/`signal`
    /// are the child's exit status (`signal` is unix-only).
    pub fn run_lsp_on_exit(
        &self,
        id: u64,
        code: Option<i32>,
        signal: Option<i32>,
    ) -> mlua::Result<()> {
        let lsp: Table = self.btv()?.get("lsp")?;
        let run: mlua::Function = lsp.get("_run_on_exit")?;
        run.call((id, code, signal))
    }

    take_queue! {
        /// Take the program-ordered effect queue (`vim.cmd` commands, `setqflist` /
        /// `setloclist` writes, named-list show/drop) since the last drain. One queue,
        /// because their relative order is the order the chunk wrote them.
        take_sequenced -> Vec<Sequenced> = sequenced
    }

    take_queue! {
        /// Take captured `print` / error-writer output since the last drain.
        take_output -> Vec<OutputLine> = output
    }

    /// Take only the highlight-group definitions out of the program-ordered queue,
    /// leaving every other queued effect where it is for the next full drain. For a
    /// pass that must resolve colours *now* without running anything else a render
    /// queued (the statusline re-render, whose segments define their own groups).
    pub fn take_highlights(&self) -> Vec<HlSet> {
        let mut shared = self.shared.borrow_mut();
        let (highlights, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut shared.sequenced)
            .into_iter()
            .partition(|effect| matches!(effect, Sequenced::Highlight(_)));
        shared.sequenced = rest;
        highlights
            .into_iter()
            .filter_map(|effect| match effect {
                Sequenced::Highlight(hl) => Some(hl),
                _ => None,
            })
            .collect()
    }

    /// The **global-namespace** group names queued by `nvim_set_hl` and not yet
    /// drained, without consuming the queue. The server reads this right after
    /// sourcing a colorscheme to learn which groups that scheme owns, so loading
    /// the next one can drop exactly those (and nothing a plugin defined) instead
    /// of letting the two palettes stack. Non-zero namespaces are excluded: they
    /// never reach the table the renderer resolves against.
    pub fn peek_global_highlight_names(&self) -> Vec<String> {
        self.shared
            .borrow()
            .sequenced
            .iter()
            .filter_map(|effect| match effect {
                Sequenced::Highlight(hl) if hl.ns == 0 => Some(hl.name.clone()),
                _ => None,
            })
            .collect()
    }

    take_queue! {
        /// Take the dock requests queued by `btv.dock.*` since the last drain, for the
        /// server to apply to the core (which owns the dock state).
        take_dock_ops -> Vec<DockOp> = dock_ops
    }

    take_queue! {
        /// Take the layer crosses queued by `btv.open` / `btv.layer.*` since the last
        /// drain, for the server to apply to the core's layer machine.
        take_layer_ops -> Vec<LayerOp> = layer_ops
    }

    take_queue! {
        /// Take the session-swap requests queued by `btv.session.reconnect` since the
        /// last drain, for the server to push out to the client as `btv_session_reconnect`
        /// notifications (the client owns the window + transport and performs the reload).
        take_session_reconnects -> Vec<rmpv::Value> = session_reconnects
    }

    take_queue! {
        /// Take the fallback-connect requests queued by `btv._connect_fallback` since the last
        /// drain, for the server to push out to the client as `btv_connect_fallback`
        /// notifications (the client dials the URL directly — §C).
        take_connect_fallbacks -> Vec<rmpv::Value> = connect_fallbacks
    }

    take_queue! {
        /// Take the `:workspace` directories queued by `btv._gui_workspace` since the last
        /// drain, for the server to push out to the client as `btv_workspace`
        /// notifications.
        take_workspaces -> Vec<rmpv::Value> = workspaces
    }

    take_queue! {
        /// Take the messages `btv.host.send` queued since the last drain (each
        /// `[name, payload]`), for the server to push out to the client as `bemtvi_host`
        /// notifications.
        take_host_messages -> Vec<rmpv::Value> = host_messages
    }

    take_queue! {
        /// Take the answers to `btv_exec_lua` requests whose promise settled since the
        /// last drain, for the server to reply with.
        take_exec_answers -> Vec<ExecAnswer> = exec_answers
    }

    take_queue! {
        /// Take the `btv.view` requests queued since the last drain, for the server to
        /// apply to the core's view registry.
        take_view_ops -> Vec<ViewOp> = view_ops
    }

    take_queue! {
        /// Take the `btv.panel` open / close requests queued since the last drain, for the
        /// server to apply to the core's panel.
        take_panel_ops -> Vec<PanelOp> = panel_ops
    }

    take_queue! {
        /// Take the terminal-open requests queued by `btv.terminal.open` since the
        /// last drain, for the server to apply to the core (`Editor::open_terminal`).
        take_terminal_open_reqs -> Vec<TerminalOpenReq> = terminal_ops
    }

    take_queue! {
        /// Take the server-start requests queued by `btv.lsp.start` since the last
        /// drain, for the server to apply to its `LspManager`.
        take_lsp_ops -> Vec<LspOp> = lsp_ops
    }

    take_queue! {
        /// Take the async-runtime requests queued by `btv.schedule` / `btv.timer` /
        /// `vim.system` (`btv.run`) since the last drain, for the server to
        /// service directly (`Schedule`) or forward to the event-loop actor.
        take_loop_ops -> Vec<LoopOp> = loop_ops
    }

    take_queue! {
        /// Take the buffer-local option writes (`vim.bo`) queued since the last drain,
        /// for the server to apply to the live editor.
        take_buf_ops -> Vec<BufOp> = buf_ops
    }

    take_queue! {
        /// Take the extmark mutations queued by the `nvim_buf_set_extmark` family
        /// since the last drain, for the server to apply to the target buffers'
        /// [`ExtmarkStore`](bemtvi_core::ExtmarkStore).
        take_extmark_ops -> Vec<ExtmarkOp> = extmark_ops
    }

    take_queue! {
        /// Take the window mutations queued by the `vim.api.nvim_win_*` family since
        /// the last drain, for the server to apply to the live editor (Phase 5).
        take_window_ops -> Vec<WindowOp> = window_ops
    }

    take_queue! {
        /// Take the tab-page mutations queued by `nvim_set_current_tabpage` since the
        /// last drain, for the server to apply to the live editor (Phase 3).
        take_tab_ops -> Vec<TabOp> = tab_ops
    }

    take_queue! {
        /// Take the global-option writes queued by `vim.o` since the last drain, for
        /// the server to apply to the editor's global options.
        take_global_ops -> Vec<GlobalOptionOp> = global_ops
    }

    take_queue! {
        /// Take the per-workspace option overrides queued by `btv.wso` since the last
        /// drain, for the server to apply to the editor's workspace overlay.
        take_workspace_option_ops -> Vec<WorkspaceOptionOp> = workspace_option_ops
    }

    take_queue! {
        /// Take the treesitter bridge requests queued by `vim.treesitter.start` /
        /// `stop` since the last drain, for the server to apply to the editor's
        /// per-buffer treesitter override.
        take_ts_ops -> Vec<TsOp> = ts_ops
    }

    /// Take a pending `btv.picker.scorer` change, if one was requested since the
    /// last drain. `Some(Some(src))` installs, `Some(None)` clears, `None` means
    /// the setter was not called.
    pub fn take_decor_expr(&self) -> Option<Option<String>> {
        self.shared.borrow_mut().decor_expr.take()
    }

    /// Take a pending `btv.complete.scorer` request.
    pub fn take_complete_scorer(&self) -> Option<Option<String>> {
        self.shared.borrow_mut().complete_scorer.take()
    }

    /// Take a pending `btv.qf.text` request — the quickfix render expression.
    pub fn take_qf_text(&self) -> Option<Option<String>> {
        self.shared.borrow_mut().qf_text.take()
    }

    /// Take a pending `btv.qf.parse` request — the quickfix line parser.
    pub fn take_qf_parse(&self) -> Option<Option<String>> {
        self.shared.borrow_mut().qf_parse.take()
    }

    /// Take a pending `btv.complete.scorer` request's sibling — the picker's.
    pub fn take_picker_scorer(&self) -> Option<Option<String>> {
        self.shared.borrow_mut().picker_scorer.take()
    }

    /// Take a pending `btv.fold.text` change, if one was requested since the last
    /// drain. `Some(Some(src))` installs, `Some(None)` clears.
    pub fn take_fold_text(&self) -> Option<Option<String>> {
        self.shared.borrow_mut().fold_text.take()
    }

    /// Take a pending `btv.filetype.detect` change.
    pub fn take_filetype_detect(&self) -> Option<Option<String>> {
        self.shared.borrow_mut().filetype_detect.take()
    }

    /// Take a pending `btv.indent.expr` change.
    pub fn take_indent_expr(&self) -> Option<Option<String>> {
        self.shared.borrow_mut().indent_expr.take()
    }

    take_queue! {
        /// Take the register writes queued by `vim.fn.setreg` since the last drain,
        /// for the server to apply to the editor's register file.
        take_reg_ops -> Vec<RegisterSetOp> = reg_ops
    }

    take_queue! {
        /// Take the `btv.clipboard.read` / `write` ops queued since the last drain.
        take_clipboard_ops -> Vec<ClipboardOp> = clipboard_ops
    }

    take_queue! {
        /// Take the user text-object bindings queued by `btv.textobject.map` since the
        /// last drain, for the server to apply to the editor's text-object registry.
        take_textobject_ops -> Vec<TextObjectOp> = textobject_ops
    }

    take_queue! {
        /// Take the clipboard seeds queued by `btv.test.clipboard.seed` since the last
        /// drain, for the server to write into the editor's clipboard provider.
        take_clipboard_seeds -> Vec<(String, bool)> = clipboard_seeds
    }

    take_queue! {
        /// Take the `vim.ui.input` prompt requests queued since the last drain, for
        /// the server to open as command-line prompts (Phase 8).
        take_ui_inputs -> Vec<UiInputReq> = ui_inputs
    }

    take_queue! {
        /// Take the prompt-completion candidate lists resolved since the last drain,
        /// for the server to rebuild the `btv.ui.input` wildmenu.
        take_prompt_complete_results -> Vec<PromptCompleteCands> = prompt_complete_results
    }

    take_queue! {
        /// Take the `btv.ui.select` requests queued since the last drain, for the
        /// server to open as floating selectable-list menus.
        take_ui_selects -> Vec<UiSelectReq> = ui_selects
    }

    take_queue! {
        /// Take the `btv.complete.choice` requests queued since the last drain, for the
        /// server to open as non-grabbing cursor choice popups.
        take_choice_menus -> Vec<ChoiceMenuReq> = choice_menus
    }

    take_queue! {
        /// Take the `btv.ui.float` requests queued since the last drain, for the
        /// server to open as list-less content floats.
        take_ui_floats -> Vec<UiFloatReq> = ui_floats
    }

    take_queue! {
        /// Take the `btv.picker.open` requests queued since the last drain, for the
        /// server to open as fuzzy-finder widgets.
        take_picker_opens -> Vec<PickerOpenReq> = picker_opens
    }

    /// Take (and clear) the pending `btv.picker.resume()` flag — `true` once since the
    /// last drain. The server then replays the last picker's frozen snapshot.
    pub fn take_picker_resume(&self) -> bool {
        std::mem::take(&mut self.shared.borrow_mut().picker_resume)
    }

    take_queue! {
        /// Take the `btv.complete.setup{}` configurations queued since the last
        /// drain, for the server to apply to the native completion engine.
        take_complete_setups -> Vec<CompleteSetupReq> = complete_setups
    }

    take_queue! {
        /// Take the pending `btv.complete.trigger()` requests since the last drain;
        /// a non-empty result means the server runs a manual completion open.
        take_complete_triggers -> Vec<()> = complete_triggers
    }

    take_queue! {
        /// Take the pending `btv.complete.accept{}` requests since the last drain; each
        /// is a behavior string the server accepts the highlighted row under.
        take_complete_accepts -> Vec<String> = complete_accepts
    }

    take_queue! {
        /// Take the `btv.cmdline_complete.setup{}` configurations queued since the
        /// last drain, for the server to enable the command-line completion engine.
        take_cmdline_complete_setups -> Vec<bool> = cmdline_complete_setups
    }

    take_queue! {
        /// Take the `btv._cmdline_set_arg(path)` requests queued since the last drain —
        /// the file picker confirm pasting a chosen path into the open command line.
        take_cmdline_set_args -> Vec<String> = cmdline_set_args
    }

    take_queue! {
        /// Take the async completion candidates streamed since the last drain, for
        /// the server to append (generation-gated) to the open completion popup.
        take_complete_pushes -> Vec<CompletePush> = complete_pushes
    }

    take_queue! {
        /// Take the completion generations whose async sources have all finished
        /// since the last drain, for the server to close a confirmed-empty popup.
        take_complete_finishes -> Vec<u64> = complete_finishes
    }

    take_queue! {
        /// Take the marks `btv.decor` providers published since the last drain, for
        /// the server to apply (generation-gated) into each provider's namespace.
        take_decor_publishes -> Vec<DecorPublish> = decor_publishes
    }

    take_queue! {
        /// Take the `btv.decor.invalidate` requests raised since the last drain, for
        /// the server to lower onto `Editor::invalidate_decor` (which re-queues the
        /// selected windows so their providers run again).
        take_decor_invalidations -> Vec<DecorInvalidate> = decor_invalidations
    }

    take_queue! {
        /// Take the resolved lazy-docs `(id, doc)` pairs queued since the last drain,
        /// for the server to fill its completion-docs resolve cache and repaint.
        take_complete_resolve_dones -> Vec<(u64, String)> = complete_resolve_dones
    }

    take_queue! {
        /// Take the `btv.statusline.setup{}` segment layouts queued since the last
        /// drain, for the server to install as the active status line.
        take_statusline_setups -> Vec<StatuslineSetupReq> = statusline_setups
    }

    take_queue! {
        /// Take the custom statusline-segment cell publishes queued since the last
        /// drain, for the server to fold into its per-`(win, name)` segment cache.
        take_statusline_publishes -> Vec<StatuslinePublishReq> = statusline_publishes
    }

    take_queue! {
        /// Take the custom-segment names invalidated since the last drain, for the
        /// server to re-render (per window) after the current input settles.
        take_statusline_invalidates -> Vec<String> = statusline_invalidates
    }

    take_queue! {
        /// Take the `btv.snippet.setup{}` jump-key configs queued since the last drain.
        take_snippet_setups -> Vec<SnippetSetupReq> = snippet_setups
    }

    take_queue! {
        /// Take the `btv.snippet.add(ft, …)` registrations queued since the last drain.
        take_snippet_adds -> Vec<SnippetAddReq> = snippet_adds
    }

    take_queue! {
        /// Take the `btv.snippet.expand(body)` requests queued since the last drain.
        take_snippet_expands -> Vec<String> = snippet_expands
    }

    take_queue! {
        /// Take the picker candidates streamed since the last drain, for the server
        /// to feed (generation-gated) into the open picker.
        take_picker_pushes -> Vec<PickerPush> = picker_pushes
    }

    take_queue! {
        /// Take the completed source generations since the last drain, for the
        /// server to settle the open picker (clear a now-empty query's stale rows).
        take_picker_finishes -> Vec<u64> = picker_finishes
    }

    take_queue! {
        /// Take the named picker actions fired since the last drain, for the server
        /// to apply to the open picker via `Editor::apply_picker_action`.
        take_picker_actions -> Vec<String> = picker_actions
    }

    take_queue! {
        /// Take the named select actions fired since the last drain, for the server
        /// to apply to the open `btv.ui.select` list via `Editor::apply_select_action`.
        take_select_actions -> Vec<String> = select_actions
    }

    take_queue! {
        /// Take the named `view` actions a view buffer-local keymap fired, for the
        /// server to apply to the focused `btv.view` via `Editor::apply_view_action`.
        take_view_actions -> Vec<String> = view_actions
    }

    take_queue! {
        /// Take the named `qf` actions a `FileType qf` buffer-local keymap fired, for
        /// the server to apply to the focused quickfix display via
        /// `Editor::apply_qf_action`.
        take_qf_actions -> Vec<String> = qf_actions
    }

    take_queue! {
        /// Take the named cmdline actions fired since the last drain, for the server
        /// to apply to the open command line via `Editor::apply_cmdline_action`.
        take_cmdline_actions -> Vec<String> = cmdline_actions
    }

    take_queue! {
        /// Take the named Helix actions fired since the last drain, for the server to
        /// apply via `Editor::apply_helix_action` (name + optional count).
        take_helix_actions -> Vec<(String, Option<usize>)> = helix_actions
    }

    take_queue! {
        /// Take the named modeless verbs fired since the last drain, for the server
        /// to apply via `Editor::apply_modeless_action`.
        take_modeless_actions -> Vec<String> = modeless_actions
    }

    take_queue! {
        /// Take the command lines Lua asked to open (`btv.cmdline.open`), for the
        /// server to open via `Editor::open_cmdline`.
        take_cmdline_opens -> Vec<(String, String)> = cmdline_opens
    }

    take_queue! {
        /// Take the `vim.fn.confirm` button-dialog requests queued since the last
        /// drain, for the server to open as command-line confirm prompts.
        take_confirms -> Vec<ConfirmReq> = confirms
    }

    take_queue! {
        /// Take the `nvim_feedkeys` typeahead requests queued since the last drain,
        /// for the server to parse and feed (through the mapping engine or straight to
        /// the editor).
        take_feedkeys -> Vec<FeedKeysOp> = feedkeys
    }

    take_queue! {
        /// Take the mouse gestures the `btv.test` harness queued (`t:mouse`), for the
        /// server to replay through its own mouse seam.
        take_test_mouse -> Vec<MouseOp> = test_mouse
    }

    take_queue! {
        /// Take the idle-flush requests the `btv.test` harness queued (`t:idle`).
        take_test_idle -> usize = test_idle
    }

    take_queue! {
        /// Take the `t:scroll` reset the harness queued (see
        /// [`Shared::test_scroll_clear`]).
        take_test_scroll_clear -> bool = test_scroll_clear
    }

    /// Drop every queued-but-unapplied side effect — the whole set the `take_*`
    /// drains above would hand the server — without applying any of them. The
    /// `<expr>` mapping sandbox calls this after running the RHS, so only the
    /// returned keys ever reach the editor. See [`Shared::discard_effects`] for
    /// the exhaustive (compile-checked) queue list and the deliberate survivors
    /// (`btv.schedule` requests and persistent state).
    pub fn discard_all_effects(&self) {
        self.shared.borrow_mut().discard_effects();
    }

    /// Deliver a `vim.ui.input` result to its callback `id`: the typed line
    /// (`Some`) on `<CR>`, or `nil` (`None`) on cancel. Runs `btv._run_cb(id,
    /// false, text)` — a one-shot, so the callback registry entry is dropped after
    /// firing (Phase 8). Effects it queues drain through `apply_lua_effects`.
    pub fn run_ui_input(&self, id: u64, result: Option<String>) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_run_cb")?;
        let arg = match result {
            Some(s) => mlua::Value::String(self.lua.create_string(&s)?),
            None => mlua::Value::Nil,
        };
        run.call::<()>((id, false, arg))
    }

    /// Deliver a `btv.ui.select` result to its callback `id`: the **1-based**
    /// index the user confirmed (`Some`), or `nil` (`None`) on cancel. Runs
    /// `btv._run_cb(id, false, idx)` — a one-shot, so the registry entry drops
    /// after firing. The Lua wrapper maps the index back to the original item
    /// before calling the user's `on_choice`. Effects it queues drain through
    /// `apply_lua_effects`.
    pub fn run_ui_select(&self, id: u64, choice: Option<usize>) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_run_cb")?;
        let arg = match choice {
            // The core records a 0-based highlight index; Lua sees 1-based.
            // `lua_int` keeps the cast correct on wasm32 (where `Integer` is i32).
            Some(idx0) => mlua::Value::Integer(lua_int((idx0 + 1) as i64)),
            None => mlua::Value::Nil,
        };
        run.call::<()>((id, false, arg))
    }

    /// Run the active `btv.picker` source for generation `gen` with the prompt
    /// `query` (`btv._picker_run`). Cancels the previous run (`on_cancel`), resets
    /// the source's per-generation item array, and invokes its `items(ctx, push,
    /// done)`; the `push`es land back as [`PickerPush`](crate::ops::PickerPush)es.
    /// Called on open (`gen 0`, empty query) and on each dynamic query edit.
    /// Fold a just-closed picker's filter lines into the persisted history
    /// (`btv.picker._history_record`). Lua dedupes, caps and writes them to its
    /// `btv.shada.plugin` store; an empty line records nothing.
    pub fn run_picker_history_record(&self, include: &str, exclude: &str) -> mlua::Result<()> {
        let btv = self.btv()?;
        let picker: Table = btv.get("picker")?;
        let record: mlua::Function = picker.get("_history_record")?;
        record.call::<()>((include.to_string(), exclude.to_string()))
    }

    pub fn run_picker_run(
        &self,
        gen: u64,
        query: &str,
        include: &str,
        exclude: &str,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_picker_run")?;
        run.call::<()>((
            lua_int(gen as i64),
            query.to_string(),
            include.to_string(),
            exclude.to_string(),
        ))
    }

    /// Re-render the custom statusline segment `name` for **every** window
    /// (`btv.statusline._rerender`). The Lua wrapper iterates the window mirror,
    /// runs the segment's `render(ctx)` against each window's `{ buf, win, focused }`
    /// context, and publishes the resolved cells per window via
    /// `btv._statusline_publish`. Driven by the server from `run_pending` (with a
    /// freshly pushed window mirror) when the segment is invalidated or the window
    /// layout changed; the resulting publishes land in `statusline_publishes`.
    pub fn run_statusline_rerender(&self, name: &str) -> mlua::Result<()> {
        let btv = self.btv()?;
        let statusline: Table = btv.get("statusline")?;
        let rerender: mlua::Function = statusline.get("_rerender")?;
        rerender.call::<()>(name.to_string())
    }

    /// Run the configured `btv.complete` **async** sources for generation `gen`
    /// against the snapshot `ctx` (`btv._complete_run`). The Lua wrapper debounces
    /// each source, invokes its `complete(ctx)` (the source emits via `ctx.push` and
    /// signals completion by returning / resolving its promise), and reaps a
    /// superseded run; the `push`es land back as
    /// [`CompletePush`](crate::ops::CompletePush)es and the reduced completion as a
    /// `complete_finishes` entry — both generation-stamped.
    /// The `ctx` snapshot (`{ prefix, buf, row, col }`) is passed as primitives (the
    /// server unpacks `CompleteCtx`, which `bemtvi-lua` cannot see), never live editor
    /// state. `row` / `col` are 0-based, matching the core cursor; an LSP source
    /// (Phase 4-C) translates to the protocol's coordinates. Phase 4-B.
    pub fn run_complete_run(
        &self,
        gen: u64,
        prefix: &str,
        buf: u64,
        row: usize,
        col: usize,
        manual: bool,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_complete_run")?;
        let t = self.lua.create_table()?;
        t.set("prefix", self.lua.create_string(prefix)?)?;
        t.set("buf", lua_int(buf as i64))?;
        t.set("row", lua_int(row as i64))?;
        t.set("col", lua_int(col as i64))?;
        // A manual trigger bypasses every source's `min_chars` gate (offers everything).
        t.set("manual", manual)?;
        run.call::<()>((lua_int(gen as i64), t))
    }

    /// Resolve a command-line completion request synchronously (`btv._cmdline_complete_run`):
    /// the bundled `btv.cmdline_complete` source filters its curated command catalog
    /// (merged with `btv.user_command.get()`) for the command line `line` / cursor `col`
    /// and **returns** the candidate list directly — a `{ {label, insert, doc}, … }`
    /// array. Unlike the insert-completion sources (async / streamed, for slow rg / lsp
    /// scans), the catalog filter is a microsecond table scan, so it is a single
    /// round-trip on the input path; the server fuzzy-ranks + renders the result via
    /// `Editor::open_cmdline_menu`. `col` is a 0-based char offset into `line`.
    ///
    /// For a **file argument** (`:e <Tab>`, …) the source instead *launches the file
    /// picker* (a side effect, queued like any `btv.picker.open`) and returns a
    /// sentinel table (`{ __picker = true }`) — there are no inline candidates. The
    /// server dismisses the command line and lets the queued picker open take over
    /// ([`CmdlineComplete::PickerLaunched`]).
    pub fn run_cmdline_complete(&self, line: &str, col: usize) -> mlua::Result<CmdlineComplete> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_cmdline_complete_run")?;
        let list: Table = run.call((self.lua.create_string(line)?, lua_int(col as i64)))?;
        // The source launched the file picker rather than returning candidates.
        if list.get::<Option<bool>>("__picker")? == Some(true) {
            return Ok(CmdlineComplete::PickerLaunched);
        }
        let mut out = Vec::with_capacity(list.raw_len());
        for item in list.sequence_values::<Table>() {
            let item = item?;
            let label: String = item.get("label")?;
            // `insert` defaults to the label (complete to the whole command name);
            // `doc` defaults to empty (no docs pane until Phase 3).
            let insert: String = item
                .get::<Option<String>>("insert")?
                .unwrap_or_else(|| label.clone());
            let doc: String = item.get::<Option<String>>("doc")?.unwrap_or_default();
            out.push((label, insert, doc));
        }
        Ok(CmdlineComplete::Candidates(out))
    }

    /// Drive the open `btv.ui.input` prompt's `complete` source for `line` / `col` (the
    /// `<Tab>` wildmenu trigger). Unlike [`run_cmdline_complete`], this returns
    /// nothing synchronously: the source may resolve a promise (the DAP `completions`
    /// request is a network round-trip), so the candidates arrive via
    /// `btv._prompt_complete_show` — queued in [`Shared::prompt_complete_results`] and
    /// drained by the server on a later pass. The Lua side (`btv._run_prompt_complete`)
    /// adapts a plain list or a promise uniformly through `btv.promise.resolve`.
    ///
    /// `refresh` is true when the request narrows an already-open wildmenu (an edit),
    /// false for the initial `<Tab>` — the Lua side queries the initial one immediately
    /// but coalesces refreshes through the prompt's `complete_debounce` so an async
    /// source isn't a wire round-trip per keystroke.
    ///
    /// [`run_cmdline_complete`]: Self::run_cmdline_complete
    pub fn run_prompt_complete(&self, line: &str, col: usize, refresh: bool) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_run_prompt_complete")?;
        run.call((self.lua.create_string(line)?, lua_int(col as i64), refresh))
    }

    /// Populate `btv._options_catalog` with the documented option catalog — read by the
    /// bundled `btv.cmdline_complete` source to offer option names (with docs) after
    /// `:set`, and by the prelude to derive the scope routing `vim.o` / `vim.opt` use and
    /// the tier tables `vim.go` / `vim.opt_global` read. The server calls this once at
    /// startup, before any config runs, from core's single source of
    /// truth (`bemtvi_core::options::options_catalog()`); bemtvi-lua stays decoupled
    /// from core, so the rows arrive as plain [`OptionCatalogRow`] data rather than
    /// core types. Each `rows` entry becomes a
    /// `{ name, abbrev, alias, kind, scope, global_tier, doc }` Lua table.
    pub fn set_options_catalog(&self, rows: &[OptionCatalogRow]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let list = self.lua.create_table()?;
        for (i, r) in rows.iter().enumerate() {
            let row = self.lua.create_table()?;
            row.set("name", r.name.as_str())?;
            row.set("abbrev", r.abbrev.as_deref())?;
            row.set("alias", r.alias.as_deref())?;
            row.set("kind", r.kind.as_str())?;
            row.set("scope", r.scope.as_str())?;
            row.set("global_tier", r.global_tier)?;
            row.set("doc", r.doc.as_str())?;
            list.set(i + 1, row)?;
        }
        // Through the prelude rather than a bare `btv._options_catalog = list`: the same
        // call rebuilds the scope-routing tables `vim.o` / `vim.go` read, so they are
        // derived from this catalog instead of hand-kept beside it.
        let set: mlua::Function = btv.get("_set_options_catalog")?;
        set.call(list)
    }

    /// Populate `btv._builtin_colorschemes` with the color scheme names bundled in the
    /// binary, so the `btv.cmdline_complete` source can offer them after `:colorscheme`.
    /// The runtimepath glob the completer runs (`btv.runtime_file("colors/*.lua")`)
    /// discovers user / plugin schemes, but the embedded `runtime/colors/` tree is not
    /// a real runtimepath directory, so the builtins must be handed over separately.
    /// Set once at startup from the server's `BUILTIN_COLORSCHEMES` — they are static.
    pub fn set_builtin_colorschemes(&self, names: &[String]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let list = self.lua.create_table()?;
        for (i, name) in names.iter().enumerate() {
            list.set(i + 1, name.as_str())?;
        }
        btv.set("_builtin_colorschemes", list)?;
        Ok(())
    }

    /// Populate `btv._filetypes` with the filetype names bemtvi recognizes, so the
    /// `btv.cmdline_complete` source can offer them after `:setfiletype`. Set once at
    /// startup from core's single source of truth (`bemtvi_core::known_filetypes`, the
    /// extension-detection table) — bemtvi-lua stays decoupled from core, so the names
    /// arrive as plain strings.
    pub fn set_filetypes(&self, names: &[String]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let list = self.lua.create_table()?;
        for (i, name) in names.iter().enumerate() {
            list.set(i + 1, name.as_str())?;
        }
        btv.set("_filetypes", list)?;
        Ok(())
    }

    /// Whether any `btv.decor` provider is registered — the gate the server checks
    /// before dispatching a viewport-change signal off-tick. Cheap (a `bool` read),
    /// so the common no-provider config never slices visible lines or re-enters Lua
    /// on scroll. Phase 2 of `btv.decor`.
    pub fn has_decor_providers(&self) -> bool {
        self.shared.borrow().decor_active
    }

    /// Whether a workspace plugin opted this session into capturing the window/tab
    /// layout (`btv.shada.save_layout`). The server gates session capture on it.
    pub fn session_save_layout(&self) -> bool {
        self.shared.borrow().session_save_layout
    }

    /// Seed the layout-capture opt-in from the binary, before any config runs. The
    /// `--workspace` flag uses it so a directory session captures its layout without a
    /// plugin calling `btv.shada.save_layout`; the config may still toggle it afterwards.
    pub fn set_session_save_layout(&self, on: bool) {
        self.shared.borrow_mut().session_save_layout = on;
    }

    /// Seed every spelling of the commands the editor refuses, for
    /// `btv.command_disabled`. Before any config runs.
    pub fn set_disabled_commands(&self, spellings: Vec<String>) {
        self.shared.borrow_mut().disabled_commands = spellings.into_iter().collect();
    }

    /// Take user commands only from the config and the plugins loaded at startup: one
    /// defined by any other code once startup ends is refused. Before any config runs.
    pub fn set_startup_user_commands_only(&self, on: bool) {
        self.shared.borrow_mut().startup_user_commands_only = on;
    }

    /// Seed the file the editor is locked to (`ServerInit::single_file`), which the
    /// command line's completion offers in place of browsing for others. Before any
    /// config runs.
    pub fn set_locked_file(&self, file: Option<String>) {
        self.shared.borrow_mut().locked_file = file;
    }

    /// Seed the id of the app embedding this editor, which `btv.host.name()` reports
    /// and `btv.host.send` needs. Before any config runs, so a config can branch on it.
    pub fn set_host(&self, host: Option<String>) {
        self.shared.borrow_mut().host = host;
    }

    /// Seed the shada namespace + workspace root surfaced to Lua (`btv.shada.namespace()` /
    /// `btv.workspace.dir()` / `btv.workspace.active()`), before any config runs. The binary
    /// fills these from the CLI for a local session and from the daemon's cwd for a remote
    /// one — a runtime value precisely because a daemon session can't know the remote dir
    /// until after it connects (so env-stamping in the binary wouldn't see it).
    pub fn set_workspace_identity(&self, namespace: Option<String>, workspace_dir: Option<String>) {
        let mut s = self.shared.borrow_mut();
        s.shada_namespace = namespace;
        s.workspace_dir = workspace_dir;
    }

    /// Harvest the opted-in plugins' isolated shada data as `(namespace, [(key,
    /// value)…])` tuples for the server to fold into the [`PersistState`] it flushes.
    /// Plain tuples (not `bemtvi-core` types) since this crate doesn't depend on the
    /// core — the edit-host maps them to `PluginNamespace` / `PluginEntry`.
    pub fn plugin_shada_export(&self) -> Vec<(String, Vec<(String, String)>)> {
        self.shared
            .borrow()
            .plugin_shada
            .iter()
            .map(|(ns, kv)| {
                (
                    ns.clone(),
                    kv.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                )
            })
            .collect()
    }

    /// Seed the plugin shada map from a loaded store, **replacing** the live map
    /// (the boot-time load, before any plugin has written this session). The server
    /// hands the [`PersistState`]'s plugin data back as the same tuples
    /// [`plugin_shada_export`](Self::plugin_shada_export) produced.
    pub fn plugin_shada_seed(&self, data: Vec<(String, Vec<(String, String)>)>) {
        let mut shared = self.shared.borrow_mut();
        shared.plugin_shada.clear();
        for (ns, entries) in data {
            let map = shared.plugin_shada.entry(ns).or_default();
            for (k, v) in entries {
                map.insert(k, v);
            }
        }
    }

    /// Merge a re-read store's plugin data into the live map (`:rshada[!]`). With
    /// `replace` a stored value overwrites a conflicting live key; otherwise it only
    /// fills a key the running session hasn't set — mirroring how `apply_persist`
    /// treats the editor's own state.
    pub fn plugin_shada_merge(&self, data: Vec<(String, Vec<(String, String)>)>, replace: bool) {
        let mut shared = self.shared.borrow_mut();
        for (ns, entries) in data {
            let map = shared.plugin_shada.entry(ns).or_default();
            for (k, v) in entries {
                if replace {
                    map.insert(k, v);
                } else {
                    map.entry(k).or_insert(v);
                }
            }
        }
    }

    /// Whether any `btv.on_key_pending` listener has been registered
    /// (`btv._key_pending_register`). The server gates the pending-key signal on this:
    /// while unset it never computes continuations or re-enters Lua.
    pub fn has_key_pending_listeners(&self) -> bool {
        self.shared.borrow().key_pending_active
    }

    /// Fire the **`KeyPending`** event into Lua (`btv._key_pending_dispatch`). The
    /// server calls this only when the pending key-context *changed* (a mapped prefix
    /// grew or cleared). The payload is `{ mode, keys, continuations, label }` where
    /// each continuation is `{ key, desc, kind = "map"|"group" }`; a *cleared* context
    /// is `keys = ""` with no continuations, which a which-key popup treats as
    /// "close". `label` is set (and `continuations` empty) for a **source B** built-in
    /// pending state — find-char, marks, registers — whose continuation set is open;
    /// sources A/C leave it `nil`.
    pub fn run_key_pending(
        &self,
        mode: &str,
        keys: &str,
        continuations: &[(&str, Option<&str>, &str, bool)],
        label: Option<&str>,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_key_pending_dispatch")?;
        let ctx = self.lua.create_table()?;
        ctx.set("mode", self.lua.create_string(mode)?)?;
        ctx.set("keys", self.lua.create_string(keys)?)?;
        // Source-B built-in states carry a label; sources A/C leave it nil.
        match label {
            Some(l) => ctx.set("label", self.lua.create_string(l)?)?,
            None => ctx.set("label", mlua::Value::Nil)?,
        }
        let arr = self.lua.create_table()?;
        for (i, (key, desc, kind, available)) in continuations.iter().enumerate() {
            let cont = self.lua.create_table()?;
            cont.set("key", self.lua.create_string(key)?)?;
            match desc {
                Some(d) => cont.set("desc", self.lua.create_string(d)?)?,
                None => cont.set("desc", mlua::Value::Nil)?,
            }
            cont.set("kind", self.lua.create_string(kind)?)?;
            // `available = false` marks a continuation that is no longer reachable in
            // this state — a mapped `g`-prefix continuation surfaced *after* the leader
            // timeout committed `g` to the built-in grammar (the maps need a faster
            // sequence to fire). which-key keeps it visible but dimmed / cued.
            cont.set("available", *available)?;
            arr.set(i + 1, cont)?;
        }
        ctx.set("continuations", arr)?;
        run.call::<()>(ctx)
    }

    /// Treesitter query matches as the Lua shape `btv.treesitter.query` and a decor
    /// provider's `ctx.query` share: `{ { pattern, captures = { name = { node, ... } } } }`
    /// with each node `{ row, col, end_row, end_col, kind = "..." }` (0-based rows, byte
    /// columns, the end exclusive; `pattern` 1-based).
    fn query_matches_to_lua(
        &self,
        matches: Vec<bemtvi_core::QueryMatch>,
    ) -> mlua::Result<mlua::Table> {
        let arr = self.lua.create_table()?;
        for (i, m) in matches.into_iter().enumerate() {
            let entry = self.lua.create_table()?;
            entry.set("pattern", m.pattern + 1)?;
            let captures = self.lua.create_table()?;
            for cap in m.captures {
                let nodes = match captures.get::<Option<mlua::Table>>(cap.name.as_str())? {
                    Some(nodes) => nodes,
                    None => {
                        let nodes = self.lua.create_table()?;
                        captures.set(cap.name.as_str(), nodes.clone())?;
                        nodes
                    }
                };
                let node = self.lua.create_table()?;
                node.set(1, cap.start.0)?;
                node.set(2, cap.start.1)?;
                node.set(3, cap.end.0)?;
                node.set(4, cap.end.1)?;
                node.set("kind", cap.kind)?;
                nodes.push(node)?;
            }
            entry.set("captures", captures)?;
            arr.set(i + 1, entry)?;
        }
        Ok(arr)
    }

    /// The treesitter queries the decor providers matching this buffer declared
    /// (`query = ...` on `btv.decor.provider`), as `(provider name, query)` pairs —
    /// asked before [`run_decor_dispatch`](Self::run_decor_dispatch) so the server runs
    /// only the queries of the providers that will actually be called. The provider's
    /// `bufs` filter stays in Lua (`btv._decor_queries`), its one home.
    pub fn decor_queries(
        &self,
        win: u64,
        buf: u64,
        filetype: &str,
        buftype: &str,
    ) -> mlua::Result<Vec<(String, String)>> {
        let btv = self.btv()?;
        let wanted: mlua::Function = btv.get("_decor_queries")?;
        let ctx = self.lua.create_table()?;
        ctx.set("win", lua_int(win as i64))?;
        ctx.set("buf", lua_int(buf as i64))?;
        ctx.set("filetype", self.lua.create_string(filetype)?)?;
        ctx.set("buftype", self.lua.create_string(buftype)?)?;
        let list: mlua::Table = wanted.call(ctx)?;
        let mut out = Vec::new();
        for pair in list.sequence_values::<mlua::Table>() {
            let pair = pair?;
            out.push((pair.get::<String>(1)?, pair.get::<String>(2)?));
        }
        Ok(out)
    }

    /// Dispatch the registered `btv.decor` providers for a window whose visible range
    /// changed (`btv._decor_dispatch`). The server stamps the viewport `generation` in
    /// core and passes a snapshot — `win`/`buf` handles, the 0-based inclusive
    /// `top`/`bot` rows, the buffer `filetype` and `buftype` (for the provider's `bufs`
    /// filter), and `lines` (exactly the visible slice) — never live editor state. Each matching
    /// provider's `on_range(ctx, publish)` runs; the marks it publishes carry
    /// `ctx.gen` so a viewport the user scrolled past is dropped at apply time
    /// (Phase 3). Phase 2.
    #[allow(clippy::too_many_arguments)]
    pub fn run_decor_dispatch(
        &self,
        win: u64,
        buf: u64,
        top: usize,
        bot: usize,
        generation: u64,
        (width, wrap, showbreak): (usize, bool, &str),
        filetype: &str,
        buftype: &str,
        lines: &[String],
        queries: Vec<(String, DecorQueryResult)>,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_decor_dispatch")?;
        let ctx = self.lua.create_table()?;
        ctx.set("win", lua_int(win as i64))?;
        ctx.set("buf", lua_int(buf as i64))?;
        ctx.set("top", lua_int(top as i64))?;
        ctx.set("bot", lua_int(bot as i64))?;
        ctx.set("gen", lua_int(generation as i64))?;
        ctx.set("width", lua_int(width as i64))?;
        ctx.set("wrap", wrap)?;
        ctx.set("showbreak", self.lua.create_string(showbreak)?)?;
        ctx.set("filetype", self.lua.create_string(filetype)?)?;
        ctx.set("buftype", self.lua.create_string(buftype)?)?;
        let arr = self.lua.create_table()?;
        for (i, line) in lines.iter().enumerate() {
            arr.set(i + 1, self.lua.create_string(line)?)?;
        }
        ctx.set("lines", arr)?;
        // Each querying provider's answer, by provider name: `btv._decor_dispatch`
        // hands each provider its own as `ctx.query`.
        let answers = self.lua.create_table()?;
        for (name, result) in queries {
            let answer = self.lua.create_table()?;
            match result {
                Ok(matches) => answer.set("matches", self.query_matches_to_lua(matches)?)?,
                Err(e) => {
                    answer.set("error", self.lua.create_string(e.to_string())?)?;
                    answer.set("pending", e.is_pending())?;
                    answer.set("compile", matches!(e, bemtvi_core::QueryError::Compile(_)))?;
                }
            }
            answers.set(name, answer)?;
        }
        ctx.set("_queries", answers)?;
        run.call::<()>(ctx)
    }

    /// Ask the plugin source that produced resolve-handle `id` to resolve its lazy
    /// docs (`btv._complete_resolve`). The wrapper looks up the stored
    /// `(source.resolve, item)`, invokes `resolve(item, respond)`, and `respond`
    /// queues the docs back as a [`complete_resolve_dones`](Shared::complete_resolve_dones)
    /// entry the server folds into its sidebar cache. A no-op for an unknown / stale
    /// id. Phase 4-E.
    pub fn run_complete_resolve(&self, id: u64) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_complete_resolve")?;
        run.call::<()>(lua_int(id as i64))
    }

    /// Run a plugin completion row's `on_accept` callback (P4): the server delegated
    /// this row's accept (`btv._complete_run_accept`). The wrapper looks up the stored
    /// `(on_accept, item)` for `id` and calls it with the item and a `ctx` carrying the
    /// buffer and the trigger RANGE `(start_row, start_col)..(end_row, end_col)` to
    /// replace (0-based, byte columns). The callback owns the edit; any buffer ops it
    /// queues drain in the server's enclosing fixpoint. A no-op for an unknown / stale id.
    #[allow(clippy::too_many_arguments)] // positional range; mirrors the on_bytes tuple shape
    pub fn run_complete_accept(
        &self,
        id: u64,
        buf: u64,
        start_row: u64,
        start_col: u64,
        end_row: u64,
        end_col: u64,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_complete_run_accept")?;
        run.call::<()>((
            lua_int(id as i64),
            lua_int(buf as i64),
            lua_int(start_row as i64),
            lua_int(start_col as i64),
            lua_int(end_row as i64),
            lua_int(end_col as i64),
        ))
    }

    /// Deliver the picker's outcome to the active source: the chosen item's
    /// **`key`** (the 1-based wrapper index — `Some`) confirms, `nil` (`None`)
    /// cancels (`btv._picker_result`). The wrapper resolves `key` to the original
    /// item and calls the source's `confirm(item)`, then clears the active picker.
    /// `mode` is the confirm gesture's open mode — `"current"` (open in the focused
    /// window) or `"tab"` (the default `<C-t>` ⇒ a new tab) — forwarded to the
    /// source's `confirm(item, mode)`. `resume_keys` are the item keys of the resume
    /// snapshot's window (empty when the picker isn't resumable) — `btv._picker_result`
    /// keeps only those item tables on `btv.picker._last` so `confirm` works after a
    /// resume while bounding retained memory to the window.
    pub fn run_picker_result(
        &self,
        key: Option<usize>,
        mode: &str,
        resume_keys: &[usize],
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_picker_result")?;
        let arg = match key {
            Some(k) => mlua::Value::Integer(lua_int(k as i64)),
            None => mlua::Value::Nil,
        };
        run.call::<()>((arg, mode, self.resume_keys_seq(resume_keys)?))
    }

    /// Cancel the active picker because another widget replaced its menu: the same
    /// `btv._picker_result(nil)` an `<Esc>` delivers, minus the resume snapshot (the
    /// core captured none, so the previous resumable picker is kept).
    pub fn run_picker_cancel(&self) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_picker_result")?;
        run.call::<()>((mlua::Value::Nil, "current", mlua::Value::Nil))
    }

    /// Deliver the picker's "send these results to a list" outcome: the matched item
    /// `keys` (in display order) and the live `query` go to `btv._picker_send`, which
    /// maps the keys back to the source item tables and builds a named list keyed
    /// `<picker>:<query>`. The bulk-result sibling of [`Self::run_picker_result`].
    /// `resume_keys` retains the snapshot window's item tables for `btv.picker.resume()`
    /// (see there).
    pub fn run_picker_send(
        &self,
        keys: Vec<usize>,
        query: &str,
        resume_keys: &[usize],
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_picker_send")?;
        let arg = self
            .lua
            .create_sequence_from(keys.into_iter().map(|k| lua_int(k as i64)))?;
        run.call::<()>((arg, self.resume_keys_seq(resume_keys)?, query))
    }

    /// The resume snapshot window's item keys as a Lua sequence (or `nil` when empty —
    /// a non-resumable close), handed to `btv._picker_result`/`_send` to trim the
    /// retained item tables to the window.
    fn resume_keys_seq(&self, keys: &[usize]) -> mlua::Result<mlua::Value> {
        if keys.is_empty() {
            return Ok(mlua::Value::Nil);
        }
        Ok(mlua::Value::Table(self.lua.create_sequence_from(
            keys.iter().map(|&k| lua_int(k as i64)),
        )?))
    }

    /// Dispatch an LSP code-action `command` (Phase 8): runs
    /// `btv.lsp._dispatch_command(client_id, command)`, which routes to a
    /// client-side `vim.lsp.commands[name]` handler when registered, else issues a
    /// `workspace/executeCommand` to the client's server. `command` is the LSP
    /// `Command` (`{ title, command, arguments }`) as JSON. Errors are returned for
    /// the server to surface.
    pub fn run_lsp_command(&self, client_id: u64, command: &serde_json::Value) -> mlua::Result<()> {
        let lsp: Table = self.btv()?.get("lsp")?;
        let dispatch: mlua::Function = lsp.get("_dispatch_command")?;
        let cmd = json_to_lua(&self.lua, command)?;
        dispatch.call((client_id, cmd))
    }

    /// Ask the user about a workspace edit's `changeAnnotations` (the ones marked
    /// `needsConfirmation`): runs `btv.lsp._confirm_edit(group, groups)`, which chains
    /// an `btv.ui.confirm` per group and answers with `btv._lsp_edit_decision(group,
    /// accepted)`. `groups` is a JSON array of `{ label, description, ids }` — one
    /// entry per distinct annotation *label* (`groupsOnLabel`), each carrying the
    /// annotation ids it speaks for. Errors are returned for the server to surface;
    /// it then treats the edit as declined rather than leave it parked forever.
    pub fn run_lsp_confirm_edit(&self, group: u64, groups: &serde_json::Value) -> mlua::Result<()> {
        let lsp: Table = self.btv()?.get("lsp")?;
        let confirm: mlua::Function = lsp.get("_confirm_edit")?;
        let payload = json_to_lua(&self.lua, groups)?;
        confirm.call((group, payload))
    }

    /// Run the deferred callback registered under `id` (the `run_keymap` analogue
    /// for the async runtime). Invokes `btv._run_cb(id, keep, …)`; with `keep ==
    /// false` the registry entry is dropped after firing (one-shot), so
    /// `vim.schedule` / `vim.defer_fn` / `vim.system` `on_exit` never leak. A
    /// repeating timer passes `keep == true` to retain its function across fires.
    /// `args` are forwarded to the Lua callback as its arguments. Effects the
    /// callback queues land in [`Shared`] and drain through the server's
    /// `apply_lua_effects`; a throwing callback returns its error for the server to
    /// surface (it isolates one callback, never aborting the drain).
    pub fn run_callback(&self, id: u64, keep: bool, args: CallbackArgs) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_run_cb")?;
        match args {
            CallbackArgs::None => run.call::<()>((id, keep)),
            CallbackArgs::Process {
                code,
                stdout,
                stderr,
            } => {
                let result = self.lua.create_table()?;
                result.set("code", code)?;
                result.set("stdout", self.lua.create_string(&stdout)?)?;
                result.set("stderr", self.lua.create_string(&stderr)?)?;
                run.call::<()>((id, keep, result))
            }
            CallbackArgs::LspReply { err, result } => {
                // `handler(err, result)`: a string-or-nil error and the JSON
                // result (nil when `err` is set), matching neovim's handler shape.
                let err = match err {
                    Some(msg) => mlua::Value::String(self.lua.create_string(&msg)?),
                    None => mlua::Value::Nil,
                };
                let result = json_to_lua(&self.lua, &result)?;
                run.call::<()>((id, keep, err, result))
            }
            CallbackArgs::FsResult { result } => {
                // `btv.fs.*` settle: fire `btv._run_cb(id, false, err, value)`. On reject
                // `err` is the `{ code, message }` table (value nil); on resolve `err`
                // is nil and `value` the marshalled Lua value. The typed-result → Lua
                // conversion happens here once, so it is identical for the native actor
                // and the wasm daemon leg.
                match result {
                    Ok(value) => {
                        let value = fs_value_to_lua(&self.lua, value)?;
                        run.call::<()>((id, keep, mlua::Value::Nil, value))
                    }
                    Err(e) => {
                        let err = self.lua.create_table()?;
                        err.set("code", e.code)?;
                        err.set("message", e.message)?;
                        run.call::<()>((id, keep, mlua::Value::Table(err), mlua::Value::Nil))
                    }
                }
            }
            CallbackArgs::GitResult { result } => {
                // `btv.git.*` settle: fire `btv._run_cb(id, false, err, value)` — the git
                // twin of the `FsResult` arm. On reject `err` is the `{ code, message }`
                // table (value nil); on resolve `err` is nil and `value` the marshalled
                // Lua value. Marshalling happens here once, identical for the native
                // actor and the daemon `git_op` leg.
                match result {
                    Ok(value) => {
                        let value = git_value_to_lua(&self.lua, value)?;
                        run.call::<()>((id, keep, mlua::Value::Nil, value))
                    }
                    Err(e) => {
                        let err = self.lua.create_table()?;
                        err.set("code", e.code)?;
                        err.set("message", e.message)?;
                        run.call::<()>((id, keep, mlua::Value::Table(err), mlua::Value::Nil))
                    }
                }
            }
            CallbackArgs::ClipboardResult { result } => {
                // `btv.clipboard.read` / `write` settle: `(id, keep, err, value)`, `err` the
                // `{ message }` table on a failure, else nil with the text (a read) or nil.
                match result {
                    Ok(text) => {
                        let value = match text {
                            Some(t) => mlua::Value::String(self.lua.create_string(&t)?),
                            None => mlua::Value::Nil,
                        };
                        run.call::<()>((id, keep, mlua::Value::Nil, value))
                    }
                    Err(message) => {
                        let err = self.lua.create_table()?;
                        err.set("message", message)?;
                        run.call::<()>((id, keep, err, mlua::Value::Nil))
                    }
                }
            }
            CallbackArgs::HttpResult { result } => {
                // `btv.http.fetch` settle: fire `btv._run_cb(id, false, err, response)`. On a
                // transport failure `err` is the `{ message }` table (response nil); on
                // success `err` is nil and `response` the marshalled `{ status, ok,
                // statusText, headers, body }` table. A non-2xx status is a *success* here
                // (fetch semantics) — the `ok` flag carries it; only a network/transport
                // failure rejects.
                match result {
                    Ok(resp) => {
                        let response = self.lua.create_table()?;
                        response.set("status", resp.status)?;
                        response.set("ok", (200..300).contains(&resp.status))?;
                        response.set("statusText", resp.status_text)?;
                        // Headers as a `{ [name] = value }` map (lowercased names), plus a
                        // parallel ordered list under a hidden key so repeated headers and
                        // order survive if a caller wants them.
                        let headers = self.lua.create_table()?;
                        for (name, value) in &resp.headers {
                            headers.set(name.as_str(), value.as_str())?;
                        }
                        response.set("headers", headers)?;
                        response.set("body", self.lua.create_string(&resp.body)?)?;
                        run.call::<()>((id, keep, mlua::Value::Nil, response))
                    }
                    Err(e) => {
                        let err = self.lua.create_table()?;
                        err.set("message", e.message)?;
                        run.call::<()>((id, keep, mlua::Value::Table(err), mlua::Value::Nil))
                    }
                }
            }
            CallbackArgs::HttpMountResult { result } => {
                // `btv.http.mount` settle: fire `btv._run_cb(id, false, err, origin)`. Unlike
                // the fetch twin there is no "resolved failure" case — a mount either
                // published (and carries the bound origin, e.g. "http://127.0.0.1:53124")
                // or it didn't (a taken port, a duplicate name), which rejects loud.
                match result {
                    Ok(origin) => {
                        let origin = self.lua.create_string(&origin)?;
                        run.call::<()>((id, keep, mlua::Value::Nil, origin))
                    }
                    Err(e) => {
                        let err = self.lua.create_table()?;
                        err.set("message", e.message)?;
                        run.call::<()>((id, keep, mlua::Value::Table(err), mlua::Value::Nil))
                    }
                }
            }
            CallbackArgs::TsHighlight { spans, line_bg } => {
                // `btv.treesitter.highlight` settle: fire `btv._run_cb(id, false, nil,
                // spans)` with an array of `{ line, col_start, col_end, group }` tables
                // (0-based line, byte columns). Resolve-only — an ungrammar'd snippet
                // settles with an empty array, so the caller just paints nothing.
                let arr = self.lua.create_table()?;
                for (i, (line, start, end, group)) in spans.into_iter().enumerate() {
                    let t = self.lua.create_table()?;
                    t.set("line", line)?;
                    t.set("col_start", start)?;
                    t.set("col_end", end)?;
                    t.set("group", self.lua.create_string(&group)?)?;
                    arr.set(i + 1, t)?;
                }
                // The full-line backgrounds ride as a field beside the array part, so a
                // caller iterating the spans with `ipairs` reads them as before.
                arr.set("line_bg", self.lua.create_sequence_from(line_bg)?)?;
                run.call::<()>((id, keep, mlua::Value::Nil, mlua::Value::Table(arr)))
            }
            CallbackArgs::TsInstalled { result } => match result {
                Ok(langs) => {
                    let arr = self.lua.create_sequence_from(langs)?;
                    run.call::<()>((id, keep, mlua::Value::Nil, mlua::Value::Table(arr)))
                }
                Err(e) => run.call::<()>((id, keep, self.lua.create_string(&e)?)),
            },
            CallbackArgs::TsQuery { result } => match result {
                Ok((tick, matches)) => {
                    let res = self.lua.create_table()?;
                    res.set("tick", tick)?;
                    res.set("matches", self.query_matches_to_lua(matches)?)?;
                    run.call::<()>((id, keep, mlua::Value::Nil, mlua::Value::Table(res)))
                }
                Err(e) => run.call::<()>((id, keep, self.lua.create_string(&e)?)),
            },
        }
    }

    /// Fire a `'statusline'` `%@handler@…%X` click region's callback
    /// (`btv._statusline_click`) with neovim's click arguments. `handler` is the raw
    /// `v:lua.…` reference from the format; the Lua side resolves it to a function
    /// and calls it (erroring loud if it isn't a callable `v:lua` reference). `button`
    /// is the mouse button ("l"/"r"/"m"); `modifiers` the active modifier string
    /// ("s"/"c"/"a"). Effects the callback queues land in [`Shared`] for the server's
    /// `apply_lua_effects` to drain. A throwing handler returns its error for the
    /// server to surface.
    pub fn run_statusline_click(
        &self,
        handler: &str,
        minwid: u32,
        clicks: u8,
        button: char,
        modifiers: &str,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_statusline_click")?;
        run.call::<()>((
            handler.to_string(),
            lua_int(minwid as i64),
            lua_int(clicks as i64),
            button.to_string(),
            modifiers.to_string(),
        ))
    }

    /// Fire a streaming child's `on_stdout` callback with the latest batch of
    /// stdout `lines` (`btv._run_stdout(id, lines)`). Persistent (not a one-shot):
    /// fires once per [`LoopEvent::ProcessStdout`](crate) until the child exits,
    /// which clears the registry entry. A no-op when no `on_stdout` is registered.
    pub fn run_process_stdout(&self, id: u64, lines: Vec<String>) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_run_stdout")?;
        let table = self.lua.create_sequence_from(lines)?;
        run.call::<()>((id, table))
    }

    /// Deliver a raw output chunk from a duplex `btv.process` child to its persistent
    /// receiver (`btv._proc_recv(id, data, is_stderr)`). `data` is handed over as a
    /// binary-safe Lua string (un-split, un-decoded — the Lua side owns the framing),
    /// `stderr` selects the stream. Persistent until [`run_process_exit`] fires. A
    /// no-op when no handler is registered under `id`.
    ///
    /// [`run_process_exit`]: LuaRuntime::run_process_exit
    pub fn run_process_recv(&self, id: u64, data: Vec<u8>, stderr: bool) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_proc_recv")?;
        let data = self.lua.create_string(&data)?;
        run.call::<()>((id, data, stderr))
    }

    /// Fire a duplex `btv.process` child's exit (`btv._proc_exit(id, code)`), then drop
    /// its handler registry entry (a one-shot — the handle is dead afterwards).
    pub fn run_process_exit(&self, id: u64, code: i32) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_proc_exit")?;
        run.call::<()>((id, code))
    }

    /// Fire an `btv.socket` connection's `on_connect` (`btv._sock_connected(id)`), once
    /// the TCP connection is established.
    pub fn run_socket_connected(&self, id: u64) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_sock_connected")?;
        run.call::<()>(id)
    }

    /// Deliver a raw byte chunk from an `btv.socket` connection to its `on_data`
    /// receiver (`btv._sock_data(id, data)`), as a binary-safe Lua string. Persistent
    /// until [`run_socket_closed`] fires.
    ///
    /// [`run_socket_closed`]: LuaRuntime::run_socket_closed
    pub fn run_socket_data(&self, id: u64, data: Vec<u8>) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_sock_data")?;
        let data = self.lua.create_string(&data)?;
        run.call::<()>((id, data))
    }

    /// Fire an `btv.socket` connection's close (`btv._sock_closed(id, err)`) — `err` is
    /// a string when the connection failed / errored, nil on a clean close. One-shot.
    pub fn run_socket_closed(&self, id: u64, error: Option<String>) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_sock_closed")?;
        let err = match error {
            Some(msg) => mlua::Value::String(self.lua.create_string(&msg)?),
            None => mlua::Value::Nil,
        };
        run.call::<()>((id, err))
    }

    /// Deliver an inbound request to a mount's `on_request`
    /// (`btv._http_request(id, req_id, req)`), where `req` is the marshalled
    /// `{ name, method, path, raw_path, query, headers, body }` table. Persistent — a
    /// mount serves until `:close()`, so this fires once per request, unlike the one-shot
    /// `btv._run_cb` a fetch settles through.
    ///
    /// `req_id` is what the handler's `respond` closure carries back
    /// ([`LoopOp::HttpRespond`](crate::LoopOp::HttpRespond)); the Lua side tracks it as an
    /// open slot so a double-`respond` (or one after a timeout) can notify loud instead of
    /// vanishing.
    pub fn run_http_server_request(
        &self,
        id: u64,
        req_id: u64,
        request: HttpServerRequest,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_http_request")?;
        let req = self.lua.create_table()?;
        req.set("name", request.name)?;
        req.set("method", request.method)?;
        req.set("path", request.path)?;
        req.set("raw_path", request.raw_path)?;
        // Query params and headers as `{ [name] = value }` maps — the shape a handler
        // actually reads (`req.query.v`, `req.headers["content-type"]`). A repeated name
        // keeps the last value, matching how `fetch`'s own `Headers` collapses them.
        let query = self.lua.create_table()?;
        for (name, value) in &request.query {
            query.set(name.as_str(), value.as_str())?;
        }
        req.set("query", query)?;
        let headers = self.lua.create_table()?;
        for (name, value) in &request.headers {
            headers.set(name.as_str(), value.as_str())?;
        }
        req.set("headers", headers)?;
        // Binary-safe: a POST of an image is a Lua string of raw bytes, not UTF-8.
        req.set("body", self.lua.create_string(&request.body)?)?;
        run.call::<()>((id, req_id, req))
    }

    /// Tell the Lua side the mount listener moved to a new origin
    /// (`btv._http_rebound(origin)`) after an `'httphost'` / `'httpport'` write. Every mount
    /// is still mounted — only the origin changed — so this updates the one place
    /// `Mount:origin()` reads and every live mount's `:url()` follows at once.
    pub fn run_http_rebound(&self, origin: &str) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_http_rebound")?;
        run.call::<()>(origin)
    }

    /// Fire a `btv.fs.watch` stream's pump (`btv._run_fs_watch(id, ev, err)`): an `ev`
    /// table `{ kind, paths }` on a change, or `err` (a string) when the watch failed
    /// to arm / a backend error ended it. Persistent until the stream is `:stop()`ed
    /// (which drops the registry entry); a no-op when the id isn't registered. The
    /// `kind`/`paths` are already coalesced (the actor's 10 ms window).
    pub fn run_fs_watch_event(
        &self,
        id: u64,
        error: Option<String>,
        kind: Option<&str>,
        paths: Vec<std::path::PathBuf>,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_run_fs_watch")?;
        match error {
            Some(msg) => {
                let err = mlua::Value::String(self.lua.create_string(&msg)?);
                run.call::<()>((id, mlua::Value::Nil, err))
            }
            None => {
                let ev = self.lua.create_table()?;
                ev.set("kind", kind)?;
                let plist = self.lua.create_table()?;
                for p in paths {
                    plist.push(p.to_string_lossy().into_owned())?;
                }
                ev.set("paths", plist)?;
                run.call::<()>((id, mlua::Value::Table(ev), mlua::Value::Nil))
            }
        }
    }

    /// Drive the `:make` / `:grep` async producer (`btv._qf_make`): spawn `cmd` (a
    /// shell command line — the server has already expanded `'makeprg'`/`'grepprg'`
    /// and appended the `2>&1` stderr merge) and, on exit, parse its combined output
    /// against `efm` into the quickfix list, then open the window / jump to the first
    /// error per `open` / `jump`. The spawn rides the same job machinery as
    /// `btv.run`/`btv.run_stream`; the caller drains the resulting effects.
    pub fn run_qf_make(
        &self,
        cmd: &str,
        efm: &str,
        title: &str,
        open: bool,
        jump: bool,
        loclist_win: Option<u64>,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_qf_make")?;
        run.call::<()>((cmd, efm, title, open, jump, loclist_win))
    }

    /// Record the OS pid of a spawned child (`btv.run` / `btv.run_stream`, keyed by
    /// its callback `id`) so `stream:pid()` resolves it. Delivered by the event-loop
    /// actor shortly after the spawn — the pid can't be known synchronously on the
    /// single-threaded runtime, so `stream:pid()` reads `nil` until this lands.
    pub fn set_process_pid(&self, id: u64, pid: Option<u32>) -> mlua::Result<()> {
        let btv = self.btv()?;
        let set: mlua::Function = btv.get("_set_proc_pid")?;
        set.call((id, pid))
    }

    /// Install view buffer `bufnr`'s buffer-local default activation maps (`<CR>` →
    /// `on_select`, and the double-click when view `view` has an `on_select`) by calling the prelude `btv._install_view_keymaps`. The server
    /// calls this right after [`Editor::create_view`](bemtvi_core::Editor) mints the
    /// backing buffer — the bufnr is known synchronously in core, so the map exists
    /// before the user can reach the view (no dependence on the next-tick mirror or on
    /// the view ever becoming the current buffer for a `FileType` event).
    pub fn install_view_keymaps(&self, bufnr: u64, view: u64) -> mlua::Result<()> {
        let btv = self.btv()?;
        let f: mlua::Function = btv.get("_install_view_keymaps")?;
        f.call::<()>((bufnr, view))?;
        Ok(())
    }

    /// Fire view `id`'s `on_select` callback (`btv._view_select`) for its cursor at
    /// `line` (0-based, passed to Lua 1-based). A no-op when the view has no handler.
    /// Errors (a throwing handler) are returned for the server to surface. Called
    /// when the user hits `<CR>` on a focused `btv.view` buffer.
    pub fn run_view_select(&self, id: u64, line: usize) -> mlua::Result<()> {
        let btv = self.btv()?;
        let f: Option<mlua::Function> = btv.get("_view_select")?;
        if let Some(f) = f {
            f.call::<()>((id, lua_int(line as i64 + 1)))?;
        }
        Ok(())
    }

    /// Fire view `id`'s `on_close` callback (`btv._view_closed`). A no-op when the view
    /// has no handler. Errors (a throwing handler) are returned for the server to
    /// surface. Called when the user closes a focused `btv.view` window (`:q` / `:close`).
    pub fn run_view_closed(&self, id: u64) -> mlua::Result<()> {
        let btv = self.btv()?;
        let f: Option<mlua::Function> = btv.get("_view_closed")?;
        if let Some(f) = f {
            f.call::<()>(id)?;
        }
        Ok(())
    }

    /// Refresh the `btv.view` Rust→Lua mirror: `btv._view_buf[id]` (the backing
    /// buffer number, the extmark / read target), `btv._view_line[id]` (the view
    /// window's 1-based cursor line), and `btv._view_win[id]` (the window showing the
    /// view, the `ctx.wo` target; absent when unmounted) for every live view. Pushed
    /// each tick before Lua runs (like the buffer mirror), so a view's `:set_decor` /
    /// `:line()` / `:winid()` read against the current state without a server round-trip.
    pub fn set_view_mirror(&self, views: &[(u64, u64, u64, u64)]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let bufs = self.lua.create_table()?;
        let lines = self.lua.create_table()?;
        let wins = self.lua.create_table()?;
        for &(id, buf, line, win) in views {
            bufs.set(id, buf)?;
            lines.set(id, line)?;
            if win != 0 {
                wins.set(id, win)?; // unmounted views (win == 0) stay absent → winid() is nil
            }
        }
        btv.set("_view_buf", bufs)?;
        btv.set("_view_line", lines)?;
        btv.set("_view_win", wins)?;
        Ok(())
    }

    /// Refresh `btv._view_pending` — the persisted plugin views a session restore reserved
    /// a slot for but that no plugin has adopted yet. Each entry is a `{ namespace, id,
    /// win }` table (the owning plugin namespace, the plugin-chosen persist id, and the
    /// reserved window). `btv.view.pending_restores()` reads it, and the `on_restore`
    /// dispatch (Phase 2) drains it. Usually empty, so cheap.
    pub fn set_view_pending(&self, pending: &[(String, String, u64)]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let arr = self.lua.create_table()?;
        for (i, (namespace, id, win)) in pending.iter().enumerate() {
            let e = self.lua.create_table()?;
            e.set("namespace", namespace.clone())?;
            e.set("id", id.clone())?;
            e.set("win", *win)?;
            arr.set(i + 1, e)?;
        }
        btv.set("_view_pending", arr)?;
        Ok(())
    }

    /// The current `btv._keymaps_version`, bumped by every `vim.keymap.set`/`del`.
    /// The server reads it once per input batch and rebuilds its tries only when
    /// it advanced — so per keystroke it walks the cached trie, never the bridge.
    /// `0` on any error (a malformed VM simply yields no mappings).
    pub fn keymaps_version(&self) -> u64 {
        self.read_keymaps_version().unwrap_or(0)
    }

    fn read_keymaps_version(&self) -> mlua::Result<u64> {
        let btv = self.btv()?;
        Ok(btv.get::<Option<u64>>("_keymaps_version")?.unwrap_or(0))
    }

    /// The current `btv._au_version`, bumped by every autocmd register / delete /
    /// clear. The server reads it once per input batch and refreshes its cached set
    /// of registered event names ([`Self::autocmd_event_set`]) only when it advanced,
    /// so the per-key lifecycle diff gates high-frequency events (`CursorMoved` /
    /// `TextChanged`) on a cheap local set rather than re-entering Lua. `0` on any
    /// error (a malformed VM simply registers no autocmds).
    pub fn autocmd_version(&self) -> u64 {
        self.read_autocmd_version().unwrap_or(0)
    }

    fn read_autocmd_version(&self) -> mlua::Result<u64> {
        let btv = self.btv()?;
        Ok(btv.get::<Option<u64>>("_au_version")?.unwrap_or(0))
    }

    /// The distinct event names any registered autocmd currently listens for
    /// (`btv._au_event_set`). The server caches this — refreshed only when
    /// [`Self::autocmd_version`] advances — so it can skip computing / firing an event
    /// nothing wants. An empty vec on any error (no gating ⇒ events simply never fire,
    /// the safe degradation).
    pub fn autocmd_event_set(&self) -> Vec<String> {
        self.read_autocmd_event_set().unwrap_or_default()
    }

    fn read_autocmd_event_set(&self) -> mlua::Result<Vec<String>> {
        let btv = self.btv()?;
        let f: mlua::Function = btv.get("_au_event_set")?;
        f.call(())
    }

    /// Pull `btv._keymaps` across the bridge as a list of [`RawKeymap`]s for the
    /// server to compile into per-mode tries. A read error yields an empty
    /// snapshot (the editor keeps running with no user mappings).
    pub fn keymaps_snapshot(&self) -> Vec<RawKeymap> {
        self.read_keymaps().unwrap_or_default()
    }

    fn read_keymaps(&self) -> mlua::Result<Vec<RawKeymap>> {
        let btv = self.btv()?;
        let list: Table = btv.get("_keymaps")?;
        let mut out = Vec::with_capacity(list.raw_len());
        for entry in list.sequence_values::<Table>() {
            let entry = entry?;
            // One entry the bridge cannot read is skipped and reported, never allowed
            // to fail the whole snapshot: that would silently drop every *other* user
            // mapping along with it.
            match read_keymap(&entry) {
                Ok(km) => out.push(km),
                Err(err) => {
                    let lhs = entry
                        .get::<Option<String>>("lhs")
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    self.shared.borrow_mut().output.push(OutputLine {
                        text: format!("btv.keymap: mapping `{lhs}` ignored: {err}"),
                        error: true,
                    });
                }
            }
        }
        Ok(out)
    }

    /// Invoke the function RHS registered under `id` (the `run_user_command` /
    /// `run_panel_select` analogue), called when a Lua-backed mapping fires.
    /// Effects land in [`Shared`] and drain through the server's
    /// `apply_lua_effects`. Errors (a throwing handler) are returned to surface.
    pub fn run_keymap(&self, id: u64) -> mlua::Result<()> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_run_keymap")?;
        run.call::<()>(id)
    }

    /// Invoke an `<expr>` function RHS and return the **keys it produced** (its
    /// return value, coerced to a string; `nil`/`false` → `""`). The function runs
    /// under the prelude's `btv._expr_lock` so the editor-mutating funnels refuse
    /// (the textlock contract — see `btv._run_keymap_expr`); any effects it queued
    /// anyway are discarded by the server, which feeds only the returned keys. An
    /// error (a throwing handler, or a textlock violation) is returned to surface.
    pub fn run_keymap_expr(&self, id: u64) -> mlua::Result<String> {
        let btv = self.btv()?;
        let run: mlua::Function = btv.get("_run_keymap_expr")?;
        run.call::<String>(id)
    }

    /// Set `vim.g[key] = value` from Rust — used to record `g:colors_name` when
    /// `:colorscheme` loads a theme, so Lua and the editor agree on the name.
    pub fn set_global_var(&self, key: &str, value: &str) -> mlua::Result<()> {
        let g: Table = self.vim()?.get("g")?;
        g.set(key, value)
    }

    /// Clear `vim.g[key]` from Rust. Used to hand `g:colors_name` to the
    /// colorscheme about to be sourced: cleared first, the variable reads back
    /// as the *scheme's* own answer, so the loader can tell "the scheme named
    /// itself" from "the scheme named nothing" without comparing against a
    /// previous value (which a reload of the same scheme would get wrong).
    pub fn clear_global_var(&self, key: &str) -> mlua::Result<()> {
        let g: Table = self.vim()?.get("g")?;
        g.set(key, mlua::Value::Nil)
    }

    /// Read a string-valued `vim.g[key]` from Rust, or `None` when it's unset (or
    /// not a string). Used to check whether the user's config already picked a
    /// colorscheme (`g:colors_name`) before defaulting one in at UI attach.
    pub fn get_global_var(&self, key: &str) -> Option<String> {
        self.vim().ok()?.get::<Table>("g").ok()?.get(key).ok()
    }

    /// Install the `btv.test` plugin-test framework. `prelude/test.lua` builds the
    /// framework but exposes it only through `btv._install_test`, leaving `btv.test`
    /// nil in a normal session; the server calls this when the `--test-plugin` runner
    /// enables test mode, so the API exists only there.
    pub fn install_test_api(&self) -> mlua::Result<()> {
        // Unlock the `btv._test_*` primitives the framework drives (see
        // [`Shared::test_api_installed`]; outside a spec they raise) first, since the
        // install itself takes a `btv._test_tempdir()` for the plugin manager.
        self.shared.borrow_mut().test_api_installed = true;
        let install: mlua::Function = self.btv()?.get("_install_test")?;
        install.call::<()>(())
    }

    /// Refresh the `btv._ui` mirror from a [`UiMirror`] snapshot — what the plugin
    /// test framework reads (`t:float()` /
    /// `t:message()` / `t:cmdline()` / `t:statusline()`): the projected content
    /// float (an `rmpv` map, or `Nil` when none is open), the message line, the
    /// command line, and the status-line text. Pushed once per redraw. O(1) — the
    /// float is `Nil` on the common path and the rest are short strings — so it
    /// follows the same every-tick mirror discipline as `btv._bufs`.
    pub fn set_ui_mirror(&self, ui: UiMirror<'_>) -> mlua::Result<()> {
        let UiMirror {
            float,
            message,
            cmdline,
            cmdline_prefix,
            cmdline_prompt,
            statusline,
            tabline,
            screen,
            highlights,
            virt_text,
            virt_lines,
            signs,
            colorcolumn,
            menu,
            line_bg,
            diagnostics_virt,
            number_width,
            sign_width,
            gutter_text,
            gutter_text_width,
            number_shown,
            leftcol,
            numbers,
            region_tabs,
            showcmd,
            cmdline_shown,
            scroll,
            search,
            incsearch,
            clipboard,
        } = ui;
        let btv = self.btv()?;
        let ui = self.lua.create_table()?;
        ui.set("float", crate::convert::rmpv_to_lua(&self.lua, float)?)?;
        ui.set("message", message)?;
        ui.set("cmdline", cmdline)?;
        // The command line's two other halves: the `:` / `/` prefix, and the prompt
        // LABEL an `btv.ui.input` / `btv.ui.confirm` draws ahead of the editable text.
        // Neither is part of `cmdline` (the client draws them separately), so without
        // them a prompt suite could see what was typed but never what was asked.
        ui.set("cmdline_prefix", cmdline_prefix)?;
        ui.set("cmdline_prompt", cmdline_prompt)?;
        ui.set("statusline", statusline)?;
        // A custom `'tabline'` renders through the same `%`-format engine as the
        // status line into one styled row — a wholly different payload from the
        // structured per-region tab cells `t:tabs()` reads, which the client formats
        // itself. Only one of the two is ever drawn, so without this a suite for a
        // `%!`-built tabline could only see the cells it replaced.
        ui.set("tabline", tabline)?;
        // The focused window's painted rows, so a spec can assert on what is
        // actually drawn — a closed fold's placeholder, a `~` filler — and not
        // only on buffer state. Already display-scrubbed, so it is character-for
        // character what a client paints.
        ui.set(
            "screen",
            self.lua.create_sequence_from(screen.iter().cloned())?,
        )?;
        // The focused window's highlight spans, per painted row — what
        // `t:highlights()` reads. A decoration (a `btv.decor` provider's marks, a
        // `btv.decor.expr` paint, a treesitter capture) shows up in neither the
        // buffer text nor the painted glyphs, so without this a spec cannot see it
        // at all. Rows are the same rows `screen` holds.
        ui.set(
            "highlights",
            crate::convert::rmpv_to_lua(&self.lua, highlights)?,
        )?;
        // The resolved `'colorcolumn'` rulers, which the CLIENT paints from a column
        // list rather than the server emitting spans — so they appear in none of the
        // views above, and the resolved list is also the only place the "a
        // 'textwidth'-relative +N entry is skipped" rule is visible (the option
        // string reads "+1" either way).
        ui.set(
            "colorcolumn",
            crate::convert::rmpv_to_lua(&self.lua, colorcolumn)?,
        )?;
        // The float-list widget: the completion popup, the `:`-line wildmenu, the
        // picker and `btv.ui.select` are all this one menu. It is none of the views
        // above — not buffer text, not a row of the focused window, not the content
        // float — so without this a suite for any of them could only assert on what
        // happened after an accept, never on what was offered.
        ui.set("menu", crate::convert::rmpv_to_lua(&self.lua, menu)?)?;
        // The `'showcmd'` corner. The client paints it from its own key in the
        // redraw map, not from any window row, so it is in none of the views above —
        // and it is the only place a *withheld* mapped prefix is visible at all
        // (those keys never reach the editor, so no buffer/cursor state moves).
        ui.set("showcmd", showcmd)?;
        // Whether the command row is painted at all: at `'cmdheight'` `0` it is
        // hidden while idle, which no other view shows (the message and the command
        // line are merely empty then, as they are on an idle reserved row).
        ui.set("cmdline_shown", cmdline_shown)?;
        // The scroll-animation descriptor. It is a ONE-SHOT gesture — the frame that
        // starts a slide carries it and no other does — and it describes what the
        // client is about to animate, not any state the editor keeps. So it appears
        // in no other view: `t:view()` already reports the settled destination.
        ui.set("scroll", crate::convert::rmpv_to_lua(&self.lua, scroll)?)?;
        // The search-match highlight. It rides its own wire layer — the server sends
        // per-row column spans and the client paints `Search` / `IncSearch` itself —
        // so no highlight span is ever emitted for it and `t:highlights()` cannot see
        // a match at all. `incsearch` is the one match being walked onto while a
        // `/` or `:s` line is open.
        ui.set("search", crate::convert::rmpv_to_lua(&self.lua, search)?)?;
        ui.set(
            "incsearch",
            crate::convert::rmpv_to_lua(&self.lua, incsearch)?,
        )?;
        // The fourth decoration payload: the full-width row tint a `line_hl_group`
        // lays down. It rides its own wire layer rather than the highlight spans, so
        // it was the one payload of the shared extmark vocabulary a spec could not
        // see at all. Folded into `t:decor()` as a per-row flag — the wire carries a
        // per-frame palette id, not a group name, exactly as for `virt_text`.
        ui.set("line_bg", crate::convert::rmpv_to_lua(&self.lua, line_bg)?)?;
        // The end-of-line diagnostic message. It rides its own wire layer rather
        // than the extmark `virt_text` one, so the signs beside it were mirrored
        // while the message itself was not — leaving a diagnostic-rendering suite
        // able to check the gutter letter and nothing else.
        ui.set(
            "diagnostics_virt",
            crate::convert::rmpv_to_lua(&self.lua, diagnostics_virt)?,
        )?;
        // The reserved gutter widths. The CLIENT draws the number and sign columns
        // from these, so the gutter appears in none of the row views — `screen` is
        // the text area alone — and a spec could otherwise only read back the option
        // strings, which say what was ASKED for rather than what was reserved.
        ui.set(
            "number_width",
            crate::convert::rmpv_to_lua(&self.lua, number_width)?,
        )?;
        ui.set(
            "sign_width",
            crate::convert::rmpv_to_lua(&self.lua, sign_width)?,
        )?;
        ui.set(
            "gutter_text",
            crate::convert::rmpv_to_lua(&self.lua, gutter_text)?,
        )?;
        ui.set(
            "gutter_text_width",
            crate::convert::rmpv_to_lua(&self.lua, gutter_text_width)?,
        )?;
        // `number_width` is the width the column takes WHEN it is drawn; whether it
        // is drawn is `'number'`/`'relativenumber'`, which the client checks
        // separately. Carry that too, so `t:gutter()` can answer the question a spec
        // actually asks — how wide is the gutter — rather than the width of a column
        // that may not be there.
        ui.set("number_shown", number_shown)?;
        // Where the window is SCROLLED to. `screen` carries each painted row's full
        // text and the CLIENT clips it to the window and offsets it by `leftcol`, so
        // sideways scrolling shows up in none of the row views at all; the per-row
        // buffer line numbers give the vertical half, and say which lines are visible
        // (a closed fold takes its rows out of the list).
        ui.set("leftcol", crate::convert::rmpv_to_lua(&self.lua, leftcol)?)?;
        ui.set("numbers", crate::convert::rmpv_to_lua(&self.lua, numbers)?)?;
        // The per-region tab stacks. Tab pages are PER REGION here — the main area
        // and each dock carry their own — but `nvim_list_tabpages` reports one global
        // list from every region, so from Lua the stacks were indistinguishable and a
        // spec could not tell "a tab was added to the dock" from "a tab was added".
        ui.set(
            "region_tabs",
            crate::convert::rmpv_to_lua(&self.lua, region_tabs)?,
        )?;
        // The other decoration layers over the same rows — virtual text, virtual
        // lines and gutter signs — which `t:decor()` folds into one per-row answer.
        // None of them is in the buffer text or the painted glyphs either.
        ui.set(
            "virt_text",
            crate::convert::rmpv_to_lua(&self.lua, virt_text)?,
        )?;
        // Virtual lines are rows of their own: `screen` holds a blank for one,
        // because its text rides this layer instead. Without it a spec cannot see a
        // header or a rendered result at all.
        ui.set(
            "virt_lines",
            crate::convert::rmpv_to_lua(&self.lua, virt_lines)?,
        )?;
        ui.set("signs", crate::convert::rmpv_to_lua(&self.lua, signs)?)?;
        // The clipboard contents (for `btv.test.clipboard.peek`), or nil when empty.
        if let Some((text, linewise)) = clipboard {
            let c = self.lua.create_table()?;
            c.set("text", text)?;
            c.set("linewise", linewise)?;
            ui.set("clipboard", c)?;
        }
        btv.set("_ui", ui)
    }

    /// Current monotonic time in seconds, read back by `vim.fn.localtime()`. Shares
    /// the base the server stamps onto undo-node timestamps, so the undotree
    /// visualizer's `localtime() - node.time` elapsed math is correct.
    pub fn set_mono_secs(&self, secs: i64) -> mlua::Result<()> {
        self.btv()?.set("_mono_secs", lua_int(secs))
    }

    /// Refresh the `btv._undotree` mirror that `vim.fn.undotree(bufnr)` reads.
    /// `updates` carries `(bufnr, dict)` for the trees that changed since the last
    /// push (each `dict` an `rmpv` map in neovim's `undotree()` shape); `live` is
    /// every current bufnr, so entries for closed buffers are pruned.
    pub fn set_undotree_mirror(
        &self,
        updates: &[(u64, rmpv::Value)],
        live: &[u64],
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let mirror: Table = match btv.get("_undotree")? {
            mlua::Value::Table(t) => t,
            _ => {
                let t = self.lua.create_table()?;
                btv.set("_undotree", t.clone())?;
                t
            }
        };
        for (bufnr, dict) in updates {
            mirror.set(*bufnr, crate::convert::rmpv_to_lua(&self.lua, dict)?)?;
        }
        // Prune trees for buffers that no longer exist.
        for pair in mirror.clone().pairs::<u64, mlua::Value>() {
            let (bufnr, _) = pair?;
            if !live.contains(&bufnr) {
                mirror.set(bufnr, mlua::Value::Nil)?;
            }
        }
        Ok(())
    }

    /// Fire every autocmd registered for `event` whose pattern matches
    /// `pattern` (used for `ColorScheme` when a theme loads). Delegates to the
    /// prelude's `btv._fire`, which runs callbacks / queues `command` strings;
    /// effects land in [`Shared`] and drain like any other chunk.
    pub fn fire_autocmd(&self, event: &str, pattern: &str) -> mlua::Result<()> {
        let fire: mlua::Function = self.btv()?.get("_fire")?;
        fire.call((event, pattern))
    }

    /// Fire the `nvim_buf_attach` `on_lines` callbacks for buffers that changed.
    /// `changes` is `(bufnr, changedtick, old_line_count, new_line_count)` per
    /// buffer; the prelude's `btv._buf_changed` looks up the attached callbacks and
    /// invokes each with neovim's `on_lines` argument tuple (detaching one that
    /// returns `true` or errors). A buffer with no attachment is a cheap no-op.
    pub fn fire_buf_changes(&self, changes: &[(u64, u64, usize, usize)]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let fire: mlua::Function = btv.get("_buf_changed")?;
        for &(buf, tick, old, new) in changes {
            fire.call::<()>((
                lua_int(buf as i64),
                lua_int(tick as i64),
                lua_int(0),
                lua_int(old as i64),
                lua_int(new as i64),
            ))?;
        }
        Ok(())
    }

    /// Fire the `nvim_buf_attach` `on_bytes` callbacks for a batch of byte-level
    /// edits. Each edit carries its bufnr/changedtick and neovim's relative
    /// `on_bytes` tuple; the prelude's `btv._buf_bytes_changed` dispatches it to that
    /// buffer's attached callbacks. Edits are forwarded in order, in sequence — a
    /// consumer that reparses incrementally requires every edit between two parses.
    /// (Treesitter highlighting is now driven by the native engine, not through this
    /// Lua channel, so the buf-attach plumbing here has no in-crate consumer.)
    pub fn fire_buf_bytes(&self, edits: &[BufBytesEdit]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let fire: mlua::Function = btv.get("_buf_bytes_changed")?;
        for e in edits {
            fire.call::<()>((
                e.bufnr,
                e.tick,
                e.start_row,
                e.start_col,
                e.start_byte,
                e.old_row,
                e.old_col,
                e.old_byte,
                e.new_row,
                e.new_col,
                e.new_byte,
            ))?;
        }
        Ok(())
    }

    /// Fire the `nvim_buf_attach` `on_reload` callbacks for buffers whose whole rope
    /// was replaced (undo/redo, `:e`), where byte deltas are meaningless. The
    /// vendored `LanguageTree`'s reload handler invalidates the tree so the next
    /// `:parse()` is a full reparse of the current snapshot.
    pub fn fire_buf_reloads(&self, bufs: &[u64]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let fire: mlua::Function = btv.get("_buf_reloaded")?;
        for &buf in bufs {
            fire.call::<()>(buf)?;
        }
        Ok(())
    }

    /// Fire an autocmd *with buffer context* — the callback `args` carry the real
    /// `buf` (bufnr) and `file` (path), and a buffer-local autocmd registered for
    /// `buf` matches. Used by the server's buffer/mode lifecycle events
    /// (`BufReadPost`, `FileType`, `BufEnter`, …), which know which buffer fired.
    pub fn fire_autocmd_buf(
        &self,
        event: &str,
        pattern: &str,
        buf: u64,
        file: &str,
    ) -> mlua::Result<()> {
        let fire: mlua::Function = self.btv()?.get("_fire")?;
        fire.call((event, pattern, buf, file))
    }

    /// [`fire_autocmd_buf`](Self::fire_autocmd_buf) with `win` installed as the
    /// **current window** for the duration — the per-window events (`BufWinEnter`) fire
    /// about a window, and neovim has entered it by the time a handler runs, so `btv.wo` /
    /// `btv.win.current()` / the cursor reads must address *that* window and not whichever
    /// one happens to be focused. See `btv._fire_in_win`: it is the mirror context
    /// `btv.win.call` swaps, so a handler's drain-time mutation raises rather than landing
    /// in the focused window, and a fire for the already-focused window (everything the
    /// user types) is byte-for-byte the plain path.
    pub fn fire_autocmd_buf_in_win(
        &self,
        win: u64,
        event: &str,
        pattern: &str,
        buf: u64,
        file: &str,
    ) -> mlua::Result<()> {
        let fire: mlua::Function = self.btv()?.get("_fire_in_win")?;
        fire.call((win, event, pattern, buf, file))
    }

    /// Fire an **awaited** buffer autocmd (currently `BufWritePre`): run every matching
    /// handler like [`fire_autocmd_buf`](Self::fire_autocmd_buf), but a handler may
    /// return a promise the caller must wait on before proceeding. Returns `true` when
    /// every handler settled **synchronously** (no promise pending) — the caller commits
    /// its follow-up (the write) at once, preserving the sync path's timing. Returns
    /// `false` when a handler returned a still-pending promise: `btv._fire_gated` has
    /// registered an `btv.promise.all_settled(...):next(…)` that will call
    /// `btv._au_gate_done(gate_id)` once they all settle, and the caller defers its
    /// follow-up until that signal ([`LoopOp::AuGateDone`](crate::ops::LoopOp::AuGateDone))
    /// lands. `gate_id` is the caller's key for the parked follow-up.
    pub fn fire_autocmd_buf_gated(
        &self,
        event: &str,
        pattern: &str,
        buf: u64,
        file: &str,
        gate_id: u64,
    ) -> mlua::Result<bool> {
        let fire: mlua::Function = self.btv()?.get("_fire_gated")?;
        fire.call((event, pattern, buf, file, gate_id))
    }

    /// Fire a **`*Cmd`** autocmd (currently `BufReadCmd`) and report whether any
    /// handler matched/ran — the "claimed the read" signal. Like
    /// [`fire_autocmd_buf`](Self::fire_autocmd_buf) but it captures `btv._fire`'s
    /// boolean return (the same mechanism as
    /// [`fire_file_changed`](Self::fire_file_changed)): `true` means a handler owns
    /// filling the buffer, so the caller skips its default read; `false` means no
    /// handler matched and the default read proceeds. `pattern` is the path the
    /// handler's `pattern` opt matches against (so `BufReadCmd` for a directory can be
    /// scoped), and it is also carried as `<afile>`/`<amatch>` (`args.file`).
    ///
    /// **Claim contract:** unlike a plain autocmd (where merely matching counts), a
    /// `*Cmd` handler **claims** the read by *returning a truthy value*. So a
    /// `pattern = "*"` handler can decide per path — claim a directory, return `nil`
    /// for a regular file so the default read still runs. `Ok(true)` ⇒ claimed.
    ///
    /// `is_dir` is surfaced to the handler as `args.isdir` — the directory-ness of
    /// `<amatch>`, the fs fact a `*Cmd` handler routinely branches on (the file
    /// explorer-as-plugin claims directories, declines files), passed in because the
    /// live Lua fs surface is async and a handler can't synchronously re-stat.
    pub fn fire_autocmd_cmd(
        &self,
        event: &str,
        path: &str,
        buf: u64,
        is_dir: bool,
    ) -> mlua::Result<bool> {
        let fire: mlua::Function = self.btv()?.get("_fire_read_cmd")?;
        fire.call((event, path, buf, is_dir))
    }

    /// Fire an autocmd with buffer context *and* an `args.data` payload — the
    /// `{ client_id = … }` table neovim's `LspAttach`/`LspDetach` carry. The
    /// server fires these at the attach (didOpen) and detach (didClose / server
    /// exit) moments; the default `btv.lsp.enable` autocmd reads `client_id` to
    /// resolve the client and run the config's `on_attach`.
    pub fn fire_autocmd_data(
        &self,
        event: &str,
        pattern: &str,
        buf: u64,
        file: &str,
        client_id: u64,
    ) -> mlua::Result<()> {
        let fire: mlua::Function = self.btv()?.get("_fire")?;
        let data = self.lua.create_table()?;
        data.set("client_id", client_id)?;
        fire.call((event, pattern, buf, file, data))
    }

    /// Fire `DirChanged` after a `:cd` / `:chdir` changed the working directory.
    /// Delegates to the prelude's `btv._fire_dir_changed`, which sets `v:event`
    /// (`{ cwd, scope, changed_window }` — neovim's payload, read as
    /// `vim.v.event.cwd` by project / session plugins) before firing, and passes the
    /// same table as `args.data`. `scope` is the autocmd pattern (`"global"` for
    /// `:cd`); `cwd` is the new directory, carried as `<afile>` (`args.file`).
    pub fn fire_dir_changed(&self, scope: &str, cwd: &str) -> mlua::Result<()> {
        let f: mlua::Function = self.btv()?.get("_fire_dir_changed")?;
        f.call((scope, cwd))
    }

    /// Fire `FileChangedShell` for a buffer whose file changed on disk, setting
    /// `v:fcs_reason` to `reason` and resetting `v:fcs_choice` to `""` first (neovim's
    /// `buf_check_timestamp` contract). Returns whether any handler ran — `true` means
    /// the server reads [`Self::fcs_choice`] to learn how the handler redirected the
    /// reconcile; `false` means there was no handler and the server applies the default
    /// warning / autoreload. `buf`/`file` give the buffer context a buffer-local
    /// `FileChangedShell` autocmd matches against.
    pub fn fire_file_changed(&self, reason: &str, buf: u64, file: &str) -> mlua::Result<bool> {
        let f: mlua::Function = self.btv()?.get("_fire_file_changed")?;
        f.call((reason, buf, file))
    }

    /// Read the `v:fcs_choice` a `FileChangedShell` handler set (`""` when none did) —
    /// the reply half of [`Self::fire_file_changed`]. `"reload"` / `"edit"` reload the
    /// buffer, `"ask"` falls through to the default warning, anything else (incl. `""`)
    /// means the handler took over and the reconcile does nothing further.
    pub fn fcs_choice(&self) -> mlua::Result<String> {
        let f: mlua::Function = self.btv()?.get("_fcs_choice")?;
        f.call(())
    }

    /// Run a `:au[tocmd][!]` ex-command through the prelude driver
    /// (`btv._ex_autocmd`), which parses the Vimscript argument line and drives
    /// the same `btv._autocmds` store the `nvim_create_autocmd` API uses. `bang`
    /// is the `!`; `args` is the remainder after the command name. Returns the
    /// text to surface: `""` (nothing), a one-line message/error, or a multi-line
    /// autocmd listing.
    pub fn ex_autocmd(&self, bang: bool, args: &str) -> mlua::Result<String> {
        let f: mlua::Function = self.btv()?.get("_ex_autocmd")?;
        f.call((bang, args))
    }

    /// Run a `:aug[roup][!]` ex-command through the prelude driver
    /// (`btv._ex_augroup`): enter / leave / report the current augroup, or, with
    /// a bang, delete a group and its autocmds. Returns the text to surface.
    pub fn ex_augroup(&self, bang: bool, args: &str) -> mlua::Result<String> {
        let f: mlua::Function = self.btv()?.get("_ex_augroup")?;
        f.call((bang, args))
    }

    /// Run a `:doau[tocmd]` ex-command through the prelude driver
    /// (`btv._ex_doautocmd`), firing an event now (the manual analogue of
    /// `nvim_exec_autocmds`). Returns the text to surface.
    pub fn ex_doautocmd(&self, args: &str) -> mlua::Result<String> {
        let f: mlua::Function = self.btv()?.get("_ex_doautocmd")?;
        f.call(args)
    }

    /// Run a `:com[mand][!]` ex-command through the prelude driver
    /// (`btv._ex_command`): parse the `[attrs] {Name} {repl}` line and register a
    /// user command (global, or buffer-local with `-buffer`) into the same
    /// `btv._user_commands` store the API uses. `bang` is the replace-existing
    /// `!`; `args` is the remainder after the command name; `bufnr` is the current
    /// buffer (for a `-buffer` command). Returns `""` on success, a one-line
    /// `E…` error, or a newline-joined listing for a bare `:command`.
    pub fn ex_command(&self, bang: bool, args: &str, bufnr: u64) -> mlua::Result<String> {
        let f: mlua::Function = self.btv()?.get("_ex_command")?;
        f.call((bang, args, bufnr))
    }

    /// Refresh the `btv._cur_buf` snapshot the prelude reads back through
    /// `nvim_buf_get_name(0)` / `expand('%')`. The server pushes this immediately
    /// before firing a buffer/mode autocmd so a callback can resolve the buffer
    /// that fired. `filetype` is the buffer's detected filetype (`""` when none),
    /// which `btv.lsp.enable` reads to start a server for the already-open buffer.
    /// (Interim until a real per-bufnr registry exists.)
    pub fn set_buf_snapshot(&self, bufnr: u64, name: &str, filetype: &str) -> mlua::Result<()> {
        let set: mlua::Function = self.btv()?.get("_set_cur_buf")?;
        set.call((bufnr, name, filetype))
    }

    /// Publish the alternate file name (vim's `#`) into the `btv._alt_file` mirror
    /// that `vim.fn.expand("#")` reads, `""` when there is none. Refreshed with the
    /// buffer mirror, so a Lua getter sees the same `#` the ex-command `#` token
    /// expands to — including after the buffer it named was deleted, since the core
    /// tracks `#` as a name rather than a live buffer handle.
    pub fn set_alt_file(&self, name: &str) -> mlua::Result<()> {
        self.btv()?.set("_alt_file", name)
    }

    /// Publish the alternate buffer's **handle** (vim's `#` as a bufnr, `0` when there
    /// is none) into `btv._alt_buf`, beside the alternate *name* above. The two are
    /// deliberately different facts: the name outlives the buffer it named (so `:e #`
    /// still reopens a `:bdelete`d file), while the handle is what a buffer *list*
    /// marks with `#` — `btv.buf.alternate()` / `vim.fn.bufnr("#")` and the `buffers`
    /// picker's flag column read this one.
    pub fn set_alt_buf(&self, bufnr: u64) -> mlua::Result<()> {
        self.btv()?.set("_alt_buf", bufnr)
    }

    /// Publish the editor's current effective working directory into the `btv._cwd`
    /// mirror that `vim.fn.getcwd()` reads. The server keeps this equal to
    /// [`DirState::effective`](crate) on every cwd change (startup seed, `:cd`, window /
    /// tab focus). In a local session this just tracks the process cwd; in a daemon
    /// session it is the *daemon's* cwd (a path that need not exist locally), which is
    /// why `getcwd` reads this mirror rather than `std::env::current_dir`.
    pub fn set_cwd(&self, cwd: &str) -> mlua::Result<()> {
        self.btv()?.set("_cwd", cwd)
    }

    /// Mirror the path syntax the session's paths (`btv._cwd`, buffer names, `btv.fs`
    /// paths) are spelled in into `btv._path_style` — `"posix"` or `"windows"`. In a
    /// daemon session that is the **daemon's** announced syntax, which can differ from
    /// the platform this Lua VM runs on (a Windows client editing a unix host), so Lua
    /// path helpers (`fnamemodify`, `btv.fs` joins) should read this rather than sniff
    /// the local platform. Published alongside every `btv._cwd` update.
    pub fn set_path_style(&self, style: &str) -> mlua::Result<()> {
        self.btv()?.set("_path_style", style)
    }

    /// Drop the Lua-side state scoped to buffer `bufnr` — its buffer-local user
    /// commands and keymaps — when the server detects the buffer was deleted, so a
    /// later buffer that reuses the bufnr can't inherit them.
    pub fn cleanup_buffer(&self, bufnr: u64) -> mlua::Result<()> {
        let f: mlua::Function = self.btv()?.get("_cleanup_buffer")?;
        f.call(bufnr)
    }

    /// Serialize a mirror struct into the Lua table the `_set_*_mirror` receivers
    /// read. Disables mlua's array metatable so the result is a *plain* table —
    /// byte-identical to the hand-rolled `create_table()` tables these setters used
    /// to build, so nothing on the Lua side (length, `pairs`, `getmetatable`) sees
    /// a difference.
    fn to_lua<T: Serialize + ?Sized>(&self, value: &T) -> mlua::Result<mlua::Value> {
        let opts = mlua::serde::SerializeOptions::new().set_array_metatable(false);
        self.lua.to_value_with(value, opts)
    }

    /// Refresh the Rust→Lua buffer mirror the buffer-read API resolves against
    /// (Phase 6): `btv._bufs[bufnr] = { lines, name, loaded = true }` for every
    /// open buffer, plus `btv._cur_cursor = { row, col }` (row 1-based, col 0-based,
    /// neovim convention) and the current-window handle. The server pushes this
    /// before running any Lua that can read buffer/cursor state, so synchronous
    /// getters (`nvim_buf_get_lines`, `nvim_win_get_cursor`, …) read live data
    /// without reaching the `Server`. A buffer whose text changed carries either a
    /// full `lines` array or a [`LinesDelta`] the Lua side splices into the array it
    /// already holds; `btv.buf.set_lines` does *not* write through to the mirror (it
    /// queues a `BufOp` that lands through the core and is journaled like any other
    /// edit), so a delta can never be applied on top of an already-applied write.
    ///
    /// `bufs` is `(bufnr, lines, name)` per open buffer. `wins` is one
    /// [`WindowMirror`] per open window **across every tab** (so a window in
    /// another tab is a valid, findable handle from Lua, as in neovim), `cur_wins`
    /// the current tab's ids in layout order (what the per-tab window-*number*
    /// surface — `winnr()` / `win_getid()` — counts), `win` the focused id, and
    /// `next_win` the id the next `nvim_open_win` will mint (so the Lua side can
    /// return the new handle synchronously while the real window is created when
    /// the queued op drains). `mode` is the editor's current `mode()` short code
    /// (`"n"`/`"i"`/`"v"`/…), stored as `btv._cur_mode` so a `%{}` statusline
    /// expression reading `vim.fn.mode()` reflects this frame. `cmdtype` is the
    /// open command line's type char (`:` / `/` / `?` / `@`, or `""` when none is
    /// open), stored as `btv._cur_cmdtype` for `vim.fn.getcmdtype()`.
    #[allow(clippy::too_many_arguments)]
    pub fn set_buf_mirror(
        &self,
        bufs: &[BufMirror],
        cursor: (u64, u64),
        win: u64,
        wins: &[WindowMirror],
        cur_wins: &[u64],
        next_win: u64,
        mode: &str,
        cmdtype: &str,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let entries = self.lua.create_table()?;
        for b in bufs {
            entries.set(b.bufnr, self.to_lua(b)?)?;
        }
        // The window array (`nvim_win_*` reads it by index); each `WindowMirror`
        // serializes to the table shape `nvim_win_get_config` returns, the nested
        // float included.
        let win_arr = self.to_lua(wins)?;
        let cur_win_arr = self.to_lua(cur_wins)?;
        let set: mlua::Function = btv.get("_set_buf_mirror")?;
        set.call((
            entries,
            cursor.0,
            cursor.1,
            win,
            win_arr,
            cur_win_arr,
            next_win,
            mode,
            cmdtype,
        ))
    }

    /// Refresh the Rust→Lua extmark mirror (`btv._extmarks[bufnr][ns][id]`) that
    /// `nvim_buf_get_extmarks` reads. `bufs` carries only buffers that hold marks;
    /// each entry's marks come from the authoritative core
    /// [`ExtmarkStore`](bemtvi_core::ExtmarkStore) with positions already shifted
    /// for any edits, so a read this chunk reflects the live buffer.
    ///
    /// A buffer's entry is a [`ExtmarkPatch`]: `true` when no namespace changed
    /// structurally, meaning "keep the decorations you already hold", otherwise a
    /// map `ns -> list | false` naming only the namespaces a mark was set, deleted or
    /// cleared in (a list replaces that namespace's rows, `false` drops it).
    /// `positions` carries a buffer's flat `[ns, id, row, col, end_row, end_col]`
    /// refresh — the only thing an edit or an undo can change about a mark. `whole`
    /// names the buffers pushed in full (the server holds no record of what Lua has,
    /// as after a failed push): Lua rebuilds those from the push alone. This is
    /// what stops a buffer carrying a few thousand marks from re-serializing all of
    /// them on every keystroke, or on every mark one plugin sets; see
    /// `docs/plans/2026-08-07-incremental-buffer-mirror.md` and
    /// `docs/plans/2026-10-31-incremental-extmark-mirror.md`.
    pub fn set_extmark_mirror(
        &self,
        bufs: &[(u64, ExtmarkPatch)],
        positions: &[(u64, Vec<i64>)],
        whole: &[u64],
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let entries = self.lua.create_table()?;
        for (bufnr, patch) in bufs {
            match patch {
                Some(namespaces) => {
                    let by_ns = self.lua.create_table()?;
                    for (ns, marks) in namespaces {
                        match marks {
                            Some(marks) => by_ns.set(*ns, self.to_lua(marks)?)?,
                            // `false` ⇒ the namespace is gone from the store.
                            None => by_ns.set(*ns, false)?,
                        }
                    }
                    entries.set(*bufnr, by_ns)?;
                }
                // `true` ⇒ structurally unchanged: Lua keeps the decorations it holds.
                None => entries.set(*bufnr, true)?,
            }
        }
        let pos = self.lua.create_table()?;
        for (bufnr, flat) in positions {
            pos.set(*bufnr, self.to_lua(flat)?)?;
        }
        let whole_set = self.lua.create_table()?;
        for bufnr in whole {
            whole_set.set(*bufnr, true)?;
        }
        let set: mlua::Function = btv.get("_set_extmark_mirror")?;
        set.call((entries, pos, whole_set))
    }

    /// Refresh the Rust→Lua highlight mirror (`btv._hl_defs[name]`) that
    /// `nvim_get_hl` reads. Pushed only when the core registry's generation
    /// changed (a colorscheme rarely re-runs), so the common chunk pays nothing.
    /// Each entry mirrors one [`HlDefMirror`]: colors as `0xRRGGBB` ints, the set
    /// boolean attrs, and `link` for an alias group.
    pub fn set_hl_mirror(&self, defs: &[HlDefMirror]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let entries = self.lua.create_table()?;
        for d in defs {
            entries.set(self.lua.create_string(&d.name)?, self.to_lua(d)?)?;
        }
        let set: mlua::Function = btv.get("_set_hl_mirror")?;
        set.call(entries)
    }

    /// Drop `names` from the global `btv._hl_defs` mirror **now** — the erase side of
    /// the same-turn write-through `btv.hl.define` already does. It exists for the one
    /// place the server clears groups behind Lua's back: `:colorscheme` dropping the
    /// outgoing scheme's own groups before sourcing the new one. The full mirror push
    /// is gated on the registry generation and only lands between turns, so without
    /// this a `ColorScheme` handler — where every plugin restyles — reads a mirror
    /// that still reports those groups defined, carrying the *previous* theme's
    /// colours. A plugin re-deriving its defaults then sees "already styled" and skips
    /// the group, leaving the old theme's colour on screen.
    pub fn clear_hl_mirror_rows(&self, names: &[String]) -> mlua::Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let btv = self.btv()?;
        let defs: mlua::Table = match btv.get::<Option<mlua::Table>>("_hl_defs")? {
            Some(t) => t,
            None => return Ok(()),
        };
        for name in names {
            defs.set(name.as_str(), mlua::Value::Nil)?;
        }
        Ok(())
    }

    /// Refresh the per-namespace highlight mirror (`btv._hl_defs_ns[ns][name]`)
    /// that `nvim_get_hl(ns, …)` reads for a non-zero namespace. Rebuilds the
    /// whole `_hl_defs_ns` map from the core registry's non-zero namespaces (the
    /// global table goes through [`set_hl_mirror`](Self::set_hl_mirror)), pushed
    /// under the same generation gate. `defs` carries one [`HlDefMirror`] per
    /// `(ns, name)`; rows are byte-identical to the global mirror's.
    pub fn set_hl_mirror_ns(&self, defs: &[HlDefMirror]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let by_ns = self.lua.create_table()?;
        for d in defs {
            let ns_table: mlua::Table = match by_ns.get::<Option<mlua::Table>>(d.ns)? {
                Some(t) => t,
                None => {
                    let t = self.lua.create_table()?;
                    by_ns.set(d.ns, &t)?;
                    t
                }
            };
            ns_table.set(self.lua.create_string(&d.name)?, self.to_lua(d)?)?;
        }
        let set: mlua::Function = btv.get("_set_hl_mirror_ns")?;
        set.call(by_ns)
    }

    /// Refresh the Rust→Lua buffer-option mirror (`btv._bo_mirror[bufnr] =
    /// { tabstop, shiftwidth, expandtab }`) that `vim.bo` / `nvim_get_option_value`
    /// read for the wired buffer-local options. Pushed alongside the buffer mirror
    /// before any Lua that can read options, so a read reflects the core's current
    /// value — the option's default until set, and a value set through the `:set`
    /// ex-command path (not just one written from Lua). `bufs` is only the rows
    /// that moved since the last push — the core's option-state generation changed
    /// (an option / filetype / save) or the buffer's `changedtick` moved (a text
    /// edit, which flips `modified`) — and `removed` the bufnrs whose buffers
    /// vanished since the last push; the Lua side merges the rows into the table it
    /// holds and deletes the removed keys.
    pub fn set_bo_mirror(&self, bufs: &[BoMirror], removed: &[u64]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let entries = self.lua.create_table()?;
        for b in bufs {
            entries.set(b.bufnr, self.to_lua(b)?)?;
        }
        let drops = self.lua.create_table()?;
        for (i, bufnr) in removed.iter().enumerate() {
            drops.set(i + 1, *bufnr)?;
        }
        let set: mlua::Function = btv.get("_set_bo_mirror")?;
        set.call((entries, drops))
    }

    /// Refresh the Rust→Lua mirror of the **global values** of the buffer-local options
    /// (`btv._bo_global`), which `vim.go` / `vim.opt_global` read — the tier a new buffer
    /// is born from. Pushed alongside [`Self::set_bo_mirror`], so a read reflects the
    /// core's current tier whoever moved it (`:set`, `:setglobal`, `vim.o`).
    pub fn set_bo_global_mirror(&self, g: &BoGlobalMirror) -> mlua::Result<()> {
        let btv = self.btv()?;
        let entry = self.to_lua(g)?;
        let set: mlua::Function = btv.get("_set_bo_global")?;
        set.call(entry)
    }

    /// Refresh the Rust→Lua mirror of the **global values** of the window-local options
    /// (`btv._wo_global`), which `vim.go` / `vim.opt_global` read. Pushed beside
    /// [`Self::set_bo_global_mirror`].
    pub fn set_wo_global_mirror(&self, g: &WoGlobalMirror) -> mlua::Result<()> {
        let btv = self.btv()?;
        let entry = self.to_lua(g)?;
        let set: mlua::Function = btv.get("_set_wo_global")?;
        set.call(entry)
    }

    /// Refresh the Rust→Lua global-option mirror (`btv._go_mirror = { ignorecase,
    /// smartcase, wrapscan, hlsearch, incsearch, showtabline, laststatus,
    /// statusline, tabline }`) that `vim.o` reads for the wired global options.
    /// Pushed alongside the buffer mirror before any Lua that can read options, so a
    /// read reflects the core's current value — the default until set, and a value
    /// set through the `:set` ex path, not just one written from Lua.
    pub fn set_go_mirror(&self, go: &GoMirror) -> mlua::Result<()> {
        let btv = self.btv()?;
        let entry = self.to_lua(go)?;
        let set: mlua::Function = btv.get("_set_go_mirror")?;
        set.call(entry)
    }

    /// Refresh the Rust→Lua workspace-option mirror (`btv._wso_mirror[name] = value`) that
    /// `btv.wso` reads — the per-workspace overrides currently in effect (a usually-empty
    /// `canonical name → value` map). Pushed each frame alongside [`Self::set_go_mirror`]
    /// so a `btv.wso.foo` read reflects the core's overlay (including overrides restored from
    /// the workspace shada, not just ones written this session). Replaces the whole table.
    pub fn set_wso_mirror(
        &self,
        overrides: &[(String, crate::ops::OptionValue)],
    ) -> mlua::Result<()> {
        use crate::ops::OptionValue;
        let btv = self.btv()?;
        let entries = self.lua.create_table()?;
        for (name, value) in overrides {
            match value {
                OptionValue::Bool(b) => entries.set(name.as_str(), *b)?,
                OptionValue::Number(n) => {
                    entries.set(name.as_str(), crate::convert::lua_number(*n))?
                }
                OptionValue::String(s) => entries.set(name.as_str(), s.as_str())?,
            }
        }
        let set: mlua::Function = btv.get("_set_wso_mirror")?;
        set.call(entries)
    }

    /// Refresh the Rust→Lua register mirror (`btv._registers[name] = { text, type
    /// }`, `type` being `"v"` charwise / `"V"` linewise) that `vim.fn.getreg` /
    /// `getregtype` read. Pushed alongside the buffer mirror before any Lua that
    /// can read registers, so a read reflects the core's register file (including
    /// the read-only specials the caller folds in). Keyed by the single-char
    /// register name as a string.
    pub fn set_reg_mirror(&self, regs: &[(char, String, bool)]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let entries = self.lua.create_table()?;
        for (name, text, linewise) in regs {
            let entry = self.lua.create_table()?;
            entry.set("text", text.as_str())?;
            entry.set("type", if *linewise { "V" } else { "v" })?;
            entries.set(name.to_string(), entry)?;
        }
        let set: mlua::Function = btv.get("_set_reg_mirror")?;
        set.call(entries)
    }

    /// Refresh only the read-only special registers (`%` `/` `:` `.`) on the
    /// existing `btv._registers` table. The companion to
    /// [`set_reg_mirror`](Self::set_reg_mirror) for the common tick where the stored
    /// register file did not change but a special did (`.` moves on every keystroke
    /// of an insert) — a full push would re-copy every stored register's text to
    /// carry four short strings.
    pub fn set_reg_specials(&self, regs: &[(char, String, bool)]) -> mlua::Result<()> {
        let btv = self.btv()?;
        let entries = self.lua.create_table()?;
        for (name, text, linewise) in regs {
            let entry = self.lua.create_table()?;
            entry.set("text", text.as_str())?;
            entry.set("type", if *linewise { "V" } else { "v" })?;
            entries.set(name.to_string(), entry)?;
        }
        let set: mlua::Function = btv.get("_set_reg_specials")?;
        set.call(entries)
    }

    /// Refresh the `btv._macro_state` mirror the keyboard-macro verbs read:
    /// `recording` is the register `<F2>` is recording into and `executing` the one
    /// a `<F3>` playback is running, each absent when idle. Backs
    /// `btv.macro.recording()` / `btv.macro.executing()` and their `vim.fn`
    /// aliases.
    pub fn set_macro_state(
        &self,
        recording: Option<char>,
        executing: Option<char>,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let t = self.lua.create_table()?;
        if let Some(reg) = recording {
            t.set("recording", reg.to_string())?;
        }
        if let Some(reg) = executing {
            t.set("executing", reg.to_string())?;
        }
        let set: mlua::Function = btv.get("_set_macro_state")?;
        set.call(t)
    }

    /// Refresh the `btv._marks` mirror that `btv.mark.list` (and the `marks` picker)
    /// read — the current buffer's marks, the globals, and the numbered marks, each
    /// with the fields a jump needs. `line`/`col` are 0-based, matching the core.
    pub fn set_marks_mirror(
        &self,
        marks: &[bemtvi_core::editor::MarkMirrorEntry],
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let arr = self.lua.create_table()?;
        for (i, m) in marks.iter().enumerate() {
            let e = self.lua.create_table()?;
            e.set("name", m.name.to_string())?;
            e.set("bufnr", lua_int(m.bufnr as i64))?;
            e.set("line", lua_int(m.line as i64))?;
            e.set("col", lua_int(m.col as i64))?;
            e.set("path", m.path.as_str())?;
            e.set("text", m.text.as_str())?;
            arr.set(i + 1, e)?;
        }
        let set: mlua::Function = btv.get("_set_marks_mirror")?;
        set.call(arr)
    }

    /// Refresh the `btv._qflist` mirror that `vim.fn.getqflist()` reads. Each entry
    /// is one dict in list order (`{filename, lnum, col, text, type, …}`); the
    /// prelude stores the array and the title behind `btv._qflist`.
    pub fn set_qflist_mirror(&self, items: &[QfMirror], title: &str) -> mlua::Result<()> {
        let btv = self.btv()?;
        let arr = self.lua.create_table()?;
        for (i, it) in items.iter().enumerate() {
            let e = self.lua.create_table()?;
            e.set("filename", it.filename.as_str())?;
            e.set("bufnr", it.bufnr)?;
            e.set("module", it.module.as_str())?;
            e.set("lnum", it.lnum)?;
            e.set("end_lnum", it.end_lnum)?;
            e.set("col", it.col)?;
            e.set("end_col", it.end_col)?;
            e.set("vcol", it.vcol)?;
            e.set("nr", it.nr)?;
            e.set("pattern", it.pattern.as_str())?;
            e.set("text", it.text.as_str())?;
            e.set("type", it.typ.as_str())?;
            e.set("valid", it.valid)?;
            arr.set(i + 1, e)?;
        }
        let set: mlua::Function = btv.get("_set_qflist_mirror")?;
        set.call((arr, title))
    }

    /// Reset the per-window location-list mirror (`btv._loclist`) so a window that
    /// lost its loclist drops out; call before re-pushing the live ones with
    /// [`Self::set_loclist_mirror`].
    pub fn clear_loclist_mirror(&self) -> mlua::Result<()> {
        let clear: mlua::Function = self.btv()?.get("_clear_loclist_mirror")?;
        clear.call(())
    }

    /// Refresh window `win`'s slot in the `btv._loclist` mirror — the location-list
    /// twin of [`Self::set_qflist_mirror`], read by `vim.fn.getloclist(win)`.
    pub fn set_loclist_mirror(
        &self,
        win: u64,
        items: &[QfMirror],
        title: &str,
    ) -> mlua::Result<()> {
        let btv = self.btv()?;
        let arr = self.lua.create_table()?;
        for (i, it) in items.iter().enumerate() {
            let e = self.lua.create_table()?;
            e.set("filename", it.filename.as_str())?;
            e.set("bufnr", it.bufnr)?;
            e.set("module", it.module.as_str())?;
            e.set("lnum", it.lnum)?;
            e.set("end_lnum", it.end_lnum)?;
            e.set("col", it.col)?;
            e.set("end_col", it.end_col)?;
            e.set("vcol", it.vcol)?;
            e.set("nr", it.nr)?;
            e.set("pattern", it.pattern.as_str())?;
            e.set("text", it.text.as_str())?;
            e.set("type", it.typ.as_str())?;
            e.set("valid", it.valid)?;
            arr.set(i + 1, e)?;
        }
        let set: mlua::Function = btv.get("_set_loclist_mirror")?;
        set.call((win, arr, title))
    }

    /// Refresh the Rust→Lua `vim.v` mirror with the editor-sourced predefined
    /// variables (`v:count` / `v:count1` / `v:register` / `v:operator`), pushed
    /// alongside the buffer mirror before any Lua that can read them. `v:vim_did_enter`
    /// is sticky (set once via [`Self::set_vim_did_enter`]) and deliberately not
    /// touched here, so the per-tick refresh can't clear it.
    pub fn set_v_mirror(
        &self,
        count: u64,
        count1: u64,
        register: &str,
        operator: &str,
    ) -> mlua::Result<()> {
        let set: mlua::Function = self.btv()?.get("_set_v_mirror")?;
        set.call((count, count1, register, operator))
    }

    /// Set `v:vim_did_enter` (`1` once the startup VimEnter point passes). Sticky:
    /// the per-tick [`Self::set_v_mirror`] preserves it.
    pub fn set_vim_did_enter(&self, entered: bool) -> mlua::Result<()> {
        let set: mlua::Function = self.btv()?.get("_set_vim_did_enter")?;
        set.call(entered)
    }

    /// Mirror the attaching client's terminal capabilities into `btv.ui.caps()`.
    /// Refreshed at every UI attach, right before the `UIEnter` autocmd fires, so a
    /// handler reads the capabilities of the client that just arrived. A plugin gates
    /// a `<C-h>` / `<C-i>` / `<C-m>` / `<C-[>` mapping on `keyboard_protocol`: without
    /// it the terminal can't tell those from `<BS>` / `<Tab>` / `<CR>` / `<Esc>`, so
    /// the mapping would shadow the named key.
    ///
    /// `key_labels` are the client's chord substitutions — `("<C-w>", "<A-w>")` says
    /// this client only delivers `<C-w>` when the user presses `Alt+w`, so anything
    /// that *displays* that key should name the pressable one. Passed as pairs and
    /// folded into a map Lua-side.
    ///
    /// `client` is the kind of client (`"tui"`, `"gui"`, `"web"`, or `""` when it
    /// didn't say), the same name `'modeless'` is gated on. `platform` is its OS
    /// (`"macos"`, `"linux"`, `"windows"`, or `""`).
    pub fn set_ui_caps(
        &self,
        client: &str,
        platform: &str,
        keyboard_protocol: bool,
        truecolor: bool,
        osc52: bool,
        key_labels: &[(String, String)],
    ) -> mlua::Result<()> {
        let set: mlua::Function = self.btv()?.get("_set_ui_caps")?;
        let flat = self.lua.create_table()?;
        for (chord, label) in key_labels {
            flat.push(chord.as_str())?;
            flat.push(label.as_str())?;
        }
        set.call((keyboard_protocol, truecolor, osc52, flat, client, platform))
    }

    /// Mirror the focused window cursor's screen position (1-based row/col, the
    /// whole-screen coordinates `vim.fn.screenrow()` / `vim.fn.screencol()`
    /// return), pushed alongside the buffer mirror. A popup plugin reads them to
    /// keep its popup from covering the cursor.
    /// Mirror the last mouse event's resolved position (`btv._mouse_pos`, backing
    /// `vim.fn.getmousepos()`): the global screen cell, the window it lands in, the
    /// window-relative cell, and the buffer line/column — all 1-based, `0` off a
    /// window's text. Pushed alongside the buffer mirror so a mouse mapping reads the
    /// clicked position rather than the cursor.
    #[allow(clippy::too_many_arguments)]
    pub fn set_mouse_pos(
        &self,
        screenrow: u64,
        screencol: u64,
        winid: u64,
        winrow: u64,
        wincol: u64,
        line: u64,
        column: u64,
    ) -> mlua::Result<()> {
        let set: mlua::Function = self.btv()?.get("_set_mouse_pos")?;
        set.call((screenrow, screencol, winid, winrow, wincol, line, column))
    }

    /// Refresh `btv._cur_visual_anchor`, the live selection's fixed end that
    /// `btv.pos.get("v")` / `btv.line("v")` read: `{ row, col }` (1-based row, 0-based
    /// byte col, the `btv._cur_cursor` convention) while a selection mode is active,
    /// `nil` otherwise. Pushed beside the cursor mirror.
    pub fn set_visual_anchor(&self, anchor: Option<(u64, u64)>) -> mlua::Result<()> {
        let btv = self.btv()?;
        match anchor {
            Some((row, col)) => {
                let t = self.lua.create_table()?;
                t.set("row", row)?;
                t.set("col", col)?;
                btv.set("_cur_visual_anchor", t)
            }
            None => btv.set("_cur_visual_anchor", mlua::Value::Nil),
        }
    }

    /// Refresh `btv._cur_selection`, the live selection's extent `{ s_row, s_col,
    /// e_row, e_col }` (0-based rows, byte columns, end-exclusive), or nil outside a
    /// selection. Backs `btv.win.selection()`.
    pub fn set_selection(&self, sel: Option<(u64, u64, u64, u64)>) -> mlua::Result<()> {
        let btv = self.btv()?;
        match sel {
            Some((sr, sc, er, ec)) => btv.set(
                "_cur_selection",
                self.lua.create_sequence_from([sr, sc, er, ec])?,
            ),
            None => btv.set("_cur_selection", mlua::Value::Nil),
        }
    }

    pub fn set_screen_cursor(&self, row: u64, col: u64) -> mlua::Result<()> {
        let btv = self.btv()?;
        btv.set("_cur_screenrow", row)?;
        btv.set("_cur_screencol", col)
    }

    /// Refresh the Rust→Lua tab mirror that backs `vim.api.nvim_tabpage_*` /
    /// `nvim_list_tabpages` / `nvim_get_current_tabpage`: `tabs` is one
    /// [`TabMirror`] per tab page in tabline order and `cur_tab` the active id.
    /// Pushed alongside the buffer/window mirror before any Lua that can read tab
    /// state, so a read reflects the core's current layout.
    pub fn set_tab_mirror(&self, tabs: &[TabMirror], cur_tab: u64) -> mlua::Result<()> {
        let btv = self.btv()?;
        let tab_arr = self.to_lua(tabs)?;
        let set: mlua::Function = btv.get("_set_tab_mirror")?;
        set.call((tab_arr, cur_tab))
    }

    /// Whether `name` resolves to a user command visible from buffer `bufnr`
    /// (the editor's current buffer) — a global registered via
    /// `nvim_create_user_command`, or a buffer-local one registered for `bufnr`
    /// via `nvim_buf_create_user_command`. Lets the server route a deferred
    /// `:Name …` to its Lua callback (and only in the buffer that owns it).
    pub fn has_user_command(&self, name: &str, bufnr: u64) -> bool {
        self.user_command(name, bufnr)
            .map(|v| !v.is_nil())
            .unwrap_or(false)
    }

    /// Invoke the user command `name` (resolved for buffer `bufnr`) with `args`
    /// (the text after the name). A function command is called with an opts table
    /// (`name`, `args`, `fargs`, `bang`, `line1`, `line2`, `range`); a string command
    /// is queued as an ex-command. Effects land in [`Shared`] and are drained by the
    /// server like any other chunk.
    ///
    /// `bang` is whether the typed command carried a trailing bang (`:Name!`),
    /// surfaced to a function command as `opts.bang` — so a command registered
    /// with `bang = true` can actually branch on it. (A string command is queued
    /// unchanged; its body spells its own bangs.)
    ///
    /// `range` is the invocation's explicit 0-based inclusive line range (`None` when it
    /// carried no address) and `cursor_line` the 0-based cursor line; the callback's
    /// `opts` gets neovim's 1-based `line1`/`line2` and the address count `range`
    /// (`0` without one, when both lines are the cursor's).
    ///
    /// `fargs` is `opts.fargs` when the caller split the words itself (a file-completing
    /// command expands each word on its own, so an expanded name holding a space stays
    /// one argument); `None` splits `args` on whitespace.
    #[allow(clippy::too_many_arguments)]
    pub fn run_user_command_bang(
        &self,
        name: &str,
        args: &str,
        fargs: Option<&[String]>,
        bufnr: u64,
        bang: bool,
        range: Option<(usize, usize)>,
        cursor_line: usize,
    ) -> mlua::Result<()> {
        match self.user_command(name, bufnr)? {
            mlua::Value::Function(f) => {
                let opts = self.lua.create_table()?;
                opts.set("name", name)?;
                opts.set("args", args)?;
                let fargs = match fargs {
                    Some(words) => self
                        .lua
                        .create_sequence_from(words.iter().map(String::as_str))?,
                    None => self.lua.create_sequence_from(args.split_whitespace())?,
                };
                opts.set("fargs", fargs)?;
                opts.set("bang", bang)?;
                let (line1, line2, count) = match range {
                    Some((lo, hi)) => (lo, hi, if lo == hi { 1 } else { 2 }),
                    None => (cursor_line, cursor_line, 0),
                };
                opts.set("line1", line1 + 1)?;
                opts.set("line2", line2 + 1)?;
                opts.set("range", count)?;
                f.call::<()>(opts)?;
                Ok(())
            }
            mlua::Value::String(s) => {
                self.shared
                    .borrow_mut()
                    .sequenced
                    .push(Sequenced::Command(s.to_string_lossy()));
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Whether the user command `name` (resolved for buffer `bufnr`) completes file or
    /// directory names (`complete = "file"` / `"dir"`), so its argument gets vim's
    /// filename expansion (`%`, `#`, `~`) before dispatch.
    pub fn user_command_expands_files(&self, name: &str, bufnr: u64) -> mlua::Result<bool> {
        let f: mlua::Function = self.btv()?.get("_user_command_expands_files")?;
        f.call((name, bufnr))
    }

    /// Resolve `name` to its command entry (function or string) for buffer
    /// `bufnr`, letting a buffer-local command for that buffer shadow a global of
    /// the same name — `btv._resolve_user_command` owns the precedence.
    fn user_command(&self, name: &str, bufnr: u64) -> mlua::Result<mlua::Value> {
        let resolve: mlua::Function = self.btv()?.get("_resolve_user_command")?;
        resolve.call((name, bufnr))
    }
}

/// Read one `btv._keymaps` entry into a [`RawKeymap`].
fn read_keymap(entry: &Table) -> mlua::Result<RawKeymap> {
    let modes = entry
        .get::<Option<Vec<String>>>("modes")?
        .unwrap_or_default();
    let lhs: String = entry.get("lhs")?;
    let noremap = entry.get::<Option<bool>>("noremap")?.unwrap_or(true);
    let buffer = entry.get::<Option<u64>>("buffer")?;
    let desc = entry.get::<Option<String>>("desc")?;
    let nowait = entry.get::<Option<bool>>("nowait")?.unwrap_or(false);
    let silent = entry.get::<Option<bool>>("silent")?.unwrap_or(false);
    let expr = entry.get::<Option<bool>>("expr")?.unwrap_or(false);
    let default = entry.get::<Option<bool>>("default")?.unwrap_or(false);
    let seq = entry.get::<Option<u64>>("id")?.unwrap_or(0);
    let rhs_tbl: Table = entry.get("rhs")?;
    let kind: String = rhs_tbl.get("kind")?;
    let rhs = if kind == "lua" {
        RawRhs::Lua(rhs_tbl.get::<u64>("id")?)
    } else {
        RawRhs::Str(rhs_tbl.get::<String>("str")?)
    };
    Ok(RawKeymap {
        modes,
        lhs,
        rhs,
        noremap,
        buffer,
        desc,
        nowait,
        silent,
        expr,
        default,
        seq,
    })
}
