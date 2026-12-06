//! The real host-clipboard provider backing the `"+` / `"*` registers.
//!
//! Core defines the [`Clipboard`] seam; this is the server's concrete
//! implementation. Rather than pull in a platform GUI crate, it shells out to
//! the standard per-OS clipboard tools (`pbcopy`/`pbpaste` on macOS,
//! `wl-copy`/`wl-paste` or `xclip` on Linux, `tmux` inside a multiplexer). The
//! shell-out is *lazy* — the tool runs only when a `"+` yank/paste actually
//! happens — so a headless box never pays for a clipboard it doesn't use, and
//! [`SystemClipboard::detect`] returns `None` when no *usable* tool is found.
//!
//! Usable is the operative word: a tool being installed is not the same as it
//! working. `xclip` on a machine with no `$DISPLAY` (the ssh case) exits with
//! "can't open display" on every yank, so gating each X/Wayland tool on its
//! display variable is what keeps a copy from silently going nowhere — the same
//! condition vim and neovim apply.
//!
//! When nothing usable is found the server falls back to [`Osc52Clipboard`]: the
//! *terminal* becomes the clipboard. That is the ssh story — no tool can run on
//! the remote box that would reach the machine the user is sitting at, but the
//! terminal emulator in front of them can be asked to set its own clipboard with
//! an OSC 52 escape, which is exactly what travels back down the ssh pipe.
//!
//! Linewise-ness isn't something the OS clipboard stores, so it follows vim's
//! convention: text is linewise iff it ends in a newline (a linewise yank keeps
//! its trailing `\n`). Reading echoes that back; writing leaves the text as-is.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use bemtvi_core::Clipboard;

/// A `(set, get)` pair of clipboard commands — `set` reads the new contents on
/// stdin, `get` prints the current contents on stdout — plus the environment
/// variable that must be non-empty for the pair to be able to work at all
/// (`None` for a tool with no such prerequisite).
struct Tool {
    set: &'static [&'static str],
    get: &'static [&'static str],
    needs_env: Option<&'static str>,
}

/// What [`SystemClipboard::detect`] found on this host.
pub enum HostClipboard {
    /// A clipboard tool, run per copy / paste.
    Tool(SystemClipboard),
    /// The platform's own clipboard API (Windows).
    #[cfg(windows)]
    Native(Box<dyn Clipboard>),
}

/// Host clipboard driven by an external tool. Holds the resolved command pair so
/// each call just spawns it.
#[derive(Clone)]
pub struct SystemClipboard {
    set: Vec<String>,
    get: Vec<String>,
}

impl SystemClipboard {
    /// A clipboard driven by the given `(set, get)` command lines (see
    /// [`ClipboardProvider::Tool`](crate::ClipboardProvider::Tool)).
    pub fn new(set: Vec<String>, get: Vec<String>) -> SystemClipboard {
        SystemClipboard { set, get }
    }

    /// The first *usable* clipboard on this host, or `None` when none is found —
    /// the editor then falls back to OSC 52 if the client can do it, and otherwise
    /// has no `"+` provider and errors loudly on use. Windows uses the Win32 API
    /// ([`WindowsClipboard`]) rather than a tool.
    pub fn detect() -> Option<HostClipboard> {
        #[cfg(windows)]
        {
            // Over ssh the Win32 clipboard is the remote session's, which the user
            // never sees — leave that case to OSC 52, as the display gating does
            // on Linux.
            if env_is_set("SSH_CONNECTION") {
                return None;
            }
            return Some(HostClipboard::Native(Box::new(WindowsClipboard)));
        }
        #[allow(unreachable_code)]
        let candidates: &[Tool] = if cfg!(target_os = "macos") {
            &[Tool {
                set: &["pbcopy"],
                get: &["pbpaste"],
                needs_env: None,
            }]
        } else {
            &[
                Tool {
                    set: &["wl-copy"],
                    get: &["wl-paste", "--no-newline"],
                    needs_env: Some("WAYLAND_DISPLAY"),
                },
                Tool {
                    set: &["xclip", "-selection", "clipboard"],
                    get: &["xclip", "-selection", "clipboard", "-o"],
                    needs_env: Some("DISPLAY"),
                },
                Tool {
                    set: &["xsel", "--clipboard", "--input"],
                    get: &["xsel", "--clipboard", "--output"],
                    needs_env: Some("DISPLAY"),
                },
                // Inside tmux with no display of its own to reach: `load-buffer -w`
                // sets the tmux buffer *and* forwards it to the outer terminal over
                // OSC 52, which is how a copy escapes an ssh + tmux session. Ordered
                // after the display tools (a local tmux on a desktop should still use
                // the real X/Wayland clipboard) and before this module's own OSC 52
                // fallback, because tmux's default `set-clipboard external` refuses
                // to pass an *application's* OSC 52 through — going via tmux is the
                // only write that lands.
                Tool {
                    set: &["tmux", "load-buffer", "-w", "-"],
                    get: &["tmux", "save-buffer", "-"],
                    needs_env: Some("TMUX"),
                },
            ]
        };
        candidates
            .iter()
            .find(|t| t.needs_env.is_none_or(env_is_set) && tool_exists(t.set[0]))
            .map(|t| {
                let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect();
                HostClipboard::Tool(SystemClipboard::new(argv(t.set), argv(t.get)))
            })
    }
}

impl Clipboard for SystemClipboard {
    fn get(&self) -> Result<Option<(String, bool)>, String> {
        let out = run_tool(&self.get, None)?;
        let text = String::from_utf8_lossy(&out).into_owned();
        let linewise = text.ends_with('\n');
        Ok(Some((text, linewise)))
    }

    fn set(&self, text: &str, _linewise: bool) -> Result<(), String> {
        // A linewise yank already carries its trailing `\n`, so the text is
        // written verbatim; reading it back re-derives linewise from that newline.
        run_tool(&self.set, Some(text)).map(|_| ())
    }
}

/// How long a clipboard tool may take before it is stopped. The tool runs on the
/// editor thread, so this is the longest a copy or paste can freeze the editor.
/// Text goes through a working tool in milliseconds; one still running after this
/// is waiting on something that may never come. On GNOME, `wl-paste` / `wl-copy`
/// open a window to get keyboard focus, and the compositor refuses focus to one
/// started from a multiplexer (whose server isn't a child of the focused
/// terminal), showing an "is ready" notification instead, so the tool waits forever.
const TOOL_TIMEOUT: Duration = Duration::from_secs(1);

/// Run the clipboard tool `argv`, feeding it `input` on stdin for a write (stdin is
/// closed for a read), and return its stdout. A tool that can't start, exits with an
/// error, or is still running after [`TOOL_TIMEOUT`] (it is then killed) gives an
/// `Err` naming it, with its own stderr when it wrote any.
///
/// A write discards stdout: `wl-copy` forks a server that keeps serving the
/// selection after the tool itself exits, and that server would hold a captured
/// stdout open long after the write is done. Its stderr is read only on failure,
/// for the same reason (when it fails, no such server was left behind).
fn run_tool(argv: &[String], input: Option<&str>) -> Result<Vec<u8>, String> {
    let name = &argv[0];
    let mut child = Command::new(name)
        .args(&argv[1..])
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if input.is_some() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("clipboard: can't run {name}: {e}"))?;
    // Both pipe ends are worked off this thread, so neither a tool that doesn't
    // read its input nor one that writes more than a pipe holds can stall the
    // wait below past its deadline.
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let text = text.to_string();
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let stdout = child.stdout.take().map(|mut out| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            let _ = tx.send(buf);
        });
        rx
    });
    let deadline = Instant::now() + TOOL_TIMEOUT;
    let timed_out = || {
        format!(
            "clipboard: {name} did not finish within {}s and was stopped",
            TOOL_TIMEOUT.as_secs()
        )
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(timed_out());
            }
            Err(e) => return Err(format!("clipboard: waiting for {name}: {e}")),
        }
    };
    if !status.success() {
        let mut err = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            let _ = stderr.read_to_string(&mut err);
        }
        let err = err.trim();
        return Err(if err.is_empty() {
            format!("clipboard: {name} failed ({status})")
        } else {
            format!("clipboard: {name} failed: {err}")
        });
    }
    match stdout {
        // The tool has exited, so its output is all in; the remaining time covers
        // a grandchild it left holding the pipe.
        Some(rx) => rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| timed_out()),
        None => Ok(Vec::new()),
    }
}

/// Whether `name` resolves to an executable on `PATH` (a cheap `command -v`).
fn tool_exists(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

// ===== Windows ==============================================================

/// The Windows clipboard, through the Win32 API as `CF_UNICODETEXT`. Windows
/// line breaks are `\r\n` on the clipboard and `\n` in the editor, translated
/// both ways so a linewise yank still reads back linewise.
#[cfg(windows)]
struct WindowsClipboard;

#[cfg(windows)]
impl WindowsClipboard {
    /// Open the clipboard, retrying briefly: another process may hold it for a
    /// moment (a clipboard manager reading what we just wrote). `false` if it
    /// stays busy.
    fn open() -> bool {
        use windows_sys::Win32::System::DataExchange::OpenClipboard;
        for _ in 0..10 {
            // SAFETY: a null owner window is allowed; paired with `CloseClipboard`.
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }
}

/// Another process kept the Windows clipboard open through every retry.
#[cfg(windows)]
const BUSY: &str = "clipboard: another program is holding the Windows clipboard";

#[cfg(windows)]
impl Clipboard for WindowsClipboard {
    fn get(&self) -> Result<Option<(String, bool)>, String> {
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, GetClipboardData, IsClipboardFormatAvailable,
        };
        use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
        use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

        // SAFETY: the checks below guard every pointer; the handle is owned by the
        // clipboard and only read between `GlobalLock`/`GlobalUnlock` while open.
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT.into()) == 0 {
                return Ok(None);
            }
            if !Self::open() {
                return Err(BUSY.to_string());
            }
            let mut text = None;
            let handle = GetClipboardData(CF_UNICODETEXT.into());
            if !handle.is_null() {
                let ptr = GlobalLock(handle) as *const u16;
                if !ptr.is_null() {
                    let mut len = 0;
                    while *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let wide = std::slice::from_raw_parts(ptr, len);
                    text = Some(String::from_utf16_lossy(wide).replace("\r\n", "\n"));
                    GlobalUnlock(handle);
                }
            }
            CloseClipboard();
            Ok(text.map(|t| {
                let linewise = t.ends_with('\n');
                (t, linewise)
            }))
        }
    }

    fn set(&self, text: &str, _linewise: bool) -> Result<(), String> {
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, SetClipboardData,
        };
        use windows_sys::Win32::System::Memory::{
            GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
        };
        use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

        let wide: Vec<u16> = text
            .replace('\n', "\r\n")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: the allocation is sized for `wide` and written only while locked;
        // on a successful `SetClipboardData` the clipboard owns it, otherwise it
        // is freed here.
        unsafe {
            let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
            if mem.is_null() {
                return Err("clipboard: out of memory for the copy".to_string());
            }
            let ptr = GlobalLock(mem) as *mut u16;
            if ptr.is_null() {
                GlobalFree(mem);
                return Err("clipboard: out of memory for the copy".to_string());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            GlobalUnlock(mem);
            if !Self::open() {
                GlobalFree(mem);
                return Err(BUSY.to_string());
            }
            EmptyClipboard();
            let set = !SetClipboardData(CF_UNICODETEXT.into(), mem).is_null();
            if !set {
                GlobalFree(mem);
            }
            CloseClipboard();
            if set {
                Ok(())
            } else {
                Err("clipboard: Windows refused the copy".to_string())
            }
        }
    }
}

/// Whether environment variable `name` is set to something non-empty — the
/// "is there actually a display / a tmux server to talk to" test.
fn env_is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

// ===== OSC 52 ===============================================================

/// State shared between an [`Osc52Clipboard`] (which the editor tick writes
/// through, synchronously) and the [`EditHost`](crate::EditHost) (which pushes the
/// queued escapes to the client after the tick). Behind a `Mutex` because
/// [`Clipboard`] is `Send` — in practice both ends are the one server thread.
#[derive(Default)]
pub(crate) struct Osc52State {
    /// Escape sequences queued by [`Clipboard::set`], drained into `btv_ui_send`
    /// notifications by [`EditHost::flush_ui_sends`](crate::EditHost::flush_ui_sends).
    /// The editor tick cannot touch the transport itself, so the write is queued
    /// here and leaves with the frame it belongs to.
    pub(crate) pending: Vec<String>,
    /// What this session last put on the clipboard, so a paste has something to
    /// read. See [`Osc52Clipboard::get`] for why the terminal isn't asked.
    pub(crate) owned: Option<(String, bool)>,
}

/// The handle both ends hold.
pub(crate) type Osc52Handle = Arc<Mutex<Osc52State>>;

/// A clipboard that *is* the user's terminal: each write leaves as an OSC 52
/// escape the client emits, so the text lands on the machine running the terminal
/// emulator rather than the machine running the editor. This is what makes `"+y`
/// work over ssh, where no clipboard tool on the remote box could reach the
/// user's desktop.
pub(crate) struct Osc52Clipboard {
    state: Osc52Handle,
}

impl Osc52Clipboard {
    pub(crate) fn new(state: Osc52Handle) -> Osc52Clipboard {
        Osc52Clipboard { state }
    }
}

impl Clipboard for Osc52Clipboard {
    /// What this session last copied.
    ///
    /// OSC 52 *can* be read (`ESC]52;c;?`), but that is a round trip: the reply
    /// comes back through the client's input stream some unbounded time later,
    /// and most terminals refuse the read outright or prompt the user for it
    /// (it lets any program on a remote host exfiltrate the local clipboard).
    /// The seam here is synchronous, and blocking the editor on a terminal that
    /// may never answer is exactly the freeze the architecture forbids — so this
    /// answers from what we own, the same fast path neovim's provider takes for a
    /// selection it owns. Pasting text copied in *another* app is what the
    /// terminal's own paste (bracketed paste) is for.
    fn get(&self) -> Result<Option<(String, bool)>, String> {
        Ok(self.state.lock().unwrap().owned.clone())
    }

    fn set(&self, text: &str, linewise: bool) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        state.owned = Some((text.to_string(), linewise));
        state.pending.push(osc52_sequence(text));
        Ok(())
    }
}

/// The clipboard for a client behind zellij: copies leave as OSC 52, which zellij
/// forwards to the terminal it runs in, and pastes run the host tool.
///
/// The tool would run from the multiplexer's server, a daemon no terminal owns. On
/// GNOME, `wl-copy` / `wl-paste` open a window to get keyboard focus, and the
/// compositor refuses it to a window from such a process: windows flash in the
/// task bar, and a copy can hang until stopped. OSC 52 keeps copies off Wayland
/// altogether. Pastes keep the tool, because only it sees what other apps copied
/// (terminals rarely answer an OSC 52 read), and wezterm & co. put an OSC 52 copy
/// on the system clipboard, where the tool reads it back.
pub(crate) struct OscCopyClipboard {
    copy: Osc52Clipboard,
    paste: SystemClipboard,
}

impl OscCopyClipboard {
    pub(crate) fn new(state: Osc52Handle, paste: SystemClipboard) -> OscCopyClipboard {
        OscCopyClipboard {
            copy: Osc52Clipboard::new(state),
            paste,
        }
    }
}

impl Clipboard for OscCopyClipboard {
    fn get(&self) -> Result<Option<(String, bool)>, String> {
        self.paste.get()
    }

    fn set(&self, text: &str, linewise: bool) -> Result<(), String> {
        self.copy.set(text, linewise)
    }
}

/// The OSC 52 "set clipboard" sequence for `text`: `ESC ] 52 ; c ; <base64> ESC \`.
///
/// Selection `c` is the system clipboard (what the user's Ctrl+V pastes); bemtvi's
/// `"+` and `"*` share one provider, so both land there rather than splitting `"*`
/// onto the X primary selection. `ESC \` (ST) terminates it — the form neovim
/// emits, and the one multiplexers pass through.
fn osc52_sequence(text: &str) -> String {
    format!("\x1b]52;c;{}\x1b\\", BASE64.encode(text.as_bytes()))
}
