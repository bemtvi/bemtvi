# bemtvi for neovim users

If you use neovim, you may be asking why bemtvi is a new editor rather than a
set of changes to neovim. This page answers that. For what behaves differently
once you switch, see
[Differences from vim and neovim](https://bemtvi.github.io/bemtvi/reference/differences.html).

Neovim is amazing. It was my main editor for a while, and bemtvi owes it a lot:
the client-server split, Lua as the config language, built-in treesitter and
LSP. But some of neovim's limits come from decisions built into its core, and
rewriting parts of it in faster C or Rust won't remove them. I tried working
around them. In the end, fixing them meant starting again from a clean slate.

## 1. Lua runs inside the frame

The problem isn't that Lua is slow. LuaJIT is fast. The problem is *where*
neovim runs it. Plugin Lua runs on the editor's main loop and reads and changes
live editor state directly. Some of it runs *during* redraw: decoration
providers and `%!` statusline expressions are called while the screen is being
drawn. Some of it blocks: `vim.wait` pumps the event loop, `getcharstr()` waits
for a key. So one slow plugin, or one big decoration pass, delays every frame
and every keystroke. Neovim can't change this without breaking the plugins that
depend on it.

bemtvi turns this around:

- **No Lua runs at frame time.** The server owns every UI surface (picker,
  completion menu, statusline, docks, floats) and native Rust code draws them.
  Plugins are async *providers*: they supply data and behavior, and never draw.
- **Reads are snapshots and writes are queued effects.** Lua never changes the
  editor in the middle of an operation. Its changes are applied at a settle
  point, and a late async reply is dropped by a generation token instead of
  overwriting newer state.
- **The UI runs on its own thread.** It never waits for the editor, and the
  editor never waits for it.

## 2. Remote editing that doesn't lag

Neovim doesn't separate its core from **file and process I/O**. Over the network you have two options. Run neovim on the remote
machine (with ssh or `--remote-ui`), and every keystroke makes a round trip.
Or edit locally over `scp://`/sshfs, and you lose the remote's LSP, terminals,
and project tools. A VS Code Remote-style experience has been a top community
request for years ([neovim#21635](https://github.com/neovim/neovim/issues/21635));
the proposed route is still a remote UI, because editing locally against a
remote host would need a VFS layer the core doesn't have.

bemtvi has an **edit-host / daemon split**. The editor, your config, and your
plugins run locally, so typing is always instant. `bemtvi --daemon` on the
remote machine provides the file system, processes, terminals, LSP servers, and
file watching. `:connect user@host` starts that daemon over ssh. A dropped link
reconnects without losing the session. The web build uses the same split from a
browser tab. Remote is a first-class target: anything that works locally works
over the wire.

## 3. A UI model built for rich interfaces

Vim was designed for a grid of terminal cells. Neovim has added a lot since
then: floating windows, extmarks, virtual text, and `ext_*` UI events. But the
basic unit a plugin works with is still *a buffer in a window*. Every picker,
popup menu, file tree, and dashboard is a scratch buffer in a float, with
borders, padding, and icons drawn out of text and highlight groups, and plugins
each re-solve the same layout, focus, and teardown problems.

In bemtvi, rich UI is part of the editor. The picker (with preview), completion
menu, statusline segments, tree docks, and `btv.ui.input`/`select`/`confirm`
are server-owned widgets. Clients receive a semantic `View` (not a raw cell
grid), so a terminal and a native GPU GUI can each render the same frame well.

## 4. No historical baggage

Neovim has removed a lot of vim's legacy, but its compatibility with vim is
deliberate: Vimscript, the huge `vim.fn` inventory, vim regex, and decades of
option semantics all have to keep working, because users and plugins rely on
them. That's a reasonable commitment for neovim. It also limits what neovim can
change.

bemtvi keeps vim's *keystrokes* (modes, motions, operators, ex-commands, and
options behave the way your fingers expect) and drops everything else.
There's no Vimscript. Config and plugins use one designed Lua API, `btv.*`,
with a small list of `vim.*` aliases for muscle memory. Search uses PCRE syntax
by default, and vim-flavored regex is opt-in.

## 5. Windows is a first-class platform

Neovim officially supports Windows, but the ecosystem assumes a Unix machine.
Plugins shell out to POSIX tools and quoting rules. Grammar installers expect a
C compiler on `PATH`. Many features silently depend on `git`, `make`, `rg`, or
`sh`. Everything *can* work on Windows, but getting there takes a pile of
workarounds.

bemtvi avoids depending on external tools in the first place:

- Git integration uses a pure-Rust git library, so no `git` binary is needed.
- `:TSInstall` builds grammars with a pinned, checksum-verified Zig toolchain
  that bemtvi downloads itself, so no C compiler is needed.
- `:terminal` runs on ConPTY.
- File watching is native.
- There's a native GPU GUI client, so you don't depend on the terminal
  emulator at all.

The same binary and the same config behave the same way on Windows, macOS, and
Linux.

## Conclusion

I'm very grateful to neovim. It's an awesome piece of software, and bemtvi
wouldn't exist without the path it opened. But these are structural issues, not
missing features. Sometimes the only real fix is a clean slate, built with
everything neovim taught us.

