//! The system-clipboard seam (the `"+` and `"*` registers).
//!
//! `bemtvi-core` defines only the *interface*; the implementation — a real OS
//! clipboard (`arboard`) or, in tests, an in-memory fake — is injected from the
//! server, exactly like [`crate::SyntaxEngine`]. This preserves core's invariant
//! (no I/O, no async, no platform code) while letting the editor route `"+y` /
//! `"+p` through whatever provider the front end supplies.
//!
//! A front end with **no** provider (a bare-core test, or a headless box whose
//! platform backend failed to start) leaves the editor's clipboard `None`;
//! selecting `"+` / `"*` then errors loudly rather than silently falling back to
//! the unnamed register.

/// Synchronous access to the host's clipboard, for the `"+` / `"*` registers.
///
/// The `bool` in each signature is *linewise*: `true` when the text pastes as
/// whole lines, `false` for charwise — the same flag the rest of the public
/// register surface ([`crate::Editor::register_mirror`]) crosses the crate
/// boundary with. `Send`, because the server owns it on its own thread.
///
/// Both calls can fail, and say why: a host clipboard is often an external program
/// that may be missing, exit with an error, or never answer (and be stopped). The
/// `Err` is a complete message for the user, naming what failed; the editor shows
/// it instead of treating the clipboard as empty.
pub trait Clipboard: Send {
    /// The clipboard's current contents as `(text, linewise)`, `Ok(None)` when it
    /// is empty, or why it couldn't be read.
    fn get(&self) -> Result<Option<(String, bool)>, String>;
    /// Replace the clipboard's contents, or say why it couldn't be.
    fn set(&self, text: &str, linewise: bool) -> Result<(), String>;
}
