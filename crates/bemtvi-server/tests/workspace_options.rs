//! Per-workspace **option overrides** (`btv.wso`): a sparse overlay above the process-
//! global options that takes precedence over the global value while a workspace is open,
//! and persists in the workspace shada. Black-box, driven through the running server: set
//! an override from Lua, then read the effective value back through `btv.o` (the GoMirror,
//! which carries the *effective* options) and the override through `btv.wso`.

use std::path::Path;

use bemtvi_rpc::{Incoming, Rpc};
use bemtvi_server::{RedbFileStore, ServerInit};
use bemtvi_test_harness::{
    command, drain_to_latest_redraw, exec_lua, feed, message, start_attached, temp_dir,
};
use tokio::sync::mpsc::UnboundedReceiver;

async fn start() -> (Rpc, UnboundedReceiver<Incoming>) {
    start_attached(ServerInit::default(), 80, 24).await
}

/// `btv.o.<name>` — the EFFECTIVE value (global base with the workspace overlay applied),
/// read in its own chunk so the server has drained the previous chunk's ops and re-pushed
/// the mirror.
async fn effective_bool(rpc: &Rpc, name: &str) -> Option<bool> {
    exec_lua(rpc, &format!("return btv.o.{name}"))
        .await
        .as_bool()
}

#[tokio::test]
async fn workspace_override_wins_over_the_global_value() {
    let (rpc, _incoming) = start().await;

    // Global base off; the workspace overlay forces it on. `btv.o` (effective) reads the
    // override, and `btv.wso` reads the override itself.
    exec_lua(&rpc, "btv.o.ignorecase = false").await;
    exec_lua(&rpc, "btv.wso.ignorecase = true").await;
    assert_eq!(effective_bool(&rpc, "ignorecase").await, Some(true));
    assert_eq!(
        exec_lua(&rpc, "return btv.wso.ignorecase").await.as_bool(),
        Some(true),
        "btv.wso reads the override value"
    );

    // The override keeps winning even when the GLOBAL value is set again afterward — it is
    // a live layer, not a one-shot apply (a recompute re-applies the overlay on top).
    exec_lua(&rpc, "btv.o.ignorecase = false").await;
    assert_eq!(
        effective_bool(&rpc, "ignorecase").await,
        Some(true),
        "a later global set does not clobber the workspace override"
    );

    // Clearing the override (`btv.wso.x = nil`) reverts to the global base.
    exec_lua(&rpc, "btv.wso.ignorecase = nil").await;
    assert_eq!(
        effective_bool(&rpc, "ignorecase").await,
        Some(false),
        "clearing the override falls back to the global value"
    );
    assert!(
        exec_lua(&rpc, "return btv.wso.ignorecase").await.is_nil(),
        "a cleared override reads back nil"
    );
}

#[tokio::test]
async fn override_covers_numeric_and_string_globals() {
    let (rpc, _incoming) = start().await;

    // A numeric global (laststatus) and a string global (switchbuf) both take an override.
    exec_lua(&rpc, "btv.o.laststatus = 2").await;
    exec_lua(&rpc, "btv.wso.laststatus = 3").await;
    exec_lua(&rpc, "btv.o.switchbuf = 'usetab'").await;
    exec_lua(&rpc, "btv.wso.switchbuf = 'useopen'").await;
    assert_eq!(
        exec_lua(&rpc, "return btv.o.laststatus").await.as_i64(),
        Some(3)
    );
    assert_eq!(
        exec_lua(&rpc, "return btv.o.switchbuf").await.as_str(),
        Some("useopen")
    );
    assert_eq!(
        exec_lua(&rpc, "return btv.wso.switchbuf").await.as_str(),
        Some("useopen")
    );
}

#[tokio::test]
async fn set_query_echoes_the_effective_overridden_value() {
    // The `:set ic?` ex-query path reads the EFFECTIVE value, so it reflects the workspace
    // override (the override is not just a Lua-surface illusion).
    let (rpc, mut incoming) = start().await;
    exec_lua(&rpc, "btv.o.ignorecase = false").await;
    exec_lua(&rpc, "btv.wso.ignorecase = true").await;
    command(&rpc, "set ignorecase?").await;
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    let frame = drain_to_latest_redraw(&mut incoming, |_| true).expect("a redraw arrived");
    assert_eq!(
        message(&frame),
        "ignorecase",
        "the ex `?` query shows the overridden (on) value, not `noignorecase`"
    );
}

#[tokio::test]
async fn a_non_global_option_is_rejected() {
    // Only global options take a workspace override; `number` is window-local, so the
    // `btv.wso` write raises (the prelude catches it before it reaches the core).
    let (rpc, _incoming) = start().await;
    let err = exec_lua(
        &rpc,
        "local ok, e = pcall(function() btv.wso.number = true end); return e",
    )
    .await;
    assert!(
        err.as_str()
            .unwrap_or_default()
            .contains("not a global option"),
        "expected a 'not a global option' error, got {err:?}"
    );
}

/// A workspace-scoped server persisting into `dir` (the `--workspace` combination: a
/// namespaced shada with session capture on).
fn workspace_init(dir: &Path) -> ServerInit {
    ServerInit {
        shada: Some(Box::new(RedbFileStore::new(dir.to_path_buf()))),
        workspace_session: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn overrides_persist_across_a_workspace_session() {
    let dir = temp_dir("wso_store");

    // Session 1: override two globals, then quit so the exit flush captures the overlay.
    {
        let (rpc, mut incoming) = start_attached(workspace_init(&dir), 80, 25).await;
        exec_lua(&rpc, "btv.wso.ignorecase = true").await;
        exec_lua(&rpc, "btv.wso.laststatus = 3").await;
        feed(&rpc, ":qa<CR>"); // exit flush captures the overlay into the workspace store
                               // Drain until the server winds down (the exit flush wrote the store).
        while incoming.recv().await.is_some() {}
    }

    // Session 2: a fresh server over the same store restores the overlay and applies it, so
    // the effective options reflect the overrides (ignorecase defaults OFF, laststatus 2).
    {
        let (rpc, _incoming) = start_attached(workspace_init(&dir), 80, 25).await;
        assert_eq!(
            effective_bool(&rpc, "ignorecase").await,
            Some(true),
            "the ignorecase override was restored and applied"
        );
        assert_eq!(
            exec_lua(&rpc, "return btv.o.laststatus").await.as_i64(),
            Some(3),
            "the laststatus override was restored"
        );
        // And `btv.wso` reports the restored overrides (from the shada, not set this session).
        assert_eq!(
            exec_lua(&rpc, "return btv.wso.ignorecase").await.as_bool(),
            Some(true)
        );
    }
}

#[tokio::test]
async fn an_enumerated_gui_option_rejects_a_bad_value_as_set_does() {
    // `btv.wso` stored what `:set` refuses: a `'guisize'` share out of range, an unknown
    // `'guiposition'` or `'guimaximize'` mode, which then reached the GUI to be ignored
    // there. Each fails loud (E474, raised where it's written, as `btv.o` does) and
    // leaves the option as it was.
    let (rpc, _incoming) = start().await;
    for (name, bad) in [
        ("guisize", "150%x50%"),
        ("guiposition", "left"),
        ("guimaximize", "yes"),
    ] {
        let err = exec_lua(
            &rpc,
            &format!(
                "local ok, e = pcall(function() btv.wso.{name} = '{bad}' end); return tostring(e)"
            ),
        )
        .await;
        let err = err.as_str().unwrap_or_default();
        assert!(
            err.contains("E474") && err.contains(&format!("{name}={bad}")),
            "`btv.wso.{name} = '{bad}'` must fail loud, got {err:?}"
        );
        rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
        assert_eq!(
            exec_lua(&rpc, &format!("return btv.o.{name}"))
                .await
                .as_str(),
            Some("remember"),
            "the rejected override left {name} alone"
        );
    }
    // A good one is taken, canonical.
    exec_lua(&rpc, "btv.wso.guisize = '60%X70%'").await;
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    assert_eq!(
        exec_lua(&rpc, "return btv.o.guisize").await.as_str(),
        Some("60%x70%")
    );
}

// ----- plugin-defined options (`btv.option.define`) ---------------------------------

const DEFINE_BASE: &str = r#"
    _G.changes = {}
    btv.option.define("tplug.base", {
      type = "string",
      default = "HEAD",
      desc = "the diff base",
      on_change = function(v) table.insert(_G.changes, v) end,
    })"#;

/// The `pcall` error of `chunk` (a statement), or `"ok"` when it did not raise.
async fn lua_error(rpc: &Rpc, chunk: &str) -> String {
    exec_lua(
        rpc,
        &format!("local ok, e = pcall(function() {chunk} end) return ok and 'ok' or tostring(e)"),
    )
    .await
    .as_str()
    .unwrap()
    .to_string()
}

/// Read a value after the next loop turn has run (`on_change` is deferred to it). A fixed
/// number of round trips is not a turn: under load the zero-delay timer fires after
/// them, and an assertion read the value before `on_change` ran. A marker scheduled
/// now runs after every check scheduled before it, so poll for that instead.
async fn after_a_tick(rpc: &Rpc, expr: &str) -> rmpv::Value {
    exec_lua(
        rpc,
        "_G.__turned = false btv.on_next_tick(function() _G.__turned = true end)",
    )
    .await;
    let mut tries = 0;
    while exec_lua(rpc, "return _G.__turned").await.as_bool() != Some(true) {
        tries += 1;
        assert!(tries < 500, "the next loop turn never ran");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    exec_lua(rpc, &format!("return {expr}")).await
}

#[tokio::test]
async fn a_plugin_option_layers_default_global_and_workspace_values() {
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, DEFINE_BASE).await;

    let base = r#"btv.o["tplug.base"]"#;
    assert_eq!(
        exec_lua(&rpc, &format!("return {base}")).await.as_str(),
        Some("HEAD")
    );
    exec_lua(&rpc, &format!(r#"{base} = "main""#)).await;
    assert_eq!(
        exec_lua(&rpc, &format!("return {base}")).await.as_str(),
        Some("main")
    );
    exec_lua(&rpc, r#"btv.wso["tplug.base"] = "origin/main""#).await;
    assert_eq!(
        exec_lua(&rpc, &format!("return {base}")).await.as_str(),
        Some("origin/main"),
        "the workspace override wins over the global value"
    );
    assert_eq!(
        exec_lua(&rpc, r#"return btv.wso["tplug.base"]"#)
            .await
            .as_str(),
        Some("origin/main")
    );
    // The override survives the server's next mirror push (it reached the core).
    assert_eq!(after_a_tick(&rpc, base).await.as_str(), Some("origin/main"));
    // A later global write does not clobber it.
    exec_lua(&rpc, &format!(r#"{base} = "dev""#)).await;
    assert_eq!(
        exec_lua(&rpc, &format!("return {base}")).await.as_str(),
        Some("origin/main")
    );
    exec_lua(&rpc, r#"btv.wso["tplug.base"] = nil"#).await;
    assert_eq!(after_a_tick(&rpc, base).await.as_str(), Some("dev"));
    exec_lua(&rpc, &format!("{base} = nil")).await;
    assert_eq!(
        exec_lua(&rpc, &format!("return {base}")).await.as_str(),
        Some("HEAD"),
        "nil resets the global value to the default"
    );
    // The by-name funnel reads and writes the same option.
    exec_lua(&rpc, r#"btv.option.set("tplug.base", "x")"#).await;
    assert_eq!(
        exec_lua(&rpc, r#"return btv.option.get("tplug.base")"#)
            .await
            .as_str(),
        Some("x")
    );
}

#[tokio::test]
async fn plugin_options_fail_loud_on_bad_names_types_and_redefinition() {
    let (rpc, mut incoming) = start().await;
    exec_lua(&rpc, DEFINE_BASE).await;
    exec_lua(
        &rpc,
        r#"btv.option.define("tplug.depth", { type = "number", default = 3 })"#,
    )
    .await;

    let cases = [
        (r#"btv.o["tplug.base"] = 3"#, "expects a string"),
        (r#"btv.wso["tplug.base"] = true"#, "expects a string"),
        (r#"btv.o["tplug.depth"] = 1.5"#, "expects an integer"),
        (r#"local _ = btv.o["tplug.nope"]"#, "not a defined option"),
        (r#"btv.wso["tplug.nope"] = "x""#, "not a defined option"),
        (r#"btv.option.get("tplug.nope")"#, "not a defined option"),
        (
            r#"btv.option.define("nodot", { type = "string", default = "" })"#,
            "<namespace>.<option>",
        ),
        (
            r#"btv.option.define("tplug.x", { type = "table", default = {} })"#,
            "type must be",
        ),
        (
            r#"btv.option.define("tplug.x", { type = "string", default = 1 })"#,
            "default of",
        ),
        (
            r#"btv.option.define("tplug.base", { type = "number", default = 1 })"#,
            "already defined as a string",
        ),
    ];
    for (chunk, want) in cases {
        let err = lua_error(&rpc, chunk).await;
        assert!(
            err.contains(want),
            "{chunk}: expected {want:?}, got {err:?}"
        );
    }
    // The failed writes changed nothing.
    assert_eq!(
        exec_lua(&rpc, r#"return btv.o["tplug.base"]"#)
            .await
            .as_str(),
        Some("HEAD")
    );
    // Redefining with the same type (a second `setup()`) keeps the value.
    exec_lua(&rpc, r#"btv.o["tplug.base"] = "kept""#).await;
    exec_lua(&rpc, DEFINE_BASE).await;
    assert_eq!(
        exec_lua(&rpc, r#"return btv.o["tplug.base"]"#)
            .await
            .as_str(),
        Some("kept")
    );
    // `:set` stays strict: plugin options are a Lua surface.
    command(&rpc, "set tplug.base=y").await;
    rpc.request("nvim_get_mode", vec![]).await.expect("barrier");
    let frame = drain_to_latest_redraw(&mut incoming, |_| true).expect("a redraw arrived");
    assert!(
        message(&frame).contains("E518"),
        "`:set` refuses a plugin option; got {:?}",
        message(&frame)
    );
    assert_eq!(
        exec_lua(&rpc, r#"return btv.o["tplug.base"]"#)
            .await
            .as_str(),
        Some("kept")
    );
}

/// `on_change` runs on a later turn, once per real change of the effective value: a burst
/// of writes coalesces into one call with the final value, a write that lands back on the
/// value it last saw calls nothing, and an override counts like a global write.
#[tokio::test]
async fn on_change_fires_once_per_real_change() {
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, DEFINE_BASE).await;
    let changes = "table.concat(_G.changes, ',')";

    exec_lua(
        &rpc,
        r#"btv.o["tplug.base"] = "a"; btv.o["tplug.base"] = "b"
           _G.sync = #_G.changes"#,
    )
    .await;
    assert_eq!(
        exec_lua(&rpc, "return _G.sync").await.as_i64(),
        Some(0),
        "deferred, never inside the writing chunk"
    );
    assert_eq!(after_a_tick(&rpc, changes).await.as_str(), Some("b"));

    exec_lua(
        &rpc,
        r#"btv.o["tplug.base"] = "c"; btv.o["tplug.base"] = "b""#,
    )
    .await;
    assert_eq!(
        after_a_tick(&rpc, changes).await.as_str(),
        Some("b"),
        "back to the value it last saw: no call"
    );

    exec_lua(&rpc, r#"btv.wso["tplug.base"] = "origin/main""#).await;
    assert_eq!(
        after_a_tick(&rpc, changes).await.as_str(),
        Some("b,origin/main")
    );
    // A global write under the override does not move the effective value.
    exec_lua(&rpc, r#"btv.o["tplug.base"] = "z""#).await;
    assert_eq!(
        after_a_tick(&rpc, changes).await.as_str(),
        Some("b,origin/main")
    );
    exec_lua(&rpc, r#"btv.wso["tplug.base"] = nil"#).await;
    assert_eq!(
        after_a_tick(&rpc, changes).await.as_str(),
        Some("b,origin/main,z")
    );
}

/// A plugin option's workspace override persists in the workspace shada like a core
/// option's, and the next session's plugin sees it, whichever side of the restore its
/// `define` ran on: an `on_change` that fired was handed the restored value.
#[tokio::test]
async fn a_plugin_option_override_persists_across_a_workspace_session() {
    let dir = temp_dir("wso_plugin_store");
    let config = temp_dir("wso_plugin_config");
    std::fs::write(config.join("init.lua"), DEFINE_BASE).unwrap();
    let init = || ServerInit {
        config_dir: Some(config.clone()),
        ..workspace_init(&dir)
    };

    {
        let (rpc, mut incoming) = start_attached(init(), 80, 25).await;
        exec_lua(&rpc, r#"btv.wso["tplug.base"] = "origin/main""#).await;
        feed(&rpc, ":qa<CR>");
        while incoming.recv().await.is_some() {}
    }
    {
        let (rpc, _incoming) = start_attached(init(), 80, 25).await;
        assert_eq!(
            after_a_tick(&rpc, r#"btv.o["tplug.base"]"#).await.as_str(),
            Some("origin/main"),
            "the override was restored"
        );
        assert_eq!(
            exec_lua(&rpc, r#"return btv.wso["tplug.base"]"#)
                .await
                .as_str(),
            Some("origin/main")
        );
        let seen = exec_lua(&rpc, "return table.concat(_G.changes, ',')").await;
        let seen = seen.as_str().unwrap();
        assert!(
            seen.is_empty() || seen == "origin/main",
            "on_change saw only the restored value; got {seen:?}"
        );
    }
}

/// An idle editor schedules nothing for a plugin option. The workspace mirror is pushed
/// every frame; a check scheduled per push is a zero-delay timer that wakes the loop for
/// the next frame, which pushes again: a busy loop that never settles.
#[tokio::test]
async fn an_idle_plugin_option_schedules_nothing_per_frame() {
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, DEFINE_BASE).await;
    exec_lua(&rpc, r#"btv.wso["tplug.base"] = "origin/main""#).await;
    after_a_tick(&rpc, "1").await;
    exec_lua(
        &rpc,
        r#"_G.ticks = 0
           local orig = btv.on_next_tick
           btv.on_next_tick = function(f) _G.ticks = _G.ticks + 1 return orig(f) end"#,
    )
    .await;
    for _ in 0..5 {
        feed(&rpc, "<Esc>");
        exec_lua(&rpc, "return 1").await;
    }
    assert_eq!(
        exec_lua(&rpc, "return _G.ticks").await.as_i64(),
        Some(0),
        "frames with an unchanged overlay must not schedule option checks"
    );
}

/// A restored override the option's type does not take (a session that defined it
/// differently, a hand edit) is dropped wherever the restore lands relative to `define`:
/// `init.lua` defines before the first mirror push, so the define-time check alone never
/// sees it, and the plugin was handed a string for its `number` option.
#[tokio::test]
async fn a_restored_override_of_the_wrong_type_is_dropped_when_define_runs_first() {
    let dir = temp_dir("wso_plugin_wrongtype_store");
    let config1 = temp_dir("wso_plugin_wrongtype_config1");
    let config2 = temp_dir("wso_plugin_wrongtype_config2");
    std::fs::write(
        config1.join("init.lua"),
        r#"btv.option.define("tplug.depth", { type = "string", default = "x" })"#,
    )
    .unwrap();
    std::fs::write(
        config2.join("init.lua"),
        r#"_G.changes = {}
           btv.option.define("tplug.depth", {
             type = "number",
             default = 3,
             on_change = function(v) table.insert(_G.changes, type(v)) end,
           })"#,
    )
    .unwrap();

    {
        let init = ServerInit {
            config_dir: Some(config1.clone()),
            ..workspace_init(&dir)
        };
        let (rpc, mut incoming) = start_attached(init, 80, 25).await;
        exec_lua(&rpc, r#"btv.wso["tplug.depth"] = "deep""#).await;
        feed(&rpc, ":qa<CR>");
        while incoming.recv().await.is_some() {}
    }
    {
        let init = ServerInit {
            config_dir: Some(config2.clone()),
            ..workspace_init(&dir)
        };
        let (rpc, _incoming) = start_attached(init, 80, 25).await;
        assert_eq!(
            after_a_tick(&rpc, r#"btv.o["tplug.depth"]"#).await.as_i64(),
            Some(3),
            "the string override never reaches the number option"
        );
        assert_eq!(
            exec_lua(&rpc, r#"return btv.wso["tplug.depth"] == nil"#)
                .await
                .as_bool(),
            Some(true),
            "the bad override is cleared"
        );
        assert_eq!(
            exec_lua(&rpc, "return table.concat(_G.changes, ',')")
                .await
                .as_str(),
            Some(""),
            "on_change was never handed the string"
        );
    }
}

/// An override left behind by a plugin that is no longer installed (or an option since
/// renamed) can be cleared: clearing is always safe, so it must not need the option to be
/// defined. Before, `btv.wso[name] = nil` refused the undefined name and the override sat
/// in the overlay, persisted and mirrored, with no way to remove it.
#[tokio::test]
async fn a_stale_plugin_override_of_an_undefined_option_can_be_cleared() {
    let dir = temp_dir("wso_plugin_stale_store");
    let config = temp_dir("wso_plugin_stale_config");
    std::fs::write(
        config.join("init.lua"),
        r#"btv.option.define("gone.base", { type = "string", default = "HEAD" })"#,
    )
    .unwrap();
    {
        let init = ServerInit {
            config_dir: Some(config.clone()),
            ..workspace_init(&dir)
        };
        let (rpc, mut incoming) = start_attached(init, 80, 25).await;
        exec_lua(&rpc, r#"btv.wso["gone.base"] = "main""#).await;
        feed(&rpc, ":qa<CR>");
        while incoming.recv().await.is_some() {}
    }
    {
        // The plugin is gone: nothing defines `gone.base` any more.
        let (rpc, mut incoming) = start_attached(workspace_init(&dir), 80, 25).await;
        assert_eq!(
            after_a_tick(&rpc, r#"btv._wso_mirror["gone.base"]"#)
                .await
                .as_str(),
            Some("main"),
            "the stale override was restored"
        );
        assert_eq!(
            lua_error(&rpc, r#"btv.wso["gone.base"] = nil"#).await,
            "ok",
            "clearing an undefined option's override is allowed"
        );
        assert_eq!(
            after_a_tick(&rpc, r#"btv._wso_mirror["gone.base"] == nil"#)
                .await
                .as_bool(),
            Some(true),
            "the core dropped it (the next push no longer carries it)"
        );
        // Setting one is still refused: only the clear is unconditional.
        assert!(lua_error(&rpc, r#"btv.wso["gone.base"] = "x""#)
            .await
            .contains("not a defined option"));
        feed(&rpc, ":qa<CR>");
        while incoming.recv().await.is_some() {}
    }
    {
        let (rpc, _incoming) = start_attached(workspace_init(&dir), 80, 25).await;
        assert_eq!(
            after_a_tick(&rpc, r#"btv._wso_mirror["gone.base"] == nil"#)
                .await
                .as_bool(),
            Some(true),
            "the cleared override stays gone"
        );
    }
}

/// The workspace mirror is pushed only when the overlay may have moved, not every frame
/// (the overlay can carry plugin values of any size), and a write the core refused is
/// still corrected: Lua writes the mirror optimistically, so the push after a refused op
/// is what puts it back.
#[tokio::test]
async fn the_workspace_mirror_is_pushed_on_change_and_corrected_after_a_refusal() {
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, r#"btv.wso["ignorecase"] = true"#).await;
    after_a_tick(&rpc, "1").await;
    exec_lua(
        &rpc,
        r#"_G.pushes = 0
           local orig = btv._set_wso_mirror
           btv._set_wso_mirror = function(t) _G.pushes = _G.pushes + 1 return orig(t) end"#,
    )
    .await;
    for _ in 0..5 {
        feed(&rpc, "<Esc>");
        exec_lua(&rpc, "return 1").await;
    }
    assert_eq!(
        exec_lua(&rpc, "return _G.pushes").await.as_i64(),
        Some(0),
        "idle frames re-push an unchanged overlay"
    );
    // A value of the wrong kind: Lua writes it through, the core refuses it.
    exec_lua(&rpc, r#"btv.wso.ignorecase = "yes""#).await;
    assert_eq!(
        after_a_tick(&rpc, "btv.wso.ignorecase").await.as_bool(),
        Some(true),
        "the refused write is corrected back to the core's override"
    );
    // A value no option takes fails loud instead of being written through and dropped.
    assert!(
        lua_error(&rpc, "btv.wso.ignorecase = {}")
            .await
            .contains("table"),
        "a table override fails loud"
    );
    assert_eq!(
        after_a_tick(&rpc, "btv.wso.ignorecase").await.as_bool(),
        Some(true)
    );
}

/// `btv.option.get/set` on a plugin option: no `opts` (or `scope = "global"`) is the
/// global value, `get` without a scope the effective one, and an option with no local
/// tier refuses `scope = "local"`, `buf` and `win` instead of ignoring them. `btv.go`
/// reads and writes the same global tier rather than storing the name as unknown.
#[tokio::test]
async fn option_get_set_scopes_on_a_plugin_option() {
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, DEFINE_BASE).await;
    exec_lua(&rpc, r#"btv.o["tplug.base"] = "main""#).await;
    exec_lua(&rpc, r#"btv.wso["tplug.base"] = "origin/main""#).await;
    let get = |opts: &str| format!(r#"btv.option.get("tplug.base", {opts})"#);
    assert_eq!(
        exec_lua(&rpc, &format!("return {}", get("{}")))
            .await
            .as_str(),
        Some("origin/main")
    );
    assert_eq!(
        exec_lua(&rpc, &format!("return {}", get(r#"{ scope = "global" }"#)))
            .await
            .as_str(),
        Some("main"),
        "scope = global is the global value, not the effective one"
    );
    assert_eq!(
        exec_lua(&rpc, r#"return btv.go["tplug.base"]"#)
            .await
            .as_str(),
        Some("main")
    );
    exec_lua(&rpc, r#"btv.go["tplug.base"] = "dev""#).await;
    assert_eq!(
        exec_lua(
            &rpc,
            r#"return btv.option.get("tplug.base", { scope = "global" })"#
        )
        .await
        .as_str(),
        Some("dev"),
        "btv.go writes the global value"
    );
    exec_lua(
        &rpc,
        r#"btv.option.set("tplug.base", "rel", { scope = "global" })"#,
    )
    .await;
    assert_eq!(
        exec_lua(&rpc, r#"return btv.go["tplug.base"]"#)
            .await
            .as_str(),
        Some("rel")
    );
    for chunk in [
        r#"btv.option.get("tplug.base", { buf = 0 })"#,
        r#"btv.option.set("tplug.base", "x", { win = 0 })"#,
        r#"btv.option.get("tplug.base", { scope = "bogus" })"#,
    ] {
        let err = lua_error(&rpc, chunk).await;
        assert_ne!(err, "ok", "{chunk} must fail loud");
    }
    assert!(lua_error(&rpc, r#"local _ = btv.go["tplug.nope"]"#)
        .await
        .contains("not a defined option"));
    assert_eq!(
        exec_lua(&rpc, r#"return btv.go["tplug.base"]"#)
            .await
            .as_str(),
        Some("rel"),
        "the refused writes changed nothing"
    );
    // A plugin option is a global option, and a global option has one value: a local
    // scope reaches it, as `:setlocal` and `btv.opt_local` do (vim sets the global
    // value of a global option from `:setlocal`).
    exec_lua(
        &rpc,
        r#"btv.option.set("tplug.base", "loc", { scope = "local" })"#,
    )
    .await;
    assert_eq!(
        exec_lua(&rpc, r#"return btv.go["tplug.base"]"#)
            .await
            .as_str(),
        Some("loc"),
        "scope = local writes the global value"
    );
    exec_lua(&rpc, r#"btv.opt_local["tplug.base"] = "optloc""#).await;
    assert_eq!(
        exec_lua(&rpc, r#"return btv.go["tplug.base"]"#)
            .await
            .as_str(),
        Some("optloc"),
        "btv.opt_local writes the same global value"
    );
    // A local-scope read gives what `btv.o` gives: the value in effect (here the
    // workspace override set above).
    assert_eq!(
        exec_lua(
            &rpc,
            r#"return btv.option.get("tplug.base", { scope = "local" }) == btv.o["tplug.base"]"#
        )
        .await
        .as_bool(),
        Some(true)
    );
}

/// A second `define` (a plugin's `setup()` running again) neither swallows a write made
/// just before it nor moves the value silently: `on_change` hears both.
#[tokio::test]
async fn a_redefine_keeps_on_change_informed() {
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, DEFINE_BASE).await;
    exec_lua(
        &rpc,
        &format!(r#"btv.o["tplug.base"] = "a"; {DEFINE_BASE}"#),
    )
    .await;
    assert_eq!(
        after_a_tick(&rpc, "table.concat(_G.changes, ',')")
            .await
            .as_str(),
        Some("a"),
        "the write before the redefine still reaches on_change"
    );
    exec_lua(&rpc, r#"btv.o["tplug.base"] = nil"#).await;
    after_a_tick(&rpc, "1").await;
    exec_lua(
        &rpc,
        r#"_G.changes = {}
           btv.option.define("tplug.base", {
             type = "string",
             default = "main",
             on_change = function(v) table.insert(_G.changes, v) end,
           })"#,
    )
    .await;
    assert_eq!(
        after_a_tick(&rpc, "table.concat(_G.changes, ',')")
            .await
            .as_str(),
        Some("main"),
        "a new default that moves the effective value reaches on_change"
    );
}

/// A write that leaves the effective value where `define` found it calls no `on_change`:
/// the first `define` starts it at the value in effect, the default, not at nothing.
#[tokio::test]
async fn writing_the_default_after_a_first_define_calls_no_on_change() {
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, DEFINE_BASE).await;
    exec_lua(&rpc, r#"btv.o["tplug.base"] = "HEAD""#).await;
    assert_eq!(
        after_a_tick(&rpc, "table.concat(_G.changes, ',')")
            .await
            .as_str(),
        Some(""),
        "the effective value never moved"
    );
}

/// Dropping a mistyped restored override runs no plugin code inside the server's mirror
/// push: the warning goes out on a later turn. A `btv.notify` a user replaced (a
/// notification plugin) that raised there aborted the push half-done, leaving the
/// string in the mirror, where the number option handed it out.
#[tokio::test]
async fn a_dropped_override_warns_outside_the_mirror_push() {
    let dir = temp_dir("wso_plugin_notify_store");
    let config1 = temp_dir("wso_plugin_notify_config1");
    let config2 = temp_dir("wso_plugin_notify_config2");
    std::fs::write(
        config1.join("init.lua"),
        r#"btv.option.define("tplug.depth", { type = "string", default = "x" })"#,
    )
    .unwrap();
    std::fs::write(
        config2.join("init.lua"),
        r#"_G.warned = {}
           btv.notify = function(msg)
             table.insert(_G.warned, msg)
             error("a notifier that raises")
           end
           btv.option.define("tplug.depth", { type = "number", default = 3 })"#,
    )
    .unwrap();
    {
        let init = ServerInit {
            config_dir: Some(config1.clone()),
            ..workspace_init(&dir)
        };
        let (rpc, mut incoming) = start_attached(init, 80, 25).await;
        exec_lua(&rpc, r#"btv.wso["tplug.depth"] = "deep""#).await;
        feed(&rpc, ":qa<CR>");
        while incoming.recv().await.is_some() {}
    }
    let init = ServerInit {
        config_dir: Some(config2.clone()),
        ..workspace_init(&dir)
    };
    let (rpc, _incoming) = start_attached(init, 80, 25).await;
    assert_eq!(
        after_a_tick(&rpc, r#"btv.o["tplug.depth"]"#).await.as_i64(),
        Some(3),
        "the string override never reaches the number option"
    );
    assert_eq!(
        exec_lua(&rpc, "return #_G.warned").await.as_i64(),
        Some(1),
        "warned once"
    );
}

/// A plugin option has no buffer or window value, so `btv.bo` / `btv.wo` refuse a dotted
/// name, defined or not, instead of storing it in their per-buffer catch-all where
/// nothing reads it (the write "worked" and the option never moved).
#[tokio::test]
async fn bo_and_wo_refuse_a_plugin_option() {
    let (rpc, _incoming) = start().await;
    exec_lua(&rpc, DEFINE_BASE).await;
    for chunk in [
        r#"btv.bo["tplug.base"] = "x""#,
        r#"btv.bo[0]["tplug.base"] = "x""#,
        r#"return btv.bo["tplug.base"]"#,
        r#"btv.wo["tplug.base"] = "x""#,
        r#"return btv.wo[0]["tplug.base"]"#,
        r#"btv.bo["nobody.defined"] = 1"#,
    ] {
        let e = lua_error(&rpc, chunk).await;
        assert!(
            e.contains("is a plugin option"),
            "{chunk} must fail loud; got {e:?}"
        );
    }
    assert_eq!(
        exec_lua(&rpc, r#"return btv.o["tplug.base"]"#)
            .await
            .as_str(),
        Some("HEAD")
    );
}
