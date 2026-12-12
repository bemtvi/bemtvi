//! `bemtvi --test-plugin [dir]` — the headless runner for a plugin's Lua test suite.
//!
//! It boots an embedded server on its own thread (the same `run_server` the editor
//! uses) and drives it as an RPC client over an in-process duplex — exactly the
//! Rust black-box harness pattern, but pointed at a plugin repo and orchestrating a
//! *Lua* framework (`btv.test`, see `crates/bemtvi-lua/src/prelude/test.lua`).
//!
//! Flow: discover `<dir>/test/**/*_spec.lua`, source each over `nvim_exec_lua` so it
//! registers `btv.test.describe/it` cases, kick `btv.test._run()` (asynchronous — the
//! cases await ticks), poll `btv.test` for the results, print a report, and exit
//! `0`/`1` for CI. The plugin under test is the sole runtimepath entry, so its
//! `require("<name>")` resolves; config (no user `init.lua`), clipboard, and shada
//! are all hermetic.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use bemtvi_rpc::{connect, Incoming, Rpc};
use bemtvi_server::{run as run_server, ClipboardProvider, ServerInit};
use rmpv::Value;
use tokio::sync::mpsc::UnboundedReceiver;

/// How long ONE test may run before the suite is declared hung, unless
/// `BEMTVI_TEST_TIMEOUT` (whole seconds) says otherwise. A test settles in a handful of
/// ticks, so this only trips on a genuinely stuck `wait_for` / infinite await. The cap
/// is per test, not per suite: a suite's wall time grows with its specs (and with the
/// machine's load), so a whole-suite cap fails a healthy suite once it grows. Every
/// test being bounded bounds the suite too.
const DEFAULT_TEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The environment variable that overrides [`DEFAULT_TEST_TIMEOUT`].
pub const TEST_TIMEOUT_ENV: &str = "BEMTVI_TEST_TIMEOUT";

/// The per-test cap: `BEMTVI_TEST_TIMEOUT` (a positive whole number of seconds) when
/// set, else the default. A value that isn't one fails loud rather than quietly
/// running under a cap the caller didn't ask for.
fn test_timeout() -> Result<Duration> {
    match std::env::var(TEST_TIMEOUT_ENV) {
        Err(std::env::VarError::NotPresent) => Ok(DEFAULT_TEST_TIMEOUT),
        Ok(v) if v.trim().is_empty() => Ok(DEFAULT_TEST_TIMEOUT),
        Ok(v) => match v.trim().parse::<u64>() {
            Ok(secs) if secs > 0 => Ok(Duration::from_secs(secs)),
            _ => Err(anyhow!(
                "{TEST_TIMEOUT_ENV}={v:?}: expected a positive whole number of seconds"
            )),
        },
        Err(e) => Err(anyhow!("{TEST_TIMEOUT_ENV}: {e}")),
    }
}

/// Entry point for the `--test-plugin` role. `dir` is the plugin repo root (defaults
/// to the cwd at the call site). Returns `Ok(true)` when every test passed.
pub fn run_test_plugin(dir: PathBuf) -> Result<bool> {
    let dir = bemtvi_core::host::canonicalize(&dir).unwrap_or(dir);
    let test_dir = dir.join("test");
    let mut files = Vec::new();
    discover(&test_dir, &mut files)
        .with_context(|| format!("scanning {} for *_spec.lua", test_dir.display()))?;
    files.sort();
    if files.is_empty() {
        eprintln!(
            "bemtvi --test-plugin: no *_spec.lua files under {}",
            test_dir.display()
        );
        return Ok(false);
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .context("building the test runner runtime")?;
    runtime.block_on(run(dir, files))
}

/// Recursively collect `*_spec.lua` files under `dir` (missing dir = no files).
///
/// `is_dir()` follows symlinks, so a symlink cycle under `test/` (e.g. a stray
/// `test/loop -> .`) would recurse forever and abort the runner with a stack
/// overflow. Each directory is descended at most once, keyed by its canonical
/// path — a cycle stops at the first repeat, and a tree reachable through two
/// symlinks is scanned once instead of twice.
fn discover(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let mut visited = std::collections::HashSet::new();
    if let Ok(canon) = std::fs::canonicalize(dir) {
        visited.insert(canon);
    }
    discover_inner(dir, out, &mut visited)
}

fn discover_inner(
    dir: &Path,
    out: &mut Vec<PathBuf>,
    visited: &mut std::collections::HashSet<PathBuf>,
) -> Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if visited.insert(canon) {
                discover_inner(&path, out, visited)?;
            }
        } else if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("_spec.lua"))
        {
            out.push(path);
        }
    }
    Ok(())
}

/// Spawn the embedded server (its own thread + runtime) wired to a client over an
/// in-process duplex — the harness `spawn`, inlined so the binary needs no test dep.
fn spawn_server(plugin_dir: PathBuf) -> (Rpc, UnboundedReceiver<Incoming>) {
    let (server_end, client_end) = tokio::io::duplex(1 << 16);
    std::thread::spawn(move || {
        let init = ServerInit {
            file: None,
            // Hermetic: no user init.lua, the plugin is the only runtimepath entry
            // (so `require("<plugin>")` resolves), no persistence, no host clipboard.
            config_dir: None,
            shada: None,
            global_shada: None,
            remote_shada: None,
            workspace_session: false,
            restore_session: false,
            session_save_layout: false,
            shada_namespace: None,
            workspace_dir: None,
            workspace_cwd: false,
            runtimepath: vec![plugin_dir],
            clipboard: ClipboardProvider::Disabled,
            mouse_clock: None,
            mono_clock: None,
            message_timeout_ms: None,
            host_fs: None,
            host_proc: None,
            host_fs_async: None,
            lsp_transport: None,
            host_term: None,
            fs_jobs: None,
            fs_watch: None,
            http_jobs: None,
            git_jobs: None,
            // Hermetic: no system-plugin tier (the plugin under test is the only rtp entry).
            system_plugins: Vec::new(),
            // Hermetic: never offer the built-in recommended set / first-run welcome,
            // and leave command-line completion off (a plugin's own setup{} can opt in).
            offer_default_recommended: false,
            // Hermetic: private plugin-manager dirs (`btv._install_test` also moves them
            // into the run's own temp dir).
            user_plugin_dirs: false,
            // The file-type offer is the GUI's (`bemtvi-gui` is the program Explorer opens).
            offer_file_associations: false,
            cmdline_complete_default: false,
            show_intro: false,
            // The plugin-test runner reads `print` through the message mirror, not stdout.
            lua_stdio: false,
            // Hermetic: no remote, so no tree-sitter parsers to mirror.
            ts_autoinstall: Vec::new(),
            // No daemon: seed the cwd from the local process.
            remote_cwd: None,
            // No daemon: a leading `~` expands against the local process's `$HOME`.
            remote_home: None,
            // No daemon: paths follow the local `std::path` rules.
            remote_path_style: None,
            // The plugin-test runner is not an interactive client — no virtual commands.
            client_init_lua: None,
            // No daemon link in the plugin-test runner.
            daemon_link: None,
            // No app embeds the plugin-test runner.
            host: None,
            disabled_commands: Vec::new(),
            startup_user_commands_only: false,
            single_file: false,
            disable_plugin_manager: false,
            disable_lsp: false,
            disabled_pickers: Vec::new(),
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .expect("test server runtime");
        if let Err(e) = runtime.block_on(run_server(server_end, init)) {
            eprintln!("bemtvi --test-plugin: embedded server failed: {e:#}");
        }
    });
    let (reader, writer) = tokio::io::split(client_end);
    connect(reader, writer)
}

/// Drive the suite to completion and print the report. `incoming` is drained (not
/// read for content) so the connection's reader task stays alive — dropping it
/// closes the wire — without buffering the redraw notifications the attached UI
/// makes the server push on every tick. A spec can feed thousands of keys (each
/// tick projects a full view map); undrained, those pile up in the unbounded
/// channel for the whole suite instead of being dropped as they arrive.
async fn run(dir: PathBuf, files: Vec<PathBuf>) -> Result<bool> {
    let timeout = test_timeout()?;
    let (rpc, mut incoming) = spawn_server(dir.clone());
    tokio::spawn(async move { while incoming.recv().await.is_some() {} });

    // Attach a UI so the server projects redraws (the `btv._ui` mirror a test's
    // `t:float()` / `t:message()` read from is populated on redraw).
    //
    // Declared with the kitty keyboard protocol on, because this client genuinely has
    // it: a spec's `t:feed` hands the server key NOTATION, so `<C-h>` and `<BS>` arrive
    // as the distinct keys they were typed as — no terminal is in the way to fold them.
    // That also makes `btv.ui.caps().keyboard_protocol` true, so a plugin that installs a
    // `<C-h>`/`<C-i>`/`<C-m>`/`<C-[>` mapping only on a capable client is testable here.
    rpc.request(
        "btv_ui_attach",
        vec![
            Value::from(80u64),
            Value::from(24u64),
            Value::Map(vec![(
                Value::from("keyboard_protocol"),
                Value::Boolean(true),
            )]),
        ],
    )
    .await
    .map_err(|e| anyhow!("attaching the test UI: {e}"))?;

    // Turn on plugin-test mode: installs the `btv.test` framework into Lua and starts
    // the `btv._ui` redraw mirror. Without this the API is absent — the gate that keeps
    // it out of normal editor sessions.
    rpc.request("btv_enable_test_mode", vec![])
        .await
        .map_err(|e| anyhow!("enabling test mode: {e}"))?;

    exec_lua(&rpc, "btv.test.reset()").await?;

    // Source each spec; a load error (syntax / top-level throw) is fatal for that
    // file but we report it and keep the others, so one bad spec doesn't blank the run.
    let mut load_errors = Vec::new();
    for file in &files {
        let code =
            std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
        if let Err(e) = source_spec(&rpc, file, &code).await {
            load_errors.push((file.clone(), e.to_string()));
        }
    }

    exec_lua(&rpc, "btv.test._run()").await?;

    // Poll for completion. Each request advances a server tick; the suite's awaited
    // ticks also fire autonomously on the server's timer loop between polls. The hang
    // cap restarts whenever the test in progress (`btv.test._current.seq`) moves on.
    let mut current: Option<i64> = None;
    let mut started = Instant::now();
    let results = loop {
        let state = exec_lua(
            &rpc,
            "return { btv.test._done == true, (btv.test._current or {}).seq or -1 }",
        )
        .await?;
        let (done, seq) = match &state {
            Value::Array(a) => (
                matches!(a.first(), Some(Value::Boolean(true))),
                a.get(1).and_then(Value::as_i64).unwrap_or(-1),
            ),
            _ => (false, -1),
        };
        if done {
            break exec_lua(&rpc, "return btv.test._results").await?;
        }
        if current != Some(seq) {
            current = Some(seq);
            started = Instant::now();
        } else if started.elapsed() > timeout {
            return report_hang(&rpc, timeout, &load_errors).await;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };

    Ok(report(&results, &load_errors))
}

/// The suite hung: report the tests that finished, then the one in progress as an
/// error naming it, and fail the run.
async fn report_hang(
    rpc: &Rpc,
    timeout: Duration,
    load_errors: &[(PathBuf, String)],
) -> Result<bool> {
    let partial = exec_lua(rpc, "return btv.test._partial or {}").await?;
    let stuck = exec_lua(rpc, "return btv.test._current").await?;
    let mut items = match partial {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    let stuck = parse_case(&stuck);
    let (path, name) = match &stuck {
        Some(c) => (c.path.clone(), c.name.clone()),
        None => (Vec::new(), "<test runner>".to_string()),
    };
    let full = path
        .iter()
        .chain(std::iter::once(&name))
        .cloned()
        .collect::<Vec<_>>()
        .join(" › ");
    let message = format!(
        "{full} did not finish within {}s (a stuck wait_for / await?); \
         set {TEST_TIMEOUT_ENV} to raise the per-test cap",
        timeout.as_secs()
    );
    eprintln!("bemtvi --test-plugin: {message}");
    items.push(Value::Map(vec![
        (
            Value::from("path"),
            Value::Array(path.into_iter().map(Value::from).collect()),
        ),
        (Value::from("name"), Value::from(name)),
        (Value::from("status"), Value::from("error")),
        (Value::from("message"), Value::from(message)),
        (
            Value::from("ms"),
            Value::from(timeout.as_millis().min(i64::MAX as u128) as i64),
        ),
    ]));
    report(&Value::Array(items), load_errors);
    Ok(false)
}

/// `nvim_exec_lua(code)` returning its value; `Err` on a transport failure **or** on a
/// Lua failure in `code`, which the server answers with an `E5108` error.
async fn exec_lua(rpc: &Rpc, code: &str) -> Result<Value> {
    rpc.request(
        "nvim_exec_lua",
        vec![Value::from(code), Value::Array(vec![])],
    )
    .await
    .map_err(|e| anyhow!("nvim_exec_lua failed: {e}"))
}

/// Source one spec file, surfacing a load error (syntax) or a top-level throw as an
/// `Err` with the Lua message. The spec is compiled and run *inside* a wrapper chunk —
/// `load` + `pcall` — for the chunk **name**: named after the file, so line numbers in
/// the message point at the real spec rather than at the wrapper. (The `pcall` is belt
/// and braces now that `nvim_exec_lua` carries a Lua failure over the wire; it returns
/// the error text as a value, which this reports the same way.)
async fn source_spec(rpc: &Rpc, file: &Path, code: &str) -> Result<()> {
    let chunk = format!(
        "local __f, __e = load({src}, {name})\n\
         if not __f then return tostring(__e) end\n\
         local __ok, __err = pcall(__f)\n\
         if not __ok then return tostring(__err) end\n\
         return true",
        src = crate::lua_quote(code),
        name = crate::lua_quote(&format!("@{}", file.display())),
    );
    match exec_lua(rpc, &chunk).await? {
        Value::Boolean(true) => Ok(()),
        Value::String(err) => Err(anyhow!("{}", err.as_str().unwrap_or("Lua load error"))),
        other => Err(anyhow!(
            "sourcing the spec failed unexpectedly (got {other})"
        )),
    }
}

// ----- reporting -------------------------------------------------------------

struct Case {
    path: Vec<String>,
    name: String,
    status: String,
    message: Option<String>,
    ms: i64,
}

/// Parse the msgpack results array into [`Case`]s.
fn parse(results: &Value) -> Vec<Case> {
    let Value::Array(items) = results else {
        return Vec::new();
    };
    items.iter().filter_map(parse_case).collect()
}

fn parse_case(item: &Value) -> Option<Case> {
    let map = item.as_map()?;
    let get = |key: &str| {
        map.iter()
            .find(|(k, _)| k.as_str() == Some(key))
            .map(|(_, v)| v)
    };
    let path = match get("path") {
        Some(Value::Array(p)) => p
            .iter()
            .filter_map(|s| s.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    };
    Some(Case {
        path,
        name: get("name")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_string(),
        status: get("status")
            .and_then(Value::as_str)
            .unwrap_or("error")
            .to_string(),
        message: get("message").and_then(Value::as_str).map(str::to_string),
        ms: get("ms").and_then(Value::as_i64).unwrap_or(0),
    })
}

/// Print the grouped report and return whether everything passed.
fn report(results: &Value, load_errors: &[(PathBuf, String)]) -> bool {
    let cases = parse(results);
    let mut passed = 0;
    let mut failed = 0;
    let mut skipped = 0;

    println!();
    let mut last_group = String::new();
    for case in &cases {
        let group = case.path.join(" › ");
        if group != last_group {
            println!("{group}");
            last_group = group;
        }
        match case.status.as_str() {
            "pass" => {
                passed += 1;
                println!("  \x1b[32m✓\x1b[0m {} ({}ms)", case.name, case.ms);
            }
            // A skip is neither a pass nor a failure: shown with its reason, counted
            // apart, and it leaves the exit status alone.
            "skip" => {
                skipped += 1;
                let reason = case.message.as_deref().unwrap_or("no reason given");
                println!("  \x1b[33m○\x1b[0m {} (skipped: {reason})", case.name);
            }
            _ => {
                failed += 1;
                println!("  \x1b[31m✗\x1b[0m {} ({}ms)", case.name, case.ms);
                if let Some(msg) = &case.message {
                    for line in msg.lines() {
                        println!("      \x1b[31m{line}\x1b[0m");
                    }
                }
            }
        }
    }

    for (file, err) in load_errors {
        failed += 1;
        println!("\x1b[31m✗ failed to load {}\x1b[0m", file.display());
        for line in err.lines() {
            println!("      \x1b[31m{line}\x1b[0m");
        }
    }

    println!();
    let mut summary = format!("{passed} passed, {failed} failed");
    if skipped > 0 {
        summary.push_str(&format!(", {skipped} skipped"));
    }
    if failed == 0 {
        println!("\x1b[32m{summary}\x1b[0m");
    } else {
        println!("\x1b[31m{summary}\x1b[0m");
    }
    failed == 0 && load_errors.is_empty()
}
