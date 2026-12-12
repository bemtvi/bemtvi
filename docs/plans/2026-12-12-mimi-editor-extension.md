# The editor as a mimi extension (`MIMI_BTV_editor`)

**Status:** planned (2026-12-12). Branch `mimi-editor-extension`.

**Goal.** Any app on mitsuami's C API (mimi: C, C++, mitsuamia's C#, any language
with bindings generated from `mimi.xml`) can put a bemtvi editor in its window as an
ordinary node, drive it, and hear from it, without writing Rust. bemtvi ships this
as `MIMI_BTV_editor`, an extension in the sense of mitsuami-ffi's `DESIGN.md` §10:
a crate, `bemtvi-mitsuami-ffi`, that a host's C library lists in
`mitsuami_ffi::extensions![…]` beside mitsuami's own and extras'. SourceGit's port
is the first user; its `sourcegit-codeview` crate stops carrying its own C ABI for
the editor.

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
- **Create.** `mimiCreateEditorBTV(MimiInstance, const MimiEditorCreateInfoBTV *,
  MimiNode *editor)`. The create info has `parent` and `userData` as the core's do,
  and the session:
  - `config`: a config directory (`Config::Dir`), or `NULL` for the user's own
    (`Config::User`);
  - `mode`: `MIMI_EDITOR_MODE_NORMAL_BTV`, `…_SINGLE_FILE_BTV` (with `file`),
    `…_VIEWS_ONLY_BTV` (`SessionOptions::single_file` / `views_only`);
  - `shada`: global, off, or a namespace;
  - `host`: what `btv.host.name()` reports;
  - `enabledCommands` / `disabledCommands` (arrays with counts);
  - flags: native dialogs, autofocus;
  - `label`: the surface's accessible name.

  Chained structs carry what's rarer, so the create info never has to change shape:
  `MimiEditorConnectInfoBTV` (a daemon to connect to, `ConnectTarget`),
  `MimiEditorGuiConfigBTV` (font, …) when a host needs it. The node is a
  `MimiNode` like any other: the core's functions place, size, focus and destroy
  it, and destroying it stops its editor (`EditorHandle::close`).
- **Drive it.**
  - `mimiEditorCommandBTV(MimiNode, const char *command)`: an ex command, whatever
    mode the editor is in.
  - `mimiEditorOpenBTV(MimiNode, const char *path)`.
  - `mimiEditorRequestQuitBTV(MimiNode)` (`:qa`, refused with `E37` while unsaved)
    and `mimiEditorQuitNowBTV(MimiNode)` (`:qall!` with the exit sequence).
  - `mimiEditorExecLuaBTV(MimiNode, const char *code, const char *argsJson,
    void *userData, MimiRequest *request)`: runs `code` with the JSON array
    `argsJson` as its `...`, and answers once with the chunk's return value as JSON,
    or the error it raised. A host's own call convention (SourceGit's
    `require(module)[fn](json)`) is just the `code` it passes.
- **Hear from it.** Events in the extension's range, each starting with
  `MimiEventDataNodeHeader` (so `mimiGetEventNode` and `userData` work):
  - `MIMI_TYPE_EVENT_DATA_EDITOR_HOST_MESSAGE_BTV`: `name` and `payloadJson`, from
    `btv.host.send` (and `btv.host.forward`'s `changed` / `wrote`);
  - `MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV`: the editor quit (`:qa`, or its server
    went away). The node stays until the app destroys it, as a window the user
    closes does, so the app decides what goes (a pane, a tab).
- **JSON at the boundary.** Values cross as JSON text: every language parses it, and
  it keeps the C API from mirroring msgpack. The msgpack→JSON conversion (today
  `to_json` in sourcegit-codeview) moves into the crate. A value JSON can't hold
  (binary, a non-string map key) is converted the way `to_json` does it now and
  the rule is written in the header's doc comment.

### Answers to an async call: `extend::request`

`mimiEditorExecLuaBTV` answers as a mimi one-shot request (`MimiRequest`,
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

## Phases

Each phase is committed and paused for review.

1. **bemtvi on mitsuami 3.** `mitsuami` and `mitsuami-test` to `=3.0.0-alpha.1`
   with `[patch.crates-io]` to mitsuami's `c-api` branch (as extras does), locked.
   Adapt to the breaks (64-bit `NodeId`; `Services` taking a `DialogId` and
   `dismiss`; the headless backend refusing props a kind doesn't take;
   `KeyboardGrab` focusing only a surface that's in a window). Done when
   `cargo test --workspace`, the clippy run and the `bemtvi-mitsuami` embed tests
   pass, and `bemtvi-gui` runs, on GTK at least.
2. **The extension, create and drive.** New crate `crates/bemtvi-mitsuami-ffi`
   (`rlib`, `links = "bemtvi-mitsuami"` for its header and registry fragment, as
   extras' `links` gives packaging crates theirs), written with
   `mitsuami_ffi::extend` alone. The `EXTENSION` static, `mimiCreateEditorBTV`,
   command / open / quit, the two events, `NODE_DESTROYED` closing the editor. A
   Number 11 (reserved). Tests: `tests/ffi.rs` on
   mitsuami's own harness (`harness = false`), black-box through the C functions
   against a headless instance: an editor made in a window, a command that
   changes its buffer (read back with `exec_lua` once phase 3 lands, until then
   with a `btv.host.send` the config makes on an autocmd), `btv.host.send`
   arriving as an event with its JSON, `:qa` arriving as `EXITED`, destroying the
   node stopping the server, and every validation failure (a `NULL` create info,
   a wrong `type`, a node that isn't an editor, a call before the extension is
   enabled) returning its code and message.
3. **`exec_lua` as a request**, on `extend::request` (above). JSON in and
   out, the error case, cancellation, and the editor going first (the answer comes
   as `CANCELLED`). Tests as above, mutation-tested: break the argument passing and
   watch them fail.
4. **Header and registry.** `include/mitsuami/mitsuami_btv_editor.h`
   and `registry/mimi_btv_editor.xml`, generated by `mitsuami-ffi-gen` from the
   source, with a `tests/header.rs` that fails when either is stale (and compiles a
   C example against the header, as mitsuami's does), the generator's `@answer`
   check passing on our fragment (its first real use). A runnable C example under the crate's
   `examples/` (an app with an editor in its window, a button that runs a command,
   the host messages printed).
   License listing: nothing vendored, so `scripts/gen-licenses.sh` needs nothing,
   but check cargo-about accepts the new dependencies.
5. **SourceGit on the extension** (in the sourcegit repo). `sourcegit-codeview`
   becomes the library that lists `mitsuami_extras_ffi`, `bemtvi_mitsuami_ffi` and
   `mitsuami_ffi_platform::EXTENSIONS`, plus its test host; its own exports go.
   `Views/CodeView.cs` moves to the generated API: the session options it set in
   Rust (`views_only` / `single_file`, `Shada::Off`, host `sourcegit`,
   `enable_commands(["TSInstall"])`, native dialogs off) become its create info,
   and its `call` becomes `mimiEditorExecLuaBTV` with the `require(…)` wrapper as
   code. Its C# tests pass on the port's harness.

## Open questions

- **How much of `EditorHandle` goes in v1.** `focus`, `has_focus` and
  `is_running` have obvious C forms; the window hooks (`on_window_maximize`,
  `…_position`, `…_sizing`) are `bemtvi-gui`'s and a C host owns its window, so
  they're left out unless someone asks.
- **When this reaches `main`.** Kept on this branch until mitsuami 3.0 is on
  crates.io, or landed earlier with the workspace on the git pin (which holds back
  publishing bemtvi's crates meanwhile).
