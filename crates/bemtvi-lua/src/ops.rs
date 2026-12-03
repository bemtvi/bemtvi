//! The plain-data types the runtime queues for the server to drain, and the
//! Rust→Lua mirror payloads the server pushes in. No Lua state lives here — these
//! are the wire between [`crate::LuaRuntime`] and the server, kept free of any
//! `mlua` / transport types so the server can pattern-match on them directly.

use crate::luafs::{LuaDirEntry, LuaStat};

/// A highlight-group definition produced by `nvim_set_hl(ns, name, opts)`, in
/// the wire-ish form the server translates into `bemtvi_core`'s `HlDef`. Colors
/// are kept as the strings the opts table carried (`"#rrggbb"` / `"NONE"` /
/// named, with integer colors normalized to `#rrggbb`); the core parses them,
/// so this crate stays free of any color/registry types.
#[derive(Clone, Debug, Default)]
pub struct HlSet {
    /// The namespace the group is defined in (`0` is the global table). A
    /// non-zero namespace is kept separate by the core, never folded into global.
    pub ns: u32,
    pub name: String,
    pub fg: Option<String>,
    pub bg: Option<String>,
    pub sp: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub undercurl: bool,
    pub strikethrough: bool,
    pub reverse: bool,
    pub link: Option<String>,
}

/// A request to a permanent **dock** (the VSCode-style edge panels), queued by
/// the `btv.dock.*` functions and drained by the server into the core (which owns
/// the dock state). bemtvi's own surface — docks are not a neovim concept. `side`
/// is one of `left`/`right`/`top`/`bottom`, validated when drained.
#[derive(Clone, Debug)]
pub enum DockOp {
    /// `btv.dock.open{ side, size?, buf? }` — open (or resize/refocus) and focus the
    /// dock. `size` is columns (left/right) or rows (top/bottom); `None` keeps the
    /// current/default. `buf` is the buffer to show (`None` ⇒ a fresh scratch).
    Open {
        side: String,
        size: Option<u64>,
        buf: Option<u64>,
    },
    /// `btv.dock.close(side)` — close the dock (its buffer stays loaded).
    Close { side: String },
    /// `btv.dock.focus(side)` — focus the dock (no-op if it isn't open).
    Focus { side: String },
    /// `btv.dock.toggle(side)` — hide a visible dock / show a hidden one (preserving
    /// its content); a no-op (reported) on a side with no dock.
    Toggle { side: String },
    /// `btv.dock.hide(side)` — collapse a visible dock, keeping its content parked.
    Hide { side: String },
    /// `btv.dock.show(side)` — un-hide and focus a hidden dock, restoring its content.
    Show { side: String },
    /// `btv.dock.opt(side).<name> = <value>` (and the inline keys of
    /// `btv.dock.open{...}`) — set a dock-scoped option. `name` is `showtabline` /
    /// `size` (numbers), `title` / `winhighlight` (strings); the core validates the
    /// name and reports an unknown one.
    SetOption {
        side: String,
        name: String,
        value: OptionValue,
    },
}

/// A request to cross between editor **layers**, queued by `btv.open` / `btv.layer.*`
/// and drained by the server into the core (which owns the layer machine — the main
/// editor area plus each open dock). bemtvi's own surface (layers are not a neovim
/// concept). The plumbing a dock plugin (a file tree) uses to open a file in the
/// *main* editor and bounce focus back and forth.
#[derive(Clone, Debug)]
pub enum LayerOp {
    /// `btv.open(path, { where })` — open `path` (file or directory). `where_main`
    /// crosses to the Main layer first (the `where = "main"` form); `false` opens in
    /// the current window (the default `where = "current"`).
    Open { path: String, where_main: bool },
    /// `btv.layer.focus(target)` / `btv.layer.main()` — focus a layer by name:
    /// `"main"` or a dock side keyword (`"left"`/`"right"`/`"top"`/`"bottom"`).
    Focus { target: String },
}

/// A request to a **plugin-owned view** (`btv.view` — the dockable, read-only content
/// surface that generalizes the bottom panel), queued by the `btv.view` handle
/// methods and drained by the server into the core (which owns the view registry +
/// backing buffers). `id` is the Lua-allocated handle id every op addresses the view
/// by. bemtvi's own surface; not a neovim concept. The Lua-side state (per-line
/// userdata, the `on_select` callback) stays in the handle table — only these
/// content / mount / lifecycle signals cross the bridge.
#[derive(Clone, Debug)]
pub enum ViewOp {
    /// `btv.view.create{ name, filetype, persist?, namespace? }` — register view `id` and
    /// mint its backing read-only buffer (`filetype` drives treesitter / decoration;
    /// empty ⇒ none). `persist` is the plugin-chosen stable id the view opts into
    /// cross-session restore with (empty ⇒ ephemeral, not persisted); `namespace` is its
    /// core-resolved owning plugin (empty when `persist` is empty). Core round-trips the
    /// `(namespace, persist)` pair through the workspace session.
    Create {
        id: u64,
        name: String,
        filetype: String,
        namespace: String,
        persist: String,
    },
    /// `v:set_lines(lines)` — replace view `id`'s content wholesale.
    SetLines { id: u64, lines: Vec<String> },
    /// `v:set_cursor(line)` — focus view `id` and move its cursor to 1-based `line`
    /// (the reveal / find-file primitive).
    SetCursor { id: u64, line: u64 },
    /// `v:mount{ dock = side, size? }` — show view `id` in the dock on `side` and
    /// focus it. `size` is columns (left/right) or rows (top/bottom); `None` ⇒ the
    /// side's default.
    MountDock {
        id: u64,
        side: String,
        size: Option<u64>,
    },
    /// `v:mount{ split = "vsplit" | "split" | "left" | "right" | "above" | "below" }` —
    /// show view `id` in a new split of the main editor area and focus it (`vertical` for
    /// a side-by-side split; `after` puts the view right of / below the current window
    /// instead of vim's default left of / above).
    MountSplit {
        id: u64,
        vertical: bool,
        after: bool,
    },
    /// `v:mount{ tab = true }` — show view `id` as the sole window of a fresh tab page
    /// and focus it (no split, no leftover empty window). Closing it closes the tab.
    MountTab { id: u64 },
    /// `v:mount{ float = { … } }` — show view `id` in a floating window placed by the
    /// float config and focus it. `grab` hard-locks focus to the float (the modal-dialog
    /// case) until unmount; a non-grab float is an ordinary focusable float. The string
    /// fields (`relative`/`anchor`/`border`) are validated by the prelude against the
    /// supported set — the same shape as [`WindowOp::OpenFloat`], minus the explicit `buf`
    /// (the view owns its buffer) and `enter` (a mount always focuses).
    MountFloat {
        id: u64,
        relative: String,
        win: u64,
        anchor: String,
        row: i64,
        col: i64,
        /// Size spec — cells (`"40"`) or a viewport fraction (`"50vw"` / `"30vh"` /
        /// `"50%"`); parsed server-side into an [`Extent`](bemtvi_core::Extent).
        width: String,
        height: String,
        /// High-level alignment keyword (`"top-right"` / `"center"` / …) or `None`
        /// for the low-level `anchor`/`row`/`col` form. Validated by the prelude.
        align: Option<String>,
        /// Edge inset `[top, right, bottom, left]` in cells for an aligned float.
        margin: [u64; 4],
        zindex: u32,
        focusable: bool,
        border: String,
        title: Option<String>,
        grab: bool,
    },
    /// `v:place_in(win)` — adopt the reserved restore slot `win` (a session restore's
    /// placeholder window for a persisted view) for view `id`: retarget that window to the
    /// view's backing buffer. The `place(view)` step of an `btv.view.on_restore` handler.
    Adopt { id: u64, win: u64 },
    /// `v:mount{ here = true }` — show view `id` in the window that's current as this
    /// applies, which Lua's mirror of it can't tell after a window closed in the same chunk.
    MountHere { id: u64 },
    /// `v:unmount()` — remove view `id` from view, keeping the backing buffer alive.
    Unmount { id: u64 },
    /// `v:focus()` — move focus to the window showing view `id`.
    Focus { id: u64 },
    /// `v:close()` — unmount view `id` and drop its backing buffer + registry entry.
    Destroy { id: u64 },
    /// `btv.view._collapse_orphans()` — close every session-reserved restore slot no plugin
    /// has adopted yet (each becomes an empty placeholder window otherwise). Enqueued by the
    /// Lua restore coordinator once it is confident no more claims are coming (the boot
    /// dispatch found no async plugin loads in flight, or the last such load just settled), so
    /// an async-loaded plugin's `btv.view.on_restore` gets its chance before its slot is reaped.
    CollapseUnclaimed,
}

/// A request to the transient bottom **panel** (`btv.panel`), queued by the `btv.panel.*`
/// bridges and drained by the server into the core (which owns the panel window + its
/// backing buffer). The panel is a focus-locked overlay over an ordinary `nomodifiable`
/// buffer; the Lua surface is deliberately tiny — open with content, close — because all
/// interaction (navigation = motions, selection / dismissal = buffer-local maps installed
/// by a `FileType` autocmd) rides the ordinary buffer mechanisms, not a bespoke API.
#[derive(Clone, Debug)]
pub enum PanelOp {
    /// `btv.panel.open{ name?, lines, filetype?, height? }` — mount `lines` as the named
    /// panel (default name `[Panel]`). The server forwards this to
    /// [`Editor::open_script_panel`](bemtvi_core::Editor); naming makes the panel unique
    /// (re-open replaces its content), and behavior is wired by a `FileType` autocmd on
    /// `filetype` (default `btvpanel`).
    Open {
        name: Option<String>,
        lines: Vec<String>,
        filetype: Option<String>,
        /// Height spec — rows (`"12"`) or a viewport fraction (`"30vh"` / `"30%"`);
        /// parsed server-side into an [`Extent`](bemtvi_core::Extent) and resolved
        /// against the editor height. `None` ⇒ the default listing height.
        height: Option<String>,
        /// Edge inset `[top, right, bottom, left]` in cells — a gap from the screen
        /// edges so the bottom panel needn't kiss the border. `top` is ignored (the
        /// panel is bottom-anchored; its top edge is set by the height).
        margin: [u64; 4],
    },
    /// `btv.panel.close()` — dismiss the open panel
    /// ([`Editor::close_panel`](bemtvi_core::Editor)).
    Close,
}

/// A request to open a terminal job, queued by `btv.terminal.open{...}` and
/// drained by the server into [`Editor::open_terminal`](bemtvi_core::Editor) — the
/// programmatic twin of the `:terminal` ex-command, on the same "Lua queues, core
/// mutates" flow as [`DockOp`]. bemtvi's own surface (no neovim `termopen` shape).
#[derive(Clone, Debug)]
pub struct TerminalOpenReq {
    /// Program + args, run directly (no shell). Empty ⇒ the default shell
    /// (`$SHELL` / `%COMSPEC%`, resolved by the transport).
    pub argv: Vec<String>,
    /// Working directory; `None` ⇒ the editor's working directory (filled in
    /// server-side, since `bemtvi-core` can't read process state).
    pub cwd: Option<String>,
}

/// A request to start (or attach a buffer to) a language server, queued by
/// `btv.lsp.start` after user Lua — directly, or through the `btv.lsp.enable`
/// FileType dispatcher — resolved the config. The root is resolved **in Lua**
/// (string / `root_markers` upward search / a `function(bufnr, done)`), so the
/// server never re-resolves it; it only ensures the `(name, root)` client exists
/// and binds `bufnr` to it. The server's analogue of [`PanelOp`] for LSP.
#[derive(Clone, Debug)]
pub enum LspOp {
    /// `btv.lsp.start({name, cmd, root_dir}, {bufnr, filetype})`.
    Start {
        /// The config name (`btv.lsp.config('<name>', …)`), the client identity.
        name: String,
        /// The full server argv (program + args). The server may override this
        /// with `$BEMTVI_LSP_CMD` (the test/mock hook), as the old built-in table did.
        cmd: Vec<String>,
        /// The workspace root, already resolved in Lua (`None` ⇒ the server falls
        /// back to the file's directory). It reaches the language server as
        /// `rootUri` / `workspaceFolders` — it is **not** where the process is
        /// launched; that is `cmd_cwd`.
        root: Option<String>,
        /// The config's `cmd_cwd`: the directory to launch the process in, unrelated
        /// to `root`. `None` ⇒ the editor's own working directory (vim's default).
        cmd_cwd: Option<String>,
        /// The buffer's filetype, used verbatim as the LSP `languageId`.
        filetype: String,
        /// The buffer to attach, as the `BufferId` the server snapshotted into
        /// `btv._cur_buf` before firing `FileType` (so it round-trips exactly).
        bufnr: u64,
        /// The config's `init_options`, sent verbatim as `initialization_options`
        /// at `initialize` (Phase 2). `None` when the config sets none.
        init_options: Option<serde_json::Value>,
        /// The config's `settings`: the fallback `initialization_options` when
        /// `init_options` is absent, and the payload of the post-`initialized`
        /// `workspace/didChangeConfiguration` (Phase 2). `None` when unset.
        settings: Option<serde_json::Value>,
        /// The config's `capabilities`, deep-merged OVER bemtvi's base client
        /// capabilities at `initialize` (Phase 2). `None` when the config adds none.
        capabilities: Option<serde_json::Value>,
        /// The config's `cmd_env`, layered over the editor's environment when the
        /// process is spawned. Empty when the config sets none.
        env: Vec<(String, String)>,
        /// The config's `priority`: the **routing rank** among the servers attached to
        /// one buffer, higher first, `0` when the config sets none. It decides which
        /// server a single-target verb asks by default and the order a merged surface
        /// (the hover float, the code-action chooser) presents them in — replacing the
        /// alphabetical tiebreak, which is a stable order but an arbitrary preference.
        /// `None` when the config states none — distinct from `Some(0)`, so `:LspInfo`
        /// can say "default" rather than report a rank nobody chose.
        priority: Option<i64>,
    },
    /// `btv.lsp.restart(name)` — tear down and respawn every running server with this
    /// config `name`, so the fresh process picks up a config that changed since it
    /// started (each bound buffer re-`didOpen`s under the new server). A no-op for a
    /// name with nothing running. Used by config-driving plugins (e.g. efm-langserver,
    /// whose language map is read only at spawn) to apply a grown config to an
    /// already-live server. The current resolved config payloads ride along so the
    /// respawn uses the config in force NOW — not a spawn cached before the change,
    /// which an async root resolution may not have refreshed yet.
    Restart {
        /// The `btv.lsp.config('<name>', …)` name whose servers to restart.
        name: String,
        /// The config's `init_options` now (or `None` to keep the cached ones).
        init_options: Option<serde_json::Value>,
        /// The config's `settings` now (or `None` to keep the cached ones). This is
        /// the field that typically grew — e.g. efm's `languages` map.
        settings: Option<serde_json::Value>,
        /// The config's `capabilities` now (or `None` to keep the cached ones).
        capabilities: Option<serde_json::Value>,
        /// The config's `priority` now (or `None` to keep the rank it started with).
        /// Routing rank is pure client-side bookkeeping, but it is refreshed here so
        /// the one verb that means "apply the config as it stands" applies all of it.
        priority: Option<i64>,
    },
    /// `btv.lsp.stop(name)` — shut every running server with this config `name` down
    /// and detach it from the buffers it was serving, with no respawn (`Restart`
    /// without the second half). Backs `:LspStop`, which otherwise could only be
    /// built on `btv.lsp.disable` — and that blocks *future* starts while leaving the
    /// running process serving, i.e. a command that reports success and stops
    /// nothing. A no-op for a name with nothing running.
    Stop {
        /// The `btv.lsp.config('<name>', …)` name whose servers to stop.
        name: String,
        /// The `btv._cb_fns` id settled with the number of servers actually stopped,
        /// so the caller can say "no server named X is running" rather than claim a
        /// silent success.
        cb_id: u64,
    },
    /// A `btv.lsp.*` language-feature request (definition, references,
    /// hover, …) on the current buffer. `kind` is `LspReqKind::as_u16` — the same
    /// int that rides the request token — so the wire stays one number; the server
    /// reads `self.editor.cursor` at apply time (the tick the key fired).
    BufRequest {
        /// `LspReqKind::as_u16` of the position-family feature to request.
        kind: u16,
        /// The `btv._cb_fns` id that settles the verb's promise when the reply lands
        /// (`0` = fire-and-forget, no promise). The async verbs pass a real id so a
        /// chain can run after the jump/picker/float is presented; see
        /// [`CallbackArgs::LspReply`].
        cb_id: u64,
        /// `opts.name`: route the request to the attached client of THIS config name
        /// rather than the capability-ordered default pick. `None` = the default.
        /// A buffer can carry several servers that all answer a kind (`pyright` +
        /// `ruff` both hover), and the one you want is not always the one key order
        /// picks; a name that isn't attached reports so rather than falling back.
        name: Option<String>,
    },
    /// `btv.lsp.format(opts)` — request `textDocument/formatting`.
    Format {
        /// The `btv._cb_fns` id that settles the promise once the edits apply (`0` =
        /// fire-and-forget).
        cb_id: u64,
        /// `opts.name`: format with THIS server rather than the first one advertising
        /// `documentFormatting`. Meaningful because a buffer can carry several — the
        /// canonical case being a type-checker plus a formatting linter, where the
        /// default pick is not necessarily the formatter you want. `None` = the
        /// capability-ordered default.
        name: Option<String>,
    },
    /// `btv.lsp.rename(name)` — request `textDocument/rename` with `new_name`.
    Rename {
        /// The new identifier (the required argument; `btv.lsp.rename()` with no name
        /// prompts via `btv.ui.input` in Lua, so a non-empty name always reaches here).
        new_name: String,
        /// The `btv._cb_fns` id that settles the promise once the workspace edit
        /// applies (`0` = fire-and-forget).
        cb_id: u64,
        /// `opts.name`: route the rename to THIS client (see [`LspOp::BufRequest`]).
        name: Option<String>,
    },
    /// `btv.lsp.code_action(opts)` — request `textDocument/codeAction` over `range`,
    /// the live Visual / Select selection, or (with neither) a point at the cursor.
    CodeAction {
        /// The `btv._cb_fns` id that settles the promise (`0` = fire-and-forget). Unlike
        /// the other verbs the reply only *opens the chooser menu*; the promise settles
        /// later — once the user picks an action and its edit applies (through a
        /// `codeAction/resolve` round-trip if lazy), or `nil` if the menu is cancelled.
        cb_id: u64,
        /// `opts.context.only` — the kind filter (`{"source.fixAll"}`, …). Sent as the
        /// request's `context.only` *and* re-applied to the reply. Empty ⇒ every kind.
        only: Vec<String>,
        /// `opts.apply` — apply the action without the chooser when exactly **one**
        /// survives the filter. Two or more still open the chooser (a real choice);
        /// none echoes "No code actions available".
        apply: bool,
        /// `opts.range` — the explicit range to ask about, as
        /// `(start_row, start_col, end_row, end_col)`: 0-based rows, **byte** columns,
        /// end-exclusive (the `btv.win.select_range` convention). `None` falls back to
        /// the live selection, then to a point at the cursor.
        range: Option<(usize, usize, usize, usize)>,
        /// `opts.name`: ask only THIS client for actions instead of merging every
        /// capable server's (see [`LspOp::BufRequest`]).
        name: Option<String>,
    },
    /// `btv.lsp.signature_help_autotrigger(enable)` — opt into (or out of) auto-showing
    /// signature help as you type a call, driven by the server's advertised trigger
    /// chars. The server latches the flag and pushes the trigger set into core.
    SignatureAutoTrigger {
        /// `true` to enable the auto-trigger, `false` to disable it.
        enable: bool,
    },
    /// `vim.diagnostic.goto_next()` / `goto_prev()` — move the cursor to the next
    /// (`forward`) or previous diagnostic in the current buffer, wrapping.
    DiagnosticGoto {
        /// `true` for `goto_next`, `false` for `goto_prev`.
        forward: bool,
        /// The wanted severities as a bitmask — bit `s - 1` for severity `s`
        /// (1=ERROR…4=HINT); `None` considers all severities.
        severities: Option<u8>,
    },
    /// `vim.diagnostic.setloclist()` — open the current buffer's diagnostics as
    /// the navigable panel location list (the `:LspDiagnostics` surface).
    DiagnosticSetloclist,
    /// `vim.diagnostic.open_float()` — open a float listing the cursor line's
    /// diagnostics in full (the multi-line messages with `source`/`code`). A loud
    /// no-op when the line is clean.
    DiagnosticOpenFloat,
    /// `vim.diagnostic.config({ underline = …, virtual_text = …, signs = … })` —
    /// toggle the diagnostic surfaces bemtvi renders. Other config keys (float) are
    /// stored Lua-side without an op until their surface lands.
    DiagnosticConfig {
        /// Whether diagnostic underline spans are painted (neovim's `underline`,
        /// default on; `false` disables the squiggles).
        underline: bool,
        /// Whether the inline end-of-line virtual-text message is painted
        /// (neovim's `virtual_text`, default off).
        virtual_text: bool,
        /// The leader glyph the virtual text is prefixed with (`prefix` in the
        /// table form of `virtual_text`; default `■ `).
        virt_prefix: String,
        /// Whether the gutter sign column is painted (neovim's `signs`, default
        /// on; `false` reserves no column).
        signs: bool,
        /// The per-severity gutter glyphs, indexed by severity code minus one
        /// (`[error, warn, info, hint]`) — the `text` map of the `signs` table, or
        /// the built-in `E`/`W`/`I`/`H` letters. Always exactly four entries.
        sign_text: [String; 4],
        /// Whether a diagnostic update that lands **while insert mode is active**
        /// is ever applied before `InsertLeave` (neovim's `update_in_insert`).
        /// `false` holds the incoming set until you leave insert, so nothing on
        /// screen moves for the whole insert session.
        update_in_insert: bool,
        /// How long typing must be quiet before a held update is applied, in ms —
        /// bemtvi's extension, meaningful only when `update_in_insert` is set (the
        /// Lua key takes a number for this, `true` meaning `0`). `0` applies each
        /// update the moment it lands, which is neovim's `update_in_insert = true`.
        insert_debounce_ms: u64,
    },
    /// `client:request(method, params, handler)` (Phase 5) — issue a generic LSP
    /// request to the client `client_id`'s server and route its reply to the Lua
    /// callback `cb_id` (a `btv._cb_fns` entry holding the resolved handler). The
    /// server resolves the client's [`ServerKey`] and forwards a raw request; the
    /// reply comes back off-tick as a [`CallbackArgs::LspReply`].
    ClientRequest {
        /// The target client id (`client.id`, the handle `LspAttach` resolves).
        client_id: u64,
        /// The LSP method (e.g. `workspace/executeCommand`).
        method: String,
        /// The request params as JSON (`Null` when the caller passed none).
        params: serde_json::Value,
        /// The `btv._cb_fns` id the reply's handler is registered under.
        cb_id: u64,
    },
    /// `client:notify(method, params)` (Phase 5) — fire-and-forget a generic LSP
    /// notification to the client `client_id`'s server.
    ClientNotify {
        /// The target client id.
        client_id: u64,
        /// The LSP notification method (e.g. `$/setTrace`).
        method: String,
        /// The notification params as JSON (`Null` when the caller passed none).
        params: serde_json::Value,
    },
    /// `client.offset_encoding = "utf-8"` — re-negotiate a live client's position
    /// encoding from Lua, which is how a config's `on_init` honors a server that
    /// answers `initialize` with an encoding OUTSIDE the standard
    /// `capabilities.positionEncoding` (clangd's top-level `offsetEncoding`).
    ///
    /// Every column bemtvi sends that server, and every column it reads back, is
    /// counted in this encoding — so a write that never reached the engine would
    /// leave the handle *reporting* utf-8 while the wire stayed utf-16, and every
    /// position on a line with a multi-byte character would be silently wrong.
    SetOffsetEncoding {
        /// The target client id (`client.id`).
        client_id: u64,
        /// `"utf-8"` / `"utf-16"` / `"utf-32"`; anything else is the protocol
        /// default, `"utf-16"`.
        encoding: String,
    },
    /// `btv.lsp.apply_workspace_edit(edit, opts)` (Phase 7) — apply a `WorkspaceEdit`
    /// across the open buffers it names, reusing the native rename / code-action
    /// application path. The server deserializes the JSON into `lsp_types`,
    /// normalizes it, and applies the per-document edits.
    ApplyWorkspaceEdit {
        /// The `WorkspaceEdit` as JSON (`changes` / `documentChanges`), converted
        /// through the same `lua_to_json` bridge `vim.json.encode` uses.
        edit: serde_json::Value,
        /// The position encoding its ranges' `character` columns are counted in —
        /// `"utf-8"` / `"utf-16"` / `"utf-32"`, defaulting to the protocol's
        /// `"utf-16"`. There is no producing server to ask (the edit was built in
        /// Lua, or handed over as a command's arguments), so the caller says.
        encoding: String,
    },
    /// `btv._lsp_edit_decision(group, accepted)` — the user's answer to a workspace
    /// edit's `needsConfirmation` annotations, sent back by `btv.lsp._confirm_edit`.
    /// `accepted` is the annotation ids they said yes to; every change tagged with an
    /// id NOT in the list is dropped before the edit applies.
    WorkspaceEditDecision {
        /// The parked edit's group id, exactly as it was handed to Lua.
        group: u64,
        accepted: Vec<String>,
    },
    /// `vim.lsp.util.show_document(location)` (Phase 7) — jump the cursor to an LSP
    /// location (opening the file if needed), reusing the native single-location
    /// goto path.
    ShowDocument {
        /// The target document URI (`file://…`).
        uri: String,
        /// 0-based line within the document.
        line: u32,
        /// The start position's character, in `encoding`.
        character: u32,
        /// The position offset encoding (`utf-8` / `utf-16` / `utf-32`).
        encoding: String,
    },
    /// `vim.lsp.semantic_tokens.start(bufnr)` / `stop(bufnr)` (Phase 3) — flip the
    /// per-buffer semantic-token projection on or off. `start` also re-requests the
    /// token set if the cache is cold; `stop` leaves the cache but hides the paint.
    SemanticTokensEnable {
        /// The target buffer (already resolved from `0`/`nil` → current in Lua).
        bufnr: u64,
        /// `true` to start (project + request), `false` to stop (hide the paint).
        enabled: bool,
    },
    /// `vim.lsp.semantic_tokens.force_refresh(bufnr)` (Phase 3) — drop the cached
    /// `result_id` and re-request the whole `full` token set, repainting from the
    /// server's fresh classification.
    SemanticTokensRefresh {
        /// The target buffer (already resolved from `0`/`nil` → current in Lua).
        bufnr: u64,
    },
    /// `vim.lsp.semantic_tokens.enable(enabled)` (Phase 3) — bemtvi's editor-wide
    /// gate for the whole semantic-tokens feature (neovim has only the per-buffer
    /// `start`/`stop`). Off ⇒ no semantic paint anywhere; flipping back on
    /// re-requests every attached buffer so the paint returns.
    SemanticTokensConfig {
        /// Whether semantic tokens are enabled editor-wide (default on).
        enabled: bool,
    },
    /// `btv.lsp.config(name, { docs_format = … })` — how to render the documentation
    /// this server sends as **`plaintext`**.
    ///
    /// It is a client-side rendering choice, not something the server is told, and it
    /// exists because LSP's `MarkupKind` has only `plaintext` and `markdown`: a server
    /// whose docstrings are reStructuredText has no way to say so, and nothing in the
    /// text distinguishes rst from genuinely-plain text without guessing. So a person
    /// declares it, per server, and only the blocks that server declared `plaintext`
    /// are affected — one it declared `markdown` is markdown regardless.
    LspDocsFormat {
        /// The config name (`btv.lsp.config`'s first argument), which is the name the
        /// reply's `ServerKey` carries.
        name: String,
        /// What that server's `plaintext` really is.
        format: bemtvi_core::markdown::DocFormat,
    },
    /// `vim.lsp.inlay_hint.enable(enable, { bufnr })` — flip the per-buffer inlay-
    /// hint projection on or off (off by default, unlike semantic tokens). `enable`
    /// requests a fresh set; disabling clears the cache and hides the paint.
    InlayHintEnable {
        /// The target buffer (already resolved from `0`/`nil` → current in Lua).
        bufnr: u64,
        /// `true` to enable (project + request), `false` to disable (clear + hide).
        enabled: bool,
    },
    /// `vim.diagnostic.set(namespace, bufnr, diagnostics)` / `reset` — replace the
    /// server-side render store for `bufnr` with a buffer's flattened client-set
    /// diagnostics (every namespace), so the underline / sign / virtual-text
    /// surfaces paint them alongside the LSP-pushed set. The prelude resolves the
    /// per-namespace `btv._diagnostics_ns` table down to one flat list per buffer
    /// (replace semantics) before pushing — the server doesn't track namespaces.
    /// `diags` carry **native byte columns** (no LSP server to negotiate an
    /// encoding with), unlike the server-pushed set; the renderer projects them
    /// as UTF-8. Empty `diags` clears the buffer's store.
    SetClientDiagnostics {
        /// The target buffer (already resolved from `0` → current in Lua).
        bufnr: u64,
        /// The buffer's client-set diagnostics, flattened across every namespace.
        diags: Vec<DiagnosticData>,
    },
    /// `btv.lsp.workspace_symbol(query)` — request `workspace/symbol` for `query`
    /// (the fuzzy text typed at the prompt). Unlike the cursor-anchored verbs it
    /// carries a query, not a position; the matching symbols open in `btv.picker`.
    WorkspaceSymbol {
        /// The symbol search query (may be empty — some servers return everything).
        query: String,
        /// The `btv._cb_fns` id that settles the promise with the matched symbol items
        /// once the reply lands (`0` = fire-and-forget).
        cb_id: u64,
        /// `opts.name`: search only THIS client's index instead of merging every
        /// capable server's (see [`LspOp::BufRequest`]).
        name: Option<String>,
    },
}

/// One surfaced `btv.fs` filesystem operation, as plain data — the op descriptor the
/// `btv._fs_op` bridge queues off-tick (carried by [`LoopOp::Fs`] natively, the wasm
/// `HostEffects::fs_op` path on the browser). One variant per op the `btv.fs.*`
/// surface exposes; the actual work runs through the [`LuaFs`](crate::LuaFs) seam in
/// [`run_fs_job`](crate::run_fs_job), so it is identical for a local `StdLuaFs` and a
/// remote daemon bridge. `data` rides as owned bytes (the Lua byte-string the caller
/// passed); `Read`/`Write` carry no encoding (raw bytes), `ReadText` carries the
/// charset label to decode at marshal time.
#[derive(Clone, Debug)]
pub enum FsJob {
    /// `btv.fs.stat(path)` — metadata, following symlinks.
    Stat { path: String },
    /// `btv.fs.lstat(path)` — metadata, NOT following the final symlink.
    Lstat { path: String },
    /// `btv.fs.exists(path)` — existence of the entry itself (never rejects).
    Exists { path: String },
    /// `btv.fs.readdir(path)` — the directory's entries, each with its dirent kind.
    Readdir { path: String },
    /// `btv.fs.read(path)` — the file's raw bytes.
    Read { path: String },
    /// `btv.fs.read_text(path, { encoding })` — the file decoded through `encoding`
    /// (default `utf-8`), failing loud (EILSEQ) on invalid bytes.
    ReadText { path: String, encoding: String },
    /// `btv.fs.write(path, data)` — write `data` as the whole file (truncate / create).
    Write { path: String, data: Vec<u8> },
    /// `btv.fs.append(path, data)` — append `data` to the file (create if absent).
    Append { path: String, data: Vec<u8> },
    /// `btv.fs.mkdir(path, { recursive, mode })` — create the directory (and parents
    /// when `recursive`). `mode` is the Unix permission bits applied to every
    /// directory created (default `0o755`; ignored off Unix).
    Mkdir {
        path: String,
        recursive: bool,
        mode: u32,
    },
    /// `btv.fs.rename(from, to)` — move / rename.
    Rename { from: String, to: String },
    /// `btv.fs.remove(path, { recursive })` — unlink a file, or remove a directory
    /// (emptying it first when `recursive`).
    Remove { path: String, recursive: bool },
    /// `btv.fs.copy(src, dst, { recursive })` — copy a file, or a tree when `recursive`.
    Copy {
        src: String,
        dst: String,
        recursive: bool,
    },
    /// `btv.fs.realpath(path)` — the canonical absolute path (symlinks resolved).
    Realpath { path: String },
    /// `btv.fs.which(name)` — resolve `name` to an executable's absolute path by
    /// searching `$PATH` (a `name` that already contains a `/` is accepted as-is
    /// when it *is* an executable file). Resolves [`FsValue::Nil`] when nothing
    /// matches — "not installed" is a true answer, not an error, so this never
    /// rejects. Rides the fs seam rather than a spawn so it answers identically
    /// against a daemon (where the executables that matter actually live) and in a
    /// serverless browser session (where there are none, and `nil` is correct).
    Which { name: String },
    /// `btv.hash.file(path, algo)` — stream the file through `algo` (`sha1` / `sha256`
    /// / `sha512` / `md5`) and resolve with the lowercase-hex digest. Hashing a file
    /// is a fs op (not an in-memory `btv.hash.*` call) precisely so a huge file is read
    /// in fixed-size chunks here, never materialized whole in Lua. An unknown `algo`
    /// rejects (EINVAL).
    HashFile { path: String, algo: String },
}

/// The typed value an [`FsJob`] resolves with — the union of every `btv.fs` op's
/// success payload. Marshalled into the Lua value the promise resolves with by
/// [`LuaRuntime::run_callback`](crate::LuaRuntime), so the per-op conversion happens
/// once regardless of native/wasm origin. `Bytes` is `btv.fs.read`'s raw byte-string;
/// `Text` is `read_text`/`realpath`'s decoded string; `Nil` is a unit-result op
/// (write/mkdir/…); `Bool` is `exists`.
#[derive(Clone, Debug)]
pub enum FsValue {
    Nil,
    Bool(bool),
    Bytes(Vec<u8>),
    Text(String),
    Stat(LuaStat),
    Dir(Vec<LuaDirEntry>),
}

/// The error an [`FsJob`] rejects with — the `{ code, message }` table the `btv.fs`
/// promise rejects with. `code` is a libuv/errno-style hint (`ENOENT`/`EACCES`/…)
/// the caller can branch on; `message` is the human string.
#[derive(Clone, Debug)]
pub struct FsError {
    pub code: String,
    pub message: String,
}

/// One whole high-level `btv.git.*` operation, as plain data (no `gix` types — this
/// stays in the wasm-safe crate so the Lua bridge can build it and it can cross the
/// daemon wire). The actual work runs through `bemtvi_git::run_git_job` against the
/// [`gix`] engine off the editor tick, so it is identical for a local repo and a
/// daemon-side one. `path` is any path *inside* the repo (a file or dir); the
/// executor discovers the repo from it — matching how the shelled-out `git -C <dir>`
/// / `cwd` calls worked. Mutation / network verbs (clone / checkout / pull /
/// submodule) are Phase 2 and not here yet.
#[derive(Clone, Debug)]
pub enum GitJob {
    /// `btv.git.discover(path)` — the repo `root` (worktree toplevel), `git_dir`, and
    /// `prefix` (the repo-root→`path`-dir relative path). Replaces `rev-parse
    /// --show-toplevel / --absolute-git-dir / --show-prefix`. Rejects if `path` is
    /// not inside a repository.
    Discover { path: String },
    /// `btv.git.head(path)` — the current `HEAD`: `{ branch, detached, sha }`. Replaces
    /// `rev-parse --abbrev-ref HEAD`. `branch` is nil on a detached HEAD (`detached`
    /// then true); `sha` is the full resolved commit oid.
    Head { path: String },
    /// `btv.git.show(file, rev)` — the raw bytes of `file` (an absolute path) as it
    /// was at `rev`. Replaces `git show HEAD:<rel>`, but the caller passes the plain
    /// file path: the executor discovers the repo and computes the repo-relative path
    /// itself (the canonical-layer fix — plugins no longer do `--show-prefix` math,
    /// which broke on symlinked dirs). Rejects if the file has no version at `rev`
    /// (new / untracked file, empty repo). With `merge_base`, the file is read at the
    /// merge base of `rev` and `HEAD` instead, as `diff_file` compares against.
    Show {
        file: String,
        rev: String,
        merge_base: bool,
    },
    /// `btv.git.diff_file(path, file, opts)` — `file`'s working tree vs its blob at
    /// `rev` (`None` ⇒ `HEAD`): `{ added, changed, removed, hunks }`. Replaces `git diff
    /// -U0 -- <file>` plus the plugins' hunk-count parsing. `file` is any path form the
    /// executor can resolve against the repo. `text`, when set, is the new side instead
    /// of the bytes on disk — how a caller diffs a buffer's unsaved content.
    DiffFile {
        path: String,
        file: String,
        rev: Option<String>,
        /// Compare against the merge base of `rev` and `HEAD` instead of `rev` itself.
        merge_base: bool,
        text: Option<Vec<u8>>,
    },
    /// `btv.git.status(path, opts)` — the repo's working-tree status: `{ dirty, entries }`,
    /// each entry a `{ path, index, worktree, orig_path }` porcelain-`XY` record, ONE
    /// per path (the staged and unstaged halves are folded together). A canonical
    /// working-tree signal so plugins stop re-deriving one from `diff` output.
    ///
    /// `ignored` additionally reports git-**ignored** paths as porcelain's `!!` (both
    /// columns), like `git status --porcelain --ignored`. Opt-in because it costs a full
    /// dirwalk of the directories git otherwise prunes; off, the result is identical to
    /// what every consumer saw before the flag existed. An ignored directory collapses
    /// to one entry (`target`, not its 50k files) — the property that makes this usable
    /// in a file tree; a consumer resolves directory-ness from its own model and matches
    /// descendants by path prefix.
    ///
    /// `untracked_all` lists each untracked file on its own (git's `-uall`) instead of
    /// collapsing a wholly-untracked directory into one entry. `rev` (`None` ⇒ `HEAD`)
    /// is the tree the index column compares against. `mtime` fills
    /// [`GitStatusEntry::mtime`] and [`GitStatusEntry::kind`] on each untracked entry.
    Status {
        path: String,
        ignored: bool,
        untracked_all: bool,
        rev: Option<String>,
        /// Compare against the merge base of `rev` and `HEAD` instead of `rev` itself.
        merge_base: bool,
        mtime: bool,
    },
    /// `btv.git.blame(file, opts)` — who last changed each line of `file` as it is at
    /// `rev` (`None` ⇒ `HEAD`): the blamed text, the runs of lines from one commit, and
    /// each of those commits' metadata. Follows renames. Committed content only: the
    /// worktree and a buffer's unsaved text are not blamed.
    Blame { file: String, rev: Option<String> },
    /// `btv.git.commit(path, rev)` — one commit's metadata: sha, parents, author, time,
    /// summary and message. `path` locates the repository.
    Commit { path: String, rev: String },

    // --- Phase 2: mutation / network verbs (plugin-manager backing) ---
    /// `btv.git_local.clone(url, dir, opts)` — clone `url` into `dir` and check out its
    /// worktree. Replaces `git clone` in the plugin manager. `depth` caps history
    /// (shallow; `Some(1)` = only the tip commit, the default for an unpinned plugin);
    /// `branch` checks out a specific branch or tag instead of the remote's default
    /// HEAD. Resolves the created `dir`. Note: git's `--filter=blob:none` (partial
    /// clone) has no `gix` analog — shallow `depth` supplies the equivalent speed-up.
    Clone {
        url: String,
        dir: String,
        depth: Option<u32>,
        branch: Option<String>,
    },
    /// `btv.git_local.checkout(dir, rev, opts)` — check out `rev` in the repo at `dir`,
    /// updating the worktree and index to match its tree. `detach` points HEAD straight at
    /// the resolved commit (`git checkout --detach <sha>` — how an exact pin is applied);
    /// without it `rev` names a BRANCH and HEAD is left symbolic on it (`git checkout
    /// <branch>`), creating the local branch from its remote-tracking ref when only that
    /// exists. Attaching is what makes a commit-pinned checkout movable again, since
    /// [`GitJob::Pull`] fast-forwards the current *branch* and refuses a detached HEAD.
    Checkout {
        dir: String,
        rev: String,
        detach: bool,
    },
    /// `btv.git_local.fetch(dir, opts)` — fetch the repo's remote, updating remote-tracking
    /// refs while leaving HEAD and the worktree untouched (unlike [`GitJob::Pull`], which
    /// also fast-forwards the branch). `unshallow` drops a shallow clone's boundary
    /// (`git fetch --unshallow`), making history a `depth = 1` clone omitted reachable —
    /// the prerequisite for checking out an arbitrary older revision in place rather than
    /// re-cloning. Resolves nil.
    Fetch { dir: String, unshallow: bool },
    /// `btv.git_local.pull(dir)` — fetch the repo's remote and **fast-forward only** the
    /// current branch to its upstream, updating the worktree. Rejects (never merges)
    /// when the update is not a fast-forward, matching `git pull --ff-only`. Resolves
    /// `{ updated, sha }` — `updated` false when already current. Replaces `git pull
    /// --ff-only`.
    Pull { dir: String },
    /// `btv.git_local.submodule_update(dir, opts)` — clone-if-missing (`init`) and check
    /// out every submodule of the repo at `dir` to the commit its gitlink records,
    /// `recursive`-ly descending into nested submodules. Replaces `git submodule update
    /// --init --recursive`. `gix` has no one-call form; this is hand-rolled over its
    /// submodule reads + the same clone/checkout primitives.
    SubmoduleUpdate {
        dir: String,
        init: bool,
        recursive: bool,
    },
}

/// One line of [`GitValue::Status`]: a changed path and its porcelain `XY` state.
/// `index` is the staged (index-vs-HEAD) letter, `worktree` the unstaged
/// (worktree-vs-index) letter — each one of `M`/`A`/`D`/`R`/`C`/`?`/`U`/`" "`
/// (unmodified in that column), matching `git status --porcelain`.
///
/// Exactly ONE entry per path: the engine folds a path's staged and unstaged halves
/// together, so a file that is staged and then edited again reads `MM`, as porcelain
/// spells it — never two entries with one column each. The one exception is git's
/// own: a staged deletion of a file still on disk (`git rm --cached`) is two entries,
/// `D ` and `??`, as `git status --porcelain` lists it.
///
/// `orig_path` is where the content came from when this is a rename or copy (`R`/`C`
/// in either column) — porcelain's `R  old -> new` written as fields. Empty otherwise.
#[derive(Clone, Debug)]
pub struct GitStatusEntry {
    pub path: String,
    pub index: String,
    pub worktree: String,
    pub orig_path: String,
    /// With `mtime` asked for, an untracked (`??`) entry's modification time in seconds
    /// since the Unix epoch, from `lstat` (a symlink's own). `None` otherwise, or when the
    /// path vanished between the walk and the stat.
    pub mtime: Option<f64>,
    /// Alongside [`Self::mtime`]: `"file"`, `"directory"` (a collapsed untracked
    /// directory) or `"link"`; `"other"` for a fifo, socket or device.
    pub kind: Option<String>,
}

/// One hunk of a [`GitValue::Diff`], in `@@ -old_start,old_count +new_start,new_count @@`
/// terms (the unified-diff header the plugins parsed by hand). `added`/`changed`/
/// `removed` on the parent [`GitValue::Diff`] are the folded counts.
#[derive(Clone, Debug)]
pub struct GitHunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
}

/// One run of a [`GitValue::Blame`]: `count` consecutive lines of the blamed file,
/// starting at line `start` (1-based), last changed by commit `sha`, where they started
/// at line `orig_start` of `file` (the repo-relative path in that commit, which differs
/// from the blamed path across a rename).
///
/// `previous_file` is that file's path in the commit's first parent, git's porcelain
/// `previous`: the path to blame or show at the parent, which differs from `file` when
/// the commit renamed it. `None` when the commit added the file (a root commit, or no
/// rename source in the parent).
#[derive(Clone, Debug)]
pub struct GitBlameEntry {
    pub start: u32,
    pub count: u32,
    pub orig_start: u32,
    pub sha: String,
    pub file: String,
    pub previous_file: Option<String>,
}

/// A commit's metadata, as [`GitValue::Commit`] and the `commits` of a
/// [`GitValue::Blame`] carry it. `time` is the author time in seconds since the Unix
/// epoch, `summary` the message's first line, `parents` the full parent oids in order.
#[derive(Clone, Debug)]
pub struct GitCommitInfo {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub summary: String,
    pub message: String,
}

/// The typed value a [`GitJob`] resolves with — the union of every `btv.git` read
/// verb's success payload, marshalled into the Lua value the promise resolves with by
/// [`run_callback`](crate::LuaRuntime), so the per-verb conversion happens once
/// regardless of native / daemon origin. `Bytes` is `show`'s raw blob; the structured
/// variants carry each verb's fields.
#[derive(Clone, Debug)]
pub enum GitValue {
    /// A unit result — the resolved value of `checkout` / `submodule_update` (nothing
    /// to report but success).
    Nil,
    /// `btv.git_local.clone` — the absolute `dir` the clone landed in (echoed back so a
    /// caller can chain on it).
    Cloned(String),
    /// `btv.git_local.pull` — `updated` is true only on a real fast-forward (false when
    /// already current), `sha` the full oid the branch now points at.
    Pull { updated: bool, sha: String },
    /// `btv.git.show` — the blob's raw bytes at the requested revision.
    Bytes(Vec<u8>),
    /// `btv.git.discover` — the repo layout paths (all absolute except `prefix`, which
    /// is repo-relative and `""` when `path`'s dir is the repo root).
    Discover {
        root: String,
        git_dir: String,
        prefix: String,
    },
    /// `btv.git.head` — the current HEAD. `branch` is `None` on a detached HEAD.
    Head {
        branch: Option<String>,
        detached: bool,
        sha: String,
    },
    /// `btv.git.diff_file` — the folded line counts plus the raw hunks.
    Diff {
        added: u32,
        changed: u32,
        removed: u32,
        hunks: Vec<GitHunk>,
        /// The file is git-ignored: untracked and excluded by the ignore rules.
        ignored: bool,
        /// The file is untracked: not in the index and not ignored (`git status`'s
        /// `??`). Never set together with `ignored`.
        untracked: bool,
        /// Set when the path's filter driver was not run: the repository is not
        /// trusted, or the new side is caller-supplied text (drivers are external
        /// processes, too costly to run on every edit). The human message.
        notice: Option<String>,
        /// The two sides differ and are binary, git's "Binary files differ": the `diff`
        /// attribute is unset (`-diff`, `binary`), or with it unspecified a side has a
        /// NUL in its first 8000 bytes or is larger than `core.bigFileThreshold`. No
        /// line hunks are computed then, and the counts are zero.
        binary: bool,
    },
    /// `btv.git.status` — `dirty` (any tracked change; untracked-only is still dirty
    /// here since an entry is emitted) and the per-path porcelain entries: exactly one
    /// [`GitStatusEntry`] per changed path, both columns filled. `notice` is set when
    /// the repository is not trusted (not owned by the current user and not listed in
    /// `safe.directory`) and its own config defines filter drivers, which were
    /// therefore not run: the human message naming the repository and the drivers.
    Status {
        dirty: bool,
        entries: Vec<GitStatusEntry>,
        notice: Option<String>,
    },
    /// `btv.git.blame` — the blamed file's bytes at the revision, its runs in order (they
    /// cover every line once), and the metadata of each commit the runs name, once each.
    Blame {
        text: Vec<u8>,
        entries: Vec<GitBlameEntry>,
        commits: Vec<GitCommitInfo>,
    },
    /// `btv.git.commit` — the commit's metadata.
    Commit(GitCommitInfo),
}

/// The error a [`GitJob`] rejects with — the `{ code, message }` table the `btv.git`
/// promise rejects with. `code` is a short stable hint (`ENOREPO` / `ENOENT` /
/// `EGIT` / …) the caller can branch on; `message` is the human string. Shaped from
/// `gix` errors by `bemtvi_git`; the same struct crosses the daemon wire.
#[derive(Clone, Debug)]
pub struct GitError {
    pub code: String,
    pub message: String,
}

/// One `btv.http.fetch` request, as plain data — the descriptor the `btv._http_fetch`
/// bridge queues off-tick (carried by [`LoopOp::Http`] natively, the wasm
/// `HostEffects::http_op` path on the browser). The actual round-trip runs off the
/// editor tick — `ureq` on the event-loop actor's blocking pool (native / daemon), or
/// the browser's `fetch()` (serverless wasm) — so the type stays transport-free and
/// wasm-safe (no `ureq` in `bemtvi-lua`). `body` rides as owned bytes (the Lua
/// byte-string the caller passed, empty for a bodyless GET); headers are ordered
/// `(name, value)` pairs so a caller can send repeated headers.
#[derive(Clone, Debug)]
pub struct HttpRequest {
    /// The HTTP method, upper-cased (`GET` / `POST` / `PUT` / `DELETE` / …). Defaults
    /// to `GET` at the Lua boundary when the caller omits it.
    pub method: String,
    /// The absolute request URL (`http://` or `https://`).
    pub url: String,
    /// Request headers as ordered `(name, value)` pairs.
    pub headers: Vec<(String, String)>,
    /// The request body's raw bytes (empty when there is none).
    pub body: Vec<u8>,
    /// Optional overall timeout in milliseconds; `None` uses the backend default.
    pub timeout_ms: Option<u64>,
    /// Redirect handling, mirroring `fetch`'s `redirect`: `"follow"` (the default —
    /// follow up to [`max_redirects`](Self::max_redirects)), `"manual"` (don't follow;
    /// resolve with the 3xx response as-is), or `"error"` (reject the promise on a
    /// redirect). Validated at the Lua boundary.
    pub redirect: String,
    /// The maximum number of redirects to follow when `redirect == "follow"`; `None`
    /// uses the backend default. Ignored for `"manual"` / `"error"`.
    pub max_redirects: Option<u32>,
}

/// The response an [`HttpRequest`] resolves with — the `Response` table the
/// `btv.http.fetch` promise resolves with (`{ status, ok, statusText, headers, body }`,
/// plus `:text()` / `:json()`). Marshalled into Lua once in
/// [`LuaRuntime::run_callback`](crate::LuaRuntime), so the shape is identical whether the
/// round-trip ran on the native actor, the daemon `http_op` leg, or the browser `fetch()`.
/// A non-2xx status is still a *resolved* response (`ok == false`) — matching `fetch`,
/// only a transport/network failure rejects (an [`HttpError`]).
#[derive(Clone, Debug)]
pub struct HttpResponse {
    /// The HTTP status code (200, 404, 500, …).
    pub status: u16,
    /// The reason phrase (`"OK"`, `"Not Found"`, …); may be empty on HTTP/2 peers.
    pub status_text: String,
    /// Response headers as ordered `(lowercased-name, value)` pairs.
    pub headers: Vec<(String, String)>,
    /// The response body's raw bytes.
    pub body: Vec<u8>,
}

/// The error an [`HttpRequest`] rejects with — a network / transport failure (DNS,
/// connect, TLS, timeout, a malformed URL). Mirrors `fetch`, whose promise rejects
/// only on such failures (never on an HTTP error status). `message` is the human string
/// the Lua promise rejects with (as a `{ message }` table, like [`FsError`]).
#[derive(Clone, Debug)]
pub struct HttpError {
    pub message: String,
}

/// One inbound request to an `btv.http.mount` handler, as plain data — the descriptor
/// the actor's listener hands the Lua `on_request`. The INBOUND twin of [`HttpRequest`],
/// and deliberately a separate type: an inbound request has no URL / redirect policy /
/// timeout of its own, and it carries the routing (`name`) an outbound one never does.
///
/// Transport-free and wasm-safe (no `axum` in `bemtvi-lua`) for the same reason
/// [`HttpRequest`] is: the bytes arrive from an `axum` listener natively, and from a
/// Service Worker's `fetch` interception on the browser. Both worlds marshal *this* into
/// Lua, so a plugin's handler is identical in each.
#[derive(Clone, Debug)]
pub struct HttpServerRequest {
    /// The mount this request routed to (the `<name>` in `/plugin/<name>/…`). Carried so
    /// a handler shared between mounts can tell them apart.
    pub name: String,
    /// The HTTP method, upper-cased (`GET` / `POST` / …).
    pub method: String,
    /// The **mount-relative** path, always leading-slashed: `/plugin/example/style.css`
    /// arrives as `/style.css`, and a bare `/plugin/example` as `/`. Relative so the same
    /// handler works under any prefix or origin — the native port and the browser's
    /// Service Worker origin included.
    pub path: String,
    /// The full path as requested, prefix included (`/plugin/example/style.css`) — for a
    /// handler that needs to build absolute links back to itself.
    pub raw_path: String,
    /// Decoded query parameters as ordered `(name, value)` pairs (repeats preserved).
    pub query: Vec<(String, String)>,
    /// Request headers as ordered `(lowercased-name, value)` pairs.
    pub headers: Vec<(String, String)>,
    /// The request body's raw bytes (empty when there is none).
    pub body: Vec<u8>,
}

/// The path prefix reserved for plugin mounts. Everything under it routes by mount name;
/// the editor keeps `/` and any future `/_btv/*` for itself. Shared by both worlds — the
/// native listener's router and the browser's Service Worker carve the same namespace.
pub const MOUNT_PREFIX: &str = "/plugin/";

/// Split a request path into its mount `name` and the **mount-relative** rest, or `None`
/// when it is not under [`MOUNT_PREFIX`] at all.
///
/// `/plugin/example/style.css` → `("example", "/style.css")`, and a bare `/plugin/example`
/// → `("example", "/")` — normalized so a handler's `req.path == "/"` check works with or
/// without the trailing slash.
pub fn split_mount_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix(MOUNT_PREFIX)?;
    if rest.is_empty() {
        return None; // a bare `/plugin/` names no mount
    }
    Some(match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    })
}

/// If `path` is a **bare mount root** (`/plugin/<name>` — no trailing slash, no sub-path),
/// the location it should redirect to (`/plugin/<name>/`); `None` for anything already
/// slash-terminated or deeper.
///
/// This is the "directory URL needs a trailing slash" rule every web server applies. A page
/// served at `/plugin/preview` resolves a relative URL (`fetch("source")`) against its
/// *parent* `/plugin/`, giving `/plugin/source` — the wrong mount. The trailing slash makes
/// the mount root the base, so `source` resolves to `/plugin/preview/source`. Redirecting is
/// how `nginx`/Apache fix the identical problem for a real directory; a mount root is the
/// virtual equivalent.
///
/// Only the bare root is touched — a *sub*-path (`/plugin/preview/thing`) is the plugin's own
/// routing, and whether it is "a directory" is unknowable here, so it is left alone.
pub fn mount_root_redirect(path: &str) -> Option<String> {
    let rest = path.strip_prefix(MOUNT_PREFIX)?;
    if rest.is_empty() || rest.contains('/') {
        return None; // a bare `/plugin/`, an already-slashed root, or a deeper path
    }
    Some(format!("{MOUNT_PREFIX}{rest}/"))
}

/// Build the [`HttpServerRequest`] a mount handler sees, from the raw pieces every
/// transport has: the method, the full path, the raw query string, the headers, and the
/// body. Returns `None` when `path` names no mount (the caller answers `404`).
///
/// **Shared by both worlds on purpose.** The native listener gets these pieces from `axum`
/// and the browser gets them from a Service Worker's `fetch` interception, but a plugin's
/// handler must see *identical* input either way — so the prefix split, the `"/"`
/// normalization, the query decoding, and the header lower-casing all happen here, once.
/// Duplicating these rules per transport is how `req.path` quietly comes to mean two
/// different things.
pub fn build_server_request(
    method: &str,
    path: &str,
    query: Option<&str>,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
) -> Option<HttpServerRequest> {
    let (name, rel) = split_mount_path(path)?;
    Some(HttpServerRequest {
        name: name.to_string(),
        method: method.to_uppercase(),
        path: rel.to_string(),
        raw_path: path.to_string(),
        query: query
            .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
            .unwrap_or_default(),
        headers: headers
            .into_iter()
            .map(|(n, v)| (n.to_ascii_lowercase(), v))
            .collect(),
        body,
    })
}

/// The reply an [`HttpServerRequest`] is answered with — what a mount handler passes to
/// its `respond(res)`. The inbound twin of [`HttpResponse`]; separate for the same reason
/// [`HttpServerRequest`] is (no `ok` / `statusText` — those are things a *client* reads
/// off a response, not things a server chooses).
#[derive(Clone, Debug)]
pub struct HttpServerReply {
    /// The status code to send (`200` when the handler omits it).
    pub status: u16,
    /// Response headers as ordered `(name, value)` pairs.
    pub headers: Vec<(String, String)>,
    /// The response body's raw bytes (empty when there is none).
    pub body: Vec<u8>,
}

/// Why an [`LoopOp::HttpMount`] failed — a bind failure (the port is taken, the host
/// doesn't resolve) or a duplicate mount name. Rejects the `btv.http.mount` promise as a
/// `{ message }` table, like [`HttpError`].
#[derive(Clone, Debug)]
pub struct HttpMountError {
    pub message: String,
}

/// A request to the async runtime (the "event loop"), queued by the `btv.schedule`
/// / `btv.timer` / `vim.system` (`btv.run`) family and drained by the
/// server in `apply_lua_effects`. Each op carries a `cb_id` into `btv._cb_fns`
/// (the deferred-callback registry); the server either services it directly
/// ([`LoopOp::Schedule`], same-convergence deferral) or forwards it to the
/// background event-loop actor (timers and processes, which take wall-clock time).
/// The async analogue of [`PanelOp`]/[`LspOp`] — Lua queues, the server drives.
#[derive(Clone, Debug)]
pub enum LoopOp {
    /// `vim.schedule(fn)` — run callback `id` once, at the end of the current
    /// convergence (no wall-clock wait, no actor; serviced inside `run_pending`).
    Schedule { id: u64 },
    /// `btv._au_gate_done(id)` — an awaited autocmd gate (currently `BufWritePre`) has
    /// had all its handler promises settle. The server pops the parked follow-up (the
    /// deferred write) keyed by `id` and runs it. Same-convergence like `Schedule`; no
    /// actor (the wait already happened on the Lua promise).
    AuGateDone { id: u64 },
    /// `btv.timer` (`vim.defer_fn`) handle `:start` — arm a timer that fires callback
    /// `id` after `delay_ms`, then every `repeat_ms` while `repeat_ms > 0` (a
    /// one-shot when `repeat_ms == 0`). Forwarded to the event-loop actor.
    TimerStart {
        id: u64,
        delay_ms: u64,
        repeat_ms: u64,
    },
    /// A `btv.timer` (`vim.defer_fn`) handle's `:stop` — cancel the timer armed
    /// under `id`. A no-op if it already fired or was never armed.
    TimerStop { id: u64 },
    /// `vim.system(cmd, opts, on_exit)` with an `on_exit` — spawn `cmd` in the
    /// actor (off the server thread) and run callback `id` with the result when it
    /// exits. The pid is returned synchronously by the bridge; only the *wait* is
    /// async. `stdin` is fed to the child's standard input then closed (empty when
    /// the caller passes no `opts.stdin`; non-empty when `vim.system` is given one).
    Spawn {
        id: u64,
        cmd: Vec<String>,
        cwd: Option<String>,
        env: Vec<(String, String)>,
        stdin: Vec<u8>,
        /// Stream the child's stdout as it arrives (`btv.run_stream`'s streamed stdout):
        /// each newline-delimited batch fires the persistent stdout callback under
        /// `id`, and the final exit carries empty stdout (already delivered). When
        /// `false` (`vim.system`) the child runs to completion and the whole stdout
        /// is delivered once with the exit — the original one-shot behavior.
        stream: bool,
        /// Run on the **local** host regardless of the session's process routing
        /// (`btv._local_system_async`). `btv.run`/`btv.run_stream` default this `false` —
        /// they route to the session's `host_proc` (the daemon in an edit-host session).
        /// The `btv.plugins` manager sets it `true` for git: plugins are cloned onto the
        /// local disk (they load into the local Lua VM via the local runtimepath), never
        /// on the remote. See `docs/plans/2026-07-03-remote-aware-plugin-manager.md`.
        local: bool,
    },
    /// `handle:kill(signal)` on a `vim.system` handle spawned async — terminate the
    /// child running under `id`. A no-op if it already exited. The `signal`
    /// argument is accepted at the Lua surface for call-compatibility but not
    /// carried here: the actor terminates the child unconditionally (it has no
    /// libc binding to deliver an arbitrary signal), a documented approximation.
    Kill { id: u64 },
    /// `btv.process.open{ cmd, args, … }` — spawn a **duplex** child whose stdin
    /// stays open for [`ProcWrite`](LoopOp::ProcWrite) and whose stdout/stderr are
    /// streamed back as raw byte chunks ([`LoopEvent::ProcOut`](../../bemtvi_server)),
    /// not newline batches. The keystone for an in-Lua DAP / language-server-style
    /// client that frames its own protocol (Content-Length JSON) over a long-lived
    /// pipe — `btv.run`/`btv.run_stream` can't, since they close stdin at spawn and
    /// line-split stdout. Terminate it with the shared [`Kill`](LoopOp::Kill).
    ProcOpen {
        id: u64,
        cmd: Vec<String>,
        cwd: Option<String>,
        env: Vec<(String, String)>,
    },
    /// `handle:write(bytes)` on an [`btv.process`](LoopOp::ProcOpen) handle — feed
    /// `data` to the running child's still-open stdin (raw bytes, no framing added).
    /// A no-op if the child has exited / was killed.
    ProcWrite { id: u64, data: Vec<u8> },
    /// `handle:kill()` on an [`btv.process`](LoopOp::ProcOpen) handle — terminate the
    /// duplex child. Distinct from the one-shot [`Kill`](LoopOp::Kill) so a wasm
    /// session routes it to the duplex (`dproc_*`) daemon leg, not the one-shot
    /// (`proc_*`) one; natively both share the actor's process map.
    ProcClose { id: u64 },
    /// `btv.socket.connect{ host, port, … }` — open a **TCP** client connection whose
    /// bytes stream back raw ([`LoopEvent::SockData`](../../bemtvi_server)) and which
    /// accepts writes via [`SockWrite`](LoopOp::SockWrite). The duplex sibling of
    /// [`ProcOpen`](LoopOp::ProcOpen) for adapters that speak over a socket rather
    /// than stdio (a DAP `type = "server"` adapter). Close it with
    /// [`SockClose`](LoopOp::SockClose).
    SockConnect { id: u64, host: String, port: u16 },
    /// `handle:write(bytes)` on an [`btv.socket`](LoopOp::SockConnect) handle — send
    /// `data` over the connection (a no-op once it closed).
    SockWrite { id: u64, data: Vec<u8> },
    /// `handle:close()` on an [`btv.socket`](LoopOp::SockConnect) handle — shut the
    /// connection (a no-op if already closed).
    SockClose { id: u64 },
    /// `btv.fs.watch(path, opts)` — arm a filesystem watch on `path` (a subtree when
    /// `recursive`) that fires the watch stream under `id` with coalesced
    /// `{ kind, paths }` change batches, one per change class.
    ///
    /// The watch is always armed **where the session's files are**: the event-loop
    /// actor's local `notify` backend
    /// ([`LoopCommand::FsEventStart`](../../bemtvi_server)) in a local session, and the
    /// daemon's `luafs_watch` leg in a daemon session — natively via
    /// [`RemoteFsWatch`](../../bemtvi_server) and in the browser via the Worker's
    /// forward. A serverless (no-daemon) wasm session has no change source at all and
    /// fails the watch loud rather than arming a watch that never fires.
    FsWatch {
        id: u64,
        path: String,
        recursive: bool,
    },
    /// A `btv.fs.watch` stream's `:stop()` — cancel the watch armed under `id`. A
    /// no-op if it was never armed.
    FsUnwatch { id: u64 },
    /// An `btv.fs.*` one-shot op (`btv._fs_op`) — run `job` off the editor tick and
    /// resolve / reject the promise registered under `id` when it settles. Native:
    /// forwarded to the event-loop actor ([`LoopCommand::Fs`](../../bemtvi_server),
    /// run on `spawn_blocking` against its [`LuaFs`](crate::LuaFs) clone); the result
    /// returns inbound as [`LoopEvent::FsResult`](../../bemtvi_server) → a
    /// [`CallbackArgs::FsResult`]. Wasm: forwarded to the daemon `luafs` leg over
    /// WebTransport (the wasm `fs_op` seam — Phase 2 of the off-tick plan).
    ///
    /// `local` forces the op onto the **local** [`LuaFs`](crate::LuaFs) even in a session
    /// whose `btv.fs` routes to a daemon (`btv._local_fs_op`). `btv.fs.*` defaults it `false`
    /// (session routing). The `btv.plugins` manager sets it `true` for its clone / discover
    /// / source ops — plugin management is a local-VM concern (`require` + runtimepath are
    /// local), so it must see the local disk, not the remote's. See
    /// `docs/plans/2026-07-03-remote-aware-plugin-manager.md`.
    Fs { id: u64, job: FsJob, local: bool },
    /// An `btv.git.*` one-shot op (`btv._git_op`) — run `job` off the editor tick and
    /// resolve / reject the promise registered under `id` when it settles. Native:
    /// forwarded to the event-loop actor ([`LoopCommand::Git`](../../bemtvi_server), run
    /// on `spawn_blocking` through `bemtvi_git::run_git_job`); the result returns inbound
    /// as [`LoopEvent::GitResult`](../../bemtvi_server) → a [`CallbackArgs::GitResult`].
    /// Daemon / wasm: forwarded to the daemon `git_op` leg (git runs daemon-side, where
    /// the files are); a serverless session with no daemon rejects it loud (there is no
    /// in-browser git engine and no OPFS-git — the tier-1 boundary for this feature).
    ///
    /// `local` forces the op onto the **local** git engine even in a daemon session
    /// (`btv._local_git_op` → `btv.git_local.*`), the git twin of the [`Fs`](LoopOp::Fs)
    /// `local` flag: the plugin manager operates on the client's on-disk plugin repos
    /// (which load into the local Lua VM), so it must see local disk, not the remote's.
    ///
    /// `buf` (only on a `diff_file` job, from `btv.git.diff_file`'s `opts.buf`) names a
    /// buffer whose content is the new side: the server fills the job's `text` with the
    /// bytes a write of that buffer would save, before the job leaves for the actor or the
    /// daemon, so it never crosses a wire and the Lua caller never copies the buffer.
    Git {
        id: u64,
        job: GitJob,
        local: bool,
        buf: Option<u64>,
    },
    /// An `btv.http.fetch` request (`btv._http_fetch`) — run the round-trip off the editor
    /// tick and resolve / reject the promise registered under `id` when it settles.
    /// `local` forces it onto the **local** network (the actor's `ureq`, or the browser's
    /// own `fetch()`) even in a session whose `btv.http` routes to a daemon
    /// (`btv._local_http_fetch`) — the HTTP twin of the [`Fs`](LoopOp::Fs) `local` flag;
    /// `false` follows the session routing (the daemon in an edit-host session). Native:
    /// forwarded to the event-loop actor ([`LoopCommand::Http`](../../bemtvi_server), run
    /// `ureq` on `spawn_blocking` — or, when `!local`, over the `http_op` leg); the result
    /// returns inbound as [`LoopEvent::HttpResult`](../../bemtvi_server) → a
    /// [`CallbackArgs::HttpResult`]. Wasm: forwarded to `HttpEffects::http_op` (the browser
    /// `fetch()`, or the daemon `http_op` leg when connected and `!local`).
    Http {
        id: u64,
        request: HttpRequest,
        local: bool,
    },
    /// `btv.http.mount{ name, on_request }` — publish a plugin's subroute at
    /// `/plugin/<name>/*` on the editor's **one** listener, binding that listener first if
    /// this is the first mount. Settles the promise registered under `id` with the mount's
    /// URL ([`CallbackArgs::HttpMountResult`]), or rejects it on a bind failure / a
    /// duplicate name.
    ///
    /// Carries no address: `'httphost'`/`'httpport'` live on the editor, which this side of
    /// the bridge cannot see. The effects layer reads them off the editor as it dispatches
    /// and hands the actor a concrete `host:port` — so the option stays the single source of
    /// truth and the actor never reads editor state (which is `!Send` and lives on the
    /// editor thread).
    ///
    /// Nothing binds until this op arrives: a config with no HTTP plugin opens no port and
    /// spawns no task. Native only — a browser tab cannot bind a TCP port, so the wasm arm
    /// routes to the Service Worker seam instead.
    HttpMount {
        id: u64,
        name: String,
        /// How long the request may sit unanswered before the client gets a `504` and the
        /// slot is reclaimed — `opts.timeout`. Guards the leak of a handler that never
        /// calls `respond`.
        timeout_ms: u64,
    },
    /// `respond(res)` inside a mount handler — answer the in-flight request `req_id`.
    ///
    /// `req_id` is globally unique across every mount (one counter in the actor), so this
    /// carries no mount id: the actor completes whichever pending request holds it. A
    /// `req_id` the actor no longer knows (it timed out, or the mount closed) is dropped —
    /// the Lua side detects that case first and notifies loud, so it is never a silent
    /// success here.
    HttpRespond { req_id: u64, reply: HttpServerReply },
    /// `mount:close()` — retire the route registered under `id`. In-flight requests for it
    /// are dropped (their clients get a `503`). The listener itself stays bound for the
    /// session: an idle listener costs nothing, and a stable origin survives a plugin
    /// reload.
    HttpUnmount { id: u64 },
}

/// A buffer-local *option* write queued by the Lua side, drained by the server in
/// `apply_lua_effects` and applied to the live editor — the buffer analogue of
/// [`LspOp`]/[`LoopOp`]. Reads (`nvim_buf_get_lines`, the cursor) need no op: they read
/// the Rust→Lua *mirror* the server pushes via
/// [`crate::LuaRuntime::set_buf_mirror`] before running Lua.
///
/// Buffer mutations a config / plugin reaches: a buffer-local option write (`vim.bo`)
/// and the buffer-*text* writes — whole-line `set_lines` (`btv.buf.set_lines` /
/// `nvim_buf_set_lines`) and precise-range `set_text` (`btv.buf.set_text` /
/// `nvim_buf_set_text`). All are queued here and applied after the chunk (the Lua VM
/// can't touch the live editor mid-chunk). The rest of the lifecycle surface
/// (`nvim_create_buf`, `nvim_buf_delete`) is still absent — added when a real need lands.
#[derive(Clone, Debug)]
pub enum BufOp {
    /// `vim.bo[bufnr].<opt> = value` / `nvim_set_option_value(name, value, {buf})`
    /// — set a buffer-local option (`tabstop`/`shiftwidth`/`expandtab`) on the
    /// live editor's buffer `bufnr`. The Lua side has already canonicalized the
    /// name and updated its option mirror (write-through); the server applies the
    /// value to the core buffer after the chunk.
    SetOption {
        bufnr: u64,
        /// Canonical option name (`tabstop` / `shiftwidth` / `expandtab`).
        name: String,
        value: OptionValue,
    },
    /// `vim.o.<opt> = value` / `vim.go.<opt> = value` for a **buffer-local** option —
    /// write the option's *global value*, the tier every newly created buffer is born
    /// from (vim's `:setglobal`, and the reason a config's `vim.opt.tabstop = 3` reaches
    /// files opened later). Carries no `bufnr`: it targets the tier, not a buffer. The
    /// core rejects, loudly, a name whose value the read decides (see
    /// `docs/plans/2026-08-01-global-local-options.md`).
    SetGlobalOption {
        /// Canonical option name (`tabstop` / `expandtab` / `foldmethod` / …).
        name: String,
        value: OptionValue,
    },
    /// `btv.buf.set_lines(bufnr, start, end, _, lines)` / `nvim_buf_set_lines` — replace
    /// lines `[start, end)` of buffer `bufnr` with `lines`. `start`/`end` are 0-based,
    /// end-exclusive, and already resolved + clamped against the live line count by the
    /// Lua front (which validates the shape and fails loud synchronously); the server
    /// applies it via [`Editor::api_set_lines`](bemtvi_core::Editor::api_set_lines), which
    /// is the lone text-mutation entry point and itself fails loud on a read-only buffer.
    SetLines {
        bufnr: u64,
        start: usize,
        end: usize,
        lines: Vec<String>,
    },
    /// `btv.buf.set_text(bufnr, sr, sc, er, ec, lines)` / `nvim_buf_set_text` — replace
    /// the character range `(sr, sc)..(er, ec)` (0-based, end-exclusive, columns byte
    /// offsets) with `lines` joined by `\n` (no trailing newline). The precise sub-line
    /// counterpart of [`SetLines`](Self::SetLines); the Lua front validates the shape
    /// (a list of newline-free strings, a modifiable buffer) synchronously and fails
    /// loud, and the server applies it via
    /// [`Editor::api_set_text`](bemtvi_core::Editor::api_set_text), which fails loud on a
    /// read-only buffer or an inverted span.
    SetText {
        bufnr: u64,
        start_row: usize,
        start_col: usize,
        end_row: usize,
        end_col: usize,
        lines: Vec<String>,
    },
}

/// An extmark mutation queued by the `nvim_buf_set_extmark` / `_del_extmark` /
/// `_clear_namespace` Lua family, drained by the server into the target buffer's
/// [`ExtmarkStore`](bemtvi_core::ExtmarkStore). Positions ride as neovim's 0-based
/// `(row, col)`; the server converts them to byte offsets against the live buffer
/// (the conversion needs the rope, which the Lua side can't see). The Lua front
/// has already updated its `btv._extmarks` mirror (read-after-write within the
/// chunk); this op makes the core catch up after the chunk.
/// One `{text, hl_group}` chunk of a `virt_text` / `virt_lines` payload, lowered
/// from the neovim chunk form by the Lua bridge. `hl_group == None` draws in the
/// window's normal colors. The server maps this into `bemtvi_core`'s `VirtChunk`.
#[derive(Clone, Debug)]
pub struct VirtChunkData {
    pub text: String,
    pub hl_group: Option<String>,
}

/// The virtual-text decoration payload of `nvim_buf_set_extmark`, carried by
/// [`ExtmarkOp::Set`]. The Lua bridge ([`crate::install`]) lowers the neovim
/// `decoration` table into this plain form (no mlua types); the server
/// ([`apply_extmark_op`](../../bemtvi_server)) resolves the `virt_text_pos` /
/// `hl_mode` strings and `virt_text_win_col` into `bemtvi_core`'s typed
/// `VirtTextPos` / `HlMode` before storing the mark. Fields mirror neovim's.
#[derive(Clone, Debug, Default)]
pub struct VirtDecorData {
    pub virt_text: Vec<VirtChunkData>,
    /// `"eol"` | `"inline"` | `"overlay"` | `"right_align"`; `None` ⇒ eol default.
    pub virt_text_pos: Option<String>,
    /// Fixed 0-based window column (neovim's `virt_text_win_col`); wins over `pos`.
    pub virt_text_win_col: Option<i64>,
    pub virt_text_hide: bool,
    /// `btv`-native: paint the virtual text in its highlight group's **foreground**
    /// only, letting the surface's own background through (neovim has no equivalent;
    /// see [`bemtvi_core::VirtDecor::virt_text_fg_only`]).
    pub virt_text_fg_only: bool,
    /// `"replace"` | `"combine"` | `"blend"`; `None` ⇒ replace default.
    pub hl_mode: Option<String>,
    pub virt_lines: Vec<Vec<VirtChunkData>>,
    pub virt_lines_above: bool,
    /// btv-native: draw `virt_lines` in place of the line's text rows (see
    /// [`bemtvi_core::VirtDecor::virt_lines_replace`]).
    pub virt_lines_replace: bool,
    /// Gutter sign glyph (neovim's `sign_text`); `None` ⇒ no sign.
    pub sign_text: Option<String>,
    /// Highlight group for the sign glyph (neovim's `sign_hl_group`).
    pub sign_hl_group: Option<String>,
    /// `btv`-native whole-line fill `(text, hl_group)`: the text repeated across the
    /// line's width. `None` ⇒ no fill.
    pub line_fill: Option<VirtChunkData>,
    /// neovim's `line_hl_group` — a highlight group backing the whole line's
    /// background (full width, `hl_eol` semantics), projected as the per-window
    /// `line_bg` layer painted under the text. `None` ⇒ no line background.
    pub line_hl_group: Option<String>,
    /// `btv`-native text for the gutter text column (between the line numbers and
    /// the text) as `{text, hl_group}` chunks; empty ⇒ none. See
    /// [`bemtvi_core::VirtDecor::gutter_text`].
    pub gutter_text: Vec<VirtChunkData>,
}

#[derive(Clone, Debug)]
pub enum ExtmarkOp {
    /// Create-or-replace a mark `(bufnr, ns, id)`. `end_row`/`end_col` are absent
    /// for a point mark; `hl_group` is absent when the mark carries no highlight.
    /// `decor` carries the virtual-text/lines payload (`None` for a plain
    /// position/highlight mark); the Lua bridge has lowered the neovim
    /// `decoration` table into [`VirtDecorData`], and the server resolves that
    /// into `bemtvi_core`'s `VirtDecor` (the position/hl-mode strings → enums).
    Set {
        bufnr: u64,
        ns: u32,
        id: u64,
        row: i64,
        col: i64,
        end_row: Option<i64>,
        end_col: Option<i64>,
        hl_group: Option<String>,
        priority: u32,
        decor: Option<Box<VirtDecorData>>,
        /// Anchor gravity (neovim's `right_gravity` / `end_right_gravity`; defaults
        /// `true` / `false`). A plugin sets `false` / `true` for a range that grows
        /// as text is typed into it — see [`bemtvi_core::Extmark::right_gravity`].
        right_gravity: bool,
        end_right_gravity: bool,
    },
    /// Delete mark `(bufnr, ns, id)`.
    Del { bufnr: u64, ns: u32, id: u64 },
    /// Clear namespace `ns` over lines `[line_start, line_end)` (neovim's range:
    /// 0-based, `line_end == -1` ⇒ end of buffer).
    Clear {
        bufnr: u64,
        ns: u32,
        line_start: i64,
        line_end: i64,
    },
}

/// A scalar option value carried by [`BufOp::SetOption`] / [`GlobalOptionOp`] /
/// [`WindowOp::SetOption`]: a number for `tabstop`/`shiftwidth`, a boolean for
/// `expandtab`, a string for `statusline`. Kept free of `mlua` types (the bridge
/// converts the Lua value into this) so the server can match on it directly. Not
/// `Copy` since [`OptionValue::String`] owns its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionValue {
    Number(i64),
    Bool(bool),
    /// A string option (`statusline`, …). Only the global scope wires one today;
    /// the buffer/window bridges never produce this variant.
    String(String),
}

/// A register write queued by `vim.fn.setreg`, drained by the server into the
/// live editor's register file after the chunk — the register analogue of
/// [`BufOp`] / [`GlobalOptionOp`]. Reads (`vim.fn.getreg` / `getregtype`)
/// resolve against the `btv._registers` mirror the server pushes before running
/// Lua, so only the write needs an op. The Lua bridge has already rejected
/// read-only specials and folded an uppercase name / `a` flag into `append`.
#[derive(Clone, Debug)]
pub struct RegisterSetOp {
    /// Register name (lowercase / digit / `-` / `"`; never an uppercase or a
    /// read-only special — the Lua side resolves those first).
    pub name: char,
    pub text: String,
    /// Linewise (`V`) when set, charwise (`v`) otherwise. Blockwise is rejected
    /// at the Lua bridge until visual-block mode lands.
    pub linewise: bool,
    /// Append to the register's current contents instead of overwriting.
    pub append: bool,
}

/// A `btv.clipboard.read` / `write` queued for the server, which runs it against the
/// clipboard provider and settles callback `id` with a
/// [`CallbackArgs::ClipboardResult`]. Async on every platform: in the browser only the
/// page can reach `navigator.clipboard`, so there the op round-trips through it.
#[derive(Clone, Debug)]
pub struct ClipboardOp {
    /// The callback the result settles (`btv._run_cb(id, false, err, value)`).
    pub id: u64,
    pub kind: ClipboardOpKind,
}

/// What a [`ClipboardOp`] does.
#[derive(Clone, Debug)]
pub enum ClipboardOpKind {
    /// Read the clipboard's text.
    Read,
    /// Put `text` on the clipboard; `linewise` marks it as whole lines for `"+p`.
    Write { text: String, linewise: bool },
}

/// A user tree-sitter text-object binding queued by `btv.textobject.map`. `lhs` is
/// the full `i`/`a` + object-key sequence (`"il"`, `"af"`); `capture` is the exact
/// `textobjects.scm` capture to select (`Some("loop.inner")`, `Some("function.around")`)
/// or `None` to unbind. The server applies it to the editor's text-object registry
/// (`Editor::set_textobject_map`). Not treesitter-engine state, so it flows in its
/// own op queue rather than [`TsOp`] (which is native-only) — the binding is plain
/// editor state and applies in every build.
#[derive(Clone, Debug)]
pub struct TextObjectOp {
    pub lhs: String,
    pub capture: Option<String>,
}

/// A mouse gesture queued by the `btv.test` harness (`t:mouse`) for the server to
/// replay at the same seam the client's `btv_input_mouse` RPC lands on. There is no
/// plugin-facing spelling: a plugin has no business synthesising the user's pointer,
/// but a SPEC is the user, and without this a mouse-driven feature — every gesture in
/// examples/mouse, every widget in examples/mouse-widgets — could not be tested at all.
#[derive(Clone, Debug)]
pub struct MouseOp {
    pub button: String,
    pub action: String,
    pub modifier: String,
    pub row: usize,
    pub col: usize,
}

/// A `nvim_feedkeys(keys, mode, …)` request: enqueue `keys` (vim key-notation)
/// into the server's typeahead, to be processed at the end of the current input
/// batch / off-tick settle. `remap` (the `m`/default flag, cleared by `n`) routes
/// the fed keys through the mapping engine; `insert` (the `i` flag) puts them at
/// the front of the typeahead instead of the back. The server parses `keys` and
/// drains them after the chunk — Lua queues, the server feeds.
#[derive(Clone, Debug)]
pub struct FeedKeysOp {
    /// The keys to feed, as vim notation (`parse_keys` turns them into `Key`s).
    pub keys: String,
    /// Route the keys through the mapping engine (the `m`/default flag) rather
    /// than straight to the editor (the `n` noremap flag).
    pub remap: bool,
    /// Insert at the FRONT of the typeahead (the `i` flag) rather than appending.
    pub insert: bool,
    /// Whether these keys stand in for what the USER typed. Plugin typeahead does
    /// not (an in-flight `<F2>` recording must not capture what a plugin fed), but
    /// the `btv.test` harness's `t:feed` is the user's keyboard by definition — and
    /// without the distinction a spec could never record a macro, or test anything
    /// else that keys off what was typed.
    pub typed: bool,
}

/// A global (editor-wide) option mutation queued by `vim.o` for a search option
/// (`ignorecase` / `smartcase` / `wrapscan` / `hlsearch` / `incsearch`), the
/// global analogue of [`BufOp::SetOption`] / [`WindowOp::SetOption`]. The Lua
/// side has canonicalized `name` and written through its `btv._go_mirror`; the
/// server applies the value to the editor's global options after the chunk.
/// These are all boolean today, but the value rides as an [`OptionValue`] for
/// symmetry with the buffer/window bridges (and so a numeric global can land here
/// later without changing the wire shape).
#[derive(Clone, Debug)]
pub struct GlobalOptionOp {
    /// Canonical option name (`ignorecase` / `smartcase` / …).
    pub name: String,
    pub value: OptionValue,
}

/// A per-workspace **option override** queued by `btv.wso`, drained by the server into the
/// editor's workspace overlay (`Editor::set_workspace_option`) after the chunk. `value`
/// `Some` sets the override (winning over the global value), `None` clears it
/// (`btv.wso.foo = nil` → back to the global value). The Lua side has canonicalized `name`
/// and written through `btv._wso_mirror`. Only global options are valid; the core validates.
#[derive(Clone, Debug)]
pub struct WorkspaceOptionOp {
    /// Canonical option name (`ignorecase` / `mouse` / …).
    pub name: String,
    /// The override value (`Some`), or `None` to clear the override.
    pub value: Option<OptionValue>,
}

/// One structured quickfix item from `setqflist(list, …)` — the Lua-side dict
/// form, before the server resolves it into a `bemtvi_core::QfEntry`. Mirrors the
/// keys vim's `setqflist` accepts; absent keys arrive as their zero value.
#[derive(Clone, Debug, Default)]
pub struct QfItem {
    pub filename: Option<String>,
    pub bufnr: i32,
    pub module: String,
    pub lnum: usize,
    pub end_lnum: usize,
    pub col: usize,
    pub end_col: usize,
    pub vcol: bool,
    pub nr: i32,
    pub pattern: String,
    pub text: String,
    /// Type char as a (possibly empty) string — `"E"`/`"W"`/`"I"`/`"N"`.
    pub typ: String,
    /// Whether vim considers the item valid (jumpable). The Lua side defaults this
    /// to "has a line number" when the dict omits `valid`.
    pub valid: bool,
}

/// A `setqflist(list, action, what)` request, drained by the server into the
/// editor's quickfix list after the chunk. Exactly one of `items` (the structured
/// form) or `lines` (raw text parsed against `efm`) is set.
#[derive(Clone, Debug)]
pub struct QfSetOp {
    /// Structured items (the `list` / `what.items` form).
    pub items: Option<Vec<QfItem>>,
    /// Raw output lines to parse (the `what.lines` form).
    pub lines: Option<Vec<String>>,
    /// `'errorformat'` for `lines`; `None` uses the editor's option.
    pub efm: Option<String>,
    /// Action: `' '` (new / replace) / `'a'` (append) / `'r'` (replace current).
    pub action: char,
    /// List title (`what.title`), if given.
    pub title: Option<String>,
    /// After populating, open the quickfix window iff the list is non-empty
    /// (`:cwindow`). Set by `:make`/`:grep`; always `false` for plain `setqflist`.
    pub open: bool,
    /// After populating, jump to the first valid entry (`:cfirst`). Set by a
    /// no-bang `:make`/`:grep`; always `false` for plain `setqflist`.
    pub goto_first: bool,
    /// Target a window's **location list** instead of the global quickfix list:
    /// `Some(window_id)` for `setloclist`/`:lmake`/`:lgrep`, `None` (the common
    /// case) for the quickfix list. `Some(0)` means "the current window at drain
    /// time" (vim's `winnr` 0).
    pub loclist_win: Option<u64>,
    /// "Send/add these results to a list" (`btv.qf.{send,add}_to_{loc,qf}list`): route
    /// `items` through [`Editor::list_send`], which honors `'qfdock'` — a dock tab
    /// (bemtvi) or a split (vim/telescope) — instead of the plain `loclist_win`-targeted
    /// write. The `action` char picks send (new) vs add (append); `loclist_win`
    /// (`None` = quickfix, `Some` = location) picks the kind. `false` for every other
    /// `setqflist`/`setloclist`/`:make` path.
    pub send: bool,
    /// Target a window-independent **named list** instead of the quickfix /
    /// location list: `Some(name)` interns the name to its `NamedListId` and writes
    /// that list (the `btv.qf.list(name, …)` path). Takes precedence over `loclist_win`
    /// when set; `None` (the common case) leaves the quickfix / loclist routing
    /// untouched.
    pub named: Option<String>,
}

/// A lifecycle op on a window-independent **named list**, drained by the server
/// after the chunk — the `btv.qf.show` / `btv.qf.drop` half of the named-list surface,
/// separate from the item-write [`QfSetOp`] so a show always runs *after* the
/// refresh that precedes it (the server drains [`QfSetOp`]s first), with no
/// `set_current` + `on_next_tick` dance.
#[derive(Clone, Debug)]
pub enum NamedListOp {
    /// `btv.qf.show(name)` — open or focus the named list's bottom-dock tab
    /// (`Editor::named_list_show`).
    Show(String),
    /// `btv.qf.drop(name)` — forget the core named list: close its tab and remove its
    /// registry entry (`Editor::named_list_drop`).
    Drop(String),
}

/// One queued effect whose position relative to the others in this queue is
/// **program order**: an ex-command from `vim.cmd`, a highlight-group definition, a
/// `setqflist`/`setloclist` write, or a named-list show/drop. These used to be
/// separate buckets drained one after another, which silently reordered the chunk
/// that wrote them — the natural "fill a list, then open it"
/// (`vim.fn.setloclist(0, …)` then `vim.cmd("lopen")`) ran the open *first*, against
/// an empty list, and a colorscheme's `vim.cmd("hi clear")` ran *after* the
/// `nvim_set_hl` calls that follow it, wiping every group the scheme had just defined.
/// Sharing one queue makes the order they were written in the order they run.
pub enum Sequenced {
    /// An ex-command requested via `vim.cmd(...)`.
    Command(String),
    /// A highlight-group definition from `nvim_set_hl` / `btv.hl.define`.
    Highlight(HlSet),
    /// A `setqflist` / `setloclist` write.
    QfSet(QfSetOp),
    /// A `btv.qf.show` / `btv.qf.drop` on a named list.
    NamedList(NamedListOp),
    /// `btv.pos.set("'x", pos)` — set mark `name` in buffer `bufnr` (`0` = current)
    /// at the 0-based `(line, col)`. Program-ordered so the common
    /// `setpos("'<") setpos("'>") cmd("normal! gv")` sees its marks.
    SetMark {
        bufnr: u64,
        name: char,
        line: usize,
        col: usize,
    },
}

/// A treesitter bridge request queued by `vim.treesitter.start` / `stop`, the
/// `btv.treesitter.set_query` → native-engine seam. The Lua side queues an
/// override that the server pushes straight to the engine — no Lua merge or
/// runtimepath resolution (highlight on/off and the language are declarative
/// buffer state now: `btv.bo.ts_highlight` / `btv.bo.filetype`, not ops).
#[derive(Clone, Debug)]
pub enum TsOp {
    /// `btv.treesitter.set_query(lang, name, text|nil)`: install `text` as the
    /// `(lang, name)` query override directly on the engine. `text = None` drops
    /// the override, reverting to the engine's on-disk query.
    SetQuery {
        lang: String,
        name: String,
        text: Option<String>,
    },
    /// `btv.treesitter.highlight(lang, text)`: highlight the off-buffer snippet `text`
    /// in `lang` (the stateless preview highlighter, injections included) and settle
    /// the promise `cb_id` with the resulting spans. Lets a plugin token-colour an
    /// arbitrary snippet — the help window's `>lua` code blocks — without opening a
    /// buffer. Runs wherever the editor's engine lives; on the wasm serverless build
    /// (JS-side highlighter) it resolves to no spans, so the caller degrades to plain.
    Highlight {
        lang: String,
        text: String,
        cb_id: u64,
    },
    /// `btv.treesitter.query(buf, query, { rows })`: run `query` over buffer `buf`'s
    /// tree, restricted to the 0-based rows `[first, last)` when `rows` is given, and
    /// settle `cb_id` with the matches ([`CallbackArgs::TsQuery`]). An ask the engine
    /// can't answer *yet* (grammar loading, parse unfinished) is parked by the server
    /// and settled when it can be.
    Query {
        buf: u64,
        query: String,
        rows: Option<(usize, usize)>,
        cb_id: u64,
    },
    /// `btv.treesitter.reload(lang)`: look for `lang`'s grammar again.
    Reload { lang: String },
    /// `btv.treesitter.installed()`: settle `cb_id` with the languages that have a grammar
    /// to highlight with.
    Installed { cb_id: u64 },
    /// `btv.treesitter.fragment_context(lang, templates)`: install the framings the
    /// **fragment** highlighter (LSP hover / completion-docs code blocks) tries, in
    /// order, when a snippet doesn't parse on its own — each a template with one
    /// `%s` where the snippet goes (`"struct __btv {\n%s\n}"`). Replaces the
    /// language's list; an empty list turns the ladder off for it. Plain editor-side
    /// engine config, applied in every build: the wasm JS-side highlighter does no
    /// off-buffer highlighting at all, so it simply has no ladder to configure.
    SetFragmentContext {
        lang: String,
        templates: Vec<String>,
    },
}

/// Where a [`WindowOp::Jump`] opens its target — the picker's confirm gesture.
/// Mirrors `bemtvi_core`'s `PickerOpenMode`; the server maps each to the matching
/// `Editor::jump_to{,_tab,_split}` call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpenTarget {
    /// `<CR>` — the focused window, honoring `'switchbuf'` (`Editor::jump_to`).
    #[default]
    Current,
    /// `<C-t>` — a new tab (`Editor::jump_to_tab`).
    Tab,
    /// `<C-x>` — a horizontal split (`Editor::jump_to_split`).
    Split,
    /// `<C-v>` — a vertical split (`Editor::jump_to_split`).
    Vsplit,
}

impl OpenTarget {
    /// Parse the `btv._jump_to` mode string; unknown / absent ⇒ [`Self::Current`].
    pub fn from_mode(mode: Option<&str>) -> Self {
        match mode {
            Some("tab") => OpenTarget::Tab,
            Some("split") => OpenTarget::Split,
            Some("vsplit") => OpenTarget::Vsplit,
            _ => OpenTarget::Current,
        }
    }
}

/// A window mutation queued by the window Lua API (`vim.api.nvim_set_current_win`,
/// `nvim_win_set_buf`/`set_cursor`/`set_width`/`set_height`/`close`, `nvim_open_win`),
/// drained by the server in `apply_lua_effects` and applied to the live editor —
/// the window analogue of [`BufOp`]. Reads (`nvim_list_wins`, `nvim_win_get_*`)
/// need no op: they resolve against the `btv._wins` mirror the server pushes
/// before running Lua. `0` is the current window/buffer, resolved server-side.
#[derive(Clone, Debug)]
pub enum WindowOp {
    /// `nvim_set_current_win(win)` — focus window `win`.
    SetCurrent { win: u64 },
    /// `nvim_win_set_buf(win, buf)` — rebind window `win` to buffer `buf`.
    SetBuf { win: u64, buf: u64 },
    /// `nvim_win_set_cursor(win, {row, col})` — move window `win`'s cursor.
    /// `line` is 0-based (the prelude converts neovim's 1-based row); `col` is the
    /// 0-based byte column.
    SetCursor { win: u64, line: usize, col: usize },
    /// `btv.win.select_range(win, s_row, s_col, e_row, e_col, opts)` — enter Select
    /// mode over the 0-based, end-exclusive byte range in window `win` (the P6
    /// snippet-engine placeholder primitive; see [`Editor::select_range_in_window`]).
    /// `escape_insert` picks where `<Esc>` lands: `true` keeps the default and parks in
    /// Insert (`on_escape = "insert"`, the default), `false` keeps it and drops to
    /// Normal (`on_escape = "normal"`, vim's `v_CTRL-G`).
    SelectRange {
        win: u64,
        s_row: usize,
        s_col: usize,
        e_row: usize,
        e_col: usize,
        escape_insert: bool,
    },
    /// `btv._jump_to(path, line, col[, mode])` — navigate to `path` and land the
    /// cursor at the 0-based `(line, col)` (byte column). The non-reloading
    /// navigation primitive behind `btv.picker.edit`'s located jump: unlike a
    /// `:edit`, it reuses an already-open buffer (cwd-aware, so an absolute path
    /// finds a relatively-named buffer) and never guards on `modified` — a jump
    /// navigates, it does not discard edits or reopen. `target` is the picker's
    /// confirm gesture: `Tab`/`Split`/`Vsplit` (`<C-t>`/`<C-x>`/`<C-v>`) open in a
    /// fresh tab / split, `Current` honors `'switchbuf'` via `Editor::jump_to`.
    /// `to_main` crosses back to the Main layer first (the source's `layer = "main"`),
    /// so a file picked while focused in a dock lands in the editor, not the sidebar.
    Jump {
        path: String,
        line: usize,
        col: usize,
        target: OpenTarget,
        to_main: bool,
    },
    /// `btv._open(path)` — open `path` honoring `'switchbuf'` (the `btv.picker` files
    /// source's location-less confirm). A buffer already shown in another tab
    /// (`usetab`) / the current tab (`useopen`) is focused there; otherwise it edits
    /// in the current window. Unlike [`Jump`](Self::Jump) it does not force a cursor
    /// position — a reused window keeps its place. See `Editor::open_path_switchbuf`.
    /// `to_main` crosses back to the Main layer first (see [`Jump`](Self::Jump)).
    OpenSwitchbuf { path: String, to_main: bool },
    /// `btv._buf_switch(bufnr[, mode])` — show an already-loaded buffer (the
    /// `btv.picker` buffers source's confirm). `Current` honors `'switchbuf'` (focus a
    /// window already showing it, switching tabs for `usetab`, else swap it into the
    /// current window); `Tab`/`Split`/`Vsplit` (`<C-t>`/`<C-x>`/`<C-v>`) always open
    /// it in a new tab / split. See `Editor::switch_to_buffer_switchbuf` /
    /// `open_buffer_in_tab` / `open_buffer_in_split`. `to_main` crosses back to the
    /// Main layer first (see [`Jump`](Self::Jump)); the default `buffers` source
    /// leaves it off so it stays scoped to the focused layer.
    BufSwitch {
        buf: u64,
        target: OpenTarget,
        to_main: bool,
    },
    /// `vim.fn.winrestview({ topline = N })` (run via `nvim_win_call`) — scroll
    /// window `win` so its first visible line is `top` (0-based; the prelude
    /// converts neovim's 1-based `topline`).
    /// `skip` opens the view partway through it: that many of its screen rows
    /// scrolled off above the window (`'displaymotion'` only).
    SetTopline { win: u64, top: usize, skip: usize },
    /// `btv.win.set_leftcol(win, N)` — horizontally scroll window `win` so its first
    /// visible screen column is `leftcol` (0-based). The `'nowrap'` companion of
    /// [`SetTopline`](Self::SetTopline) for a side-by-side / scrollbind plugin.
    SetLeftcol { win: u64, leftcol: usize },
    /// `nvim_win_set_width(win, width)` — set window `win`'s column width.
    SetWidth { win: u64, width: usize },
    /// `nvim_win_set_height(win, height)` — set window `win`'s text-row height.
    SetHeight { win: u64, height: usize },
    /// `vim.wo[win].<opt> = value` / `nvim_win_set_option(win, name, value)` — set a
    /// window-local option (the number gutter) on window `win`. The prelude has
    /// canonicalized `name`; a boolean rides as [`OptionValue::Bool`].
    /// `vim.go.<opt> = value` / `vim.opt_global.<opt> = value` for a **window-local**
    /// option — write the option's *global value* (vim's `:setglobal`). Carries no `win`:
    /// it targets the tier, not a window. A split still copies the window it came from,
    /// so this is what `:setglobal` reads/writes and what seeds a window minted with no
    /// source to copy (a dock, the quickfix tab).
    SetGlobalOption {
        /// Canonical option name (`number` / `scrolloff` / `signcolumn` / …).
        name: String,
        value: OptionValue,
    },
    SetOption {
        win: u64,
        name: String,
        value: OptionValue,
    },
    /// `nvim_win_close(win, force)` — close window `win`.
    Close { win: u64, force: bool },
    /// `nvim_open_win(buf, enter, config)` (split form) — split the focused window
    /// onto buffer `buf`. `vertical` makes it a vsplit; `enter == false` keeps
    /// focus on the previous window.
    Open {
        buf: u64,
        vertical: bool,
        enter: bool,
    },
    /// `nvim_open_win(buf, enter, config)` (float form) — open a floating window
    /// onto buffer `buf`, positioned by the float config. The prelude has already
    /// validated the string fields (`relative`/`anchor`/`border`) against the
    /// supported set and errored loudly otherwise, so the drain trusts them. `win`
    /// (`0` = current) is the parent for `relative == "win"`; ignored otherwise.
    OpenFloat {
        buf: u64,
        enter: bool,
        relative: String,
        win: u64,
        anchor: String,
        row: i64,
        col: i64,
        /// Size spec — cells (`"40"`) or a viewport fraction (`"50vw"` / `"30vh"` /
        /// `"50%"`); parsed server-side into an [`Extent`](bemtvi_core::Extent).
        width: String,
        height: String,
        /// High-level alignment keyword (`"top-right"` / `"center"` / …) or `None`
        /// for the low-level `anchor`/`row`/`col` form. Validated by the prelude.
        align: Option<String>,
        /// Edge inset `[top, right, bottom, left]` in cells for an aligned float.
        margin: [u64; 4],
        zindex: u32,
        focusable: bool,
        border: String,
        title: Option<String>,
    },
    /// `nvim_win_set_config(win, config)` — reconfigure window `win` from a
    /// **partial** config: every field is `Option`, `None` meaning "key absent,
    /// leave unchanged" (the merge happens in the core). `relative == Some("")` is
    /// the re-tile form (convert a float back to a split). `parent` is the
    /// `relative == "win"` anchor (`0` = current). The prelude validated the
    /// enumerated strings before queuing, so the drain trusts them.
    SetConfig {
        win: u64,
        relative: Option<String>,
        parent: u64,
        anchor: Option<String>,
        row: Option<i64>,
        col: Option<i64>,
        /// Size spec — cells or a viewport fraction; `None` leaves it unchanged.
        width: Option<String>,
        height: Option<String>,
        /// Alignment update: `None` = unchanged, `Some("")` = clear back to the
        /// `anchor`/`row`/`col` form, `Some(word)` = set the alignment.
        align: Option<String>,
        /// Edge inset `[top, right, bottom, left]`; `None` leaves it unchanged.
        margin: Option<[u64; 4]>,
        zindex: Option<u32>,
        focusable: Option<bool>,
        border: Option<String>,
        title: Option<String>,
    },
}

/// A tab-page mutation queued by the tab Lua API (`vim.api.nvim_set_current_tabpage`),
/// drained by the server in `apply_lua_effects` and applied to the live editor —
/// the tab analogue of [`WindowOp`]. Reads (`nvim_list_tabpages`,
/// `nvim_tabpage_*`) need no op: they resolve against the `btv._tabs` mirror the
/// server pushes before running Lua. `0` is the current tab, resolved server-side.
#[derive(Clone, Debug)]
pub enum TabOp {
    /// `nvim_set_current_tabpage(tab)` — make tab `tab` the active tab page.
    SetCurrent { tab: u64 },
}

/// The arguments handed to a deferred callback when the server runs it via
/// [`crate::LuaRuntime::run_callback`]. A `vim.schedule` / timer callback takes none; an
/// async `vim.system` `on_exit` takes the finished child's result, built into the
/// `{ code, stdout, stderr }` table neovim's `on_exit` receives. Keeping the
/// payload typed here (rather than passing `mlua::Value`s) lets the actor — which
/// produced the bytes off-thread — stay free of any Lua types.
pub enum CallbackArgs {
    /// No arguments (`vim.schedule`, `vim.defer_fn` / `btv.timer` timers).
    None,
    /// An async `vim.system` exit: the result table its `on_exit` is called with.
    Process {
        code: i32,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
    /// The reply to a `client:request` (Phase 5): the handler is called as
    /// `handler(err, result)` — `err` a message string (the request failed) with
    /// `result` nil, or `err` nil with `result` the server's JSON value. Exactly
    /// one is set, mirroring neovim's `(err, result, ctx)` handler signature.
    LspReply {
        /// `Some(message)` when the request failed (unsupported method, transport
        /// error, or the server replied an error); `None` on success.
        err: Option<String>,
        /// The server's JSON result on success; `Null` when `err` is set.
        result: serde_json::Value,
    },
    /// The settled result of an off-tick [`FsJob`] (`btv.fs.*`): the callback is run
    /// as `btv._run_cb(id, false, err, value)` — `err` the `{ code, message }` table
    /// (with `value` nil) on a reject, or `err` nil with `value` the resolved Lua
    /// value. The marshalling (typed [`FsValue`] / [`FsError`] → Lua) happens once in
    /// [`run_callback`](crate::LuaRuntime::run_callback), so it is identical whether
    /// the op ran on the native actor or the wasm daemon leg.
    FsResult {
        /// The op's outcome: `Ok` resolves the promise with the marshalled value,
        /// `Err` rejects it with the `{ code, message }` table.
        result: Result<FsValue, FsError>,
    },
    /// The settled result of an off-tick [`GitJob`] (`btv.git.*`): run as
    /// `btv._run_cb(id, false, err, value)` — `err` the `{ code, message }` table (with
    /// `value` nil) on a reject, or `err` nil with `value` the resolved Lua value. The
    /// typed [`GitValue`] / [`GitError`] → Lua marshalling happens once in
    /// [`run_callback`](crate::LuaRuntime::run_callback), identical whether the op ran
    /// on the native actor or the daemon `git_op` leg.
    GitResult {
        /// `Ok` resolves the promise with the marshalled value, `Err` rejects it with
        /// the `{ code, message }` table.
        result: Result<GitValue, GitError>,
    },
    /// The settled result of a [`ClipboardOp`]: run as `btv._run_cb(id, false, err,
    /// value)` — `err` the `{ message }` table (with `value` nil) when there is no
    /// clipboard or it can't be read, or `err` nil with `value` the clipboard's text (a
    /// read) or nil (a write).
    ClipboardResult {
        /// `Ok(Some(text))` for a read, `Ok(None)` for a write, `Err(message)` on failure.
        result: Result<Option<String>, String>,
    },
    /// The settled result of an `btv.http.fetch` request ([`LoopOp::Http`]): the callback
    /// is run as `btv._run_cb(id, false, err, response)` — `err` the `{ message }` table
    /// (with `response` nil) on a transport failure, or `err` nil with `response` the
    /// marshalled `{ status, ok, statusText, headers, body }` table. The typed
    /// [`HttpResponse`] → Lua conversion happens once in
    /// [`run_callback`](crate::LuaRuntime::run_callback), so it is identical whether the
    /// round-trip ran on the native actor, the daemon `http_op` leg, or the browser `fetch()`.
    HttpResult {
        /// `Ok` resolves the promise with the marshalled response, `Err` rejects it with
        /// the `{ message }` table (fetch rejects only on a network/transport failure).
        result: Result<HttpResponse, HttpError>,
    },
    /// The settled result of an [`LoopOp::HttpMount`]: the callback runs as
    /// `btv._run_cb(id, false, err, origin)` — `err` the `{ message }` table (with `origin`
    /// nil) when the listener couldn't bind or the name was taken, or `err` nil with
    /// `origin` the bound origin string (`"http://127.0.0.1:53124"`) the Lua side turns
    /// into the mount's `:url()`.
    ///
    /// Carrying the origin *through the promise* is what lets `'httpport' = 0` work: the
    /// concrete port only exists after the bind, which is cross-tick state `btv.schedule`
    /// cannot poll for. The plugin gets it already settled and never polls.
    HttpMountResult {
        /// `Ok(origin)` resolves the promise with the bound origin; `Err` rejects it.
        result: Result<String, HttpMountError>,
    },
    /// The settled result of a [`TsOp::Highlight`] (`btv.treesitter.highlight`): the
    /// callback runs as `btv._run_cb(id, false, nil, spans)` where `spans` is an array
    /// of `{ line, col_start, col_end, group }` tables — 0-based line within the
    /// snippet, byte columns (`col_end` exclusive), and the tree-sitter capture name.
    /// Resolve-only; a snippet with no grammar simply settles with an empty array.
    TsHighlight {
        /// `(line, col_start_byte, col_end_byte, group)` per span, in snippet
        /// coordinates — the engine's raw byte offsets, mapped to columns by the caller.
        spans: Vec<(usize, usize, usize, String)>,
        /// The 0-based snippet lines a full-line-background capture covers (a markdown
        /// fenced code block's `@markup.raw.block`): what a buffer paints as its
        /// `line_bg` layer, so a caller can paint the same.
        line_bg: Vec<usize>,
    },
    /// A `btv.treesitter.installed` settle: the languages, or why there's no answer.
    TsInstalled { result: Result<Vec<String>, String> },
    /// A [`TsOp::Query`] settle (`btv.treesitter.query`): `Ok((tick, matches))` resolves
    /// the promise with `{ tick, matches }`, where `tick` is the buffer's `changedtick`
    /// the tree reflects; `Err(message)` rejects it with the reason there is no answer.
    TsQuery {
        result: Result<(u64, Vec<bemtvi_core::QueryMatch>), String>,
    },
}

/// One diagnostic mirrored into the Lua `btv._diagnostics[bufnr]` table so the
/// synchronous getter `vim.diagnostic.get` can read it without reaching the live
/// `Server` (the Rust→Lua mirror, the analogue of `btv._set_cur_buf`). Fields
/// match neovim's `vim.diagnostic.get` shape: 0-based positions and severity
/// numbered 1=ERROR…4=HINT. `col`/`end_col` are in the server's negotiated
/// position encoding — byte offsets under the UTF-8 bemtvi advertises first.
#[derive(Clone, Debug)]
pub struct DiagnosticData {
    /// 0-based start line.
    pub lnum: i64,
    /// 0-based start column.
    pub col: i64,
    /// 0-based end line.
    pub end_lnum: i64,
    /// 0-based (exclusive) end column.
    pub end_col: i64,
    /// Severity, 1=ERROR…4=HINT.
    pub severity: u8,
    /// The diagnostic message (may be multi-line).
    pub message: String,
    /// The reporting source (server/linter name), if any.
    pub source: Option<String>,
    /// The LSP client that **published** this diagnostic, or `None` for a
    /// client-set one (`vim.diagnostic.set`), which has no server behind it.
    ///
    /// The mirror is one flat list per buffer, merged across every attached
    /// server, so without this there is no way to tell a type-checker's errors
    /// from a linter's on a `pyright` + `ruff` buffer — the first question anyone
    /// asks of a two-server buffer. The `source` field is close but is *server*
    /// text (a linter name, `"compiler"`, or absent), not a handle: it cannot be
    /// resolved back to a client, and two servers can spell it the same.
    pub client_id: Option<u64>,
}

/// One decoded semantic token mirrored into `btv._semantic_tokens[bufnr]` so the
/// synchronous getter `vim.lsp.semantic_tokens.get_at_pos` can read it from pure
/// Lua (the Rust→Lua mirror, the analogue of `btv._diagnostics`). Positions are
/// 0-based; `start_col`/`end_col` are line-local **byte** offsets (already
/// converted from the server's encoding when the tokens were decoded), matching
/// neovim's byte-column `get_at_pos` shape.
#[derive(Clone, Debug)]
pub struct SemanticTokenData {
    /// 0-based buffer line the token sits on.
    pub line: u32,
    /// 0-based start byte column.
    pub start_col: u32,
    /// 0-based (exclusive) end byte column.
    pub end_col: u32,
    /// The legend token-type name (e.g. `"function"`).
    pub token_type: String,
    /// The active modifier names (e.g. `["readonly", "static"]`), legend order.
    pub modifiers: Vec<String>,
    /// The owning LSP client id (the buffer's server), matching neovim's per-token
    /// `client_id`.
    pub client_id: u64,
}

/// One decoded inlay hint mirrored into `btv._inlay_hints[bufnr]` so the
/// synchronous getter `vim.lsp.inlay_hint.get` can read it from pure Lua (the
/// Rust→Lua mirror, the analogue of [`SemanticTokenData`] / `btv._diagnostics`).
/// Pushed on every `textDocument/inlayHint` reply (and after a lazy hint resolves).
/// `line` is 0-based; `col` is a line-local **byte** offset (already converted from
/// the server's encoding when the hint was decoded), a documented approximation of
/// neovim's encoding-native `position.character`.
#[derive(Clone, Debug)]
pub struct InlayHintMirrorData {
    /// 0-based buffer line the hint anchors on.
    pub line: u32,
    /// 0-based byte column the hint anchors at.
    pub col: u32,
    /// The rendered label (padding already folded into a leading/trailing space).
    pub label: String,
    /// `1`=type, `2`=parameter, `0`=unspecified — neovim's `InlayHintKind`.
    pub kind: u8,
    /// The owning LSP client id (the buffer's server), matching neovim's per-hint
    /// `client_id`.
    pub client_id: u64,
}

/// One LSP client mirrored into `btv.lsp._clients[id]` so `on_attach` (and any
/// Lua) can read `client.server_capabilities`. Pushed once per server when it
/// finishes `initialize`; the server translates its `ProviderCaps` into these
/// booleans so bemtvi-lua stays free of the LSP crate.
#[derive(Clone, Debug)]
pub struct LspClientData {
    /// The numeric client id, stable per server instance — the handle
    /// `LspAttach`'s `args.data.client_id` resolves through `btv.lsp._clients`.
    pub id: u64,
    /// The config name (`btv.lsp.config('<name>', …)`), which the default
    /// `LspAttach` autocmd uses to find the config's `on_attach`.
    pub name: String,
    /// Per-feature provider flags, surfaced as the camelCase
    /// `server_capabilities.*Provider` keys neovim configs probe.
    pub capabilities: LspServerCapabilities,
    /// The position encoding negotiated at `initialize` (`"utf-8"` / `"utf-16"` /
    /// `"utf-32"`), surfaced as `client.offset_encoding`.
    ///
    /// A config that hand-builds a request's `position` (`btv.lsp.position_params`)
    /// or reads columns out of a server's reply needs the encoding that server
    /// actually agreed to: bemtvi's own columns are bytes, and on a line with a
    /// multi-byte character a utf-16 column is a different number. Assuming the
    /// protocol default instead is wrong exactly where it is hardest to notice.
    pub offset_encoding: String,
}

/// One live `$/progress` task mirrored into `btv.lsp._progress[client_id]`, the read
/// side of `btv.lsp.progress()`.
///
/// The server folds the protocol's sticky `begin`/`report` fields into this settled
/// shape before it crosses, so Lua reads a plain "what is this server doing right
/// now" record and never has to reconstruct state from a stream of partial updates.
#[derive(Clone, Debug)]
pub struct LspProgressData {
    /// The `$/progress` token, normalized to a string. Identifies the task within
    /// its client for the lifetime of the `begin` → `end` sequence.
    pub token: String,
    /// The `begin`'s title (`"Indexing"`, `"Loading workspace"`); empty when the
    /// server reported without ever beginning.
    pub title: String,
    /// The latest detail line (`"3/25 files"`), `None` when the server sent none.
    pub message: Option<String>,
    /// The latest percentage, `0..=100`. `None` means an indeterminate task — a
    /// renderer shows a spinner rather than a bar.
    pub percentage: Option<u32>,
    /// Whether the server would honor a cancel for this token.
    pub cancellable: bool,
}

/// The per-feature provider flags of an [`LspClientData`], one bool per feature
/// bemtvi implements. The server fills these from `bemtvi_lsp::ProviderCaps`.
#[derive(Clone, Debug, Default)]
pub struct LspServerCapabilities {
    pub definition: bool,
    pub declaration: bool,
    pub type_definition: bool,
    pub implementation: bool,
    pub references: bool,
    pub hover: bool,
    pub signature_help: bool,
    pub completion: bool,
    pub document_formatting: bool,
    pub document_range_formatting: bool,
    pub rename: bool,
    pub code_action: bool,
    pub semantic_tokens: bool,
    pub inlay_hints: bool,
    pub document_symbol: bool,
    pub workspace_symbol: bool,
}

/// One `vim.keymap.set` entry, read back from `btv._keymaps` as plain data for
/// the server to compile into its per-mode prefix tries. Unlike autocmds — whose
/// *matching* stays in Lua (`btv._fire`) — keymap matching happens in Rust, so
/// the runtime exposes the registry as a snapshot rather than a dispatcher.
#[derive(Clone, Debug)]
pub struct RawKeymap {
    /// Mode codes the entry applies to (single-char: `"n"`, `"i"`, …).
    pub modes: Vec<String>,
    /// The unparsed LHS notation (`"gd"`, `"<Space>x"`); the server runs it
    /// through `parse_keys` to get the trie path.
    pub lhs: String,
    /// What fires when the LHS matches.
    pub rhs: RawRhs,
    /// `true` to feed a string RHS straight to the editor (no re-mapping).
    pub noremap: bool,
    /// Buffer handle for a buffer-local map; `None` for a global one.
    pub buffer: Option<u64>,
    /// The `desc` opt — stored, surfaced later; unused by matching.
    pub desc: Option<String>,
    /// `<nowait>`: fire this mapping the moment it completes, even when it is a
    /// prefix of a longer one (the matcher reads this in `classify`).
    pub nowait: bool,
    /// `<silent>`: suppress the message line the mapping's execution produces.
    pub silent: bool,
    /// `<expr>`: a function RHS computes the keys to feed (its return value) rather
    /// than acting directly; the server runs it via `run_keymap_expr` and feeds the
    /// result. Ignored for a string RHS (bemtvi has no expression evaluator).
    pub expr: bool,
    /// A built-in default (overridable by a user map); `false` for user maps.
    pub default: bool,
    /// The registry sequence id — also the function-RHS key and the
    /// last-set-wins tiebreaker in the precedence ladder.
    pub seq: u64,
}

/// A keymap's right-hand side, as carried in the snapshot.
#[derive(Clone, Debug)]
pub enum RawRhs {
    /// A function RHS, keyed by id in `btv._keymap_fns` (run via `run_keymap`).
    Lua(u64),
    /// A string RHS — key notation the server parses and feeds.
    Str(String),
}

/// A `vim.ui.input(opts, on_confirm)` request: open a one-line prompt labelled
/// `prompt`, prefilled with `default`, and fire callback `cb_id` (a `btv._cb_fns`
/// entry wrapping `on_confirm`) with the typed text — or `nil` on cancel — when
/// the user submits. Queued in [`crate::runtime::Shared::ui_inputs`], drained by the server.
#[derive(Clone, Debug)]
pub struct UiInputReq {
    /// The prompt label shown ahead of the editable line (`opts.prompt`).
    pub prompt: String,
    /// The text the line is prefilled with (`opts.default`; empty when unset).
    pub default: String,
    /// The `btv._cb_fns` id whose `on_confirm` wrapper receives the result.
    pub cb_id: u64,
    /// The history namespace (`opts.history`): enables `<Up>`/`<Down>` recall and
    /// records submissions under this key. `None` when the prompt opted into none.
    pub history: Option<String>,
    /// Whether the prompt opted into `<Tab>` autocomplete (`opts.complete` is a
    /// function). The source fn itself stays in Lua (`btv._active_prompt_complete`);
    /// this flag just tells core to enable the wildmenu trigger for the prompt.
    pub complete: bool,
    /// Whether the prompt's wildmenu shows the side docs pane (`opts.complete_docs`).
    pub complete_docs: bool,
}

/// A `btv.ui.select(items, opts, on_choice)` request: open the floating
/// selectable-list widget showing `items` (the display labels the Lua wrapper
/// already rendered through `opts.format_item`) and fire callback `cb_id` (a
/// `btv._cb_fns` entry wrapping `on_choice`) with the chosen **1-based index** —
/// or `nil` on cancel — when the user confirms. The wrapper maps that index back
/// to the original item, so only the labels and the index cross the bridge.
/// Queued in [`crate::runtime::Shared::ui_selects`], drained by the server into
/// [`Editor::open_menu`](bemtvi_core::Editor::open_menu).
#[derive(Clone, Debug)]
pub struct UiSelectReq {
    /// The display labels, in order, one per selectable row (non-empty: the Lua
    /// wrapper resolves an empty list to an immediate cancel without queuing).
    pub items: Vec<String>,
    /// The prompt label (`opts.prompt`); empty when unset. Shown as the menu's
    /// title. (Phase 1 has no prompt input — this is a static title only.)
    pub prompt: String,
    /// The `btv._cb_fns` id whose `on_choice` wrapper receives the chosen index.
    pub cb_id: u64,
    /// Per-row extras from `btv.ui.menu`, parallel to `items` (empty for a plain
    /// `btv.ui.select`): the right-hand detail text (`""` for none), the row's
    /// highlight group (`""` for none), whether the row can't be chosen, and whether
    /// it is a separator.
    pub details: Vec<String>,
    pub hls: Vec<String>,
    pub disabled: Vec<bool>,
    pub separators: Vec<bool>,
    /// Where the list opens: `"cursor"` (under the text cursor, the default) or
    /// `"mouse"` (at the last mouse cell, the context-menu shape; the text cursor once a
    /// key has come after that click).
    pub anchor: String,
}

/// A `btv.complete.choice(items, { range })` request: open a **non-grabbing** cursor
/// dropdown of `items` over the 0-based byte range `(sr,sc)..(er,ec)`. Unlike
/// [`UiSelectReq`] there is no callback — accepting a row splices the pick over the
/// range natively (the caller's own `on_bytes` reacts, e.g. to sync snippet mirrors).
/// Queued in [`crate::runtime::Shared::choice_menus`], drained by the server into
/// [`Editor::open_choice_menu`](bemtvi_core::Editor::open_choice_menu).
#[derive(Clone, Debug)]
pub struct ChoiceMenuReq {
    pub items: Vec<String>,
    pub sr: usize,
    pub sc: usize,
    pub er: usize,
    pub ec: usize,
}

/// A `btv.ui.float(contents, opts)` request: open (or update / close) the
/// list-less **content float** rendering `lines` (the sibling of the
/// selectable-list widget — hover / signature help / arbitrary plugin content).
///
/// Two lifetimes share this one queue, ordered so an open-then-close within a
/// single chunk is honoured:
/// - **Transient** (`id == 0`): fire-and-forget, dismissed by the next key — the
///   hover / signature / plain-`btv.ui.float` shape.
/// - **Persistent** (`id != 0`): a `persist`-flagged float keyed by a Lua handle
///   id; it survives keystrokes and is closed only by an explicit `close` op (or a
///   replacement). An `:update` is just another open with the same `id`.
///
/// Queued in [`crate::runtime::Shared::ui_floats`], drained by the server into
/// [`Editor::open_content_float`](bemtvi_core::Editor::open_content_float) /
/// [`open_persistent_float`](bemtvi_core::Editor::open_persistent_float) /
/// [`close_content_float_id`](bemtvi_core::Editor::close_content_float_id).
#[derive(Clone, Debug)]
pub struct UiFloatReq {
    /// The handle id for a persistent float, or `0` for a transient one. A `close`
    /// op targets the float with this id.
    pub id: u64,
    /// `true` to **close** the persistent float keyed by `id` (the other fields are
    /// ignored); `false` to open / update.
    pub close: bool,
    /// The content lines to render, in order (non-empty for an open: the Lua
    /// wrapper resolves empty content to a no-op / close without queuing an open).
    /// Each line is a run of [`VirtChunkData`] chunks (`{ {text, hl}, … }`) — a
    /// plain-string line is normalized Lua-side to one unstyled chunk, while a
    /// styled caller (which-key) builds runs so the server can colour keys vs.
    /// descriptions and dim unavailable rows.
    pub lines: Vec<Vec<VirtChunkData>>,
    /// The title drawn on the top border (`opts.title`), or `None` when untitled.
    pub title: Option<String>,
    /// The border keyword (`opts.border`, defaulted to `"rounded"` by the wrapper):
    /// `"none"` / `"single"` / `"rounded"` / `"double"` / `"solid"`. Parsed (and
    /// validated loud) server-side via `BorderStyle::from_keyword`.
    pub border: String,
    /// Placement keyword (`opts.relative`, defaulted to `"cursor"` by the wrapper):
    /// `"cursor"` anchors at the cursor (the hover shape), `"editor"` centers over
    /// the editor (the picker shape), `"bottom"` pins to the editor's bottom-right
    /// corner (the which-key shape). Parsed (and validated loud) server-side into a
    /// [`MenuPlacement`](bemtvi_core::MenuPlacement).
    pub relative: String,
}

/// A `btv.picker.open(name)` request: open the fuzzy-finder widget (a centered
/// float with a prompt) over the unified float-list widget
/// ([`Editor::open_picker`](bemtvi_core::Editor::open_picker)). The source's
/// candidates, `confirm`, and `on_cancel` all stay Lua-side (the wrapper's
/// `btv._picker` state); only this open signal and the `dynamic` flag cross the
/// bridge. Queued in [`crate::runtime::Shared::picker_opens`].
#[derive(Clone, Debug)]
pub struct PickerOpenReq {
    /// Whether the active source is dynamic (forward each query edit to the source,
    /// bypassing the local matcher) or static (matched locally in Rust).
    pub dynamic: bool,
    /// The picker box's fixed width / height, each as the raw spec the server
    /// parses: a cell count (`"100"`), a CSS-style viewport fraction (`"80vw"` /
    /// `"60vh"` / `"50%"`), or empty for the picker default. Never content-derived.
    pub width: String,
    pub height: String,
    /// High-level alignment keyword (`"top-right"` / `"center"` / …), or empty to
    /// center the box (the historical placement). Parsed server-side into an
    /// [`Align`](bemtvi_core::Align).
    pub align: String,
    /// Edge inset `[top, right, bottom, left]` in cells for an aligned picker box.
    pub margin: [u64; 4],
    /// Whether the prompt sits **below** the results list (the telescope-style
    /// layout) rather than above it (the default). The Lua wrapper resolves the
    /// `prompt_pos = "top" | "bottom"` option down to this flag.
    pub prompt_bottom: bool,
    /// Whether the source declared a `preview` kind (`"file"` / `"location"`), so
    /// the widget reserves a preview column and each push may carry a
    /// [`PreviewPush`]. `false` for a preview-less picker — rendered exactly as
    /// before. The kind itself (file vs location) is implicit in whether the
    /// pushes carry a `loc`.
    pub preview: bool,
    /// The initial prompt text the picker opens with (`btv.picker.open(name, {
    /// query = … })`). The widget pre-fills the prompt and the server kicks the
    /// source's gen-0 run with this query instead of the empty string, so the
    /// list opens already filtered. Empty ⇒ the historical empty-prompt open.
    pub query: String,
    /// An optional title rendered on the picker box's top border
    /// (`btv.picker.open(name, { title = … })`). `None` ⇒ no title.
    pub title: Option<String>,
    /// Whether `<Tab>` multi-selects rows (`btv.picker.open{ multiselect }`, default
    /// `true`). `false` disables marking — a single-choice picker.
    pub multiselect: bool,
    /// Whether this picker is captured for `btv.picker.resume()` when it closes
    /// (`btv.picker.source{ resumable = … }`, default `true`). `false` for a transient
    /// internal picker (the cmdline file completer) so it never overwrites the resume
    /// snapshot of the last user-facing picker.
    pub resumable: bool,
    /// Whether the source declared `filter = true` — i.e. whether this picker has
    /// include/exclude boxes at all. `false` for a source whose items are not paths
    /// (`keymaps`, `marks`, …), where the filter keys are an echoed no-op.
    pub filterable: bool,
    /// The include / exclude boxes' initial text — raw comma-separated glob lines,
    /// already resolved Lua-side from the source spec, `btv.picker.setup` defaults, the
    /// persisted value and this call's own options. Empty ⇒ an empty box.
    pub include: String,
    pub exclude: String,
    /// Whether the filter rows open **revealed** rather than collapsed to the badge
    /// (`btv.picker.open{ filters = "open" }`). Inert without `filterable`.
    pub filters_open: bool,
    /// Each box's previously-used lines, most recent first — the persisted history
    /// `history_prev` / `history_next` cycle. Resolved Lua-side from the
    /// `btv.shada.plugin` store and handed over whole, so recall stays synchronous.
    pub include_history: Vec<String>,
    pub exclude_history: Vec<String>,
}

/// Whether a [`StatuslineSetupReq`] sets the **global** segment layout (applies to
/// every window that has no override) or a **window-local** one (overrides the
/// global layout for that one window — the `setlocal 'statusline'` analogue).
#[derive(Clone, Debug)]
pub enum StatuslineTarget {
    Global,
    Window(u64),
}

/// What a [`StatuslineSetupReq`] sets its [target](StatuslineTarget) to.
#[derive(Clone, Debug)]
pub enum StatuslineKind {
    /// A lualine-shaped segment layout: the ordered segment *names* for the left
    /// and right halves. The Lua wrapper validated each name against the built-ins
    /// and the registered custom segments first.
    Segments {
        left: Vec<String>,
        right: Vec<String>,
        /// The connector between/around segments (`" "` default, `""` to disable —
        /// for a powerline statusline that owns its own spacing). See
        /// [`SegmentLayout::separator`](bemtvi_core::statusline::SegmentLayout).
        separator: String,
    },
    /// Use the `'statusline'` `%`-format instead of a segment layout — for a
    /// window this is the per-region "mix": it shows the format even while a global
    /// segment layout is active. For the global target it clears the global layout.
    Format,
    /// Drop a window-local override so the window re-inherits the global layout
    /// (`btv.statusline.reset(win)`). For the global target it clears the layout.
    Inherit,
}

/// A `btv.statusline.setup{}` / `btv.statusline.reset()` request: set the global or a
/// window-local status line to a segment layout, the `%`-format, or inherit.
/// Queued in [`crate::runtime::Shared::statusline_setups`]; the server resolves
/// each window's effective status line from the global layout plus these
/// per-window overrides during redraw.
#[derive(Clone, Debug)]
pub struct StatuslineSetupReq {
    pub target: StatuslineTarget,
    pub kind: StatuslineKind,
}

/// A custom statusline segment's resolved cells **for one window**, published
/// from Lua (`btv._statusline_publish`) when the server re-renders the segment —
/// at `setup{}`, on `btv.statusline.invalidate(name)`, on a declared autocmd
/// event, or when the window set / focus / a window's buffer changes. The
/// segment is rendered once per window (its `render(ctx)` sees that window's
/// `{ buf, win, focused }`), so a publish carries the `win` it is for. `cells` is
/// `(text, group, on_click)` per cell — an empty `group` meaning the base
/// `StatusLine` highlight, and `on_click` a `v:lua.…` click-handler reference
/// (`None` for a non-clickable cell). Queued in
/// [`crate::runtime::Shared::statusline_publishes`]; the server caches it by
/// `(win, name)` and reads it during redraw (no per-frame Lua — ADR 0002 rule 4).
#[derive(Clone, Debug)]
pub struct StatuslinePublishReq {
    pub win: u64,
    pub name: String,
    pub cells: Vec<(String, Option<String>, Option<String>)>,
}

/// A `btv.complete.setup{}` configuration request for the native completion engine
/// (Phase 4-A). The Lua wrapper validates the source list (only `"buffer"` so far)
/// and resolves the options; the server parses the key `notation` lists into
/// [`Key`](bemtvi_core::input::Key)s and applies a
/// [`CompleteConfig`](bemtvi_core::CompleteConfig). An empty key list for an action
/// keeps that action's built-in default. Queued in
/// [`crate::runtime::Shared::complete_setups`].
#[derive(Clone, Debug)]
pub struct CompleteSetupReq {
    /// Complete as you type (the engine auto-opens / refreshes on word keystrokes).
    pub auto: bool,
    /// The **global open gate** — the prefix must reach this many characters before the
    /// menu opens. Resolved Lua-side as the *minimum* per-source `min_chars`, so the
    /// popup can open for the lowest-threshold source; each source then contributes only
    /// once its own gate (below) is met.
    pub min_chars: usize,
    /// Whether the native `buffer` word source was listed in `sources` at all.
    pub buffer_source: bool,
    /// The native `buffer` source's own `min_chars` gate.
    pub buffer_min_chars: usize,
    /// The `lsp` source's own `min_chars` gate.
    pub lsp_min_chars: usize,
    /// The `snippets` source's own `min_chars` gate.
    pub snippets_min_chars: usize,
    /// Key notation (`"<C-n>"`, `"<Tab>"`, …) for each engine action; empty ⇒ keep
    /// the built-in default for that action.
    pub next: Vec<String>,
    pub prev: Vec<String>,
    pub confirm: Vec<String>,
    pub abort: Vec<String>,
    /// Whether at least one configured source needs off-input-path dispatch — a Lua
    /// `complete` function (`btv.complete.source{}`) or the built-in `lsp` source — so
    /// the engine emits a `(gen, ctx)` onto `complete_query_changes` for the server to
    /// dispatch. `false` for a buffer-only config — the whole keystroke path stays
    /// pure core. Phase 4-B.
    pub has_async: bool,
    /// Whether the built-in `lsp` source is configured, so the server issues
    /// `textDocument/completion` on each trigger and streams the results into the
    /// engine menu (delegated accept applies the item's `textEdit`). Phase 4-C.
    pub lsp: bool,
    /// Merge priority of the `buffer` source (`0` when not configured) — stamped onto
    /// its rows so the merged view ranks higher-priority sources first. Phase 4-C.
    pub buffer_priority: i32,
    /// Merge priority of the `lsp` source (`0` when not configured). Phase 4-C.
    pub lsp_priority: i32,
    /// Show the docs sidebar beside the popup (the selected item's documentation,
    /// rendered server-side from the `lsp` source's cache + `completionItem/resolve`).
    /// On by default; a `buffer`-only config simply never has docs to show. Phase 4-D.
    pub docs: bool,
    /// Wrap a doc line wider than the docs float within the float (default on) rather
    /// than truncating at its edge — sets the docs-float window's `wrap` option.
    pub docs_wrap: bool,
    /// The union of every active source's **trigger chars** as a plain string (each
    /// char is one trigger), e.g. `":"` for an emoji source's `trigger = { chars = {
    /// ":" } }`. The server splits it into the engine's `trigger_chars`. Empty when no
    /// source declares one (the prefix is the plain word run). Phase 4-E.
    pub trigger_chars: String,
    /// Whether the built-in `snippets` source is configured, so the server offers the
    /// registered snippet triggers for the buffer's filetype and expands the body on
    /// accept (the native snippet engine).
    pub snippets: bool,
    /// Merge priority of the `snippets` source (`0` when not configured).
    pub snippets_priority: i32,
    /// What the confirm keys do when the caret sits mid-word: `"replace"` (default)
    /// swaps the whole word, `"insert"` keeps the suffix past the cursor. The server
    /// maps this to [`AcceptBehavior`](bemtvi_core::AcceptBehavior).
    pub accept: String,
    /// Whether the confirm key accepts the first row when nothing is selected yet
    /// (Enter-to-accept). `false` (default) keeps the noselect popup inert until a row
    /// is navigated to, so a mapped `<CR>` stays a newline.
    pub confirm_first: bool,
}

/// A `btv.snippet.setup{}` request: the tabstop-jump keys as vim notation lists
/// (`"<Tab>"`, …), empty ⇒ keep the built-in default. Queued in
/// [`crate::runtime::Shared::snippet_setups`].
#[derive(Clone, Debug)]
pub struct SnippetSetupReq {
    pub next: Vec<String>,
    pub prev: Vec<String>,
}

/// A `btv.snippet.add(ft, …)` registration: the filetype and parallel `triggers` /
/// `bodies` arrays (string bodies only in this phase). Queued in
/// [`crate::runtime::Shared::snippet_adds`]; the server stores them for the
/// `snippets` completion source.
#[derive(Clone, Debug)]
pub struct SnippetAddReq {
    pub filetype: String,
    pub triggers: Vec<String>,
    pub bodies: Vec<String>,
}

/// One streamed completion candidate (`btv.complete` async source `push`): its
/// display `label` and the `insert` text applied on accept (`label` when the
/// source pushed a bare string), stamped with the `gen`eration of the trigger that
/// produced it so the server drops a batch from a superseded prefix. Queued in
/// [`crate::runtime::Shared::complete_pushes`]. Phase 4-B.
#[derive(Clone, Debug)]
pub struct CompletePush {
    pub gen: u64,
    pub label: String,
    pub insert: String,
    /// Optional inline documentation for the docs sidebar (`push { doc = … }`),
    /// rendered beside the popup when this row is selected. `None` for a bare
    /// candidate. Phase 4-E.
    pub doc: Option<String>,
    /// Optional **lazy-docs resolve handle** — set when this row's source has a
    /// `resolve` callback but no inline `doc`. The server asks Lua to resolve the
    /// docs (`btv._complete_resolve(id)`) once the row is selected. `None` for an
    /// inline-doc / no-resolve row. Phase 4-E.
    pub resolve: Option<u64>,
    /// Optional **on_accept handle** — set when this row's item carried an `on_accept`
    /// callback. Its accept is delegated back to Lua (`btv._complete_run_accept(id, …)`)
    /// rather than core splicing `insert`, so the callback owns the edit (a snippet
    /// expansion over the trigger range, additionalTextEdits, …). `None` for a plain
    /// literal-insert row.
    pub accept: Option<u64>,
    /// The source's **merge priority** (from `btv.complete.source{ priority }` / the
    /// setup entry), stamped on every row it pushes so the merged view ranks it against
    /// `buffer` / `lsp` by priority — descending, then fuzzy score — rather than pinning
    /// every async row at the `0` floor (which sank a snippet source below buffer words).
    pub priority: i32,
    /// Optional **kind** label (`push { kind = … }`) — the short category shown
    /// right-aligned on the row (`"Function"`, `"Module"`, …), like an LSP item's
    /// kind. `None` for a bare candidate or a source that omits it.
    pub kind: Option<String>,
}

/// The preview target a picker push carries for one candidate, when the source
/// declared a `preview` kind: the file `path` and, for the `"location"` kind, the
/// 0-based `loc` (row, col) to scroll to and range-highlight. `loc` is `None` for
/// the `"file"` kind (show the head). Becomes
/// [`bemtvi_core::PreviewTarget`](bemtvi_core::PreviewTarget) on the way to the widget.
#[derive(Clone, Debug)]
pub struct PreviewPush {
    pub path: String,
    pub loc: Option<(usize, usize)>,
}

/// One streamed picker candidate (`btv.picker` source `push`): its display `label`
/// and the wrapper's `key` (the 1-based index into the source run's Lua item
/// array), stamped with the `gen`eration of the query run that produced it so the
/// server can drop a batch from a superseded run. Queued in
/// [`crate::runtime::Shared::picker_pushes`].
#[derive(Clone, Debug)]
pub struct PickerPush {
    pub gen: u64,
    pub label: String,
    pub key: usize,
    /// The candidate's preview target ([`PreviewPush`]) when the picker carries a
    /// preview pane and this row supplied a `path`; `None` otherwise (preview-less
    /// picker, or a row with no path — e.g. an unnamed buffer).
    pub preview: Option<PreviewPush>,
    /// The row's two-column layout when the source declared one (`push { head = … }`):
    /// `(head length, match start, match end, pinned tag length)` as **char** offsets
    /// into `label` — the live_grep shape, `path:line:col: ` followed by the matched
    /// line, plus the leading classification a narrow head must keep. `None` for a
    /// plain single-column row.
    pub layout: Option<(u32, u32, u32, u32)>,
    /// The **highlight group** the source painted this row with (`push { hl = … }`):
    /// `"DiagnosticError"` on the diagnostics picker's error rows, and so on. The
    /// server resolves it against the live colorscheme per frame; `None` (an empty
    /// string on the wire) for an unpainted row.
    pub hl: Option<String>,
    /// A **deprioritized** row (`push { low = true }`): listed after every normal row.
    pub low: bool,
}

/// One row of an LSP-driven picker (goto/references/symbols), as the server hands it
/// to `btv.lsp._show_locations`. `text` is the row's display text and `path`/`row`/`col`
/// (1-based) its jump target — the shape the promise's resolved JSON also carries.
///
/// `tag` and `head` are the optional **column** declarations a
/// [`btv.picker` source](crate::ops::PickerPush) row can make: a symbol row pins its
/// kind (`"Function"`) as the tag and puts the symbol name in the head, so the names
/// align down the list and neither the kind nor the name is what a narrow box elides.
/// A plain location row leaves both `None` and renders as the single-column path row
/// it always was.
#[derive(Clone, Debug, Default)]
pub struct LspPickerItem {
    pub text: String,
    pub path: String,
    pub row: u32,
    pub col: u32,
    pub tag: Option<String>,
    pub head: Option<String>,
}

/// One mark a `btv.decor` provider published — in **buffer** (not viewport-relative)
/// 0-based `(row, col)` coordinates, carrying exactly the payload
/// [`ExtmarkOp::Set`](crate::ops::ExtmarkOp) takes, because a provider's marks ARE
/// extmarks: the Lua side validates and splits them with the same
/// `btv._extmark_split_opts` the `btv.buf.set_extmark` surface uses, so the two cannot
/// drift. `end_row`/`end_col` bound a range mark (both absent ⇒ a point mark);
/// `hl_group` paints a span and [`decor`](Self::decor) carries every other decoration —
/// virtual text/lines, a gutter sign, a line background. Carried in batch by
/// [`DecorPublish`].
#[derive(Clone, Debug)]
pub struct DecorMark {
    pub row: i64,
    pub col: i64,
    pub end_row: Option<i64>,
    pub end_col: Option<i64>,
    pub hl_group: Option<String>,
    pub priority: Option<u32>,
    /// The virtual-text / sign / line-background payload, lowered from the published
    /// mark's option table by the same converter `btv._extmark_set` uses. `None` ⇒ the
    /// mark carries nothing beyond its `hl_group` span.
    pub decor: Option<Box<VirtDecorData>>,
    pub right_gravity: bool,
    pub end_right_gravity: bool,
}

/// A batch of marks a `btv.decor` provider published for one window's viewport
/// (`btv._decor_publish`), stamped with the viewport `gen`eration so the server can
/// drop it if the window scrolled past since the dispatch (the stale-drop, Decision
/// 4). `ns` is the provider's own namespace — a republish clears it wholesale and
/// re-sets `marks` (Decision 3); `win` is gen-checked and `buf` is where the marks
/// land in the extmark layer. Queued in [`crate::runtime::Shared::decor_publishes`].
/// Phase 3 of `btv.decor`.
#[derive(Clone, Debug)]
pub struct DecorPublish {
    pub ns: u32,
    pub gen: u64,
    pub win: u64,
    pub buf: u64,
    pub marks: Vec<DecorMark>,
}

/// A `btv.decor.invalidate` request: "the data a provider draws from changed —
/// re-run it", for windows the scope selects. `buf`/`win` are the raw ids Lua sees
/// (the same space as `ctx.buf` / `ctx.win`); both `None` ⇒ every visible window,
/// `buf` set ⇒ every window showing that buffer, `win` set ⇒ that one window (a
/// `win` wins over a `buf`, matching the Lua wrapper's validation). The server lowers
/// it onto [`bemtvi_core::Editor::invalidate_decor`], which drops the cached viewport
/// key so the next recompute re-queues the window with a fresh generation. Queued in
/// [`crate::runtime::Shared::decor_invalidations`].
#[derive(Clone, Copy, Debug)]
pub struct DecorInvalidate {
    pub win: Option<u64>,
    pub buf: Option<u64>,
}

/// A `vim.fn.confirm(msg, choices, …)` request: open the command line as a
/// single-key button dialog showing `label` (the message plus the rendered
/// buttons, already formatted by the Lua wrapper) and fire callback `cb_id` (a
/// `btv._cb_fns` entry that resumes the blocked coroutine) with the chosen
/// button's 1-based index — or `0` on cancel. Queued in
/// [`crate::runtime::Shared::confirms`], drained by the server.
#[derive(Clone, Debug)]
pub struct ConfirmReq {
    /// The fully-rendered prompt label (message + bracketed buttons).
    pub label: String,
    /// The lowercase accelerator key for each button, in order; a keypress
    /// matching one (case-insensitively) resolves to its 1-based index.
    pub accelerators: Vec<String>,
    /// The button selected by `<CR>` (1-based; `0` = none, so `<CR>` cancels).
    pub default: i64,
    /// The `btv._cb_fns` id whose continuation receives the chosen index.
    pub cb_id: u64,
}
