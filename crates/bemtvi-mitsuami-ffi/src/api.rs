//! What `MIMI_BTV_editor` adds to the C API's types: its create info, its events and
//! their values. On the C API's own types, which the plug-in takes from mitsuami-sys and
//! its tests from mitsuami-ffi.

// The C names: userData, configDir. The tests take it whole, and use what they test.
#![allow(non_snake_case, dead_code)]

use std::ffi::{c_char, c_void};

use crate::sys::{
    MimiFlags64, MimiNode, MimiRequest, MimiRequestOutcome, MimiResult, MimiStructureType,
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
