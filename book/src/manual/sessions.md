# Sessions and workspaces

bemtvi remembers your registers, marks and history between runs, in a store vim
users know as shada ("shared data"). It can also keep a store per project and
bring back the window layout you left. This chapter covers what persists, where
it lives, how to restore the cursor and the layout, and how plugins keep state of
their own.

## What persists

With no setup, every run saves and the next run loads:

| State | Notes |
| --- | --- |
| Registers | The named `"a`–`"z`, the numbered `"0`–`"9`, the unnamed `""` and the small-delete `"-`. The black hole and the read-only registers (`"%`, `".`, `":`, `"/`, `"+`, `"*`) aren't stored. |
| File marks `A`–`Z` | Jumping to one opens its file. |
| Marks in each file | `a`–`z`, the automatic marks, and `"`, the cursor position when you last left the file. They come back when you reopen it. |
| Numbered marks `'0`–`'9` | `'0` is where the cursor was when bemtvi last exited cleanly; the older ones shift down a place at each start. |
| The jumplist | Of the focused window, for `<C-o>` and `<C-i>`. |
| The changelist of each file | For `g;` and `g,`. |
| Manual folds of each file | Restored in the window that reopens the file. |
| Command-line and search history | See [History](#history). |
| Prompt history | The rings of `btv.ui.input` prompts that ask for one. |
| Plugin state | What plugins store through `btv.shada.plugin()`. See [Plugin state](#plugin-state). |

The buffer list and the window layout persist only in a [session](#sessions).
There is no `'shada'` or `'viminfo'` option to choose what is saved, and no
`:oldfiles`.

## Where it lives

The store is under `btv.stdpath("state")`, in `shada/`:

| Platform | Directory |
| --- | --- |
| Linux, macOS | `~/.local/state/bemtvi/shada` (or `$XDG_STATE_HOME/bemtvi/shada`) |
| Windows | `%LOCALAPPDATA%\bemtvi-data\shada` |

Each running editor writes a file of its own and, when it starts, merges in the
files of editors that have exited. Two editors open at once don't see each
other's changes until one of them exits, as in neovim. When an editor exits
cleanly it folds the files it merged into its own and deletes them, so the
directory holds one file per editor running, not one per run.

An editor writes its store a moment after you stop typing and again when it
exits, so a crash loses little. Quitting with `kill` (`SIGTERM`, `SIGHUP` or
`SIGINT`) also counts as a clean exit.

| Command | What it does |
| --- | --- |
| [`:wshada`](../reference/ex-commands.md#wshada) | Writes the store now. |
| [`:rshada`](../reference/ex-commands.md#rshada) | Reads the stores again, picking up editors that have exited since this one started. A register you've set in this session keeps its value. |
| `:rshada!` | The same, but values from the store overwrite registers you've set. |

Neither takes a file name: `:wshada file` fails with `E474`. See
[`examples/shada`](https://github.com/bemtvi/bemtvi/blob/main/examples/shada).

## History

[`'history'`](../reference/options.md#history) (default 10000) is how many entries
each history keeps: the `:` history, the `/` history, and each prompt's ring. `0`
keeps none. The store saves at most the newest 10000.

[`'persisthistory'`](../reference/options.md#persisthistory) says which store the
history goes to. It is a list in order of preference:

| Value | History is saved |
| --- | --- |
| `workspace,global` (default) | in the workspace's store when a [workspace](workspaces.md) is open, else in the global one |
| `global` | always in the global store, so every project shares one history |
| `workspace` | only in a workspace's store; outside one, not at all |
| `none` | nowhere |

A misspelled value fails with `E474`.

## Restoring the cursor

Every file remembers where the cursor was (the `"` mark), but bemtvi opens files at
the top, as vim does. `` `" `` jumps to the remembered spot. To land there on every
open, set this in your `init.lua`:

```lua
btv.o.restorecursor = true
```

This is a Lua-only setting: `:set restorecursor` fails with `E518`. See
[`examples/restore-cursor`](https://github.com/bemtvi/bemtvi/blob/main/examples/restore-cursor).

## Separate stores

`--shada-namespace NS` keeps this launch's registers, marks and history in a
store of its own, under `shada/ns/NS/`, apart from the global store and from
every other namespace. `NS` may hold letters, digits, `-` and `_`. A wrapper
script uses it to give each project its own state; `btv.shada.namespace()` returns
the name the editor was started with, or `nil` for the global store.

## Sessions

A session is the window layout saved with a namespace: the tabs, the split tree
and its sizes, the file and cursor and scroll position in each window, the focused
window, and the docks. It is saved on exit and restored at the next start with
`--restore-session`:

```sh
bemtvi --shada-namespace notes --restore-session
```

A plain `--shada-namespace` launch saves no layout until something asks for it:
a config or plugin calls `btv.shada.save_layout(true)`. A `--workspace` launch
saves and restores the layout with no setup.

Two options decide how sizes are saved:
[`'relativesplits'`](../reference/options.md#relativesplits) (default on) stores
split sizes as shares of the screen, so a 30/70 split stays 30/70 in a wider
terminal; [`'relativedocks'`](../reference/options.md#relativedocks) (default off)
does the same for docks, which otherwise keep their size in cells.

There is no `:mksession` and no `:mkview`: a session file isn't something you
write or source by hand.

## Workspaces

`bemtvi --workspace [DIR]` opens a directory as a project: it changes into it,
gives it a namespace of its own derived from the path, and saves and restores its
layout. In the GUI, `:workspace [DIR]` switches the window to a directory's
workspace. A workspace also saves:

- modified `[No Name]` buffers with their text, while
  [`'workspacepersistunnamed'`](../reference/options.md#workspacepersistunnamed)
  is on (the default);
- option values you set through `btv.wso`, which override the global value for
  that project only:

  ```lua
  btv.wso.ignorecase = true   -- this project only
  btv.wso.ignorecase = nil    -- back to the global value
  ```

  Only global options take an override: `btv.wso.tabstop` fails, since
  `'tabstop'` belongs to each buffer.

`btv.workspace.active()` and `btv.workspace.dir()` tell a config whether it runs in
a workspace and where its root is. See [Workspaces](workspaces.md) for the whole
story, and [`btv.workspace`](../api/btv.workspace.md).

## Plugin state

A plugin that wants to remember something between runs asks for a store of its
own:

```lua
local store = btv.shada.plugin()
store:set("recent", { "a.txt", "b.txt" })
local recent = store:get("recent")
```

Its data goes in the same store as the session's registers and marks: global, a
namespace's or a workspace's. A plugin can't name its namespace, so it can't read
another plugin's. Each namespace holds up to 1 MiB. `btv.shada.namespaces()` lists
what plugins have stored and `btv.shada.forget(name)` deletes one plugin's data.
See [`btv.shada`](../api/btv.shada.md) and
[`examples/plugin-shada`](https://github.com/bemtvi/bemtvi/blob/main/examples/plugin-shada).

## Remote and browser sessions

Connected to a daemon, the editor keeps its store on your machine by default.
With `--remote-config` it runs the daemon's config and keeps the store on the
daemon's machine too, so a remote project's state stays with it. See
[The edit-host split](edit-host-split.md#local-or-remote-config-and-shada).

The browser editor keeps its store in the browser's own storage, with a separate
store for each daemon it connects to. See [Browser editor](browser-editor.md).
