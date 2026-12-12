# Fonts

`'guifont'` is a list of fonts. For every character, the GUI and the browser use the
first font in the list that has it, the way wezterm's `font_with_fallback` does. So
a coding font can come first, a Nerd Font symbols font next for icons, then a CJK
font and an emoji font, and each character comes from the right one. The order is
yours for every script: a CJK font you list beats the one the system would pick.

```lua
btv.ui.font({
  { "JetBrains Mono", features = { "+zero", "-calt" } },
  { "Symbols Nerd Font Mono", scale = 0.9 },
  "Noto Sans CJK JP",
  "Noto Color Emoji",
}, { size = 14 })
```

That writes the option, which you can also set directly:

```vim
:set guifont=JetBrains\ Mono[features=+zero\ -calt],Symbols\ Nerd\ Font\ Mono[scale=0.9]:h14
```

The `--font` flag and `BEMTVI_GUI_FONT` take the same syntax, for a GUI started
without a config. `'guifont'` wins over them once a config sets it.

## Each font's options

Options go in brackets after a font's name, separated by `;`:

| Option | Value | Does |
| --- | --- | --- |
| `weight` | 1–1000, or `thin`, `extralight`, `light`, `normal`, `medium`, `semibold`, `bold`, `extrabold`, `black` | The weight of its regular text. Bold text uses the font's bold. |
| `scale` | a factor in (0, 4] | Draws its glyphs that much bigger or smaller. A glyph that no longer fits its cell is shrunk to fit unless `'guiglyphoverflow'` lets it spill into the next cell. |
| `features` | space-separated `+tag`, `-tag`, `tag` or `tag=N` | OpenType features: `+ss01` turns a stylistic set on, `-calt` turns contextual alternates (most ligatures) off, `cv01=2` picks an alternate. |

After the list, `:h<size>` sets the size. Other `:` flags (`:b`, `:i`, `:w…`, `:#e-…`)
are accepted and ignored, as in Neovide.

A font draws only the weights it has, so text never leaves it for lack of one. A
font with no bold face draws bold text at its nearest weight, not in another font and
not with a synthesized bold. The same goes for a `weight` it has no face for.

## When something is wrong

A malformed value is refused, whichever way you set it (`:set`, `btv.o`,
`btv.ui.font`), and the font you had stays:

```
E474: Invalid argument: guifont: unknown option wieght on JetBrains Mono
```

A font that isn't installed is skipped and named on the message line:
`guifont: not installed: Fira Kode`. If it was the first in the list, the system
monospace takes its place, so plain text never comes from an icon or emoji font
further down.

## Installing a font

The GUI remembers the installed fonts between starts (in the cache directory, as
`fonts.msgpack`), so it doesn't read every font file before it can draw. After the
window opens it checks that list against the fonts installed now, off to the side:
a font installed or removed since appears or goes a moment later, without a
restart. A font named in `--font` or `BEMTVI_GUI_FONT` that the list doesn't have
is looked for before the window draws, and `guifont: not installed` waits for the
check, so it never names a font you just installed. Deleting the file is safe:
the next start rebuilds it.

## In the browser

The browser takes the list, the size and each font's weight and scale. It can't set
OpenType features per font, so the first font's features apply to all the text,
which is where they're almost always wanted. Features on a later font are reported
on the message line as not applied in the browser.

## With no font set

The GUI uses the platform's monospace, the first of these that's installed: Menlo
then Monaco on macOS; Cascadia Mono, Consolas then Courier New on Windows; Noto Sans
Mono, DejaVu Sans Mono then Liberation Mono elsewhere. If none is, it takes any
installed monospaced font with an upright face.

Symbols Nerd Font Mono comes after it, if installed, so icons work without a config.
The same happens when the first font in your list isn't installed, with your other
fonts ahead of it. A list whose first font is installed is used exactly as written.

## Limits

- The terminal client draws with the terminal's own fonts and ignores the option.
- No fonts are bundled: the list uses what's installed.
