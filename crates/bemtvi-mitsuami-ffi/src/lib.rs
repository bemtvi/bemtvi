//! bemtvi as `MIMI_BTV_editor`, an extension to mitsuami's C API (mimi; mitsuami-ffi's
//! `DESIGN.md` §10): an editor node any app on mimi makes, drives and hears from, in C,
//! C++, C# or any language with bindings generated from `mimi.xml`.
//!
//! A host's C library lists it beside mitsuami's own and any other extension:
//!
//! ```ignore
//! pub use mitsuami_ffi::*;
//! mitsuami_ffi::extensions![bemtvi_mitsuami_ffi; mitsuami_ffi_platform::EXTENSIONS];
//! ```
//!
//! and an app gets its functions once its instance enables `MIMI_BTV_editor`. The editor
//! is `bemtvi_mitsuami`'s [`Editor`] on its own session (an in-process server), built in
//! the instance's `Ui`: the core's functions place, size, focus and destroy it, and
//! destroying it stops the editor. Written with `mitsuami_ffi::extend` alone, as any
//! extension is.
//!
//! What the editor's Lua sends the app (`btv.host.send`) crosses as JSON, so no binding
//! has to mirror msgpack.

// The C names: mimiCreateEditorBTV, userData.
#![allow(non_snake_case)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::rc::Rc;

use bemtvi_mitsuami::{Config, Editor, EditorEvent, EditorHandle, SessionOptions, Shada, Value};
use mitsuami::core::{View, WidgetKind};
use mitsuami::reactive::{on_cleanup, Owner};
use mitsuami_ffi::extend::{self, Error, Extension, Result};
use mitsuami_ffi::{
    MimiFlags64, MimiInstance, MimiNode, MimiRequest, MimiRequestOutcome, MimiResult,
    MimiStructureType, MIMI_ERROR_INITIALIZATION_FAILED, MIMI_REQUEST_OUTCOME_COMPLETED,
    MIMI_REQUEST_OUTCOME_FAILED,
};

/// The extension, as the library lists it.
pub static EXTENSION: Extension = Extension {
    name: "MIMI_BTV_editor",
    version: 1,
    number: 11,
    requires: &[],
    functions: &[
        mitsuami_ffi::function!(mimiCreateEditorBTV),
        mitsuami_ffi::function!(mimiRunEditorCommandBTV),
        mitsuami_ffi::function!(mimiOpenEditorFileBTV),
        mitsuami_ffi::function!(mimiRequestEditorQuitBTV),
        mitsuami_ffi::function!(mimiQuitEditorBTV),
        mitsuami_ffi::function!(mimiExecuteEditorLuaBTV),
    ],
    kinds: &[],
};

pub const MIMI_TYPE_EDITOR_CREATE_INFO_BTV: MimiStructureType = 1000010001;
pub const MIMI_TYPE_EVENT_DATA_EDITOR_MESSAGE_RECEIVED_BTV: MimiStructureType = 1000010101;
pub const MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV: MimiStructureType = 1000010102;
pub const MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV: MimiStructureType = 1000010200;

/// The editor has quit (`:qa`, or its server went away): its node is still there, for
/// the app to destroy, but there's no editor behind it to drive.
pub const MIMI_ERROR_EDITOR_EXITED_BTV: MimiResult = -1000010001;

/// How an editor starts, beside its create info's strings. Left out, an editor is a
/// normal one that reads no config and persists nothing.
pub type MimiEditorCreateFlagsBTV = MimiFlags64;
/// Locked to its `file`, or to no file without one: the single-file preset, for an app
/// whose editor edits one given file, or with no file only shows what its config's
/// plugins put in views (a diff, a blame). Lua, processes, other files and session
/// changes are refused; `enabledCommandNames` gives commands back.
pub const MIMI_EDITOR_CREATE_VIEWS_ONLY_BIT_BTV: MimiEditorCreateFlagsBTV = 0x1;
/// The editor takes the keyboard focus as it shows.
pub const MIMI_EDITOR_CREATE_AUTOFOCUS_BIT_BTV: MimiEditorCreateFlagsBTV = 0x2;
/// `<CR>` over `:e` or `:w` with no file opens the platform's file dialog.
pub const MIMI_EDITOR_CREATE_NATIVE_DIALOGS_BIT_BTV: MimiEditorCreateFlagsBTV = 0x4;
/// The user's own bemtvi config and plugins, where `configDir` is empty.
pub const MIMI_EDITOR_CREATE_USER_CONFIG_BIT_BTV: MimiEditorCreateFlagsBTV = 0x8;
/// The user's own shada (marks, history, registers), shared with their bemtvi, where
/// `shadaNamespace` is empty.
pub const MIMI_EDITOR_CREATE_USER_SHADA_BIT_BTV: MimiEditorCreateFlagsBTV = 0x10;

const KNOWN_FLAGS: MimiEditorCreateFlagsBTV = MIMI_EDITOR_CREATE_VIEWS_ONLY_BIT_BTV
    | MIMI_EDITOR_CREATE_AUTOFOCUS_BIT_BTV
    | MIMI_EDITOR_CREATE_NATIVE_DIALOGS_BIT_BTV
    | MIMI_EDITOR_CREATE_USER_CONFIG_BIT_BTV
    | MIMI_EDITOR_CREATE_USER_SHADA_BIT_BTV;

/// What `mimiCreateEditorBTV` makes: an editor, on a session of its own.
#[repr(C)]
pub struct MimiEditorCreateInfoBTV {
    pub r#type: MimiStructureType,
    pub next: *const c_void,
    /// The node the editor is appended to as it's made; `MIMI_NULL_HANDLE`: in no tree
    /// yet.
    ///
    /// @optional
    pub parent: MimiNode,
    /// Given back in the editor's events.
    pub userData: *mut c_void,
    pub flags: MimiEditorCreateFlagsBTV,
    /// The app's own config directory: its `init.lua` is sourced, and it (with the
    /// plugins in its pack directories' `start` folders) is the runtimepath. Empty: the user's config
    /// with `MIMI_EDITOR_CREATE_USER_CONFIG_BIT_BTV`, else none at all.
    ///
    /// @path
    pub configDir: *const c_char,
    /// The file the editor opens. With `MIMI_EDITOR_CREATE_VIEWS_ONLY_BIT_BTV`, the one
    /// file it's locked to. The editor names files by UTF-8 text: a path that isn't is
    /// refused (`VALIDATION_FAILURE`).
    ///
    /// @path
    pub file: *const c_char,
    /// A shada store of the app's own (`[A-Za-z0-9_-]`, up to 128 characters), apart
    /// from the user's. Empty: the user's with `MIMI_EDITOR_CREATE_USER_SHADA_BIT_BTV`,
    /// else nothing persisted.
    pub shadaNamespace: *const c_char,
    /// What the editor's Lua sees as `btv.host.name()`: a config tells the app it runs
    /// in by it. Empty: none.
    pub hostName: *const c_char,
    pub enabledCommandCount: u32,
    /// Ex commands given back, by any spelling, after the views-only preset took them.
    ///
    /// @len enabledCommandCount
    pub enabledCommandNames: *const *const c_char,
    pub disabledCommandCount: u32,
    /// Ex commands taken away, by any spelling: refused with `E5800` wherever they're
    /// run from.
    ///
    /// @len disabledCommandCount
    pub disabledCommandNames: *const *const c_char,
    /// The surface's accessible name. Empty: `bemtvi`.
    pub label: *const c_char,
}

mitsuami_ffi::mimi_structure!(MimiEditorCreateInfoBTV = MIMI_TYPE_EDITOR_CREATE_INFO_BTV);

/// The editor's config or a plugin called `btv.host.send(name, payload)`: a message
/// whose meaning the app and the config agree on (`btv.host.forward` sends `changed`
/// and `wrote`).
///
/// @made mimiCreateEditorBTV.editor
#[repr(C)]
pub struct MimiEventDataEditorMessageReceivedBTV {
    pub r#type: MimiStructureType,
    pub next: *const c_void,
    pub node: MimiNode,
    pub nodeUserData: *mut c_void,
    pub name: *const c_char,
    /// The payload as JSON: `null` without one. A map's keys that aren't strings are
    /// written as JSON text, and binary data as text, invalid UTF-8 replaced.
    pub payloadJson: *const c_char,
}

/// The editor quit (`:qa`, `mimiQuitEditorBTV`, or its server went away), its exit
/// sequence run. The node stays until the app destroys it, which it can do here: the
/// app decides what goes, a pane or a tab.
///
/// @made mimiCreateEditorBTV.editor
#[repr(C)]
pub struct MimiEventDataEditorExitedBTV {
    pub r#type: MimiStructureType,
    pub next: *const c_void,
    pub node: MimiNode,
    pub nodeUserData: *mut c_void,
}

/// `mimiExecuteEditorLuaBTV`'s answer, which always comes, once: `COMPLETED` with the
/// chunk's value, `FAILED` with what it raised (or why the editor couldn't answer: it
/// quit meanwhile), or `CANCELLED` if the app cancelled it, the editor's node was
/// destroyed or the instance ended first.
#[repr(C)]
pub struct MimiEventDataEditorLuaAnsweredBTV {
    pub r#type: MimiStructureType,
    pub next: *const c_void,
    pub request: MimiRequest,
    pub userData: *mut c_void,
    pub outcome: MimiRequestOutcome,
    /// `COMPLETED`: the chunk's value as JSON, as `payloadJson` is written; `null` when
    /// it returned nothing. Otherwise NULL.
    ///
    /// @optional
    pub resultJson: *const c_char,
    /// `FAILED`: why: what the chunk raised, or that the editor quit. Otherwise NULL.
    ///
    /// @optional
    pub message: *const c_char,
}

thread_local! {
    /// The editors, by node, while their node lives.
    static EDITORS: RefCell<HashMap<u64, EditorHandle>> = RefCell::new(HashMap::new());
}

fn alive(node: u64) -> bool {
    EDITORS.with(|e| e.borrow().contains_key(&node))
}

/// The editor `node` is, still running.
fn editor(node: MimiNode) -> Result<EditorHandle> {
    editor_on(node).map(|(_, handle)| handle)
}

/// The editor `node` is, still running, with its `Ui`.
fn editor_on(node: MimiNode) -> Result<(mitsuami::core::Ui, EditorHandle)> {
    let (ui, _) = extend::node(node)?;
    let handle = EDITORS
        .with(|e| e.borrow().get(&node.0).cloned())
        .ok_or_else(|| Error::of("editor", "kind", format!("node {} isn't an editor", node.0)))?;
    if !handle.is_running() {
        return Err(Error::new(
            MIMI_ERROR_EDITOR_EXITED_BTV,
            "exited",
            "the editor has quit",
        ));
    }
    Ok((ui, handle))
}

/// The editor's handle, for the tests: they check its threads end with its node.
#[doc(hidden)]
pub fn editor_handle(node: MimiNode) -> Option<EditorHandle> {
    EDITORS.with(|e| e.borrow().get(&node.0).cloned())
}

/// A path as the editor takes it: UTF-8 text, which is how it names files. One that
/// isn't is refused, naming it, rather than opened under a mangled name.
fn utf8(path: std::path::PathBuf, what: &str) -> Result<String> {
    path.into_os_string().into_string().map_err(|path| {
        Error::of(
            what,
            "utf8",
            format!("{what} isn't UTF-8 ({path:?}), and the editor names files by UTF-8 text"),
        )
    })
}

/// A string list the app passed.
///
/// # Safety
/// `names` points to `count` strings, or `count` is 0.
unsafe fn names(names: *const *const c_char, count: u32, what: &str) -> Result<Vec<String>> {
    let items = unsafe { extend::array(names, count, what)? };
    items
        .iter()
        .enumerate()
        .map(|(i, name)| unsafe { extend::text(*name, &format!("{what}[{i}]")) })
        .collect()
}

/// Makes an editor, `*editor`, sized and placed as any node, on a session of its own:
/// its server runs in this process, on threads of its own. The editor's config runs as
/// it starts; what it sends comes as `MIMI_TYPE_EVENT_DATA_EDITOR_MESSAGE_RECEIVED_BTV`.
/// Destroying the node stops the editor; to end it cleanly (its exit sequence run and
/// its shada written), quit it with `mimiQuitEditorBTV` and destroy the node at
/// `MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV`.
///
/// # Safety
/// `createInfo` points to a valid `MimiEditorCreateInfoBTV`; `editor` is valid for a
/// write.
///
/// @errors node INITIALIZATION_FAILED
/// @param editor kind=MIMI_NODE_KIND_GPU_SURFACE
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mimiCreateEditorBTV(
    instance: MimiInstance,
    createInfo: *const MimiEditorCreateInfoBTV,
    editor: *mut MimiNode,
) -> MimiResult {
    extend::extension_api(
        &EXTENSION,
        "mimiCreateEditorBTV",
        &[("instance", instance.0)],
        || {
            let out = unsafe { extend::out_ref(editor, "editor")? };
            let (info, _) = unsafe { extend::input(createInfo, "createInfo", &[])? };
            let ui = extend::instance_ui(instance)?;
            if info.flags & !KNOWN_FLAGS != 0 {
                return Err(Error::of(
                    "createInfo.flags",
                    "bits",
                    format!(
                        "createInfo.flags has unknown bits {:#x}",
                        info.flags & !KNOWN_FLAGS
                    ),
                ));
            }
            let flag = |bit: MimiEditorCreateFlagsBTV| info.flags & bit != 0;
            let config_dir = unsafe { extend::path(info.configDir, "createInfo.configDir")? };
            let file = utf8(
                unsafe { extend::path(info.file, "createInfo.file")? },
                "createInfo.file",
            )?;
            let namespace =
                unsafe { extend::text(info.shadaNamespace, "createInfo.shadaNamespace")? };
            let host = unsafe { extend::text(info.hostName, "createInfo.hostName")? };
            let label = unsafe { extend::text(info.label, "createInfo.label")? };
            let enabled = unsafe {
                names(
                    info.enabledCommandNames,
                    info.enabledCommandCount,
                    "createInfo.enabledCommandNames",
                )?
            };
            let disabled = unsafe {
                names(
                    info.disabledCommandNames,
                    info.disabledCommandCount,
                    "createInfo.disabledCommandNames",
                )?
            };
            let config = match (
                config_dir.as_os_str().is_empty(),
                flag(MIMI_EDITOR_CREATE_USER_CONFIG_BIT_BTV),
            ) {
                (false, true) => {
                    return Err(Error::of(
                    "createInfo.configDir",
                    "conflict",
                    "createInfo.configDir is set with MIMI_EDITOR_CREATE_USER_CONFIG_BIT_BTV: one config or the other",
                ));
                }
                (false, false) => Config::Dir(config_dir),
                (true, true) => Config::User,
                (true, false) => Config::None,
            };
            let shada = match (
                namespace.is_empty(),
                flag(MIMI_EDITOR_CREATE_USER_SHADA_BIT_BTV),
            ) {
                (false, true) => {
                    return Err(Error::of(
                    "createInfo.shadaNamespace",
                    "conflict",
                    "createInfo.shadaNamespace is set with MIMI_EDITOR_CREATE_USER_SHADA_BIT_BTV: one store or the other",
                ));
                }
                (false, false) => Shada::Namespace(namespace),
                (true, true) => Shada::Global,
                (true, false) => Shada::Off,
            };
            let parent = extend::new_parent(&ui, info.parent, WidgetKind::GpuSurface)?;

            let mut options = if flag(MIMI_EDITOR_CREATE_VIEWS_ONLY_BIT_BTV) {
                SessionOptions::views_only()
            } else {
                SessionOptions::new()
            };
            if !file.is_empty() {
                options = options.file(file);
            }
            if !host.is_empty() {
                options = options.host(host);
            }
            // Taken away, then given back: a name in both lists is given back.
            let options = options
                .config(config)
                .shada(shada)
                .disable_commands(disabled)
                .enable_commands(enabled);
            let session = options.spawn().map_err(|e| {
                Error::new(
                    MIMI_ERROR_INITIALIZATION_FAILED,
                    "session",
                    format!("the editor couldn't start: {e:#}"),
                )
            })?;

            // The node's id, once it's built, for the events: they're sent only while the
            // node lives, so nothing names it after its NODE_DESTROYED.
            let node = Rc::new(Cell::new(0u64));
            let user = info.userData as usize;
            let on_exit = {
                let node = node.clone();
                move || {
                    let id = node.get();
                    if alive(id) {
                        extend::emit(
                            &EXTENSION,
                            &MimiEventDataEditorExitedBTV {
                                r#type: MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV,
                                next: std::ptr::null(),
                                node: MimiNode(id),
                                nodeUserData: user as *mut c_void,
                            },
                        );
                    }
                }
            };
            let on_event = {
                let node = node.clone();
                move |event: EditorEvent| {
                    let id = node.get();
                    if !alive(id) {
                        return;
                    }
                    let EditorEvent::Host { name, payload } = event;
                    let Ok(c_name) = CString::new(name.as_str()) else {
                        extend::warn(
                        "btv.host.send",
                        "name-nul",
                        Some(id),
                        &format!("the editor sent a message whose name has a NUL in it, which C can't take: {name:?}"),
                    );
                        return;
                    };
                    // JSON escapes a NUL in a string, so the text has none.
                    let json =
                        CString::new(to_json(&payload).to_string()).expect("JSON text has no NUL");
                    extend::emit(
                        &EXTENSION,
                        &MimiEventDataEditorMessageReceivedBTV {
                            r#type: MIMI_TYPE_EVENT_DATA_EDITOR_MESSAGE_RECEIVED_BTV,
                            next: std::ptr::null(),
                            node: MimiNode(id),
                            nodeUserData: user as *mut c_void,
                            name: c_name.as_ptr(),
                            payloadJson: json.as_ptr(),
                        },
                    );
                }
            };

            let handle = EditorHandle::new();
            let owner = Owner::new_root();
            let id = owner.with(|| {
                let mut editor = Editor::new(session, on_exit)
                    .handle(handle.clone())
                    .native_dialogs(flag(MIMI_EDITOR_CREATE_NATIVE_DIALOGS_BIT_BTV))
                    .autofocus(flag(MIMI_EDITOR_CREATE_AUTOFOCUS_BIT_BTV))
                    .on_event(on_event);
                if !label.is_empty() {
                    editor = editor.label(label);
                }
                editor.build(&ui)
            });
            let raw = id.raw();
            node.set(raw);
            EDITORS.with(|e| e.borrow_mut().insert(raw, handle));
            owner.with(|| on_cleanup(move || _ = EDITORS.with(|e| e.borrow_mut().remove(&raw))));
            extend::adopt(&ui, id, info.userData, Some(owner), parent);
            *out = id.into();
            Ok(())
        },
    )
}

/// Runs an ex command in the editor, whatever mode it's in: `normal! gg`, `wq`, a user
/// command its config defines. As typed after `:`, without the colon. A command the
/// editor refuses (`E492`, `E5800`) is reported in the editor, not here: this says the
/// editor has it.
///
/// # Safety
/// `command` is a NUL-terminated string.
///
/// @errors node EDITOR_EXITED_BTV
/// @param editor made=mimiCreateEditorBTV.editor
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mimiRunEditorCommandBTV(
    editor: MimiNode,
    command: *const c_char,
) -> MimiResult {
    extend::extension_api(
        &EXTENSION,
        "mimiRunEditorCommandBTV",
        &[("editor", editor.0)],
        || {
            let command = unsafe { extend::text(command, "command")? };
            if command.trim().is_empty() {
                return Err(Error::of("command", "empty", "command is empty"));
            }
            self::editor(editor)?
                .command(&command)
                .map_err(|e| extend::internal(format!("{e:#}")))
        },
    )
}

/// Opens `path` in the editor, as `:edit` does (the path is one file name, whatever
/// characters it has). The editor names files by UTF-8 text: a path that isn't is
/// refused (`VALIDATION_FAILURE`).
///
/// # Safety
/// `path` is a NUL-terminated string.
///
/// @errors node EDITOR_EXITED_BTV
/// @param editor made=mimiCreateEditorBTV.editor
/// @param path path
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mimiOpenEditorFileBTV(
    editor: MimiNode,
    path: *const c_char,
) -> MimiResult {
    extend::extension_api(
        &EXTENSION,
        "mimiOpenEditorFileBTV",
        &[("editor", editor.0)],
        || {
            let path = utf8(unsafe { extend::path(path, "path")? }, "path")?;
            if path.is_empty() {
                return Err(Error::of("path", "empty", "path is empty"));
            }
            self::editor(editor)?
                .open(&path)
                .map_err(|e| extend::internal(format!("{e:#}")))
        },
    )
}

/// Asks the editor to quit, as a window's close button does: `:qa`, which refuses with
/// `E37` while a buffer is unsaved, leaving the editor up. If it quits,
/// `MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV` follows.
///
/// @errors node EDITOR_EXITED_BTV
/// @param editor made=mimiCreateEditorBTV.editor
#[unsafe(no_mangle)]
pub extern "C" fn mimiRequestEditorQuitBTV(editor: MimiNode) -> MimiResult {
    extend::extension_api(
        &EXTENSION,
        "mimiRequestEditorQuitBTV",
        &[("editor", editor.0)],
        || {
            self::editor(editor)?
                .request_quit()
                .map_err(|e| extend::internal(format!("{e:#}")))
        },
    )
}

/// Quits the editor now, unsaved changes dropped (`:qall!`): its exit sequence runs, so
/// its config and plugins save their state, and its shada is written. For an app that
/// is ending. `MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV` follows.
///
/// @errors node EDITOR_EXITED_BTV
/// @param editor made=mimiCreateEditorBTV.editor
#[unsafe(no_mangle)]
pub extern "C" fn mimiQuitEditorBTV(editor: MimiNode) -> MimiResult {
    extend::extension_api(
        &EXTENSION,
        "mimiQuitEditorBTV",
        &[("editor", editor.0)],
        || {
            self::editor(editor)?
                .quit_now()
                .map_err(|e| extend::internal(format!("{e:#}")))
        },
    )
}

/// Runs the Lua chunk `code` in the editor, with the values of the JSON array
/// `argsJson` as its `...` (NULL or empty: none), and answers with what it returns as
/// JSON: `MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV`, carrying `userData`. A request:
/// `*request`, if given, is its handle, which `mimiCancelRequest` takes; the answer
/// comes once, never inside this call, and is `CANCELLED` if the editor's node goes
/// first.
///
/// ```lua
/// local first, last = ...  -- argsJson [0, 10]
/// return btv.buf.lines(0, first, last)
/// ```
///
/// # Safety
/// `code` is a NUL-terminated string; `argsJson` is null or one; `request` is null or
/// valid for a write.
///
/// @errors node EDITOR_EXITED_BTV
/// @answer MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV
/// @param editor made=mimiCreateEditorBTV.editor
/// @param argsJson optional
/// @param request optional
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mimiExecuteEditorLuaBTV(
    editor: MimiNode,
    code: *const c_char,
    argsJson: *const c_char,
    userData: *mut c_void,
    request: *mut MimiRequest,
) -> MimiResult {
    extend::extension_api(
        &EXTENSION,
        "mimiExecuteEditorLuaBTV",
        &[("editor", editor.0)],
        || {
            let code = unsafe { extend::text(code, "code")? };
            if code.trim().is_empty() {
                return Err(Error::of("code", "empty", "code is empty"));
            }
            let args = unsafe { extend::text(argsJson, "argsJson")? };
            let args = if args.trim().is_empty() {
                Vec::new()
            } else {
                match serde_json::from_str::<serde_json::Value>(&args) {
                    Ok(serde_json::Value::Array(items)) => items.iter().map(from_json).collect(),
                    Ok(_) => {
                        return Err(Error::of(
                            "argsJson",
                            "array",
                            "argsJson isn't a JSON array",
                        ));
                    }
                    Err(e) => {
                        return Err(Error::of(
                            "argsJson",
                            "json",
                            format!("argsJson isn't JSON: {e}"),
                        ));
                    }
                }
            };
            let (ui, handle) = editor_on(editor)?;
            let running = handle.exec_lua_with(&code, args);
            extend::request(
                &ui,
                userData,
                unsafe { request.as_mut() },
                Some(editor),
                running,
                |mut answered, value| {
                    let (result, message) = match value {
                        Some(Ok(value)) => (Some(c_text(&to_json(&value).to_string())), None),
                        Some(Err(e)) => {
                            answered.outcome = MIMI_REQUEST_OUTCOME_FAILED;
                            (None, Some(c_text(&format!("{e:#}"))))
                        }
                        None => (None, None),
                    };
                    debug_assert!(value_matches(answered.outcome, result.is_some()));
                    extend::emit(
                        &EXTENSION,
                        &MimiEventDataEditorLuaAnsweredBTV {
                            r#type: MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV,
                            next: std::ptr::null(),
                            request: answered.request,
                            userData: answered.user_data,
                            outcome: answered.outcome,
                            resultJson: result.as_ref().map_or(std::ptr::null(), |r| r.as_ptr()),
                            message: message.as_ref().map_or(std::ptr::null(), |m| m.as_ptr()),
                        },
                    );
                },
            )
        },
    )
}

/// A result comes with `COMPLETED`, and only with it.
fn value_matches(outcome: MimiRequestOutcome, has_result: bool) -> bool {
    (outcome == MIMI_REQUEST_OUTCOME_COMPLETED) == has_result
}

/// Text for C: a NUL in it (a Lua string may hold one) becomes U+FFFD.
fn c_text(text: &str) -> CString {
    CString::new(text.replace('\0', "\u{FFFD}")).expect("no NUL left")
}

/// A JSON value from the app, as the msgpack the editor takes: objects become maps
/// (Lua tables) with string keys, integers stay integers.
fn from_json(value: &serde_json::Value) -> Value {
    use serde_json::Value as J;
    match value {
        J::Null => Value::Nil,
        J::Bool(b) => Value::Boolean(*b),
        J::Number(n) => n
            .as_i64()
            .map(Value::from)
            .or_else(|| n.as_u64().map(Value::from))
            .unwrap_or_else(|| Value::F64(n.as_f64().unwrap_or(f64::NAN))),
        J::String(s) => Value::from(s.as_str()),
        J::Array(items) => Value::Array(items.iter().map(from_json).collect()),
        J::Object(fields) => Value::Map(
            fields
                .iter()
                .map(|(k, v)| (Value::from(k.as_str()), from_json(v)))
                .collect(),
        ),
    }
}

/// A msgpack value from the editor, as JSON.
fn to_json(value: &Value) -> serde_json::Value {
    use serde_json::Value as J;
    match value {
        Value::Nil => J::Null,
        Value::Boolean(b) => J::Bool(*b),
        Value::Integer(i) => i
            .as_i64()
            .map(J::from)
            .or_else(|| i.as_u64().map(J::from))
            .unwrap_or(J::Null),
        Value::F32(f) => serde_json::Number::from_f64(f64::from(*f)).map_or(J::Null, J::Number),
        Value::F64(f) => serde_json::Number::from_f64(*f).map_or(J::Null, J::Number),
        Value::String(s) => J::String(s.as_str().map_or_else(
            || String::from_utf8_lossy(s.as_bytes()).into_owned(),
            str::to_owned,
        )),
        Value::Binary(b) | Value::Ext(_, b) => J::String(String::from_utf8_lossy(b).into_owned()),
        Value::Array(items) => J::Array(items.iter().map(to_json).collect()),
        Value::Map(pairs) => J::Object(
            pairs
                .iter()
                .map(|(k, v)| {
                    let key = match to_json(k) {
                        J::String(s) => s,
                        other => other.to_string(),
                    };
                    (key, to_json(v))
                })
                .collect(),
        ),
    }
}

// The unit tests' binary links mitsuami-ffi, so it lists its extensions too.
#[cfg(test)]
mitsuami_ffi::extensions![self];
