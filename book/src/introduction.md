# Introduction

**bemtvi** is a modal, vim-style editor written in Rust. It is a headless, asynchronous editor **server** with thin UI
**clients** (a terminal client, a native GPU GUI, and a client-side
WebAssembly build) talking over msgpack-RPC. The editor logic lives
in one place; every front end shares identical editing behavior.

It speaks vim at the keyboard — keystrokes, modes, ex-commands, and options
track [vim/neovim](https://neovim.io)'s observable editing behavior — but every
API is bemtvi's own. Configuration and plugins target the **`btv.*` Lua
namespace**, where the server owns every UI surface and plugins provide data and
behavior. There are a few `vim.*` aliases over the native `btv.*` API for convenience.

## How to read this book

- **[Getting started](guide/getting-started.md)**: install or build bemtvi and
  run it.
- **[Configuration](guide/configuration.md)**: point bemtvi at your `init.lua`
  and set options through `btv.*`.
- **The user manual**: everything the editor does, by topic, from modes and
  motions to the picker, LSP, docks and the browser editor.
- **[Differences from vim and neovim](reference/differences.md)**: what works
  differently on purpose, what bemtvi adds, and what is still missing. Read
  this first if you come from vim.
- **[Plugin Development](plugins/overview.md)**: the anatomy of a bemtvi plugin
  and a worked example.
- **[btv.* API Reference](api/index.md)**: the public Lua API, generated
  directly from the prelude source so it always matches the running editor.
- **[Architecture](architecture/overview.md)**: the crate layout, client-server
  model, RPC and `View` protocols, the rope text model, and the Lua bridge.

The manual and the reference are written in
[`book/src/`](https://github.com/bemtvi/bemtvi/tree/main/book/src). The plugin
and architecture chapters come from
[`docs/`](https://github.com/bemtvi/bemtvi/tree/main/docs), and the API
reference is extracted from
[`crates/bemtvi-lua/src/prelude/`](https://github.com/bemtvi/bemtvi/tree/main/crates/bemtvi-lua/src/prelude).
