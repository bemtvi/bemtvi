# Clients

bemtvi is an editor server with thin front ends. Three of them ship: the terminal
client (`bemtvi`), the native GUI (`bemtvi-gui`) and the browser editor. Each runs
the same editing core, the same Lua and your same `init.lua`, so keys, options and
plugins behave the same everywhere. This chapter covers how to start each one, the
flags and environment variables they read, and what differs between them.

## What works where

| | Terminal | GUI | Browser |
| --- | --- | --- | --- |
| [Image previews](image-previews.md) | Kitty, Sixel or iTerm2 graphics, block cells otherwise | yes | yes |
| [`'guifont'`](fonts.md) | no: the terminal's font | yes | yes, without per-font OpenType features |
| Native file dialogs (`:eo`, `:wo`) | no | yes, in a local session | the browser's file picker |
| `'guiopacity'` / `'guihlopacity'` | no | Windows (Direct3D 12) and macOS (Metal) | no |
| [Modeless editing](modeless.md) | no: `:set modeless` fails | yes | yes |
| `:terminal` | yes | yes | only with a daemon |
| Language servers | yes | yes | a server compiled to wasm, or over a daemon |
| `"+` / `"*` clipboard | a clipboard tool, else OSC 52 | yes | yes |
| `:workspace` | no: use `--workspace` | yes | every session is a workspace |

`btv.ui.caps()` tells a config which client it runs in: its `client` field is
`"tui"`, `"gui"` or `"web"`. See [`btv.ui`](../api/btv.ui.md).

## The terminal client

```sh
bemtvi                 # an empty buffer
bemtvi notes.md        # open a file
```

The first argument that isn't a `bemtvi://` URI is the file to open. One file
opens; `btv.argv()` returns every file argument for a config that wants the
rest. There is no `+{command}`, `-c` or `-R`: `bemtvi +42 file` tries to open a
file named `+42`. There is no `--embed` or `--headless` either, since neovim GUIs
don't connect to bemtvi (see [Differences](../reference/differences.md)).

### Flags

| Flag | What it does |
| --- | --- |
| `--workspace [DIR]` | Opens `DIR` (default: the current directory) as a [workspace](workspaces.md): changes into it, keeps its own history, marks and registers, and saves and restores the window layout. |
| `--workspace-no-cwd` | With `--workspace`, stays in the directory you launched from. |
| `--shada-namespace NS` | Keeps this launch's marks, registers and history in a store of their own, named `NS` (letters, digits, `-` and `_`). See [Sessions and workspaces](sessions.md). |
| `--restore-session` | Restores the saved window and tab layout at startup. Needs `--shada-namespace` or `--workspace`. |
| `--connect-daemon` | Runs the editor here and sends file, process, file-watch and LSP work to a `bemtvi --daemon`. See [Remote editing](remote.md). |
| `--remote-config` | In a daemon session, runs the daemon's config and plugins instead of yours. |
| `--daemon` | Runs the remote half only: no editor and no UI, serving files and processes over stdin and stdout. |
| `--listen [ADDR]` | With `--daemon`, listens for QUIC connections at `ADDR` (default `127.0.0.1:8765`) instead of stdio, and prints the address to connect to. |
| `--lua CODE` | Sources your config, evaluates `CODE`, and exits without a UI. If `CODE` returns a promise, waits for it. Exits non-zero if `CODE` fails to load, raises, or never settles. `print` goes to stdout. |
| `--test-plugin [DIR]` | Runs the `btv.test` specs in `DIR/test/**/*_spec.lua` (default: the current directory) and exits 0 or 1. See [Testing plugins](../api/btv.test.md). |
| `--extract-lua-runtime [DIR]` | Writes the `btv.*` prelude sources to `DIR` (default `$BEMTVI_RUNTIME`, else `<data>/bemtvi/runtime`) for the Lua language server to index, then exits. |
| `-h`, `--help` / `-V`, `--version` | Usage, and the version (`--version` adds the license notices). |

`--test-plugin`, `--connect-daemon`, `--daemon`, `--lua` and
`--extract-lua-runtime` are roles and don't combine with each other.

A `bemtvi://HOST:PORT?cert=HASH` argument connects to a daemon over QUIC, with or
without `--connect-daemon`.

### Environment variables

| Variable | What it does |
| --- | --- |
| `BEMTVI_CONFIG` | The config directory. It wins over `$XDG_CONFIG_HOME/bemtvi` and the platform default (see [Configuration](../guide/configuration.md)). Point it at an empty directory to start with no config. |
| `BEMTVI_RUNTIMEPATH` | Extra runtimepath entries, searched before the config directory. A path list (`:`-separated, `;` on Windows). |
| `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_CACHE_HOME` | Move the config, data, state and cache directories, on every platform. `btv.stdpath()` reports the result. |
| `BEMTVI_DAEMON_CMD` | The command `--connect-daemon` starts as its daemon, run through `sh -c`. Unset, it starts this binary with `--daemon`. |
| `BEMTVI_DAEMON_TOKEN` | The token for a `bemtvi://` URI that carries none. `bemtvi --daemon --listen` prints a command that sets it. |
| `BEMTVI_KITTY_KEYBOARD` | Forces the kitty keyboard protocol on (any value) or off (`0`, `false`, `off`, `no` or empty) instead of asking the terminal. |
| `BEMTVI_TRUECOLOR` | Forces 24-bit color on or off, with the same values, instead of reading `$COLORTERM`. |
| `BEMTVI_RUNTIME` | Where `--extract-lua-runtime` writes, and the path a `.luarc.json` names. bemtvi sets it for its own process when it isn't set. |
| `BEMTVI_TEST_TIMEOUT` | Seconds one `--test-plugin` test may run before the suite counts as hung (default 30). |
| `BEMTVI_LSP_LOG_LEVEL` | The LSP log's threshold: `off`, `error`, `warn` (default), `info`, `debug` or `trace`. |
| `BEMTVI_LSP_LOG_FILE` | The LSP log's path, instead of `lsp.log` in the state directory. |
| `BEMTVI_CC` | The C compiler `:TSInstall` builds grammars with, instead of the Zig it fetches. See [Installing treesitter grammars](treesitter-install.md). |
| `BEMTVI_EXIT_GRACE_MS` | How long a `SIGTERM`, `SIGHUP` or `SIGINT` gives the editor to quit cleanly (default 5000) before it stops waiting. |

### Keys, colors and the clipboard

The terminal client asks the terminal what it supports when it starts.

- **Keys.** A terminal that speaks the kitty keyboard protocol (kitty, WezTerm
  and foot among others) sends `<C-i>`, `<C-m>` and `<C-[>` apart
  from `<Tab>`, `<CR>` and `<Esc>`, so you can map them separately. Elsewhere each
  pair arrives as one key, as in vim. `btv.ui.caps().keyboard_protocol` says which
  you have. Set `BEMTVI_KITTY_KEYBOARD` if the detection is wrong.
- **Colors.** When `$COLORTERM` is `truecolor` or `24bit`, and your config picked
  no colorscheme, bemtvi loads its own `bemtvi` colorscheme. On a 256-color
  terminal it keeps the terminal's palette. `BEMTVI_TRUECOLOR` overrides the
  detection.
- **Clipboard.** `"+` and `"*` use `pbcopy`/`pbpaste`, `wl-copy`/`wl-paste`,
  `xclip` or tmux, whichever works here. With none of them (an ssh session, for
  one) and a terminal that accepts OSC 52, a yank goes to the clipboard of the
  machine you're sitting at. Inside zellij a yank goes out as OSC 52 even when
  a tool is found, and a paste still uses the tool. With neither, the registers
  fail with an error.
- **Images.** Image files render with the terminal's graphics protocol. See
  [Image previews](image-previews.md).
- **Mouse.** [`'mouse'`](../reference/options.md#mouse) is `nvi` by default, so
  clicks, drags and the wheel work in Normal, Visual and Insert mode.

`kill` ends the editor cleanly: `SIGTERM`, `SIGHUP` and `SIGINT` run the
`VimLeave` autocmds and write the [shada](sessions.md) before the process exits.
A second signal stops waiting.

## The GUI

```sh
bemtvi-gui                      # an empty buffer
bemtvi-gui notes.md             # open a file
bemtvi-gui ~/code/project       # the system file dialog, in that directory
```

The GUI is a window onto a local editor server, using the same config and the
same data directories as `bemtvi`. It draws with the GPU through wgpu: Direct3D 12
on Windows and Metal on macOS, unless `WGPU_BACKEND` names another backend.

### Flags and environment variables

| Flag | Variable | What it does |
| --- | --- | --- |
| `--font NAME` | `BEMTVI_GUI_FONT` | The font list, in `'guifont'` syntax. See [Fonts](fonts.md). |
| `--font-size PT` | `BEMTVI_GUI_FONT_SIZE` | The font size in points. |
| `--emoji-scale FACTOR` | `BEMTVI_GUI_EMOJI_SCALE` | The largest an emoji or other wide glyph may draw, relative to its cells. |
| `--glyph-overflow MODE` | `BEMTVI_GUI_GLYPH_OVERFLOW` | `never`, `always` or `when-followed-by-space` (the default). See `'guiglyphoverflow'` below. |
| `--connect-daemon` | `BEMTVI_DAEMON_CMD` | As for `bemtvi`. |
| `--remote-config` | | In a daemon session, started now or by a later `:connect`, run the daemon's config. |
| | `BEMTVI_SSH` | The ssh program `:connect host` runs (default `ssh`). |

A `bemtvi://` argument connects to a QUIC daemon, as for `bemtvi`. The GUI has no
`--daemon`, `--lua`, `--test-plugin` or `--workspace`; run `bemtvi` for those, or
`:workspace` inside the GUI.

The flags and variables are only for starting without a config. Once your config
sets `'guifont'` or `'guiglyphoverflow'`, the option wins.

### The window

Three options say how the window opens. They take effect at once when set, and
the GUI saves the window's state on close (in `gui-window` under
`btv.stdpath("state")`), because the window opens before the config runs.

| Option | Values | Default |
| --- | --- | --- |
| [`'guiposition'`](../reference/options.md#guiposition) | `remember` (where it was last), `centered` | `remember` |
| [`'guisize'`](../reference/options.md#guisize) | `remember`, or a share of the screen such as `60%x70%` | `remember` |
| [`'guimaximize'`](../reference/options.md#guimaximize) | `remember`, `always`, `never` | `remember` |

On Linux the desktop places windows itself, so `centered` reports that it can't.
The first launch opens 960×640. A value out of range fails with `E474` and leaves
the window as it was. See
[`examples/gui-window`](https://github.com/bemtvi/bemtvi/blob/main/examples/gui-window).

### Transparency

[`'guiopacity'`](../reference/options.md#guiopacity) (0–100, default 100) is how
opaque the GUI paints the colorscheme's `Normal` background. Below 100 the window's
backdrop shows through: Mica on Windows, the desktop through vibrancy on macOS.
[`'guihlopacity'`](../reference/options.md#guihlopacity) does the same for every
other background: selections, search matches, the cursor line, status lines,
floats and popups. Text, cursors and underlines stay solid.

Both need Direct3D 12 on Windows or Metal on macOS. On Linux, or with
`WGPU_BACKEND=vulkan`, a value below 100 is reported as an error and the
backgrounds stay solid. See
[`examples/gui-opacity`](https://github.com/bemtvi/bemtvi/blob/main/examples/gui-opacity).

### Glyphs

[`'guiglyphoverflow'`](../reference/options.md#guiglyphoverflow) says when a
square one-cell glyph, such as a Nerd Font icon, may draw at full size over the
next cell instead of shrinking into its own: `never`, `always`, or
`when-followed-by-space` (the default, used while the option is empty). See
[`examples/glyph-overflow`](https://github.com/bemtvi/bemtvi/blob/main/examples/glyph-overflow).

### File dialogs

In a local session the GUI shows the platform's file dialogs:

| Command | Opens |
| --- | --- |
| `:e` with no argument, `:eo` | the open dialog, then edits the file you pick |
| `:spo`, `:vso`, `:tabeo`, `:newo`, `:vnewo` | the open dialog, then `:split`, `:vsplit`, `:tabedit`, `:new` or `:vnew` with it |
| `:e {dir}` | the open dialog in `{dir}`, instead of the directory listing |
| `:wo`, and `:w` in an unnamed buffer | the save dialog, then writes to the file you pick |

The terminal client has none of these: `:eo` and `:wo` are not commands there,
and `:e` with no argument re-edits the current file, as in vim. In a daemon
session the GUI doesn't show them either, since the dialog would browse the wrong
machine.

### Keys

On macOS, Command is the `D-` modifier: Command-Z arrives as `<D-z>`, so you can
map `<D-s>`. Option chords arrive as `<A-…>` rather than typing accented
characters, so `<A-…>` mappings work. Command-V always pastes the clipboard. The
window's own menu shortcuts take their keys first, and Control-Tab moves focus, so
a `<C-Tab>` mapping never fires.

[`'imdisable'`](../reference/options.md#imdisable) keeps the input method (IME)
off. [Modeless editing](modeless.md) works in the GUI and the browser only.

On Windows, `btv.file_associations.register()` adds the GUI to Explorer's "Open
with" list. See [`btv.file_associations`](../api/btv.file_associations.md).

## The browser editor

The whole editor also runs in a browser tab, compiled to WebAssembly, with your
`init.lua`. Files live in the browser's storage, on your disk through the File
System Access picker, or on a daemon's machine. Highlighting runs through
web-tree-sitter, and a few things differ: a config is one file, processes need a
daemon, and the page must be cross-origin isolated. See
[Browser editor](browser-editor.md).
