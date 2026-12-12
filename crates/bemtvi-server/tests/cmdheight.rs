//! `'cmdheight'` `0`: the command row is hidden while idle and drawn over the
//! windows' bottom row only while it is in use.
//!
//! Black box: feed keys, read the `cmdheight` / `cmdline_shown` / `message` fields
//! off the `redraw` map, and the windows' geometry through `btv.win.height`.
//!
//! The servers here run with a short message timeout ([`TIMEOUT_MS`], through
//! `ServerInit::message_timeout_ms`) so the timeout tests needn't wait the real 5s.

use bemtvi_rpc::{Incoming, Rpc};
use bemtvi_server::ServerInit;
use bemtvi_test_harness::*;
use rmpv::Value;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

/// The timeout every test here runs with: short enough to wait out, long enough
/// that a message is still up for the assertions made right after it shows, even
/// on a loaded machine.
const TIMEOUT_MS: u64 = 1500;

async fn start() -> (Rpc, UnboundedReceiver<Incoming>) {
    start_attached(
        ServerInit {
            message_timeout_ms: Some(TIMEOUT_MS),
            ..Default::default()
        },
        80,
        24,
    )
    .await
}

fn shown(map: &[(Value, Value)]) -> bool {
    field(map, "cmdline_shown").and_then(Value::as_bool) == Some(true)
}

fn cmdheight(map: &[(Value, Value)]) -> u64 {
    u64_at(map, "cmdheight")
}

async fn win_height(rpc: &Rpc) -> u64 {
    lua_u64(rpc, "return btv.win.height(0)")
        .await
        .expect("window height")
}

/// Poll until the latest redraw satisfies `pred`, feeding nothing — for state a
/// timer changes. Panics after ~3s.
async fn poll_redraw(
    rpc: &Rpc,
    incoming: &mut UnboundedReceiver<Incoming>,
    pred: impl Fn(&[(Value, Value)]) -> bool,
) -> Vec<(Value, Value)> {
    let mut last = None;
    for _ in 0..150 {
        barrier(rpc).await;
        if let Some(map) = drain_to_latest_redraw(incoming, |_| true) {
            if pred(&map) {
                return map;
            }
            last = Some(map);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "no redraw matched; last message {:?}",
        last.map(|m| message(&m))
    );
}

// ===== the option ============================================================

#[tokio::test]
async fn cmdheight_defaults_to_one_and_round_trips() {
    let (rpc, mut i) = start().await;
    assert_eq!(lua_u64(&rpc, "return btv.o.cmdheight").await, Some(1));
    let map = redraw_after(&rpc, &mut i, ":set ch=0<CR>").await;
    assert_eq!(cmdheight(&map), 0);
    assert_eq!(lua_u64(&rpc, "return btv.o.cmdheight").await, Some(0));
    assert_eq!(lua_u64(&rpc, "return vim.o.ch").await, Some(0));
    exec_lua(&rpc, "btv.o.cmdheight = 1").await;
    assert_eq!(cmdheight(&redraw_after(&rpc, &mut i, "").await), 1);
    let msg = message_after(&rpc, &mut i, ":set cmdheight?<CR>").await;
    assert_eq!(msg, "cmdheight=1");
}

#[tokio::test]
async fn cmdheight_out_of_range_is_refused() {
    let (rpc, mut i) = start().await;
    let msg = message_after(&rpc, &mut i, ":set cmdheight=2<CR>").await;
    assert!(msg.contains("E474"), "{msg:?}");
    let msg = message_after(&rpc, &mut i, ":set cmdheight=-1<CR>").await;
    assert!(msg.contains("E487"), "{msg:?}");
    assert_eq!(lua_u64(&rpc, "return btv.o.cmdheight").await, Some(1));
}

// ===== the layout ============================================================

#[tokio::test]
async fn cmdheight_zero_gives_the_windows_the_command_row() {
    let (rpc, _i) = start().await;
    // 24 rows reported, one of them the window's status line.
    assert_eq!(win_height(&rpc).await, 23);
    command(&rpc, "set cmdheight=0").await;
    assert_eq!(win_height(&rpc).await, 24);
    assert_eq!(lua_u64(&rpc, "return btv.o.lines").await, Some(25));
    command(&rpc, "set cmdheight=1").await;
    assert_eq!(win_height(&rpc).await, 23);
}

// ===== when the row shows ====================================================

#[tokio::test]
async fn the_row_is_shown_always_at_one_and_only_in_use_at_zero() {
    let (rpc, mut i) = start().await;
    assert!(shown(&redraw_after(&rpc, &mut i, "").await));
    command(&rpc, "set cmdheight=0").await;
    // `:set` itself left no message; idle, the row is hidden.
    assert!(!shown(&redraw_after(&rpc, &mut i, "<Esc>").await));
    // A command line brings it up, and closing the line takes it down again.
    assert!(shown(&redraw_after(&rpc, &mut i, ":").await));
    assert!(!shown(&redraw_after(&rpc, &mut i, "<Esc>").await));
    assert!(shown(&redraw_after(&rpc, &mut i, "/").await));
    assert!(!shown(&redraw_after(&rpc, &mut i, "<Esc>").await));
    // A message brings it up.
    let map = redraw_after(&rpc, &mut i, ":echo 'hi'<CR>").await;
    assert!(shown(&map));
    assert_eq!(message(&map), "hi");
}

#[tokio::test]
async fn showcmd_and_recording_stay_off_the_hidden_row() {
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    let map = redraw_after(&rpc, &mut i, "2d").await;
    assert_eq!(field_str(&map, "showcmd"), "");
    assert!(!shown(&map));
    feed(&rpc, "<Esc>");
    let map = redraw_after(&rpc, &mut i, "<F2>a").await;
    assert_eq!(
        message(&map),
        "",
        "recording @a must not ride the hidden row"
    );
    assert!(!shown(&map));
    // …while at `'cmdheight'` `1` both still ride it.
    command(&rpc, "set cmdheight=1").await;
    assert_eq!(
        message(&redraw_after(&rpc, &mut i, "").await),
        "recording @a"
    );
    assert_eq!(
        field_str(&redraw_after(&rpc, &mut i, "2").await, "showcmd"),
        "2"
    );
}

#[tokio::test]
async fn the_diagnostic_under_the_cursor_does_not_raise_the_row() {
    let (rpc, mut i) = start().await;
    exec_lua(&rpc, "btv.buf.set_lines(0, 0, -1, false, { 'one', 'two' })").await;
    exec_lua(
        &rpc,
        "btv.diagnostic.set(btv.ns.create('t'), 0, { { lnum = 0, col = 0, end_lnum = 0, \
         end_col = 3, message = 'boom', severity = btv.diagnostic.severity.ERROR } })",
    )
    .await;
    let map = poll_redraw(&rpc, &mut i, |m| message(m).contains("boom")).await;
    assert!(shown(&map));
    command(&rpc, "set cmdheight=0").await;
    let map = redraw_after(&rpc, &mut i, "0").await;
    assert_eq!(message(&map), "");
    assert!(!shown(&map));
}

// ===== how long a message stays ==============================================

#[tokio::test]
async fn a_plain_message_times_out_at_zero() {
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    let map = redraw_after(&rpc, &mut i, ":echo 'hello'<CR>").await;
    assert_eq!(message(&map), "hello");
    let map = poll_redraw(&rpc, &mut i, |m| message(m).is_empty()).await;
    assert!(!shown(&map));
}

#[tokio::test]
async fn a_message_does_not_time_out_at_one() {
    let (rpc, mut i) = start().await;
    assert_eq!(
        message_after(&rpc, &mut i, ":echo 'hello'<CR>").await,
        "hello"
    );
    settle_ms(&rpc, TIMEOUT_MS * 2).await;
    assert_eq!(message(&redraw_after(&rpc, &mut i, "").await), "hello");
}

#[tokio::test]
async fn an_error_waits_for_a_key() {
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    let map = redraw_after(&rpc, &mut i, ":nosuchcommand<CR>").await;
    assert!(message(&map).contains("E492"), "{:?}", message(&map));
    settle_ms(&rpc, TIMEOUT_MS * 2).await;
    let map = redraw_after(&rpc, &mut i, "").await;
    assert!(message(&map).contains("E492"), "an error must not time out");
    assert!(shown(&map));
    let map = redraw_after(&rpc, &mut i, "j").await;
    assert_eq!(message(&map), "");
    assert!(!shown(&map));
}

#[tokio::test]
async fn a_key_takes_an_error_down_in_insert_mode_too() {
    // Insert mode never clears the message line by itself, so this is the per-key
    // rule's own work.
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    feed(&rpc, "i");
    exec_lua(&rpc, "btv.notify('bad thing', btv.log.levels.ERROR)").await;
    let map = poll_redraw(&rpc, &mut i, |m| message(m).contains("bad thing")).await;
    assert!(shown(&map));
    let map = redraw_after(&rpc, &mut i, "x").await;
    assert_eq!(message(&map), "");
    assert!(!shown(&map));
    assert_eq!(lines(&rpc).await, vec!["x".to_string()]);
}

#[tokio::test]
async fn a_key_keeps_the_message_it_produced() {
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    feed(&rpc, ":echo 'first'<CR>");
    let map = redraw_after(&rpc, &mut i, ":echo 'second'<CR>").await;
    assert_eq!(message(&map), "second");
}

#[tokio::test]
async fn echoing_the_same_text_again_restarts_the_timeout() {
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    exec_lua(&rpc, "btv.cmd('echo \"again\"')").await;
    settle_ms(&rpc, TIMEOUT_MS * 3 / 4).await;
    // Echoed again without a key in between (a key would take the first one down).
    exec_lua(&rpc, "btv.cmd('echo \"again\"')").await;
    settle_ms(&rpc, TIMEOUT_MS / 2).await;
    // Past the first echo's deadline, inside the second's.
    assert_eq!(message(&redraw_after(&rpc, &mut i, "").await), "again");
    poll_redraw(&rpc, &mut i, |m| message(m).is_empty()).await;
}

#[tokio::test]
async fn a_confirm_prompt_waits_for_its_answer() {
    // `:s///c`'s question is answered with a key, so it must not time out under the
    // reader while they decide.
    let (rpc, mut i) = start().await;
    exec_lua(&rpc, "btv.buf.set_lines(0, 0, -1, false, { 'foo foo' })").await;
    command(&rpc, "set cmdheight=0").await;
    let map = redraw_after(&rpc, &mut i, ":s/foo/bar/gc<CR>").await;
    assert!(
        message(&map).starts_with("replace with bar"),
        "{:?}",
        message(&map)
    );
    settle_ms(&rpc, TIMEOUT_MS * 2).await;
    let map = redraw_after(&rpc, &mut i, "").await;
    assert!(
        message(&map).starts_with("replace with bar"),
        "{:?}",
        message(&map)
    );
    // Answering moves to the next match: the key took the old prompt down and the
    // command put the next one up.
    let map = redraw_after(&rpc, &mut i, "y").await;
    assert!(
        message(&map).starts_with("replace with bar"),
        "{:?}",
        message(&map)
    );
    feed(&rpc, "y");
    assert_eq!(lines(&rpc).await, vec!["bar bar".to_string()]);
}

// ===== the status line takes over showcmd and the recording ==================

/// Every window's rendered status line as `(focused, text)`, in layout order.
fn statuses(map: &[(Value, Value)]) -> Vec<(bool, String)> {
    field(map, "windows")
        .and_then(Value::as_array)
        .expect("a windows array")
        .iter()
        .map(|w| {
            let w = w.as_map().expect("a window map");
            let focused = map_get(w, "focused").and_then(Value::as_bool) == Some(true);
            let text = map_get(w, "status")
                .and_then(Value::as_array)
                .map(|segs| {
                    segs.iter()
                        .filter_map(|seg| {
                            map_get(seg.as_map()?, "text")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .collect::<String>()
                })
                .unwrap_or_default();
            (focused, text)
        })
        .collect()
}

fn focused_status(map: &[(Value, Value)]) -> String {
    statuses(map)
        .into_iter()
        .find(|(f, _)| *f)
        .map(|(_, t)| t.trim().to_string())
        .expect("a focused window")
}

#[tokio::test]
async fn the_showcmd_segment_shows_the_pending_command() {
    let (rpc, mut i) = start().await;
    exec_lua(
        &rpc,
        r#"btv.statusline.setup({ left = { "mode" }, right = { "showcmd" } })"#,
    )
    .await;
    let map = redraw_after(&rpc, &mut i, "2d").await;
    assert!(
        focused_status(&map).ends_with("2d"),
        "{:?}",
        focused_status(&map)
    );
    // A half-typed mapped prefix is part of it too (the matcher's half).
    feed(&rpc, "<Esc>");
    exec_lua(&rpc, r#"btv.keymap.set("n", "<Space>ab", "<Nop>")"#).await;
    let map = redraw_after(&rpc, &mut i, " a").await;
    assert!(
        focused_status(&map).ends_with("<Space>a"),
        "{:?}",
        focused_status(&map)
    );
    let map = redraw_after(&rpc, &mut i, "b").await;
    assert!(
        !focused_status(&map).contains("<Space>"),
        "{:?}",
        focused_status(&map)
    );
}

#[tokio::test]
async fn showcmd_shows_in_the_focused_window_only() {
    let (rpc, mut i) = start().await;
    exec_lua(
        &rpc,
        r#"btv.statusline.setup({ left = { "showcmd" }, right = {} })"#,
    )
    .await;
    command(&rpc, "split").await;
    let map = redraw_after(&rpc, &mut i, "3").await;
    let all = statuses(&map);
    assert_eq!(all.len(), 2);
    for (focused, text) in all {
        assert_eq!(
            text.trim(),
            if focused { "3" } else { "" },
            "focused={focused}"
        );
    }
}

#[tokio::test]
async fn percent_s_is_showcmd_in_a_format_statusline() {
    let (rpc, mut i) = start().await;
    command(&rpc, "set statusline=[%S]").await;
    let map = redraw_after(&rpc, &mut i, "\"a").await;
    assert!(
        focused_status(&map).starts_with("[\"a]"),
        "{:?}",
        focused_status(&map)
    );
}

#[tokio::test]
async fn the_default_status_line_takes_showcmd_and_recording_at_zero() {
    let (rpc, mut i) = start().await;
    // At `'cmdheight'` `1` they ride the command row, not the status line.
    let map = redraw_after(&rpc, &mut i, "<F2>a2d").await;
    let text = focused_status(&map);
    assert!(
        !text.contains("recording") && !text.contains("2d"),
        "{text:?}"
    );
    command(&rpc, "set cmdheight=0").await;
    let map = redraw_after(&rpc, &mut i, "").await;
    let text = focused_status(&map);
    assert!(
        text.contains("2d") && text.contains("recording @a"),
        "{text:?}"
    );
    // Both leave when the command completes and the recording stops.
    let map = redraw_after(&rpc, &mut i, "<Esc><F2>").await;
    let text = focused_status(&map);
    assert!(
        !text.contains("recording") && !text.contains("2d"),
        "{text:?}"
    );
}

#[tokio::test]
async fn a_typed_fed_key_takes_the_message_down_too() {
    // `btv.test`'s keyboard feeds keys marked TYPED through the typeahead rather
    // than the RPC input path; they are the user's keys all the same.
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    feed(&rpc, "i");
    exec_lua(&rpc, "btv.notify('bad thing', btv.log.levels.ERROR)").await;
    poll_redraw(&rpc, &mut i, |m| message(m).contains("bad thing")).await;
    exec_lua(&rpc, r#"btv._feedkeys("x", true, false, true)"#).await;
    let map = redraw_after(&rpc, &mut i, "").await;
    assert_eq!(message(&map), "");
    assert_eq!(lines(&rpc).await, vec!["x".to_string()]);
}

#[tokio::test]
async fn plugin_typeahead_leaves_the_message_alone() {
    // A key a plugin feeds is not the user pressing one.
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    feed(&rpc, "i");
    exec_lua(&rpc, "btv.notify('bad thing', btv.log.levels.ERROR)").await;
    poll_redraw(&rpc, &mut i, |m| message(m).contains("bad thing")).await;
    exec_lua(&rpc, r#"btv._feedkeys("x", true, false, false)"#).await;
    let map = redraw_after(&rpc, &mut i, "").await;
    assert!(message(&map).contains("bad thing"), "{:?}", message(&map));
}

#[tokio::test]
async fn a_key_that_leaves_the_prompt_pending_keeps_it_up() {
    // `<C-e>` peeks and an unknown key is ignored: neither answers `:s///c`'s
    // question nor writes it again, so taking it down would leave an invisible
    // prompt swallowing keys.
    let (rpc, mut i) = start().await;
    exec_lua(&rpc, "btv.buf.set_lines(0, 0, -1, false, { 'foo foo' })").await;
    command(&rpc, "set cmdheight=0").await;
    feed(&rpc, ":s/foo/bar/gc<CR>");
    for key in ["<C-e>", "<C-x>"] {
        let map = redraw_after(&rpc, &mut i, key).await;
        assert!(
            message(&map).starts_with("replace with bar"),
            "{key}: {:?}",
            message(&map)
        );
        assert!(shown(&map), "{key}");
    }
}

#[tokio::test]
async fn a_click_on_the_shown_row_does_not_reach_the_window_under_it() {
    // At `laststatus=0` the window's last text row is the frame's last row; a
    // message is painted over it, so a click there is a click on the message.
    let (rpc, mut i) = start().await;
    let text: Vec<String> = (1..=40).map(|n| format!("'line {n}'")).collect();
    exec_lua(
        &rpc,
        &format!(
            "btv.buf.set_lines(0, 0, -1, false, {{ {} }})",
            text.join(", ")
        ),
    )
    .await;
    command(&rpc, "set cmdheight=0 laststatus=0").await;
    feed(&rpc, "gg");
    redraw_after(&rpc, &mut i, ":nosuchcommand<CR>").await;
    feed_mouse(&rpc, "left", "press", 24, 3);
    feed_mouse(&rpc, "left", "release", 24, 3);
    let map = redraw_after(&rpc, &mut i, "").await;
    assert_eq!(
        cursor(&rpc).await,
        (1, 0),
        "the click must not move the cursor"
    );
    assert_eq!(message(&map), "", "the click takes the message down");
    // With the row hidden, the same click reaches the text row.
    feed_mouse(&rpc, "left", "press", 24, 3);
    feed_mouse(&rpc, "left", "release", 24, 3);
    barrier(&rpc).await;
    assert_eq!(cursor(&rpc).await.0, 25);
}

#[tokio::test]
async fn a_click_elsewhere_takes_the_message_down() {
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    redraw_after(&rpc, &mut i, ":nosuchcommand<CR>").await;
    feed_mouse(&rpc, "left", "press", 0, 0);
    feed_mouse(&rpc, "left", "release", 0, 0);
    let map = redraw_after(&rpc, &mut i, "").await;
    assert_eq!(message(&map), "");
}

#[tokio::test]
async fn the_default_status_line_shows_the_recording_once() {
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    command(&rpc, "split").await;
    let map = redraw_after(&rpc, &mut i, "<F2>a").await;
    let all = statuses(&map);
    assert_eq!(all.len(), 2);
    for (focused, text) in all {
        assert_eq!(
            text.contains("recording @a"),
            focused,
            "focused={focused}: {text:?}"
        );
    }
}

// ===== review round 2 ========================================================

#[tokio::test]
async fn a_message_behind_an_open_command_line_waits_for_it_to_close() {
    // A message landing while `:` is open isn't on screen yet: it neither times
    // out behind the line nor goes with the key that closes it.
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    feed(&rpc, ":");
    exec_lua(&rpc, "btv.notify('arrived')").await;
    settle_ms(&rpc, TIMEOUT_MS + 300).await;
    let map = redraw_after(&rpc, &mut i, "<Esc>").await;
    assert_eq!(message(&map), "arrived");
    assert!(shown(&map));
    // …and now that it is shown, its time runs.
    poll_redraw(&rpc, &mut i, |m| message(m).is_empty()).await;
}

#[tokio::test]
async fn a_numbered_warning_stays_until_a_key() {
    // `W12: …changed on disk…` and kin warn of lost work; they don't time out.
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0").await;
    exec_lua(&rpc, "btv.cmd([[echo 'W12: Warning: File changed']])").await;
    settle_ms(&rpc, TIMEOUT_MS + 300).await;
    let map = redraw_after(&rpc, &mut i, "").await;
    assert!(message(&map).starts_with("W12:"), "{:?}", message(&map));
    assert_eq!(message(&redraw_after(&rpc, &mut i, "j").await), "");
}

#[tokio::test]
async fn with_no_status_line_the_recording_keeps_the_row() {
    // At `laststatus=0` no status line can carry `recording @a`, so the row shows it.
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0 laststatus=0").await;
    let map = redraw_after(&rpc, &mut i, "<F2>a").await;
    assert_eq!(message(&map), "recording @a");
    assert!(shown(&map));
    let map = redraw_after(&rpc, &mut i, "<F2>").await;
    assert!(!shown(&map));
}

#[tokio::test]
async fn the_cursor_is_kept_off_a_covered_bottom_row() {
    // `laststatus=0`: the window's last text row is the frame's last row. While a
    // message covers it, the view keeps the cursor above it.
    let (rpc, mut i) = start().await;
    let text: Vec<String> = (1..=60).map(|n| format!("'line {n}'")).collect();
    exec_lua(
        &rpc,
        &format!(
            "btv.buf.set_lines(0, 0, -1, false, {{ {} }})",
            text.join(", ")
        ),
    )
    .await;
    command(&rpc, "set cmdheight=0 laststatus=0 scrolloff=0").await;
    feed(&rpc, "gg25G");
    assert_eq!(
        lua_u64(&rpc, "return btv.win.saveview().topline").await,
        Some(1)
    );
    redraw_after(&rpc, &mut i, ":nosuchcommand<CR>").await;
    assert_eq!(
        lua_u64(&rpc, "return btv.win.saveview().topline").await,
        Some(2)
    );
}

#[tokio::test]
async fn a_workspace_override_changes_the_layout() {
    let (rpc, _i) = start().await;
    let tall = lua_u64(&rpc, "return btv.win.height(0)").await.unwrap();
    exec_lua(&rpc, "btv.wso.cmdheight = 0").await;
    barrier(&rpc).await;
    assert_eq!(
        lua_u64(&rpc, "return btv.win.height(0)").await,
        Some(tall + 1)
    );
}

#[tokio::test]
async fn the_global_status_line_takes_showcmd_and_recording() {
    let (rpc, mut i) = start().await;
    command(&rpc, "set cmdheight=0 laststatus=3").await;
    command(&rpc, "split").await;
    let map = redraw_after(&rpc, &mut i, "<F2>a2d").await;
    let global = field(&map, "global_status")
        .and_then(Value::as_array)
        .map(|segs| {
            segs.iter()
                .filter_map(|seg| {
                    map_get(seg.as_map()?, "text")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect::<String>()
        })
        .unwrap_or_default();
    assert!(
        global.contains("2d") && global.contains("recording @a"),
        "{global:?}"
    );
}

#[tokio::test]
async fn hidden_dock_chips_stay_off_the_hidden_row() {
    let (rpc, mut i) = start().await;
    exec_lua(
        &rpc,
        "btv.dock.open{ side = 'left', size = 20, title = 'EXPLORER' }",
    )
    .await;
    command(&rpc, "set cmdheight=0").await;
    exec_lua(&rpc, "btv.dock.hide('left')").await;
    let map = redraw_after(&rpc, &mut i, "").await;
    let chips = field(&map, "hidden_docks")
        .and_then(Value::as_array)
        .map(Vec::len);
    assert_eq!(chips, Some(0));
    assert!(!shown(&map));
}

// ===== review round 3 ========================================================

#[tokio::test]
async fn scrolling_up_is_not_stuck_while_the_bottom_row_is_covered() {
    // `<C-y>` parks the cursor at the window's bottom; `ensure_visible` must agree on
    // where that is while a recording note covers the last text row, or it snaps
    // the view straight back and `<C-y>` does nothing.
    let (rpc, mut i) = start().await;
    let text: Vec<String> = (1..=100).map(|n| format!("'line {n}'")).collect();
    exec_lua(
        &rpc,
        &format!(
            "btv.buf.set_lines(0, 0, -1, false, {{ {} }})",
            text.join(", ")
        ),
    )
    .await;
    command(&rpc, "set cmdheight=0 laststatus=0 scrolloff=0").await;
    feed(&rpc, "100Gzb");
    redraw_after(&rpc, &mut i, "<F2>a").await;
    let top = || async {
        lua_u64(&rpc, "return btv.win.saveview().topline")
            .await
            .unwrap()
    };
    let before = top().await;
    feed(&rpc, "<C-y><C-y><C-y>");
    barrier(&rpc).await;
    assert_eq!(top().await, before - 3);
    feed(&rpc, "<F2>");
}

#[tokio::test]
async fn a_dock_status_line_does_not_repeat_the_global_bars_showcmd() {
    let (rpc, mut i) = start().await;
    exec_lua(
        &rpc,
        "btv.dock.open{ side = 'left', size = 50, title = 'D', laststatus = 2 }",
    )
    .await;
    command(&rpc, "set cmdheight=0 laststatus=3").await;
    let map = redraw_after(&rpc, &mut i, "2d").await;
    for (_, text) in statuses(&map) {
        assert!(!text.contains("2d"), "a window line repeats it: {text:?}");
    }
}

#[tokio::test]
async fn a_silent_mapping_puts_back_the_messages_error_flag_too() {
    // `<silent>` restores the line it found; an error the mapping raised must not
    // turn the restored plain message red (and, at `'cmdheight'` 0, sticky).
    let (rpc, mut i) = start().await;
    exec_lua(
        &rpc,
        "btv.keymap.set('n', 'Q', function() btv.notify('boom', btv.log.levels.ERROR) end, \
         { silent = true })",
    )
    .await;
    redraw_after(&rpc, &mut i, ":echo 'plain'<CR>").await;
    let map = redraw_after(&rpc, &mut i, "Q").await;
    assert_eq!(message(&map), "plain");
    assert_eq!(
        field(&map, "message_error").and_then(Value::as_bool),
        Some(false)
    );
}
