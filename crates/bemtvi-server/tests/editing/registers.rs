use crate::support::*;

#[tokio::test]
async fn yank_and_paste_duplicates_a_line() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>");
    feed(&rpc, "yyp");
    assert_eq!(lines(&rpc).await, vec!["alpha", "alpha"]);
}

#[tokio::test]
async fn named_register_round_trips() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>obeta<Esc>");
    // Yank the first line into register `a`, then paste it below the last line.
    feed(&rpc, "gg\"ayy");
    feed(&rpc, "G\"ap");
    assert_eq!(lines(&rpc).await, vec!["alpha", "beta", "alpha"]);
}

#[tokio::test]
async fn uppercase_register_appends() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>obeta<Esc>");
    // `"ayy` then `"Ayy` accumulates both lines in register `a`.
    feed(&rpc, "gg\"ayy");
    feed(&rpc, "j\"Ayy");
    feed(&rpc, "G\"ap");
    assert_eq!(lines(&rpc).await, vec!["alpha", "beta", "alpha", "beta"]);
}

#[tokio::test]
async fn delete_ring_shifts_through_numbered_registers() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione<Esc>otwo<Esc>othree<Esc>");
    // Two linewise deletes fill the ring: `"1` = "two", `"2` = "one".
    feed(&rpc, "ggdd");
    feed(&rpc, "dd");
    // Buffer is just ["three"]; paste `"1` then `"2` back in.
    feed(&rpc, "\"1p\"2p");
    assert_eq!(lines(&rpc).await, vec!["three", "two", "one"]);
}

#[tokio::test]
async fn small_delete_uses_the_dash_register() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ihello<Esc>");
    // A within-line `x` is a *small* delete → the `"-` register, not the ring.
    feed(&rpc, "0x");
    feed(&rpc, "$\"-p");
    assert_eq!(lines(&rpc).await, vec!["elloh"]);
}

#[tokio::test]
async fn yank_register_zero_survives_an_intervening_delete() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>obeta<Esc>");
    // Yank fills `"0`; a later delete fills the ring/unnamed but never `"0`.
    feed(&rpc, "ggyy");
    feed(&rpc, "jdd");
    feed(&rpc, "\"0p");
    assert_eq!(lines(&rpc).await, vec!["alpha", "alpha"]);
}

#[tokio::test]
async fn black_hole_register_leaves_unnamed_intact() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>obeta<Esc>");
    feed(&rpc, "ggyy");
    // `"_dd` discards "beta" without clobbering the unnamed register…
    feed(&rpc, "j\"_dd");
    // …so a plain paste still yields the yanked "alpha".
    feed(&rpc, "p");
    assert_eq!(lines(&rpc).await, vec!["alpha", "alpha"]);
}

#[tokio::test]
async fn register_carries_through_a_count_either_order() {
    // `"a3dd`: register before count.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione<Esc>otwo<Esc>othree<Esc>ofour<Esc>");
    feed(&rpc, "gg\"a3dd");
    feed(&rpc, "\"ap");
    assert_eq!(lines(&rpc).await, vec!["four", "one", "two", "three"]);

    // `3"add`: count before register — same three-line capture.
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione<Esc>otwo<Esc>othree<Esc>ofour<Esc>");
    feed(&rpc, "gg3\"add");
    feed(&rpc, "\"ap");
    assert_eq!(lines(&rpc).await, vec!["four", "one", "two", "three"]);
}

#[tokio::test]
async fn paste_from_the_search_register() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ihello bar<Esc>");
    // The search sets `"/`; paste it onto a fresh line.
    feed(&rpc, "/bar<CR>");
    feed(&rpc, "o<Esc>\"/p");
    assert_eq!(lines(&rpc).await, vec!["hello bar", "bar"]);
}

#[tokio::test]
async fn paste_from_the_filename_register() {
    let path = temp_path("regname");
    std::fs::write(&path, "content\n").unwrap();
    let name = path.to_string_lossy().into_owned();
    let (rpc, _incoming) = start(Some(name.clone())).await;
    // `"%` is the current file name; paste it onto a new last line.
    feed(&rpc, "Go<Esc>\"%p");
    assert_eq!(lines(&rpc).await, vec!["content", name.as_str()]);
}

#[tokio::test]
async fn registers_command_lists_populated_registers() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>");
    feed(&rpc, "\"ayy");
    // `:registers` opens a read-only scratch listing in the focused bottom window.
    feed(&rpc, ":registers<CR>");

    let shown = lines(&rpc).await;
    assert_eq!(shown.first().map(String::as_str), Some("Type Name Content"));
    // The linewise yank into `a` shows the `l` type and a trailing `^J`.
    assert!(
        shown
            .iter()
            .any(|l| l.contains("\"a") && l.contains("alpha^J")),
        "registers were: {shown:?}"
    );
}

#[tokio::test]
async fn registers_command_filters_by_argument() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>");
    feed(&rpc, "\"ayy\"byy");
    feed(&rpc, ":reg a<CR>");

    let shown = lines(&rpc).await;
    assert!(shown.iter().any(|l| l.contains("\"a")), "want a: {shown:?}");
    assert!(
        !shown.iter().any(|l| l.contains("\"b")),
        "b should be filtered out: {shown:?}"
    );
}

#[tokio::test]
async fn read_only_register_refuses_a_delete() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione<Esc>otwo<Esc>");
    // `"/dd` targets the read-only search register — vim beeps and changes
    // nothing, so the buffer is untouched.
    feed(&rpc, "gg\"/dd");
    assert_eq!(lines(&rpc).await, vec!["one", "two"]);
}

// ---- Phase 4: the Lua register surface (setreg / getreg / getregtype) + :put ----

#[tokio::test]
async fn setreg_then_paste_round_trips() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>");
    // `setreg` fills register `a` from Lua; `"ap` pastes it back (charwise:
    // inserted after the cursor, which rests on the final `a` after `<Esc>`).
    feed(&rpc, ":lua vim.fn.setreg('a', 'hi')<CR>");
    feed(&rpc, "\"ap");
    assert_eq!(lines(&rpc).await, vec!["alphahi"]);
}

#[tokio::test]
async fn setreg_linewise_option_pastes_as_a_line() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>");
    // The `l` flag makes the register linewise, so `"ap` opens a new line below.
    feed(&rpc, ":lua vim.fn.setreg('a', 'beta', 'l')<CR>");
    feed(&rpc, "\"ap");
    assert_eq!(lines(&rpc).await, vec!["alpha", "beta"]);
}

/// A linewise register's text ends in a newline — the same shape a linewise yank
/// leaves and a list value already produced. Forcing the type with the `l` flag on a
/// plain string stored the string verbatim, so `getreg` handed back an unterminated
/// last line while `getregtype` said `V`.
#[tokio::test]
async fn setreg_linewise_string_keeps_the_trailing_newline() {
    let (rpc, _incoming) = start(None).await;
    let got = exec_lua(
        &rpc,
        r#"vim.fn.setreg('a', 'beta', 'l')
           return vim.fn.getreg('a') .. '|' .. vim.fn.getregtype('a')"#,
    )
    .await;
    assert_eq!(got.as_str(), Some("beta\n|V"));
    // A value that already ends in a newline is not doubled.
    let got = exec_lua(
        &rpc,
        r#"vim.fn.setreg('b', 'beta\n', 'l')
           return vim.fn.getreg('b')"#,
    )
    .await;
    assert_eq!(got.as_str(), Some("beta\n"));
}

#[tokio::test]
async fn setreg_list_value_is_linewise() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>");
    // A list value is linewise, one item per line.
    feed(&rpc, ":lua vim.fn.setreg('a', {'one', 'two'})<CR>");
    feed(&rpc, "\"ap");
    assert_eq!(lines(&rpc).await, vec!["alpha", "one", "two"]);
}

#[tokio::test]
async fn setreg_append_flag_concatenates() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ix<Esc>");
    // The `a` flag appends to the register's current contents.
    feed(&rpc, ":lua vim.fn.setreg('a', 'foo')<CR>");
    feed(&rpc, ":lua vim.fn.setreg('a', 'bar', 'a')<CR>");
    feed(&rpc, "\"ap");
    assert_eq!(lines(&rpc).await, vec!["xfoobar"]);
}

#[tokio::test]
async fn put_inserts_register_below_the_current_line() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>obeta<Esc>");
    // Yank "alpha" into `a`, move to the top, then `:put a` drops it below line 1
    // as a whole line — even though the cursor sits mid-line.
    feed(&rpc, "gg\"ayy");
    feed(&rpc, ":put a<CR>");
    assert_eq!(lines(&rpc).await, vec!["alpha", "alpha", "beta"]);
}

#[tokio::test]
async fn put_bang_inserts_above_the_current_line() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>obeta<Esc>");
    feed(&rpc, "gg\"ayy");
    // `:put!` inserts above the addressed line instead of below.
    feed(&rpc, "G:put! a<CR>");
    assert_eq!(lines(&rpc).await, vec!["alpha", "alpha", "beta"]);
}

/// Line `0` is a legal `:put` address meaning "above the first line" (vim's
/// `:0put`): the register lands at the top, not below line 1 where the clamped
/// address would put it.
#[tokio::test]
async fn put_at_line_zero_inserts_above_the_first_line() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>obeta<Esc>");
    feed(&rpc, "\"ayy");
    feed(&rpc, ":0put a<CR>");
    assert_eq!(lines(&rpc).await, vec!["beta", "alpha", "beta"]);
    assert_eq!(cursor(&rpc).await, (1, 0));
}

#[tokio::test]
async fn put_of_a_charwise_register_is_still_linewise() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<Esc>");
    // A charwise register set from Lua; `:put` inserts it as a whole line, not
    // spliced into the current line.
    feed(&rpc, ":lua vim.fn.setreg('a', 'beta')<CR>");
    feed(&rpc, ":put a<CR>");
    assert_eq!(lines(&rpc).await, vec!["alpha", "beta"]);
}

// ---- The `".` last-insert register (dot-repeat plan, Phase 3) ----------------

#[tokio::test]
async fn last_insert_register_pastes_the_typed_text() {
    let (rpc, _incoming) = start(None).await;
    // `iabc<Esc>` records "abc" in `".`; `".p` pastes it after the cursor.
    feed(&rpc, "iabc<Esc>");
    feed(&rpc, "\".p"); // paste `".` after 'c' -> "abcabc"
    assert_eq!(lines(&rpc).await, vec!["abcabc"]);
}

#[tokio::test]
async fn last_insert_register_is_read_only() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "iabc<Esc>");
    // `".dd` targets the read-only last-insert register for a delete: vim aborts
    // the whole command (no bell), so the line is untouched.
    feed(&rpc, "\".dd");
    assert_eq!(lines(&rpc).await, vec!["abc"]);
}

// ---- Insert-mode `<C-r>{register}` (insert a register's contents) -----------

#[tokio::test]
async fn ctrl_r_inserts_named_register_in_insert_mode() {
    let (rpc, _incoming) = start(None).await;
    // Yank "alpha" charwise into register `a`, then on a fresh line type "x" and
    // pull the register in after it with `<C-r>a`.
    feed(&rpc, "ialpha<Esc>");
    feed(&rpc, "0\"ayiw");
    feed(&rpc, "ox<C-r>a<Esc>");
    assert_eq!(lines(&rpc).await, vec!["alpha", "xalpha"]);
}

#[tokio::test]
async fn ctrl_r_with_linewise_register_inserts_trailing_newline() {
    let (rpc, _incoming) = start(None).await;
    // A linewise register (`"ayy`) carries a trailing newline, so `<C-r>a` inserts
    // it verbatim — splitting the line after the register's contents, like vim.
    feed(&rpc, "ialpha<Esc>");
    feed(&rpc, "\"ayy");
    feed(&rpc, "ox<C-r>a<Esc>");
    assert_eq!(lines(&rpc).await, vec!["alpha", "xalpha", ""]);
}

#[tokio::test]
async fn ctrl_r_inserts_unnamed_register() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ifoo<Esc>");
    // `yiw` fills the unnamed register with "foo"; `<C-r>"` re-inserts it.
    feed(&rpc, "yiw");
    feed(&rpc, "A bar <C-r>\"<Esc>");
    assert_eq!(lines(&rpc).await, vec!["foo bar foo"]);
}

#[tokio::test]
async fn ctrl_r_lands_cursor_after_inserted_text() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "iab<Esc>");
    feed(&rpc, "yiw"); // unnamed = "ab"
                       // Insert at the start, pull in the register, then keep typing: the new text
                       // must land *after* the inserted register contents, not inside it.
    feed(&rpc, "I<C-r>\"X<Esc>");
    assert_eq!(lines(&rpc).await, vec!["abXab"]);
}

#[tokio::test]
async fn ctrl_r_then_esc_inserts_nothing() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ifoo<Esc>");
    feed(&rpc, "yiw");
    // `<C-r>` then `<Esc>` aborts the register pick, leaving the typed text intact
    // and no register content inserted.
    feed(&rpc, "ox<C-r><Esc>");
    assert_eq!(lines(&rpc).await, vec!["foo", "x"]);
}

#[tokio::test]
async fn ctrl_r_inserts_register_in_command_line() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ihello world<Esc>");
    feed(&rpc, "0yiw"); // unnamed = "hello"
                        // In the `:` command line, `<C-r>"` pulls the unnamed register in, building
                        // `:s/hello/HI/` so the substitution runs against the yanked word.
    feed(&rpc, ":s/<C-r>\"/HI/<CR>");
    assert_eq!(lines(&rpc).await, vec!["HI world"]);
}

#[tokio::test]
async fn ctrl_r_in_search_line_finds_yanked_word() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ifoo bar foo<Esc>");
    feed(&rpc, "0yiw"); // unnamed = "foo"
                        // Search for the yanked word via `<C-r>"` in the `/` line; the cursor jumps
                        // to the next match (the second "foo").
    feed(&rpc, "/<C-r>\"<CR>");
    assert_eq!(cursor(&rpc).await, (1, 8));
}

#[tokio::test]
async fn ctrl_r_ctrl_w_inserts_word_under_cursor_in_insert_mode() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ifoobar baz<Esc>");
    // Cursor back on "foobar"; `i<C-r><C-w>` pulls the word under the cursor in at
    // the insert point (no register involved).
    feed(&rpc, "0i<C-r><C-w><Esc>");
    assert_eq!(lines(&rpc).await, vec!["foobarfoobar baz"]);
}

#[tokio::test]
async fn ctrl_r_ctrl_w_inserts_word_under_cursor_in_command_line() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ifoo bar<Esc>");
    feed(&rpc, "0"); // cursor on "foo"
                     // `<C-r><C-w>` in the `:s` line pulls in the word under the buffer cursor,
                     // building `:s/foo/X/`.
    feed(&rpc, ":s/<C-r><C-w>/X/<CR>");
    assert_eq!(lines(&rpc).await, vec!["X bar"]);
}

#[tokio::test]
async fn ctrl_r_ctrl_w_lands_without_waiting_for_another_key() {
    // The word is in the line as soon as `<C-w>` is typed. It used to be held for a
    // possible `<C-w><C-w>` dock chord, so it showed only once another key came, and a
    // mapped key like `<CR>` ran before it and was lost.
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ifoo bar<Esc>0");
    let map = redraw_after(&rpc, &mut incoming, ":<C-r><C-w>").await;
    assert_eq!(field(&map, "cmdline").and_then(Value::as_str), Some("foo"));
    feed(&rpc, "<Esc>");
    // The same in Insert mode.
    feed(&rpc, "0i<C-r><C-w>");
    assert_eq!(lines(&rpc).await, vec!["foofoo bar"]);
}

#[tokio::test]
async fn ctrl_r_dot_inserts_the_previous_insert() {
    // `".` is the last *finished* insert: `<C-r>.` in a new insert repeats it rather
    // than the text being typed now. `".p` reads the same register.
    let (rpc, _i) = start(None).await;
    feed(&rpc, "ihi<Esc>A <C-r>.<Esc>");
    assert_eq!(lines(&rpc).await, vec!["hi hi"]);
    feed(&rpc, "o<Esc>\".p");
    assert_eq!(
        lines(&rpc).await,
        vec!["hi hi", " hi"],
        "\".p puts the last insert"
    );
}

#[tokio::test]
async fn ctrl_r_ctrl_r_inserts_the_register() {
    // vim's `<C-r><C-r>{reg}` (and `<C-o>`/`<C-p>`) insert the register too.
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, "ifoo<Esc>\"ayiw");
    feed(&rpc, "A <C-r><C-r>a<Esc>");
    assert_eq!(lines(&rpc).await, vec!["foo foo"]);
    feed(&rpc, "A <C-r><C-o>a<Esc>");
    assert_eq!(lines(&rpc).await, vec!["foo foo foo"]);
    let map = redraw_after(&rpc, &mut incoming, ":<C-r><C-r>a").await;
    assert_eq!(field(&map, "cmdline").and_then(Value::as_str), Some("foo"));
}

#[tokio::test]
async fn ctrl_r_ctrl_w_in_search_finds_word_under_cursor() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ifoo bar foo<Esc>");
    feed(&rpc, "0"); // cursor on the first "foo"
                     // `/<C-r><C-w><CR>` searches for the word under the cursor — like `*`,
                     // landing on the next "foo".
    feed(&rpc, "/<C-r><C-w><CR>");
    assert_eq!(cursor(&rpc).await, (1, 8));
    // The `<CR>` submitted the line, rather than landing as `<C-r><C-w>`'s argument.
    let open = exec_lua(&rpc, "return btv.cmdtype.get()").await;
    assert_eq!(open.as_str(), Some(""), "the search line is still open");
    let searched = exec_lua(&rpc, "return btv.reg.get('/')").await;
    assert_eq!(searched.as_str(), Some("foo"));
}

#[tokio::test]
async fn ctrl_r_insert_is_dot_repeatable() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ifoo<Esc>");
    feed(&rpc, "yiw"); // unnamed = "foo"
                       // `o<C-r>"<Esc>` opens a line holding "foo"; `.` repeats the whole insert
                       // session — register pull included — building another "foo" line.
    feed(&rpc, "o<C-r>\"<Esc>");
    feed(&rpc, ".");
    assert_eq!(lines(&rpc).await, vec!["foo", "foo", "foo"]);
}

// ---- Visual-mode paste (`v_p`): the register replaces the selection ---------

/// The register the given name holds, as Lua's `getreg` sees it.
async fn reg(rpc: &Rpc, name: &str) -> String {
    exec_lua(rpc, &format!(r#"return vim.fn.getreg("{name}")"#))
        .await
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn visual_p_replaces_the_selection_with_the_register() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two<Esc>");
    // Yank `one`, select `two`, paste over it.
    feed(&rpc, "0yiwwviwp");
    assert_eq!(lines(&rpc).await, vec!["one one"]);
}

#[tokio::test]
async fn visual_capital_p_replaces_the_selection_too() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two<Esc>");
    // vim's `v_P` is `v_p` — both put over the selection.
    feed(&rpc, "0yiwwviwP");
    assert_eq!(lines(&rpc).await, vec!["one one"]);
}

#[tokio::test]
async fn the_replaced_text_lands_in_the_unnamed_register() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two<Esc>");
    feed_sync(&rpc, "0yiwwviwp").await;
    assert_eq!(
        reg(&rpc, "\\\"").await,
        "two",
        "vim puts the previously selected text in the unnamed register"
    );
}

#[tokio::test]
async fn a_named_register_pastes_and_the_replacement_still_goes_unnamed() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two<Esc>");
    feed(&rpc, "0\"ayiw");
    feed_sync(&rpc, "wviw\"ap").await;
    assert_eq!(lines(&rpc).await, vec!["one one"]);
    assert_eq!(reg(&rpc, "a").await, "one", "the source register is intact");
    assert_eq!(
        reg(&rpc, "\\\"").await,
        "two",
        "the replaced text went unnamed"
    );
}

#[tokio::test]
async fn a_linewise_register_replaces_a_linewise_selection() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ikeep<CR>x1<CR>x2<Esc>");
    // `yy` on line 1, then select lines 2-3 linewise and put over them.
    feed(&rpc, "ggyy2GVjp");
    assert_eq!(lines(&rpc).await, vec!["keep", "keep"]);
}

#[tokio::test]
async fn a_charwise_register_replacing_a_linewise_selection_takes_a_line() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha beta<CR>x1<CR>x2<Esc>");
    // A charwise register put over whole lines becomes a line of its own.
    feed(&rpc, "ggwyiw2GVjp");
    assert_eq!(lines(&rpc).await, vec!["alpha beta", "beta"]);
}

#[tokio::test]
async fn a_linewise_register_replacing_a_charwise_selection_splits_the_line() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "iabcd<CR>zz<Esc>");
    // `yy` the `zz` line, then select `bc` on line 1 and put the line over it: the
    // text either side of the selection keeps its own line.
    feed(&rpc, "2Gyygg0lvlp");
    // …and the line it was yanked from is of course still there.
    assert_eq!(lines(&rpc).await, vec!["a", "zz", "d", "zz"]);
}

#[tokio::test]
async fn a_count_repeats_the_text_put_over_the_selection() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ixy<Esc>");
    feed(&rpc, "0yl$v3p");
    assert_eq!(lines(&rpc).await, vec!["xxxx"]);
}

#[tokio::test]
async fn visual_paste_leaves_visual_mode() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two<Esc>");
    feed_sync(&rpc, "0yiwwviwp").await;
    let mode = exec_lua(&rpc, "return vim.fn.mode()").await;
    assert_eq!(mode.as_str(), Some("n"), "the put ends the selection");
}

#[tokio::test]
async fn visual_paste_undoes_as_one_step() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two<Esc>");
    feed(&rpc, "0yiwwviwp");
    assert_eq!(lines(&rpc).await, vec!["one one"]);
    feed(&rpc, "u");
    assert_eq!(
        lines(&rpc).await,
        vec!["one two"],
        "delete + put is one undo step"
    );
}

#[tokio::test]
async fn the_cursor_lands_on_the_last_character_put() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two<Esc>");
    feed(&rpc, "0yiwwviwp");
    // `one one` — the cursor sits on the final `e` of the text just put (vim's `p`).
    assert_eq!(cursor(&rpc).await, (1, 6));
}

#[tokio::test]
async fn an_empty_register_leaves_the_selection_alone() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two<Esc>");
    // Nothing has been yanked into `b`; the put must not delete the selection.
    feed(&rpc, "0viw\"bp");
    assert_eq!(lines(&rpc).await, vec!["one two"]);
}

#[tokio::test]
async fn dot_repeats_a_visual_put_with_the_register_as_it_now_stands() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two three<Esc>");
    feed(&rpc, "0yiwwviwp");
    assert_eq!(lines(&rpc).await, vec!["one one three"]);
    // `.` replays the visual put on the next word — and puts `two`, not `one`,
    // because the first put moved the text it replaced into the unnamed register.
    // That is vim's own behavior (the reason `"0p` exists), not an artifact here.
    feed(&rpc, "w.");
    assert_eq!(lines(&rpc).await, vec!["one one two"]);
    // The yank register still holds the original, which is how you repeat properly.
    assert_eq!(reg(&rpc, "0").await, "one");
}

/// `setreg('/', pat)` sets the **last search pattern**, the way neovim's `@/` write
/// does — so `n` repeats it and `'hlsearch'` paints it. It used to be refused
/// outright (`E354`) on the grounds that the search register projects from live
/// state; it does not, it *is* stored state, and refusing it left a config with no
/// way to arm a search at all.
#[tokio::test]
async fn setreg_on_the_search_register_arms_the_pattern() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ialpha<CR>needle here<CR>gamma<Esc>");
    exec_lua(&rpc, r#"vim.fn.setreg('/', 'needle')"#).await;
    assert_eq!(
        exec_lua(&rpc, "return vim.fn.getreg('/')").await.as_str(),
        Some("needle"),
        "the pattern reads back"
    );
    // `n` repeats it — no `/` was ever typed.
    feed(&rpc, "gg");
    feed(&rpc, "n");
    assert_eq!(cursor(&rpc).await.0, 2, "`n` found the armed pattern");
    // Writing an empty pattern clears it: `n` then has nothing to repeat.
    exec_lua(&rpc, r#"vim.fn.setreg('/', '')"#).await;
    assert_eq!(
        exec_lua(&rpc, "return vim.fn.getreg('/')").await.as_str(),
        Some("")
    );
}

/// The other read-only specials are still refused loud — the search register is the
/// one that turned out to be plain stored state.
#[tokio::test]
async fn setreg_still_refuses_the_projected_specials() {
    let (rpc, _incoming) = start(None).await;
    for name in ['.', '%', ':', '=', '#'] {
        let got = exec_lua(
            &rpc,
            &format!("return select(2, pcall(vim.fn.setreg, '{name}', 'x'))"),
        )
        .await;
        let msg = got.as_str().unwrap_or_default().to_string();
        assert!(msg.contains("E354"), "`{name}` still refused, got {msg:?}");
    }
}

// ----- vim ground truth (nvim --clean) ---------------------------------------

#[tokio::test]
async fn a_multiline_delete_into_a_named_register_still_shifts_the_ring() {
    let (rpc, _incoming) = start(None).await;
    edit_probe(&rpc, &["one", "two", "three"], (1, 0), "dd\"add").await;
    assert_eq!(
        exec_lua(&rpc, "return btv.reg.get('a')").await,
        Value::from("two\n")
    );
    assert_eq!(
        exec_lua(&rpc, "return btv.reg.get('1')").await,
        Value::from("two\n")
    );
    assert_eq!(
        exec_lua(&rpc, "return btv.reg.get('2')").await,
        Value::from("one\n")
    );
}

#[tokio::test]
async fn appending_a_different_kind_to_a_register_keeps_each_part_on_its_own_lines() {
    let (rpc, _incoming) = start(None).await;
    let text = ["alpha beta", "gamma"];
    assert_eq!(
        edit_probe(&rpc, &text, (1, 6), "\"ayw\"Ayy\"ap").await,
        vec!["alpha beta", "beta", "alpha beta", "gamma"]
    );
    assert_eq!(
        edit_probe(&rpc, &text, (1, 6), "\"ayy\"Ayw\"ap").await,
        vec!["alpha beta", "alpha beta", "beta", "gamma"]
    );
}

#[tokio::test]
async fn visual_p_records_the_replaced_text_as_a_delete_and_visual_capital_p_keeps_registers() {
    let (rpc, _incoming) = start(None).await;
    edit_probe(&rpc, &["one", "two"], (1, 0), "yyjVp").await;
    assert_eq!(
        exec_lua(&rpc, "return btv.reg.get('1')").await,
        Value::from("two\n")
    );
    edit_probe(&rpc, &["alpha beta"], (1, 0), "ywwviwp").await;
    assert_eq!(
        exec_lua(&rpc, "return btv.reg.get('-')").await,
        Value::from("beta")
    );
    assert_eq!(
        edit_probe(&rpc, &["alpha beta gamma"], (1, 0), "yiwwviwPwviwP").await,
        vec!["alpha alpha alpha"]
    );
}

/// Visual `Y` yanks the selected lines whole (vim's `v_Y`), not nothing.
#[tokio::test]
async fn visual_y_upper_yanks_whole_lines() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two<CR>three<CR>four<Esc>gg0lvjY");
    let got = exec_lua(
        &rpc,
        "return vim.fn.getreg('\"') .. '|' .. vim.fn.getregtype('\"')",
    )
    .await;
    assert_eq!(got.as_str(), Some("one two\nthree\n|V"));
    assert_eq!(mode(&rpc).await, "n");
    // `gv` still reselects the charwise selection the `Y` consumed.
    feed(&rpc, "gv");
    assert_eq!(mode(&rpc).await, "v");
}

/// Visual `D` / `X` delete the selected lines whole; `C` changes them.
#[tokio::test]
async fn visual_d_x_c_upper_act_linewise() {
    let (rpc, _incoming) = start(None).await;
    feed(&rpc, "ione two<CR>three<CR>four<Esc>gg0lvD");
    assert_eq!(lines(&rpc).await, vec!["three", "four"]);
    feed(&rpc, "vX");
    assert_eq!(lines(&rpc).await, vec!["four"]);
    feed(&rpc, "lvCnew<Esc>");
    assert_eq!(lines(&rpc).await, vec!["new"]);
}

/// `"1|"-|line 1` after `keys` (the registers reset first).
async fn reg_one_after(rpc: &Rpc, text: &[&str], at: (usize, usize), keys: &str) -> String {
    exec_lua(
        rpc,
        "for _, r in ipairs({'1', '-', '\"'}) do vim.fn.setreg(r, '') end",
    )
    .await;
    let lines = edit_probe(rpc, text, at, keys).await;
    let regs = exec_lua(
        rpc,
        "return vim.fn.getreg('1') .. '|' .. vim.fn.getreg('-')",
    )
    .await;
    format!("{}|{}", regs.as_str().unwrap_or_default(), lines[0])
}

/// vim's `use_reg_one` (`:h quote1`): a delete over `%`, `(`, `)`, `{`, `}`,
/// `` ` ``, `/`, `n` or `N` fills `"1` even within one line — and `"-` too.
/// (Expected values from vim 9.2.)
#[tokio::test]
async fn deletes_over_jump_motions_fill_register_one() {
    let (rpc, _incoming) = start(None).await;
    let text = [
        "foo (bar baz) qux. Next sentence here. Third one",
        "",
        "para two",
    ];
    for (keys, want) in [
        ("d%", "(b|(b|foo ar baz) qux. Next sentence here. Third one"),
        ("d(", "foo (|foo (|bar baz) qux. Next sentence here. Third one"),
        ("d)", "bar baz) qux. |bar baz) qux. |foo (Next sentence here. Third one"),
        ("d{", "foo (|foo (|bar baz) qux. Next sentence here. Third one"),
        (
            "d}",
            "bar baz) qux. Next sentence here. Third one|bar baz) qux. Next sentence here. Third one|foo (",
        ),
        ("ma3ld`a", "bar|bar|foo ( baz) qux. Next sentence here. Third one"),
        ("d/Next<CR>", "bar baz) qux. |bar baz) qux. |foo (Next sentence here. Third one"),
        ("/qux<CR>0dn", "foo (bar baz) |foo (bar baz) |qux. Next sentence here. Third one"),
        ("/foo<CR>$dN", "foo (bar baz) qux. Next sentence here. Third on|foo (bar baz) qux. Next sentence here. Third on|e"),
        // A plain motion still leaves `"1` alone.
        ("dw", "|bar |foo (baz) qux. Next sentence here. Third one"),
    ] {
        assert_eq!(reg_one_after(&rpc, &text, (1, 5), keys).await, want, "keys {keys:?}");
    }
}
