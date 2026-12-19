//! bemtvi as `MIMI_BTV_editor`, an extension to mitsuami's C API (mimi; mitsuami-ffi's
//! `DESIGN.md` §10): an editor node any app on mimi makes, drives and hears from, in C,
//! C++, C# or any language with bindings generated from `mimi.xml`.
//!
//! It's a plug-in: a library of its own (`libmimi_btv`), which a library that has the C
//! API (libmitsuami, an app's own) loads as the app runs, from `mitsuami/extensions`
//! beside it or a folder of `MIMI_EXTENSION_PATH`. An app gets its functions once its
//! instance enables `MIMI_BTV_editor`, which enables with it the platform's surface
//! extension the library has (`MIMI_ROP_wayland_surface`, `…_xlib_surface`,
//! `…_appkit_surface`, `…_win32_surface`), through which the editor draws.
//!
//! It has no mitsuami core in it: the app's library has the one. The editor is
//! `bemtvi-mitsuami`'s view, the same one an app on mitsuami's Rust API mounts, built on
//! a `Ui` over the C API's calls (mitsuami-calls) rather than the core: `bemtvi-gpu`'s
//! client on a session of its own (an in-process server), behind the view's GPU
//! surface. The core's functions place, size, focus and destroy it, and destroying it
//! stops the editor.
//!
//! What the editor's Lua sends the app (`btv.host.send`) crosses as JSON, so no binding
//! has to mirror msgpack.

// The C names: mimiCreateEditorBTV, userData.
#![allow(non_snake_case)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use bemtvi_mitsuami::{Config, EditorHandle, SessionOptions, Shada};
use mitsuami_sys::plugin::{guard, Error, Result};
use mitsuami_sys::{self as sys, Extension};
use rmpv::Value;
use sys::*;

mod api;
mod host;
mod json;

pub use api::*;

/// The extension, as the library hears of it.
pub static EXTENSION: Extension = Extension {
    name: c"MIMI_BTV_editor",
    version: 1,
    number: 11,
    requires: &[],
    // The platform's surface extension, whichever the library has: the editor draws
    // through it, and its app enables the editor alone.
    uses: &[
        sys::extensions::wayland_surface::EXTENSION_NAME,
        sys::extensions::xlib_surface::EXTENSION_NAME,
        sys::extensions::xcb_surface::EXTENSION_NAME,
        sys::extensions::appkit_surface::EXTENSION_NAME,
        sys::extensions::win32_surface::EXTENSION_NAME,
    ],
    functions: &[
        sys::function!(mimiCreateEditorBTV),
        sys::function!(mimiRunEditorCommandBTV),
        sys::function!(mimiOpenEditorFileBTV),
        sys::function!(mimiRequestEditorQuitBTV),
        sys::function!(mimiQuitEditorBTV),
        sys::function!(mimiExecuteEditorLuaBTV),
    ],
    // Nothing to let go of as an instance ends: what the plug-in keeps per instance
    // goes with what the end does anyway. Its editors are kept by their nodes'
    // listeners, which hear their nodes end (the editor's scope ends there); a running
    // Lua chunk by its request, whose `pfnCancelled` drops it; and the instance's `Ui`
    // over the calls by its editors.
    instance_ending: None,
};

/// Called by the library that loads the plug-in: it gets the C API's functions through
/// what it's handed, and registers the extension.
///
/// # Safety
/// `loadInfo` is the loading library's.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mimiExtensionMain(loadInfo: *const MimiExtensionLoadInfo) -> MimiResult {
    unsafe { sys::load(loadInfo, &[&EXTENSION]) }
}

const KNOWN_FLAGS: MimiEditorCreateFlagsBTV = MIMI_EDITOR_CREATE_VIEWS_ONLY_BIT_BTV
    | MIMI_EDITOR_CREATE_AUTOFOCUS_BIT_BTV
    | MIMI_EDITOR_CREATE_NATIVE_DIALOGS_BIT_BTV
    | MIMI_EDITOR_CREATE_USER_CONFIG_BIT_BTV
    | MIMI_EDITOR_CREATE_USER_SHADA_BIT_BTV;

/// The editor `node` is, still running.
fn editor(node: MimiNode) -> Result<EditorHandle> {
    let handle = host::handle(node).ok_or_else(|| {
        Error::of("editor", "kind", format!("node {} isn't an editor", node.0)).about(node)
    })?;
    if !handle.is_running() {
        return Err(Error::new(
            MIMI_ERROR_EDITOR_EXITED_BTV,
            "exited",
            "the editor has quit",
        )
        .about(node));
    }
    Ok(handle)
}

/// A failure that isn't the app's doing.
fn internal(message: impl Into<String>) -> Error {
    Error::new(MIMI_ERROR_RUNTIME_FAILURE, "internal", message)
}

/// A path the app passed, in the platform's encoding; empty for NULL.
///
/// # Safety
/// `ptr` is null or a NUL-terminated string.
unsafe fn path(ptr: *const c_char) -> std::path::PathBuf {
    if ptr.is_null() {
        return std::path::PathBuf::new();
    }
    host::path_of(unsafe { std::ffi::CStr::from_ptr(ptr) })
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
    if count == 0 {
        return Ok(Vec::new());
    }
    if names.is_null() {
        return Err(Error::of(
            what,
            "null",
            format!("{what} is NULL with a count"),
        ));
    }
    let items = unsafe { std::slice::from_raw_parts(names, count as usize) };
    items
        .iter()
        .enumerate()
        .map(|(i, name)| {
            if name.is_null() {
                return Err(Error::of(
                    &format!("{what}[{i}]"),
                    "null",
                    format!("{what}[{i}] is NULL"),
                ));
            }
            unsafe { sys::text(*name, &format!("{what}[{i}]")) }
        })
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
    EXTENSION.call(c"mimiCreateEditorBTV", instance, |_| {
        let out = unsafe { editor.as_mut() }.ok_or_else(|| Error::of("editor", "null", "editor is NULL"))?;
        let info = unsafe { createInfo.as_ref() }
            .ok_or_else(|| Error::of("createInfo", "null", "createInfo is NULL"))?;
        if info.r#type != MIMI_TYPE_EDITOR_CREATE_INFO_BTV {
            return Err(Error::of(
                "createInfo",
                "type",
                format!("createInfo.type is {}, not MIMI_TYPE_EDITOR_CREATE_INFO_BTV", info.r#type),
            ));
        }
        if !info.next.is_null() {
            return Err(Error::of("createInfo.next", "chain", "createInfo.next chains a struct, and it takes none"));
        }
        if info.flags & !KNOWN_FLAGS != 0 {
            return Err(Error::of(
                "createInfo.flags",
                "bits",
                format!("createInfo.flags has unknown bits {:#x}", info.flags & !KNOWN_FLAGS),
            ));
        }
        let flag = |bit: MimiEditorCreateFlagsBTV| info.flags & bit != 0;
        let config_dir = unsafe { path(info.configDir) };
        let file = utf8(unsafe { path(info.file) }, "createInfo.file")?;
        let namespace = unsafe { sys::text(info.shadaNamespace, "createInfo.shadaNamespace")? };
        let host_name = unsafe { sys::text(info.hostName, "createInfo.hostName")? };
        let label = unsafe { sys::text(info.label, "createInfo.label")? };
        let enabled = unsafe {
            names(info.enabledCommandNames, info.enabledCommandCount, "createInfo.enabledCommandNames")?
        };
        let disabled = unsafe {
            names(info.disabledCommandNames, info.disabledCommandCount, "createInfo.disabledCommandNames")?
        };
        let config = match (config_dir.as_os_str().is_empty(), flag(MIMI_EDITOR_CREATE_USER_CONFIG_BIT_BTV)) {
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
        let shada = match (namespace.is_empty(), flag(MIMI_EDITOR_CREATE_USER_SHADA_BIT_BTV)) {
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
        // The parent is checked before anything starts: the core's call says what's
        // wrong with one that can't hold the editor.
        if info.parent != MimiNode::NULL {
            let mut kind = 0;
            sys::ok(unsafe { (sys::api().mimiGetNodeKind)(info.parent, &mut kind) })?;
        }

        let mut options = if flag(MIMI_EDITOR_CREATE_VIEWS_ONLY_BIT_BTV) {
            SessionOptions::views_only()
        } else {
            SessionOptions::new()
        };
        if !file.is_empty() {
            options = options.file(file);
        }
        if !host_name.is_empty() {
            options = options.host(host_name);
        }
        // Taken away, then given back: a name in both lists is given back.
        let options = options.config(config).shada(shada).disable_commands(disabled).enable_commands(enabled);
        let session = options.spawn().map_err(|e| {
            Error::new(MIMI_ERROR_INITIALIZATION_FAILED, "session", format!("the editor couldn't start: {e:#}"))
        })?;
        *out = host::create(
            instance,
            session,
            host::Options {
                parent: info.parent,
                user: info.userData,
                label: if label.is_empty() { "bemtvi".to_owned() } else { label },
                autofocus: flag(MIMI_EDITOR_CREATE_AUTOFOCUS_BIT_BTV),
                native_dialogs: flag(MIMI_EDITOR_CREATE_NATIVE_DIALOGS_BIT_BTV),
            },
        )?;
        Ok(())
    })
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
    EXTENSION.call_on(c"mimiRunEditorCommandBTV", editor, |_| {
        let command = unsafe { sys::text(command, "command")? };
        if command.trim().is_empty() {
            return Err(Error::of("command", "empty", "command is empty"));
        }
        self::editor(editor)?
            .command(&command)
            .map_err(|e| internal(format!("{e:#}")))
    })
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
    EXTENSION.call_on(c"mimiOpenEditorFileBTV", editor, |_| {
        let path = utf8(unsafe { self::path(path) }, "path")?;
        if path.is_empty() {
            return Err(Error::of("path", "empty", "path is empty"));
        }
        // Escaped, so the command line reads the path as one file name: a `|` in it
        // would otherwise end the command and run what follows.
        let command = format!("edit {}", bemtvi_core::ex_names::escape_file_arg(&path));
        self::editor(editor)?
            .command(&command)
            .map_err(|e| internal(format!("{e:#}")))
    })
}

/// Asks the editor to quit, as a window's close button does: `:qa`, which refuses with
/// `E37` while a buffer is unsaved, leaving the editor up. If it quits,
/// `MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV` follows.
///
/// @errors node EDITOR_EXITED_BTV
/// @param editor made=mimiCreateEditorBTV.editor
#[unsafe(no_mangle)]
pub extern "C" fn mimiRequestEditorQuitBTV(editor: MimiNode) -> MimiResult {
    EXTENSION.call_on(c"mimiRequestEditorQuitBTV", editor, |_| {
        self::editor(editor)?
            .request_quit()
            .map_err(|e| internal(format!("{e:#}")))
    })
}

/// Quits the editor now, unsaved changes dropped (`:qall!`): its exit sequence runs, so
/// its config and plugins save their state, and its shada is written. For an app that
/// is ending. `MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV` follows.
///
/// @errors node EDITOR_EXITED_BTV
/// @param editor made=mimiCreateEditorBTV.editor
#[unsafe(no_mangle)]
pub extern "C" fn mimiQuitEditorBTV(editor: MimiNode) -> MimiResult {
    EXTENSION.call_on(c"mimiQuitEditorBTV", editor, |_| {
        self::editor(editor)?
            .quit_now()
            .map_err(|e| internal(format!("{e:#}")))
    })
}

/// A chunk of Lua running in an editor, for a request of the plug-in's.
struct Running {
    chunk: Pin<Box<dyn Future<Output = anyhow::Result<Value>>>>,
    instance: MimiInstance,
    user: usize,
}

thread_local! {
    /// The chunks that haven't answered, by their request.
    static RUNNING: RefCell<HashMap<u64, Running>> = RefCell::new(HashMap::new());
}

/// Wakes a chunk's request from the IO thread: it's polled again on the instance's.
struct Again {
    instance: MimiInstance,
    request: u64,
}

impl Wake for Again {
    fn wake(self: Arc<Self>) {
        unsafe {
            (sys::api().mimiPostCallback)(self.instance, Some(poll), self.request as *mut c_void)
        };
    }
}

/// The instance and app `userData` of a chunk still running, by its request.
fn running_of(id: u64) -> Option<(MimiInstance, usize)> {
    RUNNING.with(|r| r.borrow().get(&id).map(|r| (r.instance, r.user)))
}

/// Polls a chunk; done, its request is answered. A panic polling it (the editor's
/// client, not its Lua: a chunk's error is an answer) is said to the app's debug
/// messenger and answered `FAILED`, so the request doesn't wait forever.
unsafe extern "C" fn poll(request: *mut c_void) {
    let id = request as u64;
    let Some((instance, user)) = running_of(id) else {
        return;
    };
    if guard(instance, c"MIMI_BTV_editor's Lua poll", || poll_chunk(id)).is_none() {
        RUNNING.with(|r| r.borrow_mut().remove(&id));
        let message = json::c_text("the editor failed running the chunk: it panicked");
        let answer = MimiEventDataEditorLuaAnsweredBTV {
            r#type: MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV,
            next: std::ptr::null(),
            request: MimiRequest(id),
            userData: user as *mut c_void,
            outcome: MIMI_REQUEST_OUTCOME_FAILED,
            resultJson: std::ptr::null(),
            message: message.as_ptr(),
        };
        unsafe { (sys::api().mimiAnswerRequest)(MimiRequest(id), (&raw const answer).cast()) };
    }
}

/// [`poll`]'s work.
fn poll_chunk(id: u64) {
    let Some(mut running) = RUNNING.with(|r| r.borrow_mut().remove(&id)) else {
        return;
    };
    let waker = Waker::from(Arc::new(Again {
        instance: running.instance,
        request: id,
    }));
    let value = match running
        .chunk
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
    {
        Poll::Pending => {
            RUNNING.with(|r| r.borrow_mut().insert(id, running));
            return;
        }
        Poll::Ready(value) => value,
    };
    let (outcome, result, message) = match value {
        Ok(value) => (
            MIMI_REQUEST_OUTCOME_COMPLETED,
            Some(json::c_text(&json::to_json(&value).to_string())),
            None,
        ),
        Err(e) => (
            MIMI_REQUEST_OUTCOME_FAILED,
            None,
            Some(json::c_text(&format!("{e:#}"))),
        ),
    };
    debug_assert!(json::value_matches(outcome, result.is_some()));
    let answer = MimiEventDataEditorLuaAnsweredBTV {
        r#type: MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV,
        next: std::ptr::null(),
        request: MimiRequest(id),
        userData: running.user as *mut c_void,
        outcome,
        resultJson: result.as_ref().map_or(std::ptr::null(), |r| r.as_ptr()),
        message: message.as_ref().map_or(std::ptr::null(), |m| m.as_ptr()),
    };
    unsafe { (sys::api().mimiAnswerRequest)(MimiRequest(id), (&raw const answer).cast()) };
}

/// The app cancelled a chunk's request, or its editor's node or the instance went: what
/// waits for it is let go of, and the library sends the cancelled answer.
unsafe extern "C" fn cancelled(request: MimiRequest, _: *mut c_void) {
    let instance = running_of(request.0).map_or(MimiInstance::NULL, |(instance, _)| instance);
    // Dropping the chunk drops its future: a panic there goes no further.
    let _ = guard(instance, c"MIMI_BTV_editor's pfnCancelled", || {
        RUNNING.with(|r| r.borrow_mut().remove(&request.0));
    });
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
    EXTENSION.call_on(c"mimiExecuteEditorLuaBTV", editor, |api| {
        let code = unsafe { sys::text(code, "code")? };
        if code.trim().is_empty() {
            return Err(Error::of("code", "empty", "code is empty"));
        }
        let args = unsafe { sys::text(argsJson, "argsJson")? };
        let args = if args.trim().is_empty() {
            Vec::new()
        } else {
            match serde_json::from_str::<serde_json::Value>(&args) {
                Ok(serde_json::Value::Array(items)) => items.iter().map(json::from_json).collect(),
                Ok(_) => {
                    return Err(Error::of(
                        "argsJson",
                        "array",
                        "argsJson isn't a JSON array",
                    ))
                }
                Err(e) => {
                    return Err(Error::of(
                        "argsJson",
                        "json",
                        format!("argsJson isn't JSON: {e}"),
                    ))
                }
            }
        };
        let handle = self::editor(editor)?;
        let mut instance = MimiInstance::NULL;
        sys::ok(unsafe { (api.mimiGetNodeInstance)(editor, &mut instance) })?;
        let info = MimiRequestCreateInfo {
            node: editor,
            userData,
            answerType: MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV,
            answerSize: std::mem::size_of::<MimiEventDataEditorLuaAnsweredBTV>() as u32,
            pfnCancelled: Some(cancelled),
            ..Default::default()
        };
        let mut made = MimiRequest::NULL;
        sys::ok(unsafe { (api.mimiCreateRequest)(instance, &info, &mut made) })?;
        let chunk = Box::pin(handle.exec_lua_with(&code, args));
        RUNNING.with(|r| {
            r.borrow_mut().insert(
                made.0,
                Running {
                    chunk,
                    instance,
                    user: userData as usize,
                },
            )
        });
        // Its first poll is the instance's next turn: the answer never comes in here. If
        // it can't be posted, the request is let go of (its pfnCancelled drops the chunk)
        // rather than left waiting for an answer nothing would give.
        if let Err(error) =
            sys::ok(unsafe { (api.mimiPostCallback)(instance, Some(poll), made.0 as *mut c_void) })
        {
            unsafe { (api.mimiCancelRequest)(made) };
            RUNNING.with(|r| r.borrow_mut().remove(&made.0));
            return Err(error);
        }
        if let Some(request) = unsafe { request.as_mut() } {
            *request = made;
        }
        Ok(())
    })
}

/// How many IO threads of editors that are gone haven't ended yet, for the tests: they
/// check an editor's threads end with its node. Not a function of the extension. Like
/// the others below, it's in the library the app loads, so a panic in it stops here.
#[doc(hidden)]
#[unsafe(no_mangle)]
pub extern "C" fn bemtviRetiredEditorThreads() -> u32 {
    guard(MimiInstance::NULL, c"bemtviRetiredEditorThreads", || {
        host::retired() as u32
    })
    .unwrap_or(0)
}

/// Whether `node` is an editor whose node lives, for the tests.
#[doc(hidden)]
#[unsafe(no_mangle)]
pub extern "C" fn bemtviIsEditor(node: MimiNode) -> MimiBool32 {
    guard(MimiInstance::NULL, c"bemtviIsEditor", || {
        u32::from(host::alive(node))
    })
    .unwrap_or(MIMI_FALSE)
}

/// Whether the editor `node` is draws: its renderer is on its surface. For the tests.
#[doc(hidden)]
#[unsafe(no_mangle)]
pub extern "C" fn bemtviEditorRenders(node: MimiNode) -> MimiBool32 {
    guard(MimiInstance::NULL, c"bemtviEditorRenders", || {
        u32::from(host::renders(node))
    })
    .unwrap_or(MIMI_FALSE)
}
