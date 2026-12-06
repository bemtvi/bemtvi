//! Text buffers, backed by a rope.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::Result;
use ropey::{LineType, Rope};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

use crate::host::{FileStat, HostFs};

/// The line-break convention bemtvi counts rows by: `\n` alone, as tree-sitter does.
/// The rope only ever holds `\n` breaks — a file is normalized on read (a Dos `\r\n` or
/// a Mac `\r` becomes `\n`, see [`normalize_eol`]) and converted back on write — so a
/// `\r` in it is a character of its line, which paints as `^M`, as in vim. Everything that
/// counts the editor's rows (undo, the treesitter engine, the browser edit host) uses this
/// one constant. LSP is the exception: its protocol counts a lone `\r` as a line end too,
/// so LSP positions convert through byte offsets. (ropey's `metric_lines_lf` feature.)
pub const LINE_TYPE: LineType = LineType::LF;

/// The line ends the LSP protocol counts: `\n`, `\r\n`, and a lone `\r`, which the
/// editor holds as a character of its line ([`LINE_TYPE`]). Language servers count rows
/// this way, so an LSP position converts to and from the editor's rows through byte
/// offsets (the `lsp_line_*` methods on [`Buffer`]). (ropey's `metric_lines_lf_cr`.)
pub const LSP_LINE_TYPE: LineType = LineType::LF_CR;

/// A single content mutation, recorded so out-of-process consumers (the
/// treesitter syntax worker) can reparse **incrementally**. The byte offsets and
/// `(row, byte-column)` points are exactly tree-sitter's `InputEdit` shape: a
/// region `[start_byte, old_end_byte)` of the previous text became
/// `[start_byte, new_end_byte)` after the edit. `text` is the inserted bytes
/// (empty for a pure deletion), which lets a shadow buffer apply the same change
/// without re-sending the whole file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BufferEdit {
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
    /// `(row, byte-column)` at `start_byte`, before the edit.
    pub start_point: (usize, usize),
    /// `(row, byte-column)` at `old_end_byte`, before the edit.
    pub old_end_point: (usize, usize),
    /// `(row, byte-column)` at `new_end_byte`, after the edit.
    pub new_end_point: (usize, usize),
    /// Bytes inserted at `start_byte` (`""` for a deletion).
    pub text: String,
}

/// The set of mutations a [`Buffer`] accumulated since the last drain, plus a
/// `resync` flag set when the whole rope was replaced (undo/redo, `:e`) — a case
/// where sending deltas isn't worth it and the consumer should re-sync from the
/// full text instead.
#[derive(Debug, Clone, Default)]
pub struct EditBatch {
    pub edits: Vec<BufferEdit>,
    pub resync: bool,
}

impl EditBatch {
    /// Nothing changed since the last drain (no deltas and no resync).
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty() && !self.resync
    }
}

// The buffer's last-seen on-disk snapshot is a [`crate::host::FileStat`],
// captured at [`Buffer::from_file`] and refreshed after every successful
// [`Buffer::write`]. Comparing the live filesystem against it ([`Buffer::disk_changed`])
// tells whether something *other* than this editor touched the file, so `:w` can
// refuse to clobber an outside edit (vim's `b_mtime` / `b_orig_size` pair). The
// stat itself is taken through the injected [`HostFs`], not `std::fs`.

/// What **kind** of buffer this is — the single identity marker that replaces the
/// former grab-bag of parallel `Option`/`bool` fields (`dir` / `view` / `terminal` /
/// `image`). Every kind other than [`Ordinary`](BufferKind::Ordinary) is a
/// **non-ordinary** buffer whose content is owned by something other than the user
/// (the filesystem, a plugin, a PTY child, an image file) and is therefore read-only
/// at the edit chokepoints — see [`Buffer::read_only`], which is now simply "the kind
/// isn't `Ordinary`."
///
/// Each non-ordinary kind is an ordinary `nomodifiable` buffer-in-a-window: normal-mode
/// motions / search / `:` flow through unchanged and edits are refused with `E21`; only
/// its one or two activation keys are special, installed as buffer-local maps off its
/// filetype (the vim ftplugin model). The quickfix / location-list display buffers are
/// *also* read-only but are **not** a `BufferKind` — they live in an `Editor`-side
/// registry (`qf_bufnr` / `Window.loclist_bufnr`), so `modifiable()` checks them
/// separately. (Auxiliary per-kind state that mutates independently of identity —
/// a terminal's `terminal_title`, an image preview's `image_gen` — stays in its own
/// `Buffer` field rather than riding the enum payload.)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BufferKind {
    /// An ordinary, editable file / scratch buffer. The common case. The file
    /// explorer's directory listing is also an ordinary buffer — a pure-Lua plugin
    /// (`prelude/explorer.lua`, vim's netrw) fills it via `BufReadCmd` + `btv.fs` and
    /// holds it read-only with the `'modifiable'` option, so the core has no
    /// directory-buffer kind.
    #[default]
    Ordinary,
    /// A **plugin-owned view** (`btv.view`) — a plugin-controlled content surface (the
    /// file-tree / list-widget generalization of the bottom panel). The payload is the
    /// Lua-allocated view handle id its `set_lines` / `mount` / `on_select` address it
    /// by; its `<CR>` → [`crate::editor::Editor::apply_view_action`] `on_select` is a
    /// buffer-local map installed at view creation.
    View(u64),
    /// A **terminal job** buffer — its lines mirror a live PTY child's screen and
    /// scrollback, pushed in by [`crate::editor::Editor::terminal_update`]. Non-file
    /// (a `:w` refuses, no disk backing); in [`crate::mode::Mode::Terminal`] keystrokes
    /// forward to the child, in Normal mode it reads as read-only text for scroll / yank.
    /// The display title rides the separate [`Buffer::terminal_title`] field.
    Terminal,
    /// An **image opened for preview** (`'imagepreview'`): bound to an image file whose
    /// bytes are deliberately *not* read into the rope — the client renders the picture
    /// ([`crate::view::WindowView::image`]) and the rope stays the empty `"\n"`. The
    /// off-tick reload counter rides the separate [`Buffer::image_gen`] field.
    Image,
}

/// A text buffer.
///
/// Indices are **byte offsets** into the underlying UTF-8 (ropey 2.0's native
/// metric — and the same model vim uses for columns). Invariant: the rope
/// always ends with a trailing `\n`, so an empty buffer is `"\n"` (a single
/// empty editable line) and the number of *editable* lines is
/// `rope.len_lines() - 1`; the final phantom line is never edited or displayed.
///
/// Mutations go through [`Buffer::insert`] / [`Buffer::remove`] (and
/// [`Buffer::insert_char`]) rather than touching `text` directly, so every change
/// is journaled as a [`BufferEdit`] for incremental treesitter reparsing and
/// `changedtick` is kept current.
pub struct Buffer {
    pub text: Rope,
    pub path: Option<PathBuf>,
    pub modified: bool,
    /// Buffer-local options (indentation: `tabstop`/`shiftwidth`/`expandtab`),
    /// independent per buffer so two files can indent differently. Set through
    /// `:set`/`:setlocal` or `vim.bo`, read by the editor when it renders tabs
    /// and inserts indentation.
    pub options: crate::options::BufferOptions,
    /// Monotonic change counter (neovim's `b:changedtick`), bumped on every
    /// mutation. Lets a consumer cheaply tell whether the buffer changed.
    pub changedtick: u64,
    /// Monotonic write counter, bumped on every successful [`Buffer::write`]
    /// (`:w`). The save analogue of `changedtick`: a consumer mirrors it to tell,
    /// without heuristics, exactly when the buffer was saved (drives LSP
    /// `didSave`; a hook future `BufWritePost` autocmds can read too).
    pub save_tick: u64,
    /// Journal of edits since the last [`Buffer::take_edits`] (the treesitter
    /// worker's stream).
    edits: Vec<BufferEdit>,
    /// Set when the entire rope was replaced (undo/redo/reload), so deltas are
    /// meaningless and a full re-sync is required.
    resync: bool,
    /// The buffer has **no lines**: a removal of whole lines took its last one (`ggdG`,
    /// `dd` on the only line, `:%d`). vim's `ML_EMPTY`, a state of its own beside
    /// `'endofline'`: the rope still holds one empty line, but the document is empty
    /// and a write produces 0 bytes. Only meaningful while the rope is that one empty
    /// line; any insertion leaves it. Read through [`Buffer::has_no_lines`].
    pub no_lines: bool,
    /// A **second**, independent edit journal drained by [`Buffer::take_lsp_edits`]
    /// for the LSP `didChange` stream. The treesitter worker and the LSP client
    /// consume edits at different rates — the worker coalesces while a parse is in
    /// flight, the LSP client emits a `didChange` every frame — so one destructive
    /// journal would let whichever drains first (the syntax sync runs first) starve
    /// the other, freezing the language server's copy of the document. Recording
    /// each edit into both journals keeps the two drain cursors independent.
    lsp_edits: Vec<BufferEdit>,
    /// `resync` for the LSP journal (whole-rope replacement: undo/redo/reload).
    lsp_resync: bool,
    /// A **third** independent edit journal drained by
    /// [`Buffer::take_lua_ts_edits`], which the server projects into neovim's
    /// `on_bytes` byte-delta tuples for the Lua side (distinct from the native
    /// highlight engine, which drains [`Buffer::take_edits`]). Kept separate for the
    /// same reason `lsp_edits` is: the consumers drain at different moments (the
    /// native engine on the sync editor path, this one on the async server side
    /// before any Lua runs), so one destructive journal would let whichever drains
    /// first starve the other.
    lua_ts_edits: Vec<BufferEdit>,
    /// `resync` for the Lua-treesitter journal (whole-rope replacement → the Lua
    /// side must fully reparse via a reload, not replay deltas onto its trees).
    lua_ts_resync: bool,
    /// A **fourth** edit journal, drained by [`Buffer::take_jump_edits`], feeding
    /// the editor's per-window jumplist line-adjustment: a `<C-o>` target on a line
    /// pushed down/up by an edit above it must move with the text (vim's
    /// `mark_adjust`). The jumplist lives on the window (not the buffer), so it
    /// can't ride [`Buffer::record`]'s `shift_marks` like the buffer-local marks do;
    /// instead the editor drains these points and shifts the entries itself. Kept
    /// separate from the other journals for the usual reason — independent drain
    /// timing must not let one consumer starve another.
    jump_edits: Vec<BufferEdit>,
    /// A **fifth** independent edit journal, drained by
    /// [`Buffer::take_mirror_edits`], feeding the Rust→Lua buffer mirror
    /// (`btv._bufs`): the server folds the batch into one replaced line span so the
    /// mirror ships only the rows that changed instead of re-serializing the whole
    /// buffer on every edit. Separate for the usual reason — the `on_bytes` stream
    /// already drains `lua_ts_edits` in the same pass (see the server's
    /// `push_buf_mirror`), and one destructive journal would let whichever drains
    /// first starve the other. See
    /// `docs/plans/2026-08-07-incremental-buffer-mirror.md`.
    mirror_edits: Vec<BufferEdit>,
    /// `resync` for the mirror journal (whole-rope replacement → the mirror must be
    /// pushed in full, since deltas against the old rope are meaningless).
    mirror_resync: bool,
    /// A **sixth** independent edit journal, drained by
    /// [`Buffer::take_fold_edits`], feeding the *computed* fold sources
    /// (`foldmethod=indent`/`marker`, and a generic Lua `'foldexpr'`). Each of those
    /// derives one value per line from that line's text alone, so an edit
    /// invalidates only the rows it touched; the editor splices its cached per-line
    /// inputs from this journal instead of re-reading (or re-evaluating) the whole
    /// buffer on every keystroke. Separate for the usual reason — the other five
    /// consumers drain at their own moments, and one destructive journal would let
    /// whichever drains first starve the rest. See
    /// `docs/plans/2026-08-08-per-keystroke-costs-round-2.md`.
    fold_edits: Vec<BufferEdit>,
    /// `resync` for the fold journal (whole-rope replacement → the cached per-line
    /// fold inputs are meaningless and must be rebuilt).
    fold_resync: bool,
    /// Buffer-anchored extmarks (highlight-layering marks set via
    /// `nvim_buf_set_extmark`), partitioned by namespace. Their byte anchors are
    /// shifted on every edit through [`Buffer::record`] and dropped wholesale on
    /// [`Buffer::mark_resync`]. See [`crate::extmark`].
    pub extmarks: crate::extmark::ExtmarkStore,
    /// The server's LSP inlay hints as `line -> [(byte column, width)]`: all the core
    /// needs of them, for [`inline_splices`](Self::inline_splices). Replaced whole by
    /// [`set_inlay_splices`](Self::set_inlay_splices) when the hints change.
    inlay_splices: std::collections::BTreeMap<usize, Vec<(usize, usize)>>,
    /// Buffer-local marks `a`–`z` (`m{a-z}` set, `` `{x} `` / `'{x}` jump), each a
    /// `(line, byte-column)` position. They live on the buffer — not the window —
    /// so they follow it across switches, matching vim. Like [`extmarks`], they are
    /// kept current through the single edit choke point [`Buffer::record`]: a line
    /// inserted/deleted above a mark shifts its line, text inserted/deleted earlier
    /// in its line shifts its column, and deleting the marked line drops the mark
    /// (so a later jump fails loudly rather than landing somewhere stale). Dropped
    /// wholesale on [`Buffer::mark_resync`] and restored from the undo snapshot on
    /// undo/redo, exactly as `extmarks` are. (Routing/validation lives in
    /// [`crate::editor::marks`]; global `A`–`Z` marks live on the editor.)
    pub marks: HashMap<char, (usize, usize)>,
    /// The kind of the last Visual selection left in this buffer — `Visual`
    /// (charwise) or `VisualLine` (linewise) — stamped alongside the `` `< `` /
    /// `` `> `` selection marks when Visual mode is left. `gv` reads it to restore
    /// the selection's *shape*, which the position-only marks can't encode (a
    /// charwise and a linewise selection can cover the very same line span).
    /// `None` until a Visual selection has ever been made here. (Set in
    /// [`crate::editor::marks::Editor::record_visual_marks`].)
    pub last_visual: Option<crate::mode::Mode>,
    /// The **change list** — positions of the changes made in this buffer, oldest
    /// first, navigated with `g;` (older) / `g,` (newer) and listed by `:changes`.
    /// Per-buffer like vim's, and like the buffer-local marks it rides
    /// [`Buffer::record`]: each entry shifts as later edits move its line, and an
    /// entry whose line is deleted is dropped. Coalesced by line — editing the same
    /// line repeatedly keeps one entry at the latest column — and capped at 100. Its
    /// head is the `` `. `` last-change mark. Reset by [`Buffer::mark_resync`] and
    /// snapshotted/restored across undo with [`marks`](Buffer::marks).
    pub changelist: Vec<(usize, usize)>,
    /// The `g;`/`g,` navigation pointer into [`changelist`](Buffer::changelist):
    /// `changelist.len()` means "at the newest change / not navigating"; a new
    /// change resets it there.
    pub changelistidx: usize,
    /// The byte span `[start, end)` (in current coordinates) covered by the edits
    /// since [`Buffer::take_change_span`] last drained it: each edit unions its new
    /// text into the span, and later edits shift it. The editor turns it into the
    /// `` `[ `` / `` `] `` marks for a command that did not set them itself.
    change_span: Option<(usize, usize)>,
    /// What **kind** of buffer this is — the single identity marker (replacing the
    /// former `dir` / `view` / `terminal` / `image` grab-bag). [`BufferKind::Ordinary`]
    /// for every editable file/scratch buffer; a non-ordinary variant carries the
    /// explorer dir path / view id and makes [`Buffer::read_only`] true. See
    /// [`BufferKind`] for the per-kind details.
    pub kind: BufferKind,
    /// True once this buffer hosted a terminal whose child exited — the kind
    /// flipped back to [`BufferKind::Ordinary`] at exit ([`Editor::terminal_closed`]),
    /// but the server keeps a per-line color capture for the dead buffer's rendering
    /// (`terminal_frozen`) that only a wipe tears down. Wiping a buffer with this set
    /// must therefore still enqueue the terminal Kill (which drops the capture); the
    /// daemon's kill is a tolerant no-op for a dead PTY. Lives for the buffer's whole
    /// life — it is only ever set, never cleared.
    pub was_terminal: bool,
    /// A terminal-job buffer's display name — the child's window title (the OSC
    /// `\e]0;…`/`\e]2;…` sequence a shell or program sets, e.g. `user@host: ~/dir` or
    /// `vim README.md`), surfaced as the buffer name in the statusline. Seeded from the
    /// spawned command at [`crate::editor::Editor::open_terminal`] and updated as the
    /// child changes it. `None` for every non-terminal buffer.
    pub terminal_title: Option<String>,
    /// A [`BufferKind::View`] plugin view's display name — the `name` passed to
    /// `btv.view.create{ name = … }`, surfaced as the buffer name in the statusline and
    /// the tab label (a view has no file [`path`](Buffer::path), so without this it
    /// reads `[No Name]`). The view analogue of [`terminal_title`](Buffer::terminal_title);
    /// `None` for every non-view buffer (and a view created without a name).
    pub view_name: Option<String>,
    /// A monotonic version for an **off-tick image preview** (a [`BufferKind::Image`]
    /// whose bytes are *not* read into the rope — the client renders the picture, see
    /// [`Buffer::from_image_file`] and [`crate::view::WindowView::image`]) with
    /// no [`disk`](Buffer::disk) stat — the daemon/WASM open path, which can't stat
    /// synchronously). Bumped each time the buffer is (re)marked an image preview
    /// (`enqueue_open`), it's projected as the [`crate::view::ImageView`]'s version so
    /// the client re-fetches/re-decodes on a reopen (`:e`) or a watch-driven reload —
    /// the off-tick analogue of the native path's "re-decode when (size, mtime)
    /// moved". `0` and unused for an ordinary buffer or a *local* image preview (which
    /// carries a real disk stat instead).
    pub image_gen: u64,
    /// The file as last seen on disk (mtime + size), captured on read and
    /// refreshed on each successful [`Buffer::write`]. Drives
    /// [`Buffer::disk_changed`], which lets the editor refuse to overwrite a file
    /// that changed underneath us. `None` until we observe an on-disk file (a
    /// scratch buffer, or a `:e new-file` whose target doesn't exist yet).
    disk: Option<FileStat>,
    /// Off-tick (daemon / web) only: the remote watch reported that the bound file
    /// drifted from [`disk`](Self::disk) — the fact a local `:w` would learn by
    /// re-statting, which the off-tick editor can't do on the tick. Cleared whenever the
    /// baseline is re-taken (a read landing, a write ack).
    disk_drift: bool,
}

impl Default for Buffer {
    fn default() -> Self {
        Buffer::empty()
    }
}

/// How many times [`read_consistent`] re-reads a file that moved under it before
/// settling for the conservative baseline. Three covers a writer's truncate window
/// with room to spare; a file being rewritten in a tight loop is not something a
/// single read can win against, and the stale stat it falls back to means the next
/// change check simply tries again.
const TORN_READ_RETRIES: usize = 3;

/// Read `path`'s bytes together with the on-disk snapshot they actually belong to:
/// stat, read, stat again, and retry while the two stats disagree.
///
/// A writer that truncates in place rather than renaming — a shell `>` redirect, a
/// build step, most things that are not another editor — leaves a window where the
/// bytes on disk match neither the file before nor the file after. Reading in that
/// window yields truncated text, and the trap is what gets recorded alongside it: pair
/// truncated text with the *finished* write's mtime and size and every later change
/// check answers "unchanged", so the buffer keeps the truncation for good — and a `:w`
/// from there puts that truncation back over the real file.
///
/// On an exhausted budget it returns the **pre-read** stat, so the baseline errs stale
/// rather than too-new: stale re-detects and reloads, too-new can never notice
/// anything again. `None` bytes means the file does not exist.
fn read_consistent(path: &Path, fs: &dyn HostFs) -> Result<(Option<Vec<u8>>, Option<FileStat>)> {
    use std::io::Read;
    let mut before = fs.stat(path);
    for attempt in 1..=TORN_READ_RETRIES {
        let bytes = if fs.exists(path) {
            let mut bytes = Vec::new();
            fs.open_read(path)?.read_to_end(&mut bytes)?;
            Some(bytes)
        } else {
            None
        };
        let after = fs.stat(path);
        if after == before || attempt == TORN_READ_RETRIES {
            return Ok((bytes, before));
        }
        // The file moved while we were reading it; try again against what it is now.
        before = after;
    }
    unreachable!("the loop returns on its final attempt")
}

impl Buffer {
    pub fn empty() -> Self {
        Buffer {
            text: Rope::from_str("\n"),
            path: None,
            modified: false,
            options: crate::options::BufferOptions::default(),
            changedtick: 0,
            save_tick: 0,
            edits: Vec::new(),
            resync: false,
            no_lines: false,
            lsp_edits: Vec::new(),
            lsp_resync: false,
            lua_ts_edits: Vec::new(),
            lua_ts_resync: false,
            jump_edits: Vec::new(),
            mirror_edits: Vec::new(),
            mirror_resync: false,
            fold_edits: Vec::new(),
            fold_resync: false,
            changelist: Vec::new(),
            changelistidx: 0,
            change_span: None,
            extmarks: crate::extmark::ExtmarkStore::default(),
            inlay_splices: std::collections::BTreeMap::new(),
            marks: HashMap::new(),
            last_visual: None,
            kind: BufferKind::Ordinary,
            was_terminal: false,
            terminal_title: None,
            view_name: None,
            image_gen: 0,
            disk: None,
            disk_drift: false,
        }
    }

    /// An empty buffer bound to `path` without touching the filesystem — the
    /// fallback for a file that exists but can't be read (a directory, a
    /// permission error, invalid UTF-8). Preserving the name means a later `:w`
    /// targets the file the user asked for rather than a stray scratch buffer.
    pub fn named(path: impl Into<PathBuf>) -> Self {
        Buffer {
            path: Some(path.into()),
            ..Buffer::empty()
        }
    }

    /// Bind (or clear) the buffer's file path without touching its contents.
    ///
    /// The usual ways a buffer gets a name are [`Buffer::from_file`] and `:w {path}`
    /// ([`Buffer::write`]). This is the setter for the *in-memory* open/save paths
    /// that have no filesystem to go through — notably the browser/WASM build, where
    /// the File System Access API supplies the bytes and the name out of band.
    pub fn set_path(&mut self, path: Option<PathBuf>) {
        self.path = path;
    }

    /// Whether this buffer is **read-only** by virtue of its [`kind`](Buffer::kind) —
    /// i.e. any kind other than [`BufferKind::Ordinary`] (a directory listing, a
    /// plugin-owned view, a live terminal mirror, or an image preview). Each is a
    /// non-ordinary buffer whose content is owned by something other than the user
    /// (the filesystem, a plugin, a PTY child, an image file), so the edit chokepoints
    /// refuse mutations with `E21` via [`crate::editor::Editor::modifiable`]. The
    /// quickfix/loclist display buffers are *also* read-only but aren't a `BufferKind`
    /// (they live in an `Editor`-side registry), so `modifiable()` checks them
    /// separately.
    pub fn read_only(&self) -> bool {
        !matches!(self.kind, BufferKind::Ordinary)
    }

    /// The view handle id when this is a [`BufferKind::View`] plugin view, else `None`.
    pub fn view_id(&self) -> Option<u64> {
        match self.kind {
            BufferKind::View(id) => Some(id),
            _ => None,
        }
    }

    /// Whether this is a [`BufferKind::Terminal`] job buffer.
    pub fn is_terminal(&self) -> bool {
        matches!(self.kind, BufferKind::Terminal)
    }

    /// Whether this is a [`BufferKind::Image`] preview buffer.
    pub fn is_image(&self) -> bool {
        matches!(self.kind, BufferKind::Image)
    }

    /// Mark the buffer as matching its backing store: clear `modified`. This is the
    /// state right after a load or a save — `[+]` clears and any later
    /// `disk_changed` check has a baseline. Deliberately does **not** touch
    /// `save_tick`: that counter advances only when bytes are actually written
    /// ([`Buffer::write`] / [`Buffer::mark_written`] / the editor's `mark_saved`) —
    /// a load is not a save, and a consumer diffing `save_tick` (LSP `didSave`)
    /// must not see one. (This once did `save_tick = changedtick`, which both
    /// faked a save on every load and swallowed a repeat save with no edit.)
    pub fn mark_clean(&mut self) {
        self.modified = false;
    }

    /// Load a buffer from `path`, decoding its bytes by trying `fileencodings` (the
    /// editor's `'fileencodings'`) in order — see [`crate::encoding::decode_to_rope`].
    /// A missing file yields an empty buffer bound to that path (written on first
    /// save), matching `vim file-that-does-not-exist`. A file whose bytes aren't
    /// valid UTF-8 (or any non-UTF-8 file) no longer fails: it decodes through the
    /// `fileencodings` fallback chain, opens, and carries the detected
    /// `'fileencoding'` / `'bomb'` so `:w` reproduces its original bytes.
    pub fn from_file(path: impl AsRef<Path>, fs: &dyn HostFs, fileencodings: &str) -> Result<Self> {
        let path = path.as_ref();
        let mut options = crate::options::BufferOptions::default();
        // The bytes and the on-disk snapshot (mtime + size) they belong to, read
        // together so they cannot disagree — see `read_consistent`. `disk` is what
        // every later `:w` / `:checktime` compares against.
        let (bytes, disk) = read_consistent(path, fs)?;
        let mut text = if let Some(bytes) = bytes {
            // Decode through the shared seam — the same decoder every read path
            // (local, daemon, wasm) funnels through, so a file opens identically
            // however it's reached. (This forfeits the old `from_reader` 1x-memory
            // streaming open for ~2x peak at open; correct multi-encoding decoding
            // needs the whole byte stream in hand.)
            let (decoded, fileencoding, bomb) =
                crate::encoding::decode_to_rope(&bytes, fileencodings);
            options.fileencoding = fileencoding;
            options.bomb = bomb;
            // Detect the line-ending style, then normalize the rope to `\n` so all the
            // internal machinery (line counts, byte offsets, marks) sees one convention;
            // `to_save_bytes` converts back to `'fileformat'` on write.
            options.fileformat = detect_fileformat(&decoded);
            // Whether the file's last line was terminated (`'endofline'`) — the one
            // fact the rope can't hold, since `ensure_trailing_newline` below is about
            // to make it end in `\n` either way. An empty file has no final newline,
            // so it reads as `false` and its document stays empty (a 0-byte file
            // survives a `:w` at 0 bytes).
            options.endofline = ends_with_line_break(&decoded, options.fileformat);
            Rope::from_str(&normalize_eol(&decoded, options.fileformat))
        } else {
            Rope::new()
        };
        ensure_trailing_newline(&mut text);
        // Only `text`/`options`/`disk` differ from a freshly-`named` buffer; every
        // other field keeps its default, so spread rather than re-list them all.
        Ok(Buffer {
            text,
            options,
            disk,
            ..Buffer::named(path)
        })
    }

    /// Open `path` as an **image preview** buffer ([`crate::options::Options::imagepreview`]):
    /// capture its on-disk snapshot (for the status line / change detection) but do
    /// **not** read its bytes into the rope — an image is shown as a picture by the
    /// client, never as text. The result is a valid, empty, unmodified buffer bound
    /// to `path` (so the status line names it and a stray `:w` has a target), flagged
    /// [`image`](Buffer::image) so the window projects an [`crate::view::ImageView`].
    /// A missing file still opens (empty, bound), matching [`Buffer::from_file`].
    pub fn from_image_file(path: impl AsRef<Path>, fs: &dyn HostFs) -> Result<Self> {
        let path = path.as_ref();
        Ok(Buffer {
            kind: BufferKind::Image,
            disk: fs.stat(path),
            ..Buffer::named(path)
        })
    }

    /// Whether `path` names a file that is actually there to preview. `:e shot.png`
    /// on a path with no file is a NEW FILE, not a preview of nothing: previewing it
    /// anyway leaves an inert buffer you cannot type into, with nothing to say why.
    pub fn image_file_exists(path: impl AsRef<Path>, fs: &dyn HostFs) -> bool {
        fs.stat(path.as_ref()).is_some()
    }

    /// Number of editable lines (excludes the phantom final line).
    pub fn line_count(&self) -> usize {
        self.text.len_lines(LINE_TYPE).saturating_sub(1)
    }

    /// Contents of editable line `idx`, without its trailing newline.
    pub fn line(&self, idx: usize) -> String {
        self.line_cow(idx).into_owned()
    }

    /// Borrow editable line `idx` (without its trailing newline) as a `&str`
    /// when the line occupies a single contiguous rope chunk — the
    /// overwhelmingly common case — allocating only for the rare line that
    /// straddles a chunk boundary. Prefer this over [`line`](Self::line) on hot
    /// paths (grapheme walks, motions) where the line is only read.
    pub fn line_cow(&self, idx: usize) -> Cow<'_, str> {
        if idx >= self.line_count() {
            return Cow::Borrowed("");
        }
        line_slice_cow(self.text.line(idx, LINE_TYPE))
    }

    /// Editable lines `idx`, `idx + 1`, … to the last, each as
    /// [`line_cow`](Self::line_cow) gives it. The sequential twin of a
    /// `line_cow(l)` per line, for a scan over many lines: `line_cow` descends the
    /// rope from its root on every call (~175ns a line, most of a search's cost
    /// over a big file), where this walks the leaves once.
    pub fn lines_cow_from(&self, idx: usize) -> impl Iterator<Item = Cow<'_, str>> {
        let n = self.line_count();
        let idx = idx.min(n);
        let mut it = self.text.lines_at(idx, LINE_TYPE);
        (idx..n).map_while(move |_| it.next().map(line_slice_cow))
    }

    /// Editable lines `idx`, `idx - 1`, … to the first — the backward twin of
    /// [`lines_cow_from`](Self::lines_cow_from). Empty when `idx` is past the
    /// last line.
    pub fn lines_cow_back_from(&self, idx: usize) -> impl Iterator<Item = Cow<'_, str>> {
        let n = idx
            .checked_add(1)
            .filter(|&end| end <= self.line_count())
            .unwrap_or(0);
        let mut it = self.text.lines_at(n, LINE_TYPE);
        (0..n).map_while(move |_| it.prev().map(line_slice_cow))
    }

    /// At most the first `max_bytes` of editable line `idx` (cut back to a char
    /// boundary, newline excluded) — the line's head without materializing the rest,
    /// for a caller that only shows its start (a `nowrap` row). `O(max_bytes)`.
    pub fn line_head(&self, idx: usize, max_bytes: usize) -> Cow<'_, str> {
        let len = self.line_len(idx);
        if len <= max_bytes {
            return self.line_cow(idx);
        }
        let sl = self.text.line(idx, LINE_TYPE);
        let sl = sl.slice(..sl.floor_char_boundary(max_bytes));
        match sl.as_str() {
            Some(s) => Cow::Borrowed(s),
            None => Cow::Owned(sl.to_string()),
        }
    }

    /// [`unicode::next_grapheme`](crate::unicode::next_grapheme) over editable line
    /// `idx`, answered straight off the rope: the grapheme boundary after line-local
    /// byte `byte` (floored to a boundary first), clamped to the line's end.
    /// `O(log n)` per call, where materializing the line was `O(line)` — and word
    /// motions step one grapheme at a time, so a `W` across a long word on a huge
    /// line was quadratic.
    pub fn next_grapheme_in_line(&self, idx: usize, byte: usize) -> usize {
        let sl = self.line_text_slice(idx);
        let from = floor_grapheme_slice(sl, byte);
        if from >= sl.len() {
            return sl.len();
        }
        next_boundary_slice(sl, from)
    }

    /// [`unicode::prev_grapheme`](crate::unicode::prev_grapheme) over editable line
    /// `idx`, off the rope like [`next_grapheme_in_line`](Self::next_grapheme_in_line).
    pub fn prev_grapheme_in_line(&self, idx: usize, byte: usize) -> usize {
        let sl = self.line_text_slice(idx);
        let from = floor_grapheme_slice(sl, byte);
        if from == 0 {
            return 0;
        }
        prev_boundary_slice(sl, from)
    }

    /// [`unicode::floor_grapheme`](crate::unicode::floor_grapheme) over editable line
    /// `idx`, off the rope like [`next_grapheme_in_line`](Self::next_grapheme_in_line).
    pub fn floor_grapheme_in_line(&self, idx: usize, byte: usize) -> usize {
        floor_grapheme_slice(self.line_text_slice(idx), byte)
    }

    /// Editable line `idx` as a rope slice, newline excluded (empty past the end).
    fn line_text_slice(&self, idx: usize) -> ropey::RopeSlice<'_> {
        if idx >= self.line_count() {
            return self.text.slice(0..0);
        }
        self.text.line(idx, LINE_TYPE).slice(..self.line_len(idx))
    }

    /// Number of bytes in editable line `idx`, excluding the newline. Computed
    /// straight from the rope slice's length (O(log n), no allocation).
    pub fn line_len(&self, idx: usize) -> usize {
        if idx >= self.line_count() {
            return 0;
        }
        let sl = self.text.line(idx, LINE_TYPE);
        let mut n = sl.len();
        // Only the `\n` ends the line (see `LINE_TYPE`); a `\r` before it is text.
        if n > 0 && matches!(sl.get_char(n - 1), Ok('\n')) {
            n -= 1;
        }
        n
    }

    /// Line-local byte where editable line `idx`'s trailing run of blanks (spaces and
    /// tabs) begins: the line's length when it ends in a non-blank, `0` when it is
    /// blank throughout. Read backwards off the rope, so it costs the trailing run,
    /// not the line (a `'list'` row of a huge `nowrap` line needs it every frame).
    pub fn trailing_blank_start(&self, idx: usize) -> usize {
        let len = self.line_len(idx);
        if len == 0 {
            return 0;
        }
        let sl = self.text.line(idx, LINE_TYPE);
        let mut chars = sl.chars_at(len);
        let mut at = len;
        while let Some(c) = chars.prev() {
            if c != ' ' && c != '\t' {
                break;
            }
            at -= 1;
        }
        at
    }

    /// Byte offset at the start of editable line `idx`.
    pub fn line_start(&self, idx: usize) -> usize {
        self.text.line_to_byte_idx(idx, LINE_TYPE)
    }

    /// Editable line containing byte offset `byte_idx`.
    pub fn byte_to_line(&self, byte_idx: usize) -> usize {
        self.text.byte_to_line_idx(byte_idx, LINE_TYPE)
    }

    /// Whether the LSP protocol's lines differ from the editor's rows in this buffer:
    /// whether it holds a lone `\r`, which the protocol counts as a line end and the
    /// editor as a character (see [`LSP_LINE_TYPE`]). O(1). When it doesn't, LSP line `n`
    /// *is* row `n`, with the same text, and positions need no conversion.
    pub fn lsp_lines_differ(&self) -> bool {
        self.text.len_lines(LSP_LINE_TYPE) != self.text.len_lines(LINE_TYPE)
    }

    /// The number of lines the LSP protocol counts in the buffer, the counterpart of
    /// [`line_count`](Self::line_count) (the rope's phantom final line excluded).
    pub fn lsp_line_count(&self) -> usize {
        self.text.len_lines(LSP_LINE_TYPE).saturating_sub(1)
    }

    /// The LSP line holding byte offset `byte` (clamped to the end of the buffer).
    pub fn lsp_line_of_byte(&self, byte: usize) -> usize {
        self.text
            .byte_to_line_idx(byte.min(self.text.len()), LSP_LINE_TYPE)
    }

    /// The byte offset LSP line `line` starts at; a line past the last is clamped to it.
    pub fn lsp_line_start(&self, line: usize) -> usize {
        let last = self.text.len_lines(LSP_LINE_TYPE).saturating_sub(1);
        self.text.line_to_byte_idx(line.min(last), LSP_LINE_TYPE)
    }

    /// The text of LSP line `line`, without the line end (`\n`, `\r\n` or a lone `\r`)
    /// that closes it; empty past the last line.
    pub fn lsp_line_text(&self, line: usize) -> Cow<'_, str> {
        if line >= self.text.len_lines(LSP_LINE_TYPE) {
            return Cow::Borrowed("");
        }
        let sl = self.text.line(line, LSP_LINE_TYPE);
        let text: Cow<'_, str> = match sl.as_str() {
            Some(s) => Cow::Borrowed(s),
            None => Cow::Owned(sl.to_string()),
        };
        let trim = |s: &str| -> usize {
            let s2 = s.strip_suffix('\n').unwrap_or(s);
            let s2 = s2.strip_suffix('\r').unwrap_or(s2);
            s2.len()
        };
        match text {
            Cow::Borrowed(s) => Cow::Borrowed(&s[..trim(s)]),
            Cow::Owned(mut s) => {
                s.truncate(trim(&s));
                Cow::Owned(s)
            }
        }
    }

    /// Replace the LSP inlay hints [`inline_splices`](Self::inline_splices) counts.
    /// `hints` maps a 0-based line to its `(byte column, cell width)` hints. The hints
    /// live in the server, which calls this whenever they change.
    pub fn set_inlay_splices(
        &mut self,
        hints: std::collections::BTreeMap<usize, Vec<(usize, usize)>>,
    ) {
        self.inlay_splices = hints;
    }

    /// The window soft-wrap rows of `line` (0-based), counting the line's
    /// [`inline_splices`](Self::inline_splices) and its `'breakindent'`/`'showbreak'`
    /// continuation indent under `wo`. Everything that lays out or counts a line's rows
    /// goes through this, so they all see the same rows.
    ///
    /// A long line's rows are remembered ([`WRAP_MEMO`]): one keystroke on a long
    /// wrapped line asks for them many times over (the motion, the view's clamp, the
    /// frame, a slide, the Lua mirror), and wrapping a minified file's one line costs
    /// milliseconds. A hit is checked against the rope in place, its text compared
    /// byte for byte, so it is exact without copying the line out first; the rows are
    /// shared, not cloned.
    pub fn line_wrap_rows(
        &self,
        line: usize,
        tabstop: usize,
        width: usize,
        wo: crate::unicode::WrapOpts,
    ) -> std::rc::Rc<[crate::unicode::WrapSeg]> {
        let indent = self.line_cont_indent(line, tabstop, width, wo);
        let splices = self.inline_splices(line, tabstop);
        let len = self.line_len(line);
        if len < WRAP_MEMO_MIN_BYTES {
            let text = self.line_cow(line);
            return crate::unicode::window_wrap_segments(
                &text, tabstop, width, indent, wo, &splices,
            )
            .into();
        }
        let key = WrapKey {
            tabstop,
            width,
            indent,
            linebreak: wo.linebreak,
            eol: wo.eol,
        };
        let slice = self.text.line(line, LINE_TYPE).slice(..len);
        let hit = WRAP_MEMO.with(|memo| {
            let mut memo = memo.borrow_mut();
            let at = memo.iter().position(|m| {
                m.key == key
                    && m.len == len
                    && m.splices == splices
                    && same_text(slice, m.rope.slice(m.start..m.start + m.len))
            })?;
            // Most recent first, so the oldest entry is the one replaced.
            let m = memo.remove(at);
            let segs = m.segs.clone();
            memo.insert(0, m);
            Some(segs)
        });
        if let Some(segs) = hit {
            return segs;
        }
        let text = self.line_cow(line);
        let segs: std::rc::Rc<[crate::unicode::WrapSeg]> =
            crate::unicode::window_wrap_segments(&text, tabstop, width, indent, wo, &splices)
                .into();
        WRAP_MEMO.with(|memo| {
            let mut memo = memo.borrow_mut();
            memo.insert(
                0,
                WrapMemo {
                    // A clone of the rope shares its chunks: the text costs nothing to
                    // keep, and an unchanged line compares by pointer.
                    rope: self.text.clone(),
                    start: self.line_start(line),
                    len,
                    key,
                    splices,
                    segs: segs.clone(),
                },
            );
            // At most a few lines, and a bounded amount of row memory, kept; the
            // newest always, however large.
            let mut kept = 0;
            let mut n = 0;
            for m in memo.iter() {
                let size = m.segs.len() * std::mem::size_of::<crate::unicode::WrapSeg>();
                if n == WRAP_MEMO_ENTRIES || kept + size > WRAP_MEMO_ROW_BYTES {
                    break;
                }
                kept += size;
                n += 1;
            }
            memo.truncate(n.max(1));
        });
        segs
    }

    /// The `'breakindent'`/`'showbreak'` continuation indent of `line` under `wo`
    /// ([`cont_indent`](crate::unicode::cont_indent)), read from the line's head:
    /// only its leading blanks decide it, and the indent is clamped below the width,
    /// so blanks past the first `width` bytes (each at least a cell) change nothing.
    pub fn line_cont_indent(
        &self,
        line: usize,
        tabstop: usize,
        width: usize,
        wo: crate::unicode::WrapOpts,
    ) -> usize {
        if !wo.breakindent && wo.showbreak.is_empty() {
            return 0;
        }
        let head = self.line_head(line, width.saturating_add(1).max(4096));
        crate::unicode::cont_indent(&head, tabstop, width, wo)
    }

    /// The cells spliced into `line` (0-based) beyond its own text: its inline
    /// `virt_text` marks and LSP inlay hints, as `(anchor text column, width)` ascending
    /// by anchor. The anchor is the column the text at it has without any splice; the
    /// splice's cells come right before that text. Every piece of column arithmetic
    /// about inline cells starts from this list. O(log marks + marks on the line), plus
    /// the text up to its last anchor.
    pub fn inline_splices(&self, line: usize, tabstop: usize) -> Vec<(usize, usize)> {
        self.inline_splices_upto(line, tabstop, usize::MAX)
    }

    /// [`inline_splices`](Self::inline_splices) anchored at or before byte column `byte`:
    /// all that bears on where that byte paints. A per-frame question about the cursor
    /// asks this, so a splice far along a huge line doesn't cost the frame that line.
    pub fn inline_splices_upto(
        &self,
        line: usize,
        tabstop: usize,
        byte: usize,
    ) -> Vec<(usize, usize)> {
        let mut bytes = self.inline_bytes(line);
        bytes.retain(|s| s.0 <= byte);
        let Some(&(last, _)) = bytes.last() else {
            return bytes;
        };
        // A little past the last anchor, so the head can't cut the grapheme it's on.
        let text = self.line_head(line, last.saturating_add(256));
        let mut vc = crate::unicode::LineVirtcol::new(&text, tabstop);
        bytes
            .into_iter()
            .map(|(byte, width)| (vc.at(byte.min(text.len())), width))
            .collect()
    }

    /// The cells of `line`'s inline `virt_text` anchored exactly at byte column `byte`
    /// whose marks have right gravity. Text typed at `byte` lands before them (the
    /// marks slide right with it), so an Insert-mode cursor there paints before them,
    /// while left-gravity text stays before it (neovim's rule).
    pub fn inline_cells_after_insert_at(&self, line: usize, byte: usize) -> usize {
        use crate::extmark::VirtTextPos;
        let at = self.line_start(line) + byte;
        self.extmarks
            .starting_in(at, at + 1)
            .filter_map(|(_, m)| m.decor.as_deref().filter(|_| m.right_gravity))
            .filter(|d| d.virt_text_pos == VirtTextPos::Inline)
            .flat_map(|d| d.virt_text.iter())
            .map(|c| crate::unicode::grapheme_cells(&c.text))
            .sum()
    }

    /// The total cells spliced into `line`, which needs none of its text.
    pub fn inline_width(&self, line: usize) -> usize {
        self.inline_bytes(line).iter().map(|s| s.1).sum()
    }

    /// `line`'s splices as `(byte column, width)`, ascending by byte.
    fn inline_bytes(&self, line: usize) -> Vec<(usize, usize)> {
        use crate::extmark::VirtTextPos;
        let line_start = self.line_start(line);
        let mut bytes: Vec<(usize, usize)> =
            self.inlay_splices.get(&line).cloned().unwrap_or_default();
        let line_end = line_start + self.line_len(line);
        let mut marks: Vec<_> = self
            .extmarks
            .starting_in(line_start, line_end + 1)
            .map(|(_, m)| m)
            .filter(|m| {
                m.decor.as_deref().is_some_and(|d| {
                    d.virt_text_pos == VirtTextPos::Inline && !d.virt_text.is_empty()
                })
            })
            .collect();
        marks.sort_by_key(|m| (m.start, m.priority, m.id));
        bytes.extend(marks.into_iter().map(|m| {
            let decor = m.decor.as_deref().expect("filtered to inline marks");
            let width = decor
                .virt_text
                .iter()
                .map(|c| crate::unicode::grapheme_cells(&c.text))
                .sum();
            (m.start - line_start, width)
        }));
        bytes.sort_by_key(|&(byte, _)| byte);
        bytes
    }

    /// Every extmark's `virt_lines` (whole extra screen rows) by the buffer line they
    /// anchor on, as one window sees them: split into the rows drawn **above** that
    /// line, **below** it, and **in place of** its text (`virt_lines_replace`). Within
    /// a line the marks are visited in `(start, priority, id)` order so stacked virtual
    /// lines are stable, and each mark contributes its rows in their stored
    /// top-to-bottom order. Used by the view to expand a buffer line into several
    /// screen rows and by the scroll math and the mouse to count them.
    ///
    /// `reveal` is the window's cursor line, which shows its own text even where a
    /// replace mark would draw rows in its place. Every walker of one window passes the
    /// same `reveal`, so the view, the scroll math and the mouse agree on how many rows
    /// each line takes.
    ///
    /// The per-line map is built once after a change to the marks or the text and
    /// borrowed from then on (see `ExtmarkStore::virt_rows_or_init`): the walkers ask
    /// several times a frame, and a buffer with no `virt_lines` pays nothing at all.
    pub fn virt_lines_by_line(&self, reveal: Option<usize>) -> crate::extmark::VirtLines<'_> {
        use crate::extmark::{Extmark, VirtLineRows, VirtLines};
        // O(1) gate: virtual lines are rare, so a buffer carrying none builds nothing.
        if !self.extmarks.has_virt_lines() {
            return VirtLines::new(None, reveal);
        }
        let map = self.extmarks.virt_rows_or_init(|| {
            let mut marks: Vec<&Extmark> = self
                .extmarks
                .iter_all()
                .filter(|m| m.decor.as_deref().is_some_and(|d| !d.virt_lines.is_empty()))
                .collect();
            marks.sort_by_key(|m| (m.start, m.priority, m.id));
            let mut by_line: std::collections::BTreeMap<usize, VirtLineRows> =
                std::collections::BTreeMap::new();
            let len = self.text.len();
            for m in marks {
                let decor = m.decor.as_deref().expect("filtered to virt_lines marks");
                // (Marks are kept inside the text; the clamp keeps a slip from panicking.)
                let line = self.byte_to_line(m.start.min(len));
                let entry = by_line.entry(line).or_default();
                let dst = if decor.virt_lines_replace {
                    &mut entry.replace
                } else if decor.virt_lines_above {
                    &mut entry.above
                } else {
                    &mut entry.below
                };
                dst.extend(decor.virt_lines.iter().cloned());
            }
            by_line
        });
        VirtLines::new(Some(map), reveal)
    }

    /// Byte offset for `(line, col)`, where `col` is a byte offset within the line.
    pub fn byte_at(&self, line: usize, col: usize) -> usize {
        self.line_start(line) + col
    }

    pub fn len_bytes(&self) -> usize {
        self.text.len()
    }

    /// All editable lines as owned strings (used by the API `get_lines`).
    pub fn lines(&self) -> Vec<String> {
        (0..self.line_count()).map(|i| self.line(i)).collect()
    }

    /// The editable lines in order, each borrowed like [`line_cow`](Self::line_cow).
    ///
    /// Prefer this to `(0..line_count()).map(|i| line_cow(i))` for any pass that
    /// reads the whole buffer: indexed access resolves a line number to a byte
    /// offset through the rope's index every time, so the indexed form is
    /// O(lines · log lines) where walking the leaves in order is O(lines). On a
    /// per-keystroke pass (the computed fold sources) that difference was the
    /// difference between 24x a fold-free buffer and parity — see
    /// `docs/plans/2026-08-08-per-keystroke-costs-round-2.md`.
    ///
    /// The trailing phantom line the rope always carries is excluded, matching
    /// [`line_count`](Self::line_count) and every other line accessor.
    pub fn iter_lines(&self) -> impl Iterator<Item = Cow<'_, str>> + '_ {
        self.text
            .lines(LINE_TYPE)
            .take(self.line_count())
            .map(|sl| match sl.as_str() {
                Some(s) => Cow::Borrowed(strip_eol(s)),
                None => Cow::Owned(strip_eol(&sl.to_string()).to_owned()),
            })
    }

    // ----- tracked mutations ------------------------------------------------

    /// Insert `s` at byte offset `byte`, journaling the edit and bumping
    /// `changedtick`. The single insertion choke point.
    pub fn insert(&mut self, byte: usize, s: &str) {
        if s.is_empty() {
            return;
        }
        let start_point = self.point_at(byte);
        self.text.insert(byte, s);
        self.no_lines = false;
        let new_end_byte = byte + s.len();
        let new_end_point = self.point_at(new_end_byte);
        self.record(BufferEdit {
            start_byte: byte,
            old_end_byte: byte,
            new_end_byte,
            start_point,
            old_end_point: start_point,
            new_end_point,
            text: s.to_string(),
        });
    }

    /// Insert a single character at byte offset `byte`.
    pub fn insert_char(&mut self, byte: usize, c: char) {
        let mut buf = [0u8; 4];
        self.insert(byte, c.encode_utf8(&mut buf));
    }

    /// Remove the byte range `range`, journaling the edit and bumping
    /// `changedtick`. The single removal choke point.
    pub fn remove(&mut self, range: Range<usize>) {
        if range.start >= range.end {
            return;
        }
        let start_point = self.point_at(range.start);
        let old_end_point = self.point_at(range.end);
        let (start, end) = (range.start, range.end);
        // Removing whole lines down to nothing leaves the buffer with no lines, as
        // vim's `ml_delete` of the last line does: the removal takes the whole rope,
        // phantom newline included (`normalize` puts that back). One that leaves a
        // byte behind leaves a line: the characters of the only line (`x`, `D`), or
        // one of two empty lines (`dd`, `J`, a backspace over the break), whose rope
        // is the same `"\n"` an emptied buffer's is.
        let empties = end - start == self.text.len();
        self.text.remove(range);
        self.no_lines = empties;
        self.record(BufferEdit {
            start_byte: start,
            old_end_byte: end,
            new_end_byte: start,
            start_point,
            old_end_point,
            new_end_point: start_point,
            text: String::new(),
        });
    }

    /// Replace the byte range `range` with `s` in a **single** journaled edit.
    /// The remove+insert pair a caller would otherwise write can never fold
    /// (the removal's end-point minus the insertion's row shift goes negative
    /// in `fold_edit_rows`, degrading the delta to a full-text push), so a
    /// replacement that is semantically one edit must be recorded as one
    /// `BufferEdit` — extmarks shift once, `changedtick` bumps once, and the
    /// mirror wire gets a spliceable delta. The degenerate forms delegate to
    /// the [`remove`](Self::remove)/[`insert`](Self::insert) choke points, so a
    /// true no-op still does not bump `changedtick`.
    pub fn replace(&mut self, range: Range<usize>, s: &str) {
        if range.start >= range.end {
            if s.is_empty() {
                return;
            }
            self.insert(range.start, s);
            return;
        }
        if s.is_empty() {
            self.remove(range);
            return;
        }
        let start_point = self.point_at(range.start);
        let old_end_point = self.point_at(range.end);
        self.text.remove(range.clone());
        self.text.insert(range.start, s);
        self.no_lines = false;
        let new_end_byte = range.start + s.len();
        let new_end_point = self.point_at(new_end_byte);
        self.record(BufferEdit {
            start_byte: range.start,
            old_end_byte: range.end,
            new_end_byte,
            start_point,
            old_end_point,
            new_end_point,
            text: s.to_string(),
        });
    }

    /// Mark that the whole rope was replaced (undo/redo, file reload), so any
    /// pending deltas are moot and the consumer must re-sync from full text. Every
    /// delta journal (syntax, LSP, Lua-treesitter, the Lua buffer mirror, and the
    /// computed folds) is reset, so none send stale deltas.
    pub fn mark_resync(&mut self) {
        self.edits.clear();
        self.lsp_edits.clear();
        self.lua_ts_edits.clear();
        self.mirror_edits.clear();
        self.fold_edits.clear();
        // The jumplist journal is moot too: positions against the old rope can't be
        // shifted into the new one. The editor clears jumplist entries for a
        // resync'd buffer on its own (mirroring marks), so just drop the deltas.
        self.jump_edits.clear();
        self.resync = true;
        self.lsp_resync = true;
        self.lua_ts_resync = true;
        self.mirror_resync = true;
        self.fold_resync = true;
        // Byte anchors are meaningless against the wholesale-new rope, and an
        // extmark has no source of truth to rebuild from (unlike the treesitter
        // / LSP journals, which re-derive from the full text), so drop them all —
        // matching neovim losing extmarks on a destructive reload.
        self.extmarks.clear_all();
        // Marks are byte/line positions against the old rope, just as meaningless
        // against the wholesale-new one. Undo/redo restore them from the snapshot
        // captured with the history point (see the editor's `restore`); a genuine
        // reload (`:e!`) has nothing to restore from, so the marks are simply gone,
        // matching vim clearing them on a destructive reload.
        self.marks.clear();
        // The change list's positions are against the old rope too; drop them. Undo
        // restores them from the snapshot (see the editor's `restore_snapshot`); a
        // genuine reload has nothing to restore, matching vim.
        self.changelist.clear();
        self.changelistidx = 0;
        self.change_span = None;
        self.changedtick += 1;
        self.modified = true;
    }

    /// Drain the treesitter edit journal accumulated since the last call. The
    /// returned batch is `resync` if the whole rope was replaced in the interim.
    pub fn take_edits(&mut self) -> EditBatch {
        EditBatch {
            edits: std::mem::take(&mut self.edits),
            resync: std::mem::replace(&mut self.resync, false),
        }
    }

    /// Drain the **LSP** edit journal — the independent `didChange` stream
    /// (parallel to [`Buffer::take_edits`], so the syntax sync draining first can
    /// no longer starve the language server's view of the document).
    pub fn take_lsp_edits(&mut self) -> EditBatch {
        EditBatch {
            edits: std::mem::take(&mut self.lsp_edits),
            resync: std::mem::replace(&mut self.lsp_resync, false),
        }
    }

    /// Drain the **Lua-treesitter** edit journal — the independent byte-delta
    /// stream the server projects into `on_bytes` tuples for the Lua side (parallel
    /// to [`Buffer::take_edits`] / [`Buffer::take_lsp_edits`]). A `resync` batch
    /// means the Lua side should fully reparse rather than replay now-meaningless
    /// deltas.
    pub fn take_lua_ts_edits(&mut self) -> EditBatch {
        EditBatch {
            edits: std::mem::take(&mut self.lua_ts_edits),
            resync: std::mem::replace(&mut self.lua_ts_resync, false),
        }
    }

    /// Drain the **mirror** edit journal — the line-delta stream the server folds
    /// into the Rust→Lua buffer mirror's replaced line span (parallel to the
    /// others). A `resync` batch means the whole rope was replaced, so the mirror
    /// must be pushed in full rather than spliced.
    pub fn take_mirror_edits(&mut self) -> EditBatch {
        EditBatch {
            edits: std::mem::take(&mut self.mirror_edits),
            resync: std::mem::replace(&mut self.mirror_resync, false),
        }
    }

    /// Drain the **fold** edit journal — the row-span stream the editor splices its
    /// cached per-line fold inputs from (parallel to the others). A `resync` batch
    /// means the whole rope was replaced, so the inputs must be rebuilt rather than
    /// spliced.
    pub fn take_fold_edits(&mut self) -> EditBatch {
        EditBatch {
            edits: std::mem::take(&mut self.fold_edits),
            resync: std::mem::replace(&mut self.fold_resync, false),
        }
    }

    /// Drain the **jumplist** edit journal — the line-adjustment stream the editor
    /// applies to per-window `<C-o>` targets (parallel to the others). `resync` is
    /// irrelevant here (a resync'd buffer's entries are cleared outright), so this
    /// returns the raw edits.
    pub fn take_jump_edits(&mut self) -> Vec<BufferEdit> {
        std::mem::take(&mut self.jump_edits)
    }

    fn record(&mut self, edit: BufferEdit) {
        self.extmarks
            .shift(edit.start_byte, edit.old_end_byte, edit.new_end_byte);
        shift_marks(
            &mut self.marks,
            edit.start_point,
            edit.old_end_point,
            edit.new_end_point,
        );
        // The automatic `'.'` mark — vim's "position of the last change" — rides
        // this same store as the named marks, so it shifts with later edits and is
        // restored on undo for free. It lands where the edit began, which is the
        // last inserted/changed character for a per-keystroke insert. The phantom
        // trailing-newline maintenance `insert` is *not* a user change, so
        // `normalize` saves and restores `'.'` around it (see there).
        self.marks.insert('.', edit.start_point);
        // The change list rides edits the same way: shift the existing entries, then
        // record this change's position as its new head. `normalize` saves/restores
        // it around the phantom-newline insert, exactly as it does `'.'`.
        shift_changelist(
            &mut self.changelist,
            edit.start_point,
            edit.old_end_point,
            edit.new_end_point,
        );
        add_to_changelist(&mut self.changelist, edit.start_point);
        self.changelistidx = self.changelist.len();
        let (start, old_end, new_end) = (edit.start_byte, edit.old_end_byte, edit.new_end_byte);
        let shift = |p: usize| {
            if p <= start {
                p
            } else if p >= old_end {
                p - old_end + new_end
            } else {
                new_end
            }
        };
        self.change_span = Some(match self.change_span {
            Some((lo, hi)) => (shift(lo).min(start), shift(hi).max(new_end)),
            None => (start, new_end),
        });
        self.edits.push(edit.clone());
        self.lsp_edits.push(edit.clone());
        self.jump_edits.push(edit.clone());
        self.mirror_edits.push(edit.clone());
        self.fold_edits.push(edit.clone());
        self.lua_ts_edits.push(edit);
        self.changedtick += 1;
        self.modified = true;
    }

    /// `(row, byte-column)` of byte offset `byte` — tree-sitter's `Point` shape,
    /// where the column is a byte offset within the row.
    fn point_at(&self, byte: usize) -> (usize, usize) {
        let row = self.byte_to_line(byte);
        let col = byte - self.line_start(row);
        (row, col)
    }

    /// Re-establish the trailing-newline invariant after a mutation. The inserted
    /// `\n` is journaled like any edit, so a shadow buffer stays byte-identical.
    pub fn normalize(&mut self) {
        let n = self.text.len();
        if n != 0
            && self
                .text
                .get_char(n - 1)
                .map(|c| c == '\n')
                .unwrap_or(false)
        {
            // Invariant already holds — the common (no-op) path must not touch the
            // marks or changelist, whose snapshots below would allocate.
            return;
        }
        // The maintenance insert below is bookkeeping, not a user edit, so it must
        // not claim the `'.'` last-change mark `record` sets. Save it and restore it
        // across the insert; the phantom newline is always at the buffer's end,
        // after every real mark, so it never needs to *shift* one.
        let saved_dot = self.marks.get(&'.').copied();
        // The maintenance insert must not enter the change list either: snapshot it
        // (and its nav pointer) and put it back afterward, as we do for `'.'`.
        let saved_changelist = (self.changelist.clone(), self.changelistidx);
        let saved_span = self.change_span;
        // Nor does it end the "no lines" state a removal of every line just entered:
        // the phantom is the one empty line that state stands on.
        let saved_no_lines = self.no_lines;
        if n == 0 {
            self.insert(0, "\n");
        } else {
            self.insert(n, "\n");
        }
        self.no_lines = saved_no_lines;
        match saved_dot {
            Some(p) => self.marks.insert('.', p),
            None => self.marks.remove(&'.'),
        };
        (self.changelist, self.changelistidx) = saved_changelist;
        self.change_span = saved_span.map(|(lo, hi)| (lo.min(n), hi.min(n)));
    }

    /// Drain the span the edits since the last drain covered (see
    /// [`change_span`](Self::change_span)); `None` when nothing was edited.
    pub fn take_change_span(&mut self) -> Option<(usize, usize)> {
        self.change_span.take()
    }

    /// Write the buffer to `path` (or its bound path). Returns `(bytes, lines)` where
    /// `bytes` is the **encoded** on-disk byte count (which differs from the rope
    /// length for any non-UTF-8 `'fileencoding'` — e.g. ~2x for utf-16, +3 for a
    /// utf-8 BOM). Encoding happens *before* the file is touched, so an unrepresentable
    /// character aborts the write loudly with the file left untouched (no NCR-mangled
    /// half-write).
    pub fn write(&mut self, path: Option<PathBuf>, fs: &dyn HostFs) -> Result<(usize, usize)> {
        let target = path
            .or_else(|| self.path.clone())
            .ok_or_else(|| anyhow::anyhow!("E32: No file name"))?;
        let bytes = self.to_save_bytes()?;
        fs.write_atomic(&target, &bytes)?;
        let lines = self.line_count();
        // Re-stat the file we just wrote so its mtime/size become the new baseline
        // for [`disk_changed`]: after a save, *we* are what's on disk, so the very
        // next `:w` shouldn't think the file changed underneath us.
        self.disk = fs.stat(&target);
        self.path = Some(target);
        self.modified = false;
        self.options.endofline = self.written_endofline();
        // Only on a successful write, so a consumer mirroring `save_tick` sees a
        // save exactly when the bytes reached disk (a failed write is no save).
        self.save_tick += 1;
        Ok((bytes.len(), lines))
    }

    /// Whether the bytes a write persists right now end with a line break — what
    /// `'endofline'` becomes once they land. The cheap form of
    /// `save_text().ends_with('\n')`.
    ///
    /// bemtvi updates the flag on write; **vim leaves `'eol'` stale** (probed: reading
    /// `a\nb`, then `:w` under the default `'fixeol'`, writes `a\nb\n` but leaves
    /// `&eol` at `0`). Keeping it accurate matters here because the LSP sync path keys
    /// off it — a stale `false` would pin an ordinary buffer to full-text sync forever
    /// — and because it makes the flag mean what it says.
    fn written_endofline(&self) -> bool {
        self.options.endofline || (self.options.fixendofline && !self.is_empty_document())
    }

    /// The buffer's content **as a document** — the bytes it represents, as opposed to
    /// the bytes the rope holds. The two differ by exactly the phantom trailing `\n`:
    /// the rope always ends in one (that phantom is the implicit newline vim's line
    /// model puts after every line), so when `'endofline'` is off — the file's last
    /// line was *not* terminated — the document is the rope minus that final byte.
    ///
    /// This is the canonical answer to "what does this buffer contain": the write path
    /// goes through [`save_text`](Buffer::save_text), and the LSP layer sends it as the
    /// document text (neovim's `buf_get_full_text` appends the line ending only
    /// `if vim.bo.eol`, so honoring the flag here *is* the reference behavior).
    pub fn document_text(&self) -> String {
        let raw = self.text.to_string();
        match self.options.endofline {
            true => raw,
            // The rope invariant guarantees a trailing `\n`, so this never mis-slices.
            false => {
                let mut raw = raw;
                raw.pop();
                raw
            }
        }
    }

    /// Length in bytes of [`document_text`](Buffer::document_text) — the same number
    /// without materializing the string. LSP positions address the *document*, so this
    /// is the bound a document byte offset is clamped to.
    pub fn document_len_bytes(&self) -> usize {
        self.len_bytes() - usize::from(!self.options.endofline)
    }

    /// Whether the buffer is in its "no lines" state ([`Buffer::no_lines`]): whole-line
    /// removals took every line and nothing was inserted since. A write then produces 0
    /// bytes whatever `'endofline'` says, as vim's does after `ggdG`
    /// ([`save_text`](Buffer::save_text)). The [`document_text`](Buffer::document_text)
    /// the LSP layer syncs stays the one empty line: that is what neovim sends for such
    /// a buffer, and what the incremental journal leaves a server holding, so a
    /// whole-document push in this state must not tell it otherwise.
    pub fn has_no_lines(&self) -> bool {
        self.no_lines && self.len_bytes() == 1
    }

    /// Whether this buffer's document holds no bytes at all — a 0-byte file, or a
    /// buffer that has never had content. Not the same as "the rope is empty" (it
    /// never is) nor "one empty line": a file holding exactly `"\n"` is a one-empty-line
    /// document that is *not* empty, and must survive a `:w` at one byte.
    ///
    /// The canonical signal for the "the server thinks this file does not exist yet"
    /// case in the LSP workspace-edit path, which used to probe `len_bytes() == 1`.
    pub fn is_empty_document(&self) -> bool {
        self.document_len_bytes() == 0
    }

    /// Whether this buffer holds an **unterminated file**: a non-empty document whose
    /// last line has no line break. The *reportable* form of `'endofline'`, and the one
    /// definition behind every `[noeol]` cue (the default status line's marker, the
    /// `written` echo).
    ///
    /// Narrower than `!endofline` on purpose. The flag is honestly off for an *empty*
    /// document too — it has no final newline — but there is no unterminated line to
    /// report there, and saying so would put `[noeol]` on `[No Name]` and on every
    /// brand-new file. Vim, which reports `'eol'` on for a buffer with no file behind
    /// it, shows `[New]` for those and never `[noeol]`.
    pub fn is_unterminated_document(&self) -> bool {
        !self.options.endofline && !self.is_empty_document()
    }

    /// Whether the bytes a write would persist **right now** leave the last line
    /// unterminated — [`is_unterminated_document`](Buffer::is_unterminated_document)
    /// asked one step ahead, through `'fixendofline'`. [`to_save_bytes`]'s companion:
    /// an off-tick write snapshots both together, so its ack reports the bytes it
    /// really sent rather than the buffer as it stands whenever the ack lands.
    ///
    /// [`to_save_bytes`]: Buffer::to_save_bytes
    pub fn save_is_unterminated(&self) -> bool {
        !self.written_endofline() && !self.is_empty_document()
    }

    /// The document text as a **write** would persist it: [`document_text`] plus the
    /// line break `'fixendofline'` supplies when the document lacks one. Vim's
    /// `'fixeol'` defaults on, so a file read without a trailing newline gains one on
    /// save unless you opt out — turn it off to round-trip such a file byte for byte.
    ///
    /// An *empty* document never gains one: appending to it would grow a 0-byte file to
    /// one byte, where vim writes nothing at all (its `ML_EMPTY` case).
    ///
    /// [`document_text`]: Buffer::document_text
    pub fn save_text(&self) -> String {
        if self.has_no_lines() {
            return String::new();
        }
        let mut text = self.document_text();
        if self.options.fixendofline && !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text
    }

    /// The exact bytes [`Buffer::write`] would persist — [`save_text`](Buffer::save_text)
    /// converted to the buffer's `'fileformat'` and encoded back to its
    /// `'fileencoding'`,
    /// with the BOM re-emitted when `'bomb'` is set. **Fails loud** (`E513`) on a
    /// character the target encoding can't represent rather than silently corrupting
    /// the file (see [`crate::encoding::encode_from_str`]). For an *off-core* write that
    /// pushes the bytes elsewhere (the daemon save path snapshots them at command time
    /// and sends them over the wire; the browser writes via the File System Access API),
    /// paired with [`Buffer::mark_written`] once the write lands.
    /// The on-disk bytes of lines `lo..=hi` alone (0-based), each line terminated,
    /// in the buffer's `'fileformat'` and `'fileencoding'` — what `:[range]w` writes.
    pub fn lines_save_bytes(&self, lo: usize, hi: usize) -> Result<Vec<u8>> {
        use crate::options::FileFormat;
        let hi = hi.min(self.line_count().saturating_sub(1));
        let raw = self
            .text
            .slice(self.line_start(lo)..self.line_start(hi + 1))
            .to_string();
        let text = match self.options.fileformat {
            FileFormat::Unix => raw,
            FileFormat::Dos => raw.replace('\n', "\r\n"),
            FileFormat::Mac => raw.replace('\n', "\r"),
        };
        crate::encoding::encode_from_str(&text, self.options.fileencoding, self.options.bomb)
    }

    pub fn to_save_bytes(&self) -> Result<Vec<u8>> {
        use crate::options::FileFormat;
        let raw = self.save_text();
        // The rope holds `\n`; convert to the buffer's `'fileformat'` on the way out.
        let text = match self.options.fileformat {
            FileFormat::Unix => raw,
            FileFormat::Dos => raw.replace('\n', "\r\n"),
            FileFormat::Mac => raw.replace('\n', "\r"),
        };
        crate::encoding::encode_from_str(&text, self.options.fileencoding, self.options.bomb)
    }

    /// Record a completed *external* write of this buffer to `path` (the in-buffer
    /// half of [`Buffer::write`], minus the I/O): bind the name, stamp `stat` as the
    /// new [`disk_changed`](Buffer::disk_changed) baseline so the next check doesn't
    /// false-positive on our own write, clear `[+]`, and bump `save_tick`. The daemon
    /// save path calls this on the ack — never optimistically at send time — so the
    /// saved-state reflects bytes that are actually on the remote.
    /// Take `stat` as the new [`disk_changed`](Buffer::disk_changed) baseline without
    /// touching the saved state: a partial `:[range]w` over the buffer's own file put
    /// bytes there that the next `:w` must not mistake for an outside change.
    pub fn restamp_disk(&mut self, stat: Option<FileStat>) {
        self.disk = stat;
        self.disk_drift = false;
    }

    pub fn mark_written(&mut self, path: PathBuf, stat: Option<FileStat>) {
        self.disk = stat;
        self.disk_drift = false;
        self.path = Some(path);
        self.modified = false;
        // The bytes were snapshotted (`to_save_bytes`) when the save was *enqueued*, so
        // this re-derives the flag rather than reading it off them; the two differ only
        // if `'fixendofline'` was toggled, or the document went empty, while the write
        // was in flight.
        self.options.endofline = self.written_endofline();
        self.save_tick += 1;
    }

    /// Stamp `stat` as the disk baseline directly — unlike
    /// [`mark_written`](Buffer::mark_written) it touches only the snapshot, not the
    /// name / `modified` / `save_tick`. Two callers need exactly that: a buffer whose
    /// content the editor deliberately does *not* hold (an `'imagepreview'` image: the
    /// bytes are never read into the rope, but the redraw's image marker still carries
    /// the file's size/mtime), and an off-tick replica load (daemon / wasm) that landed
    /// an *existing* file's bytes but — unlike a local [`Buffer::from_file`] read — has
    /// no synchronous stat, so it records a size-only baseline (`mtime: None`); without
    /// it [`disk_stat`](Buffer::disk_stat) stays `None` and the server fires
    /// `BufNewFile` instead of `BufReadPost` for a file that plainly exists.
    pub fn stamp_disk(&mut self, stat: Option<FileStat>) {
        self.disk = stat;
        self.disk_drift = false;
    }

    /// Record that the remote watch saw the bound file drift from the disk baseline
    /// (off-tick sessions) — see [`disk_drifted`](Self::disk_drifted).
    pub fn note_disk_drift(&mut self) {
        self.disk_drift = true;
    }

    /// Whether the remote watch reported the bound file changed since the baseline was
    /// last taken — the off-tick stand-in for [`disk_changed`](Self::disk_changed), which
    /// needs a synchronous stat the off-tick editor never makes.
    pub fn disk_drifted(&self) -> bool {
        self.disk_drift
    }

    /// The disk snapshot (mtime+size) from the last read/write, or `None` for a
    /// buffer with no file on disk (scratch, or a `:e new-file` not yet written).
    /// The server keys its per-buffer file watch on `(path, this)` so the watch
    /// re-arms whenever the file we track changes identity (a load/reload/save).
    pub fn disk_stat(&self) -> Option<FileStat> {
        self.disk
    }

    /// Whether the bound file changed on disk since bemtvi last read or wrote it —
    /// i.e. something *other* than this buffer touched it. Re-stats the file and
    /// compares its mtime/size against the snapshot from the last read/write.
    ///
    /// A buffer with no path (scratch) never reports changed. A `None`↔`Some`
    /// transition counts: a file that was deleted, or one that appeared where the
    /// buffer expected none (a `:e new-file` whose name another process then
    /// created), both register — in each case a blind `:w` would clobber.
    pub fn disk_changed(&self, fs: &dyn HostFs) -> bool {
        !matches!(self.disk_change(fs), DiskChange::Unchanged)
    }

    /// Classify how the bound file's on-disk state compares to the snapshot from
    /// the last read/write — the richer form of [`disk_changed`](Buffer::disk_changed)
    /// that `:checktime` needs to pick between a reload, a warning, and "file gone".
    /// A path-less (scratch) buffer is always [`DiskChange::Unchanged`].
    pub fn disk_change(&self, fs: &dyn HostFs) -> DiskChange {
        let Some(path) = self.path.as_deref() else {
            return DiskChange::Unchanged;
        };
        match fs.stat(path) {
            stat if stat == self.disk => DiskChange::Unchanged,
            // Snapshot said the file existed (or was just written); now it doesn't.
            None => DiskChange::Vanished,
            // Present but its mtime/size no longer match our snapshot.
            Some(_) => DiskChange::Changed,
        }
    }
}

/// How a buffer's bound file on disk compares to the snapshot bemtvi took when it
/// last read or wrote it. Drives `:checktime`'s reload-vs-warn decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskChange {
    /// The file's mtime/size still match the snapshot — nothing touched it.
    Unchanged,
    /// The file is still present but was modified by something other than us.
    Changed,
    /// The file the buffer was bound to no longer exists on disk.
    Vanished,
}

/// Detect the line-ending convention from a file's decoded text, as vim does with
/// `'fileformats'` of `unix,dos,mac`: Dos when every `\n` follows a `\r`, Mac when there
/// is no `\n` at all but a `\r`, else Unix (no line break at all is Unix too). A file
/// mixing the two is Unix, its `\r`s kept as characters of their lines (`^M`), so nothing
/// a write puts back differs from what was read.
pub(crate) fn detect_fileformat(s: &str) -> crate::options::FileFormat {
    use crate::options::FileFormat;
    let b = s.as_bytes();
    let mut saw_lf = false;
    let mut i = 0;
    while let Some(off) = b[i..].iter().position(|&c| c == b'\n') {
        let at = i + off;
        if at == 0 || b[at - 1] != b'\r' {
            return FileFormat::Unix;
        }
        saw_lf = true;
        i = at + 1;
    }
    if saw_lf {
        FileFormat::Dos
    } else if b.contains(&b'\r') {
        FileFormat::Mac
    } else {
        FileFormat::Unix
    }
}

/// Normalize a decoded file's line endings to `\n` for the rope (the inverse of
/// [`Buffer::to_save_bytes`]'s conversion). Unix text is returned untouched.
pub(crate) fn normalize_eol(s: &str, ff: crate::options::FileFormat) -> Cow<'_, str> {
    use crate::options::FileFormat;
    match ff {
        FileFormat::Unix => Cow::Borrowed(s),
        FileFormat::Dos => Cow::Owned(s.replace("\r\n", "\n")),
        FileFormat::Mac => Cow::Owned(s.replace('\r', "\n")),
    }
}

/// [`unicode::floor_grapheme`](crate::unicode::floor_grapheme) over a rope slice.
fn floor_grapheme_slice(sl: ropey::RopeSlice<'_>, byte: usize) -> usize {
    if byte >= sl.len() {
        return sl.len();
    }
    let byte = sl.floor_char_boundary(byte);
    // Between two ASCII characters there is always a boundary except inside a CRLF
    // (the same O(1) shortcut `unicode::floor_grapheme` takes).
    let b = sl.byte(byte);
    if b.is_ascii()
        && (byte == 0
            || (sl.byte(byte - 1).is_ascii() && !(sl.byte(byte - 1) == b'\r' && b == b'\n')))
    {
        return byte;
    }
    let mut gc = GraphemeCursor::new(byte, sl.len(), true);
    let (chunk, start) = sl.chunk(byte);
    loop {
        match gc.is_boundary(chunk, start) {
            Ok(true) => return byte,
            Ok(false) => return prev_boundary_slice(sl, byte),
            Err(GraphemeIncomplete::PreContext(n)) => {
                let (ctx, ctx_start) = sl.chunk(n - 1);
                gc.provide_context(ctx, ctx_start);
            }
            // `is_boundary` asks only for pre-context; never seen, but fall back to
            // segmenting the materialized line rather than trusting the cursor.
            Err(_) => return crate::unicode::floor_grapheme(&sl.to_string(), byte),
        }
    }
}

/// The grapheme boundary after `byte` (itself a boundary) in a rope slice.
fn next_boundary_slice(sl: ropey::RopeSlice<'_>, byte: usize) -> usize {
    let mut gc = GraphemeCursor::new(byte, sl.len(), true);
    let (mut chunk, mut start) = sl.chunk(byte);
    loop {
        match gc.next_boundary(chunk, start) {
            Ok(Some(n)) => return n,
            Ok(None) => return sl.len(),
            Err(GraphemeIncomplete::NextChunk) => {
                start += chunk.len();
                if start >= sl.len() {
                    return sl.len();
                }
                chunk = sl.chunk(start).0;
            }
            Err(GraphemeIncomplete::PreContext(n)) => {
                let (ctx, ctx_start) = sl.chunk(n - 1);
                gc.provide_context(ctx, ctx_start);
            }
            // Not asked for by `next_boundary`; segment the materialized line instead.
            Err(_) => return crate::unicode::next_grapheme(&sl.to_string(), byte),
        }
    }
}

/// The grapheme boundary before `byte` (itself a boundary, `> 0`) in a rope slice.
fn prev_boundary_slice(sl: ropey::RopeSlice<'_>, byte: usize) -> usize {
    let mut gc = GraphemeCursor::new(byte, sl.len(), true);
    let (mut chunk, mut start) = sl.chunk(byte);
    loop {
        match gc.prev_boundary(chunk, start) {
            Ok(Some(n)) => return n,
            Ok(None) => return 0,
            Err(GraphemeIncomplete::PrevChunk) => {
                if start == 0 {
                    return 0;
                }
                (chunk, start) = sl.chunk(start - 1);
            }
            Err(GraphemeIncomplete::PreContext(n)) => {
                let (ctx, ctx_start) = sl.chunk(n - 1);
                gc.provide_context(ctx, ctx_start);
            }
            // Not asked for by `prev_boundary`; segment the materialized line instead.
            Err(_) => return crate::unicode::prev_grapheme(&sl.to_string(), byte),
        }
    }
}

/// Lines shorter than this wrap faster than a memo lookup pays for itself.
const WRAP_MEMO_MIN_BYTES: usize = 8 * 1024;

/// How many long lines' rows [`Buffer::line_wrap_rows`] remembers. Every window
/// asks for its line's rows many times a key, so with more windows on distinct long
/// lines than this the asks evict one another and every one re-wraps its line.
const WRAP_MEMO_ENTRIES: usize = 16;

/// The most row memory the memo keeps across its entries (a row is a few words; a
/// narrow window has many). The newest entry is always kept, however large, so even
/// a huge line is wrapped once per change rather than on every ask a key makes. The
/// text itself costs nothing: entries share the rope's chunks.
const WRAP_MEMO_ROW_BYTES: usize = 256 * 1024 * 1024;

/// Everything besides the text and the inline splices that decides a line's rows.
#[derive(Clone, Copy, PartialEq, Eq)]
struct WrapKey {
    tabstop: usize,
    width: usize,
    indent: usize,
    linebreak: bool,
    eol: bool,
}

/// A remembered wrap of one long line, keyed on everything it was computed from:
/// its text is `rope[start..start + len]`, a clone of the buffer's rope as it was.
struct WrapMemo {
    rope: Rope,
    start: usize,
    len: usize,
    key: WrapKey,
    splices: Vec<(usize, usize)>,
    segs: std::rc::Rc<[crate::unicode::WrapSeg]>,
}

/// Whether two rope slices hold the same text. Slices of an unchanged line in two
/// clones of one rope walk the very same chunks, so equal chunk pointers settle it
/// without reading the text; anything else compares the bytes.
fn same_text(a: ropey::RopeSlice<'_>, b: ropey::RopeSlice<'_>) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let (mut ca, mut cb) = (a.chunks(), b.chunks());
    loop {
        match (ca.next(), cb.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x.len() == y.len() && std::ptr::eq(x.as_ptr(), y.as_ptr()) => {}
            _ => return a == b,
        }
    }
}

thread_local! {
    /// The long lines [`Buffer::line_wrap_rows`] wrapped last, most recent first.
    static WRAP_MEMO: std::cell::RefCell<Vec<WrapMemo>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A rope line as a `&str` without its line end — borrowed when the line sits in
/// one contiguous chunk (nearly always), copied only when it straddles two.
fn line_slice_cow(sl: ropey::RopeSlice<'_>) -> Cow<'_, str> {
    match sl.as_str() {
        Some(s) => Cow::Borrowed(strip_eol(s)),
        None => Cow::Owned(strip_eol(&sl.to_string()).to_owned()),
    }
}

/// Strip a single trailing line break from `s`: the `\n` that ends a rope line (see
/// [`LINE_TYPE`]). A `\r` before it is a character of the line, kept.
fn strip_eol(s: &str) -> &str {
    s.strip_suffix('\n').unwrap_or(s)
}

/// Whether a decoded file's text ends with a line break in its `'fileformat'` `ff` —
/// the read-side detection for `'endofline'`. Runs on the text before
/// [`normalize_eol`]: a Dos file's `\r\n` (detection guarantees the `\r` before every
/// `\n`) and a Mac file's `\r` count. In a Unix file a final lone `\r` is a character of
/// the last line, not a line end, so that file has no final newline (vim's `'noeol'`).
/// An empty file has no final line break, and so opens as a genuinely empty document.
pub(crate) fn ends_with_line_break(s: &str, ff: crate::options::FileFormat) -> bool {
    match ff {
        crate::options::FileFormat::Mac => s.ends_with('\r'),
        _ => s.ends_with('\n'),
    }
}

fn ensure_trailing_newline(text: &mut Rope) {
    let n = text.len();
    if n == 0 {
        text.insert_char(0, '\n');
    } else if text.get_char(n - 1).map(|c| c != '\n').unwrap_or(true) {
        text.insert_char(n, '\n');
    }
}

/// Shift every buffer-local mark for an edit that replaced the region from point
/// `s` to `oe` with new content ending at point `ne` (the `(row, byte-column)`
/// triple of one [`BufferEdit`]). Called from the single edit choke point
/// [`Buffer::record`], so marks stay correct across every edit path — the same
/// arrangement `extmarks` use.
///
/// Marks are line-oriented, so the rule is expressed on `(row, col)` points
/// rather than bare byte gravity:
/// - A mark **before** the edit (`pos < s`) is untouched.
/// - A mark **at or after** the edit's old end (`pos >= oe`) slides by the edit's
///   row delta, and — only if it sat on the old-end row — by the column delta too.
///   This covers a line inserted/deleted above (row shifts) and text
///   inserted/deleted earlier in the mark's own line (column shifts), and gives a
///   pure insertion *at* the mark right-gravity (the mark rides after inserted
///   text), matching vim.
/// - A mark **inside** the replaced region (`s <= pos < oe`) is dropped when its
///   line is swallowed (`oe.row > pos.row`: a newline at or past the mark's line
///   was deleted, so the line itself is gone — e.g. `dd` on the marked line);
///   otherwise the edit is confined to the mark's line (`cc`, a within-line
///   delete) and the mark collapses to the edit's start rather than vanishing.
fn shift_marks(
    marks: &mut HashMap<char, (usize, usize)>,
    s: (usize, usize),
    oe: (usize, usize),
    ne: (usize, usize),
) {
    if s == oe && oe == ne {
        return; // no-op edit (e.g. an empty insert/remove that still records)
    }
    marks.retain(|_, pos| match shift_point(*pos, s, oe, ne) {
        Some(p) => {
            *pos = p;
            true
        }
        None => false,
    });
}

/// The lines a whole-rope replacement changed, from `old` to `new`: the first
/// differing line and the end (exclusive) of the differing run in each — the
/// common prefix and suffix of lines are left out. `None` when they are equal.
/// Costs a walk over the unchanged prefix and suffix, so callers keep it off the
/// per-keystroke path (it serves undo/redo of a buffer with manual folds).
pub(crate) fn changed_line_span(old: &Rope, new: &Rope) -> Option<(usize, usize, usize)> {
    let (on, nn) = (old.len_lines(LINE_TYPE), new.len_lines(LINE_TYPE));
    let mut p = 0;
    while p < on && p < nn && old.line(p, LINE_TYPE) == new.line(p, LINE_TYPE) {
        p += 1;
    }
    if p == on && p == nn {
        return None;
    }
    let mut q = 0;
    while q < on - p
        && q < nn - p
        && old.line(on - 1 - q, LINE_TYPE) == new.line(nn - 1 - q, LINE_TYPE)
    {
        q += 1;
    }
    Some((p, on - q, nn - q))
}

/// Shift one `(row, byte-col)` position across an edit that replaced the byte
/// range `[s, oe)` with text ending at `ne` (tree-sitter `Point`s). Returns the
/// new position, or `None` when the position sat on a line the edit deleted (so
/// the owner — a mark, a jumplist entry — should be dropped). This is the single
/// rule behind both [`shift_marks`] and the editor's jumplist line-adjustment, so
/// marks and `<C-o>` targets ride edits identically (vim's `mark_adjust`).
pub(crate) fn shift_point(
    pos: (usize, usize),
    s: (usize, usize),
    oe: (usize, usize),
    ne: (usize, usize),
) -> Option<(usize, usize)> {
    if pos < s {
        // entirely before the edit — unaffected
        Some(pos)
    } else if pos >= oe {
        let row = (pos.0 as isize + (ne.0 as isize - oe.0 as isize)) as usize;
        let col = if pos.0 == oe.0 {
            (pos.1 as isize + (ne.1 as isize - oe.1 as isize)) as usize
        } else {
            pos.1
        };
        Some((row, col))
    } else if oe.0 > pos.0 {
        // the position's whole line was deleted (a newline beyond it went) — drop it
        None
    } else {
        // within-line edit covering the position's column — collapse to the edit start
        Some(s)
    }
}

/// vim's `JUMPLISTSIZE` applies to the change list too: at most 100 entries.
const CHANGELIST_SIZE: usize = 100;

/// Shift every change-list entry across an edit, dropping any whose line the edit
/// deleted — the per-buffer analogue of [`shift_marks`], using the same rule so a
/// change position tracks its text exactly like a mark does.
fn shift_changelist(
    list: &mut Vec<(usize, usize)>,
    s: (usize, usize),
    oe: (usize, usize),
    ne: (usize, usize),
) {
    if s == oe && oe == ne {
        return;
    }
    list.retain_mut(|pos| match shift_point(*pos, s, oe, ne) {
        Some(p) => {
            *pos = p;
            true
        }
        None => false,
    });
}

/// Add a change at `pos` to the change list (vim's `add_to_changelist`). A change
/// on the same line as the newest entry just updates that entry's column rather
/// than piling up (so typing a word leaves one entry, not one per keystroke); any
/// other line appends. The list is capped at [`CHANGELIST_SIZE`], dropping the
/// oldest on overflow.
fn add_to_changelist(list: &mut Vec<(usize, usize)>, pos: (usize, usize)) {
    if let Some(last) = list.last_mut() {
        if last.0 == pos.0 {
            *last = pos;
            return;
        }
    }
    if list.len() >= CHANGELIST_SIZE {
        list.remove(0);
    }
    list.push(pos);
}

/// Render a directory's entries into the file-explorer listing text — `../` first,
/// then sub-directories (suffixed `/`), then files, each group sorted
/// case-insensitively (netrw's default). The off-tick / remote counterpart of the
/// explorer plugin's Lua `render` (`prelude/explorer.lua`): the server fills a remote
/// directory's listing from the entries its fetch already read (the `btv.fs` op and the
/// file-open fetch are separate legs, so the plugin can't re-read remotely), so this
/// must match the Lua rendering byte-for-byte. The returned text ends with a trailing
/// newline, ready to load into a buffer. A name holding a line break cannot be one row
/// (nor be opened from its row text), so it is left out; the second value counts those,
/// for the caller to report.
pub fn dir_listing(entries: Vec<crate::host::DirEntry>) -> (String, usize) {
    let total = entries.len();
    let mut entries: Vec<(bool, String)> = entries
        .into_iter()
        .filter(|e| !e.name.contains(['\n', '\r']))
        .map(|e| (e.is_dir, e.name))
        .collect();
    let skipped = total - entries.len();
    // Directories first, then case-insensitive by name (netrw's default sort).
    entries.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    let mut text = String::from("../\n");
    for (is_dir, name) in entries {
        text.push_str(&name);
        if is_dir {
            text.push('/');
        }
        text.push('\n');
    }
    (text, skipped)
}

/// Fold an edit batch into one replaced **row** span `(start, old_end_row,
/// new_end_row)`. `start` and `old_end_row` are rows in the buffer as it stood
/// *before* the batch; `new_end_row` is a row in the buffer as it stands now. All
/// three are edit *positions*, so the rows they touch are inclusive at both ends —
/// the caller converts to whatever end-exclusive span it needs.
///
/// Each edit's points are expressed in the buffer as it stood before *that* edit, so
/// folding them requires mapping each one back through the row shift of every
/// preceding edit. That mapping is only sound while the batch moves strictly forward
/// without overlapping — which is the shape of every common batch (a multi-key
/// insert, a `:s` walking down the buffer, the trailing-newline `normalize`). For
/// anything else (out-of-order or overlapping edits) this returns `None` and the
/// caller falls back to rebuilding whole rather than guessing at a span.
///
/// Shared by the Rust→Lua buffer mirror (which splices its line array from it) and
/// the computed fold sources (which splice their per-line inputs) — one
/// implementation, because a divergence between them would be a silent
/// wrong-rows bug in whichever copy drifted.
pub fn fold_edit_rows(edits: &[BufferEdit]) -> Option<(usize, usize, usize)> {
    let first = edits.first()?;
    let start = first.start_point.0;
    let mut old_end = first.old_end_point.0;
    let mut new_end = first.new_end_point.0;
    // Rows added (negative: removed) by the edits folded so far — what maps a later
    // edit's coordinates back onto the pre-batch buffer. The fold keeps the invariant
    // `new_end - shift == old_end`.
    let mut shift = new_end as isize - old_end as isize;
    for e in &edits[1..] {
        // Strictly forward and non-overlapping: the edit must begin at or after the
        // span folded so far, in the *current* buffer's coordinates.
        if e.start_point.0 < new_end {
            return None;
        }
        // Non-negative by that guard (`old_end_point >= start_point >= new_end`, and
        // `new_end - shift == old_end >= 0`), but resolved fallibly rather than cast.
        old_end = usize::try_from(e.old_end_point.0 as isize - shift).ok()?;
        new_end = e.new_end_point.0;
        shift = new_end as isize - old_end as isize;
    }
    Some((start, old_end, new_end))
}
