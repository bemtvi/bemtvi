//! Phase 1 of the quickfix / `errorformat` feature: the engine + list model,
//! exercised black-box through `setqflist`/`getqflist` (the parser fed explicit
//! lines + efm) and `:cgetbuffer` (the parser fed a buffer). These prove the
//! ported `efm_to_regpat` + parse state machine produce the right structured
//! entries — single-line, multi-line (`%A/%C/%Z`), the `%t`/`%n` field codes, the
//! `%D`/`%X` directory stack — and that a malformed `'errorformat'` fails loud.
//!
//! `setqflist` queues a server-side op drained after the chunk, so each test sets
//! the list in one `exec_lua` and reads it back in a *second* one (the `btv._qflist`
//! mirror is refreshed before every chunk). Assertions fold the entry into a single
//! string so they don't depend on rmpv map navigation.

use bemtvi_rpc::{Incoming, Rpc};
use bemtvi_server::ServerInit;
use bemtvi_test_harness::{
    buf_name, cursor, exec_lua, lines, map_get, message_after, redraw_after, start_attached,
    write_temp,
};
use rmpv::Value;
use tokio::sync::mpsc::UnboundedReceiver;

/// The number of open windows (`nvim_list_wins`).
async fn win_count(rpc: &Rpc) -> usize {
    match rpc.request("nvim_list_wins", vec![]).await {
        Ok(Value::Array(a)) => a.len(),
        _ => 0,
    }
}

async fn start() -> (Rpc, UnboundedReceiver<Incoming>) {
    start_attached(ServerInit::default(), 80, 24).await
}

/// Run `set_code` (a `setqflist` call), then evaluate `read_code` against the
/// refreshed list and return its string result.
async fn set_then_read(rpc: &Rpc, set_code: &str, read_code: &str) -> String {
    exec_lua(rpc, set_code).await;
    exec_lua(rpc, read_code)
        .await
        .as_str()
        .unwrap_or("<not a string>")
        .to_string()
}

/// The `region` string of every window painted in a `redraw` map (`"main"` /
/// `"dock_bottom"` / …).
fn regions(map: &[(Value, Value)]) -> Vec<String> {
    let Some(Value::Array(wins)) = map_get(map, "windows") else {
        return Vec::new();
    };
    wins.iter()
        .filter_map(|w| match w {
            Value::Map(m) => map_get(m, "region")
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        })
        .collect()
}

/// How many tab cells a dock region (`"bottom"` / …) projects in `region_tablines`
/// (`0` when the region is absent or its tabline is hidden — a single-tab dock at
/// the default `showtabline`).
fn region_tab_count(map: &[(Value, Value)], region: &str) -> usize {
    let Some(Value::Map(rts)) = map_get(map, "region_tablines") else {
        return 0;
    };
    let Some(Value::Map(r)) = map_get(rts, region) else {
        return 0;
    };
    match map_get(r, "tabs") {
        Some(Value::Array(t)) => t.len(),
        _ => 0,
    }
}

#[tokio::test]
async fn gcc_style_single_line_is_parsed_into_fields() {
    let (rpc, _incoming) = start().await;
    let got = set_then_read(
        &rpc,
        r#"vim.fn.setqflist({}, " ", { lines = { "main.c:10:5: error: expected ';'" }, efm = "%f:%l:%c: %m" })"#,
        r#"local q = vim.fn.getqflist()
           local e = q[1]
           return string.format("%d|%d|%d|%s|%s|%s", #q, e.lnum, e.col, e.type, e.text, e.filename)"#,
    )
    .await;
    assert_eq!(got, "1|10|5||error: expected ';'|main.c");
}

#[tokio::test]
async fn type_and_number_field_codes_are_parsed() {
    let (rpc, _incoming) = start().await;
    let got = set_then_read(
        &rpc,
        r#"vim.fn.setqflist({}, " ", { lines = { "x.c:3:E:42:bad token" }, efm = "%f:%l:%t:%n:%m" })"#,
        r#"local q = vim.fn.getqflist()
           local e = q[1]
           return string.format("%d|%d|%s|%d|%s", #q, e.lnum, e.type, e.nr, e.text)"#,
    )
    .await;
    assert_eq!(got, "1|3|E|42|bad token");
}

#[tokio::test]
async fn multiline_prefixes_fold_into_one_entry() {
    let (rpc, _incoming) = start().await;
    // `%E` starts the message, `%C` continues it, `%Z` (literal "end") closes it.
    // `%Z` precedes `%C` so the closing line isn't swallowed as a continuation.
    let got = set_then_read(
        &rpc,
        r#"vim.fn.setqflist({}, " ", {
             lines = { "fatal: something broke", "  caused by X", "end" },
             efm = "%Efatal: %m,%Zend,%C%m",
           })"#,
        r#"local q = vim.fn.getqflist()
           local e = q[1]
           return string.format("%d|%s|%s", #q, e.type, (e.text:gsub("\n", "/")))"#,
    )
    .await;
    assert_eq!(got, "1|E|something broke/  caused by X");
}

#[tokio::test]
async fn directory_stack_resolves_relative_filenames() {
    let (rpc, _incoming) = start().await;
    // `%D` pushes a directory; the relative `src/a.c` resolves under it; `%X` pops.
    // The two directory lines become invalid (non-error) entries, the source line
    // the one valid entry — three in all.
    let got = set_then_read(
        &rpc,
        r#"vim.fn.setqflist({}, " ", {
             lines = { "Entering dir /tmp/proj", "src/a.c:10:oops", "Leaving dir /tmp/proj" },
             efm = "%DEntering dir %f,%XLeaving dir %f,%f:%l:%m",
           })"#,
        r#"local q = vim.fn.getqflist()
           for _, e in ipairs(q) do
             if e.valid then return string.format("%d|%s|%d", #q, e.filename, e.lnum) end
           end
           return "no valid entry""#,
    )
    .await;
    assert_eq!(got, "3|/tmp/proj/src/a.c|10");
}

#[tokio::test]
async fn structured_setqflist_round_trips() {
    let (rpc, _incoming) = start().await;
    // The non-parsing form: a list of explicit item dicts.
    let got = set_then_read(
        &rpc,
        r#"vim.fn.setqflist({
             { filename = "a.rs", lnum = 7, col = 2, text = "boom", type = "W" },
           }, " ")"#,
        r#"local q = vim.fn.getqflist()
           local e = q[1]
           return string.format("%d|%s|%d|%d|%s|%s", #q, e.filename, e.lnum, e.col, e.type, e.text)"#,
    )
    .await;
    assert_eq!(got, "1|a.rs|7|2|W|boom");
}

#[tokio::test]
async fn append_action_extends_the_list() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vim.fn.setqflist({}, " ", { lines = { "a.c:1:one" }, efm = "%f:%l:%m" })"#,
    )
    .await;
    let got = set_then_read(
        &rpc,
        r#"vim.fn.setqflist({}, "a", { lines = { "b.c:2:two" }, efm = "%f:%l:%m" })"#,
        r#"local q = vim.fn.getqflist()
           return string.format("%d|%s|%s", #q, q[1].text, q[2].text)"#,
    )
    .await;
    assert_eq!(got, "2|one|two");
}

#[tokio::test]
async fn cgetbuffer_parses_the_current_buffer() {
    let (rpc, mut incoming) = start().await;
    // Put compiler-style output in the buffer, set a matching efm, then ingest it.
    message_after(&rpc, &mut incoming, ":set efm=%f:%l:%c:%m<CR>").await;
    message_after(&rpc, &mut incoming, "ilib.rs:42:7:warn<Esc>").await;
    message_after(&rpc, &mut incoming, ":cgetbuffer<CR>").await;

    let got = exec_lua(
        &rpc,
        r#"local q = vim.fn.getqflist()
           local e = q[1]
           return string.format("%d|%s|%d|%d|%s", #q, e.filename, e.lnum, e.col, e.text)"#,
    )
    .await;
    assert_eq!(got.as_str(), Some("1|lib.rs|42|7|warn"));
}

#[tokio::test]
async fn malformed_errorformat_fails_loud() {
    let (rpc, mut incoming) = start().await;
    // A bad directive (`%y` is not a field, not a prefix at this position) must
    // surface vim's E37x rather than silently producing an empty list.
    message_after(&rpc, &mut incoming, ":set efm=x%y<CR>").await;
    let msg = message_after(&rpc, &mut incoming, ":cgetbuffer<CR>").await;
    assert!(
        msg.contains("E377"),
        "an invalid errorformat should report E377, got {msg:?}"
    );
    // And the list stays empty — the bad parse didn't half-populate it.
    let count = exec_lua(&rpc, "return #vim.fn.getqflist()").await;
    assert_eq!(count.as_i64(), Some(0));
}

// --- Phase 2: the quickfix window + navigation -----------------------------

#[tokio::test]
async fn copen_renders_the_list() {
    let (rpc, mut incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vim.fn.setqflist({
             { filename = "a.c", lnum = 10, col = 5, text = "boom" },
             { filename = "b.c", lnum = 3, text = "later" },
           }, " ")"#,
    )
    .await;
    message_after(&rpc, &mut incoming, ":copen<CR>").await;
    // The quickfix window is focused; its buffer holds the rendered lines.
    let rendered = lines(&rpc).await;
    assert_eq!(rendered[0], "a.c|10 col 5| boom");
    assert_eq!(rendered[1], "b.c|3| later");
}

#[tokio::test]
async fn enter_in_qf_window_jumps_to_the_entry() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("qf_jump", "txt", "one\ntwo\nthree\nfour\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setqflist({{ {{ filename = [[{path}]], lnum = 2, col = 1, text = "here" }} }}, " ")"#
        ),
    )
    .await;
    message_after(&rpc, &mut incoming, ":copen<CR>").await;
    // <CR> on the first entry jumps into the source file at line 2.
    message_after(&rpc, &mut incoming, "<CR>").await;
    assert_eq!(buf_name(&rpc).await, path, "landed in the entry's file");
    assert_eq!(cursor(&rpc).await.0, 2, "landed on the entry's line");
}

/// Phase 1 of "search results → dock lists": a quickfix display hosted as a
/// **bottom-dock tab** must, on `<CR>`, open the entry in the **main** editing
/// layer — never inside the dock. The jump target resolves to a main-layer window
/// (`qf_prev_win`), and `set_current_window` already crosses layers, so this rides
/// existing machinery; the test guards that the file lands in main and the dock is
/// not split open to host it.
#[tokio::test]
async fn enter_in_dock_hosted_qf_jumps_into_the_main_layer() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("qf_dock_jump", "txt", "one\ntwo\nthree\nfour\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setqflist({{ {{ filename = [[{path}]], lnum = 2, col = 1, text = "here" }} }}, " ")"#
        ),
    )
    .await;
    // Materialise the qf display buffer, grab its bufnr, close its main-layer split,
    // then host that same buffer as a bottom-dock tab — all existing APIs.
    message_after(&rpc, &mut incoming, ":copen<CR>").await;
    let qfbuf = exec_lua(&rpc, "return vim.api.nvim_get_current_buf()")
        .await
        .as_u64()
        .expect("qf display bufnr");
    exec_lua(&rpc, "vim.cmd('cclose')").await;
    exec_lua(
        &rpc,
        &format!("btv.dock.open{{ side = 'bottom', size = 10, buf = {qfbuf} }}"),
    )
    .await;
    // Precondition: we are focused in the dock-hosted qf display (not main), so the
    // jump below genuinely originates from the dock.
    let cur_buf = exec_lua(&rpc, "return vim.api.nvim_get_current_buf()")
        .await
        .as_u64();
    assert_eq!(
        cur_buf,
        Some(qfbuf),
        "focused in the dock-hosted qf display"
    );
    let wins_before = win_count(&rpc).await;
    assert_eq!(wins_before, 2, "one main window + the bottom-dock window");

    // <CR> on the entry, from the dock-hosted display, must jump into main.
    message_after(&rpc, &mut incoming, "<CR>").await;
    assert_eq!(buf_name(&rpc).await, path, "landed in the entry's file");
    assert_eq!(cursor(&rpc).await.0, 2, "landed on the entry's line");
    assert_eq!(
        win_count(&rpc).await,
        wins_before,
        "the jump reused a main window — it did not split the dock to host the file"
    );
}

/// Phase 2: with `'qfdock'` on (the default — the bemtvi way), `:copen` hosts the
/// quickfix display as a tab in the **bottom dock** (not a bottom split), `<CR>`
/// still jumps into the main layer, and the dock list-tab persists after the jump.
#[tokio::test]
async fn copen_hosts_the_list_in_the_bottom_dock_by_default() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("qfdock_on", "txt", "one\ntwo\nthree\nfour\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setqflist({{ {{ filename = [[{path}]], lnum = 2, col = 1, text = "here" }} }}, " ")"#
        ),
    )
    .await;

    let rd = redraw_after(&rpc, &mut incoming, ":copen<CR>").await;
    assert!(
        regions(&rd).iter().any(|r| r == "dock_bottom"),
        "qf display hosted in the bottom dock, got regions {:?}",
        regions(&rd)
    );
    // Focused in the dock-hosted display, on the entry.
    let qfbuf = exec_lua(&rpc, "return vim.api.nvim_get_current_buf()")
        .await
        .as_u64();
    assert!(qfbuf.is_some(), "a qf display buffer is focused");

    // <CR> jumps into the entry's file, in the main layer.
    let rd2 = redraw_after(&rpc, &mut incoming, "<CR>").await;
    assert_eq!(buf_name(&rpc).await, path, "jumped into the entry's file");
    assert_eq!(cursor(&rpc).await.0, 2, "landed on the entry's line");
    assert!(
        regions(&rd2).iter().any(|r| r == "dock_bottom"),
        "the dock list-tab persists after the jump, got {:?}",
        regions(&rd2)
    );
}

/// A window-scoped location list keeps vim's behavior — `btv.qf.send_to_loclist` opens
/// it in a **bottom split** (never a dock tab, even with `'qfdock'` on), a second send
/// from the same window **replaces** that window's one list, and `<CR>` jumps to the
/// entry. (Saving several searches as side-by-side dock tabs is the named-list job.)
#[tokio::test]
async fn send_to_loclist_opens_a_split_and_replaces_the_window_list() {
    let (rpc, mut incoming) = start().await;
    let a = write_temp("send_a", "txt", "one\ntwo\nthree\n");
    let b = write_temp("send_b", "txt", "alpha\nbeta\ngamma\n");
    // The window we send from owns the loclist (vim's per-window list).
    exec_lua(&rpc, "_G.w = btv.win.current()").await;
    let before = win_count(&rpc).await;

    // First search: the loclist opens in a bottom split, NOT the dock (qfdock is on).
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.send_to_loclist({{ {{ filename = [[{a}]], lnum = 2, col = 1, text = "hit a" }} }}, {{ title = "A" }})"#
        ),
    )
    .await;
    let rd1 = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert!(
        !regions(&rd1).iter().any(|r| r.starts_with("dock_")),
        "a loclist must not open in the dock, got {:?}",
        regions(&rd1)
    );
    assert_eq!(
        win_count(&rpc).await,
        before + 1,
        "the loclist opened in a split"
    );

    // Second search from the same window REPLACES that window's loclist (one list per
    // window) — it reuses the loclist window, opening no second window/tab.
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.send_to_loclist({{ {{ filename = [[{b}]], lnum = 3, col = 1, text = "hit b" }} }}, {{ title = "B" }})"#
        ),
    )
    .await;
    redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert_eq!(
        win_count(&rpc).await,
        before + 1,
        "the second send reused the loclist window"
    );
    let cur = exec_lua(
        &rpc,
        r#"local l = vim.fn.getloclist(_G.w)
           return string.format("%d|%s", #l, l[1] and l[1].text or "")"#,
    )
    .await;
    assert_eq!(
        cur.as_str(),
        Some("1|hit b"),
        "the window's loclist was replaced with search B"
    );

    // <CR> in the loclist window jumps into B's file.
    message_after(&rpc, &mut incoming, "<CR>").await;
    assert_eq!(buf_name(&rpc).await, b, "jumped into search B's file");
    assert_eq!(cursor(&rpc).await.0, 3, "landed on the entry's line");
}

/// Phase 5: the `'qfdock'` option reads and writes through `btv.o` (the example's
/// toggle relies on it), defaulting on.
#[tokio::test]
async fn qfdock_option_reads_and_writes_via_btv_o() {
    let (rpc, _incoming) = start().await;
    assert_eq!(
        exec_lua(&rpc, "return btv.o.qfdock").await.as_bool(),
        Some(true),
        "qfdock defaults on"
    );
    exec_lua(&rpc, "btv.o.qfdock = false").await;
    assert_eq!(
        exec_lua(&rpc, "return btv.o.qfdock").await.as_bool(),
        Some(false),
        "btv.o.qfdock round-trips"
    );
}

/// Phase 5: the global quickfix list shows as a **single** bottom-dock tab;
/// `send_to_qflist` fills it and `add_to_qflist` appends — one list, one reused tab.
#[tokio::test]
async fn send_and_add_to_qflist_use_one_dock_tab() {
    let (rpc, mut incoming) = start().await;
    exec_lua(
        &rpc,
        r#"btv.qf.send_to_qflist({ { filename = "a.c", lnum = 1, text = "one" } }, { title = "Q" })"#,
    )
    .await;
    let rd = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert!(
        regions(&rd).iter().any(|r| r == "dock_bottom"),
        "the quickfix list opened in the bottom dock"
    );

    exec_lua(
        &rpc,
        r#"btv.qf.add_to_qflist({ { filename = "b.c", lnum = 2, text = "two" } })"#,
    )
    .await;
    let rd2 = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert_eq!(
        region_tab_count(&rd2, "bottom"),
        0,
        "still a single qf tab (a one-tab dock hides its tabline)"
    );
    let n = exec_lua(&rpc, "return #vim.fn.getqflist()").await;
    assert_eq!(
        n.as_i64(),
        Some(2),
        "add_to_qflist appended to the one list"
    );
}

/// `add_to_loclist` appends to the current window's location list (vim's add-to-list
/// semantics) — it does not open a second window.
#[tokio::test]
async fn add_to_loclist_appends_to_the_window_list() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("addll", "txt", "1\n2\n3\n");
    exec_lua(&rpc, "_G.w = btv.win.current()").await;
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.send_to_loclist({{ {{ filename = [[{path}]], lnum = 1, text = "first" }} }}, {{ title = "L" }})"#
        ),
    )
    .await;
    let rd = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert!(
        !regions(&rd).iter().any(|r| r.starts_with("dock_")),
        "the loclist is a split, not a dock tab"
    );
    let before = win_count(&rpc).await;

    // add appends to the same window's loclist (no new window).
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.add_to_loclist({{ {{ filename = [[{path}]], lnum = 2, text = "second" }} }})"#
        ),
    )
    .await;
    redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert_eq!(
        win_count(&rpc).await,
        before,
        "add appended in place — no new window"
    );
    let n = exec_lua(&rpc, "return #vim.fn.getloclist(_G.w)").await;
    assert_eq!(
        n.as_i64(),
        Some(2),
        "add_to_loclist appended to the same window's list"
    );
}

/// Phase 3: with `:set noqfdock`, `btv.qf.send_to_loclist` falls back to the classic
/// vim/telescope behavior — it replaces the current window's location list and opens
/// it in a split (no dock).
#[tokio::test]
async fn send_to_loclist_without_qfdock_replaces_and_splits() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("send_nodoc", "txt", "one\ntwo\nthree\n");
    exec_lua(&rpc, "vim.cmd('set noqfdock')").await;
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.send_to_loclist({{ {{ filename = [[{path}]], lnum = 2, col = 1, text = "hit" }} }}, {{ title = "Results" }})"#
        ),
    )
    .await;
    let rd = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert!(
        !regions(&rd).iter().any(|r| r.starts_with("dock_")),
        "no dock with noqfdock, got {:?}",
        regions(&rd)
    );
    assert_eq!(win_count(&rpc).await, 2, "the loclist opened in a split");
}

/// Phase 2: in dock mode, `:cclose` closes the dock-hosted quickfix list (the
/// bottom dock goes away), mirroring how it closes the split in classic mode.
#[tokio::test]
async fn cclose_closes_the_dock_hosted_list() {
    let (rpc, mut incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vim.fn.setqflist({ { filename = "a.c", lnum = 1, text = "x" } }, " ")"#,
    )
    .await;
    let rd = redraw_after(&rpc, &mut incoming, ":copen<CR>").await;
    assert!(
        regions(&rd).iter().any(|r| r == "dock_bottom"),
        "the list opened in the bottom dock"
    );
    let rd2 = redraw_after(&rpc, &mut incoming, ":cclose<CR>").await;
    assert!(
        !regions(&rd2).iter().any(|r| r == "dock_bottom"),
        ":cclose closed the dock list, got regions {:?}",
        regions(&rd2)
    );
}

/// Phase 2: `:set noqfdock` restores the classic vim/telescope behavior — `:copen`
/// opens a bottom **split** of the current window (no dock), and `<CR>` jumps to the
/// entry.
#[tokio::test]
async fn noqfdock_opens_the_classic_bottom_split() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("qfdock_off", "txt", "one\ntwo\nthree\nfour\n");
    message_after(&rpc, &mut incoming, ":set noqfdock<CR>").await;
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setqflist({{ {{ filename = [[{path}]], lnum = 3, col = 1, text = "x" }} }}, " ")"#
        ),
    )
    .await;

    let rd = redraw_after(&rpc, &mut incoming, ":copen<CR>").await;
    assert!(
        !regions(&rd).iter().any(|r| r.starts_with("dock_")),
        "no dock is opened with noqfdock, got regions {:?}",
        regions(&rd)
    );
    assert_eq!(
        win_count(&rpc).await,
        2,
        "the qf split is a second main-layer window"
    );

    message_after(&rpc, &mut incoming, "<CR>").await;
    assert_eq!(buf_name(&rpc).await, path, "jumped into the entry's file");
    assert_eq!(cursor(&rpc).await.0, 3, "landed on the entry's line");
}

/// Post-unification, the quickfix `<CR>` is an ordinary buffer-local default map (a
/// `FileType qf` autocmd), so it is **rebindable** for the first time: a user can map
/// `<CR>` to something else, or bind the jump to another key, with an ordinary
/// buffer-local map. Here `o` is bound to the jump action and jumps like `<CR>`.
#[tokio::test]
async fn quickfix_enter_is_rebindable() {
    let (rpc, mut incoming) = start().await;
    exec_lua(
        &rpc,
        "btv.autocmd.create('FileType', { pattern = 'qf', callback = function(a)\n\
           btv.keymap.set('n', 'o', btv.qf.actions.jump, { buffer = a.buf })\n\
         end })",
    )
    .await;
    let path = write_temp("qf_rebind", "txt", "one\ntwo\nthree\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setqflist({{ {{ filename = [[{path}]], lnum = 3, col = 1, text = "x" }} }}, " ")"#
        ),
    )
    .await;
    message_after(&rpc, &mut incoming, ":copen<CR>").await;
    message_after(&rpc, &mut incoming, "o").await; // the rebound jump key
    assert_eq!(
        buf_name(&rpc).await,
        path,
        "the rebound `o` jumped to the file"
    );
    assert_eq!(cursor(&rpc).await.0, 3, "landed on the entry's line");
}

#[tokio::test]
async fn cc_and_cnext_navigate_entries() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("qf_nav", "txt", "1\n2\n3\n4\n5\n6\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setqflist({{
                 {{ filename = [[{path}]], lnum = 2, text = "a" }},
                 {{ filename = [[{path}]], lnum = 4, text = "b" }},
               }}, " ")"#
        ),
    )
    .await;
    // :cc 1 jumps to the first entry (line 2); :cnext steps to the second (line 4).
    message_after(&rpc, &mut incoming, ":cc 1<CR>").await;
    assert_eq!(cursor(&rpc).await.0, 2);
    message_after(&rpc, &mut incoming, ":cnext<CR>").await;
    assert_eq!(cursor(&rpc).await.0, 4);
    // :cprev steps back to the first.
    message_after(&rpc, &mut incoming, ":cprev<CR>").await;
    assert_eq!(cursor(&rpc).await.0, 2);
}

#[tokio::test]
async fn a_leading_count_steps_like_the_argument() {
    // `:3cc` is `:cc 3` and `:2cnext` is `:cnext 2`: the number is a count, not a line,
    // so it works from a one-line buffer too.
    let (rpc, mut incoming) = start().await;
    let path = write_temp("qf_lead", "txt", "1\n2\n3\n4\n5\n6\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setqflist({{
                 {{ filename = [[{path}]], lnum = 1, text = "a" }},
                 {{ filename = [[{path}]], lnum = 3, text = "b" }},
                 {{ filename = [[{path}]], lnum = 5, text = "c" }},
                 {{ filename = [[{path}]], lnum = 6, text = "d" }},
               }}, " ")"#
        ),
    )
    .await;
    message_after(&rpc, &mut incoming, ":3cc<CR>").await;
    assert_eq!(cursor(&rpc).await.0, 5, ":3cc jumps to the third entry");
    message_after(&rpc, &mut incoming, ":2cprev<CR>").await;
    assert_eq!(cursor(&rpc).await.0, 1, ":2cprev steps back two");
    message_after(&rpc, &mut incoming, ":2cnext<CR>").await;
    assert_eq!(cursor(&rpc).await.0, 5, ":2cnext steps forward two");
}

#[tokio::test]
async fn cnext_past_the_end_reports_e553() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("qf_e553", "txt", "1\n2\n3\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setqflist({{ {{ filename = [[{path}]], lnum = 2, text = "only" }} }}, " ")"#
        ),
    )
    .await;
    message_after(&rpc, &mut incoming, ":cc<CR>").await; // on the sole entry
    let msg = message_after(&rpc, &mut incoming, ":cnext<CR>").await;
    assert!(
        msg.contains("E553"),
        "past the last item should be E553, got {msg:?}"
    );
}

#[tokio::test]
async fn copen_then_cclose_opens_and_closes_the_window() {
    let (rpc, mut incoming) = start().await;
    // Split-window open/close mechanics — opt out of the dock default.
    exec_lua(&rpc, "vim.cmd('set noqfdock')").await;
    exec_lua(
        &rpc,
        r#"vim.fn.setqflist({ { filename = "a.c", lnum = 1, text = "x" } }, " ")"#,
    )
    .await;
    let before = win_count(&rpc).await;
    message_after(&rpc, &mut incoming, ":copen<CR>").await;
    assert_eq!(win_count(&rpc).await, before + 1, ":copen adds a window");
    message_after(&rpc, &mut incoming, ":cclose<CR>").await;
    assert_eq!(win_count(&rpc).await, before, ":cclose removes it");
}

/// The `btv.qf` location-list nav wrappers (`lopen`/`lclose`/`lnext`/…) drive the
/// `:l*` ex-commands, mirroring the quickfix wrappers but acting on the current
/// window's location list. Here the list is built with `btv.qf.setloclist`, opened
/// and closed entirely through the Lua surface — no `:l*` keystrokes.
#[tokio::test]
async fn btv_qf_loclist_wrappers_open_navigate_and_close() {
    let (rpc, _incoming) = start().await;
    // Split-window open/navigate/close mechanics — opt out of the dock default.
    exec_lua(&rpc, "vim.cmd('set noqfdock')").await;
    exec_lua(
        &rpc,
        r#"btv.qf.setloclist(0, {
             { filename = "a.c", lnum = 10, col = 5, text = "boom" },
             { filename = "b.c", lnum = 3, text = "later" },
           }, " ")"#,
    )
    .await;
    let before = win_count(&rpc).await;
    exec_lua(&rpc, "btv.qf.lopen()").await;
    assert_eq!(
        win_count(&rpc).await,
        before + 1,
        "btv.qf.lopen adds a window"
    );
    // The location-list window is focused; its buffer holds the rendered entries.
    let rendered = lines(&rpc).await;
    assert_eq!(rendered[0], "a.c|10 col 5| boom");
    assert_eq!(rendered[1], "b.c|3| later");
    exec_lua(&rpc, "btv.qf.lclose()").await;
    assert_eq!(win_count(&rpc).await, before, "btv.qf.lclose removes it");
}

#[tokio::test]
async fn quickfix_window_is_nomodifiable() {
    let (rpc, mut incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vim.fn.setqflist({ { filename = "a.c", lnum = 1, text = "x" } }, " ")"#,
    )
    .await;
    message_after(&rpc, &mut incoming, ":copen<CR>").await;
    let before = lines(&rpc).await;
    // An edit attempt (`dd`) is refused with E21, exactly like vim's nomodifiable
    // quickfix buffer — the list is left intact, not silently no-op'd.
    let msg = message_after(&rpc, &mut incoming, "dd").await;
    assert!(
        msg.contains("E21"),
        "an edit should be refused with E21, got {msg:?}"
    );
    assert_eq!(
        lines(&rpc).await,
        before,
        "the quickfix buffer is unchanged"
    );
}

#[tokio::test]
async fn copen_opens_a_small_window_at_the_bottom() {
    // A tall screen makes the size unambiguous: vim's default is ~10 rows, well
    // under half of 40. (The earlier draft split the focused window 50/50 with the
    // new window on *top* — this asserts the botright placement that replaced it.)
    let (rpc, mut incoming) = start_attached(ServerInit::default(), 80, 40).await;
    // This asserts the classic bottom-split geometry, so opt out of the dock default.
    exec_lua(&rpc, "vim.cmd('set noqfdock')").await;
    exec_lua(
        &rpc,
        r#"vim.fn.setqflist({ { filename = "a.c", lnum = 1, text = "x" } }, " ")"#,
    )
    .await;
    message_after(&rpc, &mut incoming, ":copen<CR>").await;
    // The quickfix window is focused (win 0).
    let height = rpc
        .request("nvim_win_get_height", vec![Value::from(0u64)])
        .await
        .ok()
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let row = match rpc
        .request("nvim_win_get_position", vec![Value::from(0u64)])
        .await
    {
        Ok(Value::Array(a)) => a.first().and_then(Value::as_u64).unwrap_or(0),
        _ => 0,
    };
    assert!(
        height <= 12,
        "quickfix window should be small (~10), got {height}"
    );
    assert!(
        row >= 20,
        "quickfix window should sit at the bottom, got top row {row}"
    );
}

// --- Phase 3: :vimgrep (in-process) and :make / :grep (async producers) -----

/// One folded entry string (`#|filename|lnum|col|text`) from the live list, for
/// compact assertions.
async fn first_entry(rpc: &Rpc) -> String {
    exec_lua(
        rpc,
        r#"local q = vim.fn.getqflist()
           if #q == 0 then return "<empty>" end
           local e = q[1]
           return string.format("%d|%s|%d|%d|%s", #q, e.filename or "", e.lnum, e.col, e.text)"#,
    )
    .await
    .as_str()
    .unwrap_or("<not a string>")
    .to_string()
}

/// Poll `getqflist()` until it holds at least `want` entries (an async `:make` /
/// `:grep` fills it off the run loop), returning the final count.
async fn poll_qf_count(rpc: &Rpc, want: i64) -> i64 {
    for _ in 0..200 {
        let n = exec_lua(rpc, "return #vim.fn.getqflist()")
            .await
            .as_i64()
            .unwrap_or(0);
        if n >= want {
            return n;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    exec_lua(rpc, "return #vim.fn.getqflist()")
        .await
        .as_i64()
        .unwrap_or(0)
}

#[tokio::test]
async fn vimgrep_finds_matches_and_jumps() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("vg", "txt", "alpha\nbeta TODO\ngamma\nTODO again\n");
    message_after(&rpc, &mut incoming, &format!(":vimgrep /TODO/ {path}<CR>")).await;
    // Two lines match → two entries; the cursor jumps to the first (line 2, the
    // match starts at byte col 6).
    assert_eq!(first_entry(&rpc).await, format!("2|{path}|2|6|beta TODO"));
    assert_eq!(buf_name(&rpc).await, path, "jumped into the searched file");
    assert_eq!(cursor(&rpc).await, (2, 5), "landed on the first match");
}

#[tokio::test]
async fn vimgrep_expands_percent_to_the_current_file() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("vgpct", "txt", "one\nTODO here\nthree\n");
    // Edit the file, then search it via `%` (vim's current-file token) instead of
    // spelling the path out.
    message_after(&rpc, &mut incoming, &format!(":e {path}<CR>")).await;
    message_after(&rpc, &mut incoming, ":vimgrep /TODO/ %<CR>").await;
    assert_eq!(first_entry(&rpc).await, format!("1|{path}|2|1|TODO here"));
    assert_eq!(
        cursor(&rpc).await.0,
        2,
        "landed on the match in the current file"
    );
}

#[tokio::test]
async fn vimgrep_g_flag_matches_every_occurrence() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("vgg", "txt", "a a a\nb\n");
    // Without /g, one entry per matching line; with /g, one per match.
    message_after(&rpc, &mut incoming, &format!(":vimgrep /a/ {path}<CR>")).await;
    assert_eq!(
        exec_lua(&rpc, "return #vim.fn.getqflist()").await.as_i64(),
        Some(1)
    );
    message_after(&rpc, &mut incoming, &format!(":vimgrep /a/g {path}<CR>")).await;
    assert_eq!(
        exec_lua(&rpc, "return #vim.fn.getqflist()").await.as_i64(),
        Some(3)
    );
}

#[tokio::test]
async fn vimgrepadd_appends_to_the_list() {
    let (rpc, mut incoming) = start().await;
    let a = write_temp("vga", "txt", "x here\n");
    let b = write_temp("vgb", "txt", "x there\n");
    message_after(&rpc, &mut incoming, &format!(":vimgrep /x/ {a}<CR>")).await;
    message_after(&rpc, &mut incoming, &format!(":vimgrepadd /x/ {b}<CR>")).await;
    assert_eq!(
        exec_lua(&rpc, "return #vim.fn.getqflist()").await.as_i64(),
        Some(2),
        ":vimgrepadd keeps the prior entry and adds the new one"
    );
}

#[tokio::test]
async fn vimgrep_glob_argument_fails_loud() {
    let (rpc, mut incoming) = start().await;
    // Globbing isn't supported yet — it must say so, not silently match nothing.
    let msg = message_after(&rpc, &mut incoming, ":vimgrep /x/ *.txt<CR>").await;
    assert!(
        msg.contains("globbing is not yet supported"),
        "a glob arg should fail loud, got {msg:?}"
    );
}

#[tokio::test]
async fn vimgrep_multibyte_delimiter_does_not_panic() {
    // Regression: the delimited-form parser used to scan the argument by *bytes*
    // and then slice `s[1..close]`, which lands mid-character for a multi-byte
    // delimiter (`«…«`) and panicked the editor thread. The parser is now
    // char-aware: a multi-byte delimiter parses cleanly and the match is found.
    let (rpc, mut incoming) = start().await;
    let path = write_temp("vgmb", "txt", "alpha\nx marks it\n");
    message_after(&rpc, &mut incoming, &format!(":vimgrep «x« {path}<CR>")).await;
    // The server is still alive (would have panicked before the fix) and found the
    // single matching line.
    assert_eq!(
        exec_lua(&rpc, "return #vim.fn.getqflist()").await.as_i64(),
        Some(1),
        "multi-byte delimiter parses and matches without panicking"
    );
}

#[tokio::test]
async fn make_runs_the_program_populates_and_jumps() {
    let (rpc, mut incoming) = start().await;
    let src = write_temp("mk", "c", "line1\nline2\nline3\nline4\nline5\n");
    // A makeprg that prints one gcc-style error against the temp file; a clean efm
    // makes the parse unambiguous.
    exec_lua(
        &rpc,
        &format!(
            r#"vim.o.errorformat = "%f:%l:%c:%m"
               vim.o.makeprg = [[printf '%s:3:5:boom\n' '{src}']]"#
        ),
    )
    .await;
    let before = win_count(&rpc).await;
    message_after(&rpc, &mut incoming, ":make<CR>").await;
    // The async job fills the list; assert the parsed entry, the auto-opened
    // window, and the jump to the first error.
    assert_eq!(
        poll_qf_count(&rpc, 1).await,
        1,
        "the job populated the list"
    );
    assert_eq!(first_entry(&rpc).await, format!("1|{src}|3|5|boom"));
    assert!(
        win_count(&rpc).await > before,
        ":make opened the quickfix window"
    );
    assert_eq!(buf_name(&rpc).await, src, "jumped into the error's file");
    assert_eq!(cursor(&rpc).await, (3, 4), "landed on the first error");
}

#[tokio::test]
async fn make_bang_does_not_jump() {
    let (rpc, mut incoming) = start().await;
    let src = write_temp("mkb", "c", "l1\nl2\nl3\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.o.errorformat = "%f:%l:%c:%m"
               vim.o.makeprg = [[printf '%s:2:1: nope\n' '{src}']]"#
        ),
    )
    .await;
    message_after(&rpc, &mut incoming, ":make!<CR>").await;
    assert_eq!(poll_qf_count(&rpc, 1).await, 1);
    // `:make!` still parses + opens, but leaves the cursor where it was (not in src).
    assert_ne!(
        buf_name(&rpc).await,
        src,
        ":make! must not jump to the error"
    );
}

#[tokio::test]
async fn grep_uses_grepprg_and_grepformat() {
    let (rpc, mut incoming) = start().await;
    let src = write_temp("gp", "txt", "one\ntwo\nthree\n");
    // grepprg output is parsed against grepformat (default `%f:%l:%c:%m,%f:%l:%m,…`).
    exec_lua(
        &rpc,
        &format!(r#"vim.o.grepprg = [[printf '%s:2:found\n' '{src}']]"#),
    )
    .await;
    message_after(&rpc, &mut incoming, ":grep<CR>").await;
    assert_eq!(poll_qf_count(&rpc, 1).await, 1, ":grep filled the list");
    assert_eq!(first_entry(&rpc).await, format!("1|{src}|2|0|found"));
    assert_eq!(cursor(&rpc).await.0, 2, ":grep jumped to the match");
}

// --- Phase 4: list stack, location lists, btv.qf / diagnostics ---------------

/// Poll the current window's location list until it holds at least `want`
/// entries, returning the final count (an async `:lmake`/`:lgrep` fills it off
/// the run loop).
async fn poll_loclist_count(rpc: &Rpc, want: i64) -> i64 {
    for _ in 0..200 {
        let n = exec_lua(rpc, "return #vim.fn.getloclist(0)")
            .await
            .as_i64()
            .unwrap_or(0);
        if n >= want {
            return n;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    exec_lua(rpc, "return #vim.fn.getloclist(0)")
        .await
        .as_i64()
        .unwrap_or(0)
}

#[tokio::test]
async fn setloclist_getloclist_round_trip_is_window_scoped() {
    let (rpc, mut incoming) = start().await;
    // Two windows hold independent location lists. The split is a real ex-command
    // between chunks (so the two window ids actually differ — `vim.cmd` is deferred
    // within a chunk); explicit window ids make each `setloclist` window-scoped.
    exec_lua(
        &rpc,
        r#"_G.qf_a = vim.api.nvim_get_current_win()
           vim.fn.setloclist(_G.qf_a, { { filename = "a.rs", lnum = 1, text = "A" } })"#,
    )
    .await;
    message_after(&rpc, &mut incoming, ":vsplit<CR>").await;
    exec_lua(
        &rpc,
        r#"_G.qf_b = vim.api.nvim_get_current_win()
           vim.fn.setloclist(_G.qf_b, {
             { filename = "b.rs", lnum = 2, text = "B1" },
             { filename = "b.rs", lnum = 3, text = "B2" },
           })"#,
    )
    .await;
    let got = exec_lua(
        &rpc,
        r#"local la, lb = vim.fn.getloclist(_G.qf_a), vim.fn.getloclist(_G.qf_b)
           return string.format("%d|%d|%s|%s|%s", _G.qf_a ~= _G.qf_b and 1 or 0, #la, #lb, la[1].text, lb[1].text)"#,
    )
    .await;
    assert_eq!(got.as_str(), Some("1|1|2|A|B1"));
}

/// A huge `:cnewer` count clamps to the newest list rather than overflowing the
/// stack-pointer arithmetic (a debug-build panic).
#[tokio::test]
async fn cnewer_with_a_huge_count_clamps_to_the_newest_list() {
    let (rpc, mut incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vim.fn.setqflist({ { filename = "a", lnum = 1, text = "list1" } }, " ")
           vim.fn.setqflist({ { filename = "b", lnum = 2, text = "list2" } }, " ")"#,
    )
    .await;
    // Already on the newest (second) list: the step overflowed `cur + count`.
    let msg = message_after(&rpc, &mut incoming, ":cnewer 18446744073709551615<CR>").await;
    assert!(msg.contains("E381"), "expected E381, got {msg:?}");
    let cur = exec_lua(&rpc, "return vim.fn.getqflist()[1].text").await;
    assert_eq!(cur.as_str(), Some("list2"));
}

#[tokio::test]
async fn colder_and_cnewer_walk_the_quickfix_stack() {
    let (rpc, mut incoming) = start().await;
    // Two fresh `setqflist(_, " ")` calls push two lists onto the stack.
    exec_lua(
        &rpc,
        r#"vim.fn.setqflist({ { filename = "a", lnum = 1, text = "list1" } }, " ")
           vim.fn.setqflist({ { filename = "b", lnum = 2, text = "list2" } }, " ")"#,
    )
    .await;
    // The current list is the newest (list2); :colder restores the previous one.
    let cur = exec_lua(&rpc, "return vim.fn.getqflist()[1].text").await;
    assert_eq!(cur.as_str(), Some("list2"));
    message_after(&rpc, &mut incoming, ":colder<CR>").await;
    let older = exec_lua(&rpc, "return vim.fn.getqflist()[1].text").await;
    assert_eq!(
        older.as_str(),
        Some("list1"),
        ":colder restored the older list"
    );
    message_after(&rpc, &mut incoming, ":cnewer<CR>").await;
    let newer = exec_lua(&rpc, "return vim.fn.getqflist()[1].text").await;
    assert_eq!(
        newer.as_str(),
        Some("list2"),
        ":cnewer returned to the newer list"
    );
    // Stepping past the bottom of the stack reports E380.
    message_after(&rpc, &mut incoming, ":colder<CR>").await;
    let msg = message_after(&rpc, &mut incoming, ":colder<CR>").await;
    assert!(
        msg.contains("E380"),
        "past the bottom should be E380, got {msg:?}"
    );
}

#[tokio::test]
async fn setqflist_replace_action_swaps_the_current_list() {
    let (rpc, _incoming) = start().await;
    // `" "` makes the list, `"r"` replaces its items in place (no new stack entry).
    let got = set_then_read(
        &rpc,
        r#"vim.fn.setqflist({ { filename = "a", lnum = 1, text = "before" } }, " ")
           vim.fn.setqflist({ { filename = "b", lnum = 2, text = "after" } }, "r")"#,
        r#"local q = vim.fn.getqflist()
           return string.format("%d|%s", #q, q[1].text)"#,
    )
    .await;
    assert_eq!(got, "1|after");
}

#[tokio::test]
async fn lvimgrep_populates_the_window_loclist() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("lvg", "txt", "alpha\nbeta TODO\ngamma\nTODO again\n");
    message_after(&rpc, &mut incoming, &format!(":lvimgrep /TODO/ {path}<CR>")).await;
    // The matches land in the *location* list (not the quickfix list), and the
    // cursor jumps to the first match.
    let got = exec_lua(
        &rpc,
        r#"local l, q = vim.fn.getloclist(0), vim.fn.getqflist()
           return string.format("%d|%d|%s", #l, #q, l[1] and l[1].text or "")"#,
    )
    .await;
    assert_eq!(got.as_str(), Some("2|0|beta TODO"));
    assert_eq!(buf_name(&rpc).await, path, "jumped into the searched file");
    assert_eq!(cursor(&rpc).await, (2, 5), "landed on the first match");
}

#[tokio::test]
async fn lopen_shows_the_loclist_and_enter_jumps() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("ll_jump", "txt", "one\ntwo\nthree\nfour\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setloclist(0, {{ {{ filename = [[{path}]], lnum = 3, col = 1, text = "here" }} }})"#
        ),
    )
    .await;
    let before = win_count(&rpc).await;
    message_after(&rpc, &mut incoming, ":lopen<CR>").await;
    assert_eq!(win_count(&rpc).await, before + 1, ":lopen adds a window");
    // The display buffer is read-only, like the quickfix window.
    let edit_msg = message_after(&rpc, &mut incoming, "dd").await;
    assert!(
        edit_msg.contains("E21"),
        "loclist window is nomodifiable, got {edit_msg:?}"
    );
    // <CR> on the entry jumps into the owner window's file at line 3.
    message_after(&rpc, &mut incoming, "<CR>").await;
    assert_eq!(buf_name(&rpc).await, path, "landed in the entry's file");
    assert_eq!(cursor(&rpc).await.0, 3, "landed on the entry's line");
}

#[tokio::test]
async fn lmake_populates_the_loclist_not_the_quickfix_list() {
    let (rpc, mut incoming) = start().await;
    let src = write_temp("lmk", "c", "l1\nl2\nl3\nl4\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.o.errorformat = "%f:%l:%c:%m"
               vim.o.makeprg = [[printf '%s:2:3:oops\n' '{src}']]"#
        ),
    )
    .await;
    message_after(&rpc, &mut incoming, ":lmake<CR>").await;
    assert_eq!(
        poll_loclist_count(&rpc, 1).await,
        1,
        ":lmake filled the loclist"
    );
    // The quickfix list stays empty — :lmake is loclist-scoped.
    let q = exec_lua(&rpc, "return #vim.fn.getqflist()").await;
    assert_eq!(
        q.as_i64(),
        Some(0),
        ":lmake must not touch the quickfix list"
    );
    assert_eq!(
        buf_name(&rpc).await,
        src,
        ":lmake jumped into the error's file"
    );
    // Column 3 is past the end of `l2`; a Normal-mode landing clamps onto its last
    // char, as vim's does.
    assert_eq!(cursor(&rpc).await, (2, 1), "landed on the first error");
}

#[tokio::test]
async fn diagnostic_setloclist_fills_a_navigable_loclist() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("diag_ll", "txt", "aa\nbb\ncc\ndd\n");
    // Open the file (so the buffer has a name to resolve), inject diagnostics for
    // it, then turn them into a location list via the diagnostics surface.
    message_after(&rpc, &mut incoming, &format!(":e {path}<CR>")).await;
    exec_lua(
        &rpc,
        r#"local b = vim.api.nvim_get_current_buf()
           btv._set_diagnostics(b, {
             { lnum = 2, col = 0, message = "boom", severity = 1 },
           })
           btv.diagnostic.setloclist({ open = false })"#,
    )
    .await;
    // 0-based diagnostic line 2 becomes 1-based loclist line 3.
    let got = exec_lua(
        &rpc,
        r#"local l = vim.fn.getloclist(0)
           return string.format("%d|%d|%s|%s", #l, l[1] and l[1].lnum or 0, l[1] and l[1].type or "", l[1] and l[1].text or "")"#,
    )
    .await;
    assert_eq!(got.as_str(), Some("1|3|E|boom"));
    // It is navigable: :ll jumps to the diagnostic's line (the entry is addressed
    // by buffer number, resolved to the file at jump time).
    message_after(&rpc, &mut incoming, ":ll<CR>").await;
    assert_eq!(
        buf_name(&rpc).await,
        path,
        ":ll stayed in the diagnostic's file"
    );
    assert_eq!(cursor(&rpc).await.0, 3, ":ll jumped to the diagnostic line");
}

#[tokio::test]
async fn cnfile_and_cpfile_step_by_file() {
    let (rpc, mut incoming) = start().await;
    let a = write_temp("nf_a", "txt", "1\n2\n3\n4\n5\n");
    let b = write_temp("nf_b", "txt", "1\n2\n3\n4\n5\n6\n7\n");
    // Two entries in file A, two in file B (in list order).
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setqflist({{
                 {{ filename = [[{a}]], lnum = 2, text = "a1" }},
                 {{ filename = [[{a}]], lnum = 4, text = "a2" }},
                 {{ filename = [[{b}]], lnum = 3, text = "b1" }},
                 {{ filename = [[{b}]], lnum = 6, text = "b2" }},
               }}, " ")"#
        ),
    )
    .await;
    message_after(&rpc, &mut incoming, ":cfirst<CR>").await; // file A, line 2
    assert_eq!(buf_name(&rpc).await, a);
    // :cnfile jumps to the *first* error in the next file (B, line 3).
    message_after(&rpc, &mut incoming, ":cnfile<CR>").await;
    assert_eq!(buf_name(&rpc).await, b, ":cnfile crossed to the next file");
    assert_eq!(cursor(&rpc).await.0, 3, ":cnfile landed on B's first error");
    // :cpfile jumps back to the *last* error in the previous file (A, line 4).
    message_after(&rpc, &mut incoming, ":cpfile<CR>").await;
    assert_eq!(
        buf_name(&rpc).await,
        a,
        ":cpfile crossed back to the previous file"
    );
    assert_eq!(cursor(&rpc).await.0, 4, ":cpfile landed on A's last error");
    // Past the last file → E553.
    message_after(&rpc, &mut incoming, ":cnfile<CR>").await; // to B
    let msg = message_after(&rpc, &mut incoming, ":cnfile<CR>").await; // past the end
    assert!(
        msg.contains("E553"),
        "past the last file should be E553, got {msg:?}"
    );
}

#[tokio::test]
async fn closing_a_loclist_owner_closes_its_loclist_window() {
    let (rpc, mut incoming) = start().await;
    // Split-window owner/loclist lifecycle — opt out of the dock default.
    exec_lua(&rpc, "vim.cmd('set noqfdock')").await;
    // A second code window first, so closing the owner doesn't hit the last-window
    // guard (which would force the loclist window to stay).
    message_after(&rpc, &mut incoming, ":split<CR>").await;
    let after_split = win_count(&rpc).await; // 2 code windows
    let owner = exec_lua(
        &rpc,
        r#"local w = vim.api.nvim_get_current_win()
           vim.fn.setloclist(w, { { filename = "a.rs", lnum = 1, text = "x" } })
           return w"#,
    )
    .await
    .as_u64()
    .expect("owner window id");
    message_after(&rpc, &mut incoming, ":lopen<CR>").await;
    assert_eq!(
        win_count(&rpc).await,
        after_split + 1,
        ":lopen added the loclist window"
    );
    // Close the owner; its loclist window must close with it.
    rpc.request(
        "nvim_win_close",
        vec![Value::from(owner), Value::from(true)],
    )
    .await
    .expect("nvim_win_close");
    assert_eq!(
        win_count(&rpc).await,
        after_split - 1,
        "closing the owner closed both it and its loclist window"
    );
}

/// Whether any window in `map` paints highlight `group` across the row whose text
/// contains `needle`. Scans every window's parallel `lines`/`highlights` arrays
/// (the loclist is a dock/split window, not necessarily `windows[0]`).
fn row_has_group(map: &[(Value, Value)], needle: &str, group: &str) -> bool {
    let Some(Value::Array(windows)) = map_get(map, "windows") else {
        return false;
    };
    for win in windows {
        let Value::Map(win) = win else { continue };
        let (Some(lines), Some(hls)) = (
            map_get(win, "lines").and_then(Value::as_array),
            map_get(win, "highlights").and_then(Value::as_array),
        ) else {
            continue;
        };
        for (i, line) in lines.iter().enumerate() {
            if !line.as_str().is_some_and(|l| l.contains(needle)) {
                continue;
            }
            let hit = hls.get(i).and_then(Value::as_array).is_some_and(|spans| {
                spans.iter().any(|s| {
                    s.as_array().and_then(|s| s.get(2)).and_then(Value::as_str) == Some(group)
                })
            });
            if hit {
                return true;
            }
        }
    }
    false
}

#[tokio::test]
async fn lspdiagnostics_colors_loclist_rows_by_severity() {
    let (rpc, mut incoming) = start().await;
    // Wide enough that a row's message survives past the absolute temp path: the
    // redraw ships a `nowrap` row only as far as the window can show it.
    rpc.request(
        "btv_ui_try_resize",
        vec![Value::from(400u64), Value::from(24u64)],
    )
    .await
    .expect("resize");
    let path = write_temp("diag_color", "txt", "aa\nbb\ncc\ndd\n");
    message_after(&rpc, &mut incoming, &format!(":e {path}<CR>")).await;
    // One diagnostic of each severity, on ascending lines so the loclist (sorted by
    // position) renders them error→warn→info→hint and each message is unique.
    // `vim.diagnostic.set` pushes into the server's render store, which is what the
    // `:LspDiagnostics` (location-list) path reads.
    exec_lua(
        &rpc,
        r#"vim.diagnostic.set(1, 0, {
             { lnum = 0, col = 0, message = "an error here",   severity = 1 },
             { lnum = 1, col = 0, message = "a warning here",  severity = 2 },
             { lnum = 2, col = 0, message = "some info here",  severity = 3 },
             { lnum = 3, col = 0, message = "a hint here",     severity = 4 },
           })"#,
    )
    .await;

    let map = redraw_after(&rpc, &mut incoming, ":LspDiagnostics<CR>").await;

    assert!(
        row_has_group(&map, "an error here", "DiagnosticError"),
        "the error row should be painted DiagnosticError"
    );
    assert!(
        row_has_group(&map, "a warning here", "DiagnosticWarn"),
        "the warning row should be painted DiagnosticWarn"
    );
    assert!(
        row_has_group(&map, "some info here", "DiagnosticInfo"),
        "the info row should be painted DiagnosticInfo"
    );
    assert!(
        row_has_group(&map, "a hint here", "DiagnosticHint"),
        "the hint row should be painted DiagnosticHint"
    );
    // Severity colors are exclusive: an error row must not also carry the warn group.
    assert!(
        !row_has_group(&map, "an error here", "DiagnosticWarn"),
        "the error row must not be painted with the warning color"
    );
}

// --- named lists (window-independent, addressed by name) -------------------
//
// End-to-end coverage for the direct named-list surface: `btv.qf.list(name, items)`
// populates a window-independent list, `btv.qf.show(name)` opens/focuses its own
// bottom-dock tab, `btv.qf.drop(name)` removes it. These prove the Lua -> op -> core
// path (renders in its own tab, never touches the quickfix, jumps into the main
// layer, drops cleanly). The comprehensive matrix — survives a window close, several
// named lists side by side, mouse — lands in Phase 6.

/// Poll the focused window's first rendered line until it equals `want` (a named
/// `show` queues an op the server drains a tick or two later).
async fn poll_first_line(rpc: &Rpc, want: &str) -> bool {
    for _ in 0..200 {
        if lines(rpc).await.first().map(String::as_str) == Some(want) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    false
}

#[tokio::test]
async fn named_list_shows_in_its_own_tab_without_touching_the_quickfix() {
    let (rpc, _incoming) = start().await;
    let path = write_temp("named_show", "txt", "one\ntwo\nthree\nfour\n");
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.list("panel",
                 {{ {{ filename = [[{path}]], lnum = 2, col = 1, text = "hit" }} }},
                 {{ title = "Panel" }})
               btv.qf.show("panel")"#
        ),
    )
    .await;
    // The named list renders its entry in the focused (dock) window...
    assert!(
        poll_first_line(&rpc, &format!("{path}|2 col 1| hit")).await,
        "named list should render its entry, got {:?}",
        lines(&rpc).await.first()
    );
    // ...and it did NOT populate the global quickfix list (the whole point: no
    // collision with `:grep` / `:make` / another named list).
    let qf = exec_lua(&rpc, "return #vim.fn.getqflist()").await.as_u64();
    assert_eq!(qf, Some(0), "a named list must not write the quickfix list");
}

#[tokio::test]
async fn named_list_enter_jumps_into_the_main_layer() {
    let (rpc, mut incoming) = start().await;
    let path = write_temp("named_jump", "txt", "one\ntwo\nthree\nfour\n");
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.list("p",
                 {{ {{ filename = [[{path}]], lnum = 3, col = 1, text = "here" }} }})
               btv.qf.show("p")"#
        ),
    )
    .await;
    assert!(
        poll_first_line(&rpc, &format!("{path}|3 col 1| here")).await,
        "named list should render, got {:?}",
        lines(&rpc).await.first()
    );
    let wins_before = win_count(&rpc).await;
    // <CR> from the dock-hosted named display jumps into the main editing layer.
    message_after(&rpc, &mut incoming, "<CR>").await;
    assert_eq!(buf_name(&rpc).await, path, "jumped into the entry's file");
    assert_eq!(cursor(&rpc).await.0, 3, "landed on the entry's line");
    assert_eq!(
        win_count(&rpc).await,
        wins_before,
        "the jump reused a main window — it did not split the dock"
    );
}

#[tokio::test]
async fn named_list_drop_closes_its_tab_and_forgets_it() {
    let (rpc, _incoming) = start().await;
    let path = write_temp("named_drop", "txt", "x\n");
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.list("d",
                 {{ {{ filename = [[{path}]], lnum = 1, text = "z" }} }})
               btv.qf.show("d")"#
        ),
    )
    .await;
    assert!(
        poll_first_line(&rpc, &format!("{path}|1| z")).await,
        "named list should show before drop"
    );
    assert_eq!(
        win_count(&rpc).await,
        2,
        "main window + the named-list dock tab"
    );
    exec_lua(&rpc, r#"btv.qf.drop("d")"#).await;
    // The op-drained drop closes the dock tab (back to one window).
    for _ in 0..200 {
        if win_count(&rpc).await == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        win_count(&rpc).await,
        1,
        "drop closed the named list's dock tab"
    );
    // The core list was forgotten too: re-showing the same name yields a fresh,
    // EMPTY list (the dropped entry's items are gone, not retained).
    exec_lua(&rpc, r#"btv.qf.show("d")"#).await;
    for _ in 0..200 {
        if win_count(&rpc).await == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let rendered = lines(&rpc).await;
    assert_eq!(
        rendered,
        vec![String::new()],
        "a re-shown dropped list is empty — drop forgot its contents"
    );
}

#[tokio::test]
async fn named_list_survives_closing_the_window_it_was_shown_from() {
    let (rpc, _incoming) = start().await;
    let path = write_temp("named_survive", "txt", "a\nb\nc\nd\n");
    // Split into a second main window (separate chunk, so the window mirror is
    // refreshed before the next chunk reads it).
    exec_lua(&rpc, r#"vim.cmd("split")"#).await;
    // From the new (focused) window, populate + show the named list, remembering the
    // window it was shown from. A location list would be *owned* by this window.
    exec_lua(
        &rpc,
        &format!(
            r#"_G.from = btv.win.current()
               btv.qf.list("s", {{ {{ filename = [[{path}]], lnum = 2, text = "kept" }} }}, {{ title = "S" }})
               btv.qf.show("s")"#
        ),
    )
    .await;
    assert!(
        poll_first_line(&rpc, &format!("{path}|2| kept")).await,
        "named list shown first, got {:?}",
        lines(&rpc).await.first()
    );
    // Close the window the list was shown from, then re-show by name. A loclist would
    // have died with its owner window; the named list lives on the editor, so it
    // survives and re-renders its entry.
    //
    // The focus move is its own chunk: `btv.win.set_current` queues a window op, which
    // drains in its own bucket, while `vim.cmd`/`btv.qf.show` share the program-ordered
    // queue — so the `close` below has to be told which window it means by a chunk that
    // has already landed.
    exec_lua(&rpc, "btv.win.set_current(_G.from)").await;
    exec_lua(
        &rpc,
        r#"vim.cmd("close")
           btv.qf.show("s")"#,
    )
    .await;
    assert!(
        poll_first_line(&rpc, &format!("{path}|2| kept")).await,
        "named list survived the originating window's close and re-renders, got {:?}",
        lines(&rpc).await.first()
    );
}

#[tokio::test]
async fn two_named_lists_coexist_as_separate_tabs() {
    let (rpc, mut incoming) = start().await;
    let pa = write_temp("named_a", "txt", "a\n");
    let pb = write_temp("named_b", "txt", "b\n");
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.list("a", {{ {{ filename = [[{pa}]], lnum = 1, text = "AAA" }} }}, {{ title = "A" }})
               btv.qf.show("a")"#
        ),
    )
    .await;
    assert!(
        poll_first_line(&rpc, &format!("{pa}|1| AAA")).await,
        "list a shown"
    );
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.list("b", {{ {{ filename = [[{pb}]], lnum = 1, text = "BBB" }} }}, {{ title = "B" }})
               btv.qf.show("b")"#
        ),
    )
    .await;
    assert!(
        poll_first_line(&rpc, &format!("{pb}|1| BBB")).await,
        "list b shown"
    );
    // The bottom dock now hosts two independent named-list tabs side by side.
    let rd = redraw_after(&rpc, &mut incoming, "<Esc>").await;
    assert_eq!(
        region_tab_count(&rd, "bottom"),
        2,
        "two named lists are two dock tabs"
    );
    // Re-showing "a" focuses its tab and still renders A — b did not overwrite it.
    exec_lua(&rpc, r#"btv.qf.show("a")"#).await;
    assert!(
        poll_first_line(&rpc, &format!("{pa}|1| AAA")).await,
        "list a is intact and independent of b, got {:?}",
        lines(&rpc).await.first()
    );
    // Neither named list touched the global quickfix list.
    let qf = exec_lua(&rpc, "return #vim.fn.getqflist()").await.as_u64();
    assert_eq!(qf, Some(0), "named lists never write the quickfix list");
}

#[tokio::test]
async fn named_list_repaints_an_open_tab_in_place() {
    let (rpc, _incoming) = start().await;
    let path = write_temp("named_repaint", "txt", "a\nb\nc\n");
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.list("r", {{ {{ filename = [[{path}]], lnum = 1, text = "first" }} }})
               btv.qf.show("r")"#
        ),
    )
    .await;
    assert!(
        poll_first_line(&rpc, &format!("{path}|1| first")).await,
        "first render"
    );
    // Re-list the same name while its tab is open (no show): the open tab repaints in
    // place to the new items (action "r" rewrites the current list and re-renders).
    exec_lua(
        &rpc,
        &format!(
            r#"btv.qf.list("r", {{ {{ filename = [[{path}]], lnum = 3, text = "second" }} }})"#
        ),
    )
    .await;
    assert!(
        poll_first_line(&rpc, &format!("{path}|3| second")).await,
        "the open tab repainted in place to the new items, got {:?}",
        lines(&rpc).await.first()
    );
}

/// A list write and the command that shows it, queued from the SAME Lua chunk, run
/// in **program order**: `setloclist(0, …)` lands on the window that asked for it,
/// and the `vim.cmd("lopen")` that follows shows those entries.
///
/// The queued effects used to drain by bucket, with `vim.cmd` far ahead of the list
/// writes — so `:lopen` opened an empty display first, focus moved into it, and the
/// list write (`winnr` 0 = *current* window) then landed on the display window
/// itself. The owner lost its list, the display showed nothing, and `:ll`/`:lnext`
/// from the owner answered `E42: No Errors`.
#[tokio::test]
async fn a_list_write_precedes_the_command_that_opens_it() {
    let (rpc, _incoming) = start().await;
    let path = write_temp("ll_order", "c", "one\ntwo\nthree\nfour\n");
    exec_lua(
        &rpc,
        &format!(
            r#"vim.fn.setloclist(0, {{ {{ filename = [[{path}]], lnum = 2, col = 1, text = "note" }} }},
                                 " ", {{ title = "Notes" }})
               vim.cmd("lopen")"#
        ),
    )
    .await;
    assert!(
        poll_first_line(&rpc, &format!("{path}|2 col 1| note")).await,
        ":lopen showed the list written just before it, got {:?}",
        lines(&rpc).await.first()
    );
    // …and the list belongs to the window that wrote it: closing the display hands
    // focus back to an owner that can still navigate it.
    exec_lua(&rpc, r#"vim.cmd("lclose")"#).await;
    let owned = exec_lua(&rpc, "return #vim.fn.getloclist(0)")
        .await
        .as_u64();
    assert_eq!(owned, Some(1), "the owner window kept its location list");
    exec_lua(&rpc, r#"vim.cmd("ll 1")"#).await;
    assert_eq!(cursor(&rpc).await.0, 2, ":ll 1 jumped to the entry");
}

/// An out-of-range `bufnr` / `nr` (beyond i32) is a caller error that fails loud —
/// never silently wrapped onto some other buffer (2^32 + 1 used to land on buffer 1).
#[tokio::test]
async fn an_out_of_range_bufnr_or_nr_fails_loud() {
    let (rpc, _incoming) = start().await;
    let got = exec_lua(
        &rpc,
        "local ok1, e1 = pcall(vim.fn.setqflist, { { bufnr = 4294967297, lnum = 1, text = 'x' } })\n\
         local ok2, e2 = pcall(vim.fn.setqflist, { { filename = 'a', lnum = 1, nr = 4294967297 } })\n\
         return tostring(ok1) .. '|' .. tostring(tostring(e1):match('bufnr')) .. '|' .. tostring(ok2) .. '|' .. tostring(tostring(e2):match('nr'))",
    )
    .await;
    assert_eq!(got.as_str(), Some("false|bufnr|false|nr"), "got {got:?}");
}
