/* The MIMI_BTV_editor extension to mitsuami's C API. Generated from the crate's
 * Rust source by mitsuami-ffi-gen: don't edit. */

#ifndef MITSUAMI_BTV_EDITOR_H
#define MITSUAMI_BTV_EDITOR_H

#include <mitsuami/mitsuami.h>

#if defined(__cplusplus)
extern "C" {
#endif

/** The extension: enable it by this name in `MimiInstanceCreateInfo`. */
#define MIMI_BTV_editor 1
#define MIMI_BTV_editor_SPEC_VERSION 1
#define MIMI_BTV_EDITOR_EXTENSION_NAME "MIMI_BTV_editor"

#define MIMI_TYPE_EDITOR_CREATE_INFO_BTV ((MimiStructureType)1000010001)
#define MIMI_TYPE_EVENT_DATA_EDITOR_MESSAGE_RECEIVED_BTV \
  ((MimiStructureType)1000010101)
#define MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV ((MimiStructureType)1000010102)
#define MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV \
  ((MimiStructureType)1000010200)
/**
 * The editor has quit (`:qa`, or its server went away): its node is still
 * there, for the app to destroy, but there's no editor behind it to drive.
 */
#define MIMI_ERROR_EDITOR_EXITED_BTV ((MimiResult) - 1000010001)

/**
 * How an editor starts, beside its create info's strings. Left out, an editor
 * is a normal one that reads no config and persists nothing.
 */
typedef MimiFlags64 MimiEditorCreateFlagsBTV;
/**
 * Locked to its `file`, or to no file without one: the single-file preset, for
 * an app whose editor edits one given file, or with no file only shows what its
 * config's plugins put in views (a diff, a blame). Lua, processes, other files
 * and session changes are refused; `enabledCommandNames` gives commands back.
 */
#define MIMI_EDITOR_CREATE_VIEWS_ONLY_BIT_BTV ((MimiEditorCreateFlagsBTV)0x1)
/**
 * The editor takes the keyboard focus as it shows.
 */
#define MIMI_EDITOR_CREATE_AUTOFOCUS_BIT_BTV ((MimiEditorCreateFlagsBTV)0x2)
/**
 * `<CR>` over `:e` or `:w` with no file opens the platform's file dialog.
 */
#define MIMI_EDITOR_CREATE_NATIVE_DIALOGS_BIT_BTV \
  ((MimiEditorCreateFlagsBTV)0x4)
/**
 * The user's own bemtvi config and plugins, where `configDir` is empty.
 */
#define MIMI_EDITOR_CREATE_USER_CONFIG_BIT_BTV ((MimiEditorCreateFlagsBTV)0x8)
/**
 * The user's own shada (marks, history, registers), shared with their bemtvi,
 * where `shadaNamespace` is empty.
 */
#define MIMI_EDITOR_CREATE_USER_SHADA_BIT_BTV ((MimiEditorCreateFlagsBTV)0x10)

typedef struct MimiEditorCreateInfoBTV MimiEditorCreateInfoBTV;
typedef struct MimiEventDataEditorMessageReceivedBTV
    MimiEventDataEditorMessageReceivedBTV;
typedef struct MimiEventDataEditorExitedBTV MimiEventDataEditorExitedBTV;
typedef struct MimiEventDataEditorLuaAnsweredBTV
    MimiEventDataEditorLuaAnsweredBTV;

/**
 * What `mimiCreateEditorBTV` makes: an editor, on a session of its own.
 */
struct MimiEditorCreateInfoBTV {
  MimiStructureType type;
  const void* next;
  /**
   * The node the editor is appended to as it's made; `MIMI_NULL_HANDLE`: in no
   * tree yet.
   */
  MimiNode parent;
  /**
   * Given back in the editor's events.
   */
  void* userData;
  MimiEditorCreateFlagsBTV flags;
  /**
   * The app's own config directory: its `init.lua` is sourced, and it (with the
   * plugins in its pack directories' `start` folders) is the runtimepath.
   * Empty: the user's config with `MIMI_EDITOR_CREATE_USER_CONFIG_BIT_BTV`,
   * else none at all.
   */
  const char* configDir;
  /**
   * The file the editor opens. With `MIMI_EDITOR_CREATE_VIEWS_ONLY_BIT_BTV`,
   * the one file it's locked to. The editor names files by UTF-8 text: a path
   * that isn't is refused (`VALIDATION_FAILURE`).
   */
  const char* file;
  /**
   * A shada store of the app's own (`[A-Za-z0-9_-]`, up to 128 characters),
   * apart from the user's. Empty: the user's with
   * `MIMI_EDITOR_CREATE_USER_SHADA_BIT_BTV`, else nothing persisted.
   */
  const char* shadaNamespace;
  /**
   * What the editor's Lua sees as `btv.host.name()`: a config tells the app it
   * runs in by it. Empty: none.
   */
  const char* hostName;
  uint32_t enabledCommandCount;
  /**
   * Ex commands given back, by any spelling, after the views-only preset took
   * them.
   */
  const char* const* enabledCommandNames;
  uint32_t disabledCommandCount;
  /**
   * Ex commands taken away, by any spelling: refused with `E5800` wherever
   * they're run from.
   */
  const char* const* disabledCommandNames;
  /**
   * The surface's accessible name. Empty: `bemtvi`.
   */
  const char* label;
};

/**
 * The editor's config or a plugin called `btv.host.send(name, payload)`: a
 * message whose meaning the app and the config agree on (`btv.host.forward`
 * sends `changed` and `wrote`).
 */
struct MimiEventDataEditorMessageReceivedBTV {
  MimiStructureType type;
  const void* next;
  MimiNode node;
  void* nodeUserData;
  const char* name;
  /**
   * The payload as JSON: `null` without one. A map's keys that aren't strings
   * are written as JSON text, and binary data as text, invalid UTF-8 replaced.
   */
  const char* payloadJson;
};

/**
 * The editor quit (`:qa`, `mimiQuitEditorBTV`, or its server went away), its
 * exit sequence run. The node stays until the app destroys it, which it can do
 * here: the app decides what goes, a pane or a tab.
 */
struct MimiEventDataEditorExitedBTV {
  MimiStructureType type;
  const void* next;
  MimiNode node;
  void* nodeUserData;
};

/**
 * `mimiExecuteEditorLuaBTV`'s answer, which always comes, once: `COMPLETED`
 * with the chunk's value, `FAILED` with what it raised (or why the editor
 * couldn't answer: it quit meanwhile), or `CANCELLED` if the app cancelled it,
 * the editor's node was destroyed or the instance ended first.
 */
struct MimiEventDataEditorLuaAnsweredBTV {
  MimiStructureType type;
  const void* next;
  MimiRequest request;
  void* userData;
  MimiRequestOutcome outcome;
  /**
   * `COMPLETED`: the chunk's value as JSON, as `payloadJson` is written; `null`
   * when it returned nothing. Otherwise NULL.
   */
  const char* resultJson;
  /**
   * `FAILED`: why: what the chunk raised, or that the editor quit. Otherwise
   * NULL.
   */
  const char* message;
};

typedef MimiResult (*PFN_mimiCreateEditorBTV)(
    MimiInstance instance, const MimiEditorCreateInfoBTV* createInfo,
    MimiNode* editor);
typedef MimiResult (*PFN_mimiRunEditorCommandBTV)(MimiNode editor,
                                                  const char* command);
typedef MimiResult (*PFN_mimiOpenEditorFileBTV)(MimiNode editor,
                                                const char* path);
typedef MimiResult (*PFN_mimiRequestEditorQuitBTV)(MimiNode editor);
typedef MimiResult (*PFN_mimiQuitEditorBTV)(MimiNode editor);
typedef MimiResult (*PFN_mimiExecuteEditorLuaBTV)(MimiNode editor,
                                                  const char* code,
                                                  const char* argsJson,
                                                  void* userData,
                                                  MimiRequest* request);

/**
 * Makes an editor, `*editor`, sized and placed as any node, on a session of its
 * own: its server runs in this process, on threads of its own. The editor's
 * config runs as it starts; what it sends comes as
 * `MIMI_TYPE_EVENT_DATA_EDITOR_MESSAGE_RECEIVED_BTV`. Destroying the node stops
 * the editor; to end it cleanly (its exit sequence run and its shada written),
 * quit it with `mimiQuitEditorBTV` and destroy the node at
 * `MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV`.
 *
 * `createInfo` points to a valid `MimiEditorCreateInfoBTV`; `editor` is valid
 * for a write.
 */
static inline MimiResult mimiCreateEditorBTV(
    MimiInstance instance, const MimiEditorCreateInfoBTV* createInfo,
    MimiNode* editor) {
  PFN_mimiVoidFunction mimiFound_ = 0;
  MimiResult mimiResult_;
  mimiResult_ =
      mimiGetInstanceProcAddr(instance, "mimiCreateEditorBTV", &mimiFound_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  return ((PFN_mimiCreateEditorBTV)mimiFound_)(instance, createInfo, editor);
}

/**
 * Runs an ex command in the editor, whatever mode it's in: `normal! gg`, `wq`,
 * a user command its config defines. As typed after `:`, without the colon. A
 * command the editor refuses (`E492`, `E5800`) is reported in the editor, not
 * here: this says the editor has it.
 *
 * `command` is a NUL-terminated string.
 */
static inline MimiResult mimiRunEditorCommandBTV(MimiNode editor,
                                                 const char* command) {
  PFN_mimiVoidFunction mimiFound_ = 0;
  MimiResult mimiResult_;
  MimiInstance mimiInstance_ = MIMI_NULL_HANDLE;
  mimiResult_ = mimiGetNodeInstance(editor, &mimiInstance_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  mimiResult_ = mimiGetInstanceProcAddr(mimiInstance_,
                                        "mimiRunEditorCommandBTV", &mimiFound_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  return ((PFN_mimiRunEditorCommandBTV)mimiFound_)(editor, command);
}

/**
 * Opens `path` in the editor, as `:edit` does (the path is one file name,
 * whatever characters it has). The editor names files by UTF-8 text: a path
 * that isn't is refused (`VALIDATION_FAILURE`).
 *
 * `path` is a NUL-terminated string.
 */
static inline MimiResult mimiOpenEditorFileBTV(MimiNode editor,
                                               const char* path) {
  PFN_mimiVoidFunction mimiFound_ = 0;
  MimiResult mimiResult_;
  MimiInstance mimiInstance_ = MIMI_NULL_HANDLE;
  mimiResult_ = mimiGetNodeInstance(editor, &mimiInstance_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  mimiResult_ = mimiGetInstanceProcAddr(mimiInstance_, "mimiOpenEditorFileBTV",
                                        &mimiFound_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  return ((PFN_mimiOpenEditorFileBTV)mimiFound_)(editor, path);
}

/**
 * Asks the editor to quit, as a window's close button does: `:qa`, which
 * refuses with `E37` while a buffer is unsaved, leaving the editor up. If it
 * quits, `MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV` follows.
 */
static inline MimiResult mimiRequestEditorQuitBTV(MimiNode editor) {
  PFN_mimiVoidFunction mimiFound_ = 0;
  MimiResult mimiResult_;
  MimiInstance mimiInstance_ = MIMI_NULL_HANDLE;
  mimiResult_ = mimiGetNodeInstance(editor, &mimiInstance_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  mimiResult_ = mimiGetInstanceProcAddr(
      mimiInstance_, "mimiRequestEditorQuitBTV", &mimiFound_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  return ((PFN_mimiRequestEditorQuitBTV)mimiFound_)(editor);
}

/**
 * Quits the editor now, unsaved changes dropped (`:qall!`): its exit sequence
 * runs, so its config and plugins save their state, and its shada is written.
 * For an app that is ending. `MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV` follows.
 */
static inline MimiResult mimiQuitEditorBTV(MimiNode editor) {
  PFN_mimiVoidFunction mimiFound_ = 0;
  MimiResult mimiResult_;
  MimiInstance mimiInstance_ = MIMI_NULL_HANDLE;
  mimiResult_ = mimiGetNodeInstance(editor, &mimiInstance_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  mimiResult_ =
      mimiGetInstanceProcAddr(mimiInstance_, "mimiQuitEditorBTV", &mimiFound_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  return ((PFN_mimiQuitEditorBTV)mimiFound_)(editor);
}

/**
 * Runs the Lua chunk `code` in the editor, with the values of the JSON array
 * `argsJson` as its `...` (NULL or empty: none), and answers with what it
 * returns as JSON: `MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV`, carrying
 * `userData`. A request:
 * `*request`, if given, is its handle, which `mimiCancelRequest` takes; the
 * answer comes once, never inside this call, and is `CANCELLED` if the editor's
 * node goes first.
 *
 * ```lua
 * local first, last = ...  -- argsJson [0, 10]
 * return btv.buf.lines(0, first, last)
 * ```
 *
 * `code` is a NUL-terminated string; `argsJson` is null or one; `request` is
 * null or valid for a write.
 */
static inline MimiResult mimiExecuteEditorLuaBTV(MimiNode editor,
                                                 const char* code,
                                                 const char* argsJson,
                                                 void* userData,
                                                 MimiRequest* request) {
  PFN_mimiVoidFunction mimiFound_ = 0;
  MimiResult mimiResult_;
  MimiInstance mimiInstance_ = MIMI_NULL_HANDLE;
  mimiResult_ = mimiGetNodeInstance(editor, &mimiInstance_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  mimiResult_ = mimiGetInstanceProcAddr(mimiInstance_,
                                        "mimiExecuteEditorLuaBTV", &mimiFound_);
  if (MIMI_FAILED(mimiResult_)) return mimiResult_;
  return ((PFN_mimiExecuteEditorLuaBTV)mimiFound_)(editor, code, argsJson,
                                                   userData, request);
}

#if defined(__cplusplus)
} /* extern "C" */
#endif

#endif /* MITSUAMI_BTV_EDITOR_H */
