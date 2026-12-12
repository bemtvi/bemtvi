//! Installing bemtvi's `vim.*` bridge into a fresh Lua VM. Two passes, split only
//! by what they need to capture: [`install_vim`] wires the editor-touching
//! funnels that need just the [`Shared`] effect buffer (`vim.cmd`, `vim.api.*`,
//! `vim.panel.*`, the async-loop queue, the `vim.fn` basics, `print`), and
//! [`install_runtime_api`] adds the rest — the functions that also need the host
//! filesystem / environment / runtimepath (LSP queueing, the filesystem
//! `vim.fn.*`, the JSON / regex / process primitives). The pure-Lua
//! half of `vim.*` is layered on top from the `src/prelude/` modules by [`crate::LuaRuntime::new`].

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use mlua::{Lua, Table, UserData, UserDataMethods, Variadic};
use unicode_width::UnicodeWidthStr;

use crate::convert::{
    color_field, color_to_u32, env_pairs, flag_field, json_to_lua, lua_int, lua_to_json,
    opt_table_to_json, stringify, value_to_option,
};
use crate::host::{get_runtime_file, stdpath};
use crate::ops::{
    BufOp, ChoiceMenuReq, ClipboardOp, ClipboardOpKind, CompletePush, CompleteSetupReq, ConfirmReq,
    DecorInvalidate, DecorMark, DecorPublish, DiagnosticData, DockOp, ExtmarkOp, FeedKeysOp, FsJob,
    GitJob, GlobalOptionOp, HlSet, HttpRequest, HttpServerReply, LayerOp, LoopOp, LspOp, MouseOp,
    NamedListOp, PanelOp, PickerOpenReq, PickerPush, PreviewPush, QfItem, QfSetOp, RegisterSetOp,
    Sequenced, SnippetAddReq, SnippetSetupReq, StatuslineKind, StatuslinePublishReq,
    StatuslineSetupReq, StatuslineTarget, TabOp, TerminalOpenReq, TextObjectOp, TsOp, UiFloatReq,
    UiInputReq, UiSelectReq, ViewOp, VirtChunkData, VirtDecorData, WindowOp, WorkspaceOptionOp,
};
use crate::runtime::{OutputLine, Shared};
use crate::vimregex;

/// The Lua args both `btv._http_fetch` and `btv._local_http_fetch` take: the callback id,
/// url, method, headers (as `{ name, value }` pair-lists — mlua has no `FromLua` for a bare
/// tuple, so the wrapper sends pair-lists), the body, an optional timeout (ms), the
/// redirect mode (`follow`/`manual`/`error`), and an optional max-redirects. Shared so the
/// session-routed and local-forced bridges build the same [`HttpRequest`].
type HttpArgs = (
    u64,
    String,
    String,
    Vec<Vec<String>>,
    mlua::LuaString,
    Option<u64>,
    String,
    Option<u32>,
);

/// Flatten the `{ name, value }` pair-lists the Lua HTTP bridges send into ordered
/// `(name, value)` header pairs (mlua has no `FromLua` for a bare tuple, hence the
/// pair-list on the wire). A malformed pair is dropped rather than panicking — the Lua
/// wrappers build these, so a short pair is unreachable by a plugin. Shared by the
/// outbound `btv._http_fetch` family and the inbound `btv._http_respond`.
fn header_pairs(headers: Vec<Vec<String>>) -> Vec<(String, String)> {
    headers
        .into_iter()
        .filter_map(|mut pair| match (pair.first(), pair.get(1)) {
            (Some(_), Some(_)) => {
                let value = pair.remove(1);
                let name = pair.remove(0);
                Some((name, value))
            }
            _ => None,
        })
        .collect()
}

/// Build an [`HttpRequest`] from the parsed [`HttpArgs`] (minus the callback id) — the
/// shared request-shaping the `btv._http_fetch` / `btv._local_http_fetch` bridges both use.
fn build_http_request(
    url: String,
    method: String,
    headers: Vec<Vec<String>>,
    body: Vec<u8>,
    timeout_ms: Option<u64>,
    redirect: String,
    max_redirects: Option<u32>,
) -> HttpRequest {
    HttpRequest {
        method,
        url,
        headers: header_pairs(headers),
        body,
        timeout_ms,
        redirect,
        max_redirects,
    }
}

/// `vim.regex(pat)` userdata: a vim pattern compiled by the real vim regexp engine
/// ([`bemtvi_regex`]). Its `:match_str(text)` returns the match's `(start, end)`
/// byte offsets or `nil` — the shape neovim's regex object exposes. The reported
/// span honours `\zs`/`\ze`.
struct LuaRegex {
    re: bemtvi_regex::VimRegex,
}

impl UserData for LuaRegex {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("match_str", |_, this, text: mlua::LuaString| {
            let text = text.to_str()?;
            // A compile error is already caught by `vim.regex`; a match-time error
            // (interrupt/timeout) is rare but raised rather than swallowed.
            let m = this
                .re
                .exec_line(&text, 0, false)
                .map_err(|e| mlua::Error::RuntimeError(format!("vim.regex match_str: {e}")))?;
            Ok(match m {
                Some(m) => (Some(lua_int(m.start as i64)), Some(lua_int(m.end as i64))),
                None => (None, None),
            })
        });
    }
}

/// `btv.hash.new(algo)` userdata: an incremental hasher you feed chunk by chunk.
/// `:update(data)` folds more bytes in (binary-safe — `data` is read as raw bytes);
/// `:hexdigest()` returns the lowercase-hex digest of everything fed so far WITHOUT
/// consuming the hasher, so you can keep updating after reading an intermediate digest.
///
/// This is the streaming-*data* companion to `btv.hash.file` (streaming a file) and the
/// one-shot `btv.hash.<algo>` (a whole in-memory string): hash data that arrives in
/// pieces — a subprocess's stdout, a download — without ever buffering the whole thing:
///
/// ```lua
/// local h = btv.hash.new("sha256")
/// btv.async(function()
///   for batch in btv.await_each(btv.run_stream({ cmd = "…" })) do
///     for _, line in ipairs(batch) do h:update(line) end
///   end
///   print(h:hexdigest())
/// end)()
/// ```
struct LuaHasher {
    inner: Box<dyn crate::luafs::DigestStream>,
}

impl UserData for LuaHasher {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method_mut("update", |_, this, data: mlua::LuaString| {
            this.inner.update(&data.as_bytes());
            Ok(())
        });
        methods.add_method("hexdigest", |_, this, ()| Ok(this.inner.hex_digest()));
    }
}

/// Parse one neovim virtual-text chunk `{ text, hl_group? }` into a
/// [`VirtChunkData`]. `hl_group` may be a string or absent; a list-of-groups
/// (neovim's stacked form) is rejected loud rather than silently dropped, matching
/// the `hl_group` handling in `nvim_buf_set_extmark`.
/// Read the `margin` field of a geometry config table into the `[top, right,
/// bottom, left]` cells the wire carries. The prelude's `btv._geom` normalizer
/// always emits margin as a 4-element array (a number / `{v,h}` / `{t,r,b,l}` /
/// `{top=,…}` are all expanded there), so an absent or malformed value is treated
/// as no margin.
/// The argument tuple of the `btv._picker_open` bridge: `(dynamic, width, height,
/// align, margin, prompt_bottom, preview, query, title, multiselect, resumable,
/// filters)` — width/height/align are raw specs the server parses, `margin` is a
/// `[top, right, bottom, left]` array, `query` is the initial prompt text (empty for
/// the historical empty-prompt open), `title` is the optional box title, and
/// `resumable` gates the `btv.picker.resume()` snapshot (default true; false for the
/// transient cmdline completer). Aliased to keep clippy's complex-type lint quiet on
/// the closure signature.
///
/// The include/exclude boxes travel as **one table** rather than as positional
/// arguments (`{ on, include, exclude, open, include_history, exclude_history }`,
/// read by [`filters_from_table`]): they are six values that grow together, and
/// mlua caps `create_function` at 16 arguments — the same reason `CompleteSetupArgs`
/// packs. Anything further about the filters goes in that table, not here.
type PickerOpenArgs = (
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<Vec<u64>>,
    Option<bool>,
    Option<bool>,
    Option<String>,
    Option<String>,
    Option<bool>,
    Option<bool>,
    Option<Table>,
);

/// Read the `btv._picker_open` filters table into the flat fields [`PickerOpenReq`]
/// carries. An absent table (or an absent field) is the unfiltered default, so a
/// source that never opted in — and every caller written before the boxes existed —
/// opens exactly the picker it always did.
// The six-tuple is the picker-open payload's long-standing shape (they grow
// together; see the doc above).
#[allow(clippy::type_complexity)]
fn filters_from_table(
    t: Option<&Table>,
) -> mlua::Result<(bool, String, String, bool, Vec<String>, Vec<String>)> {
    let Some(t) = t else {
        return Ok((false, String::new(), String::new(), false, vec![], vec![]));
    };
    // An ABSENT field is the unfiltered default; a present-but-wrong-typed field is a
    // config error and propagates loudly instead of silently becoming "no filter".
    let str_list = |key: &str| -> mlua::Result<Vec<String>> {
        Ok(t.get::<Option<Vec<String>>>(key)?.unwrap_or_default())
    };
    Ok((
        t.get::<Option<bool>>("on")?.unwrap_or(false),
        t.get::<Option<String>>("include")?.unwrap_or_default(),
        t.get::<Option<String>>("exclude")?.unwrap_or_default(),
        t.get::<Option<bool>>("open")?.unwrap_or(false),
        str_list("include_history")?,
        str_list("exclude_history")?,
    ))
}

/// The number of `char`s before byte offset `byte` in `s` — to turn the markdown
/// renderer's byte-anchored spans into the char columns `btv.markdown.render` reports.
/// A `byte` at or past the end clamps to the char count.
fn byte_to_char(s: &str, byte: usize) -> usize {
    s.get(..byte.min(s.len()))
        .map(|p| p.chars().count())
        .unwrap_or_else(|| s.chars().count())
}

fn read_margin(cfg: &Table) -> mlua::Result<[u64; 4]> {
    let m: Option<Vec<u64>> = cfg.get("margin")?;
    Ok(match m {
        Some(v) if v.len() == 4 => [v[0], v[1], v[2], v[3]],
        _ => [0; 4],
    })
}

/// The float placement fields shared by `btv._mount_float` ([`ViewOp::MountFloat`])
/// and `btv._open_float` ([`WindowOp::OpenFloat`]). Both ops carry these verbatim
/// plus a couple of own fields (the view mount adds `grab`; the window open adds
/// `buf`/`enter`), so the common reads live here in one place. The prelude has
/// already validated the enumerated strings (`relative`/`anchor`/`border`/`align`),
/// so the reads trust them.
struct FloatPlacement {
    relative: String,
    win: u64,
    anchor: String,
    row: i64,
    col: i64,
    width: String,
    height: String,
    align: Option<String>,
    margin: [u64; 4],
    zindex: u32,
    focusable: bool,
    border: String,
    title: Option<String>,
}

fn read_float_placement(cfg: &Table) -> mlua::Result<FloatPlacement> {
    Ok(FloatPlacement {
        relative: cfg.get("relative")?,
        win: cfg.get::<Option<u64>>("win")?.unwrap_or(0),
        anchor: cfg.get("anchor")?,
        row: cfg.get("row")?,
        col: cfg.get("col")?,
        width: cfg.get("width")?,
        height: cfg.get("height")?,
        align: cfg.get::<Option<String>>("align")?,
        margin: read_margin(cfg)?,
        zindex: cfg.get("zindex")?,
        focusable: cfg.get("focusable")?,
        border: cfg.get("border")?,
        title: cfg.get::<Option<String>>("title")?,
    })
}

fn virt_chunk_from_table(t: &Table) -> mlua::Result<VirtChunkData> {
    let text: String = t.get(1)?;
    let hl_group = match t.get::<mlua::Value>(2)? {
        mlua::Value::Nil => None,
        mlua::Value::String(s) => Some(s.to_str()?.to_owned()),
        _ => {
            return Err(mlua::Error::RuntimeError(
                "virt_text chunk hl_group must be a string (group lists not supported yet)".into(),
            ))
        }
    };
    Ok(VirtChunkData { text, hl_group })
}

/// Parse a chunk list (`{ {text, hl}, … }`) into `Vec<VirtChunkData>`.
fn virt_chunks_from_table(list: &Table) -> mlua::Result<Vec<VirtChunkData>> {
    let mut out = Vec::new();
    for chunk in list.clone().sequence_values::<Table>() {
        out.push(virt_chunk_from_table(&chunk?)?);
    }
    Ok(out)
}

/// Parse a `gutter_text` value into its chunks, refusing what the prelude's
/// `check_gutter_text` refuses, by name: anything but a non-empty list of
/// `{ text, group? }` (no hole, no named key, no third slot), a text that isn't a Lua
/// string (a number is not coerced), a group that isn't one, and a newline, tab or
/// other control character (a column cell has nowhere to put one; the frame would
/// ship it scrubbed to a wider `^X` / `<xx>` spelling than the column's width).
/// `Nil` ⇒ no gutter text.
fn gutter_chunks_from_value(value: mlua::Value) -> mlua::Result<Vec<VirtChunkData>> {
    let err = |msg: String| {
        Err(mlua::Error::RuntimeError(format!(
            "nvim_buf_set_extmark: {msg}"
        )))
    };
    const NOT_A_LIST: &str = "gutter_text must be a list of { text, group? } chunks";
    let list = match value {
        mlua::Value::Nil => return Ok(Vec::new()),
        mlua::Value::Table(list) => list,
        _ => return err(NOT_A_LIST.into()),
    };
    let len = list.raw_len();
    if len == 0 || list.clone().pairs::<mlua::Value, mlua::Value>().count() != len {
        return err(NOT_A_LIST.into());
    }
    let mut out = Vec::with_capacity(len);
    for i in 1..=len {
        let where_ = format!("gutter_text[{i}]");
        let shape = || {
            err(format!(
                "{where_} must be {{ text, group? }} with a string text"
            ))
        };
        let mlua::Value::Table(chunk) = list.raw_get::<mlua::Value>(i)? else {
            return shape();
        };
        let mlua::Value::String(text) = chunk.raw_get::<mlua::Value>(1)? else {
            return shape();
        };
        let slots = chunk.raw_len();
        if slots > 2 || chunk.clone().pairs::<mlua::Value, mlua::Value>().count() != slots {
            return shape();
        }
        let hl_group = match chunk.raw_get::<mlua::Value>(2)? {
            mlua::Value::Nil => None,
            mlua::Value::String(s) => Some(s.to_str()?.to_owned()),
            _ => return err(format!("{where_}: the group must be a string")),
        };
        let text = text.to_str()?.to_owned();
        if text.contains(['\n', '\t']) {
            return err(format!("{where_} may not contain a newline or a tab"));
        }
        if text.chars().any(char::is_control) {
            return err(format!("{where_} may not contain a control character"));
        }
        out.push(VirtChunkData { text, hl_group });
    }
    Ok(out)
}

/// Refuse one of the editor's own namespaces (see
/// [`bemtvi_core::extmark::is_internal_ns`]) at an extmark bridge, loud, naming the
/// API `f` the plugin called.
fn plugin_ns(ns: u32, f: &str) -> mlua::Result<()> {
    if bemtvi_core::extmark::is_internal_ns(ns) {
        return Err(mlua::Error::RuntimeError(format!(
            "{f}: namespace {ns} is reserved for the editor"
        )));
    }
    Ok(())
}

/// Lower a `nvim_buf_set_extmark` `decoration` table (the virtual-text payload the
/// prelude collected) into a [`VirtDecorData`]. Returns `None` when it carries
/// neither `virt_text` nor `virt_lines` — a decoration of only not-yet-rendered
/// keys (signs, conceal, …) stores nothing renderable, so no op payload is needed.
fn virt_decor_from_table(t: &Table) -> mlua::Result<Option<VirtDecorData>> {
    let virt_text = match t.get::<Option<Table>>("virt_text")? {
        Some(list) => virt_chunks_from_table(&list)?,
        None => Vec::new(),
    };
    let virt_lines = match t.get::<Option<Table>>("virt_lines")? {
        Some(lines) => {
            let mut out = Vec::new();
            for line in lines.sequence_values::<Table>() {
                out.push(virt_chunks_from_table(&line?)?);
            }
            out
        }
        None => Vec::new(),
    };
    // A gutter sign: a 1–2 cell glyph drawn in the sign column on the mark's line.
    // `sign_text` alone (no virt_text/lines) is a renderable decoration, so it must
    // not hit the "nothing renderable" early-return below.
    let sign_text = t.get::<Option<String>>("sign_text")?;
    let sign_hl_group = t.get::<Option<String>>("sign_hl_group")?;
    // `line_fill = { text = <str>, hl_group = <str?> }` — an btv-native whole-line
    // fill (the text repeated across the line). Likewise renderable on its own.
    let line_fill = match t.get::<Option<Table>>("line_fill")? {
        Some(f) => Some(VirtChunkData {
            text: f.get::<String>("text")?,
            hl_group: f.get::<Option<String>>("hl_group")?,
        }),
        None => None,
    };
    // `line_hl_group = "<group>"` — the full-width line background (neovim's
    // `line_hl_group`), a renderable decoration on its own (the `line_bg` layer).
    let line_hl_group = t.get::<Option<String>>("line_hl_group")?;
    // `gutter_text = { {text, hl_group?}, … }` — the gutter text column's chunks. The
    // prelude's opt-splitter has already refused a malformed one by name, but the
    // bridge is reached past it too (a direct `btv._extmark_set`, `btv._decor_publish`),
    // so it holds the same line itself (`gutter_chunks_from_value`).
    let gutter_text = gutter_chunks_from_value(t.get::<mlua::Value>("gutter_text")?)?;
    let virt_lines_above = t.get::<Option<bool>>("virt_lines_above")?.unwrap_or(false);
    // `virt_lines_replace` draws the rows *in place of* the line's text, so it needs
    // rows to draw, and can't also put them above the line.
    let virt_lines_replace = t
        .get::<Option<bool>>("virt_lines_replace")?
        .unwrap_or(false);
    if virt_lines_replace && virt_lines.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "nvim_buf_set_extmark: virt_lines_replace needs virt_lines to draw in place of the line"
                .to_string(),
        ));
    }
    if virt_lines_replace && virt_lines_above {
        return Err(mlua::Error::RuntimeError(
            "nvim_buf_set_extmark: virt_lines_replace and virt_lines_above can't be combined"
                .to_string(),
        ));
    }
    if virt_text.is_empty()
        && virt_lines.is_empty()
        && sign_text.is_none()
        && line_fill.is_none()
        && line_hl_group.is_none()
        && gutter_text.is_empty()
    {
        return Ok(None);
    }
    // Reject an unknown `virt_text_pos` / `hl_mode` loud here (at the scripting
    // boundary, where the error names the bad value) so the server can match the
    // string against a closed set without a silent fallback.
    let virt_text_pos = t.get::<Option<String>>("virt_text_pos")?;
    if let Some(p) = &virt_text_pos {
        if !matches!(p.as_str(), "eol" | "inline" | "overlay" | "right_align") {
            return Err(mlua::Error::RuntimeError(format!(
                "nvim_buf_set_extmark: virt_text_pos '{p}' is not one of eol|inline|overlay|right_align"
            )));
        }
    }
    let hl_mode = t.get::<Option<String>>("hl_mode")?;
    if let Some(m) = &hl_mode {
        if !matches!(m.as_str(), "replace" | "combine" | "blend") {
            return Err(mlua::Error::RuntimeError(format!(
                "nvim_buf_set_extmark: hl_mode '{m}' is not one of replace|combine|blend"
            )));
        }
    }
    Ok(Some(VirtDecorData {
        virt_text,
        virt_text_pos,
        virt_text_win_col: t.get::<Option<i64>>("virt_text_win_col")?,
        virt_text_hide: t.get::<Option<bool>>("virt_text_hide")?.unwrap_or(false),
        // `btv`-native: paint the virtual text in its group's foreground only, leaving
        // the surface's own background — for an overlay glyph that is chrome rather
        // than a highlight of text (see `VirtDecor::virt_text_fg_only`).
        virt_text_fg_only: t.get::<Option<bool>>("virt_text_fg_only")?.unwrap_or(false),
        hl_mode,
        virt_lines,
        virt_lines_above,
        virt_lines_replace,
        sign_text,
        sign_hl_group,
        line_fill,
        line_hl_group,
        gutter_text,
    }))
}

/// Compile `btv.cmd`'s optional modifier table onto the command line itself, so a
/// `btv.cmd("write", { silent = true })` runs exactly what `:silent write` does —
/// the modifier's one implementation lives in the server's resolver
/// (`EditHost::run_silent`), and the scripting surface reaches it rather than
/// growing a second suppression path that could drift from the typed one.
///
/// Modelled on neovim's `nvim_cmd` mods, which is what the `vim.cmd`/`nvim_cmd`
/// aliases forward here:
///
/// * `silent` → `:silent` (message-line output suppressed, errors still shown)
/// * `silent` + `emsg_silent` → `:silent!` (errors swallowed too)
///
/// `emsg_silent` *without* `silent` — suppress errors but keep ordinary output —
/// has no vim modifier to spell it, and bemtvi has no other way to reach it. Rather
/// than quietly rounding it up to `:silent!` (which would also eat the output the
/// caller asked to keep), it is rejected by name; likewise any modifier bemtvi
/// doesn't dispatch, so a `mods` key can never be silently dropped.
/// Refuse a `btv._test_*` primitive outside plugin-test mode. These three are the
/// user's pointer (`_test_mouse`) and the user's idle pause (`_test_idle`, and the
/// per-input `_test_clear_scroll` reset that goes with `t:feed`) — capabilities a
/// spec legitimately has and a plugin does not. `btv.test` itself is installed only
/// when the `--test-plugin` runner enables test mode, and this is the same gate on
/// the primitives beneath it, so "reachable only through `btv.test`" is enforced
/// rather than merely documented. It raises rather than no-opping: a call that
/// quietly does nothing is exactly the silent stub that makes broken behavior look
/// like working behavior.
fn test_only(shared: &Rc<RefCell<Shared>>, name: &str) -> mlua::Result<()> {
    if shared.borrow().test_api_installed {
        return Ok(());
    }
    Err(mlua::Error::runtime(format!(
        "{name} is only available under plugin-test mode (bemtvi --test-plugin); \
         it synthesises what the USER did, which a plugin must not do"
    )))
}

fn cmd_with_mods(cmd: String, opts: Option<mlua::Table>) -> mlua::Result<String> {
    let Some(opts) = opts else { return Ok(cmd) };
    let mut silent = false;
    let mut emsg_silent = false;
    for pair in opts.pairs::<mlua::Value, mlua::Value>() {
        let (key, value) = pair?;
        let name = match &key {
            mlua::Value::String(s) => s.to_str()?.to_string(),
            other => other.to_string()?,
        };
        // Lua truthiness: `silent = false` is the same as not asking for it.
        let on = !matches!(value, mlua::Value::Nil | mlua::Value::Boolean(false));
        match name.as_str() {
            "silent" => silent = on,
            "emsg_silent" => emsg_silent = on,
            _ => {
                return Err(mlua::Error::RuntimeError(format!(
                    "btv.cmd: unsupported command modifier '{name}' — bemtvi honors \
                     `silent` and `emsg_silent`"
                )))
            }
        }
    }
    if emsg_silent && !silent {
        return Err(mlua::Error::RuntimeError(
            "btv.cmd: `emsg_silent` needs `silent` — bemtvi's `:silent!` suppresses \
             errors as part of suppressing output, so pass \
             { silent = true, emsg_silent = true }"
                .to_string(),
        ));
    }
    Ok(match (silent, emsg_silent) {
        (true, true) => format!("silent! {cmd}"),
        (true, false) => format!("silent {cmd}"),
        _ => cmd,
    })
}

pub(crate) fn install_vim(lua: &Lua, shared: &Rc<RefCell<Shared>>) -> mlua::Result<()> {
    let vim = lua.create_table()?;

    // `btv` is the canonical editor namespace (ADR 0002); the `vim.*` whitelist is
    // aliases onto it. The Lua prelude builds most of `btv.*`, but the surfaces
    // that need a Rust closure (here: `btv.cmd`) are seeded on the `btv` table now,
    // with `vim.*` forwarding to the same value.
    let btv = lua.create_table()?;

    // `btv.cmd(cmd[, opts])` (alias: `vim.cmd` / `nvim_command`): the ex-command
    // funnel. Only the canonical `btv.*` natives are seeded from Rust; the
    // muscle-memory `vim.api.nvim_*` names are aliased onto them in the Lua prelude
    // (ADR 0002), so there is no second registration path here. `opts` carries the
    // command modifiers the call wants applied ([`cmd_with_mods`]) — today just
    // `silent` / `emsg_silent`.
    let sh = shared.clone();
    let cmd = lua.create_function(move |_, (cmd, opts): (String, Option<mlua::Table>)| {
        sh.borrow_mut()
            .sequenced
            .push(Sequenced::Command(cmd_with_mods(cmd, opts)?));
        Ok(())
    })?;
    btv.set("cmd", cmd.clone())?;
    vim.set("cmd", cmd)?;

    // `btv._session_reconnect(spec)`: queue a client-directed session swap. The prelude's
    // `btv.session.reconnect` validates the spec, then hands the table here; we convert it
    // to an `rmpv::Value` (the wire form) and push it onto the `session_reconnects` bucket,
    // which the server drains into a `btv_session_reconnect` notification to the client (the
    // client owns the window + transport and performs the reload). Carried verbatim, so the
    // Rust side stays agnostic to the transport semantics the client interprets.
    let sh = shared.clone();
    let session_reconnect = lua.create_function(move |_, spec: mlua::Value| {
        let value = crate::convert::lua_to_rmpv(&spec)?;
        sh.borrow_mut().session_reconnects.push(value);
        Ok(())
    })?;
    btv.set("_session_reconnect", session_reconnect)?;

    // `btv._connect_fallback(url)`: no connect-provider owns `url` (§C), so ask the client to
    // dial it with its built-in direct connect (an `bemtvi://…` QUIC URI, or an `[user@]host`
    // ssh target — the GUI's path keeps its `SSH_ASKPASS` dialog). The URL rides verbatim as
    // a `btv_connect_fallback` notification (drained in `effects.rs`); each front end owns how
    // it dials, so the Rust side here just carries the string across.
    let sh = shared.clone();
    let connect_fallback = lua.create_function(move |_, url: String| {
        sh.borrow_mut()
            .connect_fallbacks
            .push(rmpv::Value::from(url));
        Ok(())
    })?;
    btv.set("_connect_fallback", connect_fallback)?;

    // `btv._gui_workspace(dir)`: a GUI's `:workspace [dir]` ran (registered by the client at
    // startup). `dir` rides as a `btv_workspace` notification (drained in `effects.rs`)
    // to the client, which swaps the window onto a local session rooted there.
    let sh = shared.clone();
    let workspace = lua.create_function(move |_, dir: String| {
        sh.borrow_mut().workspaces.push(rmpv::Value::from(dir));
        Ok(())
    })?;
    btv.set("_gui_workspace", workspace)?;

    // `btv._host_name()` / `btv._host_send(name, payload)`: the raw halves of `btv.host`
    // (the prelude's `host.lua` checks the arguments and that a host is there). The
    // message rides out as a `bemtvi_host` notification (drained in `effects.rs`) to the
    // client, which hands it to the app embedding the editor; the payload is carried
    // verbatim, so the Rust side stays agnostic to what the app and its config agree on.
    let sh = shared.clone();
    btv.set(
        "_host_name",
        lua.create_function(move |_, ()| Ok(sh.borrow().host.clone()))?,
    )?;
    let sh = shared.clone();
    let host_send = lua.create_function(move |_, (name, payload): (String, mlua::Value)| {
        let payload = crate::convert::lua_to_rmpv(&payload)?;
        sh.borrow_mut()
            .host_messages
            .push(rmpv::Value::Array(vec![rmpv::Value::from(name), payload]));
        Ok(())
    })?;
    btv.set("_host_send", host_send)?;

    // `btv._exec_answer(token, ok, value)`: a `btv_exec_lua` chunk's promise settled
    // (the prelude's `btv._exec_settle` subscribes it). Queued for the server, which sends
    // the reply it held back. A value that can't cross (a function) fails the request,
    // saying so, rather than answering with something else.
    let sh = shared.clone();
    let exec_answer =
        lua.create_function(move |_, (token, ok, value): (u64, bool, mlua::Value)| {
            let result = match (ok, crate::convert::lua_to_rmpv(&value)) {
                (true, Ok(value)) => Ok(value),
                (true, Err(e)) => Err(format!("the promise's value can't be sent: {e}")),
                (false, Ok(rmpv::Value::String(s))) => {
                    Err(s.as_str().map_or_else(|| format!("{s:?}"), str::to_owned))
                }
                (false, Ok(other)) => Err(other.to_string()),
                (false, Err(_)) => Err(format!("{value:?}")),
            };
            sh.borrow_mut()
                .exec_answers
                .push(crate::runtime::ExecAnswer { token, result });
            Ok(())
        })?;
    btv.set("_exec_answer", exec_answer)?;

    // `btv._user_commands_startup_only()`: whether user commands may only come from the
    // config and the plugins loaded at startup (the prelude's `autocmd.lua` checks it).
    let sh = shared.clone();
    btv.set(
        "_user_commands_startup_only",
        lua.create_function(move |_, ()| Ok(sh.borrow().startup_user_commands_only))?,
    )?;

    // `btv._locked_file()`: the file the editor is locked to (`ServerInit::single_file`),
    // or nil. The command line's completion offers it in place of browsing for others.
    let sh = shared.clone();
    btv.set(
        "_locked_file",
        lua.create_function(move |_, ()| Ok(sh.borrow().locked_file.clone()))?,
    )?;

    // `btv._command_disabled(name)`: whether the editor refuses the command `name` spells
    // (the server seeded every spelling of each). Wrapped by `btv.command_disabled`.
    let sh = shared.clone();
    btv.set(
        "_command_disabled",
        lua.create_function(move |_, name: String| {
            Ok(sh.borrow().disabled_commands.contains(&name))
        })?,
    )?;

    vim.set("version", bemtvi_core::version::VERSION)?;
    // The notices the build must show beside its version, for the intro screen.
    btv.set(
        "_version_notices",
        lua.create_sequence_from(bemtvi_core::version::NOTICES.iter().copied())?,
    )?;

    // An empty `vim.api` namespace; the prelude fills it with `nvim_*` aliases onto
    // the `btv.*` natives (the canonical surface) seeded here and across the prelude.
    let api = lua.create_table()?;
    // `btv.echo` (alias: `nvim_echo`): push text onto the message line.
    let sh = shared.clone();
    let echo = lua.create_function(move |_, msg: String| {
        sh.borrow_mut().output.push(OutputLine {
            text: msg,
            error: false,
        });
        Ok(())
    })?;
    btv.set("_echo", echo)?;
    // `btv._echo_err(msg)`: the error sibling of `btv.echo` — backs `btv.err_write` /
    // `btv.err_writeln` (and the `nvim_err_write*` aliases) so an error message is
    // routed through the core's `echo_err` and painted red, rather than blending in
    // via `print`.
    let sh = shared.clone();
    let echo_err = lua.create_function(move |_, msg: String| {
        sh.borrow_mut().output.push(OutputLine {
            text: msg,
            error: true,
        });
        Ok(())
    })?;
    btv.set("_echo_err", echo_err)?;
    // `btv._strwidth(s)` (exposed by the prelude as `btv.str.width`): the display
    // width of `s` in terminal cells — wide (CJK / emoji) graphemes count as two,
    // combining marks as zero — via the same `unicode-width` table the core
    // renderer measures with (`bemtvi_core::unicode::display_width`), so Lua layout
    // code and the rendered frame agree. Like that helper it does *not* expand
    // tabs; align/layout helpers feed it tab-free line content.
    btv.set(
        "_strwidth",
        lua.create_function(|_, s: String| Ok(UnicodeWidthStr::width(s.as_str())))?,
    )?;
    // `btv._displaywidth(s, col, tabstop)` (behind `btv.str.displaywidth`): the cells `s`
    // takes from screen column `col`, measured exactly as the window paints it — tabs on
    // `tabstop`, control characters as their `^X` substitution — through the core's own
    // `unicode::str_display_width`. A byte that isn't UTF-8 counts as one cell (the
    // U+FFFD it is read as), the prelude's documented treatment of malformed text.
    btv.set(
        "_displaywidth",
        lua.create_function(|_, (s, col, tabstop): (mlua::LuaString, usize, usize)| {
            let bytes = s.as_bytes();
            Ok(bemtvi_core::unicode::str_display_width(
                &String::from_utf8_lossy(&bytes),
                col,
                tabstop,
            ))
        })?,
    )?;
    // `btv._grapheme_floor(s, byte)` / `btv._grapheme_next(s, byte)` (behind
    // `btv.str.grapheme_floor` / `grapheme_next`): the core's grapheme-cluster
    // boundaries, the ones the cursor moves by, on 0-based byte offsets the prelude has
    // already clamped into `0..=#s`. A malformed sequence is a character of its own, so
    // the offsets stay `s`'s own bytes (a lossy conversion would shift them).
    btv.set(
        "_grapheme_floor",
        lua.create_function(|_, (s, byte): (mlua::LuaString, usize)| {
            Ok(bemtvi_core::unicode::floor_grapheme_bytes(
                &s.as_bytes(),
                byte,
            ))
        })?,
    )?;
    btv.set(
        "_grapheme_next",
        lua.create_function(|_, (s, byte): (mlua::LuaString, usize)| {
            Ok(bemtvi_core::unicode::next_grapheme_bytes(
                &s.as_bytes(),
                byte,
            ))
        })?,
    )?;
    // `btv._grapheme_count(s)` (behind `btv.str.chars(s, skipcc)`): the grapheme
    // clusters in `s`, a malformed sequence counting as one.
    btv.set(
        "_grapheme_count",
        lua.create_function(|_, s: mlua::LuaString| {
            Ok(bemtvi_core::unicode::grapheme_count_bytes(&s.as_bytes()))
        })?,
    )?;
    // `btv._replace_termcodes(s)` (exposed by the prelude as `btv.replace_termcodes` /
    // `vim.api.nvim_replace_termcodes`): translate vim key-notation into the
    // terminal-byte encoding neovim emits — Ctrl-chords (`<C-o>` → `\x0f`), the
    // named control keys (`<CR>`/`<Esc>`/`<Tab>`/`<BS>`), `<Space>`, and `<lt>` —
    // via the pure `bemtvi_core::input::replace_termcodes`. Keys with no ASCII byte
    // (arrows, function keys) stay as notation, which `parse_keys` still consumes,
    // so the result round-trips through `nvim_feedkeys`.
    btv.set(
        "_replace_termcodes",
        lua.create_function(|lua, s: String| {
            lua.create_string(bemtvi_core::input::replace_termcodes(&s))
        })?,
    )?;
    // `btv._keytrans(s)` (exposed by the prelude as `btv.keytrans` / `vim.fn.keytrans`):
    // the inverse of `_replace_termcodes` — decode the terminal-byte form back into
    // readable key notation (`\x0f` → `<C-o>`), via `parse_keys` + `key_to_notation`.
    btv.set(
        "_keytrans",
        lua.create_function(|lua, s: String| {
            let out: String = bemtvi_core::parse_keys(&s)
                .into_iter()
                .map(bemtvi_core::key_to_notation)
                .collect();
            lua.create_string(out)
        })?,
    )?;
    // `btv._markdown_render(src)` (exposed by the prelude as `btv.markdown.render`):
    // parse CommonMark+GFM `src` into stripped display lines + `@markup.*` highlight
    // ranges, via the pure `bemtvi_core::markdown` renderer (the same one the LSP doc
    // floats use). Returns `{ lines = {..}, highlights = { {line, col_start, col_end,
    // group}, .. }, fills = { {line, char, group}, .. }, code = { {first_line,
    // last_line, lang?}, .. } }` with 1-based lines and **char** columns (`col_end`
    // exclusive) so Lua layout code and callers index by column, not byte. `fills` are
    // whole-line rules (thematic breaks / table separators): repeat `char` across that
    // line. `code` are the fenced code blocks: `first_line`/`last_line` are 1-based
    // inclusive line bounds and `lang` the fence language (nil for a bare fence) — so a
    // caller can back the block (e.g. a `line_hl_group` region) or highlight its body.
    // Pure — no editor state.
    btv.set(
        "_markdown_render",
        lua.create_function(|lua, src: String| {
            rendered_table(lua, bemtvi_core::markdown::render(&src))
        })?,
    )?;
    // `btv._rst_render(src)` (exposed by the prelude as `btv.rst.render`): the same
    // transform for **reStructuredText**, through `bemtvi_core::rst` — the docstring
    // dialect a server sends as `plaintext`, LSP having no kind to name it with.
    // Identical output shape to `_markdown_render`, so a caller renders either format
    // with one piece of layout code. Pure — no editor state.
    btv.set(
        "_rst_render",
        lua.create_function(|lua, src: String| {
            rendered_table(lua, bemtvi_core::rst::render(&src))
        })?,
    )?;
    /// Convert a rendered markup document into the Lua table `btv.markdown.render` /
    /// `btv.rst.render` return: 1-based lines and **char** columns (`col_end`
    /// exclusive) so Lua layout code indexes by column, not byte.
    fn rendered_table(
        lua: &mlua::Lua,
        rendered: bemtvi_core::markdown::Rendered,
    ) -> mlua::Result<mlua::Table> {
        {
            let out = lua.create_table()?;
            let lines = lua.create_table()?;
            for (i, line) in rendered.lines.iter().enumerate() {
                lines.set(i + 1, line.as_str())?;
            }
            out.set("lines", lines)?;
            let highlights = lua.create_table()?;
            for (i, span) in rendered.spans.iter().enumerate() {
                let line = rendered
                    .lines
                    .get(span.line)
                    .map(String::as_str)
                    .unwrap_or("");
                let hl = lua.create_table()?;
                hl.set("line", span.line + 1)?;
                hl.set("col_start", byte_to_char(line, span.start) + 1)?;
                hl.set("col_end", byte_to_char(line, span.end) + 1)?;
                hl.set("group", span.group)?;
                highlights.set(i + 1, hl)?;
            }
            out.set("highlights", highlights)?;
            let fills = lua.create_table()?;
            for (i, fill) in rendered.fills.iter().enumerate() {
                let f = lua.create_table()?;
                f.set("line", fill.line + 1)?;
                f.set("char", fill.ch.to_string())?;
                f.set("group", fill.group)?;
                fills.set(i + 1, f)?;
            }
            out.set("fills", fills)?;
            let code = lua.create_table()?;
            for (i, block) in rendered.code.iter().enumerate() {
                let c = lua.create_table()?;
                // 1-based inclusive line bounds: first_line is 0-based, the block spans
                // `len` lines, so last_line = first_line0 + len.
                c.set("first_line", block.first_line + 1)?;
                c.set("last_line", block.first_line + block.len)?;
                if let Some(lang) = &block.lang {
                    c.set("lang", lang.as_str())?;
                }
                code.set(i + 1, c)?;
            }
            out.set("code", code)?;
            Ok(out)
        }
    }
    // `nvim_set_hl(ns, name, opts)`: capture the group definition for the server
    // to fold into the core registry, keyed by namespace. `ns == 0` is the global
    // table a colorscheme populates; a non-zero `ns` is kept in its own table so
    // it never clobbers the global definition. The full opts shape — colors, the
    // boolean attrs, and `link` — is read here so a colorscheme's hundreds of
    // calls all land.
    // INCOMPLETE: `nvim_win_set_hl_ns` (selecting a namespace per window at
    // render time) is not modelled yet, so a non-zero namespace is stored and
    // readable (`nvim_get_hl(ns, …)`) but the renderer always resolves against
    // the global table. Storing per-namespace is the prerequisite for that.
    // `btv.hl.define` (alias: `nvim_set_hl`): capture the group definition.
    let sh = shared.clone();
    let set_hl =
        lua.create_function(move |lua, (ns, name, opts): (i64, String, Option<Table>)| {
            let mut def = HlSet {
                ns: ns.max(0) as u32,
                name,
                ..Default::default()
            };
            if let Some(opts) = &opts {
                def.fg = color_field(opts, "fg")?;
                def.bg = color_field(opts, "bg")?;
                def.sp = color_field(opts, "sp")?;
                def.bold = flag_field(opts, "bold")?;
                def.italic = flag_field(opts, "italic")?;
                def.underline = flag_field(opts, "underline")?;
                def.undercurl = flag_field(opts, "undercurl")?;
                def.strikethrough = flag_field(opts, "strikethrough")?;
                def.reverse = flag_field(opts, "reverse")?;
                def.link = opts.get::<Option<String>>("link")?;
            }
            // Write through to the `btv._hl_defs` mirror *now*, so a same-turn
            // `btv.hl.get` / `hlexists` sees this group. The core fold only
            // refreshes the mirror between turns (gated on the registry
            // generation), so without this an `init.lua` doing
            // `colorscheme(...)` then `require('lualine').setup{}` in one chunk
            // reads a stale, empty `Normal` and errors. Mirrors the write-through
            // `btv.o` / `setreg` already do for the same reason.
            write_hl_mirror_row(lua, &def)?;
            sh.borrow_mut().sequenced.push(Sequenced::Highlight(def));
            Ok(())
        })?;
    // `btv.hl` is the canonical highlight namespace (alias: `nvim_set_hl`); the Lua
    // prelude adds `btv.hl.get` to this same table later.
    let btv_hl = lua.create_table()?;
    btv_hl.set("define", set_hl)?;
    btv.set("hl", btv_hl)?;
    vim.set("api", api)?;

    // `btv.dock`: bemtvi's permanent edge panels (VSCode-style side/bottom docks).
    // Each call queues a [`DockOp`] the server drains into the core after the
    // chunk — same "Lua queues, core mutates" flow as `vim.panel.*`. A dock holds
    // an ordinary editable window; `<C-w><C-w>` crosses focus between the main area
    // and the docks. `side` is `"left"`/`"right"`/`"top"`/`"bottom"`.
    let dock = lua.create_table()?;
    // `open{ side, size?, buf? }` — open (or resize/refocus) and focus the dock.
    // `size` is columns (left/right) or rows (top/bottom); `buf` is an existing
    // buffer handle to show (default: a fresh scratch buffer).
    let sh = shared.clone();
    dock.set(
        "open",
        lua.create_function(move |_, opts: mlua::Table| {
            let side: String = opts.get("side")?;
            let size: Option<u64> = opts.get("size")?;
            let buf: Option<u64> = opts.get("buf")?;
            sh.borrow_mut()
                .dock_ops
                .push(DockOp::Open { side, size, buf });
            Ok(())
        })?,
    )?;
    // `close`/`focus`, plus the `toggle`/`hide`/`show` trio that collapses a dock
    // from view while keeping its content parked (VSCode-style) — each a single
    // `DockOp` variant taking only the `side` string.
    macro_rules! dock_side_op {
        ($name:literal, $variant:ident) => {{
            let sh = shared.clone();
            dock.set(
                $name,
                lua.create_function(move |_, side: String| {
                    sh.borrow_mut().dock_ops.push(DockOp::$variant { side });
                    Ok(())
                })?,
            )?;
        }};
    }
    dock_side_op!("close", Close);
    dock_side_op!("focus", Focus);
    dock_side_op!("toggle", Toggle);
    dock_side_op!("hide", Hide);
    dock_side_op!("show", Show);
    // `btv._dock_set_opt(side, name, value)`: queue a [`DockOp::SetOption`] for the
    // dock scope. The prelude's `btv.dock.opt(side)` proxy (and the inline keys of
    // `btv.dock.open{...}`) call this after write-through to `btv._dock_opts`. A
    // number rides as `Number` (`showtabline`/`size`), a string as `String`
    // (`title`/`winhighlight`); the core validates the name. Other types are
    // ignored.
    let sh = shared.clone();
    dock.set(
        "_set_opt",
        lua.create_function(
            move |_, (side, name, value): (String, String, mlua::Value)| {
                if let Some(value) = value_to_option(&value)? {
                    sh.borrow_mut()
                        .dock_ops
                        .push(DockOp::SetOption { side, name, value });
                }
                Ok(())
            },
        )?,
    )?;
    btv.set("dock", dock)?;

    // `btv.open(path, { where })` — open a file/dir in the editing area, queuing a
    // [`LayerOp::Open`]. `where = "main"` crosses to the Main layer first (so an open
    // fired from a dock keymap lands in the main editor, not the sidebar); the
    // default opens in the current window like `:edit`.
    let sh = shared.clone();
    btv.set(
        "_open",
        lua.create_function(move |_, (path, opts): (String, Option<mlua::Table>)| {
            let where_main = match opts {
                Some(o) => o.get::<Option<String>>("where")?.as_deref() == Some("main"),
                None => false,
            };
            sh.borrow_mut()
                .layer_ops
                .push(LayerOp::Open { path, where_main });
            Ok(())
        })?,
    )?;
    // `btv.layer` — focus the main editor area or a dock by name, queuing a
    // [`LayerOp::Focus`]. `btv.layer.main()` is the shorthand for `focus("main")`.
    let layer = lua.create_table()?;
    let sh = shared.clone();
    layer.set(
        "focus",
        lua.create_function(move |_, target: String| {
            sh.borrow_mut().layer_ops.push(LayerOp::Focus { target });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    layer.set(
        "main",
        lua.create_function(move |_, ()| {
            sh.borrow_mut().layer_ops.push(LayerOp::Focus {
                target: "main".to_string(),
            });
            Ok(())
        })?,
    )?;
    btv.set("_layer", layer)?;

    // `btv.view` raw bridges — each queues a [`ViewOp`] the server drains into the
    // core's view registry. The handle object (`btv.view.create` returning a table
    // with `:set_lines` / `:mount` / `:on_select` / …) is authored in the prelude
    // over these primitives; the Lua-side state (per-line userdata, the `on_select`
    // callback) lives in that handle, so only these content / mount / lifecycle
    // signals cross the bridge. `id` is the Lua-allocated handle id.
    let view = lua.create_table()?;
    let sh = shared.clone();
    view.set(
        "_create",
        lua.create_function(
            move |_,
                  (id, name, filetype, namespace, persist): (
                u64,
                String,
                String,
                String,
                String,
            )| {
                sh.borrow_mut().view_ops.push(ViewOp::Create {
                    id,
                    name,
                    filetype,
                    namespace,
                    persist,
                });
                Ok(())
            },
        )?,
    )?;
    let sh = shared.clone();
    view.set(
        "_set_lines",
        lua.create_function(move |_, (id, lines): (u64, Vec<String>)| {
            sh.borrow_mut()
                .view_ops
                .push(ViewOp::SetLines { id, lines });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_set_cursor",
        lua.create_function(move |_, (id, line): (u64, u64)| {
            sh.borrow_mut()
                .view_ops
                .push(ViewOp::SetCursor { id, line });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_mount_here",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().view_ops.push(ViewOp::MountHere { id });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_mount_dock",
        lua.create_function(move |_, (id, side, size): (u64, String, Option<u64>)| {
            sh.borrow_mut()
                .view_ops
                .push(ViewOp::MountDock { id, side, size });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_mount_split",
        lua.create_function(move |_, (id, vertical, after): (u64, bool, Option<bool>)| {
            sh.borrow_mut().view_ops.push(ViewOp::MountSplit {
                id,
                vertical,
                after: after.unwrap_or(false),
            });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_mount_tab",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().view_ops.push(ViewOp::MountTab { id });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_mount_float",
        lua.create_function(move |_, (id, cfg): (u64, Table)| {
            let grab = cfg.get("grab")?;
            let FloatPlacement {
                relative,
                win,
                anchor,
                row,
                col,
                width,
                height,
                align,
                margin,
                zindex,
                focusable,
                border,
                title,
            } = read_float_placement(&cfg)?;
            sh.borrow_mut().view_ops.push(ViewOp::MountFloat {
                id,
                relative,
                win,
                anchor,
                row,
                col,
                width,
                height,
                align,
                margin,
                zindex,
                focusable,
                border,
                title,
                grab,
            });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_adopt",
        lua.create_function(move |_, (id, win): (u64, u64)| {
            sh.borrow_mut().view_ops.push(ViewOp::Adopt { id, win });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_unmount",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().view_ops.push(ViewOp::Unmount { id });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_focus",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().view_ops.push(ViewOp::Focus { id });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_destroy",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().view_ops.push(ViewOp::Destroy { id });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    view.set(
        "_collapse_orphans",
        lua.create_function(move |_, ()| {
            sh.borrow_mut().view_ops.push(ViewOp::CollapseUnclaimed);
            Ok(())
        })?,
    )?;
    btv.set("view", view)?;

    // `btv.terminal`: open a terminal job programmatically — the API twin of the
    // `:terminal` ex-command, same "Lua queues, core mutates" flow as `btv.dock`.
    // `open{ cmd?, cwd? }` queues a [`TerminalOpenReq`] the server drains into
    // `Editor::open_terminal` after the chunk. `cmd` is a string (whitespace-split
    // into argv, no shell — like `:terminal`) or a list (argv verbatim, so an
    // argument may contain spaces); omitted ⇒ the default shell. `cwd` defaults to
    // the editor's working directory.
    let terminal = lua.create_table()?;
    let sh = shared.clone();
    terminal.set(
        "open",
        lua.create_function(move |_, opts: Option<mlua::Table>| {
            let (argv, cwd) = match opts {
                None => (Vec::new(), None),
                Some(opts) => {
                    let cwd: Option<String> = opts.get("cwd")?;
                    let cmd: mlua::Value = opts.get("cmd")?;
                    let argv = match cmd {
                        mlua::Value::Nil => Vec::new(),
                        mlua::Value::String(s) => {
                            s.to_str()?.split_whitespace().map(str::to_string).collect()
                        }
                        mlua::Value::Table(t) => t
                            .sequence_values::<String>()
                            .collect::<mlua::Result<Vec<_>>>()?,
                        other => {
                            return Err(mlua::Error::runtime(format!(
                                "btv.terminal.open: `cmd` must be a string or a list, got {}",
                                other.type_name()
                            )))
                        }
                    };
                    (argv, cwd)
                }
            };
            sh.borrow_mut()
                .terminal_ops
                .push(TerminalOpenReq { argv, cwd });
            Ok(())
        })?,
    )?;
    btv.set("_terminal", terminal)?;

    // `btv.panel`: the transient, focus-locked bottom overlay over an ordinary
    // `nomodifiable` buffer (the successor to the retired bespoke panel). The surface is
    // deliberately tiny — `open{ name?, lines, filetype?, height? }` and `close()` —
    // because all interaction rides ordinary buffer mechanisms: motions navigate, and
    // selection / dismissal are buffer-local maps a `FileType` autocmd installs (the
    // `:ls` / `qf` model). `name` (default `[Panel]`) makes the panel unique — re-opening
    // the same name replaces its content, and it shows under `:lspanels`. `filetype`
    // defaults to `btvpanel` (whose ftplugin maps `q`/`<Esc>` to close); a plugin passing
    // its own filetype wires its own keys. Same "Lua queues, core mutates" flow as
    // `btv.view` / `btv.terminal`.
    let panel = lua.create_table()?;
    let sh = shared.clone();
    panel.set(
        "open",
        lua.create_function(move |_, opts: mlua::Table| {
            let lines: Vec<String> = match opts.get::<mlua::Value>("lines")? {
                mlua::Value::Table(t) => {
                    t.sequence_values::<String>().collect::<mlua::Result<_>>()?
                }
                mlua::Value::Nil => {
                    return Err(mlua::Error::runtime(
                        "btv.panel.open: `lines` (a list of strings) is required",
                    ))
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "btv.panel.open: `lines` must be a list of strings, got {}",
                        other.type_name()
                    )))
                }
            };
            let name: Option<String> = opts.get("name")?;
            let filetype: Option<String> = opts.get("filetype")?;
            let height: Option<String> = opts.get("height")?;
            let margin = read_margin(&opts)?;
            sh.borrow_mut().panel_ops.push(PanelOp::Open {
                name,
                lines,
                filetype,
                height,
                margin,
            });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    panel.set(
        "close",
        lua.create_function(move |_, ()| {
            sh.borrow_mut().panel_ops.push(PanelOp::Close);
            Ok(())
        })?,
    )?;
    btv.set("panel", panel)?;

    // ----- the async runtime bridge (the "event loop") -----------------------
    // Lua queues a [`LoopOp`] carrying a callback id; the server drains it in
    // `apply_lua_effects` and either services it directly (`Schedule`) or forwards
    // it to the background event-loop actor (timers, processes). Same "Lua queues,
    // the server drives" flow as `vim.cmd` / panel / lsp ops — the callback itself
    // stays in the Lua registry (`btv._cb_fns[id]`) and runs on the server thread.

    // `btv._schedule(id)`: defer callback `id` to the end of the current
    // convergence (the strict, non-nested `vim.schedule`).
    let sh = shared.clone();
    btv.set(
        "_schedule",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().loop_ops.push(LoopOp::Schedule { id });
            Ok(())
        })?,
    )?;
    // `btv._au_gate_done(id)`: signal that an awaited autocmd gate (`BufWritePre`) has
    // had all its handler promises settle, so the server can run the deferred write it
    // parked under `id` (`btv._fire_gated`'s `all_settled` continuation calls this).
    let sh = shared.clone();
    btv.set(
        "_au_gate_done",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().loop_ops.push(LoopOp::AuGateDone { id });
            Ok(())
        })?,
    )?;
    // `btv._timer_start(id, delay_ms, repeat_ms)`: arm a timer firing callback
    // `id` after `delay_ms`, then every `repeat_ms` (`0` ⇒ one-shot).
    let sh = shared.clone();
    btv.set(
        "_timer_start",
        lua.create_function(move |_, (id, delay_ms, repeat_ms): (u64, u64, u64)| {
            sh.borrow_mut().loop_ops.push(LoopOp::TimerStart {
                id,
                delay_ms,
                repeat_ms,
            });
            Ok(())
        })?,
    )?;
    // `btv._timer_stop(id)`: cancel the timer armed under `id`.
    let sh = shared.clone();
    btv.set(
        "_timer_stop",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().loop_ops.push(LoopOp::TimerStop { id });
            Ok(())
        })?,
    )?;
    // `btv._system_async(id, cmd, cwd, env, stdin)`: spawn `cmd` (an argv list) in
    // the event-loop actor and run callback `id` with `{ code, stdout, stderr }`
    // when it exits — the transport under the one-shot `btv.run`. Returns the
    // child's OS pid immediately (the actor sends it back over a oneshot the
    // bridge blocks on *briefly* — only until the spawn itself completes, not the
    // run), so the prelude's pid registry holds a real pid while the wait stays
    // async. A spawn failure surfaces as a `nil` pid (the `on_exit` still fires
    // later with `code = -1`).
    let sh = shared.clone();
    btv.set(
        "_system_async",
        lua.create_function(
            move |_,
                  (id, cmd, cwd, env, stdin): (
                u64,
                Vec<String>,
                Option<String>,
                Option<Table>,
                Option<mlua::LuaString>,
            )| {
                let env = env_pairs(env)?;
                let stdin = stdin.map(|s| s.as_bytes().to_vec()).unwrap_or_default();
                sh.borrow_mut().loop_ops.push(LoopOp::Spawn {
                    id,
                    cmd,
                    cwd,
                    env,
                    stdin,
                    stream: false,
                    local: false,
                });
                Ok(())
            },
        )?,
    )?;
    // `btv._local_system_async(id, cmd, cwd, env, stdin)` — the LOCAL-always twin of
    // `btv._system_async`: the child runs on the local host even when the session's
    // processes route to a daemon. Backs the `btv.plugins` manager's git (clone / pull):
    // plugins are downloaded to the local disk, where the local runtimepath loads them.
    let sh = shared.clone();
    btv.set(
        "_local_system_async",
        lua.create_function(
            move |_,
                  (id, cmd, cwd, env, stdin): (
                u64,
                Vec<String>,
                Option<String>,
                Option<Table>,
                Option<mlua::LuaString>,
            )| {
                let env = env_pairs(env)?;
                let stdin = stdin.map(|s| s.as_bytes().to_vec()).unwrap_or_default();
                sh.borrow_mut().loop_ops.push(LoopOp::Spawn {
                    id,
                    cmd,
                    cwd,
                    env,
                    stdin,
                    stream: false,
                    local: true,
                });
                Ok(())
            },
        )?,
    )?;
    // `btv._spawn_stream(id, cmd, cwd, env)`: spawn `cmd` (argv list) in the
    // event-loop actor and **stream** its stdout — each newline-delimited batch
    // fires the persistent stdout callback `btv._run_stdout(id, lines)`, and the
    // exit fires the one-shot `btv._run_cb(id, false, {code,stdout="",stderr})`.
    // Backs `btv.run_stream`'s streamed stdout/`on_exit` (the picker's streaming sources).
    // No stdin (a search/list job feeds none).
    let sh = shared.clone();
    btv.set(
        "_spawn_stream",
        lua.create_function(
            move |_, (id, cmd, cwd, env): (u64, Vec<String>, Option<String>, Option<Table>)| {
                let env = env_pairs(env)?;
                sh.borrow_mut().loop_ops.push(LoopOp::Spawn {
                    id,
                    cmd,
                    cwd,
                    env,
                    stdin: Vec::new(),
                    stream: true,
                    local: false,
                });
                Ok(())
            },
        )?,
    )?;
    // `btv._system_kill(id, signal)`: terminate the async child running under
    // `id`. `signal` mirrors neovim's `handle:kill(signal)` shape. Only 9
    // (SIGKILL) is accepted, because the actor terminates the child
    // unconditionally (see [`LoopOp::Kill`]) — 9 is the honest name for that
    // behavior, and the pre-strict surface hard-killed on it too, so an
    // external caller's `kill(9)` keeps working. Any other named signal fails
    // loud rather than silently hard-killing a child the caller wanted to
    // terminate gracefully (the Lua surface passes no signal today; this guard
    // is for the caller that will). Signal 0 — the POSIX existence probe — is
    // refused too: `btv._system_kill` has no reply channel, so a probe could
    // only no-op silently; probe liveness through the process's exit event
    // instead.
    let sh = shared.clone();
    btv.set(
        "_system_kill",
        lua.create_function(move |_, (id, signal): (u64, Option<i32>)| {
            if let Some(sig) = signal {
                if sig != 9 {
                    return Err(mlua::Error::RuntimeError(format!(
                        "btv._system_kill: signal {sig} is not supported — only SIGKILL (9) \
                         is; signal 0 (an existence probe) has no reply channel here, \
                         watch the process's exit event instead"
                    )));
                }
            }
            sh.borrow_mut().loop_ops.push(LoopOp::Kill { id });
            Ok(())
        })?,
    )?;
    // `btv._proc_open(id, cmd, cwd, env)`: spawn `cmd` (argv list) as a **duplex**
    // child in the event-loop actor — stdin stays open for `btv._proc_write`, and
    // stdout/stderr stream back as raw byte chunks via `btv._proc_recv(id, data,
    // is_stderr)` until the exit fires `btv._proc_exit(id, code)`. Backs
    // `btv.process.open` (the DAP / framed-protocol transport). Kill with
    // `btv._proc_kill` (the shared `LoopOp::Kill`).
    let sh = shared.clone();
    btv.set(
        "_proc_open",
        lua.create_function(
            move |_, (id, cmd, cwd, env): (u64, Vec<String>, Option<String>, Option<Table>)| {
                let env = env_pairs(env)?;
                sh.borrow_mut()
                    .loop_ops
                    .push(LoopOp::ProcOpen { id, cmd, cwd, env });
                Ok(())
            },
        )?,
    )?;
    // `btv._proc_write(id, data)`: feed `data` (a binary-safe Lua string) to the
    // running duplex child's stdin. A no-op if it already exited.
    let sh = shared.clone();
    btv.set(
        "_proc_write",
        lua.create_function(move |_, (id, data): (u64, mlua::LuaString)| {
            let data = data.as_bytes().to_vec();
            sh.borrow_mut()
                .loop_ops
                .push(LoopOp::ProcWrite { id, data });
            Ok(())
        })?,
    )?;
    // `btv._proc_kill(id)`: terminate the duplex child under `id`. A dedicated op (not
    // the one-shot `LoopOp::Kill`) so a wasm session routes it to the `dproc_*` leg.
    let sh = shared.clone();
    btv.set(
        "_proc_kill",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().loop_ops.push(LoopOp::ProcClose { id });
            Ok(())
        })?,
    )?;
    // `btv._sock_connect(id, host, port)`: open a TCP client connection in the actor;
    // on success `btv._sock_connected(id)` fires, then incoming bytes stream back via
    // `btv._sock_data(id, data)` until `btv._sock_closed(id, err)`. Backs
    // `btv.socket.connect` (a DAP `type="server"` adapter transport).
    let sh = shared.clone();
    btv.set(
        "_sock_connect",
        lua.create_function(move |_, (id, host, port): (u64, String, u16)| {
            sh.borrow_mut()
                .loop_ops
                .push(LoopOp::SockConnect { id, host, port });
            Ok(())
        })?,
    )?;
    // `btv._sock_write(id, data)`: send `data` (a binary-safe Lua string) over the
    // connection. A no-op once it closed.
    let sh = shared.clone();
    btv.set(
        "_sock_write",
        lua.create_function(move |_, (id, data): (u64, mlua::LuaString)| {
            let data = data.as_bytes().to_vec();
            sh.borrow_mut()
                .loop_ops
                .push(LoopOp::SockWrite { id, data });
            Ok(())
        })?,
    )?;
    // `btv._sock_close(id)`: shut the connection under `id`.
    let sh = shared.clone();
    btv.set(
        "_sock_close",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().loop_ops.push(LoopOp::SockClose { id });
            Ok(())
        })?,
    )?;

    // `vim.fn`: the Vimscript builtins the load path calls. Only the ones that
    // need real filesystem / environment access are Rust-backed; the rest of
    // `vim.*` is pure Lua in the prelude.
    let func = lua.create_table()?;
    func.set(
        "stdpath",
        lua.create_function(|_, what: String| {
            stdpath(&what).ok_or_else(|| {
                mlua::Error::runtime(format!(
                    "stdpath({what:?}): no such directory — no home, XDG base or platform \
                     default to put it under"
                ))
            })
        })?,
    )?;
    func.set(
        "has",
        lua.create_function(|_, feature: String| {
            // The neovim compat level the `vim.*` glue tracks: the version whose
            // API surface the colorscheme/config glue was written against. Raised
            // as the surface grows; `has('nvim-X.Y')` answers truthfully against
            // it, so future/bogus versions report absent instead of being claimed.
            let claimed: (u64, u64) = (0, 11);
            Ok(if let Some(ver) = feature.strip_prefix("nvim-") {
                // `nvim-X.Y[.Z]`: numeric compare against the claimed level.
                let mut parts = ver.split('.');
                let major = parts.next().and_then(|p| p.parse::<u64>().ok());
                let minor = parts.next().and_then(|p| p.parse::<u64>().ok());
                match (major, minor) {
                    (Some(mj), Some(mn)) => (mj, mn) <= claimed,
                    _ => false, // unparseable (`nvim-x`) — absent
                }
            } else {
                match feature.as_str() {
                    // Real platform features answer from the build target; anything
                    // else — the thousands of features bemtvi does not model — is
                    // absent (0), the honest answer for a feature it cannot back: a
                    // plugin gated on it takes the fallback path, not the one bemtvi
                    // would silently mis-serve.
                    "nvim" => true,
                    "unix" => cfg!(target_family = "unix"),
                    "mac" | "macunix" => cfg!(target_os = "macos"),
                    "linux" => cfg!(target_os = "linux"),
                    "win32" => cfg!(windows),
                    "win64" => cfg!(all(windows, target_pointer_width = "64")),
                    "gui_running" => false, // a TUI, like nvim
                    _ => false,
                }
            } as i64)
        })?,
    )?;
    vim.set("fn", func)?;

    lua.globals().set("btv", btv)?;
    lua.globals().set("vim", vim)?;

    // Capture `print` so output can be shown on the message line.
    let sh = shared.clone();
    lua.globals().set(
        "print",
        lua.create_function(move |lua, args: Variadic<mlua::Value>| {
            let parts: Vec<String> = args.iter().map(|v| stringify(lua, v)).collect();
            sh.borrow_mut().output.push(OutputLine {
                text: parts.join("\t"),
                error: false,
            });
            Ok(())
        })?,
    )?;

    Ok(())
}

/// The argument tuple of `btv._lsp_start`: the original five
/// (`name`, `cmd`, `root`, `filetype`, `bufnr`), the Phase-2 config payloads
/// (`init_options`, `settings`, `capabilities`, each a table or `nil`), the
/// config's `cmd_env` (a `{ NAME = "value" }` table, already stringified in Lua),
/// its `cmd_cwd` (the spawn directory, `nil` for the editor's own), and its routing
/// `priority` (`nil` ⇒ the default `0`).
type LspStartArgs = (
    String,
    Vec<String>,
    Option<String>,
    String,
    u64,
    Option<Table>,
    Option<Table>,
    Option<Table>,
    Option<Table>,
    Option<String>,
    Option<i64>,
);

/// The per-namespace byte budget for `btv.shada.plugin` storage (1 MiB). A plugin's
/// namespace is capped at this many bytes of `key + serialized-value`, so a single
/// plugin can't bloat the shared shada store and slow every launch's recency-merge.
/// Enforced fail-loud at write time (`btv._shada_plugin_set`).
const PLUGIN_SHADA_BUDGET: usize = 1024 * 1024;

/// Install the `vim.*` functions that need the host filesystem / environment /
/// runtimepath and feed the LSP framework (Phase 7a): `nvim_get_runtime_file`
/// (runtimepath `lsp/` discovery), `vim.fn.getcwd`, the `btv._read_file` /
/// `btv._readdir` filesystem primitives the pure-Lua `vim.fs` builds on, and
/// `btv._lsp_start` (the queue `vim.lsp.start` pushes onto). Separated from
/// [`install_vim`] because these capture the runtimepath, known only here.
pub(crate) fn install_runtime_api(
    lua: &Lua,
    shared: &Rc<RefCell<Shared>>,
    runtimepath: &Rc<RefCell<Vec<PathBuf>>>,
) -> mlua::Result<()> {
    let vim: Table = lua.globals().get("vim")?;
    let func: Table = vim.get("fn")?;
    let btv: Table = lua.globals().get("btv")?;

    // `btv.runtime_file(name, all)` (alias: `nvim_get_runtime_file`, set in the Lua
    // prelude): full paths of files matching `name` (a runtimepath-relative path,
    // the final component optionally globbed with `*`) across the runtimepath.
    // `all=false` returns the first match only. The `lsp/<server>.lua`
    // config-discovery primitive. Reads the LIVE runtimepath (cloned `Rc`) so a
    // plugin the package manager installed mid-session contributes its `lsp/` /
    // `queries/` / `colors/` immediately.
    let rtp = runtimepath.clone();
    let runtime_file = lua.create_function(move |lua, (name, all): (String, Option<bool>)| {
        let hits = get_runtime_file(&rtp.borrow(), &name, all.unwrap_or(false));
        lua.create_sequence_from(hits)
    })?;
    btv.set("_runtime_file", runtime_file)?;

    // `btv._add_rtp(dir)`: append `dir` to the live runtimepath and rebuild
    // `package.path` from it, so the directory's modules are `require`-able and its
    // `colors/` / `queries/` / `lsp/` resolve through `nvim_get_runtime_file` — all
    // without a restart. The package manager (`btv.plugins`) calls this the instant a
    // plugin is on disk, before it sources the plugin's `plugin/` scripts or runs its
    // `config`. The rebuild keeps runtimepath order, so a plugin's `lua/` lands AFTER
    // the config dir (which is first) — a plugin can never shadow the user's own
    // `require("plugins")` / config module. Idempotent: a dir already on the path is a
    // no-op (no duplicate `package.path` entries).
    let rtp_add = runtimepath.clone();
    btv.set(
        "_add_rtp",
        lua.create_function(move |lua, dir: String| {
            let path = PathBuf::from(&dir);
            let mut paths = rtp_add.borrow_mut();
            if paths.contains(&path) {
                return Ok(false);
            }
            paths.push(path);
            crate::host::seed_package_path(lua, &paths)?;
            Ok(true)
        })?,
    )?;

    // `btv._runtime_paths()`: the live runtimepath as a list of absolute directory
    // strings (longest-prefix order is the caller's job). Backs `btv.shada.plugin`'s
    // namespace attribution — it maps the calling chunk's source file to the rtp
    // entry (plugin root) that contains it. Reads the same live `Rc` `_add_rtp`
    // mutates, so a mid-session-installed plugin is attributable immediately.
    let rtp_list = runtimepath.clone();
    btv.set(
        "_runtime_paths",
        lua.create_function(move |lua, ()| {
            let paths: Vec<String> = rtp_list
                .borrow()
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            lua.create_sequence_from(paths)
        })?,
    )?;

    // `vim.fn.getcwd()`: the editor's effective working directory (the root fallback
    // and the base for relative->absolute path math in `vim.fs`/`fnamemodify`). The
    // server keeps `btv._cwd` equal to the effective dir on every change; read that when
    // set so a daemon session reports the *daemon's* cwd (which need not exist on the
    // local disk), falling back to the local process cwd before the first publish / for
    // a bare session. See `docs/plans/2026-06-23-remote-cwd.md`.
    func.set(
        "getcwd",
        lua.create_function(|lua, ()| {
            if let Ok(btv) = lua.globals().get::<mlua::Table>("btv") {
                if let Ok(Some(cwd)) = btv.get::<Option<String>>("_cwd") {
                    if !cwd.is_empty() {
                        return Ok(cwd);
                    }
                }
            }
            // The `btv._cwd` mirror is set by the server before any Lua runs; this
            // fallback only serves the tiny window before it. A real failure is loud,
            // never a silent "" — an empty cwd corrupts every relative-path consumer.
            Ok(std::env::current_dir()
                .map_err(|e| mlua::Error::RuntimeError(format!("getcwd: {e}")))?
                .to_string_lossy()
                .into_owned())
        })?,
    )?;

    // ----- btv.shada: per-launch shada namespace + session capture (public API) -----
    //
    // A PUBLIC surface any plugin can build on (the bundled workspace plugin is just one
    // consumer). bemtvi itself never chooses a namespace or reads a project file; a
    // launcher passes `--shada-namespace <id>` and these expose / drive the result.
    let shada_tbl = lua.create_table()?;

    // `btv.shada.namespace()` -> the shada namespace this launch is scoped to (the
    // `--shada-namespace` value, or a `--workspace`-derived token), isolating its marks /
    // registers / session under `ns/<id>/`, or `nil` for the global store. READ-ONLY:
    // seeded by the server from the binary before any Lua runs, so it reports the namespace
    // THIS process was launched with (which a project file read from Lua can't, since the
    // store is fixed first). For a *daemon* session it is the namespace derived from the
    // daemon's cwd. A plugin compares it against its own config to detect a mismatch.
    {
        let sh = shared.clone();
        shada_tbl.set(
            "namespace",
            lua.create_function(move |_, ()| Ok(sh.borrow().shada_namespace.clone()))?,
        )?;
    }

    // `btv.shada.save_layout(enable)` -> opt this session into CAPTURING the window/tab
    // layout (the exact split tree, open files, cursors, docks) into the shada,
    // persisted on exit and restored when the editor is launched with
    // `--restore-session`. Default OFF — a plugin turns it on once it knows the launch is
    // the namespace it wanted. Only meaningful with a namespace (the global store never
    // persists layout). How split / dock sizes are stored (proportional vs absolute) is
    // governed by the native `btv.o.relativesplits` / `btv.o.relativedocks` options,
    // read off the editor at capture — so any wrapper that opts in honors them.
    {
        let sh = shared.clone();
        shada_tbl.set(
            "save_layout",
            lua.create_function(move |_, enable: bool| {
                sh.borrow_mut().session_save_layout = enable;
                Ok(())
            })?,
        )?;
    }
    btv.set("shada", shada_tbl)?;

    // ----- btv.workspace: the active `--workspace` directory session (public API) -----
    //
    // When the binary is launched with `--workspace [dir]` it seeds the absolute workspace
    // root (and derives the shada namespace from it); these read it back so a plugin can
    // tell it is running inside a workspace and where the root is. READ-ONLY, like
    // `btv.shada.namespace()` — bemtvi chooses the workspace from the command line, not from
    // Lua. For a *daemon* session the root is the daemon's directory (the workspace lives on
    // the remote machine). `nil`/`false` outside a `--workspace` launch.
    let workspace_tbl = lua.create_table()?;

    // `btv.workspace.dir()` -> the absolute workspace root, or `nil` outside a workspace.
    {
        let sh = shared.clone();
        workspace_tbl.set(
            "dir",
            lua.create_function(move |_, ()| Ok(sh.borrow().workspace_dir.clone()))?,
        )?;
    }

    // `btv.workspace.active()` -> whether this launch is a `--workspace` directory session.
    {
        let sh = shared.clone();
        workspace_tbl.set(
            "active",
            lua.create_function(move |_, ()| Ok(sh.borrow().workspace_dir.is_some()))?,
        )?;
    }
    btv.set("_workspace", workspace_tbl)?;

    // ----- btv.shada.plugin: opt-in, isolated per-plugin shada storage -------------
    //
    // The native half of the `btv.shada.plugin()` handle (the ergonomic method wrapper
    // and the namespace *attribution* live in `prelude/stdlib.lua`). A plugin's data
    // lives in its own `namespace -> (key -> value)` slice of `Shared::plugin_shada`,
    // keyed apart from the core registers / marks / history — so a plugin can reach
    // only its own namespace, never the editor's own shada state. The namespace is
    // *assigned* from where the calling code lives (its runtimepath / plugin dir), not
    // chosen by the plugin, so one plugin can't claim another's slice. Values are
    // stored as JSON (the same `lua_to_json` codec `btv.json.encode` uses), so `set`
    // accepts any JSON-able Lua value and `get` hands a fresh copy back. The server
    // seeds this map at shada load and harvests it at flush, so the data rides the
    // ordinary shada cadence.

    // `btv._shada_plugin_set(ns, key, value)`: JSON-encode `value` and store it under
    // `(ns, key)`. Overwrites any existing value for the key. Enforces a per-namespace
    // byte budget ([`PLUGIN_SHADA_BUDGET`]) so a runaway plugin can't bloat the shada
    // store and slow every launch's recency-merge: a write that would push the
    // namespace's serialized size over the cap fails LOUD (no silent truncation, and
    // the prior value is left intact). A write that *shrinks* an already-over-budget
    // namespace is allowed, so a plugin can always recover by deleting/replacing.
    {
        let sh = shared.clone();
        btv.set(
            "_shada_plugin_set",
            lua.create_function(move |_, (ns, key, value): (String, String, mlua::Value)| {
                let json = lua_to_json(&value)?;
                let encoded = serde_json::to_string(&json).map_err(mlua::Error::external)?;
                let mut shared = sh.borrow_mut();
                let map = shared.plugin_shada.entry(ns.clone()).or_default();
                // The namespace's current footprint (key + serialized-value bytes per
                // entry) and what it becomes once this key takes `encoded`.
                let total: usize = map.iter().map(|(k, v)| k.len() + v.len()).sum();
                let old = map.get(&key).map_or(0, |v| key.len() + v.len());
                let new_total = total - old + key.len() + encoded.len();
                // Block only a write that crosses the cap *upward*; a shrink is always
                // fine (lets a plugin recover from a legacy/merge-bloated namespace).
                if new_total > PLUGIN_SHADA_BUDGET && new_total > total {
                    return Err(mlua::Error::RuntimeError(format!(
                        "btv.shada.plugin: namespace '{ns}' would exceed its {} MiB shada \
                         budget (key '{key}' brings it to {new_total} > {PLUGIN_SHADA_BUDGET} bytes)",
                        PLUGIN_SHADA_BUDGET / (1024 * 1024),
                    )));
                }
                map.insert(key, encoded);
                Ok(())
            })?,
        )?;
    }

    // `btv._shada_plugin_get(ns, key)` -> the decoded value, or nil when unset.
    {
        let sh = shared.clone();
        btv.set(
            "_shada_plugin_get",
            lua.create_function(move |lua, (ns, key): (String, String)| {
                let encoded = sh
                    .borrow()
                    .plugin_shada
                    .get(&ns)
                    .and_then(|m| m.get(&key))
                    .cloned();
                match encoded {
                    Some(s) => {
                        let value: serde_json::Value =
                            serde_json::from_str(&s).map_err(mlua::Error::external)?;
                        json_to_lua(lua, &value)
                    }
                    None => Ok(mlua::Value::Nil),
                }
            })?,
        )?;
    }

    // `btv._shada_plugin_delete(ns, key)`: drop one key from the namespace.
    {
        let sh = shared.clone();
        btv.set(
            "_shada_plugin_delete",
            lua.create_function(move |_, (ns, key): (String, String)| {
                if let Some(m) = sh.borrow_mut().plugin_shada.get_mut(&ns) {
                    m.remove(&key);
                }
                Ok(())
            })?,
        )?;
    }

    // `btv._shada_plugin_keys(ns)` -> the namespace's keys, sorted (the `BTreeMap`
    // iterates in order).
    {
        let sh = shared.clone();
        btv.set(
            "_shada_plugin_keys",
            lua.create_function(move |lua, ns: String| {
                let keys: Vec<String> = sh
                    .borrow()
                    .plugin_shada
                    .get(&ns)
                    .map(|m| m.keys().cloned().collect())
                    .unwrap_or_default();
                lua.create_sequence_from(keys)
            })?,
        )?;
    }

    // `btv._shada_plugin_clear(ns)`: drop every key in the namespace.
    {
        let sh = shared.clone();
        btv.set(
            "_shada_plugin_clear",
            lua.create_function(move |_, ns: String| {
                sh.borrow_mut().plugin_shada.remove(&ns);
                Ok(())
            })?,
        )?;
    }

    // `btv._shada_plugin_namespaces()` -> every stored namespace, sorted (the
    // `BTreeMap` iterates in order). The audit primitive behind `btv.shada.namespaces`:
    // after a shada load the map holds *all* persisted namespaces (every plugin's,
    // not just this session's openers), so a user / the package manager can see and
    // prune what's stored. An empty namespace (cleared but not yet flushed away) is
    // omitted, so the list reflects live content.
    {
        let sh = shared.clone();
        btv.set(
            "_shada_plugin_namespaces",
            lua.create_function(move |lua, ()| {
                let names: Vec<String> = sh
                    .borrow()
                    .plugin_shada
                    .iter()
                    .filter(|(_, kv)| !kv.is_empty())
                    .map(|(ns, _)| ns.clone())
                    .collect();
                lua.create_sequence_from(names)
            })?,
        )?;
    }

    // `btv._file_assoc(action, arg?)`: the registry half of `btv.file_associations`
    // (`prelude/fileassoc.lua`). `"register"` / `"unregister"` start a pass writing /
    // removing the keys under `HKCU\<arg>` (default `Software\Classes`) on a thread of
    // its own, and return its job id at once; `"poll"` with that id returns `nil` while
    // the pass runs, then (once) `{ exe, extensions, failed = { … } }`, or `{ error }`
    // when it couldn't run at all — off Windows, naming why. `"exe"` returns the running
    // program's path.
    {
        let jobs: std::sync::Arc<
            std::sync::Mutex<(u64, std::collections::HashMap<u64, crate::fileassoc::Job>)>,
        > = Default::default();
        btv.set(
            "_file_assoc",
            lua.create_function(move |lua, (action, arg): (String, mlua::Value)| {
                let mut jobs = jobs.lock().unwrap_or_else(|e| e.into_inner());
                match action.as_str() {
                    "register" | "unregister" => {
                        let classes = match arg {
                            mlua::Value::Nil => crate::fileassoc::DEFAULT_CLASSES.to_string(),
                            mlua::Value::String(s) => s.to_str()?.to_string(),
                            other => {
                                return Err(mlua::Error::RuntimeError(format!(
                                    "btv._file_assoc: classes must be a string, got {}",
                                    other.type_name()
                                )))
                            }
                        };
                        let job = crate::fileassoc::start(action == "register", classes);
                        jobs.0 += 1;
                        let id = jobs.0;
                        jobs.1.insert(id, job);
                        Ok(mlua::Value::Integer(id as i64))
                    }
                    "poll" => {
                        let id = match arg {
                            mlua::Value::Integer(n) if n > 0 => n as u64,
                            other => {
                                return Err(mlua::Error::RuntimeError(format!(
                                    "btv._file_assoc: poll wants a job id, got {other:?}"
                                )))
                            }
                        };
                        let outcome = match jobs.1.get(&id) {
                            Some(job) => job.poll(),
                            None => {
                                return Err(mlua::Error::RuntimeError(format!(
                                    "btv._file_assoc: no file-association job {id}"
                                )))
                            }
                        };
                        let Some(outcome) = outcome else {
                            return Ok(mlua::Value::Nil);
                        };
                        jobs.1.remove(&id);
                        let t = lua.create_table()?;
                        match outcome {
                            Ok(report) => {
                                t.set("exe", report.exe)?;
                                t.set("extensions", report.extensions)?;
                                t.set("failed", lua.create_sequence_from(report.failed)?)?;
                            }
                            Err(e) => t.set("error", e)?,
                        }
                        Ok(mlua::Value::Table(t))
                    }
                    "exe" => {
                        let exe =
                            crate::fileassoc::current_exe().map_err(mlua::Error::RuntimeError)?;
                        Ok(mlua::Value::String(
                            lua.create_string(exe.to_string_lossy().as_bytes())?,
                        ))
                    }
                    other => Err(mlua::Error::RuntimeError(format!(
                        "btv._file_assoc: unknown action {other:?}"
                    ))),
                }
            })?,
        )?;
    }

    // `btv._uuid()` -> a random v4 UUID in canonical `8-4-4-4-12` hex. The private
    // bridge; the documented public `btv.uuid` is its one-line wrapper in
    // `prelude/btv.lua` (so the book's generator, which only scans the prelude, picks
    // it up). The workspace plugin mints session namespaces with it.
    btv.set(
        "_uuid",
        lua.create_function(|_, ()| {
            let mut b = [0u8; 16];
            // `getrandom::Error` only implements `std::error::Error` with getrandom's
            // `std` feature (dropped in the wasm-eligible no-default-features build), so
            // format via its always-present `Display` rather than `Error::external`.
            getrandom::fill(&mut b)
                .map_err(|e| mlua::Error::RuntimeError(format!("btv.uuid: {e}")))?;
            b[6] = (b[6] & 0x0f) | 0x40; // version 4
            b[8] = (b[8] & 0x3f) | 0x80; // variant 1 (RFC 4122)
            Ok(format!(
                "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-\
                 {:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                b[0],
                b[1],
                b[2],
                b[3],
                b[4],
                b[5],
                b[6],
                b[7],
                b[8],
                b[9],
                b[10],
                b[11],
                b[12],
                b[13],
                b[14],
                b[15]
            ))
        })?,
    )?;

    // The `btv.hash.*` primitives. The public, documented surface (`btv.hash.sha256`,
    // `btv.hash.new`, …) is the thin Lua wrapper in `prelude/hash.lua`; these are the
    // private Rust bridges it calls. Both `_hash` (one-shot) and `_hash_new`
    // (incremental) go through `crate::luafs::new_digest`, the same constructor the
    // streaming `btv.hash.file` fs op uses — so an algorithm name means one thing, and a
    // string, a file, and a stream of the same bytes all produce an identical digest.
    // Pure-Rust RustCrypto hashers, available on every build (native + wasm).
    //
    // `btv._hash(algo, data)` -> the lowercase-hex digest of `data` (read as raw bytes,
    // so binary input is fine). An unknown `algo` errors.
    btv.set(
        "_hash",
        lua.create_function(|_, (algo, data): (String, mlua::LuaString)| {
            let mut hasher = crate::luafs::new_digest(&algo).ok_or_else(|| {
                mlua::Error::runtime(format!("btv.hash: unknown algorithm '{algo}'"))
            })?;
            hasher.update(&data.as_bytes());
            Ok(hasher.hex_digest())
        })?,
    )?;
    // `btv._hash_new(algo)` -> a fresh incremental hasher (a `LuaHasher` userdata) you
    // feed chunk by chunk. An unknown `algo` errors here, at construction.
    btv.set(
        "_hash_new",
        lua.create_function(|_, algo: String| {
            let inner = crate::luafs::new_digest(&algo).ok_or_else(|| {
                mlua::Error::runtime(format!("btv.hash.new: unknown algorithm '{algo}'"))
            })?;
            Ok(LuaHasher { inner })
        })?,
    )?;

    // `btv.argv()` -> the positional file arguments this process was launched with (a
    // list of strings; empty when none). A launcher / wrapper reads them to forward to a
    // relaunched editor. Carried through `BEMTVI_ARGV` (a JSON array of strings, so an
    // argument containing a newline stays one entry) so the binary stays the single
    // source of truth.
    btv.set(
        "_argv",
        lua.create_function(|lua, ()| {
            let encoded = std::env::var("BEMTVI_ARGV").unwrap_or_default();
            let items: Vec<String> = if encoded.is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(&encoded).map_err(|e| {
                    mlua::Error::runtime(format!(
                        "btv.argv: $BEMTVI_ARGV is not a JSON array of strings: {e}"
                    ))
                })?
            };
            lua.create_sequence_from(items)
        })?,
    )?;

    // `btv.now_ms()`: wall-clock milliseconds since the Unix epoch, as a Lua number
    // (a float, so it stays width-safe on the wasm `i32` integer build). A real
    // time read for timing / scheduling math — the plugin test runner stamps each
    // test's duration with it, since `os.clock` measures CPU time (≈0 across an
    // awaited tick) rather than wall time. Public: useful to any plugin author.
    btv.set(
        "_now_ms",
        lua.create_function(|_, ()| {
            Ok(std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64() * 1000.0)
                .unwrap_or(0.0))
        })?,
    )?;

    // `btv._read_file(path)`: the file's contents, or nil if unreadable. Backs the
    // pure-Lua loader that sources an `lsp/<name>.lua` config (via `loadstring`),
    // sidestepping any `loadfile` sandbox question.
    btv.set(
        "_read_file",
        lua.create_function(|_, path: String| Ok(std::fs::read_to_string(&path).ok()))?,
    )?;

    // ===== btv.fs (one-shot ops) ===========================================
    // The promise-always Lua filesystem surface (docs/plans/2026-06-16-btv-fs-api.md +
    // the off-tick plan). `btv._fs_op(job, cb_id)` queues the op OFF the editor tick:
    // it pushes a [`LoopOp::Fs`] carrying the typed [`FsJob`] and the promise's
    // callback id, and returns immediately (the promise the `btv.fs.*` wrapper built
    // is still pending). The event-loop actor runs the op on its blocking pool against
    // its `LuaFs` clone (native) — or the daemon `luafs` leg runs it (wasm, Phase 2) —
    // and the result returns inbound as a `CallbackArgs::FsResult`, which fires
    // `btv._run_cb(cb_id, false, err, value)` to settle the promise. `job` is a table
    // `{ op = "<name>", … }`; an unknown op or a missing field fails loud here at the
    // scripting boundary rather than queuing a malformed op.
    let sh = shared.clone();
    btv.set(
        "_fs_op",
        lua.create_function(move |_, (job, cb_id): (Table, u64)| {
            let fs_job = fs_job_from_table(&job)?;
            sh.borrow_mut().loop_ops.push(LoopOp::Fs {
                id: cb_id,
                job: fs_job,
                local: false,
            });
            Ok(())
        })?,
    )?;
    // `btv._local_fs_op(job, cb_id)` — the LOCAL-always twin of `btv._fs_op`: the op runs
    // against the local `LuaFs` even when the session's `btv.fs` routes to a daemon. Used
    // only by the `btv.plugins` manager (clone / discover / source): plugins load into the
    // local Lua VM via the local runtimepath, so their management must see the local disk,
    // never the remote's. See `docs/plans/2026-07-03-remote-aware-plugin-manager.md`.
    let sh = shared.clone();
    btv.set(
        "_local_fs_op",
        lua.create_function(move |_, (job, cb_id): (Table, u64)| {
            let fs_job = fs_job_from_table(&job)?;
            sh.borrow_mut().loop_ops.push(LoopOp::Fs {
                id: cb_id,
                job: fs_job,
                local: true,
            });
            Ok(())
        })?,
    )?;
    // ===== btv.git ========================================================
    // `btv._git_op(job, cb_id)` queues an `btv.git.*` op OFF the editor tick: it pushes a
    // [`LoopOp::Git`] carrying the typed [`GitJob`] and the promise's callback id, and
    // returns immediately (the `btv.git.*` wrapper's promise is still pending). The
    // event-loop actor runs the op on its blocking pool through `bemtvi_git::run_git_job`
    // (native) — or the daemon `git_op` leg runs it daemon-side (daemon / wasm; git runs
    // where the files are) — and the result returns inbound as a `CallbackArgs::GitResult`,
    // which fires `btv._run_cb(cb_id, false, err, value)` to settle the promise. An unknown
    // op or a missing field fails loud here at the scripting boundary.
    let sh = shared.clone();
    btv.set(
        "_git_op",
        lua.create_function(move |_, (job, cb_id): (Table, u64)| {
            let git_job = git_job_from_table(&job)?;
            let buf = job.get::<Option<u64>>("buf")?;
            sh.borrow_mut().loop_ops.push(LoopOp::Git {
                id: cb_id,
                job: git_job,
                local: false,
                buf,
            });
            Ok(())
        })?,
    )?;
    // `btv._local_git_op(job, cb_id)` — the LOCAL-always twin of `btv._git_op` (backs
    // `btv.git_local.*`): the op runs against the local git engine even when the session's
    // `btv.git` routes to a daemon. Used by the `btv.plugins` manager, whose repos live on
    // the local disk that its plugins load from — the git twin of `btv._local_fs_op`.
    let sh = shared.clone();
    btv.set(
        "_local_git_op",
        lua.create_function(move |_, (job, cb_id): (Table, u64)| {
            let git_job = git_job_from_table(&job)?;
            let buf = job.get::<Option<u64>>("buf")?;
            sh.borrow_mut().loop_ops.push(LoopOp::Git {
                id: cb_id,
                job: git_job,
                local: true,
                buf,
            });
            Ok(())
        })?,
    )?;
    // ===== btv.http (fetch) ================================================
    // `btv._http_fetch(cb_id, url, method, headers, body, timeout_ms)` queues an HTTP
    // round-trip OFF the editor tick: it pushes a [`LoopOp::Http`] carrying the typed
    // [`HttpRequest`] and the promise's callback id, and returns immediately (the promise
    // the `btv.http.fetch` wrapper built is still pending). The event-loop actor runs the
    // round-trip on its blocking pool with `ureq` (native) — or over the daemon `http_op`
    // leg (native-daemon / wasm) / the browser `fetch()` (serverless wasm) — and the
    // result returns inbound as a `CallbackArgs::HttpResult`, which fires
    // `btv._run_cb(cb_id, false, err, response)` to settle the promise. `headers` is a list
    // of `{ name, value }` pairs; `body` a (possibly empty) byte-string; `timeout_ms` an
    // optional number. Fetch semantics: a non-2xx status still RESOLVES (the wrapper reads
    // `response.ok`); only a transport failure rejects (`err = { message }`).
    let sh = shared.clone();
    btv.set(
        "_http_fetch",
        lua.create_function(
            move |_, (cb_id, url, method, headers, body, timeout_ms, redirect, max_redirects): HttpArgs| {
                sh.borrow_mut().loop_ops.push(LoopOp::Http {
                    id: cb_id,
                    request: build_http_request(
                        url,
                        method,
                        headers,
                        body.as_bytes().to_vec(),
                        timeout_ms,
                        redirect,
                        max_redirects,
                    ),
                    local: false,
                });
                Ok(())
            },
        )?,
    )?;
    // `btv._local_http_fetch(...)` — the LOCAL-always twin of `btv._http_fetch`: the request
    // runs on this machine's `ureq` (or the browser's own `fetch()`) even when the session's
    // `btv.http` routes to a daemon. The HTTP analogue of `btv._local_fs_op`; backs the public
    // `btv.http.fetch_local`.
    let sh = shared.clone();
    btv.set(
        "_local_http_fetch",
        lua.create_function(
            move |_, (cb_id, url, method, headers, body, timeout_ms, redirect, max_redirects): HttpArgs| {
                sh.borrow_mut().loop_ops.push(LoopOp::Http {
                    id: cb_id,
                    request: build_http_request(
                        url,
                        method,
                        headers,
                        body.as_bytes().to_vec(),
                        timeout_ms,
                        redirect,
                        max_redirects,
                    ),
                    local: true,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._http_mount(cb_id, name, timeout_ms)` — publish a plugin's subroute at
    // `/plugin/<name>/*` on the editor's ONE listener, binding it if this is the first
    // mount (nothing binds before that). Queues a `LoopOp::HttpMount` and returns
    // immediately; the bound origin comes back as a `CallbackArgs::HttpMountResult`, which
    // fires `btv._run_cb(cb_id, false, err, origin)` to settle the `btv.http.mount` promise.
    // Backs the public `btv.http.mount`. No address here — `'httphost'`/`'httpport'` live on
    // the editor, which this side cannot see; the effects layer reads them as it dispatches.
    let sh = shared.clone();
    btv.set(
        "_http_mount",
        lua.create_function(move |_, (cb_id, name, timeout_ms): (u64, String, u64)| {
            sh.borrow_mut().loop_ops.push(LoopOp::HttpMount {
                id: cb_id,
                name,
                timeout_ms,
            });
            Ok(())
        })?,
    )?;
    // `btv._http_respond(req_id, status, headers, body)` — answer the in-flight mount
    // request `req_id` (a `respond(res)` inside an `on_request`). `headers` is a list of
    // `{ name, value }` pairs; `body` a (possibly empty) byte-string. `req_id` is unique
    // across every mount, so no mount id rides along. Fire-and-forget: the Lua side has
    // already validated the reply and closed its slot, so anything the actor no longer
    // knows about was reported there.
    let sh = shared.clone();
    btv.set(
        "_http_respond",
        lua.create_function(
            move |_,
                  (req_id, status, headers, body): (
                u64,
                u16,
                Vec<Vec<String>>,
                mlua::LuaString,
            )| {
                sh.borrow_mut().loop_ops.push(LoopOp::HttpRespond {
                    req_id,
                    reply: HttpServerReply {
                        status,
                        headers: header_pairs(headers),
                        body: body.as_bytes().to_vec(),
                    },
                });
                Ok(())
            },
        )?,
    )?;
    // `btv._http_unmount(cb_id)` — retire the route mounted under `cb_id` (`mount:close()`).
    // The listener stays bound for the session; in-flight requests for this mount are
    // dropped (their clients get a 503).
    let sh = shared.clone();
    btv.set(
        "_http_unmount",
        lua.create_function(move |_, cb_id: u64| {
            sh.borrow_mut()
                .loop_ops
                .push(LoopOp::HttpUnmount { id: cb_id });
            Ok(())
        })?,
    )?;

    // `btv._url_encode_query(pairs)` -> the `application/x-www-form-urlencoded` string for
    // `pairs` (a list of `{ name, value }` two-string lists), built by the canonical
    // `form_urlencoded` crate (the `rust-url` serializer) — no bespoke encoder. Backs
    // `btv.http.encode_query` (query params / form bodies). The Lua side flattens a map /
    // list-values into `pairs`; the (risky) percent-encoding is the established lib's.
    btv.set(
        "_url_encode_query",
        lua.create_function(|_, pairs: Vec<Vec<String>>| {
            let mut ser = form_urlencoded::Serializer::new(String::new());
            for pair in &pairs {
                if let (Some(name), Some(value)) = (pair.first(), pair.get(1)) {
                    ser.append_pair(name, value);
                }
            }
            Ok(ser.finish())
        })?,
    )?;
    // `btv._url_encode_component(s)` -> `s` percent-encoded for a single URL component,
    // matching JavaScript's `encodeURIComponent`: every byte outside the RFC 3986
    // unreserved set (`A-Z a-z 0-9 - _ . ~`) becomes `%XX`. Uses the `percent-encoding`
    // crate (`rust-url`); backs `btv.http.encode_uri_component`.
    btv.set(
        "_url_encode_component",
        lua.create_function(|lua, s: mlua::LuaString| {
            // encodeURIComponent leaves the unreserved marks unencoded — start from
            // "encode everything non-alphanumeric" and carve those four back out.
            const COMPONENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
                .remove(b'-')
                .remove(b'_')
                .remove(b'.')
                .remove(b'~');
            let encoded = percent_encoding::percent_encode(&s.as_bytes(), COMPONENT).to_string();
            lua.create_string(&encoded)
        })?,
    )?;

    // `btv._fs_watch(id, path, recursive)` / `btv._fs_unwatch(id)`: arm / cancel a
    // native filesystem watch feeding the Lua watch stream `id`. Changes fire back
    // as `btv._run_fs_watch(id, ev, err)` (prelude/fs.lua) until stopped. Queued like
    // the other loop ops; the event-loop actor coalesces bursts (10 ms).
    let sh = shared.clone();
    btv.set(
        "_fs_watch",
        lua.create_function(
            move |_, (id, path, recursive): (u64, String, Option<bool>)| {
                sh.borrow_mut().loop_ops.push(LoopOp::FsWatch {
                    id,
                    path,
                    recursive: recursive.unwrap_or(false),
                });
                Ok(())
            },
        )?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_fs_unwatch",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().loop_ops.push(LoopOp::FsUnwatch { id });
            Ok(())
        })?,
    )?;

    // `btv._lsp_start(name, cmd, root, filetype, bufnr, init_options, settings,
    // capabilities, cmd_env, cmd_cwd, priority)`: queue an [`LspOp::Start`] for the server to
    // drain. The
    // Lua-facing `vim.lsp.start` wrapper (prelude) resolves the config and root,
    // then calls this. The trailing three are the config's `init_options` /
    // `settings` / `capabilities` tables (each `nil` when unset); they convert
    // through the same `lua_to_json` bridge `vim.json.encode` uses, so the server
    // forwards them at `initialize` exactly as the config wrote them (Phase 2).
    let sh = shared.clone();
    btv.set(
        "_lsp_start",
        lua.create_function(move |_, args: LspStartArgs| {
            let (
                name,
                cmd,
                root,
                filetype,
                bufnr,
                init_options,
                settings,
                capabilities,
                env,
                cmd_cwd,
                priority,
            ) = args;
            // `cmd_env` arrives already normalized to string values by the prelude, so
            // a non-string pair here is a caller reaching past `btv.lsp` — skip it
            // rather than spawn with a half-built environment.
            let env = env.map_or_else(
                || Ok(Vec::new()),
                |t| {
                    t.pairs::<String, String>()
                        .collect::<mlua::Result<Vec<_>>>()
                },
            )?;
            sh.borrow_mut().lsp_ops.push(LspOp::Start {
                name,
                cmd,
                root,
                cmd_cwd,
                filetype,
                bufnr,
                init_options: opt_table_to_json(init_options)?,
                settings: opt_table_to_json(settings)?,
                capabilities: opt_table_to_json(capabilities)?,
                env,
                priority,
            });
            Ok(())
        })?,
    )?;

    // `btv._lsp_stop(name, cb_id)`: queue an [`LspOp::Stop`] — shut every running
    // server with this config name down and detach it from its buffers, with no
    // respawn (backs `btv.lsp.stop` and `:LspStop`). The promise settles with the
    // number actually stopped.
    let sh = shared.clone();
    btv.set(
        "_lsp_stop",
        lua.create_function(move |_, (name, cb_id): (String, u64)| {
            sh.borrow_mut().lsp_ops.push(LspOp::Stop { name, cb_id });
            Ok(())
        })?,
    )?;

    // `btv._lsp_restart(name, init_options, settings, capabilities, priority)`: queue an
    // [`LspOp::Restart`] — respawn every running server with this config name, using
    // the config in force now, so it picks up a change made since it started (backs
    // `btv.lsp.restart`). `priority` refreshes the routing rank the same way.
    let sh = shared.clone();
    btv.set(
        "_lsp_restart",
        lua.create_function(
            move |_,
                  (name, init_options, settings, capabilities, priority): (
                String,
                Option<Table>,
                Option<Table>,
                Option<Table>,
                Option<i64>,
            )| {
                sh.borrow_mut().lsp_ops.push(LspOp::Restart {
                    name,
                    init_options: opt_table_to_json(init_options)?,
                    settings: opt_table_to_json(settings)?,
                    capabilities: opt_table_to_json(capabilities)?,
                    priority,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._feedkeys(keys, remap, insert[, typed])`: queue a [`FeedKeysOp`] for the
    // server to drain into its typeahead after the chunk. The Lua-facing
    // `nvim_feedkeys` (prelude) parses the mode flags into `remap`/`insert`.
    //
    // `typed` marks keys that stand in for what the USER pressed — only the
    // `btv.test` harness's `t:feed` sets it. Plugin typeahead leaves it false, so an
    // in-flight `<F2>` recording never captures what a plugin fed.
    let sh = shared.clone();
    btv.set(
        "_feedkeys",
        lua.create_function(
            move |_, (keys, remap, insert, typed): (String, bool, bool, Option<bool>)| {
                sh.borrow_mut().feedkeys.push(FeedKeysOp {
                    keys,
                    remap,
                    insert,
                    typed: typed.unwrap_or(false),
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._test_mouse(button, action, modifier, row, col)`: queue a mouse gesture for
    // the server to replay at the same seam a client's `btv_input_mouse` lands on.
    // Reachable only through the gated `btv.test` (`t:mouse`): a plugin has no business
    // synthesising the user's pointer, but a SPEC is the user — and without this every
    // mouse-driven feature was untestable. Outside plugin-test mode it raises rather
    // than silently queueing a gesture nobody asked for — see [`test_only`].
    let sh = shared.clone();
    btv.set(
        "_test_mouse",
        lua.create_function(
            move |_, (button, action, modifier, row, col): (String, String, String, usize, usize)| {
                test_only(&sh, "btv._test_mouse")?;
                sh.borrow_mut().test_mouse.push(MouseOp {
                    button,
                    action,
                    modifier,
                    row,
                    col,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._test_idle()`: queue the idle flush a client's `timeoutlen` timer sends,
    // so a spec can express "the user paused here" — which is the only way a
    // genuinely-ambiguous mapped prefix ever resolves. Gated behind `btv.test`.
    let sh = shared.clone();
    btv.set(
        "_test_idle",
        lua.create_function(move |_, ()| {
            test_only(&sh, "btv._test_idle")?;
            sh.borrow_mut().test_idle += 1;
            Ok(())
        })?,
    )?;

    // `btv._test_clear_scroll()`: forget the last mirrored scroll gesture, so the
    // next `t:scroll()` reports what THIS input started and not a previous one. The
    // gesture rides a single frame, and the settle after an input repaints without
    // it — hence the sticky mirror this resets. Gated behind `btv.test`.
    let sh = shared.clone();
    btv.set(
        "_test_clear_scroll",
        lua.create_function(move |_, ()| {
            test_only(&sh, "btv._test_clear_scroll")?;
            sh.borrow_mut().test_scroll_clear = true;
            Ok(())
        })?,
    )?;

    // `btv._test_clipboard_seed(text, linewise)`: queue a clipboard seed for the
    // server to write into the editor's clipboard provider (the plugin-test seam
    // behind `btv.test.clipboard.seed`). Reachable only via the gated `btv.test`.
    let sh = shared.clone();
    btv.set(
        "_test_clipboard_seed",
        lua.create_function(move |_, (text, linewise): (String, bool)| {
            sh.borrow_mut().clipboard_seeds.push((text, linewise));
            Ok(())
        })?,
    )?;

    // `btv._test_tempdir()`: create and return a fresh, unique temp directory — the
    // plugin-test seam behind `btv.test.tempdir()`, for a suite that exercises a
    // plugin's file I/O without colliding with other runs. Native (the test runner
    // is native); reachable only via the gated `btv.test`.
    btv.set(
        "_test_tempdir",
        lua.create_function(|_, ()| {
            use std::sync::atomic::{AtomicU64, Ordering};
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            // Nested under this process's `bemtvi-testrun-<pid>` root, the same
            // convention `bemtvi-test-harness` uses, so the directory is reclaimed
            // by that crate's stale-root sweep once this runner exits instead of
            // accumulating in the shared system temp dir run after run.
            let dir = std::env::temp_dir()
                .join(format!("bemtvi-testrun-{}", std::process::id()))
                .join(format!("tempdir-{n}"));
            std::fs::create_dir_all(&dir)
                .map_err(|e| mlua::Error::external(format!("btv.test.tempdir: {e}")))?;
            Ok(dir.to_string_lossy().into_owned())
        })?,
    )?;

    // The extmark funnels (`btv._extmark_set` / `_extmark_del` / `_extmark_clear`):
    // queue an [`ExtmarkOp`] for the server to apply to the target buffer's
    // `ExtmarkStore` after the chunk. The Lua-facing `nvim_buf_set_extmark` family
    // (prelude) has resolved `bufnr`, allocated the id, and updated its
    // `btv._extmarks` mirror (write-through); the server converts the 0-based
    // `(row, col)` positions to byte offsets against the live rope.
    // `(bufnr, ns, id, row, col, end_row, end_col, hl_group, priority, decoration,
    //   right_gravity, end_right_gravity)` — the positional payload the prelude's
    // `nvim_buf_set_extmark` forwards. `decoration` is the accepted-but-previously-
    // unrendered virtual-text table (`virt_text` / `virt_lines` / …), lowered here
    // into a [`VirtDecorData`]; the two trailing bools carry anchor gravity
    // (defaults `true` / `false`), so a plugin snippet engine can place a *growing*
    // tabstop range (see [`bemtvi_core::Extmark::right_gravity`]).
    type ExtmarkSetArgs = (
        u64,
        u32,
        u64,
        i64,
        i64,
        Option<i64>,
        Option<i64>,
        Option<String>,
        u32,
        Option<Table>,
        bool,
        bool,
    );
    let sh = shared.clone();
    btv.set(
        "_extmark_set",
        lua.create_function(
            move |_,
                  (
                bufnr,
                ns,
                id,
                row,
                col,
                end_row,
                end_col,
                hl_group,
                priority,
                decoration,
                right_gravity,
                end_right_gravity,
            ): ExtmarkSetArgs| {
                plugin_ns(ns, "nvim_buf_set_extmark")?;
                let decor = match decoration {
                    Some(t) => virt_decor_from_table(&t)?.map(Box::new),
                    None => None,
                };
                sh.borrow_mut().extmark_ops.push(ExtmarkOp::Set {
                    bufnr,
                    ns,
                    id,
                    row,
                    col,
                    end_row,
                    end_col,
                    hl_group,
                    priority,
                    decor,
                    right_gravity,
                    end_right_gravity,
                });
                Ok(())
            },
        )?,
    )?;
    // `btv._buf_search(lines, pattern, opts)` — native buffer text search over the
    // mirror lines (no `shared` ops; a pure read). The Lua wrapper `btv.buf.search`
    // passes the mirror's line array; see crate::search.
    btv.set(
        "_buf_search",
        lua.create_function(move |lua, (lines, pattern, opts): (Table, String, Table)| {
            crate::search::buf_search(lua, lines, pattern, opts)
        })?,
    )?;
    // `btv._is_internal_ns(ns)` — whether `ns` is one of the editor's own namespaces,
    // which the bridges refuse. The mirror lists some of them on the buffers the editor
    // paints, so `clear_namespace(buf, -1, …)` asks this to pass over them.
    btv.set(
        "_is_internal_ns",
        lua.create_function(|_, ns: i64| {
            Ok(u32::try_from(ns).is_ok_and(bemtvi_core::extmark::is_internal_ns))
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_extmark_del",
        lua.create_function(move |_, (bufnr, ns, id): (u64, u32, u64)| {
            plugin_ns(ns, "nvim_buf_del_extmark")?;
            sh.borrow_mut()
                .extmark_ops
                .push(ExtmarkOp::Del { bufnr, ns, id });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_extmark_clear",
        lua.create_function(
            move |_, (bufnr, ns, line_start, line_end): (u64, u32, i64, i64)| {
                plugin_ns(ns, "nvim_buf_clear_namespace")?;
                sh.borrow_mut().extmark_ops.push(ExtmarkOp::Clear {
                    bufnr,
                    ns,
                    line_start,
                    line_end,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._buf_set_option(bufnr, name, value)`: queue a [`BufOp::SetOption`] for
    // the server to apply to the live editor's buffer (Phase 6). The prelude
    // (`vim.bo` / `nvim_set_option_value`) has canonicalized `name` and updated
    // its option mirror (write-through); a number value rides as `Number`, a
    // boolean as `Bool`, and the string buffer options (`regexsyntax` /
    // `fileencoding` / `filetype` / `commentstring`) as `String`. Other Lua types
    // are ignored (the option set is typed:
    // tabstop/shiftwidth are numbers, expandtab a boolean).
    let sh = shared.clone();
    btv.set(
        "_buf_set_option",
        lua.create_function(move |_, (bufnr, name, value): (u64, String, mlua::Value)| {
            if let Some(value) = value_to_option(&value)? {
                sh.borrow_mut()
                    .buf_ops
                    .push(BufOp::SetOption { bufnr, name, value });
            }
            Ok(())
        })?,
    )?;

    // `btv._buf_set_option_global(name, value)`: queue a [`BufOp::SetGlobalOption`] — the
    // *global value* of a buffer-local option, which every new buffer is born from
    // (vim's `:setglobal`). The prelude (`vim.o` / `vim.go` / `vim.opt_global`) has
    // canonicalized `name` and written through its own `btv._bo_global` mirror; the core
    // fails loud on a name that has no global value.
    let sh = shared.clone();
    btv.set(
        "_buf_set_option_global",
        lua.create_function(move |_, (name, value): (String, mlua::Value)| {
            if let Some(value) = value_to_option(&value)? {
                sh.borrow_mut()
                    .buf_ops
                    .push(BufOp::SetGlobalOption { name, value });
            }
            Ok(())
        })?,
    )?;

    // `btv._buf_set_lines(bufnr, start, end, lines)`: queue a [`BufOp::SetLines`] for the
    // server to apply via `Editor::api_set_lines` (the lone buffer-text mutation). The
    // prelude (`btv.buf.set_lines` / `nvim_buf_set_lines`) has already validated the shape
    // and resolved `start`/`end` to 0-based, end-exclusive, clamped indices; here we only
    // marshal the `lines` table into a `Vec<String>` (non-string entries error loud, as
    // neovim does for a non-text replacement line).
    let sh = shared.clone();
    btv.set(
        "_buf_set_lines",
        lua.create_function(
            move |_, (bufnr, start, end, lines): (u64, i64, i64, Vec<String>)| {
                sh.borrow_mut().buf_ops.push(BufOp::SetLines {
                    bufnr,
                    start: start.max(0) as usize,
                    end: end.max(0) as usize,
                    lines,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._buf_set_text(bufnr, sr, sc, er, ec, lines)`: queue a [`BufOp::SetText`] for the
    // server to apply via `Editor::api_set_text` (the precise sub-line text mutation). The
    // prelude (`btv.buf.set_text` / `nvim_buf_set_text`) has validated the shape (a list of
    // newline-free strings, a modifiable buffer); here we only marshal the `lines` table and
    // clamp the coordinates non-negative (the core clamps them into the rope).
    let sh = shared.clone();
    btv.set(
        "_buf_set_text",
        lua.create_function(
            move |_, (bufnr, sr, sc, er, ec, lines): (u64, i64, i64, i64, i64, Vec<String>)| {
                sh.borrow_mut().buf_ops.push(BufOp::SetText {
                    bufnr,
                    start_row: sr.max(0) as usize,
                    start_col: sc.max(0) as usize,
                    end_row: er.max(0) as usize,
                    end_col: ec.max(0) as usize,
                    lines,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._set_global_option(name, value)`: queue a [`GlobalOptionOp`] for the
    // server to apply to the editor's global options. The prelude (`vim.o`) has
    // canonicalized `name` and written through its `btv._go_mirror`; the wired
    // global options are all boolean, but a number rides as `Number` for symmetry
    // with the buffer/window bridges. Other Lua types are ignored.
    let sh = shared.clone();
    btv.set(
        "_set_global_option",
        lua.create_function(move |_, (name, value): (String, mlua::Value)| {
            // A number rides as `Number` for symmetry; `statusline` and other
            // string globals as `String` (the prelude forwards only the wired set).
            if let Some(value) = value_to_option(&value)? {
                sh.borrow_mut()
                    .global_ops
                    .push(GlobalOptionOp { name, value });
            }
            Ok(())
        })?,
    )?;

    // `btv._gui_window_check(name, value)`: the core's check of a value written to one
    // of the native GUI's window options (`bemtvi_core::gui_window::check`), so a Lua
    // write is refused (E474) or canonicalized where it's made, by the same rules as
    // `:set`. Returns the canonical value, or `nil` and the error; `nil` alone for any
    // other option.
    btv.set(
        "_gui_window_check",
        lua.create_function(|_, (name, value): (String, String)| {
            Ok(match bemtvi_core::gui_window::check(&name, &value) {
                Some(Ok(spec)) => (Some(spec), None),
                Some(Err(e)) => (None, Some(e)),
                None => (None, None),
            })
        })?,
    )?;

    // `btv._set_workspace_option(name, value)`: queue a [`WorkspaceOptionOp`] for the
    // server to apply to the editor's per-workspace overlay (`btv.wso`). The prelude has
    // canonicalized `name`; a `nil` value clears the override (back to the global value),
    // any other type sets it. Only global options are valid — the core validates and
    // echoes an error for a window/buffer name or a kind mismatch.
    let sh = shared.clone();
    btv.set(
        "_set_workspace_option",
        lua.create_function(move |_, (name, value): (String, mlua::Value)| {
            // An explicit `nil` clears the override (back to the global value); a
            // supported scalar sets it; any other type fails loud — no option takes it,
            // and the caller would otherwise write it through to the mirror.
            let value = if value.is_nil() {
                None
            } else if let Some(value) = value_to_option(&value)? {
                Some(value)
            } else {
                return Err(mlua::Error::runtime(format!(
                    "btv.wso: {name} takes a boolean, number or string, got a {}",
                    value.type_name()
                )));
            };
            sh.borrow_mut()
                .workspace_option_ops
                .push(WorkspaceOptionOp { name, value });
            Ok(())
        })?,
    )?;

    // `btv._win_op(...)`: the window-mutation bridges (Phase 5). Each queues a
    // [`WindowOp`] the server drains into the live editor after the chunk; the
    // Lua-facing `vim.api.nvim_win_*` wrappers (prelude) have already updated the
    // `btv._wins` mirror (write-through) where a read-after-write needs it.
    let sh = shared.clone();
    btv.set(
        "_set_current_win",
        lua.create_function(move |_, win: u64| {
            sh.borrow_mut()
                .window_ops
                .push(WindowOp::SetCurrent { win });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_win_set_buf",
        lua.create_function(move |_, (win, buf): (u64, u64)| {
            sh.borrow_mut()
                .window_ops
                .push(WindowOp::SetBuf { win, buf });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_set_mark",
        lua.create_function(
            move |_, (bufnr, name, line, col): (u64, String, usize, usize)| {
                let mut chars = name.chars();
                let (Some(name), None) = (chars.next(), chars.next()) else {
                    return Err(mlua::Error::runtime(format!(
                        "btv._set_mark: mark name must be one character, got {name:?}"
                    )));
                };
                sh.borrow_mut().sequenced.push(Sequenced::SetMark {
                    bufnr,
                    name,
                    line,
                    col,
                });
                Ok(())
            },
        )?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_win_set_cursor",
        lua.create_function(move |_, (win, line, col): (u64, usize, usize)| {
            sh.borrow_mut()
                .window_ops
                .push(WindowOp::SetCursor { win, line, col });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_win_select_range",
        lua.create_function(
            move |_,
                  (win, s_row, s_col, e_row, e_col, escape_insert): (
                u64,
                usize,
                usize,
                usize,
                usize,
                bool,
            )| {
                sh.borrow_mut().window_ops.push(WindowOp::SelectRange {
                    win,
                    s_row,
                    s_col,
                    e_row,
                    e_col,
                    escape_insert,
                });
                Ok(())
            },
        )?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_jump_to",
        lua.create_function(
            move |_,
                  (path, line, col, mode, to_main): (
                String,
                usize,
                usize,
                Option<String>,
                Option<bool>,
            )| {
                let target = crate::ops::OpenTarget::from_mode(mode.as_deref());
                sh.borrow_mut().window_ops.push(WindowOp::Jump {
                    path,
                    line,
                    col,
                    target,
                    to_main: to_main.unwrap_or(false),
                });
                Ok(())
            },
        )?,
    )?;
    // The picker's location-less file open, honoring 'switchbuf'. Deliberately NOT
    // `_open` — that key is the `btv.open(path, { where })` bridge (`LayerOp::Open`,
    // installed by `install_vim`), and registering this one under the same name
    // shadowed it: `btv.open`'s opts table coerced to `to_main = true` (any table is
    // truthy) and every plain `btv.open` silently gained switchbuf jumps.
    let sh = shared.clone();
    btv.set(
        "_open_switchbuf",
        lua.create_function(move |_, (path, to_main): (String, Option<bool>)| {
            sh.borrow_mut().window_ops.push(WindowOp::OpenSwitchbuf {
                path,
                to_main: to_main.unwrap_or(false),
            });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_buf_switch",
        lua.create_function(
            move |_, (buf, mode, to_main): (u64, Option<String>, Option<bool>)| {
                let target = crate::ops::OpenTarget::from_mode(mode.as_deref());
                sh.borrow_mut().window_ops.push(WindowOp::BufSwitch {
                    buf,
                    target,
                    to_main: to_main.unwrap_or(false),
                });
                Ok(())
            },
        )?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_win_set_topline",
        // `skip` as `u64` and saturated, so a valid but large count isn't refused on a
        // 32-bit (wasm32) build; it is clamped to the line's rows anyway.
        lua.create_function(move |_, (win, top, skip): (u64, usize, Option<u64>)| {
            sh.borrow_mut().window_ops.push(WindowOp::SetTopline {
                win,
                top,
                skip: skip.map_or(0, |s| usize::try_from(s).unwrap_or(usize::MAX)),
            });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_win_set_leftcol",
        lua.create_function(move |_, (win, leftcol): (u64, usize)| {
            sh.borrow_mut()
                .window_ops
                .push(WindowOp::SetLeftcol { win, leftcol });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_win_set_width",
        lua.create_function(move |_, (win, width): (u64, usize)| {
            sh.borrow_mut()
                .window_ops
                .push(WindowOp::SetWidth { win, width });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_win_set_height",
        lua.create_function(move |_, (win, height): (u64, usize)| {
            sh.borrow_mut()
                .window_ops
                .push(WindowOp::SetHeight { win, height });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_win_set_option",
        lua.create_function(move |_, (win, name, value): (u64, String, mlua::Value)| {
            if let Some(value) = value_to_option(&value)? {
                sh.borrow_mut()
                    .window_ops
                    .push(WindowOp::SetOption { win, name, value });
            }
            Ok(())
        })?,
    )?;

    // `btv._win_set_option_global(name, value)`: queue a [`WindowOp::SetGlobalOption`] —
    // the *global value* of a window-local option (vim's `:setglobal`). The prelude
    // (`vim.go` / `vim.opt_global`) has canonicalized `name` and written through its own
    // `btv._wo_global` mirror.
    let sh = shared.clone();
    btv.set(
        "_win_set_option_global",
        lua.create_function(move |_, (name, value): (String, mlua::Value)| {
            if let Some(value) = value_to_option(&value)? {
                sh.borrow_mut()
                    .window_ops
                    .push(WindowOp::SetGlobalOption { name, value });
            }
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_win_close",
        lua.create_function(move |_, (win, force): (u64, bool)| {
            sh.borrow_mut()
                .window_ops
                .push(WindowOp::Close { win, force });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_open_win",
        lua.create_function(move |_, (buf, vertical, enter): (u64, bool, bool)| {
            sh.borrow_mut().window_ops.push(WindowOp::Open {
                buf,
                vertical,
                enter,
            });
            Ok(())
        })?,
    )?;
    // `btv._open_float(cfg)`: queue the float form of `nvim_open_win`. The prelude
    // builds `cfg` (a validated table of primitive fields) and calls this; the
    // server drains the op into `Editor::open_float_window`. The split form keeps
    // its own `_open_win` bridge above.
    let sh = shared.clone();
    btv.set(
        "_open_float",
        lua.create_function(move |_, cfg: Table| {
            let buf = cfg.get("buf")?;
            let enter = cfg.get("enter")?;
            let FloatPlacement {
                relative,
                win,
                anchor,
                row,
                col,
                width,
                height,
                align,
                margin,
                zindex,
                focusable,
                border,
                title,
            } = read_float_placement(&cfg)?;
            sh.borrow_mut().window_ops.push(WindowOp::OpenFloat {
                buf,
                enter,
                relative,
                win,
                anchor,
                row,
                col,
                width,
                height,
                align,
                margin,
                zindex,
                focusable,
                border,
                title,
            });
            Ok(())
        })?,
    )?;
    // `btv._win_set_config(win, cfg)`: queue the partial reconfigure of
    // `nvim_win_set_config`. `cfg` carries only the keys the caller passed (the
    // prelude already validated the enumerated strings); a missing key stays
    // `None` so the core leaves it unchanged. `relative = ""` rides through as the
    // re-tile form.
    // `btv._set_current_tab(tab)`: queue the tab switch of
    // `nvim_set_current_tabpage` (Phase 3). The only tab mutation in the API —
    // the `nvim_tabpage_*` reads resolve from the `btv._tabs` mirror. The prelude
    // has already resolved `0` to the current tab and updated the mirror
    // (write-through) so a read-after-set in the same chunk agrees.
    let sh = shared.clone();
    btv.set(
        "_set_current_tab",
        lua.create_function(move |_, tab: u64| {
            sh.borrow_mut().tab_ops.push(TabOp::SetCurrent { tab });
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_win_set_config",
        lua.create_function(move |_, (win, cfg): (u64, Table)| {
            let margin: Option<Vec<u64>> = cfg.get("margin")?;
            sh.borrow_mut().window_ops.push(WindowOp::SetConfig {
                win,
                relative: cfg.get::<Option<String>>("relative")?,
                parent: cfg.get::<Option<u64>>("win")?.unwrap_or(0),
                anchor: cfg.get::<Option<String>>("anchor")?,
                row: cfg.get::<Option<i64>>("row")?,
                col: cfg.get::<Option<i64>>("col")?,
                width: cfg.get::<Option<String>>("width")?,
                height: cfg.get::<Option<String>>("height")?,
                align: cfg.get::<Option<String>>("align")?,
                margin: margin
                    .filter(|m| m.len() == 4)
                    .map(|m| [m[0], m[1], m[2], m[3]]),
                zindex: cfg.get::<Option<u32>>("zindex")?,
                focusable: cfg.get::<Option<bool>>("focusable")?,
                border: cfg.get::<Option<String>>("border")?,
                title: cfg.get::<Option<String>>("title")?,
            });
            Ok(())
        })?,
    )?;

    // `btv._lsp_buf(kind, cb_id, name?)`: queue a position-family `vim.lsp.buf.*`
    // request ([`LspOp::BufRequest`]) or one of the edit ops (`Format`/`CodeAction`),
    // selected by the `LspReqKind::as_u16` the prelude passes. The single Rust
    // entry the bare `vim.lsp.buf` functions route through (rename has its own,
    // below, since it carries an argument).
    // `cb_id` (`0` = fire-and-forget) settles the verb's promise when the reply
    // lands — the async `btv.lsp.*` verbs pass a real `btv._cb_fns` id so a `:next`
    // chain runs after the effect is applied/presented. `name` (nil = the default
    // capability pick) routes the request to one attached client by config name.
    let sh = shared.clone();
    btv.set(
        "_lsp_buf",
        lua.create_function(move |_, (kind, cb_id, name): (u16, u64, Option<String>)| {
            sh.borrow_mut()
                .lsp_ops
                .push(LspOp::BufRequest { kind, cb_id, name });
            Ok(())
        })?,
    )?;

    // `btv._lsp_buf_format(cb_id, name)`: queue [`LspOp::Format`]. Kept distinct from
    // `_lsp_buf` because formatting has no `{uri, position}` shape (it routes to
    // `request_lsp_format`, not `request_lsp`). `name` (nil = default) picks which
    // attached server formats.
    let sh = shared.clone();
    btv.set(
        "_lsp_buf_format",
        lua.create_function(move |_, (cb_id, name): (u64, Option<String>)| {
            sh.borrow_mut().lsp_ops.push(LspOp::Format { cb_id, name });
            Ok(())
        })?,
    )?;

    // `btv._lsp_buf_code_action(cb_id, only, apply, range, name?)`: queue [`LspOp::CodeAction`].
    // `cb_id` (`0` = fire-and-forget) settles the promise once the picked (or
    // one-shot-applied) action's edit applies. `only` is the kind filter the prelude
    // extracted from `opts.context.only` (an empty list = no filter) and `apply` asks
    // for the chooser to be skipped when exactly one action survives it. `range` is the
    // prelude-validated `opts.range` flattened to `{ s_row, s_col, e_row, e_col }` (nil
    // ⇒ the live selection, else the cursor); any other length is a prelude bug, so it
    // errors rather than silently requesting the wrong span. `name` (nil = every
    // capable server, merged) asks only that client for actions.
    let sh = shared.clone();
    btv.set(
        "_lsp_buf_code_action",
        lua.create_function(
            move |_,
                  (cb_id, only, apply, range, name): (
                u64,
                Vec<String>,
                bool,
                Option<Vec<usize>>,
                Option<String>,
            )| {
                let range = match range.as_deref() {
                    None => None,
                    Some(&[s_row, s_col, e_row, e_col]) => Some((s_row, s_col, e_row, e_col)),
                    Some(other) => {
                        return Err(mlua::Error::runtime(format!(
                            "btv._lsp_buf_code_action: range must be 4 numbers, got {}",
                            other.len()
                        )))
                    }
                };
                sh.borrow_mut().lsp_ops.push(LspOp::CodeAction {
                    cb_id,
                    only,
                    apply,
                    range,
                    name,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._signature_autotrigger(enable)`: queue [`LspOp::SignatureAutoTrigger`] —
    // opt into auto-showing signature help as you type a call (the server's advertised
    // trigger chars drive it). The prelude's `btv.lsp.signature_help_autotrigger` wraps it.
    let sh = shared.clone();
    btv.set(
        "_signature_autotrigger",
        lua.create_function(move |_, enable: bool| {
            sh.borrow_mut()
                .lsp_ops
                .push(LspOp::SignatureAutoTrigger { enable });
            Ok(())
        })?,
    )?;

    // `btv._lsp_buf_rename(new_name, cb_id, name?)`: queue [`LspOp::Rename`]. The prelude
    // requires the new identifier (echoing `E471` on nil), so it always arrives here;
    // `name` (nil = the default pick) routes the request to one attached client.
    let sh = shared.clone();
    btv.set(
        "_lsp_buf_rename",
        lua.create_function(
            move |_, (new_name, cb_id, name): (String, u64, Option<String>)| {
                sh.borrow_mut().lsp_ops.push(LspOp::Rename {
                    new_name,
                    cb_id,
                    name,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._diagnostic_goto(forward, severities)`: queue [`LspOp::DiagnosticGoto`]
    // — the cursor move `vim.diagnostic.goto_next`/`goto_prev` drive. `severities` is
    // the wanted-severity bitmask the prelude compiles from `opts.severity`.
    let sh = shared.clone();
    btv.set(
        "_diagnostic_goto",
        lua.create_function(move |_, (forward, severities): (bool, Option<u8>)| {
            sh.borrow_mut().lsp_ops.push(LspOp::DiagnosticGoto {
                forward,
                severities,
            });
            Ok(())
        })?,
    )?;

    // `btv._diagnostic_setloclist()`: queue [`LspOp::DiagnosticSetloclist`] — open
    // the diagnostics location-list panel.
    let sh = shared.clone();
    btv.set(
        "_diagnostic_setloclist",
        lua.create_function(move |_, ()| {
            sh.borrow_mut().lsp_ops.push(LspOp::DiagnosticSetloclist);
            Ok(())
        })?,
    )?;

    // `btv._diagnostic_open_float()`: queue [`LspOp::DiagnosticOpenFloat`] — open
    // the float listing the cursor line's diagnostics in full.
    let sh = shared.clone();
    btv.set(
        "_diagnostic_open_float",
        lua.create_function(move |_, ()| {
            sh.borrow_mut().lsp_ops.push(LspOp::DiagnosticOpenFloat);
            Ok(())
        })?,
    )?;

    // `btv._diagnostic_config(underline, virtual_text, virt_prefix, signs, sign_text,
    // update_in_insert, insert_debounce_ms)`: queue [`LspOp::DiagnosticConfig`] — the
    // prelude resolves the merged `underline` / `virtual_text` / `signs` to bools (and
    // the virt-text `prefix` / the per-severity sign glyphs to strings) and pushes them
    // so the server gates the squiggle, inline-message, and gutter-sign rendering.
    // `sign_text` is the four `[error, warn, info, hint]` glyphs in order; anything
    // else is a prelude bug, so reject it loudly rather than silently rendering the
    // wrong column. The last two carry the *timing* of an update landing during insert
    // mode: whether it is applied before `InsertLeave` at all, and after how long a
    // quiet gap (the prelude flattens the Lua `update_in_insert`'s
    // `false`/`true`/number forms into that pair).
    let sh = shared.clone();
    btv.set(
        "_diagnostic_config",
        lua.create_function(
            move |_,
                  (
                underline,
                virtual_text,
                virt_prefix,
                signs,
                sign_text,
                update_in_insert,
                insert_debounce_ms,
            ): (bool, bool, String, bool, Vec<String>, bool, u64)| {
                let sign_text: [String; 4] = sign_text.try_into().map_err(|v: Vec<String>| {
                    mlua::Error::RuntimeError(format!(
                        "btv._diagnostic_config: sign_text must be 4 glyphs, got {}",
                        v.len()
                    ))
                })?;
                sh.borrow_mut().lsp_ops.push(LspOp::DiagnosticConfig {
                    underline,
                    virtual_text,
                    virt_prefix,
                    signs,
                    sign_text,
                    update_in_insert,
                    insert_debounce_ms,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._set_client_diagnostics(bufnr, list)`: queue [`LspOp::SetClientDiagnostics`]
    // — replace `bufnr`'s server-side render store with the prelude-flattened
    // client-set diagnostics (every namespace merged into one list). The prelude
    // normalizes each entry to the `{lnum,col,end_lnum,end_col,severity,message,
    // source}` shape before pushing, so the fields are always present; positions
    // are native byte columns. An empty `list` clears the buffer's store.
    let sh = shared.clone();
    btv.set(
        "_set_client_diagnostics",
        lua.create_function(move |_, (bufnr, list): (u64, Vec<Table>)| {
            let diags = list
                .into_iter()
                .map(|d| {
                    let lnum: i64 = d.get("lnum")?;
                    let col: i64 = d.get("col")?;
                    Ok(DiagnosticData {
                        lnum,
                        col,
                        end_lnum: d.get("end_lnum").unwrap_or(lnum),
                        end_col: d.get("end_col").unwrap_or(col),
                        severity: d.get("severity").unwrap_or(1),
                        // Required: the prelude always sends it (defaulting to ""), so
                        // an absent one is a malformed entry, not an empty message.
                        message: d.get("message")?,
                        source: d.get("source").ok(),
                        // `vim.diagnostic.set` has no server behind it; the round
                        // trip back out reports it as client-set, not as some
                        // server's.
                        client_id: None,
                    })
                })
                .collect::<mlua::Result<Vec<_>>>()?;
            sh.borrow_mut()
                .lsp_ops
                .push(LspOp::SetClientDiagnostics { bufnr, diags });
            Ok(())
        })?,
    )?;

    // `btv._lsp_client_request(client_id, method, params, cb_id)`: queue a generic
    // `client:request` ([`LspOp::ClientRequest`]). The handler is already stored in
    // `btv._cb_fns[cb_id]` by the Lua wrapper; the server forwards the request and
    // runs the callback with `(err, result)` when the reply lands (Phase 5).
    // `params` is any Lua value (a table / nil), converted through the same
    // `lua_to_json` bridge `vim.json.encode` uses.
    let sh = shared.clone();
    btv.set(
        "_lsp_client_request",
        lua.create_function(
            move |_, (client_id, method, params, cb_id): (u64, String, mlua::Value, u64)| {
                sh.borrow_mut().lsp_ops.push(LspOp::ClientRequest {
                    client_id,
                    method,
                    params: lua_to_json(&params)?,
                    cb_id,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._lsp_client_notify(client_id, method, params)`: queue a generic
    // fire-and-forget `client:notify` ([`LspOp::ClientNotify`]).
    let sh = shared.clone();
    btv.set(
        "_lsp_client_notify",
        lua.create_function(
            move |_, (client_id, method, params): (u64, String, mlua::Value)| {
                sh.borrow_mut().lsp_ops.push(LspOp::ClientNotify {
                    client_id,
                    method,
                    params: lua_to_json(&params)?,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._lsp_apply_workspace_edit(edit, encoding)`: queue
    // [`LspOp::ApplyWorkspaceEdit`] (Phase 7). `edit` is the LSP-shape WorkspaceEdit
    // table, converted to JSON through the same `lua_to_json` bridge `client:request`
    // params use; the server deserializes, normalizes, and applies it across the open
    // buffers it names. `encoding` names the column units its ranges are in (the
    // protocol's `"utf-16"` when the caller passes none).
    let sh = shared.clone();
    btv.set(
        "_lsp_apply_workspace_edit",
        lua.create_function(move |_, (edit, encoding): (mlua::Value, Option<String>)| {
            sh.borrow_mut().lsp_ops.push(LspOp::ApplyWorkspaceEdit {
                edit: lua_to_json(&edit)?,
                encoding: encoding.unwrap_or_else(|| "utf-16".to_string()),
            });
            Ok(())
        })?,
    )?;

    // `btv._lsp_edit_decision(group, accepted)`: the user's answer to a workspace
    // edit's `needsConfirmation` annotations — the annotation ids they accepted, as a
    // list of strings. Queues [`LspOp::WorkspaceEditDecision`], which applies the
    // surviving changes (and answers the server that asked, if one did).
    let sh = shared.clone();
    btv.set(
        "_lsp_edit_decision",
        lua.create_function(move |_, (group, accepted): (u64, Option<Vec<String>>)| {
            sh.borrow_mut().lsp_ops.push(LspOp::WorkspaceEditDecision {
                group,
                accepted: accepted.unwrap_or_default(),
            });
            Ok(())
        })?,
    )?;

    // `btv._lsp_show_document(uri, line, character, encoding)`: queue
    // [`LspOp::ShowDocument`] (Phase 7) — the server builds an LSP location and
    // reuses the native single-location goto (open + cursor jump).
    let sh = shared.clone();
    btv.set(
        "_lsp_show_document",
        lua.create_function(
            move |_, (uri, line, character, encoding): (String, u32, u32, String)| {
                sh.borrow_mut().lsp_ops.push(LspOp::ShowDocument {
                    uri,
                    line,
                    character,
                    encoding,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._lsp_set_offset_encoding(client_id, encoding)`: queue
    // [`LspOp::SetOffsetEncoding`] — a config's `on_init` assigning
    // `client.offset_encoding` re-negotiates the live client's position encoding, so
    // the handle and the wire cannot disagree.
    let sh = shared.clone();
    btv.set(
        "_lsp_set_offset_encoding",
        lua.create_function(move |_, (client_id, encoding): (u64, String)| {
            sh.borrow_mut().lsp_ops.push(LspOp::SetOffsetEncoding {
                client_id,
                encoding,
            });
            Ok(())
        })?,
    )?;

    // `btv._lsp_semantic_enable(bufnr, enabled)`: queue [`LspOp::SemanticTokensEnable`]
    // (Phase 3) — `vim.lsp.semantic_tokens.start`/`stop` flip the per-buffer
    // projection (`bufnr` already resolved from `0`/`nil` → current in Lua).
    let sh = shared.clone();
    btv.set(
        "_lsp_semantic_enable",
        lua.create_function(move |_, (bufnr, enabled): (u64, bool)| {
            sh.borrow_mut()
                .lsp_ops
                .push(LspOp::SemanticTokensEnable { bufnr, enabled });
            Ok(())
        })?,
    )?;

    // `btv._lsp_semantic_refresh(bufnr)`: queue [`LspOp::SemanticTokensRefresh`]
    // (Phase 3) — `vim.lsp.semantic_tokens.force_refresh` drops the delta cursor and
    // re-requests the whole token set.
    let sh = shared.clone();
    btv.set(
        "_lsp_semantic_refresh",
        lua.create_function(move |_, bufnr: u64| {
            sh.borrow_mut()
                .lsp_ops
                .push(LspOp::SemanticTokensRefresh { bufnr });
            Ok(())
        })?,
    )?;

    // `btv._lsp_semantic_config(enabled)`: queue [`LspOp::SemanticTokensConfig`]
    // (Phase 3) — `vim.lsp.semantic_tokens.enable` is bemtvi's editor-wide gate.
    let sh = shared.clone();
    btv.set(
        "_lsp_semantic_config",
        lua.create_function(move |_, enabled: bool| {
            sh.borrow_mut()
                .lsp_ops
                .push(LspOp::SemanticTokensConfig { enabled });
            Ok(())
        })?,
    )?;

    // `btv._lsp_docs_format(name, format)`: queue [`LspOp::LspDocsFormat`] — how to
    // render what `name` sends as `plaintext` (`btv.lsp.config`'s `docs_format`). The
    // prelude has already validated `format` against the closed set, so an unknown
    // string here is a bug rather than a user error and fails loud.
    let sh = shared.clone();
    btv.set(
        "_lsp_docs_format",
        lua.create_function(move |_, (name, format): (String, String)| {
            let format = match format.as_str() {
                "markdown" => bemtvi_core::markdown::DocFormat::Markdown,
                "plaintext" => bemtvi_core::markdown::DocFormat::PlainText,
                "rst" => bemtvi_core::markdown::DocFormat::Rst,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "btv._lsp_docs_format: unknown format {other:?}"
                    )))
                }
            };
            sh.borrow_mut()
                .lsp_ops
                .push(LspOp::LspDocsFormat { name, format });
            Ok(())
        })?,
    )?;

    // `btv._lsp_inlay_hint_enable(bufnr, enabled)`: queue [`LspOp::InlayHintEnable`]
    // — `vim.lsp.inlay_hint.enable(enable, { bufnr })` flips the per-buffer inlay-
    // hint projection (off by default; `bufnr` already resolved from `0`/`nil` →
    // current in Lua).
    let sh = shared.clone();
    btv.set(
        "_lsp_inlay_hint_enable",
        lua.create_function(move |_, (bufnr, enabled): (u64, bool)| {
            sh.borrow_mut()
                .lsp_ops
                .push(LspOp::InlayHintEnable { bufnr, enabled });
            Ok(())
        })?,
    )?;

    // `btv._lsp_workspace_symbol(query, cb_id, name?)`: queue [`LspOp::WorkspaceSymbol`]
    // — `btv.lsp.workspace_symbol(query)` requests `workspace/symbol` for the fuzzy
    // query and opens the matching symbols in `btv.picker`. `name` (nil = every capable
    // server, merged) searches only that client's index.
    let sh = shared.clone();
    btv.set(
        "_lsp_workspace_symbol",
        lua.create_function(
            move |_, (query, cb_id, name): (String, u64, Option<String>)| {
                sh.borrow_mut()
                    .lsp_ops
                    .push(LspOp::WorkspaceSymbol { query, cb_id, name });
                Ok(())
            },
        )?,
    )?;

    // `btv._ui_input(prompt, default, cb_id, history?)`: queue a `vim.ui.input` prompt
    // ([`UiInputReq`]). The server opens the editor's command line labelled
    // `prompt` (prefilled with `default`) and fires `btv._cb_fns[cb_id]` with the
    // typed text — or `nil` on cancel — when the user submits (Phase 8). The optional
    // `history` namespace enables `<Up>`/`<Down>` recall and records submissions.
    let sh = shared.clone();
    btv.set(
        "_ui_input",
        lua.create_function(
            move |_,
                  (prompt, default, cb_id, history, complete, complete_docs): (
                String,
                String,
                u64,
                Option<String>,
                Option<bool>,
                Option<bool>,
            )| {
                sh.borrow_mut().ui_inputs.push(UiInputReq {
                    prompt,
                    default,
                    cb_id,
                    history,
                    complete: complete.unwrap_or(false),
                    complete_docs: complete_docs.unwrap_or(false),
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._prompt_complete_show(candidates)`: the prompt's `complete` source (driven
    // by `btv._run_prompt_complete`) hands its resolved candidate list back here — a
    // `{ {label, insert?, doc?, start?, length?}, ... }` array. Queued for the server to
    // rebuild the prompt wildmenu via `Editor::open_prompt_complete_menu`. `start`
    // (0-based char offset into the line) + `length` (chars) are the adapter-specified
    // replace range (DAP `CompletionItem.start`/`length`): when both are present the row
    // replaces exactly that span instead of the trailing-identifier token. Async-
    // friendly: the source may resolve a promise first, so this can fire a tick later.
    let sh = shared.clone();
    btv.set(
        "_prompt_complete_show",
        lua.create_function(move |_, candidates: Table| {
            let mut out = Vec::new();
            for item in candidates.sequence_values::<Table>() {
                let item = item?;
                let label: String = item.get("label")?;
                let insert: String = item
                    .get::<Option<String>>("insert")?
                    .unwrap_or_else(|| label.clone());
                let doc: String = item.get::<Option<String>>("doc")?.unwrap_or_default();
                // An explicit replace range needs both a start and a length; a partial
                // one is ignored (falls back to the token).
                let start = item.get::<Option<i64>>("start")?;
                let length = item.get::<Option<i64>>("length")?;
                let range = match (start, length) {
                    (Some(s), Some(l)) if s >= 0 && l >= 0 => Some((s as usize, l as usize)),
                    _ => None,
                };
                out.push((label, insert, doc, range));
            }
            sh.borrow_mut().prompt_complete_results.push(out);
            Ok(())
        })?,
    )?;

    // `btv._ui_select(items, prompt, cb_id, extra?)`: queue a `btv.ui.select` request
    // ([`UiSelectReq`]). The server opens the floating selectable-list widget
    // showing `items` (the already-rendered display labels) titled `prompt`, and
    // fires `btv._cb_fns[cb_id]` with the chosen 1-based index — or `nil` on
    // cancel — when the user confirms. The Lua wrapper maps the index back to the
    // original item before calling the user's `on_choice`. `extra` is `btv.ui.menu`'s:
    // `{ details, hls, disabled, separators, anchor }`, all but `anchor` parallel to
    // `items`.
    let sh = shared.clone();
    btv.set(
        "_ui_select",
        lua.create_function(
            move |_, (items, prompt, cb_id, extra): (Vec<String>, String, u64, Option<Table>)| {
                let (mut details, mut hls, mut disabled, mut separators) =
                    (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                let mut anchor = "cursor".to_string();
                if let Some(extra) = extra {
                    details = extra
                        .get::<Option<Vec<String>>>("details")?
                        .unwrap_or_default();
                    hls = extra.get::<Option<Vec<String>>>("hls")?.unwrap_or_default();
                    disabled = extra
                        .get::<Option<Vec<bool>>>("disabled")?
                        .unwrap_or_default();
                    separators = extra
                        .get::<Option<Vec<bool>>>("separators")?
                        .unwrap_or_default();
                    anchor = extra.get::<Option<String>>("anchor")?.unwrap_or(anchor);
                }
                if !matches!(anchor.as_str(), "cursor" | "mouse") {
                    return Err(mlua::Error::runtime(format!(
                        "btv.ui.menu: anchor must be \"cursor\" or \"mouse\", got {anchor:?}"
                    )));
                }
                sh.borrow_mut().ui_selects.push(UiSelectReq {
                    items,
                    prompt,
                    cb_id,
                    details,
                    hls,
                    disabled,
                    separators,
                    anchor,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._choice_menu(items, sr, sc, er, ec)`: queue a non-grabbing cursor choice
    // dropdown ([`ChoiceMenuReq`]) over the 0-based byte range `(sr,sc)..(er,ec)`. The
    // server opens it via `Editor::open_choice_menu`; accepting a row splices the pick
    // over the range natively — no callback, so a plugin snippet engine's own `on_bytes`
    // reacts (e.g. to sync mirrors). The `btv.complete.choice` wrapper adds the API.
    let sh = shared.clone();
    btv.set(
        "_choice_menu",
        lua.create_function(
            move |_, (items, sr, sc, er, ec): (Vec<String>, usize, usize, usize, usize)| {
                sh.borrow_mut().choice_menus.push(ChoiceMenuReq {
                    items,
                    sr,
                    sc,
                    er,
                    ec,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._ui_float(id, lines, title, border, editor)`: queue a `btv.ui.float`
    // open/update request ([`UiFloatReq`]). The server opens the list-less content
    // float rendering `lines` with the given border / placement. `id == 0` is the
    // transient default (no callback, dismissed by the next key); a non-zero `id`
    // is a persistent handle's float (survives keystrokes; an `:update` re-queues
    // with the same id), closed via `_ui_float_close`.
    let sh = shared.clone();
    btv.set(
        "_ui_float",
        lua.create_function(
            move |_,
                  (id, lines, title, border, relative): (
                u64,
                Vec<Table>,
                Option<String>,
                String,
                String,
            )| {
                // Each `lines` entry is a chunk list (`{ {text, hl}, … }`) — the Lua
                // wrapper normalized plain-string lines to a single unstyled chunk —
                // so a styled `btv.ui.float` caller (which-key) crosses the same path
                // as extmark virt_text.
                let lines = lines
                    .iter()
                    .map(virt_chunks_from_table)
                    .collect::<mlua::Result<Vec<_>>>()?;
                sh.borrow_mut().ui_floats.push(UiFloatReq {
                    id,
                    close: false,
                    lines,
                    title,
                    border,
                    relative,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._ui_float_close(id)`: queue a close for the persistent content float
    // keyed by handle `id`. Ordered in the same `ui_floats` queue as opens, so an
    // open-then-close within one chunk is honoured. A close for a float already
    // replaced no-ops server-side (`close_content_float_id`).
    let sh = shared.clone();
    btv.set(
        "_ui_float_close",
        lua.create_function(move |_, id: u64| {
            sh.borrow_mut().ui_floats.push(UiFloatReq {
                id,
                close: true,
                lines: Vec::new(),
                title: None,
                border: String::new(),
                relative: String::new(),
            });
            Ok(())
        })?,
    )?;

    // `btv._picker_open(dynamic)`: queue a `btv.picker.open` request
    // ([`PickerOpenReq`]). The server opens the centered fuzzy-finder widget and
    // kicks the active source's initial run; the source's candidates / `confirm` /
    // `on_cancel` stay Lua-side (`btv._picker`).
    let sh = shared.clone();
    btv.set(
        "_picker_open",
        lua.create_function(move |_, args: PickerOpenArgs| {
            let (
                dynamic,
                width,
                height,
                align,
                margin,
                prompt_bottom,
                preview,
                query,
                title,
                multiselect,
                resumable,
                filters,
            ) = args;
            let (filterable, include, exclude, filters_open, include_history, exclude_history) =
                filters_from_table(filters.as_ref())?;
            sh.borrow_mut().picker_opens.push(PickerOpenReq {
                dynamic,
                width: width.unwrap_or_default(),
                height: height.unwrap_or_default(),
                align: align.unwrap_or_default(),
                margin: margin
                    .filter(|m| m.len() == 4)
                    .map(|m| [m[0], m[1], m[2], m[3]])
                    .unwrap_or([0; 4]),
                prompt_bottom: prompt_bottom.unwrap_or(false),
                preview: preview.unwrap_or(false),
                query: query.unwrap_or_default(),
                title: title.filter(|t| !t.is_empty()),
                // Default-on: only an explicit `multiselect = false` disables marking.
                multiselect: multiselect.unwrap_or(true),
                // Default-on: only an explicit `resumable = false` opts out of resume.
                resumable: resumable.unwrap_or(true),
                // Default-OFF, unlike the two above: a source has include/exclude boxes
                // only by declaring `filter = true`, so every existing source keeps
                // exactly the picker it had.
                filterable,
                include,
                exclude,
                filters_open,
                include_history,
                exclude_history,
            });
            Ok(())
        })?,
    )?;

    // `btv._picker_resume()`: reopen the last resumable picker from its frozen snapshot
    // ([`Editor::restore_picker_snapshot`](bemtvi_core::Editor::restore_picker_snapshot)).
    // Lua has already re-armed `btv._picker` (source + the window's item tables) so
    // `confirm` and query edits work; this just tells the server to replay the rows.
    let sh = shared.clone();
    btv.set(
        "_picker_resume",
        lua.create_function(move |_, ()| {
            sh.borrow_mut().picker_resume = true;
            Ok(())
        })?,
    )?;

    // `btv._complete_setup(auto, min_chars, next, prev, confirm, abort, has_async, lsp,
    // priorities, docs, docs_wrap, trigger_chars, snippets, accept, confirm_first)`:
    // queue a native completion-engine configuration ([`CompleteSetupReq`]). Each key
    // argument is a list of vim notation strings (`{ "<C-n>", "<Tab>" }`); an empty
    // list keeps that action's built-in default. `has_async` is true when at least one
    // configured source is a Lua `complete` function (`btv.complete.source{}`), so the
    // engine dispatches it off the input path. `confirm_first` accepts the top row when
    // nothing is selected. The Lua wrapper (`prelude/complete.lua`) validates the source
    // list before calling this.
    let sh = shared.clone();
    // Two args are **packed lists** so the whole config fits mlua's 16-element
    // `create_function` tuple cap: `min_chars` is `{ open, buffer, lsp, snippets, buffer_listed }`
    // (the global open gate, each native source's own gate, and whether `buffer` was
    // named in `sources`; missing entries default to `1`), and `priorities` is `{ buffer, lsp, snippets }` (merge rank per native
    // source; missing entries default to `0`). Per-source `min_chars` / `priority` for
    // *Lua* sources ride `btv._complete.sources` instead (gated in `btv._complete_run`).
    type CompleteSetupArgs = (
        bool,
        Vec<usize>,
        Vec<String>,
        Vec<String>,
        Vec<String>,
        Vec<String>,
        bool,
        bool,
        Vec<i32>,
        bool,
        bool,
        String,
        bool,
        String,
        bool,
    );
    btv.set(
        "_complete_setup",
        lua.create_function(
            move |_,
                  (
                auto,
                min_chars,
                next,
                prev,
                confirm,
                abort,
                has_async,
                lsp,
                priorities,
                docs,
                docs_wrap,
                trigger_chars,
                snippets,
                accept,
                confirm_first,
            ): CompleteSetupArgs| {
                let mc = |i: usize| min_chars.get(i).copied().unwrap_or(1);
                let prio = |i: usize| priorities.get(i).copied().unwrap_or(0);
                sh.borrow_mut().complete_setups.push(CompleteSetupReq {
                    auto,
                    min_chars: mc(0),
                    // Slot 4 is the "was `buffer` listed in `sources` at all" flag.
                    // It gets its own slot rather than overloading the gate beside
                    // it: `0` is a legal `min_chars` (no gate), so a config asking
                    // for completion from the first character would otherwise read
                    // as one that turned the buffer source off.
                    buffer_source: mc(4) > 0,
                    buffer_min_chars: mc(1),
                    lsp_min_chars: mc(2),
                    snippets_min_chars: mc(3),
                    next,
                    prev,
                    confirm,
                    abort,
                    has_async,
                    lsp,
                    buffer_priority: prio(0),
                    lsp_priority: prio(1),
                    docs,
                    docs_wrap,
                    trigger_chars,
                    snippets,
                    snippets_priority: prio(2),
                    accept,
                    confirm_first,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._complete_trigger()`: queue a manual completion open
    // (`btv.complete.trigger()` / a mapped key). The server runs
    // `Editor::complete_manual_trigger` after the chunk — it ignores `auto` /
    // `min_chars`, so an explicit request always offers what's there.
    let sh = shared.clone();
    btv.set(
        "_complete_trigger",
        lua.create_function(move |_, ()| {
            sh.borrow_mut().complete_triggers.push(());
            Ok(())
        })?,
    )?;

    // `btv._complete_accept(behavior)`: queue an accept of the highlighted completion
    // row under `behavior` (`"insert"` / `"replace"`, or `""` ⇒ the configured
    // default). The remappable alternate to the default confirm key — a plugin binds
    // two keys to the two behaviors. The server accepts the row after the chunk.
    let sh = shared.clone();
    btv.set(
        "_complete_accept",
        lua.create_function(move |_, behavior: String| {
            sh.borrow_mut().complete_accepts.push(behavior);
            Ok(())
        })?,
    )?;
    // `btv._complete_push(gen, labels, inserts, docs, resolves, accepts)`: queue a BATCH
    // of streamed async completion candidates ([`CompletePush`]) — parallel `labels`
    // (display) / `inserts` (applied on accept) / `docs` (inline docs-sidebar text,
    // `""` ⇒ none) / `resolves` (lazy-docs id, `0` ⇒ none) / `accepts` (on_accept id,
    // `0` ⇒ literal insert) arrays, stamped with the trigger `gen`eration. The server
    // drops a batch whose `gen` is behind the live prefix and appends the rest to the
    // open completion popup. Phase 4-B; `docs` 4-E; `accepts` (P4).
    // Parallel per-candidate arrays of one `_complete_push` batch: gen, then labels /
    // inserts / docs / resolve-ids / accept-ids / kinds, then the batch's merge
    // `priority` (one value — a source stamps the same rank on all its rows).
    type CompletePushArgs = (
        u64,
        Vec<String>,
        Vec<String>,
        Vec<String>,
        Vec<u64>,
        Vec<u64>,
        Vec<String>,
        i32,
    );
    let sh = shared.clone();
    btv.set(
        "_complete_push",
        lua.create_function(
            move |_,
                  (gen, labels, inserts, docs, resolves, accepts, kinds, priority): CompletePushArgs| {
                let mut sh = sh.borrow_mut();
                sh.complete_pushes.reserve(labels.len());
                for (i, (label, insert)) in labels.into_iter().zip(inserts).enumerate() {
                    // `docs` / `resolves` / `accepts` / `kinds` are parallel to `labels`: an
                    // empty doc string ⇒ no inline docs; a `0` resolve id ⇒ no lazy-docs
                    // handle; a `0` accept id ⇒ a plain literal-insert row (no delegated
                    // accept); an empty kind string ⇒ no kind column for the row.
                    let doc = docs.get(i).filter(|d| !d.is_empty()).cloned();
                    let resolve = resolves.get(i).copied().filter(|&r| r != 0);
                    let accept = accepts.get(i).copied().filter(|&a| a != 0);
                    let kind = kinds.get(i).filter(|k| !k.is_empty()).cloned();
                    sh.complete_pushes.push(CompletePush {
                        gen,
                        label,
                        insert,
                        doc,
                        resolve,
                        accept,
                        priority,
                        kind,
                    });
                }
                Ok(())
            },
        )?,
    )?;
    // `btv._complete_finish(gen)`: every async source for generation `gen` has
    // finished (the Lua wrapper reduces their `done()`s to one call) — the server
    // closes the popup if the prefix matched nothing across all sources. Phase 4-B.
    let sh = shared.clone();
    btv.set(
        "_complete_finish",
        lua.create_function(move |_, gen: u64| {
            sh.borrow_mut().complete_finishes.push(gen);
            Ok(())
        })?,
    )?;
    // `btv._complete_resolve_done(id, doc)`: a plugin source's `resolve` callback
    // responded with the lazy docs for resolve-handle `id` — queue them for the
    // server to fold into its docs-sidebar cache and repaint. `""` ⇒ resolved but
    // docless (the server stamps it so the row is never re-resolved). Phase 4-E.
    let sh = shared.clone();
    btv.set(
        "_complete_resolve_done",
        lua.create_function(move |_, (id, doc): (u64, String)| {
            sh.borrow_mut().complete_resolve_dones.push((id, doc));
            Ok(())
        })?,
    )?;
    // `btv._cmdline_complete_setup(docs)`: enable the command-line completion engine
    // (the float-list widget's fifth orchestration). `docs` toggles the docs/params
    // preview pane (Phase 3). The candidate source itself is the Lua function
    // `btv._cmdline_complete_run`, which the server calls synchronously per `<Tab>`.
    let sh = shared.clone();
    btv.set(
        "_cmdline_complete_setup",
        lua.create_function(move |_, docs: bool| {
            sh.borrow_mut().cmdline_complete_setups.push(docs);
            Ok(())
        })?,
    )?;
    // `btv._cmdline_set_arg(path)`: the file-picker confirm pasting `path` into the
    // open command line's argument token (the picker was launched over a still-open
    // `:e <Tab>`; this fills the line without running it). The server drains it into
    // `Editor::cmdline_replace_arg`.
    let sh = shared.clone();
    btv.set(
        "_cmdline_set_arg",
        lua.create_function(move |_, path: String| {
            sh.borrow_mut().cmdline_set_args.push(path);
            Ok(())
        })?,
    )?;
    // `btv._builtin_doc(name)` -> the text of the built-in help file `name`
    // (`"options.txt"`, or `"tags"` for their tag index), or nil. The book's
    // pages as vim help, compiled into the binary (`crate::builtin_docs`); `btv.help`
    // merges them into its index under the virtual `bemtvi://doc/` directory.
    btv.set(
        "_builtin_doc",
        lua.create_function(|lua, name: String| {
            crate::builtin_docs::get(&name)
                .map(|text| lua.create_string(text))
                .transpose()
        })?,
    )?;
    // `btv._help_inline_marks(lines, code)` -> `lines, spans` for a help file that
    // declares inline-style marks (`bemtvi: inline-code=‹› …`), or nil for one that
    // doesn't. `lines` is the file's displayed lines, `code` the set of 0-based rows
    // inside a code example (left alone). The returned lines have the marks hidden
    // and the declaration blanked; `spans` maps a 0-based row to its
    // `{ s, e, style }` list (1-based inclusive byte columns, style `"code"` /
    // `"bold"` / `"italic"`). The rules are `bemtvi_core::helpdoc`'s, shared with
    // the picker's preview pane, so the two show a help file alike.
    btv.set(
        "_help_inline_marks",
        lua.create_function(|lua, (lines, code): (Vec<String>, Option<mlua::Table>)| {
            let mut lines = lines;
            let mut code_rows = vec![false; lines.len()];
            if let Some(code) = code {
                for pair in code.pairs::<i64, bool>() {
                    let (row, on) = pair?;
                    if let Some(slot) = usize::try_from(row).ok().and_then(|r| code_rows.get_mut(r))
                    {
                        *slot = on;
                    }
                }
            }
            let Some(spans) = bemtvi_core::helpdoc::strip_inline_marks(&mut lines, &code_rows)
            else {
                return Ok((mlua::Value::Nil, mlua::Value::Nil));
            };
            let by_row = lua.create_table()?;
            for sp in spans {
                let row: mlua::Table = match by_row.get::<Option<mlua::Table>>(sp.line)? {
                    Some(t) => t,
                    None => {
                        let t = lua.create_table()?;
                        by_row.set(sp.line, t.clone())?;
                        t
                    }
                };
                let entry = lua.create_sequence_from([
                    mlua::Value::Integer((sp.start_byte + 1) as mlua::Integer),
                    mlua::Value::Integer(sp.end_byte as mlua::Integer),
                    mlua::Value::String(lua.create_string(sp.style.name())?),
                ])?;
                row.raw_push(entry)?;
            }
            Ok((
                mlua::Value::Table(lua.create_sequence_from(lines)?),
                mlua::Value::Table(by_row),
            ))
        })?,
    )?;
    // `btv._options_catalog`: the documented option catalog (an array of
    // `{ name, abbrev, kind, scope, doc }` tables). Populated by the server at
    // startup from core's single source of truth
    // (`bemtvi_core::options::options_catalog()`) via
    // [`crate::LuaRuntime::set_options_catalog`] — bemtvi-lua stays decoupled from
    // core, so the data is injected rather than read directly. The bundled
    // `btv.cmdline_complete` source reads it to offer option names (with their docs)
    // after `:set`, so the completion list can never drift from the names `:set`
    // actually accepts. An empty table until the server populates it.
    btv.set("_options_catalog", lua.create_table()?)?;

    // `btv._statusline_setup(win, kind, left, right, separator)`: queue a
    // `btv.statusline.setup{}` / `reset()` request ([`StatuslineSetupReq`]). `win` is
    // `nil` for the global layout or a window id for a window-local override; `kind`
    // is `"segments"` (with the validated `left` / `right` name lists), `"format"`
    // (use the `%`-format), or `"inherit"` (drop the override). `separator` is the
    // connector between/around segments (`nil` ⇒ a single space; `""` to disable it
    // for a powerline statusline). The Lua wrapper validated every segment name
    // against the built-ins / registered segments.
    let sh = shared.clone();
    btv.set(
        "_statusline_setup",
        lua.create_function(
            move |_,
                  (win, kind, left, right, separator): (
                Option<u64>,
                String,
                Vec<String>,
                Vec<String>,
                Option<String>,
            )| {
                let target = match win {
                    Some(w) => StatuslineTarget::Window(w),
                    None => StatuslineTarget::Global,
                };
                let kind = match kind.as_str() {
                    "format" => StatuslineKind::Format,
                    "inherit" => StatuslineKind::Inherit,
                    // The connector defaults to a single space (the plain-bar look);
                    // a powerline statusline passes `""` to disable it.
                    _ => StatuslineKind::Segments {
                        left,
                        right,
                        separator: separator.unwrap_or_else(|| " ".to_string()),
                    },
                };
                sh.borrow_mut()
                    .statusline_setups
                    .push(StatuslineSetupReq { target, kind });
                Ok(())
            },
        )?,
    )?;
    // `btv._statusline_publish(win, name, texts, groups, clicks)`: queue a custom
    // segment's resolved cells for one window ([`StatuslinePublishReq`]) — parallel
    // `texts` / `groups` / `clicks` arrays (an empty group ⇒ the base `StatusLine`
    // highlight; an empty click ⇒ a non-clickable cell, else a `v:lua.…` handler
    // reference). The server caches them by `(win, name)` and paints them until the
    // next re-render.
    let sh = shared.clone();
    btv.set(
        "_statusline_publish",
        lua.create_function(
            move |_,
                  (win, name, texts, groups, clicks): (
                u64,
                String,
                Vec<String>,
                Vec<String>,
                Vec<String>,
            )| {
                let cells = texts
                    .into_iter()
                    .enumerate()
                    .map(|(i, text)| {
                        let group = groups.get(i).filter(|g| !g.is_empty()).cloned();
                        let on_click = clicks.get(i).filter(|c| !c.is_empty()).cloned();
                        (text, group, on_click)
                    })
                    .collect();
                sh.borrow_mut()
                    .statusline_publishes
                    .push(StatuslinePublishReq { win, name, cells });
                Ok(())
            },
        )?,
    )?;
    // `btv._statusline_invalidate(name)`: mark a custom segment dirty. The server
    // re-renders it (per window) after the current input settles, with a fresh
    // window mirror — so an invalidate fired from an autocmd that ran before the
    // window/focus transition still renders against the post-transition state.
    let sh = shared.clone();
    btv.set(
        "_statusline_invalidate",
        lua.create_function(move |_, name: String| {
            sh.borrow_mut().statusline_invalidates.push(name);
            Ok(())
        })?,
    )?;

    // `btv._snippet_setup(next, prev)`: queue the tabstop-jump key configuration
    // ([`SnippetSetupReq`]) for the native snippet engine. Each is a list of vim
    // notation strings; empty keeps the built-in default (`<Tab>` / `<S-Tab>`).
    let sh = shared.clone();
    btv.set(
        "_snippet_setup",
        lua.create_function(move |_, (next, prev): (Vec<String>, Vec<String>)| {
            sh.borrow_mut()
                .snippet_setups
                .push(SnippetSetupReq { next, prev });
            Ok(())
        })?,
    )?;
    // `btv._snippet_add(ft, triggers, bodies)`: register string-body snippets for a
    // filetype ([`SnippetAddReq`]); the server stores them for the `snippets`
    // completion source. The Lua wrapper validates shapes and rejects function bodies.
    let sh = shared.clone();
    btv.set(
        "_snippet_add",
        lua.create_function(
            move |_, (filetype, triggers, bodies): (String, Vec<String>, Vec<String>)| {
                sh.borrow_mut().snippet_adds.push(SnippetAddReq {
                    filetype,
                    triggers,
                    bodies,
                });
                Ok(())
            },
        )?,
    )?;
    // `btv._snippet_expand(body)`: queue a snippet body to expand at the cursor; the
    // server parses and expands it via `Editor::expand_snippet` after the chunk.
    let sh = shared.clone();
    btv.set(
        "_snippet_expand",
        lua.create_function(move |_, body: String| {
            sh.borrow_mut().snippet_expands.push(body);
            Ok(())
        })?,
    )?;
    // `btv._picker_push(gen, labels, keys, paths, rows, cols, layouts, hls, lows)`: queue a BATCH
    // of streamed picker candidates ([`PickerPush`]) — parallel arrays, stamped with
    // the run `gen`eration. Batching keeps a 100k-result stream to ~one bridge
    // crossing per source chunk instead of one per item. `paths` (and, for the
    // `"location"` kind, `rows` / `cols` — all 0-based) are present only when the
    // picker carries a preview pane; an empty `paths[i]` means that row has no
    // target. `layouts` is present only for a source pushing two-column rows
    // (live_grep): a flat run of four ints per row — head length, match start, match
    // end and pinned-tag length, all char offsets into the label. `hls` is present only for a source painting
    // its rows: one highlight-group name per row, `""` for an unpainted one. `lows` is
    // present only for a source that deprioritized some row: one boolean per row. The server
    // drops a batch whose `gen` is behind the live query and feeds the rest into the
    // open picker.
    let sh = shared.clone();
    // `(gen, labels, keys, paths, rows, cols, layouts, hls, lows)` — the parallel-array
    // push batch; `paths`/`rows`/`cols` are `Some` only for a preview-carrying picker,
    // `layouts` only for a two-column source, `hls` only for a painting one and `lows`
    // only for one that deprioritized a row.
    type PushArgs = (
        u64,
        Vec<String>,
        Vec<usize>,
        Option<Vec<String>>,
        Option<Vec<usize>>,
        Option<Vec<usize>>,
        Option<Vec<u32>>,
        Option<Vec<String>>,
        Option<Vec<bool>>,
    );
    btv.set(
        "_picker_push",
        lua.create_function(
            move |_, (gen, labels, keys, paths, rows, cols, layouts, hls, lows): PushArgs| {
                let mut sh = sh.borrow_mut();
                sh.picker_pushes.reserve(labels.len());
                for (i, (label, key)) in labels.into_iter().zip(keys).enumerate() {
                    let preview = paths.as_ref().and_then(|ps| {
                        let path = ps.get(i)?;
                        if path.is_empty() {
                            return None;
                        }
                        let loc = match (rows.as_ref(), cols.as_ref()) {
                            (Some(rs), Some(cs)) => Some((*rs.get(i)?, *cs.get(i)?)),
                            _ => None,
                        };
                        Some(PreviewPush {
                            path: path.clone(),
                            loc,
                        })
                    });
                    // Four ints per row, flat. An all-zero quad is the "plain row"
                    // sentinel — a source mixing shaped and unshaped rows still ships a
                    // dense array, and a zero head with a zero-length match says nothing.
                    let layout = layouts
                        .as_ref()
                        .and_then(|ls| {
                            let at = i * 4;
                            Some((
                                *ls.get(at)?,
                                *ls.get(at + 1)?,
                                *ls.get(at + 2)?,
                                *ls.get(at + 3)?,
                            ))
                        })
                        .filter(|&(h, s, e, t)| h != 0 || s != 0 || e != 0 || t != 0);
                    // One group name per row; `""` is the "unpainted" sentinel that keeps
                    // the array dense when only some rows carry a group.
                    let hl = hls
                        .as_ref()
                        .and_then(|hs| hs.get(i))
                        .filter(|h| !h.is_empty())
                        .cloned();
                    let low = lows.as_ref().and_then(|ls| ls.get(i)).copied() == Some(true);
                    sh.picker_pushes.push(PickerPush {
                        gen,
                        label,
                        key,
                        preview,
                        layout,
                        hl,
                        low,
                    });
                }
                Ok(())
            },
        )?,
    )?;
    // `btv._picker_finish(gen)`: the source's `done()` for generation `gen` — the
    // server settles the picker (a query that matched nothing clears its stale
    // rows; one that matched already swapped them in via `_picker_push`).
    let sh = shared.clone();
    btv.set(
        "_picker_finish",
        lua.create_function(move |_, gen: u64| {
            sh.borrow_mut().picker_finishes.push(gen);
            Ok(())
        })?,
    )?;
    // `btv._picker_action(name)`: a `picker`-bucket keymap fired the named picker
    // action (next / prev / confirm / cancel / preview scroll / query edit); the
    // server applies it to the open picker via `Editor::apply_picker_action`. The
    // default `picker` maps in `prelude/picker.lua` call this; a user override does
    // too (or runs anything else). Queued so it drains in the same convergence as the
    // keystroke that fired it.
    let sh = shared.clone();
    btv.set(
        "_picker_action",
        lua.create_function(move |_, name: String| {
            sh.borrow_mut().picker_actions.push(name);
            Ok(())
        })?,
    )?;
    // `btv._select_action(name)`: a `select`-bucket keymap fired the named action
    // (next / prev / first / last / confirm / cancel) on the open `btv.ui.select`
    // list; the server applies it via `Editor::apply_select_action`. The select-mode
    // sibling of `btv._picker_action`.
    let sh = shared.clone();
    btv.set(
        "_select_action",
        lua.create_function(move |_, name: String| {
            sh.borrow_mut().select_actions.push(name);
            Ok(())
        })?,
    )?;
    // `btv._view_action(name)`: a view buffer-local keymap fired the named action
    // (`confirm`) on the focused `btv.view` buffer; the server applies it via
    // `Editor::apply_view_action`. (Navigation is ordinary normal-mode motion now.)
    let sh = shared.clone();
    btv.set(
        "_view_action",
        lua.create_function(move |_, name: String| {
            sh.borrow_mut().view_actions.push(name);
            Ok(())
        })?,
    )?;
    // `btv._qf_action(name)`: a `FileType qf` buffer-local keymap fired the named
    // action (`jump`) on the focused quickfix / location-list display buffer; the
    // server applies it via `Editor::apply_qf_action`. This carries vim's
    // buffer-local quickfix `<CR>` (formerly a hard-coded `input()` branch).
    let sh = shared.clone();
    btv.set(
        "_qf_action",
        lua.create_function(move |_, name: String| {
            sh.borrow_mut().qf_actions.push(name);
            Ok(())
        })?,
    )?;
    // `btv._cmdline_action(name)`: a `cmdline`-bucket (`'c'`) keymap fired the named
    // action (cancel / submit / backspace / delete / cursor motion / history /
    // insert_register) on the open command line; the server applies it via
    // `Editor::apply_cmdline_action`. The command-line sibling of `btv._picker_action`.
    let sh = shared.clone();
    btv.set(
        "_cmdline_action",
        lua.create_function(move |_, name: String| {
            sh.borrow_mut().cmdline_actions.push(name);
            Ok(())
        })?,
    )?;
    // `btv._helix_action(name, count?)`: a `helix`-bucket (`'h'`) keymap fired the
    // named Helix verb (goto/space menus, insert entry, the selection verbs); the
    // server applies it via `Editor::apply_helix_action`. The Helix sibling of
    // `btv._select_action`; `count` is the optional map count (usually nil).
    let sh = shared.clone();
    btv.set(
        "_helix_action",
        lua.create_function(move |_, (name, count): (String, Option<i64>)| {
            sh.borrow_mut()
                .helix_actions
                .push((name, count.map(|c| c.max(0) as usize)));
            Ok(())
        })?,
    )?;

    // `btv._cmdline_open(kind, text)`: open the `:` / `/` / `?` line prefilled with
    // `text` from any mode (`btv.cmdline.open`); the server applies it via
    // `Editor::open_cmdline`.
    let sh = shared.clone();
    btv.set(
        "_cmdline_open",
        lua.create_function(move |_, (kind, text): (String, String)| {
            sh.borrow_mut().cmdline_opens.push((kind, text));
            Ok(())
        })?,
    )?;

    // `btv._modeless_action(name)`: a modeless key fired a named verb (copy, cut,
    // paste, undo, select_all, …); the server applies it via
    // `Editor::apply_modeless_action`. The modeless sibling of `btv._helix_action`.
    let sh = shared.clone();
    btv.set(
        "_modeless_action",
        lua.create_function(move |_, name: String| {
            sh.borrow_mut().modeless_actions.push(name);
            Ok(())
        })?,
    )?;

    // `btv._decor_register()`: a `btv.decor.provider` was registered — flip the live
    // gate so the server starts dispatching viewport-change signals to providers.
    // While it stays unset the server skips the whole off-tick decor path (never even
    // slices the visible lines), so the common no-provider config pays nothing on
    // scroll. Phase 2 of `btv.decor`.
    let sh = shared.clone();
    btv.set(
        "_decor_register",
        lua.create_function(move |_, ()| {
            sh.borrow_mut().decor_active = true;
            Ok(())
        })?,
    )?;

    // `btv._key_pending_register()`: an `btv.on_key_pending` listener was registered —
    // flip the live gate so the server starts computing + pushing the pending-key
    // signal on each input batch. While it stays unset the server never walks the
    // trie for continuations or re-enters Lua, so the common no-which-key config pays
    // nothing per keystroke. The pending-key (which-key / showcmd) oracle.
    let sh = shared.clone();
    btv.set(
        "_key_pending_register",
        lua.create_function(move |_, ()| {
            sh.borrow_mut().key_pending_active = true;
            Ok(())
        })?,
    )?;

    // `btv._decor_publish(ns, gen, win, buf, marks)`: queue the marks a provider
    // published for one window's viewport ([`DecorPublish`]), stamped with the viewport
    // `gen`. `marks` is a list of per-mark tables in **buffer** 0-based coordinates,
    // each carrying the same split payload `btv._extmark_set` takes for a directly
    // placed mark — `{ row, col, end_row?, end_col?, hl_group?, priority,
    // decoration?, right_gravity, end_right_gravity }` — because a provider's marks ARE
    // extmarks (the Lua side validated them with the shared `btv._extmark_split_opts`,
    // so `decoration` lowers through the very same [`virt_decor_from_table`]). The
    // server gen-gates the batch (drops it if the window scrolled past since the
    // dispatch), then clears the provider's `ns` on `buf` and re-sets these marks into
    // the extmark layer (a republish replaces the prior viewport's marks wholesale).
    type DecorPublishArgs = (u32, u64, u64, u64, Vec<Table>);
    let sh = shared.clone();
    btv.set(
        "_decor_publish",
        lua.create_function(move |_, (ns, gen, win, buf, marks): DecorPublishArgs| {
            plugin_ns(ns, "btv.decor publish")?;
            let marks = marks
                .into_iter()
                .map(|m| {
                    let decor = match m.get::<Option<Table>>("decoration")? {
                        Some(t) => virt_decor_from_table(&t)?.map(Box::new),
                        None => None,
                    };
                    Ok(DecorMark {
                        row: m.get("row")?,
                        col: m.get("col")?,
                        end_row: m.get("end_row")?,
                        end_col: m.get("end_col")?,
                        hl_group: m.get("hl_group")?,
                        priority: m.get::<Option<u32>>("priority")?,
                        decor,
                        right_gravity: m.get::<Option<bool>>("right_gravity")?.unwrap_or(true),
                        end_right_gravity: m
                            .get::<Option<bool>>("end_right_gravity")?
                            .unwrap_or(false),
                    })
                })
                .collect::<mlua::Result<Vec<_>>>()?;
            sh.borrow_mut().decor_publishes.push(DecorPublish {
                ns,
                gen,
                win,
                buf,
                marks,
            });
            Ok(())
        })?,
    )?;

    // `btv._decor_invalidate(win, buf)`: `btv.decor.invalidate` — "the data my provider
    // draws from changed, wake it" for a scope the viewport detector can't see move
    // (blame that came back off a promise, a toggled setting). Both `nil` ⇒ every
    // visible window; `win` ⇒ that window; `buf` ⇒ every window showing that buffer.
    // The server lowers it onto `Editor::invalidate_decor`, which drops the cached
    // viewport key so the next recompute re-queues the window with a fresh generation
    // (and the ordinary stale-drop discards any publish still in flight from the run
    // it supersedes).
    let sh = shared.clone();
    btv.set(
        "_decor_invalidate",
        lua.create_function(move |_, (win, buf): (Option<u64>, Option<u64>)| {
            sh.borrow_mut()
                .decor_invalidations
                .push(DecorInvalidate { win, buf });
            Ok(())
        })?,
    )?;

    // `btv._confirm(label, accelerators, default, cb_id)`: queue a `vim.fn.confirm`
    // button dialog ([`ConfirmReq`]). The server opens the command line as a
    // single-key confirm prompt showing `label`; a keypress matching one of
    // `accelerators` (or `<CR>` → `default`, `<Esc>` → 0) resolves it, firing
    // `btv._cb_fns[cb_id]` with the chosen 1-based index to resume the blocked
    // `vim.fn.confirm` call.
    let sh = shared.clone();
    btv.set(
        "_confirm",
        lua.create_function(
            move |_, (label, accelerators, default, cb_id): (String, Vec<String>, i64, u64)| {
                sh.borrow_mut().confirms.push(ConfirmReq {
                    label,
                    accelerators,
                    default,
                    cb_id,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._ui_opener()`: the OS file/URL opener argv prefix `btv.ui.open` spawns
    // (via `btv.run`), chosen by platform — `open` on macOS, `explorer` on Windows,
    // `xdg-open` elsewhere. The path is appended by the Lua wrapper.
    btv.set(
        "_ui_opener",
        lua.create_function(|_, ()| {
            Ok(match std::env::consts::OS {
                "macos" => vec!["open".to_string()],
                "windows" => vec!["explorer".to_string()],
                _ => vec!["xdg-open".to_string()],
            })
        })?,
    )?;

    // `btv._substitute(input, pat, sub, flags)`: the engine behind
    // `vim.fn.substitute` — a real vim-regex substitution (vim's magic dialect +
    // replacement syntax, NOT bemtvi's standard-regex `/` search). An invalid or
    // unsupported pattern raises (fail loud), never a fake identity result.
    btv.set(
        "_substitute",
        lua.create_function(
            |_, (input, pat, sub, flags): (String, String, String, String)| {
                vimregex::substitute(&input, &pat, &sub, &flags).map_err(mlua::Error::RuntimeError)
            },
        )?,
    )?;

    // `btv._set_reg(name, text, linewise, append)`: queue a [`RegisterSetOp`] for
    // the server to apply to the editor's register file after the chunk — the
    // write half of `vim.fn.setreg`. The Lua wrapper has already rejected
    // read-only specials, resolved an uppercase name / `a` flag into `append`,
    // and written through the `btv._registers` mirror for read-after-write within
    // the chunk; this only records the deferred write.
    let sh = shared.clone();
    btv.set(
        "_set_reg",
        lua.create_function(
            move |_, (name, text, linewise, append): (String, String, bool, bool)| {
                let name = name.chars().next().unwrap_or('"');
                sh.borrow_mut().reg_ops.push(RegisterSetOp {
                    name,
                    text,
                    linewise,
                    append,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._clipboard_op(id, kind, text, linewise)`: queue a [`ClipboardOp`] — `kind`
    // `"read"`, or `"write"` with `text` — whose result settles callback `id`. The Lua
    // `btv.clipboard` wrappers register the callback and build the promise.
    let sh = shared.clone();
    btv.set(
        "_clipboard_op",
        lua.create_function(
            move |_, (id, kind, text, linewise): (u64, String, Option<String>, bool)| {
                let kind = match kind.as_str() {
                    "read" => ClipboardOpKind::Read,
                    "write" => ClipboardOpKind::Write {
                        text: text.unwrap_or_default(),
                        linewise,
                    },
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "btv._clipboard_op: unknown kind {other:?}"
                        )))
                    }
                };
                sh.borrow_mut().clipboard_ops.push(ClipboardOp { id, kind });
                Ok(())
            },
        )?,
    )?;

    // `btv._set_qflist(items, lines, efm, action, title)`: queue a [`QfSetOp`] for
    // the server to apply to the editor's quickfix list after the chunk — the
    // write half of `vim.fn.setqflist`. `items` is an array of entry dicts (the
    // structured form) or nil; `lines` is an array of strings parsed against `efm`
    // (the `{lines=…}` form) or nil. The Lua wrapper normalizes the public
    // `setqflist(list, action, what)` signature down to these positionals.
    let sh = shared.clone();
    btv.set(
        "_set_qflist",
        lua.create_function(
            move |_, (items, lines, efm, action, title, loclist_win, named): QfSetArgs| {
                let items = match items {
                    Some(tbl) => {
                        let mut out = Vec::with_capacity(tbl.raw_len());
                        for pair in tbl.sequence_values::<mlua::Table>() {
                            out.push(qf_item_from_table(&pair?)?);
                        }
                        Some(out)
                    }
                    None => None,
                };
                let lines = match lines {
                    Some(tbl) => {
                        let mut out = Vec::with_capacity(tbl.raw_len());
                        for s in tbl.sequence_values::<String>() {
                            out.push(s?);
                        }
                        Some(out)
                    }
                    None => None,
                };
                // Default action is `' '` (new list); a non-empty arg's first char.
                let action = action.and_then(|a| a.chars().next()).unwrap_or(' ');
                sh.borrow_mut().sequenced.push(Sequenced::QfSet(QfSetOp {
                    items,
                    lines,
                    efm,
                    action,
                    title,
                    open: false,
                    goto_first: false,
                    loclist_win,
                    send: false,
                    named,
                }));
                Ok(())
            },
        )?,
    )?;

    // `btv._qf_populate(lines, efm, title, open, jump)`: the `:make`/`:grep`
    // completion path. Like `btv._set_qflist` with a raw-lines payload, but it also
    // carries the post-populate window/jump behavior vim's `:make` adds — open the
    // quickfix window iff there are entries (`open`), then jump to the first valid
    // one (`jump`, suppressed by a `!`). The async producer's `on_exit` calls it
    // with the child's combined output already split into lines.
    let sh = shared.clone();
    btv.set(
        "_qf_populate",
        lua.create_function(
            move |_,
                  (lines, efm, title, open, jump, loclist_win): (
                Vec<String>,
                String,
                String,
                bool,
                bool,
                Option<u64>,
            )| {
                sh.borrow_mut().sequenced.push(Sequenced::QfSet(QfSetOp {
                    items: None,
                    lines: Some(lines),
                    efm: Some(efm),
                    action: ' ',
                    title: Some(title),
                    open,
                    goto_first: jump,
                    loclist_win,
                    send: false,
                    named: None,
                }));
                Ok(())
            },
        )?,
    )?;

    // `btv._list_send(items, title, action, to_qf)`: queue a [`QfSetOp`] routed through
    // [`Editor::list_send`] — the "send/add these results to a list" actions behind
    // `btv.qf.{send,add}_to_{loc,qf}list` (the picker's quickfix-style sinks). Honors
    // `'qfdock'`: a dock tab (bemtvi) or a split (vim/telescope). `action` is `" "`
    // (send / new) or `"a"` (add / append); `to_qf` targets the global quickfix list
    // (encoded as `loclist_win = None`) vs a location list (`Some(0)`). `items` is an
    // array of entry dicts.
    let sh = shared.clone();
    btv.set(
        "_list_send",
        lua.create_function(
            move |_,
                  (items, title, action, to_qf): (
                mlua::Table,
                Option<String>,
                Option<String>,
                bool,
            )| {
                let mut out = Vec::with_capacity(items.raw_len());
                for pair in items.sequence_values::<mlua::Table>() {
                    out.push(qf_item_from_table(&pair?)?);
                }
                let action = action.and_then(|a| a.chars().next()).unwrap_or(' ');
                sh.borrow_mut().sequenced.push(Sequenced::QfSet(QfSetOp {
                    items: Some(out),
                    lines: None,
                    efm: None,
                    action,
                    title,
                    open: false,
                    goto_first: false,
                    loclist_win: if to_qf { None } else { Some(0) },
                    send: true,
                    named: None,
                }));
                Ok(())
            },
        )?,
    )?;

    // `btv._named_list_show(name)` / `btv._named_list_drop(name)`: queue a
    // [`NamedListOp`] for the server to run after the chunk (and after the
    // `QfSetOp`s, so a show sees the refresh queued just before it). `show` opens or
    // focuses the named list's bottom-dock tab; `drop` forgets the core list and
    // closes its tab. The `kind = "list"` half of `btv.qf.show` / `btv.qf.drop`.
    let sh = shared.clone();
    btv.set(
        "_named_list_show",
        lua.create_function(move |_, name: String| {
            sh.borrow_mut()
                .sequenced
                .push(Sequenced::NamedList(NamedListOp::Show(name)));
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_named_list_drop",
        lua.create_function(move |_, name: String| {
            sh.borrow_mut()
                .sequenced
                .push(Sequenced::NamedList(NamedListOp::Drop(name)));
            Ok(())
        })?,
    )?;

    // `btv._btv_set_ts_query(lang, name, text|nil)`: the native query setter behind
    // `btv.treesitter.set_query`. Queues a [`TsOp::SetQuery`] the server pushes
    // straight to the engine — no Lua merge/resolution. `nil` text drops the override.
    let sh = shared.clone();
    btv.set(
        "_btv_set_ts_query",
        lua.create_function(
            move |_, (lang, name, text): (String, String, Option<String>)| {
                sh.borrow_mut()
                    .ts_ops
                    .push(TsOp::SetQuery { lang, name, text });
                Ok(())
            },
        )?,
    )?;

    // `btv._picker_set_scorer(src|nil)`: the native setter behind
    // `btv.picker.scorer`. `src` is Lua *source* rather than a function because
    // the re-ranker runs in the bounded compute sandbox — a separate VM, and a
    // closure cannot cross between VMs. `nil` clears it.
    let sh = shared.clone();
    btv.set(
        "_picker_set_scorer",
        lua.create_function(move |_, src: Option<String>| {
            sh.borrow_mut().picker_scorer = Some(src);
            Ok(())
        })?,
    )?;

    // `btv._decor_set_expr(src|nil)`: the native setter behind `btv.decor.expr`.
    // Source rather than a function, and a *block* rather than an expression —
    // the paint runs in the sandbox, and a per-line paint loops over matches.
    let sh = shared.clone();
    btv.set(
        "_decor_set_expr",
        lua.create_function(move |_, src: Option<String>| {
            sh.borrow_mut().decor_expr = Some(src);
            Ok(())
        })?,
    )?;

    // `btv._complete_set_scorer(src|nil)`: the native setter behind
    // `btv.complete.scorer`. Source rather than a function, for the same reason
    // `btv.picker.scorer` takes source: the expression runs in the sandbox.
    let sh = shared.clone();
    btv.set(
        "_complete_set_scorer",
        lua.create_function(move |_, src: Option<String>| {
            sh.borrow_mut().complete_scorer = Some(src);
            Ok(())
        })?,
    )?;

    // `btv._qf_set_text(src|nil)`: the native setter behind `btv.qf.text`. Source
    // rather than a function, for the same reason `btv.picker.scorer` takes
    // source: the expression runs in the sandbox, a separate VM.
    let sh = shared.clone();
    btv.set(
        "_qf_set_text",
        lua.create_function(move |_, src: Option<String>| {
            sh.borrow_mut().qf_text = Some(src);
            Ok(())
        })?,
    )?;

    // `btv._qf_set_parse(src|nil)`: the native setter behind `btv.qf.parse`. A
    // *block* rather than an expression — a parser matches, then builds a record.
    let sh = shared.clone();
    btv.set(
        "_qf_set_parse",
        lua.create_function(move |_, src: Option<String>| {
            sh.borrow_mut().qf_parse = Some(src);
            Ok(())
        })?,
    )?;

    // `btv._fold_set_text(src|nil)`: the native setter behind `btv.fold.text`.
    // Source rather than a function, for the same reason `btv.picker.scorer` takes
    // source: the expression runs in the sandbox, a separate VM.
    let sh = shared.clone();
    btv.set(
        "_fold_set_text",
        lua.create_function(move |_, src: Option<String>| {
            sh.borrow_mut().fold_text = Some(src);
            Ok(())
        })?,
    )?;

    // `btv._filetype_set_detect(src|nil)` / `btv._indent_set_expr(src|nil)`: the
    // native setters behind `btv.filetype.detect` and `btv.indent.expr`. Source,
    // not functions — both run in the sandbox, a separate VM.
    let sh = shared.clone();
    btv.set(
        "_filetype_set_detect",
        lua.create_function(move |_, src: Option<String>| {
            sh.borrow_mut().filetype_detect = Some(src);
            Ok(())
        })?,
    )?;
    let sh = shared.clone();
    btv.set(
        "_indent_set_expr",
        lua.create_function(move |_, src: Option<String>| {
            sh.borrow_mut().indent_expr = Some(src);
            Ok(())
        })?,
    )?;

    // `btv._ts_highlight(lang, text, cb_id)`: the native highlighter behind the
    // promise `btv.treesitter.highlight`. Queues a [`TsOp::Highlight`] the server
    // runs through the off-buffer tree-sitter path (injections included) and settles
    // `cb_id` with the resulting spans. Lets a plugin token-colour a snippet — the
    // help window's `>lua` code blocks — with no buffer.
    let sh = shared.clone();
    btv.set(
        "_ts_highlight",
        lua.create_function(move |_, (lang, text, cb_id): (String, String, u64)| {
            sh.borrow_mut()
                .ts_ops
                .push(TsOp::Highlight { lang, text, cb_id });
            Ok(())
        })?,
    )?;

    // `btv._ts_query(buf, query, first, last, cb_id)`: the native call behind the
    // promise `btv.treesitter.query`. `first`/`last` are both nil (whole buffer) or
    // both 0-based rows, `last` exclusive; the prelude wrapper has validated them.
    let sh = shared.clone();
    btv.set(
        "_ts_query",
        lua.create_function(
            move |_,
                  (buf, query, first, last, cb_id): (
                u64,
                String,
                Option<usize>,
                Option<usize>,
                u64,
            )| {
                let rows = first.zip(last);
                sh.borrow_mut().ts_ops.push(TsOp::Query {
                    buf,
                    query,
                    rows,
                    cb_id,
                });
                Ok(())
            },
        )?,
    )?;

    // `btv._ts_reload(lang)`: the native call behind `btv.treesitter.reload`.
    let sh = shared.clone();
    btv.set(
        "_ts_reload",
        lua.create_function(move |_, lang: String| {
            sh.borrow_mut().ts_ops.push(TsOp::Reload { lang });
            Ok(())
        })?,
    )?;

    // `btv._ts_installed(cb_id)`: the native lister behind the promise
    // `btv.treesitter.installed`.
    let sh = shared.clone();
    btv.set(
        "_ts_installed",
        lua.create_function(move |_, cb_id: u64| {
            sh.borrow_mut().ts_ops.push(TsOp::Installed { cb_id });
            Ok(())
        })?,
    )?;

    // `btv._filetype_of_path(path)`: the filetype `path`'s name says, behind
    // `btv.filetype.match`. Pure: nothing is read.
    btv.set(
        "_filetype_of_path",
        // A Lua string, not a `String`: a name on disk needn't be UTF-8. The rules only
        // compare against ASCII, so the lossy spelling reaches the same verdict.
        lua.create_function(move |_, path: mlua::LuaString| {
            let path = path.to_string_lossy();
            Ok(bemtvi_core::language_of_path(Some(std::path::Path::new(&path))).map(str::to_owned))
        })?,
    )?;

    // `btv._ts_fragment_context(lang, templates)`: the native setter behind
    // `btv.treesitter.fragment_context`. Queues a [`TsOp::SetFragmentContext`] the
    // server hands to the engine's fragment highlighter (the LSP doc-block path).
    let sh = shared.clone();
    btv.set(
        "_ts_fragment_context",
        lua.create_function(move |_, (lang, templates): (String, Vec<String>)| {
            sh.borrow_mut()
                .ts_ops
                .push(TsOp::SetFragmentContext { lang, templates });
            Ok(())
        })?,
    )?;

    // `btv._textobject_map(lhs, capture|nil)`: the native setter behind
    // `btv.textobject.map`. Queues a [`TextObjectOp`] the server applies to the
    // editor's text-object registry — bind `lhs` (`"il"`, `"af"`) to the exact
    // `textobjects.scm` capture, or unbind with `nil`. The prelude wrapper validates
    // `lhs` (a 2-char `i`/`a` + key sequence) before calling this.
    let sh = shared.clone();
    btv.set(
        "_textobject_map",
        lua.create_function(move |_, (lhs, capture): (String, Option<String>)| {
            sh.borrow_mut()
                .textobject_ops
                .push(TextObjectOp { lhs, capture });
            Ok(())
        })?,
    )?;

    // `vim.regex(pat)`: compile a vim pattern into a regex object exposing
    // `:match_str(text)` -> (start, end) byte offsets or nil. Same vim-magic
    // dialect as `vim.fn.substitute`; an invalid pattern raises.
    vim.set(
        "regex",
        lua.create_function(|_, pat: String| {
            Ok(LuaRegex {
                re: vimregex::compile(&pat).map_err(mlua::Error::RuntimeError)?,
            })
        })?,
    )?;

    // `btv._regex(pat, opts?)`: compile a pattern into the regex object backing
    // `btv.regex` (the documented Lua wrapper in the prelude). A compiled
    // `BtvRegex` userdata exposing `:find`/`:match`/`:gmatch`/`:gsub`/`:test`.
    // Defaults to the Rust `regex` crate (`engine = "pcre"`); `engine = "vim"` /
    // `plain` select the other engines.
    btv.set(
        "_regex",
        lua.create_function(|_, (pat, opts): (String, Option<Table>)| {
            crate::search::BtvRegex::compile(&pat, opts.as_ref())
        })?,
    )?;

    // The `btv.glob.*` primitives. The documented surface is the Lua wrapper in
    // `prelude/glob.lua`; these are the private bridges over the canonical engine in
    // `bemtvi_core::glob`, which parses the glob with `globset`, translates it to regex
    // source, and caches the compiled `regex::bytes::Regex` — so matching in a loop
    // costs one parse total. Pure Rust, available on every build (native + wasm).
    //
    // `btv._glob(pattern, opts?)` -> a compiled `LuaGlob` userdata (`:test`/`:regex`/
    // `:pattern`). An invalid pattern raises.
    btv.set(
        "_glob",
        lua.create_function(|_, (pattern, opts): (mlua::Value, Option<Table>)| {
            let pattern = crate::glob::pattern("btv.glob.compile", &pattern)?;
            crate::glob::LuaGlob::compile(&pattern, opts.as_ref())
        })?,
    )?;
    // `btv._gitignore(text)` -> (matcher, errors): one ignore file compiled with
    // ripgrep's semantics (`crate::gitignore`), plus the messages for any line it had
    // to skip.
    btv.set(
        "_gitignore",
        lua.create_function(|_, text: mlua::Value| {
            let text = crate::glob::candidate("btv.fs.gitignore", "text", &text)?;
            crate::gitignore::LuaGitignore::compile(&text.to_string_lossy())
        })?,
    )?;
    // `btv._glob_set(patterns, opts?)` -> a compiled `LuaGlobSet` userdata testing a
    // path against every pattern in one `RegexSet` pass (`:test`/`:matches`).
    btv.set(
        "_glob_set",
        lua.create_function(|_, (patterns, opts): (Vec<mlua::Value>, Option<Table>)| {
            let patterns = patterns
                .iter()
                .enumerate()
                .map(|(i, p)| crate::glob::pattern(&format!("btv.glob.set: pattern #{}", i + 1), p))
                .collect::<mlua::Result<Vec<String>>>()?;
            crate::glob::LuaGlobSet::compile(patterns, opts.as_ref())
        })?,
    )?;
    // `btv._glob_match(pattern, path, opts?)` -> boolean: the one-shot match, straight
    // through the core's cache (no userdata round-trip for a single test). The path is
    // matched as BYTES, so a name that is not valid UTF-8 answers by its real bytes.
    btv.set(
        "_glob_match",
        lua.create_function(
            |_, (pattern, path, opts): (mlua::Value, mlua::Value, Option<Table>)| {
                let pattern = crate::glob::pattern("btv.glob.match", &pattern)?;
                let path = crate::glob::candidate("btv.glob.match", "path", &path)?;
                let opts = crate::glob::opts_from_table(opts.as_ref())?;
                bemtvi_core::glob::is_match(&pattern, &*path.as_bytes(), &opts)
                    .map_err(|e| mlua::Error::runtime(format!("btv.glob: {e}")))
            },
        )?,
    )?;
    // `btv._glob_to_regex(pattern, opts?)` -> the regex source `pattern` translates to,
    // without compiling or caching it. Introspection, and for handing the translation
    // to another engine.
    btv.set(
        "_glob_to_regex",
        lua.create_function(|_, (pattern, opts): (mlua::Value, Option<Table>)| {
            let pattern = crate::glob::pattern("btv.glob.to_regex", &pattern)?;
            let opts = crate::glob::opts_from_table(opts.as_ref())?;
            bemtvi_core::glob::to_regex(&pattern, &opts)
                .map_err(|e| mlua::Error::runtime(format!("btv.glob: {e}")))
        })?,
    )?;
    // `btv._glob_is_glob(s)` -> boolean: does `s` carry a glob metacharacter (i.e. is
    // it a pattern rather than a plain path)? The one canonical predicate. Every
    // metacharacter is ASCII, so this answers for a non-UTF-8 name too.
    btv.set(
        "_glob_is_glob",
        lua.create_function(|_, s: mlua::Value| {
            let s = crate::glob::candidate("btv.glob.is_glob", "value", &s)?;
            Ok(bemtvi_core::glob::is_glob(&*s.as_bytes()))
        })?,
    )?;
    // `btv._glob_split(list)` -> a list of patterns: split one comma-separated line of
    // globs, ignoring commas inside `{…}` alternation. Bridged rather than written in
    // Lua so the picker's core-side badge count and its Lua-side filter split the same
    // line the same way.
    btv.set(
        "_glob_split",
        lua.create_function(|_, s: mlua::Value| {
            let s = crate::glob::candidate("btv.glob.split", "list", &s)?;
            Ok(bemtvi_core::glob::split_patterns(&s.to_string_lossy()))
        })?,
    )?;

    // `btv._json_decode(str)`: parse a JSON document into the equivalent Lua value
    // (objects -> string-keyed tables, arrays -> sequences, `null` -> nil). Backs
    // `vim.json.decode`; raises on malformed input, matching neovim. The config
    // path that reaches for it is rust_analyzer's `root_dir`, decoding the
    // `cargo metadata` output to read `workspace_root`.
    btv.set(
        "_json_decode",
        lua.create_function(|lua, text: String| {
            let value: serde_json::Value =
                serde_json::from_str(&text).map_err(mlua::Error::external)?;
            json_to_lua(lua, &value)
        })?,
    )?;

    // `btv._json_encode(value[, opts])`: serialize a Lua value to a JSON string, using
    // the same array-vs-object rule as [`lua_to_rmpv`]. `opts.pretty` (default false)
    // emits a 2-space-indented, multi-line document instead of the compact one-liner —
    // for human-readable / diff-friendly files, so a plugin needn't hand-roll its own
    // pretty printer. Backs `btv.json.encode` / `vim.json.encode`.
    btv.set(
        "_json_encode",
        lua.create_function(|_, (value, opts): (mlua::Value, Option<mlua::Table>)| {
            let pretty = match &opts {
                Some(t) => t.get::<Option<bool>>("pretty")?.unwrap_or(false),
                None => false,
            };
            let json = lua_to_json(&value)?;
            let out = if pretty {
                serde_json::to_string_pretty(&json)
            } else {
                serde_json::to_string(&json)
            };
            out.map_err(mlua::Error::external)
        })?,
    )?;

    // ----- additional vim.fn (process / PATH) ---------------------------------
    // `vim.fn.getpid()`: this (editor) process's id.
    func.set(
        "getpid",
        lua.create_function(|_, ()| Ok(std::process::id() as i64))?,
    )?;

    Ok(())
}

// ===== btv.fs helpers ========================================================
// The `btv._fs_op` bridge above parses its job table into a typed [`FsJob`] here, and
// the runtime marshals the op's [`FsValue`] result back through `fs_stat_table`. The
// op itself runs OFF the tick (the event-loop actor / daemon leg) via
// [`crate::run_fs_job`] — the per-op semantics live there now, not inline.

/// Parse a `btv._fs_op` job table `{ op = "<name>", … }` into a typed [`FsJob`].
/// An unknown `op`, or a field the op requires that is missing / the wrong type,
/// fails loud here (the scripting boundary) rather than queuing a malformed op.
fn fs_job_from_table(job: &Table) -> mlua::Result<FsJob> {
    let op: String = job.get("op")?;
    let bytes = |key: &str| -> mlua::Result<Vec<u8>> {
        let s: mlua::LuaString = job.get(key)?;
        Ok(s.as_bytes().to_vec())
    };
    let recursive =
        || -> mlua::Result<bool> { Ok(job.get::<Option<bool>>("recursive")?.unwrap_or(false)) };
    // `mode` is the Unix permission bits for `mkdir`; default 0o755 (matching
    // neovim's `mkdir` default) when the caller omits it.
    let mode = || -> mlua::Result<u32> { Ok(job.get::<Option<u32>>("mode")?.unwrap_or(0o755)) };
    Ok(match op.as_str() {
        "stat" => FsJob::Stat {
            path: job.get("path")?,
        },
        "lstat" => FsJob::Lstat {
            path: job.get("path")?,
        },
        "exists" => FsJob::Exists {
            path: job.get("path")?,
        },
        "readdir" => FsJob::Readdir {
            path: job.get("path")?,
        },
        "read" => FsJob::Read {
            path: job.get("path")?,
        },
        "read_text" => FsJob::ReadText {
            path: job.get("path")?,
            encoding: job
                .get::<Option<String>>("encoding")?
                .unwrap_or_else(|| "utf-8".to_string()),
        },
        "write" => FsJob::Write {
            path: job.get("path")?,
            data: bytes("data")?,
        },
        "append" => FsJob::Append {
            path: job.get("path")?,
            data: bytes("data")?,
        },
        "mkdir" => FsJob::Mkdir {
            path: job.get("path")?,
            recursive: recursive()?,
            mode: mode()?,
        },
        "rename" => FsJob::Rename {
            from: job.get("from")?,
            to: job.get("to")?,
        },
        "remove" => FsJob::Remove {
            path: job.get("path")?,
            recursive: recursive()?,
        },
        "copy" => FsJob::Copy {
            src: job.get("src")?,
            dst: job.get("dst")?,
            recursive: recursive()?,
        },
        "realpath" => FsJob::Realpath {
            path: job.get("path")?,
        },
        "which" => FsJob::Which {
            name: job.get("name")?,
        },
        "hash_file" => FsJob::HashFile {
            path: job.get("path")?,
            algo: job.get("algo")?,
        },
        other => {
            return Err(mlua::Error::runtime(format!(
                "btv._fs_op: unknown fs op '{other}'"
            )))
        }
    })
}

/// Parse a `btv._git_op` / `btv._local_git_op` job table `{ op = "<name>", … }` into a
/// typed [`GitJob`]. An unknown `op`, or a required field missing / the wrong type,
/// fails loud here (the scripting boundary) rather than queuing a malformed op — the
/// git twin of [`fs_job_from_table`].
fn git_job_from_table(job: &Table) -> mlua::Result<GitJob> {
    let op: String = job.get("op")?;
    Ok(match op.as_str() {
        "discover" => GitJob::Discover {
            path: job.get("path")?,
        },
        "head" => GitJob::Head {
            path: job.get("path")?,
        },
        "show" => GitJob::Show {
            file: job.get("file")?,
            rev: job.get("rev")?,
            merge_base: job.get::<Option<bool>>("merge_base")?.unwrap_or(false),
        },
        "diff_file" => GitJob::DiffFile {
            path: job.get("path")?,
            file: job.get("file")?,
            rev: job.get::<Option<String>>("rev")?,
            merge_base: job.get::<Option<bool>>("merge_base")?.unwrap_or(false),
            text: job
                .get::<Option<mlua::LuaString>>("text")?
                .map(|s| s.as_bytes().to_vec()),
        },
        "status" => GitJob::Status {
            path: job.get("path")?,
            // Absent ⇒ false: the default status never pays for the ignored dirwalk.
            ignored: job.get::<Option<bool>>("ignored")?.unwrap_or(false),
            untracked_all: job.get::<Option<bool>>("untracked_all")?.unwrap_or(false),
            rev: job.get::<Option<String>>("rev")?,
            merge_base: job.get::<Option<bool>>("merge_base")?.unwrap_or(false),
            mtime: job.get::<Option<bool>>("mtime")?.unwrap_or(false),
        },
        "blame" => GitJob::Blame {
            file: job.get("file")?,
            rev: job.get::<Option<String>>("rev")?,
        },
        "commit" => GitJob::Commit {
            path: job.get("path")?,
            rev: job.get("rev")?,
        },
        // Mutation / network verbs. Optional fields (`depth`/`branch`/`detach`/`init`/
        // `recursive`) come through as `nil` → the Rust `Option`/`bool` default when the
        // Lua caller omits them.
        "clone" => GitJob::Clone {
            url: job.get("url")?,
            dir: job.get("dir")?,
            depth: job.get::<Option<u32>>("depth")?,
            branch: job.get::<Option<String>>("branch")?,
        },
        "checkout" => GitJob::Checkout {
            dir: job.get("dir")?,
            rev: job.get("rev")?,
            detach: job.get::<Option<bool>>("detach")?.unwrap_or(false),
        },
        "fetch" => GitJob::Fetch {
            dir: job.get("dir")?,
            unshallow: job.get::<Option<bool>>("unshallow")?.unwrap_or(false),
        },
        "pull" => GitJob::Pull {
            dir: job.get("dir")?,
        },
        "submodule_update" => GitJob::SubmoduleUpdate {
            dir: job.get("dir")?,
            init: job.get::<Option<bool>>("init")?.unwrap_or(false),
            recursive: job.get::<Option<bool>>("recursive")?.unwrap_or(false),
        },
        other => {
            return Err(mlua::Error::runtime(format!(
                "btv._git_op: unknown git op '{other}'"
            )))
        }
    })
}

/// Project a [`crate::LuaStat`] into the Lua table `btv.fs.stat` resolves with.
/// Times are fractional seconds since the epoch; `ino`/`uid`/… are omitted (not
/// what a file tree needs, and `0` off unix). No `ctime` field — `LuaStat` carries
/// only modify/access times. Called from [`crate::runtime`] when marshalling an
/// [`FsValue::Stat`](crate::FsValue) back to Lua.
pub(crate) fn fs_stat_table(lua: &Lua, st: &crate::LuaStat) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("type", st.kind.as_str())?;
    t.set("size", st.size)?;
    t.set("mode", st.mode)?;
    if let Some((s, n)) = st.mtime {
        t.set("mtime", s as f64 + f64::from(n) / 1e9)?;
    }
    if let Some((s, n)) = st.atime {
        t.set("atime", s as f64 + f64::from(n) / 1e9)?;
    }
    Ok(t)
}

/// The positional arguments `btv._set_qflist` receives: `(items, lines, efm,
/// action, title, loclist_win, named)`, where `items`/`lines` are Lua arrays, the
/// next three are strings, `loclist_win` is the location-list target window
/// (`nil`/absent for the quickfix list, `0` for the current window — see
/// [`QfSetOp::loclist_win`]), and `named` is a window-independent named-list target
/// (`nil` for the quickfix / loclist routing — see [`QfSetOp::named`]).
type QfSetArgs = (
    Option<mlua::Table>,
    Option<mlua::Table>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<u64>,
    Option<String>,
);

/// Convert one `setqflist` entry dict into a [`QfItem`]. Absent keys take their
/// zero value; `valid` defaults to "has a line number" (vim's rule) when omitted.
fn qf_item_from_table(t: &Table) -> mlua::Result<QfItem> {
    let str_or =
        |k: &str| -> mlua::Result<String> { Ok(t.get::<Option<String>>(k)?.unwrap_or_default()) };
    let int_or =
        |k: &str, d: i64| -> mlua::Result<i64> { Ok(t.get::<Option<i64>>(k)?.unwrap_or(d)) };
    let i32_or = |k: &str, d: i64| -> mlua::Result<i32> {
        let n = int_or(k, d)?;
        i32::try_from(n).map_err(|_| {
            mlua::Error::runtime(format!("setqflist: entry `{k}` {n} is out of range"))
        })
    };
    let lnum = int_or("lnum", 0)?;
    let valid = match t.get::<Option<bool>>("valid")? {
        Some(v) => v,
        None => lnum > 0,
    };
    Ok(QfItem {
        filename: t.get::<Option<String>>("filename")?,
        bufnr: i32_or("bufnr", 0)?,
        module: str_or("module")?,
        lnum: lnum.max(0) as usize,
        end_lnum: int_or("end_lnum", 0)?.max(0) as usize,
        col: int_or("col", 0)?.max(0) as usize,
        end_col: int_or("end_col", 0)?.max(0) as usize,
        vcol: t.get::<Option<bool>>("vcol")?.unwrap_or(false),
        nr: i32_or("nr", -1)?,
        pattern: str_or("pattern")?,
        text: str_or("text")?,
        typ: str_or("type")?,
        valid,
    })
}

/// The Lua mirror table backing `nvim_get_hl(ns, …)` for namespace `ns`:
/// `btv._hl_defs` for the global namespace (`0`), or `btv._hl_defs_ns[ns]` for a
/// non-zero one. Both the outer `_hl_defs_ns` map and the per-namespace inner
/// table are created on first use. Keeping namespaces in separate tables (rather
/// than one flat table) is what stops a non-zero-namespace write from clobbering
/// the global definition a colorscheme set.
fn hl_mirror_table(lua: &Lua, btv: &Table, ns: u32) -> mlua::Result<Table> {
    if ns == 0 {
        return match btv.get::<Option<Table>>("_hl_defs")? {
            Some(t) => Ok(t),
            None => {
                let t = lua.create_table()?;
                btv.set("_hl_defs", &t)?;
                Ok(t)
            }
        };
    }
    // Non-zero namespace: `btv._hl_defs_ns[ns]`, keyed by the numeric namespace
    // id (matching the server's `set_hl_mirror_ns` push and the prelude reader).
    let by_ns: Table = match btv.get::<Option<Table>>("_hl_defs_ns")? {
        Some(t) => t,
        None => {
            let t = lua.create_table()?;
            btv.set("_hl_defs_ns", &t)?;
            t
        }
    };
    match by_ns.get::<Option<Table>>(ns)? {
        Some(t) => Ok(t),
        None => {
            let t = lua.create_table()?;
            by_ns.set(ns, &t)?;
            Ok(t)
        }
    }
}

/// Write (or clear) the namespace mirror row for a highlight group
/// `nvim_set_hl` just defined, so a *same-turn* `nvim_get_hl` / `hlexists` reads
/// it. The row goes into the table for `hl.ns` ([`hl_mirror_table`]), and must
/// match byte-for-byte the one the server's between-turn push derives
/// ([`crate::runtime::HlDefMirror`] → `set_hl_mirror` / `set_hl_mirror_ns`):
/// colors as `0xRRGGBB` ints, boolean attrs present only when `true`, and a
/// *blank* def (no colors after parsing, no attrs, no link — what neovim treats
/// as a clear) *removing* the key, matching
/// `bemtvi_core::highlight::Highlights::set_ns`, which drops a cleared group from
/// the target table. Attrs are mirrored even alongside a `link` (parity with the
/// server fold, which copies every field unconditionally).
fn write_hl_mirror_row(lua: &Lua, hl: &HlSet) -> mlua::Result<()> {
    let fg = hl.fg.as_deref().and_then(color_to_u32);
    let bg = hl.bg.as_deref().and_then(color_to_u32);
    let sp = hl.sp.as_deref().and_then(color_to_u32);
    let blank = fg.is_none()
        && bg.is_none()
        && sp.is_none()
        && !hl.bold
        && !hl.italic
        && !hl.underline
        && !hl.undercurl
        && !hl.strikethrough
        && !hl.reverse
        && hl.link.is_none();

    let btv: Table = lua.globals().get("btv")?;
    let defs = hl_mirror_table(lua, &btv, hl.ns)?;
    if blank {
        defs.set(hl.name.as_str(), mlua::Value::Nil)?;
        return Ok(());
    }
    let row = lua.create_table()?;
    if let Some(c) = fg {
        row.set("fg", c)?;
    }
    if let Some(c) = bg {
        row.set("bg", c)?;
    }
    if let Some(c) = sp {
        row.set("sp", c)?;
    }
    if hl.bold {
        row.set("bold", true)?;
    }
    if hl.italic {
        row.set("italic", true)?;
    }
    if hl.underline {
        row.set("underline", true)?;
    }
    if hl.undercurl {
        row.set("undercurl", true)?;
    }
    if hl.strikethrough {
        row.set("strikethrough", true)?;
    }
    if hl.reverse {
        row.set("reverse", true)?;
    }
    if let Some(l) = &hl.link {
        row.set("link", l.as_str())?;
    }
    defs.set(hl.name.as_str(), row)?;
    Ok(())
}
