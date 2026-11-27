# A side-by-side diff while editing: `:GitDiffSplit`

Status: phase 1 done (2026-11-27)

## Goal

Split the current window: the buffer stays on the left, editable as always, and the right pane
shows the file at the diff base (`git.base`, `git.merge_base`), read-only and lined up row
for row with it, like vimdiff or VSCode's diff editor. It follows the edits as you type.

```
 your buffer (editable)   │ HEAD (read-only)
 1  fn main() {           │ 1  fn main() {
~2      run(safe);        │-2      run(fast);
+3      log();            │    ╌╌╌╌╌╌╌╌╌╌╌╌
 4  }                     │ 3  }
```

## Design

- **Lines.** The same model as `:GitDiff`: `btv.git.diff_file` on the buffer (`buf`, so the
  unsaved text is what's compared), the base text from `btv.git.show` (with `merge_base`), and
  `diff.model.build` + `side_by_side` with every line shown. The old pane is the right view; the
  new pane is the buffer.
- **Alignment.** Where the buffer has lines the base doesn't, the right view gets filler rows
  (real rows in the read-only view). Where the base has lines the buffer doesn't, the buffer
  gets `virt_lines` fillers (extmarks: the buffer's text is never touched), above the line that
  follows them, or below the last line at the end of the file. Both are drawn with `╌`.
- **Colours.** The buffer keeps its change marks (`+` / `~` / `-` and their tints). The right
  view tints the base's removed and changed lines red, signs them `-`, numbers them in the
  gutter, marks the changed characters, and colours the base by its grammar (copied from
  `btv.treesitter.highlight`), as `:GitDiff` does. The buffer's paired lines get their
  changed characters marked too.
- **Panes.** `:vsplit` puts the new window on the left, so the left one keeps the buffer and
  the focus, and the original (right) window is retargeted to the view (`view:place_in`).
- **Sync.** By the line, not the row number: the left topline (a buffer line) maps to the
  view row showing it, and the view's topline maps back to the first buffer line at or after
  it; the same for the cursor. The echo of a scroll set here is dropped, as in `sync.lua`.
  While the split is up, both windows have `nowrap` and `noscrollanim` (a wrapped or sliding
  line would undo the alignment), and the left one gets its own back afterwards.
- **Following.** Edits (debounced), writes and a change of the base options refresh both
  sides. The split closes with `:GitDiffSplit` again, `q` in the right pane, closing either
  window, or another buffer in the left one; closing leaves the buffer exactly as it was.

## Phases

1. `:GitDiffSplit` with alignment, colours, sync and following; specs.
   Done. Two core gaps closed on the way: a view can mount right of / below the current
   window (`view:mount{ split = "right" }`; `view:place_in` would have deleted the buffer
   the window showed), and the extmark mirror carries `virt_lines` / `virt_lines_above`
   (a details read after the tick lost them). The core draws a top line's `virt_lines`
   above it, so the base starts at the first row of that line's filler run, and a base
   scrolled into a run moves past it (down) or to its start (up).
2. Docs (`doc/bemtvi-git.md`, README), the example step and its spec.
