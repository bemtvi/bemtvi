# Built-in `:help`, serving the manual

`:help` has been the optional `bemtvi/bemtvi-help` plugin, and a fresh install answers
`:help` with "add it with :Plugins". Now that the book has a user manual and a
reference, that's backwards: the editor has documentation and no way to show it. This
plan brings the viewer into the prelude and compiles the manual into the binary as
vimdoc, so `:help 'scrolloff'`, `:help :substitute` and `:help btv.buf.lines()` work in
every build, offline, and always describe the build you're running.

This replaces [the July bootstrap plan](2026-07-25-help-bootstrap-and-book-vimdoc.md)
and is phase 7 of [the user manual plan](2026-12-03-user-manual.md).

## Decisions (2026-12-04)

- **The docs are embedded in the binary.** The July plan rejected this because it
  "pins the prose to a build", but that's the property we want: help always matches
  the running editor, with no network, no consent prompt, no `bemtvi-docs` repo, no
  dev-build fallback, and the same answer in the browser. It costs roughly the size
  of the book's markdown (~1.3 MB uncompressed for `guide/`, `manual/`, `reference/`
  and `api/`) in the binary. Measure it, and compress it if the wasm build minds.
- **Generated with panvimdoc**, like every first-party plugin's `doc/*.txt`. The
  generated `.txt` files and `tags` are committed and embedded with `include_str!`.
  Nothing runs pandoc at build time; a freshness check (regenerate, then diff) runs
  in CI.
- **The viewer moves into the prelude.** It's ~1100 lines of pure `btv.*` Lua, and
  it already proves the API can host it, which was the point of keeping it out. Once
  it's in, `:help`, `:h` and `:helptags` are real commands. `:BtvHelptags` goes away:
  bemtvi now owns `:helptags`.
- **The `bemtvi/bemtvi-help` repo is archived** once this lands, with a README
  pointing here. The maintainer archives it; the plan only drafts the README.

## Where things go

| What | Where |
| --- | --- |
| Viewer modules (index, helptags, render, highlight, window, picker, tagstack) | `crates/bemtvi-lua/src/prelude/help.lua` (one chunk or a few, loaded after `picker`/`view`) |
| Public surface | `btv.help.open(topic)`, `btv.help.setup{ keywordprg, search_keymap }`, plus whatever the specs need |
| Generated help | `crates/bemtvi-lua/runtime/doc/*.txt` + `tags` |
| Emitter | `book/gen/vimdoc.py`, sharing `generate.py`'s extraction and running pinned panvimdoc |
| Specs | The plugin's ten `btv.test` specs move to a spec directory run by one Rust test through `bemtvi --test-plugin` (the pattern of `crates/bemtvi/tests/test_plugin_runner.rs`), so `cargo test` runs them |

### The built-in docs and the runtimepath

The index today finds `doc/tags` through `btv.runtime_file` and reads files with
`btv.fs`. The embedded docs aren't files, so the index gets one more source: a native
bridge (`btv._builtin_docs()` → names, `btv._builtin_doc(name)` → text, both
synchronous) and entries whose `file` is a virtual `bemtvi:doc/<name>.txt` that the
window and picker read through the bridge instead of `btv.fs`. The built-in docs merge
**last**, so a plugin's or a user's own tag wins, the way vim's runtimepath puts
`$VIMRUNTIME` after user dirs.

A bridge to the binary's own memory needs nothing per world: the Lua runs core-side
in a daemon session and inside the edit-host in the browser, and the text is in that
binary either way. Plugin docs on the runtimepath keep using `btv.fs`, which is
already remote-aware.

## Tags

- API: `*btv.buf*` for a namespace, `*btv.buf.lines()*` for a function.
- Options: `*'scrolloff'*` and `*'so'*` (every spelling the reference lists).
- Commands: `*:substitute*` and `*:s*` (the spellings the reference lists).
- Keys: the reference's key index entries where vim has a tag shape for them
  (`*CTRL-]*`, `*gg*`), only if panvimdoc lets us mark them cleanly. Otherwise defer.
- Manual and guide sections: `*bemtvi-<anchor>*`, so they don't take generic topics
  from plugins.

Cross-page links in the markdown become `|tag|` links against the tag map collected
in a first pass. mdBook-only rendering (`escape_angles_outside_code`, the
`<sub>Defined in …</sub>` footers) never reaches the vimdoc path.

## Phases

Each phase ends with `cargo test --workspace`, the example spec sweep, and
`generate.py && mdbook build book` clean.

**Phase 1 — the viewer in the prelude.** Port the modules and their specs; `:help`,
`:h` and `:helptags` become built-in commands (the `excmd.rs` echo arms and the
`ex.rs` deferral go); `btv.help.*` is documented in the prelude so the book picks it
up. Drop `bemtvi-help` from the recommended set (`plugins.lua`), the intro screen's
conditional listing, `recommended-plugins.md`, `first-party-plugins.md`, and the
edit-host's plugin bundle. Fold the plugin's `doc/bemtvi-help.md` into a manual page
on using help. Update the `:help`/`:helptags` entries in `reference/ex-commands.md`.
At the end, `:help` works over plugin docs on the runtimepath, with no built-in docs
yet.

**Phase 2 — the emitter.** `book/gen/vimdoc.py` over `api/`, `guide/`, `manual/` and
`reference/`, writing `crates/bemtvi-lua/runtime/doc/`. Review the output by eye in a
real help window, and assert on the tags and on the absence of mdBook escaping. Add
the CI freshness job (pinned pandoc and panvimdoc, regenerate, `git diff
--exit-code`). Document the regenerate step in `CLAUDE.md` next to the book's.

**Phase 3 — embed and serve.** The `btv._builtin_doc*` bridge, the index's built-in
source, virtual-path reads in the window and picker. Tests: `:help 'scrolloff'`,
`:help :s`, `:help btv.buf.lines()` and a manual section each land on the right line
in a hermetic run with an empty runtimepath, and a runtimepath tag beats a built-in
one. Verify in the daemon (`--connect-daemon`) and the wasm edit-host
(`verify-*.mjs`). Measure the binary and wasm size delta and compress if needed.

**Phase 4 — close-out.** Mark the July plan superseded and update phase 7 of the
manual plan. Add a release-notes entry. Draft the archive README for
`bemtvi/bemtvi-help`. A user whose `btv.plugins` spec still lists `bemtvi-help`
should get one clear notice that help is built in, not a duplicate `:help`
registration fighting the built-in one. Decide how in phase 1 (the user-command arm
currently wins over a built-in), and test it.

## Status (2026-12-04)

Later the same day the `bemtvi-` prefix was dropped from the book's own tags and
files: a chapter is `*moving*` in `moving.txt`, a section its bare anchor, falling back
to `<chapter>-<anchor>` when the anchor repeats or is spelled like another tag. Plugin
docs keep their `bemtvi-<plugin>` tags, so the two can't meet.

All four phases are done. What the implementation settled:

- **panvimdoc's tags.** It tags only H1/H2 headings, as `*<project>-<heading text>*`,
  and has no way to name a tag. `vimdoc.py` lets it do the layout and then replaces each
  heading's tag (in the body and the table of contents, by position) with the scheme
  above. An inline `` `:h x` `` becomes a link in panvimdoc, which is how book links
  could have been written, but it would also turn a usage line like `` `:h [{topic}]` ``
  into one; links go through a private sentinel instead.
- **Specs.** They run under `--test-plugin` from `crates/bemtvi/tests/help/`, with the
  plugin's old manual as the fixture `doc/`. The built-in docs now share the index with
  it, which is how the fixture-only assertions found a stray `*tag*` in a table cell.
- **Size.** The 137 files are 1.9 MB. The wasm edit-host went from 12.8 MB to 14.4 MB
  (3.40 MB to 3.84 MB gzipped). Left uncompressed: servers compress wasm on the wire,
  and decompressing in the binary would add a dependency for no transfer saving.
- **Keys and events.** Their entries are table rows, not headings, so panvimdoc can't
  tag them; `vimdoc.py` finds each row's first line in the rendered table and puts its
  tags on a right-aligned line above it, the way vim's `autocmd.txt` does. Keys get
  bemtvi's notation behind vim's mode prefix (`i_<C-t>`), plus vim's spelling for a
  Ctrl key (`i_CTRL-T`, `CTRL-W_d`). The panels', Helix and modeless tables get none:
  their keys belong to one buffer or layer.

## Verify before implementing

1. Does panvimdoc produce `*'scrolloff'*` / `*:s*` / `*btv.buf.lines()*` from our
   headings, or does the emitter have to write explicit tag markers?
2. Can the `--test-plugin` runner host specs for a built-in feature? The runner is
   hermetic with the example dir as the sole runtimepath entry. The help specs that
   build temp `doc/` dirs should still work. Check which ones assumed the plugin's own
   `doc/` was on the runtimepath.
3. How big is the embedded set, compiled? Is the wasm edit-host's size a concern?
