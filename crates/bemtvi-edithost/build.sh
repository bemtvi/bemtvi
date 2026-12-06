#!/usr/bin/env bash
# Build the wasm edit-host (Phase 5, slice 5b): compile the staticlib to
# wasm32-unknown-emscripten, then link it with emcc into an ES module (dist/eh.mjs +
# eh.wasm) that the node harness (harness.mjs) — and, later, the Web Worker (slice 5c) —
# drives. Unlike the throwaway demo this links the *real* EditHost tick (core + Lua +
# the full server glue).
#
# Prereqs: rustup target add wasm32-unknown-emscripten; emcc on PATH (an installed
# emsdk, or the Arch `emscripten` package at /usr/lib/emscripten).
set -euo pipefail
cd "$(dirname "$0")"

# emcc may live in an emsdk (sourced env) or the Arch system package. Use it if already
# on PATH, else try the emsdk env, else the Arch package dir.
if ! command -v emcc >/dev/null 2>&1; then
  if [ -f "$HOME/emsdk/emsdk_env.sh" ]; then
    # shellcheck disable=SC1091
    source "$HOME/emsdk/emsdk_env.sh" >/dev/null 2>&1
  elif [ -x /usr/lib/emscripten/emcc ]; then
    PATH="/usr/lib/emscripten:$PATH"
  fi
fi
command -v emcc >/dev/null 2>&1 || {
  echo "error: emcc not found — install emsdk or the system emscripten package first" >&2
  exit 1
}
# The final link runs through em++ (see step 2 for why); it ships beside emcc in every
# layout, so a missing one means a half-installed toolchain rather than an old version.
command -v em++ >/dev/null 2>&1 || {
  echo "error: em++ not found beside emcc — the emscripten install is incomplete" >&2
  exit 1
}

# 1. Staticlib: Rust core + Lua + the server tick, plus the lua54/regex C, as wasm
#    objects. This crate's bemtvi-server dep is `default-features = false`, so the
#    `native` feature and its non-emscripten deps drop out; the Lua backend (PUC
#    lua54, the only backend) comes from the shared mlua dep. -fwasm-exceptions
#    aligns Rust's wasm EH with the vendored C's (puc-lua-compiles-to-wasm-emscripten).
#
#    A Rust `staticlib` bundles Rust code but NOT the native C libraries its build scripts
#    compiled (the vendored Lua, and bemtvi-regex's C) — cargo records those as link
#    directives we bypass by invoking em++ by hand, so they are passed explicitly. Where
#    they are is cargo's to say, not ours to guess: a build script's output goes under the
#    build directory, which `build.build-dir` (a user's ~/.cargo/config.toml) can put
#    outside `target/` entirely, and a search of `target/` then finds nothing — or worse,
#    a stale copy from before the setting, linked without a word. So the build reports
#    its messages as JSON (`build-script-executed` names each script's `out_dir`,
#    `compiler-artifact` the staticlib's path), for cached units too, and the paths come
#    from there.
command -v node >/dev/null 2>&1 || {
  echo "error: node not found — it reads cargo's build messages, and runs the web tooling" >&2
  exit 1
}
MSGS="$(mktemp)"
trap 'rm -f "$MSGS"' EXIT
EMCC_CFLAGS="-fwasm-exceptions" \
  cargo build --locked --release --target wasm32-unknown-emscripten \
    --message-format=json-render-diagnostics >"$MSGS"

# Print the path one cargo message names: `lib` (the edit host's staticlib), `lua`
# (mlua-sys's vendored liblua5.*.a) or `regex` (bemtvi-regex's C archive). Fails loud,
# naming what is missing, rather than print an empty path.
cargo_path() {
  node --input-type=module -e '
    import { readFileSync, readdirSync, existsSync } from "node:fs";
    import { join } from "node:path";
    const want = process.argv[1];
    const msgs = readFileSync(process.argv[2], "utf8").split("\n").filter(Boolean)
      .map((l) => { try { return JSON.parse(l); } catch { return null; } }).filter(Boolean);
    // The run for the wasm target: should the package ever also be a build-dependency,
    // its host build script reports an out_dir too, and that archive must not be linked.
    const outDir = (pkg) => msgs.filter((m) => m.reason === "build-script-executed"
      && new RegExp(`[/#]${pkg}[@#]`).test(m.package_id)
      && /[\\/]wasm32-unknown-emscripten[\\/]/.test(m.out_dir)).map((m) => m.out_dir).pop();
    let path;
    if (want === "lib") {
      path = msgs.filter((m) => m.reason === "compiler-artifact" && m.target.name === "bemtvi_edithost")
        .flatMap((m) => m.filenames).find((f) => f.endsWith(".a"));
    } else if (want === "lua") {
      const dir = outDir("mlua-sys");
      const lib = dir && join(dir, "lib");
      const name = lib && existsSync(lib) && readdirSync(lib).find((f) => /^liblua5\..*\.a$/.test(f));
      path = name && join(lib, name);
    } else if (want === "regex") {
      const dir = outDir("bemtvi-regex");
      path = dir && join(dir, "libbemtvi_regex_c.a");
    }
    if (!path || !existsSync(path)) {
      console.error(`error: cargo reported no ${want} archive (did the build run?)`);
      process.exit(1);
    }
    console.log(path);
  ' "$1" "$MSGS"
}
LIB=$(cargo_path lib)
LUA_A=$(cargo_path lua)
REGEX_A=$(cargo_path regex)

# 2. Final link → an importable ES module. Archive order: the edit-host lib first, then
#    the C libs it depends on (wasm-ld pulls members to satisfy earlier undefineds).
#    --no-entry: this is a library, no main().
#
#    Linked with **em++**, not emcc, even though nothing here is C++: rustc's wasm-EH
#    objects reference the `__cpp_exception` tag, and that tag is defined in
#    **libc++abi** (`system/lib/libcxxabi/src/__cpp_exception.S`) — which emscripten
#    links only when `LINK_AS_CXX` is set, i.e. when linking via `em++`. It used to be
#    implied for `emcc` too; emscripten 6.0.6 disabled `DEFAULT_TO_CXX` ("em++ is now
#    required when linking C++ programs, matching clang and gcc"), and the link began
#    failing with `undefined symbol: __cpp_exception` out of mlua's codegen units.
#    `emcc -sDEFAULT_TO_CXX` is the equivalent escape hatch; `em++` is the way upstream
#    now spells it, and it works on either side of that release.
mkdir -p dist
em++ "$LIB" "$LUA_A" "$REGEX_A" -o dist/eh.mjs \
  -fwasm-exceptions \
  --no-entry \
  --js-library web/eh-lib.js \
  -sMODULARIZE=1 \
  -sEXPORT_ES6=1 \
  -sENVIRONMENT=node,web,worker \
  -sALLOW_MEMORY_GROWTH=1 \
  -sEXIT_RUNTIME=0 \
  -sSTACK_SIZE=8MB \
  -sEXPORTED_RUNTIME_METHODS=ccall,cwrap,UTF8ToString,HEAPU8 \
  -sEXPORTED_FUNCTIONS=_eh_new,_eh_input,_eh_input_mouse,_eh_focus,_eh_source_lua,_eh_apply_remote_config,_eh_seed_remote_cwd,_eh_boot_finish,_eh_attach,_eh_set_clock,_eh_next_deadline,_eh_tick_timers,_eh_take_fs_requests,_eh_save_bytes,_eh_save_len,_eh_fs_read_complete,_eh_fs_write_complete,_eh_take_watch_requests,_eh_remote_file_changed,_eh_daemon_status,_eh_set_proc_host,_eh_take_proc_requests,_eh_proc_spawned,_eh_proc_stdout,_eh_proc_exited,_eh_take_fs_op_requests,_eh_fs_op_result,_eh_take_git_op_requests,_eh_git_op_result,_eh_take_http_requests,_eh_http_result,_eh_take_http_mounts,_eh_take_http_unmounts,_eh_http_mount_result,_eh_http_server_request,_eh_take_http_server_replies,_eh_take_fs_watch_requests,_eh_fs_watch_change,_eh_fs_watch_err,_eh_take_terminal_requests,_eh_terminal_data,_eh_terminal_flush,_eh_terminal_exit,_eh_take_lsp_requests,_eh_lsp_stdout,_eh_lsp_stderr,_eh_lsp_exited,_eh_take_dproc_requests,_eh_dproc_out,_eh_dproc_exit,_eh_take_sock_requests,_eh_sock_connected,_eh_sock_data,_eh_sock_closed,_eh_take_clipboard_writes,_eh_clipboard_push,_eh_take_clipboard_ops,_eh_clipboard_op_result,_eh_take_daemon_control,_eh_take_ts_requests,_eh_ts_install_complete,_eh_ts_grammar_ready,_eh_ts_seed_installed,_eh_set_key_labels,_eh_set_platform,_eh_export_shada,_eh_load_shada,_eh_exec_lua,_eh_redraw_json,_eh_lines,_eh_aux_lines,_eh_free_string,_eh_free,_malloc,_free

# 2b. The column-math module: `unicode-segmentation` + `unicode-width` — the exact
#     crates (and pinned versions) the server measures every wire column with — as a
#     bare ~70 KB wasm the page instantiates on the main thread and calls synchronously
#     (web/width.js). The DOM renderer can't ask the edit-host: it lives in the Worker,
#     and a synchronous round-trip would park the UI thread on a busy tick. This is NOT
#     optional like the highlighter — index.html awaits it before the first paint,
#     because a renderer guessing widths paints onto the wrong glyphs.
#
#     `wasm32-unknown-unknown`, so no emscripten and no JS glue; `-C panic=abort` drops
#     the unwinding tables a library with no panics doesn't need. It's a workspace
#     member, so its unicode deps come from the same `[workspace.dependencies]` pins as
#     the server's — which is the whole point.
echo "building the column-math module (bemtvi-width → wasm)…"
rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown || {
  echo "error: rustup target add wasm32-unknown-unknown  (needed for dist/bemtvi_width.wasm)" >&2
  exit 1
}
( cd ../.. && RUSTFLAGS="-C panic=abort" \
    cargo build --locked -p bemtvi-width --release --target wasm32-unknown-unknown )
cp ../../target/wasm32-unknown-unknown/release/bemtvi_width.wasm dist/

# 3. Tree-sitter highlighter assets → web/vendor/ (the web-tree-sitter runtime + the
#    per-language grammar .wasm + sanitized queries) for the in-page syntax highlighter
#    (web/highlight.js). The pinned grammar devDeps + generator live in the local
#    treesitter/ tooling dir (its own package.json + .npmrc, isolated from web/'s
#    Playwright install so the grammar packages' node-gyp scripts stay off); build them
#    there once (if absent) and copy them in, rather than duplicate ~13 MB of grammar
#    packages. treesitter/vendor/ and web/vendor/ are gitignored like dist/. The
#    highlighter is optional — index.html degrades to plain rendering if this is skipped.
TS="treesitter"
# Regenerate when the vendored set is absent OR stale — a registry change (a language added
# to BUNDLED) must reach a tree that already has treesitter/vendor, or the new grammar would
# silently never ship. Compare the vendored manifest against BUNDLED rather than trusting the
# directory's existence.
ts_vendor_fresh() {
  [ -f "$TS/vendor/manifest.json" ] || return 1
  node --input-type=module -e '
    import { BUNDLED } from "./web/grammars.js";
    import { readFileSync } from "node:fs";
    const have = JSON.parse(readFileSync("treesitter/vendor/manifest.json", "utf8")).languages || [];
    const missing = BUNDLED.filter((l) => !have.includes(l));
    if (missing.length) { console.error(`stale: missing ${missing.join(", ")}`); process.exit(1); }
  ' 2>/dev/null
}
if ! ts_vendor_fresh; then
  echo "generating tree-sitter assets in $TS (absent or stale)…"
  ( cd "$TS" && { [ -f package-lock.json ] && npm ci || npm install; } && npm run build:treesitter ) \
    || echo "warn: tree-sitter asset generation failed — highlighting will be off (plain rendering)"
fi
if [ -d "$TS/vendor" ]; then
  mkdir -p web/vendor
  cp -r "$TS/vendor/." web/vendor/
  echo "copied tree-sitter assets → web/vendor/"
fi

# 4. msgpack ESM → web/vendor/msgpack/ for the WebTransport RPC client (web/rpc.mjs).
#    Required, not optional: worker.mjs statically imports rpc.mjs, which statically
#    imports vendor/msgpack — so the Worker fails to load without it even in serverless
#    OPFS mode. Vendored from the web/ devDependency rather than committed (web/vendor is
#    gitignored, regenerated like the tree-sitter assets). Self-heal like the tree-sitter
#    step: populate web/node_modules when absent (e.g. on Netlify, where nothing runs the
#    web install). Skip Playwright's browser binaries — the other web devDep is the test
#    harness, irrelevant to the build. Multi-file ESM (a utils/ subdir): copy the whole
#    dist.esm tree, then drop the .d.ts/.map/tsbuildinfo the browser never imports.
MSGPACK_SRC="web/node_modules/@msgpack/msgpack/dist.esm"
if [ ! -d "$MSGPACK_SRC" ]; then
  echo "installing web deps for @msgpack/msgpack (one-time)…"
  ( cd web && export PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1
    { [ -f package-lock.json ] && npm ci || npm install; } )
fi
[ -d "$MSGPACK_SRC" ] || {
  echo "error: $MSGPACK_SRC missing after web install — the Worker can't load without it" >&2
  exit 1
}
rm -rf web/vendor/msgpack && mkdir -p web/vendor/msgpack
cp -r "$MSGPACK_SRC/." web/vendor/msgpack/
find web/vendor/msgpack \( -name '*.d.ts' -o -name '*.map' -o -name '*.tsbuildinfo' \) -delete
echo "copied @msgpack/msgpack → web/vendor/msgpack/"

# 5. Build info → web/vendor/build-info.js. `:TSInstall markdown` fetches the committed
#    prebuilt parsers (treesitter/prebuilt/, which no npm package publishes) from bemtvi's
#    repository through jsDelivr, at the last commit that changed them: a commit any
#    pushed tree has on GitHub, unlike a version tag that may not exist yet. Outside a git
#    checkout it's empty, and that install says so rather than guessing.
PREBUILT_COMMIT=$(git log -1 --format=%H -- treesitter/prebuilt/markdown.wasm \
  treesitter/prebuilt/markdown_inline.wasm 2>/dev/null || true)
[ -n "$PREBUILT_COMMIT" ] || echo "warn: no git history for treesitter/prebuilt/ — :TSInstall markdown will fail in this build"
mkdir -p web/vendor
printf '// Generated by build.sh. Not committed.\nexport const PREBUILT_COMMIT = %s;\n' \
  "\"$PREBUILT_COMMIT\"" > web/vendor/build-info.js
echo "wrote web/vendor/build-info.js (prebuilt parsers @ ${PREBUILT_COMMIT:-none})"

# This is the **standard editor** build: no Pyodide, and `build-config.js` stays `localHost:
# false`, so the Worker never installs the local process host. The python demo is a *separate*
# build — `build-demo.sh` — which assembles its own self-contained site (Pyodide + the local
# host) into demo-site/. Drop any Pyodide a previous demo build may have left in the shared
# vendor dir, so the standard site is clean.
rm -rf web/vendor/pyodide

echo
echo "built dist/eh.mjs (standard editor) — run the harness:  node harness.mjs"
echo "for the python demo site, run:  ./build-demo.sh"
