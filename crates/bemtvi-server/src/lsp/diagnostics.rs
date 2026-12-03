//! Diagnostics: the per-buffer `publishDiagnostics` cache projected into the
//! redraw underline spans and the under-cursor message line, the
//! `:LspDiagnostics` location list, and `[d`/`]d` navigation.

use std::collections::HashMap;

use bemtvi_core::extmark::DIAGNOSTIC_NS;
use bemtvi_core::unicode;
use bemtvi_core::Buffer;
use bemtvi_core::WinHl;
use bemtvi_lsp::lsp_types::Diagnostic;
use bemtvi_lsp::PositionEncoding;
use rmpv::Value;

use super::*;
use crate::redraw::StyleTable;
use crate::EditHost;

/// One diagnostic to project, resolved to where it sits in the buffer **right now**.
///
/// A diagnostic arrives as an absolute LSP `(line, character)` range that is only
/// true of the document the server last saw. Every surface needs where it is *now*,
/// which is what `start`/`end` carry: byte offsets read from the diagnostic's
/// [`DIAGNOSTIC_NS`] anchor, so they track the edits made since. Byte offsets also
/// mean the per-server position encoding is resolved once, at anchor time, instead of
/// on every row of every frame.
pub(crate) struct TrackedDiagnostic<'a> {
    /// The diagnostic as published — its message, severity, `source`/`code`, and the
    /// original range (which a request quoting it back to its server must use, since
    /// that range is what the server's own document is indexed by).
    pub(crate) d: &'a Diagnostic,
    /// The server that published it, or `None` for a client-set
    /// (`vim.diagnostic.set`) one. Requests that quote diagnostics back must filter
    /// on this: a diagnostic is not portable between servers.
    pub(crate) server: Option<&'a ServerKey>,
    /// First byte covered, in the current buffer.
    pub(crate) start: usize,
    /// One past the last byte covered (`== start` for a zero-width diagnostic, which
    /// the surfaces widen to one cell so it is still visible).
    pub(crate) end: usize,
}

impl TrackedDiagnostic<'_> {
    /// `1`=error … `4`=hint.
    fn severity(&self) -> u8 {
        severity_code(self.d.severity)
    }

    /// The buffer row this diagnostic **starts** on — the line that owns its gutter
    /// sign and its one inline-message slot.
    fn start_line(&self, buf: &Buffer) -> usize {
        buf.byte_to_line(self.start)
    }

    /// The `[start, end)` **line-local** byte span this diagnostic occupies on buffer
    /// row `line_idx` (whose text is `line`), or `None` if it does not reach that row.
    /// A multi-line span is clipped to the row: `0` before its first line, the line
    /// length after its last.
    fn row_span(&self, buf: &Buffer, line_idx: usize, line_len: usize) -> Option<(usize, usize)> {
        let row_start = buf.byte_at(line_idx, 0);
        // End-inclusive at both edges: a span ending exactly at end-of-line still
        // belongs to that row, and a zero-width one resting there is still shown.
        let row_end = row_start + line_len;
        if self.end < row_start || self.start > row_end {
            return None;
        }
        let start = self.start.saturating_sub(row_start).min(line_len);
        let end = self.end.saturating_sub(row_start).min(line_len);
        // End-exclusive boundary: a multi-line span ending exactly at this row's
        // start reaches *up to* the row, not onto it — without this, both anchors
        // land on 0 and the row clip widens `(0, 0)` into a phantom 1-cell squiggle
        // at column 0. A zero-width diagnostic resting at its own start row is
        // untouched (`self.start == row_start`).
        if start == end && self.start < row_start {
            return None;
        }
        Some((start, end.max(start)))
    }

    /// Whether byte offset `at` rests **on** this diagnostic — the "under the cursor"
    /// test. A zero-width diagnostic still covers the one cell it rests at.
    fn covers(&self, at: usize) -> bool {
        at >= self.start && at < self.end.max(self.start + 1)
    }
}

impl EditHost {
    /// Whether a diagnostic update landing *right now* is **held** instead of
    /// applied: insert mode is active, and the config asks for either a quiet gap
    /// first (`update_in_insert = <ms>`, the default) or nothing at all until
    /// `InsertLeave` (`update_in_insert = false`). A language server republishes
    /// after every `didChange` — i.e. after every keystroke — so applying each
    /// publish makes the squiggles, gutter signs and inline messages churn under the
    /// cursor while you are still mid-word, on errors that exist only because the
    /// line isn't finished.
    ///
    /// Held, not dropped: the newest update is parked
    /// ([`LspServerDoc::pending_diagnostics`] / [`EditHost::pending_client_diagnostics`])
    /// and folded in by [`commit_pending_diagnostics`](Self::commit_pending_diagnostics)
    /// — from the debounce timer once typing goes quiet
    /// ([`arm_diag_debounce`](Self::arm_diag_debounce)), and unconditionally on
    /// `InsertLeave`. What stays on screen meanwhile is the last applied set.
    ///
    /// Deviation from neovim, deliberate: neovim gates only the *display* handlers,
    /// leaving `vim.diagnostic.get` fresh mid-insert. bemtvi holds the update one
    /// layer earlier — at the server-side store every surface reads — so the
    /// squiggles, the signs, the under-cursor message, the statusline counts,
    /// `]d` navigation and `:LspDiagnostics` all agree on one set instead of
    /// disagreeing for the duration of an insert. Client-set diagnostics
    /// (`vim.diagnostic.set`) keep their own Lua-side store, which is never held,
    /// so `vim.diagnostic.get` still reports those the moment they are set.
    pub(crate) fn diagnostics_paused(&self) -> bool {
        let (update_in_insert, debounce_ms) = self.diag_insert_timing();
        self.editor.mode.is_insert() && (!update_in_insert || debounce_ms > 0)
    }

    /// The insert-mode timing in force, `(update_in_insert, insert_debounce_ms)`: the
    /// configured one, except that a modeless session never leaves Insert, so "hold
    /// until `InsertLeave`" (`update_in_insert = false`) would hold forever there. It
    /// falls back to the default debounce instead.
    fn diag_insert_timing(&self) -> (bool, u64) {
        let c = &self.diag_config;
        if !c.update_in_insert && self.editor.modeless() {
            (true, super::DEFAULT_INSERT_DEBOUNCE_MS)
        } else {
            (c.update_in_insert, c.insert_debounce_ms)
        }
    }

    /// Arm (re-arm) the one-shot that ends a pause while you are still typing.
    ///
    /// A true debounce: every held update replaces the pending timer, so a burst of
    /// keystrokes keeps pushing the deadline out and the display only catches up
    /// once typing goes quiet for `insert_debounce_ms`. Not armed when the pause has
    /// no time limit (`update_in_insert = false` — only `InsertLeave` ends that one)
    /// or no duration (`insert_debounce_ms == 0`, where nothing is ever held).
    ///
    /// Routed through [`apply_loop_op`](Self::apply_loop_op) rather than a native
    /// timer so the browser session debounces on the Worker's wheel identically.
    pub(crate) fn arm_diag_debounce(&mut self) {
        let (update_in_insert, debounce_ms) = self.diag_insert_timing();
        if !update_in_insert || debounce_ms == 0 {
            return;
        }
        self.apply_loop_op(bemtvi_lua::LoopOp::TimerStart {
            id: crate::DIAG_DEBOUNCE_TIMER_ID,
            delay_ms: debounce_ms,
            repeat_ms: 0,
        });
    }

    /// The debounce elapsed: typing has been quiet long enough, so apply what it
    /// held. Gated on `update_in_insert` because the setting can have flipped to
    /// "hold until `InsertLeave`" since the timer was armed — the already-scheduled
    /// wake must not then jump the gun (the `InsertLeave` commit still runs).
    pub(crate) fn on_diag_debounce(&mut self) {
        if self.diag_insert_timing().0 {
            self.commit_pending_diagnostics();
        }
    }

    /// Republish `buffer`'s whole LSP diagnostic set into the Lua mirror
    /// (`btv._diagnostics[bufnr]`, what the synchronous `vim.diagnostic.get` reads)
    /// and mark the frame dirty so the coalesced repaint picks the change up.
    ///
    /// The mirror is the buffer's set **merged across servers** — a per-server push
    /// would have `vim.diagnostic.get` report only whichever server published last —
    /// with each server's half tagged by its own `client_id`, so a reader can still
    /// tell the type-checker's errors from the linter's.
    pub(crate) fn push_diagnostics_mirror(&mut self, buffer: bemtvi_core::BufferId) {
        let Some(state) = self.lsp_states.get(&buffer) else {
            return;
        };
        let Some(buf) = self.editor.buffer_of(buffer) else {
            return;
        };
        let all: Vec<DiagnosticData> = state
            .servers()
            .flat_map(|(k, d)| {
                // A server whose runtime is gone has no encoding to read its columns
                // by; its set is dropped from the mirror rather than guessed at (the
                // painted surfaces skip it the same way, see `lsp_diagnostics_of`).
                let Some(rt) = self.lsp_servers.get(k) else {
                    return Vec::new();
                };
                diagnostic_mirror_data(&d.diagnostics, Some(rt.client_id), buf, rt.encoding)
            })
            .collect();
        self.lsp_dirty = true;
        let _ = self.lua.set_diagnostics(buffer.0, &all);
    }

    /// Apply every diagnostic update parked while
    /// [`diagnostics_paused`](Self::diagnostics_paused) held — both the per-server
    /// publishes and the client-set (`vim.diagnostic.set`) store. Called when the
    /// debounce elapses, on the `InsertLeave` edge (before the autocmd fires, so a
    /// handler reading diagnostics sees the resumed set), and when the timing config
    /// changes mid-insert.
    ///
    /// A no-op — no mirror push, no repaint, no timer touched — when nothing was
    /// held, which is the case for every insert session during which nothing
    /// published.
    pub(crate) fn commit_pending_diagnostics(&mut self) {
        let mut committed = !self.pending_client_diagnostics.is_empty();
        let mut refreshed: Vec<bemtvi_core::BufferId> = Vec::new();
        for (id, state) in self.lsp_states.iter_mut() {
            let mut changed = false;
            for (_, doc) in state.servers_mut() {
                if let Some(pending) = doc.pending_diagnostics.take() {
                    doc.diagnostics = pending;
                    changed = true;
                }
            }
            if changed {
                refreshed.push(*id);
            }
        }
        committed |= !refreshed.is_empty();
        for id in refreshed {
            self.push_diagnostics_mirror(id);
            self.refresh_diagnostic_marks(id);
        }

        // The client-set store's held writes. An empty held list is a *clear* (the
        // shape `SetClientDiagnostics` gives it), not "nothing held" — the map entry
        // is what records that something was held.
        if !self.pending_client_diagnostics.is_empty() {
            for (buffer, diags) in std::mem::take(&mut self.pending_client_diagnostics) {
                if diags.is_empty() {
                    self.client_diagnostics.remove(&buffer);
                } else {
                    self.client_diagnostics.insert(buffer, diags);
                }
                self.refresh_diagnostic_marks(buffer);
            }
            self.lsp_dirty = true;
        }

        // Nothing is held anymore, so disarm the debounce — an idle session must not
        // be woken for work that has already landed. Harmless when the commit *was*
        // the timer firing (a spent one-shot is already gone).
        if committed {
            self.apply_loop_op(bemtvi_lua::LoopOp::TimerStop {
                id: crate::DIAG_DEBOUNCE_TIMER_ID,
            });
        }
    }

    /// Every attached server's diagnostics for `buffer`, each paired with the
    /// server that published it and **that server's** negotiated encoding.
    ///
    /// The pairing is the point: two servers on one buffer may have negotiated
    /// different encodings, so their `character` columns are not comparable and can
    /// only be converted per source. Callers must not flatten this into one encoding.
    ///
    /// Lends rather than collects: this is walked several times per frame (once per
    /// render surface, plus the cursor and statusline surfaces), so materializing a
    /// vector of every diagnostic each time was itself an O(diagnostics) per-frame
    /// cost — see `docs/plans/2026-08-08-per-keystroke-costs-round-2.md`.
    fn lsp_diagnostics_of(
        &self,
        buffer: bemtvi_core::BufferId,
    ) -> impl Iterator<Item = (&Diagnostic, Option<&ServerKey>, PositionEncoding)> + '_ {
        self.lsp_states
            .get(&buffer)
            .into_iter()
            .flat_map(|state| state.servers())
            .filter_map(|(key, doc)| {
                let encoding = self.lsp_servers.get(key)?.encoding;
                Some(
                    doc.diagnostics
                        .iter()
                        .map(move |d| (d, Some(key), encoding)),
                )
            })
            .flatten()
    }

    /// Every diagnostic to project for `buffer`, **in the canonical merged order**:
    /// each attached server's published set (servers in [`ServerKey`] order), then
    /// the client-set (`vim.diagnostic.set`) one. The order is not cosmetic — it is
    /// the key [`refresh_diagnostic_marks`](Self::refresh_diagnostic_marks) anchors
    /// against, so both must be derived from this one function.
    ///
    /// Unlike a per-server view this also yields client-set diagnostics for a buffer
    /// with *no attached server*, so the render surfaces aren't gated on an LSP.
    fn merged_sources(
        &self,
        buffer: bemtvi_core::BufferId,
    ) -> impl Iterator<Item = (&Diagnostic, Option<&ServerKey>, PositionEncoding)> + '_ {
        // Client-set diagnostics have no server, so their columns are already
        // bemtvi's native bytes — `Utf8` makes the shared conversion the identity.
        let client = self
            .client_diagnostics
            .get(&buffer)
            .into_iter()
            .flat_map(|diags| diags.iter().map(|d| (d, None, PositionEncoding::Utf8)));
        self.lsp_diagnostics_of(buffer).chain(client)
    }

    /// How many entries [`merged_sources`](Self::merged_sources) yields, counted
    /// without walking (let alone materializing) them. Only the anchor-trust check
    /// needs the length, and it needs it *before* the walk starts.
    fn merged_len(&self, buffer: bemtvi_core::BufferId) -> usize {
        let lsp: usize = self
            .lsp_states
            .get(&buffer)
            .into_iter()
            .flat_map(|state| state.servers())
            .filter(|(key, _)| self.lsp_servers.contains_key(*key))
            .map(|(_, doc)| doc.diagnostics.len())
            .sum();
        lsp + self.client_diagnostics.get(&buffer).map_or(0, |d| d.len())
    }

    /// Every diagnostic to project for `buffer`, each resolved to the byte span it
    /// occupies **in the buffer as it is now** — the shape every render and
    /// cursor-anchored surface reads. Empty when the buffer has no diagnostics.
    ///
    /// Resolution goes through the [`DIAGNOSTIC_NS`] anchor placed when the set was
    /// applied, so a span follows the text you type around it instead of sitting at
    /// the absolute position a server published minutes (or one held update) ago.
    /// The published range is the fallback for anything unanchored — a buffer whose
    /// marks a destructive reload cleared, or a set the mark refresh hasn't caught up
    /// with — which is exactly the untracked behavior, never a wrong one: the count
    /// guard means a stale anchor set is ignored wholesale rather than read
    /// off-by-one.
    pub(crate) fn diagnostics_merged(
        &self,
        buffer: bemtvi_core::BufferId,
    ) -> Vec<TrackedDiagnostic<'_>> {
        self.diagnostics_resolved(buffer, None)
    }

    /// [`diagnostics_merged`](Self::diagnostics_merged) pruned to the diagnostics
    /// that can touch the byte range `[lo, hi)` — the form every **render** surface
    /// wants, since only the rows on screen can paint anything.
    ///
    /// This is where the render path stops scaling with the buffer's diagnostic
    /// count. The full list costs an allocation per entry and, downstream, a
    /// `byte_to_line` rope lookup per entry in each surface's line index; with a few
    /// thousand diagnostics that ran three times a frame and made typing 36x slower
    /// than on a clean buffer (`docs/plans/2026-08-08-per-keystroke-costs-round-2.md`
    /// — the same fix the extmark decoration projections took in the round before).
    /// The prune itself is two integer compares against an already-resolved anchor,
    /// so the entries that miss cost nothing but the compare.
    ///
    /// **Intersection, not anchor containment.** A diagnostic that starts above the
    /// viewport and reaches into it still underlines the rows it covers, so the test
    /// is overlap. The surfaces that key on the anchor line alone (the gutter sign,
    /// the inline message) simply find its start line outside their rows and skip it,
    /// exactly as they did against the full list.
    pub(crate) fn diagnostics_in_byte_range(
        &self,
        buffer: bemtvi_core::BufferId,
        lo: usize,
        hi: usize,
    ) -> Vec<TrackedDiagnostic<'_>> {
        self.diagnostics_resolved(buffer, Some((lo, hi)))
    }

    /// The shared body of [`diagnostics_merged`](Self::diagnostics_merged) and
    /// [`diagnostics_in_byte_range`](Self::diagnostics_in_byte_range): resolve every
    /// merged diagnostic to its current byte span, keeping only those overlapping
    /// `window` when one is given.
    ///
    /// **Walked from the anchors, not from the diagnostics**, whenever a window is
    /// asked for and the anchors are trustworthy. The anchors are found through the
    /// extmark store's position index (`ExtmarkStore::reaching`), so the diagnostics
    /// off screen cost nothing, and sorted back into id order, which is their position
    /// in the merged list. Resolving from the diagnostic side instead costs a hash
    /// probe *and* a step through the merged iterator each. Measured over 300 frames with 5000
    /// diagnostics, that difference was the entire remaining render cost: 2038 ms of
    /// resolution against 28 ms of index building and 83 ms of row emission
    /// (`docs/plans/2026-08-08-per-keystroke-costs-round-2.md`). Only the handful of
    /// diagnostics that survive the compare are ever looked up.
    ///
    /// The unwindowed and unanchored cases keep the straight walk: the first is not a
    /// per-frame path (jumps, the location list, the float), and the second is the
    /// deliberate fallback for a mark set that does not match the list it was placed
    /// from, where published ranges are all there is.
    fn diagnostics_resolved(
        &self,
        buffer: bemtvi_core::BufferId,
        window: Option<(usize, usize)>,
    ) -> Vec<TrackedDiagnostic<'_>> {
        let Some(buf) = self.editor.buffer_of(buffer) else {
            return Vec::new();
        };
        // The anchors are addressed by position in the merged list, so they are only
        // trustworthy while the list is the one they were placed from. The count and
        // the namespace generation were recorded together at placement
        // (`refresh_diagnostic_marks`): the count alone survives an undo that restores
        // an older store holding the same number of marks, while the generation —
        // bumped by the placement itself — does not.
        let merged_len = self.merged_len(buffer);
        let anchored = self.diag_mark_counts.get(&buffer) == Some(&merged_len)
            && self.diag_mark_gens.get(&buffer) == Some(&buf.extmarks.ns_generation(DIAGNOSTIC_NS));
        // Walking *from* the anchors additionally requires that they all still exist:
        // the slow path falls back to a diagnostic's published range whenever its own
        // anchor is missing, but a walk that starts at the anchors would simply not
        // see it.
        let all_anchored = anchored && buf.extmarks.ns_len(DIAGNOSTIC_NS) == merged_len;
        if let (Some((lo, hi)), true) = (window, all_anchored) {
            // The anchors reaching the window, from the store's position index, put
            // back in id order (the merged-list order the anchors are addressed by).
            let mut anchors: Vec<&bemtvi_core::Extmark> = buf
                .extmarks
                .reaching(lo, hi)
                .into_iter()
                .filter(|(ns, _)| *ns == DIAGNOSTIC_NS)
                .map(|(_, m)| m)
                .collect();
            anchors.sort_by_key(|m| m.id);
            return anchors
                .into_iter()
                .filter_map(|m| {
                    let start = m.start;
                    let end = m.end.unwrap_or(start).max(start);
                    // `end >= lo` rather than `end > lo` so a zero-width diagnostic
                    // sitting exactly on `lo` survives; it admits a range ending
                    // exactly at `lo` too, which is one harmless extra entry the row
                    // clip drops.
                    if start >= hi || end < lo {
                        return None;
                    }
                    let (d, server, _) = self.merged_at(buffer, m.id as usize)?;
                    Some(TrackedDiagnostic {
                        d,
                        server,
                        start,
                        end,
                    })
                })
                .collect();
        }
        let mut resolver = super::LspPosResolver::new(buf);
        self.merged_sources(buffer)
            .enumerate()
            .filter_map(|(i, (d, server, encoding))| {
                let span = anchored
                    .then(|| buf.extmarks.get(DIAGNOSTIC_NS, i as u64))
                    .flatten()
                    .map(|m| (m.start, m.end.unwrap_or(m.start)))
                    .unwrap_or_else(|| {
                        // A client-set diagnostic (no server) is in the editor's own
                        // rows; a server's in the protocol's lines.
                        let r = match server {
                            Some(_) => resolver.range(&d.range, encoding),
                            None => resolver.editor_range(&d.range),
                        };
                        (r.start, r.end)
                    });
                let (start, end) = (span.0, span.1.max(span.0));
                if window.is_some_and(|(lo, hi)| start >= hi || end < lo) {
                    return None;
                }
                Some(TrackedDiagnostic {
                    d,
                    server,
                    start,
                    end,
                })
            })
            .collect()
    }

    /// The `i`th entry of [`merged_sources`](Self::merged_sources), by index rather
    /// than by walking. The merged order is "each attached server's set, in
    /// [`ServerKey`] order, then the client-set one", so the index is resolved by
    /// stepping the *servers* (of which there are a handful) and indexing into the
    /// one whose range contains it — never by stepping the diagnostics.
    fn merged_at(
        &self,
        buffer: bemtvi_core::BufferId,
        i: usize,
    ) -> Option<(&Diagnostic, Option<&ServerKey>, PositionEncoding)> {
        let mut rest = i;
        if let Some(state) = self.lsp_states.get(&buffer) {
            for (key, doc) in state.servers() {
                let Some(server) = self.lsp_servers.get(key) else {
                    continue;
                };
                if let Some(d) = doc.diagnostics.get(rest) {
                    return Some((d, Some(key), server.encoding));
                }
                rest -= doc.diagnostics.len();
            }
        }
        let d = self.client_diagnostics.get(&buffer)?.get(rest)?;
        Some((d, None, PositionEncoding::Utf8))
    }

    /// The byte range the rendered rows `segs` cover, for
    /// [`diagnostics_in_byte_range`](Self::diagnostics_in_byte_range). `None` when
    /// the frame shows no buffer line at all (an empty window, all `~` filler), which
    /// is the one case where "no range" and "the whole buffer" must not be confused.
    fn seg_byte_range(buf: &Buffer, segs: &[crate::redraw::RowSeg]) -> Option<(usize, usize)> {
        let mut lines = segs.iter().filter_map(|s| s.line);
        let first = lines.next()?;
        // Rows are emitted in order, but `min`/`max` rather than first/last so a
        // future reordering (or an interleaved virtual row) cannot silently narrow
        // the window — under-covering here hides a diagnostic.
        let (mut lo_line, mut hi_line) = (first, first);
        for n in lines {
            lo_line = lo_line.min(n);
            hi_line = hi_line.max(n);
        }
        let line_count = buf.line_count();
        let lo = buf.line_start((lo_line - 1).min(line_count.saturating_sub(1)));
        let hi = if hi_line < line_count {
            buf.line_start(hi_line)
        } else {
            buf.len_bytes()
        };
        Some((lo, hi.max(lo)))
    }

    /// [`EditHost::diagnostics_merged`] for the current buffer — the merged set the
    /// cursor-anchored surfaces (under-cursor message, `goto`, float, loclist) read.
    pub(crate) fn current_diagnostics_merged(&self) -> Vec<TrackedDiagnostic<'_>> {
        self.diagnostics_merged(self.editor.current_buffer_id())
    }

    /// (Re-)anchor `buffer`'s diagnostics: one [`DIAGNOSTIC_NS`] range extmark per
    /// entry of the merged set, addressed by its position in it. From here on the
    /// buffer's own edit choke point keeps every span correct as the user types —
    /// which is the whole reason diagnostics are stored as marks in neovim too.
    ///
    /// Must be called after **every** change to what the merged set contains — a
    /// publish applied, a held update committed, `vim.diagnostic.set`, a server
    /// detaching — because the anchors are addressed positionally. The recorded count
    /// is what makes a missed call safe rather than silently wrong: a merged list of a
    /// different length ignores the anchors and falls back to published ranges.
    pub(crate) fn refresh_diagnostic_marks(&mut self, buffer: bemtvi_core::BufferId) {
        // Resolved against the *current* text before any mutation, so the spans are
        // the ones the marks should be placed at.
        let spans: Vec<(usize, usize)> = {
            let Some(buf) = self.editor.buffer_of(buffer) else {
                return;
            };
            let mut resolver = super::LspPosResolver::new(buf);
            self.merged_sources(buffer)
                .map(|(d, server, encoding)| {
                    // A client-set diagnostic is in the editor's rows (see above).
                    let r = match server {
                        Some(_) => resolver.range(&d.range, encoding),
                        None => resolver.editor_range(&d.range),
                    };
                    (r.start, r.end.max(r.start))
                })
                .collect()
        };
        let Some(buf) = self.editor.buffer_of_mut(buffer) else {
            return;
        };
        buf.extmarks.clear(DIAGNOSTIC_NS, None);
        for (i, (start, end)) in spans.iter().enumerate() {
            // Default gravity (start right, end left) — neovim's for diagnostics: text
            // typed *before* the span carries it along, text typed at its end doesn't
            // stretch it.
            buf.extmarks.set(
                DIAGNOSTIC_NS,
                Some(i as u64),
                *start,
                Some(*end),
                None,
                0,
                None,
            );
        }
        if spans.is_empty() {
            self.diag_mark_counts.remove(&buffer);
            self.diag_mark_gens.remove(&buffer);
        } else {
            self.diag_mark_counts.insert(buffer, spans.len());
            // Recorded *after* the clear/set above: the placement itself bumps the
            // namespace generation, so this stamps the store the anchors were placed
            // into. An undo that restores an older store carries that older
            // generation, and the anchored projection falls back to published ranges.
            self.diag_mark_gens
                .insert(buffer, buf.extmarks.ns_generation(DIAGNOSTIC_NS));
        }
    }

    /// Build the per-row `diagnostics` redraw payload from a row→buffer-line
    /// mapping (`numbers`, 1-based, `None` for filler): each visible row's
    /// diagnostic underline spans as `[start_col, end_col, severity, style_id]`
    /// in **screen columns**. Mirrors [`EditHost::highlights_for`] — the LSP
    /// character offsets are converted to bytes through the negotiated encoding,
    /// then bytes to screen columns with the same tab/wide-char `virtcol` the
    /// highlights and selection use, so squiggles line up with the glyphs.
    /// `severity` is `1`=error … `4`=hint; `style_id` indexes the per-frame
    /// `styles` palette when the matching `DiagnosticUnderline*` group resolves
    /// through the registry (`Nil` otherwise, so the client falls back to a
    /// built-in severity color).
    /// Diagnostic counts for `buffer` by severity `[error, warn, info, hint]`,
    /// for the `diagnostics` statusline segment. Zero across the board when the
    /// buffer has no language server / no diagnostics.
    ///
    /// Counts the whole buffer, so unlike the render surfaces it is **not** pruned to
    /// the viewport — an off-screen error still belongs in the tally. It reads
    /// straight off [`merged_sources`](Self::merged_sources) rather than through
    /// [`diagnostics_merged`](Self::diagnostics_merged) because severity does not
    /// depend on position: resolving every anchor to a byte span just to throw the
    /// span away was a per-frame cost buying nothing.
    pub(crate) fn diag_counts_for(&self, buffer: bemtvi_core::BufferId) -> [usize; 4] {
        let mut counts = [0usize; 4];
        for (d, _, _) in self.merged_sources(buffer) {
            let sev = severity_code(d.severity); // 1=error … 4=hint
            if (1..=4).contains(&sev) {
                counts[(sev - 1) as usize] += 1;
            }
        }
        counts
    }

    pub(crate) fn diagnostics_for(
        &self,
        buffer: bemtvi_core::BufferId,
        winhl: &WinHl,
        segs: &[crate::redraw::RowSeg],
        styles: &mut StyleTable,
    ) -> Value {
        // `vim.diagnostic.config({ underline = false })` hides the squiggles; the
        // message line and the location list (other surfaces) are unaffected.
        if !self.diag_config.underline {
            // One empty entry per row so the client's `diagnostics[row]` index
            // stays aligned with `highlights`/`numbers`.
            return Value::Array(segs.iter().map(|_| Value::Array(Vec::new())).collect());
        }
        let Some(buf) = self.editor.buffer_of(buffer) else {
            return Value::Array(segs.iter().map(|_| Value::Array(Vec::new())).collect());
        };
        // The LSP-pushed and client-set sets merged, each already resolved to where
        // it sits in the buffer *now* (its anchor's span, not its published range) —
        // and pruned to the rows this frame draws, so the index below is built over
        // the handful on screen rather than over every diagnostic in the buffer.
        let Some((lo, hi)) = Self::seg_byte_range(buf, segs) else {
            return Value::Array(segs.iter().map(|_| Value::Array(Vec::new())).collect());
        };
        let diags = self.diagnostics_in_byte_range(buffer, lo, hi);
        // Per-frame index built once instead of scanning the whole merged list per
        // row: each diagnostic intersects every buffer row its span crosses (exactly
        // when `row_span` returns `Some`). Single-line diagnostics — the overwhelming
        // majority — bucket by that one line; genuinely multi-line ones (rare) stay in
        // a small overflow list scanned per row. `candidates_for` merges the two back
        // into the original merged-list order, so the emitted span order per row is
        // identical to a full-list scan's.
        let index = DiagLineIndex::build(&diags, buf);
        // Tab width is the rendered window's buffer's `tabstop` (it may differ
        // from the current buffer's), so the underline columns line up with the
        // text the client paints for that window.
        let tabstop = buf.options.effective_tabstop();
        // Long lines copied once for this pass's rows (see `RowSeg::text_in`).
        let mut line_text = crate::redraw::LineTextCache::default();
        let rows = segs
            .iter()
            .map(|seg| {
                let Some(n) = seg.line else {
                    return Value::Array(Vec::new());
                };
                let line_idx = n - 1;
                // A line with no diagnostics has nothing to underline: don't read it.
                if index.candidates_for(line_idx as u32).next().is_none() {
                    return Value::Array(Vec::new());
                }
                // Only the head of the line this row can show (see `RowSeg::text`).
                let Some(row_text) = seg.text_in(buf, tabstop, &mut line_text) else {
                    return Value::Array(Vec::new());
                };
                let text = &row_text.text;
                // Each candidate's byte span on this row, dropping the ones that start
                // past a cut head (off screen) and cutting the rest to it.
                let hits: Vec<(usize, usize, usize)> = index
                    .candidates_for(line_idx as u32)
                    .filter_map(|&i| {
                        let (s, e) = diags[i].row_span(buf, line_idx, row_text.full_len)?;
                        if row_text.clipped() && s > text.len() {
                            return None;
                        }
                        // Over before this row starts: an earlier row's (and a zero-width
                        // one here would be widened onto this row's first cell).
                        if s < seg.start_byte && e <= seg.start_byte {
                            return None;
                        }
                        Some((i, s, e.min(text.len())))
                    })
                    .collect();
                // Screen columns for every endpoint from one forward walk of the head:
                // a per-endpoint `virtcol` re-walked the line from column 0 each time,
                // O(diagnostics x line length) per row per frame.
                let mut bytes: Vec<usize> = hits.iter().flat_map(|&(_, s, e)| [s, e]).collect();
                bytes.sort_unstable();
                bytes.dedup();
                // Walked from the row's own start (see `RowSeg::start_byte`).
                let mut vc =
                    unicode::LineVirtcol::from_seg(text, tabstop, seg.start_byte, seg.start);
                let cols: Vec<usize> = bytes.iter().map(|&b| vc.at(b)).collect();
                let col_of = |b: usize| cols[bytes.partition_point(|&x| x < b)];
                let spans = hits
                    .iter()
                    .filter_map(|&(i, start_byte, end_byte)| {
                        let t = &diags[i];
                        let start_col = col_of(start_byte);
                        let mut end_col = col_of(end_byte);
                        // A zero-width range (e.g. an empty span at end-of-line)
                        // still needs one underlined cell to be visible.
                        if end_col <= start_col {
                            end_col = start_col + 1;
                        }
                        // Clip the underline to this row's wrap segment, rebased to
                        // row-local columns (so it lands on the right continuation row).
                        let (start_col, end_col) = seg.clip(start_col, end_col)?;
                        let severity = t.severity();
                        let style_id = match self.resolve_winhl(winhl, severity_group(severity)) {
                            Some(style) => Value::from(styles.intern(style) as u64),
                            None => Value::Nil,
                        };
                        Some(Value::Array(vec![
                            Value::from(start_col as u64),
                            Value::from(end_col as u64),
                            Value::from(severity as u64),
                            style_id,
                        ]))
                    })
                    .collect();
                Value::Array(spans)
            })
            .collect();
        Value::Array(rows)
    }

    /// Build the per-row `diagnostics_virt` payload: for each visible row, the
    /// inline virtual-text decoration — the most severe diagnostic *starting* on
    /// that buffer line — as `[text, severity, style_id]`, or `Nil` when the row
    /// has none (or virtual text is off). `text` is the config prefix followed by
    /// the diagnostic's first message line; `severity` is `1`=error … `4`=hint;
    /// `style_id` indexes the per-frame `styles` palette when the matching
    /// `DiagnosticVirtualText*` group resolves (`Nil` otherwise, so the client
    /// falls back to a built-in severity color). Mirrors [`EditHost::diagnostics_for`]
    /// but emits one optional decoration per row rather than a span list — the text
    /// is positioned after end-of-line by the client, so no column conversion runs.
    pub(crate) fn diagnostics_virt_text_for(
        &self,
        buffer: bemtvi_core::BufferId,
        winhl: &WinHl,
        segs: &[crate::redraw::RowSeg],
        styles: &mut StyleTable,
    ) -> Value {
        if !self.diag_config.virtual_text {
            // One `Nil` per row so the client's `diagnostics_virt[row]` index
            // stays aligned with `numbers`/`diagnostics`.
            return Value::Array(segs.iter().map(|_| Value::Nil).collect());
        }
        // Merged LSP + client-set, each at its tracked position; the inline message
        // positions by line only, so only the anchor's start line matters here.
        let Some(buf) = self.editor.buffer_of(buffer) else {
            return Value::Array(segs.iter().map(|_| Value::Nil).collect());
        };
        let Some((lo, hi)) = Self::seg_byte_range(buf, segs) else {
            return Value::Array(segs.iter().map(|_| Value::Nil).collect());
        };
        let diags = self.diagnostics_in_byte_range(buffer, lo, hi);
        // Per-frame index of the diagnostics *starting* on each line, in merged
        // order, so `min_by_key` (which returns the first element reaching the
        // minimum) picks the same winner as a per-row `filter`/`min_by_key` would.
        let by_start = DiagStartIndex::build(&diags, buf);
        let rows = segs
            .iter()
            .map(|seg| {
                let Some(n) = seg.line else {
                    return Value::Nil;
                };
                // The eol message sits after the line's text — on a wrapped line that
                // is the last display row only, so it isn't repeated on every
                // continuation row.
                if !seg.is_last() {
                    return Value::Nil;
                }
                let line = (n - 1) as u32;
                // The most severe diagnostic that *starts* on this row wins the
                // line's one inline slot (ties broken by leftmost column).
                let best = by_start
                    .on_line(line)
                    .map(|&i| &diags[i])
                    .min_by_key(|t| (t.severity(), t.start));
                let Some(t) = best else {
                    return Value::Nil;
                };
                let severity = t.severity();
                let text = format!(
                    "{}{}",
                    self.diag_config.virt_prefix,
                    first_line(&t.d.message)
                );
                let style_id = match self.resolve_winhl(winhl, severity_virt_group(severity)) {
                    Some(style) => Value::from(styles.intern(style) as u64),
                    None => Value::Nil,
                };
                Value::Array(vec![
                    Value::from(text),
                    Value::from(severity as u64),
                    style_id,
                ])
            })
            .collect();
        Value::Array(rows)
    }

    /// Build the per-row `diagnostics_signs` payload: for each visible row, the
    /// gutter sign for the most severe diagnostic *starting* on that buffer line —
    /// as `[glyph, severity, style_id]`, or `Nil` when the row has none (or signs
    /// are off). `glyph` is the config (or built-in) per-severity letter; `severity`
    /// is `1`=error … `4`=hint; `style_id` indexes the per-frame `styles` palette
    /// when the matching `DiagnosticSign*` group resolves (`Nil` otherwise, so the
    /// client falls back to a built-in severity color). Mirrors
    /// [`EditHost::diagnostics_virt_text_for`] but addressed to the gutter.
    pub(crate) fn diagnostics_signs_for(
        &self,
        buffer: bemtvi_core::BufferId,
        winhl: &WinHl,
        segs: &[crate::redraw::RowSeg],
        styles: &mut StyleTable,
    ) -> Value {
        if !self.diag_config.signs {
            // One `Nil` per row so the client's `diagnostics_signs[row]` index
            // stays aligned with `numbers`/`diagnostics`.
            return Value::Array(segs.iter().map(|_| Value::Nil).collect());
        }
        // Merged LSP + client-set at their tracked positions; the gutter sign
        // positions by line only.
        let Some(buf) = self.editor.buffer_of(buffer) else {
            return Value::Array(segs.iter().map(|_| Value::Nil).collect());
        };
        let Some((lo, hi)) = Self::seg_byte_range(buf, segs) else {
            return Value::Array(segs.iter().map(|_| Value::Nil).collect());
        };
        let diags = self.diagnostics_in_byte_range(buffer, lo, hi);
        // Same per-frame start-line index as the virtual-text surface: same
        // "starts on line" filter and same `min_by_key` tie-break.
        let by_start = DiagStartIndex::build(&diags, buf);
        let rows = segs
            .iter()
            .map(|seg| {
                let Some(n) = seg.line else {
                    return Value::Nil;
                };
                // The gutter sign sits on the line's first display row only (like the
                // number), not repeated down its wrapped continuation rows.
                if !seg.is_first() {
                    return Value::Nil;
                }
                let line = (n - 1) as u32;
                // The most severe diagnostic that *starts* on this row wins the
                // line's sign cell (ties broken by leftmost column).
                let best = by_start
                    .on_line(line)
                    .map(|&i| &diags[i])
                    .min_by_key(|t| (t.severity(), t.start));
                let Some(t) = best else {
                    return Value::Nil;
                };
                let severity = t.severity();
                let glyph = self.diag_config.sign_glyph(severity).to_string();
                let style_id = match self.resolve_winhl(winhl, severity_sign_group(severity)) {
                    Some(style) => Value::from(styles.intern(style) as u64),
                    None => Value::Nil,
                };
                Value::Array(vec![
                    Value::from(glyph),
                    Value::from(severity as u64),
                    style_id,
                ])
            })
            .collect();
        Value::Array(rows)
    }

    // The sign-column WIDTH is computed sign-source-agnostically from the merged
    // signs in `crate::extmarks::sign_width_from_cells` (diagnostic + extmark), so
    // there's no diagnostics-only width function here anymore.

    /// The message of the highest-severity diagnostic covering the cursor, for the
    /// message line (shown only when no other message is set, so `:messages` history
    /// stays clean). `None` when the cursor is on no diagnostic. Newlines are
    /// flattened so it fits one line.
    pub(crate) fn diagnostic_under_cursor(&self) -> Option<String> {
        let at = self
            .editor
            .buffer()
            .byte_at(self.editor.cursor.line, self.editor.cursor.col);
        // Pruned to the cursor's own byte: this runs on every frame, and walking the
        // whole merged set to find the one diagnostic under a single position was the
        // fourth O(diagnostics) pass per frame. `covers` widens a zero-width span to
        // one cell, so the window must too.
        self.diagnostics_in_byte_range(self.editor.current_buffer_id(), at, at + 1)
            .into_iter()
            .filter(|t| t.covers(at))
            .min_by_key(|t| t.severity())
            .map(|t| first_line(&t.d.message))
    }

    /// Build the `:LspDiagnostics` location list for the current buffer: one
    /// `severity  line:col  message` row per diagnostic (sorted by position) and
    /// a parallel [`PanelTarget`] list to attach as the panel's jump targets.
    /// `None` when the buffer has no diagnostics.
    /// The current buffer's diagnostics as **location-list entries**
    /// `(path, line, col, text)` (0-based line/col), sorted by position — fed to
    /// [`bemtvi_core::Editor::open_location_list`] by `:LspDiagnostics` /
    /// `vim.diagnostic.setloclist`. `None` when there are no diagnostics, or the
    /// buffer has no file path to navigate to.
    pub(crate) fn diagnostics_location_list(&self) -> Option<Vec<bemtvi_core::LocListEntry>> {
        let mut items = self.current_diagnostics_merged();
        if items.is_empty() {
            return None;
        }
        // A navigable list needs a file to jump into; a no-path buffer can't have one.
        let path = self.editor.buffer().path.clone()?;
        let buf = self.editor.buffer();
        items.sort_by_key(|t| t.start);
        let entries = items
            .into_iter()
            .map(|t| {
                let row = t.start_line(buf);
                let byte = t.start - buf.byte_at(row, 0);
                let severity = t.severity();
                let text = format!("{}: {}", severity_short(severity), first_line(&t.d.message),);
                // The vim quickfix type char drives the row's severity color
                // (1=ERROR→`E` … 4=HINT→`N`, matching `vim.diagnostic.toqflist`).
                let typ = qf_type_char(severity);
                (path.clone(), row, byte, text, typ)
            })
            .collect();
        Some(entries)
    }

    /// `vim.diagnostic.open_float()`: open a float (the bottom panel, the same
    /// surface hover uses) listing every diagnostic on the cursor's line in full —
    /// the multi-line messages with their `source` and `code`, which the inline
    /// virtual text truncates to one line. Diagnostics are sorted by severity then
    /// start column; each is formatted as `E  source: message [code]`, its message
    /// split across as many panel rows as it has lines. A loud no-op (an echoed
    /// message, no panel) when the cursor's line has no diagnostics — the scope is
    /// the LINE, so the cursor need not sit on the flagged span itself.
    pub(crate) fn diagnostics_open_float(&mut self) {
        // The cursor line's diagnostics: those *starting* on it (neovim's `lnum`
        // scope), matching the virt-text / sign surfaces. Collected and sorted
        // before any `&mut self` use so the borrow is released for `open_panel`.
        let row = self.editor.cursor.line;
        let buf = self.editor.buffer();
        let mut items: Vec<TrackedDiagnostic> = self
            .current_diagnostics_merged()
            .into_iter()
            .filter(|t| t.start_line(buf) == row)
            .collect();
        items.sort_by_key(|t| (t.severity(), t.start));
        let lines = items
            .iter()
            .flat_map(|t| diagnostic_float_lines(t.d))
            .collect::<Vec<_>>();
        if lines.is_empty() {
            // Line-scoped, as neovim's `lnum` scope is and as the sign / virt-text
            // surfaces beside it are — so say so. "under cursor" read as though the
            // cursor had to sit on the flagged span itself.
            self.editor.echo("No diagnostics on this line");
            return;
        }
        self.editor.open_scratch_listing("[Diagnostics]", lines, 0);
    }

    /// `vim.diagnostic.goto_next`/`goto_prev`: move the cursor to the next
    /// (`forward`) or previous diagnostic in the current buffer, wrapping around
    /// the ends. `severities` (a bitmask, bit `s - 1` for severity `s`, 1=ERROR…4=HINT)
    /// restricts the set when set. A no-op
    /// when the buffer has no (matching) diagnostics. Targets each diagnostic's
    /// *tracked* start — where it sits after the edits since it was published — then
    /// `jump_to`s the current file so the move snaps to a valid resting cell (no
    /// file open — same buffer).
    pub(crate) fn diagnostic_goto(&mut self, forward: bool, severities: Option<u8>) {
        // Resolve every (matching) diagnostic to a 0-based (line, byte col) and
        // sort by position, so "next/previous from the cursor" is a list walk.
        let buf = self.editor.buffer();
        let mut positions: Vec<(usize, usize)> = self
            .current_diagnostics_merged()
            .into_iter()
            .filter(|t| {
                severities.is_none_or(|mask| {
                    (1..=4).contains(&t.severity()) && mask & (1 << (t.severity() - 1)) != 0
                })
            })
            .map(|t| {
                let row = t.start_line(buf);
                (row, t.start - buf.byte_at(row, 0))
            })
            .collect();
        if positions.is_empty() {
            return;
        }
        positions.sort_unstable();
        positions.dedup();

        let cur = (self.editor.cursor.line, self.editor.cursor.col);
        // The next strictly-after (forward) or strictly-before (backward) target,
        // wrapping to the first/last when the cursor is past the last/before the
        // first — neovim's `goto_next`/`goto_prev` wrap behavior.
        let target = if forward {
            positions
                .iter()
                .find(|&&p| p > cur)
                .copied()
                .unwrap_or(positions[0])
        } else {
            positions
                .iter()
                .rev()
                .find(|&&p| p < cur)
                .copied()
                .unwrap_or(positions[positions.len() - 1])
        };

        let (line, byte) = target;
        if let Some(path) = self.editor.buffer().path.clone() {
            self.editor.jump_to(&path, line, byte);
        }
    }

    /// The diagnostics `server` published that **overlap** the 0-based,
    /// end-exclusive buffer range `(start_row, start_col, end_row, end_col)` — the
    /// `context.diagnostics` its code-action request carries, so a quickfix action
    /// offered over a selection is given the very diagnostics that selection covers.
    /// An empty range (a point at the cursor) reads as one byte wide, which is what
    /// makes the cursor case "the diagnostics under the cursor"; a zero-width
    /// *diagnostic* is likewise treated as one byte wide, so it can still be hit.
    ///
    /// Scoped to one server: the request quotes them straight back, so they must be
    /// that server's own — a diagnostic is not portable between servers (its columns
    /// are in its publisher's encoding, its `code`/`data` are that server's handles
    /// on the problem).
    ///
    /// Selection is by *tracked* span, so a selection covers the diagnostics that sit
    /// under it now; what is sent is the **published** range, which is what the
    /// server's own copy of the document is indexed by.
    pub(crate) fn diagnostics_in_range_from(
        &self,
        server: &ServerKey,
        (s_row, s_col, e_row, e_col): (usize, usize, usize, usize),
    ) -> Vec<Diagnostic> {
        let buffer = self.editor.buffer();
        // The rows come from a Lua `opts.range` with no upper bound (unlike the LSP
        // wire side, which `LspPosResolver::pos` clamps). Clamp them to the document
        // — the phantom row is a valid address, anything past it reads as the
        // document end — or `line_start` asserts past the last line and the server
        // thread panics.
        let last_row = buffer.line_count();
        let (s_row, e_row) = (s_row.min(last_row), e_row.min(last_row));
        let lo = buffer.byte_at(s_row, s_col);
        let hi = buffer.byte_at(e_row, e_col).max(lo);
        self.current_diagnostics_merged()
            .into_iter()
            .filter(|t| t.server == Some(server))
            .filter(|t| t.start < hi.max(lo + 1) && lo < t.end.max(t.start + 1))
            .map(|t| t.d.clone())
            .collect()
    }
}

/// A per-frame index from a buffer line to the merged-list positions of the
/// diagnostics *starting* on that line — the keying both [`EditHost::diagnostics_virt_text_for`]
/// and [`EditHost::diagnostics_signs_for`] use. Built once per call instead of
/// re-scanning the whole merged list for every visible row. Each bucket holds the
/// merged-list indices in their original order, so iterating a bucket and folding
/// it with `min_by_key` (which keeps the first element reaching the minimum)
/// reproduces the old `diags.iter().filter(...).min_by_key(...)` winner exactly.
struct DiagStartIndex {
    by_line: HashMap<u32, Vec<usize>>,
}

impl DiagStartIndex {
    fn build(diags: &[TrackedDiagnostic], buf: &Buffer) -> Self {
        let mut by_line: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, t) in diags.iter().enumerate() {
            by_line.entry(t.start_line(buf) as u32).or_default().push(i);
        }
        Self { by_line }
    }

    /// The merged-list indices of the diagnostics starting on `line`, in merged
    /// order (empty when none start there).
    fn on_line(&self, line: u32) -> std::slice::Iter<'_, usize> {
        self.by_line.get(&line).map_or([].iter(), |v| v.iter())
    }
}

/// A per-frame index for the underline surface ([`EditHost::diagnostics_for`]),
/// whose selection is span *intersection* (a diagnostic paints on every buffer
/// row in `[start.line, end.line]`), not just its start line. Single-line
/// diagnostics — the common case — bucket by their one line; the rare genuinely
/// multi-line ones live in a small overflow list scanned per row. Both halves
/// store merged-list indices in original order; [`DiagLineIndex::candidates_for`]
/// merges them back into ascending merged-list order, so the emitted span order
/// per row is identical to the old full-list `filter_map` scan.
struct DiagLineIndex {
    single: HashMap<u32, Vec<usize>>,
    multi: Vec<usize>,
}

impl DiagLineIndex {
    fn build(diags: &[TrackedDiagnostic], buf: &Buffer) -> Self {
        let mut single: HashMap<u32, Vec<usize>> = HashMap::new();
        let mut multi = Vec::new();
        for (i, t) in diags.iter().enumerate() {
            let start = t.start_line(buf);
            if start == buf.byte_to_line(t.end) {
                single.entry(start as u32).or_default().push(i);
            } else {
                multi.push(i);
            }
        }
        Self { single, multi }
    }

    /// The merged-list indices of the diagnostics intersecting buffer `row`, in
    /// ascending (= original merged) order. The original scan emitted spans in
    /// merged order, so the single-line bucket (already ordered) is merged with
    /// the row-covering multi-line entries by a single ordered pass.
    fn candidates_for(&self, row: u32) -> impl Iterator<Item = &usize> {
        // Restrict to multi-line diagnostics whose inclusive line range covers
        // `row`; `diag_row_span` still re-checks, so this is purely a prefilter.
        // Most frames have an empty `multi`, so this collapses to the single
        // bucket's iterator.
        let single = self.single.get(&row).map_or([].iter(), |v| v.iter());
        // No multi-line diagnostics: skip the merge entirely (the common path).
        if self.multi.is_empty() {
            return Either::Left(single);
        }
        // Every multi-line diagnostic is offered as a candidate for this row; the
        // caller's `diag_row_span` does the precise inclusive-range coverage test
        // (returning `None` for rows the range doesn't reach), exactly as the old
        // full-list scan relied on. Both halves are ascending, so the union sorts
        // back into the original merged order.
        let mut merged: Vec<&usize> = single.collect();
        merged.extend(self.multi.iter());
        merged.sort_unstable();
        Either::Right(merged.into_iter())
    }
}

/// A two-arm iterator so [`DiagLineIndex::candidates_for`] can return the cheap
/// borrowed single-bucket iterator on the common (no multi-line) path without
/// allocating, and a merged owned iterator only when multi-line diagnostics
/// exist.
enum Either<L, R> {
    Left(L),
    Right(R),
}

impl<'a, L, R> Iterator for Either<L, R>
where
    L: Iterator<Item = &'a usize>,
    R: Iterator<Item = &'a usize>,
{
    type Item = &'a usize;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Either::Left(l) => l.next(),
            Either::Right(r) => r.next(),
        }
    }
}

/// Format one diagnostic as the panel rows `vim.diagnostic.open_float` shows: a
/// header `E  source: <first message line> [code]` followed by any remaining
/// message lines verbatim. Every line is control-sanitized like the single-line
/// surfaces ([`first_line`]) — the message text is untrusted server output, and
/// the panel paints it.
fn diagnostic_float_lines(d: &Diagnostic) -> Vec<String> {
    let mut msg_lines = d
        .message
        .lines()
        .map(sanitize_control)
        .filter(|l| !l.trim().is_empty());
    let mut header = format!("{}  ", severity_short(severity_code(d.severity)));
    if let Some(src) = d.source.as_deref().filter(|s| !s.is_empty()) {
        header.push_str(&sanitize_control(src));
        header.push_str(": ");
    }
    header.push_str(&msg_lines.next().unwrap_or_default());
    if let Some(code) = diagnostic_code(d) {
        header.push_str(&format!(" [{code}]"));
    }
    let mut out = vec![header];
    out.extend(msg_lines);
    out
}

/// A diagnostic's `code` rendered for the float header (a number stringified, a
/// string sanitized), or `None` when the server attached none.
fn diagnostic_code(d: &Diagnostic) -> Option<String> {
    use bemtvi_lsp::lsp_types::NumberOrString;
    match d.code.as_ref()? {
        NumberOrString::Number(n) => Some(n.to_string()),
        NumberOrString::String(s) => Some(sanitize_control(s)),
    }
}

/// Strip terminal control characters from one line of (untrusted) server text,
/// the per-line half of [`first_line`]'s sanitizing — so a float row carrying a
/// multi-line message can't smuggle an escape sequence to the terminal.
fn sanitize_control(line: &str) -> String {
    line.chars().filter(|c| !c.is_control()).collect()
}
