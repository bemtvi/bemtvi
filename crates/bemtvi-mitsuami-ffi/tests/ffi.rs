//! `MIMI_BTV_editor`, through its C functions alone, as an app on mimi drives it: an
//! editor node is made in the instance's `Ui`, runs commands, opens files, sends its
//! config's messages as events with their JSON, quits with an event, and stops with its
//! node. Runs on mitsuami's headless backend, whose `GpuSurface` has nothing to present
//! to: what's tested is the editor behind the node, not its pixels. Every editor reads
//! no config but a test's own and persists nothing.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::time::{Duration, Instant};

use mitsuami::core::{NodeId, Ui, View};
use mitsuami_ffi::*;
use mitsuami_test::TestApp;

// The extension's types, on the host's: the plug-in's own source.
mod sys {
    pub use mitsuami_ffi::*;
}
#[path = "../src/api.rs"]
mod api;
use api::*;

// The test is a host: mitsuami, its C API and its platform's extensions (the editor
// draws through its surface's), as libmitsuami is. The editor isn't in it: it's the
// plug-in the crate builds, loaded as the tests run.
mitsuami_ffi::extensions![; mitsuami_ffi_platform::EXTENSIONS];

/// The plug-in's functions, and the two it has for these tests.
struct Plugin {
    create: unsafe extern "C" fn(
        MimiInstance,
        *const MimiEditorCreateInfoBTV,
        *mut MimiNode,
    ) -> MimiResult,
    run: unsafe extern "C" fn(MimiNode, *const c_char) -> MimiResult,
    open: unsafe extern "C" fn(MimiNode, *const c_char) -> MimiResult,
    request_quit: extern "C" fn(MimiNode) -> MimiResult,
    quit: extern "C" fn(MimiNode) -> MimiResult,
    execute: unsafe extern "C" fn(
        MimiNode,
        *const c_char,
        *const c_char,
        *mut c_void,
        *mut MimiRequest,
    ) -> MimiResult,
    retired: extern "C" fn() -> u32,
    is_editor: extern "C" fn(MimiNode) -> MimiBool32,
    renders: extern "C" fn(MimiNode) -> MimiBool32,
}

/// The plug-in's library, built now: Cargo builds a test's own crate for the tests to
/// link, and a plug-in isn't linked, so a stale one would be loaded. Cargo says where
/// it put it.
fn built() -> std::path::PathBuf {
    let mut build = std::process::Command::new(env!("CARGO"));
    build.args([
        "build",
        "--package",
        env!("CARGO_PKG_NAME"),
        "--lib",
        "--message-format=json",
    ]);
    build
        .arg("--manifest-path")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
    if !cfg!(debug_assertions) {
        build.arg("--release");
    }
    let out = build
        .stderr(std::process::Stdio::inherit())
        .output()
        .expect("cargo runs");
    assert!(out.status.success(), "the plug-in doesn't build");
    // The line of the library's artifact names its files: the one with the platform's
    // ending is the library.
    let report = String::from_utf8(out.stdout).expect("cargo's report is UTF-8");
    report
        .lines()
        .filter(|line| line.contains("\"compiler-artifact\"") && line.contains("\"cdylib\""))
        .flat_map(|line| line.split('"'))
        .find(|text| text.ends_with(std::env::consts::DLL_SUFFIX))
        .map(std::path::PathBuf::from)
        .expect("cargo built the plug-in's library")
}

/// Loads the plug-in into the host's library, once, as an app would
/// (`mimiLoadExtensionLibrary`). Its functions
/// are taken by name from the same library, so the tests call them whether an instance
/// enabled the extension or not.
fn plugin() -> &'static Plugin {
    static PLUGIN: std::sync::OnceLock<Plugin> = std::sync::OnceLock::new();
    PLUGIN.get_or_init(|| {
        let path = built();
        assert!(path.exists(), "{} isn't built", path.display());
        let c_path = CString::new(path.to_str().expect("a UTF-8 path")).unwrap();
        assert_eq!(
            unsafe { mimiLoadExtensionLibrary(c_path.as_ptr()) },
            MIMI_SUCCESS
        );
        // The same library, already loaded: kept for the process, as the host keeps it.
        let library = Box::leak(Box::new(
            unsafe { libloading::Library::new(&path) }.expect("the plug-in loads"),
        ));
        unsafe {
            Plugin {
                create: *library.get(b"mimiCreateEditorBTV\0").unwrap(),
                run: *library.get(b"mimiRunEditorCommandBTV\0").unwrap(),
                open: *library.get(b"mimiOpenEditorFileBTV\0").unwrap(),
                request_quit: *library.get(b"mimiRequestEditorQuitBTV\0").unwrap(),
                quit: *library.get(b"mimiQuitEditorBTV\0").unwrap(),
                execute: *library.get(b"mimiExecuteEditorLuaBTV\0").unwrap(),
                retired: *library.get(b"bemtviRetiredEditorThreads\0").unwrap(),
                is_editor: *library.get(b"bemtviIsEditor\0").unwrap(),
                renders: *library.get(b"bemtviEditorRenders\0").unwrap(),
            }
        }
    })
}

#[allow(non_snake_case)]
unsafe fn mimiCreateEditorBTV(
    instance: MimiInstance,
    info: *const MimiEditorCreateInfoBTV,
    node: *mut MimiNode,
) -> MimiResult {
    unsafe { (plugin().create)(instance, info, node) }
}

#[allow(non_snake_case)]
unsafe fn mimiRunEditorCommandBTV(editor: MimiNode, command: *const c_char) -> MimiResult {
    unsafe { (plugin().run)(editor, command) }
}

#[allow(non_snake_case)]
unsafe fn mimiOpenEditorFileBTV(editor: MimiNode, path: *const c_char) -> MimiResult {
    unsafe { (plugin().open)(editor, path) }
}

#[allow(non_snake_case)]
fn mimiRequestEditorQuitBTV(editor: MimiNode) -> MimiResult {
    (plugin().request_quit)(editor)
}

#[allow(non_snake_case)]
fn mimiQuitEditorBTV(editor: MimiNode) -> MimiResult {
    (plugin().quit)(editor)
}

#[allow(non_snake_case)]
unsafe fn mimiExecuteEditorLuaBTV(
    editor: MimiNode,
    code: *const c_char,
    args: *const c_char,
    user: *mut c_void,
    request: *mut MimiRequest,
) -> MimiResult {
    unsafe { (plugin().execute)(editor, code, args, user, request) }
}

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
    Answered {
        request: u64,
        user: String,
        outcome: MimiRequestOutcome,
        result: Option<serde_json::Value>,
        message: Option<String>,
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
            MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV => {
                let e = &*(event as *const MimiEventDataEditorLuaAnsweredBTV);
                // The core reads an answer's header from any event, as a binding does.
                let mut header: MimiEventDataRequestHeader = std::mem::zeroed();
                assert_eq!(mimiGetEventRequest(event, &mut header), MIMI_SUCCESS);
                assert_eq!(
                    (header.request, header.userData, header.outcome),
                    (e.request, e.userData, e.outcome)
                );
                let optional = |text: *const c_char| (!text.is_null()).then(|| c_text(text));
                Heard::Answered {
                    request: e.request.0,
                    user: c_text(e.userData as *const c_char),
                    outcome: e.outcome,
                    result: optional(e.resultJson)
                        .map(|json| serde_json::from_str(&json).expect("the result is JSON")),
                    message: optional(e.message),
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
        // Loaded before the instance that enables it.
        plugin();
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
/// would end an unescaped `:edit`, a space split it, and `%` and `#` would stand for the
/// current and alternate file. Windows refuses `|` in a file name, and its `:edit`
/// escapes only `%` and `#`.
#[mitsuami_test::test]
async fn opens_a_file_by_its_path(app: TestApp) {
    let dir = tempfile::tempdir().unwrap();
    let name = if cfg!(windows) {
        "a b%#.txt"
    } else {
        "a |b%#.txt"
    };
    let path = dir.path().join(name);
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
    assert_ne!((plugin().is_editor)(editor), MIMI_FALSE);

    assert_eq!(mimiDestroyNode(editor), MIMI_SUCCESS);
    app.settle().await;
    assert_eq!((plugin().is_editor)(editor), MIMI_FALSE);
    until(&app, "the editor's threads to end", || {
        (plugin().retired)() == 0
    })
    .await;
    for _ in 0..5 {
        app.settle().await;
    }
    let about: Vec<Heard> = heard()
        .into_iter()
        .filter(|h| match h {
            Heard::Message { node, .. }
            | Heard::Exited { node, .. }
            | Heard::Destroyed { node, .. } => *node == editor.0,
            Heard::Answered { .. } => false,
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
        flags: 0,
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

/// A plug-in never unloads, so its functions stay callable after `mimiDestroyInstance`:
/// with no instance they refuse the call (`CALL_ORDER_INVALID`) and leave the editor
/// alone. An instance attached to a host's `Ui` doesn't own its tree, so the node lives
/// on there and a later instance on the same `Ui` reaches it; but that instance never
/// made it an editor, so it's refused as none (`VALIDATION_FAILURE`), not driven.
#[mitsuami_test::test]
async fn outlives_its_instance(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let editor = create(&instance, &info(c"x"));
    drop(instance);
    assert_eq!(run(editor, "normal! ix"), MIMI_ERROR_CALL_ORDER_INVALID);
    assert_eq!(mimiQuitEditorBTV(editor), MIMI_ERROR_CALL_ORDER_INVALID);
    assert_eq!(exits(editor), 0, "a refused quit quit the editor");

    let _next = Instance::attach(app.ui(), true);
    assert_eq!(run(editor, "normal! ix"), MIMI_ERROR_VALIDATION_FAILURE);
    assert_eq!(last_id(), "MIMI-RunEditorCommandBTV-editor-kind");
    assert_eq!(mimiQuitEditorBTV(editor), MIMI_ERROR_VALIDATION_FAILURE);
    assert_eq!(last_id(), "MIMI-QuitEditorBTV-editor-kind");
    assert_eq!(
        exits(editor),
        0,
        "the next instance quit the last one's editor"
    );
}

/// Keys typed on the editor's surface reach it as a user's do: the platform's key
/// events on its node, which the calls' side decodes (`SURFACE_KEY`) for the view, and
/// not the editor's C functions. Only reading the buffer back goes through those.
#[mitsuami_test::test]
async fn takes_keys_typed_on_its_surface(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let mut info = info(c"typed");
    info.label = c"typed editor".as_ptr();
    let editor = create(&instance, &info);
    app.mount(move || Adopt(editor));
    app.settle().await;

    let surface = app.get_by_label("typed editor");
    // Focused as assistive technology does, as the keyboard's keys go to the focused
    // node: the view hears it through the calls too.
    surface.focus().await;
    surface.type_text("ihello").await;
    surface.press(mitsuami::core::Key::Escape).await;
    // The keys go to the editor's server as typed; asked again until they've landed.
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let typed = lines(&app, editor).await;
        if typed == serde_json::json!(["hello"]) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the keys typed never reached the buffer: {typed}"
        );
    }
}

/// The editor's functions run on its instance's thread alone, where everything the
/// plug-in keeps for it lives (the view, its signals, the editors' records, the Lua
/// chunks that wait): from another thread they're refused (`WRONG_THREAD`) before they
/// reach any of it, and the editor goes on as before.
#[mitsuami_test::test]
async fn refuses_a_call_from_another_thread(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let editor = create(&instance, &info(c"threaded"));
    app.mount(move || Adopt(editor));
    app.settle().await;

    let (run_there, execute_there, create_there) =
        (plugin().run, plugin().execute, plugin().create);
    let raw_instance = instance.0;
    let refused = std::thread::spawn(move || {
        // Making one takes the instance, not a node: only the plug-in's own check has
        // the thread to go by.
        let made_there = info(c"made elsewhere");
        let mut made = MimiNode::NULL;
        let created = unsafe { create_there(raw_instance, &made_there, &mut made) };
        assert_eq!((created, made), (MIMI_ERROR_WRONG_THREAD, MimiNode::NULL));
        // Refused at the door, before a session starts or a view is built on this
        // thread: earlier, the core refused it only at its node listener, after both.
        assert_eq!(
            MESSAGES.lock().unwrap().last().map(String::as_str),
            Some("MIMI-CreateEditorBTV-thread")
        );
        let command = c"normal! ifrom elsewhere";
        let ran = unsafe { run_there(editor, command.as_ptr()) };
        let mut request = MimiRequest(0);
        let executed = unsafe {
            execute_there(
                editor,
                c"return 1".as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                &mut request,
            )
        };
        (ran, executed, request)
    })
    .join()
    .unwrap();
    assert_eq!(
        refused,
        (
            MIMI_ERROR_WRONG_THREAD,
            MIMI_ERROR_WRONG_THREAD,
            MimiRequest(0)
        )
    );
    assert!(
        MESSAGES
            .lock()
            .unwrap()
            .iter()
            .any(|id| id.ends_with("-thread")),
        "the refusal was said (by the core, finding the node's instance, or the plug-in)"
    );
    // Nothing reached it, and it takes the next call from its own thread.
    assert_eq!(lines(&app, editor).await, serde_json::json!([""]));
    assert_eq!(run(editor, "normal! ihome"), MIMI_SUCCESS);
    assert_eq!(lines(&app, editor).await, serde_json::json!(["home"]));
}

/// A parent that can't hold the editor (a text) refuses it as it refuses any node, and
/// no editor is made: `*editor` stays NULL and its threads end.
#[mitsuami_test::test]
async fn refuses_a_parent_that_cant_hold_it(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let text_info = MimiNodeCreateInfo {
        r#type: MIMI_TYPE_NODE_CREATE_INFO,
        next: std::ptr::null(),
        kind: MIMI_NODE_KIND_TEXT,
        flags: 0,
        parent: MimiNode::NULL,
        userData: std::ptr::null_mut(),
        text: std::ptr::null(),
    };
    let mut text = MimiNode::NULL;
    assert_eq!(
        unsafe { mimiCreateNode(instance.0, &text_info, &mut text) },
        MIMI_SUCCESS
    );
    let mut under_text = info(c"under a text");
    under_text.parent = text;
    let mut editor = MimiNode::NULL;
    assert_eq!(
        unsafe { mimiCreateEditorBTV(instance.0, &under_text, &mut editor) },
        MIMI_ERROR_VALIDATION_FAILURE
    );
    // The library's refusal, as for a core node under a text.
    assert!(
        MESSAGES
            .lock()
            .unwrap()
            .iter()
            .any(|id| id == "MIMI-AppendChildren-parent-kind"),
        "the refusal was said"
    );
    assert_eq!(editor, MimiNode::NULL);
    until(&app, "the refused editor's threads to end", || {
        (plugin().retired)() == 0
    })
    .await;
    assert_eq!(mimiDestroyNode(text), MIMI_SUCCESS);
}

/// The editor's deadlines fire on the calls' timers: a key typed alone that's the start of
/// a longer mapping (`j` of an insert-mode `jj`) is held, and after `'timeoutlen'` with
/// no more keys the editor's timer task flushes it, so it's typed after all. Only where
/// it draws: the client learns `'timeoutlen'` from the frames it's sent, and an editor
/// with no renderer (headless) is sent none, so it holds the key for good.
#[mitsuami_test::test]
async fn a_held_key_is_flushed_after_timeoutlen(app: TestApp) {
    let config = tempfile::tempdir().unwrap();
    std::fs::write(
        config.path().join("init.lua"),
        "btv.o.timeoutlen = 50\nbtv.keymap.set('i', 'jj', '<Esc>')\nbtv.host.send('ready')\n",
    )
    .unwrap();
    let instance = Instance::attach(app.ui(), true);
    let config_dir = CString::new(config.path().to_str().unwrap()).unwrap();
    let mut made = info(c"held");
    made.label = c"held editor".as_ptr();
    made.configDir = config_dir.as_ptr();
    let editor = create(&instance, &made);
    app.mount(move || Adopt(editor));
    until(&app, "the config ran", || {
        !messages(editor, "ready").is_empty()
    })
    .await;

    // Whether there's a native surface to draw on, as for the drawing test.
    let mut native = MimiSurface(0);
    let mut platform = MIMI_SURFACE_PLATFORM_UNKNOWN;
    let draws = unsafe { mimiAcquireSurface(editor, &mut native) } == MIMI_SUCCESS
        && unsafe { mimiGetSurfacePlatform(native, &mut platform) } == MIMI_SUCCESS
        && platform != MIMI_SURFACE_PLATFORM_UNKNOWN;
    if native != MimiSurface(0) {
        assert_eq!(mimiReleaseSurface(native), MIMI_SUCCESS);
    }
    if !draws {
        assert_eq!((plugin().renders)(editor), MIMI_FALSE);
        return;
    }
    until(&app, "the editor's renderer", || {
        (plugin().renders)(editor) != MIMI_FALSE
    })
    .await;

    let surface = app.get_by_label("held editor");
    surface.focus().await;
    surface.type_text("ij").await;
    // The editor's deadlines are on the instance's clock, the test's here: real time
    // alone doesn't meet one, and the clock alone does.
    std::thread::sleep(Duration::from_millis(60));
    app.advance(Duration::from_millis(40)).await;
    assert_eq!(
        lines(&app, editor).await,
        serde_json::json!([""]),
        "the j is held until 'timeoutlen'"
    );
    app.advance(Duration::from_millis(10)).await;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let typed = lines(&app, editor).await;
        if typed == serde_json::json!(["j"]) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the held key was never flushed: {typed}"
        );
    }
}

/// `mimiExecuteEditorLuaBTV(editor, code, args)`, its `userData` the string `user`:
/// the request's handle, or the call's result if it failed.
fn execute(
    editor: MimiNode,
    code: &str,
    args: Option<&str>,
    user: &'static CStr,
) -> std::result::Result<MimiRequest, MimiResult> {
    let code = CString::new(code).unwrap();
    let args = args.map(|a| CString::new(a).unwrap());
    let mut request = MimiRequest(0);
    let result = unsafe {
        mimiExecuteEditorLuaBTV(
            editor,
            code.as_ptr(),
            args.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()),
            user.as_ptr() as *mut c_void,
            &mut request,
        )
    };
    if result == MIMI_SUCCESS {
        assert_ne!(request, MimiRequest(0), "a request has a handle");
        Ok(request)
    } else {
        assert_eq!(request, MimiRequest(0), "a refused call makes no request");
        Err(result)
    }
}

/// The answers to `request`.
fn answers(request: MimiRequest) -> Vec<Heard> {
    heard()
        .into_iter()
        .filter(|h| matches!(h, Heard::Answered { request: r, .. } if *r == request.0))
        .collect()
}

async fn answer(app: &TestApp, request: MimiRequest) -> Heard {
    until(app, "the answer", || !answers(request).is_empty()).await;
    answers(request).remove(0)
}

/// Lua runs in the editor with the JSON arguments as its `...`, and its value comes
/// back as JSON in the request's one answer, with the request's `userData`.
#[mitsuami_test::test]
async fn executes_lua_and_answers_with_its_value(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let editor = create(&instance, &info(c"lua"));
    app.mount(move || Adopt(editor));
    app.settle().await;

    let request = execute(
        editor,
        "local t, n, s, none = ...; return { sum = t.x + n, list = { t.x, n }, s = s .. '!', none = none == nil }",
        Some(r#"[{"x": 2}, 3, "olá", null]"#),
        c"sum",
    )
    .unwrap();
    // Never inside the call.
    assert!(answers(request).is_empty());
    assert_eq!(
        answer(&app, request).await,
        Heard::Answered {
            request: request.0,
            user: "sum".into(),
            outcome: MIMI_REQUEST_OUTCOME_COMPLETED,
            result: Some(
                serde_json::json!({ "sum": 5, "list": [2, 3], "s": "olá!", "none": true })
            ),
            message: None,
        }
    );
    // A chunk that returns a promise is answered with what it settles to, ticks later.
    let later = execute(
        editor,
        "return btv.promise.new(function(resolve) btv.timer(function() resolve('later') end, 20) end)",
        None,
        c"later",
    )
    .unwrap();
    let Heard::Answered {
        outcome, result, ..
    } = answer(&app, later).await
    else {
        unreachable!()
    };
    assert_eq!(
        (outcome, result),
        (
            MIMI_REQUEST_OUTCOME_COMPLETED,
            Some(serde_json::json!("later"))
        )
    );
    // The chunk is the editor's: it edits the buffer the app's commands see, and its
    // answer waits for the edit to land.
    let edit = execute(
        editor,
        "return btv.buf.set_lines(0, 0, -1, false, { 'from lua' })",
        None,
        c"edit",
    )
    .unwrap();
    let Heard::Answered {
        outcome, result, ..
    } = answer(&app, edit).await
    else {
        unreachable!()
    };
    assert_eq!(
        (outcome, result),
        (
            MIMI_REQUEST_OUTCOME_COMPLETED,
            Some(serde_json::Value::Null)
        )
    );
    assert_eq!(lines(&app, editor).await, serde_json::json!(["from lua"]));

    // What the chunk raises is the answer's message, the request FAILED.
    let raised = execute(editor, "error('boom')", Some("[]"), c"raised").unwrap();
    let Heard::Answered {
        outcome,
        result,
        message,
        user,
        ..
    } = answer(&app, raised).await
    else {
        unreachable!()
    };
    assert_eq!(
        (outcome, result, user.as_str()),
        (MIMI_REQUEST_OUTCOME_FAILED, None, "raised")
    );
    assert!(
        message.as_deref().unwrap_or_default().contains("boom"),
        "{message:?}"
    );

    // One answer each, and a request that has answered can't be cancelled.
    for _ in 0..5 {
        app.settle().await;
    }
    assert_eq!(answers(request).len(), 1);
    assert_eq!(mimiCancelRequest(request), MIMI_ERROR_HANDLE_INVALID);
}

/// A request the app cancels, or whose editor goes first, is answered `CANCELLED`, and
/// only so.
#[mitsuami_test::test]
async fn a_request_ends_with_the_app_or_the_editor(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let editor = create(&instance, &info(c"cancel"));
    let doomed = create(&instance, &info(c"doomed"));
    app.mount(move || {
        mitsuami::prelude::Column::new()
            .child(Adopt(editor))
            .child(Adopt(doomed))
    });
    app.settle().await;

    let cancelled = execute(editor, "return 1", None, c"by the app").unwrap();
    assert_eq!(mimiCancelRequest(cancelled), MIMI_SUCCESS);
    let gone = execute(doomed, "return 1", None, c"by the node").unwrap();
    assert_eq!(mimiDestroyNode(doomed), MIMI_SUCCESS);
    for request in [cancelled, gone] {
        let Heard::Answered {
            outcome,
            result,
            message,
            ..
        } = answer(&app, request).await
        else {
            unreachable!()
        };
        assert_eq!(
            (outcome, result, message),
            (MIMI_REQUEST_OUTCOME_CANCELLED, None, None)
        );
    }
    for _ in 0..5 {
        app.settle().await;
    }
    assert_eq!((answers(cancelled).len(), answers(gone).len()), (1, 1));
    // The editor whose request was cancelled still answers the next.
    let next = execute(editor, "return 'still here'", None, c"next").unwrap();
    let Heard::Answered { result, .. } = answer(&app, next).await else {
        unreachable!()
    };
    assert_eq!(result, Some(serde_json::json!("still here")));
}

/// A request still running when its instance is destroyed is answered `CANCELLED`,
/// once: the plug-in lets go of the chunk (its `pfnCancelled`) as the library answers
/// it. (The app hears nothing of the editor's node after that: its instance is gone.)
#[mitsuami_test::test]
async fn a_request_ends_with_its_instance(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let editor = create(&instance, &info(c"instance"));
    app.mount(move || Adopt(editor));
    app.settle().await;

    // A promise that never settles: the chunk runs until something ends it.
    let waiting = execute(
        editor,
        "return btv.promise.new(function() end)",
        None,
        c"by the instance",
    )
    .unwrap();
    for _ in 0..5 {
        app.settle().await;
    }
    assert!(
        answers(waiting).is_empty(),
        "the chunk answered before its instance went"
    );
    drop(instance);
    for _ in 0..5 {
        app.settle().await;
    }

    let heard = heard();
    let answered: Vec<usize> = heard
        .iter()
        .enumerate()
        .filter(|(_, h)| matches!(h, Heard::Answered { request, .. } if *request == waiting.0))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(answered.len(), 1, "answered once; heard {heard:?}");
    let Heard::Answered {
        outcome,
        result,
        message,
        ..
    } = &heard[answered[0]]
    else {
        unreachable!()
    };
    assert_eq!(
        (*outcome, result.clone(), message.clone()),
        (MIMI_REQUEST_OUTCOME_CANCELLED, None, None)
    );
}

/// Lua the app can get wrong is refused before anything runs.
#[mitsuami_test::test]
async fn refuses_lua_it_cant_take(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let editor = create(&instance, &info(c"refusing"));
    app.mount(move || Adopt(editor));
    app.settle().await;

    let refused = |code: &str, args: Option<&str>, id: &str| {
        assert_eq!(
            execute(editor, code, args, c"x"),
            Err(MIMI_ERROR_VALIDATION_FAILURE)
        );
        assert_eq!(last_id(), id);
    };
    refused(" ", None, "MIMI-ExecuteEditorLuaBTV-code-empty");
    refused(
        "return 1",
        Some("[1,"),
        "MIMI-ExecuteEditorLuaBTV-argsJson-json",
    );
    refused(
        "return 1",
        Some(r#"{"a": 1}"#),
        "MIMI-ExecuteEditorLuaBTV-argsJson-array",
    );
    for _ in 0..5 {
        app.settle().await;
    }
    assert!(
        !heard().iter().any(|h| matches!(h, Heard::Answered { .. })),
        "a refused call is never answered"
    );

    assert_eq!(mimiQuitEditorBTV(editor), MIMI_SUCCESS);
    until(&app, "the exit", || exits(editor) == 1).await;
    assert_eq!(
        execute(editor, "return 1", None, c"x"),
        Err(MIMI_ERROR_EDITOR_EXITED_BTV)
    );
}

/// A path is the platform's bytes, and the editor names files by UTF-8 text: one that
/// isn't is refused, naming it, not opened under a mangled name.
#[cfg(unix)]
#[mitsuami_test::test]
async fn refuses_a_path_that_isnt_utf8(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let latin1 = c"/tmp/caf\xe9.txt";
    let mut node = MimiNode::NULL;
    let mut bad = info(c"x");
    bad.file = latin1.as_ptr();
    assert_eq!(
        unsafe { mimiCreateEditorBTV(instance.0, &bad, &mut node) },
        MIMI_ERROR_VALIDATION_FAILURE
    );
    assert_eq!(node, MimiNode::NULL);
    assert_eq!(last_id(), "MIMI-CreateEditorBTV-createInfo-file-utf8");

    let editor = create(&instance, &info(c"paths"));
    app.mount(move || Adopt(editor));
    app.settle().await;
    assert_eq!(
        unsafe { mimiOpenEditorFileBTV(editor, latin1.as_ptr()) },
        MIMI_ERROR_VALIDATION_FAILURE
    );
    assert_eq!(last_id(), "MIMI-OpenEditorFileBTV-path-utf8");
    // The editor's buffer is untouched.
    assert_eq!(lines(&app, editor).await, serde_json::json!([""]));
}

fn length(unit: MimiLengthUnit, value: f32) -> MimiLength {
    MimiLength { unit, value }
}

fn layout(mask: MimiLayoutFlags) -> MimiLayoutInfo {
    MimiLayoutInfo {
        r#type: MIMI_TYPE_LAYOUT_INFO,
        mask,
        ..unsafe { std::mem::zeroed() }
    }
}

fn container(instance: &Instance, parent: MimiNode, layout: &MimiLayoutInfo) -> MimiNode {
    let info = MimiNodeCreateInfo {
        r#type: MIMI_TYPE_NODE_CREATE_INFO,
        next: (layout as *const MimiLayoutInfo).cast(),
        kind: MIMI_NODE_KIND_CONTAINER,
        flags: 0,
        parent,
        userData: std::ptr::null_mut(),
        text: std::ptr::null(),
    };
    let mut made = MimiNode::NULL;
    assert_eq!(
        unsafe { mimiCreateNode(instance.0, &info, &mut made) },
        MIMI_SUCCESS
    );
    made
}

/// The editor has no size of its own: it grows into what its column leaves, so the
/// column must have the window's size. The examples' window: a 900 by 600 window, a
/// column in it, a row of buttons, and the editor under them, which takes the rest.
#[mitsuami_test::test]
async fn an_editor_takes_the_space_its_column_leaves(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let window_info = MimiWindowCreateInfo {
        r#type: MIMI_TYPE_WINDOW_CREATE_INFO,
        size: MimiExtent2Df {
            width: 900.0,
            height: 600.0,
        },
        // Its own size, not its content's: the editor has none, so a window fitting
        // its content leaves it a height of 0 (zero is FIT_CONTENT_HEIGHT since
        // mitsuami d7f5522).
        sizing: MIMI_WINDOW_SIZING_FIXED,
        ..unsafe { std::mem::zeroed() }
    };
    let mut window = MimiNode::NULL;
    assert_eq!(
        unsafe { mimiCreateWindow(instance.0, &window_info, &mut window) },
        MIMI_SUCCESS
    );
    // The window's height: a column is otherwise as tall as what's in it, which
    // leaves the editor none (it was 0 in the examples before they said this).
    let mut column_layout = layout(MIMI_LAYOUT_HEIGHT_BIT);
    column_layout.height = length(MIMI_LENGTH_UNIT_PERCENT, 100.0);
    let column = container(&instance, window, &column_layout);
    let mut row_layout = layout(MIMI_LAYOUT_DIRECTION_BIT | MIMI_LAYOUT_HEIGHT_BIT);
    row_layout.direction = MIMI_LAYOUT_DIRECTION_ROW;
    row_layout.height = length(MIMI_LENGTH_UNIT_POINTS, 40.0);
    container(&instance, column, &row_layout);
    let mut in_column = info(c"in a window");
    in_column.parent = column;
    let editor = create(&instance, &in_column);
    let mut grow = layout(MIMI_LAYOUT_GROW_BIT);
    grow.grow = 1.0;
    assert_eq!(unsafe { mimiSetLayout(editor, &grow) }, MIMI_SUCCESS);
    app.settle().await;

    let mut frame: MimiRect2Df = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { mimiGetNodeFrame(editor, &mut frame) },
        MIMI_SUCCESS
    );
    assert_eq!(
        (frame.extent.width, frame.extent.height),
        (900.0, 560.0),
        "the editor fills the window under the row"
    );
    assert_eq!(mimiDestroyNode(window), MIMI_SUCCESS);
}

/// `MIMI_EDITOR_CREATE_AUTOFOCUS_BIT_BTV` focuses the editor as it's made, so keys go to
/// it from the start. (Without it, where focus starts is the app's and the toolkit's
/// call: GTK focuses a new window's first control that takes it, which here is the
/// editor all the same, so only the flag's half is the editor's to check.)
#[mitsuami_test::test]
async fn autofocus_focuses_it_in_its_window(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let window_info = MimiWindowCreateInfo {
        r#type: MIMI_TYPE_WINDOW_CREATE_INFO,
        size: MimiExtent2Df {
            width: 640.0,
            height: 400.0,
        },
        sizing: MIMI_WINDOW_SIZING_FIXED,
        ..unsafe { std::mem::zeroed() }
    };
    let mut window = MimiNode::NULL;
    assert_eq!(
        unsafe { mimiCreateWindow(instance.0, &window_info, &mut window) },
        MIMI_SUCCESS
    );
    let mut made = info(c"focus");
    made.parent = window;
    made.flags = MIMI_EDITOR_CREATE_AUTOFOCUS_BIT_BTV;
    let editor = create(&instance, &made);
    app.settle().await;

    let mut focused = MimiNode::NULL;
    assert_eq!(
        unsafe { mimiGetFocusedNode(window, &mut focused) },
        MIMI_SUCCESS
    );
    assert_eq!(
        focused, editor,
        "the editor made with the flag has the focus"
    );
    assert_eq!(mimiDestroyNode(window), MIMI_SUCCESS);
}

/// On a platform, the editor draws: it gets its surface's native handles through the
/// platform's surface extension, which enabling the editor enabled (the app named the
/// editor alone), and builds its renderer on them at the surface's first size. Where
/// there's no window to present to, it runs without one.
#[mitsuami_test::test]
async fn draws_on_its_surface_where_theres_one(app: TestApp) {
    let instance = Instance::attach(app.ui(), true);
    let column = container(&instance, MimiNode::NULL, &{
        let mut sized = layout(MIMI_LAYOUT_WIDTH_BIT | MIMI_LAYOUT_HEIGHT_BIT);
        sized.width = length(MIMI_LENGTH_UNIT_POINTS, 640.0);
        sized.height = length(MIMI_LENGTH_UNIT_POINTS, 400.0);
        sized
    });
    let mut info = info(c"drawn");
    info.parent = column;
    let editor = create(&instance, &info);
    app.mount(move || Adopt(column));
    app.settle().await;
    assert_eq!(lines(&app, editor).await, serde_json::json!([""]));
    // Whether there's a native surface to draw on: none headless, nor on the private
    // display GTK's tests run on unless they're shown (Broadway has no GPU surface).
    let mut surface = MimiSurface(0);
    let mut platform = MIMI_SURFACE_PLATFORM_UNKNOWN;
    let native = unsafe { mimiAcquireSurface(editor, &mut surface) } == MIMI_SUCCESS
        && unsafe { mimiGetSurfacePlatform(surface, &mut platform) } == MIMI_SUCCESS
        && platform != MIMI_SURFACE_PLATFORM_UNKNOWN;
    if surface != MimiSurface(0) {
        assert_eq!(mimiReleaseSurface(surface), MIMI_SUCCESS);
    }
    if !native {
        assert_eq!((plugin().renders)(editor), MIMI_FALSE);
        return;
    }
    println!("drawing on surface platform {platform}");
    until(&app, "the editor's renderer on its surface", || {
        (plugin().renders)(editor) != MIMI_FALSE
    })
    .await;
    // It keeps running with it: what's typed is drawn and the buffer has it.
    assert_eq!(run(editor, "normal! idrawn"), MIMI_SUCCESS);
    assert_eq!(lines(&app, editor).await, serde_json::json!(["drawn"]));
    assert_eq!(
        exits(editor),
        0,
        "the editor didn't quit for want of a surface"
    );
}

mitsuami_test::main!();
