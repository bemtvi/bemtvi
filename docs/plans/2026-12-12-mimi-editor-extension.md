# The editor as a mimi extension (`MIMI_BTV_editor`)

**Status:** done (2026-12-12), phases 1–4b. Branch `mimi-editor-extension`. The
scope is the extension and its examples; porting a host onto it is that host's work.

**Goal.** Any app on mitsuami's C API (mimi: C, C++, mitsuamia's C#, any language
with bindings generated from `mimi.xml`) can put a bemtvi editor in its window as an
ordinary node, drive it, and hear from it, without writing Rust. bemtvi ships this
as `MIMI_BTV_editor`, an extension in the sense of mitsuami-ffi's `DESIGN.md` §10:
a crate, `bemtvi-mitsuami-ffi`, that a host's C library lists in
`mitsuami_ffi::extensions![…]` beside mitsuami's own and extras'. SourceGit's port
is the first host that will use it, and can then drop the C ABI its
`sourcegit-codeview` crate carries for the editor; that port is the port's own work,
outside this plan.

## Where things are today

- **bemtvi exports no C API.** Embedding is Rust-only: `bemtvi-mitsuami`'s `Editor`
  is a mitsuami `View` an app mounts, and `EditorHandle` drives it (`command`,
  `exec_lua_with`, `open`, `focus`, `request_quit`, `quit_now`, `close`). Its
  `EditorEvent::Host { name, payload }` carries `btv.host.send`.
- **The C surface lives in the SourceGit port**
  (`sourcegit/mitsuami/codeview`, crate `sourcegit-codeview`, a `cdylib`). It
  exports `sourcegit_codeview_create(config, file, on_event, user) -> u32`,
  `sourcegit_codeview_call(id, module, function, json, done, user)` and
  `sourcegit_codeview_command(id, command)`, written against mitsuami's *old* ABI
  (`MitsuamiStr`, `extend::{guard, keep, string, ui}`, `u32` node ids, `bool`
  returns, raw `extern "C" fn` callbacks with a `void *user`). mimi removes all of
  that, so it has to be rewritten whatever we do; writing it once in bemtvi means
  the next host gets it for free.
- **mitsuami 3 is a pre-release.** mimi is on mitsuami's `c-api` branch
  (3.0.0-alpha.1); `mitsuami-ffi` and `mitsuami-ffi-gen` are `publish = false`
  "until the ABI settles". mitsuami-extras builds on it as
  `mitsuami = "3.0.0-alpha.1"` with `[patch.crates-io]` to the `c-api` git branch,
  and `mitsuami-ffi` by git.

## Constraints that shape the plan

- **One mitsuami core per process.** The extension's `mitsuami` must be the one
  `mitsuami-ffi` is built on, so the *whole* workspace (`bemtvi-gpu`,
  `bemtvi-mitsuami`, `bemtvi-gui`) moves to mitsuami 3 together. A pre-release is
  `=`-pinned (CLAUDE.md, dependency versions); the git source is locked to a
  revision in `Cargo.lock`, as extras does.
- **Publishing waits for mitsuami 3.0.** A git dependency can't go to crates.io, so
  this branch doesn't land on `main` while mitsuami is unreleased, or lands with
  the move to 3.0 only once mitsuami publishes it. `bemtvi-mitsuami-ffi` stays
  `publish = false` until `mitsuami-ffi` is published.
- **The extension is generic.** Nothing SourceGit-specific: no host name, no config
  path, no JSON-RPC convention of its own. Those stay in the port.
- **Remote is tier-1.** A host can point the editor at a daemon
  (`SessionOptions::connect`) as well as an in-process server.
- **No silent stubs.** Every unsupported option or call fails with a `MimiResult`
  and a debug-messenger message naming it, never a no-op.

## The API

The names follow mimi's rules (`DESIGN.md`): verbs first, the `BTV` vendor suffix,
structs with `type`/`next`, `MimiResult` from every call that can fail, strings in
as NUL-terminated UTF-8, out by the two-call idiom.

- **Tag and number.** Vendor tag `BTV` ("bemtvi <https://github.com/bemtvi>"),
  extension `MIMI_BTV_editor` = **11**, reserved in mitsuami's
  `registry/reservations.toml` (`6e32c83`): our values are 1000010000–1000010999.
- **Create** (built in phase 2). `mimiCreateEditorBTV(MimiInstance,
  const MimiEditorCreateInfoBTV *, MimiNode *editor)`. The create info has `parent`
  and `userData` as the core's do, then the session. mimi wants an extension's own
  enum values inside its thousand, so a zero can't be a default there; what picks a
  preset is therefore a flag, and a zeroed create info is a normal editor that reads
  no config and persists nothing:
  - `flags` (`MimiEditorCreateFlagsBTV`): `VIEWS_ONLY` (the single-file preset;
    with `file` it's single-file), `AUTOFOCUS`, `NATIVE_DIALOGS`, `USER_CONFIG`,
    `USER_SHADA`. Unknown bits are refused;
  - `configDir`: the app's config directory (`Config::Dir`); empty, the user's with
    `USER_CONFIG`, else `Config::None`. Both at once is refused;
  - `file`: the file opened, or with `VIEWS_ONLY` the one it's locked to;
  - `shadaNamespace`: a store of the app's own; empty, the user's with `USER_SHADA`,
    else nothing persisted. Both at once is refused;
  - `hostName`: what `btv.host.name()` reports;
  - `enabledCommandNames` / `disabledCommandNames` with their counts (disabled first,
    then given back);
  - `label`: the surface's accessible name.

  A session that can't start (a namespace that isn't a safe name) is
  `MIMI_ERROR_INITIALIZATION_FAILED`. Chained structs will carry what's rarer, so the
  create info keeps its shape: `MimiEditorConnectInfoBTV` (a daemon, `ConnectTarget`)
  and `MimiEditorGuiConfigBTV` (font, …), neither built yet; today any chained struct
  is refused. The node is the editor's `GpuSurface`, a `MimiNode` like any other:
  the core's functions place, size, focus and destroy it, and destroying it stops
  its editor.
- **Drive it** (verbs first, as mimi's names are):
  - `mimiRunEditorCommandBTV(MimiNode, const char *command)`: an ex command, whatever
    mode the editor is in; an empty one is refused;
  - `mimiOpenEditorFileBTV(MimiNode, const char *path)`: `:edit` with the path
    escaped;
  - `mimiRequestEditorQuitBTV(MimiNode)` (`:qa`, refused with `E37` while unsaved)
    and `mimiQuitEditorBTV(MimiNode)` (`:qall!`, the exit sequence run);
  - on an editor that has quit, each is `MIMI_ERROR_EDITOR_EXITED_BTV` (-1000010001);
    on a node that isn't an editor, `VALIDATION_FAILURE` (`…-editor-kind`);
  - `mimiExecuteEditorLuaBTV(MimiNode, const char *code, const char *argsJson,
    void *userData, MimiRequest *request)` (phase 3): runs `code` with the JSON array
    `argsJson` as its `...`, and answers once, as
    `MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV` (1000010200: `resultJson` on
    `COMPLETED`, `message` on `FAILED`), with the chunk's value, or what it raised. A
    chunk that returns a promise is answered with what the promise settles to (see
    *Awaiting a promise* below). A host's own call convention (SourceGit's
    `require(module)[fn](json)`) is just the `code` it passes.
- **Hear from it.** Node events (101–199 in the range), each starting with
  `MimiEventDataNodeHeader`, so `mimiGetEventNode` and `userData` work:
  - `MIMI_TYPE_EVENT_DATA_EDITOR_MESSAGE_RECEIVED_BTV` (1000010101): `name` and
    `payloadJson`, from `btv.host.send` (and `btv.host.forward`'s `changed` /
    `wrote`);
  - `MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV` (1000010102): the editor quit (`:qa`, or
    its server went away). The node stays until the app destroys it, as a window the
    user closes does, so the app decides what goes (a pane, a tab).
  
  Neither is sent once the node is destroyed: `NODE_DESTROYED` is the last event
  that names it. To end an editor cleanly (exit sequence, shada written), an app
  quits it and destroys the node at `EXITED`; destroying it outright stops it
  without the exit sequence.
- **JSON at the boundary.** Values cross as JSON text: every language parses it, and
  it keeps the C API from mirroring msgpack. The msgpack→JSON conversion (today
  `to_json` in sourcegit-codeview) moves into the crate. A value JSON can't hold
  (binary, a non-string map key) is converted the way `to_json` does it now and
  the rule is written in the header's doc comment.

### Answers to an async call: `extend::request`

`mimiExecuteEditorLuaBTV` answers as a mimi one-shot request (`MimiRequest`,
`mimiCancelRequest`, exactly one answer), the way an alert does. `mitsuami_ffi::extend`
had no way for an extension to make one, so it was added upstream rather than
invented here (CLAUDE.md, *fix at the canonical layer*): mitsuami `c-api` commits
`f7428de`, `1e7775d`, `6e32c83` (2026-12-12; local to the mitsuami checkout until
pushed).

```rust
pub fn request<T: 'static>(
    ui: &Ui,
    user_data: *mut c_void,
    request: Option<&mut MimiRequest>,
    node: Option<MimiNode>,
    waiting: impl Future<Output = T> + 'static,
    answer: impl FnOnce(Answered, Option<T>) + 'static,
) -> Result<()>
pub struct Answered { pub request: MimiRequest, pub user_data: *mut c_void, pub outcome: MimiRequestOutcome }
```

- `waiting` runs on the instance's thread; `answer` is called exactly once, never
  inside the call: `Some(value)` with `COMPLETED` when the future finishes (we set
  `FAILED` ourselves when the chunk raised), or `None` with `CANCELLED` on
  `mimiCancelRequest`, on `node` being destroyed (we pass the editor), or on the
  instance ending; the future is dropped then. The handle is `HANDLE_INVALID`
  after the answer; a node already gone makes the call fail with it.
- Called inside `extension_api`, which refuses it while the extension isn't enabled.
- In `answer`, the extension sends its own event with `extend::emit`. Answer events
  are numbered 200–299 in their range (ours: `base() + 200`), and each starts like
  `MimiEventDataRequestHeader` (`type`, `next`, `request`, `userData`, `outcome`)
  before its own fields: ours, `MimiEventDataEditorLuaAnsweredBTV`, adds
  `resultJson` and `message`. `mimiGetEventRequest` reads that header from any event.
- The making call's doc comment says `/// @answer MIMI_TYPE_EVENT_DATA_…_BTV` and
  `/// @param request optional`; the generator writes `answer=` and checks it names
  an answer event. Ours is the first extension fragment to use `@answer`, so phase 4
  is where that check first runs on a real one.

### Awaiting a promise: `btv_exec_lua`

`btv` is promise-only: a buffer write, any `btv.fs` call, every LSP verb returns a
promise. `nvim_exec_lua` answers as the chunk returns, so a chunk ending in one gave
the app the promise's internals (`{"_state":"pending"}`). Phase 3 added
`btv_exec_lua`, the same call, awaiting: when the chunk returns one of `btv`'s
promises (`btv._exec_settle` subscribes it), the server holds the RPC reply and sends
it as the promise settles (`btv._exec_answer` → `LuaRuntime::take_exec_answers`,
drained with the other Lua effects), a rejection as an `E5108` error. The client's
`exec_lua` uses it, so `EditorHandle::exec_lua` and the C call both await;
`nvim_exec_lua` stays neovim's. RPC is native only (a daemon serves it too); the wasm
edit-host is driven through its own FFI (`eh_exec_lua`), which this doesn't touch.

## Phases

Each phase is committed and paused for review.

1. **bemtvi on mitsuami 3.** `mitsuami` and `mitsuami-test` to `=3.0.0-alpha.1`
   with `[patch.crates-io]` to mitsuami's `c-api` branch (as extras does), locked.
   Adapt to the breaks (64-bit `NodeId`; `Services` taking a `DialogId` and
   `dismiss`; the headless backend refusing props a kind doesn't take;
   `KeyboardGrab` focusing only a surface that's in a window). Done when
   `cargo test --workspace`, the clippy run and the `bemtvi-mitsuami` embed tests
   pass, and `bemtvi-gui` runs, on GTK at least.
2. **The extension, create and drive** (done). New crate `crates/bemtvi-mitsuami-ffi`
   (`rlib`), written with `mitsuami_ffi::extend` alone: the `EXTENSION` static
   (number 11), `mimiCreateEditorBTV`, run / open / request-quit / quit, the two
   events, destroying the node stopping the editor. The `links` key and build script
   come with the header in phase 4. Tests: `tests/ffi.rs` on mitsuami's own harness
   (`harness = false`), black-box through the C functions against a headless
   instance. With no `exec_lua` yet, a test reads the editor back by running
   `:lua btv.host.send(…)` and taking the message event: commands editing the buffer,
   messages with their JSON and `userData`, a file opened by an awkward path, a
   config directory's `init.lua` running, the views-only preset locking the file and
   `enabledCommandNames` giving `:lua` back, `disabledCommandNames` taking `:normal`
   away, `:qa` refused while unsaved, `EXITED` once per quit, `EDITOR_EXITED` after,
   destroying the node ending the editor's threads with `NODE_DESTROYED` last, and
   every validation failure returning its code and message id. Mutation-tested: no
   `EXITED`, ignored command lists, an unescaped `:edit`, an ignored config dir, a
   map never cleaned and a wrong `userData` each fail their test.
3. **`exec_lua` as a request** (done), on `extend::request` (above), and the
   server awaiting a returned promise (below). Tests: the value as JSON with the
   arguments as `...`, a promise answered ticks later, a buffer write answered once it
   lands, a raise as `FAILED`, the app cancelling and the node going first as
   `CANCELLED`, one answer each, a finished handle not cancellable, and malformed code
   or arguments refused; on the server, `btv_exec_lua` with a timer-settled promise,
   a rejection, out-of-order answers, a promise that never settles not holding the
   editor up, and `nvim_exec_lua` unchanged. Mutation-tested on both sides.
4. **Header and registry** (done).
   `include/mitsuami/mitsuami_btv_editor.h` and `registry/mimi_btv_editor.xml`,
   generated by `mitsuami-ffi-gen` from the source; `tests/header.rs` fails when either
   is stale (`MITSUAMI_UPDATE_SNAPSHOTS=1` writes them), and the generator compiles the
   header as C and C++. It's the first extension fragment with `@answer`, which the
   generator checks; every node parameter says its kinds (`made=` for the editor,
   `kind=MIMI_NODE_KIND_GPU_SURFACE` for what the create call makes), and every call
   lists `FUNCTION_UNSUPPORTED`. `links = "bemtvi-editor"` and `build.rs` give packaging
   crates the header and fragment (`DEP_BEMTVI_EDITOR_INCLUDE`, `…_REGISTRY`), as extras
   does. The runnable example is `examples/editor.c` (an editor in a window, buttons
   that run a command, run Lua and send a message, quit and close handled), its host
   library `examples/editor_library.rs` (a `cdylib` listing the extension, as libmitsuami
   is built), and `examples/run-editor.sh`, which builds both and runs it. It compiles
   and links with `-Wall -Wextra -pedantic -Werror` as C99 and C11 (moved and checked
   automatically in 4b).
4b. **The example in mimi's wrappers** (done). An app writes mitsuami's wrappers,
   `mitsuami_helpers.h` (C) or `mitsuami.hpp` (C++), not the bare ABI. libmitsuami
   generated them only for the library it builds, and the editor can't be in it, so
   libmitsuami made its generator a crate any library's build script calls with its
   registry fragments (libmitsuami-gen, at libmitsuami 2154160). The example is now its
   own package, `crates/bemtvi-mitsuami-ffi-example`: a `cdylib` (`libbemtvi_editor`)
   listing the extension, whose build script gathers the C API's headers, the
   editor's, and the generated wrappers for both into one include folder. It holds
   the same app three ways: `editor.c` with the C helpers (`mimiEditorBTV(…)`, the
   `mimiEventAs…` casts), `editor.cpp` with `mitsuami.hpp` (`mimi::EditorBTV`, a
   `mimi::GpuSurface`, and lambdas), and `editor_raw.c` on the bare API. `run.sh
   [c|cpp|raw] [file]` builds and runs one. Its `examples` test compiles the C ones
   with mitsuami-ffi-gen's `check_syntax` (C99, C11) and the C++ one as C++20 (the
   form `mitsuami.hpp` is written for), warnings as errors, then runs the Clang static
   analyzer on each (`clang-analyzer-*` as LLVM ships it, every finding an error).
   Their layout is Google's clang-format style, which the pre-commit hook checks.
   Upstream fixes this needed, all made: `check_syntax` taking several include
   folders, `*/` refused in a doc comment, `FUNCTION_UNSUPPORTED` listed on every
   extension command, the core's enums as `typedef int32_t` (an extension's values
   were out of the enum's range: `-Wswitch` and the analyzer's enum-cast check
   refused them), the flag bits named `MimiEditorCreateFlagBitsBTV`, and libmitsuami's
   helpers' bounded `vsnprintf` kept off the analyzer.

Out of scope: moving SourceGit's code view onto the extension (its
`sourcegit-codeview` library listing `mitsuami_extras_ffi`, `bemtvi_mitsuami_ffi` and
the platform extensions, and `Views/CodeView.cs` on the generated API). That's the
port's own work, in its repository.

## Open questions

- **How much of `EditorHandle` goes in v1.** `focus`, `has_focus` and
  `is_running` have obvious C forms; the window hooks (`on_window_maximize`,
  `…_position`, `…_sizing`) are `bemtvi-gui`'s and a C host owns its window, so
  they're left out unless someone asks.
- **When this reaches `main`.** Kept on this branch until mitsuami 3.0 is on
  crates.io, or landed earlier with the workspace on the git pin (which holds back
  publishing bemtvi's crates meanwhile).

## Since: a plug-in (2026-12-13, branch `runtime-extensions`, not committed)

mitsuami's C API takes extensions as libraries of their own now, loaded as an app runs
(its `DESIGN.md` §10, on mitsuami's `runtime-extensions-audit` branch), and
`MIMI_BTV_editor` is one: `bemtvi-mitsuami-ffi` builds `libmimi_btv`, which a library
with the C API (libmitsuami) loads from `mitsuami/extensions` beside it. What's above
about a host's library listing the crate no longer holds.

- It's written on the C API alone (mitsuami-sys), so it has no mitsuami in it and can't
  use `bemtvi-mitsuami`'s view: `src/host.rs` is that view's glue done on C calls, over
  the same `bemtvi-gpu` client. The view stays, for apps on mitsuami's Rust API.
- Its tasks became the library's calls: the IO thread's wake is `mimiPostCallback`, the
  paint loop and the deadlines are one-shot timers with listeners, a Lua chunk's future
  is polled from a posted callback, and dialogs and the clipboard are requests whose
  answers come to listeners of its own.
- It draws through the platform's surface extension, which it names as used, so an
  instance that enables the editor has it: the app's code didn't change.
- Its 12 tests pass as a host that builds and loads the plug-in (headless, Linux); the
  three examples compile against its header, which gives C each function as an inline
  call. `run.sh` puts the plug-in beside the examples' library.
- On GTK on Wayland (a headless sway, `MITSUAMI_NATIVE=1 MITSUAMI_SHOW_WINDOWS=1`) its
  13 tests pass, `draws_on_its_surface_where_theres_one` among them (the renderer is
  built on the surface's Wayland handles), and `run.sh c <file>` shows the editor with
  the file. GTK's private test display (Broadway) has no GPU surface, so the editor
  runs without a renderer there, as headless. The X11, AppKit and Win32 handles
  (`src/surface.rs`) are untried.

## Next: one editor view on both sides of the calls (mitsuami's seam, step 5)

mitsuami's seam (its `DESIGN.md` §14, "The seam") makes the `Ui` a view builds on a
handle over operations, with two sides that carry them out: the core, and the calls
(`mitsuami-calls`: `Calls::start(api, instance)`, a `Ui` over `mimi*`, for a plug-in).
Then `bemtvi-mitsuami`'s view is the plug-in's editor too, and `src/host.rs`, the
second host, goes. mitsuami-agent coordinates the seam; bemtvi's part is this step.

1. **`bemtvi-mitsuami` without a core.** It builds on `mitsuami-model`,
   `mitsuami-widgets` and `mitsuami-reactive` instead of `mitsuami`, so a plug-in can
   link it ("a plug-in has the reactive layer in it, its own copy … It has no core in
   it"). `bemtvi-gui` and the embed tests keep `mitsuami`, whose types are the same
   ones re-exported. Nothing else changes; its suites are the check.
2. **The plug-in on the view.** `mimiCreateEditorBTV` builds `Editor` on one
   `Calls::start` `Ui` per instance, in a reactive scope of its own, and returns its
   node. What stays the plug-in's: checking the create info and starting the session,
   the app's `userData` and parent, the two events (`EDITOR_EXITED_BTV` from
   `on_exit`, `EDITOR_MESSAGE_RECEIVED_BTV` from `on_event`), its record of the
   instance's editors (a node another instance reaches isn't one), and ending the
   scope when the node is destroyed. The C signatures and registry don't change; the
   14 `ffi` tests are the check.
3. **Gaps go upstream.** What the calls can't carry yet (`Calls::gaps()`, the debug
   messenger's `MIMI-calls-gap`) goes to mitsuami-agent with what the editor needs
   from it, and is closed in mitsuami's `c-api`, not worked around here.

**Done (2026-12-14).** Both parts landed: `bemtvi-mitsuami` without a core, then the
plug-in on its view over `Calls` (`src/host.rs` is the plug-in's part alone, and
`src/surface.rs` is gone; the calls' side acquires the surface and builds its handles).
The gaps it found were closed in mitsuami's `c-api` (surface events and handles, window
activity, the text cursor, dialogs and the clipboard as futures, `mimiSetNodeUserData`,
one `Ui` per instance). The 14 `ffi` tests pass headless and on GTK on Wayland, where it
draws (a headless sway with `WLR_RENDERER=gles2`: with `pixman` no renderer can present,
the old host's no more than this one; and with floating windows, as sway tiles them).

**Where it has run, on the calls (2026-12-14).** The `ffi` tests and the examples, at
8037c83b, on mitsuami's platform sessions: macOS natively on AppKit (14/14, drawing on
the surface; the examples as C99, C11 and C++20 with `-Werror`, clean under clang-tidy)
and Windows on WinUI (13/13 at 05ab6427, headless and native, drawing on the surface;
the examples under MSVC). 13 is Windows' full count: `refuses_a_path_that_isnt_utf8` is
Unix-only, so 14 is the count elsewhere. Windows' one failure before that was the test's
own file name, which Windows refuses (`|`): it opens `a b%#.txt` there now. X11 remains
untried.

**Since then (2026-12-28).** `ffi` has 20 tests (19 on Windows). They pass headless and
natively on GTK, Kirigami, AppKit, WinUI and Win32 (this last with `MITSUAMI_BACKEND=win32`
and `--features mitsuami/win32-fallback,mitsuami-test/win32-fallback`). `bemtvi-gui` builds both Linux toolkits
(`gtk-kde`) and both Windows ones (`win32-fallback`), and has been typed in by hand on
WinUI and on Win32. The plug-in hasn't been drawn on X11.

**The client's clock (done 2026-12-22).** `bemtvi-gpu`'s client takes its time from its
host: `Client::new` is given a `Clock`, and everything it times reads that one (the
`'timeoutlen'` flush, the caret's blink, a drag's auto-scroll, a skipped frame's repaint,
the scroll slide, an image's retry). The mitsuami view gives it the UI's own
(`Ui::now`), which its timer task sleeps on: real time in an app, `mimiGetInstanceTime`
on the calls' side, and the hand-moved clock under mitsuami-test. Before, the client read
the system's clock, so a test had to sleep in real time and `advance` to meet a deadline;
now `advance` alone does. The TUI has its own loop and keeps real time.
