//! `MIMI_BTV_editor`, through its C functions alone, as an app on mimi drives it: an
//! editor node is made in the instance's `Ui`, runs commands, opens files, sends its
//! config's messages as events with their JSON, quits with an event, and stops with its
//! node. Runs on mitsuami's headless backend, whose `GpuSurface` has nothing to present
//! to: what's tested is the editor behind the node, not its pixels. Every editor reads
//! no config but a test's own and persists nothing.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::time::{Duration, Instant};

use bemtvi_mitsuami::EditorHandle;
use bemtvi_mitsuami_ffi::*;
use mitsuami::core::{NodeId, Ui, View};
use mitsuami_ffi::*;
use mitsuami_test::TestApp;

// The test binary is a library of the core and the editor, as a host's is.
mitsuami_ffi::extensions![bemtvi_mitsuami_ffi];

const TIMEOUT: Duration = Duration::from_secs(20);

/// What the app heard, in order.
#[derive(Clone, Debug, PartialEq)]
enum Heard {
    Message {
        node: u64,
        user: String,
        name: String,
        json: serde_json::Value,
    },
    Exited {
        node: u64,
        user: String,
    },
    Destroyed {
        node: u64,
        user: String,
    },
}

thread_local! {
    static HEARD: RefCell<Vec<Heard>> = const { RefCell::new(Vec::new()) };
}

unsafe fn c_text(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into()
}

unsafe extern "C" fn on_event(event: *const MimiEventDataBaseHeader, _user: *mut c_void) {
    let heard = unsafe {
        match (*event).r#type {
            MIMI_TYPE_EVENT_DATA_EDITOR_MESSAGE_RECEIVED_BTV => {
                let e = &*(event as *const MimiEventDataEditorMessageReceivedBTV);
                Heard::Message {
                    node: e.node.0,
                    user: c_text(e.nodeUserData as *const c_char),
                    name: c_text(e.name),
                    json: serde_json::from_str(&c_text(e.payloadJson))
                        .expect("the payload is JSON"),
                }
            }
            MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV => {
                let e = &*(event as *const MimiEventDataEditorExitedBTV);
                Heard::Exited {
                    node: e.node.0,
                    user: c_text(e.nodeUserData as *const c_char),
                }
            }
            MIMI_TYPE_EVENT_DATA_NODE_DESTROYED => {
                let e = &*(event as *const MimiEventDataNodeHeader);
                Heard::Destroyed {
                    node: e.node.0,
                    user: c_text(e.nodeUserData as *const c_char),
                }
            }
            _ => return,
        }
    };
    HEARD.with(|h| h.borrow_mut().push(heard));
}

fn heard() -> Vec<Heard> {
    HEARD.with(|h| h.borrow().clone())
}

static MESSAGES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

unsafe extern "C" fn on_message(
    _severity: MimiDebugMessageSeverityFlags,
    data: *const MimiDebugMessengerCallbackData,
    _user: *mut c_void,
) {
    let data = unsafe { &*data };
    MESSAGES
        .lock()
        .unwrap()
        .push(unsafe { c_text(data.messageId) });
}

/// The id of the last message the debug messenger got.
fn last_id() -> String {
    MESSAGES.lock().unwrap().last().cloned().unwrap_or_default()
}

const EXTENSION_NAME: &CStr = c"MIMI_BTV_editor";

/// An instance driving the test's `Ui`, with the editor extension enabled or not.
struct Instance(MimiInstance);

impl Instance {
    fn attach(ui: &Ui, enabled: bool) -> Instance {
        HEARD.with(|h| h.borrow_mut().clear());
        let messenger = MimiDebugMessengerCreateInfo {
            r#type: MIMI_TYPE_DEBUG_MESSENGER_CREATE_INFO,
            next: std::ptr::null(),
            messageSeverities: 0,
            pfnUserCallback: Some(on_message),
            userData: std::ptr::null_mut(),
        };
        let names = [EXTENSION_NAME.as_ptr()];
        let info = MimiInstanceCreateInfo {
            r#type: MIMI_TYPE_INSTANCE_CREATE_INFO,
            next: (&messenger as *const MimiDebugMessengerCreateInfo).cast(),
            flags: 0,
            applicationInfo: MimiApplicationInfo {
                id: c"com.example.Editor".as_ptr(),
                name: c"Editor".as_ptr(),
                apiVersion: mimiGetApiVersion(),
            },
            iconName: std::ptr::null(),
            iconFile: std::ptr::null(),
            enabledExtensionCount: u32::from(enabled),
            enabledExtensionNames: names.as_ptr(),
            pfnEventCallback: Some(on_event),
            userData: std::ptr::null_mut(),
        };
        let mut instance = MimiInstance(0);
        assert_eq!(
            unsafe { mimiCreateInstance(&info, &mut instance) },
            MIMI_SUCCESS
        );
        assert_eq!(host::attach(instance, ui), MIMI_SUCCESS);
        Instance(instance)
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        assert_eq!(mimiDestroyInstance(self.0), MIMI_SUCCESS);
    }
}

/// A node the C API made, mounted as a view.
struct Adopt(MimiNode);

impl View for Adopt {
    fn build(self, _: &Ui) -> NodeId {
        NodeId::from_raw(self.0 .0)
    }
}

/// A create info for a normal editor on no config and no shada, its `userData` the
/// string `user`, with the host name `test` (so its Lua can `btv.host.send`).
fn info(user: &'static CStr) -> MimiEditorCreateInfoBTV {
    MimiEditorCreateInfoBTV {
        r#type: MIMI_TYPE_EDITOR_CREATE_INFO_BTV,
        next: std::ptr::null(),
        parent: MimiNode::NULL,
        userData: user.as_ptr() as *mut c_void,
        flags: 0,
        configDir: std::ptr::null(),
        file: std::ptr::null(),
        shadaNamespace: std::ptr::null(),
        hostName: c"test".as_ptr(),
        enabledCommandCount: 0,
        enabledCommandNames: std::ptr::null(),
        disabledCommandCount: 0,
        disabledCommandNames: std::ptr::null(),
        label: std::ptr::null(),
    }
}

fn create(instance: &Instance, info: &MimiEditorCreateInfoBTV) -> MimiNode {
    let mut node = MimiNode::NULL;
    assert_eq!(
        unsafe { mimiCreateEditorBTV(instance.0, info, &mut node) },
        MIMI_SUCCESS,
        "{}",
        last_id()
    );
    node
}

fn run(editor: MimiNode, command: &str) -> MimiResult {
    let command = CString::new(command).unwrap();
    unsafe { mimiRunEditorCommandBTV(editor, command.as_ptr()) }
}

async fn until(app: &TestApp, what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !done() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}; heard {:?}",
            heard()
        );
        app.settle().await;
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The messages `editor` sent, by name.
fn messages(editor: MimiNode, name: &str) -> Vec<serde_json::Value> {
    heard()
        .into_iter()
        .filter_map(|h| match h {
            Heard::Message {
                node,
                name: n,
                json,
                ..
            } if node == editor.0 && n == name => Some(json),
            _ => None,
        })
        .collect()
}

/// The editor's buffer, as its Lua sends it: a round trip through `:lua` and
/// `btv.host.send`, so whatever the editor was told before has landed.
async fn lines(app: &TestApp, editor: MimiNode) -> serde_json::Value {
    let before = messages(editor, "lines").len();
    assert_eq!(
        run(
            editor,
            "lua btv.host.send('lines', btv.buf.lines(0, 0, -1))"
        ),
        MIMI_SUCCESS
    );
    until(app, "the editor's lines", || {
        messages(editor, "lines").len() > before
    })
    .await;
    messages(editor, "lines").pop().unwrap()
}

fn exits(editor: MimiNode) -> usize {
    heard()
        .iter()
        .filter(|h| matches!(h, Heard::Exited { node, .. } if *node == editor.0))
        .count()
}

/// `close(&handle)`, failing the run if it doesn't come back: the threads of an editor
/// whose node went must end.
fn close(handle: &EditorHandle) -> bool {
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let watchdog = std::thread::spawn(move || {
        if finished.recv_timeout(TIMEOUT).is_err() {
            eprintln!("EditorHandle::close did not return within {TIMEOUT:?}");
            std::process::exit(1);
        }
    });
    let panicked = handle.close();
    let _ = done.send(());
    let _ = watchdog.join();
    panicked
}

/// The editor runs: commands edit its buffer, and what its Lua sends comes as an event
/// about its node, with its `userData` and the payload as JSON.
#[mitsuami_test::test]
async fn runs_commands_and_sends_its_messages(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let editor = create(&instance, &info(c"first"));
    app.mount(move || Adopt(editor));
    app.settle().await;

    assert_eq!(run(editor, "normal! ihello embed"), MIMI_SUCCESS);
    assert_eq!(
        lines(&app, editor).await,
        serde_json::json!(["hello embed"])
    );
    assert_eq!(
        run(editor, "lua btv.host.send('state', { host = btv.host.name(), n = 3, ok = true, nested = { 1.5 } })"),
        MIMI_SUCCESS
    );
    until(&app, "the state message", || {
        !messages(editor, "state").is_empty()
    })
    .await;
    let message = heard()
        .into_iter()
        .find(|h| matches!(h, Heard::Message { name, .. } if name == "state"))
        .unwrap();
    assert_eq!(
        message,
        Heard::Message {
            node: editor.0,
            user: "first".into(),
            name: "state".into(),
            json: serde_json::json!({ "host": "test", "n": 3, "ok": true, "nested": [1.5] }),
        }
    );
    // A message with no payload is `null`.
    assert_eq!(run(editor, "lua btv.host.send('ping')"), MIMI_SUCCESS);
    until(&app, "the ping", || !messages(editor, "ping").is_empty()).await;
    assert_eq!(messages(editor, "ping"), [serde_json::Value::Null]);
    assert_eq!(exits(editor), 0);
}

/// `mimiOpenEditorFileBTV` opens a file by its path, whatever characters it has: a `|`
/// would end an unescaped `:edit`, a space split it.
#[mitsuami_test::test]
async fn opens_a_file_by_its_path(app: TestApp) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a |b.txt");
    std::fs::write(&path, "from disk\n").unwrap();
    let instance = Instance::attach(app.ui(), true);
    let editor = create(&instance, &info(c"open"));
    app.mount(move || Adopt(editor));
    app.settle().await;

    let c_path = CString::new(path.to_str().unwrap()).unwrap();
    assert_eq!(
        unsafe { mimiOpenEditorFileBTV(editor, c_path.as_ptr()) },
        MIMI_SUCCESS
    );
    assert_eq!(lines(&app, editor).await, serde_json::json!(["from disk"]));
    assert_eq!(
        unsafe { mimiOpenEditorFileBTV(editor, c"".as_ptr()) },
        MIMI_ERROR_VALIDATION_FAILURE
    );
    assert_eq!(last_id(), "MIMI-OpenEditorFileBTV-path-empty");
}

/// The editor's config directory runs as it starts, and the views-only preset locks it
/// to its file and takes Lua away, unless the app gives it back.
#[mitsuami_test::test]
async fn starts_on_its_config_and_its_preset(app: TestApp) {
    let config = tempfile::tempdir().unwrap();
    std::fs::write(
        config.path().join("init.lua"),
        "btv.host.send('started', { host = btv.host.name() })\n",
    )
    .unwrap();
    let files = tempfile::tempdir().unwrap();
    let file = files.path().join("only.txt");
    std::fs::write(&file, "the one file\n").unwrap();
    let other = files.path().join("other.txt");
    std::fs::write(&other, "another\n").unwrap();

    let instance = Instance::attach(app.ui(), true);
    let config_dir = CString::new(config.path().to_str().unwrap()).unwrap();
    let c_file = CString::new(file.to_str().unwrap()).unwrap();
    let given_back = [c"lua".as_ptr()];
    let mut locked = info(c"locked");
    locked.flags = MIMI_EDITOR_CREATE_VIEWS_ONLY_BIT_BTV;
    locked.configDir = config_dir.as_ptr();
    locked.file = c_file.as_ptr();
    locked.enabledCommandCount = 1;
    locked.enabledCommandNames = given_back.as_ptr();
    let editor = create(&instance, &locked);
    app.mount(move || Adopt(editor));
    until(&app, "the config's message", || {
        !messages(editor, "started").is_empty()
    })
    .await;
    assert_eq!(
        messages(editor, "started"),
        [serde_json::json!({ "host": "test" })]
    );
    assert_eq!(
        lines(&app, editor).await,
        serde_json::json!(["the one file"])
    );
    // Locked to its file: another one doesn't open (the editor says `E5801`).
    let c_other = CString::new(other.to_str().unwrap()).unwrap();
    assert_eq!(
        unsafe { mimiOpenEditorFileBTV(editor, c_other.as_ptr()) },
        MIMI_SUCCESS
    );
    assert_eq!(
        lines(&app, editor).await,
        serde_json::json!(["the one file"])
    );
}

/// A command the app takes away is refused in the editor.
#[mitsuami_test::test]
async fn takes_commands_away(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let taken = [c"normal".as_ptr()];
    let mut without = info(c"without");
    without.disabledCommandCount = 1;
    without.disabledCommandNames = taken.as_ptr();
    let editor = create(&instance, &without);
    app.mount(move || Adopt(editor));
    app.settle().await;
    assert_eq!(run(editor, "normal! ityped"), MIMI_SUCCESS);
    assert_eq!(lines(&app, editor).await, serde_json::json!([""]));
    assert_eq!(run(editor, "s/^/substituted/"), MIMI_SUCCESS);
    assert_eq!(
        lines(&app, editor).await,
        serde_json::json!(["substituted"])
    );
}

/// Asking to quit is `:qa`: refused while a buffer is unsaved, so the editor stays up;
/// quitting now ends it. Each ending is one `EXITED`, after which the node is still the
/// app's to destroy and the editor can't be driven.
#[mitsuami_test::test]
async fn quits_when_asked_and_says_so(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let modified = create(&instance, &info(c"modified"));
    let clean = create(&instance, &info(c"clean"));
    app.mount(move || {
        mitsuami::prelude::Column::new()
            .child(Adopt(modified))
            .child(Adopt(clean))
    });
    app.settle().await;

    assert_eq!(run(modified, "normal! iunsaved"), MIMI_SUCCESS);
    assert_eq!(lines(&app, modified).await, serde_json::json!(["unsaved"]));
    assert_eq!(mimiRequestEditorQuitBTV(modified), MIMI_SUCCESS);
    // A round trip after the refused `:qa`: the editor is still there to answer.
    assert_eq!(lines(&app, modified).await, serde_json::json!(["unsaved"]));
    assert_eq!(exits(modified), 0);

    assert_eq!(mimiQuitEditorBTV(modified), MIMI_SUCCESS);
    until(&app, "the modified editor's exit", || exits(modified) == 1).await;
    assert_eq!(mimiRequestEditorQuitBTV(clean), MIMI_SUCCESS);
    until(&app, "the clean editor's exit", || exits(clean) == 1).await;
    assert!(heard().contains(&Heard::Exited {
        node: clean.0,
        user: "clean".into()
    }));

    // Quit, the node stays, and says the editor is gone.
    assert_eq!(run(modified, "normal! ix"), MIMI_ERROR_EDITOR_EXITED_BTV);
    assert_eq!(last_id(), "MIMI-RunEditorCommandBTV-exited");
    assert_eq!(mimiQuitEditorBTV(clean), MIMI_ERROR_EDITOR_EXITED_BTV);
    for _ in 0..5 {
        app.settle().await;
    }
    assert_eq!((exits(modified), exits(clean)), (1, 1), "one EXITED each");
    assert_eq!(mimiDestroyNode(modified), MIMI_SUCCESS);
    assert_eq!(mimiDestroyNode(clean), MIMI_SUCCESS);
}

/// Destroying the node stops the editor: its threads end, it sends nothing more
/// (`NODE_DESTROYED` is the last event about it, with its `userData`), and the node's
/// handle is gone for the extension's functions too.
#[mitsuami_test::test]
async fn destroying_the_node_stops_the_editor(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let editor = create(&instance, &info(c"gone"));
    app.mount(move || Adopt(editor));
    app.settle().await;
    assert_eq!(lines(&app, editor).await, serde_json::json!([""]));
    let handle = editor_handle(editor).expect("an editor's handle");
    assert!(handle.is_running());

    assert_eq!(mimiDestroyNode(editor), MIMI_SUCCESS);
    app.settle().await;
    assert!(editor_handle(editor).is_none());
    assert!(!handle.is_running());
    assert!(!close(&handle), "no editor thread panicked");
    for _ in 0..5 {
        app.settle().await;
    }
    let about: Vec<Heard> = heard()
        .into_iter()
        .filter(|h| match h {
            Heard::Message { node, .. }
            | Heard::Exited { node, .. }
            | Heard::Destroyed { node, .. } => *node == editor.0,
        })
        .collect();
    assert_eq!(
        about.last(),
        Some(&Heard::Destroyed {
            node: editor.0,
            user: "gone".into()
        })
    );
    assert_eq!(
        exits(editor),
        0,
        "a destroyed editor didn't quit: it was stopped"
    );
    assert_eq!(run(editor, "normal! ix"), MIMI_ERROR_HANDLE_INVALID);
}

/// What the app can get wrong is an error code and a message naming the check, and
/// changes nothing; without the extension enabled, its functions aren't there.
#[mitsuami_test::test]
async fn refuses_what_it_cant_take(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let mut node = MimiNode::NULL;
    let refused = |info: *const MimiEditorCreateInfoBTV, node: &mut MimiNode| {
        let result = unsafe { mimiCreateEditorBTV(instance.0, info, node) };
        assert_eq!(*node, MimiNode::NULL, "nothing was made");
        result
    };

    assert_eq!(
        refused(std::ptr::null(), &mut node),
        MIMI_ERROR_VALIDATION_FAILURE
    );
    let mut wrong = info(c"x");
    wrong.r#type = MIMI_TYPE_INSTANCE_CREATE_INFO;
    assert_eq!(refused(&wrong, &mut node), MIMI_ERROR_VALIDATION_FAILURE);

    let mut bits = info(c"x");
    bits.flags = 0x100;
    assert_eq!(refused(&bits, &mut node), MIMI_ERROR_VALIDATION_FAILURE);
    assert_eq!(last_id(), "MIMI-CreateEditorBTV-createInfo-flags-bits");

    let mut both = info(c"x");
    both.flags = MIMI_EDITOR_CREATE_USER_CONFIG_BIT_BTV;
    both.configDir = c"/somewhere".as_ptr();
    assert_eq!(refused(&both, &mut node), MIMI_ERROR_VALIDATION_FAILURE);
    assert_eq!(
        last_id(),
        "MIMI-CreateEditorBTV-createInfo-configDir-conflict"
    );

    let mut stores = info(c"x");
    stores.flags = MIMI_EDITOR_CREATE_USER_SHADA_BIT_BTV;
    stores.shadaNamespace = c"app".as_ptr();
    assert_eq!(refused(&stores, &mut node), MIMI_ERROR_VALIDATION_FAILURE);
    assert_eq!(
        last_id(),
        "MIMI-CreateEditorBTV-createInfo-shadaNamespace-conflict"
    );

    let mut counted = info(c"x");
    counted.enabledCommandCount = 2;
    assert_eq!(refused(&counted, &mut node), MIMI_ERROR_VALIDATION_FAILURE);

    // An editor whose session can't start: a shada namespace that isn't a safe name.
    let mut unsafe_name = info(c"x");
    unsafe_name.shadaNamespace = c"../escape".as_ptr();
    assert_eq!(
        refused(&unsafe_name, &mut node),
        MIMI_ERROR_INITIALIZATION_FAILED
    );
    assert_eq!(last_id(), "MIMI-CreateEditorBTV-session");

    // The extension's functions take editors only.
    let core = MimiNodeCreateInfo {
        r#type: MIMI_TYPE_NODE_CREATE_INFO,
        next: std::ptr::null(),
        kind: MIMI_NODE_KIND_TEXT,
        parent: MimiNode::NULL,
        userData: std::ptr::null_mut(),
        text: std::ptr::null(),
    };
    let mut text = MimiNode::NULL;
    assert_eq!(
        unsafe { mimiCreateNode(instance.0, &core, &mut text) },
        MIMI_SUCCESS
    );
    assert_eq!(run(text, "normal! ix"), MIMI_ERROR_VALIDATION_FAILURE);
    assert_eq!(last_id(), "MIMI-RunEditorCommandBTV-editor-kind");
    assert_eq!(mimiQuitEditorBTV(MimiNode::NULL), MIMI_ERROR_HANDLE_INVALID);

    let editor = create(&instance, &info(c"x"));
    assert_eq!(run(editor, "  "), MIMI_ERROR_VALIDATION_FAILURE);
    assert_eq!(last_id(), "MIMI-RunEditorCommandBTV-command-empty");
    assert_eq!(mimiDestroyNode(editor), MIMI_SUCCESS);
    assert_eq!(mimiDestroyNode(text), MIMI_SUCCESS);
    drop(instance);

    let without = Instance::attach(app.ui(), false);
    let mut node = MimiNode::NULL;
    assert_eq!(
        unsafe { mimiCreateEditorBTV(without.0, &info(c"x"), &mut node) },
        MIMI_ERROR_FUNCTION_UNSUPPORTED
    );
    assert_eq!(last_id(), "MIMI-CreateEditorBTV-not-enabled");
}

mitsuami_test::main!();
