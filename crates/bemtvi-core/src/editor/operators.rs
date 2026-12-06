//! Operators (`d`/`c`/`y`/`>`/…) and the editing primitives they drive
//! (delete/yank/paste/join/replace/case).

use super::command::{
    is_clipboard_register, is_readonly_register, COMMENT_OP, FOLD_OP, LOWER_OP, TOGGLE_OP, UPPER_OP,
};
use super::syntax::indent_width;
use super::*;
use crate::clipboard::Clipboard;
use crate::mode::Mode;
use crate::unicode;
use std::cmp::{max, min};

/// Echoed when a `"+` / `"*` yank/delete/paste finds no clipboard provider
/// installed (a headless box whose platform backend failed, or a bare-core
/// test). vim prints a similar `clipboard: No provider` warning.
pub(crate) const CLIPBOARD_UNAVAILABLE: &str =
    "clipboard: No provider available for register '+'/'*'";

/// A clipboard read failed and the user was told why (see
/// [`Editor::register_text`]). Carries nothing: the message is already on screen.
#[derive(Debug)]
pub(crate) struct ReadFailed;

impl Editor {
    pub(crate) fn apply_operator(&mut self, op: char, m: MotionResult) {
        self.apply_operator_inner(op, m);
        self.op_reg_one = false;
    }

    fn apply_operator_inner(&mut self, op: char, m: MotionResult) {
        let cur = self.cursor_char();
        let (lo, hi) = match m.kind {
            MotionKind::Exclusive => {
                let (lo, hi) = (min(cur, m.target), max(cur, m.target));
                let lo_line = self.buffer().byte_to_line(lo);
                let hi_line = self.buffer().byte_to_line(hi);
                if hi_line > lo_line && hi == self.buffer().line_start(hi_line) {
                    // `:h exclusive`: an exclusive motion that ends in column 0 of
                    // a later line stops at the end of the line before it — and
                    // when it started in the indent, it becomes linewise.
                    if lo - self.buffer().line_start(lo_line) <= self.first_non_blank(lo_line) {
                        self.apply_linewise_operator(op, lo_line, hi_line - 1);
                        if matches!(op, 'y' | LOWER_OP | UPPER_OP | TOGGLE_OP | FOLD_OP) {
                            // The yank still leaves the cursor where the motion's
                            // text began, as the charwise one would have.
                            self.set_cursor_char(lo);
                        }
                        return;
                    }
                    (lo, hi - 1)
                } else {
                    (lo, hi)
                }
            }
            MotionKind::Inclusive => {
                // vim never lets an inclusive charwise motion swallow a line
                // break: when the motion's end sits where no character exists —
                // `$`/`g$` on an empty line, `e` stopped at the buffer's final
                // newline — the would-be included cell is the line's `\n`, and
                // vim clips the range short of it (`d$`/`y$` on an empty line
                // are no-ops; `ye` at the buffer end yanks without the newline).
                let end = max(cur, m.target);
                let hi = if self.char_at(end) == '\n' {
                    end
                } else {
                    end + 1
                };
                (min(cur, m.target), hi)
            }
            MotionKind::Linewise => {
                let l1 = self.cursor.line;
                let l2 = self
                    .buffer()
                    .byte_to_line(m.target.min(self.last_char_idx()));
                // Where the operated text starts: the earlier of the cursor and the
                // spot the motion lands on (a line anchor's first non-blank, `j`/`k`'s
                // kept column) — where vim leaves the cursor after `y` and `zf`.
                let land = match m.axis {
                    MoveAxis::LineAnchor => (l2, self.first_non_blank(l2)),
                    _ => (l2, self.cursor.col),
                };
                let start = min((self.cursor.line, self.cursor.col), land);
                self.apply_linewise_operator(op, min(l1, l2), max(l1, l2));
                if matches!(op, 'y' | FOLD_OP) {
                    let line = start.0.min(self.last_line());
                    let col = start.1.min(self.buffer().line_len(line));
                    self.set_cursor_char(self.buffer().byte_at(line, col));
                }
                return;
            }
        };
        self.apply_charwise_operator(op, lo, hi);
    }

    /// Apply `op` to the charwise range `[lo, hi)` of a motion or text object —
    /// except that, as vim's `op_delete` does, a delete over several lines that
    /// starts in the indent and leaves only blanks on its last line deletes the
    /// lines whole (`d4w` over two whole lines leaves no empty line behind).
    pub(crate) fn apply_charwise_operator(&mut self, op: char, lo: usize, hi: usize) {
        if op == 'd' && hi > lo {
            let lo_line = self.buffer().byte_to_line(lo);
            let hi_line = self.buffer().byte_to_line(hi);
            if hi_line > lo_line
                && lo - self.buffer().line_start(lo_line) <= self.first_non_blank(lo_line)
                && self.only_blanks_to_eol(hi)
            {
                self.apply_linewise_operator(op, lo_line, hi_line);
                return;
            }
        }
        self.apply_operator_to_range(op, lo, hi, false, 0);
    }

    /// Apply `op` linewise over lines `first..=last`, widened to cover any closed
    /// fold they touch: a linewise operator over a collapsed fold acts on the
    /// whole fold (vim's rule — `dd`/`yy`/`>>` on a fold takes all its lines).
    fn apply_linewise_operator(&mut self, op: char, first: usize, last: usize) {
        let a = self.fold_line_start(first);
        let b = self.fold_line_end(last);
        let lo = self.buffer().line_start(a);
        let hi = self
            .buffer()
            .line_start((b + 1).min(self.buffer().line_count()));
        self.apply_operator_to_range(op, lo, hi, true, a);
    }

    /// Whether everything from byte `at` to the end of its line is a space/tab.
    fn only_blanks_to_eol(&self, at: usize) -> bool {
        let line = self.buffer().byte_to_line(at);
        let eol = self.buffer().byte_at(line, self.buffer().line_len(line));
        (at..eol).all(|i| matches!(self.char_at(i), ' ' | '\t'))
    }

    /// The inclusive line span `[first, last]` touched by the byte range `[lo,
    /// hi)`: the line containing `lo` through the line containing the last byte
    /// before `hi`. Used by the linewise operators (`=`/`>`/`<`/`zf`/`gc`).
    fn line_span(&self, lo: usize, hi: usize) -> (usize, usize) {
        let first = self.buffer().byte_to_line(lo);
        let last = self.buffer().byte_to_line(hi.saturating_sub(1));
        (first, last)
    }

    /// Apply `op` to the absolute byte range `[lo, hi)`. `linewise`/`first_line`
    /// control linewise settling; charwise callers (motions, text objects) pass
    /// `(false, 0)`. Unlike `apply_operator`, the range is explicit and need not
    /// touch the cursor — text objects span both sides of it.
    pub(crate) fn apply_operator_to_range(
        &mut self,
        op: char,
        lo: usize,
        hi: usize,
        linewise: bool,
        first_line: usize,
    ) {
        if lo >= hi && matches!(op, '>' | '<' | '=') && lo < self.buffer().len_bytes() {
            // A shift or reindent works on the operated *lines*, which a motion
            // that did not move (`>h` in column 0, `>{` at the top) still names.
            return self.apply_operator_to_range(op, lo, lo + 1, linewise, first_line);
        }
        if lo >= hi {
            // A change over an empty range (`cl` / `c$` / `cw` on an empty
            // line) still enters Insert mode in vim — the deletion is empty,
            // the mode switch isn't.
            if op == 'c' {
                if !self.modifiable() {
                    self.refuse_edit();
                    return;
                }
                self.push_undo();
                // The insert opens where the empty range sits — between the
                // brackets of `ci(` on `()`, not on the cursor's character.
                self.set_cursor_char_insert(lo);
                self.mode = Mode::Insert;
                self.snapshot_taken = true;
            }
            return;
        }
        // `zf{motion}` creates a fold over the motion's lines — it touches no text
        // and writes no register, so it bypasses the modifiable / register checks
        // below (folding a read-only buffer is fine).
        if op == FOLD_OP {
            let (first, last) = self.line_span(lo, hi);
            self.create_fold(first, last);
            // The cursor goes to the start of the folded text (a linewise motion's
            // caller refines the column).
            self.set_cursor_char(lo);
            return;
        }
        // A live terminal buffer is read-only — refuse every operator that changes
        // text (`d`/`c`/`>`/`<`/case/…); `y` (yank) reads only, so it's still allowed.
        if op != 'y' && !self.modifiable() {
            self.refuse_edit();
            return;
        }
        // `d`/`y`/`c` write a register; a read-only target aborts the whole
        // operator before any text is touched (vim beeps and does nothing), and a
        // clipboard target with no provider aborts loudly rather than deleting.
        if matches!(op, 'd' | 'y' | 'c') {
            if self.yank_write_blocked() {
                return;
            }
            // The `` `[ `` / `` `] `` change-bound marks bracket the affected text.
            // Recorded before the mutation: a yank leaves them around the yanked
            // span, a delete/change lets the edit's `shift_marks` collapse them onto
            // the edit start (vim's behavior).
            self.record_change_bounds(lo, hi);
        }
        if op != 'y' {
            self.op_repeatable = true;
        }
        match op {
            'y' => {
                self.yank_range(lo, hi, linewise);
                if linewise {
                    self.cursor.line = first_line;
                } else {
                    self.set_cursor_char(lo);
                }
                self.clamp_cursor();
            }
            'd' => {
                // `'report'` counts what the *buffer* lost, so a charwise delete
                // that merely joins two lines reports one line, not two.
                let before = self.buffer().line_count();
                let start_col = self.cursor.col;
                self.delete_yank_range(lo, hi, linewise);
                self.delete_range(lo, hi);
                if linewise {
                    // The deleted lines took the marks with them; vim leaves both on
                    // the line that took their place, in the operator's start column.
                    let line = first_line.min(self.last_line());
                    self.set_change_marks((line, start_col), (line, start_col));
                    self.settle_after_linewise_delete(first_line);
                } else {
                    self.set_cursor_char(lo);
                }
                self.clamp_cursor();
                self.report_line_delta(before);
            }
            'c' => {
                self.delete_yank_range(lo, hi, linewise);
                if linewise {
                    self.linewise_change(lo, hi, first_line);
                } else {
                    self.delete_range(lo, hi);
                    self.set_cursor_char_insert(lo);
                }
                self.mode = Mode::Insert;
                self.snapshot_taken = true;
            }
            // `=` reindents whole lines (always linewise, even from a charwise
            // motion / text object), then settles on the first line's first non-blank.
            '=' => {
                let (first, last) = self.line_span(lo, hi);
                self.reindent_lines(first, last);
            }
            // `>{motion}` / `<{motion}` / `>>` / `<<`: shift whole lines one
            // `shiftwidth` right or left (always linewise, like `=`). A count
            // before the operator already became the line range, so the shift
            // amount here is exactly one `shiftwidth`.
            '>' | '<' => {
                let (first, last) = self.line_span(lo, hi);
                self.shift_lines(first, last, op == '>', 1);
            }
            // `gc{motion}` / `gcc` / `gcip`: toggle line comments over whichever
            // lines the range touches (always linewise, even from a charwise
            // motion / text object, like `=`).
            COMMENT_OP => {
                let (first, last) = self.line_span(lo, hi);
                self.toggle_comment_lines(first, last);
            }
            // `gu{motion}` / `gU{motion}` / `g~{motion}` (and the `guu` / `gUU` /
            // `g~~` doublings): rewrite the range's case in place. Charwise unless
            // the motion itself was linewise — the range already carries that — and
            // the cursor settles on the range start, as vim's `op_tilde` does.
            LOWER_OP | UPPER_OP | TOGGLE_OP => {
                self.case_range(lo, hi, op);
                if linewise {
                    self.cursor.line = first_line;
                    self.cursor.col = 0;
                } else {
                    self.set_cursor_char(lo);
                }
                self.clamp_cursor();
            }
            _ => {}
        }
    }

    /// Reindent lines `[first, last]` to their treesitter (else copy-previous,
    /// else 0) indent — the body shared by `==`, `=motion`, `gg=G`, and visual `=`.
    /// One undo step covers the whole run; the cursor settles on `first`'s first
    /// non-blank, as vim does after `=`.
    ///
    /// A run that rewrites *no* line leaves the buffer entirely alone — no undo
    /// state, `'modified'` untouched — mirroring neovim's `op_reindent`, which only
    /// calls `changed_lines()` for the lines `set_indent()` reported as changed. So
    /// the undo snapshot (which must be taken *before* the first edit) is pushed
    /// lazily, on the first line whose indent actually differs.
    fn reindent_lines(&mut self, first: usize, last: usize) {
        let last = last.min(self.last_line());
        let indent_blanks = self.buffer().options.indentemptylines;
        let mut changed = false;
        for line in first..=last {
            // A blank line is forced to column 0, never handed to the indent
            // source — mirroring neovim's `op_reindent` (`amount = *l == NUL ?
            // 0 : how()`): treesitter/smartindent would happily return the
            // enclosing block's indent for an empty line (correct for a freshly
            // *opened* line via `o`/`<CR>`, wrong for `=`), so `=` bypasses them
            // and clears any whitespace-only line to truly empty. The
            // `indentemptylines` option opts back into filling blank lines.
            let width = if !indent_blanks && self.buffer().line(line).trim().is_empty() {
                0
            } else {
                self.indent_for(line)
            };
            if self.line_indent_matches(line, width) {
                continue;
            }
            if !changed {
                changed = true;
                self.push_undo();
            }
            self.set_line_indent(line, width);
        }
        if changed {
            self.buffer_mut().modified = true;
        }
        self.cursor.line = first.min(self.last_line());
        self.cursor.col = self.first_non_blank(self.cursor.line);
        self.clamp_cursor();
    }

    /// Shift lines `[first, last]` by `count` shiftwidths — right when `right`
    /// (`>`/`>>`), else left (`<`/`<<`). The body shared by `>{motion}`, `>>`,
    /// and visual `>`/`<`. Each line's existing indent (measured in virtual
    /// columns, tabs honoring `tabstop`) gains / loses `count * shiftwidth`
    /// columns, clamped at 0; the whitespace is then re-laid by `set_line_indent`
    /// (spaces under `expandtab`, else tabs+spaces). Blank lines (only whitespace)
    /// are left untouched, as vim's `>>` never indents an empty line. One undo
    /// step covers the whole run; the cursor settles on `first`'s first non-blank.
    /// A run that moves nothing (`<` over lines already at column 0, or a range of
    /// only blank lines) leaves undo and `'modified'` alone — see
    /// [`reindent_lines`](Self::reindent_lines) for the same rule under `=`.
    pub(crate) fn shift_lines(&mut self, first: usize, last: usize, right: bool, count: usize) {
        let last = last.min(self.last_line());
        // vim's `op_shift`: `` `[ `` where the operator started (the cursor, on the
        // first line), `` `] `` on the last line's last character — set whether or
        // not any line moved.
        let start_col = if self.cursor.line == first {
            self.cursor.col
        } else {
            0
        };
        let opts = self.buffer().options;
        let amount = opts.effective_shiftwidth() * count;
        let tabstop = opts.effective_tabstop();
        let mut changed = false;
        for line in first..=last {
            let s = self.buffer().line(line);
            // A blank line keeps no indent (vim leaves empty lines at column 0).
            if s.trim().is_empty() {
                continue;
            }
            let cur = indent_width(&s, tabstop);
            let new = if right {
                cur + amount
            } else {
                cur.saturating_sub(amount)
            };
            if self.line_indent_matches(line, new) {
                continue;
            }
            if !changed {
                changed = true;
                self.push_undo();
            }
            self.set_line_indent(line, new);
        }
        if changed {
            self.buffer_mut().modified = true;
        }
        let last_text = self.buffer().line(last);
        let end_col = unicode::prev_grapheme(&last_text, last_text.len());
        self.set_change_marks((first, start_col), (last, end_col));
        self.cursor.line = first.min(self.last_line());
        self.cursor.col = self.first_non_blank(self.cursor.line);
        self.clamp_cursor();
        // `'report'`: vim counts the lines the shift *spanned* (blank lines it
        // skipped included) and names the operator and how many shiftwidths it
        // moved — `5 lines >ed 1 time`.
        let spanned = last.saturating_sub(first) + 1;
        if spanned > self.options.report && !self.in_global && !self.report_suspended {
            let op = if right { '>' } else { '<' };
            let lines = if spanned == 1 { "line" } else { "lines" };
            let times = if count == 1 { "time" } else { "times" };
            self.echo(format!("{spanned} {lines} {op}ed {count} {times}"));
        }
    }

    /// Settle the cursor after a linewise delete: first non-blank of the line that
    /// now occupies the deleted lines' position. Shared by `apply_operator` and
    /// `visual_operate`.
    fn settle_after_linewise_delete(&mut self, first_line: usize) {
        self.cursor.line = first_line.min(self.last_line());
        self.cursor.col = self.first_non_blank(self.cursor.line);
    }

    /// Linewise change (`cc`/`S`, linewise-visual `c`): delete `lo..hi`, reopen a
    /// single empty line where the deleted block was, and park the cursor there for
    /// insert. Shared by `apply_operator` and `visual_operate`.
    fn linewise_change(&mut self, lo: usize, hi: usize, first_line: usize) {
        // Under 'autoindent' (or 'smartindent', which implies it) the reopened line keeps
        // the first changed line's indent, as vim's `cc` / `S` do.
        let indent = {
            let o = self.buffer().options;
            if o.autoindent || o.smartindent {
                let text = self.buffer().line(first_line);
                text[..text.len() - text.trim_start_matches([' ', '\t']).len()].to_string()
            } else {
                String::new()
            }
        };
        // Did the change consume the whole buffer? If so, `normalize` below leaves
        // exactly one empty line, which *is* the reopened line — adding another
        // would leave a stray blank.
        let whole_buffer = lo == 0 && hi >= self.buffer().len_bytes();
        self.delete_range(lo, hi);
        self.buffer_mut().normalize();
        if whole_buffer {
            // The removal took every line, which enters the "no lines" state; but a
            // change keeps the line it reopens (vim writes it as one byte), so leave
            // that state as the insert below would have.
            self.buffer_mut().no_lines = false;
            if !indent.is_empty() {
                self.buffer_mut().insert(0, &indent);
            }
            self.cursor.line = 0;
            self.cursor.col = indent.len();
            // An indent nothing gets typed after is scrubbed on <Esc> (vim's did_ai).
            self.ai_open_line = (!indent.is_empty()).then_some(0);
            return;
        }
        // Reopen the empty line at `first_line`. When the block was the buffer's
        // tail, `first_line` now equals the line count, so `line_start` resolves to
        // end-of-buffer and the newline *appends* the line in place — rather than
        // the old `min(last_line())` clamp, which wrongly opened it before the
        // surviving last line.
        let target = first_line.min(self.buffer().line_count());
        let at = self.buffer().line_start(target);
        self.buffer_mut().insert(at, &format!("{indent}\n"));
        self.buffer_mut().normalize();
        self.cursor.line = target;
        self.cursor.col = indent.len();
        self.ai_open_line = (!indent.is_empty()).then_some(target);
    }

    pub(crate) fn visual_operate(&mut self, op: char) {
        // With a multi-cursor set placed, the operator runs over every cursor's own
        // selection as one undo group; this single-cursor body is the primary-only
        // path.
        if self.has_secondary_cursors() {
            self.visual_operate_multi(op);
            return;
        }
        // Only `y` and `zf` leave the text alone. The others reach it below through
        // their own helpers, not `apply_operator_to_range`'s check, so a read-only
        // buffer refuses them here; vim has ended Visual by then, as here.
        if op != 'y' && op != FOLD_OP && !self.modifiable() {
            self.record_visual_marks();
            self.refuse_edit();
            self.mode = Mode::Normal;
            self.reset_pending();
            self.clamp_cursor();
            return;
        }
        let (lo, hi, linewise, first_line) = self.visual_range();
        // Every visual operator leaves `` `< `` / `` `> `` on the selection it
        // consumed; the ones handled before the register check below record them
        // here (`d`/`y`/`c` record them once that check has passed).
        if matches!(
            op,
            '=' | '>' | '<' | FOLD_OP | LOWER_OP | UPPER_OP | TOGGLE_OP | COMMENT_OP
        ) {
            self.record_visual_marks();
        }
        // `=` reindents the selected lines; unlike d/y/c it neither yanks nor needs
        // the shared snapshot (`reindent_lines` takes its own), so handle it first.
        if op == '=' {
            let (first, last) = self.line_span(lo, hi);
            self.reindent_lines(first, last);
            self.mode = Mode::Normal;
            self.reset_pending();
            return;
        }
        // Visual `>`/`<` shift the selected lines — like `=`, no yank / register.
        // A count multiplies the shift (`2>` indents by two shiftwidths), matching
        // vim's visual shift. The cursor settles on the first line, then visual
        // mode exits.
        if op == '>' || op == '<' {
            // Stash the selection's shape so `.` reselects the same extent and
            // re-shifts (vim's visual `.`), captured before the buffer mutates.
            self.capture_visual_shape(op);
            let (first, last) = self.line_span(lo, hi);
            self.set_cursor_char(lo);
            self.shift_lines(first, last, op == '>', self.effective_count());
            self.mode = Mode::Normal;
            self.reset_pending();
            return;
        }
        // Visual `zf` folds the selected lines — like `=`, no yank / register; it
        // creates the fold and parks the cursor on its first line.
        if op == FOLD_OP {
            let (first, last) = self.line_span(lo, hi);
            self.create_fold(first, last);
            self.mode = Mode::Normal;
            self.reset_pending();
            return;
        }
        // Visual `u` / `U` / `~` (and their `gu` / `gU` / `g~` spellings) rewrite the
        // selection's case in place — like `=`, no yank / register. The cursor settles
        // on the selection start and the selection is dropped, as vim does.
        if matches!(op, LOWER_OP | UPPER_OP | TOGGLE_OP) {
            self.case_range(lo, hi, op);
            self.set_cursor_char(lo);
            self.mode = Mode::Normal;
            self.reset_pending();
            self.clamp_cursor();
            return;
        }
        // Visual `gc` toggles comments on the selected lines — like `=`, no yank /
        // register, its own undo step inside `toggle_comment_lines`.
        if op == COMMENT_OP {
            let (first, last) = self.line_span(lo, hi);
            self.toggle_comment_lines(first, last);
            self.mode = Mode::Normal;
            self.reset_pending();
            return;
        }
        // A read-only register target aborts the operation; vim beeps and stays
        // in visual mode with the selection intact. A clipboard target with no
        // provider aborts loudly, likewise leaving the selection untouched.
        if self.yank_write_blocked() {
            self.reset_pending();
            return;
        }
        // Stash the selection's shape for dot-repeat before it is consumed: a
        // visual `d`/`c` replays as a size-faithful reselect from the new cursor.
        if matches!(op, 'd' | 'c') {
            self.capture_visual_shape(op);
        }
        // Leaving Visual mode (by operating on the selection) sets the `` `< `` /
        // `` `> `` selection marks and the `` `[ `` / `` `] `` change bounds, both
        // from the pre-edit selection.
        self.record_visual_marks();
        self.record_change_bounds(lo, hi);
        self.push_undo();
        // `y` records a yank; `d`/`c` record a delete (ring / small-delete).
        if op == 'y' {
            self.yank_range(lo, hi, linewise);
        } else {
            self.delete_yank_range(lo, hi, linewise);
        }
        match op {
            'd' => {
                let before = self.buffer().line_count();
                self.delete_range(lo, hi);
                if linewise {
                    self.settle_after_linewise_delete(first_line);
                } else {
                    self.set_cursor_char(lo);
                }
                self.mode = Mode::Normal;
                self.clamp_cursor();
                self.report_line_delta(before);
            }
            'y' => {
                if linewise {
                    // A linewise selection's start is column 0 of its first line
                    // (vim's `oap->start.col = 0` for `V`), where the yank leaves
                    // the cursor.
                    self.cursor = Cursor {
                        line: first_line,
                        col: 0,
                    };
                } else {
                    self.set_cursor_char(lo);
                }
                self.mode = Mode::Normal;
                self.clamp_cursor();
            }
            'c' => {
                if linewise {
                    self.linewise_change(lo, hi, first_line);
                } else {
                    self.delete_range(lo, hi);
                    self.set_cursor_char_insert(lo);
                }
                self.mode = Mode::Insert;
                self.snapshot_taken = true;
            }
            _ => {}
        }
        self.reset_pending();
    }

    /// Capture the active visual selection's shape as a size-faithful dot-repeat
    /// stream ([`VisualShape`]), stashed in `pending_visual` for the commit point
    /// in [`Editor::input`]. Called before the buffer mutates, while
    /// `visual_anchor`/`cursor` still describe the selection. The synthesized keys
    /// reselect the same *extent* (line count, and column span on the last line)
    /// from wherever the cursor sits, rather than re-running the original motions —
    /// matching vim's visual `.`.
    fn capture_visual_shape(&mut self, op: char) {
        let linewise = self.mode == Mode::VisualLine;
        let a = self.visual_anchor;
        let b = self.cursor;
        let (start, end) = if (a.line, a.col) <= (b.line, b.col) {
            (a, b)
        } else {
            (b, a)
        };
        let rows = end.line - start.line;
        let mut keys = Vec::new();
        if linewise {
            keys.push(Key::char('V'));
            for _ in 0..rows {
                keys.push(Key::char('j'));
            }
        } else {
            keys.push(Key::char('v'));
            for _ in 0..rows {
                keys.push(Key::char('j'));
            }
            // The final line's column span. Single-line: extend right by the
            // selected width − 1. Multi-line: `j` only carried the start column
            // down, so snap to column 0 and walk out to the end column.
            let cols = if rows == 0 {
                self.grapheme_steps(start.line, start.col, end.col)
            } else {
                keys.push(Key::char('0'));
                self.grapheme_steps(end.line, 0, end.col)
            };
            for _ in 0..cols {
                keys.push(Key::char('l'));
            }
        }
        keys.push(Key::char(op));
        self.pending_visual = Some(VisualShape {
            keys,
            is_change: op == 'c',
        });
    }

    /// The number of grapheme steps (i.e. `l` presses) from byte column `from` to
    /// byte column `to` on `line` — how far a reselect must walk to span them.
    fn grapheme_steps(&self, line: usize, from: usize, to: usize) -> usize {
        let s = self.buffer().line(line);
        let mut col = from;
        let mut n = 0;
        while col < to {
            col = unicode::next_grapheme(&s, col);
            n += 1;
        }
        n
    }

    fn visual_range(&self) -> (usize, usize, bool, usize) {
        let linewise = self.mode == Mode::VisualLine;
        let (lo, hi, first_line) = self.visual_range_lw(linewise);
        (lo, hi, linewise, first_line)
    }

    /// The selection's `(lo, hi, first_line)` byte range between `visual_anchor`
    /// and the cursor, with `linewise` passed explicitly rather than read from
    /// `self.mode` — so a per-cursor operator sweep keeps using the right kind
    /// even after an editing `f` (visual `c`) has flipped the mode to Insert.
    pub(crate) fn visual_range_lw(&self, linewise: bool) -> (usize, usize, usize) {
        let a = self.visual_anchor;
        let b = self.cursor;
        if linewise {
            // Expand to cover any closed fold the selection touches — a linewise
            // operator over a collapsed fold takes the whole fold (vim's rule).
            let la = self.fold_line_start(min(a.line, b.line));
            let lb = self.fold_line_end(max(a.line, b.line));
            let lo = self.buffer().line_start(la);
            let hi = self
                .buffer()
                .line_start((lb + 1).min(self.buffer().line_count()));
            (lo, hi, la)
        } else {
            let ca = self.buffer().byte_at(a.line, a.col);
            let cb = self.buffer().byte_at(b.line, b.col);
            let lo = min(ca, cb);
            let hi = max(ca, cb) + 1;
            (lo, hi.min(self.last_char_idx().max(lo + 1)), 0)
        }
    }

    /// Per-cursor visual operator: apply `op` over **every** cursor's own
    /// selection (`anchor`..`head`) as a single undo group, then leave visual —
    /// `c` drops into Insert at every cursor, `d`/`y`/`=` settle back in Normal.
    /// The cursor heads survive into the next mode (the multi-cursor set persists).
    fn visual_operate_multi(&mut self, op: char) {
        // `d`/`y`/`c` write a register; a read-only or unavailable-clipboard target
        // aborts the whole operation, leaving the selection intact (vim beeps).
        if matches!(op, 'd' | 'y' | 'c') && self.yank_write_blocked() {
            self.reset_pending();
            return;
        }
        let linewise = self.mode == Mode::VisualLine;
        // Stamp the primary selection's `` `< `` / `` `> `` marks before leaving.
        self.record_visual_marks();
        // One undo group; `for_each_cursor` restores each cursor's own anchor into
        // `visual_anchor` so `visual_range_lw` brackets that cursor's selection.
        self.edit_each_cursor(|ed| ed.visual_operate_once(op, linewise));
        self.mode = if op == 'c' {
            Mode::Insert
        } else {
            Mode::Normal
        };
        self.clear_anchor_marks();
        self.reset_pending();
    }

    /// One cursor's slice of a multi-cursor visual operator: apply `op` over the
    /// selection between this cursor's `visual_anchor` and head. Reads no pending
    /// state and opens no undo group of its own — [`edit_each_cursor`] wraps the
    /// whole sweep in one.
    ///
    /// [`edit_each_cursor`]: Editor::edit_each_cursor
    pub(crate) fn visual_operate_once(&mut self, op: char, linewise: bool) {
        let (lo, hi, first_line) = self.visual_range_lw(linewise);
        self.apply_operator_to_range(op, lo, hi, linewise, first_line);
    }

    /// Visual-mode `r{char}` (reached as `ResolvedCommand::Replace` while
    /// `mode.is_visual()`): every character of the selection becomes `c` —
    /// each line's selected span is replaced by `c` repeated for its char
    /// count (linewise: the whole line), leaving newlines — and thus line
    /// structure — untouched, exactly as vim's visual `r` does. The cursor
    /// settles on the first replaced character (the selection's low end,
    /// vim's placement for both forward and backward selections), and visual
    /// mode exits. With a multi-cursor set placed, every cursor's own
    /// selection is replaced as one undo group.
    pub(crate) fn visual_replace(&mut self, c: char) {
        // A live terminal buffer is read-only — refuse like every other
        // text-changing operator (`replace_char` guards on its own path);
        // without this, visual `r` on a terminal buffer edits it freely.
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        if self.has_secondary_cursors() {
            self.visual_replace_multi(c);
            return;
        }
        let (lo, hi, linewise, first_line) = self.visual_range();
        self.record_visual_marks();
        self.push_undo();
        // `replace_range_in_place` records the `` `[ `` / `` `] `` bounds itself,
        // after the edit — see the note there.
        self.replace_range_in_place(c, lo, hi, linewise, first_line);
        self.mode = Mode::Normal;
        self.reset_pending();
    }

    fn visual_replace_multi(&mut self, c: char) {
        let linewise = self.mode == Mode::VisualLine;
        self.record_visual_marks();
        self.edit_each_cursor(|ed| ed.visual_replace_once(c, linewise));
        self.mode = Mode::Normal;
        self.clear_anchor_marks();
        self.reset_pending();
    }

    /// One cursor's slice of a multi-cursor visual `r`: replace the selection
    /// between this cursor's `visual_anchor` and head. Opens no undo group of
    /// its own — [`edit_each_cursor`] wraps the whole sweep in one. The `` `[ ``
    /// / `` `] `` change bounds are recorded per cursor by
    /// [`replace_range_in_place`](Self::replace_range_in_place) — after the edit,
    /// for the reason noted there.
    fn visual_replace_once(&mut self, c: char, linewise: bool) {
        let (lo, hi, first_line) = self.visual_range_lw(linewise);
        self.replace_range_in_place(c, lo, hi, linewise, first_line);
    }

    /// The shared body of visual `r{char}`: replace every character of `[lo,
    /// hi)` with `c`, per line. Iterated bottom-up so the byte offsets of
    /// earlier lines stay valid when `c` changes a line's byte width. The
    /// cursor settles on the first replaced character.
    fn replace_range_in_place(
        &mut self,
        c: char,
        lo: usize,
        hi: usize,
        linewise: bool,
        first_line: usize,
    ) {
        // Snap the selection to the current text: a visual selection held
        // across a later rope mutation can land off a grapheme boundary (or
        // past the end), and `slice(s..e)` then panics in ropey.
        let (lo, hi) = self.snap_range(lo, hi);
        let (first, last) = self.line_span(lo, hi);
        // How much the replaced text grew or shrank in bytes, summed over the
        // lines — `c` need not be as wide as what it replaces. Used below to
        // place the `` `] `` change bound on the *new* text.
        let mut delta: isize = 0;
        for line in (first..=last).rev() {
            let ls = self.buffer().line_start(line);
            let le = ls + self.buffer().line_len(line);
            // `le` already excludes the trailing newline, so a charwise span
            // ending past the line's last char (a selection that includes the
            // newline) is clipped back to the content.
            let (s, e) = if linewise {
                (ls, le)
            } else {
                (lo.max(ls), hi.min(le))
            };
            if e <= s {
                continue;
            }
            let n = self.buffer().text.slice(s..e).chars().count();
            let repl: String = std::iter::repeat_n(c, n).collect();
            delta += repl.len() as isize - (e - s) as isize;
            // One journaled edit per line, not a remove+insert pair: the pair
            // can't fold into a single delta (see [`Buffer::replace`]), so every
            // mirror consumer would take a full-text resync per replaced line.
            self.buffer_mut().replace(s..e, &repl);
        }
        // The `` `[ `` / `` `] `` bounds are recorded *after* the edit, unlike the
        // delete-shaped operators. Those record first because a deletion leaves
        // its marks at the deletion point; an in-place replacement instead drags
        // a mark sitting at the range's start along with the inserted text, so a
        // pre-edit record would leave BOTH bounds past the replacement.
        let new_hi = (hi as isize + delta).max(lo as isize) as usize;
        self.record_change_bounds(lo, new_hi);
        self.buffer_mut().modified = true;
        if linewise {
            self.cursor.line = first_line;
            self.cursor.col = 0;
        } else {
            self.set_cursor_char(lo);
        }
        self.clamp_cursor();
    }

    // ----- `'report'` feedback (vim's `msgmore` / yank message) ---------------

    /// Vim's `msgmore()`: report on the message line how the buffer's line count
    /// changed, given it held `before` lines when the command started. Silent
    /// unless the change *exceeds* `'report'` (default 2, so an everyday `dd` /
    /// `p` says nothing) and silent inside a `:global` pass or a multi-cursor
    /// sweep — both report their total once, at the end, rather than per step.
    ///
    /// The wording is vim's, asymmetric singular included: `1 more line` /
    /// `N more lines`, `1 line less` / `N fewer lines`.
    pub(crate) fn report_line_delta(&mut self, before: usize) {
        if self.in_global || self.report_suspended {
            return;
        }
        let after = self.buffer().line_count();
        let n = after.abs_diff(before);
        if n <= self.options.report {
            return;
        }
        self.echo(match (after > before, n) {
            (true, 1) => "1 more line".to_string(),
            (true, n) => format!("{n} more lines"),
            (false, 1) => "1 line less".to_string(),
            (false, n) => format!("{n} fewer lines"),
        });
    }

    /// The yank half of `'report'` — vim's `op_yank` message: `N lines yanked`,
    /// naming the target register when the yank chose one (`6 lines yanked into
    /// "a`). `text`/`linewise` are the slice that just reached the register.
    ///
    /// The count is the number of lines the yanked text *spans*, and a charwise
    /// yank that stays inside one line counts as **zero** — vim's rule, which is
    /// why `y$` never reports even at `report=0`.
    fn report_yank(&mut self, text: &str, linewise: bool) {
        if self.in_global || self.report_suspended {
            return;
        }
        let newlines = text.matches('\n').count();
        let lines = if linewise { newlines } else { newlines + 1 };
        // A single-line charwise yank is not worth a message at any `'report'`.
        let lines = if !linewise && lines == 1 { 0 } else { lines };
        if lines <= self.options.report {
            return;
        }
        let into = match self.pending.register {
            Some(r) => format!(" into \"{r}"),
            None => String::new(),
        };
        let plural = if lines == 1 { "line" } else { "lines" };
        self.echo(format!("{lines} {plural} yanked{into}"));
    }

    /// Snap `[lo, hi)` and extract it as register-bound text + its kind, or
    /// `None` when the range is empty.
    fn slice_for_register(
        &self,
        lo: usize,
        hi: usize,
        linewise: bool,
    ) -> Option<(String, RegKind)> {
        let (lo, hi) = self.snap_range(lo, hi);
        if lo >= hi {
            return None;
        }
        let text = self.buffer().text.slice(lo..hi).to_string();
        let kind = if linewise {
            RegKind::Line
        } else {
            RegKind::Char
        };
        Some((text, kind))
    }

    /// Yank `[lo, hi)` into the active register (the `"x` selection, or the
    /// unnamed register when none is selected), routing through vim's yank rules.
    fn yank_range(&mut self, lo: usize, hi: usize, linewise: bool) {
        if let Some((text, kind)) = self.slice_for_register(lo, hi, linewise) {
            self.collect_cursor_register(lo, &text, kind);
            let reg = self.pending.register;
            self.report_yank(&text, linewise);
            if is_clipboard_register(reg) {
                self.clipboard_write(text, kind);
            } else {
                self.registers.record_yank(reg, text, kind);
            }
        }
    }

    /// Capture `[lo, hi)` for a *delete* (or change): like `yank_range` but
    /// routed through the delete rules (numbered ring / small-delete register).
    /// Call this — never `yank_range` — before any operator that removes text.
    fn delete_yank_range(&mut self, lo: usize, hi: usize, linewise: bool) {
        if let Some((text, kind)) = self.slice_for_register(lo, hi, linewise) {
            self.collect_cursor_register(lo, &text, kind);
            let reg = self.pending.register;
            if is_clipboard_register(reg) {
                self.clipboard_write(text, kind);
            } else {
                let reg_one = self.op_reg_one;
                self.registers.record_delete(reg, text, kind, reg_one);
            }
        }
    }

    /// During a multi-cursor editing sweep, stash this cursor's yanked/deleted
    /// slice (keyed by its range start for document-order sorting) so a later
    /// multi-cursor paste can return each cursor its own text. A no-op outside a
    /// sweep (the collector is `None`). See [`Editor::cursor_registers`].
    fn collect_cursor_register(&mut self, at: usize, text: &str, kind: RegKind) {
        if let Some(collect) = self.cursor_register_collect.as_mut() {
            collect.push((
                at,
                RegisterCell {
                    text: text.to_string(),
                    kind,
                },
            ));
        }
    }

    /// Remove `[lo, hi)` bytes, recording undo and keeping the buffer invariant.
    fn delete_range(&mut self, lo: usize, hi: usize) {
        let (lo, hi) = self.snap_range(lo, hi);
        if lo >= hi {
            return;
        }
        // The multi-cursor sweep reads this to tell a cursor an edit SWALLOWED from
        // one it merely landed next to (see `edit_each_cursor`). Only a deletion can
        // swallow a cursor, and every deletion funnels through here, so this is the
        // one place it needs recording. Widened, never narrowed, within one `f`: a
        // verb that deletes twice (`c` = delete + reopen) must report the whole span.
        self.last_delete_span = Some(match self.last_delete_span.take() {
            Some(prev) => prev.start.min(lo)..prev.end.max(hi),
            None => lo..hi,
        });
        self.push_undo();
        self.buffer_mut().remove(lo..hi);
        self.buffer_mut().normalize();
        self.buffer_mut().modified = true;
    }

    /// Clamp a byte range into bounds and onto grapheme boundaries, so a
    /// motion-derived endpoint can never split a cluster (a no-op for ASCII).
    fn snap_range(&self, lo: usize, hi: usize) -> (usize, usize) {
        let hi = hi.min(self.buffer().len_bytes());
        let lo = self.grapheme_floor_abs(lo.min(hi));
        let hi = self.grapheme_ceil_abs(hi);
        (lo, hi)
    }

    pub(crate) fn delete_under_cursor(&mut self, count: usize) {
        let len = self.line_len();
        if len == 0 {
            return;
        }
        let lo = self.cursor_char();
        let line_end = self.buffer().byte_at(self.cursor.line, len);
        let (hi, _) = self.advance_graphemes(lo, count, line_end);
        self.delete_yank_range(lo, hi, false);
        self.delete_range(lo, hi);
        self.clamp_cursor();
    }

    pub(crate) fn delete_before_cursor(&mut self, count: usize) {
        if self.cursor.col == 0 {
            return;
        }
        // `count` characters back, not bytes.
        let hi = self.cursor_char();
        let line_start = self.buffer().line_start(self.cursor.line);
        let mut lo = hi;
        for _ in 0..count {
            if lo <= line_start {
                break;
            }
            lo = self.prev_grapheme_idx(lo);
        }
        let new_col = lo - line_start;
        self.delete_yank_range(lo, hi, false);
        self.delete_range(lo, hi);
        self.cursor.col = new_col;
        self.clamp_cursor();
    }

    /// The end of the line `count - 1` lines below the cursor's (clamped to the
    /// last line): where `{count}D` / `{count}C` / `{count}Y` stop, like `$`.
    fn count_eol_byte(&self, count: usize) -> usize {
        let last = self
            .cursor
            .line
            .saturating_add(count.max(1) - 1)
            .min(self.last_line());
        self.buffer().byte_at(last, self.buffer().line_len(last))
    }

    /// `{count}D`: delete from the cursor to the end of the line, and `count - 1`
    /// more lines (vim's `d$`). With `keep_col` (for `C`) the cursor stays where
    /// the text was cut, so the insert that follows opens there instead of on
    /// the last character left.
    pub(crate) fn delete_to_eol(&mut self, count: usize, keep_col: bool) {
        let lo = self.cursor_char();
        let hi = self.count_eol_byte(count);
        // `D` over several lines from the indent deletes them whole, like any
        // `d` whose last line has nothing left after it (vim's `op_delete`).
        let (lo_line, hi_line) = (self.cursor.line, self.buffer().byte_to_line(hi));
        if !keep_col && hi_line > lo_line && self.cursor.col <= self.first_non_blank(lo_line) {
            self.apply_linewise_operator('d', lo_line, hi_line);
            return;
        }
        if lo < hi {
            self.delete_yank_range(lo, hi, false);
            self.delete_range(lo, hi);
        }
        if keep_col {
            self.set_cursor_char_insert(lo);
        } else {
            self.clamp_cursor();
        }
    }

    /// `{count}Y`: yank from the cursor to the end of the line, `count - 1` lines
    /// down (neovim's `Y`, i.e. `y$`). The cursor does not move.
    pub(crate) fn yank_to_eol(&mut self, count: usize) {
        if self.yank_write_blocked() {
            return;
        }
        let lo = self.cursor_char();
        let hi = self.count_eol_byte(count);
        if lo < hi {
            self.record_change_bounds(lo, hi);
            self.yank_range(lo, hi, false);
        }
    }

    pub(crate) fn replace_char(&mut self, c: char, count: usize) {
        let len = self.line_len();
        let lo = self.cursor_char();
        let line_end = self.buffer().byte_at(self.cursor.line, len);
        let (hi, crossed) = self.advance_graphemes(lo, count, line_end);
        // `r` does nothing unless `count` whole characters remain on the line.
        if crossed < count {
            return;
        }
        self.push_undo();
        if c == '\n' {
            // `r<CR>`: the `count` characters become one line break, and under
            // 'autoindent' the new line takes this one's indent (vim's `nv_replace`).
            let indent = if self.buffer().options.autoindent {
                let line = self.buffer().line(self.cursor.line);
                line[..line.len() - line.trim_start_matches([' ', '\t']).len()].to_string()
            } else {
                String::new()
            };
            self.buffer_mut().remove(lo..hi);
            self.buffer_mut().insert(lo, &format!("\n{indent}"));
            self.buffer_mut().modified = true;
            self.cursor.line += 1;
            self.cursor.col = indent.len();
            self.clamp_cursor();
            return;
        }
        self.buffer_mut().remove(lo..hi);
        let repl: String = std::iter::repeat_n(c, count).collect();
        self.buffer_mut().insert(lo, &repl);
        self.buffer_mut().modified = true;
        self.cursor.col =
            (lo - self.buffer().line_start(self.cursor.line)) + (count - 1) * c.len_utf8();
        self.clamp_cursor();
    }

    /// Apply a Helix verb to the current (primary) selection **immediately** — no
    /// operator-pending wait. Helix selections are charwise, so the range is the
    /// `visual_anchor`..`cursor` span inclusive of the head (`visual_range_lw(false)`).
    /// `d`/`c`/`y` write a register; `>`/`<`/`=` act on the lines the selection
    /// touches; `~` switches case. Afterwards the mode returns to
    /// [`Mode::HelixNormal`] — `d`/`>`/`<`/`=` collapse the selection to a point at
    /// the cursor, `y`/`~` keep it, and `c` opens Insert (resuming Helix on `<Esc>`).
    ///
    /// With multiple selections placed (`C`/`s`/…), the verb runs over every
    /// selection as one undo group; this body is the single-selection path.
    pub(crate) fn helix_operate(&mut self, op: char) {
        if self.cursors_active() {
            self.helix_operate_multi(op);
            return;
        }
        // `d`/`c`/`y` write a register — a read-only or unavailable-clipboard target
        // aborts the whole verb, leaving the selection intact (as vim's visual does).
        if matches!(op, 'd' | 'c' | 'y') && self.yank_write_blocked() {
            return;
        }
        let (lo, hi, _first) = self.visual_range_lw(false);
        match op {
            // Yank keeps the selection and the cursor put (Helix leaves the selection
            // highlighted after a yank), so it can't go through `apply_operator_to_range`
            // (which moves the cursor to the range start).
            'y' => {
                self.record_change_bounds(lo, hi);
                self.yank_range(lo, hi, false);
                self.mode = Mode::HelixNormal;
            }
            // Switch case in place, keeping the selection.
            '~' => {
                self.toggle_case_range(lo, hi);
                self.mode = Mode::HelixNormal;
            }
            // `c` deletes then enters Insert; `d`/`>`/`<`/`=` mutate and settle in
            // Normal. All flow through the shared range operator (which yanks, guards
            // `modifiable`, and handles the empty-range change → Insert case).
            'c' => {
                self.apply_operator_to_range('c', lo, hi, false, 0);
                // `apply_operator_to_range` set Insert; `<Esc>` resumes HelixNormal
                // via `base_normal_mode`. Collapse the anchor so no stale span renders.
                self.visual_anchor = self.cursor;
            }
            'd' | '>' | '<' | '=' => {
                self.apply_operator_to_range(op, lo, hi, false, 0);
                self.mode = Mode::HelixNormal;
                self.visual_anchor = self.cursor;
            }
            _ => {}
        }
        self.helix_count = None;
        self.clamp_cursor();
    }

    /// Apply a Helix verb over **every** selection as one undo group. Helix
    /// selections share the visual selection's representation
    /// (`visual_anchor`/`cursor` + secondary [`CURSOR_NS`]/[`ANCHOR_NS`] extmarks),
    /// so the sweep reuses the visual multi-cursor machinery as-is:
    /// [`for_each_cursor`](Editor::for_each_cursor) pairs each cursor's own anchor
    /// into `visual_range_lw` in any mode that carries selections
    /// ([`Mode::shows_selection`] — visual *and* Helix). `d`/`>`/`<`/`=` collapse
    /// each selection to a point at its head; `c` opens a multi-cursor Insert;
    /// `y`/`~` keep the selections.
    fn helix_operate_multi(&mut self, op: char) {
        if matches!(op, 'd' | 'c' | 'y') && self.yank_write_blocked() {
            return;
        }
        let keep_selection = matches!(op, 'y' | '~');
        if op == '~' {
            self.edit_each_cursor(|ed| {
                let (lo, hi, _) = ed.visual_range_lw(false);
                ed.toggle_case_range(lo, hi);
            });
        } else {
            self.edit_each_cursor(|ed| ed.visual_operate_once(op, false));
        }
        self.mode = if op == 'c' {
            Mode::Insert
        } else {
            Mode::HelixNormal
        };
        // `d`/`>`/`<`/`=` collapse each selection to a point at its head; drop the
        // per-cursor anchors so no stale span renders. `y`/`~` keep the anchors.
        if !keep_selection && op != 'c' {
            self.clear_anchor_marks();
            self.visual_anchor = self.cursor;
        }
        self.helix_count = None;
        self.clamp_cursor();
    }

    /// Helix `p` / `P` — paste the register **after** / **before** the selection,
    /// rather than after the cursor character as vim does. Each selection is
    /// collapsed to a point at its high (`after`) or low (`!after`) end, then the
    /// shared vim paste runs there. With multiple selections, every selection pastes
    /// its **own** slice from the last multi-yank (via [`paste_multi`], keyed by
    /// document order) — or the unnamed register at each when the counts don't line
    /// up. The selections settle onto the paste points.
    pub(crate) fn helix_paste(&mut self, after: bool, count: usize) {
        // Collapse every selection to a point at the end it pastes against.
        let mut sel = self.selections();
        for r in &mut sel.ranges {
            let a = self.anchor_byte(r.anchor);
            let h = self.anchor_byte(r.head);
            let pt = self.cursor_at_byte(if after { a.max(h) } else { a.min(h) });
            r.anchor = pt;
            r.head = pt;
        }
        self.set_selections(&sel);

        if self.cursors_active() {
            // Each collapsed head is a paste point; `paste_multi` pairs each with its
            // own captured slice (ascending document order) when the counts match.
            self.paste_multi(after, count);
        } else {
            self.paste(after, count);
        }
        self.mode = Mode::HelixNormal;
        self.visual_anchor = self.cursor;
        self.helix_count = None;
        self.clamp_cursor();
    }

    /// Rewrite the case of every character in `[lo, hi)` in a single undo step —
    /// the engine behind `gu` / `gU` / `g~` (and visual `u` / `U` / `~`). `op` is one
    /// of [`LOWER_OP`] / [`UPPER_OP`] / [`TOGGLE_OP`]. The span is replaced wholesale
    /// so a width-changing case fold (`ß` → `SS`, `İ` → `i̇`) stays correct; the
    /// cursor is the caller's.
    pub(crate) fn case_range(&mut self, lo: usize, hi: usize, op: char) {
        let (lo, hi) = self.snap_range(lo, hi);
        if lo >= hi {
            return;
        }
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        self.push_undo();
        let recased: String = self
            .buffer()
            .text
            .slice(lo..hi)
            .to_string()
            .chars()
            .map(|c| match op {
                LOWER_OP => unicode::simple_lower(c),
                UPPER_OP => unicode::simple_upper(c),
                _ if c.is_uppercase() => unicode::simple_lower(c),
                _ if c.is_lowercase() => unicode::simple_upper(c),
                _ => c,
            })
            .collect();
        self.buffer_mut().remove(lo..hi);
        self.buffer_mut().insert(lo, &recased);
        self.buffer_mut().modified = true;
        // `'[` / `']` bracket the recased span, as vim's `op_tilde` leaves them.
        // Recorded AFTER the rewrite, and against the NEW length: the span is
        // replaced wholesale, so marks recorded first are collapsed onto the edit by
        // the remove and then dragged to its end by the insert — which is how the
        // visual spelling reported both marks past the last recased character while
        // the operator spelling set neither.
        self.record_change_bounds(lo, lo + recased.len());
    }

    /// Toggle the case of every character in `[lo, hi)` in a single undo step — the
    /// Helix `~` verb over a selection. The span is replaced wholesale, so a
    /// width-changing case fold stays correct; the cursor/selection are the caller's.
    pub(crate) fn toggle_case_range(&mut self, lo: usize, hi: usize) {
        let (lo, hi) = self.snap_range(lo, hi);
        if lo >= hi {
            return;
        }
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        self.push_undo();
        let swapped: String = self
            .buffer()
            .text
            .slice(lo..hi)
            .to_string()
            .chars()
            .map(|c| {
                if c.is_uppercase() {
                    c.to_lowercase().collect::<String>()
                } else if c.is_lowercase() {
                    c.to_uppercase().collect::<String>()
                } else {
                    c.to_string()
                }
            })
            .collect();
        self.buffer_mut().remove(lo..hi);
        self.buffer_mut().insert(lo, &swapped);
        self.buffer_mut().modified = true;
        self.clamp_cursor();
    }

    /// Helix `r{char}` — overwrite every character in each selection with `char`,
    /// preserving newlines (only real characters are replaced) and **keeping** the
    /// selection. Runs over every selection as one undo group when several are
    /// placed; the single-selection path is the common one.
    ///
    /// Like [`Editor::toggle_case_range`], the selection is unmoved: for the usual
    /// ASCII replacement the byte layout is unchanged, so the head/anchor stay
    /// exactly on their characters; a width-changing (multi-byte) replacement is
    /// re-clamped, matching `~`.
    pub(crate) fn helix_replace_selection(&mut self, c: char) {
        if self.cursors_active() {
            self.edit_each_cursor(|ed| {
                let (lo, hi, _) = ed.visual_range_lw(false);
                ed.helix_replace_range(lo, hi, c);
            });
        } else {
            let (lo, hi, _) = self.visual_range_lw(false);
            self.helix_replace_range(lo, hi, c);
        }
        self.mode = Mode::HelixNormal;
        self.helix_count = None;
        self.clamp_cursor();
    }

    /// Overwrite `[lo, hi)` character-for-character with `c`, leaving newlines
    /// intact, in one undo step — the Helix `r` core (a keep-selection in-place
    /// edit, like [`Editor::toggle_case_range`]). The caller owns the cursor.
    fn helix_replace_range(&mut self, lo: usize, hi: usize, c: char) {
        let (lo, hi) = self.snap_range(lo, hi);
        if lo >= hi {
            return;
        }
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        let replaced: String = self
            .buffer()
            .text
            .slice(lo..hi)
            .to_string()
            .chars()
            .map(|ch| if ch == '\n' { '\n' } else { c })
            .collect();
        self.push_undo();
        self.buffer_mut().remove(lo..hi);
        self.buffer_mut().insert(lo, &replaced);
        self.buffer_mut().modified = true;
    }

    /// Helix `R` — replace each selection with the last yank (the unnamed
    /// register), leaving the spliced text selected. With multiple selections every
    /// one receives the same register text (per-selection multi-yank pairing, as
    /// `p` does, is a future refinement); an empty register is a no-op.
    pub(crate) fn helix_replace_with_yanked(&mut self) {
        let Ok(Some((text, _kind))) = self.register_text(self.pending.register) else {
            return;
        };
        if self.cursors_active() {
            self.edit_each_cursor(|ed| ed.helix_splice_selection(&text));
        } else {
            self.helix_splice_selection(&text);
        }
        self.mode = Mode::HelixNormal;
        self.helix_count = None;
        self.clamp_cursor();
    }

    /// Replace this selection's span with `text`, leaving `text` selected (anchor at
    /// its start, head on its last grapheme). The per-selection core of Helix `R`;
    /// its own undo step is coalesced inside [`Editor::edit_each_cursor`].
    fn helix_splice_selection(&mut self, text: &str) {
        let (lo, hi, _) = self.visual_range_lw(false);
        let (lo, hi) = self.snap_range(lo, hi);
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        self.push_undo();
        self.buffer_mut().remove(lo..hi);
        self.buffer_mut().insert(lo, text);
        self.buffer_mut().modified = true;
        let end = lo + text.len();
        self.visual_anchor = self.cursor_at_byte(lo);
        let head = if end > lo {
            self.prev_grapheme_idx(end)
        } else {
            lo
        };
        self.cursor = self.cursor_at_byte(head);
    }

    /// Helix `J` — join the lines each selection spans into one (space-separated,
    /// leading whitespace of the joined lines collapsed), then collapse the
    /// selection to a point at the join. A single-line selection joins with the line
    /// below; `count` raises the floor on how many lines are pulled up. Runs over
    /// every selection as one undo group.
    pub(crate) fn helix_join(&mut self, count: usize) {
        if self.cursors_active() {
            self.edit_each_cursor(|ed| ed.helix_join_once(count));
        } else {
            self.helix_join_once(count);
        }
        self.mode = Mode::HelixNormal;
        self.clear_anchor_marks();
        self.visual_anchor = self.cursor;
        self.helix_count = None;
        self.clamp_cursor();
    }

    /// Join the lines this cursor's selection spans, delegating to the shared
    /// [`Editor::join_lines`] from the selection's top line. One selection's slice of
    /// Helix `J` (see [`Editor::helix_join`]); opens no undo group of its own.
    fn helix_join_once(&mut self, count: usize) {
        let top = self.visual_anchor.line.min(self.cursor.line);
        let bot = self.visual_anchor.line.max(self.cursor.line);
        let joins = (bot - top).max(count.max(1));
        self.cursor.line = top;
        self.cursor.col = 0;
        // `join_lines(n)` performs `n - 1` joins (min 1), so `+ 1` yields `joins`.
        self.join_lines(joins + 1);
    }

    pub(crate) fn toggle_case(&mut self, count: usize) {
        if self.cursor.col >= self.line_len() {
            return;
        }
        self.push_undo();
        for _ in 0..count {
            if self.cursor.col >= self.line_len() {
                break;
            }
            let idx = self.cursor_char();
            let c = self.char_at(idx);
            let swapped = if c.is_uppercase() {
                unicode::simple_lower(c)
            } else {
                unicode::simple_upper(c)
            }
            .to_string();
            self.buffer_mut().remove(idx..idx + c.len_utf8());
            self.buffer_mut().insert(idx, &swapped);
            let s = self.buffer().line(self.cursor.line);
            self.cursor.col = unicode::next_grapheme(&s, self.cursor.col);
        }
        self.buffer_mut().modified = true;
        self.clamp_cursor();
    }

    pub(crate) fn join_lines(&mut self, count: usize) {
        self.join_lines_with(count, true);
    }

    /// `J` (`spaces = true`) / `gJ` (`spaces = false`): join `count` lines (at
    /// least two) starting at the cursor's. `J` drops the next line's leading
    /// white space and puts one space at the joint — none when the line already
    /// ends in a blank, is empty, or the next line is empty or starts with `)`,
    /// as vim does. `gJ` joins the lines exactly as they are. The cursor lands on
    /// the last joint.
    pub(crate) fn join_lines_with(&mut self, count: usize, spaces: bool) {
        let joins = count.saturating_sub(1).max(1);
        self.push_undo();
        let first_len = self.line_len();
        let mut joined = false;
        // Whether the line last joined in (the cursor's, at first) ends in a blank —
        // vim's `endcurr1`, which an empty line resets.
        let mut ends_blank = first_len > 0
            && matches!(
                self.buffer()
                    .text
                    .byte(self.buffer().byte_at(self.cursor.line, first_len) - 1),
                b' ' | b'\t'
            );
        for _ in 0..joins {
            if self.cursor.line + 1 >= self.buffer().line_count() {
                break;
            }
            let cur_len = self.line_len();
            let eol = self.buffer().byte_at(self.cursor.line, cur_len);
            let next_start = self.buffer().line_start(self.cursor.line + 1);
            let mut ws_end = next_start;
            if spaces {
                // Remove the newline and any leading whitespace of the next line.
                while ws_end < self.last_char_idx() {
                    let c = self.char_at(ws_end);
                    if c == ' ' || c == '\t' {
                        ws_end += 1;
                    } else {
                        break;
                    }
                }
            }
            let next_first = self.char_at(ws_end);
            let next_eol = next_start + self.buffer().line_len(self.cursor.line + 1);
            let next_ends_blank =
                next_eol > ws_end && matches!(self.buffer().text.byte(next_eol - 1), b' ' | b'\t');
            self.buffer_mut().remove(eol..ws_end);
            if spaces && cur_len > 0 && !ends_blank && !matches!(next_first, '\n' | ')') {
                self.buffer_mut().insert_char(eol, ' ');
            }
            ends_blank = next_ends_blank;
            self.cursor.col = cur_len;
            joined = true;
        }
        self.buffer_mut().normalize();
        self.buffer_mut().modified = true;
        // vim's `do_join`: `` `[ `` at the first joint, `` `] `` past the joined line.
        if joined {
            let line = self.cursor.line;
            self.set_change_marks((line, first_len), (line, self.line_len()));
        }
        self.clamp_cursor();
    }

    pub(crate) fn open_line(&mut self, below: bool) {
        self.push_undo();
        // On a CLOSED fold, open outside it — below its last line, or above its
        // first — the same whole-fold rule every other linewise command follows.
        // Opening inside it is not merely misplaced: the new line is hidden by the
        // still-closed fold, the cursor snaps back to the fold's head, and
        // everything typed next lands on the head line instead.
        let line = if below {
            self.fold_line_end(self.cursor.line)
        } else {
            self.fold_line_start(self.cursor.line)
        };
        self.cursor.line = line;
        if below {
            let at = self.buffer().byte_at(line, self.buffer().line_len(line));
            self.buffer_mut().insert_char(at, '\n');
            self.cursor.line += 1;
        } else {
            let at = self.buffer().line_start(line);
            self.buffer_mut().insert_char(at, '\n');
        }
        self.buffer_mut().normalize();
        self.buffer_mut().modified = true;
        // Auto-indent the fresh line: treesitter, else copy-previous-line, else 0.
        // The `\n` is synced to the engine inside `indent_for` before it queries,
        // so the tree reflects the line being opened.
        let width = self.indent_for(self.cursor.line);
        self.cursor.col = self.set_line_indent(self.cursor.line, width);
        self.mode = Mode::Insert;
        self.snapshot_taken = true;
        // Arm the did_ai scrub: a nonzero auto-indent on the freshly-opened
        // (empty) line, untouched, so `<Esc>` with nothing typed clears it.
        self.ai_open_line = (width > 0).then_some(self.cursor.line);
    }

    /// Install the host clipboard backing the `"+` / `"*` registers. The server
    /// hands over a real OS provider at startup; a bare-core test leaves it
    /// `None` and selecting `"+` / `"*` then errors loudly.
    pub fn set_clipboard(&mut self, clipboard: Box<dyn Clipboard>) {
        self.clipboard = Some(clipboard);
    }

    /// Read the host clipboard backing `"+` / `"*` — a test seam (the plugin test
    /// framework's `t`/`btv.test.clipboard.peek`) and introspection point. `Ok(None)`
    /// with no provider installed or an empty clipboard.
    pub fn clipboard_contents(&self) -> Result<Option<(String, bool)>, String> {
        match self.clipboard.as_ref() {
            Some(c) => c.get(),
            None => Ok(None),
        }
    }

    /// Write the host clipboard as if an external app set it — the test seam that
    /// seeds `"+` / `"*` before a plugin reads them. A no-op with no provider.
    pub fn clipboard_seed(&self, text: &str, linewise: bool) -> Result<(), String> {
        match self.clipboard.as_ref() {
            Some(c) => c.set(text, linewise),
            None => Ok(()),
        }
    }

    /// Resolve the active register's contents for a paste. Read-only specials
    /// project from live editor state — `"%` the file name, `"/` the last search
    /// pattern, `":` the last ex command — the clipboard registers `"+` / `"*`
    /// read the injected provider, and every other name reads the stored register
    /// file. `Ok(None)` for an empty / absent register (paste does nothing).
    ///
    /// A clipboard that can't be read (its tool failed, or never answered) is
    /// reported here, and [`ReadFailed`] tells the caller it was: the caller must not
    /// then add its own "Nothing in register" over the real reason.
    pub(crate) fn register_text(
        &mut self,
        reg: Option<char>,
    ) -> Result<Option<(String, RegKind)>, ReadFailed> {
        if matches!(reg, Some('+') | Some('*')) {
            let Some(clipboard) = self.clipboard.as_ref() else {
                return Ok(None);
            };
            return match clipboard.get() {
                Ok(got) => Ok(got.map(|(text, linewise)| {
                    let kind = if linewise {
                        RegKind::Line
                    } else {
                        RegKind::Char
                    };
                    (text, kind)
                })),
                Err(e) => {
                    self.echo_err(e);
                    Err(ReadFailed)
                }
            };
        }
        Ok(self.stored_register_text(reg))
    }

    /// [`register_text`](Self::register_text) for every register but the clipboard
    /// ones, which it never reads (`None` for them): resolving these touches only
    /// editor state, so it is safe on any path, a per-tick one included.
    pub(crate) fn stored_register_text(&self, reg: Option<char>) -> Option<(String, RegKind)> {
        match reg {
            Some('%') => {
                let name = self.buffer_name(self.cur_buffer())?;
                (!name.is_empty()).then_some((name, RegKind::Char))
            }
            Some('/') => self
                .last_search
                .as_ref()
                .map(|(pat, _, _)| (pat.clone(), RegKind::Char)),
            Some(':') => self
                .ex_history
                .last()
                .map(|cmd| (cmd.clone(), RegKind::Char)),
            Some('.') => {
                // The last finished insert: while inserting, the one before this
                // session; otherwise this one, unless it typed nothing.
                let text = if self.mode.is_insert() || self.insert_text.is_empty() {
                    &self.last_insert_text
                } else {
                    &self.insert_text
                };
                (!text.is_empty()).then(|| (text.clone(), RegKind::Char))
            }
            Some('+') | Some('*') => None,
            _ => self.registers.get(reg).map(|c| (c.text.clone(), c.kind)),
        }
    }

    /// Write a yank/delete to the host clipboard (the `"+` / `"*` target). Mirrors
    /// the unnamed register too — vim sets `""` on any yank/delete regardless of
    /// the explicit target — so a plain `p` still works after `"+y`. With no
    /// provider installed, errors loudly rather than silently dropping the text.
    pub(crate) fn clipboard_write(&mut self, text: String, kind: RegKind) {
        let Some(clipboard) = self.clipboard.as_ref() else {
            self.echo(CLIPBOARD_UNAVAILABLE);
            return;
        };
        let result = clipboard.set(&text, kind == RegKind::Line);
        self.registers.set_api('"', text, kind, false);
        if let Err(e) = result {
            self.echo_err(e);
        }
    }

    /// The clipboard's text for `btv.clipboard.read` (`""` when it's empty), or the
    /// [`CLIPBOARD_UNAVAILABLE`] message when there is no provider.
    pub fn clipboard_read_text(&self) -> Result<String, String> {
        let Some(clipboard) = self.clipboard.as_ref() else {
            return Err(CLIPBOARD_UNAVAILABLE.to_string());
        };
        Ok(clipboard.get()?.map(|(text, _)| text).unwrap_or_default())
    }

    /// Put `text` on the clipboard for `btv.clipboard.write`, or the
    /// [`CLIPBOARD_UNAVAILABLE`] message when there is no provider. Unlike a `"+y`
    /// (see [`clipboard_write`](Self::clipboard_write)) it leaves the unnamed register
    /// alone, as vim's `setreg('+')` does.
    pub fn clipboard_write_text(&mut self, text: &str, linewise: bool) -> Result<(), String> {
        let Some(clipboard) = self.clipboard.as_ref() else {
            return Err(CLIPBOARD_UNAVAILABLE.to_string());
        };
        clipboard.set(text, linewise)
    }

    /// Whether the active register targets the clipboard but no provider is
    /// installed — the write must abort loudly instead of touching anything.
    fn clipboard_write_unavailable(&self) -> bool {
        is_clipboard_register(self.pending.register) && self.clipboard.is_none()
    }

    /// Whether the active register refuses writes (a read-only special). A
    /// yank/delete targeting one is aborted — vim beeps and changes nothing; with
    /// no bell, the abort is the whole signal. See [`is_readonly_register`].
    fn register_write_blocked(&self) -> bool {
        self.pending.register.is_some_and(is_readonly_register)
    }

    /// The shared abort guard in front of every register-writing operator
    /// (`d`/`c`/`y`, vim and Helix alike): true when the write cannot proceed — a
    /// read-only register target (silent, vim beeps), or a clipboard target with
    /// no provider (echoes [`CLIPBOARD_UNAVAILABLE`]). The caller bails, leaving
    /// the selection/text untouched.
    fn yank_write_blocked(&mut self) -> bool {
        if self.register_write_blocked() {
            return true;
        }
        if self.clipboard_write_unavailable() {
            self.echo(CLIPBOARD_UNAVAILABLE);
            return true;
        }
        false
    }

    /// The register file projected for the Lua `getreg` / `getregtype` mirror:
    /// every stored cell plus the read-only specials, as `(name, text,
    /// linewise)`. Names are the stored keys (lowercase / digit / symbol); the
    /// server pushes this before any Lua that can read registers.
    ///
    /// O(stored bytes), so the server gates it — see [`Editor::register_generation`]
    /// and [`Editor::register_specials`].
    pub fn register_mirror(&self) -> Vec<(char, String, bool)> {
        let mut out: Vec<(char, String, bool)> = self
            .registers
            .entries()
            .into_iter()
            .map(|(name, text, kind)| (name, text.to_string(), kind == RegKind::Line))
            .collect();
        out.extend(self.register_specials());
        out
    }

    /// The **read-only special** registers (`%` `/` `:` `.`) as the mirror carries
    /// them. Split out of [`Editor::register_mirror`] because they are the half of
    /// it the write counter cannot see: they are resolved from live editor state
    /// (buffer name, last search, last command line, last insert) rather than
    /// stored in the register file, so a mirror gated on
    /// [`register_generation`](Self::register_generation) alone would freeze them.
    /// They are short and few, so the server compares them literally each tick and
    /// only pays for the (unbounded) stored cells when something actually moved.
    pub fn register_specials(&self) -> Vec<(char, String, bool)> {
        let mut out = Vec::new();
        for name in ['%', '/', ':', '.'] {
            if let Some((text, kind)) = self.stored_register_text(Some(name)) {
                if !text.is_empty() {
                    out.push((name, text, kind == RegKind::Line));
                }
            }
        }
        out
    }

    /// The register file's write counter: unchanged between two reads means no
    /// *stored* register was written in between (the read-only specials move
    /// independently — see [`register_specials`](Self::register_specials)). The
    /// mirror push gates on it so typing never re-copies a yanked file.
    pub fn register_generation(&self) -> u64 {
        self.registers.generation()
    }

    /// Apply a `vim.fn.setreg` write to the register file. The Lua bridge has
    /// already rejected read-only specials and resolved uppercase/`a`-flag into
    /// `append`, so this is the mechanical store (the black hole `'_'` discards
    /// inside [`Registers::set_api`]).
    pub fn set_register_api(&mut self, name: char, text: String, linewise: bool, append: bool) {
        // The search register is not a register cell at all — it *is* the editor's
        // last search pattern, so a write arms that (neovim's `@/`), and a read
        // projects back out of it.
        if name == '/' {
            self.set_search_pattern(&text);
            return;
        }
        let kind = if linewise {
            RegKind::Line
        } else {
            RegKind::Char
        };
        // `"+` / `"*` are the clipboard, which Lua reaches through `btv.clipboard`; the
        // register API refuses them before queueing, so a write here is a bug upstream.
        if is_clipboard_register(Some(name)) {
            self.echo(format!(
                "E354: register '{name}' is the clipboard: use btv.clipboard.write()"
            ));
            return;
        }
        self.registers.set_api(name, text, kind, append);
    }

    pub(crate) fn paste(&mut self, after: bool, count: usize) {
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        let reg = self.pending.register;
        // A clipboard paste with no provider errors loudly rather than silently
        // pasting the unnamed register's contents instead.
        if self.clipboard_write_unavailable() {
            self.echo(CLIPBOARD_UNAVAILABLE);
            return;
        }
        let (text, linewise) = match self.register_text(reg) {
            Ok(Some((text, kind))) if !text.is_empty() => (text, kind == RegKind::Line),
            // The clipboard couldn't be read and has said why; an E353 would hide it.
            Err(_) => return,
            // An explicitly-named but empty/unreadable register reports loudly (vim's
            // E353, as `:put` does) instead of a silent no-op — notably `"+p` when the
            // clipboard couldn't be read yet (e.g. a browser that hasn't granted
            // clipboard access on a fresh load). A bare `p` with nothing yanked stays a
            // quiet no-op, matching vim's unnamed-register feel.
            _ => {
                if let Some(name) = reg {
                    self.echo(format!("E353: Nothing in register {name}"));
                }
                return;
            }
        };
        self.paste_text(&text, linewise, count, after);
    }

    /// `p` / `P` over a **selection** (vim's `v_p`): delete the selected text and
    /// put the register in its place, `count` times.
    ///
    /// Three things make this more than delete-then-paste:
    ///
    /// - **The source text is resolved first.** The delete writes the unnamed
    ///   register, so reading it afterwards would put back the very text just
    ///   removed on a plain (unnamed) `p`.
    /// - **The replaced text goes to the unnamed register**, whichever register was
    ///   put from — vim's rule, and what makes `"ap` over a selection leave `"a`
    ///   intact while `""` holds what it displaced.
    /// - **The insert is placed by byte offset, not by the post-delete cursor.**
    ///   `lo` is where the selection began, which is exactly where the replacement
    ///   belongs — including when the selection ran to the end of the buffer, where
    ///   "above the line the cursor settled on" would be a line too high.
    ///
    /// The four selection/register kind combinations follow vim: a linewise
    /// register replacing a charwise selection splits the line (the text either
    /// side of the selection keeps its own line), and a charwise register replacing
    /// a linewise selection becomes a line of its own.
    pub(crate) fn visual_paste(&mut self, count: usize, keep_registers: bool) {
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        // Resolved *before* the delete — see the doc comment. An empty / unreadable
        // register leaves the selection alone (vim beeps); an explicitly named one
        // reports, as `paste` does.
        let (text, kind) = match self.register_text(self.pending.register) {
            Ok(Some((text, kind))) if !text.is_empty() => (text, kind),
            read => {
                // A failed clipboard read has already said why.
                if let (Ok(_), Some(name)) = (read, self.pending.register) {
                    self.echo(format!("E353: Nothing in register {name}"));
                }
                self.reset_pending();
                return;
            }
        };
        if self.paste_too_long(&text, count) {
            self.reset_pending();
            return;
        }
        let (lo, hi, linewise, _first_line) = self.visual_range();

        // Leaving Visual mode by operating on the selection stamps `` `< ``/`` `> ``
        // and the change bounds, exactly as an operator does.
        self.record_visual_marks();
        self.record_change_bounds(lo, hi);
        self.push_undo();

        // `p` records the replaced text as a delete (unnamed plus `"1`/`"-`); `P`
        // leaves every register as it was.
        if !keep_registers {
            if let Some((replaced, replaced_kind)) = self.slice_for_register(lo, hi, linewise) {
                self.registers
                    .record_delete(None, replaced, replaced_kind, false);
            }
        }
        self.delete_range(lo, hi);

        let chunk = text.repeat(count);
        let reg_linewise = kind == RegKind::Line;
        match (linewise, reg_linewise) {
            // Whole lines for whole lines: the register's text already ends in a
            // newline, so it drops straight into the hole the delete left.
            (true, true) => self.insert_lines_at(lo, &chunk),
            // A charwise register over whole lines becomes a line of its own.
            (true, false) => self.insert_lines_at(lo, &format!("{chunk}\n")),
            // Charwise into charwise: the text lands where the selection was, and
            // the cursor on its last character (vim's `p`).
            (false, false) => {
                let last_len = chunk.len() - crate::unicode::prev_grapheme(&chunk, chunk.len());
                self.buffer_mut().insert(lo, &chunk);
                self.buffer_mut().normalize();
                self.set_cursor_char((lo + chunk.len()).saturating_sub(last_len));
            }
            // Whole lines into part of a line: the line splits at the selection, so
            // what was left of it and what was right of it each keep a line.
            (false, true) => self.insert_lines_at(lo, &format!("\n{chunk}")),
        }
        self.buffer_mut().modified = true;
        self.buffer_mut().normalize();
        self.mode = Mode::Normal;
        self.clamp_cursor();
        self.reset_pending();
    }

    /// Apply a bracketed paste in a mode where typed keys are *commands* — neovim's
    /// `vim.paste`: Normal mode (and the Helix / multi-cursor command modes) puts
    /// `text` charwise after the cursor, Visual mode replaces the selection with it.
    /// The payload never becomes keys, so clipboard text such as `:lua …<CR>` lands
    /// as text instead of running. Registers are left alone. Returns `false` for the
    /// modes whose paste stays a key stream (Insert has [`Editor::paste_literal`];
    /// Select mode types it over the selection and goes on in Insert, as typing does;
    /// the command line, a terminal job, Replace mode and a grabbing menu are the
    /// server's).
    pub fn paste_put(&mut self, text: &str) -> bool {
        let selecting = self.mode.is_visual();
        let commanding = matches!(
            self.mode,
            Mode::Normal | Mode::MultiCursor | Mode::HelixNormal | Mode::HelixSelect
        );
        if !(selecting || commanding) || self.menu_grabs_input() {
            return false;
        }
        self.reset_pending();
        if !self.modifiable() {
            self.refuse_edit();
            return true;
        }
        if text.is_empty() || self.paste_too_long(text, 1) {
            return true;
        }
        self.mouse_dragging = false;
        self.dismiss_transient_content_float();
        self.close_transient_doc_floats();
        let pre_tick = self.buffer().changedtick;
        if selecting {
            let (lo, hi, linewise, _first_line) = self.visual_range();
            self.record_visual_marks();
            self.record_change_bounds(lo, hi);
            self.push_undo();
            self.delete_range(lo, hi);
            if linewise {
                self.insert_lines_at(lo, &format!("{text}\n"));
            } else {
                let last_len = text.len() - crate::unicode::prev_grapheme(text, text.len());
                self.buffer_mut().insert(lo, text);
                self.buffer_mut().normalize();
                self.set_cursor_char((lo + text.len()).saturating_sub(last_len));
            }
            self.buffer_mut().modified = true;
            self.buffer_mut().normalize();
            self.mode = Mode::Normal;
            self.clamp_cursor();
        } else {
            self.paste_text(text, false, 1, true);
        }
        self.settle_after_edit(pre_tick);
        true
    }

    /// Refuse a put whose `count` copies of `text` would exceed 64 MiB (vim's
    /// `E1240`, with a bound far below its `MAXCOL`): a `99999999p` would otherwise
    /// freeze the editor building the text, or abort it outright when the
    /// allocation fails. A single copy is never refused — it is no larger than
    /// the register or paste that already holds it.
    fn paste_too_long(&mut self, text: &str, count: usize) -> bool {
        const MAX_PUT_BYTES: usize = 64 << 20;
        if count > 1
            && text
                .len()
                .checked_mul(count)
                .is_none_or(|n| n > MAX_PUT_BYTES)
        {
            self.echo("E1240: Resulting text too long");
            return true;
        }
        false
    }

    /// Insert a linewise `chunk` at byte offset `at` and park the cursor on the
    /// first non-blank of the first line it added — the shared tail of the
    /// line-shaped [`Editor::visual_paste`] combinations.
    fn insert_lines_at(&mut self, at: usize, chunk: &str) {
        let before = self.buffer().line_count();
        self.buffer_mut().insert(at, chunk);
        self.buffer_mut().normalize();
        // `at` is a line start for a linewise selection, and mid-line for the split
        // case — where the first *added* line is the one after it.
        let line = self.buffer().byte_to_line(at);
        let landed = if chunk.starts_with('\n') {
            line + 1
        } else {
            line
        };
        self.cursor.line = landed.min(self.buffer().line_count().saturating_sub(1));
        self.cursor.col = self.first_non_blank(self.cursor.line);
        self.report_line_delta(before);
    }

    /// Insert register-resolved `text` at the cursor `count` times — the body of
    /// [`Editor::paste`] once the source text and its line/char kind are known.
    /// Split out so a multi-cursor paste can feed each cursor its own per-cursor
    /// register text (see [`Editor::cursor_registers`]) through the same logic.
    pub(crate) fn paste_text(&mut self, text: &str, linewise: bool, count: usize, after: bool) {
        if text.is_empty() || self.paste_too_long(text, count) {
            return;
        }
        // The chokepoint for every put, including the middle-click paste, which
        // reaches here from the mouse engine without passing a command's own check.
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        let before = self.buffer().line_count();
        self.push_undo();
        if linewise {
            let at = if after {
                self.buffer()
                    .line_start((self.cursor.line + 1).min(self.buffer().line_count()))
            } else {
                self.buffer().line_start(self.cursor.line)
            };
            let chunk = text.repeat(count);
            self.buffer_mut().insert(at, &chunk);
            // `'[` / `']` bracket what was just PUT, so `` `[ `` jumps to the paste
            // and `` v`] `` selects it. Recorded AFTER the insert (unlike the operator
            // path, which records before so the edit collapses them): here the marks
            // belong to text that only exists once the insert has landed. The trailing
            // newline is excluded so `']` is the last real character of the last pasted
            // line rather than the line break after it.
            let pasted_end = at + chunk.len();
            self.record_change_bounds(at, pasted_end.saturating_sub(1).max(at + 1));
            self.buffer_mut().normalize();
            self.cursor.line = if after {
                self.cursor.line + 1
            } else {
                self.cursor.line
            };
            self.cursor.col = self.first_non_blank(self.cursor.line);
        } else {
            let len = self.line_len();
            let cur = self.cursor_char();
            let line_end = self.buffer().byte_at(self.cursor.line, len);
            // Paste *after* lands past the whole grapheme under the cursor, never
            // between a base char and its combining mark.
            let at = if after && len > 0 {
                self.next_grapheme_idx(cur).min(line_end)
            } else {
                cur
            };
            let chunk = text.repeat(count);
            // Byte length of the chunk's final grapheme, so the cursor lands on
            // it (not on a trailing combining mark) — vim leaves it on the last
            // pasted character.
            let last_len = chunk.len() - unicode::prev_grapheme(&chunk, chunk.len());
            let end = at + chunk.len();
            self.buffer_mut().insert(at, &chunk);
            // The charwise half of the same rule: `'[` on the first pasted character,
            // `']` on the last.
            self.record_change_bounds(at, end);
            self.set_cursor_char(end.saturating_sub(last_len));
        }
        self.buffer_mut().normalize();
        self.buffer_mut().modified = true;
        self.clamp_cursor();
        self.report_line_delta(before);
    }

    /// `p`/`P` with a multi-cursor set active. When the per-cursor register set
    /// from the last multi-cursor yank/delete still matches the live cursor count,
    /// each cursor pastes its **own** captured text (so `yy`+`p` over two cursors
    /// duplicates each line under itself, not one line under both). Otherwise — a
    /// single-source yank, or the set changed — every cursor pastes the active
    /// register, vim's plain `p` broadcast to all.
    pub(crate) fn paste_multi(&mut self, after: bool, count: usize) {
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        let mut positions = self.secondary_cursor_bytes();
        positions.push(self.cursor_char());
        positions.sort_unstable();
        if positions.len() == self.cursor_registers.len() {
            // Pair each cursor (ascending) with its own captured slice. Visiting
            // highest-byte-first (inside `edit_each_cursor`/`for_each_cursor`) means
            // a paste never shifts a not-yet-visited lower cursor, so the original
            // position is still the live one when we look it up.
            let by_pos: std::collections::HashMap<usize, RegisterCell> = positions
                .into_iter()
                .zip(self.cursor_registers.iter().cloned())
                .collect();
            self.edit_each_cursor(move |ed| {
                if let Some(cell) = by_pos.get(&ed.cursor_char()) {
                    ed.paste_text(&cell.text, cell.kind == RegKind::Line, count, after);
                }
            });
        } else {
            self.edit_each_cursor(|ed| ed.paste(after, count));
        }
    }
}
