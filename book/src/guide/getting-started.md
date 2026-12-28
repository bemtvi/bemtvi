# Getting started

## Install a pre-built binary

Grab a binary from the
[**latest release**](https://github.com/bemtvi/bemtvi/releases/latest) (or the
rolling [`edge`](https://github.com/bemtvi/bemtvi/releases/tag/edge) build from
`main`). Binaries are published for Linux (`x86_64`/`aarch64`, glibc), macOS
(`x86_64`/`aarch64`, signed & notarized `.pkg`/`.dmg`), and Windows (`x86_64`).
Each release ships both the terminal editor (`bemtvi`) and the native GUI
(`bemtvi-gui`); on Linux the GUI is published as a single-file, desktop-integrated
`.AppImage` (alongside a plain `.tar.gz`).

The GUI uses each platform's own toolkit through [mitsuami](https://mitsuami.roboport.com.br):
on Linux it needs GTK 4.10+ and libadwaita 1.4+ (in a KDE session it runs on Kirigami
instead, where Qt 6.8+ and Kirigami 6.13+ are installed), and on Windows it uses WinUI on
Windows 11 24H2 or newer with the [Windows App Runtime](https://learn.microsoft.com/windows/apps/windows-app-sdk/downloads) 2.4+
installed, and the classic Windows controls elsewhere.
The AppImage brings GTK and libadwaita with it.

Then run it on a file (the argument is optional):

```sh
bemtvi file.txt        # terminal editor
bemtvi-gui file.txt    # native GUI (mitsuami + wgpu)
```

On Windows, the GUI's first start offers to add bemtvi to Explorer's "Open with"
list for the file types it recognizes, and to give the files you open with it
bemtvi's document icon. `:RegisterFileTypes` does the same later, and
`:UnregisterFileTypes` undoes it. Windows doesn't let a program make itself the
default, so to make bemtvi a type's default, pick it once in "Open with" (Choose
another app, then Always). The keys are per-user (`HKEY_CURRENT_USER`), so no
administrator rights are needed. If you move `bemtvi-gui.exe`, the next start
updates them to the new location.

Downloads ship with checksums and SLSA build provenance — see
[Verifying downloads](../appendix/verifying-downloads.md).

> **Truecolor terminal recommended.** bemtvi emits 24-bit color escapes; use a
> modern terminal with truecolor support.

The terminal editor is the whole thing in one binary: it embeds the server on
its own thread and runs the client on the main thread, joined over the same
msgpack-RPC the UI clients speak.

## Build it yourself

You need a [Rust toolchain](https://rustup.rs). Then:

```sh
# Build and run (the file argument is optional)
cargo build --release
./target/release/bemtvi file.txt

# …or straight from cargo
cargo run -p bemtvi -- file.txt

# the native GUI
cargo run -p bemtvi-gui -- file.txt
```

On Linux, building the GUI needs the development files of GTK 4.10+, libadwaita 1.4+ and
Qt 6.5+ (with Qt's private headers). On Debian 13:

```sh
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev \
  qt6-base-dev qt6-base-private-dev qt6-declarative-dev
```

Without Qt, set `MITSUAMI_SKIP_QT=1` as you build: the GUI then runs on GTK in a KDE
session too.

## Try it in the browser

A fully client-side WebAssembly build runs the entire editor core in the browser
with no server. Try the live demo at <https://bemtvi-demo.netlify.app>: use `:eo`
to open a local file, and `:setf <lang>` / `:TSInstall` to activate treesitter
highlighting for a language.
