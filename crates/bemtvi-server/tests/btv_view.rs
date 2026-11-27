//! Behavior tests for `btv.open` / `btv.layer` (the layer-cross surface) and
//! `btv.view` (the plugin-owned, dockable read-only content surface that generalizes
//! the bottom panel). Driven black-box over RPC like `dock.rs`.
//!
//! `btv.open(path, { where = "main" })` opens a file in the main editor area even
//! when fired from a dock keymap; `btv.layer.focus` / `btv.layer.main` cross focus
//! between the main area and the docks. A `btv.view` is an inert (read-only) buffer a
//! plugin fills with `:set_lines`, decorates with `:set_decor`, mounts in a dock /
//! split, and whose `<CR>` dispatches to `:on_select`.

use bemtvi_rpc::{Incoming, Rpc};
use bemtvi_server::ServerInit;
use bemtvi_test_harness::{
    cursor, drain_to_latest_redraw, exec_lua, feed_mouse_at, feed_sync, lines, lua_u64, map_get,
    mode, poll_true, start_attached, start_clocked, write_temp,
};
use rmpv::Value;
use tokio::sync::mpsc::UnboundedReceiver;

async fn start() -> (Rpc, UnboundedReceiver<Incoming>) {
    start_attached(ServerInit::default(), 80, 24).await
}

async fn win_count(rpc: &Rpc) -> usize {
    match rpc.request("nvim_list_wins", vec![]).await.expect("wins") {
        Value::Array(a) => a.len(),
        v => panic!("expected array, got {v:?}"),
    }
}

async fn tab_count(rpc: &Rpc) -> usize {
    match rpc
        .request("nvim_list_tabpages", vec![])
        .await
        .expect("tabs")
    {
        Value::Array(a) => a.len(),
        v => panic!("expected array, got {v:?}"),
    }
}

/// The latest redraw map (any frame).
fn latest(incoming: &mut UnboundedReceiver<Incoming>) -> Vec<(Value, Value)> {
    drain_to_latest_redraw(incoming, |_| true).expect("a redraw frame")
}

fn band(map: &[(Value, Value)], key: &str) -> u64 {
    map_get(map, key).and_then(Value::as_u64).unwrap_or(0)
}

/// The set of window `region` strings present in a redraw map.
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

/// The `file_name` (statusline name) of every window in a redraw map.
fn win_names(map: &[(Value, Value)]) -> Vec<String> {
    let Some(Value::Array(wins)) = map_get(map, "windows") else {
        return Vec::new();
    };
    wins.iter()
        .filter_map(|w| match w {
            Value::Map(m) => map_get(m, "file_name")
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        })
        .collect()
}

/// The tabline cell labels in a redraw map (empty when only one tab is open).
fn tab_labels(map: &[(Value, Value)]) -> Vec<String> {
    let Some(Value::Array(tabs)) = map_get(map, "tabline") else {
        return Vec::new();
    };
    tabs.iter()
        .filter_map(|t| match t {
            Value::Map(m) => map_get(m, "label")
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        })
        .collect()
}

// ===== btv.open / btv.layer ====================================================

/// `btv.open(file, { where = "main" })` fired while a dock is focused opens the file
/// in the **main** editor area (focus crosses back to main), leaving the dock's own
/// buffer untouched — the plumbing a dock file-tree uses to open files.
#[tokio::test]
async fn btv_open_where_main_lands_in_the_main_area_from_a_dock() {
    let (rpc, _incoming) = start().await;
    let file = write_temp("btvopen_main", "txt", "file-contents\n");

    feed_sync(&rpc, "imain<Esc>").await; // main buffer reads "main"
    exec_lua(&rpc, "btv.dock.open{ side = 'left', size = 20 }").await;
    feed_sync(&rpc, "idock<Esc>").await; // dock buffer reads "dock"

    // Open the file with where="main" from inside the dock.
    exec_lua(&rpc, &format!("btv.open({:?}, {{ where = 'main' }})", file)).await;
    assert_eq!(
        lines(&rpc).await,
        vec!["file-contents"],
        "the file opened and focus crossed to the main area"
    );

    // The dock still shows its own buffer.
    exec_lua(&rpc, "btv.layer.focus('left')").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["dock"],
        "the dock's buffer was left untouched"
    );
}

/// `btv.open` without `where` (the default) opens in the **current** window — fired
/// from a dock, the file lands inside the dock, not the main area.
#[tokio::test]
async fn btv_open_default_opens_in_the_current_window() {
    let (rpc, _incoming) = start().await;
    let file = write_temp("btvopen_cur", "txt", "in-the-dock\n");

    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(&rpc, "btv.dock.open{ side = 'left', size = 20 }").await;
    exec_lua(&rpc, &format!("btv.open({:?})", file)).await;
    assert_eq!(
        lines(&rpc).await,
        vec!["in-the-dock"],
        "the default opens in the (focused dock) current window"
    );
}

/// `btv.open` defaults to `'switchbuf'`-honoring reuse: opening a file that is already
/// shown in another window JUMPS focus to that window instead of reloading it into the
/// current one. This is the file-explorer / jump-to-source "open-or-jump" gesture; it
/// also avoids the `:edit`-into-a-modified-buffer error when the file is already up.
#[tokio::test]
async fn btv_open_jumps_to_a_window_already_showing_the_file() {
    let (rpc, _incoming) = start().await;
    let file = write_temp("btvopen_jump", "txt", "shared-file\n");

    // Window A shows the file; split off window B (focused) holding a fresh buffer.
    exec_lua(&rpc, &format!("btv.open({:?})", file)).await;
    feed_sync(&rpc, ":vsplit<CR>:enew<CR>").await;
    assert_eq!(
        lines(&rpc).await,
        vec![""],
        "focused window holds a scratch"
    );

    // Default open of the already-visible file jumps back to window A …
    exec_lua(&rpc, &format!("btv.open({:?})", file)).await;
    assert_eq!(
        lines(&rpc).await,
        vec!["shared-file"],
        "focus jumped to the window already showing the file"
    );
    // … leaving window B's scratch untouched (the file was NOT reloaded into it).
    feed_sync(&rpc, "<C-w>w").await;
    assert_eq!(
        lines(&rpc).await,
        vec![""],
        "the other window still holds its scratch: btv.open jumped, it did not edit-in-place"
    );
}

/// `btv.open(path, { reuse = false })` opts back into `:edit` semantics: it loads the
/// file into the current window even when another window already shows it (so BOTH
/// windows then show it) — how the explorer's split/tab gestures place a file into
/// the window they just created.
#[tokio::test]
async fn btv_open_reuse_false_edits_in_place() {
    let (rpc, _incoming) = start().await;
    let file = write_temp("btvopen_inplace", "txt", "shared-file\n");

    // Window A shows the file; split off window B (focused) holding a fresh buffer.
    exec_lua(&rpc, &format!("btv.open({:?})", file)).await;
    feed_sync(&rpc, ":vsplit<CR>:enew<CR>").await;
    assert_eq!(
        lines(&rpc).await,
        vec![""],
        "focused window holds a scratch"
    );

    // reuse = false: the focused window itself now shows the file …
    exec_lua(&rpc, &format!("btv.open({:?}, {{ reuse = false }})", file)).await;
    assert_eq!(lines(&rpc).await, vec!["shared-file"]);
    // … so BOTH windows show it (the default would have jumped away instead).
    feed_sync(&rpc, "<C-w>w").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["shared-file"],
        "the other window also shows the file: reuse = false edited in place"
    );
}

/// `btv.open` with an opts table that does NOT say `where = "main"` opens in the
/// current window — a truthy-but-wrong opts value must not cross to main.
/// (Regression: the shadowing `Option<bool>` bridge coerced ANY table to `true`.)
#[tokio::test]
async fn btv_open_with_non_main_opts_stays_in_the_current_window() {
    let (rpc, _incoming) = start().await;
    let file = write_temp("btvopen_opts", "txt", "in-the-dock\n");

    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(&rpc, "btv.dock.open{ side = 'left', size = 20 }").await;
    // An opts table without `where = "main"` — must open inside the focused dock.
    exec_lua(&rpc, &format!("btv.open({:?}, {{}})", file)).await;
    // The main area still shows its own buffer (the file did NOT land there) …
    exec_lua(&rpc, "btv.layer.main()").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["main"],
        "an opts table without where='main' must not cross to the main area"
    );
    // … and the dock is where the file opened.
    exec_lua(&rpc, "btv.layer.focus('left')").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["in-the-dock"],
        "the file opened in the current (dock) window"
    );
}

/// `btv.layer.main()` / `btv.layer.focus(side)` round-trip focus between the main
/// area and a dock.
#[tokio::test]
async fn btv_layer_focus_round_trips_main_and_dock() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(&rpc, "btv.dock.open{ side = 'right', size = 20 }").await;
    feed_sync(&rpc, "idock<Esc>").await;

    exec_lua(&rpc, "btv.layer.main()").await;
    assert_eq!(lines(&rpc).await, vec!["main"], "focused the main area");

    exec_lua(&rpc, "btv.layer.focus('right')").await;
    assert_eq!(lines(&rpc).await, vec!["dock"], "focused the dock back");
}

/// An unknown layer name is reported, not silently ignored.
#[tokio::test]
async fn btv_layer_focus_reports_an_unknown_name() {
    let (rpc, mut incoming) = start().await;
    exec_lua(&rpc, "btv.layer.focus('sideways')").await;
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    let rd = latest(&mut incoming);
    let msg = map_get(&rd, "message")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(msg.contains("Invalid layer"), "loud error, got {msg:?}");
}

// ===== btv.view ===============================================================

/// Regression: btv.cursor.set must move a *view*-backed window's cursor to an exact
/// column. btv.view's own cursor is line-granular (`:set_cursor` lands at col 0), and
/// the help plugin's "<C-t> returns to the exact spot" refines it with the public
/// setter — in the same chunk, exactly as window.show does. Asserted through
/// nvim_win_get_cursor (the *real* cursor the user sees), not the Lua mirror.
#[tokio::test]
async fn btv_cursor_set_refines_a_view_window_cursor_column() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{ name = "[T]", filetype = "help" }
           vw:set_lines{ "page B line one", "page B line two" }
           vw:mount{ split = "split" }
           vw:set_cursor(2)"#,
    )
    .await;
    // The reused-window re-show window.show runs for `<C-t>`: swap the content, refocus
    // the already-mounted view, line-granular jump, then refine the column — all one
    // chunk. Row 1, col 6 → the 'l' of "line".
    exec_lua(
        &rpc,
        r#"vw:set_lines{ "first line here", "second line here" }
           vw:focus()
           vw:set_cursor(1)
           btv.cursor.set({ 1, 6 }, vw:winid())"#,
    )
    .await;
    assert_eq!(
        cursor(&rpc).await,
        (1, 6),
        "btv.cursor.set refined the view window's cursor column on re-show"
    );
}

/// `btv.view.create` + `:set_lines` produce a buffer whose lines a plugin controls
/// (read back via `nvim_buf_get_lines` against the mirrored buffer number).
#[tokio::test]
async fn view_create_and_set_lines_controls_the_buffer() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{ name = "btv-tree", filetype = "btvtree" }
           vw:set_lines{ "alpha", "beta", "gamma" }"#,
    )
    .await;
    // The buffer number arrives on the next tick's mirror; read the lines off it.
    let joined = exec_lua(
        &rpc,
        r#"local b = vw:bufnr()
           return table.concat(vim.api.nvim_buf_get_lines(b, 0, -1, false), "|")"#,
    )
    .await;
    assert_eq!(joined.as_str(), Some("alpha|beta|gamma"));
}

/// A view is plugin-owned content with no disk backing, so `:set_lines` must leave it
/// UNMODIFIED — the wholesale rope rewrite (`mark_resync`) sets the modified flag, and
/// `set_view_lines` must clear it. Otherwise every view (file tree, symbol list, …)
/// reads as `[+]` and blocks `:qa` with E37, as if it wanted saving.
#[tokio::test]
async fn view_set_lines_does_not_mark_modified() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "alpha", "beta", "gamma" }"#,
    )
    .await;
    let modified = exec_lua(&rpc, r#"return vim.bo[vw:bufnr()].modified"#).await;
    assert_eq!(
        modified.as_bool(),
        Some(false),
        "a view buffer must never read as modified"
    );
    // A second set_lines (a re-render) must not flip it either.
    exec_lua(&rpc, r#"vw:set_lines{ "one", "two" }"#).await;
    let modified = exec_lua(&rpc, r#"return vim.bo[vw:bufnr()].modified"#).await;
    assert_eq!(
        modified.as_bool(),
        Some(false),
        "re-render must stay unmodified"
    );
}

/// A view mounted in a left dock renders there: the dock band is reserved, a
/// `dock_left` window is painted, and it shows the view's content.
#[tokio::test]
async fn view_mounts_in_a_left_dock() {
    let (rpc, mut incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{ name = "tree" }
           vw:set_lines{ "src/", "README.md" }
           vw:mount{ dock = "left", size = 24 }"#,
    )
    .await;
    assert_eq!(win_count(&rpc).await, 2, "the dock mount added a window");
    // The dock is focused after mount, so the current buffer is the view.
    assert_eq!(lines(&rpc).await, vec!["src/", "README.md"]);

    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    let rd = latest(&mut incoming);
    assert_eq!(band(&rd, "dock_left"), 24, "the dock band is reserved");
    assert!(
        regions(&rd).iter().any(|r| r == "dock_left"),
        "a dock_left window is painted"
    );
}

/// A view mounted as a split shows in a new window of the main area.
#[tokio::test]
async fn view_mounts_in_a_split() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    assert_eq!(win_count(&rpc).await, 1);
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "one", "two" }
           vw:mount{ split = "vsplit" }"#,
    )
    .await;
    assert_eq!(win_count(&rpc).await, 2, "the split added a window");
    assert_eq!(
        lines(&rpc).await,
        vec!["one", "two"],
        "the split window shows the view"
    );
}

/// A view mounted with `{ tab = true }` fills a fresh tab (no split, no empty leftover),
/// and closing it closes that tab — the clean-layout primitive a diff viewer builds on.
#[tokio::test]
async fn view_mounts_in_a_new_tab_and_close_restores() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    assert_eq!(tab_count(&rpc).await, 1);
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "one", "two" }
           vw:mount{ tab = true }"#,
    )
    .await;
    assert_eq!(tab_count(&rpc).await, 2, "the tab mount added a tab");
    // The new tab shows the view as its sole window — no leftover empty window.
    assert_eq!(
        win_count(&rpc).await,
        2,
        "one window per tab (original + view)"
    );
    assert_eq!(
        lines(&rpc).await,
        vec!["one", "two"],
        "the tab shows the view"
    );
    // Closing the view closes its whole tab, restoring the original.
    exec_lua(&rpc, "vw:close()").await;
    assert_eq!(tab_count(&rpc).await, 1, "closing the view closed its tab");
    assert_eq!(lines(&rpc).await, vec!["main"], "back in the original tab");
}

/// A second view can `split` beside a tab-mounted one to build a 2-up tab in one go —
/// the diff layout. The split lands in the diff tab, not the original.
#[tokio::test]
async fn tab_mount_plus_split_builds_a_two_pane_tab() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"a = btv.view.create{}; a:set_lines{ "left" }
           b = btv.view.create{}; b:set_lines{ "right" }
           a:mount{ tab = true }
           b:mount{ split = "vsplit" }"#,
    )
    .await;
    assert_eq!(
        tab_count(&rpc).await,
        2,
        "still just the original + diff tab"
    );
    // Original tab has 1 window, the diff tab has 2 → 3 windows total.
    assert_eq!(win_count(&rpc).await, 3, "the diff tab is a 2-up split");
    // Closing the tab-mounted pane tears down the whole diff tab.
    exec_lua(&rpc, "a:close(); b:close()").await;
    assert_eq!(tab_count(&rpc).await, 1);
    assert_eq!(lines(&rpc).await, vec!["main"]);
}

/// A view's `create{ name = … }` is its display name: it shows in the window's statusline
/// and labels its tab, instead of the `[No Name]` a pathless buffer would read. The hook a
/// multi-pane diff uses so each pane reads as its side ("ours" / "base" / "theirs").
#[tokio::test]
async fn view_name_shows_in_statusline_and_tab_label() {
    let (rpc, mut incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{ name = "ours" }
           vw:set_lines{ "x" }
           vw:mount{ tab = true }"#,
    )
    .await;
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    let map = latest(&mut incoming);
    assert!(
        win_names(&map).iter().any(|n| n == "ours"),
        "the view's window shows its create name, not [No Name]: {:?}",
        win_names(&map)
    );
    assert!(
        tab_labels(&map).iter().any(|l| l == "ours"),
        "the view's tab is labelled with its name: {:?}",
        tab_labels(&map)
    );
}

/// `btv.buf.name` (alias `nvim_buf_get_name`) — what a Lua statusline plugin reads to
/// label a window — must return the view's create name, not `""`. The name is path-only
/// in core, but a view has no path; without surfacing `view_name` here a plugin
/// statusline (e.g. bemtvi-line) shows `[No Name]` for every diff pane / file-tree view.
/// Covers both the current-buffer fast path (`btv.buf.name(0)` via the `_cur_buf`
/// snapshot) and the by-handle path (the `btv._bufs` mirror a status bar reads per
/// window).
#[tokio::test]
async fn view_name_is_returned_by_buf_get_name() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{ name = "ours" }
           vw:set_lines{ "x" }
           vw:mount{ split = "vsplit" }"#,
    )
    .await;
    // By handle (the `btv._bufs` mirror): the view's buffer reports its name.
    let by_handle = exec_lua(&rpc, r#"return btv.buf.name(vw:bufnr())"#).await;
    assert_eq!(
        by_handle.as_str(),
        Some("ours"),
        "btv.buf.name(bufnr) of a view must be its create name, not [No Name]"
    );
    // The current-buffer fast path: focus the view (its own tick so the `_cur_buf`
    // snapshot refreshes), then read `btv.buf.name(0)`.
    exec_lua(&rpc, r#"vw:focus()"#).await;
    feed_sync(&rpc, "").await;
    let current = exec_lua(&rpc, r#"return btv.buf.name(0)"#).await;
    assert_eq!(
        current.as_str(),
        Some("ours"),
        "btv.buf.name(0) for the focused view must be its create name"
    );
}

/// A view buffer is a surface, not a document: it never appears in `:ls` / `:bnext`
/// navigation, so once closed it can't be cycled back into. Here `:bnext` from an
/// ordinary buffer skips the mounted view and wraps to the only other real buffer.
#[tokio::test]
async fn view_buffers_are_skipped_by_buffer_navigation() {
    let (rpc, _incoming) = start().await;
    // Two ordinary file buffers in the main area.
    let f1 = write_temp("btvview_nav_a", "txt", "alpha\n");
    let f2 = write_temp("btvview_nav_b", "txt", "beta\n");
    exec_lua(&rpc, &format!(r#"btv.open({f1:?}, {{ where = "main" }})"#)).await;
    exec_lua(&rpc, &format!(r#"btv.open({f2:?}, {{ where = "main" }})"#)).await;
    // A view, mounted in the main area as a split — its buffer lives in the main layer.
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{ name = "tree" }
           vw:set_lines{ "view" }
           vw:mount{ split = "vsplit" }"#,
    )
    .await;
    // Focus a real buffer, then cycle through every buffer with `:bnext`. The view must
    // never become current — its content ("view") never shows.
    exec_lua(&rpc, &format!(r#"btv.open({f1:?}, {{ where = "main" }})"#)).await;
    for _ in 0..4 {
        feed_sync(&rpc, ":bnext<CR>").await;
        assert_ne!(
            lines(&rpc).await,
            vec!["view"],
            "`:bnext` must never land on the view buffer"
        );
    }
}

/// Closing a view's window by the USER path (`:q`) fires its `on_close` — the hook a
/// multi-pane diff uses to tear the whole group down when one pane is `:q`'d. A
/// programmatic `:close()` does NOT fire it (so the group teardown can't recurse).
#[tokio::test]
async fn view_on_close_fires_on_user_quit_only() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"_G.closed = 0
           vw = btv.view.create{ name = "pane" }
           vw:set_lines{ "x" }
           vw:on_close(function() _G.closed = _G.closed + 1 end)
           vw:mount{ split = "vsplit" }"#,
    )
    .await;
    // Programmatic unmount: must NOT fire on_close (only the user close path records it).
    exec_lua(&rpc, "vw:unmount()").await;
    assert_eq!(
        lua_u64(&rpc, "return _G.closed").await,
        Some(0),
        ":unmount() does not fire on_close"
    );
    // Re-mount, then close it the way the user does (`:q` on the focused view window).
    exec_lua(&rpc, "vw:mount{ split = 'vsplit' }").await;
    feed_sync(&rpc, ":q<CR>").await;
    assert_eq!(
        lua_u64(&rpc, "return _G.closed").await,
        Some(1),
        "`:q` on the view window fired on_close exactly once"
    );
}

/// A view component learns when the USER closes its window (`:q`): the instance closes,
/// so its `ctx.on_close` teardown hooks run (releasing the autocmds / timers `setup`
/// armed) instead of the instance living on, re-rendering into a view nobody sees.
#[tokio::test]
async fn view_component_closes_when_the_user_quits_its_window() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"_G.cclosed = 0
           btv.component({
             setup = function(ctx)
               ctx.on_close(function() _G.cclosed = _G.cclosed + 1 end)
               _G.cready = true
               return ctx.reactive({})
             end,
             render = function() return { lines = { "x" } } end,
           }).mount({ split = "vsplit" })"#,
    )
    .await;
    let mut ready = false;
    for _ in 0..100 {
        if exec_lua(&rpc, "return _G.cready == true").await.as_bool() == Some(true) {
            ready = true;
            break;
        }
        rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    }
    assert!(ready, "the component's setup ran");
    feed_sync(&rpc, ":q<CR>").await;
    let mut n = None;
    for _ in 0..100 {
        n = lua_u64(&rpc, "return _G.cclosed").await;
        if n == Some(1) {
            break;
        }
        rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    }
    assert_eq!(
        n,
        Some(1),
        "`:q` on the component window ran its on_close hook once"
    );
}

/// `:set_decor` lays extmarks on the view buffer (read back via
/// `nvim_buf_get_extmarks`), the rendering layer for icons / indent guides / signs.
#[tokio::test]
async fn view_set_decor_lays_extmarks() {
    let (rpc, _incoming) = start().await;
    // Tick 1: create + mount (the buffer comes into existence).
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:mount{ dock = "left", size = 20 }
           vw:set_lines{ "aaa", "bbb", "ccc" }"#,
    )
    .await;
    // Tick 2: the bufnr is mirrored now; decorate two lines.
    exec_lua(
        &rpc,
        r#"ns = btv.ns.create("btvview-decor")
           vw:set_decor(ns, {
             { line = 0, col = 0, end_row = 0, end_col = 3, hl_group = "Comment" },
             { line = 1, col = 0, end_row = 1, end_col = 3, hl_group = "String" },
           })"#,
    )
    .await;
    // Tick 3: the extmark op has drained; count the marks in the namespace.
    let n = lua_u64(
        &rpc,
        r#"return #vim.api.nvim_buf_get_extmarks(vw:bufnr(), ns, 0, -1, {})"#,
    )
    .await;
    assert_eq!(
        n,
        Some(2),
        "both decoration marks landed on the view buffer"
    );
}

/// `:set_cursor(line)` focuses the view and lands the cursor on the 1-based `line`,
/// clamped to the content — the reveal / find-file primitive a docked tree uses.
#[tokio::test]
async fn view_set_cursor_focuses_and_positions() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await; // focus starts in the main area
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "one", "two", "three" }
           vw:mount{ dock = "left", size = 20 }"#,
    )
    .await;
    // Focus may be anywhere after mount; set_cursor must cross into the view.
    exec_lua(&rpc, "btv.layer.main()").await;
    exec_lua(&rpc, "vw:set_cursor(2)").await;
    assert_eq!(
        cursor(&rpc).await,
        (2, 0),
        "cursor landed on line 2, view focused"
    );

    // Out-of-range clamps to the last line, never panics or overshoots.
    exec_lua(&rpc, "vw:set_cursor(99)").await;
    assert_eq!(
        cursor(&rpc).await.0,
        3,
        "an over-range line clamped to the last"
    );
}

/// `<CR>` on a focused view fires `:on_select(line, userdata)` with the 1-based
/// cursor line and that line's userdata entry.
#[tokio::test]
async fn view_on_select_fires_with_line_and_userdata() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "alpha", "beta", "gamma" }
           vw:set_userdata{ "A", "B", "C" }
           vw:on_select(function(line, ud) _G.picked = line .. "/" .. tostring(ud) end)
           vw:mount{ dock = "left", size = 20 }"#,
    )
    .await;
    // Move to line 2 (beta) and confirm.
    feed_sync(&rpc, "j").await;
    feed_sync(&rpc, "<CR>").await;
    let picked = exec_lua(&rpc, "return _G.picked").await;
    assert_eq!(
        picked.as_str(),
        Some("2/B"),
        "on_select got the 1-based line and its userdata"
    );
}

/// A double-click is the mouse form of `<CR>`: the first press positions the cursor on
/// the clicked row, and `<2-LeftMouse>` (installed as a view default) confirms it, so
/// `:on_select` fires for that row with no plugin-side mouse wiring.
#[tokio::test]
async fn view_double_click_fires_on_select() {
    let (rpc, clock, _incoming) = start_clocked().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "alpha", "beta", "gamma" }
           vw:set_userdata{ "A", "B", "C" }
           vw:on_select(function(line, ud) _G.picked = line .. "/" .. tostring(ud) end)
           vw:mount{ dock = "left", size = 20 }"#,
    )
    .await;
    // Two left-presses within `'mousetime'` on the left dock's second row (line 2,
    // "beta") — a double-click. Col 2 is inside the text body.
    feed_mouse_at(&rpc, &clock, 0, "left", "press", 1, 2);
    feed_mouse_at(&rpc, &clock, 100, "left", "press", 1, 2);
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    let picked = exec_lua(&rpc, "return _G.picked").await;
    assert_eq!(
        picked.as_str(),
        Some("2/B"),
        "the double-click confirmed the clicked row, firing on_select"
    );
}

/// A view with nothing to confirm has no use for a double-click, so it's the word selection
/// any other buffer has, in both editing models. A triple-click already was the line's.
#[tokio::test]
async fn view_without_on_select_double_click_selects_the_word() {
    for (setup, what) in [("", "vim"), ("btv.o.modeless = true", "modeless")] {
        let (rpc, clock, _incoming) = start_clocked().await;
        exec_lua(
            &rpc,
            &format!(
                r#"{setup}
                   vw = btv.view.create{{}}
                   vw:set_lines{{ "alpha", "beta gamma", "delta" }}
                   vw:mount{{ dock = "left", size = 20 }}"#
            ),
        )
        .await;
        feed_mouse_at(&rpc, &clock, 0, "left", "press", 1, 2);
        feed_mouse_at(&rpc, &clock, 100, "left", "press", 1, 2);
        rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
        // In its own rows: `[first row, first col, last row, last col]` or the marks' `v`.
        let selected = exec_lua(
            &rpc,
            r#"local s = btv.win.selection()
               if s then return s[1] .. ":" .. s[2] .. "-" .. s[3] .. ":" .. s[4] end
               local v = btv.fn.getpos("v")
               local c = btv.fn.getpos(".")
               return btv.mode().mode .. " " .. v[3] .. "-" .. c[3]"#,
        )
        .await;
        let selected = selected.as_str().unwrap_or_default().to_owned();
        assert!(
            selected == "1:0-1:4" || selected == "v 1-4",
            "{what}: the word wasn't selected: {selected}"
        );
    }
}

/// A double-click still confirms once the view has something to confirm, whenever that's set.
#[tokio::test]
async fn view_on_select_set_after_mounting_takes_the_double_click() {
    let (rpc, clock, _incoming) = start_clocked().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "alpha", "beta" }
           vw:mount{ dock = "left", size = 20 }"#,
    )
    .await;
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    exec_lua(&rpc, r#"vw:on_select(function(line) _G.picked = line end)"#).await;
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    feed_mouse_at(&rpc, &clock, 0, "left", "press", 1, 2);
    feed_mouse_at(&rpc, &clock, 100, "left", "press", 1, 2);
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    let picked = exec_lua(&rpc, "return _G.picked").await;
    assert_eq!(picked.as_i64(), Some(2));
}

/// After navigating up, replacing the content and `set_cursor`-ing to the new last line
/// lands the cursor there (the REPL "append output, keep cursor at the bottom" pattern —
/// `set_lines` followed by `set_cursor` in the same batch must not leave the cursor where
/// navigation parked it).
#[tokio::test]
async fn view_set_cursor_after_set_lines_lands_on_the_new_last_line() {
    let (rpc, _incoming) = start().await;
    // Mount EMPTY first, then fill — the repl's actual order (open → render).
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:mount{ dock = "bottom", size = 10 }
           vw:set_lines{ "a", "b", "c", "d", "e", "f", "g", "h" }
           vw:set_cursor(8)"#,
    )
    .await;
    feed_sync(&rpc, "gg").await; // park the cursor at the top
    assert_eq!(cursor(&rpc).await, (1, 0), "gg parked at the top");
    // Append two lines and ask to keep the cursor on the newest (the repl render).
    exec_lua(
        &rpc,
        r#"vw:set_lines{ "a","b","c","d","e","f","g","h","> 1+1","  ok" }
           vw:set_cursor(10)"#,
    )
    .await;
    assert_eq!(
        cursor(&rpc).await,
        (10, 0),
        "set_cursor landed on the new last line, not where gg parked it"
    );
}

/// `set_cursor` self-heals a drifted dock: if the view's dock window was swapped to a
/// different buffer (e.g. the dock reused across sessions while the view kept its mount),
/// `set_cursor` re-shows the view's buffer and positions in it — not on whatever else the
/// dock drifted to. Regression test for the bemtvi-dap REPL "cursor jumps up after pressing
/// enter" bug.
#[tokio::test]
async fn view_set_cursor_reshows_a_drifted_dock_buffer() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "one", "two", "three", "four", "five" }
           vw:mount{ dock = "bottom", size = 10 }"#,
    )
    .await;
    // Drift the dock: open a different (empty) buffer in its window, so the bottom dock no
    // longer shows the view — though the view still believes it is mounted there.
    feed_sync(&rpc, ":enew<CR>").await;
    let drifted = exec_lua(&rpc, "return vim.api.nvim_get_current_buf() ~= vw:bufnr()").await;
    assert_eq!(
        drifted,
        Value::Boolean(true),
        "the dock drifted off the view"
    );

    // set_cursor must bring the view back and land in it, not position the drifted buffer.
    exec_lua(&rpc, "vw:set_cursor(4)").await;
    let on_view = exec_lua(&rpc, "return vim.api.nvim_get_current_buf() == vw:bufnr()").await;
    assert_eq!(
        on_view,
        Value::Boolean(true),
        "set_cursor re-showed the view"
    );
    assert_eq!(
        cursor(&rpc).await,
        (4, 0),
        "set_cursor landed on the requested line of the view"
    );
}

/// Navigation keys move the cursor within the view (and stay clamped to it).
#[tokio::test]
async fn view_navigation_moves_the_cursor() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "one", "two", "three" }
           vw:mount{ dock = "left", size = 20 }"#,
    )
    .await;
    feed_sync(&rpc, "G").await; // jump to last
    assert_eq!(cursor(&rpc).await, (3, 0), "G went to the last line");
    feed_sync(&rpc, "k").await;
    assert_eq!(cursor(&rpc).await, (2, 0), "k moved up one");
    feed_sync(&rpc, "gg").await;
    assert_eq!(cursor(&rpc).await, (1, 0), "gg went to the first line");
}

/// A view is inert to the editing grammar: text-mutating keys can't corrupt the
/// plugin-owned content, and `i` never enters insert mode.
#[tokio::test]
async fn view_is_inert_to_editing_keys() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "keep", "me" }
           vw:mount{ dock = "left", size = 20 }"#,
    )
    .await;
    feed_sync(&rpc, "dd").await; // would delete a line in a real buffer
    feed_sync(&rpc, "x").await; // would delete a char
    feed_sync(&rpc, "iHELLO").await; // would insert; `i` must be inert
    assert_eq!(mode(&rpc).await, "n", "`i` did not enter insert mode");
    assert_eq!(
        lines(&rpc).await,
        vec!["keep", "me"],
        "the view content is unchanged by editing keys"
    );
}

/// A view is read-only at the **edit chokepoints** too — not just the input router.
/// An ex-command edit (`:d`, `:s`, `:normal`) reaches the chokepoints, which consult
/// `modifiable()`; a view is `nomodifiable` there (like quickfix / a live terminal),
/// so the edit is refused with E21 instead of corrupting the plugin's content.
#[tokio::test]
async fn view_is_read_only_to_ex_command_edits() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "alpha", "beta", "gamma" }
           vw:mount{ dock = "left", size = 20 }"#,
    )
    .await;
    feed_sync(&rpc, ":d<CR>").await; // delete the current line
    feed_sync(&rpc, ":s/beta/HACKED/<CR>").await; // substitute on a line
    feed_sync(&rpc, ":2<CR>:normal dd<CR>").await; // :normal-driven delete
    assert_eq!(
        lines(&rpc).await,
        vec!["alpha", "beta", "gamma"],
        "ex-command edits are refused on a view, not applied"
    );
}

// ===== btv.view float mount ===================================================

/// A view can mount in a **floating window** (`v:mount{ float = … }`): it adds a
/// window, shows the view's content, and is an actual float (`relative = "editor"`).
#[tokio::test]
async fn view_mounts_in_a_float() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    assert_eq!(win_count(&rpc).await, 1);
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "[ ] one", "[ ] two" }
           vw:mount{ float = { width = 30, height = 6 } }"#,
    )
    .await;
    assert_eq!(win_count(&rpc).await, 2, "the float added a window");
    assert_eq!(
        lines(&rpc).await,
        vec!["[ ] one", "[ ] two"],
        "the float is focused and shows the view"
    );
    let rel = exec_lua(&rpc, r#"return vim.api.nvim_win_get_config(0).relative"#).await;
    assert_eq!(
        rel.as_str(),
        Some("editor"),
        "the view's window is a real float"
    );
}

/// A view float sized with viewport fractions (`"50vw"`/`"50vh"`) and placed by the
/// high-level `align` resolves the same way a picker does — and because the `Extent`
/// is resolved against the live editor area **every layout**, it reflows on resize.
/// `nvim_win_get_config` reports the resolved inner cells (not the raw spec) and the
/// alignment word.
#[tokio::test]
async fn view_float_frac_size_aligns_and_reflows_on_resize() {
    let (rpc, _incoming) = start().await; // 80 x 24
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "x" }
           vw:mount{ float = { width = '50vw', height = '50vh', align = 'center' } }"#,
    )
    .await;

    // The float is focused (win 0). Its reported size is resolved cells; ~50% of 80.
    let w0 = lua_u64(&rpc, "return vim.api.nvim_win_get_config(0).width")
        .await
        .expect("a resolved width");
    let align = exec_lua(&rpc, "return vim.api.nvim_win_get_config(0).align").await;
    assert_eq!(align.as_str(), Some("center"), "the align word round-trips");
    assert!(
        (34..=42).contains(&w0),
        "50vw of an 80-col screen ≈ 40 resolved cells, got {w0}"
    );

    // Grow the UI: the fractional float re-resolves against the larger viewport.
    rpc.request(
        "btv_ui_try_resize",
        vec![Value::from(120u64), Value::from(40u64)],
    )
    .await
    .expect("resize");
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    let w1 = lua_u64(&rpc, "return vim.api.nvim_win_get_config(0).width")
        .await
        .expect("a resolved width after resize");
    assert!(
        w1 > w0 + 10,
        "50vw reflows on resize (got {w0} -> {w1}, expected ~60)"
    );
}

/// A cell-sized `nvim_open_win` float round-trips its width/height **exactly**
/// through `nvim_win_get_config` (an integer stays `Extent::Cells(n)`, resolved back
/// to `n`) — the neovim-compat guarantee the unified geometry must not break.
#[tokio::test]
async fn nvim_open_win_cell_size_round_trips_exactly() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    let config = Value::Map(vec![
        (Value::from("relative"), Value::from("editor")),
        (Value::from("row"), Value::from(2u64)),
        (Value::from("col"), Value::from(3u64)),
        (Value::from("width"), Value::from(40u64)),
        (Value::from("height"), Value::from(10u64)),
    ]);
    let win = rpc
        .request(
            "nvim_open_win",
            vec![Value::from(0u64), Value::from(true), config],
        )
        .await
        .expect("open_win");
    let win = win.as_u64().expect("a window handle");

    let got = rpc
        .request("nvim_win_get_config", vec![Value::from(win)])
        .await
        .expect("get_config");
    let Value::Map(m) = got else {
        panic!("expected a config map, got {got:?}")
    };
    assert_eq!(
        map_get(&m, "width").and_then(Value::as_u64),
        Some(40),
        "an integer width round-trips exactly"
    );
    assert_eq!(
        map_get(&m, "height").and_then(Value::as_u64),
        Some(10),
        "an integer height round-trips exactly"
    );
}

/// A **grabbing** float view (`grab = true`, the default) hard-locks focus exactly
/// like the panel: `<C-w>w` / `<C-w>j` can't leave it.
#[tokio::test]
async fn view_float_grab_locks_focus() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "dialog" }
           vw:mount{ float = { width = 20, height = 4, grab = true } }"#,
    )
    .await;
    assert_eq!(lines(&rpc).await, vec!["dialog"], "focus is on the float");

    feed_sync(&rpc, "<C-w>w").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["dialog"],
        "<C-w>w must not leave a grabbing float view"
    );
    feed_sync(&rpc, "<C-w>j").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["dialog"],
        "<C-w>j must not leave a grabbing float view"
    );
}

/// Re-opening a named panel while a grabbing float view holds the focus lock must
/// not recurse. `open_panel`'s reuse branch focuses the panel window and then swaps
/// its buffer — but the hard focus lock refuses that focus change, so the swap ran
/// from *outside* the panel window, where `switch_buffer` re-routes a panel buffer
/// back into `open_panel`. The two called each other until the stack ran out and the
/// editor died with SIGSEGV; two listings in a row under an open modal dialog (a
/// `btv.view.component` float, say) was all it took.
#[tokio::test]
async fn reopening_a_panel_under_a_grabbing_float_does_not_recurse() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "dialog" }
           vw:mount{ float = { width = 20, height = 4, grab = true } }"#,
    )
    .await;
    // Two listings in a row: the second takes `open_panel`'s reuse branch.
    exec_lua(&rpc, r#"vim.cmd("messages")"#).await;
    exec_lua(&rpc, r#"vim.cmd("registers")"#).await;
    // Still alive, still answering — and the lock still holds the float.
    assert_eq!(
        lines(&rpc).await,
        vec!["dialog"],
        "the grabbing float keeps focus while the panel re-targets underneath it"
    );
    // One panel window, and it re-targeted to the newest listing rather than being
    // left on the first one.
    let shown = exec_lua(
        &rpc,
        r#"local names = {}
           for _, w in ipairs(vim.api.nvim_list_wins()) do
             names[#names + 1] = vim.api.nvim_buf_get_name(vim.api.nvim_win_get_buf(w))
           end
           return table.concat(names, ",")"#,
    )
    .await;
    let shown = shown.as_str().unwrap_or_default().to_string();
    assert!(
        shown.contains("[Registers]"),
        "the panel window shows the second listing, got {shown:?}"
    );
    assert!(
        !shown.contains("[Messages]"),
        "the first listing was replaced, not stacked, got {shown:?}"
    );
}

/// Dismissing a grabbing float view releases the lock and restores focus to the
/// window it sprang from (open → interact → dismiss → back where you were).
#[tokio::test]
async fn view_float_grab_unmount_restores_prior_focus() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "dialog" }
           vw:mount{ float = { width = 20, height = 4, grab = true } }"#,
    )
    .await;
    assert_eq!(win_count(&rpc).await, 2);

    exec_lua(&rpc, "vw:unmount()").await;
    assert_eq!(win_count(&rpc).await, 1, "unmount closed the float");
    assert_eq!(
        lines(&rpc).await,
        vec!["main"],
        "focus returned to the prior window"
    );
}

/// A non-grabbing float view (`grab = false`) is an ordinary focusable float — it
/// does NOT lock focus, so `<C-w>w` cycles back out to the main window.
#[tokio::test]
async fn view_float_without_grab_does_not_lock_focus() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "floaty" }
           vw:mount{ float = { width = 20, height = 4, grab = false } }"#,
    )
    .await;
    assert_eq!(lines(&rpc).await, vec!["floaty"], "the float is focused");

    feed_sync(&rpc, "<C-w>w").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["main"],
        "<C-w>w leaves a non-grabbing float for the main window"
    );
}

/// An **async** `setup` is awaited before the first `render`: the component below
/// suspends in setup (`btv.await(btv.promise.delay)`), and only renders the message it sets
/// *after* the await resolves — so seeing that message on screen proves the framework
/// awaited setup, not raced past it. This is the `btv.view.component` async contract.
#[tokio::test]
async fn component_async_setup_is_awaited_before_render() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"_G.async_ran = false
           local C = btv.view.component({
             setup = function(ctx)
               btv.await(btv.promise.delay(5))   -- suspend the lifecycle
               _G.async_ran = true
               return ctx.reactive({ msg = "loaded async" })
             end,
             render = function(state)
               return { lines = { state.msg } }
             end,
           })
           C.mount({ float = { width = 30, height = 3, grab = true } })"#,
    )
    .await;

    // Pump until the awaited content lands.
    let mut shown = false;
    for _ in 0..100 {
        if lines(&rpc).await == vec!["loaded async"] {
            shown = true;
            break;
        }
        rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    }
    assert!(shown, "render showed the message setup set after awaiting");
    let ran = exec_lua(&rpc, "return _G.async_ran").await;
    assert_eq!(
        ran.as_bool(),
        Some(true),
        "setup's post-await body ran before render"
    );
}

/// `ctx.computed` is fine-grained: it re-evaluates only when a reactive value it actually
/// read has changed. A write to an UNRELATED reactive field re-renders (coarse) but the
/// computed returns its cached value (no getter call); a write to a field it READ forces a
/// recompute. We count getter calls in a global to prove both.
#[tokio::test]
async fn component_computed_caches_until_its_dependency_changes() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"_G.calls = 0
           local C = btv.view.component({
             setup = function(ctx)
               local s = ctx.reactive({ nums = { 1, 2, 3 }, noise = 0 })
               _G.s = s
               _G.sum = ctx.computed(function()
                 _G.calls = _G.calls + 1
                 local t = 0
                 for _, n in ipairs(s.nums) do t = t + n end
                 return t
               end)
               return s
             end,
             render = function()
               return { lines = { "sum=" .. tostring(_G.sum()) } }
             end,
           })
           C.mount({ float = { width = 20, height = 3, grab = true } })"#,
    )
    .await;

    // Wait out the lifecycle: first render computes the sum once.
    let mut ready = false;
    for _ in 0..100 {
        if lines(&rpc).await == vec!["sum=6"] {
            ready = true;
            break;
        }
        rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    }
    assert!(ready, "first render showed the computed sum");
    assert_eq!(
        lua_u64(&rpc, "return _G.calls").await,
        Some(1),
        "the getter ran once for the first render"
    );

    // Write an unrelated field: the component re-renders, but the computed is NOT a
    // function of `noise`, so it stays cached — no getter call.
    exec_lua(&rpc, "_G.s.noise = 99").await;
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    assert_eq!(lines(&rpc).await, vec!["sum=6"], "sum unchanged");
    assert_eq!(
        lua_u64(&rpc, "return _G.calls").await,
        Some(1),
        "an unrelated write must NOT recompute the computed"
    );

    // Write a field the getter read: the computed invalidates and recomputes.
    exec_lua(&rpc, "_G.s.nums[1] = 10").await;
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    assert_eq!(lines(&rpc).await, vec!["sum=15"], "sum reflects the change");
    assert_eq!(
        lua_u64(&rpc, "return _G.calls").await,
        Some(2),
        "a dependency write recomputes the computed exactly once"
    );
}

/// Grabbing modal floats STACK: a second grab float mounted over a first nests on top
/// (focus pinned to the innermost), and closing it pops focus back down to the modal below
/// — and finally to the original window — rather than jumping straight out.
#[tokio::test]
async fn grabbing_view_floats_stack_and_focus_pops() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;

    exec_lua(
        &rpc,
        r#"v1 = btv.view.create{}; v1:set_lines{ "modal-1" }
           v1:mount{ float = { width = 20, height = 4, grab = true } }"#,
    )
    .await;
    assert_eq!(lines(&rpc).await, vec!["modal-1"], "focus on modal 1");

    exec_lua(
        &rpc,
        r#"v2 = btv.view.create{}; v2:set_lines{ "modal-2" }
           v2:mount{ float = { width = 20, height = 4, grab = true } }"#,
    )
    .await;
    assert_eq!(
        lines(&rpc).await,
        vec!["modal-2"],
        "modal 2 stacked on top and took focus"
    );

    // Focus is pinned to the TOP modal — `<C-w>w` can't reach modal 1 underneath it.
    feed_sync(&rpc, "<C-w>w").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["modal-2"],
        "the top modal holds the lock"
    );

    // Closing the top modal pops focus back to modal 1, which is STILL locked.
    exec_lua(&rpc, "v2:unmount()").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["modal-1"],
        "focus popped down to modal 1"
    );
    feed_sync(&rpc, "<C-w>w").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["modal-1"],
        "modal 1 is locked again now it's on top"
    );

    // Closing the last modal returns focus to the original window.
    exec_lua(&rpc, "v1:unmount()").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["main"],
        "focus returned to the original window"
    );
}

/// A view component can set buffer-local options on its backing buffer via `ctx.bo`
/// (the `vim.bo[buf]` table scoped to the view), valid in `setup`.
#[tokio::test]
async fn view_component_sets_buffer_options_via_ctx_bo() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"btv.component({
             setup = function(ctx)
               ctx.bo.shiftwidth = 8
               _G.vbuf = ctx.bufnr()
               return ctx.reactive({})
             end,
             render = function()
               return { lines = { "x" } }
             end,
           }).mount({ float = { width = 12, height = 3, grab = true } })"#,
    )
    .await;

    // Wait out the lifecycle (buffer ready -> setup runs ctx.bo), then read the option back.
    let mut ok = false;
    for _ in 0..100 {
        let sw = exec_lua(&rpc, "return _G.vbuf and vim.bo[_G.vbuf].shiftwidth or nil").await;
        if sw.as_u64() == Some(8) {
            ok = true;
            break;
        }
        rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    }
    assert!(ok, "ctx.bo set the view buffer's shiftwidth to 8");
}

/// Reading a `false` option back through `ctx.bo` returns `false`, not `nil` — a
/// handler testing `ctx.bo.expandtab == false` must see what the buffer holds.
#[tokio::test]
async fn view_component_ctx_bo_reads_false_as_false() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"btv.component({
             setup = function(ctx)
               _G.vctx = ctx
               ctx.bo.expandtab = false
               return ctx.reactive({})
             end,
             render = function()
               return { lines = { "x" } }
             end,
           }).mount({ float = { width = 12, height = 3, grab = true } })"#,
    )
    .await;
    let mut got = String::new();
    for _ in 0..100 {
        got = exec_lua(
            &rpc,
            "return _G.vctx and type(_G.vctx.bo.expandtab) or 'none'",
        )
        .await
        .as_str()
        .unwrap_or("")
        .to_string();
        if got != "none" {
            break;
        }
        rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    }
    assert_eq!(got, "boolean", "ctx.bo.expandtab read back false, not nil");
}

/// A view component can set window-local options on the window showing it via `ctx.wo`
/// (the `vim.wo[win]` table scoped to the view's window, resolved through the view→window
/// mirror). A float defaults `number` off, so reading it back on proves the set landed.
#[tokio::test]
async fn view_component_sets_window_options_via_ctx_wo() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"btv.component({
             setup = function(ctx)
               ctx.wo.number = true
               _G.vwin = ctx.winid()
               return ctx.reactive({})
             end,
             render = function()
               return { lines = { "x" } }
             end,
           }).mount({ float = { width = 12, height = 3, grab = true } })"#,
    )
    .await;

    let mut ok = false;
    for _ in 0..100 {
        let n = exec_lua(&rpc, "return _G.vwin and vim.wo[_G.vwin].number or nil").await;
        if n.as_bool() == Some(true) {
            ok = true;
            break;
        }
        rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    }
    assert!(ok, "ctx.wo turned on number for the view's window");
}

/// `:unmount` removes the view from view but keeps it alive; a later `:mount`
/// reshows the same content.
#[tokio::test]
async fn view_unmount_then_remount_keeps_content() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "persisted" }
           vw:mount{ dock = "left", size = 20 }"#,
    )
    .await;
    assert_eq!(win_count(&rpc).await, 2);

    exec_lua(&rpc, "vw:unmount()").await;
    assert_eq!(win_count(&rpc).await, 1, "unmount closed the dock");

    exec_lua(&rpc, "vw:mount{ dock = 'left', size = 20 }").await;
    assert_eq!(win_count(&rpc).await, 2, "remounted");
    assert_eq!(
        lines(&rpc).await,
        vec!["persisted"],
        "the content survived the unmount/remount"
    );
}

/// Deleting a view's backing buffer (`:bd`) must clean up the view, not leave it
/// orphaned: a later `:set_lines` on the stale handle must be a safe no-op, and the
/// `bufnr` mirror must clear — regression test for a panic where `set_view_lines`
/// looked up the freed buffer id and hit `get_mut`'s `.expect`.
#[tokio::test]
async fn deleting_a_views_buffer_cleans_it_up_without_panicking() {
    let (rpc, mut _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "one", "two" }
           vw:mount{ split = "split" }"#,
    )
    .await;
    // Delete the view's backing buffer out from under the handle (the user `:bd`).
    feed_sync(&rpc, ":bd!<CR>").await;
    // Writing to the now-orphaned handle must be a safe no-op, not a panic.
    exec_lua(&rpc, r#"vw:set_lines{ "three", "four" }"#).await;
    // The view is cleaned up: its bufnr mirror is cleared, and `:bufnr()` reads
    // `false`, the "no buffer" a buffer API refuses rather than reading as absent.
    let bufnr = exec_lua(&rpc, r#"return vw:bufnr()"#).await;
    assert_eq!(
        bufnr.as_bool(),
        Some(false),
        "view bufnr should be false after its buffer is deleted, got {bufnr:?}"
    );
}

/// A view's name must hold **while an autocmd is firing**, not merely once the tick has
/// settled. A statusline plugin renders from inside an event callback (bemtvi-line's
/// segments are invalidated by `TextChanged` / `BufEnter` / `FileType` / …, then re-render
/// reading `btv.buf.name`), and every lifecycle emitter re-seeds the current-buffer
/// snapshot that `btv.buf.name(0)`'s fast path reads. Two of those emitters seeded it from
/// the buffer's PATH — `""` for a pathless view — so each structural update of a tree or
/// diff view flashed `[No Name]` in the statusline until the next refresh restored it.
///
/// Drives the real thing: focus a named view, then rewrite its lines (what a file tree
/// does on every expand/collapse) with recorders on the events a status bar listens to.
/// Every observation must read the view's name.
#[tokio::test]
async fn view_name_holds_while_an_autocmd_is_firing() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"seen = {}
           vw = btv.view.create{ name = "ours", filetype = "ourview" }
           vw:set_lines{ "x" }
           vw:mount{ split = "vsplit" }
           vw:focus()
           for _, ev in ipairs({ "TextChanged", "BufEnter", "FileType", "BufWritePost" }) do
             btv.on(ev, {}, function()
               -- Exactly what a statusline segment reads: the current-buffer fast path
               -- and the by-handle mirror path, for the view's own buffer.
               if btv.buf.current() == vw:bufnr() then
                 seen[#seen + 1] = ev .. ":cur=" .. tostring(btv.buf.name(0))
               end
               seen[#seen + 1] = ev .. ":handle=" .. tostring(btv.buf.name(vw:bufnr()))
             end)
           end"#,
    )
    .await;
    feed_sync(&rpc, "").await;
    // The structural update: a file tree does exactly this on every expand/collapse.
    exec_lua(&rpc, r#"seen = {}; vw:set_lines{ "a", "b", "c" }"#).await;
    feed_sync(&rpc, "").await;

    let count = exec_lua(&rpc, "return #seen").await.as_u64().unwrap_or(0);
    assert!(
        count > 0,
        "no event fired on a view update — the recorders never ran, so this proves nothing"
    );
    let bad = exec_lua(
        &rpc,
        r#"local out = {}
           for _, s in ipairs(seen) do
             if s:match("=$") or s:match("=nil$") then out[#out + 1] = s end
           end
           return table.concat(out, ",")"#,
    )
    .await;
    assert_eq!(
        bad.as_str(),
        Some(""),
        "a view's name went empty while an event was firing (the statusline's [No Name] \
         flash); all observations: {:?}",
        exec_lua(&rpc, "return table.concat(seen, ',')")
            .await
            .as_str()
    );
}

/// `mount{ here = true }` takes the current window: no other window or tab is left, the
/// empty buffer the editor started on is out of the way, and `:q` quits.
#[tokio::test]
async fn mount_here_takes_the_current_window() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create({ name = "v" }); vw:set_lines({ "shown" }); vw:mount({ here = true })"#,
    )
    .await;
    assert_eq!(win_count(&rpc).await, 1);
    assert_eq!(tab_count(&rpc).await, 1);
    let shown = exec_lua(&rpc, "return btv.buf.lines(0, 0, -1)[1]").await;
    assert_eq!(shown.as_str(), Some("shown"));
    let same = exec_lua(&rpc, "return vw:winid() == btv.win.current()").await;
    assert_eq!(same.as_bool(), Some(true));
}

// ===== A view's buffer before it exists =========================================
// A view's buffer is created after the chunk that creates the view. Until then
// `:bufnr()` is `false`, never `nil`: `{ buffer = nil }` is the same table as `{}`, so
// a nil there bound a "buffer-local" map globally without a word.

#[tokio::test]
async fn a_view_bufnr_is_false_until_its_buffer_exists() {
    let (rpc, _incoming) = start().await;
    let early = exec_lua(&rpc, "vw = btv.view.create{} return vw:bufnr() == false").await;
    assert_eq!(
        early.as_bool(),
        Some(true),
        "false, not nil, in the create chunk"
    );
    let later = lua_u64(&rpc, "return vw:bufnr()").await;
    assert!(later.is_some(), "a number once the buffer exists");
}

#[tokio::test]
async fn binding_a_map_to_a_view_buffer_that_does_not_exist_yet_fails_loud() {
    let (rpc, _incoming) = start().await;
    let err = exec_lua(
        &rpc,
        "vw = btv.view.create{} \
         local ok, e = pcall(btv.keymap.set, 'n', 'Q', function() end, { buffer = vw:bufnr() }) \
         return (not ok) and tostring(e) or 'bound'",
    )
    .await;
    let err = err.as_str().unwrap_or_default().to_string();
    assert!(err.contains("doesn't exist yet"), "{err:?}");
    let global = exec_lua(
        &rpc,
        "for _, m in ipairs(btv.keymap.get('n')) do if m.lhs == 'Q' then return true end end return false",
    )
    .await;
    assert_eq!(global.as_bool(), Some(false), "nothing was bound globally");
}

#[tokio::test]
async fn the_buffer_apis_refuse_a_view_buffer_that_does_not_exist_yet() {
    let (rpc, _incoming) = start().await;
    let err = exec_lua(
        &rpc,
        "vw = btv.view.create{} \
         local ok, e = pcall(btv.buf.lines, vw:bufnr(), 0, -1) \
         return (not ok) and tostring(e) or 'read the current buffer'",
    )
    .await;
    let err = err.as_str().unwrap_or_default().to_string();
    assert!(err.contains("doesn't exist yet"), "{err:?}");
}

#[tokio::test]
async fn buffer_local_autocmds_and_commands_refuse_a_view_buffer_that_does_not_exist_yet() {
    let (rpc, _incoming) = start().await;
    let errs = exec_lua(
        &rpc,
        "vw = btv.view.create{} \
         local out = {} \
         local ok1, e1 = pcall(btv.autocmd.create, 'BufEnter', \
           { buffer = vw:bufnr(), callback = function() end }) \
         out[1] = (not ok1) and tostring(e1) or 'registered' \
         local ok2, e2 = pcall(btv.user_command.buf_create, vw:bufnr(), 'Zed', function() end, {}) \
         out[2] = (not ok2) and tostring(e2) or 'registered' \
         return out",
    )
    .await;
    let Value::Array(errs) = errs else {
        panic!("expected a list, got {errs:?}")
    };
    for (what, e) in ["autocmd", "user command"].iter().zip(errs) {
        let e = e.as_str().unwrap_or_default().to_string();
        assert!(e.contains("doesn't exist yet"), "{what}: {e:?}");
    }
}

// `btv.keymap.set` takes the view itself as `buffer`. Every other buffer argument
// takes a number, and a view handle there must not read as some buffer that has no
// lines, maps or diagnostics, or register an autocmd or command that never runs.
#[tokio::test]
async fn the_buffer_apis_refuse_a_view_handle_in_place_of_its_number() {
    let (rpc, _incoming) = start().await;
    let errs = exec_lua(
        &rpc,
        "vw = btv.view.create{} \
         local out = {} \
         local function try(f) \
           local ok, e = pcall(f) \
           out[#out + 1] = (not ok) and tostring(e) or 'accepted' \
         end \
         try(function() return btv.buf.lines(vw, 0, -1, false) end) \
         try(function() return btv.keymap.buf_get(vw, 'n') end) \
         try(function() btv.keymap.del('n', 'Q', { buffer = vw }) end) \
         try(function() return btv.diagnostic.get(vw) end) \
         try(function() \
           btv.autocmd.create('BufEnter', { buffer = vw, callback = function() end }) \
         end) \
         try(function() btv.user_command.buf_create(vw, 'Zed', function() end, {}) end) \
         return out",
    )
    .await;
    let Value::Array(errs) = errs else {
        panic!("expected a list, got {errs:?}")
    };
    let apis = [
        "btv.buf.lines",
        "btv.keymap.buf_get",
        "btv.keymap.del",
        "btv.diagnostic.get",
        "btv.autocmd.create",
        "btv.user_command.buf_create",
    ];
    assert_eq!(errs.len(), apis.len());
    for (what, e) in apis.iter().zip(errs) {
        let e = e.as_str().unwrap_or_default().to_string();
        assert!(e.contains("view:bufnr()"), "{what}: {e:?}");
    }
}

#[tokio::test]
async fn a_map_bound_to_a_view_handle_lands_on_its_buffer_once_it_exists() {
    let (rpc, _incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"_G.hits = 0
           main = btv.win.current()
           vw = btv.view.create{}
           vw:set_lines{ "one", "two" }
           vw:mount{ split = "split" }
           btv.keymap.set("n", "Q", function() _G.hits = _G.hits + 1 end, { buffer = vw })"#,
    )
    .await;
    assert!(
        poll_true(
            &rpc,
            "for _, m in ipairs(btv.keymap.buf_get(0, 'n')) do \
               if m.lhs == 'Q' then return true end \
             end return false",
        )
        .await,
        "the map lands on the view's buffer once it exists"
    );
    feed_sync(&rpc, "Q").await;
    assert_eq!(
        lua_u64(&rpc, "return _G.hits").await,
        Some(1),
        "Q fires in the view"
    );
    exec_lua(&rpc, "btv.win.set_current(main)").await;
    feed_sync(&rpc, "Q").await;
    assert_eq!(
        lua_u64(&rpc, "return _G.hits").await,
        Some(1),
        "and only there: the map is the view's, not global"
    );
}

// ===== A component's ctx.bo / ctx.wo ===========================================
// Inside `setup` and the handlers both exist. With no buffer (deleted) or no window
// (closed, unmounted), a read or write has nowhere to go and raises, rather than
// reading `nil` or dropping the value without a word.

#[tokio::test]
async fn a_component_window_option_set_in_setup_lands_on_its_window() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"local C = btv.view.component({
             setup = function(ctx)
               _G.c = ctx
               ctx.wo.wrap = false
               ctx.wo.number = true
               return {}
             end,
             render = function() return { lines = { "one" } } end,
           })
           C.mount({ float = { width = 20, height = 3, grab = true } })"#,
    )
    .await;
    assert!(
        poll_true(
            &rpc,
            "local w = _G.c and _G.c.winid() \
             return w and vim.wo[w].wrap == false and vim.wo[w].number == true or false",
        )
        .await,
        "the setup-time window options reached the window"
    );
}

#[tokio::test]
async fn a_component_buffer_option_with_no_buffer_raises() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"local C = btv.view.component({
             setup = function(ctx) _G.c = ctx return {} end,
             render = function() return { lines = { "one" } } end,
           })
           C.mount({ split = "split" })"#,
    )
    .await;
    assert!(poll_true(&rpc, "return _G.c ~= nil and _G.c.bufnr() ~= false").await);
    feed_sync(&rpc, ":bd!<CR>").await;
    let errs = exec_lua(
        &rpc,
        "local ok1, e1 = pcall(function() _G.c.bo.shiftwidth = 3 end) \
         local ok2, e2 = pcall(function() return _G.c.bo.shiftwidth end) \
         return { (not ok1) and tostring(e1) or 'wrote', (not ok2) and tostring(e2) or 'read' }",
    )
    .await;
    let Value::Array(errs) = errs else {
        panic!("expected a list, got {errs:?}")
    };
    for (what, e) in ["write", "read"].iter().zip(errs) {
        let e = e.as_str().unwrap_or_default().to_string();
        assert!(e.contains("no buffer"), "{what}: {e:?}");
    }
}

#[tokio::test]
async fn a_component_window_option_with_no_window_raises() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"local C = btv.view.component({
             setup = function(ctx) _G.c = ctx return {} end,
             render = function() return { lines = { "one" } } end,
           })
           _G.inst = C.mount({ split = "split" })"#,
    )
    .await;
    assert!(poll_true(&rpc, "return _G.c ~= nil and _G.c.winid() ~= nil").await);
    exec_lua(&rpc, "_G.inst:close()").await;
    assert!(poll_true(&rpc, "return _G.c.winid() == nil").await);
    let errs = exec_lua(
        &rpc,
        "local ok1, e1 = pcall(function() _G.c.wo.wrap = false end) \
         local ok2, e2 = pcall(function() return _G.c.wo.wrap end) \
         return { (not ok1) and tostring(e1) or 'wrote', (not ok2) and tostring(e2) or 'read' }",
    )
    .await;
    let Value::Array(errs) = errs else {
        panic!("expected a list, got {errs:?}")
    };
    for (what, e) in ["write", "read"].iter().zip(errs) {
        let e = e.as_str().unwrap_or_default().to_string();
        assert!(e.contains("no window"), "{what}: {e:?}");
    }
}

#[tokio::test]
async fn buffer_option_setters_refuse_a_view_buffer_that_does_not_exist_yet() {
    let (rpc, _incoming) = start().await;
    let r = exec_lua(
        &rpc,
        r#"local before_local, before_global = btv.bo.shiftwidth, btv.go.shiftwidth
           vw = btv.view.create{}
           local out = {}
           local calls = {
             function() btv.buf.set_option(vw:bufnr(), "shiftwidth", 3) end,
             function() btv.option.set("shiftwidth", 3, { buf = vw:bufnr() }) end,
             function() return btv.buf.get_option(vw:bufnr(), "shiftwidth") end,
             function() return btv.option.get("shiftwidth", { buf = vw:bufnr() }) end,
           }
           for i, f in ipairs(calls) do
             local ok, e = pcall(f)
             out[i] = (not ok) and tostring(e) or ("went to the current buffer: " .. tostring(e))
           end
           out[#out + 1] = (btv.bo.shiftwidth == before_local and btv.go.shiftwidth == before_global)
             and "untouched" or "the current buffer / global value moved"
           return out"#,
    )
    .await;
    let Value::Array(r) = r else {
        panic!("expected a list, got {r:?}")
    };
    let (last, errs) = r.split_last().expect("results");
    for (i, e) in errs.iter().enumerate() {
        let e = e.as_str().unwrap_or_default().to_string();
        assert!(e.contains("doesn't exist yet"), "call {i}: {e:?}");
    }
    assert_eq!(last.as_str(), Some("untouched"));
}

#[tokio::test]
async fn clearing_autocmds_refuses_a_view_buffer_that_does_not_exist_yet() {
    let (rpc, _incoming) = start().await;
    let e = exec_lua(
        &rpc,
        "vw = btv.view.create{} \
         local ok, e = pcall(btv.autocmd.clear, { buffer = vw:bufnr() }) \
         return (not ok) and tostring(e) or 'cleared nothing, said nothing'",
    )
    .await;
    let e = e.as_str().unwrap_or_default().to_string();
    assert!(e.contains("doesn't exist yet"), "{e:?}");
}

#[tokio::test]
async fn lsp_bufnr_fields_refuse_a_view_buffer_that_does_not_exist_yet() {
    let (rpc, _incoming) = start().await;
    let r = exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           local out = {}
           local calls = {
             function() return btv.lsp.position_params({ bufnr = vw:bufnr() }) end,
             function() return btv.lsp.request("x", {}, function() end, { bufnr = vw:bufnr() }) end,
             function() return btv.lsp.start({ name = "probe", cmd = { "true" } }, { bufnr = vw:bufnr() }) end,
           }
           for i, f in ipairs(calls) do
             local ok, e = pcall(f)
             out[i] = (not ok) and tostring(e) or "acted on the current buffer"
           end
           return out"#,
    )
    .await;
    let Value::Array(r) = r else {
        panic!("expected a list, got {r:?}")
    };
    for (what, e) in ["position_params", "request", "start"].iter().zip(r) {
        let e = e.as_str().unwrap_or_default().to_string();
        assert!(e.contains("doesn't exist yet"), "{what}: {e:?}");
    }
}

#[tokio::test]
async fn a_map_bound_to_a_view_whose_buffer_is_gone_says_why() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"_G.notes = {}
           btv.notify = function(m) _G.notes[#_G.notes + 1] = tostring(m) end
           vw = btv.view.create{}
           vw:mount{ split = "split" }"#,
    )
    .await;
    assert!(poll_true(&rpc, "return vw:bufnr() ~= false").await);
    feed_sync(&rpc, ":bd!<CR>").await;
    exec_lua(
        &rpc,
        r#"btv.keymap.set("n", "Q", function() end, { buffer = vw })"#,
    )
    .await;
    assert!(
        poll_true(&rpc, "return #_G.notes > 0").await,
        "the failed bind is reported"
    );
    let note = exec_lua(&rpc, "return _G.notes[1]").await;
    let note = note.as_str().unwrap_or_default().to_string();
    assert!(note.contains("the view has no buffer"), "{note:?}");
}

#[tokio::test]
async fn a_map_bound_to_a_view_closed_before_its_buffer_comes_is_dropped_quietly() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"_G.notes = {}
           btv.notify = function(m) _G.notes[#_G.notes + 1] = tostring(m) end
           local vw = btv.view.create{}
           btv.keymap.set("n", "Q", function() end, { buffer = vw })
           vw:close()
           live = btv.view.create{}"#,
    )
    .await;
    assert!(poll_true(&rpc, "return live:bufnr() ~= false").await);
    for _ in 0..30 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        exec_lua(&rpc, "return 1").await;
    }
    let r = exec_lua(
        &rpc,
        r#"local o = {}
           for _, n in ipairs(_G.notes) do o[#o + 1] = n end
           for _, b in ipairs(btv.buf.list()) do
             for _, m in ipairs(btv.keymap.buf_get(b, "n")) do
               if m.lhs == "Q" then o[#o + 1] = "bound on " .. b end
             end
           end
           for _, m in ipairs(btv.keymap.get("n")) do
             if m.lhs == "Q" then o[#o + 1] = "bound globally" end
           end
           return table.concat(o, " | ")"#,
    )
    .await;
    assert_eq!(r.as_str(), Some(""), "nothing reported, nothing bound");
}

#[tokio::test]
async fn binding_a_map_to_a_closed_view_fails_loud() {
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, "vw = btv.view.create{}").await;
    assert!(poll_true(&rpc, "return vw:bufnr() ~= false").await);
    let e = exec_lua(
        &rpc,
        "vw:close() \
         local ok, e = pcall(btv.keymap.set, 'n', 'Q', function() end, { buffer = vw }) \
         return (not ok) and tostring(e) or 'accepted'",
    )
    .await;
    let e = e.as_str().unwrap_or_default().to_string();
    assert!(e.contains("the view is closed"), "{e:?}");
}

#[tokio::test]
async fn a_component_closed_before_its_surface_is_ready_is_not_a_setup_error() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"_G.notes = {}
           _G.setups = 0
           btv.notify = function(m) _G.notes[#_G.notes + 1] = tostring(m) end
           local C = btv.view.component({
             setup = function() _G.setups = _G.setups + 1 return {} end,
             render = function() return { lines = { "one" } } end,
           })
           -- Closed in the chunk that mounted it: its view's buffer never comes.
           C.mount({ split = "split" }):close()
           -- A second, live component: once it has set up, the first one's wait is over.
           _G.live = false
           local L = btv.view.component({
             setup = function() _G.live = true return {} end,
             render = function() return { lines = { "two" } } end,
           })
           L.mount({ split = "split" })"#,
    )
    .await;
    assert!(poll_true(&rpc, "return _G.live").await);
    // Past the first component's whole ready budget (200 ticks).
    for _ in 0..30 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        exec_lua(&rpc, "return 1").await;
    }
    let r = exec_lua(
        &rpc,
        "return tostring(_G.setups) .. ' ' .. table.concat(_G.notes, ' | ')",
    )
    .await;
    assert_eq!(r.as_str(), Some("0 "), "no setup, and nothing reported");
}

#[tokio::test]
async fn a_component_setup_error_from_a_rejected_wait_says_why() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"_G.notes = {}
           btv.notify = function(m) _G.notes[#_G.notes + 1] = tostring(m) end
           local C = btv.view.component({
             setup = function()
               btv.await(btv.wait_for(function() return false end,
                 { tries = 1, message = "the data never came" }))
               return {}
             end,
             render = function() return { lines = { "one" } } end,
           })
           C.mount({ split = "split" })"#,
    )
    .await;
    assert!(poll_true(&rpc, "return #_G.notes > 0").await);
    let note = exec_lua(&rpc, "return _G.notes[1]").await;
    let note = note.as_str().unwrap_or_default().to_string();
    assert!(note.contains("the data never came"), "{note:?}");
}

/// `set_topline` on the focused window holds, past where its cursor is: the cursor comes
/// into the view, as under the wheel, or the next frame would scroll back to it.
#[tokio::test]
async fn set_topline_holds_on_the_focused_window() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"local lines = {}
           for i = 1, 500 do lines[i] = "line " .. i end
           btv.buf.set_lines(0, 0, -1, true, lines)"#,
    )
    .await;
    exec_lua(&rpc, "btv.win.set_topline(0, 200)").await;
    exec_lua(&rpc, "return 1").await;
    let view = exec_lua(
        &rpc,
        "local v = btv.win.saveview(); return { v.topline, v.lnum }",
    )
    .await;
    let view = view.as_array().expect("a list");
    assert_eq!(view[0].as_i64(), Some(200), "the view held");
    assert!(
        view[1].as_i64().unwrap() >= 200,
        "the cursor came along: {view:?}"
    );
}

/// `set_leftcol` on the focused window holds: the cursor comes into the view, as under the
/// wheel, or the next frame would scroll back to the cursor.
#[tokio::test]
async fn set_leftcol_holds_on_the_focused_window() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"btv.wo[0].wrap = false; btv.buf.set_lines(0, 0, -1, true, { string.rep("abcdefghij", 40) })"#,
    )
    .await;
    exec_lua(&rpc, "btv.win.set_leftcol(0, 50)").await;
    exec_lua(&rpc, "return 1").await;
    let left = exec_lua(&rpc, "return btv.win.saveview().leftcol").await;
    assert_eq!(left.as_i64(), Some(50));
    let col = exec_lua(&rpc, "return btv.win.saveview().col").await;
    assert!(
        col.as_i64().unwrap() >= 50,
        "the cursor came along: {col:?}"
    );
}

/// `mount{ here = true }` takes the window that's current as it's applied, not the one Lua
/// last heard of: closing the view showing there and mounting another in one chunk would
/// otherwise aim at a window that's gone, and the view never shows.
#[tokio::test]
async fn mount_here_after_closing_in_the_same_chunk() {
    let (rpc, _incoming) = start().await;
    exec_lua(
        &rpc,
        r#"a = btv.view.create({ name = "a" }); a:set_lines({ "a" }); a:mount({ here = true })
           b = btv.view.create({ name = "b" }); b:set_lines({ "b" }); b:mount({ split = "vsplit" }); a:focus()"#,
    )
    .await;
    exec_lua(&rpc, "return 1").await;
    exec_lua(
        &rpc,
        r#"a:close(); b:close()
           c = btv.view.create({ name = "c" }); c:set_lines({ "c" }); c:mount({ here = true })"#,
    )
    .await;
    assert!(
        poll_true(&rpc, "return c:winid() ~= nil").await,
        "the view shows"
    );
    let shown = exec_lua(&rpc, "return btv.buf.lines(0, 0, -1)[1]").await;
    assert_eq!(shown.as_str(), Some("c"));
    assert_eq!(win_count(&rpc).await, 1);
}

/// The `x` of the window whose first painted line is `first`, from a redraw.
fn window_x(map: &[(Value, Value)], first: &str) -> Option<u64> {
    map_get(map, "windows")?.as_array()?.iter().find_map(|w| {
        let Value::Map(w) = w else { return None };
        let lines = map_get(w, "lines")?.as_array()?;
        if lines.first()?.as_str()? != first {
            return None;
        }
        let Value::Map(rect) = map_get(w, "rect")? else {
            return None;
        };
        map_get(rect, "x")?.as_u64()
    })
}

/// `split = "right"` puts the view right of the current window (vim's `:vsplit` opens
/// on the left, as `"vsplit"` and `"left"` still do), and the view takes the focus. A
/// plugin showing something beside the user's buffer keeps that buffer where it was.
/// An unknown keyword is refused.
#[tokio::test]
async fn view_mounts_right_of_the_current_window() {
    let (rpc, mut incoming) = start().await;
    feed_sync(&rpc, "imain<Esc>").await;
    exec_lua(
        &rpc,
        r#"vw = btv.view.create{}
           vw:set_lines{ "one", "two" }
           vw:mount{ split = "right" }"#,
    )
    .await;
    assert_eq!(win_count(&rpc).await, 2, "the split added a window");
    assert_eq!(
        lines(&rpc).await,
        vec!["one", "two"],
        "the view has the focus"
    );
    let map = latest(&mut incoming);
    let (main, view) = (window_x(&map, "main"), window_x(&map, "one"));
    assert!(
        matches!((main, view), (Some(m), Some(v)) if v > m),
        "the view is right of the buffer: main x {main:?}, view x {view:?}"
    );
    let refused = exec_lua(
        &rpc,
        r#"local said
           local notify = btv.notify
           btv.notify = function(m) said = m end
           btv.view.create{}:mount{ split = "sideways" }
           btv.notify = notify
           return said"#,
    )
    .await;
    assert!(
        refused.as_str().is_some_and(|s| s.contains("sideways")),
        "{refused:?}"
    );
}
