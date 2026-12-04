//! Bracketed paste — the client's "the user hit Cmd/Ctrl+V" input batch.
//!
//! A paste is delivered as one key-notation feed wrapped in `<PasteStart>` …
//! `<PasteEnd>` (what `bemtvi_view::encode_paste` emits), which puts the editor
//! in paste mode for the span: the payload is inserted **literally**, so none of
//! the reactive insert-mode machinery — auto-indent on `<CR>` (treesitter,
//! `smartindent`, `autoindent`), soft-tab expansion, auto-pairs — fires and
//! mangles text that already carries its own indentation.
//!
//! These run on a plain (no-grammar) buffer with `smartindent` / `autoindent`,
//! which are the *same* `indent_for` chain treesitter's verdict fronts — so the
//! grammar case is covered by the same suppression.

use crate::support::*;

/// The exact notation a client sends for a paste of `text` — the Rust encoder the
/// TUI/GUI use, so these tests exercise the real wire form rather than a guess.
fn paste(text: &str) -> String {
    bemtvi_view::encode_paste(text)
}

// ===== the reported bug ======================================================

#[tokio::test]
async fn paste_of_indented_text_keeps_its_own_indentation() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab smartindent<CR>");
    // Already-indented text: every `<CR>` in the payload would otherwise pick up
    // an auto-indent that stacks *on top of* the pasted line's own leading
    // whitespace, so each successive line drifts further right.
    feed(&rpc, "i");
    feed(
        &rpc,
        &paste("def f():\n    if x:\n        return 1\n    return 0\n"),
    );
    feed(&rpc, "<Esc>");
    assert_eq!(
        lines(&rpc).await,
        vec![
            "def f():",
            "    if x:",
            "        return 1",
            "    return 0",
            ""
        ],
    );
}

#[tokio::test]
async fn paste_of_indented_text_under_autoindent_keeps_its_own_indentation() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab autoindent<CR>");
    feed(&rpc, "i");
    feed(&rpc, &paste("    alpha\n        beta\n    gamma"));
    feed(&rpc, "<Esc>");
    assert_eq!(
        lines(&rpc).await,
        vec!["    alpha", "        beta", "    gamma"],
    );
}

#[tokio::test]
async fn paste_into_an_indented_line_does_not_re_indent_the_payload() {
    // Pasting at a cursor that already sits inside an indented block: the first
    // line joins where the cursor is, and the rest keep exactly the columns they
    // carried — the indent of the surrounding code is not added to them.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab smartindent<CR>");
    feed(&rpc, "iif x {<CR>");
    feed(&rpc, &paste("a();\n  b();\nc();"));
    feed(&rpc, "<Esc>");
    assert_eq!(
        lines(&rpc).await,
        vec!["if x {", "    a();", "  b();", "c();"],
    );
}

// ===== tabs stay tabs ========================================================

#[tokio::test]
async fn pasted_tabs_stay_literal_tabs_under_expandtab() {
    // A `\t` in the payload is a literal character of the pasted text, not a
    // `<Tab>` keypress: `expandtab` / `softtabstop` must not rewrite it into
    // spaces (vim's `'paste'` resets `expandtab` for exactly this reason).
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab<CR>");
    feed(&rpc, "i");
    feed(&rpc, &paste("\tone\n\t\ttwo"));
    feed(&rpc, "<Esc>");
    assert_eq!(lines(&rpc).await, vec!["\tone", "\t\ttwo"]);
}

// ===== auto-pairs stay out of it ============================================

#[tokio::test]
async fn paste_does_not_fire_autopairs() {
    // Auto-pairs would insert a closer for every opener in the payload — which
    // already has its own closers — doubling them.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab autopairs<CR>");
    feed(&rpc, "i");
    feed(&rpc, &paste("f(a, [b], \"c\")"));
    feed(&rpc, "<Esc>");
    assert_eq!(lines(&rpc).await, vec!["f(a, [b], \"c\")"]);
}

#[tokio::test]
async fn paste_does_not_fire_the_smartindent_electric_dedent() {
    // A `}` at the head of a pasted line is text, not a typed closing bracket, so
    // the electric re-indent must not snap the line to its opener's column.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab smartindent<CR>");
    feed(&rpc, "i");
    feed(&rpc, &paste("if x {\n  body\n  }\n"));
    feed(&rpc, "<Esc>");
    assert_eq!(lines(&rpc).await, vec!["if x {", "  body", "  }", ""]);
}

// ===== the flag doesn't leak ================================================

#[tokio::test]
async fn typing_after_a_paste_auto_indents_again() {
    // Paste mode lasts exactly as long as the payload: the `<CR>` the user types
    // *after* the pasted `{` still opens an indented block, and the `}` they type
    // still snaps back — the payload's own line break did neither.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab smartindent<CR>");
    feed(&rpc, "i");
    feed(&rpc, &paste("if x {\n  pasted"));
    feed(&rpc, "<CR>typed<CR>}<Esc>");
    assert_eq!(
        lines(&rpc).await,
        vec!["if x {", "  pasted", "  typed", "}"],
    );
}

#[tokio::test]
async fn an_unterminated_paste_does_not_wedge_the_editor() {
    // A paste is always one batch, so a `<PasteStart>` with no `<PasteEnd>` can only
    // come from a truncated or malformed feed. It must not leave paste mode latched
    // on — auto-indent (and the popup, and auto-pairs) would silently stay dead for
    // the rest of the session with nothing to point at.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab smartindent<CR>");
    feed(&rpc, "i<PasteStart>if x {");
    // A separate batch: the span is already closed, so this `<CR>` indents normally.
    feed(&rpc, "<CR>body<Esc>");
    assert_eq!(lines(&rpc).await, vec!["if x {", "    body"]);
}

// ===== the payload is one edit, not a burst of typing =========================

#[tokio::test]
async fn dot_repeat_of_a_pasted_insert_replays_it_verbatim() {
    // `.` replays the change's recorded key stream. The paste is recorded *with*
    // its brackets, so the replay re-enters paste mode; without them it would replay
    // the payload as ordinary typing and auto-indent every line of it a second time.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab smartindent<CR>");
    feed(&rpc, "i");
    feed(&rpc, &paste("if x {\n    body\n}"));
    feed(&rpc, "<Esc>");
    assert_eq!(lines(&rpc).await, vec!["if x {", "    body", "}"]);

    feed(&rpc, ".");
    assert_eq!(
        lines(&rpc).await,
        vec!["if x {", "    body", "if x {", "    body", "}}"],
    );
}

#[tokio::test]
async fn a_pasted_payload_cannot_fire_an_insert_mode_mapping() {
    // The classic `jk`-to-escape config. A paste containing "jk" is text, and text
    // that never becomes keys cannot match a mapping — so it lands in the buffer
    // instead of dropping the user out of Insert mode mid-payload.
    let (rpc, _incoming) = start(None).await;
    exec_lua(&rpc, "btv.keymap.set('i', 'jk', '<Esc>')").await;
    feed(&rpc, "i");
    feed(&rpc, &paste("a jk b"));
    feed(&rpc, "<Esc>");
    assert_eq!(lines(&rpc).await, vec!["a jk b"]);
}

#[tokio::test]
async fn the_whole_payload_lands_as_a_single_undo_step() {
    // One `u` takes the entire paste back. (The insert session would group it either
    // way — this pins that the single-edit fast path still rides that session's undo
    // snapshot rather than opening one of its own.)
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ianchor<Esc>");
    feed(&rpc, "o");
    feed(&rpc, &paste("one\ntwo\nthree"));
    feed(&rpc, "<Esc>");
    assert_eq!(lines(&rpc).await, vec!["anchor", "one", "two", "three"]);
    feed(&rpc, "u");
    assert_eq!(lines(&rpc).await, vec!["anchor"]);
}

#[tokio::test]
async fn a_large_paste_is_applied_as_one_edit_not_one_per_character() {
    // The editor must never freeze: a paste is one edit, so its cost is the size of
    // the text — not the per-keystroke settle (folds, viewport, decor) multiplied by
    // every character in it. A 2000-line file-sized paste took ~250ms of per-key
    // settle before this became a single insert.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab smartindent<CR>");
    let payload: String = (0..2000)
        .map(|i| format!("    line {i} with some content here\n"))
        .collect();
    feed(&rpc, "i");
    let started = std::time::Instant::now();
    feed(&rpc, &paste(&payload));
    let got = lines(&rpc).await;
    let elapsed = started.elapsed();
    assert_eq!(got.len(), 2001, "every pasted line landed");
    assert_eq!(got[1], "    line 1 with some content here");
    // Generous by two orders of magnitude against the per-key cost, so this fails on
    // a regression to per-character dispatch without flaking on a loaded CI box.
    assert!(
        elapsed < std::time::Duration::from_secs(1),
        "2000-line paste took {elapsed:?} — back to per-character dispatch?",
    );
}

// ===== the fallback: modes that must stay a key stream =======================

#[tokio::test]
async fn replace_mode_paste_overtypes_and_still_keeps_its_indentation() {
    // Replace mode declines the single-edit path — overtyping is per-character
    // behaviour — so the payload is replayed as keys *inside* a paste span. Slower,
    // identical text: the payload overtypes the line it lands on, and its own
    // indentation survives.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab smartindent<CR>");
    feed(&rpc, "iXXXXXXXXXXXX<Esc>0");
    feed(&rpc, "R");
    feed(&rpc, &paste("if x {\n    body\n}"));
    feed(&rpc, "<Esc>");
    assert_eq!(lines(&rpc).await, vec!["if x {", "    body", "}"]);
}

#[tokio::test]
async fn a_paste_into_the_command_line_still_types_into_it() {
    // The command line takes the payload as one edit too (`paste_cmdline`), and
    // it lands exactly as typing it would.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione<CR>two<CR>three<Esc>");
    feed(&rpc, ":");
    feed(&rpc, &paste("2d"));
    feed(&rpc, "<CR>");
    assert_eq!(lines(&rpc).await, vec!["one", "three"]);
}

#[tokio::test]
async fn dot_repeat_of_a_fallback_mode_paste_also_replays_it_verbatim() {
    // The key-replay path records the span markers too, so `.` re-enters paste mode
    // there as well — Replace mode's paste repeats without re-indenting.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":set expandtab smartindent<CR>");
    feed(&rpc, "R");
    feed(&rpc, &paste("if x {\n    body"));
    feed(&rpc, "<Esc>");
    assert_eq!(lines(&rpc).await, vec!["if x {", "    body"]);
    feed(&rpc, ".");
    assert_eq!(
        lines(&rpc).await,
        vec!["if x {", "    bodif x {", "    body"],
    );
}

#[tokio::test]
async fn put_sets_the_change_marks_to_the_pasted_text() {
    // `p` / `P` must leave `'[` and `']` bracketing what was just PUT — that is what
    // makes `` `[ `` jump to the paste and `` v`] `` select it, and what `gp`-style
    // workflows and plugins reading the change span rely on. They were never
    // touched by the put at all: the marks left over from the yank stayed, and an
    // insertion above them merely shifted them down, so `` `[ `` after `yyP` landed
    // on the ORIGINAL line rather than the pasted copy.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione<CR>two<CR>three<CR>four<Esc>");

    // Linewise `P` pastes above: the copy is line 3, the original moves to 4.
    feed(&rpc, "3GyyP");
    assert_eq!(cursor(&rpc).await, (3, 0), "P lands on the pasted line");
    feed(&rpc, "G`[");
    assert_eq!(cursor(&rpc).await.0, 3, "`[ is the first pasted line");
    feed(&rpc, "G`]");
    assert_eq!(cursor(&rpc).await.0, 3, "`] is the last pasted line");

    // Linewise `p` pastes below: the copy is the line after the cursor.
    feed(&rpc, "u");
    feed(&rpc, "3Gyyp");
    feed(&rpc, "gg`[");
    assert_eq!(
        cursor(&rpc).await.0,
        4,
        "`[ is the pasted line, not the source"
    );

    // A multi-line register brackets the whole run.
    feed(&rpc, "u");
    feed(&rpc, "1Gy2j");
    feed(&rpc, "Gp");
    feed(&rpc, "gg`[");
    assert_eq!(cursor(&rpc).await.0, 5, "`[ is the first pasted line");
    feed(&rpc, "gg`]");
    assert_eq!(cursor(&rpc).await.0, 7, "`] is the last pasted line");
}

#[tokio::test]
async fn charwise_put_sets_the_change_marks_across_the_pasted_span() {
    // The charwise half: `'[` on the first pasted character, `']` on the last.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "iabc def<Esc>");
    // Yank `abc`, then put it after the `f` at the end of the line.
    feed(&rpc, "0yiw");
    feed(&rpc, "$p");
    assert_eq!(lines(&rpc).await, vec!["abc defabc"]);
    feed(&rpc, "0`[");
    assert_eq!(cursor(&rpc).await, (1, 7), "`[ is the first pasted char");
    feed(&rpc, "0`]");
    assert_eq!(cursor(&rpc).await, (1, 9), "`] is the last pasted char");
}

// ===== a paste is text, never commands =======================================

/// Clipboard text is attacker-shaped (a web page can put anything on it, hidden
/// control characters included). Pasted in Normal mode it must not run as Normal-mode
/// keys: `:lua …<CR>` in a paste is text, not a command line to execute.
#[tokio::test]
async fn a_normal_mode_paste_does_not_run_as_commands() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, &paste(":lua btv.g.pwned = 1\n"));
    feed(&rpc, "<Esc>");
    let pwned = exec_lua(&rpc, "return btv.g.pwned").await;
    assert!(pwned.is_nil(), "a Normal-mode paste executed its payload");
    // It is put, like neovim's: charwise, after the cursor.
    assert_eq!(lines(&rpc).await, vec![":lua btv.g.pwned = 1", ""]);
    assert_eq!(mode(&rpc).await, "n");
}

/// In Visual mode the paste replaces the selection — still as text.
#[tokio::test]
async fn a_visual_mode_paste_replaces_the_selection_with_text() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ihello world<Esc>0");
    feed(&rpc, "ve");
    feed(&rpc, &paste(":lua btv.g.pwned = 1"));
    let pwned = exec_lua(&rpc, "return btv.g.pwned").await;
    assert!(pwned.is_nil(), "a Visual-mode paste executed its payload");
    assert_eq!(lines(&rpc).await, vec![":lua btv.g.pwned = 1 world"]);
    assert_eq!(mode(&rpc).await, "n");
}

/// On the command line a pasted line break must not submit it: only the first
/// line is typed, and the command waits for the user's own `<CR>`.
#[tokio::test]
async fn a_command_line_paste_types_only_its_first_line() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, ":");
    feed(&rpc, &paste("lua btv.g.pwned = 1\nlua btv.g.pwned = 2\n"));
    let pwned = exec_lua(&rpc, "return btv.g.pwned").await;
    assert!(
        pwned.is_nil(),
        "a pasted line break submitted the command line"
    );
    feed(&rpc, "<CR>");
    let ran = exec_lua(&rpc, "return btv.g.pwned").await;
    assert_eq!(
        ran.as_i64(),
        Some(1),
        "the first line was not typed: {ran:?}"
    );
}

/// An `ESC` byte inside the payload must not end Insert mode and turn the rest of
/// the paste into Normal-mode commands.
#[tokio::test]
async fn an_escape_byte_in_an_insert_mode_paste_does_not_leave_insert() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "i");
    feed(&rpc, &paste("x\u{1b}:lua btv.g.pwned = 1\n"));
    feed(&rpc, "<Esc>");
    let pwned = exec_lua(&rpc, "return btv.g.pwned").await;
    assert!(
        pwned.is_nil(),
        "an ESC in the paste broke out of Insert mode"
    );
    assert_eq!(
        lines(&rpc).await,
        vec!["x\u{1b}:lua btv.g.pwned = 1", ""],
        "the ESC byte is pasted literally"
    );
}

/// In Select mode a paste replaces the selection like typing does and stays in
/// Insert, the caret after the pasted text (vim's Select-mode typing rule).
#[tokio::test]
async fn a_select_mode_paste_replaces_the_selection_and_stays_in_insert() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ihello world<Esc>0");
    feed(&rpc, "ve<C-g>");
    assert_eq!(mode(&rpc).await, "s");
    feed(&rpc, &paste("XY"));
    assert_eq!(mode(&rpc).await, "i");
    feed(&rpc, "!");
    assert_eq!(lines(&rpc).await, vec!["XY! world"]);
}

/// A paste onto the `/` line in a very large file must not run the incsearch
/// preview once per pasted character. Each preview scans from the origin, and a
/// prefix that matches nowhere scans the whole buffer (both legs of the wrap), so
/// per-key replay made a paste cost characters × file size: a long search term
/// pasted into a big file lagged for seconds.
#[tokio::test]
async fn a_search_paste_in_a_large_file_previews_once_not_per_character() {
    let content: String = (0..20_000)
        .map(|i| format!("line {i} with some ordinary content here\n"))
        .collect();
    let (rpc, _incoming) = start_with_file(&content).await;
    // `q` appears nowhere in the file, so every prefix of the term misses and
    // a per-character preview scans all of it.
    let term = "qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq";
    feed(&rpc, "/");
    let started = std::time::Instant::now();
    feed(&rpc, &paste(term));
    let _ = lines(&rpc).await;
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "pasting a {}-char term took {elapsed:?} — a preview per character?",
        term.len(),
    );
    // The whole term landed on the search line: submitting searches for it.
    feed(&rpc, "<CR>");
    let searched = exec_lua(&rpc, "return btv.reg.get('/')").await;
    assert_eq!(searched.as_str(), Some(term));
}
