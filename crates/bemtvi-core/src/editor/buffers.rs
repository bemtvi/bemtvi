//! Buffer lifecycle (open/switch/alternate) and the buffer-list ex-commands
//! (`:buffers`/`:b`/`:bnext`/`:bdelete`/…).

use super::*;
use crate::buffer::{Buffer, BufferKind, DiskChange, EditBatch};
use crate::host::FileStat;
use crate::mode::Mode;
use std::path::Path;

/// Default height (rows) of a bottom-window scratch listing (`:messages`,
/// `:registers`, …) — matches `:copen`'s default and the old bottom panel.
pub(crate) const LISTING_HEIGHT: usize = 10;

/// A buffer write the editor **deferred** off the keystroke tick — the daemon /
/// edit-host save path (`docs/plans/2026-06-09-edit-host-and-browser-lua.md` →
/// Phase 3e). In a daemon session core does *not* write through the synchronous
/// [`HostFs`](crate::HostFs) (that would block the one editor thread on the
/// network); instead `:w` snapshots the buffer into one of these at command time
/// and the orchestration layer (the server) pushes the bytes over the wire,
/// finalizing the buffer's saved-state only on the daemon's ack via
/// [`Editor::finalize_save`]. The server drains the queue with
/// [`Editor::take_pending_saves`].
pub struct PendingSave {
    /// Monotonic id minted per enqueue, so the server can correlate an ack back to
    /// its request and keep one buffer's overlapping writes ordered.
    pub seq: u64,
    /// The buffer being saved. The ack targets *this* buffer specifically, so a
    /// finalize lands correctly even if the user switched away while it was in flight.
    pub buffer: BufferId,
    /// The resolved write target: the `:w {name}` argument, else the buffer's bound
    /// path. (`mark_written` binds the buffer to this on the ack, as `:w` does.)
    pub path: PathBuf,
    /// The bytes snapshotted at command time — so edits made while the write is in
    /// flight can never tear into what gets persisted.
    pub bytes: Vec<u8>,
    /// Line count of the snapshot, for the `"{name}" {lines}L, {bytes}B written`
    /// echo the server emits on the ack (vim reports what was *written*, not the
    /// buffer's possibly-since-edited current state).
    pub lines: usize,
    /// Whether the snapshotted bytes leave the file's last line unterminated — the
    /// `[noeol]` tag in that same echo. Captured here for the same reason `lines` is:
    /// the message describes the bytes that went over the wire, and the buffer may
    /// have been edited (or had `'fixendofline'` toggled) before the ack lands.
    pub noeol: bool,
    /// The buffer's [`changedtick`](crate::Buffer::changedtick) when `bytes` were
    /// taken. The ack compares it against the buffer's current one
    /// ([`Editor::finalize_save`]): an edit made while the write was in flight moves it,
    /// and the buffer must stay `modified` because what landed on the remote is this
    /// snapshot, not what the buffer now holds.
    pub changedtick: u64,
    /// A quit to replay once this write acks: `Some(bang)` for `:wq` / `:x` (run
    /// `:q` / `:q!`), `None` for a plain `:w`. The editor defers the quit until the
    /// bytes are safely on the remote — an unflushed write is never silently
    /// abandoned by an exiting editor.
    pub then_quit: Option<bool>,
    /// `:w!`: write even over a read-only file. The daemon refuses an unforced write
    /// to one with `E505`, the same check the local save makes.
    pub force: bool,
    /// An unforced write to a file other than the buffer's own: the daemon refuses
    /// it if the file already exists (`E13`), the check a local save makes.
    pub no_clobber: bool,
    /// A `:[range]w` of part of the buffer: the ack writes no saved-state (the buffer
    /// keeps its name and its `modified` flag), see [`Editor::finalize_partial_save`].
    pub partial: bool,
}

/// A write the editor recorded but has **not yet committed** — the pre-write intent
/// that lets `BufWritePre` fire (and, in the async model, settle) *before* the bytes
/// are serialized, matching vim's contract. `:w` / `:wq` / `:wall` push one of these
/// per buffer instead of writing inline; the server fires `BufWritePre`, waits for its
/// handlers, then calls [`Editor::commit_pre_write`], which performs the actual disk
/// write (or off-tick [`enqueue_save_of`](Editor::enqueue_save_of)) and records the
/// completed write for `BufWritePost`. Drained by the server with
/// [`Editor::take_pending_pre_writes`].
pub struct PreWrite {
    /// A monotonic id (shared with [`PendingSave::seq`]) so a `:wqa` can gate its quit on
    /// each write's *completion* — a synchronous commit or an off-tick ack — uniformly.
    pub seq: u64,
    /// The buffer to write. Targeted by id so a `:wall` of a non-current buffer commits
    /// the right one even if focus moved between the intent and the commit.
    pub buffer: BufferId,
    /// The resolved `:w {name}` target, or `None` to write the buffer's own bound path.
    pub path: Option<PathBuf>,
    /// A quit to run once the write commits: `Some(bang)` for `:wq` / `:x` (run
    /// `:q` / `:q!`), `None` for a plain `:w`. Deferred to the commit so the window
    /// closes only after the (possibly `BufWritePre`-delayed) write lands.
    pub then_quit: Option<bool>,
    /// Whether the per-file `"{name}" {lines}L, {bytes}B written` echo fires on commit.
    /// `:w` reports; `:wall` suppresses it (it prints its own `N buffer(s) written`
    /// summary), matching vim. A *failed* write always echoes its error regardless.
    pub report: bool,
    /// `:[range]w`: write only lines `lo..=hi` (0-based). Such a write leaves the
    /// buffer as it was — its name, its `modified` flag, its saved undo state — since
    /// what's on disk is not the buffer.
    pub range: Option<(usize, usize)>,
    /// `:w!`: write over a read-only file (vim's `E505` override).
    pub force: bool,
}

/// What [`Editor::commit_pre_write`] did, so the server can advance a `:wqa` quit gate.
/// A synchronous write completes here (success or failure); an off-tick write is only
/// *enqueued* here — its completion is the daemon ack ([`Editor::finalize_save`]).
pub enum CommitOutcome {
    /// A synchronous write landed on disk; carries its [`PreWrite::seq`].
    Committed(u64),
    /// A synchronous write failed (the error is echoed); carries its [`PreWrite::seq`].
    Failed(u64),
    /// An off-tick write was enqueued; the ack drives the gate later, so nothing to do now.
    Deferred,
}

/// Saved focused-window state for a transient "make buffer B current" scope — vim's
/// `aucmd_prepbuf`. Unlike [`Editor::switch_buffer`] it touches no alternate / jumplist /
/// `"` mark / buffer-home-layer state; it exists only so a write autocmd (and the buffer
/// mutation it may run via `vim.cmd`) sees the buffer being written as current, then
/// restores exactly. Returned by [`Editor::begin_write_scope`], consumed by
/// [`Editor::end_write_scope`].
pub struct WriteScope {
    prev: BufferId,
    cursor: Cursor,
    top: usize,
    leftcol: usize,
    swapped: bool,
}

/// A completed write the server fires `BufWritePost` for. Recording the finished write
/// (rather than firing inline) keeps `bemtvi-core` free of event types, exactly as the
/// buffer-lifecycle diff does for `BufEnter`/`FileType`. `BufWritePre` already fired
/// before the bytes — synchronously from the pre-write drain (`:w`/`:wall`), or, off-tick,
/// before the enqueue — so only `BufWritePost` remains here.
pub struct WriteEvent {
    /// The buffer that was written (resolves `vim.bo.filetype` / the snapshot for the
    /// autocmd, and `<abuf>`).
    pub buffer: BufferId,
    /// The path written — the autocmd's `<afile>` / `match` (glob-matchable, `*.rs`).
    pub path: PathBuf,
}

/// A `:wqa` / `:xa` quit the editor **deferred** until every write of a multi-buffer
/// `:wall` batch has acked — the all-buffers-ack-then-quit machinery of the daemon
/// save path (`docs/plans/2026-06-09-edit-host-and-browser-lua.md` → Phase 3, the fs
/// leg's multi-buffer write slice). The single-buffer `:wq` rides [`PendingSave::then_quit`]
/// (one save, one `:q`); a batch quit can't, because it must wait for *all* of the
/// batch's writes — so core hands the server this set of seqs to watch and the server
/// fires `:qa` only once every one has acked (and **cancels** the quit if any fails,
/// exactly as the single-buffer `:wq` does). The server drains it with
/// [`Editor::take_pending_quit_all`].
pub struct PendingQuitAll {
    /// The `:qa!` bang — force-quit (discard any *other* still-modified buffer) once the
    /// batch acks, vs. `:qa`'s `E37` guard. Carried verbatim from the `:wqa!` / `:xa!`.
    pub bang: bool,
    /// The [`PendingSave::seq`] of every write this `:wqa` enqueued. The server removes
    /// each as it acks; when the set empties it replays the quit. Empty would mean
    /// "nothing to save" — but core quits directly in that case and never enqueues this.
    pub seqs: Vec<u64>,
}

/// The position a buffer's still-in-flight open is expected to land on: a located jump's
/// target ([`Editor::land_cursor`]), or the view a window is waiting to get back (a session
/// restore, a focus change onto a not-yet-fetched buffer).
///
/// It exists because a deferred open hands out an EMPTY buffer first: clamping a position
/// against it snaps to the top, and the content then arrives and looks correctly placed
/// while the position is gone. Recording it here lets the read landing
/// (`settle_loaded_cursor`) apply the real thing.
#[derive(Clone, Copy)]
pub(crate) struct PendingOpenCursor {
    /// The buffer being fetched — the target only applies when *this* buffer's read lands
    /// (and it is still the current one).
    pub buffer: BufferId,
    /// 0-based line to land on.
    pub line: usize,
    /// 0-based byte column to land on.
    pub col: usize,
    /// The window's saved first visible line, when the waiting thing is a whole *view*
    /// (a restored or re-entered window) rather than a jump. `None` for a jump, which
    /// scrolls minimally around its landing like any other navigation.
    pub top: Option<usize>,
}

/// A buffer open the editor **deferred** off the keystroke tick — `:edit` over the
/// daemon wire (`docs/plans/2026-06-09-edit-host-and-browser-lua.md` → Phase 3f). In a
/// daemon session core does *not* read through the synchronous [`HostFs`](crate::HostFs)
/// (that would block the one editor thread on the network); `:edit` creates an empty
/// buffer named for the file, switches to it, and enqueues one of these. The server
/// fetches the bytes over `HostFsAsync` off-tick and fills the buffer with
/// [`Editor::load_str_into`] — the read companion to [`PendingSave`].
pub struct PendingOpen {
    /// The (already-created, empty) buffer to fill once the fetch lands. Targeted by id
    /// so the load is correct even if the user switched away while it was in flight.
    pub buffer: BufferId,
    /// The file to fetch — the `:edit {path}` argument (or the reloaded buffer's path).
    pub path: PathBuf,
    /// A `:e ++enc=<encoding>` override to decode this read with, bypassing
    /// `'fileencodings'` detection. `None` for an ordinary open. Carried here because a
    /// deferred open is filled on a later tick, after the editor's transient
    /// [`forced_read_encoding`](super::Editor) field has been cleared.
    pub force_encoding: Option<String>,
}

/// Why a file-backed buffer's on-disk state changed, as reported to a
/// `FileChangedShell` handler through `v:fcs_reason` (and the warning
/// [`Editor::warn_file_change`] echoes when no handler redirects it). A subset of
/// neovim's reasons — bemtvi's stat snapshot is mtime+size, so it can't distinguish
/// `"mode"` / `"time"` from `"changed"`, and collapses them into `Changed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChangeReason {
    /// The file the buffer was bound to no longer exists (`v:fcs_reason = "deleted"`).
    Deleted,
    /// The file changed on disk **and** the buffer has unsaved edits — a true
    /// conflict, never silently clobbered (`v:fcs_reason = "conflict"`).
    Conflict,
    /// The file changed on disk and the buffer is unmodified, but it was not
    /// autoreloaded (`'noautoread'`) (`v:fcs_reason = "changed"`).
    Changed,
}

impl FileChangeReason {
    /// The `v:fcs_reason` string neovim exposes to a `FileChangedShell` handler.
    pub fn as_str(self) -> &'static str {
        match self {
            FileChangeReason::Deleted => "deleted",
            FileChangeReason::Conflict => "conflict",
            FileChangeReason::Changed => "changed",
        }
    }
}

/// What [`Editor::begin_file_change`] decided about a file-change reconcile — the
/// hand-off to the server, which owns the `FileChangedShell` Lua round-trip the pure
/// core can't drive.
pub enum FileChangeAction {
    /// The file is unchanged — nothing to do.
    None,
    /// The buffer was silently autoreloaded (`'autoread'`, unmodified). No
    /// `FileChangedShell` fires (neovim reloads before the autocmd), but the server
    /// still fires `FileChangedShellPost`.
    Reloaded,
    /// The change needs the `FileChangedShell` round-trip: the server sets
    /// `v:fcs_reason` to this reason, fires the autocmd, and honors `v:fcs_choice`
    /// (`"reload"`/`"edit"` → [`Editor::reload_buffer`]; `"ask"`/none →
    /// [`Editor::warn_file_change`]).
    Autocmd(FileChangeReason),
}

impl Editor {
    /// Set a buffer-local option on buffer `id` from outside the editor (the Lua
    /// `vim.bo` / `nvim_set_option_value` bridge). `value` is the option's scalar:
    /// a number for `tabstop`/`shiftwidth`/`softtabstop`/the `fold*` knobs/
    /// `undolevels` (booleans arrive through [`Editor::set_buffer_option_bool`]). It
    /// is clamped to each option's valid range (`tabstop ≥ 1`, `shiftwidth ≥ 0`,
    /// `softtabstop ≥ -1`, `undolevels ≥ -1`). An unknown buffer is ignored (it is
    /// mirror-guarded); a number written to an option that isn't numeric fails loud
    /// (`E474`) rather than being dropped.
    pub fn set_buffer_option_num(&mut self, id: BufferId, name: &str, value: i64) {
        // Every arm below writes a `bo` mirror row (`tabstop`/`shiftwidth`/
        // `softtabstop`/the `fold*` knobs) — see `bump_options_generation`. The
        // bump also covers the `refresh_folds()` rebuild below (a fold change
        // repaints but never moves a `bo` row, so it is harmless over-push).
        self.bump_options_generation();
        let Some(ob) = self.buffers.map.get_mut(&id) else {
            return;
        };
        match name {
            // The indent widths feed `" ".repeat` fills and `fill_indent`'s tab
            // loop, so an unbounded value turns a `<Tab>` / `>>` into a
            // capacity-overflow panic (or OOM) — the same 10000 cap the `:set`
            // path enforces loud (E474); here, matching this bridge's ignore-garbage
            // convention, it is clamped silently.
            "tabstop" => {
                ob.buffer.options.tabstop = value.clamp(1, 10000) as usize;
            }
            "shiftwidth" => {
                ob.buffer.options.shiftwidth = value.clamp(0, 10000) as usize;
            }
            "softtabstop" => {
                ob.buffer.options.softtabstop = value.clamp(-1, 10000) as isize;
            }
            "foldnestmax" => ob.buffer.options.foldnestmax = value.max(1) as usize,
            "foldminlines" => ob.buffer.options.foldminlines = value.max(0) as usize,
            // `'undolevels'` bounds the undo history rather than any computed
            // structure, so it returns before the re-fold below. `-1` ("record no
            // undo") is its floor, as on the `:set` path — which rejects anything
            // lower loud; this bridge clamps, per the convention above.
            "undolevels" => {
                ob.buffer.options.undolevels = value.max(-1);
                return;
            }
            _ => {
                self.reject_bridge_option(name, value, "not a number option");
                return;
            }
        }
        // `shiftwidth`/`tabstop` change the indent scale and the two `fold*` knobs the
        // computed structure, so a buffer the focused window shows must re-fold.
        self.refresh_folds();
    }

    /// Set a boolean buffer-local option (`expandtab`, `ts_highlight`) on buffer
    /// `id`. The boolean companion to [`Editor::set_buffer_option_num`].
    pub fn set_buffer_option_bool(&mut self, id: BufferId, name: &str, value: bool) {
        // Every arm below writes a `bo` mirror row (`expandtab`/`autoindent`/
        // `modified`/…); `ts_highlight` bumps again via `set_ts_highlight` — see
        // `bump_options_generation`.
        self.bump_options_generation();
        // `ts_highlight` is the treesitter-enable noun (`btv.bo.ts_highlight`); it
        // lives in the per-buffer enable map, not an `options` slot, so route it
        // through the dedicated setter (which also drops/restores the parse).
        if name == "ts_highlight" {
            if self.buffers.map.contains_key(&id) {
                self.set_ts_highlight(id, value);
            }
            return;
        }
        let Some(ob) = self.buffers.map.get_mut(&id) else {
            return;
        };
        if name == "expandtab" {
            ob.buffer.options.expandtab = value;
        } else if name == "autoindent" {
            ob.buffer.options.autoindent = value;
        } else if name == "smartindent" {
            ob.buffer.options.smartindent = value;
        } else if name == "autopairs" {
            ob.buffer.options.autopairs = value;
        } else if name == "indentemptylines" {
            ob.buffer.options.indentemptylines = value;
        } else if name == "bomb" {
            ob.buffer.options.bomb = value;
        } else if name == "endofline" {
            ob.buffer.options.endofline = value;
        } else if name == "fixendofline" {
            ob.buffer.options.fixendofline = value;
        } else if name == "modifiable" {
            ob.buffer.options.modifiable = value;
        } else if name == "modified" {
            // vim's `:set [no]modified` (`vim.bo.modified = …`): set or clear the
            // change flag directly. Clearing it is how a plugin that fills a buffer as
            // a *read* (a `BufReadCmd` listing) tells the editor "this is the file's
            // content, not an unsaved edit", so the buffer shows no `[+]` and doesn't
            // block `:q` with E37 — the `btv.view` `set_view_lines` clear, reached via
            // the public option surface for a plugin-filled ordinary buffer.
            ob.buffer.modified = value;
        } else {
            self.reject_bridge_option(name, value, "not a boolean option");
        }
    }

    /// Set a string buffer-local option (`regexsyntax` / `fileencoding`) on buffer
    /// `id` — the `vim.bo` string companion to [`Editor::set_buffer_option_num`]. An
    /// unknown buffer is ignored; an invalid value (a `regexsyntax` other than
    /// `"pcre"`/`"vim"`, an unknown `fileencoding` label) or a string written to a
    /// non-string option fails loud (`E474`) like the `:set` path, leaving the option
    /// untouched.
    pub fn set_buffer_option_str(&mut self, id: BufferId, name: &str, value: &str) {
        // Every arm below writes a `bo` mirror row (`filetype`/`commentstring`/
        // `foldexpr`/`foldmarker`/`regexsyntax`/`fileencoding`/`fileformat`); the
        // `filetype` and `ts_highlight` arms bump again internally — see
        // `bump_options_generation`.
        self.bump_options_generation();
        // `filetype` is the treesitter language noun (`btv.bo.filetype`); route it
        // through `set_filetype` (which refreshes the parse). `""` = no filetype.
        if name == "filetype" {
            if self.buffers.map.contains_key(&id) {
                self.set_filetype(id, value);
            }
            return;
        }
        // `commentstring` is the comment-operator template, stored as a per-buffer
        // override beside the filetype (not a `BufferOptions` slot). Empty clears
        // it, falling back to the filetype default.
        if name == "commentstring" {
            if self.buffers.map.contains_key(&id) {
                self.set_commentstring(id, value);
            }
            return;
        }
        // `foldexpr` is likewise a per-buffer string (not a `Copy` `BufferOptions`
        // slot). `set_foldexpr` operates on the focused buffer; only forward a write
        // for that buffer (a non-focused write is a no-op here, matching the
        // focused-window fold model). Rebuilds the structure.
        if name == "foldexpr" {
            if id == self.current_buffer_id() {
                self.set_foldexpr(value);
            }
            return;
        }
        // `foldmarker` is the `foldmethod=marker` delimiter pair, likewise a
        // per-buffer string (not a `Copy` `BufferOptions` slot). Like `foldexpr`,
        // `set_foldmarker` operates on the focused buffer, so only a write for that
        // buffer applies (the focused-window fold model). A malformed value (not a
        // `start,end` pair) fails loud, as on the `:set` path; an empty value
        // resets to vim's default markers.
        if name == "foldmarker" {
            if id == self.current_buffer_id() {
                let parts: Vec<&str> = value.split(',').collect();
                if value.is_empty() {
                    self.reset_foldmarker();
                } else if parts.len() == 2
                    && !parts[0].is_empty()
                    && !parts[1].is_empty()
                    && parts[0] != parts[1]
                {
                    self.set_foldmarker(parts[0], parts[1]);
                } else {
                    self.reject_bridge_option(name, value, "");
                }
            }
            return;
        }
        let Some(ob) = self.buffers.map.get_mut(&id) else {
            return;
        };
        if name == "regexsyntax" {
            ob.buffer.options.regexsyntax = match value {
                "pcre" => crate::options::RegexSyntax::Pcre,
                "vim" => crate::options::RegexSyntax::Vim,
                _ => return self.reject_bridge_option(name, value, ""),
            };
        } else if name == "fileencoding" {
            // Like `regexsyntax`: an unknown label fails loud (E474) and the buffer
            // keeps its encoding. Empty means UTF-8.
            ob.buffer.options.fileencoding = if value.is_empty() {
                crate::encoding::Encoding::UTF8
            } else {
                match crate::encoding::Encoding::from_label(value) {
                    Some(e) => e,
                    None => return self.reject_bridge_option(name, value, ""),
                }
            };
        } else if name == "fileformat" {
            // The line-ending convention (`btv.bo.fileformat = "dos"`), the `vim.bo`
            // companion to the enumerated `:set fileformat` path. An unknown label
            // fails loud, like `fileencoding` above.
            ob.buffer.options.fileformat = match crate::options::FileFormat::from_label(value) {
                Some(ff) => ff,
                None => return self.reject_bridge_option(name, value, ""),
            };
        } else if name == "foldmethod" {
            // `btv.bo.foldmethod = "indent"`, the `vim.bo` companion to the enumerated
            // `:set foldmethod` path, refusing an unknown or not-yet-implemented value
            // the same way; a recognized value rebuilds the fold structure.
            match crate::options::FoldMethod::from_label(value) {
                Ok(fdm) => ob.buffer.options.foldmethod = fdm,
                Err(crate::options::FoldMethodErr::Unknown) => {
                    return self.reject_bridge_option(name, value, "");
                }
                Err(crate::options::FoldMethodErr::Unimplemented) => {
                    return self.echo(format!("foldmethod={value} is not supported yet"));
                }
            }
            self.refresh_folds();
        } else if let Some(n) = crate::options::coerce_num_option_str(name, value) {
            // A number option written as a string (`btv.bo.tabstop = "4"`) is coerced,
            // as neovim configs often spell it.
            self.set_buffer_option_num(id, name, n);
        } else {
            self.reject_bridge_option(name, value, "not a string option");
        }
    }

    /// Refuse a `vim.bo` / `vim.wo` bridge write the option can't take — an unknown
    /// enumerated label, a malformed spec, or a value of the wrong Lua type — with the
    /// same `E474` the `:set` path gives, instead of dropping it while the config line
    /// appears to have worked. `why` (when non-empty) says what kind of value was wrong.
    pub(crate) fn reject_bridge_option(
        &mut self,
        name: &str,
        value: impl std::fmt::Display,
        why: &str,
    ) {
        if why.is_empty() {
            self.echo(format!("E474: Invalid argument: {name}={value}"));
        } else {
            self.echo(format!("E474: Invalid argument: {name}={value} ({why})"));
        }
    }

    /// Drain buffer `id`'s LSP edit journal — the buffer-addressed form of the
    /// drain `sync_lsp` does on the current buffer via `take_lsp_edits`, so the
    /// server can flush a `didChange` for a *non-current* buffer a workspace edit
    /// just touched. `None` if no such buffer is open.
    pub fn take_lsp_edits_of(&mut self, id: BufferId) -> Option<EditBatch> {
        self.buffers
            .map
            .get_mut(&id)
            .map(|ob| ob.buffer.take_lsp_edits())
    }

    /// Drain buffer `id`'s **Lua-treesitter** edit journal — the byte-delta stream
    /// the server projects into neovim's `on_bytes` tuples for the Lua side (so it
    /// can reparse incrementally instead of re-reading the whole snapshot).
    /// Parallel to [`Editor::take_lsp_edits_of`]; `None` if no such buffer is open.
    pub fn take_lua_ts_edits_of(&mut self, id: BufferId) -> Option<EditBatch> {
        self.buffers
            .map
            .get_mut(&id)
            .map(|ob| ob.buffer.take_lua_ts_edits())
    }

    /// Drain buffer `id`'s **mirror** edit journal — the line-delta stream the
    /// server folds into one replaced line span for the Rust→Lua buffer mirror
    /// (`btv._bufs`). `None` for an unknown buffer. Sibling of
    /// [`take_lua_ts_edits_of`](Self::take_lua_ts_edits_of), with its own drain
    /// cursor: `push_buf_mirror` drains both in the same pass.
    pub fn take_mirror_edits_of(&mut self, id: BufferId) -> Option<EditBatch> {
        self.buffers
            .map
            .get_mut(&id)
            .map(|ob| ob.buffer.take_mirror_edits())
    }

    /// Drain buffer `id`'s **fold** edit journal — the row-span stream the computed
    /// fold sources splice their cached per-line inputs from. `None` for an unknown
    /// buffer. Sibling of [`take_mirror_edits_of`](Self::take_mirror_edits_of), with
    /// its own drain cursor.
    pub(crate) fn take_fold_edits_of(&mut self, id: BufferId) -> Option<EditBatch> {
        self.buffers
            .map
            .get_mut(&id)
            .map(|ob| ob.buffer.take_fold_edits())
    }

    /// All open buffer ids, ascending (the `nvim_list_bufs` order). Global across
    /// every layer — the neovim API lists *all* buffers regardless of which dock or
    /// the main area they live in.
    pub fn buffer_ids(&self) -> Vec<BufferId> {
        self.buffers.map.keys().copied().collect()
    }

    /// Open buffer ids that belong to `layer`, ascending. The buffer list is
    /// **per-layer**: each buffer's home is the window layer it was last shown in
    /// (`OpenBuffer::layer`), so a dock's buffers and the main area's buffers form
    /// disjoint lists. Backs the focused-layer `:ls` and the same-layer close
    /// fallback.
    pub(crate) fn buffers_in_layer(&self, layer: Layer) -> Vec<BufferId> {
        self.buffers
            .map
            .iter()
            .filter(|(id, ob)| ob.layer == layer && self.is_listed_buffer(**id))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Whether buffer `id` is a **listed document** — the buffers `:ls` shows and
    /// `:bnext`/`:bprev` cycle. Excludes the non-document *surfaces*: plugin views
    /// (`btv.view`: a diff pane, a file tree, …), panel display buffers (`[Messages]`,
    /// `[Buffers]`, …), and doc floats. The single source of truth for "what's in `:ls`",
    /// shared by [`buffers_in_layer`](Self::buffers_in_layer) (the listing) and the
    /// workspace session's hidden-buffer capture, so the two never drift. Layer-independent
    /// — the per-layer scoping of `:ls` is applied separately by its caller.
    pub(crate) fn is_listed_buffer(&self, id: BufferId) -> bool {
        let Some(ob) = self.buffers.map.get(&id) else {
            return false;
        };
        ob.buffer.view_id().is_none() && !self.is_panel_buffer(id) && !self.is_doc_float_buffer(id)
    }

    /// Record that buffer `id` now lives in `layer` (its window layer). A no-op if
    /// `id` is not an open buffer.
    pub(crate) fn set_buffer_layer(&mut self, id: BufferId, layer: Layer) {
        if let Some(ob) = self.buffers.map.get_mut(&id) {
            ob.layer = layer;
        }
    }

    /// Open buffer ids that belong to the **focused** layer, ascending — the
    /// per-region buffer list that `:ls` shows and the `btv.buf.list{ focused = true }`
    /// Lua API exposes. (The global [`Editor::buffer_ids`] lists every layer.)
    pub fn focused_buffer_ids(&self) -> Vec<BufferId> {
        self.buffers_in_layer(self.focused_layer)
    }

    /// vim's alternate buffer (`#`) as a **live handle** — the `<C-^>` target — or
    /// `None` until a switch sets one. The twin of
    /// [`Editor::alternate_file_name`](Self::alternate_file_name), which is the *name*
    /// `#` expands to and deliberately outlives the buffer that named it: the handle
    /// is what a buffer *list* (`:ls`'s `#` flag, the `buffers` picker) marks a row
    /// with, the name is what `:e #` reopens.
    pub fn alternate_buffer(&self) -> Option<BufferId> {
        self.alternate
    }

    /// Buffer `id`'s last-known cursor line (0-based): the **live** cursor when it is
    /// the current buffer, otherwise the position stashed when it was switched away
    /// from. This is what `:ls` reports as `line N` — one accessor so the listing, the
    /// Lua buffer mirror (`btv.bufinfo.get().lnum`, the `buffers` picker's line column)
    /// and any later reader can never drift apart. `None` if no such buffer is open.
    pub fn buffer_last_line(&self, id: BufferId) -> Option<usize> {
        let ob = self.buffers.map.get(&id)?;
        Some(if id == self.cur_buffer() {
            self.cursor.line
        } else {
            ob.saved_cursor.line
        })
    }

    /// Make `id` the current buffer (the `nvim_set_current_buf` entry point).
    /// A no-op if `id` is not an open buffer.
    pub fn set_current_buffer(&mut self, id: BufferId) {
        self.switch_buffer(id);
    }

    /// The file path buffer `id` is bound to, or `None` if it has none (a
    /// scratch surface) or no such buffer is open. [`buffer_name`](Self::buffer_name)
    /// is the display spelling of the same fact; callers that need the path (a
    /// filetype derivation, a disk comparison) read it here, not off the current
    /// buffer — a `BufLeave` handler inspects the buffer being *left*.
    pub fn buffer_path(&self, id: BufferId) -> Option<&std::path::Path> {
        self.buffers
            .map
            .get(&id)
            .and_then(|ob| ob.buffer.path.as_deref())
    }

    /// The file name of buffer `id` (`""` for an unnamed buffer), or `None` if
    /// no such buffer is open.
    pub fn buffer_name(&self, id: BufferId) -> Option<String> {
        self.buffers.map.get(&id).map(|ob| {
            ob.buffer
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        })
    }

    /// [`buffer_name`](Self::buffer_name) with vim's listing fallback: `[No Name]`
    /// for an unknown id or an unnamed (scratch) buffer. The one spelling of the
    /// fallback the `:jumps` / mark-listing / which-key detail columns share.
    pub(crate) fn buffer_fallback_name(&self, id: BufferId) -> String {
        self.buffer_name(id)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "[No Name]".to_string())
    }

    /// The buffer's user-facing *display* name — the same precedence the rendered
    /// statusline and tab label use (see [`crate::view`]'s `file_name`): a terminal
    /// buffer's window title, else a plugin view's (`btv.view`) `name`, else the file
    /// path; `""` for a genuinely unnamed buffer. This is what `nvim_buf_get_name` /
    /// `btv.buf.name` return, so the API matches what the user sees in the statusline.
    /// Distinct from [`Self::buffer_name`], which is strictly the file path (what
    /// shada / LSP / marks / jumps need — they must not see a view or terminal label).
    pub fn display_name(&self, id: BufferId) -> String {
        if let Some(title) = self.terminal_title(id).filter(|t| !t.is_empty()) {
            return title;
        }
        if let Some(name) = self
            .buffer_of(id)
            .and_then(|b| b.view_name.as_ref())
            .filter(|n| !n.is_empty())
        {
            return name.clone();
        }
        self.buffer_name(id).unwrap_or_default()
    }

    /// Create a new empty buffer and return its id, without switching to it
    /// (the `nvim_create_buf` entry point).
    pub fn create_buffer(&mut self) -> BufferId {
        self.add_buffer(Buffer::empty())
    }

    /// Editable lines of buffer `id`, or `None` if no such buffer is open
    /// (the buffer-addressed form of [`Editor::lines`]).
    pub fn lines_of(&self, id: BufferId) -> Option<Vec<String>> {
        self.buffers.map.get(&id).map(|ob| ob.buffer.lines())
    }

    /// Number of editable lines in buffer `id`, or `None` if no such buffer is
    /// open. Cheap (no text copy), unlike [`Editor::lines_of`].
    pub fn line_count_of(&self, id: BufferId) -> Option<usize> {
        self.buffers.map.get(&id).map(|ob| ob.buffer.line_count())
    }

    /// Editable lines `[start, end)` of buffer `id`, clamped to the buffer (so the
    /// phantom trailing line is never returned), or `None` if no such buffer is open.
    /// The range form of [`Editor::lines_of`], for a caller that needs only the rows
    /// that changed — the Rust→Lua mirror's line delta, which must not pay
    /// `lines_of`'s whole-buffer copy on every edit.
    pub fn lines_range_of(&self, id: BufferId, start: usize, end: usize) -> Option<Vec<String>> {
        self.buffers.map.get(&id).map(|ob| {
            let end = end.min(ob.buffer.line_count());
            (start.min(end)..end).map(|i| ob.buffer.line(i)).collect()
        })
    }

    /// Replace lines `[start, end)` of buffer `id` with `replacement` — the
    /// buffer-addressed core of `nvim_buf_set_lines`, and the SOLE buffer-*text*
    /// mutation the `btv.*` Lua API reaches (queued as [`BufOp::SetLines`] and applied
    /// after the chunk). `start`/`end` are 0-based, end-exclusive, and already resolved
    /// (negatives folded, bounds clamped) by the Lua front against the live line count;
    /// they are re-clamped here for safety.
    ///
    /// The edit is one independently-undoable group ([`Editor::push_undo_for`]) routed
    /// through the [`Buffer::insert`] / [`Buffer::remove`] chokepoints — so `changedtick`,
    /// the treesitter / LSP / on-bytes journals, and the buffer mirror all follow it —
    /// and [`Buffer::normalize`]d to keep the rope's single trailing `\n` invariant.
    ///
    /// Fails loud (`Err`) rather than silently no-op when the buffer is gone or read-only
    /// (a live terminal, directory listing, `btv.view`, or quickfix display, or an ordinary
    /// `nomodifiable` buffer) — vim's `E21`. The Lua wrapper rejects the promise with it.
    pub fn api_set_lines(
        &mut self,
        id: BufferId,
        start: usize,
        end: usize,
        replacement: &[String],
    ) -> Result<(), String> {
        // Resolve the byte span under an immutable borrow, then drop it before mutating.
        let (from, to) = {
            let buf = match self.buffer_of(id) {
                Some(b) => b,
                None => return Err(format!("invalid buffer id: {}", id.0)),
            };
            if buf.read_only() || !buf.options.modifiable {
                return Err("E21: Cannot make changes, 'modifiable' is off".to_string());
            }
            let count = buf.line_count();
            let start = start.min(count);
            let end = end.clamp(start, count);
            let from = buf.line_start(start);
            // Through the line *after* the range, or the whole rope (trailing `\n`
            // included) when the range runs to the last line — mirrors `ex_delete`.
            let to = if end >= count {
                buf.len_bytes()
            } else {
                buf.line_start(end)
            };
            (from, to)
        };
        // A quickfix / location-list display buffer is read-only too, but its identity
        // is an editor-side registry rather than a `Buffer` flag (checked separately).
        if self.qf_context_of_buffer(id).is_some() {
            return Err("E21: Cannot make changes, 'modifiable' is off".to_string());
        }

        // Each replacement line becomes a whole line: join with `\n` plus a trailing one
        // so the splice can't merge the last line into the following kept line (an empty
        // replacement is a pure deletion). `normalize` restores the single trailing `\n`.
        let chunk = if replacement.is_empty() {
            String::new()
        } else {
            let mut s = replacement.join("\n");
            s.push('\n');
            s
        };

        self.push_undo_for(id);
        let buf = self
            .buffer_of_mut(id)
            .expect("buffer existed under the borrow above");
        buf.remove(from..to);
        if !chunk.is_empty() {
            buf.insert(from, &chunk);
        }
        buf.normalize();
        buf.modified = true;
        // Keep the focused cursor in bounds when the edit shrank its own buffer (vim
        // adjusts cursors across a set_lines); background windows clamp when refocused.
        if id == self.cur_buffer() {
            self.clamp_cursor();
        }
        Ok(())
    }

    /// Replace the **character range** `(start_row, start_col)..(end_row, end_col)`
    /// — 0-based, end-exclusive, columns byte offsets within the line — with
    /// `replacement` (a list of lines joined by `\n`, with **no** trailing newline
    /// added, unlike [`api_set_lines`](Self::api_set_lines)). The precise sub-line
    /// counterpart of `nvim_buf_set_text`: the edit a snippet / structural-edit
    /// plugin uses to splice a body over a trigger word or update a mirror inline.
    ///
    /// Goes through the same single edit choke point as every other mutation, so
    /// extmarks shift correctly (honoring their gravity) and it folds into an open
    /// insert-undo group when one exists (a completion-accept expansion is one undo
    /// step), else opens its own. Fails loud on a read-only / `nomodifiable` buffer
    /// or an inverted span. Positions past the buffer / line end clamp into range,
    /// matching neovim's tolerance.
    pub fn api_set_text(
        &mut self,
        id: BufferId,
        start_row: usize,
        start_col: usize,
        end_row: usize,
        end_col: usize,
        replacement: &[String],
    ) -> Result<(), String> {
        // Resolve the byte span under an immutable borrow, then drop it before mutating.
        let (from, to) = {
            let buf = match self.buffer_of(id) {
                Some(b) => b,
                None => return Err(format!("invalid buffer id: {}", id.0)),
            };
            if buf.read_only() || !buf.options.modifiable {
                return Err("E21: Cannot make changes, 'modifiable' is off".to_string());
            }
            // (row, col) → byte offset, clamped into the rope (mirrors the server's
            // `byte_of` for extmark positions), so an out-of-range coordinate lands at
            // the nearest valid byte rather than erroring.
            //
            // A column inside a multi-byte character is refused instead: the rope can't
            // split a character, and inserting there used to panic the editor.
            let byte_at = |row: usize, col: usize| -> Result<usize, String> {
                let n = buf.line_count();
                let row = row.min(n);
                let line_len = if row < n { buf.line_len(row) } else { 0 };
                let col = col.min(line_len);
                if row < n && !buf.line_cow(row).is_char_boundary(col) {
                    return Err(format!(
                        "E5555: nvim_buf_set_text: column {col} of line {row} is not on a \
                         character boundary"
                    ));
                }
                Ok(buf.line_start(row) + col)
            };
            let from = byte_at(start_row, start_col)?;
            let to = byte_at(end_row, end_col)?;
            if to < from {
                return Err("E5555: nvim_buf_set_text: 'end' is before 'start'".to_string());
            }
            (from, to)
        };
        // A quickfix / location-list display buffer is read-only too (editor-side registry).
        if self.qf_context_of_buffer(id).is_some() {
            return Err("E21: Cannot make changes, 'modifiable' is off".to_string());
        }

        // set_text splices the lines verbatim — join with `\n` but add NO trailing one
        // (an empty list is a pure deletion). `normalize` restores the phantom trailing `\n`.
        let chunk = replacement.join("\n");

        self.push_undo_for(id);
        let buf = self
            .buffer_of_mut(id)
            .expect("buffer existed under the borrow above");
        buf.remove(from..to);
        if !chunk.is_empty() {
            buf.insert(from, &chunk);
        }
        buf.normalize();
        buf.modified = true;
        if id == self.cur_buffer() {
            self.clamp_cursor();
        }
        Ok(())
    }

    /// Buffer `id`'s `changedtick` (bumped on every edit / resync), or `None` if no
    /// such buffer is open. The server keys its per-buffer highlight memo on this so
    /// an edit invalidates the cached spans for *that* buffer specifically — not just
    /// the focused one.
    pub fn changedtick_of(&self, id: BufferId) -> Option<u64> {
        self.buffers.map.get(&id).map(|ob| ob.buffer.changedtick)
    }

    /// Whether `id` is an open buffer (`nvim_buf_is_valid`). The RPC surface uses
    /// this to reject a client-supplied buffer handle before binding a window to
    /// it — binding a window to a non-existent buffer would make a later
    /// `buffers.get` on it panic and crash the server.
    pub fn buffer_is_valid(&self, id: BufferId) -> bool {
        self.buffers.map.contains_key(&id)
    }

    /// Add a buffer to the store and return its id, without switching to it.
    pub(crate) fn add_buffer(&mut self, mut buffer: Buffer) -> BufferId {
        // Born from the global values of the buffer-local options (vim's `:setglobal`
        // tier), so a config's `:set tabstop=3` reaches this buffer even though it was
        // opened long after `init.lua` ran. The slots the read decides — encoding, BOM,
        // fileformat, endofline — and the `modifiable` marker are left exactly as the
        // caller built them; `inherit_global` is where that split is spelled out.
        buffer.options.inherit_settable(&self.buf_opts_global);
        let id = self.buffers.insert(buffer);
        // …and *then* the file's own indentation gets the last word over the tier it was
        // just born from — the whole point of `'indentdetect'`. It has to run after
        // `inherit_settable`, not inside `Buffer::from_file` where the other read-derived
        // facts are detected: `'expandtab'` and `'shiftwidth'` are settable options, so
        // inheriting the global tier would overwrite a verdict reached any earlier.
        self.detect_buffer_indent(id);
        // A freshly opened file reattaches any shada-restored marks for its path.
        self.seed_pending_file_marks(id);
        id
    }

    /// Apply `'indentdetect'` to buffer `id`: read the indentation convention off the
    /// text that just landed ([`crate::indent::detect`]) and set the buffer's
    /// `'expandtab'` / `'shiftwidth'` to match it.
    ///
    /// Called from every seam where a *file's* bytes become a buffer's text — the
    /// synchronous open, the reload in place, a deferred open's local fill, and the
    /// off-tick (daemon / wasm) landing — so a file indents the same way however it was
    /// reached. Deliberately not called from [`load_str_into`](Self::load_str_into),
    /// whose other callers fill panels, doc floats and the quickfix listing with editor
    /// output: their layout is not a user's indent convention to adopt.
    ///
    /// Three ways this is a no-op, all of them "the user's configured style stands":
    /// `'noindentdetect'`; a buffer with no path (a scratch buffer's text is not a
    /// file's convention); and text the detector has no opinion on.
    ///
    /// The verdict is written the way a *user* writes one: through `'tabstop'`, with
    /// `'shiftwidth'` left at its `0` sentinel ("follow `'tabstop'`"). That is the single
    /// knob bemtvi documents as setting the whole indent width, and expressing the
    /// detected width any other way silently severs the chain — a `FileType` autocmd
    /// doing the documented `btv.bo[buf].tabstop = 2` would land on a slot nothing reads
    /// any more, and the file would keep indenting by the detected width no matter what
    /// the user set afterwards. A tab-indented file takes the sentinel too and keeps its
    /// `'tabstop'`: one level there is one tab, whose *display* width is a preference the
    /// bytes cannot reveal.
    pub(crate) fn detect_buffer_indent(&mut self, id: BufferId) {
        if !self.options.indentdetect {
            return;
        }
        let style = match self.buffers.map.get(&id) {
            Some(ob) if ob.buffer.path.is_some() => crate::indent::detect(ob.buffer.iter_lines()),
            _ => return,
        };
        let Some(style) = style else { return };
        // A verdict rewrites two `bo` mirror rows, so the Lua side has to be told to
        // re-push them — otherwise `btv.bo[buf].expandtab` keeps answering with what the
        // buffer was born with while the editor indents by the file's rule (which is a
        // statusline segment, or an `.editorconfig` plugin, reading a lie).
        self.bump_options_generation();
        let opts = &mut self.buffers.get_mut(id).buffer.options;
        opts.expandtab = style.expandtab;
        match style.width {
            Some(width) => {
                opts.tabstop = width;
                opts.shiftwidth = 0;
            }
            // Tabs, whose one indent level is one `'tabstop'` — whatever the user has it
            // set to. A space-indented file the detector could not measure keeps the
            // configured width the same way.
            None if !style.expandtab => opts.shiftwidth = 0,
            None => {}
        }
    }

    /// Seed buffer `id`'s marks from any shada-restored pending set for its path,
    /// draining that set (one-shot per path). Additive — a mark the running session
    /// already placed on the buffer wins over the restored one. Called wherever a
    /// buffer's path becomes bound (a fresh load, the throwaway-reuse in-place open,
    /// the browser `load_str`, and the restored startup buffer at import), so a
    /// reopened file gets its `a`–`z` / `"` marks back exactly as vim restores them
    /// from shada when the file loads — never eagerly at launch.
    pub(crate) fn seed_pending_file_marks(&mut self, id: BufferId) {
        let Some(path) = self
            .buffers
            .map
            .get(&id)
            .and_then(|ob| ob.buffer.path.clone())
        else {
            return;
        };
        let key = normalize_path(&path);
        // A restored changelist seeds the buffer's `g;`/`g,` history (only when the
        // session hasn't already recorded changes of its own), with the navigation
        // pointer parked at the newest entry.
        if let Some(entries) = self.pending_changelists.remove(&key) {
            let buf = &mut self.buffers.get_mut(id).buffer;
            if buf.changelist.is_empty() {
                buf.changelistidx = entries.len();
                buf.changelist = entries;
            }
        }
        let Some(marks) = self.pending_file_marks.remove(&key) else {
            return;
        };
        let buf = &mut self.buffers.get_mut(id).buffer;
        for (name, pos) in marks {
            buf.marks.entry(name).or_insert(pos);
        }
    }

    /// Open `contents` into the window as if a file named `name` were edited — but
    /// the bytes come from memory, not the filesystem. This is the browser/WASM open
    /// path: the host has no filesystem, so the File System Access API hands us the
    /// file's text and we load it here (the `:e {path}` analogue, minus the disk
    /// read). Reuses the throwaway `[No Name]` buffer like `:e`/`:enew`, then
    /// replaces the text through the normal edit path, binds the name, and resets to
    /// a freshly-read state: unmodified, cursor and scroll at the top.
    pub fn load_str(&mut self, name: Option<String>, contents: &str) {
        if !self.current_is_throwaway() {
            let id = self.add_buffer(Buffer::empty());
            self.switch_buffer(id);
        }
        self.cursor = Cursor::default();
        self.top = 0;
        self.leftcol = 0;

        let ob = self.cur_mut();
        let len = ob.buffer.len_bytes();
        ob.buffer.remove(0..len);
        ob.buffer.insert(0, contents);
        ob.buffer.normalize();
        ob.buffer.set_path(name.map(std::path::PathBuf::from));
        ob.buffer.mark_clean();
        // Freshly loaded text is the new baseline: rebuild the undo tree rooted at it
        // and record that state as saved. Without this the throwaway `[No Name]`
        // buffer's empty-buffer undo root survives the in-place text swap, so the
        // first `u` after an edit reverts the whole file away instead of undoing the
        // edit. Mirrors `load_into_current` (the `:e` read path).
        ob.undo = UndoTree::new(&ob.buffer);
        ob.saved_seq = Some(ob.undo.cur_seq());
        // The freshly named buffer reattaches any shada-restored marks for its path.
        let id = self.cur_buffer();
        self.seed_pending_file_marks(id);
    }

    /// Record that the current buffer was just saved to `name`: bind the name (when
    /// given) and clear the modified flag — the post-`:w` state. The actual write
    /// happens outside core (in the browser build, via the File System Access API),
    /// so this updates only the in-editor bookkeeping.
    pub fn mark_saved(&mut self, name: Option<String>) {
        let id = self.cur_buffer();
        let before = self.decor_syntax_inputs(id);
        let buf = self.buffer_mut();
        if let Some(name) = name {
            buf.set_path(Some(std::path::PathBuf::from(name)));
        }
        buf.mark_clean();
        // A completed external write is a save: advance the write counter like
        // `Buffer::write`/`mark_written` do, so a `save_tick` consumer (LSP
        // `didSave`) sees every save — including a repeat save with no edit.
        buf.save_tick += 1;
        // A save under a new name can retype the buffer (`.txt` to `.md`).
        self.invalidate_decor_if_changed(id, before);
    }

    /// Turn on **off-tick filesystem mode**: `:w` (and the write half of `:wq` / `:x`)
    /// snapshots the buffer and enqueues a [`PendingSave`], and `:edit` enqueues a
    /// [`PendingOpen`] fetch, instead of touching the synchronous
    /// [`HostFs`](crate::HostFs). The orchestration layer (the server in a daemon
    /// session) performs the read/write off the editor tick — `finalize_save` on a
    /// write ack, `load_str_into` on a read reply. Off by default — local builds do
    /// buffer I/O synchronously through `host_fs` exactly as before.
    pub fn set_host_fs_offtick(&mut self, on: bool) {
        self.host_fs_offtick = on;
    }

    /// Seed the home directory a leading `~` in a file argument expands against — the
    /// **daemon's** `$HOME` in a remote session, where the file read lands on the daemon
    /// even though the core runs on the client. The edit-host sets this at connect from
    /// the `config_bundle` handshake (alongside the daemon's cwd). A local session leaves
    /// it `None`, so `~` expands against this process's own `$HOME`. See
    /// [`Editor::expand_file_arg`](crate::Editor).
    pub fn set_remote_home(&mut self, home: std::path::PathBuf) {
        self.remote_home = Some(home);
    }

    /// Mirror whether a `BufReadCmd` autocmd handler is registered (the server reads
    /// this from its `au_active_events` cache). When on, a file open is deferred so the
    /// server can fire `BufReadCmd` before the default read — see
    /// [`should_defer_open`](Self::should_defer_open) and the field doc.
    pub fn set_bufreadcmd_active(&mut self, on: bool) {
        self.bufreadcmd_active = on;
    }

    /// Whether a file open should be **deferred** to the server (enqueued as a
    /// [`PendingOpen`]) instead of read inline through [`HostFs`](crate::HostFs). True
    /// in off-tick/daemon mode (the read crosses the wire) *or* when a `BufReadCmd`
    /// handler is registered (the server fires it first, and a handler may claim the
    /// read). The common local config with no `BufReadCmd` handler defers nothing, so
    /// its synchronous read path is unchanged.
    pub(crate) fn should_defer_open(&self) -> bool {
        self.host_fs_offtick || self.bufreadcmd_active
    }

    /// Read `open.path` synchronously through [`HostFs`](crate::HostFs) into
    /// `open.buffer` — the local fill of a deferred open that the server's `BufReadCmd`
    /// fire did **not** claim. Mirrors [`load_into_current`](Self::load_into_current)
    /// (fresh undo rooted at the read, unmodified, syntax re-sync) but targets the
    /// named buffer rather than the current one, and records it as loaded-in-place so
    /// the server re-fires `BufReadPost`/`BufNewFile`/`FileType`. A read error is
    /// echoed, leaving the (empty) buffer in place. A no-op if the buffer was closed
    /// before the drain.
    pub fn load_pending_open(&mut self, open: PendingOpen) {
        let PendingOpen {
            buffer,
            path,
            force_encoding,
        } = open;
        if !self.buffers.map.contains_key(&buffer) {
            return;
        }
        // Restore a `:e ++enc=` override for this one read (the transient field was
        // cleared when `ex_edit` returned), then drop it so no later read inherits it.
        self.forced_read_encoding = force_encoding;
        let read = self.read_buffer(&path);
        self.forced_read_encoding = None;
        match read {
            Ok(mut buf) => {
                let ob = self.buffers.get_mut(buffer);
                // Carry `save_tick`, the buffer's own settable options, and
                // `changedtick` across the swap — a deferred read landing is not a
                // save, and must not reset the options the buffer was born with (see
                // `load_into_current`). The `changedtick` carry keeps the counter
                // monotonic per bufnr (as in neovim) and avoids the mirror-gate
                // collision the other swaps guard against (see `load_into_current`).
                buf.save_tick = ob.buffer.save_tick;
                buf.options.inherit_settable(&ob.buffer.options);
                buf.changedtick = ob.buffer.changedtick;
                ob.buffer = buf;
                ob.undo = UndoTree::new(&ob.buffer);
                ob.saved_seq = Some(ob.undo.cur_seq());
                ob.buffer.mark_resync();
                ob.buffer.modified = false;
                self.loaded_in_place.push(buffer);
                // The read decides the indent convention again — the options carried
                // across the swap above are the buffer's *previous* read's verdict.
                self.detect_buffer_indent(buffer);
                // Land the cursor: a located jump that was waiting on this deferred open
                // goes to its target, else the top (a plain `:edit`).
                self.settle_loaded_cursor(buffer);
            }
            Err(e) => self.echo(e.to_string()),
        }
        self.seed_pending_file_marks(buffer);
    }

    /// Drain the writes the editor deferred this tick (off-tick save mode). The
    /// server takes these after each input, pushes their bytes over the daemon wire,
    /// and finalizes each on its ack. Empty (a cheap no-op) when off-tick mode is off
    /// or no `:w` ran.
    pub fn take_pending_saves(&mut self) -> Vec<PendingSave> {
        std::mem::take(&mut self.pending_saves)
    }

    /// Snapshot a *specific* buffer for an off-tick write and enqueue it. The saved-state
    /// is **not** touched here — `modified`, `save_tick`, and the `disk` baseline change
    /// only on the ack ([`Editor::finalize_save`]), so a write that fails or never acks
    /// leaves the buffer honestly dirty. `then_quit` carries a deferred `:wq` / `:x`.
    /// Returns the minted [`PendingSave::seq`] so a multi-buffer `:wqa` can gate its quit
    /// on the whole batch (the single-buffer `:w` caller ignores it). `None` (with the
    /// error echoed) when the buffer can't be encoded to its `'fileencoding'`: nothing is
    /// enqueued (so a `:wq`'s deferred quit never fires — the file is untouched and the
    /// buffer stays honestly dirty), matching the synchronous `:w` fail-loud path. The
    /// single-buffer `:w` / `:wq` reaches this via [`Editor::commit_pre_write`] (after its
    /// `BufWritePre` fires); the multi-buffer `:wall` calls it per modified buffer.
    pub(crate) fn enqueue_save_of(
        &mut self,
        buffer: BufferId,
        path: PathBuf,
        then_quit: Option<bool>,
        seq: u64,
        force: bool,
    ) -> Option<u64> {
        // Encode at snapshot time so an unrepresentable character fails loud *here*,
        // before anything is enqueued — never a silently-mangled write off the tick.
        let (bytes, lines, noeol, changedtick) = {
            let buf = &self.buffers.get(buffer).buffer;
            // The snapshot's own `[noeol]`: `'fixendofline'` decides it, and these are
            // exactly the bytes it decided for.
            (
                buf.to_save_bytes(),
                buf.line_count(),
                buf.save_is_unterminated(),
                buf.changedtick,
            )
        };
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(e) => {
                self.echo(e.to_string());
                return None;
            }
        };
        let no_clobber = !force && !self.writes_own_file(buffer, &path);
        self.pending_saves.push(PendingSave {
            seq,
            buffer,
            path,
            bytes,
            lines,
            noeol,
            changedtick,
            then_quit,
            force,
            no_clobber,
            partial: false,
        });
        Some(seq)
    }

    /// Finish the off-tick ack of a partial `:[range]w`: the file holds some of the
    /// buffer's lines, so nothing about the buffer's saved state changes. Only the
    /// disk baseline moves, when the target was the buffer's own file, so the next
    /// `:w` doesn't take our own write for an outside change. Fires `BufWritePost`.
    pub fn finalize_partial_save(
        &mut self,
        buffer: BufferId,
        path: PathBuf,
        stat: Option<FileStat>,
    ) {
        if !self.buffers.map.contains_key(&buffer) {
            return;
        }
        let buf = &mut self.buffers.get_mut(buffer).buffer;
        if buf.path.as_deref() == Some(path.as_path()) {
            buf.restamp_disk(stat);
        }
        self.record_write(buffer, path);
    }

    /// Drain the deferred `:wqa` / `:xa` quit (off-tick mode), if one was set this tick.
    /// The server stores the returned seq-set as a gate and replays `:qa` once every
    /// write in it acks. Empty (a cheap `None`) when no batch quit ran.
    pub fn take_pending_quit_all(&mut self) -> Option<PendingQuitAll> {
        self.pending_quit_all.take()
    }

    /// Apply a daemon write ack to the buffer it saved: bind the name, stamp the new
    /// on-disk `stat` baseline, clear `[+]`, bump `save_tick`, and record the written
    /// state as the saved undo node — the deferred half of a synchronous `:w`, run
    /// only once the bytes are confirmed on the remote. A no-op if the buffer was
    /// closed while the write was in flight (nothing to finalize). The server emits
    /// the `written` echo and replays any deferred quit; this only touches core state.
    ///
    /// `snapshot_tick` is the [`changedtick`](crate::Buffer::changedtick) the write's
    /// bytes were taken at ([`PendingSave::changedtick`]). Only the *clean* half is
    /// conditional on it still matching: what reached the remote is the snapshot, so a
    /// buffer edited during the round-trip holds text that exists nowhere else, and
    /// reporting it saved would let `:q` close it with no `E37`. The disk baseline is
    /// stamped either way — the file really does hold those bytes — but `modified` stays
    /// set and `saved_seq` keeps pointing at the last genuinely-written state, so undoing
    /// back to it still reads clean. A window a local `:w` doesn't have (it writes
    /// synchronously) but every daemon / browser session does.
    pub fn finalize_save(
        &mut self,
        buffer: BufferId,
        path: PathBuf,
        stat: Option<FileStat>,
        snapshot_tick: u64,
    ) {
        if !self.buffers.map.contains_key(&buffer) {
            return;
        }
        let moved_on = self.buffers.get(buffer).buffer.changedtick != snapshot_tick;
        // `mark_written` clears `modified` and re-derives `endofline`, both `bo`
        // mirror rows — see `bump_options_generation`.
        self.bump_options_generation();
        let before = self.decor_syntax_inputs(buffer);
        self.buffers
            .get_mut(buffer)
            .buffer
            .mark_written(path.clone(), stat);
        // A save under a new name can retype the buffer (`.txt` to `.md`).
        self.invalidate_decor_if_changed(buffer, before);
        if moved_on {
            // `mark_written` cleared it for the snapshot; the buffer has since moved past
            // what was written, so it is dirty again — and its current state is *not* the
            // saved undo node.
            self.buffers.get_mut(buffer).buffer.modified = true;
        } else {
            self.mark_undo_saved(buffer);
        }
        // Record the (now-acked) write so the server fires `BufWritePost`. `BufWritePre`
        // already fired before the enqueue (in the pre-write drain's `begin_write_scope`).
        self.record_write(buffer, path);
    }

    /// Mint the next monotonic write id, shared by [`PreWrite::seq`] and
    /// [`PendingSave::seq`] so a `:wqa` quit gate keyed on a pre-write's seq is advanced
    /// by that write's completion — a synchronous commit or the off-tick ack that reuses
    /// the same seq — uniformly.
    pub(crate) fn next_write_seq(&mut self) -> u64 {
        let seq = self.next_save_seq;
        self.next_save_seq += 1;
        seq
    }

    /// Drain the pre-write intents recorded this tick (`:w` / `:wall`), each a
    /// [`PreWrite`] the server fires (and awaits) `BufWritePre` for before calling
    /// [`commit_pre_write`](Self::commit_pre_write). Empty (a cheap no-op) when no write
    /// was requested.
    pub fn take_pending_pre_writes(&mut self) -> Vec<PreWrite> {
        std::mem::take(&mut self.pending_pre_writes)
    }

    /// Whether any pre-write intent is queued — the server's fixpoint loop checks this so
    /// a `:w` driven from an autocmd / user command still drives its write in the same
    /// convergence.
    pub fn has_pending_pre_writes(&self) -> bool {
        !self.pending_pre_writes.is_empty()
    }

    /// Commit a [`PreWrite`] the server has already fired (and settled) `BufWritePre`
    /// for: serialize the buffer to disk (or, off-tick, snapshot + enqueue it), record
    /// the completed write for `BufWritePost` (`fire_pre = false` — the pre already
    /// fired), and run any deferred `:wq` / `:x` quit. This is the second half of a
    /// write, split from the `:w` command so a `BufWritePre` handler's buffer mutation
    /// (format / trim-on-save) lands in what gets written. Returns a [`CommitOutcome`] so
    /// the server can advance a `:wqa` quit gate on this write's completion.
    pub fn commit_pre_write(&mut self, pw: PreWrite) -> CommitOutcome {
        let PreWrite {
            seq,
            buffer,
            path,
            then_quit,
            report,
            range,
            force,
        } = pw;
        // The buffer may have been closed between the intent and the commit — a `:bdelete`
        // while an async `BufWritePre` was still settling. Nothing to write; treat the
        // (moot) write as complete so a `:wqa` gate keyed on it isn't left hanging.
        if !self.buffers.map.contains_key(&buffer) {
            return CommitOutcome::Committed(seq);
        }
        if let Some((lo, hi)) = range {
            let outcome =
                self.commit_partial_write(seq, buffer, path, lo, hi, then_quit, report, force);
            if let Some(bang) = then_quit {
                if !matches!(outcome, CommitOutcome::Deferred) {
                    self.ex_quit(bang);
                }
            }
            return outcome;
        }
        // Off-tick (daemon session): snapshot + enqueue rather than touch the fs. The
        // server echoes the `written` message and finalizes the saved-state on the ack.
        if self.host_fs_offtick {
            return match path.or_else(|| self.buffers.get(buffer).buffer.path.clone()) {
                // `BufWritePre` already fired (before this commit), so the ack fires only
                // `BufWritePost` (`fire_pre = false`) — the same pre→bytes→post order as
                // the local path, carried over the wire. The enqueued save reuses this
                // pre-write's `seq`, so a `:wqa` gate keyed on it is advanced by the ack.
                Some(target) => match self.enqueue_save_of(buffer, target, then_quit, seq, force) {
                    // Enqueued: the ack drives the gate later.
                    Some(_) => CommitOutcome::Deferred,
                    // Could not snapshot (unencodable): nothing will ack, so fail the seq
                    // now, or a `:wqa` gate keyed on it would wait forever.
                    None => CommitOutcome::Failed(seq),
                },
                None => {
                    self.echo("E32: No file name");
                    CommitOutcome::Failed(seq)
                }
            };
        }
        let fs = self.host_fs.clone();
        let target = path
            .clone()
            .or_else(|| self.buffers.get(buffer).buffer.path.clone());
        if let Some(refusal) = target.and_then(|t| self.write_refusal(buffer, &t, force)) {
            self.echo(refusal);
            if let Some(bang) = then_quit {
                self.ex_quit(bang);
            }
            return CommitOutcome::Failed(seq);
        }
        let before = self.decor_syntax_inputs(buffer);
        let outcome = match self.buffers.get_mut(buffer).buffer.write(path, &*fs) {
            Ok((bytes, lines)) => {
                // A save under a new name can retype the buffer (`.txt` to `.md`).
                self.invalidate_decor_if_changed(buffer, before.clone());
                // A save clears `modified` and re-derives `endofline`, both `bo`
                // mirror rows — see `bump_options_generation`.
                self.bump_options_generation();
                // The current state is now what's on disk — undoing/redoing back to it
                // should read as clean, and the saved node carries a save number.
                self.mark_undo_saved(buffer);
                let written_path = self.buffers.get(buffer).buffer.path.clone();
                if report {
                    let name = written_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    // vim tags the write it just did when the file it left on disk has
                    // no final line break — the moment that actually matters, since it
                    // means `'nofixendofline'` preserved the missing terminator. The
                    // buffer's flag is already the *written* one (`Buffer::write`
                    // updates it from the bytes), so this reports disk, not intent.
                    let noeol = match self.buffers.get(buffer).buffer.is_unterminated_document() {
                        true => " [noeol]",
                        false => "",
                    };
                    self.echo(format!("\"{name}\"{noeol} {lines}L, {bytes}B written"));
                }
                // Record the completed write so the server fires `BufWritePost` (the
                // pre-write drain already fired `BufWritePre`).
                if let Some(p) = written_path {
                    self.record_write(buffer, p);
                }
                CommitOutcome::Committed(seq)
            }
            // A failed write leaves the buffer modified; a `:wqa` gate keyed on this seq
            // is cancelled (the server sees `Failed`).
            Err(e) => {
                self.echo(e.to_string());
                CommitOutcome::Failed(seq)
            }
        };
        // The deferred companion to a single `:wq` / `:x` (its `then_quit`; a `:wqa`'s
        // batch quit is `None` here and gated server-side instead): close the window (or
        // quit) after the write. A failed write leaves the buffer modified, so a
        // last-window quit reports E37 — same as the old inline path.
        if let Some(bang) = then_quit {
            self.ex_quit(bang);
        }
        outcome
    }

    /// Write lines `lo..=hi` of `buffer` to `path` (or its own file): the commit of a
    /// `:[range]w`. Nothing about the buffer changes, since the file doesn't hold it.
    /// Off-tick it is enqueued like any save, flagged partial so the ack leaves the
    /// buffer alone too.
    #[allow(clippy::too_many_arguments)]
    fn commit_partial_write(
        &mut self,
        seq: u64,
        buffer: BufferId,
        path: Option<PathBuf>,
        lo: usize,
        hi: usize,
        then_quit: Option<bool>,
        report: bool,
        force: bool,
    ) -> CommitOutcome {
        let Some(target) = path.or_else(|| self.buffers.get(buffer).buffer.path.clone()) else {
            self.echo("E32: No file name");
            return CommitOutcome::Failed(seq);
        };
        let (bytes, changedtick) = {
            let buf = &self.buffers.get(buffer).buffer;
            (buf.lines_save_bytes(lo, hi), buf.changedtick)
        };
        let bytes = match bytes {
            Ok(b) => b,
            Err(e) => {
                self.echo(e.to_string());
                return CommitOutcome::Failed(seq);
            }
        };
        let lines = hi - lo + 1;
        if self.host_fs_offtick {
            let no_clobber = !force && !self.writes_own_file(buffer, &target);
            self.pending_saves.push(PendingSave {
                seq,
                buffer,
                path: target,
                bytes,
                lines,
                noeol: false,
                changedtick,
                then_quit,
                force,
                no_clobber,
                partial: true,
            });
            return CommitOutcome::Deferred;
        }
        let fs = self.host_fs.clone();
        if let Some(refusal) = self.write_refusal(buffer, &target, force) {
            self.echo(refusal);
            return CommitOutcome::Failed(seq);
        }
        match fs.write_atomic(&target, &bytes) {
            Ok(()) => {
                let buf = &mut self.buffers.get_mut(buffer).buffer;
                if buf.path.as_deref() == Some(target.as_path()) {
                    buf.restamp_disk(fs.stat(&target));
                }
                if report {
                    self.echo(format!(
                        "\"{}\" {lines}L, {}B written",
                        target.display(),
                        bytes.len()
                    ));
                }
                self.record_write(buffer, target);
                CommitOutcome::Committed(seq)
            }
            Err(e) => {
                self.echo(e.to_string());
                CommitOutcome::Failed(seq)
            }
        }
    }

    /// Whether `target` is `buffer`'s own file (spelled either way, absolute or
    /// relative to the cwd).
    fn writes_own_file(&self, buffer: BufferId, target: &std::path::Path) -> bool {
        self.buffers
            .get(buffer)
            .buffer
            .path
            .as_deref()
            .is_some_and(|own| super::same_path(own, target))
    }

    /// Why an unforced local write of `buffer` to `target` must not happen, or `None`
    /// when it may: the file is read-only (*E505*), or it is another file that
    /// already exists (*E13*, since `:w {file}` would replace it).
    fn write_refusal(
        &self,
        buffer: BufferId,
        target: &std::path::Path,
        force: bool,
    ) -> Option<String> {
        if force {
            return None;
        }
        let fs = &self.host_fs;
        if fs.is_readonly(target) {
            return Some(readonly_refusal(target));
        }
        if !self.writes_own_file(buffer, target) && fs.exists(target) {
            return Some("E13: File exists (add ! to override)".to_string());
        }
        None
    }

    /// Drain the opens the editor deferred this tick (off-tick mode — `:edit` over the
    /// daemon wire). The server fetches each over `HostFsAsync` and fills the named
    /// buffer with [`Editor::load_str_into`]. Empty (a cheap no-op) when off-tick mode
    /// is off or no `:edit` ran.
    pub fn take_pending_opens(&mut self) -> Vec<PendingOpen> {
        std::mem::take(&mut self.pending_opens)
    }

    /// Whether `buffer` has an open still pending (enqueued but not yet filled — a
    /// deferred `:edit`, off-tick or behind a `BufReadCmd` handler). The server uses
    /// this to hold a freshly-named-but-empty buffer's read lifecycle
    /// (`BufReadPost`/`FileType`/`BufEnter`) until the content actually lands, so those
    /// fire **once**, over the filled buffer, rather than prematurely on the empty one.
    pub fn has_pending_open(&self, buffer: BufferId) -> bool {
        self.pending_opens.iter().any(|o| o.buffer == buffer)
    }

    /// Drain the buffers read from a file *in place* this tick (a local `:edit` that
    /// reused the throwaway `[No Name]` or re-read the current file via `:e` / `:e!`,
    /// keeping the same bufnr). The server clears each from its `announced` /
    /// `fired_filetype` sets before emitting lifecycle events, so the re-read buffer
    /// fires `BufReadPost` (`BufNewFile`) and `FileType` again — neovim fires those on
    /// every read, regardless of whether the buffer id was seen before. It also fires
    /// `BufWinEnter` for one that is *displayed*: a re-read moves no window off the
    /// buffer it holds, so the window diff cannot see it, and neovim fires it off the
    /// read itself (`open_buffer`). Empty (a cheap no-op) when no in-place read ran this
    /// tick.
    pub fn take_loaded_in_place(&mut self) -> Vec<BufferId> {
        std::mem::take(&mut self.loaded_in_place)
    }

    /// Record `buffer` as read from a file *in place* — the off-tick twin of the
    /// synchronous [`load_into_current`](Self::load_into_current) /
    /// [`load_pending_open`](Self::load_pending_open) recording, for the daemon and wasm
    /// read whose bytes land in the **server** (`EditHost::load_replica_bytes`) rather
    /// than in the core. Same consequences, one drain: see
    /// [`take_loaded_in_place`](Self::take_loaded_in_place).
    pub fn mark_loaded_in_place(&mut self, buffer: BufferId) {
        self.loaded_in_place.push(buffer);
    }

    /// Drain the windows created this tick that **inherited** their buffer from the
    /// window they were split off, each with the buffer it inherited. The server seeds
    /// these as their own `BufWinEnter` baseline, so a bare `:split` (which displays
    /// nothing that window wasn't already showing) fires nothing, while `:split file` —
    /// the same split followed by a load into it — fires for the file. Empty (a cheap
    /// no-op) on a tick with no split.
    pub fn take_inherited_windows(&mut self) -> Vec<(WindowId, BufferId)> {
        std::mem::take(&mut self.inherited_windows)
    }

    /// Record a completed write of `buffer` to `path` for the server to fire
    /// `BufWritePost` on (the pure core can't drive a Lua autocmd). `BufWritePre` already
    /// fired before the bytes (the pre-write drain, or the off-tick pre-enqueue fire). A
    /// path-less buffer never writes, so this is only ever called with a real target.
    pub(crate) fn record_write(&mut self, buffer: BufferId, path: PathBuf) {
        self.write_events.push(WriteEvent { buffer, path });
    }

    /// Drain the writes completed this tick (a committed `:w` / `:wall` or a finalized
    /// off-tick save), each a [`WriteEvent`] the server fires the write autocmds for.
    /// Empty (a cheap no-op) when nothing was written.
    pub fn take_write_events(&mut self) -> Vec<WriteEvent> {
        std::mem::take(&mut self.write_events)
    }

    /// Whether any write event is queued — the server's fixpoint loop checks this so a
    /// `:w` driven from an autocmd / user command still fires its write events in the
    /// same convergence.
    pub fn has_write_events(&self) -> bool {
        !self.write_events.is_empty()
    }

    /// Whether `id` is a **new file** — a file-backed buffer (it has a path) whose file
    /// did not exist on disk when it was opened (no disk snapshot). The server fires
    /// `BufNewFile` instead of `BufReadPost` for these, matching `vim file-that-does-not-exist`.
    /// Buffer `id`'s effective `'fileencoding'` as its vim-style label (`"utf-8"`,
    /// `"latin1"`, `"utf-16le"`, …) — what the statusline and `:set fenc?` show. The
    /// server diffs this per buffer to fire `EncodingChanged` when it changes. `None`
    /// for a gone buffer.
    pub fn buffer_fileencoding(&self, id: BufferId) -> Option<String> {
        self.buffer_of(id)
            .map(|b| b.options.fileencoding.to_string())
    }

    /// A scratch / `[No Name]` buffer (no path) is not a new file; nor is one read from an
    /// existing file (it has a disk snapshot).
    pub fn buffer_is_new_file(&self, id: BufferId) -> bool {
        self.buffers
            .map
            .get(&id)
            .is_some_and(|ob| ob.buffer.path.is_some() && ob.buffer.disk_stat().is_none())
    }

    /// Mark `id` as read from an *existing* file when the read landed off-tick (daemon /
    /// wasm). Stamp its disk baseline so [`buffer_is_new_file`](Self::buffer_is_new_file)
    /// reports `false` and the server fires `BufReadPost` rather than `BufNewFile`. Pass the
    /// real [`FileStat`](crate::FileStat) when the transport carries one (the daemon stats
    /// the file at read, so the buffer's baseline matches what the watch leg later pushes —
    /// no spurious "changed on disk"); pass `None` when it doesn't (the serverless wasm/OPFS
    /// read, which has no synchronous stat and no watch leg), and a size-only baseline is
    /// synthesized from the just-loaded rope. No-op for a gone or path-less buffer. Call only
    /// for an existing file — a `:e new-file` must keep its `None` stat to fire `BufNewFile`.
    pub fn mark_replica_read_from_disk(&mut self, id: BufferId, stat: Option<crate::FileStat>) {
        let Some(ob) = self.buffers.map.get_mut(&id) else {
            return;
        };
        if ob.buffer.path.is_none() {
            return;
        }
        let stat = stat.unwrap_or(crate::FileStat {
            mtime: None,
            size: ob.buffer.len_bytes() as u64,
        });
        ob.buffer.stamp_disk(Some(stat));
    }

    /// Mark `id` as a *new file* after an off-tick read found nothing at its path (a
    /// `:e new-file`, or a reload of a file deleted underneath it): no disk baseline, as
    /// a local [`Buffer::from_file`] of a missing path leaves it. No-op for a gone buffer.
    pub fn mark_replica_new_file(&mut self, id: BufferId) {
        if let Some(ob) = self.buffers.map.get_mut(&id) {
            ob.buffer.stamp_disk(None);
        }
    }

    /// Record that the remote watch (daemon / web) reported `id`'s bound file changed on
    /// disk, so a later off-tick `:w` refuses to clobber it the way a local `:w` does
    /// after re-statting. Cleared when the baseline is re-taken (a reload landing, a
    /// write ack). No-op for a gone buffer.
    pub fn note_remote_disk_change(&mut self, id: BufferId) {
        if let Some(ob) = self.buffers.map.get_mut(&id) {
            ob.buffer.note_disk_drift();
        }
    }

    /// Re-snapshot `id`'s disk baseline from the filesystem *as it is now*, leaving the
    /// buffer's content and its `modified` flag alone. The baseline is only ever "the
    /// state we last saw the file in", so this says: whatever is there now, we know about
    /// it — stop reporting it as somebody else's change.
    ///
    /// A workspace edit's `create` needs exactly that. It puts an **empty** file on disk
    /// (the resource operation means the file exists; the content the edits put in the
    /// buffer stays unsaved, as in neovim) while the buffer it made had no baseline at
    /// all, never having been read. Without this, the next `:checktime` would find a file
    /// where the baseline said there was none, see a modified buffer, and warn **W12**
    /// about bemtvi's own write.
    ///
    /// Off-tick (daemon / web) the local `stat` cannot see the session's filesystem and
    /// returns `None`, which is what the baseline already holds — a no-op, and correct:
    /// there, change detection is the daemon's watch leg, not this snapshot. No-op for a
    /// gone or path-less buffer.
    pub fn restamp_disk_baseline(&mut self, id: BufferId) {
        let fs = self.host_fs.clone();
        let Some(ob) = self.buffers.map.get_mut(&id) else {
            return;
        };
        let Some(path) = ob.buffer.path.clone() else {
            return;
        };
        let stat = fs.stat(&path);
        if stat.is_some() {
            ob.buffer.stamp_disk(stat);
        }
    }

    /// Enqueue an off-tick fetch of `path` into `buffer` (an already-created, empty
    /// buffer the caller has set up and, for `:edit`, switched to). The server reads
    /// the bytes off the editor tick and loads them into `buffer` via
    /// [`Editor::load_str_into`] — the read analogue of [`Editor::enqueue_save`].
    pub(crate) fn enqueue_open(&mut self, buffer: BufferId, path: PathBuf) {
        // Image preview over off-tick fs (`'imagepreview'`): when previews are on and
        // `path` is an image, do **not** fetch the bytes — the editor never reads an
        // image (never-freeze). Mark the target buffer as an inert preview bound to the
        // path; the client fetches and decodes the bytes out-of-band from the path the
        // redraw carries. Centralized here because every off-tick open/reload funnels
        // through `enqueue_open` (`:edit`, the open kernel, `:e!`/watch reloads), so the
        // policy can't drift between them. (The local sync path mirrors this via
        // `read_buffer` → `Buffer::from_image_file`. Off-tick has no synchronous stat, so
        // the disk version is left unset — the client keys its cache on the path.)
        // Stamp the disk baseline (size + mtime the redraw's image marker carries)
        // when we can stat synchronously — a *local* open (every `:edit` now defers
        // through here behind the explorer's `BufReadCmd` handler, so this is the live
        // local image path). Off-tick has no synchronous stat, so it's left unset and
        // the client keys its cache on the path.
        let image_stat = if self.host_fs_offtick || !super::is_image_path(Some(&path)) {
            None
        } else {
            self.host_fs.stat(&path)
        };
        // A local open only previews a file that is actually THERE: `:e shot.png` on a
        // path with no file is a new file, and an inert preview of nothing leaves a
        // buffer you cannot type into with nothing to say why. Off-tick cannot stat,
        // so it keeps previewing on the extension and the client shows its own
        // placeholder if the fetch comes back empty.
        let previewable = self.host_fs_offtick || image_stat.is_some();
        if self.options.imagepreview && super::is_image_path(Some(&path)) && previewable {
            let stat = image_stat;
            if let Some(ob) = self.buffers.map.get_mut(&buffer) {
                let len = ob.buffer.len_bytes();
                if len > 0 {
                    ob.buffer.remove(0..len);
                    ob.buffer.normalize();
                }
                ob.buffer.kind = BufferKind::Image;
                ob.buffer.set_path(Some(path));
                ob.buffer.stamp_disk(stat);
                ob.buffer.modified = false;
                // Bump the preview version so the client re-fetches/re-decodes: off-tick
                // can't stat, so a reopen (`:e`) or a watch-driven reload — both routed
                // here — wouldn't otherwise change the marker, and the client would keep
                // showing the cached picture after the file changed on disk.
                ob.buffer.image_gen = ob.buffer.image_gen.wrapping_add(1);
            }
            return;
        }
        // Carry any `:e ++enc=` override onto the deferred open: it is filled on a later
        // tick (once the BufReadCmd fire declines / the fetch lands), after `ex_edit` has
        // cleared the transient field. `.clone()` (not `.take()`) so a single `ex_edit`
        // that enqueues more than one read still forces each; `ex_edit` clears the field
        // when it returns. Ordinary opens (no `++enc`) carry `None`.
        let force_encoding = self.forced_read_encoding.clone();
        self.pending_opens.push(PendingOpen {
            buffer,
            path,
            force_encoding,
        });
    }

    /// Load `contents` into `buffer` as a freshly-read replica of the file named
    /// `name` — the buffer-targeted form of [`Editor::load_str`], used by the server
    /// when an off-tick fetch (initial open or `:edit`) lands. Replaces the buffer's
    /// text in place (preserving its id), binds the name, marks it unmodified, and
    /// rebuilds the undo tree rooted at the read state (undo cannot cross the read).
    /// When `buffer` is the current one, the window's cursor/scroll reset to the top,
    /// as opening a file does; when it isn't (the user switched away mid-fetch), only
    /// that buffer's content changes and the live window is left untouched. A no-op if
    /// `buffer` was closed before the fetch landed.
    pub fn load_str_into(&mut self, buffer: BufferId, name: Option<String>, contents: &str) {
        if !self.buffers.map.contains_key(&buffer) {
            return;
        }
        let ob = self.buffers.get_mut(buffer);
        let len = ob.buffer.len_bytes();
        ob.buffer.remove(0..len);
        ob.buffer.insert(0, contents);
        ob.buffer.normalize();
        ob.buffer.set_path(name.map(std::path::PathBuf::from));
        // The whole rope was replaced — flag a syntax re-sync (as `load_into_current`
        // does), then root a fresh undo tree at this saved state. `mark_resync` sets
        // `modified` (a rope swap via *editing* is a change), so `mark_clean` must come
        // **after** it: a freshly-read replica is by definition unmodified (the
        // documented contract, and what the watch leg's reload-vs-conflict decision
        // depends on).
        ob.buffer.mark_resync();
        ob.buffer.mark_clean();
        ob.undo = UndoTree::new(&ob.buffer);
        ob.saved_seq = Some(ob.undo.cur_seq());
        self.settle_loaded_cursor(buffer);
    }

    /// Open a built-in read-only **scratch listing** (`:messages`, `:registers`,
    /// `:LspInfo`, …) as a focus-locked bottom **panel** named `name` (see
    /// [`Editor::open_named_panel`]). The listing is an ordinary `nomodifiable` buffer
    /// navigated like any other (motions / search flow through); `q` / `<Esc>` dismiss it
    /// via the `FileType btvlisting` autocmd's buffer-local map. `cursor` is the initially
    /// selected line (0-based, clamped). The named registry buffer is reused, so re-running
    /// the command replaces the content in place.
    pub fn open_scratch_listing(&mut self, name: &str, lines: Vec<String>, cursor: usize) {
        self.open_named_panel(name, lines, cursor, "btvlisting", LISTING_HEIGHT);
    }

    /// Open a vim *navigable-position* listing (`:jumps` / `:changes`) as a scratch
    /// listing: `header` then one row per `(line, col, detail)` entry, oldest-first.
    /// The leading column counts the presses (`<C-o>`/`g;` above, `<C-i>`/`g,`
    /// below) to reach each row from the current position `idx`, which `>` marks —
    /// as a trailing bare `>` when `idx` sits past the newest entry ("at the
    /// present, not navigating").
    pub(crate) fn open_position_listing(
        &mut self,
        name: &str,
        header: &str,
        idx: usize,
        rows: &[(usize, usize, String)],
    ) {
        let mut lines = vec![header.to_string()];
        for (i, &(line, col, ref detail)) in rows.iter().enumerate() {
            let marker = if i == idx { '>' } else { ' ' };
            let count = if i == idx {
                String::new()
            } else {
                (idx as isize - i as isize).abs().to_string()
            };
            lines.push(format!(
                "{marker}{count:>3} {:>4} {col:>4} {detail}",
                line + 1
            ));
        }
        if idx >= rows.len() {
            lines.push(">".to_string());
        }
        self.open_scratch_listing(name, lines, 0);
    }

    /// `:ls` / `:buffers` — open the buffer list as the `[Buffers]` panel whose `<CR>`
    /// switches to the buffer on the cursor line. Tagged `filetype=btvbuffers`, so the
    /// `FileType btvbuffers` autocmd's buffer-local `<CR>` map (a prelude default) lives only
    /// on this panel and never bleeds onto the plain text listings.
    pub fn open_buffer_listing(&mut self, lines: Vec<String>, cursor: usize) {
        self.open_named_panel("[Buffers]", lines, cursor, "btvbuffers", LISTING_HEIGHT);
    }

    /// Load raw file `bytes` into `buffer` as a freshly-read replica named `name` — the
    /// byte-level counterpart to [`Editor::load_str_into`] used by every *off-tick* read
    /// (daemon / wasm initial open and `:edit`). Decodes through the shared
    /// [`crate::encoding::decode_to_rope`] seam (so a remote file opens identically to a
    /// local one — same `'fileencodings'` detection, same invalid-UTF-8 resilience),
    /// replaces the buffer's text, and records the detected `'fileencoding'` / `'bomb'`
    /// so `:w` reproduces the original bytes. A no-op if `buffer` was closed before the
    /// fetch landed. `load_str_into` is kept for genuinely-already-text callers (scratch
    /// buffers, in-editor swaps).
    pub fn load_bytes_into(&mut self, buffer: BufferId, name: Option<String>, bytes: &[u8]) {
        self.load_bytes_into_enc(buffer, name, bytes, None);
    }

    /// [`load_bytes_into`](Self::load_bytes_into) with a `:e ++enc=<encoding>` override:
    /// when `force_enc` is `Some`, that single encoding is used *in place of*
    /// `'fileencodings'` for the decode (still with the built-in latin1 terminal fallback,
    /// so a wrong guess never errors), and `'fileencoding'` records it for `:w`. This is
    /// the off-tick (daemon / wasm) counterpart of the synchronous
    /// [`read_buffer`](Self::read_buffer) override — the server threads the forced encoding
    /// from the deferred [`PendingOpen`] through its in-flight-fetch bookkeeping to here,
    /// so `++enc` works identically on a remote file. `None` is the ordinary read.
    pub fn load_bytes_into_enc(
        &mut self,
        buffer: BufferId,
        name: Option<String>,
        bytes: &[u8],
        force_enc: Option<&str>,
    ) {
        let fileencodings = force_enc.unwrap_or(&self.options.fileencodings);
        let (text, fileencoding, bomb) = crate::encoding::decode_to_rope(bytes, fileencodings);
        // The off-tick twin of `Buffer::from_file`'s line-ending pass: detect
        // `'fileformat'` and hand the rope `\n`-only text.
        let fileformat = crate::buffer::detect_fileformat(&text);
        self.load_str_into(
            buffer,
            name,
            &crate::buffer::normalize_eol(&text, fileformat),
        );
        // `load_str_into` no-ops on a closed buffer; mirror its guard before stamping
        // the encoding so a late fetch onto a gone buffer doesn't panic.
        if self.buffers.map.contains_key(&buffer) {
            let ob = self.buffers.get_mut(buffer);
            ob.buffer.options.fileencoding = fileencoding;
            ob.buffer.options.bomb = bomb;
            ob.buffer.options.fileformat = fileformat;
            // Whether the landed bytes terminated their last line (`'endofline'`) — the
            // off-tick twin of the detection in `Buffer::from_file`, so a remote or wasm
            // read round-trips a no-eol file exactly like a local one.
            ob.buffer.options.endofline = crate::buffer::ends_with_line_break(&text, fileformat);
        }
        // The off-tick twin of the `'indentdetect'` pass every synchronous read makes, so
        // a file opened over a daemon or in the browser indents exactly like a local one.
        // After the path is set (`load_str_into`), which is what marks these bytes a
        // file's rather than a scratch buffer's.
        self.detect_buffer_indent(buffer);
    }

    /// Make `id` the current buffer: stash the outgoing window position with its
    /// buffer, record the alternate (`#`), and restore the incoming buffer's
    /// saved position. A no-op if `id` is already current or not in the store.
    ///
    /// The window always lands in normal mode; transient pending/scroll state is
    /// dropped. Syntax re-sync across the switch is the server's job (it notices
    /// the current-buffer id changed), so this touches neither `modified` nor the
    /// edit journal — switching a buffer must never make it look edited.
    pub(crate) fn switch_buffer(&mut self, id: BufferId) {
        if id == self.cur_buffer() || !self.buffers.map.contains_key(&id) {
            return;
        }
        if self.refuse_other_buffer(id) {
            return;
        }
        // A panel buffer only ever shows inside the panel overlay — never as a regular main
        // buffer. Targeting one from *outside* the panel window (`:b [Messages]`, a stray
        // switch) opens it AS a panel instead. The in-panel-window swap is allowed through:
        // it backs both `open_panel`'s own reuse and `:lspanels` navigation (showing the
        // picked panel's last content), so panels always open as panels.
        if self.is_panel_buffer(id) && self.panel_window() != Some(self.windows.current) {
            self.open_panel(id, LISTING_HEIGHT);
            return;
        }
        // Stash the outgoing position with its buffer; it becomes the alternate.
        let ((cursor, sel), top, leftcol) = (self.caret_to_stash(), self.top, self.leftcol);
        let outgoing = self.cur_buffer();
        let out = self.buffers.get_mut(outgoing);
        out.saved_cursor = cursor;
        out.saved_sel = sel;
        out.saved_top = top;
        out.saved_leftcol = leftcol;
        // Leaving a buffer records its last-cursor mark `"` (vim's definition), so
        // `` `" `` returns here and shada can persist where each file was left.
        out.buffer.marks.insert('"', (cursor.line, cursor.col));
        let out_path = out.buffer.path.clone();
        self.alternate = Some(outgoing);
        self.alternate_name = out_path;

        self.enter_buffer(id);
    }

    /// Transiently make buffer `id` the focused window's buffer — vim's `aucmd_prepbuf`,
    /// used to fire a write autocmd "on" the buffer being written so a mutating handler
    /// (`vim.cmd` `%s`, `btv.lsp.buf.format`) targets it. Loads `id`'s own saved view so a
    /// handler reading/moving the cursor sees the right position. Unlike
    /// [`switch_buffer`](Self::switch_buffer) it records **no** alternate / jumplist / `"`
    /// mark and does not change `id`'s home layer — it is undone exactly by
    /// [`end_write_scope`](Self::end_write_scope). A no-op (`swapped == false`) when `id`
    /// is already current (the `:w` common case) or unknown.
    pub fn begin_write_scope(&mut self, id: BufferId) -> WriteScope {
        let prev = self.cur_buffer();
        let swapped = id != prev && self.buffers.map.contains_key(&id);
        let scope = WriteScope {
            prev,
            cursor: self.cursor,
            top: self.top,
            leftcol: self.leftcol,
            swapped,
        };
        if swapped {
            let inb = self.buffers.get(id);
            let (c, t, l) = (inb.saved_cursor, inb.saved_top, inb.saved_leftcol);
            self.windows.cur_mut().buffer = id;
            self.cursor = c;
            self.top = t;
            self.leftcol = l;
            self.clamp_cursor();
        }
        scope
    }

    /// Undo a [`begin_write_scope`](Self::begin_write_scope): restore the focused window's
    /// buffer and view exactly. The buffer we're leaving keeps its (possibly
    /// mutation-moved) cursor as its saved view, so a later real switch to it lands sanely.
    pub fn end_write_scope(&mut self, scope: WriteScope) {
        if !scope.swapped {
            return;
        }
        let leaving = self.cur_buffer();
        let (c, t, l) = (self.cursor, self.top, self.leftcol);
        let ob = self.buffers.get_mut(leaving);
        ob.saved_cursor = c;
        ob.saved_top = t;
        ob.saved_leftcol = l;
        self.windows.cur_mut().buffer = scope.prev;
        self.cursor = scope.cursor;
        self.top = scope.top;
        self.leftcol = scope.leftcol;
        self.clamp_cursor();
    }

    /// Move `target`'s per-file marks into [`Editor::pending_file_marks`] so a later
    /// open of the same path seeds them back — the in-session half of what shada does
    /// across a relaunch. A buffer with no path (a scratch surface) or no marks is
    /// left alone. This buffer's marks win over anything already pending for the
    /// path: [`Editor::seed_pending_file_marks`] *removes* the entry when the file is
    /// opened, so a leftover one can only predate this buffer's own edits.
    fn stash_file_marks_of(&mut self, target: BufferId) {
        let Some(ob) = self.buffers.map.get(&target) else {
            return;
        };
        let Some(path) = ob
            .buffer
            .path
            .as_ref()
            .filter(|p| !p.as_os_str().is_empty())
            .cloned()
        else {
            return;
        };
        let mut marks = ob.buffer.marks.clone();
        if target == self.cur_buffer() {
            marks.insert('"', (self.cursor.line, self.cursor.col));
        }
        if marks.is_empty() {
            return;
        }
        let slot = self
            .pending_file_marks
            .entry(super::normalize_path(&path))
            .or_default();
        for (name, pos) in marks {
            slot.insert(name, pos);
        }
    }

    /// Switch the current window to buffer `id` as a **jump**: record the position
    /// we leave in the jumplist (so `<C-o>` returns here) before the swap, exactly
    /// as vim's `do_buffer` sets the previous-context mark. Backs the buffer-list
    /// navigation commands (`:bnext`/`:bprev`/`:bfirst`/`:blast`/`:buffer`/`<C-^>`)
    /// that vim counts as jumps — unlike the raw [`Editor::switch_buffer`]
    /// primitive, which the jumplist navigation itself rides and so must *not*
    /// record. A no-op switch (already current, or an unknown id) records no jump.
    pub(crate) fn switch_buffer_as_jump(&mut self, id: BufferId) {
        if id == self.cur_buffer() || !self.buffers.map.contains_key(&id) {
            return;
        }
        self.record_jump_context();
        self.switch_buffer(id);
    }

    /// Make `id` the current buffer and restore its saved window position,
    /// landing in normal mode with transient state cleared. Unlike
    /// [`Editor::switch_buffer`] this does *not* stash the outgoing position —
    /// the caller is responsible for that (or the outgoing buffer is gone, as
    /// when `:bdelete` removes the current one).
    fn enter_buffer(&mut self, id: BufferId) {
        let incoming = self.buffers.get_mut(id);
        let (saved_cursor, saved_top, saved_leftcol, saved_sel) = (
            incoming.saved_cursor,
            incoming.saved_top,
            incoming.saved_leftcol,
            incoming.saved_sel.take(),
        );
        self.set_cur_buffer(id);
        self.cursor = saved_cursor;
        self.top = saved_top;
        self.leftcol = saved_leftcol;
        self.mode = Mode::Normal;
        self.reset_transient_state();
        self.land_stashed_caret(saved_sel);
        self.ensure_visible();
        // A reopened file gets its shada-restored manual folds back when it becomes
        // the focused window's buffer (guarded on the window having no folds yet, so
        // a session's own folds win).
        self.seed_pending_folds();
    }

    /// `<C-^>` — switch to the alternate buffer (`#`), or report `E23` when there
    /// is none (e.g. only one buffer is open).
    /// `{N}<C-^>`: edit buffer `n` (as a jump, like `<C-^>`), or `E86` when there is
    /// no such buffer.
    pub(crate) fn goto_buffer_number(&mut self, n: usize) {
        let id = BufferId(n as u64);
        if self.buffers.map.contains_key(&id) {
            self.switch_buffer_as_jump(id);
        } else {
            self.echo(format!("E86: Buffer {n} does not exist"));
        }
    }

    pub(crate) fn goto_alternate(&mut self) {
        match self.alternate {
            Some(id) => self.switch_buffer_as_jump(id),
            None => self.echo("E23: No alternate file"),
        }
    }

    /// `<C-w><C-w>{H,J,K,L}` — move the focused buffer to `target` layer and focus
    /// it there. The source window first falls back to a sibling buffer in its own
    /// layer — the alternate if it's a live same-layer buffer, else the nearest
    /// sibling, else a fresh `[No Name]` — so the moved buffer ends up living only
    /// in `target`. Crossing and showing it there retags its home layer (see
    /// `OpenBuffer::layer`), so the per-layer buffer list (`:ls`) follows it. The
    /// caller guarantees `target` is an open layer.
    pub(crate) fn move_buffer_to_layer(&mut self, target: Layer) {
        let buf = self.cur_buffer();
        let src_layer = self.focused_layer;
        match self.replacement_in_layer(buf, src_layer) {
            Some(rep) => self.switch_buffer(rep),
            None => {
                let id = self.add_buffer(Buffer::empty());
                self.switch_buffer(id);
            }
        }
        // Cross to the target layer and show `buf` there, restoring its saved view.
        self.switch_layer(target);
        self.switch_buffer(buf);
    }

    /// The buffer the focused window falls back to when `excluding` leaves it: the
    /// alternate if it's a distinct, still-open buffer homed in `layer` (vim's
    /// behavior), else the nearest same-layer sibling by id. `None` when the layer
    /// holds no other buffer — the caller then opens a fresh `[No Name]`. Staying
    /// within `layer` matters: replacing a closing/moving document must never pull
    /// in a dock's buffer (or vice versa).
    fn replacement_in_layer(&self, excluding: BufferId, layer: Layer) -> Option<BufferId> {
        self.alternate
            .filter(|a| {
                *a != excluding
                    && self.buffers.map.contains_key(a)
                    && self.buffers.get(*a).layer == layer
            })
            .or_else(|| self.neighbor_of(excluding, layer))
    }

    /// The id of an already-open buffer bound to `path`, if any. Matches by
    /// cwd-anchored, lexically normalized path (so `./a`, `a`, and the absolute
    /// `<cwd>/a` are the same buffer — the case that makes an absolute LSP path
    /// reuse a buffer opened with a relative name), **without touching the
    /// filesystem** beyond reading the cwd — the pure core never does the blocking
    /// `canonicalize` syscall this used to run on every `:e`. Symlinks are not
    /// resolved, matching vim's path-based (not inode-based) buffer dedup. See
    /// [`super::same_path`] / [`super::absolutize_normalize`].
    /// Lock the editor to one file: the buffer `id` (an app embedding the editor as the
    /// editor for one given file). From then on no other file is opened, switched to or
    /// written, and no new file buffer made: `:e other`, `:sp other`, `:tabedit`,
    /// `:enew`, `:b`, `<C-^>`, a picker's or an LSP jump's other file, `:w other`, and
    /// deleting the buffer itself all fail with `E5801`. Every other kind of buffer (a
    /// view, a panel, a float, a quickfix list, a terminal: `'buftype'` not `""`) works
    /// as ever.
    pub fn lock_to_buffer(&mut self, id: BufferId) {
        self.locked_buffer = Some(id);
    }

    /// The buffer the editor is locked to, if any ([`Self::lock_to_buffer`]).
    pub fn locked_buffer(&self) -> Option<BufferId> {
        self.locked_buffer
    }

    /// Refuse `path` if the editor is locked to another file, saying so. Whether it was
    /// refused. A path is the locked file's when the core's own path matching (the same
    /// cwd-aware [`Self::find_buffer_by_path`] every open uses) finds the locked buffer.
    pub(crate) fn refuse_other_file(&mut self, path: &Path) -> bool {
        let Some(locked) = self.locked_buffer else {
            return false;
        };
        if self.find_buffer_by_path(path) == Some(locked) {
            return false;
        }
        self.echo_locked(locked);
        true
    }

    /// Refuse to bring buffer `id` into a window if the editor is locked to another file
    /// and `id` is a file buffer (`'buftype'` `""`): `:b`, `<C-^>`, `:bnext`, a jump, a
    /// picker's tab or split. A view, panel, float or quickfix buffer still comes in.
    /// Whether it was refused.
    pub(crate) fn refuse_other_buffer(&mut self, id: BufferId) -> bool {
        let Some(locked) = self.locked_buffer else {
            return false;
        };
        if id == locked || !self.buffer_buftype(id).is_empty() {
            return false;
        }
        self.echo_locked(locked);
        true
    }

    /// Refuse a new file buffer (`:enew`, `:new`, `:tabnew`) if the editor is locked to
    /// a file. Whether it was refused.
    pub(crate) fn refuse_new_file_buffer(&mut self) -> bool {
        let Some(locked) = self.locked_buffer else {
            return false;
        };
        self.echo_locked(locked);
        true
    }

    /// `E5801`, naming the file the editor is locked to, if it has one: the first buffer
    /// of an editor that only shows an app's views has none, and never gets one.
    pub(crate) fn echo_locked(&mut self, locked: BufferId) {
        let message = self.locked_message(locked);
        self.echo(message);
    }

    /// What [`Self::echo_locked`] says.
    pub fn locked_message(&self, locked: BufferId) -> String {
        match self
            .buffers
            .map
            .get(&locked)
            .and_then(|b| b.buffer.path.as_ref())
        {
            Some(path) => format!("E5801: this editor only edits {}", path.display()),
            None => "E5801: this editor edits no files".to_owned(),
        }
    }

    pub fn find_buffer_by_path(&self, path: &Path) -> Option<BufferId> {
        let target = super::absolutize_normalize(path);
        self.buffers.map.iter().find_map(|(id, ob)| {
            let stored = ob.buffer.path.as_ref()?;
            (super::absolutize_normalize(stored) == target).then_some(*id)
        })
    }

    /// Does the current buffer hold `path`? The cwd-aware comparison (so an
    /// absolute path and a cwd-relative one for the same file match), used wherever
    /// a caller asks "am I already on this file?" — the `:e` reload guard, the
    /// go-to jump, the LSP location refine. See [`super::same_path`].
    pub fn current_buffer_is(&self, path: &Path) -> bool {
        self.buffer()
            .path
            .as_deref()
            .is_some_and(|p| super::same_path(p, path))
    }

    /// Is the current buffer a throwaway scratch buffer — unnamed, unmodified,
    /// and empty? `:e file` loads into such a buffer in place (vim's behavior),
    /// rather than leaving a stray `[No Name]` behind.
    pub(crate) fn current_is_throwaway(&self) -> bool {
        let b = self.buffer();
        b.path.is_none() && !b.modified && b.line_count() == 1 && b.line(0).is_empty()
    }

    /// Load a buffer for `path`, honoring `'imagepreview'`: an image-extension file
    /// ([`crate::editor::is_image_path`]) opens as an inert **preview** buffer (its
    /// bytes are never read as text — [`Buffer::from_image_file`]) when the option is
    /// on, otherwise as ordinary text ([`Buffer::from_file`]). The shared local-FS
    /// load seam every synchronous open path funnels through. (Off-tick / daemon
    /// opens fetch over the wire and don't preview yet.)
    ///
    /// When a `:e ++enc=<encoding>` set [`forced_read_encoding`](super::Editor), that
    /// single encoding is used *in place of* `'fileencodings'` — so the decode is forced
    /// (still with the built-in latin1 terminal fallback, so a wrong guess never errors)
    /// and `'fileencoding'` records the forced value for `:w`.
    fn read_buffer(&self, path: &Path) -> anyhow::Result<Buffer> {
        let fs = self.host_fs.clone();
        // …and only for a file that is actually there: `:e shot.png` on a path with
        // no file is a new file, and an inert preview of nothing is a buffer you
        // cannot type into with nothing to say why.
        if self.options.imagepreview
            && super::is_image_path(Some(path))
            && Buffer::image_file_exists(path, &*fs)
        {
            Buffer::from_image_file(path, &*fs)
        } else {
            let fileencodings = self
                .forced_read_encoding
                .as_deref()
                .unwrap_or(&self.options.fileencodings);
            Buffer::from_file(path, &*fs, fileencodings)
        }
    }

    /// Replace the current buffer's contents with `path`'s, preserving the buffer
    /// id. Used by `:e` reload-in-place and to reuse a throwaway buffer. The
    /// loaded buffer is unmodified; the whole-content swap is flagged for syntax
    /// re-sync (`mark_resync` bumps `changedtick`, but we keep `modified` clear
    /// because it is freshly read from disk).
    pub(crate) fn load_into_current(&mut self, path: &Path) {
        match self.read_buffer(path) {
            Ok(mut buf) => {
                self.cursor = Cursor::default();
                self.top = 0;
                self.leftcol = 0;
                let ob = self.cur_mut();
                // The fresh `Buffer` restarts `save_tick` at 0; carry the old
                // buffer's count across so a consumer diffing it (LSP `didSave`)
                // doesn't read the reload as a save.
                buf.save_tick = ob.buffer.save_tick;
                // …and carry the buffer's own settable options across too: this swaps the
                // whole `Buffer`, so without it every `:setlocal` on this bufnr (and the
                // global values it was born from) would silently reset to the built-in
                // defaults on reload. The read still decides encoding / BOM / fileformat /
                // endofline — that is the split `inherit_settable` draws.
                buf.options.inherit_settable(&ob.buffer.options);
                // Carry `changedtick` across as well: the fresh read starts it at 0
                // and the `mark_resync` below bumps it to exactly 1, which collides
                // with a previously-recorded 1 (one edit since the last mirror push)
                // — the server's `buf_mirror_ticks` gate then skips the whole-array
                // push, leaving `btv._bufs[buf].lines` and the `vim.bo.*` rows stale
                // after `:e!`. Monotonic per bufnr (as in neovim), so the mirror's
                // delta machinery stays sound.
                buf.changedtick = ob.buffer.changedtick;
                ob.buffer = buf;
                // Reloaded from disk: discard the old history and start a fresh
                // tree rooted at the reloaded text — a state that is, by
                // definition, saved. Undo cannot cross the reload.
                ob.undo = UndoTree::new(&ob.buffer);
                ob.saved_seq = Some(ob.undo.cur_seq());
                ob.buffer.mark_resync();
                ob.buffer.modified = false;
                // Read in place (same bufnr): record it so the server re-fires
                // `BufReadPost`/`BufNewFile`/`FileType` for this read, just as the
                // off-tick read path does when its fetched bytes land. neovim fires
                // those on every read, even when the buffer id was seen before — so a
                // `:edit` reusing the throwaway `[No Name]` and a `:e!` reload both
                // re-announce.
                let id = self.cur_buffer();
                self.loaded_in_place.push(id);
            }
            Err(e) => self.echo(e.to_string()),
        }
        // Loading a file in place (`:e`, throwaway-reuse) reattaches its shada marks,
        // and the newly-read text decides the indent convention afresh — the options
        // carried across the swap are the *previous* file's (or read's) verdict, which is
        // exactly what a `:edit` onto a different file must not keep.
        let id = self.cur_buffer();
        self.detect_buffer_indent(id);
        self.seed_pending_file_marks(id);
    }

    /// Re-read `buffer` from disk in place — the reload primitive `:checktime`'s
    /// autoread path uses (and the building block the remote-watch slice reuses).
    /// Replaces the rope with the file's current bytes, re-roots the undo tree at
    /// the reloaded (saved) state, refreshes the disk snapshot — so a following
    /// `:checktime` no longer reports a change — and clamps the cursor (the live
    /// one when `buffer` is current, the saved one otherwise) into the new extent
    /// so a now-shorter file can't strand it past the end. The buffer keeps its own
    /// settable options across the swap (as every other reload path does) while the
    /// read re-decides the ones it owns — encoding, BOM, `'fileformat'`, `'endofline'`,
    /// and the `'indentdetect'` verdict. On a read failure the
    /// buffer is left untouched and the error echoed. Local-only (synchronous
    /// `host_fs`); the daemon reload is part of the remote-watch slice. `pub` so the
    /// server can drive it from the `FileChangedShell` round-trip (a `v:fcs_choice`
    /// of `"reload"`/`"edit"`).
    pub fn reload_buffer(&mut self, buffer: BufferId) {
        let Some(path) = self.buffers.get(buffer).buffer.path.clone() else {
            return;
        };
        let new_buf = match self.read_buffer(&path) {
            Ok(b) => b,
            Err(e) => {
                self.echo(e.to_string());
                return;
            }
        };
        let is_current = buffer == self.cur_buffer();
        {
            let ob = self.buffers.get_mut(buffer);
            // Carry `save_tick` and `changedtick` across the swap — an
            // autoread/`:checktime` reload is not a save, and the fresh read's
            // restarted `changedtick` would collide with the mirror's last-recorded
            // 1, staling `btv._bufs[buf].lines` (see `load_into_current`).
            let mut new_buf = new_buf;
            new_buf.save_tick = ob.buffer.save_tick;
            new_buf.changedtick = ob.buffer.changedtick;
            // …and the buffer's own settable options, for the same reason every other
            // reload path carries them (`load_into_current`, `load_pending_open`): this
            // swaps the whole `Buffer` for one built from the *defaults*, so without the
            // carry an external change to the file silently reset every `:setlocal` on
            // this bufnr — and the global tier it was born from with them. The read still
            // decides encoding / BOM / fileformat / endofline; that is the split
            // `inherit_settable` draws.
            new_buf.options.inherit_settable(&ob.buffer.options);
            ob.buffer = new_buf;
            // Reloaded from disk: discard the old history and start a fresh tree
            // rooted at the reloaded text, a state that is by definition saved.
            // Undo cannot cross the reload (as `load_into_current` / `:e!` do).
            ob.undo = UndoTree::new(&ob.buffer);
            ob.saved_seq = Some(ob.undo.cur_seq());
            ob.buffer.mark_resync();
            // `mark_resync` sets `modified`; a reload is a fresh read of disk, so clear
            // it back (as `load_into_current` does) — otherwise a reloaded buffer reports
            // dirty and the next reconcile would misread it as a conflict.
            ob.buffer.modified = false;
        }
        // A reload is a read: the file may have been reindented on disk since we opened
        // it, so `'indentdetect'` gets its say again.
        self.detect_buffer_indent(buffer);
        if is_current {
            self.clamp_cursor();
            let last = self.last_line();
            self.top = self.top.min(last);
        } else {
            let last = self
                .buffers
                .get(buffer)
                .buffer
                .line_count()
                .saturating_sub(1);
            let ob = self.buffers.get_mut(buffer);
            ob.saved_cursor.line = ob.saved_cursor.line.min(last);
            ob.saved_top = ob.saved_top.min(last);
        }
    }

    /// `:checktime` — re-stat every loaded file-backed buffer (or just `target`)
    /// and reconcile it with what bemtvi last read or wrote, mirroring neovim:
    /// an externally-changed but *unmodified* buffer is silently reloaded when
    /// `'autoread'` is on (else a **W11** warning, no reload); a buffer changed on
    /// disk **and** in bemtvi is a **W12** conflict (never clobbered); a file that
    /// vanished is **E211**. This is the local behavior the remote `HostWatch`
    /// push (a later slice) triggers over the wire — `:checktime` is both the user
    /// command and the watcher's entry point.
    ///
    /// The reconcile itself is **deferred to the server** (enqueued here, drained by
    /// `Server::run_pending`): firing the `FileChangedShell` autocmd and honoring
    /// `v:fcs_choice` is a synchronous Lua round-trip the pure core can't drive, so
    /// the *decision* lives one layer up. Detection and reload still run in core.
    pub(crate) fn checktime(&mut self, target: &str) {
        // In a daemon session the edit-host can't stat the remote disk off the tick;
        // change detection is the daemon's **always-on** `HostWatch` leg, which pushes
        // every external change for the server to reconcile automatically. So an explicit
        // `:checktime` is redundant here (the watch already covers it) — a no-op, rather
        // than statting the edit-host's *local* disk for a remote path (which would
        // misreport E211).
        if self.host_fs_offtick {
            return;
        }
        let ids = match target.trim() {
            "" => self.buffer_ids(),
            arg => match self.resolve_buffer(arg) {
                Some(id) => vec![id],
                None => return,
            },
        };
        self.pending_checktime.extend(ids);
    }

    /// `:checktime` for a single buffer — the entry point the **watcher** uses (the
    /// server's per-buffer file watch fires this on a change). Enqueues the reconcile
    /// like `:checktime`; a no-op for an unknown buffer or in a daemon session (where
    /// the remote stat arrives via the `HostWatch` server-push leg instead).
    pub fn checktime_buffer(&mut self, id: BufferId) {
        if self.host_fs_offtick || !self.buffers.map.contains_key(&id) {
            return;
        }
        self.pending_checktime.push(id);
    }

    /// Drain the buffers awaiting a `:checktime` reconcile this tick. The server takes
    /// these in `run_pending`, runs detection/reload through the core primitives below,
    /// and fires the `FileChangedShell` round-trip for each. Empty (a cheap no-op) when
    /// no `:checktime` ran and no watch fired.
    pub fn take_pending_checktime(&mut self) -> Vec<BufferId> {
        std::mem::take(&mut self.pending_checktime)
    }

    /// Whether any buffer is awaiting a `:checktime` reconcile — the server's
    /// fixpoint loop checks this so a `FileChangedShell` handler that itself runs
    /// `:checktime` keeps draining instead of stranding the new request.
    pub fn has_pending_checktime(&self) -> bool {
        !self.pending_checktime.is_empty()
    }

    /// Take the pending `<C-w>d` / `<C-w><C-d>` "show diagnostics under the cursor"
    /// request: `true` once after the chord, then cleared. The server drains this in
    /// `run_pending` and opens the diagnostic float — core can't, since the
    /// diagnostic store lives behind the server seam.
    pub fn take_diagnostic_float(&mut self) -> bool {
        std::mem::take(&mut self.pending_diagnostic_float)
    }

    /// Whether buffer `id` has unsaved edits — `false` for an unknown buffer. The
    /// server reads this to classify a remote file change (modified ⇒ a `"conflict"`).
    pub fn buffer_modified(&self, id: BufferId) -> bool {
        self.buffers
            .map
            .get(&id)
            .is_some_and(|ob| ob.buffer.modified)
    }

    /// The global `'autoread'` value — the server consults it on the remote watch leg,
    /// where it can't route through core's (local-disk) [`Editor::begin_file_change`].
    pub fn autoread(&self) -> bool {
        self.options.autoread
    }

    /// Reload the current buffer as an image preview when `'imagepreview'` got
    /// turned on *after* it was already opened as text — the startup file-arg case.
    /// The CLI file is opened at [`Editor`](crate::Editor) construction, before the
    /// user's config runs, so a config that sets `btv.o.imagepreview` can't affect
    /// that first open; the server calls this once after sourcing config to bring it
    /// in line with what `:e %` would now do. A no-op unless previews are on, the
    /// buffer is a known image extension ([`crate::editor::is_image_path`]), and it
    /// isn't already a preview.
    pub fn reconcile_image_preview(&mut self) {
        let b = self.buffer();
        if self.options.imagepreview && !b.is_image() && super::is_image_path(b.path.as_deref()) {
            let id = self.cur_buffer();
            self.reload_buffer(id);
        }
    }

    /// Re-run `'indentdetect'` over the startup file, which was read at
    /// [`Editor`](crate::Editor) construction — *before* the user's config ran. Without
    /// this the config would be the one thing that beats a file's own indentation, and
    /// only for the file named on the command line: an `init.lua` doing `:set expandtab`
    /// writes the current buffer's local option too, landing on top of the verdict the
    /// read reached. The server calls this once after sourcing the config (right beside
    /// [`reconcile_image_preview`](Self::reconcile_image_preview), which exists for the
    /// same startup-ordering reason), so the first file obeys the same precedence —
    /// file over config — as every file opened afterwards. A no-op under
    /// `'noindentdetect'`, or when the file gave the detector nothing to go on.
    pub fn reconcile_indent_detect(&mut self) {
        let id = self.cur_buffer();
        self.detect_buffer_indent(id);
    }

    /// Enqueue an off-tick re-fetch of buffer `id`'s own file into itself — the daemon
    /// reload the remote watch leg drives (the off-tick analogue of
    /// [`Editor::reload_buffer`], which reads the *local* disk synchronously). The
    /// server drains it via [`Editor::take_pending_opens`] and loads the fetched bytes
    /// with [`Editor::load_str_into`]. Returns whether it enqueued — `false` for a
    /// buffer with no path (nothing to re-fetch).
    pub fn enqueue_reload(&mut self, id: BufferId) -> bool {
        let Some(path) = self
            .buffers
            .map
            .get(&id)
            .and_then(|ob| ob.buffer.path.clone())
        else {
            return false;
        };
        self.enqueue_open(id, path);
        true
    }

    /// Detect how a buffer's file changed on disk and apply the part of the reconcile
    /// that needs no autocmd — the first half of neovim's `buf_check_timestamp`. An
    /// externally-changed, *unmodified* buffer under `'autoread'` is silently reloaded
    /// here (neovim reloads *before*, and *without*, firing `FileChangedShell`); every
    /// other change defers to the server's `FileChangedShell` round-trip via the
    /// returned [`FileChangeAction::Autocmd`] reason. [`FileChangeAction::None`] means
    /// nothing changed; [`FileChangeAction::Reloaded`] means the silent autoread reload
    /// ran (the server still fires `FileChangedShellPost`).
    pub fn begin_file_change(&mut self, id: BufferId) -> FileChangeAction {
        if !self.buffers.map.contains_key(&id) {
            return FileChangeAction::None;
        }
        let fs = self.host_fs.clone();
        match self.buffers.get(id).buffer.disk_change(&*fs) {
            DiskChange::Unchanged => FileChangeAction::None,
            // A vanished file never autoreloads — always the round-trip (E211 / a
            // handler's choice). Reason `"deleted"`.
            DiskChange::Vanished => FileChangeAction::Autocmd(FileChangeReason::Deleted),
            DiskChange::Changed => {
                let modified = self.buffers.get(id).buffer.modified;
                if !modified && self.options.autoread {
                    // 'autoread', unmodified, file present: reload silently with no
                    // `FileChangedShell` (matching neovim's pre-autocmd branch).
                    self.reload_buffer(id);
                    FileChangeAction::Reloaded
                } else if modified {
                    FileChangeAction::Autocmd(FileChangeReason::Conflict)
                } else {
                    FileChangeAction::Autocmd(FileChangeReason::Changed)
                }
            }
        }
    }

    /// Echo the default warning for a file change the `FileChangedShell` round-trip did
    /// **not** redirect (no handler, or a handler that left `v:fcs_choice` as `"ask"`):
    /// **E211** (vanished), **W12** (conflict — changed on disk *and* in bemtvi), or
    /// **W11** (changed on disk, unmodified buffer, but no autoreload). The reload cases
    /// never reach here (they call [`Editor::reload_buffer`] directly).
    pub fn warn_file_change(&mut self, id: BufferId, reason: FileChangeReason) {
        let name = self.buffer_name(id).unwrap_or_default();
        let msg = match reason {
            FileChangeReason::Deleted => format!("E211: File \"{name}\" no longer available"),
            FileChangeReason::Conflict => format!(
                "W12: Warning: File \"{name}\" has changed and the buffer was changed in Vim as well"
            ),
            FileChangeReason::Changed => {
                format!("W11: Warning: File \"{name}\" has changed since editing started")
            }
        };
        self.echo(msg);
    }

    /// The server's file-watch key for buffer `id`: its on-disk path and the disk
    /// snapshot we last reconciled to, or `None` for a buffer with no file at all (a
    /// scratch / `[No Name]` buffer). The disk snapshot is itself `None` for a
    /// **new-file buffer not yet written** — a path with nothing on disk behind it;
    /// the native watch leg uses that (`disk_stat.is_some()`) to decline arming, since
    /// kqueue/inotify can't watch an absent path and a failed arm would re-arm-spin,
    /// while the daemon leg watches by path regardless (the daemon owns change
    /// detection and dedupes its watch set, so it can't spin). A `:w` re-stamps
    /// `disk_stat`, changing this key, so the native watch arms on the next sync. The
    /// server arms one watch per file-backed buffer and re-arms when this key changes,
    /// so the watch follows the file across reloads/saves (a fresh inode after an
    /// atomic replace gets a fresh watch).
    pub fn buffer_watch_key(&self, id: BufferId) -> Option<(PathBuf, Option<FileStat>)> {
        let ob = self.buffers.map.get(&id)?;
        let path = ob.buffer.path.clone()?;
        Some((path, ob.buffer.disk_stat()))
    }

    /// Load a **fresh** buffer for `path` and return its id — the load atom shared by
    /// every file-open path (`:e`, `:tabnew`, LSP go-to, the explorer). Off-tick aware: in
    /// a daemon session it creates an empty buffer named for `path` and enqueues a
    /// [`PendingOpen`] the server fills over the wire; locally it reads `path`
    /// synchronously via [`Buffer::from_file`]. Does **not** check whether `path` is
    /// already open, switch to it, or place it — callers own placement (current window, a
    /// new tab, …). `None` means a *synchronous* load failed and was already echoed
    /// (off-tick never fails here — the fetch's errors surface later in `apply_open`).
    fn load_new_buffer(&mut self, path: &Path) -> Option<BufferId> {
        if self.refuse_other_file(path) {
            return None;
        }
        if self.should_defer_open() {
            // Deferred (off-tick fetch, or a BufReadCmd handler that may claim the
            // read): create the empty named buffer and enqueue. The server fills it —
            // over the wire off-tick, or via `load_pending_open` locally when no
            // BufReadCmd handler claims it. (When the path is an image preview,
            // `enqueue_open` marks the buffer inert and skips the fetch — the
            // centralized policy for every deferred open path.)
            let id = self.add_buffer(Buffer::named(path.to_path_buf()));
            self.enqueue_open(id, path.to_path_buf());
            Some(id)
        } else {
            match self.read_buffer(path) {
                Ok(buf) => Some(self.add_buffer(buf)),
                Err(e) => {
                    self.echo(e.to_string());
                    None
                }
            }
        }
    }

    /// Find the buffer already open for `path`, or [load](Editor::load_new_buffer) a fresh
    /// one — the find-or-load open kernel. Returns its id **without** switching or placing
    /// it (the caller decides where it goes). Used by `:tabnew` (it hands the id to a new
    /// tab) and the explorer (it switches, then wipes the listing); `:e` / go-to layer
    /// throwaway-reuse on top via [`Editor::edit_in_current_window`]. `None` only on a
    /// synchronous load failure (already echoed).
    pub(crate) fn open_buffer(&mut self, path: &Path) -> Option<BufferId> {
        if self.refuse_other_file(path) {
            return None;
        }
        if let Some(id) = self.find_buffer_by_path(path) {
            return Some(id);
        }
        self.load_new_buffer(path)
    }

    /// Find-or-load for a **session restore** ([`Editor::restore_session`]): like
    /// [`open_buffer`](Self::open_buffer), but it never hands the read to a `BufReadCmd`
    /// handler — the same carve-out, and for the same reason, as
    /// [`ensure_buffer_loaded`](Self::ensure_buffer_loaded).
    ///
    /// A restore is not a user `:edit`. It runs after the config + plugins are sourced (so
    /// the layout inherits the config's window options), and by then the always-on
    /// explorer has registered a `BufReadCmd` — which would defer *every* restored leaf
    /// into an empty named buffer filled a tick later. That empty window then announces
    /// the file as `BufNewFile` before its bytes exist, re-announces `BufReadPost` when
    /// the fill lands, and the fill resets the cursor the session restored. Reading here
    /// keeps each restored window's content, cursor, and announcement together.
    ///
    /// Off-tick (daemon / web) a synchronous read is impossible, so the enqueued replica
    /// fetch stays the only route — as it already is for every open in that session.
    /// `None` only on a synchronous load failure (already echoed), which collapses the leaf.
    pub(crate) fn open_buffer_for_restore(&mut self, path: &Path) -> Option<BufferId> {
        if self.refuse_other_file(path) {
            return None;
        }
        if let Some(id) = self.find_buffer_by_path(path) {
            return Some(id);
        }
        if self.host_fs_offtick {
            return Some(self.enqueue_replica_open(path));
        }
        match self.read_buffer(path) {
            Ok(buf) => Some(self.add_buffer(buf)),
            Err(e) => {
                self.echo(e.to_string());
                None
            }
        }
    }

    /// Find the buffer already open for `path`, or load a fresh one into the buffer
    /// list **without switching to it** — the find-or-load primitive a *workspace
    /// edit* uses to bring an unopened file's buffer into existence so its edits can
    /// be applied in memory (left modified, persisted by `:wa`, exactly as neovim's
    /// `apply_text_edits` does — it never writes the edit straight to disk).
    ///
    /// Returns `None` (and loads nothing) in a **daemon / off-tick** session: there
    /// the load is an async fetch that would hand back an *empty* buffer to edit into,
    /// so the caller reports the file as unhandled rather than silently corrupting it.
    /// Also `None` on a synchronous local load failure (already echoed).
    ///
    /// Locally the file is read **synchronously**, bypassing the
    /// [`should_defer_open`](Self::should_defer_open) deferral an ordinary
    /// [`open_buffer`](Self::open_buffer) honors. A workspace edit needs the file's
    /// bytes *now* to apply against, and it is not a user `:edit`, so it must not hand
    /// first dibs to a `BufReadCmd` handler (the always-on explorer registers one, yet
    /// it only ever claims *directories* — never a rename target). Deferring would add
    /// an **empty** buffer and enqueue the disk fill for a later tick, so the edit would
    /// land on emptiness and the fill would then clobber it; the direct read keeps the
    /// edit and the file's real contents together.
    pub fn ensure_buffer_loaded(&mut self, path: &Path) -> Option<BufferId> {
        if self.refuse_other_file(path) {
            return None;
        }
        if let Some(id) = self.find_buffer_by_path(path) {
            return Some(id);
        }
        if self.host_fs_offtick {
            return None;
        }
        match self.read_buffer(path) {
            Ok(buf) => Some(self.add_buffer(buf)),
            Err(e) => {
                self.echo(e.to_string());
                None
            }
        }
    }

    /// Off-tick sibling of [`ensure_buffer_loaded`](Self::ensure_buffer_loaded): bring an
    /// unopened file into a buffer whose bytes are fetched **asynchronously** (a
    /// daemon / web session, where the file lives across the wire). Reuses an
    /// already-open buffer; otherwise creates the empty, named replica buffer and
    /// [enqueues](Self::enqueue_open) its fetch, returning the id **without switching**
    /// so a workspace edit can stash its edits against it and apply them when the bytes
    /// land (the synchronous read `ensure_buffer_loaded` does is impossible off-tick, so
    /// the apply is necessarily deferred). Local sessions use `ensure_buffer_loaded`.
    pub fn enqueue_replica_open(&mut self, path: &Path) -> BufferId {
        if let Some(id) = self.find_buffer_by_path(path) {
            return id;
        }
        let id = self.add_buffer(Buffer::named(path.to_path_buf()));
        self.enqueue_open(id, path.to_path_buf());
        id
    }

    /// Bring `path` into a buffer that stands for a file being **created** — a
    /// workspace edit's `create` resource operation (an "extract to new file"
    /// refactor sends one, then the edits that fill it).
    ///
    /// The buffer starts **empty and modified**, never read from disk: the file is
    /// being created, so there is nothing to read, and any pre-existing content is
    /// what the operation says to replace. Left modified so `:w`/`:wa` writes it —
    /// the same in-memory contract [`ensure_buffer_loaded`](Self::ensure_buffer_loaded)
    /// gives the rest of a workspace edit, rather than writing to disk behind the
    /// user's back. Emptying an already-open buffer goes through the undo stack, so
    /// the whole operation stays undoable.
    ///
    /// Identical in every session (local, daemon, browser): no read means no
    /// off-tick fetch to race the edits that follow.
    pub fn create_file_buffer(&mut self, path: &Path) -> BufferId {
        let Some(id) = self.find_buffer_by_path(path) else {
            let mut buffer = Buffer::named(path.to_path_buf());
            buffer.modified = true;
            return self.add_buffer(buffer);
        };
        // Already open: empty it (as one undoable edit) so the create is a create
        // rather than a silent no-op on stale content.
        let len = self.buffer_of(id).map(|b| b.len_bytes()).unwrap_or(0);
        if len > 0 {
            self.apply_edits_to(id, vec![(0..len, String::new())]);
        }
        if let Some(buffer) = self.buffer_of_mut(id) {
            buffer.modified = true;
            // A created file is a 0-byte file, so the emptied buffer holds an *empty
            // document* — and an empty document does not end with a newline, however
            // the file that was open here used to end. Leaving the flag on would make
            // the rope's phantom `\n` count as the document's own: the edits that fill
            // this buffer next would no longer reach the document's end, so they would
            // land before the phantom and leave a trailing blank line. (Emptying a
            // buffer by *editing* — `ggdG` — is a different thing and keeps its flag:
            // that document is one empty line, which vim writes as one byte.)
            buffer.options.endofline = false;
        }
        id
    }

    /// Open `path` as the **current window's** buffer — the `:e file` / go-to core. Reuses
    /// an already-open buffer, reuses a throwaway `[No Name]` in place (so the first open
    /// doesn't strand an empty buffer 1), or loads a new buffer and switches to it.
    /// Off-tick aware throughout: the throwaway-reuse names the buffer now and fills it
    /// over the wire, and the new-buffer load defers to [`Editor::load_new_buffer`].
    /// Returns the buffer now shown, or `None` if a synchronous load failed (echoed) — the
    /// caller then leaves the current buffer in place rather than navigating into nothing.
    pub(crate) fn edit_in_current_window(&mut self, path: &Path) -> Option<BufferId> {
        if self.refuse_other_file(path) {
            return None;
        }
        if let Some(id) = self.find_buffer_by_path(path) {
            self.switch_buffer(id);
            return Some(id);
        }
        if self.current_is_throwaway() {
            // Reuse the throwaway in place, preserving its id. Off-tick: bind the name now
            // and enqueue the fetch (the empty buffer shows until the bytes land); locally:
            // read it in place.
            let id = self.cur_buffer();
            if self.should_defer_open() {
                self.buffer_mut().set_path(Some(path.to_path_buf()));
                // Shada pending marks are seeded by the off-tick fetch landing; for a
                // BufReadCmd-deferred local open, the synchronous `load_pending_open`
                // seeds them itself (matching the inline `load_into_current`).
                if self.host_fs_offtick {
                    self.seed_pending_file_marks(id);
                }
                self.enqueue_open(id, path.to_path_buf());
            } else {
                self.load_into_current(path);
            }
            return Some(id);
        }
        let id = self.load_new_buffer(path)?;
        self.switch_buffer(id);
        Some(id)
    }

    /// Open or switch to the buffer for `path`, then place the cursor at the
    /// 0-based `(line, byte_col)`, clamped to the buffer and a grapheme
    /// boundary. Reuses the `:e` open-or-switch logic (so the jump reuses an
    /// already-open buffer and records the alternate `#`), but never reloads in
    /// place or guards on `modified` — a jump navigates, it does not discard
    /// edits. The column is a **byte** offset into the target line; callers that
    /// hold an LSP position convert the encoding to bytes first.
    ///
    /// A pure composition of the existing buffer-switch and cursor-set paths
    /// (no new state), so every front end and the LSP go-to / diagnostics
    /// location list share one navigation primitive.
    pub fn jump_to(&mut self, path: &Path, line: usize, col: usize) {
        let already_current = self.current_buffer_is(path);
        // A go-to (LSP definition/references, a diagnostic, a location-list entry)
        // is a *jump* in vim's sense: record the pre-jump position into the jump
        // list / previous-context mark first, so `<C-o>` returns here. Done before
        // any buffer switch, while the cursor still sits at the source — the switch
        // rebinds `self.cursor` to the target buffer's saved position. Only on a
        // *real* navigation, though: `jump_to_lsp_location` calls this twice (land,
        // then refine the column on the same line), and a same-file same-line move
        // is not a new jump — vim's jumplist dedups by line anyway.
        if !already_current || line != self.cursor.line {
            self.record_jump_context();
        }
        // Open-or-switch through the `'switchbuf'`-aware kernel: a buffer already shown
        // in another tab (`usetab`) / the current tab (`useopen`) is *focused* there
        // rather than re-opened here; otherwise it edits in the current window (cwd-aware
        // reuse, alternate `#`, off-tick wire fetch). A failed *synchronous* load returns
        // `None`; bail rather than land the cursor in a phantom buffer.
        if !already_current && self.open_path_switchbuf(path).is_none() {
            return;
        }

        self.land_cursor(line, col);
    }

    /// Move the cursor of the current buffer to the 0-based `(line, byte col)` target of
    /// a jump [`jump_to`](Self::jump_to) already made, refined: the position a goto into
    /// a file that wasn't open first landed on (the server's raw line and character) and
    /// can only convert once the file's text is here. The jump was recorded then; this is
    /// the same jump, so it records nothing, and `<C-o>` still returns to where it was
    /// made.
    pub fn refine_jump_target(&mut self, line: usize, col: usize) {
        self.land_cursor(line, col);
    }

    /// Open `path` in a **new tab** and land the cursor at the 0-based
    /// `(line, byte col)` — the picker's `<C-t>` (`confirm_tab`) on a located item.
    /// An explicit tab gesture, so it ignores `'switchbuf'` (always a fresh tab),
    /// mirroring `:tabedit`'s find-or-load ([`Editor::open_buffer`], off-tick aware)
    /// + [`Editor::new_tab`]; a failed synchronous load still opens an empty tab.
    pub fn jump_to_tab(&mut self, path: &Path, line: usize, col: usize) {
        // Refused up front: the fallback below would open an empty tab.
        if self.refuse_other_file(path) {
            return;
        }
        let options = self.windows.cur().options.clone();
        let buf = self
            .open_buffer(path)
            .unwrap_or_else(|| self.add_buffer(Buffer::empty()));
        self.new_tab(buf, options);
        self.land_cursor(line, col);
    }

    /// Open `path` in a new **split** of the focused window — `vertical` ⇒ a vsplit
    /// (`<C-v>`), else a horizontal split (`<C-x>`) — and land the cursor at the
    /// 0-based `(line, byte col)`, the picker's `confirm_split`/`confirm_vsplit`. An
    /// explicit gesture, so it always splits (ignores `'switchbuf'`) but still reuses
    /// an already-open buffer cwd-aware ([`Editor::edit_in_current_window`], like a
    /// jump). A failed synchronous load leaves the split on the previous buffer and
    /// lands no cursor.
    pub fn jump_to_split(&mut self, path: &Path, line: usize, col: usize, vertical: bool) {
        let dir = if vertical {
            SplitDir::Vertical
        } else {
            SplitDir::Horizontal
        };
        // Refused before splitting, so it leaves no stray window.
        if self.refuse_other_file(path) {
            return;
        }
        self.split(dir);
        if self.edit_in_current_window(path).is_some() {
            self.land_cursor(line, col);
        }
    }

    /// Open `path` honoring `'switchbuf'`: if a window already shows its buffer in a
    /// tab we may reuse ([`Editor::switchbuf_window`] — any tab for `usetab`, the
    /// current tab for `useopen`), focus that window (switching tabs as needed) and
    /// leave its cursor where it sits; otherwise edit it in the current window
    /// ([`Editor::edit_in_current_window`]). Returns the buffer now shown, or `None`
    /// on a failed synchronous load. The shared jump kernel behind every located
    /// navigation ([`Editor::jump_to`]).
    pub fn open_path_switchbuf(&mut self, path: &Path) -> Option<BufferId> {
        if let Some(buf) = self.find_buffer_by_path(path) {
            if let Some((tab_idx, win)) = self.switchbuf_window(buf) {
                self.goto_tab_window(tab_idx, win);
                return Some(buf);
            }
        }
        self.edit_in_current_window(path)
    }

    /// [`Editor::open_path_switchbuf`] as a **jump**: record the position we leave
    /// (so `<C-o>` returns here) before opening, unless `path` is already the
    /// current file (picking the file you're in is not a navigation). Backs the
    /// picker's location-less file confirm (`btv._open_switchbuf`) — the moral
    /// equivalent of `:edit file`, which vim counts as a jump. Plain
    /// `open_path_switchbuf` does *not* record, because the located-navigation
    /// callers ([`Editor::jump_to`]) record their own jump first.
    pub fn open_path_switchbuf_as_jump(&mut self, path: &Path) -> Option<BufferId> {
        if !self.current_buffer_is(path) {
            self.record_jump_context();
        }
        self.open_path_switchbuf(path)
    }

    /// Switch to an already-loaded buffer honoring `'switchbuf'`: focus a window
    /// already showing it ([`Editor::switchbuf_window`]) — switching tabs for
    /// `usetab` — else swap it into the current window ([`Editor::switch_buffer`],
    /// preserving the buffer's saved cursor). The buffer-number companion of
    /// [`Editor::open_path_switchbuf`], used by the `btv.picker` buffers source. A
    /// no-op for an unknown id.
    pub fn switch_to_buffer_switchbuf(&mut self, buf: BufferId) {
        if !self.buffers.map.contains_key(&buf) {
            return;
        }
        if let Some((tab_idx, win)) = self.switchbuf_window(buf) {
            self.goto_tab_window(tab_idx, win);
        } else {
            // A same-window swap is a jump (`:buffer N` / `:b #` / the picker's
            // buffers source): record the position we leave so `<C-o>` returns.
            self.switch_buffer_as_jump(buf);
        }
    }

    /// Show an already-loaded buffer in a **new tab** — the picker buffers source's
    /// `<C-t>`. An explicit gesture, so it always makes a new tab (ignores
    /// `'switchbuf'`), unlike [`Editor::switch_to_buffer_switchbuf`]. A no-op for an
    /// unknown id.
    pub fn open_buffer_in_tab(&mut self, buf: BufferId) {
        if !self.buffers.map.contains_key(&buf) || self.refuse_other_buffer(buf) {
            return;
        }
        let options = self.windows.cur().options.clone();
        self.new_tab(buf, options);
    }

    /// Show an already-loaded buffer in a **new split** of the focused window —
    /// `vertical` ⇒ a vsplit (`<C-v>`), else horizontal (`<C-x>`) — the picker
    /// buffers source's split gesture. Always splits (ignores `'switchbuf'`); the
    /// raw [`Editor::switch_buffer`] swaps the buffer into the fresh window. A no-op
    /// for an unknown id.
    pub fn open_buffer_in_split(&mut self, buf: BufferId, vertical: bool) {
        if !self.buffers.map.contains_key(&buf) || self.refuse_other_buffer(buf) {
            return;
        }
        let dir = if vertical {
            SplitDir::Vertical
        } else {
            SplitDir::Horizontal
        };
        self.split(dir);
        self.switch_buffer(buf);
    }

    /// Land the cursor at the 0-based `(line, byte col)`, clamped to the buffer and
    /// snapped to a grapheme boundary / valid normal-mode resting cell (exactly like
    /// a search landing). The cursor-positioning tail shared by [`Editor::jump_to`]
    /// and [`Editor::jump_to_tab`].
    fn land_cursor(&mut self, line: usize, col: usize) {
        // A located jump onto a buffer whose content is still pending (a deferred open):
        // the buffer is empty, so clamping now would snap to the top and the read landing
        // would reset it anyway. Record the target so the landing applies it once the
        // lines are there (`settle_loaded_cursor`); also set a best-effort clamped cursor
        // now so a synchronous reader sees something sane in the meantime.
        let buf = self.cur_buffer();
        if self.has_pending_open(buf) {
            self.pending_open_cursor = Some(PendingOpenCursor {
                buffer: buf,
                line,
                col,
                top: None,
            });
        }
        let line = line.min(self.last_line());
        let byte = self.buffer().line_start(line) + col.min(self.buffer().line(line).len());
        self.settle_cursor_byte(byte);
    }

    /// Remember `cursor` as the position `buffer` is waiting for, when its content is
    /// still an in-flight off-tick read ([`has_pending_open`](Self::has_pending_open)).
    /// The read landing applies it through
    /// [`settle_loaded_cursor`](Self::settle_loaded_cursor); until then the caller's own
    /// clamp against the empty replica stands as a best-effort placeholder.
    ///
    /// The rule this expresses: a window whose buffer has not arrived yet carries the
    /// position it is *waiting for*, not the placeholder the clamp produced — otherwise
    /// the clamp destroys it silently, and the window looks correctly restored a tick
    /// later with its cursor on line 1. A no-op when the content is already there (every
    /// synchronous local session), so callers need no `host_fs_offtick` branch.
    pub(crate) fn note_pending_open_cursor(
        &mut self,
        buffer: BufferId,
        cursor: Cursor,
        top: usize,
    ) {
        if self.has_pending_open(buffer) {
            self.pending_open_cursor = Some(PendingOpenCursor {
                buffer,
                line: cursor.line,
                col: cursor.col,
                top: Some(top),
            });
        }
    }

    /// Settle the cursor after a deferred open's content lands in `buffer`: if a located
    /// jump was waiting on it ([`pending_open_cursor`](Editor)), land on that target;
    /// otherwise reset to the top (a plain `:edit` starts at line 1). A no-op unless
    /// `buffer` is current (a background landing keeps its own saved position).
    fn settle_loaded_cursor(&mut self, buffer: BufferId) {
        if buffer != self.cur_buffer() {
            return;
        }
        if let Some(pending) = self.pending_open_cursor {
            if pending.buffer == buffer {
                self.pending_open_cursor = None;
                self.cursor = Cursor::default();
                self.top = 0;
                self.leftcol = 0;
                self.land_cursor(pending.line, pending.col);
                // A whole view was waiting (a restored / re-entered window), not just a
                // jump: put the scroll back where it was too, or the landing re-derives it
                // from the top of the file and the cursor comes back pinned to the last
                // screen row instead of sitting where it did. `ensure_visible` still has
                // the final say, so a `top` that no longer holds the cursor is corrected.
                if let Some(top) = pending.top {
                    self.top = top.min(self.last_line());
                    self.ensure_visible();
                }
                return;
            }
        }
        self.cursor = Cursor::default();
        self.top = 0;
        self.leftcol = 0;
    }

    /// Apply a batch of non-overlapping byte-range replacements as **one undo
    /// step**, then place the cursor at `cursor_byte` (clamped to a valid insert
    /// position). Each `(range, text)` removes `range` and inserts `text` at its
    /// start; the batch is applied in descending start order so an earlier edit
    /// never invalidates a later one's offsets. The buffer is re-normalized after.
    ///
    /// Takes plain byte ranges and text — no LSP types — so `bemtvi-core` stays
    /// LSP-free while the server's completion-accept (and, later, formatting /
    /// rename appliers) share one primitive. The edits fold into the current undo
    /// group when one is open (accepting a completion mid-insert is part of that
    /// insert's undo block, as in vim); in normal mode they form their own step.
    pub fn apply_edits(
        &mut self,
        mut edits: Vec<(std::ops::Range<usize>, String)>,
        cursor_byte: usize,
    ) {
        self.push_undo();
        // Highest start first: applying a later edit can't shift an earlier one.
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, text) in edits {
            let len = self.buffer().len_bytes();
            let start = self.buffer().text.floor_char_boundary(range.start.min(len));
            let end = self.buffer().text.floor_char_boundary(range.end.min(len));
            if start < end {
                self.buffer_mut().remove(start..end);
            }
            if !text.is_empty() {
                self.buffer_mut().insert(start, &text);
            }
        }
        self.buffer_mut().normalize();
        self.set_cursor_char_insert(cursor_byte);
        self.desired_col = self.cursor_virtcol();
        self.desired_eol = false;
        self.ensure_visible();
    }

    /// Apply a batch of non-overlapping byte-range replacements to a **specific**
    /// (possibly non-current) buffer as one independent undo step for that buffer.
    /// The LSP-free multi-buffer sibling of [`Editor::apply_edits`]: a workspace
    /// edit (an LSP rename / code action) touches several open buffers at once,
    /// and each must remain independently undoable, so this snapshots and edits
    /// `id` on its own undo history rather than the active buffer's insert group.
    /// Edits apply highest-start-first (so an earlier offset never shifts), the
    /// buffer is re-normalized, and the current buffer's cursor is clamped to the
    /// new text (a non-current buffer's saved cursor is clamped when switched
    /// back). A no-op if `id` is unknown or `edits` is empty.
    ///
    /// Takes plain byte ranges and text — no LSP types — keeping `bemtvi-core`
    /// LSP-free; the server converts LSP ranges to bytes (per buffer, per the
    /// negotiated encoding) before calling.
    pub fn apply_edits_to(
        &mut self,
        id: BufferId,
        mut edits: Vec<(std::ops::Range<usize>, String)>,
    ) {
        if edits.is_empty() || !self.buffers.map.contains_key(&id) {
            return;
        }
        self.push_undo_for(id);
        // Highest start first: applying a later edit can't shift an earlier one. For
        // edits that SHARE a start byte, apply them in REVERSE input order: the LSP
        // spec lets several edits share a start (any number of inserts, then at most
        // one remove/replace) and says their ARRAY order defines the resulting text.
        // Each edit here is applied at its fixed original byte, so a second edit at the
        // same byte lands BEFORE the first — reversing input order for the tie
        // reproduces the array order. (A stable ascending-index tie, the naive choice,
        // silently reverses N inserts at one point — e.g. a formatter's line-diff, two
        // reformatted lines inserted at the same position, comes out with the lines
        // swapped.)
        let mut indexed: Vec<(usize, (std::ops::Range<usize>, String))> =
            std::mem::take(&mut edits).into_iter().enumerate().collect();
        indexed.sort_by(|(ia, (ra, _)), (ib, (rb, _))| rb.start.cmp(&ra.start).then(ib.cmp(ia)));
        edits = indexed.into_iter().map(|(_, e)| e).collect();
        // Carry the live cursor through the edits the way neovim's `apply_text_edits`
        // does: an edit that ends *at or before* the cursor shifts it by the row/column
        // delta the replacement introduces, while an edit the cursor sits *inside* — or
        // one after it — leaves it put. So the cursor follows the text it was on (a
        // rename that inserts a `use` import above it carries it down) without a
        // whole-document reformat — one edit spanning the cursor — dragging it to the
        // end of the file. The math runs in (row, col) against the pre-edit buffer, so
        // each edit's original coordinates and its new text's shape are captured here,
        // before the apply loop mutates the rope.
        let is_current = id == self.cur_buffer();
        let cursor_plan: Vec<(usize, usize, usize, usize, usize, usize)> = if is_current {
            let buf = &self.buffers.get(id).buffer;
            edits
                .iter()
                .map(|(range, text)| {
                    let len = buf.len_bytes();
                    let start = buf.text.floor_char_boundary(range.start.min(len));
                    let end = buf.text.floor_char_boundary(range.end.min(len));
                    let start_row = buf.byte_to_line(start);
                    let end_row = buf.byte_to_line(end);
                    let start_col = start - buf.line_start(start_row);
                    let end_col = end - buf.line_start(end_row);
                    // New text shape: how many lines it spans, and the byte length of
                    // its final line (the column the cursor lands at on the last row).
                    let new_lines = text.bytes().filter(|b| *b == b'\n').count() + 1;
                    let last_len = text.rfind('\n').map_or(text.len(), |i| text.len() - i - 1);
                    (start_row, start_col, end_row, end_col, new_lines, last_len)
                })
                .collect()
        } else {
            Vec::new()
        };
        for (range, text) in &edits {
            let buf = &mut self.buffers.get_mut(id).buffer;
            let len = buf.len_bytes();
            let start = buf.text.floor_char_boundary(range.start.min(len));
            let end = buf.text.floor_char_boundary(range.end.min(len));
            if start < end {
                buf.remove(start..end);
            }
            if !text.is_empty() {
                buf.insert(start, text);
            }
        }
        self.buffers.get_mut(id).buffer.normalize();
        if is_current {
            // Replay the edits over the cursor in the same (reverse-document) order
            // they applied, mutating a running (row, col) — neovim's algorithm.
            let (mut row, mut col) = (self.cursor.line, self.cursor.col);
            for &(s_row, s_col, e_row, e_col, new_lines, last_len) in &cursor_plan {
                let row_delta = new_lines as i64 - (e_row - s_row + 1) as i64;
                if e_row < row {
                    row = (row as i64 + row_delta).max(0) as usize;
                } else if e_row == row && e_col <= col {
                    row = (row as i64 + row_delta).max(0) as usize;
                    // The new last-row column, plus how far the cursor sat past the
                    // edit's end; a single-line replacement also keeps its start column.
                    col = last_len + (col - e_col);
                    if new_lines == 1 {
                        col += s_col;
                    }
                }
            }
            let row = row.min(self.last_line());
            let col = col.min(self.buffer().line_len(row));
            self.set_cursor_char(self.buffer().line_start(row) + col);
            self.desired_col = self.cursor_virtcol();
            self.desired_eol = false;
            self.ensure_visible();
        }
        // A workspace edit is a complete one-shot; commit it now so it lands as a
        // single undo node, independent of any later edit to `id`. Committed *after*
        // the cursor settles so the node carries the post-edit cursor — a later redo
        // back to it restores where the edit left the cursor, not where it started.
        self.commit_undo(id);
        // A non-current buffer's saved cursor is clamped by `enter_buffer` on the
        // switch back, so nothing to do here.
    }

    /// `:ls` / `:buffers` — list the open buffers into a read-only `btvbuffers`
    /// listing, one per row (id-sorted), with vim's flag columns: `%` current /
    /// `#` alternate, `a` active / `h` hidden, `+` modified. `<CR>` switches to the
    /// buffer on the cursor line (a buffer-local map from the `FileType` autocmd).
    pub(crate) fn ex_buffers(&mut self) {
        let current = self.cur_buffer();
        let alternate = self.alternate;
        let mut lines = Vec::new();
        let mut current_row = 0;
        // `:ls` is scoped to the **focused layer** — a dock lists only its own
        // buffers, the main area only its own. (The neovim `nvim_list_bufs` API
        // stays global; this is the interactive, per-region list.)
        for (row, id) in self
            .buffers_in_layer(self.focused_layer)
            .into_iter()
            .enumerate()
        {
            let ob = self.buffers.get(id);
            if id == current {
                current_row = row;
            }
            let flag = if id == current {
                '%'
            } else if Some(id) == alternate {
                '#'
            } else {
                ' '
            };
            let active = if id == current { 'a' } else { 'h' };
            let modified = if ob.buffer.modified { '+' } else { ' ' };
            let name = ob
                .buffer
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "[No Name]".to_string());
            let lnum = self.buffer_last_line(id).unwrap_or(0) + 1;
            lines.push(format!(
                "{:>3} {flag}{active} {modified} \"{name}\" line {lnum}",
                id.0
            ));
        }
        // A read-only `btvbuffers` listing; its `FileType` autocmd installs the
        // buffer-local `<CR>` that parses the leading buffer number off the cursor
        // line and switches to it (the vim ftplugin model, replacing the old panel
        // `on_select` wiring).
        self.open_buffer_listing(lines, current_row);
    }

    /// `:lspanels` / `:panels` — list the named panels (the surfaces hidden from `:ls`) in
    /// a `[Panels]` panel. Each row is `<bufnr> <name>`; `<CR>` (the `btvpanels` ftplugin's
    /// buffer-local map → `:b <n>`) re-opens the picked panel **in place**, showing its last
    /// content (a swap within the panel window, not a regenerating command). The `[Panels]`
    /// surface omits itself from the list.
    pub(crate) fn ex_lspanels(&mut self) {
        let mut lines: Vec<String> = self
            .panel_buffers
            .iter()
            .filter(|(name, _)| name != "[Panels]")
            .map(|(name, buf)| format!("{:>3} {name}", buf.0))
            .collect();
        if lines.is_empty() {
            lines.push("(no panels yet)".to_string());
        }
        self.open_named_panel("[Panels]", lines, 0, "btvpanels", LISTING_HEIGHT);
    }

    /// `:messages` — show the message history in a read-only listing, opened
    /// scrolled to the end with the newest line selected. Tagged
    /// `filetype=btvmessages` (rather than the generic `btvlisting`) so the
    /// `FileType btvmessages` autocmd's buffer-local `C` map — clear the log —
    /// lives only on this panel; `q`/`<Esc>` still dismiss it like every other
    /// listing.
    pub fn ex_messages(&mut self) {
        let lines: Vec<String> = self.messages.iter().map(|m| m.text.clone()).collect();
        let errors: Vec<bool> = self.messages.iter().map(|m| m.error).collect();
        let last = lines.len().saturating_sub(1);
        self.open_named_panel("[Messages]", lines, last, "btvmessages", LISTING_HEIGHT);
        // Messages are free-form (notifications, multi-line errors, stack traces),
        // so soft-wrap the panel — the global `nowrap` default would clip a long
        // message off the right edge. Window-local, set after the panel window is
        // mounted (and current), then re-settle the viewport so the wrapped layout
        // keeps the selected (newest) line visible.
        self.windows.cur_mut().options.wrap = true;
        self.ensure_visible();
        // Paint each error line red. Done after the panel is mounted (its buffer
        // is current and freshly loaded, so the marks survive until the next
        // re-open clears them).
        self.highlight_listing_lines(&errors, "ErrorMsg");
    }

    /// `:messages clear` — drop the whole recorded history. When run from inside
    /// the `[Messages]` panel (its `C` map) the now-empty listing is re-rendered
    /// in place, so the panel doesn't keep showing the log that was just cleared.
    pub fn ex_messages_clear(&mut self) {
        self.messages.clear();
        let showing = self
            .panel_buffers
            .iter()
            .any(|(name, buf)| name == "[Messages]" && *buf == self.cur_buffer());
        if showing {
            self.ex_messages();
        }
    }

    /// `:registers` / `:reg` / `:display` — list the non-empty registers in a
    /// read-only scratch listing, mirroring vim's `Type Name Content` layout (a `c`/`l` type
    /// column, `^J` for embedded newlines). An argument filters to the named
    /// registers (`:reg ab0`). The read-only specials `"%` / `"/` / `":` are
    /// projected from live editor state.
    /// `:ve[rsion]` — the version, then the notices this build must show beside it
    /// ([`crate::version::NOTICES`]: the Vim license's, for the vendored regex engine),
    /// in a listing panel.
    pub(crate) fn ex_version(&mut self) {
        let mut lines = vec![crate::version::VERSION.to_string()];
        if !crate::version::NOTICES.is_empty() {
            lines.push(String::new());
            lines.extend(crate::version::NOTICES.iter().map(|n| n.to_string()));
        }
        self.open_named_panel("[Version]", lines, 0, "btvlisting", LISTING_HEIGHT);
    }

    pub(crate) fn ex_registers(&mut self, args: &str) {
        let filter: Vec<char> = args.chars().filter(|c| !c.is_whitespace()).collect();
        let wanted = |name: char| filter.is_empty() || filter.contains(&name);

        let mut lines = vec!["Type Name Content".to_string()];
        // Stored registers in vim's order: unnamed, numbered, small-delete, named.
        let order = std::iter::once('"')
            .chain('0'..='9')
            .chain(std::iter::once('-'))
            .chain('a'..='z');
        for name in order {
            if !wanted(name) {
                continue;
            }
            if let Some(cell) = self.registers.peek(name) {
                lines.push(format_register_line(name, &cell.text, cell.kind));
            }
        }
        // Read-only specials, resolved against live editor state — plus the two
        // clipboard names, whose contents live OUTSIDE the editor entirely. They
        // resolve through the same `register_text`, which reads the injected
        // provider for `+`/`*`; listing them is how you check what a `"+y` (or the
        // `<C-c>` chord) actually put on the system clipboard, and vim shows them
        // here too. Reading the host clipboard is a one-shot on an explicit
        // command, exactly as `"+p` already does — not something on any hot path.
        for name in ['%', '/', ':', '+', '*'] {
            if !wanted(name) {
                continue;
            }
            if let Ok(Some((text, kind))) = self.register_text(Some(name)) {
                if !text.is_empty() {
                    lines.push(format_register_line(name, &text, kind));
                }
            }
        }
        self.open_scratch_listing("[Registers]", lines, 0);
    }

    /// Resolve a `:buffer` / `:bdelete` argument to a buffer id: empty = current,
    /// `#` = alternate, a number = that buffer id, otherwise a file-name
    /// substring. Sets the appropriate `E86`/`E94`/`E93` message and returns
    /// `None` when it can't resolve.
    pub(crate) fn resolve_buffer(&mut self, arg: &str) -> Option<BufferId> {
        let arg = arg.trim();
        if arg.is_empty() {
            return Some(self.cur_buffer());
        }
        if arg == "#" {
            return match self.alternate {
                Some(id) => Some(id),
                None => {
                    self.echo("E23: No alternate file");
                    None
                }
            };
        }
        if let Ok(n) = arg.parse::<u64>() {
            let id = BufferId(n);
            if self.buffers.map.contains_key(&id) {
                return Some(id);
            }
            self.echo(format!("E86: Buffer {n} does not exist"));
            return None;
        }
        let matches: Vec<BufferId> = self
            .buffers
            .map
            .iter()
            .filter(|(_, ob)| {
                ob.buffer
                    .path
                    .as_ref()
                    .is_some_and(|p| p.display().to_string().contains(arg))
            })
            .map(|(id, _)| *id)
            .collect();
        match matches.as_slice() {
            [] => {
                self.echo(format!("E94: No matching buffer for {arg}"));
                None
            }
            [one] => Some(*one),
            _ => {
                self.echo(format!("E93: More than one match for {arg}"));
                None
            }
        }
    }

    /// `:bnext` — switch to the buffer `count` positions later in id order,
    /// wrapping around. Scoped to the focused layer, matching `:ls`.
    pub(crate) fn ex_bnext(&mut self, count: usize) {
        let ids = self.buffers_in_layer(self.focused_layer);
        let len = ids.len();
        if let Some(i) = ids.iter().position(|id| *id == self.cur_buffer()) {
            self.switch_buffer_as_jump(ids[(i + count % len) % len]);
        }
    }

    /// `:bprevious` — switch `count` positions earlier in id order, wrapping.
    /// Scoped to the focused layer, matching `:ls`.
    pub(crate) fn ex_bprev(&mut self, count: usize) {
        let ids = self.buffers_in_layer(self.focused_layer);
        let len = ids.len();
        if let Some(i) = ids.iter().position(|id| *id == self.cur_buffer()) {
            self.switch_buffer_as_jump(ids[(i + len - count % len) % len]);
        }
    }

    /// `:bfirst` — switch to the lowest-numbered buffer in the focused layer.
    pub(crate) fn ex_bfirst(&mut self) {
        if let Some(&id) = self.buffers_in_layer(self.focused_layer).first() {
            self.switch_buffer_as_jump(id);
        }
    }

    /// `:blast` — switch to the highest-numbered buffer in the focused layer.
    pub(crate) fn ex_blast(&mut self) {
        if let Some(&id) = self.buffers_in_layer(self.focused_layer).last() {
            self.switch_buffer_as_jump(id);
        }
    }

    /// `:bdelete` / `:bwipeout` — remove buffers from the list. With no range or
    /// argument, the current buffer; with a `{bufname}`/number argument, that one.
    /// A leading ex range (`:%bd`, `:2,3bd`, `:1bd`) is interpreted as *buffer
    /// numbers* (vim's `ADDR_BUFFERS`): `%` is every listed buffer, `N,M` the
    /// existing buffers whose number falls in `[N, M]`. Refuses a modified buffer
    /// without `!`. When the current buffer is removed, the window moves to the
    /// alternate (or the nearest remaining id); removing the last buffer leaves a
    /// fresh `[No Name]`.
    pub(crate) fn ex_bdelete(
        &mut self,
        range_explicit: bool,
        range_text: &str,
        args: &str,
        bang: bool,
    ) {
        if range_explicit {
            match self.resolve_buffer_range(range_text) {
                Ok(targets) => {
                    // The whole command leaves `#` at the buffer you were on when it
                    // started (vim's `:%bd` → `#` is the previous file). Each
                    // individual delete of the then-current buffer sets `#` to *its*
                    // name, so a sweep that lands the window on higher-id replacements
                    // as it goes would otherwise end with `#` at the last-deleted
                    // buffer, not the one you were editing. Capture the name up front
                    // and restore it after the sweep, if that buffer was really removed.
                    let started_on = self.cur_buffer();
                    let started_name = self.buffers.get(started_on).buffer.path.clone();
                    for target in targets {
                        self.delete_buffer(target, bang);
                    }
                    if !self.buffers.map.contains_key(&started_on) {
                        self.alternate_name = started_name;
                    }
                }
                Err(e) => self.echo(e),
            }
            return;
        }
        let Some(target) = self.resolve_buffer(args) else {
            return;
        };
        self.delete_buffer(target, bang);
    }

    /// Resolve a raw ex range (`%`, `N`, `N,M`, `$`, `.`) as **buffer numbers**
    /// for the buffer-range commands (`:bdelete` & co.). Returns the existing,
    /// listed buffers whose id falls in the inclusive numeric span, in ascending
    /// id order. `%` spans every listed buffer. A malformed range, or a single
    /// numeric address naming a buffer that does not exist, fails loud (matching
    /// `:b`'s `E86`).
    fn resolve_buffer_range(&self, range_text: &str) -> Result<Vec<BufferId>, String> {
        let listed: Vec<u64> = self
            .buffer_ids()
            .into_iter()
            .filter(|id| self.is_listed_buffer(*id))
            .map(|id| id.0)
            .collect();

        let text = range_text.trim();
        let (lo, hi) = if text == "%" {
            // `%` — the whole buffer list, first to last.
            match (listed.first(), listed.last()) {
                (Some(&f), Some(&l)) => (f, l),
                _ => return Ok(Vec::new()),
            }
        } else {
            let bytes = text.as_bytes();
            let mut i = 0;
            let lo = self.parse_buffer_address(text, &mut i)?;
            let hi = if matches!(bytes.get(i), Some(b',') | Some(b';')) {
                i += 1;
                self.parse_buffer_address(text, &mut i)?
            } else {
                lo
            };
            if lo > hi {
                return Err("E16: Invalid range".to_string());
            }
            (lo, hi)
        };

        // A single existing address (e.g. `:5bd`) with no listed buffer in range
        // still targets that exact buffer number; an unopened one is an error.
        if lo == hi && !listed.contains(&lo) {
            if self.buffers.map.contains_key(&BufferId(lo)) {
                return Ok(vec![BufferId(lo)]);
            }
            return Err(format!("E86: Buffer {lo} does not exist"));
        }
        Ok(listed
            .into_iter()
            .filter(|id| *id >= lo && *id <= hi)
            .map(BufferId)
            .collect())
    }

    /// Parse one buffer address at `*i`: `$` (last buffer), `.` (current), or a
    /// literal buffer number. Advances `*i` past what it consumes. Fails loud on
    /// an empty/unknown token so a bad range reports rather than guessing.
    fn parse_buffer_address(&self, text: &str, i: &mut usize) -> Result<u64, String> {
        let bytes = text.as_bytes();
        let listed: Vec<u64> = self
            .buffer_ids()
            .into_iter()
            .filter(|id| self.is_listed_buffer(*id))
            .map(|id| id.0)
            .collect();
        match bytes.get(*i) {
            Some(b'$') => {
                *i += 1;
                listed
                    .last()
                    .copied()
                    .ok_or_else(|| "E16: Invalid range".to_string())
            }
            Some(b'.') => {
                *i += 1;
                Ok(self.cur_buffer().0)
            }
            Some(c) if c.is_ascii_digit() => {
                let mut n = 0u64;
                while let Some(d) = bytes.get(*i).filter(|b| b.is_ascii_digit()) {
                    n = n.saturating_mul(10).saturating_add(u64::from(d - b'0'));
                    *i += 1;
                }
                Ok(n)
            }
            _ => Err("E16: Invalid range".to_string()),
        }
    }

    /// Remove buffer `target` from the editor — the shared core of `:bdelete` and
    /// the `nvim_buf_delete` API. Refuses a modified buffer without `force` (the
    /// `E89` guard). When the current buffer is removed, the window moves to the
    /// alternate (or the nearest remaining id); removing the last buffer leaves a
    /// fresh `[No Name]`. Returns `false` (a no-op) when the buffer is unknown or
    /// the `E89` guard blocked an unforced delete of a modified buffer.
    pub fn delete_buffer(&mut self, target: BufferId, force: bool) -> bool {
        if !self.buffers.map.contains_key(&target) {
            return false;
        }
        // The file an editor is locked to stays: deleting it would leave an empty buffer.
        if self.locked_buffer == Some(target) {
            self.echo_locked(target);
            return false;
        }
        if self.buffers.get(target).buffer.modified && !force {
            self.echo(format!(
                "E89: No write since last change for buffer {} (add ! to override)",
                target.0
            ));
            return false;
        }

        // When removing the current buffer, move to `replacement_in_layer`'s pick.
        // The layer is the focused one, since the focused window is losing `target`.
        // Deleting a **live** terminal buffer takes its PTY child with it: enqueue
        // the kill for the server's effect loop, or the child would be orphaned (a
        // leaked process per wiped terminal). An exited terminal's kind was already
        // flipped back to `Ordinary` by `terminal_closed`, but `was_terminal` stays
        // set — its server-side frozen-color capture (`terminal_frozen`) would
        // otherwise leak per wiped dead terminal, so those queue the kill too. A
        // normal exit never double-kills a live child, and the daemon's kill is a
        // tolerant no-op for a dead PTY.
        if self.is_terminal_buffer(target) || self.buffers.get(target).buffer.was_terminal {
            self.pending_terminal
                .push(crate::editor::terminal::TerminalOp::Kill { buf: target });
        }

        let was_current = target == self.cur_buffer();
        // Deleting the *current* buffer makes it the alternate (vim: the buffer you
        // just closed is the one `#`/`<C-^>`/`:e #` takes you back to). Only the name
        // can carry that — the id is freed below — so record it before the removal.
        // A `:%bd` sweep therefore ends with `#` naming the last buffer that was
        // current, which is what the `:%bd|e#` idiom relies on.
        let deleted_name = self.buffers.get(target).buffer.path.clone();
        // A file-backed buffer's marks outlive the buffer: hand them to the same
        // pending-by-path store shada's restored marks land in, so reopening the file
        // gets `` `a `` and the `"` last-cursor mark back — vim's in-memory file-mark
        // list. Without this "reopen where you left off" only worked across a
        // *relaunch* (through shada); inside one session a wipe threw it away. The
        // buffer being wiped while current has no `"` yet (that is written on leave),
        // so its live cursor is stamped here.
        self.stash_file_marks_of(target);
        let layer = self.focused_layer;
        let replacement = if was_current {
            self.replacement_in_layer(target, layer)
        } else {
            None
        };
        self.buffers.map.remove(&target);
        self.panel_buffers.retain(|(_, b)| *b != target);
        self.doc_float_buffers.retain(|(_, b)| *b != target);
        // Drop any `btv.view` backed by this buffer. A user `:bd` on a view buffer
        // (e.g. a hidden help/tree view) would otherwise strand the view entry with a
        // freed `BufferId`: `view_buffer` would still return it and `set_view_lines`
        // would panic in `get_mut`. The mirror then clears too, so the plugin's
        // `view:bufnr()` reads nil and it can recreate. (`destroy_view` removes the
        // entry before calling here, so its own deletes aren't double-handled.)
        self.views.retain(|_, v| v.buf != target);
        self.syntax_close(target);
        // The id is gone, but the *name* survives the delete, exactly as vim's
        // unlisted-buffer `#` does — so `:e #` can still reload the file.
        if self.alternate == Some(target) {
            self.alternate = None;
        }
        if was_current {
            self.alternate_name = deleted_name;
        }

        // Same `'bdclosetab'` rule for every *other* tab page: a tab that showed
        // nothing but `target` closes instead of being rebound onto a surviving
        // buffer by the sweep below. Runs before the decision for the focused tab so
        // that one is taken against the tab count that is actually left (a layer
        // never closes its last tab).
        let closed_parked_tabs = self.close_tabs_emptied_by(target);

        // `'bdclosetab'` (bemtvi default): if `target` was the *only* buffer the
        // focused tab showed and other tabs are open, close the tab page rather than
        // loading a sibling buffer into it. "Only buffer" means every tiled window of
        // the live tree showed `target` (a split onto another buffer keeps the tab).
        let close_tab = was_current
            && self.options.bdclosetab
            && self.focused_stack().tabs.len() > 1
            && self
                .windows
                .leaves()
                .iter()
                .all(|&id| self.windows.get(id).buffer == target);

        if was_current {
            if close_tab {
                // Drop the tab; a surviving tab's tree becomes live and its window's
                // buffer becomes current. The closed tree (the only windows on
                // `target`) is gone, so the sweep below only touches other tabs/layers.
                //
                // A surviving window can itself be on `target`: a *previous* delete
                // in the same command (`:%bd` deletes every listed buffer) rebound it
                // onto the then-current buffer through the sweep below, and that is
                // the buffer now being freed. Sweep *before* closing, because closing
                // makes one of those windows current and `close_tab` relayouts through
                // the current buffer — a dangling id there panics the store.
                self.rebind_windows_off_buffer(target);
                self.close_tab();
            } else {
                match replacement {
                    // `current` now dangles; move to the chosen same-layer replacement
                    // (no stash — the outgoing buffer is gone).
                    Some(rep) => self.enter_buffer(rep),
                    // No sibling buffer remains in this layer: open a fresh, empty one
                    // in the window rather than borrowing another layer's buffer. This
                    // also covers the never-leave-zero-buffers case.
                    None => self.open_empty_in_window(),
                }
            }
        }
        // The focused window is now off `target`, but any *other* window — a split
        // in this layer, or a window in another layer/tab (e.g. a buffer moved to a
        // dock while still shown in the main area) — may still bind the freed id and
        // would panic the next time it is read. Rebind every such window.
        self.rebind_windows_off_buffer(target);
        // The tabline row can vanish with the parked tabs (a layer down to one tab),
        // so the remaining windows may have grown. Laid out only now: until the
        // focused window was moved off `target` above, laying it out would read the
        // freed buffer.
        if closed_parked_tabs {
            self.relayout();
            self.ensure_visible();
        }
        true
    }

    /// `'bdclosetab'` for the tabs the focused window isn't on: once `target` has
    /// been removed from the store, close every **parked** tab page — of any layer —
    /// whose every tiled window showed it, rather than leaving
    /// [`Editor::rebind_windows_off_buffer`] to load some surviving buffer into it.
    /// This is what makes the `:%bd|e#` idiom ("close every other buffer") collapse
    /// a tab-per-buffer session down to one tab: without it, a buffer that refuses
    /// to be deleted (a modified one, no `!`) ends up shown in every tab.
    ///
    /// Returns whether any tab closed. It doesn't lay the windows out itself: the
    /// focused window may still show `target`, and the caller relayouts once it
    /// doesn't.
    ///
    /// A tab with a split onto another buffer stays, and a layer never closes its
    /// last tab — so a stack whose every tab was on `target` keeps one, which the
    /// rebind then moves onto a real buffer.
    fn close_tabs_emptied_by(&mut self, target: BufferId) -> bool {
        if !self.options.bdclosetab {
            return false;
        }
        let mut layers = vec![Layer::Main];
        for side in DockSide::ALL {
            if self.dock_exists(side) {
                layers.push(Layer::Dock(side));
            }
        }
        let mut closed = false;
        for layer in layers {
            // One close per pass: removing a slot renumbers the ones after it.
            while let Some(idx) = self.parked_tab_showing_only(layer, target) {
                self.close_parked_tab(layer, idx);
                closed = true;
            }
        }
        closed
    }

    /// The first **parked** tab of `layer` whose every tiled window shows `buf` —
    /// the next tab [`Editor::close_tabs_emptied_by`] should close. `None` for a
    /// layer that has no such tab, is closed, or is down to its last tab (a layer
    /// always keeps one). The focused layer's active tab is never a candidate: its
    /// tree is the live one, and [`Editor::delete_buffer`] decides it alongside
    /// where the cursor lands.
    fn parked_tab_showing_only(&self, layer: Layer, buf: BufferId) -> Option<usize> {
        let stack = self.stack(layer)?;
        if stack.tabs.len() <= 1 {
            return None;
        }
        let live_tab = stack.current;
        (0..stack.tabs.len()).find(|&idx| {
            if layer == self.focused_layer && idx == live_tab {
                return false;
            }
            self.layer_tab_tree(layer, idx)
                .is_some_and(|tree| tree.leaves().iter().all(|&w| tree.get(w).buffer == buf))
        })
    }

    /// Open a fresh, empty buffer in the focused window and land on it in a clean
    /// normal-mode state — the `:bdelete` fallback for when the layer has no sibling
    /// buffer left to fall back to, which is also what keeps the store from ever
    /// going empty.
    fn open_empty_in_window(&mut self) {
        let id = self.add_buffer(Buffer::empty());
        self.set_cur_buffer(id);
        self.alternate = None;
        self.cursor = Cursor::default();
        self.top = 0;
        self.leftcol = 0;
        self.mode = Mode::Normal;
        // The shared reset also clears the message line — the previously-divergent
        // copy here left a stale message up after the `:bd`-to-empty fallback.
        self.reset_transient_state();
    }

    /// After `target` has been removed from the store, rebind every window across
    /// every layer and tab that still shows it to a valid buffer, so none dangles on
    /// the freed id. Each affected window gets a replacement from **its own** layer
    /// (a sibling buffer there, else a fresh `[No Name]` tagged to that layer); the
    /// focused layer reuses whatever the current window already landed on. The caller
    /// has already handled the focused window itself.
    fn rebind_windows_off_buffer(&mut self, target: BufferId) {
        // A tiny per-layer replacement cache (layers number ≤ 5, so a Vec beats a
        // map). Seed the focused layer with the buffer the current window now shows —
        // unless that window is itself still on `target` (the pre-`close_tab` sweep,
        // where the caller has *not* moved the current window off yet). Seeding with
        // the freed id would "rebind" the other windows right back onto it, so leave
        // the layer unseeded and let it resolve a real surviving buffer below.
        let mut repl: Vec<(Layer, BufferId)> = Vec::new();
        if self.cur_buffer() != target {
            repl.push((self.focused_layer, self.cur_buffer()));
        }
        for (layer, idx) in self.all_layer_tabs() {
            let affected = self
                .layer_tab_tree(layer, idx)
                .is_some_and(|t| t.all_windows().any(|w| w.buffer == target));
            if !affected {
                continue;
            }
            let rep = match repl.iter().find(|(l, _)| *l == layer) {
                Some((_, r)) => *r,
                None => {
                    // First buffer in this layer (target is already gone from the
                    // store), or a fresh empty tagged to the layer if it has none.
                    let r = self
                        .buffers_in_layer(layer)
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| {
                            let id = self.add_buffer(Buffer::empty());
                            self.set_buffer_layer(id, layer);
                            id
                        });
                    repl.push((layer, r));
                    r
                }
            };
            let lines = self.buffers.get(rep).buffer.line_count();
            if let Some(tree) = self.layer_tab_tree_mut(layer, idx) {
                for w in tree.all_windows_mut() {
                    if w.buffer == target {
                        w.buffer = rep;
                        if w.saved_cursor.line >= lines {
                            w.saved_cursor.line = lines.saturating_sub(1);
                            w.saved_cursor.col = 0;
                        }
                    }
                }
            }
        }
    }

    /// Every `(layer, tab index)` that currently has a window tree — the main layer
    /// plus every dock that exists (visible *or* hidden), across all their tabs. The
    /// iteration space for sweeps that must touch every window everywhere.
    fn all_layer_tabs(&self) -> Vec<(Layer, usize)> {
        let mut layers = vec![Layer::Main];
        for side in DockSide::ALL {
            if self.dock_exists(side) {
                layers.push(Layer::Dock(side));
            }
        }
        let mut out = Vec::new();
        for layer in layers {
            if let Some(stack) = self.stack(layer) {
                out.extend((0..stack.tabs.len()).map(|idx| (layer, idx)));
            }
        }
        out
    }

    /// The nearest buffer to `id` among the *other* open buffers **in `layer`**: the
    /// largest id below it, else the smallest above it. `None` if `id` is the only
    /// buffer in that layer. Per-layer so the close fallback never crosses into a
    /// dock (see [`Editor::delete_buffer`]).
    fn neighbor_of(&self, id: BufferId, layer: Layer) -> Option<BufferId> {
        let ids = self.buffers_in_layer(layer);
        let below = ids.iter().rev().find(|&&b| b < id).copied();
        below.or_else(|| ids.iter().find(|&&b| b > id).copied())
    }
}

/// One `:registers` row in vim's layout: a `c`/`l` type column, the `"name`,
/// then the content with embedded newlines shown as `^J` (a trailing one for a
/// linewise register, which keeps its closing `\n`).
fn format_register_line(name: char, text: &str, kind: RegKind) -> String {
    let ty = if kind == RegKind::Line { 'l' } else { 'c' };
    let shown = text.replace('\n', "^J");
    format!("  {ty}  \"{name}   {shown}")
}

/// vim's `E505`, for a save that would replace a file its permissions mark read-only.
pub(crate) fn readonly_refusal(path: &std::path::Path) -> String {
    format!(
        "E505: \"{}\" is read-only (add ! to override)",
        path.display()
    )
}
