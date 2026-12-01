//! `virt_lines_replace`: an extmark's `virt_lines` drawn **in place of** its line's
//! text rows, except on the window's cursor line, which always shows its text.
//!
//! Every test reads the frame a client paints (the window's `lines` / `numbers` /
//! `virt_lines` arrays), and the geometry ones check that the scroll math, the drawn
//! cursor row and the mouse hit-test count a replaced line as the rows it draws.
//!
//! See `docs/plans/2026-11-26-wrapped-table-rows.md`.

use bemtvi_rpc::{Incoming, Rpc};
use bemtvi_server::ServerInit;
use bemtvi_test_harness::{
    command, cursor, exec_lua, feed, feed_mouse, map_get, start_attached, wait_redraw, write_temp,
};
use rmpv::Value;
use tokio::sync::mpsc::UnboundedReceiver;

const COLS: u16 = 30;
const ROWS: u16 = 12;

/// One painted row of a window: its gutter number, its text, and the joined text of
/// the chunk run drawn on it (a virtual or replacement row), if any.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    number: Option<u64>,
    text: String,
    chunks: Option<String>,
}

fn windows(map: &[(Value, Value)]) -> Vec<Vec<(Value, Value)>> {
    map_get(map, "windows")
        .and_then(Value::as_array)
        .map(|ws| {
            ws.iter()
                .filter_map(|w| match w {
                    Value::Map(m) => Some(m.clone()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn rows_of(win: &[(Value, Value)]) -> Vec<Row> {
    let arr = |k: &str| {
        map_get(win, k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let (lines, numbers, virt) = (arr("lines"), arr("numbers"), arr("virt_lines"));
    (0..lines.len())
        .map(|i| Row {
            number: numbers.get(i).and_then(Value::as_u64),
            text: lines
                .get(i)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            chunks: virt.get(i).and_then(Value::as_array).map(|run| {
                run.iter()
                    .filter_map(|c| c.as_array()?.first()?.as_str().map(str::to_string))
                    .collect()
            }),
        })
        .collect()
}

fn focused(map: &[(Value, Value)]) -> Vec<(Value, Value)> {
    windows(map)
        .into_iter()
        .find(|w| map_get(w, "focused").and_then(Value::as_bool) == Some(true))
        .expect("a focused window")
}

/// Settle what was fed, then the latest frame's focused window.
async fn frame(rpc: &Rpc, inc: &mut UnboundedReceiver<Incoming>) -> Vec<(Value, Value)> {
    let _ = exec_lua(rpc, "return 1").await;
    let map = wait_redraw(inc, |m| map_get(m, "windows").is_some()).await;
    focused(&map)
}

async fn start(content: &str) -> (Rpc, UnboundedReceiver<Incoming>) {
    let path = write_temp("replace", "txt", content);
    let (rpc, inc) = start_attached(
        ServerInit {
            file: Some(path),
            ..Default::default()
        },
        COLS,
        ROWS,
    )
    .await;
    // No gutter, so a screen column is a text column.
    command(&rpc, "set wrap nonumber norelativenumber").await;
    (rpc, inc)
}

/// Replace 0-based `row` with the rows `texts`, in namespace `rep`.
async fn replace(rpc: &Rpc, row: usize, texts: &[&str]) -> u64 {
    let rows: Vec<String> = texts
        .iter()
        .map(|t| format!("{{ {{ '{t}', 'Comment' }} }}"))
        .collect();
    exec_lua(
        rpc,
        &format!(
            "_G.rep = _G.rep or btv.ns.create('rep')
             return btv.buf.set_extmark(0, _G.rep, {row}, 0, {{
               virt_lines = {{ {} }}, virt_lines_replace = true,
             }})",
            rows.join(", ")
        ),
    )
    .await
    .as_u64()
    .expect("an extmark id")
}

const LONG: &str = "the quick brown fox jumps over the lazy dog and keeps running";

fn sample() -> String {
    format!("first\n{LONG}\nthird\nfourth\n")
}

fn texts(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| r.chunks.clone().unwrap_or_else(|| r.text.clone()))
        .collect()
}

#[tokio::test]
async fn a_replaced_line_draws_its_rows_instead_of_its_text() {
    let (rpc, mut inc) = start(&sample()).await;
    replace(&rpc, 1, &["R one", "R two"]).await;
    let rows = rows_of(&frame(&rpc, &mut inc).await);
    assert_eq!(
        texts(&rows)[..5],
        ["first", "R one", "R two", "third", "fourth"],
        "the long line's wrapped text is not drawn, its two rows are: {rows:?}"
    );
    assert!(
        rows.iter().all(|r| !r.text.contains("quick")),
        "no row shows the replaced text: {rows:?}"
    );
}

#[tokio::test]
async fn the_first_replacement_row_carries_the_line_number() {
    let (rpc, mut inc) = start(&sample()).await;
    command(&rpc, "set number").await;
    replace(&rpc, 1, &["R one", "R two"]).await;
    let rows = rows_of(&frame(&rpc, &mut inc).await);
    let numbers: Vec<Option<u64>> = rows.iter().take(4).map(|r| r.number).collect();
    assert_eq!(numbers, [Some(1), Some(2), None, Some(3)], "{rows:?}");
}

#[tokio::test]
async fn the_cursor_line_shows_its_text_and_moving_off_restores_the_rows() {
    let (rpc, mut inc) = start(&sample()).await;
    replace(&rpc, 1, &["R one", "R two"]).await;
    feed(&rpc, "j");
    let rows = rows_of(&frame(&rpc, &mut inc).await);
    // Between `first` and `third`: the line's soft-wrap rows, text and no chunks.
    let third = rows.iter().position(|r| r.text == "third").expect("third");
    let between = &rows[1..third];
    assert!(
        between.len() >= 2 && between.iter().all(|r| r.chunks.is_none()),
        "on the cursor line the text shows, wrapped, and the replacement doesn't: {rows:?}"
    );
    let joined: String = between.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(joined, LONG, "{rows:?}");
    feed(&rpc, "j");
    let rows = rows_of(&frame(&rpc, &mut inc).await);
    assert_eq!(
        texts(&rows)[..4],
        ["first", "R one", "R two", "third"],
        "{rows:?}"
    );
}

#[tokio::test]
async fn the_line_overlays_do_not_paint_on_replacement_rows() {
    // A search match on the replaced line is the line's overlay: it belongs to its
    // text, which a replacement row doesn't show.
    let (rpc, mut inc) = start(&sample()).await;
    replace(&rpc, 1, &["R one", "R two"]).await;
    command(&rpc, "set hlsearch").await;
    feed(&rpc, "/quick<CR>gg");
    let win = frame(&rpc, &mut inc).await;
    let search = map_get(&win, "search")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (i, spans) in search.iter().enumerate().skip(1).take(2) {
        assert!(
            spans.as_array().is_none_or(Vec::is_empty),
            "row {i} (a replacement row) carries no search span: {search:?}"
        );
    }
}

#[tokio::test]
async fn deleting_the_mark_restores_the_text() {
    let (rpc, mut inc) = start(&sample()).await;
    let id = replace(&rpc, 1, &["R one"]).await;
    assert_eq!(texts(&rows_of(&frame(&rpc, &mut inc).await))[1], "R one");
    exec_lua(&rpc, &format!("btv.buf.del_extmark(0, _G.rep, {id})")).await;
    let rows = rows_of(&frame(&rpc, &mut inc).await);
    assert!(rows[1].text.starts_with("the quick"), "{rows:?}");
}

#[tokio::test]
async fn marks_beside_a_replacement_still_draw_around_it() {
    let (rpc, mut inc) = start(&sample()).await;
    exec_lua(
        &rpc,
        "local ns = btv.ns.create('around')
         btv.buf.set_extmark(0, ns, 1, 0, { virt_lines = { { { 'above' } } }, virt_lines_above = true })
         btv.buf.set_extmark(0, ns, 1, 0, { virt_lines = { { { 'below' } } } })",
    )
    .await;
    replace(&rpc, 1, &["R one", "R two"]).await;
    let rows = rows_of(&frame(&rpc, &mut inc).await);
    assert_eq!(
        texts(&rows)[..6],
        ["first", "above", "R one", "R two", "below", "third"],
        "{rows:?}"
    );
}

#[tokio::test]
async fn the_scroll_counts_a_replaced_line_as_its_rows() {
    // Every line but the cursor's draws three rows, so moving down five lines puts the
    // cursor past the window's twelve rows unless the scroll counts them.
    let content: String = (0..30).map(|i| format!("line {i}\n")).collect();
    let (rpc, mut inc) = start(&content).await;
    for i in 0..30 {
        replace(
            &rpc,
            i,
            &[&format!("r{i}a"), &format!("r{i}b"), &format!("r{i}c")],
        )
        .await;
    }
    feed(&rpc, "6j");
    let win = frame(&rpc, &mut inc).await;
    let rows = rows_of(&win);
    let cursor_row = map_get(&win, "cursor_row").and_then(Value::as_u64).unwrap() as usize;
    assert!(
        cursor_row < rows.len(),
        "the cursor row is on screen: {cursor_row} of {rows:?}"
    );
    assert_eq!(
        rows[cursor_row].text, "line 6",
        "the drawn cursor row is the cursor line's text row: {rows:?}"
    );
    assert_eq!(cursor(&rpc).await.0, 7);
    // And back up: the rows above the cursor are the replacements of the lines there.
    feed(&rpc, "6k");
    let win = frame(&rpc, &mut inc).await;
    let rows = rows_of(&win);
    assert_eq!(rows[0].text, "line 0", "{rows:?}");
    assert_eq!(texts(&rows)[1..4], ["r1a", "r1b", "r1c"], "{rows:?}");
}

/// Click (press + release) screen cell `(row, col)` once.
async fn click(rpc: &Rpc, inc: &mut UnboundedReceiver<Incoming>, row: usize, col: usize) {
    let _ = frame(rpc, inc).await;
    feed_mouse(rpc, "left", "press", row, col);
    feed_mouse(rpc, "left", "release", row, col);
}

#[tokio::test]
async fn a_click_on_a_replacement_row_moves_the_cursor_to_its_line() {
    let (rpc, mut inc) = start(&sample()).await;
    replace(&rpc, 1, &["R one", "R two", "R three"]).await;
    // Screen row 2 is the replacement's second row.
    click(&rpc, &mut inc, 2, 3).await;
    assert_eq!(
        cursor(&rpc).await,
        (2, 0),
        "the click lands on the replaced line"
    );
}

#[tokio::test]
async fn a_click_below_a_replacement_maps_past_all_its_rows() {
    let (rpc, mut inc) = start(&sample()).await;
    replace(&rpc, 1, &["R one", "R two", "R three"]).await;
    // Rows 1-3 are the replacement, row 4 is `third`.
    click(&rpc, &mut inc, 4, 1).await;
    assert_eq!(cursor(&rpc).await, (3, 1));
}

#[tokio::test]
async fn another_window_reveals_its_own_cursor_line() {
    let (rpc, mut inc) = start(&sample()).await;
    replace(&rpc, 1, &["R one"]).await;
    command(&rpc, "split").await;
    feed(&rpc, "j");
    let _ = exec_lua(&rpc, "return 1").await;
    let map = wait_redraw(&mut inc, |m| windows(m).len() == 2).await;
    let (mut mine, mut other) = (None, None);
    for w in windows(&map) {
        if map_get(&w, "focused").and_then(Value::as_bool) == Some(true) {
            mine = Some(rows_of(&w));
        } else {
            other = Some(rows_of(&w));
        }
    }
    let (mine, other) = (mine.unwrap(), other.unwrap());
    assert!(mine[1].text.starts_with("the quick"), "focused: {mine:?}");
    assert_eq!(
        other[1].chunks.as_deref(),
        Some("R one"),
        "other window: {other:?}"
    );
}

#[tokio::test]
async fn a_replacement_without_rows_or_placed_above_fails_loud() {
    let (rpc, _inc) = start(&sample()).await;
    let err = exec_lua(
        &rpc,
        "local ok, e = pcall(btv.buf.set_extmark, 0, btv.ns.create('x'), 1, 0,
           { virt_lines_replace = true })
         return tostring(e)",
    )
    .await;
    assert!(
        err.as_str()
            .unwrap()
            .contains("virt_lines_replace needs virt_lines"),
        "{err:?}"
    );
    let err = exec_lua(
        &rpc,
        "local ok, e = pcall(btv.buf.set_extmark, 0, btv.ns.create('y'), 1, 0,
           { virt_lines = { { { 'r' } } }, virt_lines_replace = true, virt_lines_above = true })
         return tostring(e)",
    )
    .await;
    assert!(
        err.as_str().unwrap().contains("can't be combined"),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_decor_provider_can_publish_a_replacement() {
    let (rpc, mut inc) = start(&sample()).await;
    exec_lua(
        &rpc,
        "btv.decor.provider({
           name = 'rep-test',
           on_range = function(ctx, publish)
             publish({ { 1, 0, virt_lines = { { { 'from provider' } } }, virt_lines_replace = true } })
           end,
         })
         btv.decor.invalidate()",
    )
    .await;
    let mut found = false;
    for _ in 0..20 {
        let rows = rows_of(&frame(&rpc, &mut inc).await);
        if rows[1].chunks.as_deref() == Some("from provider") {
            found = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(found, "the provider's replacement draws");
}

#[tokio::test]
async fn an_undo_that_shrinks_the_buffer_under_a_provider_mark_does_not_crash() {
    // A decor provider's marks keep their live positions across an undo (it republishes
    // them), so one on a line the undo takes away pointed past the end of the text, and
    // the next frame's row walk panicked on it.
    let (rpc, mut inc) = start("one\ntwo\n").await;
    exec_lua(
        &rpc,
        "btv.decor.provider({
           name = 'last-line',
           on_range = function(ctx, publish)
             publish({ { ctx.bot, 0, virt_lines = { { { 'stand-in' } } }, virt_lines_replace = true } })
           end,
         })",
    )
    .await;
    // One change that adds lines (a counted paste), so one `u` takes them all away.
    feed(&rpc, "ggyjG3p");
    let n = exec_lua(&rpc, "return btv.buf.line_count(0)")
        .await
        .as_u64()
        .unwrap();
    assert_eq!(n, 8);
    // Off the last line, which would show its own text, the provider's mark is drawn.
    feed(&rpc, "gg");
    let mut drawn = false;
    for _ in 0..40 {
        let rows = rows_of(&frame(&rpc, &mut inc).await);
        if rows.iter().any(|r| r.chunks.as_deref() == Some("stand-in")) {
            drawn = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(drawn, "the provider's mark was never drawn");
    feed(&rpc, "u");
    let _ = frame(&rpc, &mut inc).await;
    assert_eq!(
        exec_lua(&rpc, "return btv.buf.line_count(0)")
            .await
            .as_u64(),
        Some(2),
        "the undo took the lines away, and the server is still answering"
    );
}

/// The window's top line, 1-based.
async fn topline(rpc: &Rpc) -> u64 {
    exec_lua(rpc, "return btv.win.saveview().topline")
        .await
        .as_u64()
        .unwrap()
}

#[tokio::test]
async fn ctrl_e_off_a_revealed_line_never_scrolls_the_view_back() {
    // `<C-e>` parks the cursor below the margin it scrolled into. Parking moves it off a
    // line that shows its wrapped text (3 rows) and so draws its one-row replacement
    // again: measured with the old line revealed, the margin it found was gone once the
    // frame drew it, and the view was pulled back up past where it started.
    let mut lines: Vec<String> = (1..=40).map(|i| format!("l{i}")).collect();
    lines[5] = "x".repeat(2 * COLS as usize + 5); // line 6 wraps to 3 rows
    let (rpc, mut inc) = start(&(lines.join("\n") + "\n")).await;
    replace(&rpc, 5, &["REPL"]).await;
    // Line 5 at the top, the cursor on line 6's third row (positioned with no margin,
    // which `zt` would honor, and the margin set after: the cursor is 3 rows in).
    command(&rpc, "set scrolloff=0").await;
    feed(&rpc, "5Gzt6G0");
    feed(&rpc, &format!("{}l", 2 * COLS + 1));
    let _ = frame(&rpc, &mut inc).await;
    command(&rpc, "set scrolloff=3").await;
    let _ = frame(&rpc, &mut inc).await;
    assert_eq!(topline(&rpc).await, 5);
    feed(&rpc, "<C-e>");
    let _ = frame(&rpc, &mut inc).await;
    assert_eq!(
        topline(&rpc).await,
        6,
        "<C-e> scrolls down one line, never up"
    );
    // And what is drawn agrees: the top row is line 6's replacement (the cursor left it).
    let rows = rows_of(&frame(&rpc, &mut inc).await);
    assert_eq!(rows[0].chunks.as_deref(), Some("REPL"), "{rows:?}");
}

#[tokio::test]
async fn a_fold_marker_shows_beside_a_replaced_line() {
    let (rpc, mut inc) = start(&sample()).await;
    command(&rpc, "set foldcolumn=2").await;
    // An open fold starting on line 2, which is replaced.
    feed(&rpc, "2Gzfjzogg");
    replace(&rpc, 1, &["R one", "R two"]).await;
    let win = frame(&rpc, &mut inc).await;
    let col = map_get(&win, "foldcolumn")
        .and_then(Value::as_array)
        .cloned()
        .unwrap();
    let rows = rows_of(&win);
    assert_eq!(rows[1].chunks.as_deref(), Some("R one"), "{rows:?}");
    assert!(
        col[1].as_str().is_some_and(|s| !s.trim().is_empty()),
        "the fold's marker is beside the replaced line's first row: {col:?}"
    );
}

#[tokio::test]
async fn a_slide_from_a_replaced_line_keeps_the_cursor_on_its_band() {
    // The slide's band reveals the cursor's destination line, so the line it leaves is
    // laid out as its stand-in: still a row of the band, and the cursor's for the
    // slide's start. Read as "no row", the slide flagged the cursor off the band, and a
    // client dropped its line number highlight for the length of the slide.
    let text: String = (1..=60).map(|i| format!("l{i}\n")).collect();
    let (rpc, mut inc) = start(&text).await;
    for i in 0..60 {
        replace(&rpc, i, &[&format!("r{i}")]).await;
    }
    let _ = frame(&rpc, &mut inc).await;
    while inc.try_recv().is_ok() {}
    feed(&rpc, "<C-d>");
    let _ = cursor(&rpc).await;
    let map = wait_redraw(&mut inc, |m| {
        windows(m)
            .first()
            .is_some_and(|w| matches!(map_get(w, "scroll"), Some(Value::Map(_))))
            || matches!(map_get(m, "scroll"), Some(Value::Map(_)))
    })
    .await;
    let scroll = map_get(&map, "scroll")
        .cloned()
        .or_else(|| {
            windows(&map)
                .first()
                .and_then(|w| map_get(w, "scroll").cloned())
        })
        .unwrap();
    let Value::Map(s) = scroll else { panic!() };
    assert_eq!(
        map_get(&s, "cursor_off_band").and_then(Value::as_bool),
        Some(false),
        "both ends of the slide have the cursor's line in the band"
    );
}

#[tokio::test]
async fn an_undo_moves_provider_marks_with_the_text_it_restores() {
    // A decor provider's marks aren't restored by undo (they're republished), but until
    // the provider runs again they must sit on the lines they were on: `dd` above a
    // table and `u` left every row mark one line early, each row drawing the stand-in
    // of the row below it. The provider here publishes once only, so what the frame
    // shows after `u` is where the undo itself put the marks.
    let (rpc, mut inc) = start("a\nb\n| t1 |\n| t2 |\n").await;
    exec_lua(
        &rpc,
        "_G.done = false
         btv.decor.provider({
           name = 'once',
           on_range = function(ctx, publish)
             if _G.done then return end
             _G.done = true
             publish({
               { 2, 0, virt_lines = { { { 'R t1' } } }, virt_lines_replace = true },
               { 3, 0, virt_lines = { { { 'R t2' } } }, virt_lines_replace = true },
             })
           end,
         })
         btv.decor.invalidate()",
    )
    .await;
    let mut ready = false;
    for _ in 0..40 {
        if texts(&rows_of(&frame(&rpc, &mut inc).await))[..4] == ["a", "b", "R t1", "R t2"] {
            ready = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(ready, "the provider's marks never drew");
    feed(&rpc, "dd");
    let rows = rows_of(&frame(&rpc, &mut inc).await);
    assert_eq!(
        texts(&rows)[..3],
        ["b", "R t1", "R t2"],
        "the edit moves them: {rows:?}"
    );
    feed(&rpc, "u");
    let rows = rows_of(&frame(&rpc, &mut inc).await);
    assert_eq!(
        texts(&rows)[..4],
        ["a", "b", "R t1", "R t2"],
        "the undo moves them back: {rows:?}"
    );
}

#[tokio::test]
async fn a_window_whose_cursor_is_past_a_shrunk_buffer_maps_clicks_as_it_draws() {
    // The other window's stashed cursor was past the end once the buffer shrank. Its
    // view clamps the cursor to the last line and reveals that line; the mouse used the
    // unclamped cursor, revealed nothing, and counted the last line as its stand-in's
    // rows, so a click on the text there landed at column 0.
    let text: String = (1..=5).map(|i| format!("l{i}x\n")).collect();
    let (rpc, mut inc) = start(&text).await;
    feed(&rpc, "G");
    command(&rpc, "split").await;
    feed(&rpc, "Gdd"); // the focused (top) window deletes the last line
    replace(&rpc, 3, &["R1", "R2", "R3"]).await; // the new last line, `l4x`
    let _ = exec_lua(&rpc, "return 1").await;
    let map = wait_redraw(&mut inc, |m| windows(m).len() == 2).await;
    let other = windows(&map)
        .into_iter()
        .find(|w| map_get(w, "focused").and_then(Value::as_bool) != Some(true))
        .unwrap();
    let rows = rows_of(&other);
    let row = rows
        .iter()
        .position(|r| r.text == "l4x")
        .unwrap_or_else(|| panic!("the other window shows l4x as text: {rows:?}"));
    let rect = map_get(&other, "rect")
        .and_then(Value::as_map)
        .cloned()
        .unwrap();
    let y = map_get(&rect, "y").and_then(Value::as_u64).unwrap() as usize;
    let x = map_get(&rect, "x").and_then(Value::as_u64).unwrap() as usize;
    feed_mouse(&rpc, "left", "press", y + row, x + 2);
    feed_mouse(&rpc, "left", "release", y + row, x + 2);
    assert_eq!(
        cursor(&rpc).await,
        (4, 2),
        "the click lands where it was made"
    );
}

#[tokio::test]
async fn two_windows_on_a_buffer_keep_their_own_provider_marks() {
    // A publish cleared the provider's namespace on the whole buffer, so the window
    // that published last erased what it had drawn for another window showing other
    // rows: the unfocused window lost its decorations.
    let text: String = (1..=60).map(|i| format!("l{i}\n")).collect();
    let (rpc, mut inc) = start(&text).await;
    exec_lua(
        &rpc,
        "btv.decor.provider({
           name = 'every-row',
           on_range = function(ctx, publish)
             local marks = {}
             for row = ctx.top, ctx.bot do
               marks[#marks + 1] = { row, 0, virt_lines = { { { 'R' .. row } } }, virt_lines_replace = true }
             end
             publish(marks)
           end,
         })
         btv.decor.invalidate()",
    )
    .await;
    command(&rpc, "split").await;
    feed(&rpc, "G");
    let mut both = false;
    let mut last = String::new();
    for _ in 0..40 {
        let _ = exec_lua(&rpc, "return 1").await;
        let map = wait_redraw(&mut inc, |m| windows(m).len() == 2).await;
        let ws = windows(&map);
        let drawn =
            |w: &Vec<(Value, Value)>| rows_of(w).iter().filter(|r| r.chunks.is_some()).count();
        last = format!("{:?}", ws.iter().map(drawn).collect::<Vec<_>>());
        if ws.iter().all(|w| drawn(w) >= 2) {
            both = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        both,
        "both windows draw the provider's rows (stand-in rows per window: {last})"
    );
}

#[tokio::test]
async fn an_undo_inside_a_line_leaves_provider_marks_on_their_lines() {
    // The undo's change was taken as whole lines, so undoing an edit inside a row moved
    // that row's marks to the start of the next line: both stand-ins stacked on row 2.
    let (rpc, mut inc) = start("a\n| t1 |\n| t2 |\nz\n").await;
    exec_lua(
        &rpc,
        "_G.done = false
         btv.decor.provider({
           name = 'once-inline',
           on_range = function(ctx, publish)
             if _G.done then return end
             _G.done = true
             publish({
               { 1, 0, virt_lines = { { { 'R t1' } } }, virt_lines_replace = true },
               { 2, 0, virt_lines = { { { 'R t2' } } }, virt_lines_replace = true },
             })
           end,
         })
         btv.decor.invalidate()",
    )
    .await;
    let mut ready = false;
    for _ in 0..40 {
        if texts(&rows_of(&frame(&rpc, &mut inc).await))[..4] == ["a", "R t1", "R t2", "z"] {
            ready = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(ready, "the provider's marks never drew");
    feed(&rpc, "jllxk");
    let _ = frame(&rpc, &mut inc).await;
    feed(&rpc, "u"); // the cursor lands on row 1, which shows its text
    let rows = rows_of(&frame(&rpc, &mut inc).await);
    assert_eq!(
        texts(&rows)[..4],
        ["a", "| t1 |", "R t2", "z"],
        "row 2 keeps its own stand-in only: {rows:?}"
    );
}

#[tokio::test]
async fn a_provider_drawing_past_its_rows_draws_each_mark_once_in_two_windows() {
    // A publish now leaves the marks in rows another window shows; one that draws past
    // its own rows (for the whole buffer) added a second copy beside those.
    let text: String = (1..=60).map(|i| format!("l{i}\n")).collect();
    let (rpc, mut inc) = start(&text).await;
    exec_lua(
        &rpc,
        "btv.decor.provider({
           name = 'whole-buffer',
           on_range = function(ctx, publish)
             local marks = {}
             for row = 0, btv.buf.line_count(ctx.buf) - 1 do
               marks[#marks + 1] = { row, 0, virt_text = { { 'v' } } }
             end
             publish(marks)
           end,
         })",
    )
    .await;
    command(&rpc, "split").await;
    feed(&rpc, "G");
    for _ in 0..4 {
        exec_lua(&rpc, "btv.decor.invalidate()").await;
        let _ = frame(&rpc, &mut inc).await;
    }
    let n = exec_lua(
        &rpc,
        "local ns = btv.ns.create('btv.decor:whole-buffer')
         return #vim.api.nvim_buf_get_extmarks(0, ns, 0, -1, {})",
    )
    .await
    .as_u64();
    assert_eq!(n, Some(60), "one mark per row");
}
