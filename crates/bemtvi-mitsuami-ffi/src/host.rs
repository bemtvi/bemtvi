//! The editor on a mitsuami node: `bemtvi-mitsuami`'s view, the one an app on mitsuami's
//! Rust API mounts, built on a `Ui` over the C API's calls (mitsuami-calls), one per
//! instance. The view makes its GPU surface, hears it, and carries out what the client
//! asks for (repaints, the pointer's shape, the input method, dialogs, the clipboard);
//! what's left here is the plug-in's part: the app's `userData` and parent, the
//! editor's two events, and ending the editor with its node.
//!
//! Nothing here runs but on the instance's thread, called by the library: the view's
//! tasks run from its posted callbacks and timers, and a node's end comes to the
//! listener this adds.

use std::cell::{Cell, RefCell};
use std::ffi::{c_void, CStr, CString};
use std::path::PathBuf;
use std::rc::Rc;

use bemtvi_mitsuami::{Editor, EditorEvent, EditorHandle, Session};
use mitsuami_calls::Calls;
use mitsuami_model::{Ui, View};
use mitsuami_reactive::Owner;
use mitsuami_sys::plugin::{guard, listener_data, say, Result};
use mitsuami_sys::*;

use crate::api::*;
use crate::json;

/// An editor of the plug-in's, kept by its node's listener (`on_node`): found again
/// from its node, by the instance that made it, and ended with the node.
struct Record {
    /// The instance that made it, for what its listener reports.
    instance: MimiInstance,
    handle: EditorHandle,
    /// The editor's reactive scope: disposing it unmounts the view, which stops the
    /// editor.
    scope: RefCell<Option<Owner>>,
}

thread_local! {
    /// The handles of editors that are gone, until their IO threads end and are joined.
    static RETIRED: RefCell<Vec<EditorHandle>> = const { RefCell::new(Vec::new()) };
}

/// The `Ui` over the calls into `instance`: one per instance while it lives, which its
/// mounted editors keep.
fn ui(instance: MimiInstance) -> Ui {
    Calls::start(api(), instance)
}

/// The editor the node `id` is, while its node lives and for the instance that made
/// it: what its listener (`on_node`) was added with. The library has none for a node
/// that's gone or isn't an editor of this instance.
fn get(node: MimiNode) -> Option<Rc<Record>> {
    let kept = listener_data(node, on_node)?.cast::<Rc<Record>>();
    // SAFETY: `create` added the listener with it, and `on_node` frees it only as the
    // node ends, after which the library no longer gives it.
    Some(unsafe { (*kept).clone() })
}

/// Whether `node` is an editor whose node lives.
pub(crate) fn alive(node: MimiNode) -> bool {
    get(node).is_some()
}

/// Whether the editor `node` is has a renderer on its surface.
pub(crate) fn renders(node: MimiNode) -> bool {
    get(node).is_some_and(|r| r.handle.renders())
}

/// The handle of the editor `node` is, to drive it with; `None`: it isn't one.
pub(crate) fn handle(node: MimiNode) -> Option<EditorHandle> {
    get(node).map(|r| r.handle.clone())
}

/// How an editor starts, besides its session.
pub(crate) struct Options {
    pub parent: MimiNode,
    pub user: *mut c_void,
    pub label: String,
    pub autofocus: bool,
    pub native_dialogs: bool,
}

/// Builds the editor's view on `session`, in `instance`, under `options.parent`.
pub(crate) fn create(
    instance: MimiInstance,
    session: Session,
    options: Options,
) -> Result<MimiNode> {
    let ui = ui(instance);
    let handle = EditorHandle::new();
    // The node, for the editor's events: it's known once the view is built, before
    // anything the editor does can come.
    let node = Rc::new(Cell::new(MimiNode::NULL));
    let user = options.user as usize;
    let exited = {
        let node = node.clone();
        move || {
            let event = MimiEventDataEditorExitedBTV {
                r#type: MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV,
                next: std::ptr::null(),
                node: node.get(),
                nodeUserData: user as *mut c_void,
            };
            unsafe { (api().mimiEmitEvent)(instance, (&raw const event).cast()) };
        }
    };
    let heard = {
        let node = node.clone();
        move |event: EditorEvent| {
            let EditorEvent::Host { name, payload } = event;
            message(instance, node.get(), user, &name, &payload);
        }
    };
    let scope = Owner::new_root();
    let id = scope.with(|| {
        Editor::new(session, exited)
            .handle(handle.clone())
            .label(options.label)
            .autofocus(options.autofocus)
            .native_dialogs(options.native_dialogs)
            .on_event(heard)
            .build(&ui)
    });
    let made = MimiNode(id.raw());
    node.set(made);
    // The view made the node: the app's `userData` is given it now, for what the core
    // says of it (its end, its focus) as for the editor's own events.
    ui.host::<Calls>()
        .expect("the plug-in's Ui is over the calls")
        .set_user_data(id, options.user);
    // Into the app's parent by the call itself, not the Ui's `append_child`, which
    // reports a refusal only to the messenger: a parent that can't hold the editor fails
    // this call, as it would `mimiCreateNode`, and no editor is left behind.
    if options.parent != MimiNode::NULL {
        if let Err(error) = ok(unsafe { (api().mimiAppendChildren)(options.parent, 1, &made) }) {
            scope.dispose();
            ui.destroy(id);
            RETIRED.with(|r| r.borrow_mut().push(handle));
            return Err(error);
        }
    }
    // Its listener keeps it: the editor is found again from its node, and ends with it.
    let record = Rc::new(Record {
        instance,
        handle,
        scope: RefCell::new(Some(scope)),
    });
    let kept = Box::into_raw(Box::new(record));
    if let Err(error) = ok(unsafe { (api().mimiAddNodeListener)(made, Some(on_node), kept.cast()) })
    {
        let record = unsafe { Box::from_raw(kept) };
        end(&record);
        ui.destroy(id);
        return Err(error);
    }
    join_ended();
    Ok(made)
}

/// What the editor's Lua sent the app (`btv.host.send`), as JSON.
fn message(
    instance: MimiInstance,
    node: MimiNode,
    user: usize,
    name: &str,
    payload: &bemtvi_mitsuami::Value,
) {
    let Ok(c_name) = CString::new(name) else {
        say(
            instance,
            MIMI_DEBUG_MESSAGE_SEVERITY_WARNING_BIT,
            c"btv.host.send",
            "name-nul",
            MIMI_SUCCESS,
            &format!("the editor sent a message whose name has a NUL in it, which C can't take: {name:?}"),
            node,
        );
        return;
    };
    // JSON escapes a NUL in a string, so the text has none.
    let json = CString::new(json::to_json(payload).to_string()).expect("JSON text has no NUL");
    let event = MimiEventDataEditorMessageReceivedBTV {
        r#type: MIMI_TYPE_EVENT_DATA_EDITOR_MESSAGE_RECEIVED_BTV,
        next: std::ptr::null(),
        node,
        nodeUserData: user as *mut c_void,
        name: c_name.as_ptr(),
        payloadJson: json.as_ptr(),
    };
    unsafe { (api().mimiEmitEvent)(instance, (&raw const event).cast()) };
}

/// Hears the editor's node end (destroyed, or its instance gone): the editor stops.
/// `kept` is its record (see `get`).
unsafe extern "C" fn on_node(event: *const MimiEventDataBaseHeader, kept: *mut c_void) {
    if unsafe { (*event).r#type } != MIMI_TYPE_EVENT_DATA_NODE_DESTROYED {
        return;
    }
    // The last the listener hears: what it kept goes here.
    let record = unsafe { Box::from_raw(kept.cast::<Rc<Record>>()) };
    // Ending the editor runs its view's cleanups: a panic in them is said to the app's
    // debug messenger and goes no further, rather than unwinding into the core.
    let instance = record.instance;
    let _ = guard(instance, c"MIMI_BTV_editor's node listener", move || {
        end(&record);
        join_ended();
    });
}

/// The editor's node is gone: its scope ends, which stops the editor, and its IO
/// threads are joined once they've ended.
fn end(record: &Record) {
    // Taken out first: disposing runs the view's cleanups, which may reach the record.
    let scope = record.scope.borrow_mut().take();
    if let Some(scope) = scope {
        scope.dispose();
    }
    RETIRED.with(|r| r.borrow_mut().push(record.handle.clone()));
}

/// Joins the IO threads that ended: one nobody joins keeps its stack.
fn join_ended() {
    RETIRED.with(|r| r.borrow_mut().retain(|handle| handle.running_threads() > 0));
}

/// How many IO threads of editors that are gone haven't ended yet.
pub(crate) fn retired() -> usize {
    RETIRED.with(|r| {
        let mut retired = r.borrow_mut();
        retired.retain(|handle| handle.running_threads() > 0);
        retired.iter().map(EditorHandle::running_threads).sum()
    })
}

/// A path the API gave, in the platform's encoding: its bytes on Unix, WTF-8 on Windows.
pub(crate) fn path_of(path: &CStr) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes()))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(path.to_string_lossy().into_owned())
    }
}
