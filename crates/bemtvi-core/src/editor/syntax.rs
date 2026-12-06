//! The treesitter engine bridge (synchronous highlights) and the indentation
//! helpers (`autoindent`, `:set` shiftwidth).

use super::*;
use crate::syntax::{IndentParams, OpenOutcome, Span, SyntaxEngine};

/// The widest indent (in columns) a `btv.indent.expr` verdict may ask for.
const MAX_INDENT_EXPR_WIDTH: i64 = 10_000;

/// Whitespace that advances the virtual column from `start` to `target`
/// (`target >= start`), the fill an inserted `<Tab>` lays down. With `expandtab`
/// it is all spaces; otherwise real tabs that jump to each `tabstop` boundary,
/// then spaces for any remainder past the last boundary — vim's tab/space mix.
pub(crate) fn fill_indent(start: usize, target: usize, tabstop: usize, expandtab: bool) -> String {
    if expandtab {
        return " ".repeat(target - start);
    }
    let mut s = String::new();
    let mut col = start;
    loop {
        let next_tab = col - (col % tabstop) + tabstop;
        if next_tab <= target {
            s.push('\t');
            col = next_tab;
        } else {
            break;
        }
    }
    s.push_str(&" ".repeat(target - col));
    s
}

/// Visual-column width of `line`'s leading whitespace: spaces count one cell, a
/// tab advances to the next `tabstop` boundary. The inverse of [`fill_indent`],
/// used to read a line's existing indent depth for copy-previous autoindent.
pub(crate) fn indent_width(line: &str, tabstop: usize) -> usize {
    let mut col = 0;
    for b in line.bytes() {
        match b {
            b' ' => col += 1,
            b'\t' => col = col - (col % tabstop) + tabstop,
            _ => break,
        }
    }
    col
}

impl Editor {
    /// Install the in-process syntax backend. The server constructs the concrete
    /// `bemtvi-ts` engine at startup and hands it over; a bare-core test leaves it
    /// `None` and simply has no highlighting / treesitter indentation.
    pub fn set_syntax_engine(&mut self, engine: Box<dyn SyntaxEngine>) {
        self.syntax = Some(engine);
    }

    /// Bring the engine's parse state for `buf` up to date before a query: open
    /// it (first sync, or the path's language changed) from full text, otherwise
    /// drain the buffer's edit journal and reparse incrementally. A buffer whose
    /// path has no known grammar is left alone (the query returns nothing).
    ///
    /// Accesses `syntax` / `buffers` / `syntax_opened` as disjoint fields so the
    /// engine's `&mut` never collides with the buffer borrow it reads text from.
    fn sync_syntax_engine(&mut self, buf: BufferId) {
        // The language the engine highlights this buffer as, or `None` when there
        // is nothing to parse (no grammar for the path, or `ts_highlight` off).
        let Some(language) = self.ts_language_for(buf) else {
            return;
        };
        let Some(engine) = self.syntax.as_mut() else {
            return;
        };
        let Some(open_buf) = self.buffers.map.get_mut(&buf) else {
            return;
        };
        let buffer = &mut open_buf.buffer;

        // Capture a load failure to echo *after* the engine/buffer field borrows
        // end (so the `&mut self` echo doesn't collide with them).
        let mut load_failure: Option<String> = None;

        // A fresh buffer, or one whose language changed (`:w other.ext` to a new
        // extension), needs a full open; its stale journal is superseded.
        if self.syntax_opened.get(&buf).map(String::as_str) != Some(language.as_str()) {
            let _ = buffer.take_edits();
            if let OpenOutcome::LoadFailed(reason) =
                engine.open(buf, &language, &buffer.text.to_string())
            {
                load_failure = Some(reason);
            }
            self.syntax_opened.insert(buf, language.clone());
        } else {
            // Already open in this language: feed it just what changed. A
            // whole-rope replacement (undo/redo, reload) re-opens; ordinary deltas
            // reparse incrementally.
            let batch = buffer.take_edits();
            if !batch.is_empty() {
                if batch.resync {
                    engine.open(buf, &language, &buffer.text.to_string());
                } else {
                    engine.edit(buf, &batch.edits);
                }
            }
        }

        // A grammar that is *installed but broken* (bad ABI, unparseable query) is
        // worth surfacing — once per language, so opening many files of it doesn't
        // spam. A *missing* grammar yields `OpenOutcome::Ok` and stays silent:
        // highlighting is best-effort, not a missing feature.
        if let Some(reason) = load_failure {
            if self.syntax_failed.insert(language.clone()) {
                self.echo(format!(
                    "treesitter: grammar '{language}' failed to load: {reason}"
                ));
            }
        }
    }

    /// Re-resolve the grammar for `lang` after it was just installed
    /// (`:TSInstall`). Evicts the engine's cached load verdict (so a prior "not
    /// installed" becomes a fresh load), clears any one-shot load-failure latch,
    /// and drops the per-buffer "opened in this language" markers so the next
    /// highlight/indent sync re-opens each affected buffer against the new parser.
    pub fn reload_ts_language(&mut self, lang: &str) {
        if let Some(engine) = self.syntax.as_mut() {
            engine.reload_grammar(lang);
        }
        self.syntax_failed.remove(lang);
        self.syntax_opened
            .retain(|_buf, opened| opened.as_str() != lang);
        // A provider that asked this language's parse tree and was told there is no
        // grammar has nothing to wait for, so nothing re-runs it — but there may be one
        // now. Re-run the providers of every buffer in this language.
        let bufs: Vec<BufferId> = self
            .buffers
            .map
            .keys()
            .copied()
            .filter(|b| self.ts_language_for(*b).as_deref() == Some(lang))
            .collect();
        for buf in bufs {
            self.invalidate_decor(crate::editor::DecorScope::Buffer(buf));
        }
    }

    /// The buffer's **filetype** — the *language* noun, independent of whether
    /// treesitter paints. An explicit override (`btv.bo.filetype` / `:set ft` /
    /// `:setf`) wins; otherwise the path decides (its filename, then a path pattern,
    /// then its extension), and failing that the buffer's own `#!` line. `None` when
    /// the filetype is explicitly empty or nothing claims the buffer. This is what
    /// LSP / indent / the statusline key off, even with highlighting disabled.
    ///
    /// Detection is a *derive*, not a one-shot set at read time: renaming a buffer or
    /// giving it a shebang retypes it immediately, and a buffer that never went
    /// through a read chain (a picker preview, a freshly-minted scratch) is typed the
    /// same way as one that did. The shebang read is the last resort precisely so
    /// this stays cheap — only a path no rule claims pays for a single line read.
    pub fn buffer_filetype(&self, buf: BufferId) -> Option<String> {
        match self.ts_filetype.get(&buf) {
            Some(ft) if ft.is_empty() => None, // explicit "no filetype"
            Some(ft) => Some(ft.clone()),
            None => {
                let buffer = self.buffer_of(buf)?;
                if let Some(ft) = language_of_path(buffer.path.as_deref()) {
                    return Some(ft.to_string());
                }
                // A shebang is read from the line's head (a kernel reads a few
                // hundred bytes of it), never a huge first line copied out whole on
                // every call.
                shebang_filetype(&buffer.line_head(0, 1024)).map(str::to_string)
            }
        }
    }

    /// Whether treesitter highlighting is enabled for `buf` — the *whether* noun.
    /// Defaults on; `ts_highlight = false` (or the `stop` verb) turns it off
    /// without touching the filetype.
    pub fn ts_highlight_enabled(&self, buf: BufferId) -> bool {
        self.ts_enabled.get(&buf).copied().unwrap_or(true)
    }

    /// The language the engine actually highlights `buf` as: the [filetype]
    /// [`Self::buffer_filetype`], **gated** by the [enable]
    /// [`Self::ts_highlight_enabled`] flag. `None` when highlighting is off or no
    /// language resolves — the engine treats both identically (nothing to paint).
    /// The server reads this on the async side to know which language's queries to
    /// resolve before the buffer's first highlight.
    pub fn ts_language_for(&self, buf: BufferId) -> Option<String> {
        if !self.ts_highlight_enabled(buf) {
            return None;
        }
        self.buffer_filetype(buf)
    }

    /// Set `buf`'s explicit filetype (the language noun). `""` means "no
    /// filetype". Drops stale parse state so the next sync re-opens against the
    /// new language (or, if it now resolves to nothing, paints nothing).
    pub fn set_filetype(&mut self, buf: BufferId, ft: &str) {
        // The filetype is a `bo` mirror row — see `bump_options_generation`.
        self.bump_options_generation();
        let before = self.decor_syntax_inputs(buf);
        self.ts_filetype.insert(buf, ft.to_string());
        self.refresh_syntax(buf);
        self.invalidate_decor_if_changed(buf, before);
    }

    /// Reset `buf` to its extension-derived filetype (`:set filetype&`).
    pub fn reset_filetype(&mut self, buf: BufferId) {
        // The filetype is a `bo` mirror row — see `bump_options_generation`.
        self.bump_options_generation();
        let before = self.decor_syntax_inputs(buf);
        self.ts_filetype.remove(&buf);
        self.refresh_syntax(buf);
        self.invalidate_decor_if_changed(buf, before);
    }

    /// Enable or disable treesitter highlighting for `buf` (the `ts_highlight`
    /// noun / the `start`/`stop` verbs). Leaves the filetype untouched, so a
    /// disabled buffer still reports its language to LSP/indent.
    pub fn set_ts_highlight(&mut self, buf: BufferId, on: bool) {
        // `ts_highlight` is a `bo` mirror row — see `bump_options_generation`.
        self.bump_options_generation();
        let before = self.decor_syntax_inputs(buf);
        self.ts_enabled.insert(buf, on);
        self.refresh_syntax(buf);
        self.invalidate_decor_if_changed(buf, before);
    }

    /// Reset `buf`'s highlight-enable to the default (on).
    pub fn reset_ts_highlight(&mut self, buf: BufferId) {
        // `ts_highlight` is a `bo` mirror row — see `bump_options_generation`.
        self.bump_options_generation();
        let before = self.decor_syntax_inputs(buf);
        self.ts_enabled.remove(&buf);
        self.refresh_syntax(buf);
        self.invalidate_decor_if_changed(buf, before);
    }

    /// After a filetype/enable change, drop the buffer's "opened in language"
    /// marker so the next sync re-opens it, and — when it now resolves to no
    /// highlight language (disabled, or filetype with no grammar) — close the
    /// engine's parse so a `highlights` query returns nothing rather than the
    /// stale tree.
    fn refresh_syntax(&mut self, buf: BufferId) {
        self.syntax_opened.remove(&buf);
        if self.ts_language_for(buf).is_none() {
            if let Some(engine) = self.syntax.as_mut() {
                engine.close(buf);
            }
        }
    }

    /// What a decoration provider sees of `buf`'s syntax: its filetype (what
    /// `bufs.filetype` matches) and its treesitter language (what a `query` runs
    /// against). Compared across a change by
    /// [`invalidate_decor_if_changed`](Self::invalidate_decor_if_changed).
    pub(crate) fn decor_syntax_inputs(&self, buf: BufferId) -> (Option<String>, Option<String>) {
        (self.buffer_filetype(buf), self.ts_language_for(buf))
    }

    /// Re-run `buf`'s decoration providers when what they see of its syntax changed
    /// since `before` ([`decor_syntax_inputs`](Self::decor_syntax_inputs)). Neither the
    /// filetype nor the language is part of the viewport key — a file being opened
    /// into a reused buffer gets its path a pass before its text, and a dispatch keyed
    /// on the filetype would run the providers on the empty placeholder in between — so
    /// the places that change them with no edit call this: the filetype / `ts_highlight`
    /// setters and the saves that rename a buffer. One that re-states the current value
    /// (a read chain setting the filetype it already has) re-runs nothing.
    pub(crate) fn invalidate_decor_if_changed(
        &mut self,
        buf: BufferId,
        before: (Option<String>, Option<String>),
    ) {
        if self.decor_syntax_inputs(buf) != before {
            self.invalidate_decor(crate::editor::DecorScope::Buffer(buf));
        }
    }

    /// Force highlighting for `buf` as `lang` — set the filetype **and** enable.
    /// A buffer the extension table misses, or one previously stopped, gets
    /// painted as `lang`. (Treesitter is otherwise controlled declaratively
    /// through the `btv.bo.filetype` / `btv.bo.ts_highlight` buffer options.)
    pub fn ts_start(&mut self, buf: BufferId, lang: String) {
        self.set_filetype(buf, &lang);
        self.set_ts_highlight(buf, true);
    }

    /// Stop highlighting `buf` — disable the enable noun, keeping the filetype so
    /// LSP/indent still see the language.
    pub fn ts_stop(&mut self, buf: BufferId) {
        self.set_ts_highlight(buf, false);
    }

    /// Reset `buf` to defaults — extension-derived filetype, highlighting on.
    pub fn ts_reset(&mut self, buf: BufferId) {
        self.reset_filetype(buf);
        self.reset_ts_highlight(buf);
    }

    /// Install (or clear, with `text = None`) a resolved treesitter query for
    /// `(lang, name)`, the editor seam of the query-resolution bridge (ADR 0001,
    /// bridge #4). The server resolves the merged string via the vendored Lua and
    /// hands it down; the engine compiles + caches it. A compile failure echoes
    /// loud (no-silent-stubs) rather than leaving a broken override unmentioned.
    pub fn set_ts_query(&mut self, lang: &str, name: &str, text: Option<String>) {
        let Some(engine) = self.syntax.as_mut() else {
            return;
        };
        if let Err(reason) = engine.set_query(lang, name, text) {
            self.echo(format!(
                "treesitter: query '{lang}/{name}' failed to compile: {reason}"
            ));
            return;
        }
        // A failed load is a cached verdict, and this query may be its cure (a parser with
        // no `highlights.scm` of its own). The next ask loads the grammar again.
        if self.syntax_failed.contains(lang) {
            self.reload_ts_language(lang);
        }
    }

    /// Install a *resolved on-disk* query overlay for `(lang, name)` at buffer-open
    /// — the pure-`after/queries` / `;extends` half of the query bridge, with no
    /// explicit `query.set` behind it. Lua resolved `text` by merging the
    /// runtimepath; the engine installs it **only if it differs** from the base
    /// file it would otherwise read off disk, so a language with no customization
    /// stays on the byte-identical disk path and pays nothing. A compile failure
    /// echoes loud, like [`Self::set_ts_query`].
    pub fn set_resolved_ts_query(&mut self, lang: &str, name: &str, text: Option<String>) {
        let Some(engine) = self.syntax.as_mut() else {
            return;
        };
        if let Err(reason) = engine.set_query_overlay(lang, name, text) {
            self.echo(format!(
                "treesitter: query '{lang}/{name}' failed to compile: {reason}"
            ));
        }
    }

    /// The languages whose `name` query is held in memory rather than read from disk.
    pub fn ts_overridden_langs(&self, name: &str) -> Vec<String> {
        self.syntax
            .as_ref()
            .map_or_else(Vec::new, |engine| engine.overridden_langs(name))
    }

    /// The engine's **base** `(lang, name)` query text — what it compiles with no
    /// override. The server reads this to compose a runtimepath `queries/` /
    /// `after/queries` overlay (base ⧺ extensions) before pushing the merged string
    /// through [`Self::set_resolved_ts_query`]. `None` with no engine or no base
    /// file (a config-only query such as an `injections.scm` for a language whose
    /// bundled grammar ships none).
    pub fn ts_base_query(&self, lang: &str, name: &str) -> Option<String> {
        self.syntax
            .as_ref()
            .and_then(|engine| engine.base_query(lang, name).ok().flatten())
    }

    /// The **single-file** base for `(lang, name)` — no `; inherits:` resolution.
    /// The server composes from these raw links when a runtimepath file replaces one
    /// language of a chain. `None` with no engine or no such file.
    pub fn ts_base_query_raw(&self, lang: &str, name: &str) -> Option<String> {
        self.syntax
            .as_ref()
            .and_then(|engine| engine.base_query_raw(lang, name).ok().flatten())
    }

    /// The languages `(lang, name)`'s **bundled** query inherits, transitively, in
    /// merge order — the chain the engine already folded into
    /// [`ts_base_query`](Self::ts_base_query). The server walks it to pull the
    /// *runtimepath* overlays of the same languages, which the engine cannot see.
    /// Empty with no engine.
    pub fn ts_query_inherits(&self, lang: &str, name: &str) -> Vec<String> {
        self.syntax
            .as_ref()
            .map(|engine| engine.query_inherits(lang, name))
            .unwrap_or_default()
    }

    /// Highlight spans for the line range `[first, last)` of buffer `buf`,
    /// synced to the buffer's current content. Empty when there is no engine or
    /// no grammar for the buffer.
    pub fn highlights(&mut self, buf: BufferId, first: usize, last: usize) -> Vec<Span> {
        self.sync_syntax_engine(buf);
        match self.syntax.as_mut() {
            Some(engine) => engine.highlights(buf, first, last),
            None => Vec::new(),
        }
    }

    /// The buffer lines a line-background capture (`@markup.raw.block`) covers, from
    /// the engine's most recent [`highlights`](Self::highlights) call for `buf` — the
    /// source of the `line_bg` layer under a markdown fenced code block. Empty when
    /// there is no engine. Read right after `highlights`, so it needs no sync.
    pub fn line_background_lines(&self, buf: BufferId) -> Vec<usize> {
        match self.syntax.as_ref() {
            Some(engine) => engine.line_background_lines(buf),
            None => Vec::new(),
        }
    }

    /// The languages `buf` has treesitter *injected* layers for (the typescript of a
    /// vue `<script setup lang="ts">`). Only known once the engine has parsed, so the
    /// server reads it right after [`highlights`](Self::highlights) — see
    /// [`SyntaxEngine::injected_languages`]. Empty with no engine.
    pub fn ts_injected_languages(&self, buf: BufferId) -> Vec<String> {
        match self.syntax.as_ref() {
            Some(engine) => engine.injected_languages(buf),
            None => Vec::new(),
        }
    }

    /// [`ts_injected_languages`](Self::ts_injected_languages) for the most recent
    /// **preview** highlight ([`preview_highlights`](Self::preview_highlights) and
    /// friends), which has no buffer to key off. Read immediately after that call.
    /// Empty with no engine.
    pub fn ts_preview_injected_languages(&self) -> Vec<String> {
        match self.syntax.as_ref() {
            Some(engine) => engine.text_injected_languages(),
            None => Vec::new(),
        }
    }

    /// Highlight an **off-buffer** snippet — `text` in `language`, over `[first,
    /// last)` — without registering a buffer. For read-only surfaces (the picker
    /// preview pane) that paint a file which is not an open buffer. Empty when there
    /// is no engine, no grammar for `language`, or the engine can't parse a detached
    /// snippet (the wasm JS-side highlighter). Spans are in `text` coordinates.
    pub fn preview_highlights(
        &mut self,
        language: &str,
        text: &str,
        first: usize,
        last: usize,
    ) -> Vec<Span> {
        match self.syntax.as_mut() {
            Some(engine) => engine.highlight_text(language, text, first, last),
            None => Vec::new(),
        }
    }

    /// [`preview_highlights`](Self::preview_highlights) for a snippet that is **not a
    /// whole program**: a fenced code block inside LSP documentation. A hover block is
    /// a fragment (a struct field, a body-less signature) or an annotation dialect the
    /// server invented for display (`lua_ls` writes `function f(t: table)` into a
    /// ` ```lua ` fence), and a whole-file parse doesn't merely under-highlight those
    /// — it paints them *confidently wrong*. Empty with no engine / grammar.
    pub fn preview_highlights_fragment(
        &mut self,
        language: &str,
        text: &str,
        first: usize,
        last: usize,
    ) -> Vec<Span> {
        match self.syntax.as_mut() {
            Some(engine) => engine.highlight_fragment(language, text, first, last),
            None => Vec::new(),
        }
    }

    /// [`preview_highlights_fragment`](Self::preview_highlights_fragment) restricted
    /// to what the parse **confirms**: the spans before the first `ERROR`, with
    /// nothing recovered from inside one. The doc float paints an
    /// [asserted](crate::markdown::MdCode::asserted) fence through this — a fence
    /// bemtvi wrapped around an LSP `detail` is bemtvi's own claim that the text is
    /// code, so a signature the parse can place is highlighted while a label it
    /// rejects stays plain instead of borrowing a keyword colour. Empty with no
    /// engine / grammar.
    pub fn preview_highlights_fragment_confirmed(
        &mut self,
        language: &str,
        text: &str,
        first: usize,
        last: usize,
    ) -> Vec<Span> {
        match self.syntax.as_mut() {
            Some(engine) => engine.highlight_fragment_confirmed(language, text, first, last),
            None => Vec::new(),
        }
    }

    /// Install the **fragment contexts** for `language` — the framings the fragment
    /// highlighter tries, in order, when an LSP doc block doesn't parse on its own
    /// (`"struct __btv {\n%s\n}"`). Behind `btv.treesitter.fragment_context`, which
    /// also ships the per-language defaults. No-op with no engine.
    pub fn set_ts_fragment_context(&mut self, language: &str, templates: Vec<String>) {
        if let Some(engine) = self.syntax.as_mut() {
            engine.set_fragment_context(language, templates);
        }
    }

    /// [`preview_highlights`](Self::preview_highlights) plus the 0-based lines a
    /// full-line-background capture (`@markup.raw.block`) touches — the preview's
    /// `line_bg` under-layer, so a fenced code block's background survives the
    /// per-cell token merge (and the injected `>lua` syntax) instead of showing
    /// only on the whitespace between tokens. Empty backgrounds with no engine /
    /// grammar.
    pub fn preview_highlights_bg(
        &mut self,
        language: &str,
        text: &str,
        first: usize,
        last: usize,
    ) -> (Vec<crate::syntax::Span>, Vec<usize>) {
        match self.syntax.as_mut() {
            Some(engine) => engine.highlight_text_bg(language, text, first, last),
            None => (Vec::new(), Vec::new()),
        }
    }

    /// Tree-sitter foldable ranges for `buf` (`folds.scm` `@fold` captures),
    /// synced to the buffer's current content. Empty when there is no engine, no
    /// grammar, or no `folds.scm`. The fold source (`editor::fold`) turns these into
    /// per-line levels and then the nested fold tree.
    pub(crate) fn ts_folds(&mut self, buf: BufferId) -> Vec<crate::syntax::FoldRange> {
        self.sync_syntax_engine(buf);
        let folds = match self.syntax.as_mut() {
            Some(engine) => engine.folds(buf),
            None => Vec::new(),
        };
        self.echo_ts_query_errors();
        folds
    }

    /// Whether tree-sitter folds are *available* for `buf` — a grammar with a
    /// `folds.scm` is loaded. Lets the fold source tell "the query loaded but found
    /// nothing" apart from "the grammar isn't ready yet" (retry rather than clear).
    pub(crate) fn ts_folds_available(&self, buf: BufferId) -> bool {
        self.syntax
            .as_ref()
            .is_some_and(|engine| engine.folds_available(buf))
    }

    /// Byte ranges of `buf`'s `textobjects.scm` nodes captured as `capture` (e.g.
    /// `"function.inner"`) that contain `byte`, innermost first — the tree-sitter
    /// text-object source (`vif`, `daf`, …). Syncs the engine's shadow to the latest
    /// edits first, like every other engine query. Empty with no engine / grammar /
    /// query. See [`Editor::ts_text_object_range`](crate::Editor::ts_text_object_range).
    pub(crate) fn ts_text_objects_at(
        &mut self,
        buf: BufferId,
        capture: &str,
        byte: usize,
    ) -> Vec<(usize, usize)> {
        self.ts_load_language_now(buf);
        self.sync_syntax_engine(buf);
        let objects = match self.syntax.as_mut() {
            Some(engine) => engine.text_objects_at(buf, capture, byte),
            None => Vec::new(),
        };
        self.echo_ts_query_errors();
        objects
    }

    /// Run a caller-supplied treesitter `query` over `buf`'s tree, as `opts` says: the
    /// engine half of `btv.treesitter.query` and a decor provider's `query`. Syncs the
    /// engine to the latest edits first, like every other engine query, but never
    /// forces a deferred grammar load: a grammar still loading is reported as
    /// [`QueryError::GrammarLoading`] for the caller to retry when it lands, instead of
    /// stalling the tick on a load.
    pub fn ts_query(
        &mut self,
        buf: BufferId,
        query: &str,
        opts: crate::syntax::QueryOptions,
    ) -> Result<Vec<crate::syntax::QueryMatch>, crate::syntax::QueryError> {
        let Some(language) = self.ts_language_for(buf) else {
            return Err(crate::syntax::QueryError::NoLanguage);
        };
        self.sync_syntax_engine(buf);
        let result = match self.syntax.as_mut() {
            Some(engine) => engine.query(buf, &language, query, opts),
            None => Err(crate::syntax::QueryError::Unsupported),
        };
        self.echo_ts_query_errors();
        result
    }

    /// Whether `language`'s grammar is still loading — asked for, no verdict yet.
    /// The one-shot surfaces use this to tell "this will never paint" from "ask again
    /// when it lands" ([`SyntaxEngine::language_pending`]).
    pub fn ts_language_pending(&self, language: &str) -> bool {
        self.syntax
            .as_ref()
            .is_some_and(|engine| engine.language_pending(language))
    }

    /// Force `buf`'s grammar to load *now* if the engine is deferring loads — in
    /// front of an ask that answers a keystroke and cannot be corrected on a later
    /// frame ([`SyntaxEngine::load_language_now`]).
    fn ts_load_language_now(&mut self, buf: BufferId) {
        let Some(language) = self.ts_language_for(buf) else {
            return;
        };
        let loaded = match self.syntax.as_mut() {
            Some(engine) => engine.load_language_now(&language),
            None => false,
        };
        if loaded {
            self.reopen_buffers_of(&language);
        }
    }

    /// Forget the "opened in this language" markers for `language`, so the next
    /// [`sync_syntax_engine`](Self::sync_syntax_engine) re-opens each affected buffer.
    /// A buffer opened while its grammar was still loading was recorded as opened but
    /// the engine kept nothing for it — without this it would stay unparsed until its
    /// language changed.
    fn reopen_buffers_of(&mut self, language: &str) {
        self.syntax_opened
            .retain(|_buf, opened| opened.as_str() != language);
    }

    /// Drain the grammars the engine wants loaded off the editor thread, for the
    /// server to run on a worker and hand back to
    /// [`install_ts_grammar`](Self::install_ts_grammar). Empty unless the host put
    /// the engine in deferred-loading mode (nothing to defer *to*, otherwise).
    pub fn take_ts_grammar_requests(&mut self) -> Vec<crate::syntax::GrammarRequest> {
        match self.syntax.as_mut() {
            Some(engine) => engine.take_grammar_requests(),
            None => Vec::new(),
        }
    }

    /// Install a grammar the host finished loading, and drop the per-buffer "opened
    /// in this language" markers so the next sync re-opens each affected buffer
    /// against it — the buffers that wanted this grammar were opened while it was
    /// still missing.
    ///
    /// A grammar that is *installed but broken* is echoed once per language, exactly
    /// as a synchronous load failure is ([`sync_syntax_engine`](Self::sync_syntax_engine));
    /// a missing one stays silent, since highlighting is best-effort.
    /// Reports whether the frame has anything new to show for it: a language with no
    /// parser installed changes nothing on screen, and repainting for it would be a
    /// visible cost (every decoration provider re-dispatched) for no visible result.
    pub fn install_ts_grammar(
        &mut self,
        language: &str,
        loaded: Box<dyn std::any::Any + Send>,
    ) -> bool {
        let Some(engine) = self.syntax.as_mut() else {
            return false;
        };
        let outcome = engine.install_grammar(language, loaded);
        if matches!(outcome, crate::syntax::GrammarInstall::Missing) {
            return false;
        }
        self.reopen_buffers_of(language);
        // Folds are recomputed from the input loop and the option setters, so a
        // buffer whose `foldmethod=expr` asked for this grammar before it existed
        // would keep its unfolded state until the next keystroke. A grammar landing
        // is a fold input changing, so it recomputes here like `:set foldexpr` does.
        self.refresh_folds();
        // A doc float's fenced code block is painted once, when the float is built —
        // there is no redraw that re-derives it — so a block whose language was still
        // loading then has to be repainted here.
        self.repaint_doc_float_code(language);
        if let crate::syntax::GrammarInstall::Failed(reason) = outcome {
            if self.syntax_failed.insert(language.to_string()) {
                self.echo(format!(
                    "treesitter: grammar '{language}' failed to load: {reason}"
                ));
            }
        }
        true
    }

    /// Echo whatever query-compile failures the engine queued during the call just
    /// made ([`SyntaxEngine::take_query_errors`]).
    ///
    /// A query nothing paints with — `folds.scm`, `indents.scm`, `textobjects.scm` —
    /// is compiled the first time a keypress asks for it rather than at grammar load,
    /// because compiling is what a load costs. A broken one therefore surfaces here,
    /// at the fold or the `vif` that wanted it, instead of as a load failure. The
    /// engine reports each one once, so this is a no-op on every later ask.
    fn echo_ts_query_errors(&mut self) {
        let Some(engine) = self.syntax.as_mut() else {
            return;
        };
        let errors = engine.take_query_errors();
        for reason in errors {
            self.echo(format!("treesitter: {reason}"));
        }
    }

    /// Whether `buf`'s treesitter parse is still in progress — a large file whose
    /// parse was cancelled by the engine's per-frame deadline and is being resumed
    /// across frames. The server reads this after a redraw to keep scheduling frames
    /// until the parse converges (progressive highlighting). `false` with no engine
    /// or no pending parse.
    pub fn ts_parse_pending(&self, buf: BufferId) -> bool {
        self.syntax
            .as_ref()
            .is_some_and(|engine| engine.parse_pending(buf))
    }

    /// Forget a deleted buffer's engine state (called from `:bdelete`).
    pub(crate) fn syntax_close(&mut self, id: BufferId) {
        if let Some(engine) = self.syntax.as_mut() {
            engine.close(id);
        }
        self.syntax_opened.remove(&id);
        self.ts_filetype.remove(&id);
        self.ts_enabled.remove(&id);
        self.commentstrings.remove(&id);
        self.foldexprs.remove(&id);
    }

    /// Target indent **width in columns** for `line` of the current buffer, the
    /// single policy + fallback chain behind every auto-indent site (`o`/`O`,
    /// insert-mode `Enter`, the `=` operators). Treesitter first (the engine's
    /// `indents.scm`, vim's `indentexpr`); with no treesitter verdict the
    /// grammar-free fallbacks take over, in vim's precedence: `smartindent`
    /// (bracket-aware) over plain `autoindent` (copy-previous). The legacy
    /// copy-previous that ts-indent leans on when its query is *available* but
    /// inconclusive for this line still fires too. Otherwise column 0.
    ///
    /// Syncs the engine first so the query sees the just-inserted `\n` (and any
    /// edits since the last redraw) — currency is required for a correct verdict.
    pub(crate) fn indent_for(&mut self, line: usize) -> usize {
        self.indent_rule_for(line).unwrap_or(0)
    }

    /// [`indent_for`](Self::indent_for), but `None` when no indent rule applies at
    /// all (no tree-sitter indents, `'indentexpr'`, `'smartindent'` or
    /// `'autoindent'`) — where vim leaves a split line's leading blanks alone.
    pub(crate) fn indent_rule_for(&mut self, line: usize) -> Option<usize> {
        let buf = self.current_buffer_id();
        self.ts_load_language_now(buf);
        self.sync_syntax_engine(buf);
        let opts = self.buffer().options;
        let p = IndentParams {
            shiftwidth: opts.effective_shiftwidth(),
            tabstop: opts.effective_tabstop(),
        };
        // Resolve the treesitter verdict and whether ts-indent is even available,
        // both before releasing the engine borrow so the fallback can re-borrow self.
        let (ts, available) = match self.syntax.as_mut() {
            Some(s) => (s.indent(buf, line, &p), s.indents_available(buf)),
            None => (None, false),
        };
        self.echo_ts_query_errors();
        if let Some(w) = ts {
            return Some(w);
        }
        // A user `'indentexpr'` sits *below* the treesitter verdict — structure
        // beats a hand-written rule — but above `smartindent`, so it is the
        // escape hatch for a filetype with no grammar or no `indents.scm`.
        // Declining (`nil`) falls through as if it were not installed.
        if let Some(w) = self.indent_expr_for(line) {
            return Some(w);
        }
        // `smartindent` (bracket-aware) takes precedence over plain `autoindent`.
        if opts.smartindent {
            return Some(self.smartindent_for(line));
        }
        // `autoindent`, or the ts-available-but-inconclusive copy-previous the
        // engine has always leaned on, copies the previous non-blank line's indent.
        if opts.autoindent || available {
            return Some(self.autoindent_copy_prev(line).unwrap_or(0));
        }
        None
    }

    /// The `'indentexpr'` verdict for 0-based `line`, or `None` when no expression
    /// is installed or it declined — in which case the caller falls through to
    /// `smartindent` / `autoindent`.
    pub(crate) fn indent_expr_for(&mut self, line: usize) -> Option<usize> {
        let handle = self.indent_fn?;
        let opts = self.buffer().options;
        let sw = opts.effective_shiftwidth() as i64;
        let text = self.buffer().line(line);
        let (prev, previndent) = match self.prev_nonblank_line(line) {
            Some(p) => (
                self.buffer().line(p),
                indent_width(&self.buffer().line(p), opts.effective_tabstop()) as i64,
            ),
            None => (String::new(), 0),
        };

        let mut failure = None;
        let out = self.with_sandbox(|_ed, sb| match sb.as_mut() {
            Some(engine) => {
                match engine.call_indent(handle, &prev, &text, line as i64 + 1, sw, previndent) {
                    Ok(v) => v,
                    Err(err) => {
                        failure = Some(err);
                        None
                    }
                }
            }
            None => None,
        });

        // An absurd width would allocate that many blanks (`1e15` → OOM): treat it
        // as a failure rather than an indent.
        if let Some(v) = out.filter(|&v| v > MAX_INDENT_EXPR_WIDTH) {
            failure = Some(crate::sandbox::SandboxError::Runtime(format!(
                "width {v} is too large (max {MAX_INDENT_EXPR_WIDTH})"
            )));
        }
        // Loud once, then off: an indent expression runs per line of a `=` sweep,
        // so a broken one must not echo per line.
        if let Some(err) = failure {
            self.echo(format!("btv.indent.expr: {err} — indentexpr disabled"));
            if let Some(h) = self.indent_fn.take() {
                self.sandbox_release(h);
            }
            return None;
        }
        out.map(|v| v.max(0) as usize)
    }

    /// `smartindent` target indent **width in columns** for a freshly-opened
    /// `line`: the previous non-blank line's indent, plus one shiftwidth when that
    /// line *opens* a block — its last non-blank character is `{`, `(`, or `[`.
    /// The bracket-aware grammar-free autoindent (vim's `smartindent`), built on
    /// the same copy-previous base as [`Self::autoindent_copy_prev`]. The matching
    /// dedent when a *closing* bracket is typed lives on the insert path
    /// (`smartindent_close`), since it reacts to a keystroke, not a new line.
    fn smartindent_for(&self, line: usize) -> usize {
        let opts = self.buffer().options;
        let tabstop = opts.effective_tabstop();
        // A line that starts with a closing bracket lines up with the line holding its
        // matching opener (vim's smartindent rule for `}`), for `=` as for typing.
        if let Some(opener) = self.opener_line_of_leading_closer(line) {
            return indent_width(&self.buffer().line(opener), tabstop);
        }
        let Some(prev) = self.prev_nonblank_line(line) else {
            return 0;
        };
        let text = self.buffer().line(prev);
        let base = indent_width(&text, tabstop);
        if text.trim_end().ends_with(['{', '(', '[']) {
            base + opts.effective_shiftwidth()
        } else {
            base
        }
    }

    /// When `line` starts (after blanks) with `}`, `)` or `]`, the line holding the
    /// bracket that opens it: a backward scan counting that bracket kind's nesting.
    /// `None` for any other line, or an unmatched closer.
    fn opener_line_of_leading_closer(&self, line: usize) -> Option<usize> {
        let text = self.buffer().line(line);
        let (open, close) = match text.trim_start().as_bytes().first()? {
            b'}' => (b'{', b'}'),
            b')' => (b'(', b')'),
            b']' => (b'[', b']'),
            _ => return None,
        };
        let mut depth = 1usize;
        for l in (0..line).rev() {
            let t = self.buffer().line(l);
            for &b in t.as_bytes().iter().rev() {
                if b == close {
                    depth += 1;
                } else if b == open {
                    depth -= 1;
                    if depth == 0 {
                        return Some(l);
                    }
                }
            }
        }
        None
    }

    /// The nearest non-blank line strictly above `line`, or `None` if there is
    /// none — the shared scan behind both grammar-free autoindents.
    fn prev_nonblank_line(&self, line: usize) -> Option<usize> {
        let mut r = line.checked_sub(1)?;
        loop {
            if !self.buffer().line(r).trim().is_empty() {
                return Some(r);
            }
            r = r.checked_sub(1)?;
        }
    }

    /// Copy the indent **width in columns** of the nearest non-blank line above
    /// `line`, or `None` if there is none — the grammar-free autoindent the
    /// engine falls back to when its query is inconclusive.
    fn autoindent_copy_prev(&self, line: usize) -> Option<usize> {
        let tabstop = self.buffer().options.effective_tabstop();
        let prev = self.prev_nonblank_line(line)?;
        Some(indent_width(&self.buffer().line(prev), tabstop))
    }

    /// What re-indenting line `line` to visual width `width` would do: the
    /// whitespace run it would lay down, the byte length of the line's existing
    /// leading whitespace, and whether the two already agree (so the edit would
    /// rewrite nothing). The one place the "already correct" test is spelled.
    fn indent_plan(&self, line: usize, width: usize) -> (String, usize, bool) {
        let opts = self.buffer().options;
        let s = self.buffer().line(line);
        let old_ws = s.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
        let fill = fill_indent(0, width, opts.effective_tabstop(), opts.expandtab);
        let same = old_ws == fill.len() && s.starts_with(&fill);
        (fill, old_ws, same)
    }

    /// Is line `line` already indented to exactly what `width` would lay down —
    /// i.e. would [`set_line_indent`](Self::set_line_indent) rewrite nothing? The
    /// operators ask before editing: a `=` / `>` / `<` run that changes no line must
    /// leave `'modified'` and the undo history alone (neovim's `op_reindent` only
    /// calls `changed_lines()` for lines `set_indent()` reported as changed).
    pub(crate) fn line_indent_matches(&self, line: usize, width: usize) -> bool {
        self.indent_plan(line, width).2
    }

    /// Replace line `line`'s leading whitespace with indentation of visual width
    /// `width` (tabs/spaces per the buffer's `expandtab`/`tabstop`), returning the
    /// new leading-whitespace **byte length** — i.e. the column the first
    /// non-blank now begins at, where an auto-indent caller parks the cursor.
    pub(crate) fn set_line_indent(&mut self, line: usize, width: usize) -> usize {
        let (fill, old_ws, same) = self.indent_plan(line, width);
        if same {
            return fill.len(); // already correct — no edit (keeps `=` idempotent)
        }
        let start = self.buffer().line_start(line);
        if old_ws > 0 {
            self.buffer_mut().remove(start..start + old_ws);
        }
        if !fill.is_empty() {
            self.buffer_mut().insert(start, &fill);
        }
        self.buffer_mut().normalize();
        // An open insert's start on this line moves with its text (vim's
        // change_indent), so `<C-w>`/`<C-u>` keep stopping at the same character.
        if self.insert_start.0 == line {
            let col = self.insert_start.1;
            self.insert_start.1 = if col >= old_ws {
                col - old_ws + fill.len()
            } else {
                col.min(fill.len())
            };
        }
        fill.len()
    }
}
