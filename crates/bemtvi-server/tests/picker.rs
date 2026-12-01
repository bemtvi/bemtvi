//! Behavior tests for `btv.picker` — the fuzzy finder over the unified float-list
//! widget (`docs/specs/2026-06-14-btv-ui-float-widget.md`, Phase 2: the prompt
//! input-grab, the Rust matcher, dynamic-source forwarding, generation tokens).
//!
//! Black-box like the rest: a real server sources an `init.lua`, the picker is
//! driven over the same msgpack-RPC a UI uses, and the assertions are on the
//! projected `menu` redraw surface (rows, selected, query, match spans) and on the
//! `confirm` side effects read back through `nvim_exec_lua`.
//!
//! Most sources here are custom **in-memory** drivers (no process spawn), so the
//! suite is hermetic — it never depends on `rg` being installed. The two exceptions
//! drive the shipped `files`/`live_grep` sources over a temp tree to pin their
//! *unrestricted* search (ignored + hidden files in, `.git` out); they stay hermetic
//! because every leg of those sources' fallback chain enumerates the same set,
//! whichever binary the machine happens to have.

use bemtvi_rpc::{Incoming, Rpc};
use bemtvi_server::ServerInit;
use bemtvi_test_harness::{
    attach, command, cursor, drain_to_latest_redraw, exec_lua, feed, feed_mouse, feed_mouse_mod,
    lines, map_get, menu_items, menu_of, poll_menu, q, serial_lock, spawn, temp_dir,
};
use rmpv::Value;
use tokio::sync::mpsc::UnboundedReceiver;

async fn start(dir: &std::path::Path, init_lua: &str) -> (Rpc, UnboundedReceiver<Incoming>) {
    std::fs::write(dir.join("init.lua"), init_lua).expect("write init.lua");
    let init = ServerInit {
        config_dir: Some(dir.to_path_buf()),
        runtimepath: vec![dir.to_path_buf()],
        ..Default::default()
    };
    let (rpc, incoming) = spawn(init);
    attach(&rpc, 80, 24).await;
    (rpc, incoming)
}

/// The `region` string of every window painted in a redraw map (`"main"` /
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

/// The menu's highlighted row, as a (windowed) view index.
fn menu_selected(menu: &[(Value, Value)]) -> Option<u64> {
    map_get(menu, "selected").and_then(Value::as_u64)
}

/// The menu's per-row `marked` flags (multi-select), in visible order.
fn menu_marked(menu: &[(Value, Value)]) -> Vec<bool> {
    match map_get(menu, "marked") {
        Some(Value::Array(a)) => a.iter().map(|v| v.as_bool().unwrap_or(false)).collect(),
        _ => Vec::new(),
    }
}

/// Resolve the `menu.styles[region]` palette id against the frame's top-level
/// `styles` palette and return its `attr` (`"fg"` / `"bg"`) color as `0xRRGGBB`,
/// or `None` when the region (or attribute) is absent.
fn menu_style_color(map: &[(Value, Value)], region: &str, attr: &str) -> Option<u32> {
    let menu = match map_get(map, "menu") {
        Some(Value::Map(m)) => m,
        _ => return None,
    };
    let styles = match map_get(menu, "styles") {
        Some(Value::Map(s)) => s,
        _ => return None,
    };
    let id = map_get(styles, region)?.as_u64()? as usize;
    let palette = match map_get(map, "styles") {
        Some(Value::Array(a)) => a,
        _ => return None,
    };
    match palette.get(id)? {
        Value::Map(style) => map_get(style, attr)?.as_u64().map(|n| n as u32),
        _ => None,
    }
}

/// The fuzzy picker resolves its colors from telescope's highlight groups so a
/// colorscheme themes it automatically: `TelescopeSelection` tints the selected
/// row, `TelescopeMatching` the matched characters, `TelescopeBorder` the box. The
/// server resolves them to `menu.styles` palette ids (each with a fallback chain),
/// so no client hardcodes the popup look.
#[tokio::test]
async fn picker_styles_resolve_from_telescope_groups() {
    let dir = temp_dir("picker_telescope_style");
    let init = format!(
        "vim.api.nvim_set_hl(0, 'TelescopeSelection', {{ bg = '#313244' }})\n\
         vim.api.nvim_set_hl(0, 'TelescopeMatching',  {{ fg = '#f9e2af', bold = true }})\n\
         vim.api.nvim_set_hl(0, 'TelescopeBorder',    {{ fg = '#585b70' }})\n{STATIC_SRC}"
    );
    let (rpc, mut incoming) = start(&dir, &init).await;

    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "ap");
    let map = poll_menu(&rpc, &mut incoming).await.expect("filtered menu");

    assert_eq!(
        menu_style_color(&map, "sel", "bg"),
        Some(0x0031_3244),
        "the selected row uses TelescopeSelection's bg"
    );
    assert_eq!(
        menu_style_color(&map, "match", "fg"),
        Some(0x00f9_e2af),
        "matched characters use TelescopeMatching's fg"
    );
    assert_eq!(
        menu_style_color(&map, "border", "fg"),
        Some(0x0058_5b70),
        "the box border uses TelescopeBorder's fg"
    );
}

/// Register a static source over a fixed list of `{ text=… }` items.
const STATIC_SRC: &str = r#"
btv.picker.source {
  name = "fruits",
  items = function(ctx)
    for _, t in ipairs({ "apple", "apricot", "banana", "cherry" }) do
      ctx.push { text = t, fruit = t }
    end
  end,
  confirm = function(item) _G.picked = item.fruit end,
}
"#;

#[tokio::test]
async fn static_source_streams_then_fuzzy_filters_without_touching_the_buffer() {
    let dir = temp_dir("picker_static_filter");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    exec_lua(&rpc, "btv.picker.open('fruits')").await;

    // All four candidates show on open (no query yet).
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    assert_eq!(
        menu_items(&menu),
        vec!["apple", "apricot", "banana", "cherry"]
    );

    // Type "ap": the prompt grabs the keys (the document buffer is untouched) and
    // the Rust matcher narrows to the two "ap…" fruits.
    feed(&rpc, "ap");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("filtered menu"));
    assert_eq!(menu_items(&menu), vec!["apple", "apricot"]);

    // The keystrokes never reached the document.
    assert_eq!(lines(&rpc).await, vec![""]);

    // The prompt surface carries the live query.
    assert_eq!(
        map_get(&menu, "query").and_then(Value::as_str),
        Some("ap"),
        "menu projects the prompt query"
    );
}

#[tokio::test]
async fn open_with_an_initial_query_opens_already_filtered() {
    // `btv.picker.open(name, { query = "ap" })` pre-fills the prompt and kicks the
    // gen-0 run with that query, so the picker opens already narrowed (the seam the
    // cmdline file picker rides — `:e src/ed<Tab>` carries `src/ed` into the box)
    // with the caret parked at the end of the seed.
    let dir = temp_dir("picker_seeded_query");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    exec_lua(&rpc, "btv.picker.open('fruits', { query = 'ap' })").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));

    assert_eq!(
        menu_items(&menu),
        vec!["apple", "apricot"],
        "the seeded query filters the very first frame"
    );
    assert_eq!(
        map_get(&menu, "query").and_then(Value::as_str),
        Some("ap"),
        "the prompt shows the seed"
    );
    assert_eq!(
        map_get(&menu, "query_cursor").and_then(Value::as_u64),
        Some(2),
        "the caret parks at the end of the seed so typing appends"
    );

    // Backspacing the seed widens the list — the seed is ordinary prompt text.
    feed(&rpc, "<BS>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("widened"));
    assert_eq!(menu_items(&menu), vec!["apple", "apricot", "banana"]);
}

#[tokio::test]
async fn open_with_a_title_projects_it_on_the_box() {
    // `btv.picker.open(name, { title = … })` puts a title on the picker box's top
    // border; it crosses the wire on the `menu` map for the clients to render.
    let dir = temp_dir("picker_title");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    exec_lua(
        &rpc,
        "btv.picker.open('fruits', { title = 'Pick a fruit' })",
    )
    .await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    assert_eq!(
        map_get(&menu, "title").and_then(Value::as_str),
        Some("Pick a fruit"),
        "the picker projects its box title"
    );

    // A title-less open carries no title key (so the clients draw a plain border).
    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu reopens"));
    assert_eq!(map_get(&menu, "title"), None, "no title key when unset");
}

#[tokio::test]
async fn built_in_sources_carry_titles() {
    // The shipped sources name themselves on the box (telescope-style).
    let dir = temp_dir("picker_builtin_titles");
    let (rpc, _incoming) = start(&dir, "-- defaults only").await;
    let titles = exec_lua(
        &rpc,
        "local s = btv.picker._sources\n\
         return (s.files_git.title or '?') .. '|' .. (s.files.title or '?')\n\
           .. '|' .. (s.live_grep_git.title or '?') .. '|' .. (s.live_grep.title or '?')\n\
           .. '|' .. (s.buffers.title or '?')",
    )
    .await;
    assert_eq!(
        titles.as_str(),
        Some("Find Files|Find All Files|Live Grep|Live Grep (All Files)|Buffers"),
        "the built-in pickers are titled"
    );
}

#[tokio::test]
async fn multiselect_false_disables_tab_marking() {
    // `btv.picker.open(name, { multiselect = false })` makes `<Tab>` a no-op — a
    // single-choice picker (the cmdline file completer rides this).
    let dir = temp_dir("picker_multiselect_off");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    exec_lua(&rpc, "btv.picker.open('fruits', { multiselect = false })").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "<Tab>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("after <Tab>"));
    assert!(
        menu_marked(&menu).iter().all(|&m| !m),
        "no row is marked when multiselect is off: {:?}",
        menu_marked(&menu)
    );

    // The default (multiselect on) still marks — proving the flag is what changed it.
    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    poll_menu(&rpc, &mut incoming).await.expect("reopens");
    feed(&rpc, "<Tab>");
    let menu = poll_menu(&rpc, &mut incoming).await.expect("after <Tab>");
    let menu = menu_of(&menu);
    assert!(
        menu_marked(&menu).iter().any(|&m| m),
        "the default picker marks on <Tab>: {:?}",
        menu_marked(&menu)
    );
}

/// A picker is an EDITOR-LEVEL overlay: its box is sized and centered over the
/// WHOLE editor, not the focused window. With a vertical split the focused pane is
/// only ~half the width, yet the picker must keep its full-editor width and be
/// flagged `editor_relative` so the client floats it over the entire editor (not
/// squeezed into the active pane). Before the fix the geometry was computed against
/// the focused window's text area, so the box shrank to the split pane and anchored
/// inside it.
#[tokio::test]
async fn picker_overlays_the_whole_editor_not_the_focused_window() {
    let dir = temp_dir("picker_overlay_editor");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    // Split vertically so the focused window is ~40 cols wide (half of the 80-col
    // editor). A window-confined picker would size against this narrow pane.
    command(&rpc, "vsplit").await;

    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));

    // Default width is ~80% of the 80-col EDITOR (round(80 * 0.8) = 64), far wider
    // than the ~40-col focused window could hold (~32). This is the headline symptom.
    assert_eq!(
        map_get(&menu, "width").and_then(Value::as_u64),
        Some(64),
        "picker spans ~80% of the whole editor, not the ~40-col split pane",
    );
    // The outer box (width + 2 border = 66) is centered over the whole 80-col
    // editor: col = (80 - 66) / 2 = 7. A window-anchored box would center within the
    // ~40-col pane (and the client would offset it by the pane origin).
    assert_eq!(map_get(&menu, "col").and_then(Value::as_u64), Some(7));
    // Flagged editor-relative so every client anchors it to the windows area (the
    // whole editor), not the focused window's text inner.
    assert_eq!(
        map_get(&menu, "editor_relative").and_then(Value::as_bool),
        Some(true),
        "picker is flagged editor-relative so it floats over the whole editor",
    );
}

/// The editor-relative picker's **mouse hit-test** is editor-absolute too: with the
/// focused window offset into the editor (the right pane of a vsplit, origin ~col 40),
/// a click on a list row — addressed in global cells, where the box is centered over
/// the WHOLE editor — must still land on that row. Before the fix the hit-test rebased
/// the box onto the focused pane, so a click on the (editor-centered) box missed.
#[tokio::test]
async fn clicking_a_picker_row_in_a_split_hits_via_editor_absolute_geometry() {
    let dir = temp_dir("picker_mouse_split");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;
    command(&rpc, "set nonumber norelativenumber").await;
    // Split vertically and focus the RIGHT pane, so the focused window's origin is
    // well into the editor (~col 40) — not the (0,0) a single window would have.
    // `:vsplit` focuses the new window, on the left, so move to the other one.
    command(&rpc, "vsplit").await;
    let left = exec_lua(&rpc, "return vim.api.nvim_get_current_win()").await;
    exec_lua(
        &rpc,
        "local cur = vim.api.nvim_get_current_win() \
         for _, w in ipairs(vim.api.nvim_list_wins()) do \
           if w ~= cur then btv.win.set_current(w) return end \
         end",
    )
    .await;
    assert_ne!(
        exec_lua(&rpc, "return vim.api.nvim_get_current_win()").await,
        left,
        "the right pane has focus, or this test can't tell the anchors apart",
    );

    exec_lua(&rpc, "_G.picked = nil; btv.picker.open('fruits')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    // The box is editor-absolute and centered over the whole editor, not the pane.
    assert_eq!(
        map_get(&menu, "editor_relative").and_then(Value::as_bool),
        Some(true),
    );

    // Click the third row ("banana") at its GLOBAL cell: the hit-test inverts the
    // same editor-absolute geometry, so the row highlights.
    let (r, c) = list_cell(&menu, 2);
    feed_mouse(&rpc, "left", "press", r, c);
    let menu = menu_of(
        &poll_menu(&rpc, &mut incoming)
            .await
            .expect("redraw after click"),
    );
    assert_eq!(
        menu_u64(&menu, "selected"),
        2,
        "the clicked row highlights — the hit-test is editor-absolute",
    );
    // A second click on the highlighted row confirms it.
    feed_mouse(&rpc, "left", "press", r, c);
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_str(),
        Some("banana"),
        "clicking the highlighted row confirms it",
    );
}

/// Poll the focused window's non-empty rendered rows until there are `want` of them
/// — a picker `<C-q>` send schedules its named-list dock tab open a couple ticks
/// later (and focuses it), so its rendered rows appear there.
async fn poll_sent_rows(rpc: &Rpc, want: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for _ in 0..200 {
        rows = lines(rpc)
            .await
            .into_iter()
            .filter(|l| !l.is_empty())
            .collect();
        if rows.len() == want {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    rows
}

/// Phase 4: `<C-q>` sends the picker's **current (filtered)** results to a
/// window-independent **named list** keyed `<picker>:<query>` (so each distinct
/// search is its own persistent dock tab). With `'qfdock'` on (the default), it opens
/// as a bottom-dock tab and `<CR>` on an entry jumps into the main layer. Only the
/// rows matching the live query are sent, not every candidate.
#[tokio::test]
async fn ctrl_q_sends_filtered_results_to_a_named_dock_list() {
    let dir = temp_dir("picker_send_loclist");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "one\ntwo\nthree\n").expect("write a");
    std::fs::write(&b, "x\ny\nz\n").expect("write b");
    let src = format!(
        r#"
btv.picker.source {{
  name = "locs",
  items = function(ctx)
    ctx.push {{ text = "foo one", path = "{a}", row = 1, col = 1 }}
    ctx.push {{ text = "foo two", path = "{b}", row = 2, col = 1 }}
    ctx.push {{ text = "bar three", path = "{a}", row = 3, col = 1 }}
  end,
}}
"#,
        a = q(&a),
        b = q(&b),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('locs')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    // Filter to the two "foo" rows (the matcher drops "bar three").
    feed(&rpc, "foo");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("filtered menu"));
    assert_eq!(menu_items(&menu), vec!["foo one", "foo two"]);

    // <C-q>: send only those filtered rows to the named list `locs:foo`, which opens
    // as its own dock tab (focused). Its rendered rows are the two filtered entries
    // (not "bar three"); each renders as `file|row col col| text`.
    feed(&rpc, "<C-q>");
    let rows = poll_sent_rows(&rpc, 2).await;
    assert!(
        rows.len() == 2 && rows[0].ends_with("| foo one") && rows[1].ends_with("| foo two"),
        "only the filtered results were sent, got {rows:?}"
    );

    // It opened as a bottom-dock tab (the default bemtvi way).
    let rd = drain_to_latest_redraw(&mut incoming, |_| true).expect("a redraw");
    assert!(
        regions(&rd).iter().any(|r| r == "dock_bottom"),
        "results opened in the bottom dock, got {:?}",
        regions(&rd)
    );

    // <CR> on the first entry jumps into its file, in the main layer.
    feed(&rpc, "<CR>");
    bemtvi_test_harness::barrier(&rpc).await;
    assert_eq!(
        lines(&rpc).await,
        vec!["one", "two", "three"],
        "jumped into the first entry's file (main layer)"
    );
    assert_eq!(cursor(&rpc).await.0, 1, "landed on the entry's line");
}

/// Phase 5: `<Tab>` multi-selects picker rows (marking them and advancing), the
/// marks project into the `menu` redraw, and `<C-q>` then sends **only the marked**
/// rows to the named list (telescope's send-selected). The marks survive even if
/// the cursor is elsewhere.
#[tokio::test]
async fn tab_marks_rows_and_ctrl_q_sends_only_the_marked() {
    let dir = temp_dir("picker_multiselect");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "one\ntwo\nthree\n").expect("write a");
    std::fs::write(&b, "x\ny\nz\n").expect("write b");
    let src = format!(
        r#"
btv.picker.source {{
  name = "locs",
  items = function(ctx)
    ctx.push {{ text = "alpha", path = "{a}", row = 1, col = 1 }}
    ctx.push {{ text = "beta", path = "{b}", row = 2, col = 1 }}
    ctx.push {{ text = "gamma", path = "{a}", row = 3, col = 1 }}
  end,
}}
"#,
        a = q(&a),
        b = q(&b),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('locs')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    // <Tab> marks the current row and advances: mark "alpha", then "beta".
    feed(&rpc, "<Tab>");
    feed(&rpc, "<Tab>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("marked menu"));
    assert_eq!(
        menu_marked(&menu),
        vec![true, true, false],
        "alpha and beta are marked, gamma is not"
    );

    // <C-q> sends only the marked rows (not gamma) to the named list, in mark order.
    feed(&rpc, "<C-q>");
    let rows = poll_sent_rows(&rpc, 2).await;
    assert!(
        rows.len() == 2 && rows[0].ends_with("| alpha") && rows[1].ends_with("| beta"),
        "only the marked rows were sent, in mark order, got {rows:?}"
    );
}

#[tokio::test]
async fn confirm_runs_the_source_confirm_with_the_chosen_item() {
    let dir = temp_dir("picker_confirm");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    exec_lua(&rpc, "_G.picked = nil; btv.picker.open('fruits')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    // Move down one (apple -> apricot) and confirm.
    feed(&rpc, "<C-n>");
    feed(&rpc, "<CR>");

    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_str(),
        Some("apricot"),
        "confirm received the highlighted item with its original fields"
    );
}

#[tokio::test]
async fn escape_closes_the_picker_without_confirming() {
    let dir = temp_dir("picker_escape");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    exec_lua(&rpc, "_G.picked = 'unset'; btv.picker.open('fruits')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    feed(&rpc, "<Esc>");

    // No confirm fired, and the widget is gone (no menu in the next redraw).
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_str(),
        Some("unset")
    );
    assert_eq!(
        exec_lua(&rpc, "return btv._picker == nil").await,
        Value::Boolean(true),
        "the active picker is cleared on cancel"
    );
}

#[tokio::test]
async fn dynamic_source_reruns_on_each_query_edit() {
    // A dynamic source bypasses the matcher: it produces rows from the query
    // itself, so re-running it per edit is observable in the rows.
    let dir = temp_dir("picker_dynamic");
    let src = r#"
btv.picker.source {
  name = "echo",
  dynamic = true,
  debounce = 0,                              -- run immediately (test the re-run, not the debounce)
  items = function(ctx)
    if ctx.query ~= "" then
      ctx.push { text = ctx.query .. "-1", q = ctx.query }
      ctx.push { text = ctx.query .. "-2", q = ctx.query }
    end
  end,
  confirm = function(item) _G.picked = item.q end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;

    exec_lua(&rpc, "btv.picker.open('echo')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    feed(&rpc, "ab");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu for 'ab'"));
    assert_eq!(
        menu_items(&menu),
        vec!["ab-1", "ab-2"],
        "the dynamic source re-ran for the live query, replacing stale rows"
    );

    // Confirm hands the source the item built for the *current* query.
    feed(&rpc, "<CR>");
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_str(),
        Some("ab")
    );
}

#[tokio::test]
async fn dynamic_source_is_debounced_rapid_typing_runs_once() {
    // A dynamic source must NOT spawn per keystroke. Typing several chars in one
    // input batch produces several query edits, but the debounce coalesces them
    // into a single source run for the final query — the fix for "live grep runs a
    // process on every key". `items` counts its invocations in `_G.runs`.
    let dir = temp_dir("picker_debounce");
    let src = r#"
btv.picker.source {
  name = "counted",
  dynamic = true,
  debounce = 60,
  items = function(ctx)
    if ctx.query ~= "" then
      _G.runs = (_G.runs or 0) + 1
      ctx.push { text = ctx.query }
    end
  end,
  confirm = function(item) end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "_G.runs = 0; btv.picker.open('counted')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    // Feed three chars as one batch → three query edits (gen 1/2/3) in one tick.
    // Only the last survives the debounce, so the source runs exactly once.
    feed(&rpc, "abc");
    // Before the debounce elapses, nothing has run yet.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.runs").await.as_u64(),
        Some(0),
        "the source has not run before the debounce elapses"
    );

    // After the debounce fires, the menu fills — poll until the rows arrive (the
    // open-but-empty menu shows before the debounced run completes).
    let mut items = Vec::new();
    for _ in 0..60 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            items = menu_items(&menu_of(&map));
            if !items.is_empty() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(items, vec!["abc"], "one run, for the final query");
    assert_eq!(
        exec_lua(&rpc, "return _G.runs").await.as_u64(),
        Some(1),
        "rapid typing across three keys ran the source exactly once, not three times"
    );
}

#[tokio::test]
async fn debounce_default_is_250_and_overridable_per_open() {
    let dir = temp_dir("picker_debounce_cfg");
    // The source asks for a very long debounce; the per-open override must win.
    let src = r#"
btv.picker.source {
  name = "echo",
  dynamic = true,
  debounce = 100000,                         -- would never fire within the test
  items = function(ctx)
    if ctx.query ~= "" then ctx.push { text = ctx.query } end
  end,
  confirm = function(item) end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;

    // The shipped global default is 250ms.
    assert_eq!(
        exec_lua(&rpc, "return btv.picker.debounce").await.as_u64(),
        Some(250),
        "the global default debounce is 250ms"
    );

    // Per-open `debounce = 0` overrides the source's 100000ms → the run is immediate.
    exec_lua(&rpc, "btv.picker.open('echo', { debounce = 0 })").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "hi");
    let mut items = Vec::new();
    for _ in 0..40 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            items = menu_items(&menu_of(&map));
            if !items.is_empty() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        items,
        vec!["hi"],
        "per-open debounce=0 overrode the source's huge debounce and ran immediately"
    );
}

#[tokio::test]
async fn scrolling_past_the_window_tracks_the_selection() {
    // A list taller than the box scrolls: moving the selection down past the visible
    // window keeps it on screen (wire `selected` stays within the window), and
    // confirm resolves the globally-selected item — not the windowed index.
    let dir = temp_dir("picker_scroll");
    let src = r#"
btv.picker.source {
  name = "many",
  items = function(ctx)
    for i = 1, 50 do ctx.push { text = string.format("row-%02d", i), n = i } end
  end,
  confirm = function(item) _G.picked = item.n end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('many')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    let list_rows = menu_items(&menu).len();
    assert!(
        list_rows < 50,
        "the box shows only a window of the 50 rows ({list_rows})"
    );

    // Move the selection down 30 times — well past the first window.
    for _ in 0..30 {
        feed(&rpc, "<C-n>");
    }
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("scrolled"));
    let sel = map_get(&menu, "selected").and_then(Value::as_u64).unwrap() as usize;
    let items = menu_items(&menu);
    assert!(sel < items.len(), "selected stays within the sent window");
    assert_eq!(
        items[sel], "row-31",
        "the 31st row (0-based 30) is the highlighted, scrolled-into-view row"
    );

    feed(&rpc, "<CR>");
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_u64(),
        Some(31),
        "confirm resolved the globally-selected item, not the window index"
    );
}

#[tokio::test]
async fn scales_to_100k_candidates_and_windows_the_projection() {
    // A 100k-element static source must open, fuzzy-filter, and confirm fast — and
    // the redraw must carry only the visible WINDOW of rows, never the whole list.
    let dir = temp_dir("picker_100k");
    let src = r#"
btv.picker.source {
  name = "huge",
  items = function(ctx)
    for i = 1, 100000 do ctx.push { text = "item-" .. i, n = i } end
  end,
  confirm = function(item) _G.picked = item.n end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;

    let opened = std::time::Instant::now();
    exec_lua(&rpc, "btv.picker.open('huge')").await;
    // Poll until all 100k have streamed in (total reflects the full set).
    let mut total = 0u64;
    for _ in 0..100 {
        total = exec_lua(&rpc, "return btv._picker and btv._picker.nitems or 0")
            .await
            .as_u64()
            .unwrap_or(0);
        if total >= 100000 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(total, 100000, "all 100k candidates streamed in");
    assert!(
        opened.elapsed() < std::time::Duration::from_secs(10),
        "100k stream+render stayed responsive ({:?})",
        opened.elapsed()
    );

    // The redraw carries only the visible window, not 100k rows.
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let shown = match map_get(&menu, "items") {
        Some(Value::Array(a)) => a.len(),
        _ => panic!("no items"),
    };
    assert!(
        shown < 100,
        "only the visible window is sent ({shown} rows), not all 100k"
    );

    // Fuzzy-filter to a unique item and confirm it — matcher considers all 100k.
    feed(&rpc, "item-99999");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("filtered"));
    assert_eq!(
        menu_items(&menu)[0],
        "item-99999",
        "the 100k matcher found it"
    );
    feed(&rpc, "<CR>");
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_u64(),
        Some(99999),
        "confirm resolved the chosen item across the 100k set"
    );
}

#[tokio::test]
async fn old_results_stay_visible_until_the_new_search_returns() {
    // While a debounced search is in flight the previous results MUST remain on
    // screen — the list never flashes empty on a keystroke. A no-match query clears
    // only once its search completes (`done`).
    let dir = temp_dir("picker_persist");
    let src = r#"
btv.picker.source {
  name = "deferred",
  dynamic = true,
  debounce = 0,
  items = function(ctx)
    -- Only "hit" yields a result; defer both the ctx.push and completion so the
    -- in-flight window is observable — the source returns a promise that resolves
    -- (= done) when the timer fires.
    return btv.promise.new(function(resolve)
      btv.timer(function()
        if ctx.query == "hit" then ctx.push { text = "FOUND:" .. ctx.query } end
        resolve()
      end, 60)
    end)
  end,
  confirm = function(item) end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('deferred')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    // First query "hit" → after its 60ms run, the row appears.
    feed(&rpc, "hit");
    let mut items = Vec::new();
    for _ in 0..60 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            items = menu_items(&menu_of(&map));
            if !items.is_empty() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(items, vec!["FOUND:hit"], "first query's result is shown");

    // Type more (query becomes "hitx", which has no match). DURING the new search's
    // in-flight window the old "FOUND:hit" row must still be visible (not flashed
    // empty by the keystroke).
    feed(&rpc, "x");
    tokio::time::sleep(std::time::Duration::from_millis(20)).await; // < the 60ms run
    let menu = menu_of(
        &poll_menu(&rpc, &mut incoming)
            .await
            .expect("in-flight menu"),
    );
    assert_eq!(
        menu_items(&menu),
        vec!["FOUND:hit"],
        "the previous result stays while the new search runs"
    );
    assert_eq!(
        map_get(&menu, "query").and_then(Value::as_str),
        Some("hitx"),
        "the prompt already shows the new query"
    );

    // Once the no-match search completes, the stale row clears.
    let mut cleared = false;
    for _ in 0..60 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            if menu_items(&menu_of(&map)).is_empty() {
                cleared = true;
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        cleared,
        "a no-match query clears the stale results once its search finishes"
    );
}

#[tokio::test]
async fn streaming_source_appears_as_rows_arrive() {
    // A source that streams via `btv.run_stream` (the async-iterator path):
    // `printf` (coreutils) emits three lines, which arrive as picker rows. The newlines
    // are printf's own `\n` escapes, not raw newlines in argv (an MSYS `printf` on
    // Windows splits its command line at a raw newline and prints only `one`). Proves
    // the streaming primitive end-to-end, not just the synchronous ctx.push path.
    let dir = temp_dir("picker_stream");
    let src = r#"
btv.picker.source {
  name = "stream",
  items = btv.async(function(ctx)
    for batch in btv.await_each(btv.run_stream { cmd = "printf", args = { "one\\ntwo\\nthree\\n" } }) do
      for _, l in ipairs(batch) do
        if l ~= "" then ctx.push { text = l } end
      end
    end
  end),
  confirm = function(item) _G.picked = item.text end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('stream')").await;

    // Poll until all three streamed rows have landed.
    let mut items = Vec::new();
    for _ in 0..60 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            items = menu_items(&menu_of(&map));
            if items.len() == 3 {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        items,
        vec!["one", "two", "three"],
        "the three streamed lines arrived as rows"
    );

    // Fuzzy-filter the streamed list and confirm.
    feed(&rpc, "thr");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("filtered"));
    assert_eq!(menu_items(&menu), vec!["three"]);
    feed(&rpc, "<CR>");
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_str(),
        Some("three")
    );
}

#[tokio::test]
async fn a_stale_generation_push_is_dropped() {
    // A dynamic source whose ctx.push is *deferred* (a timer) carries the generation
    // of the query that scheduled it. Typing past that query (bumping the
    // generation) must drop the late ctx.push so a superseded query's rows never show.
    let dir = temp_dir("picker_stale");
    let src = r#"
btv.picker.source {
  name = "deferred",
  dynamic = true,
  debounce = 0,                              -- isolate the generation gate from the debounce
  items = function(ctx)
    if ctx.query == "" then return end
    -- Push one row for this query, but only after a delay — by which time a
    -- faster typist may have moved the generation on.
    return btv.promise.new(function(resolve)
      btv.timer(function()
        ctx.push { text = "row:" .. ctx.query }
        resolve()
      end, 40)
    end)
  end,
  confirm = function(item) _G.picked = item.text end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('deferred')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    // Type "a" then immediately "b": the gen-1 ("a") deferred ctx.push must be dropped;
    // only the gen-2 ("ab") row may appear.
    feed(&rpc, "a");
    feed(&rpc, "b");

    // Wait for the deferred pushes to fire.
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("settled menu"));
    let items = menu_items(&menu);
    assert!(
        !items.iter().any(|i| i == "row:a"),
        "the stale gen-1 row must never appear, got {items:?}"
    );
    assert_eq!(
        map_get(&menu, "query").and_then(Value::as_str),
        Some("ab"),
        "the live query is 'ab'"
    );
}

#[tokio::test]
async fn narrowing_a_dynamic_query_to_zero_results_clears_the_stale_rows() {
    // A dynamic source that matched a broad query ("AAA") and then matches NOTHING
    // for the narrowed one ("AAA_BBB") must end up showing an EMPTY list — the rows
    // of the earlier query are stale and must not stay on screen. The rows survive
    // only *while* the new search is in flight; its completion (`done()`) settles
    // them away.
    let dir = temp_dir("picker_narrow_empty");
    let src = r#"
btv.picker.source {
  name = "narrow",
  dynamic = true,
  debounce = 10,
  items = btv.async(function(ctx)
    if ctx.query == "AAA" then
      ctx.push { text = "hit-1" }
      ctx.push { text = "hit-2" }
    end
  end),
  confirm = function(item) end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('narrow')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    // The broad query matches.
    feed(&rpc, "AAA");
    let mut items = Vec::new();
    for _ in 0..60 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            items = menu_items(&menu_of(&map));
            if !items.is_empty() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(items, vec!["hit-1", "hit-2"], "the broad query matched");

    // Narrow it until nothing matches: the stale rows must go.
    feed(&rpc, "_BBB");
    let mut last = Vec::new();
    for _ in 0..60 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            last = menu_items(&menu_of(&map));
            if last.is_empty() {
                break;
            }
        }
    }
    assert!(
        last.is_empty(),
        "a narrowed query with no results must clear the previous query's rows, got {last:?}"
    );
}

#[tokio::test]
async fn a_closed_pickers_late_push_never_leaks_into_the_next() {
    // A source whose ctx.push is deferred (a timer) and which forgets to register
    // `ctx.on_cancel` keeps "streaming" after its picker closes. Because every
    // picker opens at generation 0, that orphaned ctx.push (gen 0) must NOT land in
    // the next picker (also gen 0) — the identity guard drops it.
    let dir = temp_dir("picker_leak");
    let src = r#"
_G.runs = 0
btv.picker.source {
  name = "leak",
  items = function(ctx)
    _G.runs = _G.runs + 1
    local tag = "run" .. _G.runs            -- distinguishes each picker's run
    return btv.promise.new(function(resolve)
      btv.timer(function() ctx.push { text = tag }; resolve() end, 40)
    end)
  end,
  confirm = function(item) end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;

    // Picker A: open, then immediately cancel — its deferred "run1" ctx.push is still
    // pending and its job was never reaped (no on_cancel).
    exec_lua(&rpc, "btv.picker.open('leak')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("picker A opens");
    feed(&rpc, "<Esc>");

    // Picker B: open a fresh picker before A's timer fires.
    exec_lua(&rpc, "btv.picker.open('leak')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("picker B opens");

    // Let both deferred pushes fire (A's at ~40ms from its open, B's at ~40ms).
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let menu = menu_of(
        &poll_menu(&rpc, &mut incoming)
            .await
            .expect("picker B settled"),
    );
    let items = menu_items(&menu);
    assert!(
        !items.iter().any(|i| i == "run1"),
        "the closed picker A's late ctx.push must not leak into picker B, got {items:?}"
    );
    assert_eq!(items, vec!["run2"], "picker B shows only its own run's row");
}

#[tokio::test]
async fn opening_a_picker_over_an_open_one_reaps_the_old_job() {
    // `btv.picker.open` while a picker is already up replaces it — and the replaced
    // picker's in-flight job must be reaped (`ctx.on_cancel`), exactly as closing it
    // would, instead of streaming on into the void.
    let dir = temp_dir("picker_replace_reap");
    let src = r#"
_G.reaped = 0
btv.picker.source {
  name = "slow",
  items = function(ctx)
    ctx.on_cancel(function() _G.reaped = _G.reaped + 1 end)
    return btv.promise.new(function() end) -- never settles on its own
  end,
  confirm = function(item) end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('slow')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("first picker opens");
    exec_lua(&rpc, "btv.picker.open('slow')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("second picker opens");
    assert_eq!(
        exec_lua(&rpc, "return _G.reaped").await.as_i64(),
        Some(1),
        "the replaced picker's job was reaped"
    );
}

#[tokio::test]
async fn prompt_carries_the_caret_column_and_it_tracks_edits() {
    // The picker projects the prompt's text-cursor as `query_cursor` (a char count)
    // so the client can draw a caret in the input box. It advances as you type and
    // moves with <Left>/<Right>.
    let dir = temp_dir("picker_caret");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;
    exec_lua(&rpc, "btv.picker.open('fruits')").await;

    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    // Empty query → caret at column 0.
    assert_eq!(
        map_get(&menu, "query_cursor").and_then(Value::as_u64),
        Some(0)
    );

    feed(&rpc, "ap");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("typed"));
    assert_eq!(
        map_get(&menu, "query_cursor").and_then(Value::as_u64),
        Some(2),
        "caret sits past the two typed chars"
    );

    // <Left> moves the caret without changing the query.
    feed(&rpc, "<Left>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("moved left"));
    assert_eq!(
        map_get(&menu, "query_cursor").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(map_get(&menu, "query").and_then(Value::as_str), Some("ap"));
}

#[tokio::test]
async fn prompt_position_defaults_to_top_and_is_configurable_to_bottom() {
    let dir = temp_dir("picker_prompt_pos");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    // Default: prompt above the list.
    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("default"));
    assert_eq!(
        map_get(&menu, "prompt_pos").and_then(Value::as_str),
        Some("top"),
        "the prompt sits above the list by default"
    );
    feed(&rpc, "<Esc>");
    poll_menu(&rpc, &mut incoming).await;

    // Per-open override: input below the results.
    exec_lua(&rpc, "btv.picker.open('fruits', { prompt_pos = 'bottom' })").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("bottom"));
    assert_eq!(
        map_get(&menu, "prompt_pos").and_then(Value::as_str),
        Some("bottom"),
        "the open option places the input below the results"
    );
}

#[tokio::test]
async fn the_separator_row_is_reserved_between_prompt_and_list() {
    // A picker box of height H shows H-2 list rows: one row for the prompt and one
    // for the separator between it and the results. With 50 items and height 12 the
    // window is exactly 10 rows (not 11).
    let dir = temp_dir("picker_sep");
    let src = r#"
btv.picker.source {
  name = "many",
  items = function(ctx)
    for i = 1, 50 do ctx.push { text = string.format("row-%02d", i) } end
  end,
  confirm = function(item) end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('many', { width = 30, height = 12 })").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    assert_eq!(menu_size(&menu), (30, 12), "the box is the requested size");
    assert_eq!(
        menu_items(&menu).len(),
        10,
        "height 12 = prompt + separator + 10 list rows"
    );
}

#[tokio::test]
async fn edit_helper_opens_a_file_and_jumps_to_the_location() {
    // The shipped confirm action `btv.picker.edit` (used by `files` / `live_grep`)
    // must open the file and jump to a 1-based row/col WITHOUT the mutating
    // `vim.api.nvim_win_set_cursor`, which is intentionally nil in Lua (ADR 0002) —
    // the bug behind "attempt to call field 'nvim_win_set_cursor' (a nil value)".
    let dir = temp_dir("picker_edit_goto");
    let file = dir.join("target.txt");
    std::fs::write(&file, "one\ntwo\nthree\nfour\n").unwrap();
    let (rpc, _incoming) = start(&dir, "").await;

    // Drive the exact shipped helper with a live_grep-shaped item (path + row/col).
    exec_lua(
        &rpc,
        &format!(
            "btv.picker.edit({{ path = '{}', row = 3, col = 2 }})",
            q(&file)
        ),
    )
    .await;

    assert_eq!(
        lines(&rpc).await,
        vec!["one", "two", "three", "four"],
        "the file opened"
    );
    assert_eq!(
        cursor(&rpc).await,
        (3, 1),
        "cursor jumped to the 1-based row / 1-based col location"
    );
}

#[tokio::test]
async fn picker_file_open_records_a_jump_so_ctrl_o_returns() {
    // The finder's location-less file confirm (`files` source → `btv.picker.edit`
    // with no `row`) opens through `btv._open_switchbuf`, which — like `:edit` — is
    // a jump: `<C-o>` must return to where we were, not one entry further back.
    let dir = temp_dir("picker_jump");
    let file = dir.join("other.txt");
    std::fs::write(&file, "x\ny\nz\n").unwrap();
    let (rpc, _incoming) = start(&dir, "").await;

    // Buffer 1: six lines of "a"; search then `n` `n` lands on line 4.
    feed(&rpc, "ia<CR>a<CR>a<CR>a<CR>a<CR>a<Esc>");
    feed(&rpc, "gg");
    feed(&rpc, "/a<CR>");
    feed(&rpc, "nn");
    assert_eq!(cursor(&rpc).await.0, 4);

    // Pick a file in the finder (no location) — a plain open, still a jump.
    exec_lua(
        &rpc,
        &format!("btv.picker.edit({{ path = '{}' }})", q(&file)),
    )
    .await;
    assert_eq!(
        lines(&rpc).await,
        vec!["x", "y", "z"],
        "opened the picked file"
    );

    // `<C-o>` returns to line 4 of the original buffer.
    feed(&rpc, "<C-o>");
    assert_eq!(
        cursor(&rpc).await.0,
        4,
        "returns to the last match, not the previous one"
    );
    assert_eq!(lines(&rpc).await.len(), 6, "back in the six-line buffer");
}

/// The menu's projected box size `(width, height)` in content cells.
fn menu_size(menu: &[(Value, Value)]) -> (u64, u64) {
    (
        map_get(menu, "width").and_then(Value::as_u64).unwrap(),
        map_get(menu, "height").and_then(Value::as_u64).unwrap(),
    )
}

#[tokio::test]
async fn picker_is_a_fixed_centered_box_not_content_sized() {
    // The picker floats centered over the editor with a FIXED size (default ~80% x
    // 60% of the viewport) — never hugging its (here, four) short rows. On an 80x24
    // screen that is a wide, tall box pushed well clear of the top-left origin.
    let dir = temp_dir("picker_center");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;
    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let row = map_get(&menu, "row").and_then(Value::as_u64).unwrap();
    let col = map_get(&menu, "col").and_then(Value::as_u64).unwrap();
    let (w, h) = menu_size(&menu);
    // Fixed default, not content-sized: a 4-item picker would be ~5 rows / ~7 cols
    // if content-hugging; the fixed box is far larger (most of the 80x24 screen).
    assert!(
        w > 40,
        "fixed-width box (~80vw), not content-sized: width={w}"
    );
    assert!(
        h > 8,
        "fixed-height box (~60vh), not content-sized: height={h}"
    );
    assert!(row > 1 && col > 2, "box is centered, row={row} col={col}");
}

#[tokio::test]
async fn picker_size_is_configurable_in_cells_and_viewport_fractions() {
    let dir = temp_dir("picker_size");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    // Absolute cells.
    exec_lua(
        &rpc,
        "btv.picker.open('fruits', { width = 30, height = 12 })",
    )
    .await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("sized menu"));
    assert_eq!(menu_size(&menu), (30, 12), "absolute cell size is honored");
    feed(&rpc, "<Esc>");
    poll_menu(&rpc, &mut incoming).await;

    // CSS-style viewport fractions: 50vw of an 80-col screen ≈ 40 (text area is a
    // few cells narrower than the screen); 25vh of 24 rows ≈ 5-6. Assert ranges.
    exec_lua(
        &rpc,
        "btv.picker.open('fruits', { width = '50vw', height = '25vh' })",
    )
    .await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("frac menu"));
    let (w, h) = menu_size(&menu);
    assert!(
        (34..=40).contains(&w),
        "50vw resolves to ~half the width, got {w}"
    );
    assert!(
        (4..=7).contains(&h),
        "25vh resolves to ~quarter the height, got {h}"
    );
}

#[tokio::test]
async fn picker_align_and_margin_place_the_box_in_a_corner_with_a_gap() {
    // The unified geometry: a picker is no longer centered-only — `align` (a 9-grid
    // word) places the box and `margin` insets it from the edges, so it can sit in a
    // corner without kissing the border. `row`/`col` in the menu map are the OUTER
    // box top-left (border included); the projection aligns within the (0,0)-origin
    // text area.
    let dir = temp_dir("picker_align");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    let pos = |menu: &[(Value, Value)]| {
        (
            map_get(menu, "row").and_then(Value::as_u64).unwrap(),
            map_get(menu, "col").and_then(Value::as_u64).unwrap(),
        )
    };

    // top-left, no margin: the box hugs the origin.
    exec_lua(
        &rpc,
        "btv.picker.open('fruits', { width = 20, height = 6, align = 'top-left' })",
    )
    .await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("top-left"));
    assert_eq!(
        pos(&menu),
        (0, 0),
        "top-left with no margin hugs the origin"
    );
    feed(&rpc, "<Esc>");
    poll_menu(&rpc, &mut incoming).await;

    // top-left, margin 4: a single value is the vertical gap; the horizontal gap is
    // 2x (cells are ~2x taller than wide), so the box sits at row 4, col 8.
    exec_lua(
        &rpc,
        "btv.picker.open('fruits', { width = 20, height = 6, align = 'top-left', margin = 4 })",
    )
    .await;
    let menu = menu_of(
        &poll_menu(&rpc, &mut incoming)
            .await
            .expect("top-left margin"),
    );
    assert_eq!(
        pos(&menu),
        (4, 8),
        "a scalar margin insets vertically by N and horizontally by 2N"
    );
    feed(&rpc, "<Esc>");
    poll_menu(&rpc, &mut incoming).await;

    // bottom-right, margin {vertical=2, horizontal=5}: pinned to the bottom-right.
    // The box's right edge sits 5 cells from the screen's right; its bottom 2 from
    // the bottom — so both row and col are large (the box left/top is far from 0).
    exec_lua(
        &rpc,
        "btv.picker.open('fruits', { width = 20, height = 6, align = 'bottom-right', margin = { 2, 5 } })",
    )
    .await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("bottom-right"));
    let (r, c) = pos(&menu);
    let (w, _h) = menu_size(&menu);
    // col + outer-width + right-margin == text width. With width 20 (+2 border) and a
    // 5-col right gap on an ~80-col screen, the box's left edge is well past center.
    assert!(
        c >= 45,
        "bottom-right pins the box to the right (col={c}, w={w})"
    );
    assert!(r >= 8, "bottom-right pins the box to the bottom (row={r})");
}

/// The `buffers` picker shows the same per-buffer facts `:ls` does — the buffer
/// number, the `%` current / `#` alternate flag, the `a`ctive / `h`idden flag, the
/// `+` modified flag and the buffer's last cursor line — as a fixed metadata column
/// ahead of the name (the row's fuzzy-matched body). Before this, a row was the bare
/// file name: which buffer you were in, which was the alternate and which had unsaved
/// changes were all invisible.
#[tokio::test]
async fn buffers_picker_rows_carry_the_ls_buffer_info() {
    let dir = temp_dir("picker_buffers_info");
    let alpha = dir.join("alpha.txt");
    let beta = dir.join("beta.txt");
    std::fs::write(&alpha, "a1\na2\na3\n").unwrap();
    std::fs::write(&beta, "b1\nb2\nb3\n").unwrap();
    let (rpc, mut incoming) = start(&dir, "").await;

    // alpha first (cursor parked on line 2), then beta — so alpha is the alternate
    // `#` and beta the current `%`. beta is edited and left unwritten: the `+` flag.
    exec_lua(&rpc, &format!("vim.cmd('edit {}')", q(&alpha))).await;
    feed(&rpc, "j");
    lines(&rpc).await; // round-trip so the cursor lands before the switch stashes it
    exec_lua(&rpc, &format!("vim.cmd('edit {}')", q(&beta))).await;
    feed(&rpc, "GA!<Esc>");
    lines(&rpc).await;

    let alpha_nr = exec_lua(&rpc, &format!("return vim.fn.bufnr('{}')", q(&alpha)))
        .await
        .as_u64()
        .expect("alpha bufnr");
    let beta_nr = exec_lua(&rpc, "return btv.buf.current()")
        .await
        .as_u64()
        .expect("beta bufnr");

    exec_lua(&rpc, "btv.picker.open('buffers')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let items = menu_items(&menu);
    let row = |name: &str| {
        items
            .iter()
            .find(|i| i.contains(name))
            .unwrap_or_else(|| panic!("{name} is listed, got {items:?}"))
            .clone()
    };

    // The current buffer: `%a`, modified, cursor on line 3 (`G` in a 3-line file).
    assert!(
        row("beta.txt").starts_with(&format!("{beta_nr:>3} %a + 3  ")),
        "the current buffer's row carries its number, `%a`, `+` and its line: {:?}",
        row("beta.txt")
    );
    // The alternate: `#h`, unmodified, its cursor stashed on line 2.
    assert!(
        row("alpha.txt").starts_with(&format!("{alpha_nr:>3} #h   2  ")),
        "the alternate buffer's row carries `#h` and its stashed line: {:?}",
        row("alpha.txt")
    );
}

#[tokio::test]
async fn buffers_source_lists_open_buffers() {
    let dir = temp_dir("picker_buffers");
    let file = dir.join("hello.txt");
    std::fs::write(&file, "hi\n").unwrap();
    let (rpc, mut incoming) = start(&dir, "").await;

    // Open a named buffer so the in-memory source has something to list.
    exec_lua(&rpc, &format!("vim.cmd('edit {}')", q(&file))).await;
    exec_lua(&rpc, "btv.picker.open('buffers')").await;

    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let items = menu_items(&menu);
    assert!(
        items.iter().any(|i| i.contains("hello.txt")),
        "buffers picker lists the open buffer, got {items:?}"
    );
}

/// The `buffers` picker lists an **unnamed** buffer too, as `[No Name]` — the same
/// membership `:ls` has. It used to skip every buffer without a name, so a scratch
/// buffer (`:enew`, the startup buffer) was unreachable from the picker even while
/// `:ls` listed it. The row carries the flags like any other and is confirmable; it
/// has no path, so there is nothing for the preview pane to read.
#[tokio::test]
async fn buffers_picker_lists_unnamed_buffers_like_ls() {
    let dir = temp_dir("picker_buffers_noname");
    let file = dir.join("named.txt");
    std::fs::write(&file, "hi\n").unwrap();
    let (rpc, mut incoming) = start(&dir, "").await;

    // A named buffer, a scratch buffer, then back to the named one — so the scratch
    // is hidden (`#h`) and reaching it again is exactly what the picker is for.
    exec_lua(&rpc, &format!("vim.cmd('edit {}')", q(&file))).await;
    let named_buf = cur_buf(&rpc).await;
    exec_lua(&rpc, "vim.cmd('enew')").await;
    let scratch = cur_buf(&rpc).await;
    command(&rpc, &format!("b {named_buf}")).await;

    exec_lua(&rpc, "btv.picker.open('buffers')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let items = menu_items(&menu);

    let noname = items
        .iter()
        .find(|i| i.contains("[No Name]"))
        .unwrap_or_else(|| panic!("the unnamed buffer is listed, got {items:?}"));
    assert!(
        noname.starts_with(&format!("{scratch:>3} #h ")),
        "the unnamed row carries its number and flags like any other: {noname:?}"
    );
    assert!(
        items.iter().any(|i| i.contains("named.txt")),
        "the named buffer is still listed, got {items:?}"
    );
    // One picker row per `:ls` row — the two listings agree on membership.
    let ls_rows = exec_lua(&rpc, "return #btv.buf.list({ focused = true })")
        .await
        .as_u64()
        .expect("the focused layer's buffer count");
    assert_eq!(items.len() as u64, ls_rows, "got {items:?}");

    // And the row confirms: `[` narrows to it (no path contains one), `<CR>` switches.
    feed(&rpc, "[No");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("filtered menu"));
    let preview = preview_of(&menu).expect("the picker carries a preview pane");
    assert_eq!(
        preview_lines(&preview),
        vec!["No preview"],
        "an unnamed row has no path, so the pane says so instead of reading a file          literally named `[No Name]`"
    );
    feed(&rpc, "<CR>");
    bemtvi_test_harness::barrier(&rpc).await;
    assert_eq!(
        cur_buf(&rpc).await,
        scratch,
        "picking the [No Name] row switched to the unnamed buffer"
    );
}

/// The buffers picker previews an open buffer from its IN-MEMORY lines, not by
/// re-reading the file — so the preview reflects live unsaved edits, and (the
/// reported bug) it works on a daemon / the web client where the host FS is off-tick
/// and a filesystem read can only return a "loading…" placeholder. Proven here by an
/// unsaved edit: the on-disk file says one thing, the buffer another, and the preview
/// must show the buffer's content.
#[tokio::test]
async fn buffers_preview_reads_the_in_memory_buffer_not_the_file() {
    let dir = temp_dir("picker_preview_buf");
    let file = dir.join("doc.txt");
    std::fs::write(&file, "on disk line\nsecond\n").unwrap();
    let (rpc, mut incoming) = start(&dir, "").await;

    // Open the file, then edit line 1 in memory WITHOUT saving (a synchronous normal-
    // mode change) — the buffer now diverges from disk.
    exec_lua(&rpc, &format!("vim.cmd('edit {}')", q(&file))).await;
    feed(&rpc, "ccLIVE UNSAVED EDIT<Esc>");

    exec_lua(&rpc, "btv.picker.open('buffers')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let preview = preview_of(&menu).expect("buffers picker carries a preview pane");

    // The preview shows the buffer's in-memory first line, not the on-disk one.
    assert_eq!(preview_lines(&preview)[0], "LIVE UNSAVED EDIT");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "on disk line\nsecond\n"
    );
}

#[tokio::test]
async fn buffers_picker_is_scoped_to_the_focused_layer() {
    // Like `:ls`, the buffers picker lists only the focused layer's buffers — the
    // main area and each dock keep disjoint lists. Opened in a dock, it shows the
    // dock's buffer and not the main area's.
    let dir = temp_dir("picker_buffers_layer");
    let main_file = dir.join("main.txt");
    let dock_file = dir.join("dock.txt");
    std::fs::write(&main_file, "m\n").unwrap();
    std::fs::write(&dock_file, "d\n").unwrap();
    let (rpc, mut incoming) = start(&dir, "").await;

    // A named buffer in the MAIN layer.
    exec_lua(&rpc, &format!("vim.cmd('edit {}')", q(&main_file))).await;

    // Open a bottom dock, focus it, and open a named buffer THERE — so the dock
    // layer owns it (a buffer's home is the layer it was last shown in).
    exec_lua(&rpc, "btv.dock.open({ side = 'bottom', size = 12 })").await;
    exec_lua(&rpc, "btv.dock.focus('bottom')").await;
    exec_lua(&rpc, &format!("vim.cmd('edit {}')", q(&dock_file))).await;

    // The buffers picker, focused in the dock, lists the dock's buffer — not main's.
    exec_lua(&rpc, "btv.picker.open('buffers')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let items = menu_items(&menu);
    assert!(
        items.iter().any(|i| i.contains("dock.txt")),
        "the focused dock layer's buffer is listed, got {items:?}"
    );
    assert!(
        !items.iter().any(|i| i.contains("main.txt")),
        "the main layer's buffer is NOT listed while focused in the dock, got {items:?}"
    );
}

// ===== the confirm target layer (`layer = "main" | "active"`) ==============

/// A source declaring `layer = "main"` opens its confirmed file in the **main**
/// editor layer, even when the picker was launched from a dock. Regression: the
/// files/live_grep pickers opened into whatever layer had focus, so picking a file
/// while focused in a sidebar dock yanked the document into the sidebar.
#[tokio::test]
async fn a_main_layer_source_opens_the_file_in_main_not_the_dock() {
    let dir = temp_dir("picker_layer_main");
    let target = dir.join("target.txt");
    std::fs::write(&target, "alpha\nbeta\n").unwrap();
    let init = format!(
        r#"
btv.picker.source({{
  name = "myfiles",
  layer = "main",
  items = function(ctx) ctx.push({{ text = "target", path = "{}" }}) end,
  confirm = function(item, mode, layer) btv.picker.edit(item, mode, layer) end,
}})
"#,
        q(&target)
    );
    let (rpc, mut incoming) = start(&dir, &init).await;

    // A left dock with a scratch buffer; focus it and mark it.
    exec_lua(&rpc, "btv.dock.open({ side = 'left', size = 20 })").await;
    feed(&rpc, "idock<Esc>");
    assert_eq!(lines(&rpc).await, vec!["dock"], "the dock buffer is marked");

    // Open the picker from the dock and confirm the only file.
    exec_lua(&rpc, "btv.picker.open('myfiles')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "<CR>");
    bemtvi_test_harness::barrier(&rpc).await;

    // The file opened in the focused window — which is now the MAIN layer.
    assert_eq!(
        lines(&rpc).await,
        vec!["alpha", "beta"],
        "the file opened in the main layer"
    );

    // The dock is untouched: it still shows its scratch buffer. Under the bug the
    // dock window would have been replaced by the file.
    exec_lua(&rpc, "btv.dock.focus('left')").await;
    assert_eq!(
        lines(&rpc).await,
        vec!["dock"],
        "the dock buffer is unchanged — the file did not land in the sidebar"
    );
}

/// The default (no `layer`, i.e. `"active"`): a source confirmed while focused in a
/// dock opens its file IN that dock — the picker does not force every open to main,
/// so a dock-local picker (like the layer-scoped `buffers` source) stays local.
#[tokio::test]
async fn an_active_layer_source_opens_the_file_in_the_focused_dock() {
    let dir = temp_dir("picker_layer_active");
    let target = dir.join("target.txt");
    std::fs::write(&target, "alpha\nbeta\n").unwrap();
    let init = format!(
        r#"
btv.picker.source({{
  name = "myfiles",
  items = function(ctx) ctx.push({{ text = "target", path = "{}" }}) end,
  confirm = function(item, mode, layer) btv.picker.edit(item, mode, layer) end,
}})
"#,
        q(&target)
    );
    let (rpc, mut incoming) = start(&dir, &init).await;

    exec_lua(&rpc, "btv.dock.open({ side = 'left', size = 20 })").await;
    feed(&rpc, "idock<Esc>");

    exec_lua(&rpc, "btv.picker.open('myfiles')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "<CR>");
    bemtvi_test_harness::barrier(&rpc).await;

    // The file opened in the focused dock window.
    assert_eq!(
        lines(&rpc).await,
        vec!["alpha", "beta"],
        "the file opened in the focused dock"
    );

    // The main layer is untouched (still its empty [No Name] buffer).
    exec_lua(&rpc, "btv.layer.main()").await;
    assert_eq!(
        lines(&rpc).await,
        vec![""],
        "main is untouched — the active-layer open stayed in the dock"
    );
}

/// The shipped sources carry the right confirm target: `files` / `live_grep` open
/// in `main` (they find documents to edit), `buffers` in `active` (it is scoped to
/// the focused layer, so it must stay there — `:ls` semantics).
#[tokio::test]
async fn shipped_sources_declare_their_confirm_layer() {
    let dir = temp_dir("picker_shipped_layers");
    let (rpc, _incoming) = start(&dir, "").await;
    assert_eq!(
        exec_lua(&rpc, "return btv.picker._sources.files.layer").await,
        Value::from("main"),
    );
    assert_eq!(
        exec_lua(&rpc, "return btv.picker._sources.live_grep.layer").await,
        Value::from("main"),
    );
    assert_eq!(
        exec_lua(&rpc, "return btv.picker._sources.buffers.layer").await,
        Value::from("active"),
    );
}

// ===== default leader maps =================================================

#[tokio::test]
async fn default_picker_maps_open_with_the_configured_leader() {
    // The three shipped sources are bound to `<leader>f{f,g,b}` on VimEnter — after
    // init.lua runs, so `<leader>` expands with the config's mapleader, not the
    // default `\`. Use the in-memory `buffers` source (no `rg`) to stay hermetic.
    let dir = temp_dir("picker_default_maps");
    let file = dir.join("hello.txt");
    std::fs::write(&file, "hi\n").unwrap();
    let (rpc, mut incoming) = start(&dir, "vim.g.mapleader = ','").await;

    exec_lua(&rpc, &format!("vim.cmd('edit {}')", q(&file))).await;
    // Drive the default map by keystroke at the configured leader (`,fb`).
    feed(&rpc, ",fb");

    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let items = menu_items(&menu);
    assert!(
        items.iter().any(|i| i.contains("hello.txt")),
        "<leader>fb opened the buffers picker, got {items:?}"
    );
}

#[tokio::test]
async fn a_user_map_overrides_the_default_picker_map() {
    // The defaults are `default = true`, so a user's own `<leader>ff` wins — and the
    // shipped `files` default (which would spawn `rg`) never fires. No mapleader set,
    // so the leader is the default `\`.
    let dir = temp_dir("picker_default_override");
    let (rpc, _incoming) = start(
        &dir,
        "vim.keymap.set('n', '<leader>ff', function() _G.hit = 'user' end)",
    )
    .await;

    feed(&rpc, r"\ff");
    bemtvi_test_harness::barrier(&rpc).await;

    let hit = exec_lua(&rpc, "return _G.hit").await;
    assert_eq!(hit, Value::from("user"), "the user map for <leader>ff wins");
}

// ===== Phase 3: the preview pane ============================================

/// The menu's `preview` sub-map, or `None` for a preview-less picker / select.
fn preview_of(menu: &[(Value, Value)]) -> Option<Vec<(Value, Value)>> {
    match map_get(menu, "preview") {
        Some(Value::Map(m)) => Some(m.clone()),
        _ => None,
    }
}

/// The preview pane's windowed lines, in order.
fn preview_lines(preview: &[(Value, Value)]) -> Vec<String> {
    match map_get(preview, "lines") {
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().unwrap_or("").to_string())
            .collect(),
        other => panic!("expected preview lines array, got {other:?}"),
    }
}

/// The 1-based file line shown at the top of the preview window.
fn preview_first_line(preview: &[(Value, Value)]) -> u64 {
    match map_get(preview, "first_line") {
        Some(v) => v.as_u64().expect("first_line is a number"),
        other => panic!("expected preview first_line, got {other:?}"),
    }
}

/// The preview's `loc` (`[row, col]`) rebased into the window, or `None`.
fn preview_loc(preview: &[(Value, Value)]) -> Option<(u64, u64)> {
    match map_get(preview, "loc") {
        Some(Value::Array(a)) if a.len() == 2 => {
            Some((a[0].as_u64().unwrap(), a[1].as_u64().unwrap()))
        }
        _ => None,
    }
}

#[tokio::test]
async fn file_preview_shows_selected_file_and_swaps_on_move() {
    let dir = temp_dir("picker_preview_file");
    std::fs::write(dir.join("a.txt"), "alpha one\nalpha two\n").unwrap();
    std::fs::write(dir.join("b.txt"), "bravo only\n").unwrap();
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    let src = format!(
        r#"
btv.picker.source {{
  name = "files_test",
  preview = "file",
  items = function(ctx)
    ctx.push {{ text = "a.txt", path = "{a}" }}
    ctx.push {{ text = "b.txt", path = "{b}" }}
  end,
  confirm = function(item) _G.picked = item.path end,
}}
"#,
        a = q(&a),
        b = q(&b),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('files_test')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));

    // The first row (a.txt) previews with its file's head, titled by its path.
    let preview = preview_of(&menu).expect("file picker carries a preview pane");
    assert_eq!(preview_lines(&preview)[0], "alpha one");
    assert_eq!(
        map_get(&preview, "title").and_then(Value::as_str),
        Some(a.display().to_string().as_str())
    );

    // Moving the selection swaps the preview to the newly-selected file.
    feed(&rpc, "<C-n>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu updates"));
    let preview = preview_of(&menu).expect("preview still present");
    assert_eq!(preview_lines(&preview)[0], "bravo only");

    // The document buffer was never touched by any of this.
    assert_eq!(lines(&rpc).await, vec![""]);
}

/// A tab-indented preview line is expanded to spaces (at the default tabstop of 8)
/// before it reaches the client. The preview paints char-by-char with each cell one
/// column, so a raw `\t` would render as a zero-width control and collapse the
/// indentation of tab-indented content (help code blocks, aligned source) leftward.
#[tokio::test]
async fn preview_expands_tabs_to_spaces() {
    let dir = temp_dir("picker_preview_tabs");
    // A leading tab (→ column 8) and a mid-line tab from column 2 (→ column 8: 6 spaces).
    std::fs::write(dir.join("t.txt"), "\tindented\nab\tcd\n").unwrap();
    let t = dir.join("t.txt");
    let src = format!(
        r#"
btv.picker.source {{
  name = "tabs_test",
  preview = "file",
  items = function(ctx) ctx.push {{ text = "t.txt", path = "{t}" }} end,
  confirm = function(item) _G.picked = item.path end,
}}
"#,
        t = q(&t),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('tabs_test')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let preview = preview_of(&menu).expect("file picker carries a preview pane");
    let lines = preview_lines(&preview);

    // The leading tab becomes 8 spaces; the mid-line tab pads column 2 out to 8 (6
    // spaces). No `\t` survives into the painted lines.
    assert_eq!(lines[0], "        indented");
    assert_eq!(lines[1], "ab      cd");
    assert!(lines.iter().all(|l| !l.contains('\t')));
}

#[tokio::test]
async fn location_preview_windows_to_the_match_and_marks_it() {
    let dir = temp_dir("picker_preview_loc");
    // Ten lines "L0".."L9"; the source points at 1-based line 5 (= "L4").
    let body: String = (0..10).map(|i| format!("L{i}\n")).collect();
    std::fs::write(dir.join("big.txt"), body).unwrap();
    let big = dir.join("big.txt");
    let src = format!(
        r#"
btv.picker.source {{
  name = "loc_test",
  preview = "location",
  items = function(ctx)
    ctx.push {{ text = "big:5", path = "{big}", row = 5, col = 2 }}
  end,
  confirm = function(item) _G.picked = item.path end,
}}
"#,
        big = q(&big),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('loc_test')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let preview = preview_of(&menu).expect("location picker carries a preview pane");

    // The window holds the file and the match line; the 1-based row 5 / col 2
    // rebases to the 0-based loc (4, 1) within the window (which starts at the top
    // for this short file).
    let lines = preview_lines(&preview);
    assert_eq!(lines[4], "L4");
    assert_eq!(preview_loc(&preview), Some((4, 1)));
}

/// A vim help file (`doc/*.txt` with a `ft=help` modeline) resolves its preview
/// highlight language to `vimdoc`, even though the `.txt` extension alone maps to no
/// grammar — while an ordinary `.txt` (no modeline / not under `doc/`) stays plain and
/// a `.rs` still resolves to `rust`. This is grammar-independent: it asserts the
/// preview pane's reported `filetype`, which drives (and, when the `vimdoc` parser is
/// installed, produces) the actual highlighting.
#[tokio::test]
async fn help_doc_preview_resolves_to_vimdoc() {
    let dir = temp_dir("picker_preview_help");
    let doc = dir.join("doc");
    std::fs::create_dir_all(&doc).unwrap();
    // A real help file: under doc/, .txt, with a trailing vim ft=help modeline.
    std::fs::write(
        doc.join("thing.txt"),
        "*thing*\tThe thing.\n\nBody text.\n\nvim:tw=78:ft=help:\n",
    )
    .unwrap();
    // A plain .txt under doc/ but WITHOUT the modeline stays unhighlighted.
    std::fs::write(doc.join("plain.txt"), "just notes\nno modeline\n").unwrap();
    // A .rs still resolves by extension.
    std::fs::write(dir.join("code.rs"), "fn main() {}\n").unwrap();
    let help = doc.join("thing.txt");
    let plain = doc.join("plain.txt");
    let code = dir.join("code.rs");
    let src = format!(
        r#"
btv.picker.source {{
  name = "ft_test",
  preview = "location",
  items = function(ctx)
    ctx.push {{ text = "help", path = "{help}", row = 1, col = 0 }}
    ctx.push {{ text = "plain", path = "{plain}", row = 1, col = 0 }}
    ctx.push {{ text = "code", path = "{code}", row = 1, col = 0 }}
  end,
  confirm = function(item) _G.picked = item.path end,
}}
"#,
        help = q(&help),
        plain = q(&plain),
        code = q(&code),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    let filetype_of = |menu: &[(Value, Value)]| -> String {
        let preview = preview_of(menu).expect("picker carries a preview pane");
        map_get(&preview, "filetype")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };

    exec_lua(&rpc, "btv.picker.open('ft_test')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    assert_eq!(filetype_of(&menu), "vimdoc", "help doc -> vimdoc");

    feed(&rpc, "<C-n>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu updates"));
    assert_eq!(filetype_of(&menu), "", "plain .txt stays unhighlighted");

    feed(&rpc, "<C-n>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu updates"));
    assert_eq!(
        filetype_of(&menu),
        "rust",
        ".rs still resolves by extension"
    );
}

#[tokio::test]
async fn preview_scrolls_with_ctrl_dufb() {
    let dir = temp_dir("picker_preview_scroll");
    // A file far taller than the preview pane so the window never bottoms out.
    let body: String = (0..200).map(|i| format!("L{i}\n")).collect();
    std::fs::write(dir.join("tall.txt"), body).unwrap();
    let tall = dir.join("tall.txt");
    let src = format!(
        r#"
btv.picker.source {{
  name = "scroll_test",
  preview = "file",
  items = function(ctx)
    ctx.push {{ text = "tall.txt", path = "{tall}" }}
  end,
}}
"#,
        tall = q(&tall),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('scroll_test')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let preview = preview_of(&menu).expect("file picker carries a preview pane");
    // A "file" target starts at the top, and the window is full (the file dwarfs it).
    let pane_h = preview_lines(&preview).len() as u64;
    let half = (pane_h / 2).max(1);
    let page = pane_h.saturating_sub(2).max(1);
    assert_eq!(preview_first_line(&preview), 1, "starts at the file head");

    // `<C-u>` at the top is clamped — it can't scroll above line 1.
    feed(&rpc, "<C-u>");
    let preview = preview_of(&menu_of(
        &poll_menu(&rpc, &mut incoming).await.expect("after C-u"),
    ))
    .expect("preview present");
    assert_eq!(preview_first_line(&preview), 1, "clamped at the top");

    // `<C-d>` scrolls down half a pane; a second `<C-d>` advances by another half.
    feed(&rpc, "<C-d>");
    let preview = preview_of(&menu_of(
        &poll_menu(&rpc, &mut incoming).await.expect("after C-d"),
    ))
    .expect("preview present");
    assert_eq!(preview_first_line(&preview), 1 + half);

    feed(&rpc, "<C-d>");
    let preview = preview_of(&menu_of(
        &poll_menu(&rpc, &mut incoming).await.expect("after C-d C-d"),
    ))
    .expect("preview present");
    assert_eq!(preview_first_line(&preview), 1 + 2 * half);

    // `<C-u>` walks it back a half page.
    feed(&rpc, "<C-u>");
    let preview = preview_of(&menu_of(
        &poll_menu(&rpc, &mut incoming).await.expect("after C-u"),
    ))
    .expect("preview present");
    assert_eq!(preview_first_line(&preview), 1 + half);

    // `<C-f>` jumps a full page (a two-line overlap, like the editor's own `<C-f>`).
    feed(&rpc, "<C-f>");
    let preview = preview_of(&menu_of(
        &poll_menu(&rpc, &mut incoming).await.expect("after C-f"),
    ))
    .expect("preview present");
    assert_eq!(preview_first_line(&preview), 1 + half + page);

    // `<C-b>` jumps a full page back.
    feed(&rpc, "<C-b>");
    let preview = preview_of(&menu_of(
        &poll_menu(&rpc, &mut incoming).await.expect("after C-b"),
    ))
    .expect("preview present");
    assert_eq!(preview_first_line(&preview), 1 + half);

    // The document buffer was never touched by any of this scrolling.
    assert_eq!(lines(&rpc).await, vec![""]);
}

#[tokio::test]
async fn preview_scroll_resets_when_the_selection_moves() {
    let dir = temp_dir("picker_preview_scroll_reset");
    let body: String = (0..200).map(|i| format!("L{i}\n")).collect();
    std::fs::write(dir.join("one.txt"), &body).unwrap();
    std::fs::write(dir.join("two.txt"), &body).unwrap();
    let one = dir.join("one.txt");
    let two = dir.join("two.txt");
    let src = format!(
        r#"
btv.picker.source {{
  name = "reset_test",
  preview = "file",
  items = function(ctx)
    ctx.push {{ text = "one.txt", path = "{one}" }}
    ctx.push {{ text = "two.txt", path = "{two}" }}
  end,
}}
"#,
        one = q(&one),
        two = q(&two),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('reset_test')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let preview = preview_of(&menu).expect("preview pane");
    let half = (preview_lines(&preview).len() as u64 / 2).max(1);

    // Scroll the first file's preview down.
    feed(&rpc, "<C-d>");
    let preview = preview_of(&menu_of(
        &poll_menu(&rpc, &mut incoming).await.expect("after C-d"),
    ))
    .expect("preview present");
    assert_eq!(preview_first_line(&preview), 1 + half);

    // Moving to the next row re-centers on its target — the scroll offset is per
    // selection, so the new file previews from its own head, not the carried offset.
    feed(&rpc, "<C-n>");
    let preview = preview_of(&menu_of(
        &poll_menu(&rpc, &mut incoming).await.expect("after C-n"),
    ))
    .expect("preview present");
    assert_eq!(
        preview_first_line(&preview),
        1,
        "the new selection starts at top"
    );
}

#[tokio::test]
async fn preview_reserves_a_column_so_the_list_keeps_the_rest() {
    let dir = temp_dir("picker_preview_geom");
    std::fs::write(dir.join("a.txt"), "x\n").unwrap();
    let a = dir.join("a.txt");
    let src = format!(
        r#"
btv.picker.source {{
  name = "geom",
  preview = "file",
  items = function(ctx) ctx.push {{ text = "a", path = "{a}" }} end,
}}
"#,
        a = q(&a),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;
    exec_lua(&rpc, "btv.picker.open('geom')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));

    let box_w = map_get(&menu, "width").and_then(Value::as_u64).unwrap();
    let preview = preview_of(&menu).expect("preview present");
    let pw = map_get(&preview, "width").and_then(Value::as_u64).unwrap();
    assert!(
        pw >= 1 && pw < box_w,
        "preview {pw} fits inside box {box_w}"
    );
    // The list keeps `box - preview - 1` (the separator) and stays non-empty.
    assert!(box_w - pw >= 2, "list column keeps at least one cell");
}

#[tokio::test]
async fn preview_less_picker_emits_no_preview_key() {
    let dir = temp_dir("picker_no_preview");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;
    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    assert!(
        preview_of(&menu).is_none(),
        "a source with no preview kind emits no preview pane"
    );
}

#[tokio::test]
async fn unreadable_preview_path_shows_a_visible_placeholder() {
    let dir = temp_dir("picker_preview_missing");
    let missing = dir.join("does-not-exist.txt");
    let src = format!(
        r#"
btv.picker.source {{
  name = "missing",
  preview = "file",
  items = function(ctx) ctx.push {{ text = "gone", path = "{p}" }} end,
}}
"#,
        p = q(&missing),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;
    exec_lua(&rpc, "btv.picker.open('missing')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));

    // The unreadable file yields a single visible placeholder line naming the path —
    // never a silent blank — and no location highlight.
    let preview = preview_of(&menu).expect("preview pane still reserved");
    let lines = preview_lines(&preview);
    assert!(
        lines.iter().any(|l| l.contains("does-not-exist.txt")),
        "placeholder names the path, got {lines:?}"
    );
    assert_eq!(preview_loc(&preview), None);
}

#[tokio::test]
async fn confirm_on_a_file_preview_picker_still_fires() {
    let dir = temp_dir("picker_preview_confirm");
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    let a = dir.join("a.txt");
    let src = format!(
        r#"
btv.picker.source {{
  name = "fc",
  preview = "file",
  items = function(ctx) ctx.push {{ text = "a", path = "{a}" }} end,
  confirm = function(item) _G.picked = item.path end,
}}
"#,
        a = q(&a),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;
    exec_lua(&rpc, "_G.picked = nil; btv.picker.open('fc')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    feed(&rpc, "<CR>");
    // Confirm fired with the chosen item and the menu closed (preview untouched it).
    let picked = exec_lua(&rpc, "return _G.picked").await;
    assert_eq!(picked.as_str(), Some(a.display().to_string().as_str()));
}

// ── Mouse: a picker / select grabs the mouse modally while open (Phase 2). The
//    client forwards raw cells; the core hit-tests the click/wheel back to a row. ──

fn menu_u64(menu: &[(Value, Value)], key: &str) -> usize {
    map_get(menu, key)
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("menu has a {key}")) as usize
}

/// The global screen cell of list row `r` of an open, **centered** picker, with the
/// number gutter disabled (so the box's text-area cells are global cells). The box's
/// outer top-left is `(row, col)`; the list sits past the top border (+1) and — when
/// a top prompt is shown — its prompt + separator rows (+2); content is one cell past
/// the left border.
fn list_cell(menu: &[(Value, Value)], r: usize) -> (usize, usize) {
    let row = menu_u64(menu, "row");
    let col = menu_u64(menu, "col");
    let has_prompt = map_get(menu, "query").is_some();
    let prompt_top = map_get(menu, "prompt_pos").and_then(Value::as_str) != Some("bottom");
    let chrome = 1 + if has_prompt && prompt_top { 2 } else { 0 };
    (row + chrome + r, col + 1)
}

#[tokio::test]
async fn clicking_a_picker_row_highlights_it_then_confirms_on_a_second_click() {
    let dir = temp_dir("picker_mouse_click");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;
    command(&rpc, "set nonumber norelativenumber").await;

    exec_lua(&rpc, "_G.picked = nil; btv.picker.open('fruits')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    assert_eq!(
        menu_items(&menu),
        vec!["apple", "apricot", "banana", "cherry"]
    );

    // Click the third row ("banana"): it highlights, the document is untouched, and
    // nothing is confirmed yet.
    let (r, c) = list_cell(&menu, 2);
    feed_mouse(&rpc, "left", "press", r, c);
    let menu = menu_of(
        &poll_menu(&rpc, &mut incoming)
            .await
            .expect("redraw after click"),
    );
    assert_eq!(
        menu_u64(&menu, "selected"),
        2,
        "the clicked row is highlighted"
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await,
        Value::Nil,
        "highlighting does not confirm"
    );

    // Click the highlighted row again: it confirms, running the source's confirm with
    // that item (and closing the picker).
    feed_mouse(&rpc, "left", "press", r, c);
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_str(),
        Some("banana"),
        "clicking the highlighted row confirms it"
    );
    assert_eq!(
        exec_lua(&rpc, "return btv._picker == nil").await,
        Value::Boolean(true),
        "the picker closes on confirm"
    );
}

#[tokio::test]
async fn clicking_off_a_picker_box_cancels_it() {
    let dir = temp_dir("picker_mouse_cancel");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;
    command(&rpc, "set nonumber norelativenumber").await;

    exec_lua(&rpc, "_G.picked = 'unset'; btv.picker.open('fruits')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    // The centered box never reaches the top-left corner — a press there lands off it.
    feed_mouse(&rpc, "left", "press", 0, 0);
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_str(),
        Some("unset"),
        "a click off the box cancels without confirming"
    );
    assert_eq!(
        exec_lua(&rpc, "return btv._picker == nil").await,
        Value::Boolean(true),
        "the picker is cleared on an off-box click"
    );
}

#[tokio::test]
async fn wheeling_over_a_picker_list_moves_the_highlight() {
    let dir = temp_dir("picker_mouse_wheel");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;
    command(&rpc, "set nonumber norelativenumber").await;

    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    assert_eq!(menu_u64(&menu, "selected"), 0, "opens on the first row");
    let (r, c) = list_cell(&menu, 0);

    // A wheel-down notch over the list moves the highlight down one row.
    feed_mouse(&rpc, "wheel", "down", r, c);
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("redraw"));
    assert_eq!(menu_u64(&menu, "selected"), 1);

    // A wheel-up notch moves it back.
    feed_mouse(&rpc, "wheel", "up", r, c);
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("redraw"));
    assert_eq!(menu_u64(&menu, "selected"), 0);
}

#[tokio::test]
async fn wheeling_over_the_preview_pane_scrolls_the_preview() {
    let dir = temp_dir("picker_preview_wheel");
    let body: String = (0..200).map(|i| format!("L{i}\n")).collect();
    std::fs::write(dir.join("one.txt"), &body).unwrap();
    let one = dir.join("one.txt");
    let src = format!(
        r#"
btv.picker.source {{
  name = "pv",
  preview = "file",
  items = function(ctx) ctx.push {{ text = "one.txt", path = "{one}" }} end,
}}
"#,
        one = q(&one),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;
    command(&rpc, "set nonumber norelativenumber").await;

    exec_lua(&rpc, "btv.picker.open('pv')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let preview = preview_of(&menu).expect("preview pane");
    let half = (preview_lines(&preview).len() as u64 / 2).max(1);
    assert_eq!(
        preview_first_line(&preview),
        1,
        "the preview starts at the top"
    );

    // A wheel notch over the right ~60% of the box (the preview pane) scrolls the
    // preview a half page — the same gesture as <C-d>, not a list move.
    let row = menu_u64(&menu, "row");
    let col = menu_u64(&menu, "col");
    let width = menu_u64(&menu, "width");
    feed_mouse(&rpc, "wheel", "down", row + 3, col + width - 1);
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("after wheel"));
    let preview = preview_of(&menu).expect("preview present");
    assert_eq!(
        preview_first_line(&preview),
        1 + half,
        "the wheel over the preview scrolled it, not the list"
    );
}

#[tokio::test]
async fn shift_or_horizontal_wheel_scrolls_the_preview_sideways() {
    let dir = temp_dir("picker_preview_hwheel");
    // Lines far wider than the preview pane (80 cols of a repeating digit run) so the
    // horizontal window never bottoms out, and a known column maps to a known char.
    let wide = "0123456789".repeat(8);
    let body: String = (0..20).map(|_| format!("{wide}\n")).collect();
    std::fs::write(dir.join("wide.txt"), &body).unwrap();
    let wide_path = dir.join("wide.txt");
    let src = format!(
        r#"
btv.picker.source {{
  name = "pvh",
  preview = "file",
  items = function(ctx) ctx.push {{ text = "wide.txt", path = "{p}" }} end,
}}
"#,
        p = q(&wide_path),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;
    command(&rpc, "set nonumber norelativenumber").await;

    exec_lua(&rpc, "btv.picker.open('pvh')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu opens"));
    let preview = preview_of(&menu).expect("preview pane");
    let before: String = preview_lines(&preview)[0].clone();
    assert!(before.starts_with("0123456789"), "unscrolled: {before:?}");

    // A horizontal wheel notch over the preview pane (right ~60% of the box) scrolls it
    // 6 columns right — the visible line drops its first 6 chars, no vertical move.
    let row = menu_u64(&menu, "row");
    let col = menu_u64(&menu, "col");
    let width = menu_u64(&menu, "width");
    let (pr, pc) = (row + 3, col + width - 1);
    feed_mouse(&rpc, "wheel", "right", pr, pc);
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("after h-wheel"));
    let preview = preview_of(&menu).expect("preview present");
    assert_eq!(
        preview_first_line(&preview),
        1,
        "horizontal scroll leaves the vertical window alone"
    );
    let after: String = preview_lines(&preview)[0].clone();
    let expected: String = before.chars().skip(6).collect();
    assert_eq!(after, expected, "the line scrolled 6 columns right");

    // Shift + a vertical wheel-down notch is the same gesture (vim's <S-ScrollWheel>):
    // it advances another 6 columns right, not down.
    feed_mouse_mod(&rpc, "wheel", "down", "S", pr, pc);
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("after S-wheel"));
    let preview = preview_of(&menu).expect("preview present");
    let after2: String = preview_lines(&preview)[0].clone();
    assert_eq!(after2, before.chars().skip(12).collect::<String>());

    // A horizontal wheel-left notch scrolls back; another is clamped at column 0.
    feed_mouse(&rpc, "wheel", "left", pr, pc);
    feed_mouse(&rpc, "wheel", "left", pr, pc);
    feed_mouse(&rpc, "wheel", "left", pr, pc);
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("after lefts"));
    let preview = preview_of(&menu).expect("preview present");
    assert_eq!(
        preview_lines(&preview)[0],
        before,
        "scrolled all the way back to column 0 (clamped, never negative)"
    );
}

// ----- Phase 2: picker opens honor 'switchbuf' ------------------------------

/// The current tab id (`nvim_get_current_tabpage`).
async fn cur_tab(rpc: &Rpc) -> u64 {
    exec_lua(rpc, "return vim.api.nvim_get_current_tabpage()")
        .await
        .as_u64()
        .expect("tab id")
}

/// The current buffer id (`nvim_get_current_buf`).
async fn cur_buf(rpc: &Rpc) -> u64 {
    exec_lua(rpc, "return vim.api.nvim_get_current_buf()")
        .await
        .as_u64()
        .expect("buf id")
}

/// The number of open tab pages.
async fn tab_count(rpc: &Rpc) -> u64 {
    exec_lua(rpc, "return #vim.api.nvim_list_tabpages()")
        .await
        .as_u64()
        .expect("tab count")
}

/// Two named buffers, one per tab (zebra in tab 1, mango in the current tab 2),
/// returning `(dir, zebra path, mango path, zebra bufnr)`.
async fn two_tabs_two_buffers(rpc: &Rpc, tag: &str) -> (std::path::PathBuf, String, String, u64) {
    let dir = temp_dir(tag);
    let zebra = dir.join("zebrafile.txt");
    let mango = dir.join("mangofile.txt");
    std::fs::write(&zebra, "alpha\nbeta\n").expect("write zebra");
    std::fs::write(&mango, "one\ntwo\n").expect("write mango");
    command(rpc, &format!("edit {}", zebra.display())).await; // tab 1 shows zebra
    let zebra_buf = cur_buf(rpc).await;
    command(rpc, &format!("tabedit {}", mango.display())).await; // tab 2 shows mango (current)
    assert_eq!(cur_tab(rpc).await, 2, "set-up leaves us on tab 2");
    (
        dir,
        zebra.display().to_string(),
        mango.display().to_string(),
        zebra_buf,
    )
}

/// The built-in `buffers` picker honors the default `'switchbuf'=usetab`: picking a
/// buffer already shown in another tab switches to that tab instead of swapping it
/// into the current window.
#[tokio::test]
async fn buffers_picker_usetab_switches_to_the_tab_showing_the_buffer() {
    let dir = temp_dir("picker_buf_usetab");
    let (rpc, mut incoming) = start(&dir, "").await;
    let (_d, _zebra, _mango, zebra_buf) =
        two_tabs_two_buffers(&rpc, "picker_buf_usetab_files").await;

    exec_lua(&rpc, "btv.picker.open('buffers')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "zebra"); // narrow to the zebra buffer
    poll_menu(&rpc, &mut incoming).await;
    feed(&rpc, "<CR>");
    bemtvi_test_harness::barrier(&rpc).await;

    assert_eq!(tab_count(&rpc).await, 2, "no new tab opened");
    assert_eq!(
        cur_tab(&rpc).await,
        1,
        "picking the buffer switched to the tab already showing it"
    );
    assert_eq!(cur_buf(&rpc).await, zebra_buf);
}

/// With `'switchbuf'` empty, the `buffers` picker opens the chosen buffer in the
/// current window — no tab hop (the gating guard).
#[tokio::test]
async fn buffers_picker_empty_switchbuf_stays_in_current_tab() {
    let dir = temp_dir("picker_buf_empty");
    let (rpc, mut incoming) = start(&dir, "").await;
    let (_d, _zebra, _mango, zebra_buf) =
        two_tabs_two_buffers(&rpc, "picker_buf_empty_files").await;
    exec_lua(&rpc, "btv.o.switchbuf = ''").await;

    exec_lua(&rpc, "btv.picker.open('buffers')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "zebra");
    poll_menu(&rpc, &mut incoming).await;
    feed(&rpc, "<CR>");
    bemtvi_test_harness::barrier(&rpc).await;

    assert_eq!(cur_tab(&rpc).await, 2, "empty 'switchbuf' makes no tab hop");
    assert_eq!(
        cur_buf(&rpc).await,
        zebra_buf,
        "the buffer opened in the current tab's window"
    );
}

/// A location-less confirm (the `files` shape: `btv.picker.edit` on a `path`-only
/// item) routes through the `'switchbuf'`-aware open, so picking a file already
/// shown in another tab switches to that tab.
#[tokio::test]
async fn files_style_open_usetab_switches_to_the_tab_showing_the_file() {
    let dir = temp_dir("picker_file_usetab");
    let zebra = dir.join("zebrafile.txt");
    let mango = dir.join("mangofile.txt");
    std::fs::write(&zebra, "alpha\nbeta\n").expect("write zebra");
    std::fs::write(&mango, "one\ntwo\n").expect("write mango");
    let src = format!(
        r#"
btv.picker.source {{
  name = "openfiles",
  items = function(ctx)
    ctx.push {{ text = "zebra", path = "{z}" }}
  end,
  confirm = function(item) btv.picker.edit(item) end,
}}
"#,
        z = q(&zebra),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    command(&rpc, &format!("edit {}", zebra.display())).await; // tab 1 shows zebra
    let zebra_buf = cur_buf(&rpc).await;
    command(&rpc, &format!("tabedit {}", mango.display())).await; // tab 2 (current)

    exec_lua(&rpc, "btv.picker.open('openfiles')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "<CR>");
    bemtvi_test_harness::barrier(&rpc).await;

    assert_eq!(tab_count(&rpc).await, 2, "no new tab opened");
    assert_eq!(
        cur_tab(&rpc).await,
        1,
        "a location-less file open follows 'switchbuf'=usetab"
    );
    assert_eq!(cur_buf(&rpc).await, zebra_buf);
}

// ----- Phase 3: <C-t> opens the selection in a new tab ----------------------

/// `<C-t>` on a `buffers` entry opens that buffer in a **new** tab — even when the
/// buffer is already shown elsewhere (the explicit tab gesture bypasses
/// `'switchbuf'`).
#[tokio::test]
async fn ctrl_t_opens_a_buffer_in_a_new_tab() {
    let dir = temp_dir("picker_ctrl_t_buf");
    let (rpc, mut incoming) = start(&dir, "").await;
    let (_d, _zebra, _mango, zebra_buf) =
        two_tabs_two_buffers(&rpc, "picker_ctrl_t_buf_files").await;

    exec_lua(&rpc, "btv.picker.open('buffers')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "zebra"); // zebra is already shown in tab 1
    poll_menu(&rpc, &mut incoming).await;
    feed(&rpc, "<C-t>");
    bemtvi_test_harness::barrier(&rpc).await;

    assert_eq!(tab_count(&rpc).await, 3, "<C-t> opened a third tab");
    assert_eq!(cur_tab(&rpc).await, 3, "the new tab is focused");
    assert_eq!(
        cur_buf(&rpc).await,
        zebra_buf,
        "the new tab shows the picked buffer"
    );
}

/// `<C-t>` on a located item opens its file in a new tab with the cursor on the
/// item's row/col.
#[tokio::test]
async fn ctrl_t_opens_a_located_item_in_a_new_tab() {
    let dir = temp_dir("picker_ctrl_t_loc");
    let file = dir.join("locfile.txt");
    std::fs::write(&file, "one\ntwo\nthree\nfour\n").expect("write file");
    let src = format!(
        r#"
btv.picker.source {{
  name = "locs",
  items = function(ctx)
    ctx.push {{ text = "to three", path = "{f}", row = 3, col = 2 }}
  end,
  confirm = function(item, mode) btv.picker.edit(item, mode) end,
}}
"#,
        f = q(&file),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('locs')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "<C-t>");
    bemtvi_test_harness::barrier(&rpc).await;

    assert_eq!(tab_count(&rpc).await, 2, "<C-t> opened a second tab");
    assert_eq!(cur_tab(&rpc).await, 2, "the new tab is focused");
    assert_eq!(
        lines(&rpc).await,
        vec!["one", "two", "three", "four"],
        "the new tab shows the file"
    );
    // cursor() reports (1-based row, 0-based col); 1-based col=2 lands at 1.
    assert_eq!(cursor(&rpc).await, (3, 1), "the cursor landed on the item");
}

/// `<CR>` is unaffected by the new `<C-t>` mode — it still opens in the current
/// window (a guard that the per-confirm mode resets, not leaks).
#[tokio::test]
async fn cr_still_opens_in_the_current_window_after_adding_ctrl_t() {
    let dir = temp_dir("picker_cr_guard");
    let file = dir.join("crfile.txt");
    std::fs::write(&file, "x\ny\n").expect("write file");
    let src = format!(
        r#"
btv.picker.source {{
  name = "openone",
  items = function(ctx) ctx.push {{ text = "x", path = "{f}" }} end,
  confirm = function(item) btv.picker.edit(item) end,
}}
"#,
        f = q(&file),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('openone')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "<CR>");
    bemtvi_test_harness::barrier(&rpc).await;

    assert_eq!(tab_count(&rpc).await, 1, "<CR> opens no new tab");
    assert_eq!(
        lines(&rpc).await,
        vec!["x", "y"],
        "the file opened in place"
    );
}

// ----- Phase 5: <C-x> / <C-v> open the selection in a split -----------------

/// Number of windows in the current tab page.
async fn win_count(rpc: &Rpc) -> u64 {
    exec_lua(rpc, "return #vim.api.nvim_tabpage_list_wins(0)")
        .await
        .as_u64()
        .expect("win count")
}

/// The current window's width / height (`nvim_win_get_width/height`).
async fn win_width(rpc: &Rpc) -> u64 {
    exec_lua(rpc, "return vim.api.nvim_win_get_width(0)")
        .await
        .as_u64()
        .expect("win width")
}
async fn win_height(rpc: &Rpc) -> u64 {
    exec_lua(rpc, "return vim.api.nvim_win_get_height(0)")
        .await
        .as_u64()
        .expect("win height")
}

/// `<C-x>` on a `buffers` entry opens it in a horizontal split of the current tab
/// (a new window, full width, reduced height) — no new tab, bypassing 'switchbuf'.
#[tokio::test]
async fn ctrl_x_opens_a_buffer_in_a_horizontal_split() {
    let dir = temp_dir("picker_ctrl_x_buf");
    let (rpc, mut incoming) = start(&dir, "").await;
    let (_d, _zebra, _mango, zebra_buf) =
        two_tabs_two_buffers(&rpc, "picker_ctrl_x_buf_files").await;

    exec_lua(&rpc, "btv.picker.open('buffers')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "zebra");
    poll_menu(&rpc, &mut incoming).await;
    feed(&rpc, "<C-x>");
    bemtvi_test_harness::barrier(&rpc).await;

    assert_eq!(tab_count(&rpc).await, 2, "<C-x> opens no new tab");
    assert_eq!(cur_tab(&rpc).await, 2, "the split is in the current tab");
    assert_eq!(win_count(&rpc).await, 2, "<C-x> split the window");
    assert_eq!(cur_buf(&rpc).await, zebra_buf, "the split shows the buffer");
    assert!(
        win_width(&rpc).await >= 78,
        "a horizontal split keeps full width, got {}",
        win_width(&rpc).await
    );
}

/// `<C-v>` on a `buffers` entry opens it in a vertical split (a new window, reduced
/// width, full height).
#[tokio::test]
async fn ctrl_v_opens_a_buffer_in_a_vertical_split() {
    let dir = temp_dir("picker_ctrl_v_buf");
    let (rpc, mut incoming) = start(&dir, "").await;
    let (_d, _zebra, _mango, zebra_buf) =
        two_tabs_two_buffers(&rpc, "picker_ctrl_v_buf_files").await;

    exec_lua(&rpc, "btv.picker.open('buffers')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "zebra");
    poll_menu(&rpc, &mut incoming).await;
    feed(&rpc, "<C-v>");
    bemtvi_test_harness::barrier(&rpc).await;

    assert_eq!(cur_tab(&rpc).await, 2, "the split is in the current tab");
    assert_eq!(win_count(&rpc).await, 2, "<C-v> split the window");
    assert_eq!(
        cur_buf(&rpc).await,
        zebra_buf,
        "the vsplit shows the buffer"
    );
    assert!(
        win_width(&rpc).await < 60,
        "a vertical split narrows the window, got {}",
        win_width(&rpc).await
    );
}

/// `<C-x>` on a located item opens its file in a split with the cursor on the
/// item's row/col.
#[tokio::test]
async fn ctrl_x_opens_a_located_item_in_a_split() {
    let dir = temp_dir("picker_ctrl_x_loc");
    let file = dir.join("locfile.txt");
    std::fs::write(&file, "one\ntwo\nthree\nfour\n").expect("write file");
    let src = format!(
        r#"
btv.picker.source {{
  name = "locs",
  items = function(ctx)
    ctx.push {{ text = "to three", path = "{f}", row = 3, col = 2 }}
  end,
  confirm = function(item, mode) btv.picker.edit(item, mode) end,
}}
"#,
        f = q(&file),
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('locs')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "<C-x>");
    bemtvi_test_harness::barrier(&rpc).await;

    assert_eq!(tab_count(&rpc).await, 1, "<C-x> opens no new tab");
    assert_eq!(win_count(&rpc).await, 2, "<C-x> split the window");
    assert_eq!(
        lines(&rpc).await,
        vec!["one", "two", "three", "four"],
        "the split shows the file"
    );
    assert_eq!(cursor(&rpc).await, (3, 1), "the cursor landed on the item");
    let _ = win_height(&rpc).await; // height is reduced; exact value depends on layout
}

// ----- resume (telescope's `resume` / `<leader>fr`) --------------------------

#[tokio::test]
async fn resume_reopens_the_last_picker_with_its_query() {
    // `btv.picker.resume()` replays the closed picker's frozen content: the displayed
    // rows and the prompt text come back exactly as they were.
    let dir = temp_dir("picker_resume_query");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    // Open, narrow to "ap", then close without confirming.
    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "ap");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("filtered"));
    assert_eq!(menu_items(&menu), vec!["apple", "apricot"]);
    feed(&rpc, "<Esc>");

    assert_eq!(
        exec_lua(&rpc, "return btv.picker._last.name")
            .await
            .as_str(),
        Some("fruits"),
        "the resume slot remembers the source",
    );

    // Resume: the same picker reopens with the same rows and prompt.
    exec_lua(&rpc, "btv.picker.resume()").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("resumed menu"));
    assert_eq!(
        menu_items(&menu),
        vec!["apple", "apricot"],
        "resume replays the exact rows the picker showed at close",
    );
    assert_eq!(
        map_get(&menu, "query").and_then(Value::as_str),
        Some("ap"),
        "the prompt shows the resumed query",
    );
}

#[tokio::test]
async fn resume_restores_the_highlighted_row_and_marks() {
    // Resume restores the *selection*, not just the query: the highlighted row lands
    // back where it was, and multi-select marks reappear on the same items.
    let dir = temp_dir("picker_resume_selection");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");

    // Mark apple + apricot (each <Tab> marks the row and advances), landing the
    // highlight on banana (row 2).
    feed(&rpc, "<Tab>"); // mark apple -> cursor on apricot
    feed(&rpc, "<Tab>"); // mark apricot -> cursor on banana
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("marked"));
    assert_eq!(menu_selected(&menu), Some(2), "highlight on banana");
    assert_eq!(
        menu_marked(&menu),
        vec![true, true, false, false],
        "apple + apricot marked",
    );
    feed(&rpc, "<Esc>");

    // Resume: same highlight, same marks.
    exec_lua(&rpc, "btv.picker.resume()").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("resumed"));
    assert_eq!(
        menu_items(&menu),
        vec!["apple", "apricot", "banana", "cherry"]
    );
    assert_eq!(
        menu_selected(&menu),
        Some(2),
        "resume restores the highlighted row",
    );
    assert_eq!(
        menu_marked(&menu),
        vec![true, true, false, false],
        "resume restores the multi-select marks",
    );
}

#[tokio::test]
async fn resume_with_no_prior_picker_is_a_graceful_noop() {
    // Before any picker has opened, `resume()` notifies and opens nothing — it must
    // never error (a `<leader>fr` on a fresh session is harmless).
    let dir = temp_dir("picker_resume_empty");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    let ok = exec_lua(&rpc, "return pcall(btv.picker.resume)").await;
    assert_eq!(ok, Value::Boolean(true), "resume never errors");
    assert!(
        poll_menu(&rpc, &mut incoming).await.is_none(),
        "no picker opens when there is nothing to resume",
    );
}

#[tokio::test]
async fn resume_after_confirm_replays_the_list() {
    // Closing via confirm (not just cancel) also snapshots, so resuming after picking
    // an item reopens the same frozen list with the highlight on the confirmed row.
    let dir = temp_dir("picker_resume_confirm");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    exec_lua(&rpc, "_G.picked = nil; btv.picker.open('fruits')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "ap");
    poll_menu(&rpc, &mut incoming).await.expect("filtered");
    feed(&rpc, "<CR>");
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_str(),
        Some("apple"),
        "confirm fired",
    );

    // Resume reopens the picker as it was at confirm: same rows, same prompt.
    exec_lua(&rpc, "btv.picker.resume()").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("resumed"));
    assert_eq!(menu_items(&menu), vec!["apple", "apricot"]);
    assert_eq!(map_get(&menu, "query").and_then(Value::as_str), Some("ap"));

    // Confirming again works — the item tables survived the snapshot/resume.
    exec_lua(&rpc, "_G.picked = nil").await;
    feed(&rpc, "<CR>");
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_str(),
        Some("apple"),
        "confirm still resolves the item after a resume",
    );
}

#[tokio::test]
async fn a_non_resumable_source_does_not_clobber_the_resume_slot() {
    // `resumable = false` (the cmdline file completer) opens without touching the
    // resume slot, so a transient internal picker can't shadow the last real one —
    // `<leader>fr` still reopens the user-facing picker.
    let dir = temp_dir("picker_resume_optout");
    let src = format!(
        "{STATIC_SRC}\n\
         btv.picker.source {{ name = 'scratch', resumable = false,\n\
           items = function(ctx) ctx.push {{ text = 'x' }} end }}"
    );
    let (rpc, mut incoming) = start(&dir, &src).await;

    // A real picker, narrowed and closed — it owns the resume slot.
    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    poll_menu(&rpc, &mut incoming).await.expect("fruits opens");
    feed(&rpc, "ap");
    poll_menu(&rpc, &mut incoming).await.expect("filtered");
    feed(&rpc, "<Esc>");

    // The transient picker opens and closes without taking the slot.
    exec_lua(&rpc, "btv.picker.open('scratch')").await;
    poll_menu(&rpc, &mut incoming).await.expect("scratch opens");
    feed(&rpc, "<Esc>");

    assert_eq!(
        exec_lua(&rpc, "return btv.picker._last.name")
            .await
            .as_str(),
        Some("fruits"),
        "the non-resumable picker left the slot on the last real one",
    );

    // Resume reopens fruits at "ap", not the scratch picker.
    exec_lua(&rpc, "btv.picker.resume()").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("resumed"));
    assert_eq!(menu_items(&menu), vec!["apple", "apricot"]);
}

#[tokio::test]
async fn resume_snapshot_is_bounded_to_a_window_around_the_cursor() {
    // A huge result set isn't kept whole — the snapshot (and the retained item
    // tables) are bounded to a window around the cursor, so a closed 100k-row picker
    // doesn't pin its entire list in memory.
    let dir = temp_dir("picker_resume_window");
    let src = r#"
btv.picker.source {
  name = "many",
  items = function(ctx)
    for i = 0, 2999 do ctx.push { text = string.format("item%04d", i) } end
  end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;

    exec_lua(&rpc, "btv.picker.open('many')").await;
    poll_menu(&rpc, &mut incoming).await.expect("opens");
    feed(&rpc, "<Esc>");

    // Only the window's item tables are retained for resume (≤ RESUME_WINDOW = 1000),
    // not all 3000.
    let kept = exec_lua(
        &rpc,
        "local n = 0; for _ in pairs(btv.picker._last.picker.items) do n = n + 1 end; return n",
    )
    .await;
    assert_eq!(
        kept,
        Value::from(1000),
        "retained items are bounded to the window",
    );

    // Resume still works — the windowed rows replay, starting at the cursor (row 0).
    exec_lua(&rpc, "btv.picker.resume()").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("resumed"));
    assert_eq!(
        menu_items(&menu).first().map(String::as_str),
        Some("item0000"),
        "the window starts at the cursor (row 0)",
    );
}

/// A dynamic source whose result *order* changes every run (live-grep's reality).
/// Each call flips the order, so re-running on resume would show a DIFFERENT list —
/// resume must replay the captured snapshot instead, without invoking the source.
const SHUFFLING_SRC: &str = r#"
_G.run = 0
btv.picker.source {
  name = "shuf",
  dynamic = true,
  debounce = 0,
  items = function(ctx)
    _G.run = _G.run + 1
    if _G.run % 2 == 1 then
      ctx.push { text = "one" }
      ctx.push { text = "two" }
    else
      ctx.push { text = "two" }
      ctx.push { text = "one" }
    end
  end,
  confirm = function(item) _G.picked = item.text end,
}
"#;

#[tokio::test]
async fn resume_replays_the_snapshot_without_rerunning_a_dynamic_source() {
    // The crux: a live-grep-style source has no stable order, so resume can't re-run
    // it — it replays the exact rows captured at close.
    let dir = temp_dir("picker_resume_dynamic");
    let (rpc, mut incoming) = start(&dir, SHUFFLING_SRC).await;

    exec_lua(&rpc, "btv.picker.open('shuf')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    assert_eq!(menu_items(&menu), vec!["one", "two"], "first run order");
    assert_eq!(exec_lua(&rpc, "return _G.run").await, Value::from(1));
    feed(&rpc, "<Esc>");

    // Resume shows the SAME rows — and the source was not invoked again (run still 1).
    // A re-run would flip to ["two", "one"].
    exec_lua(&rpc, "btv.picker.resume()").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("resumed"));
    assert_eq!(
        menu_items(&menu),
        vec!["one", "two"],
        "resume replays the frozen snapshot, not a fresh (reordered) search",
    );
    assert_eq!(
        exec_lua(&rpc, "return _G.run").await,
        Value::from(1),
        "the source was NOT re-run on resume",
    );

    // Confirm resolves the snapshot's item; editing the query DOES re-run the source.
    feed(&rpc, "x");
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("re-ran on edit");
    assert_eq!(
        exec_lua(&rpc, "return _G.run").await,
        Value::from(2),
        "a query edit after resume re-runs the live source",
    );
}

/// The `curbuf` / `diagnostics` / `keymaps` / `pickers` sources are shipped
/// built-in (no config needed) and drive for real on a bare server: `curbuf`
/// navigates the cursor, and `diagnostics` lists a set diagnostic.
#[tokio::test]
async fn builtin_native_sources_drive_without_config() {
    let dir = temp_dir("picker_builtin_native");
    let (rpc, mut incoming) = start(&dir, "").await;

    // All four register out of the box.
    let ok = exec_lua(
        &rpc,
        r#"local s = btv.picker._sources
           for _, n in ipairs({ "curbuf","diagnostics","keymaps","pickers" }) do
             if s[n] == nil then return "missing:" .. n end
           end
           return "ok""#,
    )
    .await;
    assert_eq!(ok.as_str(), Some("ok"), "native sources ship built-in");

    // curbuf: give the buffer lines, pick the second row, cursor jumps to line 2.
    feed(&rpc, "ione<CR>two<CR>three<Esc>gg");
    exec_lua(&rpc, "btv.picker.open('curbuf')").await;
    poll_menu(&rpc, &mut incoming).await.expect("curbuf opens");
    feed(&rpc, "<C-n>");
    feed(&rpc, "<CR>");
    let (line, _) = cursor(&rpc).await;
    assert_eq!(line, 2, "confirming the second curbuf row jumps to line 2");

    // diagnostics: set one, then it shows up in the diagnostics picker.
    exec_lua(
        &rpc,
        "btv.diagnostic.set(1, 0, { { lnum = 1, col = 0, message = 'boom', \
         severity = btv.diagnostic.severity.ERROR } })",
    )
    .await;
    exec_lua(&rpc, "btv.picker.open('diagnostics')").await;
    let m = poll_menu(&rpc, &mut incoming)
        .await
        .expect("diagnostics opens");
    let items = menu_items(&menu_of(&m));
    assert!(
        items
            .iter()
            .any(|r| r.contains("boom") && r.starts_with("E ")),
        "the set diagnostic appears in the picker, got {items:?}"
    );
    feed(&rpc, "<Esc>");

    // keymaps: a space-leader map's lhs renders as `<Space>` notation, not a
    // hard-to-see literal blank (btv.keytrans), so the row is legible.
    exec_lua(
        &rpc,
        "vim.g.mapleader = ' '; btv.keymap.set('n', '<leader>xy', function() end, \
         { desc = 'space leader probe' })",
    )
    .await;
    exec_lua(&rpc, "btv.picker.open('keymaps')").await;
    poll_menu(&rpc, &mut incoming).await.expect("keymaps opens");
    // Filter to the probe map (the list windows its projection, so type to surface it).
    feed(&rpc, "xy");
    let mut rows = Vec::new();
    for _ in 0..40 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            rows = menu_items(&menu_of(&m));
            if rows.iter().any(|r| r.contains("xy")) {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        rows.iter().any(|r| r.contains("<Space>xy")),
        "the space-leader map shows as <Space>xy, got {rows:?}"
    );
    assert!(
        !rows.iter().any(|r| r.contains("  xy ")),
        "the lhs is not rendered with a literal leading space, got {rows:?}"
    );
}

/// The `keymaps` picker also lists the CURRENT buffer's buffer-local maps (not just
/// the globals), so a plugin's on-buffer bindings are discoverable while its buffer
/// is focused — the "what does `a` do in the tree?" case. A buffer-local map shadows
/// a global one at the same lhs, and buffer-local rows carry a `@` marker.
#[tokio::test]
async fn keymaps_picker_lists_buffer_local_and_shadows_globals() {
    let dir = temp_dir("picker_keymaps_buflocal");
    let (rpc, mut incoming) = start(&dir, "").await;

    // A plugin-style buffer-local map on the current buffer (the `a` → create case),
    // a GLOBAL map at `gx`, and a BUFFER-LOCAL map at the same `gx` that must shadow
    // the global (only the binding that actually fires should appear).
    exec_lua(
        &rpc,
        "btv.keymap.set('n', 'aa', function() end, \
           { buffer = 0, desc = 'bemtvi-tree: Create a file' })
         btv.keymap.set('n', 'gx', function() end, { desc = 'global probe' })
         btv.keymap.set('n', 'gx', function() end, \
           { buffer = 0, desc = 'buflocal shadow probe' })",
    )
    .await;

    // The buffer-local plugin map is discoverable: filter to it and it shows with the
    // `@` buffer-local marker and its friendly description.
    exec_lua(&rpc, "btv.picker.open('keymaps')").await;
    poll_menu(&rpc, &mut incoming).await.expect("keymaps opens");
    feed(&rpc, "Create");
    let mut rows = Vec::new();
    for _ in 0..40 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            rows = menu_items(&menu_of(&m));
            if rows.iter().any(|r| r.contains("Create a file")) {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        rows.iter().any(|r| r.contains("@")
            && r.contains("aa")
            && r.contains("bemtvi-tree: Create a file")),
        "the buffer-local plugin map shows with a @ marker and friendly desc, got {rows:?}"
    );
    feed(&rpc, "<Esc>");

    // Shadowing: `gx` has both a global and a buffer-local map. Only the buffer-local
    // one (which is what fires) appears — the global `gx` is dropped.
    exec_lua(&rpc, "btv.picker.open('keymaps')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("keymaps reopens");
    feed(&rpc, "gx");
    let mut rows = Vec::new();
    for _ in 0..40 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            rows = menu_items(&menu_of(&m));
            if rows.iter().any(|r| r.contains("gx")) {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let gx: Vec<&String> = rows.iter().filter(|r| r.contains("gx")).collect();
    assert!(
        gx.iter().any(|r| r.contains("buflocal shadow probe")),
        "the buffer-local gx map is listed, got {rows:?}"
    );
    assert!(
        !gx.iter().any(|r| r.contains("global probe")),
        "the global gx map is shadowed by the buffer-local one and not listed, got {rows:?}"
    );
    feed(&rpc, "<Esc>");
}

/// `btv.mark.list` reads the server-pushed `btv._marks` mirror, and the built-in
/// `marks` picker lists + jumps to a set mark. Bare server, driven for real:
/// set mark `a` on a distinct line, confirm it via the picker, cursor lands there.
#[tokio::test]
async fn builtin_marks_list_and_picker_jump() {
    let dir = temp_dir("picker_marks");
    let (rpc, mut incoming) = start(&dir, "").await;

    // Three lines; put mark `a` on the middle (uniquely-worded) one, cursor back up.
    feed(&rpc, "iaaa first<CR>zzz middle<CR>ccc last<Esc>2Gma gg");

    // btv.mark.list surfaces mark `a` at the 0-based middle line (1) with its text.
    let info = exec_lua(
        &rpc,
        r#"for _, m in ipairs(btv.mark.list()) do
             if m.name == "a" then return m.line .. "|" .. m.text end
           end
           return "no-a""#,
    )
    .await;
    assert_eq!(
        info.as_str(),
        Some("1|zzz middle"),
        "btv.mark.list reports mark a at line 1 (0-based) with the line's text"
    );

    // The picker lists it; filter to the unique word and confirm the jump.
    exec_lua(&rpc, "btv.picker.open('marks')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("marks picker opens");
    feed(&rpc, "zzz");
    let mut rows = Vec::new();
    for _ in 0..40 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            rows = menu_items(&menu_of(&m));
            if rows.iter().any(|r| r.contains("zzz middle")) {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    // The mark's name is the row's pinned tag, so it leads the row whatever the
    // column widths work out to.
    assert!(
        rows.iter()
            .any(|r| r.starts_with("a ") && r.contains("zzz middle")),
        "the marks picker lists mark a, got {rows:?}"
    );
    feed(&rpc, "<CR>");
    let (line, _) = cursor(&rpc).await;
    assert_eq!(
        line, 2,
        "confirming mark a jumps the cursor to line 2 (1-based)"
    );
}

/// The built-in `jumplist` picker reads the window jumplist mirror
/// (`btv.jumplist.get`), lists the focused window's jump history newest-first with
/// each entry's line text, and confirming a row jumps the cursor there. Bare
/// server: build a jump from line 2, then jump away — the recorded departure shows
/// up and picking it returns the cursor to it.
#[tokio::test]
async fn builtin_jumplist_picker_lists_and_jumps() {
    let dir = temp_dir("picker_jumplist");
    let (rpc, mut incoming) = start(&dir, "").await;

    // Ships built-in with no config.
    let ok = exec_lua(&rpc, "return tostring(btv.picker._sources.jumplist ~= nil)").await;
    assert_eq!(ok.as_str(), Some("true"), "jumplist source ships built-in");

    // Three lines; sit on the uniquely-worded middle line, then `G` (a jump) records
    // it as a departure the jumplist remembers.
    feed(&rpc, "iaaa first<CR>zzz middle<CR>ccc last<Esc>2GG");

    // The picker lists the recorded departure (line 2, its text); filter, confirm.
    exec_lua(&rpc, "btv.picker.open('jumplist')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("jumplist picker opens");
    feed(&rpc, "zzz");
    let mut rows = Vec::new();
    for _ in 0..40 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            rows = menu_items(&menu_of(&m));
            if rows.iter().any(|r| r.contains("zzz middle")) {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        rows.iter()
            .any(|r| r.contains("2:") && r.contains("zzz middle")),
        "the jumplist picker lists the line-2 departure, got {rows:?}"
    );
    feed(&rpc, "<CR>");
    let (line, _) = cursor(&rpc).await;
    assert_eq!(
        line, 2,
        "confirming the jumplist row jumps the cursor back to line 2 (1-based)"
    );
}

/// The shipped `files` source searches **unrestricted**: a `.gitignore`d file and a
/// dotfile both show up (`rg -uu` = `--no-ignore --hidden`), while `.git`'s own
/// contents stay out. Hermetic without pinning a binary — every leg of the fallback
/// chain (`rg -uu -g'!.git'` → `find … -not -path '*/.git/*'` → `btv.fs.walk{hidden}`,
/// whose default `skip` prunes `.git`) is specified to produce exactly this set, so
/// the assertion holds whichever one the machine lands on.
#[tokio::test]
async fn builtin_files_picker_lists_ignored_and_hidden_files() {
    // `:cd` below is `std::env::set_current_dir` — process-wide, and this binary runs its
    // tests concurrently — so a `files` / `live_grep` child spawned here would otherwise
    // search whatever directory another test had just cd'd into (observed: this test
    // matching `picker_grep_nomatch`'s `a.txt`). Hold the lock for the whole body.
    let _serial = serial_lock().lock().await;

    let dir = temp_dir("picker_files_unrestricted_cfg");
    let proj = temp_dir("picker_files_unrestricted");
    // A git repo (rg honors .gitignore only inside one) with one ignored file, one
    // dotfile, one plain file, and a `.git` entry that must never be listed.
    std::fs::create_dir(proj.join(".git")).expect("mkdir .git");
    std::fs::write(proj.join(".git").join("config"), "[core]\n").expect("write .git/config");
    std::fs::write(proj.join(".gitignore"), "ignored.txt\n").expect("write .gitignore");
    std::fs::write(proj.join("ignored.txt"), "x\n").expect("write ignored.txt");
    std::fs::write(proj.join(".hidden.txt"), "x\n").expect("write .hidden.txt");
    std::fs::write(proj.join("visible.txt"), "x\n").expect("write visible.txt");

    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    exec_lua(&rpc, "btv.picker.open('files')").await;
    let mut rows = Vec::new();
    for _ in 0..60 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            rows = menu_items(&menu_of(&m));
            if rows.len() >= 4 {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    for want in ["visible.txt", "ignored.txt", ".hidden.txt", ".gitignore"] {
        assert!(
            rows.iter().any(|r| r == want),
            "the files picker is unrestricted, so it lists {want}; got {rows:?}"
        );
    }
    assert!(
        !rows.iter().any(|r| r.starts_with(".git/")),
        ".git's contents stay out of the listing; got {rows:?}"
    );
}

/// Same for `live_grep`: the match inside a `.gitignore`d file and inside a dotfile
/// both surface. Binary-agnostic for the same reason as the `files` test — `rg -uu`,
/// `grep -rnI --exclude-dir=.git` and the `btv.fs` walk all search this set.
#[tokio::test]
async fn builtin_live_grep_searches_ignored_and_hidden_files() {
    let _serial = serial_lock().lock().await;

    let dir = temp_dir("picker_grep_unrestricted_cfg");
    let proj = temp_dir("picker_grep_unrestricted");
    std::fs::create_dir(proj.join(".git")).expect("mkdir .git");
    std::fs::write(proj.join(".gitignore"), "ignored.txt\n").expect("write .gitignore");
    for name in ["ignored.txt", ".hidden.txt", "visible.txt"] {
        std::fs::write(proj.join(name), "zqxneedle here\n").expect("write file");
    }

    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    exec_lua(&rpc, "btv.picker.open('live_grep')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("live_grep picker opens");
    feed(&rpc, "zqxneedle");

    let mut rows = Vec::new();
    for _ in 0..200 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            let now = menu_items(&menu_of(&m));
            if now.len() >= rows.len() {
                rows = now;
            }
            if rows.len() >= 3 {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    for want in ["ignored.txt", ".hidden.txt", "visible.txt"] {
        assert!(
            rows.iter().any(|r| r.starts_with(&format!("{want}:"))),
            "live_grep is unrestricted, so it matches inside {want}; got {rows:?}"
        );
    }
}

/// The per-row two-column `layouts` the picker projects: `(head, match start, match
/// end, pinned tag)` char offsets, `None` for a plain row. Empty when no row declares
/// one.
fn menu_layouts(menu: &[(Value, Value)]) -> Vec<Option<(usize, usize, usize, usize)>> {
    let Some(Value::Array(a)) = map_get(menu, "layouts") else {
        return Vec::new();
    };
    a.iter()
        .map(|v| match v {
            Value::Array(t) if t.len() == 4 => Some((
                t[0].as_u64()? as usize,
                t[1].as_u64()? as usize,
                t[2].as_u64()? as usize,
                t[3].as_u64()? as usize,
            )),
            _ => None,
        })
        .collect()
}

/// A `live_grep` hit is a TWO-COLUMN row, not one `file:line:col:text` string: the
/// location head and the matched line travel with the char offsets a client fits
/// them by (so a long line can't squeeze the file name off the row) and with the
/// hit's own range (so it highlights, like a `files` fuzzy match). The body is the
/// matched line with its leading indentation stripped — a deeply-indented hit would
/// otherwise spend the row's width on whitespace.
///
/// Binary-agnostic like the other shipped-source tests: every leg of the chain
/// (`rg` → `grep` → the `btv.fs` walk) goes through the same `emit`, and the head is
/// asserted by *shape* since only `rg` reports a real column.
#[tokio::test]
async fn live_grep_rows_carry_the_location_head_and_the_hit() {
    let _serial = serial_lock().lock().await;

    let dir = temp_dir("picker_grep_layout_cfg");
    let proj = temp_dir("picker_grep_layout");
    // A hit far into a long, deeply indented line — the case that used to render as
    // the matched text and nothing else.
    let line = format!("            lead {} zqxneedle tail", "x".repeat(200));
    std::fs::write(proj.join("deep.txt"), format!("{line}\n")).expect("write file");

    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    exec_lua(&rpc, "btv.picker.open('live_grep')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("live_grep picker opens");
    feed(&rpc, "zqxneedle");

    let (mut rows, mut layouts) = (Vec::new(), Vec::new());
    for _ in 0..200 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            let menu = menu_of(&m);
            let now = menu_items(&menu);
            if !now.is_empty() {
                rows = now;
                layouts = menu_layouts(&menu);
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(rows.len(), 1, "one hit; got {rows:?}");
    let row = &rows[0];
    let layout = layouts
        .first()
        .copied()
        .flatten()
        .unwrap_or_else(|| panic!("the row carries a two-column layout; got {layouts:?}"));
    let (head, mstart, mend, tag) = layout;
    assert_eq!(tag, 0, "a pure-location head pins nothing");

    let chars: Vec<char> = row.chars().collect();
    let head_str: String = chars[..head].iter().collect();
    assert!(
        head_str.starts_with("deep.txt:1:") && head_str.ends_with(": "),
        "the head is the location column: {head_str:?}"
    );
    let body: String = chars[head..].iter().collect();
    assert!(
        body.starts_with("lead "),
        "the body drops the line's leading indentation: {body:?}"
    );
    assert_eq!(
        body.trim_end(),
        line.trim_start(),
        "and is otherwise the matched line: {body:?}"
    );
    assert_eq!(
        chars[mstart..mend].iter().collect::<String>(),
        "zqxneedle",
        "the hit's own char range is what the client highlights: {row:?}"
    );
}

/// A hit in a **pathologically long** line (a minified bundle, a one-line JSON blob)
/// is clipped to a window around the hit. Uncut, the line arrives once per hit on it
/// and each row then carries the whole of it — into the item list, across the bridge
/// and into every frame — for a body the widget windows to the row's width anyway,
/// which cost half a second per keystroke on a 1MB line. The clip is a safety cap,
/// not a display rule: it is wider than any terminal, so an ordinary line (the test
/// above) is untouched.
#[tokio::test]
async fn live_grep_clips_a_pathologically_long_line_around_the_hit() {
    let _serial = serial_lock().lock().await;

    let dir = temp_dir("picker_grep_clip_cfg");
    let proj = temp_dir("picker_grep_clip");
    let line = format!("{}zqxneedle{}", "x".repeat(20_000), "y".repeat(20_000));
    std::fs::write(proj.join("bundle.js"), format!("{line}\n")).expect("write file");

    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    exec_lua(&rpc, "btv.picker.open('live_grep')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("live_grep picker opens");
    feed(&rpc, "zqxneedle");

    let (mut rows, mut layouts) = (Vec::new(), Vec::new());
    for _ in 0..200 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            let menu = menu_of(&m);
            let now = menu_items(&menu);
            if !now.is_empty() {
                rows = now;
                layouts = menu_layouts(&menu);
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(rows.len(), 1, "one hit; got {} rows", rows.len());
    let (head, mstart, mend, _tag) = layouts
        .first()
        .copied()
        .flatten()
        .unwrap_or_else(|| panic!("the row carries a two-column layout; got {layouts:?}"));
    let chars: Vec<char> = rows[0].chars().collect();
    assert!(
        chars.len() < 4_000,
        "the row is bounded, not the whole 40k-char line: {} chars",
        chars.len()
    );
    let body: String = chars[head..].iter().collect();
    assert!(
        body.starts_with('…') && body.ends_with('…'),
        "each cut end is marked: {:?}…{:?}",
        &body[..8.min(body.len())],
        &body[body.len() - 8..]
    );
    assert_eq!(
        chars[mstart..mend].iter().collect::<String>(),
        "zqxneedle",
        "and the hit's char range still points at the hit inside the clip"
    );
}

/// A long line with MANY hits (a source map, a minified bundle) is read once, not
/// once per hit. `rg --vimgrep` repeats the whole line for every hit on it, so a
/// 1MB line with 2000 hits streamed 2GB into Lua — and each hit then re-copied and
/// re-scanned the full line — which took a 68k-file Nuxt project's `the` search to
/// 8GB of output and 4GB of Lua heap. Every hit must still become its own row,
/// clipped around and highlighting *that* hit.
#[tokio::test]
async fn live_grep_reads_a_long_many_hit_line_once_not_once_per_hit() {
    // `rg --vimgrep` reports a row per hit; the `grep` fallback, one per line.
    if !have_rg() {
        eprintln!("skip: rg not installed");
        return;
    }
    let _serial = serial_lock().lock().await;

    let dir = temp_dir("picker_grep_flood_cfg");
    let proj = temp_dir("picker_grep_flood");
    // 2000 hits, each after 500 bytes of filler: a ~1MB single line.
    let line = format!("{}zqxneedle", "x".repeat(500)).repeat(2000);
    std::fs::write(proj.join("bundle.js.map"), format!("{line}\n")).expect("write file");

    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    let opened = std::time::Instant::now();
    exec_lua(
        &rpc,
        "btv.picker.open('live_grep', { query = 'zqxneedle' })",
    )
    .await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("live_grep picker opens");
    let mut total = 0u64;
    while opened.elapsed() < std::time::Duration::from_secs(5) {
        total = exec_lua(&rpc, "return btv._picker and btv._picker.nitems or 0")
            .await
            .as_u64()
            .unwrap_or(0);
        if total >= 2000 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        total,
        2000,
        "every hit is a row, promptly ({:?})",
        opened.elapsed()
    );

    // Each row is bounded, jumps to its own hit, and highlights it.
    let report = exec_lua(
        &rpc,
        r#"
        -- `match` is a CHAR range (a clip's `…` is one char, three bytes).
        local function hit(it)
          if not it.match then return nil end
          local a = utf8.offset(it.text, it.match[1])
          local b = utf8.offset(it.text, it.match[2] + 1) - 1
          return it.text:sub(a, b)
        end
        local bad, longest = {}, 0
        for i = 1, btv._picker.nitems do
          local it = btv._picker.items[i]
          longest = math.max(longest, #it.text)
          if it.col ~= (i - 1) * 509 + 501 then
            bad[#bad + 1] = "row " .. i .. " col " .. tostring(it.col)
          elseif hit(it) ~= "zqxneedle" then
            bad[#bad + 1] = "row " .. i .. " highlights " .. tostring(hit(it))
          end
          if #bad > 3 then break end
        end
        return table.concat(bad, "; ") .. "|" .. longest
        "#,
    )
    .await;
    let report = report.as_str().unwrap_or_default().to_string();
    let (bad, longest) = report.split_once('|').expect("report");
    assert_eq!(bad, "", "every row targets and highlights its own hit");
    assert!(
        longest.parse::<usize>().unwrap() < 4_000,
        "rows are clipped, not the whole line: {longest} bytes"
    );
}

/// A row's `(head, match start, match end)` are char offsets into an **unbounded
/// label** — a hit past 65535 chars into a line (a minified bundle, a one-line JSON
/// blob) is an ordinary row, not a screen coordinate that fits in a `u16`. They used
/// to cross the bridge as one, so `btv._picker_push` rejected the whole batch
/// ("error converting Lua integer to u16 (out of range)") — an unhandled promise
/// rejection that lost every row pushed with it.
#[tokio::test]
async fn a_row_whose_match_is_past_a_u16_of_chars_still_crosses_the_bridge() {
    let _serial = serial_lock().lock().await;

    let dir = temp_dir("picker_wide_layout_cfg");
    let (rpc, mut incoming) = start(&dir, "").await;

    // A two-column row whose body puts the hit well beyond `u16::MAX` chars in.
    exec_lua(
        &rpc,
        r#"
        btv.picker.source({
          name = "wide_row_test",
          dynamic = true,
          items = function(ctx)
            local lead = string.rep("x", 70000)
            ctx.push({ head = "h: ", text = lead .. "zqxneedle", match = { 70001, 70009 } })
          end,
        })
        btv.picker.open('wide_row_test')
        "#,
    )
    .await;

    let (mut rows, mut layouts) = (Vec::new(), Vec::new());
    for _ in 0..200 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            let menu = menu_of(&m);
            let now = menu_items(&menu);
            if !now.is_empty() {
                rows = now;
                layouts = menu_layouts(&menu);
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(rows.len(), 1, "the pushed row survives the crossing");
    let (head, mstart, mend, _tag) = layouts
        .first()
        .copied()
        .flatten()
        .unwrap_or_else(|| panic!("the row carries a two-column layout; got {layouts:?}"));
    let chars: Vec<char> = rows[0].chars().collect();
    assert_eq!(head, 3, "the head is the declared location column");
    assert!(
        mstart > u16::MAX as usize,
        "the hit is past a u16 of chars: {mstart}"
    );
    assert_eq!(
        chars[mstart..mend].iter().collect::<String>(),
        "zqxneedle",
        "and its char range still points at the hit"
    );
}

/// `live_grep`'s fallback chain (`rg` → `grep` → the `btv.fs` walk) must step to the
/// next leg only when the previous binary **isn't there**, never because it ran and
/// found nothing. Zero matches is a legitimate answer, and re-searching the whole
/// tree twice more for it is what left the *previous* query's rows on screen for
/// however long the pointless re-searches took ("type AAA, get hits; narrow to
/// AAA_BBB, keep seeing AAA's hits").
///
/// Binary-agnostic: the assertion is that a no-match query spawns exactly the same
/// commands as a matching one, whichever leg the machine lands on.
#[tokio::test]
async fn live_grep_stops_at_the_first_working_tool_even_with_no_matches() {
    let _serial = serial_lock().lock().await;

    let dir = temp_dir("picker_grep_nomatch_cfg");
    let proj = temp_dir("picker_grep_nomatch");
    std::fs::write(proj.join("a.txt"), "zqxneedle here\n").expect("write a.txt");

    // Record every binary the source spawns, in order.
    let init = r#"
_G.cmds = {}
local real = btv.run_stream
btv.run_stream = function(spec)
  _G.cmds[#_G.cmds + 1] = spec.cmd
  return real(spec)
end
"#;
    let (rpc, mut incoming) = start(&dir, init).await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    exec_lua(&rpc, "btv.picker.open('live_grep')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("live_grep picker opens");

    // A query that matches: the chain stops at the first tool that works.
    feed(&rpc, "zqxneedle");
    let mut rows = Vec::new();
    for _ in 0..200 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            rows = menu_items(&menu_of(&m));
            if !rows.is_empty() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(!rows.is_empty(), "the matching query produced hits");
    let matched = exec_lua(&rpc, "return table.concat(_G.cmds, ',')")
        .await
        .as_str()
        .unwrap_or_default()
        .to_string();

    // Narrow it to something nothing contains. Reset the log *before* typing so the
    // debounced run records only this query's spawns.
    exec_lua(&rpc, "_G.cmds = {}").await;
    feed(&rpc, "_absent");
    for _ in 0..200 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            rows = menu_items(&menu_of(&m));
            if rows.is_empty() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        rows.is_empty(),
        "a query with no matches clears the previous query's rows; got {rows:?}"
    );
    let empty = exec_lua(&rpc, "return table.concat(_G.cmds, ',')")
        .await
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        empty, matched,
        "no matches must not be read as 'that tool is missing' — the no-match query \
         spawned [{empty}] where the matching one spawned [{matched}]"
    );
}

/// A `live_grep` leg reaped mid-flight (`ctx.on_cancel` — the picker closed, or the
/// query moved on) must STOP the chain. A kill reports the same `code = -1` a missing
/// binary does, so reading the status alone would send a superseded run off to grep
/// the whole tree — and that job is unreapable, since `ctx.on_cancel` no longer
/// accepts a registration from a dead generation.
#[tokio::test]
async fn a_reaped_live_grep_leg_does_not_start_the_next_one() {
    let _serial = serial_lock().lock().await;

    let dir = temp_dir("picker_grep_reap_cfg");
    let proj = temp_dir("picker_grep_reap");
    std::fs::write(proj.join("a.txt"), "zqxneedle here\n").expect("write a.txt");

    // Stand a never-finishing child in for `rg` so the first leg is still in flight
    // when the picker closes, and log every spawn the source makes.
    let init = r#"
_G.cmds = {}
local real = btv.run_stream
btv.run_stream = function(spec)
  _G.cmds[#_G.cmds + 1] = spec.cmd
  if spec.cmd == "rg" then
    return real({ cmd = "sh", args = { "-c", "sleep 30" }, cwd = spec.cwd })
  end
  return real(spec)
end
"#;
    let (rpc, mut incoming) = start(&dir, init).await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    exec_lua(&rpc, "btv.picker.open('live_grep')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("live_grep picker opens");
    feed(&rpc, "zqxneedle");

    // Wait for the (stalled) first leg to be spawned.
    for _ in 0..200 {
        if exec_lua(&rpc, "return #_G.cmds").await.as_u64() == Some(1) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        exec_lua(&rpc, "return #_G.cmds").await.as_u64(),
        Some(1),
        "the first leg is in flight"
    );

    // Close the picker: the stalled leg is killed, and nothing may take its place.
    feed(&rpc, "<Esc>");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(
        exec_lua(&rpc, "return table.concat(_G.cmds, ',')")
            .await
            .as_str(),
        Some("rg"),
        "a killed leg ends the fallback chain — it must not spawn an unreapable grep"
    );
}

// ── include / exclude filter boxes ──────────────────────────────────────────
// The picker's two glob boxes (VSCode's "files to include" / "files to exclude"),
// revealed with `<C-g>`. The filtering itself is asserted over a real temp tree
// through the shipped `files` / `live_grep` sources, so it covers whichever leg of
// their fallback chain this machine takes — the sink filters every one of them.

/// The `menu.filters` submap, or `None` for a picker whose source isn't filterable.
fn menu_filters(menu: &[(Value, Value)]) -> Option<Vec<(Value, Value)>> {
    match map_get(menu, "filters") {
        Some(Value::Map(m)) => Some(m.clone()),
        _ => None,
    }
}

fn filter_str(menu: &[(Value, Value)], key: &str) -> String {
    menu_filters(menu)
        .and_then(|f| map_get(&f, key).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

fn filters_expanded(menu: &[(Value, Value)]) -> bool {
    menu_filters(menu)
        .and_then(|f| map_get(&f, "expanded").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// A source over a fixed path list, filterable — enough to drive the boxes without
/// spawning anything. Its items carry `path`, which is what the sink filters on.
const FILTERABLE_SRC: &str = r#"
btv.picker.source {
  name = "paths",
  filter = true,
  items = function(ctx)
    for _, p in ipairs({
      "src/main.rs", "src/net/mod.rs", "target/debug/junk.rs",
      "vendor/lib.lock", "README.md",
    }) do
      ctx.push { text = p, path = p }
    end
  end,
  confirm = function(item) end,
}
"#;

/// A temp project the shipped `files` / `live_grep` sources run over: one source
/// file, one build artifact, one vendored lock file — the shape the boxes exist to
/// separate.
fn filter_project(tag: &str) -> std::path::PathBuf {
    let proj = temp_dir(tag);
    for (rel, body) in [
        ("src/main.rs", "fn zqxmain() {}\n"),
        ("target/debug/junk.rs", "fn zqxmain() {}\n"),
        ("vendor/lib.lock", "zqxmain\n"),
        ("README.md", "zqxmain\n"),
    ] {
        let p = proj.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).expect("mkdir");
        std::fs::write(&p, body).expect("write");
    }
    proj
}

/// A `/`-spelled project-relative path in the platform's native spelling — how the
/// `files` and `live_grep` sources report a path (`src\main.rs` on Windows).
fn native(rel: &str) -> String {
    rel.replace('/', std::path::MAIN_SEPARATOR_STR)
}

/// Poll the picker's rows until `want` holds, returning the last set seen.
///
/// A predicate rather than a row count, because a filter edit makes the list *shrink*
/// — waiting for "enough rows" would return the stale pre-filter list on the first
/// poll and pass no matter what the filter did. The re-run is asynchronous (the source
/// respawns and streams), so every filter assertion has to wait for the set it expects.
async fn rows_until(
    rpc: &Rpc,
    incoming: &mut UnboundedReceiver<Incoming>,
    want: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let mut rows = Vec::new();
    for _ in 0..100 {
        if let Some(m) = poll_menu(rpc, incoming).await {
            let got = menu_items(&menu_of(&m));
            if !got.is_empty() {
                rows = got;
                if want(&rows) {
                    break;
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    rows
}

#[tokio::test]
async fn filter_boxes_are_hidden_until_toggled_then_take_the_typing() {
    // The picker opens looking exactly as it did before the boxes existed: they are
    // present in the projection but collapsed. `<C-g>` reveals them and moves focus
    // to `include`, so the next printable key edits that line and NOT the query.
    let dir = temp_dir("picker_filter_toggle");
    let (rpc, mut incoming) = start(&dir, FILTERABLE_SRC).await;
    exec_lua(&rpc, "btv.picker.open('paths')").await;

    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    assert!(
        menu_filters(&menu).is_some(),
        "a `filter = true` source projects the boxes"
    );
    assert!(
        !filters_expanded(&menu),
        "they start collapsed — the picker keeps its usual single-line shape"
    );

    feed(&rpc, "<C-g>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("revealed"));
    assert!(filters_expanded(&menu), "<C-g> reveals the rows");
    assert_eq!(
        menu_filters(&menu).and_then(|f| map_get(&f, "focus")
            .and_then(Value::as_str)
            .map(str::to_string)),
        Some("include".to_string()),
        "and moves focus into the include box"
    );

    feed(&rpc, "src");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("typed"));
    assert_eq!(filter_str(&menu, "include"), "src", "typing edits that box");
    assert_eq!(
        map_get(&menu, "query").and_then(Value::as_str),
        Some(""),
        "and never leaks into the query"
    );
    assert_eq!(
        map_get(&menu, "query_cursor").and_then(Value::as_u64),
        Some(3),
        "the caret column belongs to the focused line"
    );

    // Cycling steps include → exclude → query, and each line keeps its own text.
    feed(&rpc, "<C-g>");
    feed(&rpc, "out");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("exclude"));
    assert_eq!(filter_str(&menu, "include"), "src");
    assert_eq!(filter_str(&menu, "exclude"), "out");
    feed(&rpc, "<C-g>");
    feed(&rpc, "q");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("query"));
    assert_eq!(map_get(&menu, "query").and_then(Value::as_str), Some("q"));
    assert_eq!(
        filter_str(&menu, "exclude"),
        "out",
        "the boxes keep their text"
    );
}

#[tokio::test]
async fn a_source_that_did_not_opt_in_has_no_filter_boxes() {
    // `filter = true` is what gives a source the boxes. Without it there is nothing
    // to filter on, so the projection carries no `filters` at all and the picker's
    // map is byte-for-byte the one it always had.
    let dir = temp_dir("picker_filter_optin");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;
    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    assert!(menu_filters(&menu).is_none());

    // The key is still bound (it is a default map), but it can only say so.
    feed(&rpc, "<C-g>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("after"));
    assert!(
        menu_filters(&menu).is_none(),
        "no boxes appear on a source that has nothing to filter"
    );
}

#[tokio::test]
async fn the_exclude_box_drops_matching_paths_and_the_include_box_keeps_only_its_own() {
    let dir = temp_dir("picker_filter_paths");
    let (rpc, mut incoming) = start(&dir, FILTERABLE_SRC).await;

    // Exclude: a bare directory name hides everything under it, at any depth.
    exec_lua(&rpc, "btv.picker.open('paths', { exclude = 'target' })").await;
    let rows = rows_until(&rpc, &mut incoming, |r| {
        r.iter().any(|x| x == "README.md") && !r.iter().any(|x| x.starts_with("target/"))
    })
    .await;
    assert!(
        !rows.iter().any(|r| r.starts_with("target/")),
        "`target` excludes the whole directory; got {rows:?}"
    );
    assert!(
        rows.iter().any(|r| r == "src/main.rs"),
        "and leaves everything else; got {rows:?}"
    );
    feed(&rpc, "<Esc>");
    poll_menu(&rpc, &mut incoming).await;

    // Include: only what matches survives.
    exec_lua(&rpc, "btv.picker.open('paths', { include = 'src/**' })").await;
    let rows = rows_until(&rpc, &mut incoming, |r| {
        r.iter().all(|x| x.starts_with("src/"))
    })
    .await;
    assert!(
        !rows.is_empty() && rows.iter().all(|r| r.starts_with("src/")),
        "`src/**` keeps only the src tree; got {rows:?}"
    );
    feed(&rpc, "<Esc>");
    poll_menu(&rpc, &mut incoming).await;

    // An extension pattern with no `/` matches at ANY depth — the normalization that
    // makes one typed pattern mean the same to btv.glob and to ripgrep's `-g`. Without
    // it `*.lock` would never match `vendor/lib.lock` (btv.glob's `*` stops at `/`).
    exec_lua(&rpc, "btv.picker.open('paths', { include = '*.lock' })").await;
    let rows = rows_until(&rpc, &mut incoming, |r| {
        r == ["vendor/lib.lock".to_string()]
    })
    .await;
    assert_eq!(
        rows,
        vec!["vendor/lib.lock".to_string()],
        "a slash-less pattern matches at any depth"
    );
}

#[tokio::test]
async fn editing_a_filter_box_re_runs_a_static_source() {
    let _serial = serial_lock().lock().await;

    // A query edit on a static source only re-ranks what it already holds. A FILTER
    // edit changes which paths exist, which no re-ranking can produce — so it must
    // re-run the source. Asserted through the shipped `files` source over a real
    // tree: the artifact is listed, then typing into the exclude box drops it.
    let cfg = temp_dir("picker_filter_rerun_cfg");
    let proj = filter_project("picker_filter_rerun");
    let (rpc, mut incoming) = start(&cfg, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    exec_lua(&rpc, "btv.picker.open('files')").await;
    let rows = rows_until(&rpc, &mut incoming, |r| {
        r.iter().any(|x| x.starts_with(&native("target/")))
    })
    .await;
    assert!(
        rows.iter().any(|r| r.starts_with(&native("target/"))),
        "unfiltered, the build artifact is listed; got {rows:?}"
    );

    // Two steps to reach the exclude line: query -> include -> exclude.
    feed(&rpc, "<C-g>");
    feed(&rpc, "<C-g>");
    feed(&rpc, "target");
    let rows = rows_until(&rpc, &mut incoming, |r| {
        !r.iter().any(|x| x.starts_with(&native("target/")))
    })
    .await;
    assert!(
        !rows.iter().any(|r| r.starts_with(&native("target/"))),
        "typing into the exclude-side re-runs the source without it; got {rows:?}"
    );
    assert!(
        rows.iter().any(|r| *r == native("src/main.rs")),
        "the rest of the tree is still there; got {rows:?}"
    );
}

#[tokio::test]
async fn the_filter_boxes_narrow_live_grep_too() {
    let _serial = serial_lock().lock().await;

    let cfg = temp_dir("picker_filter_grep_cfg");
    let proj = filter_project("picker_filter_grep");
    let (rpc, mut incoming) = start(&cfg, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    exec_lua(&rpc, "btv.picker.open('live_grep', { include = 'src/**' })").await;
    feed(&rpc, "zqxmain");
    let rows = rows_until(&rpc, &mut incoming, |r| {
        !r.is_empty() && r.iter().all(|x| x.starts_with(&native("src/")))
    })
    .await;
    assert!(
        !rows.is_empty(),
        "the match inside the included tree is found"
    );
    assert!(
        rows.iter().all(|r| r.starts_with(&native("src/"))),
        "and every hit comes from it — the artifact and the vendor copy are filtered; got {rows:?}"
    );
}

#[tokio::test]
async fn a_collapsed_box_with_active_patterns_shows_a_badge() {
    // Collapsed, the only trace of a filter is the badge — so a picker that is quietly
    // hiding files never looks like one that isn't. Revealed, the rows say it instead.
    let dir = temp_dir("picker_filter_badge");
    let (rpc, mut incoming) = start(&dir, FILTERABLE_SRC).await;
    exec_lua(
        &rpc,
        "btv.picker.open('paths', { include = 'src/**', exclude = 'a, b' })",
    )
    .await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    assert_eq!(
        menu_filters(&menu).and_then(|f| map_get(&f, "badge")
            .and_then(Value::as_str)
            .map(str::to_string)),
        Some("[+1 -2]".to_string()),
        "one include and two exclude patterns"
    );

    feed(&rpc, "<C-g>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("revealed"));
    assert!(
        menu_filters(&menu)
            .and_then(|f| map_get(&f, "badge").cloned())
            .is_none(),
        "revealed, the rows are the indicator"
    );
}

#[tokio::test]
async fn revealing_the_boxes_costs_two_list_rows() {
    // The box is a FIXED size, so the two revealed rows come out of the list. Core
    // geometry, the mouse hit-test and all three clients derive their layout from the
    // same count; if this drifts, every click on the list lands two rows off.
    let dir = temp_dir("picker_filter_geom");
    let src = r#"
btv.picker.source {
  name = "many",
  filter = true,
  items = function(ctx)
    for i = 1, 50 do ctx.push { text = string.format("row-%02d", i), path = "p" } end
  end,
  confirm = function(item) end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('many', { width = 30, height = 12 })").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    assert_eq!(
        menu_items(&menu).len(),
        10,
        "collapsed: prompt + separator + 10 list rows"
    );

    feed(&rpc, "<C-g>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("revealed"));
    assert_eq!(menu_size(&menu), (30, 12), "the box does not grow");
    assert_eq!(
        menu_items(&menu).len(),
        8,
        "revealed: prompt + include + exclude + separator + 8 list rows"
    );
}

#[tokio::test]
async fn open_seeds_the_boxes_and_can_reveal_them() {
    // The programmatic entry point: a keymap opens a picker already scoped. The seed
    // is a seed — the box stays editable — and `filters = "open"` reveals the rows,
    // which is what a pre-filtered picker usually wants.
    let dir = temp_dir("picker_filter_seed");
    let (rpc, mut incoming) = start(&dir, FILTERABLE_SRC).await;
    exec_lua(
        &rpc,
        "btv.picker.open('paths', { exclude = { 'target', 'vendor' }, filters = 'open' })",
    )
    .await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    assert!(
        filters_expanded(&menu),
        "`filters = 'open'` reveals the rows"
    );
    assert_eq!(
        filter_str(&menu, "exclude"),
        "target, vendor",
        "a list seeds the box as the line it would have been typed as"
    );
    let rows = rows_until(&rpc, &mut incoming, |r| {
        r.iter().any(|x| x == "README.md") && !r.iter().any(|x| x.starts_with("target/"))
    })
    .await;
    assert!(
        rows.iter().any(|r| r == "src/main.rs") && rows.iter().any(|r| r == "README.md"),
        "and the picker opens already filtered; got {rows:?}"
    );

    // The seeded box is editable: clearing it brings the excluded paths back.
    feed(&rpc, "<C-g>");
    feed(&rpc, "<C-g>");
    for _ in 0.."target, vendor".len() {
        feed(&rpc, "<BS>");
    }
    let rows = rows_until(&rpc, &mut incoming, |r| {
        r.iter().any(|x| x.starts_with("target/"))
    })
    .await;
    assert!(
        rows.iter().any(|r| r.starts_with("target/")),
        "a seed is not a lock; got {rows:?}"
    );
}

// ── filter defaults, and the recallable line history ────────────────────────

/// Close the open picker and wait for the close to settle Lua-side (the filter
/// history is recorded on the way out).
async fn close_picker(rpc: &Rpc, incoming: &mut UnboundedReceiver<Incoming>) {
    feed(rpc, "<Esc>");
    poll_menu(rpc, incoming).await;
    // A round-trip, so the close's Lua effects (the history write) have landed
    // before the next open reads them back.
    exec_lua(rpc, "return 1").await;
}

/// Type `text` into the currently focused line.
fn type_text(rpc: &Rpc, text: &str) {
    for c in text.chars() {
        feed(rpc, &c.to_string());
    }
}

#[tokio::test]
async fn a_filter_line_is_remembered_and_recalled_with_ctrl_up_down() {
    // The boxes keep what you have used before, so a filter you type once is one
    // keypress away next time instead of a re-type. Most recent first, and walking
    // forward again lands back on the line you were composing — cmdline history.
    let dir = temp_dir("picker_filter_history");
    let (rpc, mut incoming) = start(&dir, FILTERABLE_SRC).await;

    // Two sessions of the picker, each closing with a different exclude line.
    for line in ["target", "vendor"] {
        exec_lua(&rpc, "btv.picker.open('paths')").await;
        poll_menu(&rpc, &mut incoming).await;
        feed(&rpc, "<C-g>");
        feed(&rpc, "<C-g>"); // query -> include -> exclude
                             // Clear whatever the previous session left seeded, then type this line.
        for _ in 0..20 {
            feed(&rpc, "<BS>");
        }
        type_text(&rpc, line);
        close_picker(&rpc, &mut incoming).await;
    }

    let stored = exec_lua(
        &rpc,
        r#"return table.concat(btv.picker.history("exclude"), "|")"#,
    )
    .await;
    assert_eq!(
        stored.as_str(),
        Some("vendor|target"),
        "most recent first, and each line recorded once"
    );

    // Reopening pre-fills from the most recent line…
    exec_lua(&rpc, "btv.picker.open('paths')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    assert_eq!(
        filter_str(&menu, "exclude"),
        "vendor",
        "the box opens holding the last line used"
    );

    // …and <C-Up> walks back to the older one, skipping the identical first entry
    // (a first press that visibly did nothing would read as a broken key).
    feed(&rpc, "<C-g>");
    feed(&rpc, "<C-g>");
    feed(&rpc, "<C-Up>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("recalled"));
    assert_eq!(filter_str(&menu, "exclude"), "target");

    // <C-Down> walks forward: back to the most recent, then to the draft the walk
    // started from.
    feed(&rpc, "<C-Down>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("newer"));
    assert_eq!(filter_str(&menu, "exclude"), "vendor");
    feed(&rpc, "<C-Down>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("draft"));
    assert_eq!(
        filter_str(&menu, "exclude"),
        "vendor",
        "past the newest entry the box holds the line the walk began on"
    );
}

#[tokio::test]
async fn a_recalled_line_actually_filters() {
    // The recall is not just text in a box: the source re-runs against it, exactly
    // as if the line had been typed.
    let dir = temp_dir("picker_filter_history_applies");
    let (rpc, mut incoming) = start(&dir, FILTERABLE_SRC).await;

    exec_lua(&rpc, "btv.picker.open('paths', { exclude = 'target' })").await;
    poll_menu(&rpc, &mut incoming).await;
    close_picker(&rpc, &mut incoming).await;

    // A fresh open explicitly asks for NO filter, so the box starts empty…
    exec_lua(&rpc, "btv.picker.open('paths', { exclude = '' })").await;
    let rows = rows_until(&rpc, &mut incoming, |r| {
        r.iter().any(|x| x.starts_with("target/"))
    })
    .await;
    assert!(
        rows.iter().any(|r| r.starts_with("target/")),
        "unfiltered to begin with; got {rows:?}"
    );

    // …until the stored line is recalled, which re-runs the source without it.
    feed(&rpc, "<C-g>");
    feed(&rpc, "<C-g>");
    feed(&rpc, "<C-Up>");
    let rows = rows_until(&rpc, &mut incoming, |r| {
        !r.iter().any(|x| x.starts_with("target/"))
    })
    .await;
    assert!(
        !rows.iter().any(|r| r.starts_with("target/")) && !rows.is_empty(),
        "the recalled line filters; got {rows:?}"
    );
}

#[tokio::test]
async fn setup_supplies_the_default_filter_and_open_opts_outrank_it() {
    // `btv.picker.setup` is the "stop showing me target/" knob: every filterable
    // picker opens with it. An explicit `open` option still wins, so a picker asked
    // for a scope gets exactly that one.
    let dir = temp_dir("picker_filter_setup");
    let src =
        format!("{FILTERABLE_SRC}\nbtv.picker.setup({{ exclude = {{ 'target/', 'vendor/' }} }})\n");
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('paths')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    assert_eq!(
        filter_str(&menu, "exclude"),
        "target/, vendor/",
        "a list default seeds the box as the line it would have been typed as"
    );
    let rows = rows_until(&rpc, &mut incoming, |r| {
        r.iter().any(|x| x == "README.md") && !r.iter().any(|x| x.starts_with("target/"))
    })
    .await;
    assert!(
        !rows.iter().any(|r| r.starts_with("target/"))
            && !rows.iter().any(|r| r.starts_with("vendor/")),
        "and the default is actually applied; got {rows:?}"
    );
    close_picker(&rpc, &mut incoming).await;

    exec_lua(&rpc, "btv.picker.open('paths', { exclude = 'README.md' })").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("override"));
    assert_eq!(
        filter_str(&menu, "exclude"),
        "README.md",
        "an explicit open option outranks the configured default"
    );
}

#[tokio::test]
async fn a_used_line_outranks_the_configured_default() {
    // History sits above `setup`: a line you actually typed is a stronger statement
    // than one configured months ago. (An explicit `open` option still beats both —
    // covered above.)
    let dir = temp_dir("picker_filter_precedence");
    let src = format!("{FILTERABLE_SRC}\nbtv.picker.setup({{ exclude = 'vendor/' }})\n");
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('paths')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("opens"));
    assert_eq!(
        filter_str(&menu, "exclude"),
        "vendor/",
        "with no history, the configured default seeds the box"
    );
    // Type a different line and close, recording it.
    feed(&rpc, "<C-g>");
    feed(&rpc, "<C-g>");
    for _ in 0..20 {
        feed(&rpc, "<BS>");
    }
    type_text(&rpc, "target");
    close_picker(&rpc, &mut incoming).await;

    exec_lua(&rpc, "btv.picker.open('paths')").await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("reopens"));
    assert_eq!(
        filter_str(&menu, "exclude"),
        "target",
        "the line last used wins over the configured default"
    );
}

#[tokio::test]
async fn history_can_be_turned_off_and_forgotten() {
    let dir = temp_dir("picker_filter_history_off");
    let src = format!("{FILTERABLE_SRC}\nbtv.picker.setup({{ history = 0 }})\n");
    let (rpc, mut incoming) = start(&dir, &src).await;

    exec_lua(&rpc, "btv.picker.open('paths', { exclude = 'target' })").await;
    poll_menu(&rpc, &mut incoming).await;
    close_picker(&rpc, &mut incoming).await;
    assert_eq!(
        exec_lua(&rpc, r#"return #btv.picker.history("exclude")"#)
            .await
            .as_u64(),
        Some(0),
        "`history = 0` records nothing"
    );

    // Re-enabled, it records again — and `forget_history` clears the lot.
    exec_lua(&rpc, "btv.picker.setup({ history = 20 })").await;
    exec_lua(&rpc, "btv.picker.open('paths', { exclude = 'target' })").await;
    poll_menu(&rpc, &mut incoming).await;
    close_picker(&rpc, &mut incoming).await;
    assert_eq!(
        exec_lua(&rpc, r#"return #btv.picker.history("exclude")"#)
            .await
            .as_u64(),
        Some(1)
    );
    exec_lua(&rpc, "btv.picker.forget_history()").await;
    assert_eq!(
        exec_lua(&rpc, r#"return #btv.picker.history("exclude")"#)
            .await
            .as_u64(),
        Some(0),
        "forget_history drops every stored line"
    );
}

#[tokio::test]
async fn history_is_per_box_and_the_query_has_none() {
    // The two boxes keep separate lists — an include pattern must never surface in
    // the exclude box, where it would mean the opposite of what you meant.
    let dir = temp_dir("picker_filter_history_perbox");
    let (rpc, mut incoming) = start(&dir, FILTERABLE_SRC).await;
    exec_lua(
        &rpc,
        "btv.picker.open('paths', { include = 'src/**', exclude = 'target' })",
    )
    .await;
    poll_menu(&rpc, &mut incoming).await;
    close_picker(&rpc, &mut incoming).await;

    assert_eq!(
        exec_lua(
            &rpc,
            r#"return table.concat(btv.picker.history("include"), "|")"#
        )
        .await
        .as_str(),
        Some("src/**")
    );
    assert_eq!(
        exec_lua(
            &rpc,
            r#"return table.concat(btv.picker.history("exclude"), "|")"#
        )
        .await
        .as_str(),
        Some("target")
    );

    // On the query line — which is not a glob line — recall says so rather than
    // silently doing nothing.
    exec_lua(&rpc, "btv.picker.open('paths')").await;
    poll_menu(&rpc, &mut incoming).await;
    feed(&rpc, "<C-Up>");
    let m = poll_menu(&rpc, &mut incoming).await.expect("after recall");
    assert_eq!(
        map_get(&menu_of(&m), "query").and_then(Value::as_str),
        Some(""),
        "the query is untouched by filter history"
    );
    assert!(
        map_get(&m, "message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .contains("filter box"),
        "and it says why"
    );
}

#[tokio::test]
async fn typing_a_filter_pattern_debounces_the_re_run() {
    // A filter edit re-runs the source — for a STATIC source too, since the set of
    // paths that exist has changed. That re-run is a full tree walk, so it has to
    // coalesce: undebounced, typing `node_modules` into the exclude box would spawn a
    // dozen `rg` scans of the repo, one per character. The source counts its own runs.
    let dir = temp_dir("picker_filter_debounce");
    let src = r#"
_G.runs = 0
btv.picker.source {
  name = "counted",
  filter = true,
  items = function(ctx)
    _G.runs = _G.runs + 1
    ctx.push { text = "src/a.rs", path = "src/a.rs" }
    ctx.push { text = "target/b.rs", path = "target/b.rs" }
  end,
  confirm = function(item) end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('counted', { debounce = 120 })").await;
    poll_menu(&rpc, &mut incoming).await;
    assert_eq!(
        exec_lua(&rpc, "return _G.runs").await.as_u64(),
        Some(1),
        "the initial run is never debounced — the list would just open late"
    );

    // Six characters typed as fast as the harness can feed them.
    feed(&rpc, "<C-g>");
    feed(&rpc, "<C-g>");
    type_text(&rpc, "target");
    let rows = rows_until(&rpc, &mut incoming, |r| {
        !r.iter().any(|x| x.starts_with("target/"))
    })
    .await;
    assert!(
        !rows.iter().any(|r| r.starts_with("target/")) && !rows.is_empty(),
        "the pattern still lands; got {rows:?}"
    );
    let runs = exec_lua(&rpc, "return _G.runs").await.as_u64().unwrap_or(0);
    assert!(
        runs < 7,
        "six keystrokes coalesced into far fewer runs, not one per character (got {runs})"
    );
}

#[tokio::test]
async fn clicking_a_row_stays_accurate_with_the_filter_rows_revealed() {
    // The revealed rows shift the list down by two. Core geometry, the mouse hit-test
    // and the three clients each recompute that budget; if the hit-test drifts from
    // the rest, every click lands two rows off the row you aimed at.
    let dir = temp_dir("picker_filter_mouse");
    let src = r#"
btv.picker.source {
  name = "rows",
  filter = true,
  items = function(ctx)
    for i = 1, 20 do
      ctx.push { text = string.format("row-%02d", i), path = string.format("row-%02d", i) }
    end
  end,
  confirm = function(item) _G.picked = item.text end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    command(&rpc, "set nonumber norelativenumber").await;
    exec_lua(&rpc, "_G.picked = nil; btv.picker.open('rows')").await;
    poll_menu(&rpc, &mut incoming).await;

    // Reveal the boxes, then click the third visible row.
    feed(&rpc, "<C-g>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("revealed"));
    let row0 = menu_u64(&menu, "row");
    let col = menu_u64(&menu, "col");
    // border + prompt + include + exclude + separator, then the list.
    let (r, c) = (row0 + 1 + 1 + 2 + 1 + 2, col + 1);
    feed_mouse(&rpc, "left", "press", r, c);
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("clicked"));
    assert_eq!(
        menu_u64(&menu, "selected"),
        2,
        "the click hit the third list row, not one two rows off"
    );
    assert_eq!(
        menu_items(&menu).get(2).map(String::as_str),
        Some("row-03"),
        "and that row is the one under the pointer"
    );
}

/// The per-row highlight ids the picker projects (`row_hls`), resolved against the
/// frame's top-level `styles` palette to each row's `fg` as `0xRRGGBB`. `None` for an
/// unpainted row; empty when the frame carries no `row_hls` key at all.
fn menu_row_colors(map: &[(Value, Value)]) -> Vec<Option<u32>> {
    let Some(Value::Map(menu)) = map_get(map, "menu") else {
        return Vec::new();
    };
    let Some(Value::Array(ids)) = map_get(menu, "row_hls") else {
        return Vec::new();
    };
    let palette = match map_get(map, "styles") {
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    ids.iter()
        .map(|v| {
            let id = v.as_u64()? as usize;
            match palette.get(id)? {
                Value::Map(style) => map_get(style, "fg")?.as_u64().map(|n| n as u32),
                _ => None,
            }
        })
        .collect()
}

/// A diagnostics row is a TWO-COLUMN, severity-painted row, not one long string: the
/// head classifies and locates it (`E path:line:col `) and the body carries the
/// message. That head is the part a client keeps and aligns when the row overflows —
/// before, a long message left the row cropped down to a fragment of text with no
/// severity, file or line in front of it.
///
/// The three facts asserted here are the ones a client renders by: the head's char
/// length travels in `layouts` (so the columns fit separately), the row's severity
/// group travels resolved in `row_hls` (so `E` paints red and `W` yellow — asserted
/// against colors this init.lua defines, so the test pins the *mapping*, not a theme),
/// and errors sort ahead of warnings.
#[tokio::test]
async fn diagnostic_rows_are_two_column_and_severity_painted() {
    let dir = temp_dir("picker_diag_rows");
    let (rpc, mut incoming) = start(
        &dir,
        "vim.api.nvim_set_hl(0, 'DiagnosticError', { fg = '#ff0000' })\n\
         vim.api.nvim_set_hl(0, 'DiagnosticWarn',  { fg = '#00ff00' })\n",
    )
    .await;

    // A warning FIRST and an error second, so ordering can't pass by luck. The
    // messages are long and multi-line — the shape that used to crop.
    exec_lua(
        &rpc,
        "btv.diagnostic.set(1, 0, {\n\
           { lnum = 8, col = 2, severity = btv.diagnostic.severity.WARN,\n\
             message = 'unused import', source = 'ty' },\n\
           { lnum = 1, col = 0, severity = btv.diagnostic.severity.ERROR,\n\
             message = 'expected `String`,\\n   found `&str`', source = 'ty' },\n\
         })",
    )
    .await;
    exec_lua(&rpc, "btv.picker.open('diagnostics')").await;
    let map = poll_menu(&rpc, &mut incoming)
        .await
        .expect("diagnostics opens");
    let menu = menu_of(&map);
    let rows = menu_items(&menu);
    assert_eq!(rows.len(), 2, "both diagnostics are listed, got {rows:?}");

    // Errors lead, whatever order they were set in.
    let layouts = menu_layouts(&menu);
    let split = |i: usize| -> (String, String) {
        let l = layouts
            .get(i)
            .copied()
            .flatten()
            .unwrap_or_else(|| panic!("row {i} carries a two-column layout: {layouts:?}"));
        // The severity letter is PINNED (`"E "` — 2 chars): a head too narrow for its
        // path elides around it, so the classification survives at any width.
        assert_eq!(l.3, 2, "row {i} pins its severity tag: {layouts:?}");
        let head = l.0;
        let chars: Vec<char> = rows[i].chars().collect();
        (
            chars[..head].iter().collect(),
            chars[head..].iter().collect(),
        )
    };
    let (err_head, err_body) = split(0);
    let (warn_head, warn_body) = split(1);
    assert_eq!(
        err_head, "E [buf 1]:2:1 ",
        "the error's head is its severity + location (1-based); got {err_head:?}"
    );
    assert_eq!(
        warn_head, "W [buf 1]:9:3 ",
        "the warning sorts after the error; got {warn_head:?}"
    );
    // The body is the source-tagged message, folded onto one line: a multi-line
    // compiler message would otherwise render its newline as a stray glyph mid-row.
    assert_eq!(
        err_body, "ty: expected `String`, found `&str`",
        "the body is `source: message`, on one line"
    );
    assert_eq!(warn_body, "ty: unused import");

    // And each row carries its severity's color, resolved server-side.
    assert_eq!(
        menu_row_colors(&map),
        vec![Some(0xff0000), Some(0x00ff00)],
        "the error row paints `DiagnosticError`, the warning `DiagnosticWarn`"
    );
}

/// A source that paints no rows must ship no `row_hls` key at all — the per-row
/// highlight is a strictly additive channel, so every other menu (`select`, the
/// completion popup, a plain picker) keeps a byte-identical map.
#[tokio::test]
async fn an_unpainted_source_ships_no_row_highlights() {
    let dir = temp_dir("picker_no_row_hls");
    let (rpc, mut incoming) = start(&dir, STATIC_SRC).await;

    exec_lua(&rpc, "btv.picker.open('fruits')").await;
    let map = poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    let menu = menu_of(&map);
    assert!(
        !menu_items(&menu).is_empty(),
        "the picker has rows to (not) paint"
    );
    assert!(
        map_get(&menu, "row_hls").is_none(),
        "an unpainted source omits the key entirely"
    );
}

/// A severity column that paints nothing is the one thing the diagnostics row must
/// not be — and the standard `Diagnostic*` groups are a *colorscheme's* to define, so
/// a bare session (no colorscheme, the built-in look) leaves them undefined. The rows
/// then fall back to picker-private groups derived from `btv.hl.palette()`, and a
/// theme that does define the standard name takes it straight back.
#[tokio::test]
async fn severity_colors_fall_back_to_the_palette_without_a_colorscheme() {
    let dir = temp_dir("picker_diag_fallback");
    let (rpc, mut incoming) = start(&dir, "").await;
    exec_lua(
        &rpc,
        "btv.diagnostic.set(1, 0, {\n\
           { lnum = 0, col = 0, severity = btv.diagnostic.severity.ERROR, message = 'err' },\n\
           { lnum = 1, col = 0, severity = btv.diagnostic.severity.WARN, message = 'warn' },\n\
         })",
    )
    .await;

    exec_lua(&rpc, "btv.picker.open('diagnostics')").await;
    let map = poll_menu(&rpc, &mut incoming)
        .await
        .expect("diagnostics opens");
    let bare = menu_row_colors(&map);
    assert_eq!(bare.len(), 2, "both rows carry a color: {bare:?}");
    assert!(
        bare[0].is_some() && bare[1].is_some() && bare[0] != bare[1],
        "each severity paints, and they differ, with no colorscheme loaded: {bare:?}"
    );
    feed(&rpc, "<Esc>");

    // A theme defining the standard group wins it back.
    exec_lua(
        &rpc,
        "vim.api.nvim_set_hl(0, 'DiagnosticError', { fg = '#123456' })",
    )
    .await;
    exec_lua(&rpc, "btv.picker.open('diagnostics')").await;
    let map = poll_menu(&rpc, &mut incoming)
        .await
        .expect("diagnostics reopens");
    assert_eq!(
        menu_row_colors(&map).first().copied().flatten(),
        Some(0x123456),
        "the colorscheme's own `DiagnosticError` outranks the derived default"
    );
}

/// Every built-in source whose rows have COLUMNS declares them, rather than padding
/// them into one string with `string.format`. The difference only shows when a row
/// overflows: a padded label is one string, so it elides tail-first and takes the
/// line number / mark / mapping with it, while a declared head is fitted separately
/// and kept. Asserted structurally — each source's rows carry a `layouts` entry, and
/// the ones whose leading column classifies the row pin it as a tag.
#[tokio::test]
async fn the_column_shaped_builtin_sources_declare_real_columns() {
    let dir = temp_dir("picker_column_shapes");
    let (rpc, mut incoming) = start(&dir, "").await;
    feed(&rpc, "ione<CR>two<CR>three<Esc>gg");
    // A mark and a jump to list, plus the always-present keymaps.
    exec_lua(&rpc, "btv.cmd('normal! majj')").await;

    for (source, want_tag) in [
        ("curbuf", false),
        ("marks", true),
        ("jumplist", false),
        ("keymaps", true),
    ] {
        exec_lua(&rpc, &format!("btv.picker.open('{source}')")).await;
        let map = poll_menu(&rpc, &mut incoming)
            .await
            .unwrap_or_else(|| panic!("{source} opens"));
        let menu = menu_of(&map);
        let layouts = menu_layouts(&menu);
        let first = layouts
            .first()
            .copied()
            .flatten()
            .unwrap_or_else(|| panic!("{source} rows declare a layout, got {layouts:?}"));
        assert!(
            first.0 > 0,
            "{source} declares a head column, got {first:?}"
        );
        assert_eq!(
            first.3 > 0,
            want_tag,
            "{source} pins a leading tag iff its first column classifies the row: {first:?}"
        );
        feed(&rpc, "<Esc>");
    }
}

#[tokio::test]
async fn a_partial_batch_shows_before_the_source_finishes() {
    // A source that pushes a handful of rows and then keeps running (a `rg` scan
    // still walking a big tree). Those rows must reach the widget *now*, not when
    // the run completes: the Lua→server crossing is batched by count, so a query
    // with fewer hits than the batch threshold would otherwise show nothing at all
    // until the whole tree had been scanned — the picker looks broken while it works.
    let dir = temp_dir("picker_partial_flush");
    let src = r#"
_G.gate = btv.promise.new(function(resolve) _G.open_gate = resolve end)
btv.picker.source {
  name = "slow",
  items = btv.async(function(ctx)
    ctx.push { text = "alpha" }
    ctx.push { text = "beta" }
    btv.await(_G.gate)                       -- still searching…
    ctx.push { text = "gamma" }
  end),
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('slow')").await;

    // The two early rows land while the source is still running.
    let mut items = Vec::new();
    for _ in 0..40 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            items = menu_items(&menu_of(&map));
            if !items.is_empty() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        items,
        vec!["alpha", "beta"],
        "a partial batch is visible while the source is still running"
    );

    // Letting it finish appends the tail.
    exec_lua(&rpc, "_G.open_gate()").await;
    for _ in 0..40 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            items = menu_items(&menu_of(&map));
            if items.len() == 3 {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(items, vec!["alpha", "beta", "gamma"]);
}

/// The picker's prompt-row progress readout (`menu.status`), composed server-side.
fn menu_status(menu: &[(Value, Value)]) -> String {
    map_get(menu, "status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

const SPINNER_FRAMES: &str = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏";

#[tokio::test]
async fn the_prompt_reports_a_spinner_and_the_count_while_the_source_runs() {
    // A source that pushes two rows and then keeps working. While it does, the prompt
    // row must say so — a spinner frame plus the count so far — and the spinner must
    // actually *turn* (the server's animation wake), because a frozen glyph is the
    // very thing being fixed. When the run completes the spinner goes and the bare
    // count stays.
    let dir = temp_dir("picker_status_running");
    let src = r#"
_G.gate = btv.promise.new(function(resolve) _G.open_gate = resolve end)
btv.picker.source {
  name = "slow",
  items = btv.async(function(ctx)
    ctx.push { text = "alpha" }
    ctx.push { text = "beta" }
    btv.await(_G.gate)
  end),
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('slow')").await;

    // Sample the readout across several animation frames while the source is running.
    let mut seen: Vec<String> = Vec::new();
    for _ in 0..12 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            let status = menu_status(&menu_of(&map));
            if !status.is_empty() && !seen.contains(&status) {
                seen.push(status);
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    let running: Vec<&String> = seen
        .iter()
        .filter(|s| s.chars().next().is_some_and(|c| SPINNER_FRAMES.contains(c)))
        .collect();
    assert!(
        !running.is_empty(),
        "a spinner-led readout while the source runs, got {seen:?}"
    );
    for s in &running {
        assert_eq!(
            s.chars().skip(2).collect::<String>(),
            "2",
            "the readout counts the rows that have arrived, got {s:?}"
        );
    }
    assert!(
        running.len() > 1,
        "the spinner animates rather than freezing on one frame, got {seen:?}"
    );

    // Finishing drops the spinner and leaves the count.
    exec_lua(&rpc, "_G.open_gate()").await;
    let mut settled = String::new();
    for _ in 0..40 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            settled = menu_status(&menu_of(&map));
            if settled == "2" {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        settled, "2",
        "a finished search shows the bare count — no spinner left turning"
    );
}

#[tokio::test]
async fn the_count_reports_matched_out_of_total_once_a_query_narrows() {
    // A static source: typing filters locally, so the readout becomes `matched/total`
    // — the count says both how many rows answer the query and how big the haystack
    // was. No spinner: a static source is not re-run by a query edit.
    let dir = temp_dir("picker_status_count");
    let src = r#"
btv.picker.source {
  name = "four",
  items = function(ctx)
    for _, t in ipairs { "alpha", "beta", "gamma", "delta" } do ctx.push { text = t } end
  end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('four')").await;
    let mut status = String::new();
    for _ in 0..40 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            status = menu_status(&menu_of(&map));
            if status == "4" {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(status, "4", "every candidate shown ⇒ a bare count");

    feed(&rpc, "alp");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("filtered"));
    assert_eq!(menu_items(&menu), vec!["alpha"]);
    assert_eq!(
        menu_status(&menu),
        "1/4",
        "a narrowed view reports matched out of total"
    );
}

#[tokio::test]
async fn a_promptless_select_has_no_progress_readout() {
    // `btv.ui.select` has no prompt row to hang a readout on and no source behind it,
    // so its map must stay exactly as it was — the key is absent, not empty.
    let dir = temp_dir("picker_status_select");
    let (rpc, mut incoming) = start(&dir, "").await;
    exec_lua(
        &rpc,
        "btv.ui.select({ 'one', 'two' }, {}):next(function(c) _G.chose = c end)",
    )
    .await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("select opens"));
    assert_eq!(menu_items(&menu), vec!["one", "two"]);
    assert!(
        map_get(&menu, "status").is_none(),
        "a promptless select carries no status key"
    );
}

/// `btv.picker.history()` / `forget_history()` are the documented way to read and
/// clear the filter boxes' recall list — but they reach for the PICKER's own shada
/// store, and `btv.shada.plugin` attributes the namespace to whoever called in. So
/// from a file on the runtimepath — a user's config, or any plugin —
/// `forget_history` raised "this caller's namespace is 'x'; it cannot claim
/// 'picker'". The store belongs to the prelude, not to its caller.
///
/// Called through a user command defined IN the config, so the caller really does
/// attribute (a bare `exec_lua` attributes to nothing, which the escape hatch
/// permits and which is why this only ever bit real users).
#[tokio::test]
async fn the_filter_history_api_works_from_a_config() {
    let dir = temp_dir("picker_history_ns");
    let (rpc, _incoming) = start(
        &dir,
        "_G.hist_err = nil\n\
         btv.command('ForgetHistory', function()\n\
         \x20 local ok, err = pcall(btv.picker.forget_history)\n\
         \x20 _G.hist_err = ok and 'ok' or tostring(err)\n\
         end, {})\n\
         btv.command('ReadHistory', function()\n\
         \x20 local ok, err = pcall(btv.picker.history, 'exclude')\n\
         \x20 _G.hist_err = ok and 'ok' or tostring(err)\n\
         end, {})\n",
    )
    .await;

    command(&rpc, "ReadHistory").await;
    assert_eq!(
        exec_lua(&rpc, "return _G.hist_err").await.as_str(),
        Some("ok"),
        "reading the history from a config must not raise"
    );

    command(&rpc, "ForgetHistory").await;
    assert_eq!(
        exec_lua(&rpc, "return _G.hist_err").await.as_str(),
        Some("ok"),
        "clearing the history from a config must not raise"
    );
}

/// The command palette (the `commands` source, `<C-S-p>` in the modeless layout)
/// lists every titled picker next to the ex commands, so a picker with no ex
/// command — live grep, buffers, a plugin's own — is reachable from it. Confirming
/// such a row opens that picker. An untitled source is internal plumbing (the
/// cmdline completers, the LSP location list) with no name to show, and stays out,
/// as does the palette itself.
#[tokio::test]
async fn command_palette_lists_and_opens_the_titled_pickers() {
    let dir = temp_dir("picker_palette_pickers");
    let init = format!(
        "{STATIC_SRC}\n\
         btv.picker.source {{\n\
           name = 'veg',\n\
           title = 'Vegetables',\n\
           items = function(ctx) ctx.push {{ text = 'kale' }} end,\n\
         }}\n"
    );
    let (rpc, mut incoming) = start(&dir, &init).await;

    exec_lua(
        &rpc,
        "btv.picker.open('commands', { query = 'Vegetables' })",
    )
    .await;
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("palette opens"));
    let rows = menu_items(&menu);
    assert!(
        rows.first().is_some_and(|r| r.starts_with("Vegetables")),
        "a titled plugin picker is a palette row, got {rows:?}"
    );

    feed(&rpc, "<Esc>");
    exec_lua(&rpc, "btv.picker.open('commands', { query = 'Live Grep' })").await;
    let menu = menu_of(
        &poll_menu(&rpc, &mut incoming)
            .await
            .expect("palette reopens"),
    );
    let rows = menu_items(&menu);
    assert!(
        rows.iter().any(|r| r.starts_with("Live Grep")),
        "the shipped live grep picker is a palette row, got {rows:?}"
    );
    assert!(
        !rows.iter().any(|r| r.contains("fruits")),
        "an untitled source stays out of the palette, got {rows:?}"
    );

    // Confirming the row opens the picker it names.
    feed(&rpc, "<Esc>");
    exec_lua(
        &rpc,
        "btv.picker.open('commands', { query = 'Vegetables' })",
    )
    .await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("palette opens again");
    feed(&rpc, "<CR>");
    let mut title = None;
    for _ in 0..20 {
        let Some(map) = poll_menu(&rpc, &mut incoming).await else {
            break;
        };
        title = map_get(&menu_of(&map), "title")
            .and_then(Value::as_str)
            .map(str::to_string);
        if title.as_deref() == Some("Vegetables") {
            break;
        }
    }
    assert_eq!(
        title.as_deref(),
        Some("Vegetables"),
        "confirm opens the named picker"
    );
}

/// Collect a built-in source's items with a recording `ctx`, then confirm the first
/// one matching `pick` (a Lua predicate over the item). Returns once the confirm ran.
async fn confirm_builtin(rpc: &Rpc, source: &str, pick: &str) {
    exec_lua(
        rpc,
        &format!(
            "local src = btv.picker._sources[{source:?}]\n\
             local items = {{}}\n\
             src.items({{ push = function(it) items[#items + 1] = it end, query = '' }})\n\
             local pick = {pick}\n\
             for _, it in ipairs(items) do\n\
               if pick(it) then src.confirm(it, 'edit', 'main') return end\n\
             end\n\
             error('no matching item among ' .. #items)"
        ),
    )
    .await;
}

/// A jumplist / marks entry in a *different* unnamed buffer has no path to open, but
/// confirming it must still land in THAT buffer — not move the cursor within the
/// current one.
#[tokio::test]
async fn jumplist_and_marks_confirm_switch_to_another_unnamed_buffer() {
    let dir = temp_dir("picker_unnamed_other_buf");
    let (rpc, _incoming) = start(&dir, "").await;
    feed(&rpc, "iaaa<CR>bbb<CR>ccc<CR>ddd<Esc>2GmAG");
    let first = exec_lua(&rpc, "return btv.buf.current()").await;
    command(&rpc, "enew").await;
    feed(&rpc, "ione<CR>two<CR>three<CR>four<Esc>gg");
    let second = exec_lua(&rpc, "return btv.buf.current()").await;
    assert_ne!(first, second);

    confirm_builtin(
        &rpc,
        "jumplist",
        "function(it) return it.path == '' and it.text == '[No Name]' and it.row == 2 end",
    )
    .await;
    assert_eq!(
        exec_lua(&rpc, "return btv.buf.current()").await,
        first,
        "the jumplist entry's buffer becomes current"
    );
    assert_eq!(cursor(&rpc).await.0, 2);

    command(&rpc, &format!("buffer {}", second.as_u64().unwrap())).await;
    feed(&rpc, "gg");
    confirm_builtin(&rpc, "marks", "function(it) return it.tag == 'A' end").await;
    assert_eq!(
        exec_lua(&rpc, "return btv.buf.current()").await,
        first,
        "the global mark's buffer becomes current"
    );
    assert_eq!(cursor(&rpc).await.0, 2);
}

/// A jumplist entry in a non-file buffer (here a `btv.view`, whose name is a display
/// title) carries no `path`: confirming it returns to that buffer rather than
/// `:edit`ing a new file named after the title.
#[tokio::test]
async fn jumplist_confirm_on_a_non_file_buffer_returns_to_it() {
    let dir = temp_dir("picker_jumplist_view");
    let (rpc, _incoming) = start(&dir, "").await;
    let file = dir.join("real.txt");
    std::fs::write(&file, "x\n").unwrap();
    exec_lua(
        &rpc,
        r#"_G.vw = btv.view.create{ name = "My Panel" }
           _G.vw:set_lines{ "one", "two", "three", "four" }
           _G.vw:mount{ tab = true }"#,
    )
    .await;
    let view_buf = exec_lua(&rpc, "return btv.buf.current()").await;
    feed(&rpc, "2GG");
    command(&rpc, &format!("edit {}", file.display())).await;
    assert_ne!(exec_lua(&rpc, "return btv.buf.current()").await, view_buf);
    let nbufs = exec_lua(&rpc, "return #btv.buf.list()").await;

    confirm_builtin(
        &rpc,
        "jumplist",
        &format!(
            "function(it) return it.bufnr == {} and it.row == 2 end",
            view_buf.as_u64().unwrap()
        ),
    )
    .await;
    assert_eq!(
        exec_lua(&rpc, "return btv.buf.current()").await,
        view_buf,
        "confirm returns to the view's own buffer"
    );
    assert_eq!(
        exec_lua(&rpc, "return #btv.buf.list()").await,
        nbufs,
        "no file buffer named after the view's title was created"
    );
}

/// When no listing tool can run (the pure web client's situation: every spawn exits
/// `-1`), `files` and `live_grep` fall back to `btv.fs` — and a failing walk/grep there
/// is reported, not swallowed into an empty picker that looks like "no files".
#[tokio::test]
async fn files_and_grep_fs_fallback_failures_are_reported() {
    let dir = temp_dir("picker_fs_fallback_err");
    let (rpc, _incoming) = start(&dir, "").await;
    exec_lua(
        &rpc,
        r#"_G.notes = {}
           btv.notify = function(m) table.insert(_G.notes, tostring(m)) end
           -- Every tool "could not run": an empty stream that exits -1.
           btv.run_stream = function()
             return {
               next = function() return btv.promise.resolve(nil) end,
               kill = function() end,
               exit = function() return { code = -1, stderr = "" } end,
             }
           end
           btv.fs.walk = function() return btv.promise.reject({ message = "walk exploded" }) end
           btv.fs.grep = function() return btv.promise.reject({ message = "grep exploded" }) end
           local function run(name, query)
             local src = btv.picker._sources[name]
             btv.promise.try(src.items, {
               push = function() end, on_cancel = function() end,
               query = query, cwd = "/", rg_globs = {},
               passes = { { tier = "all", rg_globs = {} } }, begin_pass = function() end,
             }):catch(function(e) btv.notify(name .. ": " .. tostring(e)) end)
           end
           run("files", "")
           run("live_grep", "x")"#,
    )
    .await;
    let mut notes = String::new();
    for _ in 0..100 {
        notes = exec_lua(&rpc, "return table.concat(_G.notes, '|')")
            .await
            .as_str()
            .unwrap_or_default()
            .to_string();
        if notes.contains("walk exploded") && notes.contains("grep exploded") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        notes.contains("walk exploded") && notes.contains("grep exploded"),
        "both fallback failures reach the source's rejection: {notes:?}"
    );
}

// --- Deprioritized rows (`push { low = true }`): a two-tier view ---------------------

/// Poll the open picker until it lists `want` rows, returning the last frame's rows.
async fn poll_rows(
    rpc: &Rpc,
    incoming: &mut UnboundedReceiver<Incoming>,
    want: usize,
) -> Vec<String> {
    let mut items = Vec::new();
    for _ in 0..100 {
        if let Some(map) = poll_menu(rpc, incoming).await {
            items = menu_items(&menu_of(&map));
            if items.len() == want {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    items
}

/// A source streaming `batches` (each a list of `{text, low}`) one tick apart, so each
/// batch crosses to the server on its own and lands in a separate `menu_push`.
fn batched_source(batches: &str) -> String {
    format!(
        r#"
local function later() return btv.promise.new(function(res) btv.timer(res, 5) end) end
btv.picker.source {{
  name = "tiers",
  items = btv.async(function(ctx)
    for _, batch in ipairs({batches}) do
      for _, row in ipairs(batch) do ctx.push {{ text = row[1], low = row[2] }} end
      btv.await(later())
    end
  end),
  confirm = function(item) _G.picked = item.text end,
}}
"#
    )
}

#[tokio::test]
async fn low_rows_list_after_every_normal_row_in_stream_order() {
    // Passthrough (no query): low and normal rows interleave across three batches;
    // the view puts every normal row first, and keeps each tier in stream order.
    let dir = temp_dir("picker_low_passthrough");
    let src = batched_source(
        r#"{
      { { "vendor/a", true }, { "src/one", false } },
      { { "vendor/b", true }, { "src/two", false } },
      { { "src/three", false }, { "vendor/c", true } },
    }"#,
    );
    let (rpc, mut incoming) = start(&dir, &src).await;
    exec_lua(&rpc, "btv.picker.open('tiers')").await;
    assert_eq!(
        poll_rows(&rpc, &mut incoming, 6).await,
        vec![
            "src/one",
            "src/two",
            "src/three",
            "vendor/a",
            "vendor/b",
            "vendor/c"
        ]
    );
    // The bare count readout: every candidate is shown, low ones included. All six rows
    // can land a frame before the run's finish does (a spinner still turning), so wait
    // for the settled readout rather than reading the next frame.
    let mut status = String::new();
    for _ in 0..200 {
        if let Some(map) = poll_menu(&rpc, &mut incoming).await {
            status = menu_status(&menu_of(&map));
            if status == "6" {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        status, "6",
        "no matched/total split for an unfiltered tiered list"
    );
}

#[tokio::test]
async fn a_better_matching_low_row_still_lists_after_every_normal_match() {
    // `lib` is the best possible match for the query `lib`, `l_i_b` a poor one —
    // the tier wins over the score. A second batch streams under the live query and
    // keeps the partition; re-typing the query (a full re-rank) keeps it too.
    let dir = temp_dir("picker_low_filtered");
    let src = r#"
local function later() return btv.promise.new(function(res) btv.timer(res, 5) end) end
btv.picker.source {
  name = "tiers",
  items = btv.async(function(ctx)
    ctx.push { text = "lib", low = true }
    ctx.push { text = "l_i_b" }
    btv.await(btv.wait_for(function() return _G.go end, { tries = 200, interval = 5 }))
    ctx.push { text = "libb", low = true }
    ctx.push { text = "l-i-b" }
    btv.await(later())
  end),
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('tiers')").await;
    poll_rows(&rpc, &mut incoming, 2).await;
    feed(&rpc, "lib");
    assert_eq!(
        poll_rows(&rpc, &mut incoming, 2).await,
        vec!["l_i_b", "lib"]
    );

    exec_lua(&rpc, "_G.go = true").await;
    assert_eq!(
        poll_rows(&rpc, &mut incoming, 4).await,
        vec!["l_i_b", "l-i-b", "lib", "libb"],
        "streamed matches join their own tier"
    );

    feed(&rpc, "<BS>b");
    let rows = poll_rows(&rpc, &mut incoming, 4).await;
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert!(
        rows[..2].iter().all(|r| r.contains('_') || r.contains('-')),
        "a re-rank keeps every normal row above the low ones: {rows:?}"
    );
}

#[tokio::test]
async fn the_cursor_stays_on_its_low_row_when_a_normal_row_lands_above_it() {
    // The caret stands on the third low row; a normal row then arrives and is listed
    // above the whole low tier. Confirm must take the row the caret was showing, not
    // whatever slid into its view slot.
    let dir = temp_dir("picker_low_cursor");
    let src = r#"
btv.picker.source {
  name = "tiers",
  items = btv.async(function(ctx)
    for _, t in ipairs({ "low1", "low2", "low3" }) do ctx.push { text = t, low = true } end
    btv.await(btv.wait_for(function() return _G.go end, { tries = 200, interval = 5 }))
    ctx.push { text = "normal" }
  end),
  confirm = function(item) _G.picked = item.text end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('tiers')").await;
    assert_eq!(
        poll_rows(&rpc, &mut incoming, 3).await,
        vec!["low1", "low2", "low3"]
    );
    feed(&rpc, "<C-n><C-n>");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu"));
    assert_eq!(menu_selected(&menu), Some(2));

    exec_lua(&rpc, "_G.go = true").await;
    assert_eq!(
        poll_rows(&rpc, &mut incoming, 4).await,
        vec!["normal", "low1", "low2", "low3"]
    );
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu"));
    assert_eq!(
        menu_selected(&menu),
        Some(3),
        "the caret moved down with its row"
    );
    feed(&rpc, "<CR>");
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_str(),
        Some("low3")
    );
}

#[tokio::test]
async fn a_100k_flood_of_mixed_tiers_stays_fast_and_partitioned() {
    // Every third row is low. The stream splits passthrough once and appends O(1) per
    // row after that; a query over the lot re-ranks and partitions in one pass.
    let dir = temp_dir("picker_low_100k");
    let src = r#"
btv.picker.source {
  name = "huge",
  items = function(ctx)
    for i = 1, 100000 do ctx.push { text = "item-" .. i, n = i, low = i % 3 == 0 } end
  end,
  confirm = function(item) _G.picked = item.n end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    let opened = std::time::Instant::now();
    exec_lua(&rpc, "btv.picker.open('huge')").await;
    let mut total = 0u64;
    for _ in 0..200 {
        total = exec_lua(&rpc, "return btv._picker and btv._picker.nitems or 0")
            .await
            .as_u64()
            .unwrap_or(0);
        if total >= 100000 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(total, 100000);
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("menu"));
    assert!(
        map_get(&menu, "status")
            .and_then(Value::as_str)
            .is_some_and(|s| s.ends_with("100000") && !s.contains('/')),
        "the whole list is in the view"
    );
    assert_eq!(&menu_items(&menu)[..3], ["item-1", "item-2", "item-4"]);

    // `item-9999` is low (9999 = 3 × 3333) and the query's exact match, yet the top
    // of the list is all normal rows — the dozens of `item-9999?` / `item-?9999` ones.
    feed(&rpc, "item-9999");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("filtered"));
    let rows = menu_items(&menu);
    let is_low = |r: &String| r["item-".len()..].parse::<u32>().unwrap() % 3 == 0;
    assert!(!rows.is_empty() && !rows.iter().any(is_low), "{rows:?}");
    assert!(
        opened.elapsed() < std::time::Duration::from_secs(10),
        "100k mixed-tier stream + query stayed responsive ({:?})",
        opened.elapsed()
    );
    feed(&rpc, "9");
    let menu = menu_of(&poll_menu(&rpc, &mut incoming).await.expect("filtered"));
    assert_eq!(
        menu_items(&menu),
        vec!["item-99999"],
        "a low row still matches"
    );
    feed(&rpc, "<CR>");
    assert_eq!(
        exec_lua(&rpc, "return _G.picked").await.as_u64(),
        Some(99999)
    );
}

// --- Deprioritized paths (`btv.picker.setup{ deprioritize }`) and two-pass search --

/// A filterable source pushing a fixed list of paths in this order, so the expected
/// order is exact whatever binary the machine has.
const PATHS_SRC: &str = r#"
btv.picker.source {
  name = "paths",
  filter = true,
  items = function(ctx)
    for _, p in ipairs({
      "node_modules/a.js", "yarn.lock", "src/main.rs", "dist/x.js", "build.rs",
      "src/distance.rs", "pkg.egg-info/PKG-INFO", "src/lockfile.rs", "app.min.js",
    }) do ctx.push { text = p, path = p } end
  end,
}
"#;

#[tokio::test]
async fn the_default_list_pushes_vendored_paths_below_the_rest_but_not_look_alikes() {
    let dir = temp_dir("picker_deprio_default");
    let (rpc, mut incoming) = start(&dir, PATHS_SRC).await;
    exec_lua(&rpc, "btv.picker.open('paths')").await;
    assert_eq!(
        poll_rows(&rpc, &mut incoming, 9).await,
        vec![
            // look-alikes of `dist/`, `build/` and the lockfiles stay normal
            "src/main.rs",
            "build.rs",
            "src/distance.rs",
            "src/lockfile.rs",
            // in stream order below them
            "node_modules/a.js",
            "yarn.lock",
            "dist/x.js",
            "pkg.egg-info/PKG-INFO",
            "app.min.js",
        ]
    );
    // Under a query too: `s` matches all nine, the normal four lead.
    feed(&rpc, "s");
    let rows = poll_rows(&rpc, &mut incoming, 9).await;
    let mut head = rows[..4].to_vec();
    head.sort();
    assert_eq!(
        head,
        vec![
            "build.rs",
            "src/distance.rs",
            "src/lockfile.rs",
            "src/main.rs"
        ],
        "{rows:?}"
    );
}

#[tokio::test]
async fn setup_deprioritize_replaces_the_list_on_the_next_open() {
    let dir = temp_dir("picker_deprio_setup");
    let (rpc, mut incoming) = start(&dir, PATHS_SRC).await;
    exec_lua(&rpc, "btv.picker.setup({ deprioritize = {} })").await;
    exec_lua(&rpc, "btv.picker.open('paths')").await;
    assert_eq!(
        poll_rows(&rpc, &mut incoming, 9).await[..3],
        ["node_modules/a.js", "yarn.lock", "src/main.rs"],
        "an empty list is pure stream order"
    );
    feed(&rpc, "<Esc>");
    exec_lua(&rpc, "btv.picker.setup({ deprioritize = { 'src/' } })").await;
    exec_lua(&rpc, "btv.picker.open('paths')").await;
    let rows = poll_rows(&rpc, &mut incoming, 9).await;
    assert_eq!(
        rows[6..],
        ["src/main.rs", "src/distance.rs", "src/lockfile.rs"],
        "the replaced list, not the default, decides: {rows:?}"
    );
}

#[tokio::test]
async fn a_source_is_handed_the_two_passes_and_the_sink_keeps_each_ones_tier() {
    let dir = temp_dir("picker_deprio_passes");
    let src = r#"
btv.picker.setup({ deprioritize = { "node_modules/" } })
btv.picker.source {
  name = "passes",
  filter = true,
  items = function(ctx)
    _G.passes = ctx.passes
    -- Each pass pushes BOTH tiers: the sink must keep only the pass's own.
    ctx.begin_pass(ctx.passes[1])
    ctx.push { text = "node_modules/early.js", path = "node_modules/early.js" }
    ctx.push { text = "src/a.rs", path = "src/a.rs" }
    ctx.begin_pass(ctx.passes[2])
    ctx.push { text = "src/again.rs", path = "src/again.rs" }
    ctx.push { text = "node_modules/late.js", path = "node_modules/late.js" }
  end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('passes')").await;
    assert_eq!(
        poll_rows(&rpc, &mut incoming, 2).await,
        vec!["src/a.rs", "node_modules/late.js"]
    );
    let passes = exec_lua(
        &rpc,
        "return btv.json.encode(btv.tbl.map(function(p) \
           return p.tier .. ' ' .. table.concat(p.rg_globs, ' ') end, _G.passes))",
    )
    .await;
    assert_eq!(
        passes.as_str(),
        Some(
            r#"["normal -g !**/node_modules -g !**/node_modules/**","low -g **/node_modules -g **/node_modules/**"]"#
        )
    );

    // With an include box in force the low pass searches the box's includes alone
    // (rg ORs positive globs; the union would search more than either).
    feed(&rpc, "<Esc>");
    exec_lua(
        &rpc,
        "btv.picker.open('passes', { include = 'src/', exclude = '*.md' })",
    )
    .await;
    poll_rows(&rpc, &mut incoming, 1).await;
    let passes = exec_lua(
        &rpc,
        "return btv.json.encode(btv.tbl.map(function(p) \
           return p.tier .. ' ' .. table.concat(p.rg_globs, ' ') end, _G.passes))",
    )
    .await;
    assert_eq!(
        passes.as_str(),
        Some(concat!(
            r#"["normal -g **/src -g **/src/** -g !**/*.md -g !**/node_modules -g !**/node_modules/**","#,
            r#""low -g **/src -g **/src/** -g !**/*.md"]"#
        ))
    );
}

/// A small project with a vendored tree and a lockfile beside real sources, every file
/// holding `zqxneedle`.
fn deprio_tree(name: &str) -> std::path::PathBuf {
    let proj = temp_dir(name);
    std::fs::create_dir(proj.join(".git")).expect("mkdir .git");
    std::fs::create_dir_all(proj.join("node_modules/pkg")).expect("mkdir node_modules");
    std::fs::create_dir(proj.join("src")).expect("mkdir src");
    for f in [
        "node_modules/pkg/index.js",
        "yarn.lock",
        "src/main.rs",
        "build.rs",
    ] {
        std::fs::write(proj.join(f), "zqxneedle\n").expect("write file");
    }
    proj
}

#[tokio::test]
async fn shipped_files_and_live_grep_list_vendored_paths_last() {
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_deprio_shipped_cfg");
    let proj = deprio_tree("picker_deprio_shipped");
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    let low = |r: &str| r.starts_with("node_modules") || r.starts_with("yarn.lock");
    exec_lua(&rpc, "btv.picker.open('files')").await;
    let rows = poll_rows(&rpc, &mut incoming, 4).await;
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert!(
        !rows[..2].iter().any(|r| low(r)) && rows[2..].iter().all(|r| low(r)),
        "{rows:?}"
    );
    feed(&rpc, "<Esc>");

    exec_lua(&rpc, "btv.picker.open('live_grep')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("live_grep opens");
    feed(&rpc, "zqxneedle");
    let rows = poll_rows(&rpc, &mut incoming, 4).await;
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert!(
        !rows[..2].iter().any(|r| low(r)) && rows[2..].iter().all(|r| low(r)),
        "{rows:?}"
    );
}

/// The point of the two passes: a tree whose deprioritized hits alone exceed the cap
/// still lists the project's own hit, because rg searched it first. Needs `rg` (the
/// `grep` leg is one pass by design).
#[tokio::test]
async fn a_capped_live_grep_still_finds_the_normal_hit_under_a_flood_of_low_ones() {
    if !have_rg() {
        eprintln!("skip: rg not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_deprio_cap_cfg");
    // The low hits sit where a one-pass walk meets them first — 500 minified files at
    // the root — and the real hits are buried four directories down.
    let proj = temp_dir("picker_deprio_cap");
    std::fs::create_dir(proj.join(".git")).expect("mkdir .git");
    let deep = proj.join("src/a/b/c");
    std::fs::create_dir_all(&deep).expect("mkdir src/a/b/c");
    for f in ["main.rs", "lib.rs"] {
        std::fs::write(deep.join(f), "zqxneedle\n").expect("write file");
    }
    for i in 0..500 {
        std::fs::write(proj.join(format!("f{i}.min.js")), "zqxneedle\n").expect("write file");
    }
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    exec_lua(&rpc, "btv.picker._sources.live_grep.max_results = 5").await;
    exec_lua(&rpc, "btv.picker.open('live_grep')").await;
    poll_menu(&rpc, &mut incoming)
        .await
        .expect("live_grep opens");
    feed(&rpc, "zqxneedle");
    let rows = poll_rows(&rpc, &mut incoming, 5).await;
    assert_eq!(rows.len(), 5, "{rows:?}");
    let mut head = rows[..2].to_vec();
    head.sort();
    assert_eq!(
        head,
        [
            "src/a/b/c/lib.rs:1:1: zqxneedle",
            "src/a/b/c/main.rs:1:1: zqxneedle"
        ],
        "{rows:?}"
    );
}

// --- `.gitignore`-respecting `files_git` / `live_grep_git` -------------------------

/// Whether `git` can run here; the `_git` fixtures need a real work tree.
fn have_git() -> bool {
    std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok()
}

/// Whether `rg` is on PATH. A test of the `rg` leg skips without it: the `grep`
/// fallback is a different leg (one row per matching line, one pass), so it would fail
/// for a reason that isn't the one it tests.
fn have_rg() -> bool {
    std::process::Command::new("rg")
        .arg("--version")
        .output()
        .is_ok()
}

/// A git work tree with an ignored directory, a hidden file that is NOT ignored, and a
/// plain one — every file holding `zqxneedle`.
fn gitignore_tree(name: &str) -> std::path::PathBuf {
    let proj = temp_dir(name);
    let ok = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&proj)
        .status()
        .expect("git init")
        .success();
    assert!(ok, "git init");
    std::fs::write(proj.join(".gitignore"), "ignored_dir/\n").expect("write .gitignore");
    std::fs::create_dir(proj.join("ignored_dir")).expect("mkdir ignored_dir");
    for f in ["ignored_dir/x.txt", ".hidden.txt", "visible.txt"] {
        std::fs::write(proj.join(f), "zqxneedle\n").expect("write file");
    }
    proj
}

/// Every row of `source` once it settles — `files` style rows are paths, `live_grep`
/// rows are `path:…` heads (reduced to the path here).
async fn settled_paths(
    rpc: &Rpc,
    incoming: &mut UnboundedReceiver<Incoming>,
    source: &str,
    query: &str,
    want: usize,
) -> Vec<String> {
    exec_lua(rpc, &format!("btv.picker.open('{source}')")).await;
    poll_menu(rpc, incoming).await.expect("picker opens");
    if !query.is_empty() {
        feed(rpc, query);
    }
    let rows = poll_rows(rpc, incoming, want).await;
    feed(rpc, "<Esc>");
    let mut paths: Vec<String> = rows
        .iter()
        .map(|r| r.split(':').next().unwrap_or(r).to_string())
        .collect();
    paths.sort();
    paths
}

#[tokio::test]
async fn the_git_pickers_honour_gitignore_and_the_others_do_not() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_cfg");
    let proj = gitignore_tree("picker_git_tree");
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    assert_eq!(
        settled_paths(&rpc, &mut incoming, "files_git", "", 3).await,
        [".gitignore", ".hidden.txt", "visible.txt"],
        "files_git drops the ignored dir and keeps the dotfile"
    );
    assert_eq!(
        settled_paths(&rpc, &mut incoming, "files", "", 4).await,
        [
            ".gitignore",
            ".hidden.txt",
            "ignored_dir/x.txt",
            "visible.txt"
        ]
    );
    assert_eq!(
        settled_paths(&rpc, &mut incoming, "live_grep_git", "zqxneedle", 2).await,
        [".hidden.txt", "visible.txt"]
    );
    assert_eq!(
        settled_paths(&rpc, &mut incoming, "live_grep", "zqxneedle", 3).await,
        [".hidden.txt", "ignored_dir/x.txt", "visible.txt"]
    );
}

/// A `PATH` holding every executable the real one does except `masked`, so a source's
/// spawn of one fails (`-1`) and its fallback leg runs. Process-wide: hold
/// `serial_lock` while it is installed. Restores the old `PATH` on drop.
#[cfg(unix)]
struct PathWithout {
    old: std::ffi::OsString,
}

#[cfg(unix)]
impl PathWithout {
    fn install(name: &str, masked: &[&str]) -> Self {
        let old = std::env::var_os("PATH").unwrap_or_default();
        let farm = temp_dir(name);
        for d in std::env::split_paths(&old) {
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in entries.flatten() {
                let file = e.file_name();
                let link = farm.join(&file);
                let hidden = masked.iter().any(|m| file == *m);
                if !hidden && !link.exists() {
                    let _ = std::os::unix::fs::symlink(e.path(), link);
                }
            }
        }
        std::env::set_var("PATH", &farm);
        PathWithout { old }
    }
}

#[cfg(unix)]
impl Drop for PathWithout {
    fn drop(&mut self) {
        std::env::set_var("PATH", &self.old);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn without_rg_the_git_pickers_fall_back_to_git_and_still_honour_gitignore() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_norg_cfg");
    let proj = gitignore_tree("picker_git_norg_tree");
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    let _path = PathWithout::install("picker_git_norg_path", &["rg"]);
    // The mask really took: rg can no longer run.
    exec_lua(
        &rpc,
        "btv.run({ cmd = 'rg', args = { '--version' } }):next(function(r) _G.rg = r.code end)",
    )
    .await;
    let mut rg = Value::Nil;
    for _ in 0..100 {
        rg = exec_lua(&rpc, "return _G.rg").await;
        if !rg.is_nil() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(rg.as_i64(), Some(-1), "rg is masked off PATH");

    assert_eq!(
        settled_paths(&rpc, &mut incoming, "files_git", "", 3).await,
        [".gitignore", ".hidden.txt", "visible.txt"],
        "git ls-files lists the same set rg did"
    );
    assert_eq!(
        settled_paths(&rpc, &mut incoming, "live_grep_git", "zqxneedle", 2).await,
        [".hidden.txt", "visible.txt"],
        "git grep searches the same set rg did"
    );
}

#[tokio::test]
async fn the_everyday_keys_respect_gitignore_and_the_shifted_ones_search_everything() {
    let dir = temp_dir("picker_git_keys");
    let (rpc, _incoming) = start(&dir, "vim.g.mapleader = ','").await;
    // Record what each default map opens instead of spawning a search.
    exec_lua(
        &rpc,
        "_G.opened = {}; btv.picker.open = function(n) table.insert(_G.opened, n) end",
    )
    .await;
    feed(&rpc, ",ff,fF,fg,fG");
    let opened = exec_lua(&rpc, "return table.concat(_G.opened, ' ')").await;
    assert_eq!(
        opened.as_str(),
        Some("files_git files live_grep_git live_grep")
    );
}

/// The last leg — neither `rg` nor `git` can run, as in the pure web client: the `_git`
/// pickers walk the tree over `btv.fs` with the walk honouring the ignore files, so
/// they still list the same set.
#[cfg(unix)]
#[tokio::test]
async fn without_rg_or_git_the_git_pickers_walk_and_still_honour_gitignore() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_walk_cfg");
    let proj = gitignore_tree("picker_git_walk_tree");
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    let _path = PathWithout::install("picker_git_walk_path", &["rg", "git"]);

    assert_eq!(
        settled_paths(&rpc, &mut incoming, "files_git", "", 3).await,
        [".gitignore", ".hidden.txt", "visible.txt"],
        "the walk lists the same set rg did"
    );
    assert_eq!(
        settled_paths(&rpc, &mut incoming, "live_grep_git", "zqxneedle", 2).await,
        [".hidden.txt", "visible.txt"],
        "btv.fs.grep searches the same set rg did"
    );
}

/// Record each `btv.picker.open` instead of running it — the keymap tests ask WHICH
/// picker a key opens, not what the search finds.
const RECORD_OPENS: &str =
    "_G.opened = {}; btv.picker.open = function(n) table.insert(_G.opened, n) end";

#[tokio::test]
async fn helix_space_f_and_space_slash_open_the_gitignore_pickers() {
    let dir = temp_dir("picker_git_helix");
    let (rpc, _incoming) = start(&dir, "").await;
    command(&rpc, "helix").await;
    exec_lua(&rpc, RECORD_OPENS).await;
    feed(&rpc, "<Space>f");
    feed(&rpc, "<Space>/");
    let opened = exec_lua(&rpc, "return table.concat(_G.opened, ' ')").await;
    assert_eq!(opened.as_str(), Some("files_git live_grep_git"));
}

#[tokio::test]
async fn modeless_ctrl_p_opens_the_gitignore_file_picker() {
    let dir = temp_dir("picker_git_modeless");
    let (rpc, _incoming) = start(&dir, "").await;
    command(&rpc, "set modeless").await;
    assert_eq!(
        exec_lua(&rpc, "return btv.o.modeless").await.as_bool(),
        Some(true),
        "modeless took"
    );
    exec_lua(&rpc, RECORD_OPENS).await;
    feed(&rpc, "<C-p>");
    let opened = exec_lua(&rpc, "return table.concat(_G.opened, ' ')").await;
    assert_eq!(opened.as_str(), Some("files_git"));
}

#[tokio::test]
async fn yalc_packages_are_deprioritized_by_default() {
    // `.yalc/` holds locally-published packages (yalc's store copy), as vendored as
    // `node_modules/`.
    let dir = temp_dir("picker_deprio_yalc");
    let src = r#"
btv.picker.source {
  name = "paths",
  filter = true,
  items = function(ctx)
    for _, p in ipairs({ ".yalc/my-lib/index.js", "src/app.ts" }) do
      ctx.push { text = p, path = p }
    end
  end,
}
"#;
    let (rpc, mut incoming) = start(&dir, src).await;
    exec_lua(&rpc, "btv.picker.open('paths')").await;
    assert_eq!(
        poll_rows(&rpc, &mut incoming, 2).await,
        vec!["src/app.ts", ".yalc/my-lib/index.js"]
    );
}

/// A `.gitignore`d path that is ALSO on the deprioritize list (`node_modules/`, the common
/// case) stays out of the `_git` pickers. The low pass must not hand rg the deprioritize
/// globs as `-g` includes: rg lets an include glob override `.gitignore`, which
/// re-included the very tree the user ignored.
#[tokio::test]
async fn the_git_pickers_keep_an_ignored_deprioritized_tree_out() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_ignored_low_cfg");
    let proj = temp_dir("picker_git_ignored_low");
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&proj)
        .status()
        .expect("git init")
        .success());
    std::fs::write(proj.join(".gitignore"), "node_modules/\nsrc/gen/\n").unwrap();
    std::fs::create_dir_all(proj.join("node_modules/pkg")).unwrap();
    std::fs::create_dir_all(proj.join("src/gen")).unwrap();
    // A low path that is NOT ignored, so the low pass still has something to find.
    for f in [
        "node_modules/pkg/x.js",
        "src/a.js",
        "src/gen/g.js",
        "yarn.lock",
    ] {
        std::fs::write(proj.join(f), "zqxneedle\n").unwrap();
    }
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    assert_eq!(
        settled_paths(&rpc, &mut incoming, "files_git", "", 3).await,
        [".gitignore", "src/a.js", "yarn.lock"]
    );
    assert_eq!(
        settled_paths(&rpc, &mut incoming, "live_grep_git", "zqxneedle", 2).await,
        ["src/a.js", "yarn.lock"]
    );

    // The include box is the same trap: `src/**` handed to rg as `-g` would bring the
    // ignored `src/gen/` back.
    exec_lua(&rpc, "btv.picker.open('files_git', { include = 'src/**' })").await;
    let rows = poll_rows(&rpc, &mut incoming, 1).await;
    feed(&rpc, "<Esc>");
    assert_eq!(
        rows,
        ["src/a.js"],
        "the include box narrows, it never re-includes"
    );
}

/// The `git grep` fallback lists a non-ASCII path as the file's real name. git quotes
/// such a path (`"caf\303\251.txt"`) unless `core.quotePath` is off, which made a row
/// whose path names no file: confirm and the preview opened nothing.
#[cfg(unix)]
#[tokio::test]
async fn without_rg_the_git_grep_leg_lists_a_non_ascii_path_unquoted() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_quote_cfg");
    let proj = temp_dir("picker_git_quote");
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&proj)
        .status()
        .expect("git init")
        .success());
    std::fs::write(proj.join("café.txt"), "zqxneedle\n").unwrap();
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    let _path = PathWithout::install("picker_git_quote_path", &["rg"]);

    assert_eq!(
        settled_paths(&rpc, &mut incoming, "live_grep_git", "zqxneedle", 1).await,
        ["café.txt"]
    );
}

/// git refusing a repository it can read (another user's checkout: "dubious
/// ownership", exit 128 — the same code as "not a repository") must not drop the `_git`
/// pickers to plain `find` / `grep`, which list the ignored files. Without rg they
/// walk instead, the walk reading the ignore files as rg does. git's own test hook
/// stands in for the other owner.
#[cfg(unix)]
#[tokio::test]
async fn without_rg_a_repo_git_refuses_still_honours_gitignore() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_dubious_cfg");
    let proj = gitignore_tree("picker_git_dubious_tree");
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    let _path = PathWithout::install("picker_git_dubious_path", &["rg"]);
    // git's test hook makes it see another owner; the machine's own config must not
    // then trust the repo anyway (GitHub's runner images set `safe.directory = *`
    // system-wide), so the system and global configs are kept out for the test.
    struct Unset(Option<std::ffi::OsString>);
    impl Drop for Unset {
        fn drop(&mut self) {
            std::env::remove_var("GIT_TEST_ASSUME_DIFFERENT_OWNER");
            std::env::remove_var("GIT_CONFIG_NOSYSTEM");
            match self.0.take() {
                Some(v) => std::env::set_var("GIT_CONFIG_GLOBAL", v),
                None => std::env::remove_var("GIT_CONFIG_GLOBAL"),
            }
        }
    }
    let _unset = Unset(std::env::var_os("GIT_CONFIG_GLOBAL"));
    std::env::set_var("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1");
    std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
    let refused = std::process::Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(&proj)
        .output()
        .expect("git rev-parse");
    assert_eq!(refused.status.code(), Some(128), "git refuses the repo");

    assert_eq!(
        settled_paths(&rpc, &mut incoming, "files_git", "", 3).await,
        [".gitignore", ".hidden.txt", "visible.txt"]
    );
    assert_eq!(
        settled_paths(&rpc, &mut incoming, "live_grep_git", "zqxneedle", 2).await,
        [".hidden.txt", "visible.txt"]
    );
}

/// A repository's own config is not trusted to run code: `git ls-files` runs the
/// `core.fsmonitor` command a checkout's `.git/config` names, so a project unpacked
/// from an archive could run anything the moment `<leader>ff` fell back to git. The
/// git legs switch the hook off.
#[cfg(unix)]
#[tokio::test]
async fn without_rg_the_git_legs_never_run_the_repos_fsmonitor_hook() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_fsmon_cfg");
    let proj = gitignore_tree("picker_git_fsmon_tree");
    let marker = temp_dir("picker_git_fsmon_marker").join("ran");
    let hook = dir.join("hook.sh");
    std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(std::process::Command::new("git")
        .args(["config", "core.fsmonitor"])
        .arg(&hook)
        .current_dir(&proj)
        .status()
        .expect("git config")
        .success());
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    let _path = PathWithout::install("picker_git_fsmon_path", &["rg"]);

    assert_eq!(
        settled_paths(&rpc, &mut incoming, "files_git", "", 3).await,
        [".gitignore", ".hidden.txt", "visible.txt"]
    );
    assert_eq!(
        settled_paths(&rpc, &mut incoming, "live_grep_git", "zqxneedle", 2).await,
        [".hidden.txt", "visible.txt"]
    );
    assert!(!marker.exists(), "the repo's fsmonitor hook ran");
}

/// Whether `pid` is a live (non-zombie) process.
#[cfg(target_os = "linux")]
fn pid_alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit(')').next().map(|r| r.trim_start().to_string()))
        .is_some_and(|r| !r.starts_with('Z'))
}

/// `live_grep_git`'s low pass lists the tree (`rg --files`) before searching it. That
/// listing must be reaped like every other leg when the query moves on or the picker
/// closes — otherwise a fast typist stacks one full-tree listing per keystroke, each
/// running to completion in the background.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn live_grep_gits_low_pass_listing_is_killed_when_the_picker_closes() {
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_grep_git_list_reap_cfg");
    let proj = temp_dir("picker_grep_git_list_reap");
    std::fs::write(proj.join("a.txt"), "zqxneedle\n").unwrap();
    let pidfile = proj.join("listing.pid");
    // The normal pass's search finishes at once; the low pass's `rg --files` stalls,
    // writing its pid first. Both spawn primitives are wrapped, whichever one a leg uses.
    let init = format!(
        r#"
local pidfile = {pidfile:?}
local function swap(spec)
  if spec.cmd ~= "rg" then return spec end
  for _, a in ipairs(spec.args or {{}}) do
    if a == "--files" then
      return {{ cmd = "sh", args = {{ "-c", "echo $$ > '" .. pidfile .. "'; exec sleep 30" }}, cwd = spec.cwd }}
    end
  end
  return {{ cmd = "sh", args = {{ "-c", "exit 1" }}, cwd = spec.cwd }}
end
local run, run_stream = btv.run, btv.run_stream
btv.run = function(spec) return run(swap(spec)) end
btv.run_stream = function(spec) return run_stream(swap(spec)) end
"#
    );
    let (rpc, mut incoming) = start(&dir, &init).await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    exec_lua(&rpc, "btv.picker.open('live_grep_git')").await;
    poll_menu(&rpc, &mut incoming).await.expect("opens");
    feed(&rpc, "zqxneedle");
    let mut pid = None;
    for _ in 0..300 {
        if let Some(p) = std::fs::read_to_string(&pidfile)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            pid = Some(p);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let pid = pid.expect("the low pass's listing started");
    assert!(pid_alive(pid));
    feed(&rpc, "<Esc>");
    let mut alive = true;
    for _ in 0..100 {
        alive = pid_alive(pid);
        if !alive {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    if alive {
        let _ = std::process::Command::new("kill")
            .arg(pid.to_string())
            .status();
    }
    assert!(
        !alive,
        "closing the picker must kill the low pass's in-flight listing"
    );
}

/// Run `git args…` in `dir` with a throwaway identity, asserting it succeeds unless
/// `may_fail` (a merge expected to conflict).
#[cfg(unix)]
fn git_in(dir: &std::path::Path, args: &[&str], may_fail: bool) {
    let ok = std::process::Command::new("git")
        .args(["-c", "user.email=t@t", "-c", "user.name=t"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git")
        .status
        .success();
    assert!(ok || may_fail, "git {args:?}");
}

/// Without rg, `files_git` lists what `git ls-files` knows the way rg would list the
/// tree: a conflicted file once (not once per merge stage), a tracked file deleted
/// from disk not at all, and a name git would C-quote (`"`, `\`) as the file it is.
#[cfg(unix)]
#[tokio::test]
async fn without_rg_files_git_lists_each_file_once_as_named_and_not_deleted_ones() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_lsfiles_cfg");
    let proj = temp_dir("picker_git_lsfiles");
    git_in(&proj, &["init", "-q"], false);
    std::fs::write(proj.join("f.txt"), "base\n").unwrap();
    std::fs::write(proj.join("gone.txt"), "x\n").unwrap();
    git_in(&proj, &["add", "."], false);
    git_in(&proj, &["commit", "-qm", "base"], false);
    git_in(&proj, &["checkout", "-qb", "a"], false);
    std::fs::write(proj.join("f.txt"), "a\n").unwrap();
    git_in(&proj, &["commit", "-qam", "a"], false);
    git_in(&proj, &["checkout", "-qb", "b", "HEAD~1"], false);
    std::fs::write(proj.join("f.txt"), "b\n").unwrap();
    git_in(&proj, &["commit", "-qam", "b"], false);
    git_in(&proj, &["merge", "-q", "a"], true);
    std::fs::remove_file(proj.join("gone.txt")).unwrap();
    std::fs::write(proj.join("q\"x.txt"), "x\n").unwrap();
    std::fs::write(proj.join("back\\slash.txt"), "x\n").unwrap();
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    let _path = PathWithout::install("picker_git_lsfiles_path", &["rg"]);

    assert_eq!(
        settled_paths(&rpc, &mut incoming, "files_git", "", 3).await,
        ["back\\slash.txt", "f.txt", "q\"x.txt"]
    );
}

/// A path holding `:N:N:` is one path: every live-grep leg (rg; and without rg, `git
/// grep` and `grep`) reports the file name NUL-terminated, so the row's head and the
/// file it opens are the whole name, not its first segment.
#[cfg(unix)]
#[tokio::test]
async fn live_grep_keeps_a_path_holding_colons_whole_on_every_leg() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_grep_colon_cfg");
    let proj = temp_dir("picker_grep_colon");
    git_in(&proj, &["init", "-q"], false);
    std::fs::write(proj.join("c:1:2:x.txt"), "zqxneedle\n").unwrap();
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;

    async fn first_row(
        rpc: &Rpc,
        incoming: &mut UnboundedReceiver<Incoming>,
        source: &str,
    ) -> String {
        exec_lua(rpc, &format!("btv.picker.open('{source}')")).await;
        poll_menu(rpc, incoming).await.expect("picker opens");
        feed(rpc, "zqxneedle");
        let rows = poll_rows(rpc, incoming, 1).await;
        feed(rpc, "<Esc>");
        rows.first().cloned().unwrap_or_default()
    }
    let row = first_row(&rpc, &mut incoming, "live_grep").await;
    assert!(row.starts_with("c:1:2:x.txt:1:1:"), "rg leg: {row:?}");

    let _path = PathWithout::install("picker_grep_colon_path", &["rg"]);
    let row = first_row(&rpc, &mut incoming, "live_grep_git").await;
    assert!(row.starts_with("c:1:2:x.txt:1:1:"), "git grep leg: {row:?}");
    let row = first_row(&rpc, &mut incoming, "live_grep").await;
    assert!(row.starts_with("c:1:2:x.txt:1:1:"), "grep leg: {row:?}");
}

/// Without rg, `git ls-files` failing inside a work tree (a corrupt index: `rev-parse`
/// still says "a work tree") is reported, naming git, instead of settling `files_git`
/// on an empty list that reads as "this repository has no files".
#[cfg(unix)]
#[tokio::test]
async fn without_rg_files_git_reports_git_ls_files_failing() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_lsfail_cfg");
    let proj = gitignore_tree("picker_git_lsfail");
    std::fs::write(proj.join(".git/index"), "garbage\n").unwrap();
    let (rpc, mut incoming) = start(
        &dir,
        "_G.notes = {}\nbtv.notify = function(m) table.insert(_G.notes, tostring(m)) end\n",
    )
    .await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    let _path = PathWithout::install("picker_git_lsfail_path", &["rg"]);

    exec_lua(&rpc, "btv.picker.open('files_git')").await;
    poll_menu(&rpc, &mut incoming).await.expect("picker opens");
    let mut notes = String::new();
    for _ in 0..100 {
        notes = exec_lua(&rpc, "return table.concat(_G.notes, '|')")
            .await
            .as_str()
            .unwrap_or_default()
            .to_string();
        if !notes.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    feed(&rpc, "<Esc>");
    assert!(
        notes.contains("files_git") && notes.contains("git ls-files failed"),
        "the failure is reported: {notes:?}"
    );
}

/// `live_grep_git`'s low pass searches the listed low files a chunk per `rg` run; a
/// chunk whose `rg` cannot be spawned (a command line too long for the OS, say) is
/// reported, not silently dropped along with every hit in its files.
#[tokio::test]
async fn live_grep_git_reports_a_low_chunk_that_cannot_spawn() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    if !have_rg() {
        eprintln!("skip: rg not installed");
        return;
    }
    // Serial: it needs rg on PATH, which the `PathWithout` tests mask process-wide.
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_lowchunk_cfg");
    let proj = temp_dir("picker_git_lowchunk");
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&proj)
        .status()
        .expect("git init")
        .success());
    for f in ["a.js", "yarn.lock"] {
        std::fs::write(proj.join(f), "zqxneedle\n").unwrap();
    }
    // The chunk run (the one naming `yarn.lock`) fails to spawn, as an over-long
    // command line would.
    let init = r#"_G.notes = {}
        btv.notify = function(m) table.insert(_G.notes, tostring(m)) end
        local real = btv.run_stream
        btv.run_stream = function(spec)
          for _, a in ipairs(spec.args or {}) do
            if spec.cmd == "rg" and a == "yarn.lock" then
              return {
                next = function() return btv.promise.resolve(nil) end,
                kill = function() end,
                exit = function() return { code = -1, stderr = "" } end,
              }
            end
          end
          return real(spec)
        end
    "#;
    let (rpc, mut incoming) = start(&dir, init).await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    exec_lua(&rpc, "btv.picker.open('live_grep_git')").await;
    poll_menu(&rpc, &mut incoming).await.expect("picker opens");
    feed(&rpc, "zqxneedle");
    let mut notes = String::new();
    for _ in 0..100 {
        notes = exec_lua(&rpc, "return table.concat(_G.notes, '|')")
            .await
            .as_str()
            .unwrap_or_default()
            .to_string();
        if !notes.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    feed(&rpc, "<Esc>");
    assert!(
        notes.contains("live_grep_git") && notes.contains("rg"),
        "the dropped chunk is reported: {notes:?}"
    );
}

/// `git ls-files --deduplicate` is git 2.31+; an older git (Debian 11 ships 2.30,
/// Ubuntu 20.04 2.25) rejects it (`unknown option`, exit 129). `files_git` without rg
/// must still list the work tree there, each conflicted file once, rather than fail.
/// A wrapper `git` refusing the flag stands in for the old version.
#[cfg(unix)]
#[tokio::test]
async fn without_rg_files_git_works_on_a_git_without_ls_files_deduplicate() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_olddedup_cfg");
    let proj = temp_dir("picker_git_olddedup");
    git_in(&proj, &["init", "-q"], false);
    std::fs::write(proj.join("f.txt"), "base\n").unwrap();
    git_in(&proj, &["add", "."], false);
    git_in(&proj, &["commit", "-qm", "base"], false);
    git_in(&proj, &["checkout", "-qb", "a"], false);
    std::fs::write(proj.join("f.txt"), "a\n").unwrap();
    git_in(&proj, &["commit", "-qam", "a"], false);
    git_in(&proj, &["checkout", "-qb", "b", "HEAD~1"], false);
    std::fs::write(proj.join("f.txt"), "b\n").unwrap();
    git_in(&proj, &["commit", "-qam", "b"], false);
    git_in(&proj, &["merge", "-q", "a"], true);
    std::fs::write(proj.join("new.txt"), "x\n").unwrap();
    let real_git = String::from_utf8(
        std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .expect("locate git")
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    let _path = PathWithout::install("picker_git_olddedup_path", &["rg", "git"]);
    let farm = std::path::PathBuf::from(std::env::var_os("PATH").unwrap());
    let wrapper = farm.join("git");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = --deduplicate ]; then\n    \
             echo \"error: unknown option \\`deduplicate'\" >&2\n    exit 129\n  fi\ndone\n\
             exec '{real_git}' \"$@\"\n"
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(
        settled_paths(&rpc, &mut incoming, "files_git", "", 2).await,
        ["f.txt", "new.txt"]
    );
}

/// Put an executable `name` script into the `PathWithout` farm currently on `PATH`.
#[cfg(unix)]
fn farm_script(name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let farm = std::path::PathBuf::from(std::env::var_os("PATH").unwrap());
    let path = farm.join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Where `sh` finds `cmd` on the real `PATH`.
#[cfg(unix)]
fn real_bin(cmd: &str) -> String {
    let out = std::process::Command::new("sh")
        .args(["-c", &format!("command -v {cmd}")])
        .output()
        .expect("locate binary")
        .stdout;
    String::from_utf8(out).unwrap().trim().to_string()
}

/// busybox `grep` (stock Alpine) has no long options at all — no `--null`, no
/// `--exclude-dir` — and no `-I`: it prints its usage and exits 1, the same code as
/// "no match". Without rg, `live_grep` must still find hits there rather than settle
/// empty on every query, and still skip what those flags skipped: hits under `.git/`
/// and in binary files. A wrapper `grep` refusing what busybox refuses stands in for it.
#[cfg(unix)]
#[tokio::test]
async fn without_rg_live_grep_works_on_busybox_grep() {
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_grep_nonull_cfg");
    let proj = temp_dir("picker_grep_nonull");
    std::fs::write(proj.join("a.txt"), "zqxneedle\n").unwrap();
    std::fs::create_dir_all(proj.join(".git")).unwrap();
    std::fs::write(proj.join(".git/config"), "zqxneedle\n").unwrap();
    std::fs::write(proj.join("bin.dat"), b"zqxneedle\0\x01\n").unwrap();
    let real_grep = real_bin("grep");
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    let _path = PathWithout::install("picker_grep_nonull_path", &["rg", "grep"]);
    farm_script(
        "grep",
        &format!(
            "#!/bin/sh\nfor a in \"$@\"; do\n  case \"$a\" in\n    --) ;;\n    \
             --*) echo \"grep: unrecognized option: ${{a#--}}\" >&2; exit 1 ;;\n    \
             -*I*) echo \"grep: invalid option -- 'I'\" >&2; exit 1 ;;\n  esac\ndone\n\
             exec '{real_grep}' -a \"$@\"\n"
        ),
    );

    // `-a`: busybox has no binary-file detection, so a hit in one prints its raw line.
    assert_eq!(
        settled_paths(&rpc, &mut incoming, "live_grep", "zqx.eedle", 1).await,
        ["a.txt"]
    );
}

/// `git grep --column` is git 2.19+; an older git rejects it (exit 129) and the leg
/// would settle empty — every query reading "no matches". Without rg, `live_grep_git`
/// in a repository checks git's version first and says what to install instead.
#[cfg(unix)]
#[tokio::test]
async fn without_rg_live_grep_git_reports_a_git_too_old_for_column() {
    if !have_git() {
        eprintln!("skip: git not installed");
        return;
    }
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_oldcol_cfg");
    let proj = temp_dir("picker_git_oldcol");
    git_in(&proj, &["init", "-q"], false);
    std::fs::write(proj.join("a.txt"), "zqxneedle\n").unwrap();
    let real_git = real_bin("git");
    let init = r#"_G.notes = {}
        btv.notify = function(m) table.insert(_G.notes, tostring(m)) end
    "#;
    let (rpc, mut incoming) = start(&dir, init).await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    let _path = PathWithout::install("picker_git_oldcol_path", &["rg", "git"]);
    farm_script(
        "git",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'git version 2.17.1'; exit 0; fi\n\
             for a in \"$@\"; do\n  if [ \"$a\" = --column ]; then\n    \
             echo \"error: unknown option \\`column'\" >&2\n    exit 129\n  fi\ndone\n\
             exec '{real_git}' \"$@\"\n"
        ),
    );
    exec_lua(&rpc, "btv.picker.open('live_grep_git')").await;
    poll_menu(&rpc, &mut incoming).await.expect("picker opens");
    feed(&rpc, "zqxneedle");
    let mut notes = String::new();
    for _ in 0..100 {
        notes = exec_lua(&rpc, "return table.concat(_G.notes, '|')")
            .await
            .as_str()
            .unwrap_or_default()
            .to_string();
        if !notes.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    feed(&rpc, "<Esc>");
    assert!(
        notes.contains("2.17.1") && notes.contains("2.19"),
        "the old git is named, with the version to install: {notes:?}"
    );
}

/// Outside any repository there is no `.gitignore` to honour (rg needs a `.git` at or
/// above a directory to read one), so without rg `live_grep_git` searches with plain
/// `grep` as `live_grep` does — a regex search a keystroke can kill — not the
/// `btv.fs` walk, a literal match read file by file in Lua that a keystroke cannot
/// stop. The query here only matches as a regex.
#[cfg(unix)]
#[tokio::test]
async fn without_rg_live_grep_git_outside_a_repo_searches_with_grep() {
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_git_norepo_cfg");
    let proj = temp_dir("picker_git_norepo");
    std::fs::write(proj.join("a.txt"), "zqxneedle\n").unwrap();
    let (rpc, mut incoming) = start(&dir, "").await;
    command(&rpc, &format!("cd {}", proj.display())).await;
    assert!(
        !proj.ancestors().any(|a| a.join(".git").exists()),
        "the fixture must sit outside any repository"
    );
    let _path = PathWithout::install("picker_git_norepo_path", &["rg"]);

    assert_eq!(
        settled_paths(&rpc, &mut incoming, "live_grep_git", "zqx.eedle", 1).await,
        ["a.txt"]
    );
}

/// A row's `tag` shows even when the row declares no `head`: the tag becomes the head
/// column on its own (pinned, coloured by the row's `hl`). It used to be dropped
/// silently, so a source classifying plain path rows lost the classification.
#[tokio::test]
async fn a_tag_without_a_head_still_leads_the_row() {
    let _serial = serial_lock().lock().await;
    let dir = temp_dir("picker_tag_no_head");
    let (rpc, mut incoming) = start(&dir, "").await;
    exec_lua(
        &rpc,
        r#"btv.picker.source({
             name = "tagged",
             items = function(ctx)
               ctx.push({ tag = "M", text = "a.txt", hl = "Title" })
               ctx.push({ text = "plain.txt" })
               ctx.push({ tag = "", text = "empty.txt" })
             end,
           })
           btv.picker.open("tagged")"#,
    )
    .await;
    let (mut rows, mut layouts) = (Vec::new(), Vec::new());
    for _ in 0..200 {
        if let Some(m) = poll_menu(&rpc, &mut incoming).await {
            let menu = menu_of(&m);
            let now = menu_items(&menu);
            if now.len() == 3 {
                rows = now;
                layouts = menu_layouts(&menu);
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        rows,
        vec!["M a.txt", "plain.txt", "empty.txt"],
        "the tag leads its row; an empty tag is no tag"
    );
    assert_eq!(
        layouts,
        vec![Some((2, 2, 2, 2)), None, None],
        "the tag is the head column, pinned; the plain rows have no layout"
    );
}

/// `<C-o>` (`confirm_alt`) runs the source's `alt` on the highlighted row instead of
/// its `confirm`, and closes the picker; a source with no `alt` says so and runs
/// nothing.
#[tokio::test]
async fn ctrl_o_runs_the_sources_alternate_action() {
    let dir = temp_dir("picker_confirm_alt");
    let src = r#"
btv.picker.source {
  name = "alts",
  items = function(ctx)
    for _, t in ipairs({ "apple", "banana" }) do ctx.push { text = t, fruit = t } end
  end,
  confirm = function(item) _G.confirmed = item.fruit end,
  alt = function(item, layer) _G.alted = item.fruit .. ":" .. tostring(layer) end,
}
btv.picker.source {
  name = "plain",
  items = function(ctx) ctx.push { text = "only" } end,
  confirm = function(item) _G.plain_confirmed = item.text end,
}
local notify = btv.notify
btv.notify = function(msg, level) _G.said = msg; return notify(msg, level) end
"#;
    let (rpc, mut incoming) = start(&dir, src).await;

    exec_lua(&rpc, "btv.picker.open('alts')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "<C-n><C-o>");
    let mut got = String::new();
    for _ in 0..100 {
        got = exec_lua(
            &rpc,
            "return tostring(_G.alted) .. '|' .. tostring(_G.confirmed) .. '|' .. tostring(btv._picker ~= nil)",
        )
        .await
        .as_str()
        .unwrap_or_default()
        .to_string();
        if got.starts_with("banana") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(got, "banana:active|nil|false");

    exec_lua(&rpc, "btv.picker.open('plain')").await;
    poll_menu(&rpc, &mut incoming).await.expect("menu opens");
    feed(&rpc, "<C-o>");
    let mut said = String::new();
    for _ in 0..100 {
        said = exec_lua(&rpc, "return tostring(_G.said)")
            .await
            .as_str()
            .unwrap_or_default()
            .to_string();
        if said.contains("alternate") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        said.contains("the plain picker has no alternate action"),
        "said: {said:?}"
    );
    assert_eq!(
        exec_lua(&rpc, "return tostring(_G.plain_confirmed)")
            .await
            .as_str(),
        Some("nil")
    );
}
