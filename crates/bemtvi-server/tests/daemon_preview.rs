//! Picker **preview over the daemon wire** (the off-tick-fs half of
//! `docs/plans/2026-06-24-remote-web-pickers.md`, Phase 2b).
//!
//! A picker preview of an UN-loaded file used to be stuck `"<path>: loading…"` on a
//! daemon / the web client: the preview read went through the synchronous host FS, which
//! is off-tick there. Now `ensure_preview` fetches the file over the same `fs_fetch`
//! seam `:edit` uses (tagged with a reserved buffer id so its landing routes to the
//! preview cache, not a buffer) and repaints when it lands.
//!
//! Faithful, not a no-op: a real editor whose async fs is a `RemoteHostFs` talking to a
//! `serve_fs_daemon` over an in-process duplex previews a file that the edit-host's local
//! disk can't hold (a `/virtual/...` path) — so its content can only have crossed the
//! wire. Black-box: assert on the `preview` pane in the `redraw` frame.

use std::path::{Path, PathBuf};

use bemtvi_rpc::{Incoming, Rpc};
use bemtvi_server::ServerInit;
use bemtvi_test_harness::{
    barrier, drain_to_latest_redraw, exec_lua, map_get, spawn_with_daemon_fs_init, DaemonFs,
};
use rmpv::Value;
use tokio::sync::mpsc::UnboundedReceiver;

/// A server whose async fs is a `RemoteHostFs` over an in-process duplex to a
/// `serve_fs_daemon(fake)` — off-tick fs on, like a daemon / the browser. `config_dir`
/// loads `init_lua` so a test can register a custom picker source.
async fn spawn_with_daemon(
    fake: DaemonFs,
    file: &str,
    config_dir: &Path,
    init_lua: &str,
    remote_cwd: Option<&str>,
) -> (Rpc, UnboundedReceiver<Incoming>) {
    std::fs::write(config_dir.join("init.lua"), init_lua).expect("write init.lua");
    spawn_with_daemon_fs_init(
        fake,
        ServerInit {
            file: Some(file.to_string()),
            config_dir: Some(config_dir.to_path_buf()),
            runtimepath: vec![config_dir.to_path_buf()],
            remote_cwd: remote_cwd.map(PathBuf::from),
            ..Default::default()
        },
    )
    .await
}

/// Poll for the latest redraw whose `menu.preview.lines` are present, returning those
/// lines. The off-tick preview fetch lands a moment after the picker opens, so this
/// retries until the placeholder is replaced (or the budget runs out).
async fn poll_preview_lines(
    rpc: &Rpc,
    incoming: &mut UnboundedReceiver<Incoming>,
    until: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let mut last = Vec::new();
    for _ in 0..100 {
        barrier(rpc).await;
        if let Some(map) = drain_to_latest_redraw(incoming, |m| {
            matches!(map_get(m, "menu"), Some(Value::Map(_)))
        }) {
            if let Some(Value::Map(menu)) = map_get(&map, "menu") {
                if let Some(Value::Map(preview)) = map_get(menu, "preview") {
                    if let Some(Value::Array(a)) = map_get(preview, "lines") {
                        last = a
                            .iter()
                            .map(|v| v.as_str().unwrap_or("").to_string())
                            .collect();
                        if until(&last) {
                            return last;
                        }
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    last
}

/// A custom file-preview source pointing at an un-loaded `/virtual` file: the picker
/// preview must fetch it over the wire and show its content, not a "loading…" stub.
#[tokio::test]
async fn picker_preview_fetches_an_unloaded_file_over_the_wire() {
    let dir = bemtvi_test_harness::temp_dir("daemon_preview");
    let fake = DaemonFs::default();
    fake.set("/virtual/start.txt", "start\n")
        .set("/virtual/target.txt", "PREVIEW CONTENT\nsecond line\n");
    let init_lua = r#"
btv.picker.source {
  name = "preview_test",
  preview = "file",
  items = function(ctx)
    ctx.push { text = "target", path = "/virtual/target.txt" }
  end,
  confirm = function() end,
}
"#;
    let (rpc, mut incoming) =
        spawn_with_daemon(fake, "/virtual/start.txt", &dir, init_lua, None).await;

    exec_lua(&rpc, "btv.picker.open('preview_test')").await;

    // The preview pane fills with the file's content fetched over the wire — never the
    // un-loaded target's path can be read off the edit-host's (empty) local disk.
    let lines = poll_preview_lines(&rpc, &mut incoming, |l| {
        l.first().is_some_and(|s| s.contains("PREVIEW CONTENT"))
    })
    .await;
    assert!(
        lines.first().is_some_and(|s| s.contains("PREVIEW CONTENT")),
        "the preview must show the over-the-wire fetched content, got {lines:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A RELATIVE preview target (what `rg`/`grep`/btv.fs emit) is resolved against the
/// effective cwd before the off-tick fetch — without that, the daemon read (which has no
/// session cwd) would miss the file and the preview would never land. The session's cwd
/// is the remote `/virtual`, so `target.txt` must fetch `/virtual/target.txt`.
#[tokio::test]
async fn relative_preview_target_resolves_against_the_remote_cwd() {
    let dir = bemtvi_test_harness::temp_dir("daemon_preview_rel");
    let fake = DaemonFs::default();
    fake.set("/virtual/start.txt", "start\n")
        .set("/virtual/target.txt", "RELATIVE RESOLVED\n");
    let init_lua = r#"
btv.picker.source {
  name = "rel_test",
  preview = "file",
  items = function(ctx) ctx.push { text = "target", path = "target.txt" } end,
  confirm = function() end,
}
"#;
    let (rpc, mut incoming) =
        spawn_with_daemon(fake, "/virtual/start.txt", &dir, init_lua, Some("/virtual")).await;

    exec_lua(&rpc, "btv.picker.open('rel_test')").await;

    let lines = poll_preview_lines(&rpc, &mut incoming, |l| {
        l.first().is_some_and(|s| s.contains("RELATIVE RESOLVED"))
    })
    .await;
    assert!(
        lines.first().is_some_and(|s| s.contains("RELATIVE RESOLVED")),
        "a relative target must resolve against the remote cwd and fetch over the wire, got {lines:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// bemtvi's own help is compiled into the binary, so a daemon session needs nothing
/// from the remote disk for it: `:help 'scrolloff'` opens the built-in options page on
/// its tag, and the `help` picker previews a built-in file (its `bemtvi://doc/` path is
/// served from the binary, never fetched over the wire, where it would not exist).
#[tokio::test]
async fn builtin_help_and_its_preview_work_over_the_daemon() {
    let dir = bemtvi_test_harness::temp_dir("daemon_help");
    let fake = DaemonFs::default();
    fake.set("/virtual/start.txt", "start\n");
    let (rpc, mut incoming) = spawn_with_daemon(fake, "/virtual/start.txt", &dir, "", None).await;

    exec_lua(&rpc, "btv.cmd(\"help 'scrolloff'\")").await;
    let mut opened = false;
    for _ in 0..200 {
        let line = exec_lua(&rpc, "return btv.bo.filetype .. '|' .. btv.current_line()").await;
        if line
            .as_str()
            .is_some_and(|s| s.starts_with("help|") && s.contains("*'scrolloff'*"))
        {
            opened = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        opened,
        "`:help 'scrolloff'` must open the built-in options page on its tag"
    );

    exec_lua(&rpc, "btv.picker.open('help', { query = \"'scrolloff'\" })").await;
    let lines = poll_preview_lines(&rpc, &mut incoming, |l| {
        l.iter().any(|s| s.contains("*'scrolloff'*"))
    })
    .await;
    assert!(
        lines.iter().any(|s| s.contains("*'scrolloff'*")),
        "the help picker must preview the built-in file, got {lines:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The latest preview pane in a menu redraw that satisfies `until`, as `(lines,
/// highlights)`: each line's `[start, end, group, style_id]` spans.
async fn poll_preview(
    rpc: &Rpc,
    incoming: &mut UnboundedReceiver<Incoming>,
    until: impl Fn(&[String], &[Vec<Value>]) -> bool,
) -> (Vec<String>, Vec<Vec<Value>>) {
    let mut last = (Vec::new(), Vec::new());
    for _ in 0..100 {
        barrier(rpc).await;
        if let Some(map) = drain_to_latest_redraw(incoming, |m| {
            matches!(map_get(m, "menu"), Some(Value::Map(_)))
        }) {
            if let Some(Value::Map(menu)) = map_get(&map, "menu") {
                if let Some(Value::Map(preview)) = map_get(menu, "preview") {
                    let lines: Vec<String> = match map_get(preview, "lines") {
                        Some(Value::Array(a)) => a
                            .iter()
                            .map(|v| v.as_str().unwrap_or("").to_string())
                            .collect(),
                        _ => Vec::new(),
                    };
                    let hl: Vec<Vec<Value>> = match map_get(preview, "highlights") {
                        Some(Value::Array(rows)) => rows
                            .iter()
                            .map(|r| r.as_array().cloned().unwrap_or_default())
                            .collect(),
                        _ => Vec::new(),
                    };
                    if until(&lines, &hl) {
                        return (lines, hl);
                    }
                    last = (lines, hl);
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    last
}

/// The built-in help marks inline code as ‹code› (`bemtvi_core::helpdoc`). The
/// picker preview shows it as the help window does: the marks hidden, and a
/// `markup.raw` span over the code, with no grammar needed for it.
#[tokio::test]
async fn the_help_preview_hides_inline_marks_and_styles_the_code() {
    let dir = bemtvi_test_harness::temp_dir("daemon_help_marks");
    let fake = DaemonFs::default();
    fake.set("/virtual/start.txt", "start\n");
    let (rpc, mut incoming) = spawn_with_daemon(fake, "/virtual/start.txt", &dir, "", None).await;

    exec_lua(
        &rpc,
        "btv.picker.open('help', { query = 'linewise-and-charwise' })",
    )
    .await;
    // The spans land a beat after the text (the preview's highlight is debounced).
    let (lines, hl) = poll_preview(&rpc, &mut incoming, |l, hl| {
        l.iter()
            .position(|s| s.contains("`a are charwise"))
            .is_some_and(|row| hl.get(row).is_some_and(|spans| !spans.is_empty()))
    })
    .await;
    assert!(
        lines.iter().all(|s| !s.contains('‹') && !s.contains('›')),
        "no inline marks in the preview: {lines:?}"
    );
    let row = lines
        .iter()
        .position(|s| s.contains("`a are charwise"))
        .unwrap_or_else(|| panic!("`a shown bare: {lines:?}"));
    let col = lines[row][..lines[row].find("`a are").unwrap()]
        .chars()
        .count() as u64;
    let covered = hl.get(row).into_iter().flatten().any(|span| {
        let s = span.as_array().cloned().unwrap_or_default();
        s.len() >= 3
            && s[0].as_u64() == Some(col)
            && s[1].as_u64() == Some(col + 2)
            && s[2].as_str().is_some_and(|g| g.contains("markup.raw"))
    });
    assert!(
        covered,
        "a markup.raw span over `a at column {col}: {:?}",
        hl.get(row)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
