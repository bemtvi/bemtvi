use crate::support::*;

#[tokio::test]
async fn screen_column_accounts_for_wide_characters() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "i日本<Esc>"); // each CJK char is 3 bytes wide, 2 cells wide
    let _ = lines(&rpc).await; // barrier so the redraw is buffered
    let view = latest_view(&mut incoming).expect("a redraw view");
    // Cursor rests on the last char 本: byte column 3, screen column 2.
    assert_eq!(view_u64(&view, "cursor_col"), 3);
    assert_eq!(view_u64(&view, "cursor_screen_col"), 2);
}

#[tokio::test]
async fn screen_column_expands_tabs_to_the_next_tabstop() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "i<Tab>x<Esc>");
    let _ = lines(&rpc).await;
    let view = latest_view(&mut incoming).expect("a redraw view");
    // Cursor on 'x' at byte column 1; the leading tab puts it at the next tabstop
    // (the default tabstop is 4), screen col 4.
    assert_eq!(view_u64(&view, "cursor_col"), 1);
    assert_eq!(view_u64(&view, "cursor_screen_col"), 4);
}

/// With `nowrap` (the default; `:set wrap` opts into soft-wrap), a cursor driven
/// past the window's text width scrolls the viewport horizontally (`leftcol`) to
/// keep the cursor on screen, and scrolls back at column 0 — vim's `w_leftcol`.
#[tokio::test]
async fn nowrap_scrolls_horizontally_to_keep_cursor_visible() {
    let (rpc, mut incoming) = start(None).await;
    // A line far wider than the 80-column window.
    feed(&rpc, "i");
    feed(&rpc, &"abcdefghij".repeat(20)); // 200 columns

    // At column 0 the window is not horizontally scrolled.
    let at_start = redraw_after(&rpc, &mut incoming, "<Esc>0").await;
    assert_eq!(view_u64(&at_start, "leftcol"), 0);
    let text_width = 80 - view_u64(&at_start, "number_width");

    // Jumping to end-of-line scrolls the viewport right to keep the cursor visible.
    let at_end = redraw_after(&rpc, &mut incoming, "$").await;
    let leftcol = view_u64(&at_end, "leftcol");
    let csc = view_u64(&at_end, "cursor_screen_col");
    assert!(leftcol > 0, "leftcol must advance for an off-screen cursor");
    assert!(
        csc >= leftcol && csc - leftcol < text_width,
        "cursor (screen col {csc}) must be visible within [{leftcol}, {leftcol}+{text_width})"
    );

    // Returning to column 0 scrolls the viewport all the way back.
    let back = redraw_after(&rpc, &mut incoming, "0").await;
    assert_eq!(view_u64(&back, "leftcol"), 0);
}

/// Under `nowrap` a window row ships only the part of its line the window can
/// show — the text up to `leftcol + width`, never the rest of a huge line — so a
/// frame's wire cost is bounded by the viewport, not by the line length. Varying the
/// line length at a fixed viewport leaves the shipped row the same size, and what is
/// shipped is still an exact prefix of the line that reaches past the right edge.
#[tokio::test]
async fn nowrap_row_ships_only_the_visible_span_of_a_long_line() {
    let (rpc, mut incoming) = start(None).await;
    let mut shipped = Vec::new();
    for n in [20_000usize, 400_000] {
        exec_lua(
            &rpc,
            &format!(
                "btv.buf.set_lines(0, 0, -1, false, {{ string.rep('0123456789', {}), string.rep('\\t', {}) }})",
                n / 10,
                n / 4
            ),
        )
        .await;
        let line = "0123456789".repeat(n / 10);
        let view = redraw_after(&rpc, &mut incoming, "gg0").await;
        let text_width = (80 - view_u64(&view, "number_width")) as usize;
        let rows = view_lines(&view);
        assert!(line.starts_with(&rows[0]), "row 0 is a prefix of the line");
        assert!(rows[0].len() >= text_width, "row 0 reaches the right edge");
        assert!(rows[1].chars().all(|c| c == '\t'));
        assert!(
            rows[1].len() * 4 >= text_width,
            "the tab row reaches the right edge"
        );
        shipped.push((rows[0].len(), rows[1].len()));

        // Scrolled far right: the shipped text still covers through the right edge.
        let view = redraw_after(&rpc, &mut incoming, "$").await;
        let leftcol = view_u64(&view, "leftcol") as usize;
        assert!(leftcol > 0, "the view scrolled right");
        let rows = view_lines(&view);
        assert!(line.starts_with(&rows[0]), "row 0 is a prefix of the line");
        assert!(
            rows[0].len() >= leftcol + text_width,
            "row 0 reaches the right edge"
        );
        assert!(
            rows[0].len() <= leftcol + 80 + 64,
            "row 0 ships {} bytes of a {n}-byte line at leftcol {leftcol}",
            rows[0].len()
        );
    }
    assert_eq!(
        shipped[0], shipped[1],
        "a longer line ships the same row at the same viewport"
    );
}

/// Widening the window pulls a horizontally-scrolled view back: `leftcol` only ever
/// grows to keep the cursor visible, so a scroll computed for a narrow text area used to
/// survive the window getting wide enough for the whole line — painting the buffer panned
/// into empty space that the wheel then refused to scroll back (its clamp says a window
/// whose lines all fit cannot scroll).
#[tokio::test]
async fn widening_the_window_unscrolls_a_line_that_now_fits() {
    let (rpc, mut incoming) = start(None).await;
    // 150 columns: wider than the 80-column window, narrower than the 200 it grows to.
    feed(&rpc, "i");
    feed(&rpc, &"abcdefghij".repeat(15));

    // At the line end the 80-column window is scrolled right.
    let narrow = redraw_after(&rpc, &mut incoming, "<Esc>$").await;
    assert!(
        view_u64(&narrow, "leftcol") > 0,
        "precondition: the 150-column line does not fit 80 columns"
    );

    rpc.request(
        "btv_ui_try_resize",
        vec![Value::from(200u64), Value::from(24u64)],
    )
    .await
    .expect("resize");

    let wide = redraw_after(&rpc, &mut incoming, "").await;
    assert_eq!(
        view_u64(&wide, "leftcol"),
        0,
        "the whole line fits 200 columns, so the view scrolls back to the left edge"
    );
    // The cursor is still on the line's last column, now visible without any panning.
    assert_eq!(view_u64(&wide, "cursor_screen_col"), 149);
}

/// `sidescrolloff` keeps a margin of columns between the cursor and the window
/// edge while horizontally scrolling, mirroring vim's option.
#[tokio::test]
async fn sidescrolloff_keeps_a_margin_to_the_right_of_the_cursor() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "i");
    feed(&rpc, &"abcdefghij".repeat(20)); // 200 columns
    feed(&rpc, "<Esc>:set sidescrolloff=8<CR>0");

    // Land the cursor mid-line, well past the right edge, scrolling right.
    let map = redraw_after(&rpc, &mut incoming, "120l").await;
    let leftcol = view_u64(&map, "leftcol");
    let csc = view_u64(&map, "cursor_screen_col");
    let text_width = 80 - view_u64(&map, "number_width");
    assert!(
        csc >= leftcol && csc - leftcol < text_width,
        "cursor must be visible"
    );
    // There is text beyond the cursor, so the 8-column right margin is preserved.
    let right_margin = text_width - (csc - leftcol) - 1;
    assert_eq!(
        right_margin, 8,
        "sidescrolloff keeps 8 columns right of the cursor"
    );
}

/// The horizontal-scroll options are queryable via `:set ss?` and settable via
/// `:set ss=N`, like any number option.
#[tokio::test]
async fn set_sidescroll_query_echoes_the_value() {
    let (rpc, mut incoming) = start(None).await;
    let map = redraw_after(&rpc, &mut incoming, ":set sidescroll?<CR>").await;
    assert_eq!(view_str(&map, "message"), "sidescroll=1");
    let map = redraw_after(&rpc, &mut incoming, ":set sidescroll=5<CR>:set ss?<CR>").await;
    assert_eq!(view_str(&map, "message"), "sidescroll=5");
}

#[tokio::test]
async fn charwise_visual_highlights_the_selected_columns() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ihello world<Esc>");
    // Back to column 0, then select three characters inclusively (h, e, l).
    feed(&rpc, "0vll");
    let _ = lines(&rpc).await; // barrier so the redraw is buffered
    let view = latest_view(&mut incoming).expect("a redraw view");

    let sel = view_selection(&view);
    // Cursor rests on the third char, which is included → columns [0, 3).
    assert_eq!(sel.first().copied().flatten(), Some((0, 3)));
    // No other visible row is selected.
    assert!(sel.iter().skip(1).all(Option::is_none));
}

#[tokio::test]
async fn charwise_visual_highlight_accounts_for_a_tab_and_wide_char() {
    let (rpc, mut incoming) = start(None).await;
    // "\ta你b": a tab, then 'a', a double-width '你', and 'b'. The highlight span
    // is in *screen* columns, so it must expand the tab (col-dependent width) and
    // count '你' as two cells — exactly the projection path the single-pass
    // virtcol mapper drives. With the default tabstop 4 the cells are:
    //   \t → 0..4,  a → 4,  你 → 5..7,  b → 7.
    feed(&rpc, "i<Tab>a你b<Esc>");
    // Select the whole line charwise: column 0 (the tab), then step over a, 你, b.
    feed(&rpc, "0vlll");
    let _ = lines(&rpc).await;
    let view = latest_view(&mut incoming).expect("a redraw view");

    let sel = view_selection(&view);
    // [0, 8): tab(4) + a(1) + 你(2) + b(1), inclusive of the trailing 'b'. A bare
    // byte→column mapping (no tab expansion / wide-char width) would give end 6
    // (the byte length); a stale forward-walk cursor would mis-place it.
    assert_eq!(sel.first().copied().flatten(), Some((0, 8)));
}

#[tokio::test]
async fn charwise_visual_spanning_lines_marks_the_newline_cell() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ifoo<CR>bar<Esc>");
    // Top of buffer, column 0, then select down onto the second line's 'b'.
    feed(&rpc, "gg0vj");
    let _ = lines(&rpc).await;
    let view = latest_view(&mut incoming).expect("a redraw view");

    let sel = view_selection(&view);
    // First line is fully selected plus one trailing cell for the newline.
    assert_eq!(sel.first().copied().flatten(), Some((0, 4)));
    // Second line is selected up to and including the char under the cursor.
    assert_eq!(sel.get(1).copied().flatten(), Some((0, 1)));
}

#[tokio::test]
async fn linewise_visual_highlights_the_whole_line_width() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ifoo<Esc>");
    feed(&rpc, "V");
    let _ = lines(&rpc).await;
    let view = latest_view(&mut incoming).expect("a redraw view");

    let sel = view_selection(&view);
    // Linewise selection fills the line to the text edge: the viewport (attached
    // at 80) minus the default 4-cell number gutter, so the highlight stops at
    // the text area and never bleeds into the gutter.
    assert_eq!(sel.first().copied().flatten(), Some((0, 76)));
}

#[tokio::test]
async fn linewise_visual_fills_full_width_without_a_gutter() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ifoo<Esc>");
    // With no number column the whole viewport width is text again.
    feed(&rpc, ":set nonumber norelativenumber<CR>");
    feed(&rpc, "V");
    let _ = lines(&rpc).await;
    let view = latest_view(&mut incoming).expect("a redraw view");

    let sel = view_selection(&view);
    assert_eq!(sel.first().copied().flatten(), Some((0, 80)));
}

#[tokio::test]
async fn charwise_visual_selecting_backwards_orders_the_span() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ihello<Esc>");
    // Cursor rests on 'o' (col 4); select leftwards back to 'l' (col 2).
    feed(&rpc, "vhh");
    let _ = lines(&rpc).await;
    let view = latest_view(&mut incoming).expect("a redraw view");

    let sel = view_selection(&view);
    // Anchor 'o' and cursor 'l' are both inclusive → columns [2, 5).
    assert_eq!(sel.first().copied().flatten(), Some((2, 5)));
}

#[tokio::test]
async fn incsearch_from_visual_extends_the_selection_live_while_typing() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ifoo<CR>bar<Esc>gg0");
    // Open a charwise selection at (1,0), then start typing a search for "bar"
    // *without* committing. vim keeps the selection live: the incsearch preview
    // hops the moving end to the match (line 2), and the highlight follows.
    feed(&rpc, "v/bar");
    let _ = lines(&rpc).await; // barrier so the redraw is buffered
    let view = latest_view(&mut incoming).expect("a redraw view");

    let sel = view_selection(&view);
    // Line 1 fully selected plus the newline cell; line 2 up to the preview cursor.
    assert_eq!(sel.first().copied().flatten(), Some((0, 4)));
    assert_eq!(sel.get(1).copied().flatten(), Some((0, 1)));
}

#[tokio::test]
async fn escaping_a_visual_search_restores_the_original_selection() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ifoo<CR>bar<Esc>gg0");
    // Select two chars, start a search, then cancel it: the selection rewinds to
    // exactly what it was before the `/` — same mode, same extent.
    feed(&rpc, "vl/bar<Esc>");
    let _ = lines(&rpc).await;
    let view = latest_view(&mut incoming).expect("a redraw view");

    assert_eq!(mode(&rpc).await, "v");
    let sel = view_selection(&view);
    assert_eq!(sel.first().copied().flatten(), Some((0, 2)));
    assert!(sel.iter().skip(1).all(Option::is_none));
}

#[tokio::test]
async fn ex_command_from_visual_keeps_the_selection_visible() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ifoo<CR>bar<Esc>gg0");
    // Select the first two chars, then open a `:` command line over the selection.
    // vim leaves the selection highlighted while the `:'<,'>` line is being typed.
    feed(&rpc, "vl:");
    let _ = lines(&rpc).await; // barrier so the redraw is buffered
    let view = latest_view(&mut incoming).expect("a redraw view");

    // The command line is open (`:'<,'>` prefilled) but the selection persists.
    assert_eq!(mode(&rpc).await, "c", "in command-line mode");
    let sel = view_selection(&view);
    assert_eq!(sel.first().copied().flatten(), Some((0, 2)));
    assert!(sel.iter().skip(1).all(Option::is_none));
}

#[tokio::test]
async fn leaving_visual_mode_clears_the_selection() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ihello<Esc>");
    feed(&rpc, "0vll<Esc>");
    let _ = lines(&rpc).await;
    let view = latest_view(&mut incoming).expect("a redraw view");

    let sel = view_selection(&view);
    assert!(sel.iter().all(Option::is_none));
}

#[tokio::test]
async fn horizontal_motion_steps_over_multibyte_chars() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "in\u{e9}on<Esc>"); // "néon": n é(2 bytes) o n
    feed(&rpc, "0");
    assert_eq!(cursor(&rpc).await, (1, 0)); // 'n'
    feed(&rpc, "l");
    assert_eq!(cursor(&rpc).await, (1, 1)); // 'é'
    feed(&rpc, "l");
    assert_eq!(cursor(&rpc).await, (1, 3)); // 'o' — skipped é's second byte
    feed(&rpc, "l");
    assert_eq!(cursor(&rpc).await, (1, 4)); // last 'n'
    feed(&rpc, "l");
    assert_eq!(cursor(&rpc).await, (1, 4)); // stays put at end of line
    feed(&rpc, "hh");
    assert_eq!(cursor(&rpc).await, (1, 1)); // back across 'o' and onto 'é'
}

#[tokio::test]
async fn x_deletes_a_whole_grapheme_cluster() {
    let (rpc, _incoming) = start(None).await;
    // 'e' + combining acute accent (one grapheme, three bytes) followed by 'x'.
    feed(&rpc, "ie\u{0301}x<Esc>");
    feed(&rpc, "0x");
    assert_eq!(lines(&rpc).await, vec!["x"]);
}

#[tokio::test]
async fn x_deletes_a_wide_char_and_leaves_the_rest() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "i日本<Esc>");
    feed(&rpc, "0x");
    assert_eq!(lines(&rpc).await, vec!["本"]);
}

#[tokio::test]
async fn a_appends_after_a_whole_multibyte_grapheme() {
    // `a` steps a whole grapheme, not one byte. A byte-wide step lands the insert
    // column *inside* a multi-byte character, so the next typed key tries to split
    // it — the rope's insert panics on an offset that is not a char boundary.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "i日本<Esc>");
    feed(&rpc, "0ax<Esc>");
    assert_eq!(lines(&rpc).await, vec!["日x本"]);
}

#[tokio::test]
async fn a_appends_after_a_whole_combining_grapheme() {
    // Same step, over a cluster whose second codepoint is a combining mark: the
    // appended text must land after the mark, never between it and its base.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ie\u{0301}x<Esc>"); // "éx" as e + combining acute + x
    feed(&rpc, "0ay<Esc>");
    assert_eq!(lines(&rpc).await, vec!["e\u{0301}yx"]);
}

#[tokio::test]
async fn charwise_paste_keeps_a_combining_grapheme_intact() {
    // "éx" is e + combining acute, then x. Yank the é cluster, then paste it
    // after the cursor: it must land whole after é, never split between the
    // base and its combining mark.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ie\u{0301}x<Esc>");
    feed(&rpc, "0ylp");
    assert_eq!(lines(&rpc).await, vec!["e\u{0301}e\u{0301}x"]);
}

#[tokio::test]
async fn r_replaces_a_whole_grapheme_cluster() {
    // `r` removes its range directly (it does not go through the grapheme-aware
    // snap_range that `x` uses), so grapheme-stepping the advance is what keeps
    // the combining mark from being orphaned onto the replacement character.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ie\u{0301}x<Esc>"); // "éx" as e + combining acute + x
    feed(&rpc, "0rz"); // replace the first grapheme (é) with 'z'
    assert_eq!(lines(&rpc).await, vec!["zx"]);
}

#[tokio::test]
async fn r_replaces_with_a_keymap_prefix_char_instantly() {
    // `rg` must replace the char under the cursor with a literal `g` *now*, even
    // though `g` is a live prefix of the native `gd`/`gD`/`gr` LSP mappings. The
    // replacement char is an argument read literally, so it bypasses the keymap
    // matcher; without the bypass the matcher withholds the `g` waiting to
    // disambiguate `gd`/`gr`, and the replace appears to hang.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "iabc<Esc>");
    feed(&rpc, "0rg");
    assert_eq!(lines(&rpc).await, vec!["gbc"]);
}

#[tokio::test]
async fn counted_replace_with_a_keymap_prefix_char() {
    // The count before `r` lives in pending and is untouched by the literal-arg
    // bypass, so `3rg` still replaces three chars with `g` even though `g` is a
    // native-map prefix.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "iabcd<Esc>");
    feed(&rpc, "03rg");
    assert_eq!(lines(&rpc).await, vec!["gggd"]);
}

#[tokio::test]
async fn find_target_is_a_literal_keymap_prefix_char() {
    // `fg` likewise reads its target char literally: it must jump to the `g`
    // without the matcher withholding it as a `gd`/`gr` prefix.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "iabgde<Esc>");
    feed(&rpc, "0fg");
    assert_eq!(cursor(&rpc).await, (1, 2));
}

#[tokio::test]
async fn insert_backspace_deletes_a_precomposed_char() {
    let (rpc, _incoming) = start(None).await;
    // Type "aé" (é precomposed, 2 bytes) then backspace once: the whole 'é' goes.
    feed(&rpc, "ia\u{e9}");
    feed(&rpc, "<BS>");
    feed(&rpc, "<Esc>");
    assert_eq!(lines(&rpc).await, vec!["a"]);
}

#[tokio::test]
async fn insert_backspace_deletes_a_combining_grapheme() {
    let (rpc, _incoming) = start(None).await;
    // Type "a" then "e" + combining acute (one grapheme). Backspace must remove
    // the WHOLE cluster (base + mark), not just the combining mark.
    feed(&rpc, "iae\u{0301}");
    feed(&rpc, "<BS>");
    feed(&rpc, "<Esc>");
    assert_eq!(lines(&rpc).await, vec!["a"]);
}

#[tokio::test]
async fn dw_deletes_a_multibyte_word() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ih\u{e9}llo w\u{f6}rld<Esc>"); // "héllo wörld"
    feed(&rpc, "0dw");
    assert_eq!(lines(&rpc).await, vec!["w\u{f6}rld"]);
}

#[tokio::test]
async fn b_and_e_handle_multibyte_words() {
    // "foo wörld": w is byte 4, ö spans bytes 5..7, d is byte 9.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ifoo w\u{f6}rld<Esc>");
    // `b` lands on a word boundary, never inside ö's continuation byte.
    feed(&rpc, "$b");
    assert_eq!(cursor(&rpc).await, (1, 4)); // start of "wörld"
    feed(&rpc, "b");
    assert_eq!(cursor(&rpc).await, (1, 0)); // start of "foo"

    // `e` lands on the last char of each word, stepping over the wide cluster.
    feed(&rpc, "e");
    assert_eq!(cursor(&rpc).await, (1, 2)); // last 'o' of "foo"
    feed(&rpc, "e");
    assert_eq!(cursor(&rpc).await, (1, 9)); // 'd' at the end of "wörld"
}

#[tokio::test]
async fn vertical_motion_keeps_screen_column_across_wide_chars() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "i日本x<Esc>"); // screen columns: 日@0, 本@2, x@4
    feed(&rpc, "oabcdef<Esc>"); // an ASCII line below it
    feed(&rpc, "gg"); // line 1, on 日
    feed(&rpc, "l"); // → 本, byte col 3, screen col 2
    assert_eq!(cursor(&rpc).await, (1, 3));
    feed(&rpc, "j"); // down: screen col 2 → byte col 2 ('c')
    assert_eq!(cursor(&rpc).await, (2, 2));
    feed(&rpc, "k"); // back up: screen col 2 → byte col 3 (本)
    assert_eq!(cursor(&rpc).await, (1, 3));
}

#[tokio::test]
async fn vertical_motion_keeps_screen_column_across_a_tab() {
    // A leading tab expands to the default tabstop (4), so 'x' sits at screen
    // column 4 even though it is byte 1. Vertical motion must map that screen
    // column onto the ASCII line below (where byte == screen column).
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "i<Tab>x<Esc>"); // line 1: "\tx"
    feed(&rpc, "oabcdefghij<Esc>"); // line 2: ASCII
    feed(&rpc, "ggl"); // line 1, onto 'x' at byte 1 / screen col 4
    assert_eq!(cursor(&rpc).await, (1, 1));
    feed(&rpc, "j"); // down: screen col 4 → byte 4 ('e')
    assert_eq!(cursor(&rpc).await, (2, 4));
    feed(&rpc, "k"); // back up: screen col 4 → byte 1 ('x')
    assert_eq!(cursor(&rpc).await, (1, 1));
}

#[tokio::test]
async fn dl_deletes_a_trailing_multibyte_grapheme() {
    // `dl` on the last char must delete that whole grapheme (like `x`) and keep
    // the line's newline. This relies on `l` advancing its motion target to
    // end-of-line (s.len()) so the exclusive operator range covers the last
    // character; clamping `l` short of EOL would make `dl` a no-op here.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "in\u{e9}on<Esc>"); // "néon"
    feed(&rpc, "$dl"); // on last 'n' -> delete it
    assert_eq!(lines(&rpc).await, vec!["n\u{e9}o"]);
    feed(&rpc, "$dl"); // on 'o' -> delete it
    assert_eq!(lines(&rpc).await, vec!["n\u{e9}"]);
    feed(&rpc, "$dl"); // on 'é' -> delete the whole 2-byte cluster
    assert_eq!(lines(&rpc).await, vec!["n"]);
}

#[tokio::test]
async fn redraw_has_no_scroll_for_plain_motion() {
    let path = write_n_lines("noscroll", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    let map = redraw_after(&rpc, &mut incoming, "j").await;

    assert!(
        scroll(&map).is_none(),
        "a plain `j` must carry no scroll gesture"
    );
    assert_eq!(lines_len(&map), 24, "viewport stays one screen tall");
}

#[tokio::test]
async fn ctrl_d_emits_half_page_scroll() {
    let path = write_n_lines("cd", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    let map = scroll_after(&rpc, &mut incoming, "<C-d>").await;

    // Viewport height 24 → half page = 12. (The buffer-line names are derived from
    // the screen-row band; with no virt_lines they equal the buffer-line offsets.)
    assert_eq!(scroll_u64(&map, "from_top"), 0);
    assert_eq!(scroll_u64(&map, "to_top"), 12);
    assert_eq!(scroll_u64(&map, "from_cursor"), 0);
    assert_eq!(scroll_u64(&map, "to_cursor"), 12);
    assert_eq!(scroll_u64(&map, "duration_ms"), 96); // 12 * 8, within [80,160]
                                                     // Band screen rows = |to-from| + height = 12 + 24.
    assert_eq!(scroll_lines_len(&map), 36);
}

/// Under `nowrap`, a key that pans the view sideways more than a column (`$` onto
/// the end of a long line) slides like a vertical scroll: the gesture carries the
/// `leftcol` the pan starts and ends at, over the same rows.
#[tokio::test]
async fn horizontal_jump_animates_the_pan() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "i");
    feed(&rpc, &"abcdefghij".repeat(20)); // 200 columns
    feed(&rpc, "<Esc>0");
    let map = scroll_after(&rpc, &mut incoming, "$").await;
    let leftcol = view_u64(&map, "leftcol");
    assert!(leftcol > 1, "`$` panned the view right");
    assert_eq!(scroll_u64(&map, "from_leftcol"), 0);
    assert_eq!(scroll_u64(&map, "to_leftcol"), leftcol);
    assert_eq!(scroll_u64(&map, "from_top"), 0, "no vertical travel");
    assert_eq!(scroll_u64(&map, "to_top"), 0);

    // And back: `0` pans to the line's start.
    let back = scroll_after(&rpc, &mut incoming, "0").await;
    assert_eq!(scroll_u64(&back, "from_leftcol"), leftcol);
    assert_eq!(scroll_u64(&back, "to_leftcol"), 0);
}

/// A one-column pan (`l` walking off the right edge under `sidescroll=1`) stays
/// crisp, like a one-line vertical scroll.
#[tokio::test]
async fn one_column_pan_carries_no_gesture() {
    let (rpc, mut incoming) = start(None).await;
    command(
        &rpc,
        "set nonumber norelativenumber nowrap sidescroll=1 sidescrolloff=0",
    )
    .await;
    feed(&rpc, "i");
    feed(&rpc, &"abcdefghij".repeat(20));
    feed(&rpc, "<Esc>079l"); // the cursor on the last visible column
    let at_edge = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert_eq!(view_u64(&at_edge, "leftcol"), 0);
    let map = redraw_after(&rpc, &mut incoming, "l").await;
    assert_eq!(view_u64(&map, "leftcol"), 1, "one column panned");
    assert!(scroll(&map).is_none(), "a one-column pan does not slide");
}

#[tokio::test]
async fn virt_lines_scroll_animates_and_interleaves_the_virtual_row() {
    // A scroll whose range contains a `virt_lines` extmark used to fall back to an
    // instant snap (no gesture) — the band was buffer-line based and couldn't place
    // the extra screen rows. The band is now screen-row based, so the virtual rows
    // ride the slide: the redraw carries a gesture, and the band interleaves the
    // virtual row (a `None`-numbered band row, making the band one row taller).
    let path = write_n_lines("vlscroll", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // A whole virtual row below line 4 (index 3), inside the half-page <C-d> range.
    exec_lua(
        &rpc,
        r#"local ns = vim.api.nvim_create_namespace("vl")
           vim.api.nvim_buf_set_extmark(0, ns, 3, 0, {
               virt_lines = { { { "-- virtual --", "Comment" } } },
           })"#,
    )
    .await;
    let _ = lines(&rpc).await; // barrier: flush the decor redraw

    let map = scroll_after(&rpc, &mut incoming, "<C-d>").await;

    // Previously this snapped (scroll == None); now it animates.
    assert!(
        scroll(&map).is_some(),
        "a virt_lines-containing scroll now animates instead of snapping"
    );
    // The band interleaves the virtual row: line 4 (index 3) sits at band row 3, its
    // `virt_lines`-below virtual row at band row 4 (a `None` number), then line 5.
    let numbers = scroll_numbers(&map);
    assert_eq!(numbers[3], Some(4), "line 4 is band row 3");
    assert_eq!(
        numbers[4], None,
        "the interleaved virtual row carries no number"
    );
    assert_eq!(numbers[5], Some(5), "line 5 follows the virtual row");
    // The extra screen row makes the band one taller than the plain |12| + 24 = 36.
    assert_eq!(
        scroll_lines_len(&map),
        37,
        "the band over-scans the virtual row"
    );
}

#[tokio::test]
async fn set_wrap_lays_a_long_line_across_display_rows() {
    // `:set wrap` lays a line wider than the text area across several display rows
    // instead of panning horizontally — the row model emits one `RowKind::Line` row
    // per soft-wrap segment, and the cursor lands on the wrapped row + row-local col.
    let (rpc, mut incoming) = start(None).await;
    // Full 80-cell text area (drop the number/relative-number gutter).
    feed(&rpc, ":set nonumber<CR>:set norelativenumber<CR>");
    feed(&rpc, "i");
    feed(&rpc, &"a".repeat(200)); // 200 columns
    let map = redraw_after(&rpc, &mut incoming, "<Esc>:set wrap<CR>").await;

    let lines = view_lines(&map);
    assert_eq!(lines[0].chars().count(), 80, "row 0 is the first 80 cells");
    assert_eq!(lines[1].chars().count(), 80, "row 1 is the next 80 cells");
    assert_eq!(
        lines[2],
        "a".repeat(40),
        "row 2 holds the 40-cell remainder"
    );
    // The cursor (last 'a', byte 199) sits on the third display row at row-local
    // column 39 (199 - 160), with no horizontal scroll.
    assert_eq!(
        view_u64(&map, "cursor_row"),
        2,
        "cursor on the third display row"
    );
    assert_eq!(
        view_u64(&map, "cursor_screen_col"),
        39,
        "row-local cursor column"
    );
    assert_eq!(view_u64(&map, "leftcol"), 0, "wrap pins leftcol at 0");
}

#[tokio::test]
async fn wrapped_content_scrolls_and_rides_the_band() {
    // The proof of the row-model refactor: word-wrap needs *no* scroll-path changes.
    // The band is screen-row based, so a wrapped buffer scrolls and animates with the
    // wrap rows interleaved — a buffer line occupies several consecutive band rows.
    let body: String = (1..=60)
        .map(|i| format!("{i}{}\n", "x".repeat(200)))
        .collect();
    let path = write_temp("wrapscroll", "txt", &body);
    let (rpc, mut incoming) = start(Some(path)).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    let _ = lines(&rpc).await; // barrier

    let map = scroll_after(&rpc, &mut incoming, "<C-d>").await;
    assert!(
        scroll(&map).is_some(),
        "wrapped content still animates — no virt_lines-style snap"
    );
    // A wrapped line occupies several band rows, so its 1-based number repeats
    // consecutively in the band's `numbers` (the wrap rows ride the band).
    let numbers = scroll_numbers(&map);
    assert!(
        numbers.windows(2).any(|w| w[0].is_some() && w[0] == w[1]),
        "a wrapped line spans consecutive band rows: {numbers:?}"
    );
}

#[tokio::test]
async fn gj_gk_step_display_rows_within_a_wrapped_line() {
    // `gj`/`gk` move by *display* row, so within a soft-wrapped line they step its
    // continuation rows (the cursor stays on the same buffer line, its column
    // advancing by the row width) rather than jumping a whole buffer line like j/k.
    // `incoming` is bound (not dropped) to keep the RPC connection alive, though
    // these cursor-only assertions never read a redraw off it.
    let (rpc, _incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(&rpc, "i");
    feed(&rpc, &"a".repeat(200)); // one buffer line, wraps to 80 + 80 + 40
    feed(&rpc, "<Esc>gg0"); // line 1, column 0 (first display row)
    let _ = lines(&rpc).await;

    feed(&rpc, "gj");
    assert_eq!(
        cursor(&rpc).await,
        (1, 80),
        "gj → second display row, same buffer line"
    );
    feed(&rpc, "gj");
    assert_eq!(cursor(&rpc).await, (1, 160), "gj → third display row");
    feed(&rpc, "gk");
    assert_eq!(cursor(&rpc).await, (1, 80), "gk → back up one display row");
}

#[tokio::test]
async fn gj_crosses_lines_and_falls_back_to_j_without_wrap() {
    let body = format!("{}\nsecond\n", "a".repeat(200));
    let path = write_temp("gjcross", "txt", &body);
    let (rpc, _incoming) = start(Some(path)).await; // bound to keep the RPC alive
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    let _ = lines(&rpc).await;

    // From the last display row of line 1, gj crosses to the next buffer line.
    feed(&rpc, "gg0gjgj"); // line 1, third display row (col 160)
    feed(&rpc, "gj");
    assert_eq!(
        cursor(&rpc).await,
        (2, 0),
        "gj from the last display row crosses to the next line"
    );

    // With `nowrap`, gj is plain j: one buffer line.
    feed(&rpc, ":set nowrap<CR>gg0");
    feed(&rpc, "gj");
    assert_eq!(
        cursor(&rpc).await,
        (2, 0),
        "nowrap: gj == j (one buffer line down)"
    );
}

/// A wrapped buffer (`nonumber`/`norelativenumber`/`wrap`, so rows are the full 80
/// columns) on `body`, with the RPC connection's `incoming` kept alive.
async fn wrapped(name: &str, body: &str) -> (Rpc, UnboundedReceiver<Incoming>) {
    let path = write_temp(name, "txt", body);
    let (rpc, incoming) = start(Some(path)).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    let _ = lines(&rpc).await;
    (rpc, incoming)
}

#[tokio::test]
async fn j_k_move_by_buffer_line_unless_displaymotion_is_set() {
    // Off (the default), `j` on a soft-wrapped line is vim's `j`: the next BUFFER line.
    let body = format!("{}\nsecond\n", "a".repeat(200));
    let (rpc, _incoming) = wrapped("dmoff", &body).await;
    feed(&rpc, "gg05l");
    feed(&rpc, "j");
    assert_eq!(
        cursor(&rpc).await,
        (2, 5),
        "nodisplaymotion: j == buffer line"
    );

    // On, `j`/`k` step the wrapped line's display rows (80 + 80 + 40), keeping the
    // column within the row, then cross to the next line.
    feed(&rpc, ":set displaymotion<CR>gg05l");
    feed(&rpc, "j");
    assert_eq!(cursor(&rpc).await, (1, 85), "displaymotion: j → second row");
    feed(&rpc, "j");
    assert_eq!(cursor(&rpc).await, (1, 165), "displaymotion: j → third row");
    feed(&rpc, "j");
    assert_eq!(cursor(&rpc).await, (2, 5), "displaymotion: j crosses lines");
    feed(&rpc, "k");
    assert_eq!(cursor(&rpc).await, (1, 165), "displaymotion: k → last row");
    feed(&rpc, "<Up>");
    assert_eq!(cursor(&rpc).await, (1, 85), "<Up> follows j/k");

    // Under `nowrap` the option has nothing to follow: `j` is a buffer line again.
    feed(&rpc, ":set nowrap<CR>gg05l");
    feed(&rpc, "j");
    assert_eq!(cursor(&rpc).await, (2, 5), "nowrap: j == buffer line");
}

#[tokio::test]
async fn displaymotion_keeps_the_screen_column_past_the_showbreak_marker() {
    // A continuation row opens with the `'showbreak'` marker, so its text starts that
    // many cells in. `j`/`k` keep the cursor's SCREEN column: from screen column 5 on
    // the first row, the second row's screen column 5 is its text offset 3. Rows of
    // the 200-cell line: 80, then `> ` + 78, then `> ` + 42 (text cols 0/80/158).
    let body = format!("{}\nsecond\n", "a".repeat(200));
    let (rpc, _incoming) = wrapped("dmosbr", &body).await;
    feed(&rpc, ":set displaymotion<CR>:set showbreak=>\\ <CR>gg05l");
    feed(&rpc, "j");
    assert_eq!(cursor(&rpc).await, (1, 83), "j → row 2, screen col 5");
    feed(&rpc, "j");
    assert_eq!(cursor(&rpc).await, (1, 161), "j → row 3, screen col 5");
    feed(&rpc, "k");
    assert_eq!(cursor(&rpc).await, (1, 83), "k → row 2, screen col 5");
    feed(&rpc, "k");
    assert_eq!(cursor(&rpc).await, (1, 5), "k → row 1, screen col 5");

    // Screen column 0 sits on the marker of a continuation row: the cursor lands on
    // the row's first text cell, but the column it wants is still 0, so climbing
    // back to the first row returns it to column 0.
    feed(&rpc, "0j");
    assert_eq!(
        cursor(&rpc).await,
        (1, 80),
        "j from col 0 → row 2's first text"
    );
    feed(&rpc, "j");
    assert_eq!(cursor(&rpc).await, (1, 158), "j → row 3's first text");
    feed(&rpc, "kk");
    assert_eq!(cursor(&rpc).await, (1, 0), "back on row 1 at screen col 0");

    // From a continuation row onto the next buffer line's first row: screen col 7
    // on row 3 (text offset 5) is column 7 there.
    feed(&rpc, "gg0jj5l");
    assert_eq!(cursor(&rpc).await, (1, 163));
    feed(&rpc, "j");
    assert_eq!(
        cursor(&rpc).await,
        (2, 5),
        "`second` is 6 wide: col 7 clamps to 5"
    );
    feed(&rpc, "k");
    assert_eq!(cursor(&rpc).await, (1, 163), "k → row 3, screen col 7");
}

#[tokio::test]
async fn gj_gk_from_column_zero_round_trip_under_a_linebreak_showbreak() {
    // The word-wrap example's settings: words broken at 'linebreak', a one-cell
    // `↪` marker folded into the hanging indent by `briopt=sbr`. `gj` from column
    // 0 lands on row 2's first text cell, but the column it wants is still screen
    // column 0, so `gk` returns to column 0, not one cell right of it.
    let body = format!("{}\nsecond\n", "word ".repeat(60));
    let (rpc, _incoming) = wrapped("gjsbr", &body).await;
    feed(
        &rpc,
        ":set linebreak breakindent showbreak=↪ breakindentopt=sbr<CR>gg0",
    );
    feed(&rpc, "gj");
    let (line, col) = cursor(&rpc).await;
    assert_eq!(line, 1, "gj stays on the wrapped line");
    assert!(col > 0, "gj moved onto row 2");
    feed(&rpc, "gk");
    assert_eq!(cursor(&rpc).await, (1, 0), "gk back to screen column 0");
}

#[tokio::test]
async fn displaymotion_keeps_counts_and_operators_on_buffer_lines() {
    // A count stays a buffer-line count (so a `relativenumber` jump lands where the
    // gutter says), and an operator keeps `j`/`k` linewise.
    let body = format!("{}\ntwo\nthree\nfour\n", "a".repeat(200));
    let (rpc, _incoming) = wrapped("dmcount", &body).await;
    feed(&rpc, ":set displaymotion<CR>gg0");
    feed(&rpc, "2j");
    assert_eq!(cursor(&rpc).await, (3, 0), "2j counts buffer lines");
    feed(&rpc, "gg0dj");
    assert_eq!(
        lines(&rpc).await,
        vec!["three", "four"],
        "dj deletes two whole buffer lines"
    );
}

#[tokio::test]
async fn displaymotion_remembers_the_column_across_a_short_row() {
    // The wanted column survives a row too short to hold it, as `j` does: from
    // column 50, the second row of line 1 (20 cells) clamps to its end, and the
    // next `j` lands back on column 50 of line 2.
    let body = format!("{}\n{}\n", "a".repeat(100), "b".repeat(100));
    let (rpc, _incoming) = wrapped("dmsticky", &body).await;
    feed(&rpc, ":set displaymotion<CR>gg050l");
    feed(&rpc, "j");
    assert_eq!(
        cursor(&rpc).await,
        (1, 99),
        "clamped to the short row's end"
    );
    feed(&rpc, "j");
    assert_eq!(cursor(&rpc).await, (2, 50), "column 50 remembered");
    feed(&rpc, "kk");
    assert_eq!(cursor(&rpc).await, (1, 50), "and remembered going up");
}

#[tokio::test]
async fn displaymotion_steps_over_a_closed_fold() {
    // A closed fold is one display row: `j` lands on its header, then past it,
    // never inside its hidden range (as plain `j` does).
    let (rpc, _incoming) = wrapped("dmfold", "one\ntwo\nthree\nfour\n").await;
    feed(&rpc, ":set displaymotion<CR>2Gzfjgg");
    let _ = lines(&rpc).await;
    feed(&rpc, "j");
    assert_eq!(cursor(&rpc).await.0, 2, "onto the fold's header");
    feed(&rpc, "j");
    assert_eq!(cursor(&rpc).await.0, 4, "past the folded lines");
    feed(&rpc, "k");
    assert_eq!(cursor(&rpc).await.0, 2, "back up onto the header");
}

/// One buffer line of `rows` full 80-cell rows, each carrying its row number (`r00`,
/// `r01`, …) so a painted row says which row of the line it is. The number sits three
/// cells in, clear of the `<<<` a view opening partway through the line draws there.
fn tall_line(rows: usize) -> String {
    (0..rows)
        .map(|i| format!("{:.<80}", format!("...r{i:02}")))
        .collect()
}

#[tokio::test]
async fn displaymotion_scrolls_a_row_at_a_time_through_a_tall_line() {
    // A line taller than the window: `j` past the bottom row scrolls ONE row, so the
    // view opens partway through the line, instead of leaving the cursor off screen.
    let (rpc, mut incoming) = wrapped("dmtall", &format!("{}\nnext\n", tall_line(60))).await;
    let map = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>gg0").await;
    let th = view_lines(&map).len();
    assert!(th < 60, "the line is taller than the {th}-row window");

    let map = redraw_after(&rpc, &mut incoming, &"j".repeat(th)).await;
    let rows = view_lines(&map);
    // vim's `<<<` marks a top row that is not the start of its line.
    assert!(
        rows[0].starts_with("<<<r01"),
        "the partial top row is marked: {:?}",
        rows[0]
    );
    assert!(!rows[1].starts_with("<<<"), "only the top row");
    assert!(
        rows[0].contains("r01"),
        "one row scrolled off: {:?}",
        rows[0]
    );
    assert!(rows[th - 1].contains(&format!("r{th:02}")));
    assert_eq!(
        view_u64(&map, "cursor_row") as usize,
        th - 1,
        "cursor on the bottom row"
    );
    assert_eq!(cursor(&rpc).await, (1, th * 80));

    // A click on the partial view lands on the row it shows, not the line's first.
    bemtvi_test_harness::feed_mouse(&rpc, "left", "press", 0, 5);
    assert_eq!(
        cursor(&rpc).await,
        (1, 80 + 5),
        "row 0 shows the line's row 1"
    );

    // Back up past the top: the view follows a row at a time and opens on the line
    // again.
    let map = redraw_after(&rpc, &mut incoming, "k").await;
    assert!(
        view_lines(&map)[0].starts_with("...r00"),
        "the line's start, unmarked"
    );
    assert_eq!(view_u64(&map, "cursor_row"), 0);
}

#[tokio::test]
async fn displaymotion_opens_partway_through_the_line_above() {
    // Crossing from a wrapped line to the next one at the bottom scrolls one row, so
    // the top of the window can be the middle of the line above.
    let body = format!("{}\nlast\n", tall_line(60));
    let (rpc, mut incoming) = wrapped("dmabove", &body).await;
    let map = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>G").await;
    let th = view_lines(&map).len();
    // `G` shows the end of the tall line above `last`: its last `th - 1` rows.
    let rows = view_lines(&map);
    assert_eq!(rows[th - 1], "last");
    assert!(
        rows[0].contains(&format!("r{:02}", 60 - (th - 1))),
        "the window opens partway through the tall line: {:?}",
        rows[0]
    );
    // Off, the view only ever opens on a whole line: the tall line can't fit above
    // `last`, so `last` is the top row.
    let map = redraw_after(&rpc, &mut incoming, ":set nodisplaymotion<CR>").await;
    assert_eq!(view_lines(&map)[0], "last");
}

/// `tall_line(rows)` followed by `extra` short lines `l1`, `l2`, …, so the view has
/// somewhere to scroll past it.
fn tall_then_short(rows: usize, extra: usize) -> String {
    let mut body = tall_line(rows);
    for i in 1..=extra {
        body.push_str(&format!("\nl{i}"));
    }
    body.push('\n');
    body
}

#[tokio::test]
async fn ctrl_e_and_ctrl_y_scroll_a_screen_row_under_displaymotion() {
    let (rpc, mut incoming) = wrapped("dmce", &tall_then_short(3, 40)).await;
    let map = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>gg0<C-e>").await;
    let rows = view_lines(&map);
    assert!(
        rows[0].contains("r01"),
        "one row off the top: {:?}",
        rows[0]
    );
    // The cursor's row went off the top: it moves to the first row the view shows.
    assert_eq!(cursor(&rpc).await, (1, 80));
    assert_eq!(view_u64(&map, "cursor_row"), 0);

    let map = redraw_after(&rpc, &mut incoming, "<C-e>").await;
    assert!(view_lines(&map)[0].contains("r02"));
    let map = redraw_after(&rpc, &mut incoming, "<C-e>").await;
    assert_eq!(view_lines(&map)[0], "l1", "past the wrapped line");
    let map = redraw_after(&rpc, &mut incoming, "<C-y>").await;
    assert!(
        view_lines(&map)[0].contains("r02"),
        "back onto its last row"
    );
    // A count scrolls that many rows.
    let map = redraw_after(&rpc, &mut incoming, "2<C-y>").await;
    assert!(view_lines(&map)[0].contains("r00"));

    // Off, <C-e> drops the whole wrapped line at once.
    let map = redraw_after(&rpc, &mut incoming, ":set nodisplaymotion<CR>gg<C-e>").await;
    assert_eq!(view_lines(&map)[0], "l1");
}

#[tokio::test]
async fn ctrl_e_keeps_scrolloff_in_rows_under_displaymotion() {
    let (rpc, mut incoming) = wrapped("dmceso", &tall_then_short(10, 40)).await;
    let map = redraw_after(&rpc, &mut incoming, ":set displaymotion so=2<CR>gg0<C-e>").await;
    assert!(view_lines(&map)[0].contains("r01"));
    // Two rows of margin above the cursor: it sits on the line's row 3.
    assert_eq!(view_u64(&map, "cursor_row"), 2);
    assert_eq!(cursor(&rpc).await, (1, 3 * 80));
}

#[tokio::test]
async fn page_scrolls_page_through_a_tall_line_under_displaymotion() {
    let (rpc, mut incoming) = wrapped("dmpage", &tall_then_short(60, 5)).await;
    let map = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>gg0").await;
    let th = view_lines(&map).len();

    // <C-d>: half a window of rows; the cursor keeps its screen row.
    let half = th / 2;
    let map = redraw_after(&rpc, &mut incoming, "<C-d>").await;
    assert!(
        view_lines(&map)[0].contains(&format!("r{half:02}")),
        "half a page of rows: {:?}",
        view_lines(&map)[0]
    );
    assert_eq!(cursor(&rpc).await, (1, half * 80));
    assert_eq!(view_u64(&map, "cursor_row"), 0);
    let map = redraw_after(&rpc, &mut incoming, "<C-u>").await;
    assert!(view_lines(&map)[0].contains("r00"));

    // <C-f>: a window less two rows, still inside the 60-row line.
    let page = th - 2;
    let map = redraw_after(&rpc, &mut incoming, "<C-f>").await;
    assert!(view_lines(&map)[0].contains(&format!("r{page:02}")));
    assert_eq!(cursor(&rpc).await.0, 1, "the cursor stays on the tall line");
    let map = redraw_after(&rpc, &mut incoming, "<C-b>").await;
    assert!(view_lines(&map)[0].contains("r00"));

    // Off, <C-f> pages past the whole line.
    let map = redraw_after(&rpc, &mut incoming, ":set nodisplaymotion<CR>gg<C-f>").await;
    assert!(!view_lines(&map)[0].contains('r'));
}

#[tokio::test]
async fn the_wheel_scrolls_screen_rows_under_displaymotion() {
    let (rpc, mut incoming) = wrapped("dmwheel", &tall_then_short(10, 40)).await;
    feed(&rpc, ":set displaymotion mousescroll=ver:3<CR>gg0");
    let _ = lines(&rpc).await;
    bemtvi_test_harness::feed_mouse(&rpc, "wheel", "down", 3, 10);
    let map = redraw_after(&rpc, &mut incoming, "").await;
    assert!(
        view_lines(&map)[0].contains("r03"),
        "a notch is three screen rows: {:?}",
        view_lines(&map)[0]
    );
    assert_eq!(
        cursor(&rpc).await,
        (1, 3 * 80),
        "pulled onto the first row shown"
    );
    bemtvi_test_harness::feed_mouse(&rpc, "wheel", "up", 3, 10);
    let map = redraw_after(&rpc, &mut incoming, "").await;
    assert!(view_lines(&map)[0].contains("r00"));
}

/// The text of band row `row` of the redraw's scroll gesture.
fn scroll_line(map: &[(Value, Value)], row: usize) -> String {
    scroll(map)
        .and_then(|s| s.iter().find(|(k, _)| k.as_str() == Some("lines")))
        .and_then(|(_, v)| v.as_array())
        .and_then(|a| a.get(row))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn page_scrolls_slide_by_rows_under_displaymotion() {
    // <C-d> inside a tall wrapped line slides the band by screen rows: it starts on
    // the row the view opened on and settles on the row it opens on now, partway
    // through the line, and the cursor slides down its wrap rows with it.
    let (rpc, mut incoming) = wrapped("dmslide", &tall_then_short(60, 5)).await;
    let map = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>gg0").await;
    let th = view_lines(&map).len();
    let half = th / 2;

    let map = scroll_after(&rpc, &mut incoming, "<C-d>").await;
    assert_eq!(scroll_u64(&map, "from_row"), 0);
    assert_eq!(scroll_u64(&map, "to_row") as usize, half);
    assert!(scroll_line(&map, half).contains(&format!("r{half:02}")));
    assert_eq!(scroll_u64(&map, "from_cursor_row"), 0);
    assert_eq!(scroll_u64(&map, "to_cursor_row") as usize, half);
    // Settled, the view opens on that same row.
    assert!(view_lines(&map)[0].contains(&format!("r{half:02}")));

    // From a partial top: the band starts on the row that view opened on (so it
    // never carries the rows above it), and slides down half a window from there.
    let map = scroll_after(&rpc, &mut incoming, "<C-d>").await;
    assert_eq!(scroll_u64(&map, "from_row"), 0);
    assert!(scroll_line(&map, 0).contains(&format!("r{half:02}")));
    assert_eq!(scroll_u64(&map, "to_row") as usize, half);
    assert!(scroll_line(&map, half).contains(&format!("r{:02}", 2 * half)));
}

#[tokio::test]
async fn a_one_row_ctrl_e_does_not_slide_under_displaymotion() {
    // As a one-line <C-e> stays crisp, so does a one-row one.
    let (rpc, mut incoming) = wrapped("dmcrisp", &tall_then_short(10, 40)).await;
    let _ = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>gg0").await;
    let map = redraw_after(&rpc, &mut incoming, "<C-e>").await;
    assert!(view_lines(&map)[0].contains("r01"));
    assert!(scroll(&map).is_none(), "a one-row scroll carries no slide");
    // Three rows does.
    let map = scroll_after(&rpc, &mut incoming, "3<C-e>").await;
    assert_eq!(
        scroll_u64(&map, "from_row"),
        0,
        "the band starts where the view was"
    );
    assert_eq!(scroll_u64(&map, "to_row"), 3);
    assert!(scroll_line(&map, 3).contains("r04"));
}

#[tokio::test]
async fn h_m_l_land_on_the_rows_a_partial_view_shows() {
    // With the view opening partway through a wrapped line, `H` is the first row it
    // shows (not the line's hidden start), and `M` / `L` count screen rows, so none
    // of the three scrolls the view to reach its row.
    let (rpc, mut incoming) = wrapped("dmhml", &tall_then_short(6, 60)).await;
    let map = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>gg0").await;
    let th = view_lines(&map).len();
    let map = redraw_after(&rpc, &mut incoming, "3j2<C-e>").await;
    assert!(view_lines(&map)[0].starts_with("<<<r02"));

    for (keys, row) in [("H", 0), ("L", th - 1), ("M", (th - 1) / 2), ("2H", 1)] {
        let map = redraw_after(&rpc, &mut incoming, keys).await;
        assert!(
            view_lines(&map)[0].starts_with("<<<r02"),
            "{keys} leaves the view where it is: {:?}",
            view_lines(&map)[0]
        );
        assert_eq!(
            view_u64(&map, "cursor_row") as usize,
            row,
            "{keys} lands on row {row}"
        );
    }
    // `H` lands on the row's own start, two rows into the tall line.
    feed(&rpc, "H");
    assert_eq!(cursor(&rpc).await, (1, 2 * 80));
}

#[tokio::test]
async fn a_partial_top_reads_back_restores_and_fires_winscrolled() {
    let (rpc, mut incoming) = wrapped("dmview", &tall_then_short(6, 60)).await;
    let _ = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>gg0").await;
    exec_lua(
        &rpc,
        "_G.n = 0
         vim.api.nvim_create_autocmd('WinScrolled', { callback = function() _G.n = _G.n + 1 end })",
    )
    .await;

    // A <C-e> that keeps the same top line still scrolls the window.
    let _ = redraw_after(&rpc, &mut incoming, "<C-e>").await;
    assert_eq!(exec_lua(&rpc, "return _G.n").await.as_u64(), Some(1));
    let _ = redraw_after(&rpc, &mut incoming, "<C-e>").await;
    assert_eq!(exec_lua(&rpc, "return _G.n").await.as_u64(), Some(2));

    // `winsaveview()` says where: two rows (160 columns) into line 1.
    let v = exec_lua(
        &rpc,
        "local v = btv.win.saveview() return v.topline .. ',' .. v.skiprow .. ',' .. v.skipcol",
    )
    .await;
    assert_eq!(v.as_str(), Some("1,2,160"));

    // …and `restview` puts a partial top back.
    let _ = redraw_after(&rpc, &mut incoming, "gg").await;
    exec_lua(&rpc, "btv.win.restview(0, { topline = 1, skiprow = 3 })").await;
    let map = redraw_after(&rpc, &mut incoming, "").await;
    assert!(
        view_lines(&map)[0].starts_with("<<<r03"),
        "restored three rows in: {:?}",
        view_lines(&map)[0]
    );

    // Leaving the buffer and coming back restores its top line, but whole: a partial
    // top is never restored (nor is one in a session or shada).
    let other = write_temp("dmother", "txt", "other\n");
    let _ = redraw_after(&rpc, &mut incoming, &format!(":e {other}<CR>")).await;
    let map = redraw_after(&rpc, &mut incoming, ":b#<CR>").await;
    assert!(
        view_lines(&map)[0].starts_with("...r"),
        "back on the whole line: {:?}",
        view_lines(&map)[0]
    );
    exec_lua(&rpc, "btv.win.restview(0, { topline = 1, skiprow = 3 })").await;

    // Without the option there is no partial top to restore: the whole line shows.
    let _ = redraw_after(&rpc, &mut incoming, ":set nodisplaymotion<CR>").await;
    exec_lua(&rpc, "btv.win.restview(0, { topline = 1, skiprow = 3 })").await;
    let map = redraw_after(&rpc, &mut incoming, "").await;
    assert!(view_lines(&map)[0].starts_with("...r00"));
}

#[tokio::test]
async fn overlays_clip_and_rebase_to_the_wrap_segment() {
    // The proof of the segment-aware projection fix: a per-row overlay computed in
    // full-line columns (here an inline `virt_text` extmark) is clipped to the wrap
    // segment its anchor falls in and rebased to that row's local columns — so on a
    // wrapped line it lands on the right continuation row, at the right column, not
    // drifted by the segment offset. Uses an extmark (hermetic — no LSP/treesitter).
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(&rpc, "i");
    feed(&rpc, &"a".repeat(200)); // one line, wraps to 80 + 80 + 40
    feed(&rpc, "<Esc>");
    // Inline virt_text anchored at column 100 — inside the SECOND display row's
    // segment [80, 160), so at row-local column 20 on row 1.
    exec_lua(
        &rpc,
        r#"local ns = vim.api.nvim_create_namespace("vt")
           vim.api.nvim_buf_set_extmark(0, ns, 0, 100, {
               virt_text = { { "HINT", "Comment" } },
               virt_text_pos = "inline",
           })"#,
    )
    .await;
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;

    // Per row, the inline virt_text anchor columns ([pos, col, hl_mode, chunks];
    // pos 1 = inline).
    let cols = |row: usize| -> Vec<u64> {
        view_get(&map, "virt_text")
            .and_then(Value::as_array)
            .and_then(|rows| rows.get(row))
            .and_then(Value::as_array)
            .map(|places| {
                places
                    .iter()
                    .filter_map(|p| {
                        let p = p.as_array()?;
                        (p[0].as_u64()? == 1).then(|| p[1].as_u64())?
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    assert!(
        cols(0).is_empty(),
        "the anchor is not on the first display row"
    );
    assert_eq!(
        cols(1),
        vec![20],
        "inline virt_text lands on the continuation row, rebased to column 20"
    );
}

#[tokio::test]
async fn signcolumn_narrows_the_wrap_width() {
    // The sign column is carved out of the same content box the text lives in, so a
    // soft-wrapped line must wrap into `width - sign_width` cells. Projecting the
    // full width instead pushes each row's tail past the right edge, where the client
    // clips it — text silently lost, `sign_width` cells per row.
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(&rpc, ":set signcolumn=yes<CR>"); // one 2-cell sign column
    feed(&rpc, "i");
    feed(&rpc, &"a".repeat(200));
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;

    assert_eq!(field(&map, "sign_width").and_then(Value::as_u64), Some(2));
    let lines = view_lines(&map);
    assert_eq!(
        lines[0].chars().count(),
        78,
        "80-cell content box minus the 2-cell sign column"
    );
    assert_eq!(lines[1].chars().count(), 78, "so does every continuation");
    assert_eq!(
        lines[0..3].iter().map(|l| l.chars().count()).sum::<usize>(),
        200,
        "the whole line is laid out, nothing clipped off the right edge"
    );
    // The cursor (last 'a', byte 199) rides the same narrowed segments: rows of 78
    // put it on row 2 at row-local column 43 (199 - 156).
    assert_eq!(view_u64(&map, "cursor_row"), 2);
    assert_eq!(view_u64(&map, "cursor_screen_col"), 43);
}

#[tokio::test]
async fn foldcolumn_narrows_the_wrap_width() {
    // Same story for `'foldcolumn'`: the client carves it off the left of the same
    // content box (ahead of the sign column), so the wrap width owes it too.
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(&rpc, ":set foldcolumn=3<CR>");
    feed(&rpc, "i");
    feed(&rpc, &"a".repeat(200));
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;

    assert_eq!(view_u64(&map, "foldcolumn_width"), 3);
    let lines = view_lines(&map);
    assert_eq!(
        lines[0].chars().count(),
        77,
        "80-cell content box minus the 3-cell fold gutter"
    );
    assert_eq!(
        lines[0..3].iter().map(|l| l.chars().count()).sum::<usize>(),
        200,
        "nothing clipped off the right edge"
    );
}

#[tokio::test]
async fn a_dynamic_sign_column_narrows_the_wrap_width() {
    // `signcolumn=auto` reserves nothing until a sign appears, then grows to 2 cells.
    // The rendered width is server-side (core can't see extmark/diagnostic signs), so
    // the wrap width has to follow the width the window *last rendered*, not just the
    // static `yes:n` floor.
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(&rpc, "i");
    feed(&rpc, &"a".repeat(200));
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert_eq!(field(&map, "sign_width").and_then(Value::as_u64), Some(0));
    assert_eq!(
        view_lines(&map)[0].chars().count(),
        80,
        "no sign, no gutter"
    );

    exec_lua(
        &rpc,
        r#"
        local ns = vim.api.nvim_create_namespace('wrapsign')
        vim.api.nvim_buf_set_extmark(0, ns, 0, 0, { sign_text = '>>' })
        "#,
    )
    .await;
    // The width core wraps to is the one the previous frame rendered, so let the sign
    // land in a frame before asserting on the frame that follows it.
    let _ = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;

    assert_eq!(field(&map, "sign_width").and_then(Value::as_u64), Some(2));
    let lines = view_lines(&map);
    assert_eq!(
        lines[0].chars().count(),
        78,
        "the grown sign column narrows the text area"
    );
    assert_eq!(
        lines[0..3].iter().map(|l| l.chars().count()).sum::<usize>(),
        200,
        "nothing clipped off the right edge"
    );
}

#[tokio::test]
async fn showbreak_prefixes_continuation_rows_and_reduces_wrap_width() {
    // `:set showbreak=>>` draws a marker at the start of every soft-wrap continuation
    // row; the marker consumes leading cells, so a continuation wraps into
    // `width - marker_width` text cells. The first display row has no marker. The
    // cursor lands past the marker on a continuation row.
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(&rpc, ":set showbreak=>><CR>");
    feed(&rpc, "i");
    feed(&rpc, &"a".repeat(200)); // wraps to 80, then 78 + 78 + ... at width-2
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;

    let lines = view_lines(&map);
    assert_eq!(
        lines[0].chars().count(),
        80,
        "first row: full width, no marker"
    );
    assert!(
        !lines[0].starts_with(">>"),
        "the first row carries no marker"
    );
    assert!(
        lines[1].starts_with(">>"),
        "continuation row starts with the marker"
    );
    assert_eq!(
        lines[1].chars().count(),
        80,
        "marker (2) + 78 text cells fills the row"
    );
    assert_eq!(
        &lines[1][2..],
        &"a".repeat(78),
        "the marker precedes the wrapped text"
    );

    // gj from the first row's start lands on the second display row, just past the
    // marker (screen column 2), still on the same buffer line.
    feed(&rpc, "gg0");
    let map = redraw_after(&rpc, &mut incoming, "gj").await;
    assert_eq!(
        view_u64(&map, "cursor_row"),
        1,
        "cursor on the second display row"
    );
    assert_eq!(
        view_u64(&map, "cursor_screen_col"),
        2,
        "cursor sits past the 2-cell marker"
    );
}

#[tokio::test]
async fn showbreak_and_breakindent_order_and_briopt_sbr() {
    // With both `breakindent` and `showbreak`, vim's default draws the breakindent
    // first and the marker right before the wrapped text (`    >>text`), so the text
    // sits one marker-width past the indent. `:set breakindentopt=sbr` draws the
    // marker first and absorbs its width into the indent, so the text aligns exactly
    // under the line's indent (`>>  text`).
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(&rpc, ":set breakindent<CR>:set showbreak=>><CR>");
    feed(&rpc, "i");
    feed(&rpc, "    "); // 4-space indent
    feed(&rpc, &"a".repeat(200));
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;

    // Default order: 4 indent spaces, then the marker, then text (text at column 6).
    let lines = view_lines(&map);
    assert_eq!(
        &lines[1][..6],
        "    >>",
        "indent then marker, before the text"
    );
    assert_eq!(
        &lines[1][6..],
        &"a".repeat(74),
        "text wraps into width - 6 cells"
    );

    // `breakindentopt=sbr`: marker first, indent reduced by its width — text aligns
    // under the line's own indent (column 4).
    let map = redraw_after(&rpc, &mut incoming, ":set breakindentopt=sbr<CR>").await;
    let lines = view_lines(&map);
    assert_eq!(
        &lines[1][..4],
        ">>  ",
        "marker then reduced indent, text at column 4"
    );
    assert_eq!(
        &lines[1][4..],
        &"a".repeat(76),
        "text wraps into width - 4 cells"
    );
}

#[tokio::test]
async fn breakindent_indents_continuation_rows_to_match_the_line() {
    // `:set breakindent` indents continuation rows to match the wrapped line's own
    // leading whitespace, so the wrapped text reads as a hanging block.
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(&rpc, ":set breakindent<CR>");
    feed(&rpc, "i");
    feed(&rpc, "    "); // 4-space indent
    feed(&rpc, &"a".repeat(200));
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;

    let lines = view_lines(&map);
    // First row: 4 indent + 76 a's = 80. Continuation rows: 4 spaces of breakindent
    // then 76 a's (wrapped into width - 4 cells).
    assert_eq!(lines[0].chars().count(), 80);
    assert!(
        lines[1].starts_with("    "),
        "continuation indented 4 cells"
    );
    assert_eq!(&lines[1][..4], "    ");
    assert_eq!(
        &lines[1][4..],
        &"a".repeat(76),
        "wrapped text aligns under the line's indent"
    );
}

#[tokio::test]
async fn wrap_continuation_rows_are_flagged_for_a_blank_gutter() {
    // A wrapped line's number shows on its first display row only; the client blanks
    // the gutter on the continuation rows. The server marks them with a per-row
    // `continuation` flag (the wire signal), while `numbers` still repeats the line
    // number on every row (so highlights / diagnostics keep their row→line mapping
    // and a continuation stays distinct from a `~` filler).
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, ":set nonumber<CR>:set norelativenumber<CR>");
    feed(&rpc, "ishort<CR>");
    feed(&rpc, &"a".repeat(200)); // a line that wraps to 80 + 80 + 40
    let map = redraw_after(&rpc, &mut incoming, "<Esc>:set wrap<CR>").await;

    let cont = view_continuation(&map);
    let nums = view_numbers(&map);
    // Row 0: "short" (line 1, first row). Rows 1..=3: line 2's first + two
    // continuations. The first row of each line is not a continuation; the wrap
    // rows are.
    assert!(!cont[0], "line 1's only row is not a continuation");
    assert!(!cont[1], "line 2's first display row is not a continuation");
    assert!(cont[2], "line 2's second display row is a continuation");
    assert!(cont[3], "line 2's third display row is a continuation");
    // `numbers` still carries the line number on every row of line 2 (1-based 2).
    assert_eq!(nums[1], Some(2));
    assert_eq!(
        nums[2],
        Some(2),
        "continuation keeps its line number on the wire"
    );
    assert_eq!(nums[3], Some(2));
    // Past the buffer: `~` filler rows are neither numbered nor continuations.
    let last = cont.len() - 1;
    assert!(!cont[last], "a `~` filler is not a continuation");
    assert_eq!(nums[last], None, "a `~` filler carries no number");
}

#[tokio::test]
async fn g0_g_caret_g_dollar_move_within_the_display_row() {
    // `g0`/`g^`/`g$` are the within-row siblings of `gj`/`gk`: they move to the
    // first column / first non-blank / last column of the cursor's *display* row,
    // bounded by its soft-wrap segment rather than the whole buffer line.
    let (rpc, _incoming) = start(None).await; // bound to keep the RPC alive
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(&rpc, "i");
    // "  " + 198 'a's: wraps to [0,80) [80,160) [160,200). The second segment is
    // all 'a's; the first has two leading blanks.
    feed(&rpc, &format!("{}{}", "  ", "a".repeat(198)));
    feed(&rpc, "<Esc>");
    let _ = lines(&rpc).await;

    // Land mid-second-segment, then snap to its edges.
    feed(&rpc, "gg0gj10l"); // second display row (col 80) + 10 → col 90
    assert_eq!(cursor(&rpc).await, (1, 90), "precondition: mid second row");
    feed(&rpc, "g0");
    assert_eq!(cursor(&rpc).await, (1, 80), "g0 → first column of the row");
    feed(&rpc, "g$");
    assert_eq!(cursor(&rpc).await, (1, 159), "g$ → last column of the row");

    // On the first display row, g^ skips the two leading blanks; g0 does not.
    feed(&rpc, "gg5l"); // first display row
    feed(&rpc, "g0");
    assert_eq!(cursor(&rpc).await, (1, 0), "g0 → column 0 (with blanks)");
    feed(&rpc, "g^");
    assert_eq!(
        cursor(&rpc).await,
        (1, 2),
        "g^ → first non-blank of the row"
    );

    // With `nowrap`, g0/g$/g^ collapse to plain 0/$/^ over the whole line.
    feed(&rpc, ":set nowrap<CR>gg");
    feed(&rpc, "g$");
    assert_eq!(cursor(&rpc).await, (1, 199), "nowrap g$ == $ (line end)");
    feed(&rpc, "g0");
    assert_eq!(cursor(&rpc).await, (1, 0), "nowrap g0 == 0");
}

#[tokio::test]
async fn scroll_band_carries_diagnostic_arrays() {
    // Diagnostic underlines and signs ride the scroll band now (they were settle-only):
    // `project_band` mirrors `window_value`, so the band carries a per-row
    // `diagnostics` and `diagnostics_signs` array aligned with its rows. Without a
    // language server the spans are empty, but the arrays must be present and
    // row-aligned so the client paints them frame by frame as they slide.
    let body: String = (1..=100).map(|i| format!("line {i}\n")).collect();
    let path = write_temp("scrolldiag", "txt", &body);
    let (rpc, mut incoming) = start(Some(path)).await;
    let _ = lines(&rpc).await; // barrier
    let map = scroll_after(&rpc, &mut incoming, "<C-d>").await;

    let band_len = scroll_lines_len(&map);
    assert!(band_len > 0, "the band over-scans at least the viewport");
    assert_eq!(
        scroll_array_len(&map, "diagnostics"),
        Some(band_len),
        "diagnostic underlines ride the band, aligned with its rows"
    );
    assert_eq!(
        scroll_array_len(&map, "diagnostics_signs"),
        Some(band_len),
        "diagnostic signs ride the band, aligned with its rows"
    );
}

#[tokio::test]
async fn client_set_diagnostics_paint_without_a_server() {
    // `vim.diagnostic.set` — a pure-Lua plugin's own diagnostics, with no LSP
    // server attached — must reach the three render surfaces (underline span,
    // gutter sign, inline virtual text), not just the `vim.diagnostic.get`
    // read-back. The `col`/`end_col` are native byte columns (encoding-free).
    let path = write_temp("clientdiag", "txt", "hello world\nsecond line\n");
    let (rpc, mut incoming) = start(Some(path)).await;
    let _ = lines(&rpc).await; // barrier

    exec_lua(
        &rpc,
        r#"
        vim.diagnostic.config({ underline = true, virtual_text = true, signs = true })
        vim.diagnostic.set(1, 0, {
          { lnum = 0, col = 0, end_lnum = 0, end_col = 5, severity = 1, message = "boom" },
        })
        "#,
    )
    .await;

    let view = redraw_after(&rpc, &mut incoming, "<Esc>").await;

    // Underline: row 0 carries one [0,5) span at severity 1 (error).
    let diags = view_diag_spans(&view);
    assert_eq!(
        diags.first().cloned().unwrap_or_default(),
        vec![(0, 5, 1)],
        "client-set underline paints on row 0: {diags:?}"
    );
    // Gutter sign: row 0 carries the error glyph.
    let signs = view_diag_signs(&view);
    assert_eq!(
        signs.first().cloned().flatten(),
        Some(("E".to_string(), 1)),
        "client-set sign paints on row 0: {signs:?}"
    );
    // Inline virtual text: row 0 carries the message at severity 1.
    let virt = view_diag_virt(&view);
    assert!(
        virt.first()
            .cloned()
            .flatten()
            .is_some_and(|(t, sev)| t.contains("boom") && sev == 1),
        "client-set virtual text paints on row 0: {virt:?}"
    );

    // `vim.diagnostic.reset` must unpaint them again (the reverse sync clears the
    // server's render store), not just empty the Lua read-back.
    exec_lua(&rpc, "vim.diagnostic.reset(1, 0)").await;
    let view = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert!(
        view_diag_spans(&view).iter().all(Vec::is_empty),
        "reset clears the underline: {:?}",
        view_diag_spans(&view)
    );
    assert!(
        view_diag_signs(&view).iter().all(Option::is_none),
        "reset clears the sign: {:?}",
        view_diag_signs(&view)
    );
}

#[tokio::test]
async fn multiple_diagnostics_on_one_line_pick_most_severe_and_keep_span_order() {
    // Guards the per-frame diagnostics index against the old per-row scan: when
    // several diagnostics start on the same line, the sign / virtual-text slot
    // must go to the most severe one (ties → leftmost column), regardless of the
    // order they were set in — and every underline span on the row must still be
    // emitted, in the order the merged list yields them. A lower-severity entry
    // is set FIRST so a naive "first match wins" bucket would pick the wrong one.
    let path = write_temp("multidiag", "txt", "hello world\nsecond line\n");
    let (rpc, mut incoming) = start(Some(path)).await;
    let _ = lines(&rpc).await; // barrier

    exec_lua(
        &rpc,
        r#"
        vim.diagnostic.config({ underline = true, virtual_text = true, signs = true })
        vim.diagnostic.set(1, 0, {
          -- severity 2 (warn) set first, spanning cols 6..11 ("world")
          { lnum = 0, col = 6, end_lnum = 0, end_col = 11, severity = 2, message = "warn here" },
          -- severity 1 (error) set second, spanning cols 0..5 ("hello")
          { lnum = 0, col = 0, end_lnum = 0, end_col = 5, severity = 1, message = "boom" },
        })
        "#,
    )
    .await;

    let view = redraw_after(&rpc, &mut incoming, "<Esc>").await;

    // Underline: both spans paint on row 0, in merged (set) order — warn span
    // first (it was set first), then the error span.
    let diags = view_diag_spans(&view);
    assert_eq!(
        diags.first().cloned().unwrap_or_default(),
        vec![(6, 11, 2), (0, 5, 1)],
        "both diagnostics underline row 0 in merged order: {diags:?}"
    );
    // Sign + virtual text: the most severe (error, severity 1) wins the single
    // slot even though the warn was set first.
    assert_eq!(
        view_diag_signs(&view).first().cloned().flatten(),
        Some(("E".to_string(), 1)),
        "the error sign wins the row's one sign slot: {:?}",
        view_diag_signs(&view)
    );
    assert!(
        view_diag_virt(&view)
            .first()
            .cloned()
            .flatten()
            .is_some_and(|(t, sev)| t.contains("boom") && sev == 1),
        "the error message wins the row's inline slot: {:?}",
        view_diag_virt(&view)
    );
}

#[tokio::test]
async fn scroll_band_carries_search_highlights() {
    // hlsearch matches must ride the scroll band, not vanish until the slide
    // settles: the band's `search` spans cover its rows so the client paints them
    // frame by frame. Every line holds "needle" at columns 0..6.
    let body: String = (1..=100).map(|i| format!("needle {i}\n")).collect();
    let path = write_temp("scrollhl", "txt", &body);
    let (rpc, mut incoming) = start(Some(path)).await;

    // Activate hlsearch, then scroll a half page so a band is projected.
    feed(&rpc, "/needle<CR>");
    let _ = lines(&rpc).await; // barrier: flush the search redraw
    let map = scroll_after(&rpc, &mut incoming, "<C-d>").await;

    let search = scroll_search(&map);
    let band_len = scroll_lines_len(&map);
    assert_eq!(
        search.len(),
        band_len,
        "search spans align with the band rows"
    );
    // Every band row over real buffer lines carries the one "needle" match (0..6);
    // rows past the buffer carry none.
    assert_eq!(
        search.first().cloned().unwrap_or_default(),
        vec![(0, 6)],
        "the first band row keeps its hlsearch match while sliding"
    );
    assert!(
        search.iter().take(100).all(|row| row == &vec![(0, 6)]),
        "every band row over the buffer keeps its match: {search:?}"
    );
}

#[tokio::test]
async fn visual_scroll_band_carries_the_maximal_selection_extent() {
    // A scroll in visual mode slides the selection with the text. The band must
    // carry the selection over the *maximal* extent the slide touches — anchor →
    // the scroll endpoint furthest from the anchor — so the client can grow it
    // (scrolling away from the anchor) *and* shrink it (scrolling back) by clipping
    // to the interpolated cursor. Projecting only the destination cursor's extent
    // would collapse the band to the *small* end while shrinking, and the rows the
    // cursor sweeps back across would flash instead of sliding.
    let path = write_n_lines("vsel", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // Linewise visual from line 0 (anchor), then <C-d>: cursor + viewport 0 -> 12.
    feed(&rpc, "V");
    let down = scroll_after(&rpc, &mut incoming, "<C-d>").await;
    assert_eq!(scroll_u64(&down, "from_cursor"), 0);
    assert_eq!(scroll_u64(&down, "to_cursor"), 12);
    // Anchor (line 0) is above the cursor, so the selection extends downward.
    assert_eq!(scroll_sel_extends_down(&down), Some(true));
    // Band (base_line 0) selects lines 0..=12 — the full extent — and nothing past.
    let sel = scroll_selection(&down);
    assert!(sel[0].is_some(), "line 0 (the anchor) is selected");
    assert!(sel[12].is_some(), "line 12 (the cursor) is selected");
    assert!(sel[13].is_none(), "line 13 past the cursor is not selected");

    // Now <C-u> shrinks the selection back toward the anchor: cursor 12 -> 0. The
    // furthest endpoint from the anchor is the *source* cursor (12), so the band
    // still carries lines 0..=12 — the rows the cursor sweeps back across stay in
    // the band to be revealed/hidden per frame, rather than collapsing to line 0.
    let up = scroll_after(&rpc, &mut incoming, "<C-u>").await;
    assert_eq!(scroll_u64(&up, "from_cursor"), 12);
    assert_eq!(scroll_u64(&up, "to_cursor"), 0);
    assert_eq!(scroll_sel_extends_down(&up), Some(true));
    let sel = scroll_selection(&up);
    assert!(
        sel[12].is_some(),
        "the band keeps the maximal (source) extent while shrinking, not just the destination line 0"
    );
}

#[tokio::test]
async fn search_next_animates_the_jump_to_an_offscreen_match() {
    // `n` is a navigation, so a jump to an off-screen match scrolls the viewport
    // and animates — like the explicit scrolls. (The committed `/pattern<CR>` runs
    // in command mode and is left crisp; only `n`/`N` from normal mode animate.)
    let body: String = (0..100)
        .map(|i| if i == 4 || i == 89 { "needle\n" } else { "x\n" })
        .collect();
    let path = write_temp("nsearch", "txt", &body);
    let (rpc, mut incoming) = start(Some(path)).await;

    // First match is on line 5 (on screen); the committed search itself isn't animated.
    let _ = redraw_after(&rpc, &mut incoming, "/needle<CR>").await;
    // `n` jumps to the far match on line 90 — off screen, so the slide animates.
    let map = scroll_after(&rpc, &mut incoming, "n").await;
    assert_eq!(
        scroll_u64(&map, "to_cursor"),
        89,
        "n lands on line 90 (index 89)"
    );
}

#[tokio::test]
async fn jumplist_navigation_animates_the_scroll() {
    // `<C-o>`/`<C-i>` walk the jumplist; landing off screen scrolls and animates.
    let path = write_n_lines("jumpscroll", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // `G` jumps to the last line (recording line 1) and scrolls there.
    let _ = scroll_after(&rpc, &mut incoming, "G").await;
    // `<C-o>` returns to the pre-jump line 1 — a jump back up the file, animated.
    let back = scroll_after(&rpc, &mut incoming, "<C-o>").await;
    assert_eq!(scroll_u64(&back, "to_cursor"), 0, "<C-o> returns to line 1");
    // `<C-i>` walks forward again to the last line, animated.
    let fwd = scroll_after(&rpc, &mut incoming, "<C-i>").await;
    assert_eq!(
        scroll_u64(&fwd, "to_cursor"),
        99,
        "<C-i> returns to the last line"
    );
}

#[tokio::test]
async fn zz_centers_the_cursor_line() {
    // `zz` parks the cursor's line in the middle of the window without moving the
    // cursor. Window height 24 → the line sits `height/2 == 12` rows from the top.
    let path = write_n_lines("zz", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // `50G` lands the cursor on line 50 (index 49) at the bottom of the screen.
    let _ = scroll_after(&rpc, &mut incoming, "50G").await;
    let map = scroll_after(&rpc, &mut incoming, "zz").await;

    assert_eq!(scroll_u64(&map, "to_top"), 37, "line 49 centered: 49 - 12");
    assert_eq!(scroll_u64(&map, "from_cursor"), 49);
    assert_eq!(
        scroll_u64(&map, "to_cursor"),
        49,
        "zz leaves the cursor put"
    );
    assert_eq!(cursor(&rpc).await, (50, 0), "cursor stays on line 50");
}

#[tokio::test]
async fn zt_puts_the_cursor_line_at_the_top() {
    // `zt` scrolls so the cursor's line becomes the top visible row.
    let path = write_n_lines("zt", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    let _ = scroll_after(&rpc, &mut incoming, "50G").await;
    let map = scroll_after(&rpc, &mut incoming, "zt").await;

    assert_eq!(scroll_u64(&map, "to_top"), 49, "line 49 to the top row");
    assert_eq!(
        scroll_u64(&map, "to_cursor"),
        49,
        "zt leaves the cursor put"
    );
    // The settled viewport shows line 50 on the first row.
    let settled = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert_eq!(first_visible_line(&settled), "line50");
}

#[tokio::test]
async fn zb_puts_the_cursor_line_at_the_bottom() {
    // `zb` scrolls so the cursor's line becomes the bottom visible row.
    let path = write_n_lines("zb", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // Center first (top 37) so there is room to scroll the line down to the bottom.
    let _ = scroll_after(&rpc, &mut incoming, "50G").await;
    let _ = scroll_after(&rpc, &mut incoming, "zz").await;
    let map = scroll_after(&rpc, &mut incoming, "zb").await;

    // Bottom row = top + height - 1, so top = 49 + 1 - 24 = 26.
    assert_eq!(scroll_u64(&map, "to_top"), 26, "line 49 to the bottom row");
    assert_eq!(
        scroll_u64(&map, "to_cursor"),
        49,
        "zb leaves the cursor put"
    );
}

#[tokio::test]
async fn z_enter_tops_the_line_and_moves_to_first_non_blank() {
    // `z<CR>` is `zt` that also drops the cursor on the line's first non-blank,
    // unlike `zt`/`zz`/`zb` which keep the column. Build a buffer whose line 50 is
    // indented so the two behaviors are distinguishable.
    let body: String = (1..=100)
        .map(|i| {
            if i == 50 {
                "    indented\n".to_string()
            } else {
                format!("line{i}\n")
            }
        })
        .collect();
    let path = write_temp("zcr", "txt", &body);
    let (rpc, mut incoming) = start(Some(path)).await;

    // Sit the cursor on the indented line at column 0, then `z<CR>`.
    let _ = scroll_after(&rpc, &mut incoming, "50G0").await;
    let map = scroll_after(&rpc, &mut incoming, "z<CR>").await;

    assert_eq!(
        scroll_u64(&map, "to_top"),
        49,
        "z<CR> tops the line like zt"
    );
    assert_eq!(
        cursor(&rpc).await,
        (50, 4),
        "z<CR> moves to the first non-blank (column 4)"
    );
}

#[tokio::test]
async fn z_dot_centers_the_line_and_moves_to_first_non_blank() {
    // `z.` is `zz` plus the first-non-blank jump.
    let body: String = (1..=100)
        .map(|i| {
            if i == 50 {
                "  two\n".to_string()
            } else {
                format!("line{i}\n")
            }
        })
        .collect();
    let path = write_temp("zdot", "txt", &body);
    let (rpc, mut incoming) = start(Some(path)).await;

    let _ = scroll_after(&rpc, &mut incoming, "50G0").await;
    let map = scroll_after(&rpc, &mut incoming, "z.").await;

    assert_eq!(scroll_u64(&map, "to_top"), 37, "z. centers like zz");
    assert_eq!(
        cursor(&rpc).await,
        (50, 2),
        "z. moves to the first non-blank (column 2)"
    );
}

#[tokio::test]
async fn counted_zt_targets_the_given_line() {
    // `{count}zt` moves the cursor to line {count} (1-based) and tops it — vim's
    // `{count}z<CR>`/`zt`. From the file head, `30zt` jumps to line 30 and scrolls.
    let path = write_n_lines("countzt", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    let map = scroll_after(&rpc, &mut incoming, "30zt").await;

    assert_eq!(scroll_u64(&map, "to_cursor"), 29, "cursor jumps to line 30");
    assert_eq!(scroll_u64(&map, "to_top"), 29, "line 30 to the top row");
    assert_eq!(cursor(&rpc).await, (30, 0));
}

#[tokio::test]
async fn zz_in_visual_mode_keeps_the_selection() {
    // The z-family works in visual mode: it repositions the view and leaves the
    // selection (and visual mode) intact.
    let path = write_n_lines("zzvis", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    feed(&rpc, "V"); // linewise visual from line 1
    let _ = scroll_after(&rpc, &mut incoming, "50G").await; // extend selection to line 50
    let map = scroll_after(&rpc, &mut incoming, "zz").await;

    assert_eq!(scroll_u64(&map, "to_top"), 37, "zz centers in visual too");
    assert_eq!(
        mode(&rpc).await,
        "V",
        "still in linewise visual mode after zz"
    );
}

#[tokio::test]
async fn changelist_navigation_animates_the_scroll() {
    // `g;` steps to an older change; when it's off screen the viewport slides.
    let path = write_n_lines("changescroll", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // A change low in the file, then one near the bottom (leaving the cursor there).
    feed(&rpc, "5Gx");
    feed(&rpc, "90Gx");
    // `g;` jumps back to the older change on line 5 — off screen now, so it animates.
    let map = scroll_after(&rpc, &mut incoming, "g;").await;
    assert_eq!(
        scroll_u64(&map, "to_cursor"),
        4,
        "g; lands on the line-5 change"
    );
}

/// The scroll gesture `keys` produces in a fresh 100-line buffer after `setup`, as
/// `(from_top, to_top, from_cursor, to_cursor)`.
async fn scroll_of(tag: &str, setup: &str, keys: &str) -> (u64, u64, u64, u64) {
    let path = write_n_lines(tag, 100);
    let (rpc, mut incoming) = start(Some(path)).await;
    if !setup.is_empty() {
        let _ = redraw_after(&rpc, &mut incoming, setup).await;
    }
    let map = scroll_after(&rpc, &mut incoming, keys).await;
    (
        scroll_u64(&map, "from_top"),
        scroll_u64(&map, "to_top"),
        scroll_u64(&map, "from_cursor"),
        scroll_u64(&map, "to_cursor"),
    )
}

#[tokio::test]
async fn page_down_scrolls_a_full_page_like_ctrl_f() {
    // vim's <PageDown> is <C-f>: a full page (height 24 - 2 = 22), not <C-d>'s half.
    let pgdn = scroll_of("pgdn", "", "<PageDown>").await;
    assert_eq!((pgdn.0, pgdn.1), (0, 22), "a full page down");
    assert_eq!(
        pgdn,
        scroll_of("pgdn_cf", "", "<C-f>").await,
        "identical to <C-f>"
    );
}

#[tokio::test]
async fn page_up_scrolls_a_full_page_like_ctrl_b() {
    // vim's <PageUp> is <C-b>. From a page down, it goes back to the top.
    let pgup = scroll_of("pgup", "<C-f>", "<PageUp>").await;
    assert_eq!((pgup.0, pgup.1), (22, 0), "a full page up");
    assert_eq!(
        pgup,
        scroll_of("pgup_cb", "<C-f>", "<C-b>").await,
        "identical to <C-b>"
    );
}

/// The window's topline and cursor (both 1-based) after feeding `keys` to a fresh
/// 100-line buffer. Insert mode draws no scroll animation (the view snaps while you
/// type), so the Insert-mode keys are compared by where they leave the window.
async fn view_after(tag: &str, keys: &str) -> (i64, i64) {
    let path = write_n_lines(tag, 100);
    let (rpc, _incoming) = start(Some(path)).await;
    feed(&rpc, keys);
    let v = exec_lua(
        &rpc,
        "local v = btv.win.saveview() return { v.topline, btv.cursor.get()[1] }",
    )
    .await;
    let a = v.as_array().expect("a { topline, line } pair");
    (a[0].as_i64().unwrap(), a[1].as_i64().unwrap())
}

#[tokio::test]
async fn page_down_and_page_up_in_insert_mode_scroll_a_full_page() {
    // vim's i_<PageDown> / i_<PageUp> scroll a page like <C-f> / <C-b>, without
    // leaving Insert mode.
    let pgdn = view_after("pgdn_i", "i<PageDown>").await;
    assert_eq!(pgdn.0, 23, "a full page down (height 24 - 2)");
    assert_eq!(
        pgdn,
        view_after("pgdn_i_cf", "<C-f>").await,
        "i_<PageDown> is <C-f>"
    );
    let pgup = view_after("pgup_i", "<C-f>i<PageUp>").await;
    assert_eq!(pgup.0, 1, "a full page back up");
    assert_eq!(
        pgup,
        view_after("pgup_i_cb", "<C-f><C-b>").await,
        "i_<PageUp> is <C-b>"
    );
}

#[tokio::test]
async fn typing_after_insert_mode_page_down_inserts_at_the_new_cursor() {
    let path = write_n_lines("pgdn_i_type", 100);
    let (rpc, _incoming) = start(Some(path)).await;
    feed(&rpc, "i<PageDown>X");
    assert_eq!(mode(&rpc).await, "i", "still in Insert mode");
    let (line, _) = cursor(&rpc).await;
    let after = lines(&rpc).await;
    assert!(line >= 23, "the cursor followed the page, at line {line}");
    assert!(
        after[line - 1].starts_with('X'),
        "X lands where the page left the cursor (line {line}), got {:?}",
        after[line - 1]
    );
}

#[tokio::test]
async fn page_down_in_visual_mode_scrolls_a_full_page() {
    // The same keys in Visual mode, extending the selection.
    let pgdn = scroll_of("pgdn_v", "v", "<PageDown>").await;
    assert_eq!((pgdn.0, pgdn.1), (0, 22), "a full page down in Visual mode");
}

#[tokio::test]
async fn ctrl_f_emits_full_page_scroll() {
    let path = write_n_lines("cf", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    let map = scroll_after(&rpc, &mut incoming, "<C-f>").await;

    // Full page = height - 2 = 22.
    assert_eq!(scroll_u64(&map, "from_top"), 0);
    assert_eq!(scroll_u64(&map, "to_top"), 22);
    assert_eq!(scroll_u64(&map, "duration_ms"), 160); // 22*8=176, clamped to 160
    assert_eq!(scroll_lines_len(&map), 46); // 22 + 24
}

#[tokio::test]
async fn noscrollanim_snaps_without_a_scroll_gesture() {
    let path = write_n_lines("noscrollanim", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // Turn the animation off — the viewport must still scroll (to_top = 12), but
    // the redraw carries no `scroll` descriptor, so every client snaps there.
    feed(&rpc, ":set noscrollanim<CR>");
    let map = redraw_after(&rpc, &mut incoming, "<C-d>").await;

    assert!(
        scroll(&map).is_none(),
        "noscrollanim must emit no scroll gesture"
    );
    assert_eq!(
        first_visible_line(&map),
        "line13",
        "the viewport still scrolled half a page (top 0 -> 12)"
    );
}

#[tokio::test]
async fn window_local_scrollanim_off_snaps_only_that_window() {
    // `'scrollanim'` is a per-window override of the global: `vim.wo.scrollanim = false`
    // makes the focused window's `<C-d>` snap (no gesture) even though the global is on
    // — the seam the side-by-side diff uses so a synced scroll doesn't desync (only the
    // focused pane can animate, so a mirrored pane jumping while it slides looks wrong).
    let path = write_n_lines("wsca", 100);
    let (rpc, mut incoming) = start(Some(path)).await;
    exec_lua(&rpc, "vim.wo.scrollanim = false").await;
    let _ = lines(&rpc).await; // barrier: the window option lands before the scroll

    // The override reads back through the window mirror (`vim.wo` is the resolved value).
    assert_eq!(
        exec_lua(&rpc, "return vim.wo.scrollanim").await.as_bool(),
        Some(false),
        "the window-local override reads back"
    );

    let map = redraw_after(&rpc, &mut incoming, "<C-d>").await;
    assert!(
        scroll(&map).is_none(),
        "a window with scrollanim off snaps even though the global is on"
    );
}

#[tokio::test]
async fn window_local_scrollanim_on_overrides_global_off() {
    // The override cuts both ways: with the global off, `vim.wo.scrollanim = true` forces
    // the focused window to slide — proving it's a true per-window override, not just an
    // off-switch.
    let path = write_n_lines("wsca2", 100);
    let (rpc, mut incoming) = start(Some(path)).await;
    feed(&rpc, ":set noscrollanim<CR>");
    exec_lua(&rpc, "vim.wo.scrollanim = true").await;
    let _ = lines(&rpc).await; // barrier

    let map = scroll_after(&rpc, &mut incoming, "<C-d>").await;
    assert!(
        scroll(&map).is_some(),
        "a window with scrollanim on slides even though the global is off"
    );
}

#[tokio::test]
async fn scrollanimduration_caps_the_slide() {
    let path = write_n_lines("scad-cap", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // <C-f> travels 22 lines → the default would be 22*8=176 clamped to 160; with
    // a 100ms ceiling it clamps to 100 instead.
    feed(&rpc, ":set scrollanimduration=100<CR>");
    let map = scroll_after(&rpc, &mut incoming, "<C-f>").await;

    assert_eq!(scroll_u64(&map, "to_top"), 22, "still scrolls a full page");
    assert_eq!(scroll_u64(&map, "duration_ms"), 100);
}

#[tokio::test]
async fn scrollanimduration_below_the_floor_collapses_to_a_fixed_slide() {
    let path = write_n_lines("scad-floor", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // With a ceiling under the usual 80ms floor, the floor drops to the ceiling so
    // even a short <C-d> (12*8=96) settles at the fixed cap rather than an empty
    // [80, 50] range.
    feed(&rpc, ":set scrollanimduration=50<CR>");
    let map = scroll_after(&rpc, &mut incoming, "<C-d>").await;

    assert_eq!(scroll_u64(&map, "duration_ms"), 50);
}

#[tokio::test]
async fn scrollanimduration_zero_disables_animation() {
    let path = write_n_lines("scad-zero", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // A zero ceiling is equivalent to `noscrollanim`: the viewport jumps with no
    // `scroll` descriptor.
    feed(&rpc, ":set scrollanimduration=0<CR>");
    let map = redraw_after(&rpc, &mut incoming, "<C-d>").await;

    assert!(
        scroll(&map).is_none(),
        "a zero duration ceiling emits no scroll gesture"
    );
    assert_eq!(first_visible_line(&map), "line13");
}

#[tokio::test]
async fn scrollanim_options_round_trip_through_vim_o() {
    let path = write_n_lines("scad-lua", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // Defaults read back through the Lua option bridge.
    assert_eq!(
        exec_lua(&rpc, "return vim.o.scrollanim").await.as_bool(),
        Some(true)
    );
    assert_eq!(
        exec_lua(&rpc, "return vim.o.scrollanimduration")
            .await
            .as_u64(),
        Some(160)
    );

    // Writing the option through `vim.o` reaches the core and turns the slide off.
    exec_lua(&rpc, "vim.o.scrollanim = false").await;
    assert_eq!(
        exec_lua(&rpc, "return vim.o.scrollanim").await.as_bool(),
        Some(false)
    );
    let map = redraw_after(&rpc, &mut incoming, "<C-d>").await;
    assert!(
        scroll(&map).is_none(),
        "vim.o.scrollanim = false must suppress the scroll gesture"
    );
}

#[tokio::test]
async fn ctrl_u_at_top_is_not_a_scroll() {
    let path = write_n_lines("cu", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // Already at the top: top can't move up, so no slide.
    let map = redraw_after(&rpc, &mut incoming, "<C-u>").await;

    assert!(
        scroll(&map).is_none(),
        "no viewport movement → no scroll gesture"
    );
}

#[tokio::test]
async fn scroll_window_pads_past_end_of_buffer() {
    let path = write_n_lines("eof", 30);
    let (rpc, mut incoming) = start(Some(path)).await;

    let map = scroll_after(&rpc, &mut incoming, "<C-f>").await;

    assert_eq!(scroll_u64(&map, "to_top"), 22);
    assert_eq!(scroll_lines_len(&map), 46); // window length is fixed regardless of EOF
                                            // The 30-line buffer fills rows 0..30; the rest are "~".
    let s = scroll(&map).unwrap();
    let lines = s
        .iter()
        .find(|(k, _)| k.as_str() == Some("lines"))
        .unwrap()
        .1
        .as_array()
        .unwrap();
    assert_eq!(lines.last().and_then(Value::as_str), Some("~"));
}

#[tokio::test]
async fn ctrl_u_mid_buffer_scrolls_up() {
    let path = write_n_lines("cu_mid", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // Scroll down a full page first so there's room to scroll back up.
    let _ = redraw_after(&rpc, &mut incoming, "<C-f>").await; // top 0 -> 22
    let map = scroll_after(&rpc, &mut incoming, "<C-u>").await; // top 22 -> 10

    assert_eq!(scroll_u64(&map, "from_top"), 22);
    assert_eq!(scroll_u64(&map, "to_top"), 10);
    assert_eq!(scroll_u64(&map, "from_cursor"), 22);
    assert_eq!(scroll_u64(&map, "to_cursor"), 10);
    assert_eq!(scroll_u64(&map, "duration_ms"), 96); // 12 * 8
    assert_eq!(scroll_lines_len(&map), 36); // |22 - 10| + 24
}

#[tokio::test]
async fn ctrl_e_scrolls_one_line_keeping_the_cursor_line() {
    let path = write_n_lines("ce", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    feed(&rpc, "10G"); // cursor mid-screen (line 10), top still 0
    let map = redraw_after(&rpc, &mut incoming, "<C-e>").await;

    // The window scrolled down one line, but the cursor held its buffer line —
    // the defining difference from <C-d>, which drags the cursor with the view.
    assert_eq!(first_visible_line(&map), "line2", "top moved down one line");
    assert_eq!(cursor(&rpc).await, (10, 0), "cursor stayed on its line");
}

#[tokio::test]
async fn ctrl_e_pulls_the_cursor_when_it_would_scroll_off_top() {
    let path = write_n_lines("ce_pull", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    feed(&rpc, "gg"); // cursor on line 1 — the top visible row
    let map = redraw_after(&rpc, &mut incoming, "<C-e>").await;

    // Scrolling down one line would push line 1 off the top, so the cursor is
    // pulled to the new top line (scrolloff is 0).
    assert_eq!(first_visible_line(&map), "line2");
    assert_eq!(
        cursor(&rpc).await,
        (2, 0),
        "cursor pulled to the new top line"
    );
}

#[tokio::test]
async fn ctrl_y_scrolls_one_line_up_keeping_the_cursor_line() {
    let path = write_n_lines("cy", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    feed(&rpc, "<C-f>"); // top 0 -> 22, cursor lands on line 23 (top row)
    let map = redraw_after(&rpc, &mut incoming, "<C-y>").await;

    // View scrolls back up one line; the cursor (now one row down) holds line 23.
    assert_eq!(first_visible_line(&map), "line22", "top moved up one line");
    assert_eq!(cursor(&rpc).await, (23, 0), "cursor stayed on its line");
}

#[tokio::test]
async fn ctrl_y_at_the_top_does_nothing() {
    let path = write_n_lines("cy_top", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    feed(&rpc, "gg");
    let map = redraw_after(&rpc, &mut incoming, "<C-y>").await;

    assert!(scroll(&map).is_none(), "no viewport movement at the top");
    assert_eq!(first_visible_line(&map), "line1");
    assert_eq!(cursor(&rpc).await, (1, 0));
}

#[tokio::test]
async fn count_motion_emits_scroll() {
    let path = write_n_lines("count_j", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // `30j` lands the cursor on line 30; ensure_visible drags top to 30+1-24 = 7.
    let map = scroll_after(&rpc, &mut incoming, "30j").await;

    assert_eq!(scroll_u64(&map, "from_top"), 0);
    assert_eq!(scroll_u64(&map, "to_top"), 7);
    assert_eq!(scroll_u64(&map, "from_cursor"), 0);
    assert_eq!(scroll_u64(&map, "to_cursor"), 30);
    assert_eq!(scroll_u64(&map, "duration_ms"), 80); // 7*8=56, clamped up to 80
    assert_eq!(scroll_lines_len(&map), 31); // |7 - 0| + 24
}

#[tokio::test]
async fn g_to_last_line_emits_capped_scroll() {
    let path = write_n_lines("big_g", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // `G` jumps to line 99; top settles at 99+1-24 = 76. The raw travel is 76
    // lines, but it's capped to two screens (2*24 = 48) so the slide stays bounded.
    let map = scroll_after(&rpc, &mut incoming, "G").await;

    assert_eq!(scroll_u64(&map, "from_top"), 28); // 76 - 48 (cap)
    assert_eq!(scroll_u64(&map, "to_top"), 76);
    assert_eq!(scroll_u64(&map, "from_cursor"), 51); // 99 - 48 (cap)
    assert_eq!(scroll_u64(&map, "to_cursor"), 99);
    assert_eq!(scroll_u64(&map, "duration_ms"), 160); // 48*8=384, clamped to 160
    assert_eq!(scroll_lines_len(&map), 72); // 48 + 24
}

#[tokio::test]
async fn gg_back_to_top_emits_capped_scroll() {
    let path = write_n_lines("gg", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    let _ = redraw_after(&rpc, &mut incoming, "G").await; // jump to the bottom first
    let map = scroll_after(&rpc, &mut incoming, "gg").await; // ...then back to the top

    assert_eq!(scroll_u64(&map, "from_top"), 48); // 0 + 48 (cap)
    assert_eq!(scroll_u64(&map, "to_top"), 0);
    assert_eq!(scroll_u64(&map, "from_cursor"), 48);
    assert_eq!(scroll_u64(&map, "to_cursor"), 0);
    assert_eq!(scroll_u64(&map, "duration_ms"), 160);
    assert_eq!(scroll_lines_len(&map), 72);
}

#[tokio::test]
async fn single_line_edge_scroll_is_not_animated() {
    let path = write_n_lines("edge", 100);
    let (rpc, mut incoming) = start(Some(path)).await;

    // Move to the last visible row (line 23) without scrolling, then step one
    // line further: the viewport nudges by exactly one line, which must stay
    // crisp rather than animate — otherwise held `j`/`k` would feel laggy.
    let _ = redraw_after(&rpc, &mut incoming, "23j").await;
    let map = redraw_after(&rpc, &mut incoming, "j").await;

    assert!(
        scroll(&map).is_none(),
        "a one-line viewport shift must carry no scroll gesture"
    );
}

#[tokio::test]
async fn sleep_blocks_the_editor_for_the_requested_duration() {
    let (rpc, _incoming) = start(None).await;
    // The command is acknowledged promptly; the server then sleeps. The next
    // request can only be handled once the sleep finishes, so its round-trip
    // time is a reliable *lower bound* on the sleep (lower bounds never flake).
    rpc.request("btv_command", vec![Value::from("sleep 150m")])
        .await
        .expect("sleep command");
    let begin = std::time::Instant::now();
    let _ = lines(&rpc).await;
    assert!(
        begin.elapsed() >= std::time::Duration::from_millis(120),
        "follow-up returned too soon: {:?}",
        begin.elapsed()
    );
}

/// `'fillchars'` `eob` is the char drawn on screen rows past the end of the buffer
/// (vim's `~`). By default those filler rows show `~`; setting `eob` to a space
/// (`:set fillchars=eob:\ `) blanks them — the marker the user asked to hide.
#[tokio::test]
async fn fillchars_eob_blanks_the_end_of_buffer_tilde() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ihello<Esc>");
    let _ = lines(&rpc).await; // barrier so the redraw is buffered
    let view = latest_view(&mut incoming).expect("a redraw view");
    // One short buffer line; every screen row past it is a `~` filler by default.
    let rows = view_lines(&view);
    assert!(
        rows.iter().any(|r| r == "~"),
        "default fillchars draws `~` end-of-buffer markers, got {rows:?}"
    );

    // `:set fillchars=eob:\ ` (an escaped space) replaces the filler char with a
    // space: no more `~`, and the filler rows render blank instead.
    let view = redraw_after(&rpc, &mut incoming, ":set fillchars=eob:\\ <CR>").await;
    let rows = view_lines(&view);
    assert!(
        !rows.iter().any(|r| r == "~"),
        "fillchars eob:<space> removes the `~` markers, got {rows:?}"
    );
    assert!(
        rows.iter().any(|r| r == " "),
        "blanked filler rows render as a single space, got {rows:?}"
    );
}

/// A different `eob` char (not just a blank) is honored too, and a bad `'fillchars'`
/// value fails loud (E474) rather than silently sticking the window on junk.
#[tokio::test]
async fn fillchars_eob_custom_char_and_invalid_value() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ihi<Esc>");

    let view = redraw_after(&rpc, &mut incoming, ":set fillchars=eob:%<CR>").await;
    let rows = view_lines(&view);
    assert!(
        rows.iter().any(|r| r == "%") && !rows.iter().any(|r| r == "~"),
        "fillchars eob:% draws `%` fillers, not `~`, got {rows:?}"
    );

    // An unknown key is rejected loudly; the window keeps its prior value (`%`).
    let view = redraw_after(&rpc, &mut incoming, ":set fillchars=bogus:x<CR>").await;
    assert_eq!(message(&view), "E474: Invalid argument: fillchars=bogus:x");
    let rows = view_lines(&view);
    assert!(
        rows.iter().any(|r| r == "%"),
        "a rejected fillchars value leaves the prior `%` filler intact, got {rows:?}"
    );
}

#[tokio::test]
async fn wo_wrap_funnel_actually_wraps_not_just_stores() {
    // `vim.wo.wrap = true` (the `btv.wo` funnel a plugin / component uses, e.g.
    // `ctx.wo.wrap` in the plugin-manager UI) must reach the *core* and soft-wrap
    // the line, not merely store `true` in the Lua-side mirror. The regression: a
    // window option missing from the wired set (`WIN_OPT_CANON`) fell through to the
    // observable-only `btv._wo_store`, so the read-back said `true` while the display
    // never wrapped — exactly the "loads ≠ works" trap a value-only assert misses.
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, ":set nonumber<CR>:set norelativenumber<CR>");
    feed(&rpc, "i");
    feed(&rpc, &"a".repeat(200)); // 200 columns, wider than the 80-cell text area
    feed(&rpc, "<Esc>");
    // Set wrap via the funnel (NOT `:set wrap`), then force a fresh redraw.
    exec_lua(&rpc, "vim.wo.wrap = true").await;
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;

    // The read-back reflects the core (the mirror now carries `wrap`)...
    assert_eq!(
        exec_lua(&rpc, "return vim.wo.wrap").await,
        Value::Boolean(true),
        "vim.wo.wrap reads back true"
    );
    // ...and, the real point, the line is laid across display rows.
    let lines = view_lines(&map);
    assert_eq!(
        lines[0].chars().count(),
        80,
        "the long line wraps at the text-area width (was 200 — panned, unwrapped — before the fix)"
    );
    assert_eq!(lines[1].chars().count(), 80, "second wrap segment");
    assert_eq!(lines[2], "a".repeat(40), "remainder on the third row");
}

#[tokio::test]
async fn linebreak_wraps_at_word_boundaries_instead_of_mid_word() {
    // `:set linebreak` breaks a soft-wrapped row at a blank rather than at whatever
    // grapheme lands on the last cell, so a word is never cut in half. The blanks stay
    // on the row they ended (vim's behavior) and the whole word moves down together.
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    // 20 × "alpha " = 120 cells in an 80-cell text area. Thirteen words fill 78 cells,
    // so a plain wrap splits the fourteenth after its "al".
    feed(&rpc, "i");
    feed(&rpc, &"alpha ".repeat(20));
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    let lines = view_lines(&map);
    assert_eq!(
        &lines[0][..],
        &format!("{}al", "alpha ".repeat(13)),
        "without linebreak the row fills to the last cell, splitting a word"
    );

    let map = redraw_after(&rpc, &mut incoming, ":set linebreak<CR>").await;
    let lines = view_lines(&map);
    assert_eq!(
        &lines[0][..],
        &"alpha ".repeat(13),
        "the split word moves down whole; its trailing blank stays on this row"
    );
    assert_eq!(
        &lines[1][..],
        &"alpha ".repeat(7),
        "the continuation row starts at the word, not mid-word"
    );

    // The cursor's display-row math follows the same breaks: `gj` from the line start
    // lands on the second display row, at the byte the wrapped word begins.
    feed(&rpc, "gg0");
    let map = redraw_after(&rpc, &mut incoming, "gj").await;
    assert_eq!(view_u64(&map, "cursor_row"), 1, "second display row");
    assert_eq!(
        view_u64(&map, "cursor_col"),
        78,
        "at the start of the word that wrapped, not at cell 80"
    );
    assert_eq!(view_u64(&map, "cursor_screen_col"), 0);
}

#[tokio::test]
async fn linebreak_hard_breaks_a_word_too_long_for_a_row() {
    // A word with no blank before it in the row has nothing to back up to, so
    // `'linebreak'` still breaks it at the window edge — an over-long token (a URL, a
    // base64 blob) fills its rows instead of leaving them blank.
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>:set linebreak<CR>",
    );
    feed(&rpc, "i");
    feed(&rpc, &format!("hi {}", "z".repeat(200)));
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    let lines = view_lines(&map);
    assert_eq!(
        &lines[0][..],
        "hi ",
        "the over-long word starts its own row"
    );
    assert_eq!(
        lines[1].chars().count(),
        80,
        "with no blank to break on the word fills the row edge to edge"
    );
    assert_eq!(
        lines[1..4].iter().map(|l| l.chars().count()).sum::<usize>(),
        200,
        "nothing clipped off the right edge"
    );

    // Same for a word an *indent* alone precedes: backing up to it would leave a row
    // holding nothing but the indent, so the row fills instead.
    feed(&rpc, "o");
    feed(&rpc, &format!("    {}", "z".repeat(200)));
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    let lines = view_lines(&map);
    assert_eq!(
        &lines[4][..],
        &format!("    {}", "z".repeat(76)),
        "the indent keeps its row; the word breaks at the edge"
    );
}

/// Time `frames` one-row cursor moves over a window whose every row is a `len`-byte
/// line (tabs in it, so no all-ASCII shortcut applies).
async fn time_frames_over_long_lines(len: usize, frames: usize) -> std::time::Duration {
    let (rpc, mut incoming) = start(None).await;
    exec_lua(
        &rpc,
        &format!(
            "local t = {{}} for i = 1, 30 do t[i] = string.rep('ab\\tc', {}) end \
             btv.buf.set_lines(0, 0, -1, false, t)",
            len / 4
        ),
    )
    .await;
    let _ = redraw_after(&rpc, &mut incoming, "gg0").await;
    let started = std::time::Instant::now();
    for _ in 0..frames {
        let view = redraw_after(&rpc, &mut incoming, "j").await;
        assert!(!view_lines(&view).is_empty(), "the frame painted rows");
    }
    started.elapsed()
}

/// A frame's cost follows the viewport, not the length of the lines in it: the
/// per-row overlay projections (highlights, diagnostics, inlay hints, virtual text)
/// each copied and walked the whole of every visible line, so a screen of
/// megabyte lines took most of a second per keystroke. The viewport is fixed and
/// only the line length grows 100x; a ratio, so both halves share the machine load.
#[tokio::test]
async fn a_frame_does_not_scale_with_the_length_of_its_lines() {
    // A timing guard: see `fastest_pair`.
    let _serial = bemtvi_test_harness::serial_lock().lock().await;
    let (short, long) = bemtvi_test_harness::fastest_pair(
        bemtvi_test_harness::TIMING_ROUNDS,
        || time_frames_over_long_lines(10_000, 20),
        || time_frames_over_long_lines(1_000_000, 20),
    )
    .await;
    let ratio = long.as_secs_f64() / short.as_secs_f64().max(0.001);
    assert!(
        ratio < 8.0,
        "20 frames over 1MB lines cost {ratio:.1}x the same over 10kB lines \
         ({long:?} vs {short:?}) — a per-row projection is walking whole lines again",
    );
}

/// `W` across a fixed 5000-character word (non-ASCII, so every step segments
/// graphemes), on a line that is just the word or the word plus a megabyte.
async fn time_word_motion(filler: usize) -> std::time::Duration {
    let (rpc, mut incoming) = start(None).await;
    exec_lua(
        &rpc,
        &format!(
            "btv.buf.set_lines(0, 0, -1, false, {{ string.rep('é', 5000) .. ' ' .. string.rep('x', {filler}) }})"
        ),
    )
    .await;
    let _ = redraw_after(&rpc, &mut incoming, "gg0").await;
    let started = std::time::Instant::now();
    let _ = redraw_after(&rpc, &mut incoming, "W").await;
    let took = started.elapsed();
    assert_eq!(
        cursor(&rpc).await.1,
        10_001,
        "W lands on the word after the run"
    );
    took
}

/// A word motion steps one grapheme at a time, and each step used to copy and
/// segment the whole line, so `W` across a long word on a huge line was quadratic
/// (minutes on a minified file). The word is fixed and only the rest of the line
/// grows; a ratio, so both halves share the machine load.
#[tokio::test]
async fn a_word_motion_does_not_scale_with_the_rest_of_the_line() {
    // A timing guard: see `fastest_pair`.
    let _serial = bemtvi_test_harness::serial_lock().lock().await;
    let (short, long) = bemtvi_test_harness::fastest_pair(
        bemtvi_test_harness::TIMING_ROUNDS,
        || time_word_motion(1),
        || time_word_motion(2_000_000),
    )
    .await;
    let ratio = long.as_secs_f64() / short.as_secs_f64().max(0.001);
    assert!(
        ratio < 5.0,
        "W across the same word cost {ratio:.1}x on a 2MB line ({long:?} vs {short:?}) \
         — a grapheme step is materializing the line again",
    );
}

/// Grapheme steps answered straight off the rope agree with segmenting the whole
/// line: a combining cluster and a pair of flags far into a long non-ASCII line
/// (well past the first rope chunk) are each one step, forward and back.
#[tokio::test]
async fn grapheme_steps_on_a_long_line_keep_clusters_whole() {
    let (rpc, _incoming) = start(None).await;
    exec_lua(
        &rpc,
        "btv.buf.set_lines(0, 0, -1, false, { string.rep('é', 3000) .. 'xe\u{301}\u{1F1E7}\u{1F1F7}\u{1F1E7}\u{1F1F7}y' })",
    )
    .await;
    feed(&rpc, "0");
    feed(&rpc, "3000l");
    assert_eq!(cursor(&rpc).await.1, 6000, "on the x");
    let forward = [6001, 6004, 6012, 6020];
    for want in forward {
        feed(&rpc, "l");
        assert_eq!(cursor(&rpc).await.1, want, "l steps one cluster");
    }
    for want in [6012, 6004, 6001, 6000] {
        feed(&rpc, "h");
        assert_eq!(cursor(&rpc).await.1, want, "h steps one cluster");
    }
}

/// Open `lines` wrapped at the 80-column default with no gutter, lay an inline mark
/// of `width` cells on line 0 at byte `col`, and return the frame's `numbers` (the
/// buffer line per screen row, up to the first filler row) and the rows holding it.
async fn wrapped_with_inline(
    rpc: &bemtvi_rpc::Rpc,
    incoming: &mut tokio::sync::mpsc::UnboundedReceiver<bemtvi_rpc::Incoming>,
    text: &str,
    col: usize,
    width: usize,
) -> (Vec<u64>, Vec<(usize, u64)>) {
    feed(
        rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(rpc, "i");
    feed(rpc, text);
    feed(rpc, "<Esc>");
    exec_lua(
        rpc,
        &format!(
            r#"local ns = vim.api.nvim_create_namespace("vt")
               vim.api.nvim_buf_set_extmark(0, ns, 0, {col}, {{
                   virt_text = {{ {{ string.rep("V", {width}), "Comment" }} }},
                   virt_text_pos = "inline",
               }})"#
        ),
    )
    .await;
    let map = redraw_after(rpc, incoming, "<Esc>").await;
    wrap_rows(&map)
}

/// The frame's `numbers` up to the first filler row, and each `(row, column)` an
/// inline placement sits at.
fn wrap_rows(map: &[(Value, Value)]) -> (Vec<u64>, Vec<(usize, u64)>) {
    let numbers = view_get(map, "numbers")
        .and_then(Value::as_array)
        .expect("numbers")
        .iter()
        .map_while(Value::as_u64)
        .collect();
    let mut placed = Vec::new();
    let rows = view_get(map, "virt_text").and_then(Value::as_array);
    for (row, places) in rows.into_iter().flatten().enumerate() {
        for p in places.as_array().into_iter().flatten() {
            let p = p.as_array().expect("placement");
            if p[0].as_u64() == Some(1) {
                placed.push((row, p[1].as_u64().expect("col")));
            }
        }
    }
    (numbers, placed)
}

/// A line that fits by its own cells but not with its inline text takes two rows.
#[tokio::test]
async fn wrap_counts_inline_cells_at_the_line_start() {
    let (rpc, mut incoming) = start(None).await;
    let (numbers, placed) = wrapped_with_inline(&rpc, &mut incoming, &"a".repeat(76), 0, 8).await;
    assert_eq!(numbers, vec![1, 1], "72 text cells + 8, then 4");
    assert_eq!(placed, vec![(0, 0)]);
}

/// A placement that doesn't fit what's left of its row moves down whole, with its
/// anchor character, and the row before ends short.
#[tokio::test]
async fn wrap_moves_a_placement_down_with_its_anchor() {
    let (rpc, mut incoming) = start(None).await;
    let (numbers, placed) = wrapped_with_inline(&rpc, &mut incoming, &"a".repeat(78), 75, 8).await;
    assert_eq!(numbers, vec![1, 1]);
    assert_eq!(placed, vec![(1, 0)], "it starts the second row");
    // The cursor on the anchor char rides down with it; the one before stays.
    feed(&rpc, "0");
    let on_row = |c: usize| format!("{c}|");
    let map = redraw_after(&rpc, &mut incoming, &on_row(76)).await;
    assert_eq!(field(&map, "cursor_row").and_then(Value::as_u64), Some(1));
    let map = redraw_after(&rpc, &mut incoming, &on_row(75)).await;
    assert_eq!(field(&map, "cursor_row").and_then(Value::as_u64), Some(0));
}

/// A placement at the end of a full row opens a row of its own past the text.
#[tokio::test]
async fn wrap_gives_a_line_end_placement_its_own_row() {
    let (rpc, mut incoming) = start(None).await;
    let (numbers, placed) = wrapped_with_inline(&rpc, &mut incoming, &"a".repeat(78), 78, 8).await;
    assert_eq!(numbers, vec![1, 1]);
    assert_eq!(placed, vec![(1, 0)]);
}

/// A placement wider than a whole row starts one and is clipped there. Its anchor
/// character shares that row, and the text after it wraps below, where it shows.
#[tokio::test]
async fn wrap_keeps_the_text_after_an_over_wide_placement() {
    let (rpc, mut incoming) = start(None).await;
    let (numbers, placed) = wrapped_with_inline(&rpc, &mut incoming, "abc", 0, 100).await;
    assert_eq!(numbers, vec![1, 1], "no empty row above it");
    assert_eq!(placed, vec![(0, 0)]);
    let map = redraw_after(&rpc, &mut incoming, "0l").await;
    assert_eq!(
        field(&map, "cursor_row").and_then(Value::as_u64),
        Some(1),
        "`b`"
    );
}

/// Under `'linebreak'`, a word moved down takes the placements anchored in it.
#[tokio::test]
async fn wrap_with_linebreak_moves_a_placement_with_its_word() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, ":set linebreak<CR>");
    let text = format!("{} {}", "a".repeat(70), "b".repeat(8));
    // The mark is inside the `b` word; that word no longer fits the first row.
    let (numbers, placed) = wrapped_with_inline(&rpc, &mut incoming, &text, 73, 8).await;
    assert_eq!(numbers, vec![1, 1]);
    assert_eq!(placed, vec![(1, 2)], "two `b`s into the moved word");
}

/// A click, `gj` and the next buffer line's row all follow the reflowed layout.
#[tokio::test]
async fn click_and_gj_follow_a_row_inline_cells_wrapped() {
    let (rpc, mut incoming) = start(None).await;
    let (numbers, _) = wrapped_with_inline(&rpc, &mut incoming, &"a".repeat(76), 0, 8).await;
    assert_eq!(numbers, vec![1, 1]);
    feed(&rpc, "o");
    feed(&rpc, "second");
    feed(&rpc, "<Esc>gg0");
    let (line, col) = cursor(&rpc).await;
    assert_eq!((line, col), (1, 0));
    bemtvi_test_harness::feed_mouse(&rpc, "left", "press", 1, 2);
    assert_eq!(
        cursor(&rpc).await,
        (1, 74),
        "row 1 starts at text column 72"
    );
    bemtvi_test_harness::feed_mouse(&rpc, "left", "press", 2, 3);
    assert_eq!(cursor(&rpc).await, (2, 3), "the second line, on row 2");
    feed(&rpc, "gg0gj");
    assert_eq!(
        cursor(&rpc).await,
        (1, 72),
        "gj reaches the row the text wrapped to"
    );
    feed(&rpc, "gj");
    assert_eq!(cursor(&rpc).await.0, 2);
}

/// A placement that already fit its row, then moved down when a later character broke
/// the word, still takes room on the new row: this 79-cell word fits a row by itself,
/// but not with the 2 cells it carries. A mark before the word stays behind and doesn't
/// count there.
#[tokio::test]
async fn wrap_with_linebreak_counts_a_moved_placement_on_its_new_row() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, ":set linebreak<CR>");
    let text = format!("{} {}", "a".repeat(60), "b".repeat(79));
    let (numbers, placed) = wrapped_with_inline(&rpc, &mut incoming, &text, 63, 2).await;
    assert_eq!(numbers, vec![1, 1, 1], "61, then 2 + 78 `b`s, then 1");
    assert_eq!(placed, vec![(1, 2)]);
    exec_lua(
        &rpc,
        r#"local ns = vim.api.nvim_create_namespace("vt")
           vim.api.nvim_buf_set_extmark(0, ns, 0, 5, {
               virt_text = { { "XY", "Comment" } },
               virt_text_pos = "inline",
           })"#,
    )
    .await;
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    let (numbers, placed) = wrap_rows(&map);
    assert_eq!(numbers, vec![1, 1, 1], "the earlier mark stays on row 0");
    assert_eq!(placed, vec![(0, 5), (1, 2)]);
}

/// One nowrap line with an inline mark, its view set to `leftcol`: the frame's
/// first-row `(start column, [(placement col, text)])`.
async fn scrolled_inline_row(virt: &str, leftcol: u64) -> (u64, Vec<(u64, String)>) {
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set nowrap<CR>",
    );
    feed(&rpc, "i");
    feed(&rpc, &"a".repeat(300));
    feed(&rpc, "<Esc>");
    exec_lua(
        &rpc,
        &format!(
            r#"local ns = vim.api.nvim_create_namespace("vt")
               vim.api.nvim_buf_set_extmark(0, ns, 0, 0, {{
                   virt_text = {{ {{ "{virt}", "Comment" }} }},
                   virt_text_pos = "inline",
               }})
               "#
        ),
    )
    .await;
    feed(&rpc, "41|");
    let _ = lines(&rpc).await;
    exec_lua(&rpc, &format!("btv.win.set_leftcol(0, {leftcol})")).await;
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert_eq!(view_u64(&map, "leftcol"), leftcol);
    let row_left = view_get(&map, "row_leftcol")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(Value::as_u64)
        .unwrap_or(leftcol);
    let placed = view_get(&map, "virt_text")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(Value::as_array)
        .map(|places| {
            places
                .iter()
                .filter_map(|p| {
                    let p = p.as_array()?;
                    (p[0].as_u64()? == 1).then_some(())?;
                    let text: String = p[3]
                        .as_array()?
                        .iter()
                        .filter_map(|c| c.as_array()?.first()?.as_str())
                        .collect();
                    Some((p[1].as_u64()?, text))
                })
                .collect()
        })
        .unwrap_or_default();
    (row_left, placed)
}

/// `leftcol` inside a placement shows the rest of it, and the text keeps its place.
#[tokio::test]
async fn nowrap_clips_a_placement_the_scroll_falls_inside() {
    assert_eq!(
        scrolled_inline_row("12345678", 3).await,
        (0, vec![(0, "45678".to_string())])
    );
}

/// `leftcol` past a whole placement drops it, and the text stays where its cells put
/// it: text column 2 is the first shown, not column 10.
#[tokio::test]
async fn nowrap_keeps_the_text_where_a_scrolled_off_placement_put_it() {
    assert_eq!(scrolled_inline_row("12345678", 10).await, (2, vec![]));
}

/// A wide character the scroll cuts in half shows as a blank, keeping the columns.
#[tokio::test]
async fn nowrap_blanks_a_wide_char_the_scroll_cuts() {
    assert_eq!(
        scrolled_inline_row("語x", 1).await,
        (0, vec![(0, " x".to_string())])
    );
}

/// The `cursor_inline_before` a frame carries: the cells of inline text at the
/// cursor's own column that the cursor paints before.
fn cursor_inline_before(map: &[(Value, Value)]) -> u64 {
    view_get(map, "cursor_inline_before")
        .and_then(Value::as_u64)
        .expect("cursor_inline_before")
}

/// In Insert mode a character typed at a right-gravity inline mark's anchor lands
/// before the mark's text, so the cursor paints there too, not after the text (as the
/// client's column shift would put it). Left-gravity text stays before the cursor, and
/// in Normal mode the cursor is on the real character after all of it (neovim's rule).
#[tokio::test]
async fn insert_cursor_paints_before_right_gravity_inline_text() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, ":set nonumber<CR>:set norelativenumber<CR>");
    feed(&rpc, "iab|cd<Esc>");
    exec_lua(
        &rpc,
        r#"local ns = vim.api.nvim_create_namespace("vt")
           vim.api.nvim_buf_set_extmark(0, ns, 0, 2, {
               virt_text = { { "RRR", "Comment" } }, virt_text_pos = "inline",
           })
           vim.api.nvim_buf_set_extmark(0, ns, 0, 2, {
               virt_text = { { "LL", "Comment" } }, virt_text_pos = "inline",
               right_gravity = false,
           })"#,
    )
    .await;

    // `a` on `b`: the cursor is at byte 2, where both marks anchor.
    let map = redraw_after(&rpc, &mut incoming, "0la").await;
    assert_eq!(
        view_get(&map, "cursor_screen_col").and_then(Value::as_u64),
        Some(2)
    );
    assert_eq!(
        cursor_inline_before(&map),
        3,
        "before the right-gravity text only"
    );
    // And at the shared anchor the left-gravity text paints first, where it stays once
    // something is typed (the right-gravity text moves on with the `|`), so the cursor
    // lands between the two.
    let texts: Vec<String> = view_get(&map, "virt_text")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(Value::as_array)
        .expect("row 0 placements")
        .iter()
        .map(|p| {
            let chunks = p.as_array().expect("placement")[3]
                .as_array()
                .expect("chunks");
            chunks[0].as_array().expect("chunk")[0]
                .as_str()
                .expect("text")
                .to_string()
        })
        .collect();
    assert_eq!(
        texts,
        vec!["LL", "RRR"],
        "left-gravity text first at a shared anchor"
    );

    // A typed character does land there: before `RRR`, which moves right with `|`.
    let map = redraw_after(&rpc, &mut incoming, "x").await;
    assert_eq!(lines(&rpc).await, vec!["abx|cd"]);
    assert_eq!(
        cursor_inline_before(&map),
        3,
        "still at the mark after typing"
    );

    // Normal mode on the `|` itself: the cursor is on the character, after the text.
    let map = redraw_after(&rpc, &mut incoming, "<Esc>l").await;
    assert_eq!(cursor(&rpc).await, (1, 3));
    assert_eq!(
        cursor_inline_before(&map),
        0,
        "Normal mode paints on the character"
    );
}

/// The `[start, end, group]` highlight spans on row `row` of the first window.
fn row_spans(map: &[(Value, Value)], row: usize) -> Vec<(u64, u64, String)> {
    window0_field(map, "highlights")
        .and_then(Value::as_array)
        .and_then(|rows| rows.get(row))
        .and_then(Value::as_array)
        .map(|spans| {
            spans
                .iter()
                .filter_map(|s| {
                    let s = s.as_array()?;
                    Some((
                        s.first()?.as_u64()?,
                        s.get(1)?.as_u64()?,
                        s.get(2)?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn the_showbreak_marker_is_drawn_in_nontext() {
    // vim draws `'showbreak'` in `NonText`, so the marker reads as chrome, not text.
    // It was baked into the continuation row's text with no highlight of its own, so it
    // drew in the text's color.
    let (rpc, mut incoming) = start(None).await;
    feed(
        &rpc,
        ":set nonumber<CR>:set norelativenumber<CR>:set wrap<CR>",
    );
    feed(&rpc, ":set showbreak=>><CR>");
    feed(&rpc, "i");
    feed(&rpc, &format!("    {}", "a".repeat(200)));
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert!(view_lines(&map)[1].starts_with(">>"));
    assert!(
        row_spans(&map, 1).contains(&(0, 2, "NonText".to_string())),
        "the marker's cells are NonText: {:?}",
        row_spans(&map, 1)
    );
    assert!(
        row_spans(&map, 0).iter().all(|s| s.2 != "NonText"),
        "the first row has no marker: {:?}",
        row_spans(&map, 0)
    );
    // With 'breakindent' the indent comes first and the marker right before the text;
    // the span follows it.
    feed(&rpc, ":set breakindent<CR>");
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert!(
        view_lines(&map)[1].starts_with("    >>"),
        "{:?}",
        view_lines(&map)[1]
    );
    assert!(
        row_spans(&map, 1).contains(&(4, 6, "NonText".to_string())),
        "{:?}",
        row_spans(&map, 1)
    );
    // `'breakindentopt'` `sbr` draws the marker first.
    feed(&rpc, ":set breakindentopt=sbr<CR>");
    let map = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert!(
        view_lines(&map)[1].starts_with(">>"),
        "{:?}",
        view_lines(&map)[1]
    );
    assert!(
        row_spans(&map, 1).contains(&(0, 2, "NonText".to_string())),
        "{:?}",
        row_spans(&map, 1)
    );
}

// ===== review round 1: 'displaymotion' must never freeze, nor go stale =========

/// Feed `keys` and wait until the server has applied them.
async fn timed(rpc: &Rpc, keys: &str) -> std::time::Duration {
    let started = std::time::Instant::now();
    feed(rpc, keys);
    let _ = lines(rpc).await;
    started.elapsed()
}

#[tokio::test]
async fn row_scrolls_through_a_huge_line_stay_fast() {
    // The editor must never freeze: scrolling a wrapped line row by row used to
    // re-wrap the whole line at every row, so a minified file's one long line cost
    // its length squared (seconds to minutes per key).
    let body = format!("{}\nend\n", "ab ".repeat(100_000));
    let (rpc, mut incoming) = wrapped("dmhuge", &body).await;
    let _ = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>gg0").await;
    let mut total = std::time::Duration::ZERO;
    for keys in [
        "500<C-e>", "<C-f>", "<C-d>", "H", "L", "M", "200<C-y>", "G", "gg", "jjjj",
    ] {
        total += timed(&rpc, keys).await;
    }
    // Generous against the ~0.1s these take now (debug), yet a fraction of what one
    // row walk re-wrapping the line, or one frame walking it per row, costs here.
    assert!(
        total < std::time::Duration::from_secs(3),
        "row scrolls on a 300 KB line took {total:?}"
    );
}

#[tokio::test]
async fn a_far_restview_parks_the_cursor_fast() {
    // Moving the view far from the cursor parks the cursor at the view's edge: a
    // walk from the cursor, re-measuring a window of rows at every step, froze for
    // most of a minute on a long file.
    let body: String = (0..200_000).map(|i| format!("l{i}\n")).collect();
    let (rpc, _incoming) = wrapped("dmfar", &body).await;
    feed(&rpc, ":set displaymotion so=5<CR>gg");
    let _ = lines(&rpc).await;
    let started = std::time::Instant::now();
    exec_lua(&rpc, "btv.win.restview(0, { topline = 190000 })").await;
    let (line, _) = cursor(&rpc).await;
    let took = started.elapsed();
    assert_eq!(line, 190_005, "parked `so` rows below the new top");
    assert!(took < std::time::Duration::from_secs(3), "took {took:?}");
}

#[tokio::test]
async fn editing_far_from_a_huge_last_line_does_not_measure_it() {
    // The end-of-buffer cap on the view only matters near the end; measuring the
    // last line on every key made typing on line 1 as slow as wrapping a 1 MB line.
    let mut body: String = (0..200).map(|i| format!("short {i}\n")).collect();
    body.push_str(&"x".repeat(1_000_000));
    body.push('\n');
    let (rpc, _incoming) = wrapped("dmlast", &body).await;
    feed(&rpc, ":set displaymotion<CR>gg0");
    let _ = lines(&rpc).await;
    let took = timed(&rpc, &"l".repeat(40)).await;
    assert!(
        took < std::time::Duration::from_secs(2),
        "40 × `l` took {took:?}"
    );
}

#[tokio::test]
async fn a_short_slide_deep_in_a_long_line_carries_a_short_band() {
    // The slide's band holds the rows it travels plus a window, not the whole part
    // of the line scrolled off above it.
    let (rpc, mut incoming) = wrapped("dmband", &tall_then_short(400, 2)).await;
    let map = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>gg0").await;
    let th = view_lines(&map).len();
    let _ = redraw_after(&rpc, &mut incoming, "300<C-e>").await;
    let map = scroll_after(&rpc, &mut incoming, "3<C-y>").await;
    let band = scroll_lines_len(&map);
    assert!(band <= th + 3, "a 3-row slide carried {band} rows");
    assert!(scroll_line(&map, scroll_u64(&map, "to_row") as usize).contains("r297"));
}

/// Window `win`'s `skiprow`, as the Lua mirror reports it.
async fn window_skiprow(rpc: &Rpc, win: u64) -> Option<u64> {
    exec_lua(rpc, &format!("return btv._wins[{win}].skiprow"))
        .await
        .as_u64()
}

#[tokio::test]
async fn an_unfocused_window_drops_a_skip_it_can_no_longer_show() {
    // Only the focused window revalidates its view each frame. Another window must
    // not keep showing (or reporting) a partial top its options or text no longer
    // allow.
    let body = format!("{}\nl2\nl3\nl4\nl5\nl6\nl7\nl8\n", "a".repeat(400));
    let (rpc, _incoming) = wrapped("dmstale", &body).await;
    feed(&rpc, ":set displaymotion so=0<CR>:split<CR>");
    let _ = lines(&rpc).await;
    let other = exec_lua(
        &rpc,
        "local cur = btv.win.current()
         for _, w in ipairs(btv.win.list()) do if w ~= cur then return w end end",
    )
    .await
    .as_u64()
    .expect("a second window");
    exec_lua(&rpc, &format!("btv.win.set_topline({other}, 1, 3)")).await;
    feed(&rpc, "<Esc>");
    let _ = lines(&rpc).await;
    assert_eq!(
        window_skiprow(&rpc, other).await,
        Some(3),
        "set on the other window"
    );

    // Its top line shrinks to one row, from this window.
    feed(&rpc, "gg0d$ishort<Esc>");
    let _ = lines(&rpc).await;
    assert_eq!(
        window_skiprow(&rpc, other).await,
        Some(0),
        "a one-row line has no rows to skip"
    );

    exec_lua(&rpc, &format!("btv.win.set_topline({other}, 1, 0)")).await;
    feed(&rpc, "u<Esc>");
    let _ = lines(&rpc).await;
    exec_lua(&rpc, &format!("btv.win.set_topline({other}, 1, 3)")).await;
    exec_lua(&rpc, &format!("btv.wo[{other}].wrap = false")).await;
    feed(&rpc, "<Esc>");
    let _ = lines(&rpc).await;
    assert_eq!(
        window_skiprow(&rpc, other).await,
        Some(0),
        "nowrap has no rows to skip"
    );
}

#[tokio::test]
async fn gj_with_several_cursors_keeps_each_cursors_column() {
    // Each cursor keeps its own column on its display-row move: none takes the
    // column of the cursor moved before it.
    let body = format!("{}\n{}\n", "a".repeat(200), "b".repeat(200));
    let (rpc, _incoming) = wrapped("dmmulti", &body).await;
    feed(&rpc, "gg5|<A-c>j20|c<Esc>gjiX<Esc>");
    let got = lines(&rpc).await;
    assert_eq!(
        got[0].find('X'),
        Some(84),
        "line 1: column 5 of its second row"
    );
    assert_eq!(
        got[1].find('X'),
        Some(99),
        "line 2: column 20 of its second row"
    );
}

#[tokio::test]
async fn zt_opens_on_the_whole_line() {
    let body = format!("short\n{}\n{}", "a".repeat(400), "z\n".repeat(60));
    let (rpc, mut incoming) = wrapped("dmzt", &body).await;
    let map = redraw_after(
        &rpc,
        &mut incoming,
        ":set displaymotion so=0<CR>2Gzt<C-e><C-e>",
    )
    .await;
    assert!(view_lines(&map)[0].starts_with("<<<"));
    let map = redraw_after(&rpc, &mut incoming, "zt").await;
    assert!(
        !view_lines(&map)[0].starts_with("<<<"),
        "zt puts the line's start at the top: {:?}",
        view_lines(&map)[0]
    );
}

#[tokio::test]
async fn set_topline_refuses_a_skiprow_that_is_not_a_row_count() {
    let (rpc, _incoming) = start(None).await;
    for bad in ["0/0", "-1", "1.5", "'3'"] {
        let msg = exec_lua(
            &rpc,
            &format!(
                "local ok, err = pcall(btv.win.set_topline, 0, 1, {bad})
                 return ok and 'accepted' or tostring(err)"
            ),
        )
        .await;
        let msg = msg.as_str().unwrap_or_default().to_string();
        assert!(msg.contains("skiprow"), "{bad}: {msg}");
    }
}

#[tokio::test]
async fn frames_deep_inside_a_huge_tabbed_line_cost_the_window() {
    // A view opening deep inside a megabyte line used to cost the line once per row
    // per frame (each row's overlays walked it from its start), and a whole-line row
    // walk re-measured it at every row: frames of over a second, walks of many.
    let body = format!("{}\nend\n", "ab\tcd ".repeat(170_000));
    let (rpc, mut incoming) = wrapped("dmdeep", &body).await;
    let _ = redraw_after(&rpc, &mut incoming, ":set displaymotion<CR>gg0").await;
    let walk = timed(&rpc, "99999<C-e>").await;
    assert!(
        walk < std::time::Duration::from_secs(2),
        "a whole-line walk took {walk:?}"
    );
    let _ = timed(&rpc, "G").await;
    let started = std::time::Instant::now();
    for _ in 0..10 {
        let _ = redraw_after(&rpc, &mut incoming, "k").await;
    }
    let deep = started.elapsed();
    assert!(
        deep < std::time::Duration::from_secs(3),
        "10 deep frames took {deep:?}"
    );
}

// ===== review round 2 =========================================================

#[tokio::test]
async fn a_window_in_another_tab_keeps_its_partial_top() {
    // Its skip is read across tabs like its top line, so a background tab neither
    // reports it lost nor fires `WinScrolled` when it comes back unmoved.
    let body = format!("{}\nx\ny\n", "abcdefghij".repeat(60));
    let (rpc, _incoming) = wrapped("dmtab", &body).await;
    feed(&rpc, ":set displaymotion so=0<CR>gg<C-e><C-e>");
    let _ = lines(&rpc).await;
    let w1 = exec_lua(&rpc, "return btv.win.current()")
        .await
        .as_u64()
        .unwrap();
    assert_eq!(window_skiprow(&rpc, w1).await, Some(2));
    exec_lua(
        &rpc,
        "_G.n = 0
         vim.api.nvim_create_autocmd('WinScrolled', { callback = function() _G.n = _G.n + 1 end })",
    )
    .await;
    feed(&rpc, ":tabnew<CR>");
    let _ = lines(&rpc).await;
    assert_eq!(
        window_skiprow(&rpc, w1).await,
        Some(2),
        "still two rows in, in its tab"
    );
    exec_lua(&rpc, &format!("btv.win.set_current({w1})")).await;
    let _ = lines(&rpc).await;
    feed(&rpc, "<Esc>");
    let _ = lines(&rpc).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.n").await.as_u64(),
        Some(0),
        "nothing scrolled"
    );
}

/// A 100-line buffer whose last line carries `n` `virt_lines` below it.
async fn virt_below_last(name: &str, n: usize) -> (Rpc, UnboundedReceiver<Incoming>) {
    let body: String = (1..=100).map(|i| format!("line {i}\n")).collect();
    let (rpc, incoming) = wrapped(name, &body).await;
    exec_lua(
        &rpc,
        &format!(
            "local ns = btv.ns.create('below')
             local vl = {{}}
             for i = 1, {n} do vl[i] = {{ {{ 'virt ' .. i, 'Comment' }} }} end
             vim.api.nvim_buf_set_extmark(0, ns, 99, 0, {{ virt_lines = vl }})"
        ),
    )
    .await;
    (rpc, incoming)
}

#[tokio::test]
async fn g_pins_the_last_line_to_the_bottom_past_many_virt_lines_below() {
    // The end-of-buffer cap is measured from the last *text* row: however many
    // `virt_lines` hang below it, `G` puts the last line on the bottom row (as it
    // does with a few), never `'scrolloff'` rows up into the virtual rows.
    for n in [3usize, 60] {
        let (rpc, mut incoming) = virt_below_last(&format!("dmvb{n}"), n).await;
        let map = redraw_after(&rpc, &mut incoming, ":set displaymotion so=5<CR>G").await;
        let th = view_lines(&map).len();
        assert_eq!(
            view_u64(&map, "cursor_row") as usize,
            th - 1,
            "{n} virt lines below: the last line on the bottom row"
        );
    }
}

#[tokio::test]
async fn the_wheel_stops_with_the_last_line_past_many_virt_lines_below() {
    // A window you are not in has no cursor margin to stop it: the scroll limit
    // itself must be measured from the last text row, not from the virtual rows
    // hung below it, or the last line scrolls clean off the top.
    for n in [3usize, 60] {
        let (rpc, _incoming) = virt_below_last(&format!("dmwb{n}"), n).await;
        feed(&rpc, ":set displaymotion so=5<CR>:vsplit<CR>");
        let _ = lines(&rpc).await;
        let other = exec_lua(
            &rpc,
            "local cur = btv.win.current()
             for _, w in ipairs(btv.win.list()) do if w ~= cur then return w end end",
        )
        .await
        .as_u64()
        .unwrap();
        for _ in 0..80 {
            bemtvi_test_harness::feed_mouse(&rpc, "wheel", "down", 5, 70);
        }
        let _ = lines(&rpc).await;
        let top = exec_lua(&rpc, &format!("return btv._wins[{other}].topline"))
            .await
            .as_u64();
        assert_eq!(
            top,
            Some(95),
            "{n} virt lines below: the last line keeps 5 rows above it"
        );
    }
}

#[tokio::test]
async fn a_scroll_parks_the_cursor_on_the_first_row_past_tall_virt_lines() {
    // When the row the view shows at its margin is a `virt_lines` row, the cursor
    // goes to the first text row past it, not one further.
    for so in [0usize, 3] {
        let body: String = (1..=100).map(|i| format!("line {i}\n")).collect();
        let (rpc, _incoming) = wrapped(&format!("dmpark{so}"), &body).await;
        exec_lua(
            &rpc,
            "local ns = btv.ns.create('above')
             local vl = {}
             for i = 1, 30 do vl[i] = { { 'virt ' .. i, 'Comment' } } end
             vim.api.nvim_buf_set_extmark(0, ns, 49, 0, { virt_lines = vl, virt_lines_above = true })",
        )
        .await;
        feed(&rpc, &format!(":set displaymotion so={so}<CR>gg49<C-e>"));
        assert_eq!(cursor(&rpc).await.0, 50, "so={so}: parked on line 50");
    }
}

#[tokio::test]
async fn list_frames_deep_inside_a_huge_line_cost_the_window() {
    // `'list'` substitutions carry state along the line (tab widths, blank runs), and
    // were worked out over the whole line once per frame in the core and again in
    // each server projection: a megabyte line cost the line several times a frame.
    let body = format!("{}\nend\n", "ab\tcd  ef ".repeat(100_000));
    let (rpc, mut incoming) = wrapped("dmlist", &body).await;
    let _ = redraw_after(&rpc, &mut incoming, ":set displaymotion list<CR>G").await;
    let started = std::time::Instant::now();
    for _ in 0..10 {
        let _ = redraw_after(&rpc, &mut incoming, "k").await;
    }
    let deep = started.elapsed();
    assert!(
        deep < std::time::Duration::from_secs(3),
        "10 deep 'list' frames took {deep:?}"
    );
}

#[tokio::test]
async fn three_windows_on_three_huge_lines_stay_fast() {
    // A long line's rows are remembered across the many times one key asks for them;
    // three windows each on a different long line must not push one another's rows
    // out on every frame.
    let line = |c: &str| c.repeat(400_000);
    let body = format!("{}\n{}\n{}\n", line("a "), line("b "), line("c "));
    let (rpc, mut incoming) = wrapped("dmthree", &body).await;
    feed(&rpc, ":set displaymotion<CR>:split<CR>:split<CR>");
    exec_lua(
        &rpc,
        "local ws = btv.win.list()
         for i, w in ipairs(ws) do btv.win.set_cursor(w, i, 0) end",
    )
    .await;
    let _ = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    let started = std::time::Instant::now();
    for _ in 0..10 {
        let _ = redraw_after(&rpc, &mut incoming, "l").await;
    }
    let took = started.elapsed();
    assert!(
        took < std::time::Duration::from_secs(3),
        "10 keys took {took:?}"
    );
}

#[tokio::test]
async fn list_frames_deep_inside_a_huge_run_of_blanks_cost_the_window() {
    // A row deep inside a long run of spaces counts its place in the run instead of
    // replaying every space before it, which cost the run once per row per frame.
    let body = format!("x{}y\nend\n", " ".repeat(1_000_000));
    let (rpc, mut incoming) = wrapped("dmblank", &body).await;
    let _ = redraw_after(
        &rpc,
        &mut incoming,
        ":set displaymotion list listchars=multispace:ab,eol:$<CR>G",
    )
    .await;
    let started = std::time::Instant::now();
    for _ in 0..10 {
        let _ = redraw_after(&rpc, &mut incoming, "k").await;
    }
    let deep = started.elapsed();
    assert!(
        deep < std::time::Duration::from_secs(3),
        "10 deep frames took {deep:?}"
    );
}

#[tokio::test]
async fn a_line_with_a_huge_blank_head_measures_its_indent_from_a_head() {
    // The continuation indent is clamped below the window width, so only the first
    // `width` bytes of blanks can decide it: a line opening with megabytes of them
    // used to be copied out whole on every ask for its rows.
    let body = format!("{}x\nend\n", " ".repeat(2_000_000));
    let (rpc, _incoming) = wrapped("dmindent", &body).await;
    feed(&rpc, ":set displaymotion breakindent<CR>gg");
    let _ = lines(&rpc).await;
    let took = timed(&rpc, &"j".repeat(20)).await;
    assert!(
        took < std::time::Duration::from_secs(3),
        "20 × `j` took {took:?}"
    );
}

#[tokio::test]
async fn list_frames_deep_inside_long_leading_and_trailing_blanks_cost_the_window() {
    // Where the leading run ends is only scanned for when it reaches the row, and
    // where the trailing run starts is worked out once per line per pass, not walked
    // for every row.
    for (name, body) in [
        ("dmlead", format!("{}y\nend\n", " ".repeat(1_000_000))),
        ("dmtrail", format!("x{}\nend\n", " ".repeat(1_000_000))),
    ] {
        let (rpc, mut incoming) = wrapped(name, &body).await;
        let _ = redraw_after(
            &rpc,
            &mut incoming,
            ":set displaymotion list listchars=lead:.,leadmultispace:ab,trail:-,eol:$<CR>G",
        )
        .await;
        let started = std::time::Instant::now();
        for _ in 0..10 {
            let _ = redraw_after(&rpc, &mut incoming, "k").await;
        }
        let deep = started.elapsed();
        assert!(
            deep < std::time::Duration::from_secs(3),
            "{name}: 10 deep frames took {deep:?}"
        );
    }
}

#[tokio::test]
async fn ten_windows_on_ten_long_lines_stay_fast() {
    // Each window asks for its line's rows many times a key: with more windows on
    // distinct long lines than the memo holds, the asks evict one another and every
    // one re-wraps its line.
    let body: String = (0..10)
        .map(|i| format!("{}\n", format!("w{i} ").repeat(80_000)))
        .collect();
    let (rpc, mut incoming) = wrapped("dmten", &body).await;
    feed(&rpc, ":set displaymotion<CR>");
    for _ in 0..9 {
        feed(&rpc, ":split<CR>");
    }
    exec_lua(
        &rpc,
        "for i, w in ipairs(btv.win.list()) do btv.win.set_cursor(w, i, 0) end",
    )
    .await;
    let _ = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    let started = std::time::Instant::now();
    for _ in 0..10 {
        let _ = redraw_after(&rpc, &mut incoming, "l").await;
    }
    let took = started.elapsed();
    assert!(
        took < std::time::Duration::from_secs(3),
        "10 keys took {took:?}"
    );
}
