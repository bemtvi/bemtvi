//! The editor on a mitsuami node, through the C API alone: `bemtvi-gpu`'s toolkit-free
//! [`Client`] behind a GPU surface the plug-in makes with `mimiCreateNode`, hears with a
//! listener, and carries the client's [`Effect`]s out on. What `bemtvi-mitsuami` does in
//! Rust for an app on mitsuami's Rust API, done for one on its C API: the plug-in has no
//! mitsuami in it, so it can't share that view.
//!
//! Nothing here runs but on the instance's thread, called by the library: a node's
//! events, a timer's firing, a request's answer, and what the IO thread posts
//! (`mimiPostCallback`). The paint loop and the timers of `bemtvi-mitsuami`'s tasks are
//! one-shot timers here.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bemtvi_gpu::{
    Answer, Client, ClientHandle, ClientOptions, CursorShape, Effect, InputEvent, IoThread,
    KeyCode, Modifiers, MouseButton, Point, RequestId, ScrollDelta, Session, SurfaceSize,
};
use mitsuami_sys::plugin::Result;
use mitsuami_sys::*;

use crate::api::*;
use crate::{json, surface};

pub(crate) struct Editor {
    instance: MimiInstance,
    node: MimiNode,
    /// The app's `userData`, for the editor's own events.
    user: usize,
    client: Client,
    handle: ClientHandle,
    io: Option<IoThread>,
    /// The node's native surface, acquired once it's ready, for the renderer.
    surface: Option<MimiSurface>,
    /// The window the editor is in, once it's in one: dialogs open on it.
    window: MimiNode,
    /// Whether the surface has the focus, and whether its window is the active one: the
    /// caret shows and blinks with both.
    focused: bool,
    window_active: bool,
    /// A paint is on its way (any number of redraws, one paint).
    paint_posted: bool,
    /// The timer for the client's next deadline, and when that is.
    deadline: Option<(MimiTimer, Instant)>,
    /// Whether the node lives, for the IO thread: it posts to the instance only then,
    /// as the instance may be gone once the node is.
    alive: Arc<std::sync::atomic::AtomicBool>,
}

thread_local! {
    /// The IO threads of editors that are gone, until they end and are joined.
    static RETIRED: RefCell<Vec<IoThread>> = const { RefCell::new(Vec::new()) };
}

/// The editor the node `id` is, while its node lives: what its listener (`on_node`)
/// was added with, a boxed `Rc`, which the listener lets go of at the node's end. The
/// library has none for a node that's gone or isn't an editor, so what was posted or
/// timed for an editor before it went finds nothing.
fn get(id: u64) -> Option<Rc<RefCell<Editor>>> {
    let kept = listener_data(MimiNode(id), on_node)?.cast::<Rc<RefCell<Editor>>>();
    // SAFETY: `create` added the listener with it, and `on_node` frees it only as the
    // node ends, after which the library no longer gives it.
    Some(unsafe { (*kept).clone() })
}

/// Whether `node` is an editor whose node lives.
pub(crate) fn alive(node: MimiNode) -> bool {
    get(node.0).is_some()
}

/// Whether the editor `node` is has a renderer on its surface.
pub(crate) fn renders(node: MimiNode) -> bool {
    get(node.0).is_some_and(|e| e.borrow().client.has_renderer())
}

/// The handle of the editor `node` is, to drive it with; `None`: it isn't one.
pub(crate) fn handle(node: MimiNode) -> Option<ClientHandle> {
    get(node.0).map(|e| e.borrow().handle.clone())
}

/// Gives the editor the keyboard focus.
pub(crate) fn focus(node: MimiNode) {
    unsafe { (api().mimiFocusNode)(node) };
}

/// How an editor starts, besides its session.
pub(crate) struct Options {
    pub parent: MimiNode,
    pub user: *mut c_void,
    pub label: String,
    pub autofocus: bool,
    pub native_dialogs: bool,
}

/// Makes the editor's node, a GPU surface that takes text, and starts its client on
/// `session`. The core checks the parent as it makes the node.
pub(crate) fn create(
    instance: MimiInstance,
    session: Session,
    options: Options,
) -> Result<MimiNode> {
    let api = api();
    let info = MimiNodeCreateInfo {
        kind: MIMI_NODE_KIND_GPU_SURFACE,
        parent: options.parent,
        userData: options.user,
        ..Default::default()
    };
    let mut node = MimiNode::NULL;
    ok(unsafe { (api.mimiCreateNode)(instance, &info, &mut node) })?;
    let set = || -> Result<()> {
        let label = c_string(&options.label);
        ok(unsafe {
            (api.mimiSetTextProperty)(node, MIMI_TEXT_PROPERTY_A11Y_LABEL, label.as_ptr())
        })?;
        // It has no size of its own: it takes the space its row or column has left.
        let grow = MimiLayoutInfo {
            mask: MIMI_LAYOUT_GROW_BIT,
            grow: 1.0,
            ..Default::default()
        };
        ok(unsafe { (api.mimiSetLayout)(node, &grow) })?;
        // Text as a text field takes it: layouts, dead keys, AltGr and input methods.
        ok(unsafe { (api.mimiSetBoolProperty)(node, MIMI_BOOL_PROPERTY_TAKES_INPUT, MIMI_TRUE) })?;
        ok(unsafe { (api.mimiSetBoolProperty)(node, MIMI_BOOL_PROPERTY_TEXT_INPUT, MIMI_TRUE) })
    };
    if let Err(error) = set() {
        unsafe { (api.mimiDestroyNode)(node) };
        return Err(error);
    }
    // The IO thread's wake, from its thread: the pump runs on the instance's.
    let id = node.0;
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let posting = alive.clone();
    let wake = Arc::new(move || {
        if posting.load(std::sync::atomic::Ordering::Acquire) {
            unsafe {
                (mitsuami_sys::api().mimiPostCallback)(instance, Some(pump), id as *mut c_void)
            };
        }
    });
    let (mut client, io) = Client::new(
        session,
        ClientOptions {
            native_dialogs: options.native_dialogs,
            option_chords: cfg!(target_os = "macos"),
            ..ClientOptions::default()
        },
        wake,
    );
    // Not yet focused, unless it's about to be: the platform reports each move after.
    client.set_focus(options.autofocus);
    let handle = client.handle();
    let editor = Editor {
        instance,
        node,
        user: options.user as usize,
        client,
        handle,
        io: Some(io),
        surface: None,
        window: MimiNode::NULL,
        focused: options.autofocus,
        window_active: true,
        paint_posted: false,
        deadline: None,
        alive,
    };
    // Its listener keeps it: the editor is found again from its node, and ends with it.
    let kept = Box::into_raw(Box::new(Rc::new(RefCell::new(editor))));
    if let Err(error) = ok(unsafe { (api.mimiAddNodeListener)(node, Some(on_node), kept.cast()) }) {
        let editor = unsafe { Box::from_raw(kept) };
        end(&editor);
        unsafe { (api.mimiDestroyNode)(node) };
        return Err(error);
    }
    join_ended();
    if options.autofocus {
        focus(node);
    }
    Ok(node)
}

/// Calls into the client, then carries out what it asked for, with the editor let go
/// of: the app's callback (an event of the editor's) may drive it again from in there.
fn drive(id: u64, call: impl FnOnce(&mut Client)) {
    let Some(editor) = get(id) else { return };
    let effects = {
        let mut editor = editor.borrow_mut();
        call(&mut editor.client);
        editor.client.take_effects()
    };
    for effect in effects {
        effect_of(id, &editor, effect);
        // The app may have destroyed the node meanwhile, from an event.
        if get(id).is_none() {
            return;
        }
    }
    reschedule(id, &editor);
}

fn effect_of(id: u64, editor: &Rc<RefCell<Editor>>, effect: Effect) {
    let api = api();
    let (instance, node, user, window) = {
        let e = editor.borrow();
        (e.instance, e.node, e.user as *mut c_void, e.window)
    };
    match effect {
        Effect::Redraw => {
            if !std::mem::replace(&mut editor.borrow_mut().paint_posted, true) {
                unsafe { (api.mimiPostCallback)(instance, Some(paint), id as *mut c_void) };
            }
        }
        Effect::Cursor(shape) => {
            let cursor = match shape {
                CursorShape::ResizeHorizontal => MIMI_CURSOR_RESIZE_EAST_WEST,
                CursorShape::ResizeVertical => MIMI_CURSOR_RESIZE_NORTH_SOUTH,
                CursorShape::Text => MIMI_CURSOR_TEXT,
                CursorShape::Default => MIMI_CURSOR_DEFAULT,
            };
            unsafe { (api.mimiSetEnumProperty)(node, MIMI_ENUM_PROPERTY_CURSOR, cursor) };
        }
        Effect::ImeArea(area) => {
            let rect = area.map(|a| MimiRect2Df {
                offset: MimiOffset2Df { x: a.x, y: a.y },
                extent: MimiExtent2Df {
                    width: a.width,
                    height: a.height,
                },
            });
            let rect = rect
                .as_ref()
                .map_or(std::ptr::null(), |r| r as *const MimiRect2Df);
            unsafe { (api.mimiSetTextCursor)(node, rect) };
        }
        Effect::InputMethod(on) => {
            unsafe {
                (api.mimiSetBoolProperty)(node, MIMI_BOOL_PROPERTY_INPUT_METHOD, u32::from(on))
            };
        }
        Effect::Transparent(on) => {
            unsafe {
                (api.mimiSetBoolProperty)(node, MIMI_BOOL_PROPERTY_TRANSPARENT, u32::from(on))
            };
        }
        // The platform's own dialog, on the editor's window. It's the editor's request,
        // not the app's: its answer comes to a listener here.
        Effect::OpenDialog {
            request,
            title,
            start_dir,
        } => {
            let title = c_string(&title);
            let folder = start_dir.as_deref().map(c_path);
            let info = MimiOpenFileDialogInfo {
                window,
                title: title.as_ptr(),
                startFolder: folder.as_ref().map_or(std::ptr::null(), |f| f.as_ptr()),
                ..Default::default()
            };
            let mut asked = MimiRequest::NULL;
            let shown = unsafe { (api.mimiShowOpenFileDialog)(instance, &info, &mut asked) };
            answer_to(id, request, shown, asked, Answer::Path(None), on_path);
        }
        Effect::SaveDialog { request, title } => {
            let title = c_string(&title);
            let info = MimiSaveFileDialogInfo {
                window,
                title: title.as_ptr(),
                ..Default::default()
            };
            let mut asked = MimiRequest::NULL;
            let shown = unsafe { (api.mimiShowSaveFileDialog)(instance, &info, &mut asked) };
            answer_to(id, request, shown, asked, Answer::Path(None), on_path);
        }
        Effect::ReadClipboard { request } => {
            let mut asked = MimiRequest::NULL;
            let read = unsafe {
                (api.mimiRequestClipboardText)(instance, std::ptr::null_mut(), &mut asked)
            };
            answer_to(id, request, read, asked, Answer::Text(None), on_clipboard);
        }
        Effect::Exit => {
            let event = MimiEventDataEditorExitedBTV {
                r#type: MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV,
                next: std::ptr::null(),
                node,
                nodeUserData: user,
            };
            unsafe { (api.mimiEmitEvent)(instance, (&raw const event).cast()) };
        }
        // The window is the app's: an editor in someone's pane has none to act on, and
        // ignores these as the TUI does.
        Effect::WindowMaximize(_) | Effect::WindowPosition(_) | Effect::WindowSizing(_) => {}
        Effect::Host { name, payload } => {
            let Ok(c_name) = CString::new(name.as_str()) else {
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
            let json =
                CString::new(json::to_json(&payload).to_string()).expect("JSON text has no NUL");
            let event = MimiEventDataEditorMessageReceivedBTV {
                r#type: MIMI_TYPE_EVENT_DATA_EDITOR_MESSAGE_RECEIVED_BTV,
                next: std::ptr::null(),
                node,
                nodeUserData: user,
                name: c_name.as_ptr(),
                payloadJson: json.as_ptr(),
            };
            unsafe { (api.mimiEmitEvent)(instance, (&raw const event).cast()) };
        }
    }
}

/// Which editor asked the platform something, and what for.
struct Asked(u64, RequestId);

/// Hears `asked`'s answer in the app's place, for the client's `request`; if it
/// couldn't be asked, the client hears `none` now.
fn answer_to(
    id: u64,
    request: RequestId,
    result: MimiResult,
    asked: MimiRequest,
    none: Answer,
    listener: unsafe extern "C" fn(*const MimiEventDataBaseHeader, *mut c_void),
) {
    let context = Box::into_raw(Box::new(Asked(id, request)));
    let heard = result == MIMI_SUCCESS
        && unsafe { (api().mimiSetRequestListener)(asked, Some(listener), context.cast()) }
            == MIMI_SUCCESS;
    if !heard {
        drop(unsafe { Box::from_raw(context) });
        drive(id, |c| c.answer(request, none));
    }
}

/// A file dialog's answer: the file chosen, if one was.
unsafe extern "C" fn on_path(event: *const MimiEventDataBaseHeader, context: *mut c_void) {
    let Asked(id, request) = *unsafe { Box::from_raw(context.cast::<Asked>()) };
    let event = unsafe { &*event.cast::<MimiEventDataFileDialogAnswered>() };
    let picked = (event.outcome == MIMI_REQUEST_OUTCOME_COMPLETED && event.pathCount > 0)
        .then(|| path_of(unsafe { CStr::from_ptr(*event.paths) }));
    drive(id, |c| c.answer(request, Answer::Path(picked)));
}

/// The clipboard's text, if it held some.
unsafe extern "C" fn on_clipboard(event: *const MimiEventDataBaseHeader, context: *mut c_void) {
    let Asked(id, request) = *unsafe { Box::from_raw(context.cast::<Asked>()) };
    let event = unsafe { &*event.cast::<MimiEventDataClipboardTextReceived>() };
    let text = (!event.text.is_null()).then(|| {
        unsafe { CStr::from_ptr(event.text) }
            .to_string_lossy()
            .into_owned()
    });
    drive(id, |c| c.answer(request, Answer::Text(text)));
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

/// A path for the API, in the platform's encoding.
fn c_path(path: &std::path::Path) -> CString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        CString::new(path.as_os_str().as_bytes()).unwrap_or_default()
    }
    #[cfg(not(unix))]
    {
        CString::new(path.to_string_lossy().as_bytes()).unwrap_or_default()
    }
}

/// Drains what the IO thread queued, each time it says there is some.
unsafe extern "C" fn pump(id: *mut c_void) {
    drive(id as u64, Client::pump);
}

/// Paints, once for any number of redraws asked for, and again in 8 ms while a scroll
/// slide runs: `present` (Fifo vsync) then paces the actual paint to the display.
unsafe extern "C" fn paint(id: *mut c_void) {
    let id = id as u64;
    let Some(editor) = get(id) else { return };
    editor.borrow_mut().paint_posted = false;
    let mut sliding = false;
    drive(id, |c| sliding = c.paint());
    if sliding && get(id).is_some() {
        let instance = editor.borrow().instance;
        after(instance, Duration::from_millis(8), on_slide, id);
    }
}

unsafe extern "C" fn on_slide(event: *const MimiEventDataBaseHeader, id: *mut c_void) {
    let timer = unsafe { (*event.cast::<MimiEventDataTimerFired>()).timer };
    unsafe { (api().mimiDestroyTimer)(timer) };
    unsafe { paint(id) };
}

/// A timer that fires once, `wait` from now, to `listener` alone: it's the editor's.
fn after(
    instance: MimiInstance,
    wait: Duration,
    listener: unsafe extern "C" fn(*const MimiEventDataBaseHeader, *mut c_void),
    id: u64,
) -> Option<MimiTimer> {
    let api = api();
    // Rounded up: a timer early by a fraction of a millisecond would find nothing due.
    let millis = wait.as_micros().div_ceil(1000).min(u128::from(u32::MAX)) as u32;
    let info = MimiTimerCreateInfo {
        intervalMilliseconds: millis,
        ..Default::default()
    };
    let mut timer = MimiTimer::NULL;
    if unsafe { (api.mimiCreateTimer)(instance, &info, &mut timer) } != MIMI_SUCCESS {
        return None;
    }
    unsafe { (api.mimiSetTimerListener)(timer, Some(listener), id as *mut c_void) };
    Some(timer)
}

/// Waits for the client's next deadline (the `timeoutlen` flush, a drag's auto-scroll,
/// the caret's blink): any call into the client may have moved it.
fn reschedule(id: u64, editor: &Rc<RefCell<Editor>>) {
    let (next, waiting, instance) = {
        let e = editor.borrow();
        (e.client.next_deadline(), e.deadline, e.instance)
    };
    if next == waiting.map(|(_, at)| at) {
        return;
    }
    if let Some((timer, _)) = waiting {
        unsafe { (api().mimiDestroyTimer)(timer) };
    }
    let deadline = next.and_then(|at| {
        let wait = at.saturating_duration_since(Instant::now());
        after(instance, wait, on_deadline, id).map(|timer| (timer, at))
    });
    editor.borrow_mut().deadline = deadline;
}

unsafe extern "C" fn on_deadline(event: *const MimiEventDataBaseHeader, id: *mut c_void) {
    let id = id as u64;
    let timer = unsafe { (*event.cast::<MimiEventDataTimerFired>()).timer };
    unsafe { (api().mimiDestroyTimer)(timer) };
    let Some(editor) = get(id) else { return };
    editor.borrow_mut().deadline = None;
    drive(id, |c| c.tick(Instant::now()));
}

/// Hears the editor's node: its surface, its focus and its input, and its end. `kept`
/// is the editor (see `get`).
unsafe extern "C" fn on_node(event: *const MimiEventDataBaseHeader, kept: *mut c_void) {
    let kept = kept.cast::<Rc<RefCell<Editor>>>();
    let id = unsafe { (*kept).borrow().node.0 };
    macro_rules! event {
        ($ty:ty) => {
            unsafe { &*event.cast::<$ty>() }
        };
    }
    match unsafe { (*event).r#type } {
        MIMI_TYPE_EVENT_DATA_NODE_DESTROYED => {
            // The last the listener hears: what it kept goes here.
            let editor = unsafe { Box::from_raw(kept) };
            end(&editor);
            join_ended();
        }
        MIMI_TYPE_EVENT_DATA_SURFACE_READY => {
            ready(id);
            resized(id, event!(MimiEventDataSurfaceReady).size);
        }
        MIMI_TYPE_EVENT_DATA_SURFACE_RESIZED => {
            resized(id, event!(MimiEventDataSurfaceResized).size)
        }
        MIMI_TYPE_EVENT_DATA_FOCUS_CHANGED => {
            let focused = event!(MimiEventDataFocusChanged).focused != MIMI_FALSE;
            let Some(editor) = get(id) else { return };
            let active = {
                let mut e = editor.borrow_mut();
                e.focused = focused;
                e.window_active
            };
            drive(id, |c| c.set_focus(focused && active));
        }
        other => {
            if let Some(input) = unsafe { input_event(other, event) } {
                drive(id, |c| c.input(&input));
            }
        }
    }
}

/// Hears the editor's window: it stopping being the active one takes no focus from the
/// surface, and its caret stops all the same. `id` is the editor's node: the window may
/// outlive it.
unsafe extern "C" fn on_window(event: *const MimiEventDataBaseHeader, id: *mut c_void) {
    let id = id as u64;
    if unsafe { (*event).r#type } != MIMI_TYPE_EVENT_DATA_WINDOW_ACTIVE_CHANGED {
        return;
    }
    let active =
        unsafe { (*event.cast::<MimiEventDataWindowActiveChanged>()).active } != MIMI_FALSE;
    let Some(editor) = get(id) else { return };
    let focused = {
        let mut e = editor.borrow_mut();
        e.window_active = active;
        e.focused
    };
    drive(id, |c| c.set_focus(active && focused));
}

/// The surface exists: its native surface is acquired, for the renderer, and its window
/// is found, for the dialogs and to hear whether it's the active one.
fn ready(id: u64) {
    let api = api();
    let Some(editor) = get(id) else { return };
    let node = editor.borrow().node;
    let mut surface = MimiSurface::NULL;
    if unsafe { (api.mimiAcquireSurface)(node, &mut surface) } == MIMI_SUCCESS {
        editor.borrow_mut().surface = Some(surface);
    }
    let mut top = node;
    loop {
        let mut parent = MimiNode::NULL;
        if unsafe { (api.mimiGetParent)(top, &mut parent) } != MIMI_SUCCESS
            || parent == MimiNode::NULL
        {
            break;
        }
        top = parent;
    }
    let mut kind = 0;
    let window = unsafe { (api.mimiGetNodeKind)(top, &mut kind) } == MIMI_SUCCESS
        && kind == MIMI_NODE_KIND_WINDOW;
    if window
        && unsafe { (api.mimiAddNodeListener)(top, Some(on_window), id as *mut c_void) }
            == MIMI_SUCCESS
    {
        editor.borrow_mut().window = top;
    }
}

/// The surface's size in pixels, or its scale, changed. The first non-empty size builds
/// the renderer on the surface, unless there's no window to present to (mitsuami's
/// headless backend): the editor then runs without one.
fn resized(id: u64, size: MimiSurfaceSize) {
    let size = SurfaceSize {
        width: size.width,
        height: size.height,
        scale: size.scale,
    };
    if size.is_empty() {
        return;
    }
    let Some(editor) = get(id) else { return };
    let (rendering, instance, node, surface) = {
        let e = editor.borrow();
        (e.client.has_renderer(), e.instance, e.node, e.surface)
    };
    if rendering {
        drive(id, |c| c.resize(size));
        return;
    }
    let Some(native) = surface.and_then(|surface| surface::native(instance, node, surface)) else {
        return;
    };
    drive(id, |c| {
        if let Err(e) = c.attach_surface(native, size) {
            // The client quit the session (with nothing to show, a blank surface
            // shouldn't stay up); say why.
            eprintln!("bemtvi: {e:#}");
        }
    });
}

/// The node is gone: the editor stops. Its IO thread is told to, and joined once it has.
fn end(editor: &Rc<RefCell<Editor>>) {
    let api = api();
    let mut editor = editor.borrow_mut();
    editor
        .alive
        .store(false, std::sync::atomic::Ordering::Release);
    if let Some(io) = editor.io.take() {
        io.stop();
        RETIRED.with(|r| r.borrow_mut().push(io));
    }
    // Its GPU resources go now, then the native surface they were on.
    editor.client.detach_surface();
    if let Some(surface) = editor.surface.take() {
        unsafe { (api.mimiReleaseSurface)(surface) };
    }
    if let Some((timer, _)) = editor.deadline.take() {
        unsafe { (api.mimiDestroyTimer)(timer) };
    }
}

/// Joins the IO threads that ended: one nobody joins keeps its stack.
fn join_ended() {
    let ended: Vec<IoThread> = RETIRED.with(|r| {
        let (ended, running) = std::mem::take(&mut *r.borrow_mut())
            .into_iter()
            .partition(IoThread::is_finished);
        *r.borrow_mut() = running;
        ended
    });
    for io in ended {
        io.join();
    }
}

/// How many IO threads of editors that are gone haven't ended yet.
pub(crate) fn retired() -> usize {
    join_ended();
    RETIRED.with(|r| r.borrow().len())
}

/// The client's event for one of the surface's input events, or `None` for one the
/// client has no use for (the pointer leaving, raw motion) or another event.
unsafe fn input_event(
    ty: MimiStructureType,
    event: *const MimiEventDataBaseHeader,
) -> Option<InputEvent> {
    macro_rules! event {
        ($ty:ty) => {
            unsafe { &*event.cast::<$ty>() }
        };
    }
    let text = |text: *const c_char| {
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    };
    let point = |p: MimiOffset2Df| Point { x: p.x, y: p.y };
    Some(match ty {
        MIMI_TYPE_EVENT_DATA_SURFACE_KEY => {
            let e = event!(MimiEventDataSurfaceKey);
            InputEvent::Key {
                code: key_code(e.keyCode),
                pressed: e.pressed != MIMI_FALSE,
                text: (!e.text.is_null()).then(|| text(e.text)),
                unmodified: char::from_u32(e.unmodified).filter(|c| *c != '\0'),
                modifiers: modifiers(e.modifiers),
            }
        }
        MIMI_TYPE_EVENT_DATA_SURFACE_TEXT => {
            InputEvent::Text(text(event!(MimiEventDataSurfaceText).text))
        }
        MIMI_TYPE_EVENT_DATA_SURFACE_PREEDIT => {
            let e = event!(MimiEventDataSurfacePreedit);
            InputEvent::Preedit {
                text: text(e.text),
                cursor: usize::try_from(e.cursor).ok(),
            }
        }
        MIMI_TYPE_EVENT_DATA_SURFACE_DELETE_SURROUNDING => {
            let e = event!(MimiEventDataSurfaceDeleteSurrounding);
            InputEvent::DeleteSurrounding {
                before: e.before as usize,
                after: e.after as usize,
            }
        }
        MIMI_TYPE_EVENT_DATA_SURFACE_POINTER_MOVED => {
            let e = event!(MimiEventDataSurfacePointerMoved);
            InputEvent::PointerMoved {
                position: point(e.position),
                modifiers: modifiers(e.modifiers),
            }
        }
        MIMI_TYPE_EVENT_DATA_SURFACE_BUTTON => {
            let e = event!(MimiEventDataSurfaceButton);
            InputEvent::Button {
                button: match e.button {
                    MIMI_MOUSE_BUTTON_PRIMARY => MouseButton::Primary,
                    MIMI_MOUSE_BUTTON_SECONDARY => MouseButton::Secondary,
                    MIMI_MOUSE_BUTTON_MIDDLE => MouseButton::Middle,
                    _ => MouseButton::Other,
                },
                pressed: e.pressed != MIMI_FALSE,
                position: point(e.position),
                modifiers: modifiers(e.modifiers),
            }
        }
        MIMI_TYPE_EVENT_DATA_SURFACE_SCROLL => {
            let e = event!(MimiEventDataSurfaceScroll);
            let (x, y) = (e.delta.x, e.delta.y);
            InputEvent::Scroll {
                delta: if e.unit == MIMI_SCROLL_UNIT_LINES {
                    ScrollDelta::Lines { x, y }
                } else {
                    ScrollDelta::Points { x, y }
                },
                modifiers: modifiers(e.modifiers),
            }
        }
        _ => return None,
    })
}

fn modifiers(held: MimiKeyModifierFlags) -> Modifiers {
    Modifiers {
        shift: held & MIMI_KEY_MODIFIER_SHIFT_BIT != 0,
        control: held & MIMI_KEY_MODIFIER_CONTROL_BIT != 0,
        alt: held & MIMI_KEY_MODIFIER_ALT_BIT != 0,
        meta: held & MIMI_KEY_MODIFIER_META_BIT != 0,
    }
}

/// A key's place, in the client's type: the keys it names by name, the rest by the
/// character they type on a US layout.
fn key_code(code: MimiKeyCode) -> KeyCode {
    match code {
        MIMI_KEY_CODE_ESCAPE => KeyCode::Escape,
        MIMI_KEY_CODE_ENTER => KeyCode::Enter,
        MIMI_KEY_CODE_NUMPAD_ENTER => KeyCode::NumpadEnter,
        MIMI_KEY_CODE_BACKSPACE => KeyCode::Backspace,
        MIMI_KEY_CODE_TAB => KeyCode::Tab,
        MIMI_KEY_CODE_DELETE => KeyCode::Delete,
        MIMI_KEY_CODE_INSERT => KeyCode::Insert,
        MIMI_KEY_CODE_ARROW_LEFT => KeyCode::ArrowLeft,
        MIMI_KEY_CODE_ARROW_RIGHT => KeyCode::ArrowRight,
        MIMI_KEY_CODE_ARROW_UP => KeyCode::ArrowUp,
        MIMI_KEY_CODE_ARROW_DOWN => KeyCode::ArrowDown,
        MIMI_KEY_CODE_HOME => KeyCode::Home,
        MIMI_KEY_CODE_END => KeyCode::End,
        MIMI_KEY_CODE_PAGE_UP => KeyCode::PageUp,
        MIMI_KEY_CODE_PAGE_DOWN => KeyCode::PageDown,
        MIMI_KEY_CODE_F1..=MIMI_KEY_CODE_F12 => KeyCode::F((code - MIMI_KEY_CODE_F1 + 1) as u8),
        other => us_char(other).map_or(KeyCode::Other, KeyCode::Character),
    }
}

/// The character a key types on a US layout, for the keys that type one.
fn us_char(code: MimiKeyCode) -> Option<char> {
    Some(match code {
        MIMI_KEY_CODE_KEY_A..=MIMI_KEY_CODE_KEY_Z => {
            char::from(b'a' + (code - MIMI_KEY_CODE_KEY_A) as u8)
        }
        MIMI_KEY_CODE_DIGIT_0..=MIMI_KEY_CODE_DIGIT_9 => {
            char::from(b'0' + (code - MIMI_KEY_CODE_DIGIT_0) as u8)
        }
        MIMI_KEY_CODE_SPACE => ' ',
        MIMI_KEY_CODE_BACKQUOTE => '`',
        MIMI_KEY_CODE_MINUS => '-',
        MIMI_KEY_CODE_EQUAL => '=',
        MIMI_KEY_CODE_BRACKET_LEFT => '[',
        MIMI_KEY_CODE_BRACKET_RIGHT => ']',
        MIMI_KEY_CODE_BACKSLASH => '\\',
        MIMI_KEY_CODE_SEMICOLON => ';',
        MIMI_KEY_CODE_QUOTE => '\'',
        MIMI_KEY_CODE_COMMA => ',',
        MIMI_KEY_CODE_PERIOD => '.',
        MIMI_KEY_CODE_SLASH => '/',
        _ => return None,
    })
}
