# Files and buffers

This chapter covers getting text in and out of bemtvi: opening and writing files,
quitting, encodings and line endings, how the editor notices a file that changed on
disk, the buffer list, filetypes, and the working directory.

A **buffer** is the text of one file (or of no file, for `[No Name]`) held in
memory. A window shows a buffer; several windows can show the same one. Opening a
file creates a buffer, and the buffer stays loaded until you delete it with `:bd`,
even when no window shows it.

## Opening files

`bemtvi file.txt` starts the editor on `file.txt`. Only the **first** file argument
is opened. The others are not loaded as buffers; a config or plugin can read the
whole list with [`btv.argv()`](../api/btv.md). With no argument you start on an
empty `[No Name]` buffer.

| Command | What it does |
| --- | --- |
| [`:e {file}`](../reference/ex-commands.md#edit) | Edit `{file}` in the current window. A file that doesn't exist opens as an empty buffer and is created when you write it. |
| `:e` | Reload the current file from disk. Refused with `E37` if the buffer has unsaved changes. |
| `:e!` | Reload the current file, discarding your changes. |
| `:e {dir}` | Open the directory listing in the window: one entry per line, `<CR>` opens the entry under the cursor. |
| `:e ++enc={encoding} [file]` | Read the file decoding it as `{encoding}`. See [Encodings](#encodings). |
| [`:enew`](../reference/ex-commands.md#enew) | Edit a new, empty `[No Name]` buffer. |
| [`:drop {file}`](../reference/ex-commands.md#drop) | If a window in any tab already shows `{file}`, go to it. Otherwise edit it in the current window. |
| `:e #` | Edit the alternate file (the one you were on before). `:e #{N}` edits buffer `{N}`'s file. |
| `<C-^>` / `<C-6>` | Same as `:e #`. `{N}<C-^>` edits buffer `{N}` instead. |

`:sp {file}`, `:vs {file}` and `:tabe {file}` open a file in a new split or tab; see
[Windows, tabs and docks](windows.md).

There is no `gf`, no `:r` (read a file into the buffer), no `:find`, and no
argument list (`:args`, `:next`).

### Completing a file name

Press `<Tab>` in the file argument of `:e`, `:sp`, `:vs`, `:tabe`, `:source` and
the other file-taking commands, and the command line hands over to the
[picker](picker.md): a fuzzy list of the directory you've typed so far, with a
preview of the file under the cursor. Directories come first. Type `/` or confirm a
directory to go one level down; confirm a file and the command runs with that path.
For `:cd`, `:lcd` and `:tcd` the picker lists directories only.

### File dialogs in the GUI

In the GUI, on a session whose files are on your machine, some command lines open
the system's file dialog instead of running as typed:

| You type | The GUI |
| --- | --- |
| `:e` (no file) or `:eo` | Shows the open dialog, then edits the chosen file. |
| `:spo`, `:vso`, `:tabeo`, `:newo`, `:vnewo` | Shows the open dialog, then runs `:sp`, `:vs`, `:tabe`, `:new` or `:vnew` with the chosen file. |
| `:e {dir}`, `:sp {dir}`, `:vs {dir}`, `:tabe {dir}` | Shows the open dialog in `{dir}` instead of the directory listing. |
| `:wo`, or `:w` on an unnamed buffer | Shows the save dialog, then writes the buffer to the chosen path. |

This only applies to a line you type and submit with `<CR>`. In the terminal UI,
bare `:e` reloads the file as described above, and `:eo` and its family are
`E492: Not an editor command`.

## Writing

| Command | What it does |
| --- | --- |
| [`:w`](../reference/ex-commands.md#write) | Write the buffer to its file. On a buffer with no name: `E32: No file name`. |
| `:w {file}` | Write the buffer to `{file}`, and the buffer takes that name. |
| `:w!` | Write even though the file changed on disk since you read it. |
| `:[range]w {file}` | Write only the range's lines to `{file}`; the buffer keeps its name. Over the buffer's own file this needs `!` (`E140`). |
| [`:wa`](../reference/ex-commands.md#wall) | Write every modified buffer. |
| [`:wq`](../reference/ex-commands.md#wq) / `:x` | Write the buffer, then close the window like `:q`. `:x` is the same command as `:wq`: it writes even when nothing changed. |
| [`:wqa`](../reference/ex-commands.md#xall) / `:xa` | Write every modified buffer, then quit. |

`:w {file}` differs from vim. In vim it writes a copy and the buffer keeps its
name. In bemtvi it is a save-as: the buffer is renamed to `{file}`, later `:w`s go
there, the original file is left as it was, and the filetype is detected again from
the new name (saving `notes.txt` as `notes.md` makes it markdown). If `{file}`
already exists, `:w {file}` refuses with `E13: File exists (add ! to override)`;
`:w! {file}` replaces it.

A plain `:w` refuses to overwrite a file that changed on disk after you read or last
wrote it: `WARNING: The file has changed on disk since editing started (add ! to
override)`. It also refuses a file with no write permission: `E505: "{file}" is
read-only (add ! to override)`. `:w!` writes anyway in both cases, and a read-only
file keeps its permissions. `:wa` writes the others and refuses that one the
same way.

`BufWritePre` autocmds run before the buffer is written, so a format-on-save handler
changes what lands on disk.

There is no `:saveas` (use `:w {file}`) and no `:update`. `:w >> {file}` and
`:w !{cmd}` fail with an error saying they aren't supported: bemtvi has no filter or
shell commands.

## Quitting

| Command | What it does |
| --- | --- |
| [`:q`](../reference/ex-commands.md#quit) | Close the window. On the last window of the last tab, quit the editor. |
| `:q!` | The same, and on the last window, quit even with unsaved changes. |
| [`:qa`](../reference/ex-commands.md#quitall) | Quit the editor. |
| `:qa!` | Quit, discarding every unsaved change. |
| `<C-w>q` | Same as `:q`. |

Unsaved changes only block **quitting the editor**. Closing a window that isn't the
last one never asks, because the buffer stays loaded. `:q` on the last window of a
tab, with other tabs open, closes the tab the same way.

When `:q` on the last window or `:qa` would lose changes, bemtvi refuses with
`E37: No write since last change`. If the modified buffer isn't the one you're on,
it switches to it first and names it: `E37: No write since last change for buffer 3
(add ! to override)`. Write it, or quit with `!`. vim reports `E162` here; bemtvi
uses `E37` for both cases.

## Encodings

Text in a buffer is always UTF-8. `'fileencoding'` names the encoding of the bytes on
disk; reading decodes from it and writing encodes back to it, so a latin1 file stays
latin1 when you save it.

When a file is read, the encodings in [`'fileencodings'`](../reference/options.md#fileencodings)
are tried from left to right. The default is `ucs-bom,utf-8,latin1`:

| Entry | Meaning |
| --- | --- |
| `ucs-bom` | Look for a byte-order mark (UTF-8, UTF-16LE, UTF-16BE). |
| `utf-8` | Strict UTF-8; skipped at the first invalid byte. |
| `latin1` | windows-1252. Always succeeds, so it goes last. |

Because latin1 decodes any byte sequence and writes it back unchanged, a file with
invalid UTF-8 opens, and `:w` reproduces its bytes exactly. Control characters show
as `^A` (C0) and `<81>` (C1); the bytes in the buffer are untouched.

| Option | Scope | Meaning |
| --- | --- | --- |
| [`'fileencoding'`](../reference/options.md#fileencoding) (`'fenc'`) | buffer | The encoding the buffer is written in. Set by the read; change it to convert on the next `:w`. |
| [`'fileencodings'`](../reference/options.md#fileencodings) (`'fencs'`) | global | The detection order. |
| [`'bomb'`](../reference/options.md#bomb) | buffer | Write a byte-order mark. Set when the file was read with one. |

Shift_JIS, EUC-JP, GBK, Big5, EUC-KR, KOI8-R and the other multibyte encodings are
supported for reading and writing. They are not in the default detection list,
because a strict decode of them matches too many files. Add one before you open the
file (`:set fencs=ucs-bom,utf-8,shift_jis,latin1`), or force it for one read:

```
:e shift_jis.txt         opens garbled, detected as latin1
:e ++enc=shift_jis       reloads the current file as Shift_JIS
:e ++enc=cp932 x.txt     opens x.txt as cp932 (an alias of shift_jis)
```

The forced encoding becomes the buffer's `'fileencoding'`, so `:w` writes it back
the same way. An unknown encoding fails with `E474`.

A write never corrupts a file. A character the target encoding can't represent (a
`中` in a latin1 buffer) stops the write with `E513: conversion failed`, and the file
on disk is left as it was. Change `'fileencoding'` (for example to `utf-8`) and write
again.

The runnable demo is
[`examples/encoding`](https://github.com/bemtvi/bemtvi/blob/main/examples/encoding).

## Line endings

| Option | Scope | Default | Meaning |
| --- | --- | --- | --- |
| [`'fileformat'`](../reference/options.md#fileformat) (`'ff'`) | buffer | `unix` | The line ending written: `unix` (`\n`), `dos` (`\r\n`) or `mac` (`\r`). |
| [`'endofline'`](../reference/options.md#endofline) (`'eol'`) | buffer | | Whether the file's last line ends with a line break. Set by the read. |
| [`'fixendofline'`](../reference/options.md#fixendofline) (`'fixeol'`) | buffer | on | Add a missing final line break when writing. |

`'fileformat'` is detected from the file when it's read: a file with `\r\n` line
endings opens as `dos`, one with bare `\r` as `mac`. There is no `'fileformats'`
option. Set `'fileformat'` and write to convert.

A file without a final newline opens with `'noendofline'`, and the status line shows
`[noeol]`. With the default `'fixendofline'` the next `:w` adds the newline. Turn
`'fixendofline'` off to keep the file's last byte as it was. The runnable demo is
[`examples/endofline`](https://github.com/bemtvi/bemtvi/blob/main/examples/endofline).

## When a file changes on disk

bemtvi watches every file it has open. When one changes on disk, it runs
[`:checktime`](../reference/ex-commands.md#checktime) for that buffer on its own; you
don't need to switch windows or refocus the terminal. You can also run `:checktime`
yourself.

| The file… | and the buffer… | Result |
| --- | --- | --- |
| changed | has no unsaved changes, `'autoread'` on (the default) | Reloaded silently. |
| changed | has no unsaved changes, `'noautoread'` | Kept as it is, with `W11: Warning: File "x" has changed since editing started`. |
| changed | has unsaved changes | Kept as it is, with `W12: Warning: File "x" has changed and the buffer was changed in Vim as well`. |
| was deleted | | Kept, with `E211: File "x" no longer available`. |

These are messages, not prompts: nothing waits for an answer. After a `W11` or
`W12`, `:e!` takes the version on disk and `:w!` keeps yours. A plain `:w` refuses,
as described in [Writing](#writing). A `FileChangedShell` autocmd can take over the
decision.

[`'autoread'`](../reference/options.md#autoread) is global and on by default; vim's
default is off.

## Buffers that can't be changed

[`'modifiable'`](../reference/options.md#modifiable) (`'ma'`) is buffer-local. With it
off, any edit fails with `E21: Cannot make changes, 'modifiable' is off`. Listings
(`:ls`, `:messages`), directory listings, image previews, terminals and plugin views
are not modifiable.

There is no `'readonly'` option and no `:view`.

`'buftype'` says what kind of buffer it is. You can read it
(`btv.bo.buftype`, `&buftype` in a status line expression) but not set it, and
`:set buftype` is `E518`. Its values are `""` for an ordinary file buffer,
`nofile` for listings and plugin surfaces, `terminal`, and `quickfix`.

## The buffer list

Every buffer stays loaded when you leave it. bemtvi behaves as if vim's `'hidden'`
were always on, and there is no `'hidden'` option: `:e other`, `:bn` or `<C-^>` from
a modified buffer just switch, and the changes wait in the background until you
write them or quit (see [Quitting](#quitting)).

| Command | What it does |
| --- | --- |
| [`:ls`](../reference/ex-commands.md#buffers) / `:buffers` / `:files` | List the buffers in a panel. `<CR>` on a line switches to that buffer. |
| [`:b {N}`](../reference/ex-commands.md#buffer) | Switch to buffer number `{N}`. |
| `:b {name}` | Switch to the buffer whose path contains `{name}`. |
| `:b #` | Switch to the alternate buffer. |
| [`:bn [N]`](../reference/ex-commands.md#bnext) / [`:bp [N]`](../reference/ex-commands.md#bprevious) | Next / previous buffer by number, `{N}` steps (default 1), wrapping around. |
| [`:bfirst`](../reference/ex-commands.md#bfirst) / [`:blast`](../reference/ex-commands.md#blast) | First / last buffer. |
| [`:bd [N or name]`](../reference/ex-commands.md#bdelete) | Delete the current buffer, or the one named. |
| `:bd!` | Delete it even with unsaved changes, discarding them. |
| `:%bd`, `:2,4bd` | Delete every buffer, or buffers 2 to 4: the range is buffer numbers. |
| [`:lspanels`](../reference/ex-commands.md#lspanels) / `:panels` | List the panels (`[Messages]`, `[Buffers]`, …), which `:ls` leaves out. `<CR>` reopens one. |

Each line of `:ls` reads `  3 #h + "path" line 12`: the buffer number, `%` for the
current buffer or `#` for the alternate, `a` for the current buffer and `h` for the
others, and `+` when it has unsaved changes. Unlike vim, `a` marks only the current
buffer, not every buffer shown in a window.

`:b {name}` reports `E94` when nothing matches and `E93` when more than one buffer
does. `:b {N}` with no such buffer is `E86`.

`:bd` on a modified buffer is refused with `E89: No write since last change for
buffer {N} (add ! to override)`. When the window's buffer is deleted, it shows the
alternate buffer, or the nearest remaining one; deleting the last buffer leaves an
empty `[No Name]`. If the buffer was the last one in its tab and
[`'bdclosetab'`](../reference/options.md#bdclosetab) is on (the default), the tab
closes too. `:bwipeout` (`:bw`) is the same command as `:bdelete`.

The list is per region: in a [dock](docks.md), `:ls`, `:bn`, `:bp`, `:bfirst` and
`:blast` see only that dock's buffers, and in the main area only the main area's.

There is no `:badd`, `:sbuffer`, `:bufdo`, `:ball` or `:unhide`.

## Filetypes

[`'filetype'`](../reference/options.md#filetype) (`'ft'`) is set when a buffer is
opened, from its path, in this order:

1. the exact file name (`Makefile`, `CMakeLists.txt`),
2. a small set of path patterns (`**/.git/config`, `**/Dockerfile.*`),
3. the extension (`.rs` is `rust`),
4. a `#!` line, as the last resort (`#!/usr/bin/env python3` is `python`).

The filetype selects the tree-sitter language and runs `FileType` autocmds. The rule
set is small on purpose; see
[Differences from vim and neovim](../reference/differences.md#missing-or-partial-subsystems).

For a file bemtvi doesn't recognize, or recognizes wrongly, set it yourself:

| Command | What it does |
| --- | --- |
| [`:setf {ft}`](../reference/ex-commands.md#setfiletype) | Set the filetype. |
| `:set ft={ft}` | The same. |

`:setf` differs from vim, where it only sets a filetype that isn't set yet. In
bemtvi it always sets it, exactly like `:set ft=`, and it needs an argument (`E471`
without one). To set filetypes from a config, use a `BufReadPost`/`BufNewFile`
autocmd, or [`btv.filetype.detect`](../api/btv.filetype.md) for a rule that looks
at the file's first lines (a `.h` file that is really C++).

## The working directory

| Command | What it does |
| --- | --- |
| [`:cd {dir}`](../reference/ex-commands.md#cd) | Change the working directory for the whole editor. |
| `:cd` | Change to your home directory. |
| `:cd -` | Change back to the previous directory. |
| [`:tcd {dir}`](../reference/ex-commands.md#tcd) | Change it for the current tab only. |
| [`:lcd {dir}`](../reference/ex-commands.md#lcd) | Change it for the current window only. |
| [`:pwd`](../reference/ex-commands.md#pwd) | Show the working directory in effect here. |

Relative file names in `:e`, `:w` and the other commands are resolved against it.
`:chdir`, `:tchdir` and `:lchdir` are the long spellings.

## Images

With [`'imagepreview'`](../reference/options.md#imagepreview) on (it's off by
default), opening a `png`, `jpg`, `gif` or other image file shows the picture
instead of its bytes. See [Image previews](image-previews.md).

## Files somewhere else

In the [browser editor](browser-editor.md), with no daemon, files live in the
browser's own private storage (OPFS). With the
[edit-host split](edit-host-split.md), the editor runs on your machine and opens,
writes and watches files on a remote one over a daemon. The commands on this page
work the same way there, except the GUI file dialogs, which need the files to be on
your machine.
