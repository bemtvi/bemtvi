# Browser editor

bemtvi runs the **real editor — entirely in a browser tab, with no server**. Not a
cut-down demo or a syntax-highlighted textarea: `bemtvi-core` **plus the PUC Lua 5.4
VM plus the production server tick** (autocmds, mirrors, the redraw projection — the
same keystroke path the native server drives) compile to WebAssembly and run
client-side. Your `init.lua` sources, your keymaps and autocmds fire, files open and
save — all in the tab.

Because the editing engine is local, typing has **zero round-trips**: motions,
operators, undo, and Lua all run in the page. Only the filesystem — and processes, in
daemon mode — ever crosses a wire, and even the filesystem can be the browser's own
storage. It's the [edit-host split](edit-host-split.md) taken to its limit: the local
half is a browser tab; the fs/process half is the browser's storage or a remote
daemon.

## What runs

- **The whole editor** — core + the full Lua VM + the server tick, in a Web Worker.
- **Your config** — `init.lua` is read from the browser's storage at boot and sourced
  through the real path, so options, keymaps, autocmds, user commands, and highlights
  all apply.
- **Files persist** — `:e` / `:w` open and save real files (see [Files](#files)),
  surviving a reload.
- **Syntax highlighting** — done JS-side via web-tree-sitter. A small set of grammars is
  bundled for offline use (rust, lua, json, javascript, typescript, python, markdown);
  `:TSInstall <lang>` fetches any other prebuilt grammar on demand and caches it
  (`<lang>@<version>` picks an npm version or dist-tag; see
  [Installing treesitter grammars](treesitter-install.md)).
  Embedded content highlights too, through each grammar's `injections.scm`: markdown's
  prose is parsed by the `markdown_inline` grammar the block grammar injects, and the code
  inside a ` ```lang ` fence by that language's own.

## What's different from native

| | In the browser |
| --- | --- |
| **Plugins** | `init.lua` is **one self-contained file** — a `require` through `package.path` doesn't resolve (the runtimepath is empty and storage reads are async). Multi-file plugins ship by **amalgamation**: `web/amalgamate-plugins.mjs` bundles a plugin tree into one chunk registering each module in `package.preload`, so `require` resolves from memory. |
| **LSP** | Works both ways. A language server compiled to JS/wasm runs **serverlessly** in a Worker (the python demo ships basedpyright); a real native server runs **over the daemon** (WebTransport). Both ride the same off-tick LSP seam as native. With neither a wasm server nor a daemon, a configured server fails loud, not silently. |
| **Native tree-sitter** | The in-process parser is gated off the build; highlighting uses the JS-side web-tree-sitter path instead. |
| **Processes** | Serverless there is no process host: a spawn (`btv.run` / `btv.run_stream`) completes loud with a spawn-failure exit (`code = -1`) — real processes need **daemon mode** (see [Files](#files)). |
| **Hosting** | Requires **cross-origin isolation** (COOP/COEP) for the `SharedArrayBuffer`. Without it, input still works but timers (`btv.timer` / `vim.defer_fn`) don't fire. |

Anything unavailable **fails loud** with a named error rather than faking a result —
the same no-silent-stubs rule the rest of bemtvi follows.

## Files

The browser is the filesystem, three ways — all riding the same off-tick fs seam the
native edit-host split uses, so only the transport differs:

- **OPFS (default, serverless).** `:e` / `:w` persist to the browser's Origin Private
  File System, and `:e <dir>` lists it. Your `init.lua` and shada live there too, so
  edits and config survive a reload.
- **Real local files.** The **File System Access API** backs `:eo` / `:wo` (and a bare
  `:w` on a bound path) — pick a real file or directory on disk through the browser's
  permission picker.
- **A real daemon.** Open the page with `?daemon=bemtvi://HOST:PORT/TOKEN?cert=HASH`
  (the string `bemtvi --daemon --listen` prints), or dial it at runtime with
  `:connect bemtvi://…`, and `:e` / `:w` operate on the **daemon's** filesystem over
  **WebTransport** (HTTP/3 / QUIC). Editing still happens entirely in the tab — only
  fs crosses the wire. Having no local disk, the browser is **always remote-config**:
  it runs the **daemon's** config + plugins (fetched over the wire), where a native
  client would default to local. Because a link can name any daemon, a `?daemon=` from
  the page URL connects only after you approve it in a prompt that shows `HOST:PORT` and
  the cert hash; the page remembers the approval for that address and cert, and
  declining keeps the tab local. A daemon session's shada (registers, history, marks,
  plugin state) is its own OPFS blob, one per daemon address, so a daemon's config never
  sees the local session's state or another daemon's. Daemon mode also brings
  **async processes** (`btv.run` / `btv.process`), **`:terminal`**, and **LSP** over
  the wire — the daemon's real language servers, driven from the tab. A dropped
  WebTransport link **auto-reconnects** (the tab's editor is local, so your buffers
  survive): the Worker re-dials underneath the seams and re-syncs them — re-opening LSP,
  re-arming watches, and re-statting open files (a change made while disconnected is
  caught) — exactly like the native clients. `btv.daemon.status()` reports the link state,
  and `:disconnect` / `:reconnect` drop the link and dial it again, as natively.

## Run it locally

```sh
cd crates/bemtvi-edithost
./build.sh                  # cargo → em++ link → dist/eh.{mjs,wasm} + tree-sitter assets
cd web && npm install       # once: Playwright + chromium
node serve.mjs              # a cross-origin-isolated (COOP/COEP) dev server
# open http://localhost:8088/web/
```

`node harness.mjs` is a headless Node smoke test (feeds `ihello<Esc>`, asserts the
lines and a real redraw); the `verify-*.mjs` scripts drive the real wasm editor in a
headless browser (renderer, OPFS, the local-file picker, daemon mode, …).

## How it works (in brief)

- **A Web Worker owns the editor.** `web/worker.mjs` is the single `!Send` thread
  holding core + Lua; it loads the wasm module (`dist/eh.mjs`) and runs the production
  tick. The UI thread (`web/index.html`) paints the server `redraw` frame as
  **HTML/CSS** — a per-cell-span DOM renderer (windows, gutter, status/tabline, pmenu,
  cursor shapes, smooth scroll) — and translates `KeyboardEvent`s to vim key-notation.
  The two talk over `postMessage` and a shared ring.
- **One wait drives input *and* timers.** When cross-origin isolated, the Worker parks
  on `Atomics.wait` over a `SharedArrayBuffer` input ring, waking on a keystroke **or**
  the next timer deadline — so `btv.timer` / `vim.defer_fn` fire without Asyncify, one
  mechanism. (Without isolation it falls back to a `postMessage` loop where timers
  don't fire.)
- **Interop is emscripten `ccall`/`cwrap`, not wasm-bindgen** — it links the C lua54
  backend + vim-regex, so the final link is `emcc`. `src/lib.rs` exports `eh_input` /
  `eh_exec_lua` / `eh_redraw_json` / the fs legs / … and the redraw returns as JSON.
- **It's agent-drivable.** The page exposes a `window.__bemtvi` hook (`feed` / `mouse` /
  `execLua` / `lines` / `frame`) so a headless browser (Playwright) can feed keys and
  assert on state — the same black-box style as the native test harness.
- **Built outside the workspace.** It targets `wasm32-unknown-emscripten` and links C
  via `emcc`, so it sits in the root `Cargo.toml`'s `[workspace] exclude` (a host
  `cargo build --workspace` never touches it) and pins its own deps. Deployed as static
  files (`netlify.toml`); the one hard requirement is cross-origin isolation.

## See also

- [The edit-host split](edit-host-split.md) — the same split reached natively, with
  the editor local and an `bemtvi --daemon` serving fs / processes over ssh or QUIC.
- [Architecture → the web build](../architecture/overview.md#the-web-build--a-fully-client-side-webassembly-editor)
  — the crate layout and the full redraw/interop projection.
- [The edit-host & browser-Lua plan](https://github.com/bemtvi/bemtvi/blob/main/docs/plans/2026-06-09-edit-host-and-browser-lua.md) —
  the design and its phased implementation.
