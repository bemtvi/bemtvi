# Remote editing and embedding

bemtvi can edit files on another machine without lag, from a terminal, the GUI or a
browser tab, and an app can put a bemtvi editor inside its own window. This
chapter gives the overview and the commands; the pages it links to go into depth.

## Editing another machine

bemtvi splits the work at a different place than ssh-and-run-vim does. The editor,
your config and its Lua run on your machine, so typing, motions and undo never
wait on the network. A `bemtvi --daemon` on the other machine reads and writes its
files, runs its processes and language servers, and watches its files for
changes. Only that work crosses the wire. [The edit-host split](edit-host-split.md)
explains the design, what crosses the wire, and the security model.

### Starting a daemon session

Over ssh, the simplest way:

```sh
BEMTVI_DAEMON_CMD="ssh user@host bemtvi --daemon" bemtvi --connect-daemon src/main.rs
```

`--connect-daemon` runs `$BEMTVI_DAEMON_CMD` through `sh -c` and talks to it over
stdio. The file argument names a file on the daemon's machine.

Over QUIC, start a listener on the remote machine:

```sh
bemtvi --daemon --listen                # 127.0.0.1:8765
bemtvi --daemon --listen 0.0.0.0:9000   # reachable from other machines
```

It prints the command to connect with, which carries a fresh token and the hash
of the daemon's certificate:

```sh
BEMTVI_DAEMON_TOKEN=… bemtvi --connect-daemon 'bemtvi://HOST:PORT?cert=HASH'
```

and a `bemtvi://HOST:PORT/TOKEN?cert=HASH` form for a browser, which has no
environment to carry the token in. `bemtvi-gui` takes the same arguments.

### From inside the editor

| Command | What it does |
| --- | --- |
| `:connect [user@]host[:port]` | Starts `bemtvi --daemon` on `host` over ssh and moves the editor onto it. |
| `:connect bemtvi://…` | Connects to a QUIC listener. |
| `:connect scheme://…` | Hands the address to a connector a plugin registered for `scheme` with `btv.connect.register()`. See [`btv.connect`](../api/btv.connect.md). |
| [`:disconnect`](../reference/ex-commands.md#disconnect) | Drops the link to the daemon. |
| [`:reconnect`](../reference/ex-commands.md#reconnect) | Dials the daemon again now. |

`:connect` works in the terminal client and the GUI, with differences:

- The GUI takes a file too, `:connect host/path/to/file`, and asks for an ssh
  password or passphrase in a dialog.
- In the terminal, a session `:connect` opens runs the daemon's config. The GUI
  runs your local config unless it was started with `--remote-config`.

In a local session, `:disconnect` and `:reconnect` fail with an error saying they
need a daemon session.

A link that drops (a laptop asleep, a network blip) reconnects by itself, and your
buffers, undo history and windows are untouched meanwhile. Remote operations fail
with an error while the link is down. `btv.daemon.status()` returns `"connected"`,
`"reconnecting"` or `"disconnected"` (`nil` in a local session), and a
`User DaemonStatusChanged` autocmd fires on each change, for a statusline to show.
See [`btv.daemon`](../api/btv.daemon.md) and
[`examples/daemon-status`](https://github.com/bemtvi/bemtvi/blob/main/examples/daemon-status).

### Whose config

A daemon session runs your local config and keeps your [shada](sessions.md) on
your machine. `--remote-config` runs the daemon's config and plugins instead, and
keeps the shada on the daemon. Plugins managed by `btv.plugins` always install on
your machine. See
[Local or remote config](edit-host-split.md#local-or-remote-config-and-shada).

`--workspace` combines with `--connect-daemon`: the workspace root is the daemon's
working directory. See [Workspaces](workspaces.md#workspaces-and-the-remote-daemon).

## The browser and a daemon

The [browser editor](browser-editor.md) runs entirely in the tab, and can use a
daemon for files, processes, `:terminal` and language servers. Open the page with
`?daemon=bemtvi://HOST:PORT/TOKEN?cert=HASH`, or run `:connect bemtvi://…` in it.
The tab asks before it connects to an address from the page URL. A browser session
always runs the daemon's config, since the tab has no disk of its own.

## The editor's HTTP server

A plugin can serve pages from the editor with `btv.http.mount()`: a live markdown
preview, say. Every plugin shares one listener, which starts when the first plugin
mounts, so a config with no such plugin opens no port. Two options say where it
listens:

| Option | Default | What it does |
| --- | --- | --- |
| [`'httphost'`](../reference/options.md#httphost) | `127.0.0.1` | The interface. `0.0.0.0` makes every mount reachable from your network. |
| [`'httpport'`](../reference/options.md#httpport) | `0` | The port. `0` picks a free one; set a number for a URL you can bookmark. |

Each mount's address carries a secret made for the session, so a plugin hands you
its URL through `mount:url()`. In a daemon session the listener runs on your
machine, with the editor. Outgoing requests, `btv.http.fetch()`, go out from the
daemon's machine; `btv.http.fetch_local()` sends one from yours. See
[`btv.http`](../api/btv.http.md) and
[`examples/btv-http-mount`](https://github.com/bemtvi/bemtvi/blob/main/examples/btv-http-mount).

## Embedding bemtvi in an app

An app built with the [mitsuami](https://mitsuami.roboport.com.br) toolkit can put
a bemtvi editor anywhere in its layout through the `bemtvi-mitsuami` crate. The
app chooses the editor's config and shada, can take away commands, LSP, pickers
or other files, and talks to the editor through `btv.host` messages. `bemtvi-gui`
is itself such an app. An app in C or another language does it through a plug-in. See
[Embedding bemtvi in an app](embedding.md) and
[`btv.host`](../api/btv.host.md).
