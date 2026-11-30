//! Black-box coverage for the `bemtvi --test-plugin` runner: build a throwaway plugin
//! repo with a Lua `btv.test` suite, run the real binary against it, and assert on the
//! exit code + report. The runner is Rust, so this is its end-to-end test (the Lua
//! framework it drives is exercised transitively).

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

/// A unique temp dir for one fixture (pid + counter, no wall-clock — hermetic).
fn fixture_dir(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = bemtvi_test_harness::temp_root().join(format!(
        "bemtvi-testrunner-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed),
        tag
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("test")).expect("create fixture test dir");
    dir
}

/// Run the built `bemtvi` binary with `--test-plugin <dir>`; return (success, stdout).
fn run(dir: &PathBuf) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_bemtvi"))
        .arg("--test-plugin")
        .arg(dir)
        .output()
        .expect("spawn bemtvi --test-plugin");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn passing_suite_exits_zero() {
    let dir = fixture_dir("pass");
    std::fs::write(
        dir.join("test/basic_spec.lua"),
        r#"
        btv.test.describe("fixture", function()
          btv.test.it("edits a buffer", function(t)
            t:feed("ihello<Esc>")
            btv.test.expect(t:lines()).to_equal({ "hello" })
            btv.test.expect(t:mode()).to_be("n")
          end)
          btv.test.it("deletes a line", function(t)
            t:feed("iline1<CR>line2<Esc>gg")
            t:feed("dd")
            btv.test.expect(t:lines()).to_equal({ "line2" })
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(ok, "expected exit 0 for a passing suite; stdout:\n{stdout}");
    assert!(stdout.contains("2 passed, 0 failed"), "stdout:\n{stdout}");
}

#[test]
fn a_skipped_test_is_reported_with_its_reason_and_does_not_fail_the_run() {
    let dir = fixture_dir("skip");
    std::fs::write(
        dir.join("test/skip_spec.lua"),
        r#"
        _G.cleaned = false
        btv.test.describe("fixture", function()
          btv.test.after_each(function() _G.cleaned = true end)
          btv.test.it("needs a grammar", function(t)
            t:skip("no markdown grammar installed")
            error("unreachable: a skip stops the test")
          end)
          btv.test.it("checks the cleanup ran for the skipped test", function()
            btv.test.expect(_G.cleaned).to_be(true)
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(ok, "a skip must not fail the run; stdout:\n{stdout}");
    assert!(
        stdout.contains("needs a grammar (skipped: no markdown grammar installed)"),
        "stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("1 passed, 0 failed, 1 skipped"),
        "stdout:\n{stdout}"
    );
}

#[test]
fn a_skip_in_before_each_skips_the_test() {
    let dir = fixture_dir("skip-before");
    std::fs::write(
        dir.join("test/skip_spec.lua"),
        r#"
        btv.test.describe("fixture", function()
          btv.test.before_each(function(t) t:skip("needs a grammar") end)
          btv.test.it("would run", function() error("unreachable") end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(
        ok,
        "a skip in before_each must not fail the run; stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("would run (skipped: needs a grammar)"),
        "stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("0 passed, 0 failed, 1 skipped"),
        "stdout:\n{stdout}"
    );
}

#[test]
fn a_skip_without_a_reason_fails_loud() {
    let dir = fixture_dir("skip-noreason");
    std::fs::write(
        dir.join("test/skip_spec.lua"),
        r#"
        btv.test.describe("fixture", function()
          btv.test.it("skips silently", function(t) t:skip() end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(!ok, "a reasonless skip must fail; stdout:\n{stdout}");
    assert!(
        stdout.contains("t:skip: give the reason"),
        "stdout:\n{stdout}"
    );
    assert!(stdout.contains("0 passed, 1 failed"), "stdout:\n{stdout}");
}

#[test]
fn failing_assertion_exits_nonzero() {
    let dir = fixture_dir("fail");
    std::fs::write(
        dir.join("test/fail_spec.lua"),
        r#"
        btv.test.describe("fixture", function()
          btv.test.it("has a wrong expectation", function(t)
            t:feed("iabc<Esc>")
            btv.test.expect(t:lines()).to_equal({ "xyz" })
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(
        !ok,
        "expected a non-zero exit for a failing suite; stdout:\n{stdout}"
    );
    assert!(stdout.contains("0 passed, 1 failed"), "stdout:\n{stdout}");
}

#[test]
fn broken_spec_is_reported_and_fails_the_run() {
    // A spec that fails to *load* (syntax error / top-level throw) must fail the run
    // and be named in the report — not be silently skipped while the rest passes
    // (the server's `nvim_exec_lua` swallows Lua errors into an `:echo` + `Nil`
    // reply, so the runner has to detect the load failure itself).
    let dir = fixture_dir("broken");
    std::fs::write(
        dir.join("test/broken_spec.lua"),
        "btv.test.describe('x', function( -- unterminated\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("test/good_spec.lua"),
        r#"
        btv.test.describe("good", function()
          btv.test.it("still runs", function(t)
            btv.test.expect(1).to_be(1)
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(
        !ok,
        "a spec that fails to load must fail the run; stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("broken_spec.lua"),
        "the report must name the broken file; stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("1 passed"),
        "the healthy spec must still run; stdout:\n{stdout}"
    );
}

#[test]
fn isolation_between_tests() {
    // A buffer edit in one test must not bleed into the next (fresh-slate per test).
    let dir = fixture_dir("iso");
    std::fs::write(
        dir.join("test/iso_spec.lua"),
        r#"
        btv.test.describe("isolation", function()
          btv.test.it("first writes a lot", function(t)
            t:feed("ifirst test content<Esc>")
            btv.test.expect(t:lines()).to_equal({ "first test content" })
          end)
          btv.test.it("second starts empty", function(t)
            btv.test.expect(t:lines()).to_equal({ "" })
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(ok, "expected isolation to hold; stdout:\n{stdout}");
    assert!(stdout.contains("2 passed, 0 failed"), "stdout:\n{stdout}");
}

#[test]
fn clipboard_and_tempdir_seams() {
    // The hermetic seams: peek what a plugin yanks to "+, seed external clipboard
    // text for paste, and write/read a unique temp dir via btv.fs.
    let dir = fixture_dir("seams");
    std::fs::write(
        dir.join("test/seam_spec.lua"),
        r#"
        btv.test.describe("seams", function()
          btv.test.it("peek sees a yank to the + register", function(t)
            t:feed('ihello world<Esc>')
            t:feed('"+yy')
            local text, linewise = btv.test.clipboard.peek()
            btv.test.expect(text).to_contain("hello world")
            btv.test.expect(linewise).to_be_truthy()
          end)
          btv.test.it("seed makes external text pasteable", function(t)
            btv.test.clipboard.seed("from elsewhere", false)
            t:feed('"+p')
            btv.test.expect(t:lines()).to_equal({ "from elsewhere" })
          end)
          btv.test.it("tempdir is writable", function(t)
            local d = btv.test.tempdir()
            local got = t:exec(function()
              btv.await(btv.fs.write(d .. "/x.txt", "hi"))
              return btv.await(btv.fs.read_text(d .. "/x.txt"))
            end)
            btv.test.expect(got).to_be("hi")
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(ok, "expected the seams to work; stdout:\n{stdout}");
    assert!(stdout.contains("3 passed, 0 failed"), "stdout:\n{stdout}");
}

/// `t:screen()` is the painted-rows accessor — the sibling of `t:lines()`, and the
/// only way a spec can see what the editor draws *instead of* buffer text.
#[test]
fn screen_exposes_painted_rows_not_buffer_text() {
    let dir = fixture_dir("screen");
    std::fs::write(
        dir.join("test/screen_spec.lua"),
        r#"
        btv.test.describe("t:screen", function()
          btv.test.it("shows the rows the client would paint", function(t)
            t:feed("ione<CR>two<Esc>gg")
            -- Buffer text and painted rows agree on the lines that exist…
            btv.test.expect(t:lines()).to_equal({ "one", "two" })
            btv.test.expect(t:screen()[1]).to_be("one")
            btv.test.expect(t:screen()[2]).to_be("two")
            -- …and only the screen carries the `~` fillers past the end, which are
            -- painted but are not buffer lines at all.
            btv.test.expect(t:screen()[3]).to_be("~")
            btv.test.expect(#t:screen() > #t:lines()).to_be(true)
          end)

          btv.test.it("shows a closed fold's placeholder in place of its lines", function(t)
            t:feed("ia<CR>b<CR>c<CR>d<Esc>gg")
            t:feed("zfj") -- fold lines 1-2, created closed
            -- The buffer still has every line; the screen collapses two into one.
            btv.test.expect(#t:lines()).to_be(4)
            btv.test.expect(t:screen()[1]).to_contain("2 lines: a")
            btv.test.expect(t:screen()[2]).to_be("c")
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(ok, "expected exit 0; stdout:\n{stdout}");
    assert!(stdout.contains("2 passed, 0 failed"), "stdout:\n{stdout}");
}

/// Cases must be independent: what one test changes above the buffer — options,
/// globals, registers, keymaps, commands, the `btv.*` expression surfaces — must
/// not reach the next one, or a suite's result depends on the order it ran in.
#[test]
fn a_test_cannot_leak_state_into_the_next() {
    let dir = fixture_dir("isolation");
    std::fs::write(
        dir.join("test/isolation_spec.lua"),
        r#"
        local base = {}
        btv.option.define("leak.opt", { type = "string", default = "dflt" })
        btv.test.describe("isolation", function()
          btv.test.it("mutates everything it can reach", function(t)
            base.number = btv.o.number
            base.sw = btv.o.shiftwidth
            base.wrap = btv.wo.wrap
            btv.o.number = not base.number
            btv.o.shiftwidth = (base.sw or 8) + 7
            btv.wo.wrap = not base.wrap
            btv.keymap.set("n", "<leader>zzq", "ihi<Esc>")
            btv.command("LeakCmd", function() end, {})
            btv.fold.text([[ "LEAKED" ]])
            btv.indent.expr([[ 4 ]])
            btv.filetype.detect([[ "leaked" ]])
            btv.picker.scorer([[ score + 1 ]])
            btv.complete.scorer([[ score + 1 ]])
            btv.decor.expr([[ return { { 1, 1, "Todo" } } ]])
            btv.qf.text([[ "LEAKED " .. item.text ]])
            btv.qf.parse([[ return { text = "LEAKED" } ]])
            btv.decor.provider({ name = "leaky", on_range = function() end })
            btv.qf.setqflist({ { filename = "leak.c", lnum = 1, text = "leaked" } }, " ")
            btv.reg.set("z", "leaked")
            btv.g.leak_global = "yes"
            btv.o["leak.opt"] = "global-leak"
            btv.wso["leak.opt"] = "wso-leak"
          end)

          btv.test.it("sees none of it", function(t)
            local left = {}
            local function note(n, cond) if cond then left[#left + 1] = n end end
            note("o.number", btv.o.number ~= base.number)
            note("o.shiftwidth", btv.o.shiftwidth ~= base.sw)
            note("wo.wrap", btv.wo.wrap ~= base.wrap)
            note("keymap", (function()
              for _, m in ipairs(btv.keymap.get("n") or {}) do
                if (m.lhs or ""):find("zzq") then return true end
              end
              return false
            end)())
            note("command", (btv._user_commands or {}).LeakCmd ~= nil)
            -- Every sandbox-expression surface, not a hand-picked four: the
            -- restore list stopped growing with them once already.
            -- Every sandbox surface, from the registry rather than a list written
            -- here: a surface added later is covered without touching this test,
            -- which is exactly how the restore list fell behind in the first place.
            for name, src in pairs(btv._sandbox_srcs or {}) do
              note("expr:" .. name, src ~= nil)
            end
            note("decor.provider", (function()
              for _, p in ipairs((btv._decor or {}).providers or {}) do
                if p.name == "leaky" then return true end
              end
              return false
            end)())
            note("qflist", #(btv.qf.getqflist() or {}) > 0)
            note("register", (btv.reg.get("z") or ""):find("leaked") ~= nil)
            note("g", btv.g.leak_global == "yes")
            note("plugin option", btv.o["leak.opt"] ~= "dflt")
            note("plugin option wso", btv.wso["leak.opt"] ~= nil)
            btv.test.expect(table.concat(left, ",")).to_be("")
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(ok, "state leaked between tests; stdout:\n{stdout}");
    assert!(stdout.contains("2 passed, 0 failed"), "stdout:\n{stdout}");
}

/// A plugin option is part of the baseline the way a keymap is: one a test defines is
/// gone for the next test (with its values), and a baseline option a test redefined gets
/// its `default` and `on_change` back. A redefinition keeps the current value, so a
/// left-over definition handed the next test's `setup()` the previous test's value.
#[test]
fn a_plugin_option_a_test_defines_or_redefines_does_not_leak() {
    let dir = fixture_dir("plugin_option_isolation");
    std::fs::write(
        dir.join("test/popt_spec.lua"),
        r#"
        _G.calls = {}
        btv.option.define("leak.base", {
          type = "string",
          default = "orig",
          on_change = function(v) table.insert(_G.calls, "base:" .. v) end,
        })
        btv.test.describe("plugin options", function()
          btv.test.it("defines and redefines", function(t)
            btv.option.define("leak.late", { type = "string", default = "d" })
            btv.o["leak.late"] = "leaked"
            btv.wso["leak.late"] = "wso-leaked"
            btv.option.define("leak.base", {
              type = "string",
              default = "changed",
              on_change = function(v) table.insert(_G.calls, "test:" .. v) end,
            })
            -- The new default moved the value: this test's own on_change hears it.
            t:wait_for(function() return #_G.calls > 0 end)
            btv.test.expect(table.concat(_G.calls, ",")).to_be("test:changed")
            _G.calls = {}
          end)

          btv.test.it("sees the baseline", function(t)
            local ok = pcall(function() return btv.o["leak.late"] end)
            btv.test.expect(ok).to_be(false)
            btv.option.define("leak.late", { type = "string", default = "d" })
            btv.test.expect(btv.o["leak.late"]).to_be("d")
            btv.test.expect(btv.wso["leak.late"]).to_be_nil()
            btv.test.expect(btv.o["leak.base"]).to_be("orig")
            btv.o["leak.base"] = "x"
            t:wait_for(function() return #_G.calls > 0 end)
            btv.test.expect(table.concat(_G.calls, ",")).to_be("base:x")
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(ok, "plugin option state leaked; stdout:\n{stdout}");
    assert!(stdout.contains("2 passed, 0 failed"), "stdout:\n{stdout}");
}

/// A plugin that keeps what its `on_change` heard agrees with the option again once the
/// baseline is back: a test that moved the option (or redefined its default, with the
/// same `on_change`) leaves the plugin told about the baseline value before the next test
/// runs, not stuck on the test's value while the option reads the baseline's.
#[test]
fn a_plugin_option_restore_tells_on_change_the_baseline_value() {
    let dir = fixture_dir("plugin_option_realign");
    std::fs::write(
        dir.join("test/realign_spec.lua"),
        r#"
        local state
        local function on_change(v) state = v end
        local function setup(default)
          btv.option.define("realign.mode", { type = "string", default = default, on_change = on_change })
        end
        setup("a")
        state = btv.o["realign.mode"]
        btv.test.describe("realign", function()
          btv.test.it("moves the global value", function(t)
            btv.o["realign.mode"] = "b"
            t:wait_for(function() return state == "b" end)
          end)
          btv.test.it("agrees after a moved value", function()
            btv.test.expect(btv.o["realign.mode"]).to_be("a")
            btv.test.expect(state).to_be("a")
          end)
          btv.test.it("redefines the default", function(t)
            setup("c")
            t:wait_for(function() return state == "c" end)
          end)
          btv.test.it("agrees after a redefined default", function()
            btv.test.expect(btv.o["realign.mode"]).to_be("a")
            btv.test.expect(state).to_be("a")
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(
        ok,
        "the plugin was left on a test's value; stdout:\n{stdout}"
    );
    assert!(stdout.contains("4 passed, 0 failed"), "stdout:\n{stdout}");
}

/// A check still pending when the baseline undefines a test's option stays quiet. Here
/// one option's `on_change` writes another, so the second check is scheduled on the turn
/// the runner settles on, after the test, and runs after the restore dropped the
/// `on_change` it was going to call: it reported "attempt to call a nil value".
#[test]
fn a_check_pending_across_the_restore_stays_quiet() {
    let dir = fixture_dir("plugin_option_pending");
    std::fs::write(
        dir.join("test/pending_spec.lua"),
        r#"
        _G.errs = {}
        local notify = btv.notify
        btv.notify = function(msg, level, ...)
          if level == btv.log.levels.ERROR then table.insert(_G.errs, msg) end
          return notify(msg, level, ...)
        end
        btv.test.describe("pending", function()
          btv.test.it("chains two on_change", function()
            btv.option.define("pend.b", { type = "string", default = "d", on_change = function() end })
            btv.option.define("pend.a", {
              type = "string",
              default = "d",
              on_change = function(v) btv.o["pend.b"] = v end,
            })
            btv.o["pend.a"] = "w"
          end)
          btv.test.it("hears no error", function(t)
            t:sleep(50)
            btv.test.expect(table.concat(_G.errs, "|")).to_be("")
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(
        ok,
        "a pending check failed after the restore; stdout:\n{stdout}"
    );
    assert!(stdout.contains("2 passed, 0 failed"), "stdout:\n{stdout}");
}

/// Isolation is a *baseline*, not a wipe: whatever a spec file installs at load
/// time is the state every test starts from. Otherwise the install-once model
/// specs are written against (`require("plugin").setup{}` at the top of a file)
/// would silently stop working.
#[test]
fn file_level_setup_survives_into_every_test() {
    let dir = fixture_dir("baseline");
    std::fs::write(
        dir.join("test/baseline_spec.lua"),
        r#"
        -- File-level setup: part of the baseline, so it must persist.
        btv.g.from_file = "kept"
        btv.keymap.set("n", "<leader>qq", "ihi<Esc>")

        btv.test.describe("baseline", function()
          btv.test.it("sees the file's setup", function(t)
            btv.test.expect(btv.g.from_file).to_be("kept")
            btv.g.from_test = "temporary"
          end)

          btv.test.it("still sees it, and not the previous test's change", function(t)
            btv.test.expect(btv.g.from_file).to_be("kept")
            btv.test.expect(btv.g.from_test).to_be_nil()
            local found = false
            for _, m in ipairs(btv.keymap.get("n") or {}) do
              if (m.lhs or ""):find("qq") then found = true end
            end
            btv.test.expect(found).to_be(true)
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(ok, "the baseline was not preserved; stdout:\n{stdout}");
    assert!(stdout.contains("2 passed, 0 failed"), "stdout:\n{stdout}");
}

/// A test that REDEFINES (or deletes) a baseline mapping or user command does not leak
/// that into the next test: the baseline's own definition comes back, not just "names
/// the baseline lacked are removed".
#[test]
fn a_redefined_baseline_mapping_or_command_is_put_back() {
    let dir = fixture_dir("redefine");
    std::fs::write(
        dir.join("test/redefine_spec.lua"),
        r#"
        btv.keymap.set("n", "zq", "ifile<Esc>")
        btv.keymap.set("n", "zw", "ikeep<Esc>")
        btv.user_command.create("Base", "echo 'file'")

        local function rhs(lhs)
          for _, m in ipairs(btv.keymap.get("n") or {}) do
            if m.lhs == lhs then return m.rhs end
          end
        end

        btv.test.describe("redefine", function()
          btv.test.it("overrides the baseline", function(t)
            btv.keymap.set("n", "zq", "itest<Esc>")
            btv.keymap.del("n", "zw")
            btv.user_command.create("Base", "echo 'test'")
            btv.test.expect(rhs("zq")).to_be("itest<Esc>")
          end)

          btv.test.it("sees the baseline again", function(t)
            btv.test.expect(rhs("zq")).to_be("ifile<Esc>")
            btv.test.expect(rhs("zw")).to_be("ikeep<Esc>")
            btv.test.expect(btv._user_commands.Base).to_be("echo 'file'")
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(ok, "the baseline definitions leaked; stdout:\n{stdout}");
    assert!(stdout.contains("2 passed, 0 failed"), "stdout:\n{stdout}");
}

/// A spec that loads a plugin through `btv.plugins{ dir = … }` at file level (what an
/// example's `init.lua` does) gets that plugin's `plugin/` scripts in its baseline.
/// The manager sources them asynchronously, so a baseline taken the moment the spec
/// files finished sourcing missed the commands and keymaps they register, and the
/// restore before each test deleted them as if a test had added them.
#[test]
fn plugin_scripts_loaded_by_the_spec_join_the_baseline() {
    let dir = fixture_dir("pluginload");
    let plug = dir.join("vendored");
    std::fs::create_dir_all(plug.join("plugin")).unwrap();
    std::fs::write(
        plug.join("plugin/vendored.lua"),
        r#"
        btv.command("VendoredCmd", function() btv.g.vendored_ran = true end, { desc = "fixture" })
        btv.keymap.set("n", "<leader>vv", "ivv<Esc>", { desc = "fixture" })
        "#,
    )
    .unwrap();
    std::fs::write(
        dir.join("test/pluginload_spec.lua"),
        r#"
        -- Either separator: the chunk name is a native path (`\` on Windows).
        local sep = package.config:sub(1, 1)
        local root = debug.getinfo(1, "S").source:match("^@(.*)[/\\]test[/\\][^/\\]+$")
        btv.plugins({ { name = "vendored", dir = root .. sep .. "vendored" } })

        local function has_map()
          for _, m in ipairs(btv.keymap.get("n") or {}) do
            if (m.lhs or ""):find("vv") then return true end
          end
          return false
        end

        btv.test.describe("plugin load", function()
          btv.test.it("the plugin's command is there", function(t)
            btv.test.expect(btv.user_command.get().VendoredCmd).to_be_truthy()
            t:cmd("VendoredCmd")
            btv.test.expect(btv.g.vendored_ran).to_be(true)
          end)
          btv.test.it("and its keymap", function()
            btv.test.expect(has_map()).to_be(true)
          end)
        end)
        "#,
    )
    .unwrap();

    let (ok, stdout) = run(&dir);
    assert!(
        ok,
        "the plugin's scripts missed the baseline; stdout:\n{stdout}"
    );
    assert!(stdout.contains("2 passed, 0 failed"), "stdout:\n{stdout}");
}

/// The plugin manager is hermetic under `--test-plugin`: its install root and its
/// config dir (where the lockfile lives) are the run's own temp dirs, never the
/// user's. A spec that ran `:PluginClean` used to delete every real checkout in
/// `stdpath("data")/plugins` that it didn't itself declare, because the runner left
/// the manager on the user's real data dir: the bundled `examples/plugins` spec did
/// exactly that to a user's `friendly-snippets`.
///
/// The fixture's data and config dirs stand in for the user's (through the XDG
/// variables), so a regression deletes the planted checkout, not a real one.
#[test]
fn the_plugin_manager_never_touches_the_users_dirs() {
    let dir = fixture_dir("pm_hermetic");
    let data = dir.join("xdg-data");
    let config = dir.join("xdg-config");
    let checkout = data.join("bemtvi/plugins/precious");
    std::fs::create_dir_all(checkout.join("lua")).unwrap();
    std::fs::write(checkout.join("lua/precious.lua"), "return {}\n").unwrap();
    let lockfile = config.join("bemtvi/bemtvi-lock.json");
    std::fs::create_dir_all(lockfile.parent().unwrap()).unwrap();
    let lock_body = r#"{ "precious": { "branch": "main", "commit": "0123456789abcdef0123456789abcdef01234567" } }"#;
    std::fs::write(&lockfile, lock_body).unwrap();
    std::fs::write(
        dir.join("test/pm_spec.lua"),
        r#"
        btv.test.describe("plugin manager", function()
          btv.test.it("cleans and locks only the run's own dirs", function(t)
            -- Nothing is declared: against the user's dirs, clean deletes every
            -- checkout there and lock hands back the user's lockfile.
            local removed = t:exec(function()
              return btv.await(btv.plugins.clean())
            end)
            btv.test.expect(removed).to_equal({})
            local locked = t:exec(function()
              return btv.await(btv.plugins.lock())
            end)
            btv.test.expect(locked.precious).to_be_nil()
          end)
        end)
        "#,
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_bemtvi"))
        .arg("--test-plugin")
        .arg(&dir)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_CONFIG_HOME", &config)
        .output()
        .expect("spawn bemtvi --test-plugin");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        checkout.join("lua/precious.lua").exists(),
        "a spec's clean deleted a checkout in the user's data dir; stdout:\n{stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(&lockfile).unwrap(),
        lock_body,
        "the user's lockfile changed"
    );
    assert!(out.status.success(), "stdout:\n{stdout}");
    assert!(stdout.contains("1 passed, 0 failed"), "stdout:\n{stdout}");
}

/// Run `--test-plugin <dir>` with a per-test timeout of `secs` (`BEMTVI_TEST_TIMEOUT`);
/// return (success, stdout + stderr, wall time).
fn run_with_timeout(dir: &PathBuf, secs: &str) -> (bool, String, std::time::Duration) {
    let started = std::time::Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_bemtvi"))
        .arg("--test-plugin")
        .arg(dir)
        .env("BEMTVI_TEST_TIMEOUT", secs)
        .output()
        .expect("spawn bemtvi --test-plugin");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
        started.elapsed(),
    )
}

/// The hang cap is per test, not per suite: a suite whose tests each finish well inside
/// it passes however long the whole run takes (a plugin's suite grows with its specs).
#[test]
fn the_timeout_bounds_each_test_not_the_whole_suite() {
    let dir = fixture_dir("timeout_per_test");
    std::fs::write(
        dir.join("test/slow_spec.lua"),
        r#"
        btv.test.describe("slow", function()
          for i = 1, 4 do
            btv.test.it("waits " .. i, function()
              btv.await(btv.promise.delay(700))
            end)
          end
        end)
        "#,
    )
    .unwrap();
    let (ok, out, _) = run_with_timeout(&dir, "2");
    assert!(
        ok,
        "four 0.7s tests under a 2s per-test cap pass; output:\n{out}"
    );
}

/// A hung test still fails the run loud, promptly, and names the test that is stuck
/// (and what had already passed), rather than a bare "the suite did not finish".
#[test]
fn a_hung_test_fails_loud_and_is_named() {
    let dir = fixture_dir("timeout_hang");
    std::fs::write(
        dir.join("test/hang_spec.lua"),
        r#"
        btv.test.describe("outer", function()
          btv.test.it("finishes", function() end)
          btv.test.it("never resolves", function()
            btv.await(btv.promise.new(function() end))
          end)
          btv.test.it("never reached", function() end)
        end)
        "#,
    )
    .unwrap();
    let (ok, out, took) = run_with_timeout(&dir, "1");
    assert!(!ok, "a hung test fails the run; output:\n{out}");
    assert!(
        out.contains("outer › never resolves"),
        "the stuck test is named; output:\n{out}"
    );
    assert!(
        out.contains("finishes"),
        "the tests that finished are still reported; output:\n{out}"
    );
    assert!(
        took < std::time::Duration::from_secs(20),
        "the per-test cap trips promptly, took {took:?}"
    );
}

/// A malformed timeout fails loud instead of silently falling back to a default.
#[test]
fn a_bad_timeout_value_fails_loud() {
    let dir = fixture_dir("timeout_bad");
    std::fs::write(
        dir.join("test/ok_spec.lua"),
        r#"btv.test.it("ok", function() end)"#,
    )
    .unwrap();
    let (ok, out, _) = run_with_timeout(&dir, "soon");
    assert!(!ok, "a bad timeout fails the run; output:\n{out}");
    assert!(
        out.contains("BEMTVI_TEST_TIMEOUT"),
        "and says which; output:\n{out}"
    );
}
