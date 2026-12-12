//! The `nvim_*` / `bemtvi_*` RPC surface: the request/notification handler and
//! the method dispatch table that defines the API clients call.

use crate::effects::{build_margin, normalize_title, parse_align, parse_extent};
use crate::redraw::{lines_value, style_value};
use crate::EditHost;
use bemtvi_core::{
    BorderStyle, BufferId, Extent, FloatAnchor, FloatConfig, FloatRelative, MouseEvent, TabId,
    WindowConfigSpec, WindowId,
};
use bemtvi_rpc::Incoming;
use rmpv::Value;

/// An in-memory clipboard installed only in plugin-test mode (the runner starts with
/// no provider). Backs `"+` / `"*` so a plugin's yank/paste round-trips and the
/// `btv.test.clipboard` seam can seed/peek it. Single-threaded (server thread), so a
/// `RefCell` suffices — `Clipboard` requires only `Send`.
#[derive(Default)]
struct MemClipboard(std::cell::RefCell<Option<(String, bool)>>);

impl bemtvi_core::Clipboard for MemClipboard {
    fn get(&self) -> Result<Option<(String, bool)>, String> {
        Ok(self.0.borrow().clone())
    }
    fn set(&self, text: &str, linewise: bool) -> Result<(), String> {
        *self.0.borrow_mut() = Some((text.to_string(), linewise));
        Ok(())
    }
}

impl EditHost {
    /// The editor's monotonic second base, from the injected clock when a test
    /// provides one ([`ServerInit::mono_clock`]) — so undo timestamps can be driven
    /// deterministically — else the real elapsed time.
    fn mono_stamp_secs(&self) -> i64 {
        match &self.mono_clock {
            Some(c) => c.load(std::sync::atomic::Ordering::SeqCst) as i64,
            None => self.start.elapsed().as_secs() as i64,
        }
    }

    pub(crate) async fn handle(&mut self, message: Incoming) {
        // Stamp the editor's monotonic clock once per message: undo-node commits
        // during this message read it, and `vim.fn.localtime()` mirrors it.
        let now = self.mono_stamp_secs();
        self.editor.set_now_mono(now);
        let _ = self.lua.set_mono_secs(now);
        // Millisecond clock for sub-second timing (the terminal triple-`<Esc>` chord),
        // from the same source as the mouse multi-click clock so a test's fake clock
        // drives both deterministically.
        self.editor.set_now_ms(self.mouse_stamp_ms());
        match message {
            Incoming::Request { id, method, params } => {
                // `bemtvi_image_read` is answered off-tick (a daemon round-trip for a
                // remote image preview's bytes), so it bypasses the synchronous
                // `dispatch`: the read runs on a spawned task that `respond`s the msgid
                // directly. No editor state changes, so no feedkeys drain / repaint.
                #[cfg(feature = "native")]
                if method == "bemtvi_image_read" {
                    match params.first().and_then(Value::as_str) {
                        Some(path) => self.fx.image_read(id, path.to_string()),
                        None => self
                            .fx
                            .respond(id, Err(Value::from("bemtvi_image_read: missing path"))),
                    }
                    return;
                }
                // `btv_exec_lua` may answer later (a chunk that returned a promise), so it
                // keeps its msgid, as the image read does.
                if method == "btv_exec_lua" {
                    if let Some(answer) = self.exec_lua_settling(id, &params) {
                        self.fx.respond(id, answer.map_err(Value::from));
                    }
                    self.drain_feedkeys();
                    self.redraw();
                    return;
                }
                match self.dispatch(&method, &params) {
                    Ok(value) => self.fx.respond(id, Ok(value)),
                    Err(err) => self.fx.respond(id, Err(Value::from(err))),
                }
                // Typeahead a dispatched method queued via `nvim_feedkeys` (e.g. an
                // `nvim_exec_lua` / `btv_command` chunk that fed keys) is processed
                // before the repaint, so the frame reflects the fed keys' effects.
                // `btv_input` already drained its own, so this is a no-op there.
                self.drain_feedkeys();
                self.redraw();
            }
            Incoming::Notification { method, params } => {
                let _ = self.dispatch(&method, &params);
                self.drain_feedkeys();
                self.redraw();
            }
        }
    }

    /// `btv_exec_lua(code[, args])`: `nvim_exec_lua`, awaiting. The chunk runs the same
    /// way, its effects drained the same way, but when it returns one of `btv`'s
    /// promises the reply waits for the promise: its value, or its rejection as an
    /// `E5108` error. `btv` is promise-only, so for an app running Lua in the editor
    /// (`EditorHandle::exec_lua`, the C API's `mimiExecuteEditorLuaBTV`) a pending
    /// promise's internals are never an answer. `None`: the reply comes later
    /// ([`Self::answer_exec_lua`]).
    fn exec_lua_settling(&mut self, id: u64, params: &[Value]) -> Option<Result<Value, String>> {
        let args = match params.get(1) {
            None | Some(Value::Nil) => &[][..],
            Some(Value::Array(args)) => &args[..],
            Some(_) => return Some(Err("btv_exec_lua: args must be a list".to_string())),
        };
        let code = text(params.first());
        // As `nvim_exec_lua`: the chunk reads fresh buffer state.
        self.push_buf_mirror();
        let token = self.next_exec_token;
        self.next_exec_token += 1;
        let result = self.lua.eval_settling(&code, args, token);
        // Held before the drains below, which may already answer it.
        if let Ok(bemtvi_lua::Settling::Later) = result {
            self.pending_exec_lua.insert(token, id);
        }
        self.apply_lua_effects();
        self.run_pending();
        self.answer_exec_lua();
        match result {
            Ok(bemtvi_lua::Settling::Now(value)) => Some(Ok(value)),
            Ok(bemtvi_lua::Settling::Later) => None,
            Err(e) => Some(Err(format!("E5108: Error executing lua: {e}"))),
        }
    }

    /// Send the replies of the `btv_exec_lua` requests whose promise settled.
    pub(crate) fn answer_exec_lua(&mut self) {
        for answer in self.lua.take_exec_answers() {
            let id = self.pending_exec_lua.remove(&answer.token);
            debug_assert!(
                id.is_some(),
                "an answer for no btv_exec_lua request: {answer:?}"
            );
            if let Some(id) = id {
                let reply = answer
                    .result
                    .map_err(|e| Value::from(format!("E5108: Error executing lua: {e}")));
                self.fx.respond(id, reply);
            }
        }
    }

    /// Dispatch an API method. This is the (small, growing) `nvim_*` surface.
    pub(crate) fn dispatch(&mut self, method: &str, params: &[Value]) -> Result<Value, String> {
        match method {
            "btv_ui_attach" => {
                // Screen dimensions are clamped at the boundary (see `geom` /
                // `MAX_SCREEN_DIM`): a near-`usize::MAX` size would otherwise size a
                // grid allocation / fill loop in the view and OOM the server.
                let w = geom(params.first(), 80);
                let h = geom(params.get(1), 24);
                self.ui = Some((w, h));
                // A fresh client reports its own focus; forget the previous one's.
                self.ui_focused = None;
                self.editor.resize(w, h);
                // The third arg is a capabilities map the client reports about its
                // terminal. Look up a boolean capability by key (absent ⇒ `false`).
                let cap = |name: &str| {
                    params
                        .get(2)
                        .and_then(|v| match v {
                            Value::Map(m) => m
                                .iter()
                                .find(|(k, _)| k.as_str() == Some(name))
                                .and_then(|(_, val)| val.as_bool()),
                            _ => None,
                        })
                        .unwrap_or(false)
                };
                // `keyboard_protocol = true` says the client has the kitty keyboard
                // protocol on, so distinct `<C-i>`/`<C-m>`/`<C-[>`/`<C-h>` reach us;
                // mirror it into the input parser and the keymap registry (which
                // restamps its tries so a mapping's LHS is parsed to match).
                // Absent/false ⇒ legacy folding.
                // `file_dialogs = true` says the client shows native file dialogs: a
                // submitted `:e`, `:eo`, `:wo`, … asks it for one (see
                // `bemtvi_core::dialog`) rather than running. Only where the files are on
                // this machine — a dialog would browse the wrong one for a daemon's.
                self.editor.file_dialogs = cap("file_dialogs") && !self.editor.host_fs_offtick();
                let kbd = cap("keyboard_protocol");
                self.keyboard_protocol = kbd;
                self.keymaps.set_keyboard_protocol(kbd);
                // `truecolor = true` says the client can show 24-bit color, so it gets
                // the default colorscheme (see `apply_default_colorscheme`, shared with
                // the browser's boot). A non-truecolor / 256-color terminal keeps its
                // own tuned palette: the scheme is 24-bit, and a downgraded truecolor
                // palette reads worse than the terminal's ANSI set.
                if cap("truecolor") {
                    self.apply_default_colorscheme();
                }
                // `osc52 = true` says the client's terminal accepts OSC 52 clipboard
                // writes (it probed for them). That makes the terminal itself a usable
                // `"+` / `"*` provider — the only one that can reach the user's own
                // machine from an ssh session — so install it now that we know, when
                // `run` found no host tool. A client that stays quiet gets no provider
                // and the registers keep erroring loudly rather than copying into a void.
                //
                // Beside a host tool, OSC 52 takes over only the copies, and only for a
                // client behind zellij (`multiplexer = "zellij"`), which forwards an
                // app's OSC 52 to the terminal: there the tool would run from zellij's
                // daemon, which GNOME refuses the focus `wl-copy` needs. tmux drops an
                // app's OSC 52 by default (`set-clipboard external`), so it keeps the tool.
                if cap("osc52") {
                    if let Some(state) = self.osc52.clone() {
                        let multiplexer = params.get(2).and_then(|v| match v {
                            Value::Map(m) => m
                                .iter()
                                .find(|(k, _)| k.as_str() == Some("multiplexer"))
                                .and_then(|(_, v)| v.as_str()),
                            _ => None,
                        });
                        match &self.clipboard_tool {
                            None => self.editor.set_clipboard(Box::new(
                                crate::clipboard::Osc52Clipboard::new(state),
                            )),
                            Some(tool) if multiplexer == Some("zellij") => {
                                self.editor.set_clipboard(Box::new(
                                    crate::clipboard::OscCopyClipboard::new(state, tool.clone()),
                                ))
                            }
                            Some(_) => {}
                        }
                    }
                }
                // `key_labels` is the odd one out: a map, not a flag. A client that can
                // only deliver a chord *via another chord* declares the substitution here
                // (`{"<C-w>": "<A-w>"}` — the browser, where Chrome keeps the real `<C-w>`
                // for itself), so anything that DISPLAYS keys can name the pressable one.
                // Input is unaffected: the client substitutes before sending, so the
                // editor still sees canonical notation. Absent ⇒ no substitutions.
                let key_labels: Vec<(String, String)> = params
                    .get(2)
                    .and_then(|v| match v {
                        Value::Map(m) => m
                            .iter()
                            .find(|(k, _)| k.as_str() == Some("key_labels"))
                            .map(|(_, val)| val),
                        _ => None,
                    })
                    .and_then(|v| match v {
                        Value::Map(m) => Some(
                            m.iter()
                                .filter_map(|(k, v)| {
                                    Some((k.as_str()?.to_string(), v.as_str()?.to_string()))
                                })
                                .collect(),
                        ),
                        _ => None,
                    })
                    .unwrap_or_default();
                // Mirror what this client reported into `btv.ui.caps()` and fire
                // `UIEnter`. This is the first (and only) point a plugin can learn what
                // the terminal can do — the config and `VimEnter` both ran before any
                // client attached — so a keymap that needs `keyboard_protocol` (a
                // `<C-h>` / `<C-i>` / `<C-m>` / `<C-[>` chord, which a legacy terminal
                // folds onto `<BS>` / `<Tab>` / `<CR>` / `<Esc>`) installs itself here.
                // `client` names the kind of client (`"tui"`, `"gui"`; absent for the
                // harness and third-party clients). `'modeless'` is gated on it: a
                // terminal attaching to a session that has it on turns it off.
                let client = params
                    .get(2)
                    .and_then(|v| match v {
                        Value::Map(m) => m
                            .iter()
                            .find(|(k, _)| k.as_str() == Some("client"))
                            .and_then(|(_, val)| val.as_str()),
                        _ => None,
                    })
                    .map(bemtvi_core::UiClient::from_name)
                    .unwrap_or_default();
                self.editor.set_ui_client(client);
                // `platform` is the client's OS (`"macos"`, `"linux"`, `"windows"`, as
                // Rust's `std::env::consts::OS` spells it), for a key layout that
                // follows the platform's conventions. Absent ⇒ `""`.
                let platform = params
                    .get(2)
                    .and_then(|v| match v {
                        Value::Map(m) => m
                            .iter()
                            .find(|(k, _)| k.as_str() == Some("platform"))
                            .and_then(|(_, val)| val.as_str()),
                        _ => None,
                    })
                    .unwrap_or("")
                    .to_string();
                let _ = self.lua.set_ui_caps(
                    client.name(),
                    &platform,
                    kbd,
                    cap("truecolor"),
                    cap("osc52"),
                    &key_labels,
                );
                self.fire_ui_enter();
                // The resize assigns the window its first rect, so a `btv.decor`
                // provider's viewport is only now known. Drive `run_pending` to
                // dispatch it (and any other off-tick work the size change queued)
                // before `handle` paints the first frame — otherwise the marks
                // wouldn't appear until the first keystroke.
                self.run_pending();
                Ok(Value::Nil)
            }
            // `btv_ui_focus(gained)`: the client's window gained (`true`) or lost
            // (`false`) the focus. Fires `FocusGained` / `FocusLost` on a change.
            "btv_ui_focus" => {
                let gained = params
                    .first()
                    .and_then(Value::as_bool)
                    .ok_or_else(|| "btv_ui_focus: expects a boolean (gained)".to_string())?;
                self.set_ui_focus(gained);
                Ok(Value::Nil)
            }
            "btv_ui_try_resize" => {
                // Clamped at the boundary like `btv_ui_attach` (see `geom`).
                let w = geom(params.first(), 80);
                let h = geom(params.get(1), 24);
                self.ui = Some((w, h));
                self.editor.resize(w, h);
                // A resize moves every window's visible range; redispatch decor
                // providers (and drain any queued work) before the repaint.
                self.run_pending();
                Ok(Value::Nil)
            }
            "btv_input" => {
                // The user is driving now — release any restored-session focus hold so their
                // own navigation wins from here (see `Editor::finalize_session_focus`).
                self.editor.clear_session_focus_hold();
                self.editor.note_key_input();
                let keys = text(params.first());
                self.input(&keys);
                Ok(Value::from(keys.len() as u64))
            }
            // `btv_input_mouse(button, action, modifier, grid, row, col)`: a mouse
            // gesture at a global screen cell. bemtvi is single-grid, so `grid`
            // (param 3) is ignored and the editor hit-tests the cell itself. A
            // malformed button/action/modifier is a loud error at the boundary.
            "btv_input_mouse" => {
                // A click is the user taking over too — release the restored-focus hold so a
                // click into (or away from) a sidebar sticks.
                self.editor.clear_session_focus_hold();
                let button = text(params.first());
                let action = text(params.get(1));
                let modifier = text(params.get(2));
                // Screen-cell coordinates: clamped at the boundary (see `geom`) so a
                // bogus near-`usize::MAX` cell can't propagate into geometry math.
                let row = geom(params.get(4), 0);
                let col = geom(params.get(5), 0);
                let mut ev = MouseEvent::parse(&button, &action, &modifier, row, col)?;
                // Stamp the receive time from the server's clock; the editor's
                // multi-click detection compares these deltas against `'mousetime'`.
                ev.stamp_ms = self.mouse_stamp_ms();
                self.editor.mouse(ev);
                // Resolve a mouse-button press against the keymaps before settling
                // effects: a bound `<n-LeftMouse>` map fires (e.g. the explorer's
                // `<2-LeftMouse>` → open), else the default word/line selection runs.
                self.resolve_mouse_clicks();
                // Drain the effects a mouse gesture can queue, the same way the
                // keyboard path (`input` → `run_pending`) does: a picker / select
                // confirm or cancel (`menu_results`), a completion accept's delegated
                // edit (`complete_accept_request`), any callback those fire (including
                // a fired mouse mapping's). Without this a click that confirms a picker
                // would queue the choice but never run the source's `confirm`.
                self.run_pending();
                // A status-line click on a `%@…%X` region fires its Lua handler (and
                // settles the handler's effects); a no-op for every other gesture.
                self.dispatch_statusline_clicks();
                Ok(Value::Nil)
            }
            "bemtvi_input_flush" => {
                // The TUI's synthetic `timeoutlen` idle flush (design D4): resolve a
                // trailing live-prefix withheld in the matcher without waiting for
                // the next keystroke. A no-op when nothing is pending.
                self.input_flush();
                Ok(Value::Nil)
            }
            "bemtvi_panel_is_open" => {
                // Whether a focus-locked bottom panel (`:messages` / `:ls` / a scripted
                // `btv.panel.open`) is currently up. Read-only — clients use it for chrome,
                // tests as the open/closed oracle.
                Ok(Value::from(self.editor.panel_is_open()))
            }
            "btv_command" => {
                let cmd = text(params.first());
                self.run_command(&cmd);
                Ok(Value::Nil)
            }
            // `nvim_exec_lua(code[, args])`: evaluate a Lua chunk and return its
            // value over RPC — the entry point for synchronous getters like
            // `vim.diagnostic.get`. Effects the chunk queued (LSP ops, panel,
            // commands) drain afterward, exactly like a `:lua` chunk. `args` reach the chunk
            // as its `...`, so a caller's values needn't be quoted into its source.
            "nvim_exec_lua" => {
                let args = match params.get(1) {
                    None | Some(Value::Nil) => &[][..],
                    Some(Value::Array(args)) => &args[..],
                    Some(_) => return Err("nvim_exec_lua: args must be a list".to_string()),
                };
                let code = text(params.first());
                // Refresh the buffer mirror before the eval: this is the one
                // synchronous-getter entry that reads buffer state *before* its
                // trailing `run_pending`, so a `nvim_buf_get_lines` in the chunk
                // must see fresh lines (Phase 6), and the current-buffer snapshot a
                // getter of the *current* buffer reads (`vim.fn.expand("%")`/`%:p`, the
                // filetype), which the push refreshes too.
                self.push_buf_mirror();
                let result = self.lua.eval_to_value_with(&code, args);
                // Drain first, either way: a chunk that raised halfway may already have
                // queued effects, and those are as real as the ones a chunk that finished
                // queued. The error is an answer to this one request, not a rollback.
                self.apply_lua_effects();
                self.run_pending();
                // A failing chunk is an ERROR to the caller, not a `Nil` value. This is an
                // RPC *request* — someone is waiting on the answer — unlike the
                // event-driven Lua entry points (keymaps, autocmds, LSP hooks) that can
                // only echo `E5108` because they have no caller. Answering `Nil` made a
                // raising chunk indistinguishable from one that returned nil, so a typo'd
                // chunk read as "the feature answered nil" and the caller carried on with
                // it — the silent-failure shape the project forbids. neovim answers this
                // one with an error too.
                result.map_err(|e| format!("E5108: Error executing lua: {e}"))
            }
            "btv_enable_test_mode" => {
                // The `--test-plugin` runner turns on plugin-test mode: install the
                // `btv.test` framework into Lua (absent otherwise) and start mirroring
                // the projected UI into `btv._ui`. Gated here so a normal editor session
                // never exposes the test API nor pays the per-redraw mirror cost.
                self.test_mode = true;
                // Install an in-memory clipboard so `"+` / `"*` round-trip (the runner
                // starts with ClipboardProvider::Disabled), backing the
                // btv.test.clipboard seam.
                self.editor.set_clipboard(Box::<MemClipboard>::default());
                self.lua
                    .install_test_api()
                    .map_err(|e| format!("btv_enable_test_mode: {e}"))?;
                Ok(Value::Boolean(true))
            }
            "nvim_get_mode" => Ok(Value::Map(vec![(
                Value::from("mode"),
                Value::from(self.editor.mode_code()),
            )])),
            // ----- windows --------------------------------------------------
            "nvim_list_wins" => Ok(Value::Array(
                // Spans every tabpage, matching neovim; the current tab's windows
                // come first (tab order, then in-tab layout order).
                self.editor
                    .all_window_ids()
                    .into_iter()
                    .map(|id| Value::from(id.0))
                    .collect(),
            )),
            "nvim_get_current_win" => Ok(Value::from(self.editor.current_window_id().0)),
            "nvim_set_current_win" => {
                let id = self.resolve_win(params.first());
                self.check_win(id, "nvim_set_current_win")?;
                self.editor.set_current_window(id);
                self.emit_lifecycle_events();
                self.run_pending();
                Ok(Value::Nil)
            }
            "nvim_win_get_buf" => {
                let win = self.resolve_win(params.first());
                Ok(match self.editor.window_buffer(win) {
                    Some(b) => Value::from(b.0),
                    None => Value::from(0u64),
                })
            }
            "nvim_win_set_buf" => {
                let win = self.resolve_win(params.first());
                let buf = self.resolve_buf(params.get(1));
                self.check_win(win, "nvim_win_set_buf")?;
                self.check_buf(buf, "nvim_win_set_buf")?;
                self.editor.set_window_buffer(win, buf);
                self.emit_lifecycle_events();
                self.run_pending();
                Ok(Value::Nil)
            }
            "nvim_win_get_cursor" => {
                let win = self.resolve_win(params.first());
                let (line, col) = self.editor.window_cursor(win).unwrap_or((0, 0));
                // (1-based line, 0-based column) like neovim.
                Ok(Value::Array(vec![
                    Value::from((line + 1) as u64),
                    Value::from(col as u64),
                ]))
            }
            "nvim_win_set_cursor" => {
                let win = self.resolve_win(params.first());
                // [row (1-based), col (0-based)].
                let pos = params.get(1).and_then(Value::as_array);
                let row = pos
                    .and_then(|a| a.first())
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .max(1) as usize;
                let col = pos
                    .and_then(|a| a.get(1))
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                self.editor.set_window_cursor(win, row - 1, col);
                Ok(Value::Nil)
            }
            "nvim_win_get_width" => {
                let win = self.resolve_win(params.first());
                let w = self.editor.window_rect(win).map(|r| r.2).unwrap_or(0);
                Ok(Value::from(w as u64))
            }
            "nvim_win_get_height" => {
                let win = self.resolve_win(params.first());
                // Text rows = rect height minus the status line.
                let h = self
                    .editor
                    .window_rect(win)
                    .map(|r| r.3.saturating_sub(1))
                    .unwrap_or(0);
                Ok(Value::from(h as u64))
            }
            "nvim_win_set_width" => {
                let win = self.resolve_win(params.first());
                // Clamped at the boundary (see `geom`): a single window's width can't
                // exceed the (already-clamped) screen, but capping here also blocks the
                // `height + 1`-style arithmetic in core from seeing a near-`usize::MAX`
                // input regardless of how the layout redistributes it.
                self.editor.set_window_width(win, geom(params.get(1), 0));
                Ok(Value::Nil)
            }
            "nvim_win_set_height" => {
                let win = self.resolve_win(params.first());
                // Clamped at the boundary like `nvim_win_set_width` (see `geom`).
                self.editor.set_window_height(win, geom(params.get(1), 0));
                Ok(Value::Nil)
            }
            "nvim_win_close" => {
                let win = self.resolve_win(params.first());
                let force = flag(params.get(1), false);
                self.editor.close_window_by_id(win, force);
                self.emit_lifecycle_events();
                self.run_pending();
                Ok(Value::Nil)
            }
            "nvim_open_win" => {
                // (buffer, enter, config). A non-empty `config.relative` opens a
                // float (positioned absolutely on top of the tiled layout); else
                // it is the split form — `config.vertical` (or `config.split ==
                // "left"/"right"`) makes a vsplit. The new window is created bound
                // to `buffer` and focused; `enter == false` refocuses the previous
                // window.
                let buf = BufferId(uint(params.first(), 0) as u64);
                let enter = flag(params.get(1), true);
                let config = params.get(2);
                let relative = config
                    .and_then(map_get("relative"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let new = if relative.is_empty() {
                    let vertical = config
                        .and_then(map_get("vertical"))
                        .and_then(Value::as_bool)
                        .unwrap_or_else(|| {
                            matches!(
                                config.and_then(map_get("split")).and_then(Value::as_str),
                                Some("left" | "right")
                            )
                        });
                    if buf.0 != 0 {
                        self.check_buf(buf, "nvim_open_win")?;
                    }
                    let prev = self.editor.current_window_id();
                    let new = self.editor.open_split_window(buf, vertical);
                    if !enter {
                        self.editor.set_current_window(prev);
                    }
                    new
                } else {
                    // Float form. `buffer == 0` means the current buffer.
                    let buf = if buf.0 == 0 {
                        self.editor.current_buffer_id()
                    } else {
                        buf
                    };
                    // Reject an unknown buffer handle loudly (neovim's "Invalid
                    // buffer id"). A float binds the window to `buf` directly, so an
                    // unvalidated handle would make a later `buffers.get` panic and
                    // crash the server — a single-request DoS from the client.
                    if !self.editor.buffer_is_valid(buf) {
                        return Err(format!("nvim_open_win: Invalid buffer id: {}", buf.0));
                    }
                    let cfg = self.parse_float_config(config)?;
                    self.editor.open_float_window(buf, cfg, enter)
                };
                self.emit_lifecycle_events();
                self.run_pending();
                Ok(Value::from(new.0))
            }
            "nvim_win_get_config" => {
                let win = self.resolve_win(params.first());
                Ok(self.win_config_value(win))
            }
            "nvim_win_set_config" => {
                // (win, config): move/resize/restyle a float, or convert between a
                // float and a tiled split. `config` is a *partial* — absent keys
                // are unchanged (neovim's merge); `relative = ""` re-tiles a float.
                let win = self.resolve_win(params.first());
                let spec = self.parse_window_config(params.get(1))?;
                self.editor.set_window_config(win, spec);
                self.emit_lifecycle_events();
                self.run_pending();
                Ok(Value::Nil)
            }
            "nvim_win_get_position" => {
                // [row, col] of the window's top-left in windows-area cells.
                let win = self.resolve_win(params.first());
                let (x, y) = self
                    .editor
                    .window_rect(win)
                    .map(|r| (r.0, r.1))
                    .unwrap_or((0, 0));
                Ok(Value::Array(vec![
                    Value::from(y as u64),
                    Value::from(x as u64),
                ]))
            }
            // ----- tab pages (read-only) -----------------------------------
            "nvim_list_tabpages" => Ok(Value::Array(
                self.editor
                    .tab_ids()
                    .into_iter()
                    .map(|id| Value::from(id.0))
                    .collect(),
            )),
            "nvim_get_current_tabpage" => Ok(Value::from(self.editor.current_tab_id().0)),
            "nvim_set_current_tabpage" => {
                let tab = self.resolve_tabpage(params.first());
                if !self.editor.tab_is_valid(tab) {
                    return Err(format!(
                        "nvim_set_current_tabpage: Invalid tabpage id: {}",
                        tab.0
                    ));
                }
                self.editor.set_current_tabpage(tab);
                self.emit_lifecycle_events();
                self.run_pending();
                Ok(Value::Nil)
            }
            "nvim_tabpage_is_valid" => {
                let tab = self.resolve_tabpage(params.first());
                Ok(Value::from(self.editor.tab_is_valid(tab)))
            }
            "nvim_tabpage_get_number" => {
                let tab = self.resolve_tabpage(params.first());
                Ok(match self.editor.tab_number(tab) {
                    Some(n) => Value::from(n as u64),
                    None => Value::from(0u64),
                })
            }
            "nvim_tabpage_list_wins" => {
                let tab = self.resolve_tabpage(params.first());
                Ok(Value::Array(
                    self.editor
                        .tab_window_ids(tab)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|id| Value::from(id.0))
                        .collect(),
                ))
            }
            "nvim_tabpage_get_win" => {
                let tab = self.resolve_tabpage(params.first());
                Ok(match self.editor.tab_current_window(tab) {
                    Some(win) => Value::from(win.0),
                    None => Value::from(0u64),
                })
            }
            "nvim_buf_get_lines" => Ok(self.get_lines(params)),
            "nvim_buf_line_count" => {
                let id = self.resolve_buf(params.first());
                Ok(Value::from(
                    self.editor.line_count_of(id).unwrap_or(0) as u64
                ))
            }
            "nvim_list_bufs" => Ok(Value::Array(
                self.editor
                    .buffer_ids()
                    .into_iter()
                    .map(|id| Value::from(id.0))
                    .collect(),
            )),
            "nvim_get_current_buf" => Ok(Value::from(self.editor.current_buffer_id().0)),
            "nvim_set_current_buf" => {
                let id = self.resolve_buf(params.first());
                self.check_buf(id, "nvim_set_current_buf")?;
                self.editor.set_current_buffer(id);
                self.emit_lifecycle_events();
                self.run_pending();
                Ok(Value::Nil)
            }
            "nvim_create_buf" => Ok(Value::from(self.editor.create_buffer().0)),
            "nvim_buf_get_name" => {
                // (buffer): the buffer's display name, "" if unnamed; 0 = current.
                // `display_name` applies the rendered-statusline precedence — a
                // terminal-job buffer reports its window title (the child's OSC title,
                // like neovim's `term://…`), a plugin view (`btv.view`) reports its
                // create name, otherwise the file path — so the API matches the bar.
                let id = self.resolve_buf(params.first());
                let name = self.editor.display_name(id);
                Ok(Value::from(name))
            }
            "nvim_get_hl" => {
                // (ns, { name = "<group>" }) -> the group resolved through its
                // link chain to concrete colors/attrs, or `{}` if unstyled. A
                // non-zero `ns` reads that namespace's own table (a group not
                // defined there is `{}`, not the global fallback).
                let ns = params.first().and_then(Value::as_u64).unwrap_or(0) as u32;
                let name = params
                    .get(1)
                    .and_then(map_get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                Ok(match self.editor.highlights.resolve_ns(ns, name) {
                    Some(style) => style_value(&style),
                    None => Value::Map(vec![]),
                })
            }
            "bemtvi_resolve_capture" => {
                // Debug hook: resolve a treesitter capture name through the
                // `@`-group fallback chain to a concrete style (the same
                // resolution the redraw path uses). `Nil` when nothing matches.
                let capture = text(params.first());
                Ok(match self.editor.highlights.resolve_capture(&capture) {
                    Some(style) => style_value(&style),
                    None => Value::Nil,
                })
            }
            "nvim_get_api_info" => {
                // [channel_id, metadata]; metadata kept minimal for now.
                Ok(Value::Array(vec![Value::from(1u64), Value::Map(vec![])]))
            }
            other => Err(format!("Unknown method: {other}")),
        }
    }

    /// Reject a window handle that names no window (in any tab) with neovim's
    /// "Invalid window id", rather than letting the setter silently do nothing.
    fn check_win(&self, win: WindowId, method: &str) -> Result<(), String> {
        match self.editor.window_buffer(win) {
            Some(_) => Ok(()),
            None => Err(format!("{method}: Invalid window id: {}", win.0)),
        }
    }

    /// Reject a buffer handle that names no buffer with neovim's "Invalid buffer
    /// id", rather than letting the setter silently do nothing.
    fn check_buf(&self, buf: BufferId, method: &str) -> Result<(), String> {
        if self.editor.buffer_is_valid(buf) {
            Ok(())
        } else {
            Err(format!("{method}: Invalid buffer id: {}", buf.0))
        }
    }

    /// Resolve a window-handle RPC argument to a [`WindowId`], mapping neovim's
    /// `0` (and a missing argument) to the current window.
    fn resolve_win(&self, v: Option<&Value>) -> WindowId {
        self.resolve_win_handle(v.and_then(Value::as_u64).unwrap_or(0))
    }

    /// Resolve a numeric window handle to a [`WindowId`], mapping neovim's `0` to the
    /// current window — the `relative = "win"` resolution shared by the float-config
    /// parsers.
    fn resolve_win_handle(&self, w: u64) -> WindowId {
        if w == 0 {
            self.editor.current_window_id()
        } else {
            WindowId(w)
        }
    }

    /// Resolve a buffer handle the way neovim does: `0` (or absent) is the
    /// current buffer, anything else is that handle verbatim (the buffer sibling
    /// of [`resolve_win`](Self::resolve_win) / [`resolve_tabpage`](Self::resolve_tabpage)).
    fn resolve_buf(&self, v: Option<&Value>) -> BufferId {
        match v.and_then(Value::as_u64) {
            Some(0) | None => self.editor.current_buffer_id(),
            Some(n) => BufferId(n),
        }
    }

    /// Resolve a tabpage handle the way neovim does: `0` (or absent) is the
    /// current tab, anything else is that handle verbatim.
    fn resolve_tabpage(&self, v: Option<&Value>) -> TabId {
        match v.and_then(Value::as_u64) {
            Some(0) | None => self.editor.current_tab_id(),
            Some(n) => TabId(n),
        }
    }

    /// Parse a `nvim_open_win` float `config` map into a [`FloatConfig`]. The
    /// caller has already established `relative` is non-empty (the float form).
    /// Per the no-silent-stub rule, a `relative`/`anchor`/`border` value bemtvi
    /// cannot position yet is an error naming what is unsupported, never a silent
    /// fallback. `width`/`height` are required and must be positive (as neovim).
    fn parse_float_config(&self, config: Option<&Value>) -> Result<FloatConfig, String> {
        let get = |k: &'static str| config.and_then(map_get(k));
        let relative = match get("relative").and_then(Value::as_str).unwrap_or("") {
            "editor" => FloatRelative::Editor,
            "cursor" => FloatRelative::Cursor,
            "win" => {
                let w = get("win").and_then(Value::as_u64).unwrap_or(0);
                FloatRelative::Win(self.resolve_win_handle(w))
            }
            other => {
                return Err(format!(
                    "nvim_open_win: 'relative' value '{other}' is not supported yet"
                ))
            }
        };
        let anchor_kw = get("anchor").and_then(Value::as_str).unwrap_or("NW");
        let anchor = FloatAnchor::from_keyword(anchor_kw)
            .ok_or_else(|| format!("nvim_open_win: invalid 'anchor': '{anchor_kw}'"))?;
        // Size: an integer is a cell count (the neovim form, round-tripped exactly),
        // a string is a `vw`/`vh`/`%` spec. Required and positive, as neovim.
        let width = value_extent(get("width")).ok_or_else(|| {
            "nvim_open_win: 'width' must be a positive number or a size spec".to_string()
        })?;
        let height = value_extent(get("height")).ok_or_else(|| {
            "nvim_open_win: 'height' must be a positive number or a size spec".to_string()
        })?;
        if matches!(width, Extent::Cells(0)) || matches!(height, Extent::Cells(0)) {
            return Err("nvim_open_win: 'width' and 'height' must be positive".to_string());
        }
        let align = parse_align(get("align").and_then(Value::as_str))
            .map_err(|e| format!("nvim_open_win: {e}"))?;
        let margin = build_margin(value_margin(get("margin")));
        let border = match get("border") {
            None => BorderStyle::None,
            Some(v) => parse_border(v, "nvim_open_win")?,
        };
        Ok(FloatConfig {
            relative,
            anchor,
            row: get("row").and_then(as_int).unwrap_or(0),
            col: get("col").and_then(as_int).unwrap_or(0),
            width,
            height,
            align,
            margin,
            zindex: get("zindex")
                .and_then(Value::as_u64)
                .map(|z| z as u32)
                .unwrap_or(50),
            focusable: flag(get("focusable"), true),
            border,
            title: parse_title(get("title")),
            // No `nvim_open_win` key for it: the cursor-line-avoiding placement is
            // core-owned (the LSP doc popups), so a wire float is positioned by the
            // plain `anchor`/`row`/`col` geometry it asked for.
            flip: false,
        })
    }

    /// Parse a `nvim_win_set_config` `config` map into a partial
    /// [`WindowConfigSpec`]: only the keys present become `Some`, so the core's
    /// merge leaves the rest unchanged (neovim's behavior). `relative = ""` is the
    /// re-tile form (`make_tiled`). Enumerated values (`relative`/`anchor`/
    /// `border`) are validated loudly, like [`Self::parse_float_config`].
    fn parse_window_config(&self, config: Option<&Value>) -> Result<WindowConfigSpec, String> {
        let get = |k: &'static str| config.and_then(map_get(k));
        let mut spec = WindowConfigSpec::default();
        match get("relative").and_then(Value::as_str) {
            None => {}
            Some("") => spec.make_tiled = true,
            Some("editor") => spec.relative = Some(FloatRelative::Editor),
            Some("cursor") => spec.relative = Some(FloatRelative::Cursor),
            Some("win") => {
                let w = get("win").and_then(Value::as_u64).unwrap_or(0);
                spec.relative = Some(FloatRelative::Win(self.resolve_win_handle(w)));
            }
            Some(other) => {
                return Err(format!(
                    "nvim_win_set_config: 'relative' value '{other}' is not supported yet"
                ))
            }
        }
        if let Some(a) = get("anchor").and_then(Value::as_str) {
            spec.anchor = Some(
                FloatAnchor::from_keyword(a)
                    .ok_or_else(|| format!("nvim_win_set_config: invalid 'anchor': '{a}'"))?,
            );
        }
        if let Some(b) = get("border") {
            spec.border = Some(parse_border(b, "nvim_win_set_config")?);
        }
        spec.row = get("row").and_then(as_int);
        spec.col = get("col").and_then(as_int);
        spec.width = value_extent(get("width"));
        spec.height = value_extent(get("height"));
        // `align`: a non-empty word sets it, `""` clears back to the anchor/offset
        // form, an absent key leaves it unchanged; a bad word errors loudly.
        if let Some(word) = get("align").and_then(Value::as_str) {
            spec.align =
                Some(parse_align(Some(word)).map_err(|e| format!("nvim_win_set_config: {e}"))?);
        }
        if get("margin").is_some() {
            spec.margin = Some(build_margin(value_margin(get("margin"))));
        }
        spec.zindex = get("zindex").and_then(Value::as_u64).map(|z| z as u32);
        spec.focusable = get("focusable").and_then(Value::as_bool);
        // A present `title` key sets (or, with an empty value, clears) the title;
        // an absent one leaves it unchanged.
        spec.title = get("title").map(|t| parse_title(Some(t)));
        Ok(spec)
    }

    /// The `nvim_win_get_config` value for window `win`: neovim's config map for a
    /// float (`relative`/`anchor`/`row`/`col`/`width`/`height`/`zindex`/
    /// `focusable`/`border`), or `{ relative = "" }` for a tiled window.
    fn win_config_value(&self, win: WindowId) -> Value {
        let Some(cfg) = self.editor.window_float_config(win) else {
            return Value::Map(vec![(Value::from("relative"), Value::from(""))]);
        };
        let relative = match cfg.relative {
            FloatRelative::Editor => "editor",
            FloatRelative::Win(_) => "win",
            FloatRelative::Cursor => "cursor",
        };
        // Report the **resolved** inner cells read off the laid-out window, not the
        // raw `Extent` — so a fractional float reports its true on-screen size and
        // a cell-sized float round-trips exactly (`nvim_open_win{width=40}` →
        // `nvim_win_get_config().width == 40`), matching neovim's integer config.
        let (w, h) = self.editor.window_content_size(win).unwrap_or((0, 0));
        let mut entries = vec![
            (Value::from("relative"), Value::from(relative)),
            (Value::from("anchor"), Value::from(cfg.anchor.as_str())),
            (Value::from("row"), Value::from(cfg.row as i64)),
            (Value::from("col"), Value::from(cfg.col as i64)),
            (Value::from("width"), Value::from(w as u64)),
            (Value::from("height"), Value::from(h as u64)),
            (Value::from("zindex"), Value::from(cfg.zindex as u64)),
            (Value::from("focusable"), Value::from(cfg.focusable)),
            (Value::from("border"), Value::from(cfg.border.as_str())),
        ];
        if let Some(align) = cfg.align {
            entries.push((Value::from("align"), Value::from(align.as_str())));
        }
        if let FloatRelative::Win(id) = cfg.relative {
            entries.push((Value::from("win"), Value::from(id.0)));
        }
        if let Some(title) = &cfg.title {
            entries.push((Value::from("title"), Value::from(title.as_str())));
        }
        Value::Map(entries)
    }

    pub(crate) fn get_lines(&self, params: &[Value]) -> Value {
        // An unknown handle yields an empty list rather than erroring.
        let id = self.resolve_buf(params.first());
        let Some(count) = self.editor.line_count_of(id) else {
            return Value::Array(Vec::new());
        };
        let n = count as i64;
        let norm = |i: i64| -> i64 {
            if i < 0 {
                (n + i + 1).max(0)
            } else {
                i.min(n)
            }
        };
        let start = norm(params.get(1).and_then(Value::as_i64).unwrap_or(0));
        let end = norm(params.get(2).and_then(Value::as_i64).unwrap_or(-1));
        let (start, end) = (start as usize, end.max(start) as usize);
        // Range-only read: `lines_range_of` skips `lines_of`'s whole-buffer copy,
        // so a plugin polling a slice of a huge buffer pays only the rows it asked
        // for rather than a full re-serialize per call.
        match self.editor.lines_range_of(id, start, end) {
            Some(lines) => lines_value(&lines),
            None => Value::Array(Vec::new()),
        }
    }
}

/// A closure that looks up `key` in a msgpack map value (for reading RPC opts
/// tables like `nvim_get_hl`'s `{ name = … }`).
fn map_get(key: &'static str) -> impl Fn(&Value) -> Option<&Value> {
    move |v| match v {
        Value::Map(entries) => entries
            .iter()
            .find(|(k, _)| k.as_str() == Some(key))
            .map(|(_, v)| v),
        _ => None,
    }
}

fn uint(v: Option<&Value>, default: usize) -> usize {
    v.and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(default)
}

/// A defense-in-depth ceiling for *screen-cell* dimensions and coordinates that
/// arrive over RPC as an unbounded `usize` — the resize width/height
/// (`btv_ui_attach` / `btv_ui_try_resize`), the per-window `nvim_win_set_width` /
/// `_height`, and the `btv_input_mouse` row/col. Such a value flows into the core
/// layout and then directly sizes allocations and bounds row-building loops in
/// `bemtvi-view` (e.g. `Vec::with_capacity(height)` and the `while rows.len() <
/// height { … }` filler loop in `row_skeleton`). The core uses `saturating_*`
/// math, but saturation does *not* shrink a near-`usize::MAX` value — `MAX - 2`
/// is still `MAX` — so a single hostile or buggy `btv_ui_try_resize(MAX, MAX)`
/// would still drive a `usize::MAX`-element allocation (instant OOM/abort) and an
/// effectively infinite fill loop. Clamping the dimension at the wire boundary
/// closes that gap.
///
/// `65_536` (2^16) per dimension is deliberately *enormous* relative to reality:
/// an 8K ultrawide terminal is ~1000 columns and even a pathological
/// multi-monitor wall is well under 10^4 cells per side, so no real client is
/// ever clipped — only absurd/hostile values are. It mirrors the existing
/// `u16`-cell cap already enforced on float geometry by [`value_extent`], and is
/// small enough that `MAX_SCREEN_DIM * MAX_SCREEN_DIM == 2^32` can neither
/// overflow a 64-bit `usize` nor approach an OOM. This is a sanity ceiling on
/// geometry, not a silent stub: legitimate sizes round-trip untouched, and only
/// nonsensical magnitudes are capped (never swallowed into a fake/empty value).
const MAX_SCREEN_DIM: usize = 65_536;

/// [`uint`] for a *screen-cell* dimension/coordinate, capped at [`MAX_SCREEN_DIM`].
/// See that constant for why the boundary clamp is needed and why the ceiling can
/// never clip a real display.
fn geom(v: Option<&Value>, default: usize) -> usize {
    uint(v, default).min(MAX_SCREEN_DIM)
}

/// An `nvim_open_win` / `nvim_win_set_config` size value → [`Extent`]: an integer
/// is a cell count (round-tripped exactly), a string is a `vw`/`vh`/`%`/cells
/// spec. `None` for an absent or unparseable value.
fn value_extent(v: Option<&Value>) -> Option<Extent> {
    match v? {
        Value::String(_) => parse_extent(v?.as_str()?),
        other => u16::try_from(other.as_u64()?).ok().map(Extent::Cells),
    }
}

/// An `nvim_open_win` margin value → `[top, right, bottom, left]` cells. A number
/// is the vertical margin and the horizontal sides get twice as many cells (terminal
/// cells are ~2x taller than wide, so a single value reads as an even gap — mirrors
/// `btv._geom.margin`); a 2-array is the literal `[vertical, horizontal]`; a 4-array is
/// the literal `[top, right, bottom, left]`. Anything else ⇒ no margin.
fn value_margin(v: Option<&Value>) -> [u64; 4] {
    match v {
        Some(Value::Array(a)) => match a.as_slice() {
            [vert, horiz] => {
                let (vt, hz) = (vert.as_u64().unwrap_or(0), horiz.as_u64().unwrap_or(0));
                [vt, hz, vt, hz]
            }
            [t, r, b, l] => [
                t.as_u64().unwrap_or(0),
                r.as_u64().unwrap_or(0),
                b.as_u64().unwrap_or(0),
                l.as_u64().unwrap_or(0),
            ],
            _ => [0; 4],
        },
        Some(other) => {
            let n = other.as_u64().unwrap_or(0);
            // Horizontal sides get twice the cells; `saturating_mul` so a bogus
            // wire-supplied count can't overflow-panic the server in debug builds.
            let h = n.saturating_mul(2);
            [n, h, n, h]
        }
        None => [0; 4],
    }
}

/// Read a signed integer RPC value, accepting a float (neovim's `nvim_open_win`
/// `row`/`col` may be fractional — we truncate) as well as an integer.
fn as_int(v: &Value) -> Option<isize> {
    v.as_i64()
        .map(|n| n as isize)
        .or_else(|| v.as_f64().map(|f| f as isize))
}

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_string()
}

/// Parse a float `border` value → [`BorderStyle`], shared by `nvim_open_win` and
/// `nvim_win_set_config` (`ctx` names the method in the error). A non-string
/// `border` (neovim's per-edge glyph array) is not rendered yet; it falls back to
/// the default `none` rather than erroring. An unknown keyword is a loud error.
fn parse_border(v: &Value, ctx: &str) -> Result<BorderStyle, String> {
    // Loud on a non-string (neovim's per-side char-list spec, or garbage): the
    // Lua-op decoder errors on anything but a known keyword, and silently
    // dropping to `none` here made a typo'd border look fine on this path only.
    let kw = v
        .as_str()
        .ok_or_else(|| format!("{ctx}: 'border' must be a style keyword string"))?;
    BorderStyle::from_keyword(kw)
        .ok_or_else(|| format!("{ctx}: 'border' style '{kw}' is not supported yet"))
}

fn flag(v: Option<&Value>, default: bool) -> bool {
    v.and_then(Value::as_bool).unwrap_or(default)
}

/// Parse a `nvim_open_win` `title`: either a plain string, or neovim's
/// `[[text, hl], …]` chunk list (we keep the text, drop the per-chunk highlight
/// — Phase 2 paints the title in the border style, not per-chunk). `None` for an
/// absent or empty title (the shared [`normalize_title`] policy, so "empty
/// clears" agrees with the Lua-op decoder).
fn parse_title(v: Option<&Value>) -> Option<String> {
    let title = match v {
        Some(Value::String(s)) => s.as_str().unwrap_or("").to_string(),
        Some(Value::Array(chunks)) => chunks
            .iter()
            .filter_map(|chunk| match chunk {
                // A chunk is `[text]` or `[text, hl]`; the first element is text.
                Value::Array(parts) => parts.first().and_then(Value::as_str),
                Value::String(s) => s.as_str(),
                _ => None,
            })
            .collect(),
        _ => return None,
    };
    normalize_title(Some(title))
}
