//! Behavior tests for window equalization — `<C-w>=` (`'equalize'`) and the
//! `'equalalways'` auto-balance on split / close — driven black-box over RPC,
//! exactly like `tabs.rs` / `dock.rs`.
//!
//! The interesting case is a *nested, lopsided* layout: a window split, then one
//! of its halves split again, so the tree is `A | (C | B)`. With even per-split
//! weights the outer split stays 50/50 and `A` ends as wide as the whole `C | B`
//! column — the latent `<C-w>=` bug. Equalizing by leaf-count weight (and doing
//! it automatically under `'equalalways'`) gives three equal columns instead.

use bemtvi_rpc::{Incoming, Rpc};
use bemtvi_server::ServerInit;
use bemtvi_test_harness::{exec_lua, feed, start_attached};
use rmpv::Value;
use tokio::sync::mpsc::UnboundedReceiver;

/// Start an 80×24 server on its own thread and return a connected client.
async fn start() -> (Rpc, UnboundedReceiver<Incoming>) {
    start_attached(ServerInit::default(), 80, 24).await
}

async fn req(rpc: &Rpc, method: &str, args: Vec<Value>) -> Value {
    rpc.request(method, args).await.expect(method)
}

/// The open window handles (`nvim_list_wins`, layout order).
async fn win_handles(rpc: &Rpc) -> Vec<u64> {
    match req(rpc, "nvim_list_wins", vec![]).await {
        Value::Array(a) => a.iter().map(|x| x.as_u64().expect("u64 handle")).collect(),
        v => panic!("expected an array of window handles, got {v:?}"),
    }
}

/// The cell width of each open window, in `nvim_list_wins` order.
async fn win_widths(rpc: &Rpc) -> Vec<u64> {
    let mut out = Vec::new();
    for w in win_handles(rpc).await {
        let v = req(rpc, "nvim_win_get_width", vec![Value::from(w)]).await;
        out.push(v.as_u64().expect("u64 width"));
    }
    out
}

/// The cell height (text rows) of each open window, in `nvim_list_wins` order.
async fn win_heights(rpc: &Rpc) -> Vec<u64> {
    let mut out = Vec::new();
    for w in win_handles(rpc).await {
        let v = req(rpc, "nvim_win_get_height", vec![Value::from(w)]).await;
        out.push(v.as_u64().expect("u64 height"));
    }
    out
}

/// Spread (max − min) of a size set — small once windows are equalized (a couple
/// cells of rounding/border slop is unavoidable in a nested tree, as in vim),
/// large while lopsided.
fn spread(sizes: &[u64]) -> u64 {
    let max = sizes.iter().copied().max().unwrap_or(0);
    let min = sizes.iter().copied().min().unwrap_or(0);
    max - min
}

/// Build the lopsided `A | (C | B)` three-column layout: vsplit, move into the
/// right half, vsplit again. The caller controls `'equalalways'` beforehand.
async fn build_nested_vsplits(rpc: &Rpc) {
    feed(rpc, "<C-w>v"); // A | B, focus the new left window A
    feed(rpc, "<C-w>l"); // move focus into the right window B
    feed(rpc, "<C-w>v"); // B becomes C | B → tree is A | (C | B)
                         // Barrier so every queued split has converged before we measure.
    let _ = req(rpc, "nvim_get_mode", vec![]).await;
}

#[tokio::test]
async fn set_current_focuses_the_requested_window() {
    let (rpc, _incoming) = start().await;
    feed(&rpc, "<C-w>v"); // two windows
    let wins = win_handles(&rpc).await;
    assert_eq!(wins.len(), 2, "a split yields two windows");
    let cur = req(&rpc, "nvim_get_current_win", vec![])
        .await
        .as_u64()
        .expect("current win id");
    let other = *wins
        .iter()
        .find(|&&w| w != cur)
        .expect("an unfocused window");

    // The new public focus API moves the current window to `other`.
    exec_lua(&rpc, &format!("btv.win.set_current({other})")).await;
    let now = req(&rpc, "nvim_get_current_win", vec![])
        .await
        .as_u64()
        .expect("current win id");
    assert_eq!(
        now, other,
        "btv.win.set_current focuses the requested window"
    );
}

#[tokio::test]
async fn equalize_balances_a_nested_lopsided_layout() {
    let (rpc, _incoming) = start().await;

    // Build the layout WITHOUT auto-equalize so the lopsidedness is observable.
    feed(&rpc, ":set noequalalways<CR>");
    build_nested_vsplits(&rpc).await;

    // Before `<C-w>=`: A keeps ~half the screen, C and B share the other half —
    // a clearly uneven three-column layout.
    let before = win_widths(&rpc).await;
    assert_eq!(before.len(), 3, "three tiled windows");
    assert!(
        spread(&before) >= 10,
        "the nested split is lopsided before equalizing: {before:?}"
    );

    // `<C-w>=` weights each split by its leaf count, so all three columns come
    // out within a cell of each other.
    feed(&rpc, "<C-w>=");
    let after = win_widths(&rpc).await;
    assert!(
        spread(&after) <= 2,
        "`<C-w>=` equalizes the nested layout to even columns: {after:?}"
    );
}

#[tokio::test]
async fn equalalways_on_balances_each_split_automatically() {
    let (rpc, _incoming) = start().await;

    // Default `'equalalways'` is on, so building the same nested layout never
    // goes lopsided — every split re-equalizes the whole tree.
    build_nested_vsplits(&rpc).await;

    let widths = win_widths(&rpc).await;
    assert_eq!(widths.len(), 3, "three tiled windows");
    assert!(
        spread(&widths) <= 2,
        "'equalalways' keeps the nested splits even: {widths:?}"
    );
}

#[tokio::test]
async fn equalalways_off_leaves_each_split_lopsided() {
    let (rpc, _incoming) = start().await;

    // The option actually gates the behavior: with it off the nested layout
    // stays uneven until an explicit `<C-w>=`.
    feed(&rpc, ":set noequalalways<CR>");
    build_nested_vsplits(&rpc).await;

    let widths = win_widths(&rpc).await;
    assert!(
        spread(&widths) >= 10,
        "'noequalalways' keeps the classic carve-from-one-neighbor sizing: {widths:?}"
    );
}

#[tokio::test]
async fn equalalways_rebalances_on_window_close() {
    let (rpc, _incoming) = start().await;

    // Nested `A | (C | B)`, auto-equalized to three even columns; focus lands on
    // the middle window C (the inner split's new left half).
    build_nested_vsplits(&rpc).await;
    assert_eq!(win_widths(&rpc).await.len(), 3);

    // Closing C collapses the inner split, so B would inherit the *whole* right
    // two-thirds (a ~27 | ~52 layout) without rebalancing. 'equalalways' instead
    // re-equalizes, leaving A and B as even halves.
    feed(&rpc, "<C-w>c");
    let after = win_widths(&rpc).await;
    assert_eq!(after.len(), 2, "one window closed");
    assert!(
        spread(&after) <= 1,
        "'equalalways' re-equalizes the survivors after a close: {after:?}"
    );
}

#[tokio::test]
async fn equalize_balances_nested_horizontal_splits() {
    let (rpc, _incoming) = start().await;

    // The same fix in the other axis: A / (C / B) stacked rows. `<C-w>s` is a
    // horizontal split; `<C-w>j` moves into the lower window.
    feed(&rpc, ":set noequalalways<CR>");
    feed(&rpc, "<C-w>s");
    feed(&rpc, "<C-w>j");
    feed(&rpc, "<C-w>s");
    let _ = req(&rpc, "nvim_get_mode", vec![]).await;

    let before = win_heights(&rpc).await;
    assert_eq!(before.len(), 3, "three stacked windows");
    assert!(
        spread(&before) >= 5,
        "the nested horizontal split is lopsided before equalizing: {before:?}"
    );

    feed(&rpc, "<C-w>=");
    let after = win_heights(&rpc).await;
    assert!(
        spread(&after) <= 1,
        "`<C-w>=` equalizes stacked rows by leaf count too: {after:?}"
    );
}

/// Closing the last *tiled* window by id while a **float** holds focus closes
/// the floats and keeps the tiled window (neovim's rule) — and must re-point
/// focus at the survivor. It used to leave `windows.current` dangling on the
/// freed float id, poisoning every later current-window lookup.
#[tokio::test]
async fn closing_last_tiled_window_with_focused_float_refocuses_the_survivor() {
    let (rpc, _incoming) = start().await;
    let tiled = req(&rpc, "nvim_get_current_win", vec![])
        .await
        .as_u64()
        .expect("current win handle");
    // Open a float and give it focus (`enter = true`).
    let config = Value::Map(vec![
        (Value::from("relative"), Value::from("editor")),
        (Value::from("row"), Value::from(2u64)),
        (Value::from("col"), Value::from(3u64)),
        (Value::from("width"), Value::from(20u64)),
        (Value::from("height"), Value::from(5u64)),
    ]);
    let float = req(
        &rpc,
        "nvim_open_win",
        vec![Value::from(0u64), Value::from(true), config],
    )
    .await
    .as_u64()
    .expect("float handle");
    assert_ne!(float, tiled);
    assert_eq!(
        req(&rpc, "nvim_get_current_win", vec![])
            .await
            .as_u64()
            .expect("current"),
        float,
        "the float took focus"
    );

    // Close the *tiled* window while the float is focused: the floats close
    // instead and the tiled window survives.
    req(
        &rpc,
        "nvim_win_close",
        vec![Value::from(tiled), Value::from(false)],
    )
    .await;
    assert_eq!(
        win_handles(&rpc).await,
        vec![tiled],
        "the tiled window survives; the floats are closed"
    );
    assert_eq!(
        req(&rpc, "nvim_get_current_win", vec![])
            .await
            .as_u64()
            .expect("current"),
        tiled,
        "focus fell back to the surviving tiled window, not the freed float id"
    );
    // The editor is still fully operable.
    feed(&rpc, "iok<Esc>");
    let cur = req(&rpc, "nvim_win_get_cursor", vec![Value::from(tiled)]).await;
    assert!(matches!(cur, Value::Array(_)), "server still answers");
}

// ----- float-config policy parity between the RPC and Lua-op decoders --------

/// The `title` value of a `nvim_win_get_config` reply, if present.
fn title_of(cfg: &Value) -> Option<String> {
    let Value::Map(m) = cfg else { return None };
    m.iter()
        .find(|(k, _)| k.as_str() == Some("title"))
        .and_then(|(_, v)| v.as_str())
        .map(str::to_string)
}

/// A non-string `border` (neovim's array-of-chars form, or garbage) on the
/// msgpack path is a loud error — the decoder once did `as_str().unwrap_or
/// ("none")`, silently opening a borderless float where the Lua-op decoder
/// errors, so the two surfaces disagreed and a typo'd border looked fine.
#[tokio::test]
async fn open_win_non_string_border_errors_loudly() {
    let (rpc, _incoming) = start().await;
    let config = Value::Map(vec![
        (Value::from("relative"), Value::from("editor")),
        (Value::from("row"), Value::from(1u64)),
        (Value::from("col"), Value::from(1u64)),
        (Value::from("width"), Value::from(10u64)),
        (Value::from("height"), Value::from(5u64)),
        // neovim's per-side char-list border spec, which bemtvi doesn't model.
        (
            Value::from("border"),
            Value::Array(vec![Value::from("+"), Value::from("-")]),
        ),
    ]);
    let res = rpc
        .request(
            "nvim_open_win",
            vec![Value::from(0u64), Value::from(false), config],
        )
        .await;
    assert!(
        res.is_err(),
        "a non-string border must error loudly, not silently drop to 'none'"
    );
    assert_eq!(win_handles(&rpc).await.len(), 1, "no float was opened");
}

/// An empty `title` means *no title* on the Lua-op decode path exactly as on the
/// msgpack path: the `SetConfig` arm once stored `Some("")` (an empty-string
/// title) where `nvim_win_set_config` over RPC cleared it, so the two decoders
/// drifted. Driven through the private `btv._open_float` / `btv._win_set_config`
/// bridges (the ops' only entry), asserted against the server's own config read.
#[tokio::test]
async fn empty_title_clears_on_the_lua_op_path() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        "btv._open_float({ buf = 0, enter = true, relative = 'editor', anchor = 'NW', \
         row = 1, col = 1, width = '10', height = '5', zindex = 50, focusable = true, \
         border = 'single', title = 'hello' }) return 0",
    )
    .await;
    let float = req(&rpc, "nvim_get_current_win", vec![])
        .await
        .as_u64()
        .expect("float handle");
    let cfg = req(&rpc, "nvim_win_get_config", vec![Value::from(float)]).await;
    assert_eq!(title_of(&cfg).as_deref(), Some("hello"), "the title landed");

    exec_lua(
        &rpc,
        &format!("btv._win_set_config({float}, {{ title = '' }}) return 0"),
    )
    .await;
    let cfg = req(&rpc, "nvim_win_get_config", vec![Value::from(float)]).await;
    assert_eq!(
        title_of(&cfg),
        None,
        "an empty title clears the title — msgpack-path parity"
    );
}

/// `nvim_win_get_config` reports where an **aligned** float actually sits. The
/// unified geometry (`align` + `margin`) leaves `row`/`col` `0` in the request and
/// places the box by alignment, so reporting the request said "top-left, no inset"
/// for every aligned float — the same class of bug the resolved `width`/`height`
/// already fixed.
#[tokio::test]
async fn an_aligned_float_reports_where_it_was_placed() {
    let (rpc, _incoming) = start().await;
    let cols = exec_lua(&rpc, "return vim.o.columns").await;
    let cols = cols.as_i64().expect("columns");

    exec_lua(
        &rpc,
        r#"_G.v = btv.view.create({ filetype = "geomtest" })
           _G.v:set_lines({ "box" })
           _G.v:mount({ float = {
             width = 20, height = 5,
             align = "top-right", margin = 2, border = "none",
           } })"#,
    )
    .await;
    // The view's window id is known only on a later tick.
    let cfg = poll_lua(
        &rpc,
        r#"local w = _G.v:winid()
           if not w then return nil end
           local c = vim.api.nvim_win_get_config(w)
           return c.row .. "," .. c.col"#,
    )
    .await;
    // Top band + the 2-cell vertical margin; right band inset by the doubled
    // horizontal margin (terminal cells are about twice as tall as wide).
    assert_eq!(
        cfg.as_deref(),
        Some(format!("2,{}", cols - 20 - 4).as_str()),
        "the aligned box's effective position"
    );

    // A centered float lands in the middle, margin-independent.
    exec_lua(
        &rpc,
        r#"_G.v:mount({ float = { width = 20, height = 5, align = "center", border = "none" } })"#,
    )
    .await;
    let cfg = poll_lua(
        &rpc,
        r#"local w = _G.v:winid()
           if not w then return nil end
           local c = vim.api.nvim_win_get_config(w)
           if c.align ~= "center" then return nil end
           return tostring(c.col)"#,
    )
    .await;
    assert_eq!(
        cfg.as_deref(),
        Some(((cols - 20) / 2).to_string().as_str()),
        "a centered float is centered"
    );
}

/// Evaluate `code` until it returns a non-nil string, or give up.
async fn poll_lua(rpc: &Rpc, code: &str) -> Option<String> {
    for _ in 0..200 {
        if let Some(s) = exec_lua(rpc, code).await.as_str() {
            return Some(s.to_string());
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    None
}

/// The split form of `nvim_open_win` with an unknown buffer handle is a loud
/// "Invalid buffer id" — like the float form and neovim — not a stray split of
/// the current buffer reported back as a success.
#[tokio::test]
async fn open_win_split_with_unknown_buffer_errors_and_opens_nothing() {
    let (rpc, _incoming) = start().await;
    for vertical in [false, true] {
        let config = Value::Map(vec![(Value::from("vertical"), Value::from(vertical))]);
        let res = rpc
            .request(
                "nvim_open_win",
                vec![Value::from(999u64), Value::from(true), config],
            )
            .await;
        assert!(res.is_err(), "unknown buffer must error, got {res:?}");
        assert_eq!(win_handles(&rpc).await.len(), 1, "no split was opened");
    }
    // Buffer 0 still means "the current buffer" in the split form.
    let res = rpc
        .request(
            "nvim_open_win",
            vec![Value::from(0u64), Value::from(true), Value::Map(vec![])],
        )
        .await;
    assert!(res.is_ok(), "buffer 0 is the current buffer: {res:?}");
    assert_eq!(win_handles(&rpc).await.len(), 2);
}

/// Pointing a window/focus setter at a handle that names nothing is a loud
/// error (neovim's "Invalid window id" / "Invalid buffer id"), never an `Ok`
/// that silently did nothing.
#[tokio::test]
async fn window_and_buffer_setters_reject_unknown_handles() {
    let (rpc, _incoming) = start().await;
    let cur_buf = req(&rpc, "nvim_get_current_buf", vec![]).await;
    let cases: Vec<(&str, Vec<Value>)> = vec![
        (
            "nvim_win_set_buf",
            vec![Value::from(0u64), Value::from(999u64)],
        ),
        (
            "nvim_win_set_buf",
            vec![Value::from(999u64), cur_buf.clone()],
        ),
        ("nvim_set_current_buf", vec![Value::from(999u64)]),
        ("nvim_set_current_win", vec![Value::from(999u64)]),
        ("nvim_set_current_tabpage", vec![Value::from(999u64)]),
    ];
    for (method, args) in cases {
        let res = rpc.request(method, args.clone()).await;
        assert!(res.is_err(), "{method}{args:?} must error, got {res:?}");
    }
    // The valid forms still succeed.
    let win = req(&rpc, "nvim_get_current_win", vec![]).await;
    req(&rpc, "nvim_win_set_buf", vec![win.clone(), cur_buf.clone()]).await;
    req(&rpc, "nvim_set_current_buf", vec![cur_buf]).await;
    req(&rpc, "nvim_set_current_win", vec![win]).await;
    req(&rpc, "nvim_set_current_tabpage", vec![Value::from(0u64)]).await;
}

/// `:new {file}` and `:vnew {file}` split and edit the file (vim's form; the GUI's
/// `:newo` / `:vnewo` dialogs run them with the picked file). `:enew` takes no
/// argument: one fails loud (E488) rather than being dropped.
#[tokio::test]
async fn new_and_vnew_take_a_file() {
    let path = bemtvi_test_harness::write_temp("newfile", "txt", "inside\n");
    let (rpc, mut incoming) = start().await;
    feed(&rpc, &format!(":new {path}<CR>"));
    assert_eq!(win_handles(&rpc).await.len(), 2, ":new split the window");
    let name = exec_lua(&rpc, "return vim.api.nvim_buf_get_name(0)").await;
    assert_eq!(name.as_str(), Some(path.as_str()), ":new edits the file");
    let text = exec_lua(
        &rpc,
        "return vim.api.nvim_buf_get_lines(0, 0, -1, false)[1]",
    )
    .await;
    assert_eq!(text.as_str(), Some("inside"));
    feed(&rpc, ":only<CR>:vnew<CR>");
    let name = exec_lua(&rpc, "return vim.api.nvim_buf_get_name(0)").await;
    assert_eq!(
        name.as_str(),
        Some(""),
        "a bare :vnew still opens an empty buffer"
    );
    feed(&rpc, &format!(":vnew {path}<CR>"));
    let name = exec_lua(&rpc, "return vim.api.nvim_buf_get_name(0)").await;
    assert_eq!(name.as_str(), Some(path.as_str()), ":vnew edits the file");
    let map = bemtvi_test_harness::redraw_after(&rpc, &mut incoming, ":enew foo<CR>").await;
    let msg = bemtvi_test_harness::message(&map);
    assert!(msg.contains("E488"), "got {msg:?}");
}

/// `{N}<C-w>w` focuses window N (counting in layout order); `{N}<C-^>` edits buffer N.
#[tokio::test]
async fn counts_on_ctrl_w_w_and_ctrl_caret() {
    let (rpc, _incoming) = start().await;
    feed(&rpc, ":split<CR>:split<CR>");
    let wins = win_handles(&rpc).await;
    assert_eq!(wins.len(), 3);
    feed(&rpc, "3<C-w>w");
    let cur = exec_lua(&rpc, "return vim.api.nvim_get_current_win()")
        .await
        .as_u64()
        .unwrap();
    assert_eq!(cur, wins[2], "3<C-w>w focuses the third window");
    feed(&rpc, "1<C-w>w");
    let cur = exec_lua(&rpc, "return vim.api.nvim_get_current_win()")
        .await
        .as_u64()
        .unwrap();
    assert_eq!(cur, wins[0], "1<C-w>w focuses the first");

    feed(&rpc, ":only<CR>ione<Esc>");
    let first = exec_lua(&rpc, "return vim.api.nvim_get_current_buf()")
        .await
        .as_u64()
        .unwrap();
    feed(&rpc, ":enew<CR>itwo<Esc>:enew<CR>");
    feed(&rpc, &format!("{first}<C-^>"));
    let cur = exec_lua(&rpc, "return vim.api.nvim_get_current_buf()")
        .await
        .as_u64()
        .unwrap();
    assert_eq!(cur, first, "{first}<C-^> edits buffer {first}");
}
