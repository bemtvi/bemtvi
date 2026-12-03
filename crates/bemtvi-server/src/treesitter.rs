//! Editor-side treesitter projection: query the editor's in-process engine for
//! the current buffer's viewport, memoize the result per `(changedtick,
//! viewport)`, and project cached spans into the redraw `highlights` payload.
//!
//! The parse tree and incremental reparse live **inside** the editor now
//! ([`bemtvi_core::Editor`] owns a `SyntaxEngine`); there is no worker process and
//! no RPC — `editor.highlights()` returns spans correct for the same frame as the
//! edit. This module is just the slim cache + the byte→screen-column projection
//! that the redraw needs.
//!
//! The one place that *does* span frames is a **large file**: the engine bounds each
//! parse to a per-frame deadline, so a file too big to parse in one frame is parsed
//! progressively — [`EditHost::refresh_highlights`] bypasses the memo while the
//! engine reports [`ts_parse_pending`](bemtvi_core::Editor::ts_parse_pending), and the
//! redraw re-arms a short timer to resume on the next frame, until the parse
//! converges and the file colours in. Normal-sized files never take that path.

use crate::redraw::StyleTable;
use crate::EditHost;
use bemtvi_core::{unicode, view::WindowView, BufferId, WinHl};
use rmpv::Value;
use std::collections::HashMap;

/// How long a parked `btv.treesitter.query` waits for its grammar or parse before it
/// rejects. Both normally settle in well under a second; this only bounds a wait that
/// would otherwise never end.
pub(crate) const TS_QUERY_PARK_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// A cached highlight span in buffer coordinates: a byte range within a line.
#[derive(Clone)]
pub(crate) struct ByteSpan {
    start: usize,
    end: usize,
    group: String,
}

/// Per-buffer highlight memo: the spans last fetched from the engine, indexed by
/// absolute buffer line, plus the `(changedtick, first, last)` key they were
/// fetched for. A redraw that changed neither the text nor the viewport re-uses
/// the cache instead of re-running the query. This is all that survives the old
/// async `SyntaxState` — every `pending`/`opened`/coalescing field is gone now
/// that the engine answers synchronously.
#[derive(Default)]
pub(crate) struct SyntaxState {
    /// `(changedtick, first_line, last_line, language)` the cached spans were
    /// computed for, or `None` before the first fetch. The language is part of
    /// the key so a filetype change that leaves the text untouched (`:set
    /// filetype=…`, `btv.bo.filetype` / `btv.bo.ts_highlight`) still invalidates the
    /// memo and re-queries the engine — those don't bump `changedtick`.
    key: Option<(u64, usize, usize, Option<String>)>,
    /// Latest spans from the engine, keyed by absolute buffer line.
    spans: HashMap<usize, Vec<ByteSpan>>,
    /// Absolute buffer lines a line-background capture (`@markup.raw.block`) covers,
    /// from the same engine query as `spans`. Projected by
    /// [`line_bg_for`](crate::EditHost::line_bg_for) into the `line_bg` layer so a
    /// markdown fenced code block reads as a solid region under the per-token syntax
    /// the winner-takes-cell merge otherwise paints over its background.
    pub(crate) block_bg_lines: std::collections::HashSet<usize>,
}

impl EditHost {
    /// Refresh the highlight memo for **every visible buffer** from the editor's
    /// engine, if its content or viewport changed since the last fetch. Called from
    /// [`EditHost::redraw`] just before projecting, so the spans painted this frame
    /// reflect the keypress that triggered it.
    ///
    /// Every window in the frame is serviced — not only the focused one — so a
    /// grabbing float (or any unfocused split) never leaves the buffer behind it
    /// dark. When a buffer is shown in two windows its query range is the union of
    /// both viewports, so one fetch serves both.
    pub(crate) fn refresh_highlights(&mut self, windows: &[WindowView]) {
        // Forget memos for buffers the editor has since deleted.
        self.reap_closed_buffers();

        // Union the line range each visible window needs onto its buffer. Each window
        // overscans a screen above and below its own viewport, so the lines a scroll
        // reveals are already cached and colored — no white flash during the
        // smooth-scroll animation (whose band spans up to ~2 screens).
        let mut ranges: HashMap<BufferId, (usize, usize)> = HashMap::new();
        for win in windows {
            let Some(line_count) = self.editor.line_count_of(win.buffer) else {
                continue;
            };
            let height = win.rect.height.saturating_sub(1); // minus the status row
            let top = self.editor.window_top(win.id);
            let first = top.saturating_sub(height).min(line_count);
            let last = (top + 2 * height).min(line_count);
            ranges
                .entry(win.buffer)
                .and_modify(|(f, l)| {
                    *f = (*f).min(first);
                    *l = (*l).max(last);
                })
                .or_insert((first, last));
        }

        for (buffer, (first, last)) in ranges {
            self.refresh_buffer_highlights(buffer, first, last);
        }
    }

    /// Refresh one buffer's highlight memo for the absolute line range `first..last`,
    /// re-querying the engine only on a memo miss (its content, the range, or its
    /// language changed since the last fetch).
    /// Answer one `btv.treesitter.highlight`: highlight `text` as `lang` and settle the
    /// promise with the spans — unless the grammar of that language or of one it injects
    /// is still loading, in which case the ask is parked and re-run when it lands
    /// ([`run_parked_ts_highlights`](Self::run_parked_ts_highlights)). A promise settles
    /// once, so settling now would leave out those spans for good, reading as "this text
    /// has no such highlights" rather than "not yet".
    pub(crate) fn settle_ts_highlight(
        &mut self,
        lang: String,
        text: String,
        nlines: usize,
        cb_id: u64,
    ) {
        let (spans, line_bg) = self.resolved_preview_highlights(&lang, &text, 0, nlines);
        let waiting = self.editor.ts_language_pending(&lang)
            || self
                .editor
                .ts_preview_injected_languages()
                .iter()
                .any(|injected| self.editor.ts_language_pending(injected));
        if waiting {
            self.parked_ts_highlights.push((lang, text, nlines, cb_id));
            // The highlight may have just asked for the grammar. Whatever runs this next
            // needn't be a frame: a parked ask re-runs off a load that paints nothing.
            self.dispatch_grammar_requests();
            return;
        }
        let spans = spans
            .into_iter()
            .map(|s| (s.line, s.start_byte, s.end_byte, s.group))
            .collect();
        if let Err(e) = self.lua.run_callback(
            cb_id,
            false,
            bemtvi_lua::CallbackArgs::TsHighlight { spans, line_bg },
        ) {
            self.editor
                .echo(format!("E: btv.treesitter.highlight callback: {e}"));
        }
        // What the promise goes on to is queued by that call, past where this pass of the
        // effects took its queue, or with no pass to come at all (off a grammar load).
        // Taken now, or the settle after this finds nothing to do, and it waits for input.
        self.apply_lua_effects();
    }

    /// Whether a parked `btv.treesitter.query` is waiting on an unfinished parse
    /// (rather than on a grammar load, which has its own wake).
    pub(crate) fn has_query_parked_on_parse(&self) -> bool {
        self.parked_ts_queries
            .iter()
            .any(|ask| self.editor.ts_parse_pending(ask.buf))
    }

    /// Re-run the `btv.treesitter.highlight` asks parked on a grammar that has now
    /// landed. One that is *still* pending (a different language) parks again.
    fn run_parked_ts_highlights(&mut self) {
        for (lang, text, nlines, cb_id) in std::mem::take(&mut self.parked_ts_highlights) {
            self.settle_ts_highlight(lang, text, nlines, cb_id);
        }
    }

    /// Hand every grammar the engine asked for to the host, to load off the editor
    /// thread. Called once a frame (from [`redraw`](crate::EditHost::redraw), after the
    /// highlight refresh), which is after everything that can ask: a buffer's own
    /// language, the languages it injects, a fold or an indent query.
    ///
    /// Fire-and-forget — the loaded grammar returns on the run loop's grammar arm
    /// ([`on_grammars_loaded`](Self::on_grammars_loaded)). The engine records each
    /// request as `Slot::Loading`, so a language is asked for once, not once a frame.
    pub(crate) fn dispatch_grammar_requests(&mut self) {
        for request in self.editor.take_ts_grammar_requests() {
            self.fx.ts_load_grammar(request);
        }
    }

    /// Coalesce a burst of finished grammar loads: install each into the engine (which
    /// re-opens the buffers that were waiting on it), then settle + repaint.
    pub(crate) fn on_grammars_loaded(
        &mut self,
        first: crate::GrammarOutcome,
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::GrammarOutcome>,
    ) {
        let mut changed = self.install_grammar(first);
        while let Ok(outcome) = rx.try_recv() {
            changed |= self.install_grammar(outcome);
        }
        // A load that found no parser installed leaves the frame exactly as it was, and
        // repainting for it is not free — every decoration provider is re-dispatched.
        if changed {
            self.settle_events(true);
        } else {
            // Nothing to paint, but a parked ask may have settled, and what it goes on to
            // runs here. `settle_events` repaints only if there was some.
            self.settle_events(false);
        }
    }

    /// Install one finished load. The server's highlight memo is keyed on
    /// `(changedtick, viewport)` — neither changes when a grammar lands — so it is
    /// dropped here for the same reason `:TSInstall` drops it: otherwise a buffer
    /// opened before its grammar was ready stays plain until the next edit or scroll.
    fn install_grammar(&mut self, outcome: crate::GrammarOutcome) -> bool {
        let (lang, loaded) = outcome;
        let installed = self.editor.install_ts_grammar(&lang, loaded);
        // Decor providers whose query found this grammar loading get re-dispatched
        // with the real answer (matches, or "no grammar") on the settle that follows.
        for buf in std::mem::take(&mut self.decor_query_grammar_wait) {
            self.editor
                .invalidate_decor(bemtvi_core::DecorScope::Buffer(buf));
        }
        if !installed {
            // `Missing` — no parser installed. The engine still replaced its
            // `Loading` slot with a terminal `NotInstalled` verdict, so the settle's
            // re-check resolves a parked `btv.treesitter.highlight` ask (empty spans)
            // instead of parking it forever — the promise must not hang the whole
            // session because no other grammar ever lands.
            self.run_parked_ts_highlights();
            self.run_parked_ts_queries();
            return false;
        }
        self.syntax_states.clear();
        // The one-shot surfaces: each was painted once, while this grammar was still
        // loading, and nothing re-derives them from a frame. The picker preview keeps
        // its lines and re-highlights them; a parked `btv.treesitter.highlight` runs
        // now and settles its promise. (The doc floats are repainted by the editor, in
        // `install_ts_grammar` — their styling lives in core.)
        self.rehighlight_preview();
        self.run_parked_ts_highlights();
        self.run_parked_ts_queries();
        true
    }

    fn refresh_buffer_highlights(&mut self, buffer: BufferId, first: usize, last: usize) {
        // Buffer-open half of the query bridge: resolve this language's runtimepath
        // queries (`queries/` + `after/queries`, `;; extends`) onto the engine once,
        // before its first highlight. Guarded per-language, so it's a cheap no-op on
        // every later frame.
        if let Some(lang) = self.editor.ts_language_for(buffer) {
            self.resolve_runtimepath_queries(&lang);
        }
        let Some(changedtick) = self.editor.changedtick_of(buffer) else {
            return;
        };
        let key = (
            changedtick,
            first,
            last,
            self.editor.ts_language_for(buffer),
        );

        // While a large file's parse is still in flight, bypass the memo every frame:
        // the re-query below resumes the parse one budget further and picks up the
        // spans the growing tree now exposes. A memo hit here (the key is unchanged —
        // same text, same viewport) would freeze the buffer half-parsed and dark. Once
        // the parse converges `parse_pending` goes false and the memo takes over again.
        let pending = self.editor.ts_parse_pending(buffer);

        // Memo hit: the spans are already current for this content + viewport.
        if !pending && self.syntax_states.get(&buffer).and_then(|s| s.key.as_ref()) == Some(&key) {
            return;
        }

        // Defer a highlightable buffer's *first* query off this (first-paint) frame.
        // That query is where the language's grammar is dlopen'd and every `.scm`
        // is compiled (tens of ms for Python) plus the whole buffer is parsed —
        // running it here blocks first paint, so the file visibly stalls before it
        // appears. Skip once: the buffer paints instantly as plain text this frame,
        // we record it, and arm the parse-resume timer to wake us right back. Next
        // frame the buffer is in the set, so we fall through and run the real query —
        // grammar-load + parse now happen *after* first paint, and the colour fills
        // in a few ms later (the Sublime "paint now, highlight after" model). Only
        // buffers that actually have a grammar defer; a no-grammar buffer (plain
        // text) has nothing to skip and paints as before.
        if key.3.is_some() && self.first_highlight_deferred.insert(buffer) {
            self.fx
                .loop_command(crate::evloop::LoopCommand::TimerStart {
                    id: crate::PARSE_RESUME_TIMER_ID,
                    delay: crate::PARSE_RESUME_DELAY,
                    repeat: std::time::Duration::ZERO,
                });
            return;
        }

        // Miss: re-query the engine (this also drains the buffer's edit journal
        // into the engine and reparses incrementally) and re-index by line.
        let mut spans = self.editor.highlights(buffer, first, last);
        // The buffer's *injected* languages exist only once that query has built the
        // child layers, so — unlike its own filetype above — they resolve here. A
        // newly installed overlay changes what its layer paints (and, for an
        // `injections` overlay, which deeper layers there are), so re-query rather
        // than leave this frame painted from the un-overlaid queries. Terminates: a
        // round only repeats when it added to `resolved_ts_langs`, which only shrinks for a
        // `set_query` clear, never within a frame.
        loop {
            let injected = self.editor.ts_injected_languages(buffer);
            if !self.resolve_injected_queries(injected) {
                break;
            }
            spans = self.editor.highlights(buffer, first, last);
        }
        // Read the line-background lines this same query produced (markdown fenced
        // code blocks) — the engine stashed them during `highlights` above.
        let block_bg_lines = self
            .editor
            .line_background_lines(buffer)
            .into_iter()
            .collect();
        let mut by_line: HashMap<usize, Vec<ByteSpan>> = HashMap::new();
        for s in spans {
            by_line.entry(s.line).or_default().push(ByteSpan {
                start: s.start_byte,
                end: s.end_byte,
                group: s.group,
            });
        }
        let state = self.syntax_states.entry(buffer).or_default();
        state.key = Some(key);
        state.spans = by_line;
        state.block_bg_lines = block_bg_lines;
    }

    /// Resolve a language's runtimepath treesitter queries once and push them to
    /// the engine — the buffer-open half of the query-resolution bridge (ADR 0001,
    /// bridge #4). For each engine query (`highlights` / `indents` / `injections`),
    /// [`collect_query_parts`](Self::collect_query_parts) gathers the engine's
    /// bundled base, every runtimepath `queries/<lang>/<name>.scm` and
    /// `after/queries/<lang>/<name>.scm`, **and** — following `; inherits:`
    /// modelines — the same for each inherited language, then installs the
    /// concatenation via
    /// [`set_resolved_ts_query`](bemtvi_core::Editor::set_resolved_ts_query) (which
    /// keeps it only when it differs from the base — a no-op for an uncustomized
    /// language).
    ///
    /// This is what lets a config `queries/ecma/injections.scm` reach `javascript`
    /// (whose bundled `injections.scm` is just `; inherits: ecma,jsx`), and what
    /// merges `after/queries` `;; extends` overlays. Modeline comments (`;; extends`
    /// / `; inherits:`) are valid query comments, so they concatenate harmlessly.
    /// The full neovim precedence (exact replace-vs-extend ordering across the
    /// runtimepath) is approximated by pure additive concatenation — enough for the
    /// overlay and inherits cases configs actually ship. Guarded by
    /// `resolved_ts_langs` so resolution runs at most once per language, not per
    /// frame.
    ///
    /// Returns whether an override was actually installed — the signal a caller
    /// needs to re-run a query it has already computed, since those spans were
    /// painted with the un-overlaid queries. `false` both for a language already
    /// resolved and for one with nothing on the runtimepath (the common case).
    fn resolve_runtimepath_queries(&mut self, lang: &str) -> bool {
        if !self.resolved_ts_langs.insert(lang.to_string()) {
            return false; // already resolved this language
        }
        let rtp = self.lua.runtimepath().to_vec();
        let mut applied = false;
        for name in bemtvi_core::ENGINE_QUERY_NAMES {
            if self
                .explicit_ts_queries
                .contains(&(lang.to_string(), name.to_string()))
            {
                continue;
            }
            let parts = self.collect_query_parts(lang, name, &rtp);
            if parts.is_empty() {
                continue;
            }
            let merged = parts.join("\n");
            // Skip the install when the resolved text is just the engine's own base
            // (no inherits/overlay added anything) — the engine would no-op anyway,
            // but this also keeps the memo intact for the common uncustomized case.
            if self.editor.ts_base_query(lang, name).as_deref() == Some(merged.as_str()) {
                continue;
            }
            self.editor.set_resolved_ts_query(lang, name, Some(merged));
            applied = true;
        }
        // A new overlay changes what the engine paints / which layers it injects, so
        // drop the highlight memo: open buffers of this language re-query next frame.
        if applied {
            self.syntax_states.clear();
        }
        applied
    }

    /// Resolve the runtimepath queries of every language in `langs`, reporting
    /// whether any of them installed an override.
    ///
    /// The counterpart to resolving a buffer's *own* filetype: a language reaches the
    /// engine as an **injected** layer too, and until this existed only a language
    /// that was some buffer's filetype ever got its `after/queries` overlay. So a
    /// config customizing `after/queries/typescript/highlights.scm` saw it applied in
    /// a `.ts` buffer but not in the typescript inside a `.vue` file — the same
    /// grammar, painted two different ways depending on how it was reached.
    fn resolve_injected_queries(&mut self, langs: Vec<String>) -> bool {
        let mut applied = false;
        for lang in langs {
            applied |= self.resolve_runtimepath_queries(&lang);
        }
        applied
    }

    /// A stateless highlight of `text` as `lang` with the runtimepath queries of
    /// `lang` **and** everything it injects resolved first — what the picker preview,
    /// an LSP doc float and `btv.treesitter.highlight` paint through.
    ///
    /// The buffer path resolves its language in
    /// [`refresh_buffer_highlights`](Self::refresh_buffer_highlights); these surfaces
    /// have no buffer, so a language they are the first to touch would otherwise
    /// reach the engine with none of its overlays. Returns the spans and the
    /// full-line-background lines, exactly as
    /// [`preview_highlights_bg`](bemtvi_core::Editor::preview_highlights_bg) does.
    pub(crate) fn resolved_preview_highlights(
        &mut self,
        lang: &str,
        text: &str,
        first: usize,
        last: usize,
    ) -> (Vec<bemtvi_core::Span>, Vec<usize>) {
        self.resolve_runtimepath_queries(lang);
        let mut out = self.editor.preview_highlights_bg(lang, text, first, last);
        // Same shape as the buffer path: the injected languages are only knowable
        // once the parse has run, so resolve them and repaint. Terminates because a
        // round only repeats when it added to `resolved_ts_langs`, which only shrinks for a
        // `set_query` clear, never within a frame.
        loop {
            let injected = self.editor.ts_preview_injected_languages();
            if !self.resolve_injected_queries(injected) {
                break;
            }
            out = self.editor.preview_highlights_bg(lang, text, first, last);
        }
        out
    }

    /// Gather the query texts for `(lang, name)` in merge order — the language's
    /// bundled base plus every runtimepath `queries/` / `after/queries/` file, for
    /// this language *and* each language it inherits.
    ///
    /// A runtimepath file's relationship to the bundled one is decided by its
    /// modeline, upstream's rule: a file carrying `;; extends` is **added**, and a
    /// file without one **replaces** its language's bundled query outright (the
    /// first such file in runtimepath order wins; a later one is dropped, exactly as
    /// neovim drops it). Without that, a drop-in `queries/rust/highlights.scm` could
    /// only ever add to the shipped query — a config could never remove a pattern or
    /// redefine the set as a whole.
    ///
    /// Replacing one link means rebuilding the chain from its links, so that path
    /// composes from the *raw* per-language bases
    /// ([`ts_base_query_raw`](bemtvi_core::Editor::ts_base_query_raw)) rather than the
    /// engine's already-merged one. With nothing on the runtimepath at all, the
    /// engine's own base is returned byte-for-byte, so `set_query_overlay` recognizes
    /// it and an uncustomized language stays on the plain disk-read path.
    ///
    /// Extensions land after every base — including the bases of inherited languages
    /// — so an `after/queries` customization is the later write and wins a tie
    /// against what it customizes. (Upstream interleaves them per language, which
    /// lets a *bundled* pattern of the outer language beat a user's extension of an
    /// inherited one; that is not what someone writing an `after/` file means.)
    fn collect_query_parts(
        &self,
        lang: &str,
        name: &str,
        rtp: &[std::path::PathBuf],
    ) -> Vec<String> {
        // The languages to sweep: bundled ancestors first, this language last.
        // `pending` grows if a runtimepath file declares an inherit of its own.
        let mut pending = self.editor.ts_query_inherits(lang, name);
        pending.push(lang.to_string());
        let mut seen: std::collections::HashSet<String> = pending.iter().cloned().collect();

        // Per language, in chain order: the file that replaces its bundled query (if
        // any) and the files that extend it.
        let mut replacements: Vec<(String, Option<String>)> = Vec::new();
        let mut extensions: Vec<String> = Vec::new();
        let mut i = 0;
        while i < pending.len() {
            let l = pending[i].clone();
            i += 1;
            let mut replacement: Option<String> = None;
            for sub in ["queries", "after/queries"] {
                for dir in rtp {
                    let path = dir.join(sub).join(&l).join(format!("{name}.scm"));
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    for extra in bemtvi_core::parse_query_inherits(&text) {
                        if seen.insert(extra.clone()) {
                            pending.push(extra);
                        }
                    }
                    if bemtvi_core::query_extends(&text) {
                        extensions.push(text);
                    } else if replacement.is_none() {
                        replacement = Some(text); // the first one is the base
                    }
                }
            }
            replacements.push((l, replacement));
        }

        // Nothing on the runtimepath for this language or anything it inherits: hand
        // back the engine's own base unchanged, so the overlay is recognized as a
        // no-op and the buffer stays on the disk-read path.
        if extensions.is_empty() && replacements.iter().all(|(_, r)| r.is_none()) {
            return self.editor.ts_base_query(lang, name).into_iter().collect();
        }

        let mut parts: Vec<String> = Vec::new();
        for (l, replacement) in replacements {
            match replacement {
                Some(text) => parts.push(text),
                // Not replaced: this language contributes its own bundled query —
                // the raw single file, since the chain is being rebuilt link by link.
                None => parts.extend(self.editor.ts_base_query_raw(&l, name)),
            }
        }
        parts.extend(extensions);
        parts
    }

    /// Drop the highlight memo of every buffer the editor no longer has open
    /// (deleted via `:bdelete`). The engine's own parse state for those buffers
    /// is forgotten by the editor at deletion time.
    pub(crate) fn reap_closed_buffers(&mut self) {
        let live = self.editor.buffer_ids();
        self.syntax_states.retain(|id, _| live.contains(id));
        // A recycled buffer id must be able to defer its first highlight afresh.
        self.first_highlight_deferred.retain(|id| live.contains(id));
    }

    /// Build a per-row `highlights` payload from a row→buffer-line mapping
    /// (`numbers`, 1-based, `None` for filler): each row's cached byte spans
    /// converted to **screen columns** (tab- and wide-char aware, like the
    /// selection), as `[start_col, end_col, group, style_id]`. `style_id` indexes
    /// into the per-frame `styles` palette when the span's capture resolves
    /// through the registry; it is `Nil` otherwise, so the client falls back to
    /// its built-in theme for that group. Used for both the static viewport and
    /// the scroll-animation band (which share `styles`).
    pub(crate) fn highlights_for(
        &self,
        buffer: BufferId,
        winhl: &WinHl,
        segs: &[crate::redraw::RowSeg],
        list: Option<crate::extmarks::ListPaint>,
        styles: &mut StyleTable,
    ) -> Value {
        // A terminal buffer's "syntax" is its vt100 grid colors, not treesitter:
        // project the per-cell fg/bg/attrs into the same span shape and skip the
        // tree query entirely (the buffer has no grammar anyway). Terminals never
        // wrap, so the segment clip is the identity — pass the row→line mapping.
        let numbers: Vec<Option<usize>> = segs.iter().map(|s| s.line).collect();
        if let Some(term) = self.terminal_highlights(buffer, &numbers, styles) {
            return term;
        }
        // Spans for this window's buffer (absent until its first refresh, or for
        // a buffer with no grammar). Two windows onto the same buffer share one
        // `SyntaxState`, each slicing its own rows.
        let spans_by_line = self.syntax_states.get(&buffer).map(|state| &state.spans);
        let buf = self.editor.buffer_of(buffer);
        // The extmark lookup structure for this frame, built once rather than
        // re-scanning every mark on each of the rows below (see `HlMarkIndex`).
        let mark_index = buf.map(|b| crate::extmarks::HlMarkIndex::build(b, segs));
        // Long lines copied once for this pass's rows (see `RowSeg::text_in`).
        let mut line_text = crate::redraw::LineTextCache::default();
        let rows = segs
            .iter()
            .map(|seg| {
                let Some(n) = seg.line else {
                    return Value::Array(Vec::new());
                };
                let line_idx = n - 1;
                let Some(b) = buf else {
                    return Value::Array(Vec::new());
                };
                let ts_spans = spans_by_line.and_then(|m| m.get(&line_idx));
                let tab = b.options.effective_tabstop();
                // Only the head of the line this row can paint: everything past it is
                // off screen, and walking a huge line here for every row every frame
                // is what froze the editor on a minified file.
                // Read before the row borrows the line cache for its text.
                let trail = list.map(|_| line_text.trailing_blank_start(b, line_idx));
                let Some(row_text) = seg.text_in(b, tab, &mut line_text) else {
                    return Value::Array(Vec::new());
                };
                // Spans starting past a cut head can't reach the screen.
                let limit = if row_text.clipped() {
                    row_text.text.len()
                } else {
                    usize::MAX
                };
                let text = row_text.text;
                let ts_len = ts_spans.map_or(0, |s| s.len()) as u32;

                // Unprintable control chars are shown as `^X` / `<xx>` tokens
                // (see `unicode::display_line`, applied to the wire text in
                // `lines_value`); overlay `SpecialKey` on those cells so the
                // substitution is visibly distinct from real text. Forces the
                // merge path even with no other highlight source.
                // From the row's own start: positions before it are clipped away.
                let control = unicode::unprintable_positions_from(&text, seg.start_byte);
                // The `'list'` glyphs core drew in place of tabs / blanks (`Whitespace`)
                // and past the line's end (`eol`, `NonText`). Like the control chars,
                // they force the merge path.
                let clipped = limit != usize::MAX;
                // The `'showbreak'` marker of a continuation row is drawn by core too,
                // and `NonText` like the `eol` cell.
                let eol: Vec<Value> = list
                    .and_then(|l| crate::extmarks::list_eol_span(seg, &text, clipped, tab, l.lcs))
                    .into_iter()
                    .chain(seg.marker)
                    .map(|span| crate::extmarks::list_eol_value(self, span, winhl, styles))
                    .collect();
                let list = match list {
                    Some(l) => crate::extmarks::list_intervals(
                        line_idx,
                        &text,
                        clipped,
                        tab,
                        l,
                        seg,
                        trail.unwrap_or(0),
                    ),
                    None => Vec::new(),
                };

                // LSP semantic tokens (ADR 0001 bridge #2): a third highlight
                // source at SEMANTIC_HL_PRIORITY, between treesitter and extmarks.
                // Built before the extmark scan so its count offsets the extmark
                // orders, keeping the source layering deterministic.
                let sem = self.semantic_intervals(buffer, line_idx, ts_len, limit);

                // Fast path: no extmarks *and* no semantic tokens on this line ⇒
                // emit the (already non-overlapping) treesitter spans verbatim,
                // byte-identical to the pre-extmark projection.
                let ext = match &mark_index {
                    Some(index) => self.extmark_intervals(
                        index,
                        b.line_start(line_idx),
                        text.len(),
                        // treesitter spans take orders [0, n); semantic + extmarks above.
                        ts_len + sem.len() as u32,
                    ),
                    None => Vec::new(),
                };
                // A line background above a span's priority shows through its cells.
                let line_bg = self.line_bg_priority(b, winhl, line_idx);
                if ext.is_empty() && sem.is_empty() && control.is_empty() && list.is_empty() {
                    let Some(spans) = ts_spans else {
                        return Value::Array(eol);
                    };
                    let mut vc =
                        unicode::LineVirtcol::from_seg(&text, tab, seg.start_byte, seg.start);
                    let mut row: Vec<Value> = spans
                        .iter()
                        .filter(|s| s.start < limit)
                        .filter_map(|s| {
                            // Clip each full-line span to this row's wrap segment and
                            // rebase to row-local columns (so a wrapped continuation
                            // row paints only its slice, at the right column).
                            let (start, end) = seg.clip(vc.at(s.start), vc.at(s.end))?;
                            let resolved = crate::extmarks::under_line_bg(
                                self.resolve_capture_winhl(winhl, &s.group),
                                bemtvi_core::TS_HL_PRIORITY,
                                line_bg,
                            );
                            let style_id = match resolved {
                                Some(style) => Value::from(styles.intern(style) as u64),
                                None => Value::Nil,
                            };
                            Some(Value::Array(vec![
                                Value::from(start as u64),
                                Value::from(end as u64),
                                Value::from(s.group.as_str()),
                                style_id,
                            ]))
                        })
                        .collect();
                    row.extend(eol);
                    return Value::Array(row);
                }

                // Merge path: treesitter spans (priority TS_HL_PRIORITY), semantic
                // tokens (SEMANTIC_HL_PRIORITY), and the line's extmarks
                // (DEFAULT_PRIORITY), resolved into non-overlapping winning segments.
                let mut intervals = Vec::new();
                if let Some(spans) = ts_spans {
                    for (i, s) in spans.iter().enumerate() {
                        if s.start >= limit {
                            continue;
                        }
                        intervals.push(crate::extmarks::HlInterval {
                            start: s.start,
                            end: s.end,
                            group: s.group.as_str(),
                            priority: bemtvi_core::TS_HL_PRIORITY,
                            order: i as u32,
                            capture: true,
                        });
                    }
                }
                intervals.extend(sem);
                intervals.extend(ext);
                // The control-char overlay wins over every other source (it isn't
                // real content), so it paints at the top priority.
                for &(sb, eb) in &control {
                    intervals.push(crate::extmarks::HlInterval {
                        start: sb,
                        end: eb,
                        group: "SpecialKey",
                        priority: bemtvi_core::SPECIAL_KEY_PRIORITY,
                        order: 0,
                        capture: false,
                    });
                }
                intervals.extend(list);
                let mut vc = unicode::LineVirtcol::from_seg(&text, tab, seg.start_byte, seg.start);
                // What ends before this row starts can't paint it; on a row deep inside a
                // huge line that is nearly every span, and merging them for every row cost
                // the line once per row.
                intervals.retain(|iv| iv.end > seg.start_byte);
                let mut row: Vec<Value> = crate::extmarks::merge_intervals(&intervals)
                    .into_iter()
                    .filter_map(|(sb, eb, group, capture, priority)| {
                        // Clip the merged span to this row's wrap segment, rebased.
                        let (start, end) = seg.clip(vc.at(sb), vc.at(eb))?;
                        let resolved = if capture {
                            self.resolve_capture_winhl(winhl, group)
                        } else {
                            self.resolve_winhl(winhl, group)
                        };
                        let resolved = crate::extmarks::under_line_bg(resolved, priority, line_bg);
                        let style_id = match resolved {
                            Some(style) => Value::from(styles.intern(style) as u64),
                            None => Value::Nil,
                        };
                        Some(Value::Array(vec![
                            Value::from(start as u64),
                            Value::from(end as u64),
                            Value::from(group),
                            style_id,
                        ]))
                    })
                    .collect();
                row.extend(eol);
                Value::Array(row)
            })
            .collect();
        Value::Array(rows)
    }
}
