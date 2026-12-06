# The user manual: every feature in the book

## Why

The book splits what a user can do into two places. "User Guide" holds three
pages (getting started, configuration, recommended plugins), and "Beyond vim —
what bemtvi adds" holds 21 feature guides. Everything bemtvi shares with vim
(motions, operators, registers, folding, `:substitute`, windows, the 96 options,
the ~110 ex-commands) has no documentation at all. The reader is told to know
vim already.

That framing has stopped being accurate. bemtvi diverges from vim in ways a vim
user cannot guess: PCRE is the default regex, macros live on `<F2>`/`<F3>`,
undo steps are word-sized, `:help` is a plugin, the quickfix list opens in a
dock. Splitting features by "vim has it" vs "bemtvi adds it" also puts the
helix-mode guide in a different part of the book from the visual-mode docs it
should sit next to.

The goal is neovim's model: one manual that documents everything the editor
does, organized by topic, with a complete option and command reference. A
feature is documented where a user looks for it. Whether vim also has it is
noted on the page, not encoded in the table of contents.

## Decisions

1. **Drop the "Beyond vim" part and `docs/features.md`.** Each feature guide
   moves into the manual chapter for its topic (helix mode, multi-cursor and
   modeless go to *Editing models*; macros to *Repeating*; fonts to *The GUI*).
   The comparison the index page made survives as one reference page,
   **Differences from vim and neovim**, the counterpart of neovim's
   `vim_diff.txt`. It absorbs `known-approximations.md`.
2. **The manual is authored in the book.** The pages live, committed, under
   `book/src/manual/` and `book/src/reference/`, the way `book/src/guide/`
   already does. The `docs/features/*.md` imports in `generate.py` go away and
   the files are `git mv`ed so history follows them. `docs/` keeps what is for
   contributors: architecture, ADRs, specs, plans, release notes, and the
   plugin-authoring docs the book still imports.
3. **The reference is guarded against drift.** The option and ex-command
   references are hand-written prose, but `generate.py` gets coverage guards
   like the one the API reference has. It reads the names from `OPTIONS` in
   `crates/bemtvi-core/src/options.rs` and `COMMANDS` in
   `crates/bemtvi-core/src/ex_names.rs` (plus the server-handled commands in
   `crates/bemtvi-server/src/excmd.rs`). The build fails when a name has no
   entry, and when an entry names something the code doesn't have. A new
   option cannot ship undocumented, and a removed one cannot linger. Default
   keys have no single table to read, so the key index is hand-written and
   unguarded.
4. **Every claim is checked against the code.** The same rule the examples
   follow applies: grep the ex-command table, the option registry or the
   prelude, or run the command, before the manual says it exists. Where a
   behavior differs from vim, the page says how. It does not copy vim's
   documentation.
5. **The README keeps a short highlights list** linking to the manual pages on
   the site (`bemtvi.github.io/bemtvi`) instead of `docs/features/*.md`.

## Shape of the book

```
Introduction
User Manual
  Getting started · Configuration · Recommended plugins        (existing)
  Modes and editing models   normal/insert/visual/select/replace/cmdline,
                             helix mode, multi-cursor, modeless
  Moving around              motions, text objects (incl. tree-sitter),
                             'displaymotion', marks, jumplist, changelist
  Changing text              operators, insert mode, auto-pairs, smart indent
  Undo and repeat            undo tree, undo steps, `.`, macros
  Registers and clipboard
  Searching and patterns     PCRE vs 'regexsyntax', /, :s, :g, \= expressions
  Folding
  Indentation                options, indent detection, btv.indent.expr
  Files and buffers          :e/:w, encodings, file watching/autoreload,
                             image previews, buffer list
  Windows, tabs and docks    splits, tabs, permanent docks, scrolling,
                             smooth scrolling, 'scrollbind'
  Quickfix and lists         quickfix/location lists, named lists, 'qfdock'
  The picker                 user side; source authoring stays in Plugins
  Completion and snippets    user side of btv.complete and btv.snippet
  Language features          tree-sitter, :TSInstall, LSP, diagnostics
  Terminal
  Git
  The interface              cmdline, messages, statusline, context menu,
                             gutter text, colorschemes
  Clients                    terminal UI, GUI and fonts, browser editor
  Sessions and workspaces    shada, sessions, --workspace
  Remote editing and embedding   edit-host split, daemon, embedding
  Expressions                the second Lua VM and its eleven surfaces
Reference
  Options          (guarded)
  Ex commands      (guarded)
  Default keys     (by mode)
  Autocommand events  (moves here from Plugin Development)
  Differences from vim and neovim
Plugin Development    (unchanged)
btv.* API Reference   (unchanged)
Architecture · Appendix
```

## Phases

Phases 1–6 are done (2026-12-03); phase 7 was carried out by [built-in `:help`](2026-12-04-builtin-help.md) (2026-12-04).

Each phase leaves `generate.py` + `mdbook build` clean, with no broken links.

1. **Restructure, no new prose.** Move the 21 feature guides into the manual
   chapters above (a chapter can start as just the moved guide). Write
   *Differences from vim and neovim* from `docs/features.md` and
   `known-approximations.md`. Rewrite the introduction and the SUMMARY
   template, drop the imports, and fix every link to `docs/features/` (README,
   `architecture.md`, four example `init.lua` files).
2. **Reference with guards.** Add the option and ex-command guards to
   `generate.py`, then write the pages until the build passes: each option's
   type, default, scope (global / window / buffer / global-local / workspace)
   and effect, and each command's spellings, range/bang/argument forms and
   effect. Move the events page.
3. **Core editing chapters.** Modes, moving around, changing text, undo and
   repeat, registers.
4. **Text and layout chapters.** Patterns, folding, indentation, files and
   buffers, windows/tabs/docks.
5. **Tool chapters.** Quickfix, picker, completion, language features,
   terminal, git, the interface.
6. **Platform chapters and the key index.** Clients, sessions, remote and
   embedding, expressions, default keys.
7. **`:help` from the same text.** Carry out
   [the `:help` bootstrap plan](2026-07-25-help-bootstrap-and-book-vimdoc.md)
   over the manual and the reference: a vimdoc emitter in `book/gen`, a
   generated `bemtvi/bemtvi-docs` repo tagged per release, and a `:help` that
   offers to install `bemtvi-help` plus those docs. That plan predates the
   manual. Its tag scheme needs entries for options (`'scrolloff'`) and
   commands (`:substitute`), and its scope list (`guide/`, `features/`)
   becomes `guide/`, `manual/` and `reference/`.

## Settled

- Phase 7 is in scope: `:help` serves the manual.
- Plugin-provided features (git, the tree, the line) keep their docs in each
  plugin's own `doc/`. The manual covers the core engine behind them (the
  *Git* chapter documents `btv.git`) and links to the plugin docs rather than
  duplicating them.
