<!--
  This is the TEMPLATE for the book's table of contents.

  `book/gen/generate.py` renders it into src/SUMMARY.md, replacing the
  {{API_REFERENCE}} marker below with the auto-generated btv.* namespace list.
  Edit THIS file (committed), never src/SUMMARY.md (git-ignored, regenerated).

  Most pages are committed under book/src/ (the manual, the reference, the
  guide). The ones generate.py's IMPORTS lists are copied from docs/*.md
  with their links rewritten, and are git-ignored like this file's output.
  A chapter link with no target, `[Title]()`, is a draft: its overview page
  is still to be written (docs/plans/2026-12-03-user-manual.md).
-->

# Summary

[Introduction](introduction.md)

# User Manual

- [Getting started](guide/getting-started.md)
- [Configuration](guide/configuration.md)
- [Recommended plugins](guide/recommended-plugins.md)
- [Getting help](manual/help.md)
- [Modes and editing models](manual/modes.md)
  - [Visual and Select mode](manual/visual.md)
  - [Helix mode (selection-first)](manual/helix-mode.md)
  - [Multi-cursor mode](manual/multicursor.md)
  - [Modeless editing](manual/modeless.md)
- [Moving around](manual/moving.md)
  - [Text objects](manual/text-objects.md)
  - [Marks and jumps](manual/marks.md)
- [Changing text](manual/changing.md)
  - [Insert mode](manual/insert.md)
- [Undo and repeat](manual/undo-repeat.md)
  - [Undo steps](manual/undo.md)
  - [Keyboard macros](manual/macros.md)
- [Registers and the clipboard](manual/registers.md)
- [Searching and patterns](manual/patterns.md)
- [Folding](manual/folding.md)
- [Indentation](manual/indentation.md)
  - [Indent detection](manual/indent-detection.md)
- [Files and buffers](manual/files.md)
  - [Image previews](manual/image-previews.md)
- [Windows, tabs and docks](manual/windows.md)
  - [Permanent docks](manual/docks.md)
  - [Smooth scrolling](manual/smooth-scrolling.md)
- [Quickfix and location lists](manual/lists.md)
  - [Quickfix & named-list dock tabs](manual/quickfix-dock-lists.md)
- [The picker](manual/picker.md)
- [Completion and snippets](manual/completion.md)
- [Language features](manual/language.md)
  - [Installing treesitter grammars](manual/treesitter-install.md)
- [The terminal](manual/terminal.md)
- [Git](manual/git.md)
- [The interface](manual/interface.md)
  - [The context menu](manual/context-menu.md)
- [Clients](manual/clients.md)
  - [Fonts](manual/fonts.md)
  - [Browser editor](manual/browser-editor.md)
- [Sessions and workspaces](manual/sessions.md)
  - [Workspaces](manual/workspaces.md)
- [Remote editing and embedding](manual/remote.md)
  - [The edit-host split](manual/edit-host-split.md)
  - [Embedding bemtvi in an app](manual/embedding.md)
- [Expressions](manual/expressions.md)

# Reference

- [Options](reference/options.md)
- [Ex commands](reference/ex-commands.md)
- [Default keys](reference/keys.md)
- [Autocommand events](reference/autocmd-events.md)
- [Differences from vim and neovim](reference/differences.md)

# Plugin Development

- [Overview](plugins/overview.md)
- [First-party plugins](plugins/first-party.md)
- [The btv.* model](plugins/btv-model.md)
- [Writing plugins](plugins/authoring.md)
- [Async & promises](plugins/async.md)
- [Testing plugins](plugins/testing.md)
- [UI primitives](plugins/ui-primitives.md)
- [Gutter text](plugins/gutter-text.md)

# btv.* API Reference

- [Overview](api/index.md)
{{API_REFERENCE}}

# Architecture

- [Design & internals](architecture/overview.md)

# Appendix

- [Verifying downloads](appendix/verifying-downloads.md)
