//! Editor options (`:set ...`), the rust-native analogue of neovim's
//! `option.c`. Kept deliberately small for now — only the options bemtvi
//! actually honors live here, and they grow alongside the features that read
//! them.

use crate::encoding::Encoding;

/// The largest `'scrollback'` (neovim's `SB_MAX`).
pub const SCROLLBACK_MAX: usize = 1_000_000;

/// Global editor options that affect editing and search. Window-local rendering
/// options (the number gutter) live on [`WindowOptions`]; per-buffer ones on
/// [`BufferOptions`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Ignore case when searching (`/`, `?`, `n`, `N`).
    pub ignorecase: bool,
    /// Override [`Options::ignorecase`] for a pattern that contains an uppercase
    /// character, making such a search case-sensitive. Only consulted when
    /// `ignorecase` is on (vim's `smartcase`).
    pub smartcase: bool,
    /// Wrap searches around the ends of the buffer (vim's `wrapscan`). When off,
    /// a forward search past the last match fails with `E385` rather than
    /// continuing from the top (and `E384` for backward).
    pub wrapscan: bool,
    /// Highlight all matches of the last search pattern.
    pub hlsearch: bool,
    /// Preview the match incrementally while typing the search.
    pub incsearch: bool,
    /// When to draw the tabline: `0` never, `1` only with more than one tab
    /// (vim's default), `2` always. Gates both the projected `Vec<TabView>` and
    /// the top-row reservation in [`crate::Editor`]'s relayout.
    pub showtabline: u8,
    /// When to draw window status lines: `0` never, `1` only with two or more
    /// windows, `2` always (vim's default), `3` a single **global** status line
    /// at the bottom (shared by every window, shown for the current one). Modes
    /// `0/1/2` toggle the per-window status row; `3` additionally docks one global
    /// row in [`crate::Editor`]'s relayout, like the tabline at the top.
    pub laststatus: u8,
    /// Screen rows the command line keeps when idle: `1` (vim's default) reserves
    /// the bottom row for it; `0` gives that row to the windows and draws the
    /// command line over the bottom row only while it is in use (a `:` / `/` / `?`
    /// line, a prompt, a message). See [`crate::Editor::cmdline_row`].
    pub cmdheight: u8,
    /// Maximum width in columns of the cursor-anchored popup menu — the completion
    /// popup and `btv.ui.select` — or `0` for no maximum. The box is otherwise sized
    /// to its **widest** row, so a single outlier candidate (a generated identifier,
    /// a word scanned out of a minified line) stretches it across the whole window
    /// and every other row is read against a box built for the one it isn't. Capped,
    /// the outlier elides with a trailing `…` and the menu stays a menu.
    ///
    /// The cap covers the whole box — label, the gap, and the aligned kind column —
    /// as neovim's `'pummaxwidth'` does; it is a *maximum*, so a popup whose rows are
    /// all short is unaffected. Unlike neovim it defaults non-zero: unbounded is the
    /// behavior that reads as broken the first time a server offers a 200-column label.
    pub pummaxwidth: usize,
    /// How many changed lines one command must exceed before it reports itself on
    /// the message line (`'report'`; default `2`, as in vim). A `dd` is quiet, a
    /// `5dd` says `5 fewer lines`; a paste says `N more lines` and a yank
    /// `N lines yanked`. `0` reports every change. See
    /// [`crate::Editor::report_line_delta`].
    pub report: usize,
    /// Whether the partly-typed command shows in the last line's right corner
    /// (`'showcmd'`; default `true`, as in vim) — the `2`, the `d`, the `"a3d` you
    /// have typed but not completed, and, while a selection is up, its size. Read
    /// by [`crate::Editor::showcmd`], which the [`crate::View`] carries to the
    /// client.
    pub showcmd: bool,
    /// The `'statusline'` format string (neovim's `%`-format mini-language).
    /// Empty means the built-in default look; a non-empty value is parsed and
    /// rendered by the statusline engine. Global-only for now (no per-window
    /// override).
    pub statusline: String,
    /// The `'tabline'` format string (the same `%`-format mini-language the
    /// statusline uses, plus the `%T`/`%X` tab click-region items). Empty means
    /// the built-in tab cells (`Vec<TabView>`); a non-empty value is parsed and
    /// rendered by the same engine into a single styled row. The mouse options
    /// (`mouse`/`mousemodel`/`mousescroll`/`mousetime`) follow this block. A whole-line
    /// `%!v:lua.…()` is the usual form. Global by nature (there is one tabline).
    pub tabline: String,
    /// The `'guifont'` value (`"Fira Code,Symbols Nerd Font:h14"`, a fallback list in
    /// neovim/Neovide syntax, with per-font options in brackets — see
    /// [`crate::guifont`]). The core draws no fonts, but it owns the syntax: a value is
    /// checked on the way in and relayed parsed to the clients that draw. Empty means
    /// the client's own default font.
    pub guifont: String,
    /// The `'guiglyphoverflow'` mode: when a *square* one-cell glyph (a Nerd Font icon)
    /// may be drawn at its natural size, overflowing into the cell to its right, instead
    /// of being shrunk to fit the one cell the editor reserved for it. One of `"never"`,
    /// `"always"`, `"when-followed-by-space"` (wezterm's
    /// `allow_square_glyphs_to_overflow_width`, same three modes). Like `'guifont'` the
    /// core doesn't use it — pixels are the client's concern — it stores it so
    /// `:set`/`btv.o` accept it and relays it to whichever client renders glyphs (the
    /// GUI and the web client both honor it; the TUI can't — the terminal draws the
    /// glyphs). Empty (the default) means the client's own setting, i.e. its
    /// `--glyph-overflow` flag.
    pub guiglyphoverflow: String,
    /// The `'guimaximize'` mode: whether the native GUI's window opens maximized. One
    /// of `"remember"` (the default: as it was when the GUI last closed), `"always"`
    /// or `"never"`. Like `'guifont'` the core doesn't use it — it relays it to the
    /// native GUI, which owns the window. The window opens before a config runs, so
    /// the GUI saves the resolved state when it closes and opens by that next time;
    /// changing it to `always`/`never` also maximizes or restores the window then.
    pub guimaximize: String,
    /// The `'guiposition'` mode: where the native GUI's window opens. `"remember"`
    /// (the default: where it was when the GUI last closed) or `"centered"` (centred
    /// on its screen). Relayed like `'guimaximize'`; `centered` also centres the
    /// window as it changes to it. Where the platform places windows itself (GTK, Wayland),
    /// the GUI says so instead.
    pub guiposition: String,
    /// The `'guisize'` mode: how large the native GUI's window opens. `"remember"`
    /// (the default: as it was when the GUI last closed) or `"{W}%x{H}%"`, that
    /// share of its screen's work area (`"60%x70%"`). Relayed like `'guimaximize'`;
    /// changing it to a share also resizes the window then.
    pub guisize: String,
    /// The `'guiopacity'` percentage (`0`–`100`): how opaque a GUI paints the `Normal`
    /// background. Below `100` the window's backdrop shows through — the window's Mica
    /// on Windows, behind-window vibrancy on macOS — while explicit backgrounds (selections, status lines,
    /// floats, a dock's own `Normal`) and the text stay opaque. Like `'guifont'` the
    /// core doesn't use it — it relays it to the native GUI, the client that has a
    /// backdrop to show (the TUI and the browser have none). Default `100`.
    pub guiopacity: u8,
    /// The `'guihlopacity'` percentage (`0`–`100`): the `'guiopacity'` of every
    /// *other* background — selections, search matches, the cursor line, line tints,
    /// syntax-group and status-line backgrounds, a dock's own `Normal`, and floats and
    /// popups. A float clears what's under it first, so below `100` only the backdrop
    /// and the float's own (thinned) background are behind its text. Relayed to the
    /// native GUI like `'guiopacity'`. Default `100`.
    pub guihlopacity: u8,
    /// Whether the platform's input method (a Japanese, Chinese or Korean IME) is
    /// kept off (`'imdisable'`, vim's option; default `false`). Like `'guifont'` the
    /// core doesn't use it — it relays it to a GUI client, which turns its input
    /// method off while it's set. Off by default, so input methods compose in every
    /// mode; a config turns them off from a keymap (`:set imdisable!`) or per mode
    /// from a `ModeChanged` autocmd. The TUI can't — the terminal owns the IME.
    pub imdisable: bool,
    /// Which modes mouse input is acted on (`'mouse'`): a set of mode chars —
    /// `n`ormal, `v`isual, `i`nsert, `c`mdline, `a`ll, plus `r`/`h` (unused yet).
    /// A gesture is honored only if the current mode's char (or `a`) is present;
    /// otherwise it is a silent no-op (vim-faithful). Default `"nvi"` — note
    /// **not** `"a"`, so cmdline-mode mouse is off out of the box.
    pub mouse: String,
    /// Right-click semantics (`'mousemodel'`): `popup`/`popup_setpos` ask for the
    /// context menu by firing `MenuPopup` (the selection-extend gesture is then
    /// `<S-LeftMouse>`), `extend` makes the right button extend the selection.
    /// Default `"popup_setpos"`.
    pub mousemodel: String,
    /// Wheel step (`'mousescroll'`): `"ver:{lines},hor:{cols}"`, a `0` count
    /// disabling that direction. Default `"ver:3,hor:6"`.
    pub mousescroll: String,
    /// Max milliseconds between two presses for the second to count as a
    /// multi-click (`'mousetime'`). Default `500`.
    pub mousetime: usize,
    /// Wait for a mapped key sequence to complete (`'timeout'`). On (vim's
    /// default), an ambiguous mapped prefix — one that is a live prefix of a
    /// longer mapping — is resolved after [`Options::timeoutlen`] of no further
    /// input (the client's idle flush). Off (`:set notimeout`), such a prefix is
    /// held **forever** until the next key disambiguates it — the behavior that
    /// makes a which-key popup stay up indefinitely while you decide. Read by the
    /// idle-flush path: [`crate::editor`]'s server gates the flush on it, and every
    /// client skips arming its idle timer when it is off.
    pub timeout: bool,
    /// How long (ms) to wait for a mapped sequence to complete before the idle
    /// flush resolves it (`'timeoutlen'`; default `1000`). Only consulted when
    /// [`Options::timeout`] is on. `0` flushes as soon as input pauses. The value
    /// is relayed to the client, which runs the actual wall-clock timer.
    pub timeoutlen: usize,
    /// Which regex dialect `/` search and `:substitute` speak (bemtvi's
    /// `'regexsyntax'`, not a standard vim option): `"pcre"` (the default) for
    /// canonical/PCRE regular expressions, or `"vim"` for vim's "magic" dialect
    /// matched by the embedded vim regexp engine. Read by
    /// [`crate::Editor::search_engine`]; the only accepted values are `"pcre"`
    /// and `"vim"` (validated in `apply_set_str`).
    pub regexsyntax: String,
    /// The ordered list of encodings to try when reading a file (`'fileencodings'`),
    /// a comma-separated string in vim's spelling. The special first entry
    /// `"ucs-bom"` means "sniff a byte-order mark"; the rest are encoding labels
    /// tried in order, with a never-failing fallback (`latin1`) last. The detected
    /// encoding becomes the buffer's [`BufferOptions::fileencoding`]. Default
    /// `"ucs-bom,utf-8,latin1"`.
    pub fileencodings: String,
    /// Let an opened file's own indentation decide that buffer's `'expandtab'` and
    /// `'shiftwidth'` (bemtvi's `'indentdetect'`, not a standard vim option — it is
    /// vim-sleuth's behavior, built in). **On by default.** Every read seam runs
    /// [`crate::indent::detect`] over the text that just landed: a file indented with
    /// tabs gets `'noexpandtab'` and a `'shiftwidth'` of `0` (follow `'tabstop'`, since
    /// one tab is one level), a file indented with spaces gets `'expandtab'` and the
    /// step its own lines show. A file that gives no evidence — empty, unindented,
    /// or evenly split — leaves the configured style exactly as it was, and so does
    /// `:set noindentdetect`. The detection is per buffer and runs before
    /// `BufReadPost`, so an `.editorconfig` (or any autocmd) still has the last word.
    pub indentdetect: bool,
    /// Re-read a file from disk when it changed outside bemtvi and the buffer has
    /// no unsaved edits (`'autoread'`). On (neovim's default), `:checktime`
    /// silently reloads such a buffer; off, it warns (W11) and leaves the buffer
    /// for the user to `:edit!`. A *modified* buffer is never autoreloaded — that
    /// is the W12 conflict — regardless of this flag.
    pub autoread: bool,
    /// Open an image file (`.png`, `.jpg`, …) as a rendered **preview** rather than
    /// as its raw bytes (bemtvi's `'imagepreview'`, not a standard vim option). Off
    /// by default. When on, [`crate::editor::is_image_path`] files load through
    /// [`crate::Buffer::from_image_file`] — an inert, empty buffer bound to the path
    /// whose bytes are never read as text — and the window projects an
    /// [`crate::view::ImageView`] the client renders as a picture. When off, an
    /// image file opens as ordinary (binary) text, exactly as before.
    pub imagepreview: bool,
    /// Edit the way a GUI editor does (bemtvi's `'modeless'`, not a standard vim
    /// option): typing inserts, there is no Normal mode to fall into, and `<Esc>`
    /// stays in Insert. A modifiable buffer rests in Insert; a read-only one (a
    /// view, the quickfix list, help) keeps resting in Normal, where its keys are.
    /// Off by default, and refused while a terminal client is attached: it is a GUI
    /// and web model. See [`crate::Editor::settle_modeless`].
    pub modeless: bool,
    /// The interface `btv.http.mount` binds its listener on (bemtvi's `'httphost'`, not
    /// a standard vim option). `"127.0.0.1"` (the default) is **loopback only** — the
    /// mounts a plugin serves are reachable from this machine and nowhere else.
    ///
    /// Setting `"0.0.0.0"` exposes every mounted plugin to the LAN. A mount's handler
    /// is arbitrary Lua running with the editor's full authority, so that is a real
    /// capability to hand out (the reasoning [`crate`]'s daemon transport spells out:
    /// an unauthenticated listener over arbitrary code is remote code execution by
    /// design). It is a *user* option precisely so that decision is the human's and
    /// not something a plugin can take on their behalf by loading.
    ///
    /// Read when the listener binds — the first [`btv.http.mount`]. Writing it while
    /// mounts are live rebinds them onto the new address.
    ///
    /// [`btv.http.mount`]: https://docs.rs/bemtvi-lua
    pub httphost: String,
    /// The port `btv.http.mount` binds its listener on (bemtvi's `'httpport'`, not a
    /// standard vim option). `0` (the default) picks a free ephemeral port, so two
    /// bemtvi instances never collide; set it for a stable, bookmarkable URL.
    ///
    /// Read when the listener binds — the first `btv.http.mount`. Until a plugin
    /// mounts, this is inert: setting it opens nothing.
    pub httpport: u16,
    /// Animate viewport scrolls (`<C-d>`/`<C-u>`/`<C-f>`/`<C-b>`, the wheel, and
    /// off-screen jumps) as a slide instead of a teleport (bemtvi's `'scrollanim'`,
    /// not a standard vim option — neoscroll.nvim's behavior built in). On by
    /// default. When off, [`crate::Editor::finalize_scroll_gesture`] emits no
    /// `scroll` descriptor, so every client snaps straight to the destination.
    pub scrollanim: bool,
    /// The longest a scroll animation may last, in milliseconds (bemtvi's
    /// `'scrollanimduration'`). The per-scroll duration scales with the travel
    /// distance and is clamped to this ceiling; `0` disables animation entirely
    /// (equivalent to `noscrollanim`). Default `160`.
    pub scrollanimduration: usize,
    /// The maximum number of scrolled-off lines a `:terminal` keeps in scrollback
    /// (neovim's `'scrollback'`; default `10000`, at most [`SCROLLBACK_MAX`]). `0` keeps
    /// none. Read when a terminal opens; changing it affects terminals opened afterward.
    pub scrollback: usize,
    /// The maximum number of entries kept in each history ring — the `:` ex history,
    /// the `/` search history, and each `btv.ui.input` namespace ring (neovim's
    /// `'history'`; default `10000`). `0` disables history (nothing recalled). The
    /// newest entries are kept; a value above the store's persistence ceiling (10000)
    /// is held in memory but only the newest 10000 survive a restart.
    pub history: usize,
    /// Where command-line / search history persists across sessions (bemtvi's
    /// `'persisthistory'`; default `"workspace,global"`). A comma list of `workspace`
    /// (the per-namespace store) and/or `global` (the shared store), or the lone token
    /// `none` to persist no history. The server reads it to route the shada flush/load.
    pub persisthistory: String,
    /// Whether the colorscheme should use its light or dark palette (vim's
    /// `'background'`; `"light"` or `"dark"`, default `"dark"`). The core draws nothing
    /// from it: colorschemes read it, and changing it reloads the loaded scheme (see
    /// [`crate::Editor::take_background_change`]).
    pub background: String,
    /// The scanf-style `'errorformat'` used to parse `:make`/`:grep`/`:cbuffer`
    /// output into quickfix entries (see [`crate::editor::quickfix`]). A
    /// comma-separated list of format parts; default [`DFLT_EFM`]. Global-only for
    /// now (vim's per-buffer `'errorformat'` lands with `:lmake`/buffer compilers).
    pub errorformat: String,
    /// How a jump (a quickfix `<CR>`/`:cc`/`:cnext`, an LSP go-to, a picker / mark
    /// jump) chooses the window to land in (`'switchbuf'`): a comma list of
    /// `useopen` (reuse a window in the *current* tab already on the target buffer),
    /// `usetab` (reuse such a window in *any* tab, switching to it), `split`,
    /// `vsplit`. bemtvi defaults to `usetab` (vim's default is empty, reusing the
    /// current window). Honored by [`Editor::jump_to`](crate::editor) and
    /// [`crate::editor::quickfix`].
    pub switchbuf: String,
    /// The program `:make` runs (`'makeprg'`; default `make`). A `$*` in the value
    /// is replaced by `:make`'s arguments (else they are appended). Run through the
    /// shell, its combined output parsed against [`Options::errorformat`].
    pub makeprg: String,
    /// The program `:grep` runs (`'grepprg'`; default `grep -n $* /dev/null`). `$*`
    /// is replaced by `:grep`'s arguments. Output is parsed against
    /// [`Options::grepformat`].
    pub grepprg: String,
    /// The scanf-style format parsing `:grep` output into quickfix entries
    /// (`'grepformat'`; default [`DFLT_GREPFORMAT`]). Same grammar as
    /// [`Options::errorformat`].
    pub grepformat: String,
    /// Where the **quickfix** and **named** list displays open (`'qfdock'`;
    /// bemtvi-native, default `true`). When set, `:copen` and a named-list show host
    /// the `filetype=qf` display as a tab in the **bottom dock**, entries jumping into
    /// the main editing layer — the bemtvi way, where several lists sit side by side as
    /// dock tabs. When unset, they open the classic way: a bottom **split** of the
    /// current window. A window-scoped **location list** (`:lopen`) is *not* governed
    /// by this — it always keeps vim's behavior (a bottom split owned by its window).
    /// Honored by [`crate::editor::quickfix`].
    pub qfdock: bool,
    /// Whether `:bdelete` of a tab's *last* buffer closes the tab page (`'bdclosetab'`;
    /// bemtvi-native, default `true`). When set, deleting the only buffer a tab shows —
    /// with other tabs open — closes that tab rather than loading a sibling buffer into
    /// its window (vim's behavior). This holds for every tab the deleted buffer was
    /// the only one of, not just the focused one — which is what lets `:%bd` collapse
    /// a tab-per-buffer session down to the tabs whose buffers survived. A tab whose
    /// windows still show *other* buffers is never closed, and a layer always keeps
    /// its last tab. With it unset, `:bd` behaves the classic way. Honored by
    /// [`crate::editor::buffers`].
    pub bdclosetab: bool,
    /// Whether a saved session stores split sizes as proportional PERCENTAGES rather
    /// than absolute cells (`'relativesplits'`; bemtvi-native, default `true`). A
    /// 30/70 vsplit then restores 30/70 at any terminal width. Read at session
    /// capture by [`crate::editor::persist`] — a property of the native session
    /// persistence, not any one plugin (any wrapper that opts into capture via
    /// `btv.shada.save_layout` honors it).
    pub relative_splits: bool,
    /// Whether a saved session stores a dock's size as a PERCENTAGE of the screen
    /// rather than absolute cells (`'relativedocks'`; bemtvi-native, default
    /// `false`, so docks keep their cell size across terminal resizes). Read at
    /// session capture by [`crate::editor::persist`]; the native counterpart of
    /// [`Options::relative_splits`] for edge docks.
    pub relative_docks: bool,
    /// Whether opening or closing a window automatically re-equalizes every window
    /// to even sizes (`'equalalways'`; default `true`, as in vim). With it on, a
    /// `:split` / `:vsplit` and a window close both run the same leaf-count-weighted
    /// pass `<C-w>=` uses, so the layout stays balanced. Unset it to keep the
    /// classic carve-from-one-neighbor sizing and only rebalance on an explicit
    /// `<C-w>=`. Honored by [`crate::editor::windows`].
    pub equalalways: bool,
    /// Whether a saved workspace session persists **unnamed** (`[No Name]`) buffers —
    /// the ordinary, pathless buffers you typed into but never wrote to a file —
    /// together with their contents, restoring them on the next launch
    /// (`'workspacepersistunnamed'`; bemtvi-native, default `true`). Only *modified*
    /// unnamed buffers are saved; a pristine startup `[No Name]` is not. Read at session
    /// capture by [`crate::editor::persist`]. Plugin-owned surfaces (terminals, file
    /// trees, `btv.view` widgets) are non-ordinary buffers and are never captured this way.
    pub workspace_persist_unnamed: bool,
}

/// A scalar value for one **global** option, the value type the per-workspace option
/// overlay ([`WorkspaceOptions`]) stores. Mirrors the three option kinds; the variant
/// must match the option's [`OptKind`] (`set_workspace_option` validates this), so the
/// overlay can be re-applied onto [`Options`] verbatim via [`Options::set_scalar`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum OptionScalar {
    Bool(bool),
    Num(i64),
    Str(String),
}

/// The integer a string written to a numeric option from Lua stands for, or `None` when
/// it spells none or `name` isn't a numeric option. A config ported from neovim writes some numeric options as strings —
/// `'foldcolumn'` is a string option there, taking `"auto"` / `"auto:N"` as well as a
/// digit — so the bridge coerces rather than refusing: an integer string is its value,
/// and for `foldcolumn` `"auto:N"` is `N` columns and `"auto"` is `1` (bemtvi's fold
/// column is a fixed width, so neovim's "up to N" becomes N).
pub fn coerce_num_option_str(name: &str, value: &str) -> Option<i64> {
    if !matches!(canonical(name), Some((_, OptKind::Num))) {
        return None;
    }
    let v = value.trim();
    if let Ok(n) = v.parse::<i64>() {
        return Some(n);
    }
    if name == "foldcolumn" {
        if v == "auto" {
            return Some(1);
        }
        return v.strip_prefix("auto:")?.parse::<i64>().ok();
    }
    None
}

/// The per-workspace **option overlay**: a sparse map of canonical global-option name →
/// the workspace's overriding value. It sits *above* the process-global values
/// ([`crate::Editor`]'s `global_base`): the effective [`Options`] every read sees is
/// `global_base` with this overlay applied on top, so a workspace value wins over the
/// global one. Empty outside a `--workspace` session (or before any `btv.wso` write).
/// Persisted in the workspace shada (a `BTreeMap` so the serialized order is stable).
pub type WorkspaceOptions = std::collections::BTreeMap<String, OptionScalar>;

impl Options {
    /// Write one **global** option from a [`OptionScalar`], the single name→field map
    /// shared by the global setters ([`crate::Editor::set_global_option_bool`] et al.)
    /// and the workspace-overlay re-apply ([`crate::Editor`]'s `recompute_effective_options`).
    /// Returns whether `name` is a wired global option *of the scalar's kind* — a
    /// mismatched kind (e.g. a `Str` for `ignorecase`) writes nothing and returns `false`,
    /// so the string setter keeps its "was this a wired string global" result. No
    /// validation (range/enum) happens here; callers validate before writing.
    pub fn set_scalar(&mut self, name: &str, value: &OptionScalar) -> bool {
        use OptionScalar::{Bool, Num, Str};
        match (name, value) {
            ("ignorecase", Bool(b)) => self.ignorecase = *b,
            ("smartcase", Bool(b)) => self.smartcase = *b,
            ("wrapscan", Bool(b)) => self.wrapscan = *b,
            ("hlsearch", Bool(b)) => self.hlsearch = *b,
            ("incsearch", Bool(b)) => self.incsearch = *b,
            ("autoread", Bool(b)) => self.autoread = *b,
            ("indentdetect", Bool(b)) => self.indentdetect = *b,
            ("imagepreview", Bool(b)) => self.imagepreview = *b,
            ("modeless", Bool(b)) => self.modeless = *b,
            ("timeout", Bool(b)) => self.timeout = *b,
            ("scrollanim", Bool(b)) => self.scrollanim = *b,
            ("qfdock", Bool(b)) => self.qfdock = *b,
            ("bdclosetab", Bool(b)) => self.bdclosetab = *b,
            ("relativesplits", Bool(b)) => self.relative_splits = *b,
            ("relativedocks", Bool(b)) => self.relative_docks = *b,
            ("equalalways", Bool(b)) => self.equalalways = *b,
            ("imdisable", Bool(b)) => self.imdisable = *b,
            ("showcmd", Bool(b)) => self.showcmd = *b,
            ("workspacepersistunnamed", Bool(b)) => self.workspace_persist_unnamed = *b,
            // Clamped rather than wrapped as a last line of defense — an out-of-range
            // value is rejected loud (E487/E474) by `Editor::set_global_option_num`
            // before it reaches here, so this only guards a direct `set_scalar` caller
            // (the `btv.wso` overlay, which validates kind but not range, and a shada
            // restore of a hand-edited file) from a `as u8`/`as usize`/`as u16` wrap:
            // `-1 as usize` on the 64-bit usize slots is 2^64-1, `laststatus` 255 is
            // not a mode, and `httpport` 33903 is not the intended port.
            ("showtabline", Num(n)) => self.showtabline = (*n).clamp(0, 2) as u8,
            ("laststatus", Num(n)) => self.laststatus = (*n).clamp(0, 3) as u8,
            ("cmdheight", Num(n)) => self.cmdheight = (*n).clamp(0, 1) as u8,
            ("pummaxwidth", Num(n)) => self.pummaxwidth = (*n).clamp(0, i64::MAX) as usize,
            ("report", Num(n)) => self.report = (*n).clamp(0, i64::MAX) as usize,
            ("mousetime", Num(n)) => self.mousetime = (*n).clamp(0, i64::MAX) as usize,
            ("timeoutlen", Num(n)) => self.timeoutlen = (*n).clamp(0, i64::MAX) as usize,
            ("scrollanimduration", Num(n)) => {
                self.scrollanimduration = (*n).clamp(0, i64::MAX) as usize
            }
            ("scrollback", Num(n)) => {
                self.scrollback = (*n).clamp(0, SCROLLBACK_MAX as i64) as usize
            }
            ("httpport", Num(n)) => self.httpport = (*n).clamp(0, u16::MAX as i64) as u16,
            ("guiopacity", Num(n)) => self.guiopacity = (*n).clamp(0, 100) as u8,
            ("guihlopacity", Num(n)) => self.guihlopacity = (*n).clamp(0, 100) as u8,
            ("history", Num(n)) => self.history = (*n).clamp(0, i64::MAX) as usize,
            ("persisthistory", Str(s)) => self.persisthistory = s.clone(),
            ("background", Str(s)) => self.background = s.clone(),
            ("statusline", Str(s)) => self.statusline = s.clone(),
            ("tabline", Str(s)) => self.tabline = s.clone(),
            ("guifont", Str(s)) => self.guifont = s.clone(),
            ("guiglyphoverflow", Str(s)) => self.guiglyphoverflow = s.clone(),
            ("guimaximize", Str(s)) => self.guimaximize = s.clone(),
            ("guiposition", Str(s)) => self.guiposition = s.clone(),
            ("guisize", Str(s)) => self.guisize = s.clone(),
            ("mouse", Str(s)) => self.mouse = s.clone(),
            ("httphost", Str(s)) => self.httphost = s.clone(),
            ("mousemodel", Str(s)) => self.mousemodel = s.clone(),
            ("mousescroll", Str(s)) => self.mousescroll = s.clone(),
            ("regexsyntax", Str(s)) => self.regexsyntax = s.clone(),
            ("fileencodings", Str(s)) => self.fileencodings = s.clone(),
            ("errorformat", Str(s)) => self.errorformat = s.clone(),
            ("switchbuf", Str(s)) => self.switchbuf = s.clone(),
            ("makeprg", Str(s)) => self.makeprg = s.clone(),
            ("grepprg", Str(s)) => self.grepprg = s.clone(),
            ("grepformat", Str(s)) => self.grepformat = s.clone(),
            _ => return false,
        }
        true
    }

    /// Read one **global** option as an [`OptionScalar`] by canonical name — the read
    /// counterpart of [`Options::set_scalar`], used by the `:set` toggle/query path and
    /// available for inspecting the effective value. `None` for a non-global / unknown name.
    pub fn get_scalar(&self, name: &str) -> Option<OptionScalar> {
        use OptionScalar::{Bool, Num, Str};
        Some(match name {
            "ignorecase" => Bool(self.ignorecase),
            "smartcase" => Bool(self.smartcase),
            "wrapscan" => Bool(self.wrapscan),
            "hlsearch" => Bool(self.hlsearch),
            "incsearch" => Bool(self.incsearch),
            "autoread" => Bool(self.autoread),
            "indentdetect" => Bool(self.indentdetect),
            "imagepreview" => Bool(self.imagepreview),
            "modeless" => Bool(self.modeless),
            "timeout" => Bool(self.timeout),
            "scrollanim" => Bool(self.scrollanim),
            "qfdock" => Bool(self.qfdock),
            "bdclosetab" => Bool(self.bdclosetab),
            "relativesplits" => Bool(self.relative_splits),
            "relativedocks" => Bool(self.relative_docks),
            "equalalways" => Bool(self.equalalways),
            "imdisable" => Bool(self.imdisable),
            "showcmd" => Bool(self.showcmd),
            "workspacepersistunnamed" => Bool(self.workspace_persist_unnamed),
            "showtabline" => Num(self.showtabline as i64),
            "laststatus" => Num(self.laststatus as i64),
            "cmdheight" => Num(self.cmdheight as i64),
            "pummaxwidth" => Num(self.pummaxwidth as i64),
            "report" => Num(self.report as i64),
            "mousetime" => Num(self.mousetime as i64),
            "timeoutlen" => Num(self.timeoutlen as i64),
            "scrollanimduration" => Num(self.scrollanimduration as i64),
            "scrollback" => Num(self.scrollback as i64),
            "httpport" => Num(self.httpport as i64),
            "guiopacity" => Num(self.guiopacity as i64),
            "guihlopacity" => Num(self.guihlopacity as i64),
            "history" => Num(self.history as i64),
            "persisthistory" => Str(self.persisthistory.clone()),
            "background" => Str(self.background.clone()),
            "statusline" => Str(self.statusline.clone()),
            "tabline" => Str(self.tabline.clone()),
            "guifont" => Str(self.guifont.clone()),
            "guiglyphoverflow" => Str(self.guiglyphoverflow.clone()),
            "guimaximize" => Str(self.guimaximize.clone()),
            "guiposition" => Str(self.guiposition.clone()),
            "guisize" => Str(self.guisize.clone()),
            "mouse" => Str(self.mouse.clone()),
            "httphost" => Str(self.httphost.clone()),
            "mousemodel" => Str(self.mousemodel.clone()),
            "mousescroll" => Str(self.mousescroll.clone()),
            "regexsyntax" => Str(self.regexsyntax.clone()),
            "fileencodings" => Str(self.fileencodings.clone()),
            "errorformat" => Str(self.errorformat.clone()),
            "switchbuf" => Str(self.switchbuf.clone()),
            "makeprg" => Str(self.makeprg.clone()),
            "grepprg" => Str(self.grepprg.clone()),
            "grepformat" => Str(self.grepformat.clone()),
            _ => return None,
        })
    }
}

/// Which single store command-line / search history persists to (and restores from).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryScope {
    /// The per-workspace (namespace) store.
    Workspace,
    /// The shared global store.
    Global,
    /// Don't persist history.
    None,
}

/// Resolve a `'persisthistory'` value to the **single** store history uses, given
/// whether a workspace is open. The value is a *priority list*: the first token that
/// is available wins — `workspace` only when `workspace_open`, `global` always, and
/// `none` stops with no persistence. So the default `"workspace,global"` saves to the
/// workspace store when one is open, else falls back to the global store. An empty /
/// all-unavailable list is [`HistoryScope::None`]. (`:set` validates the value with
/// [`valid_persisthistory`]; the lenient `btv.o` path skips unknown tokens here.)
pub fn effective_history_scope(value: &str, workspace_open: bool) -> HistoryScope {
    for tok in value.split(',') {
        match tok.trim() {
            "none" => return HistoryScope::None,
            "workspace" if workspace_open => return HistoryScope::Workspace,
            "global" => return HistoryScope::Global,
            // `workspace` with no workspace open (skip to the fallback), or an unknown
            // token (lenient): keep scanning the list.
            _ => {}
        }
    }
    HistoryScope::None
}

/// Whether a `'persisthistory'` value is well-formed: either the lone token `none`, or
/// a comma list drawn from `workspace` / `global` (each at most once is not enforced —
/// duplicates are harmless). Used by the strict `:set` path to reject a typo with E474;
/// `btv.o` stores any string (lenient policy) and [`parse_persisthistory`] ignores the
/// rest.
pub fn valid_persisthistory(value: &str) -> bool {
    let tokens: Vec<&str> = value.split(',').map(str::trim).collect();
    if tokens.contains(&"none") {
        // `none` is exclusive — it may not combine with other tokens.
        return tokens.len() == 1;
    }
    !tokens.is_empty() && tokens.iter().all(|t| *t == "workspace" || *t == "global")
}

/// Whether `name` is a **plugin-defined** option: a namespaced, dotted name
/// (`git.base`) that no core option can ever take, so plugins and the core share
/// the workspace overlay without colliding and core `:set` stays strict. The Lua side
/// (`btv.option.define`) owns such an option's schema and value.
pub fn is_plugin_option_name(name: &str) -> bool {
    name.contains('.')
}

/// Resolve `name` (or its standard abbreviation) to its canonical spelling, kind, and
/// scope from the [`OPTIONS`] catalog — the public lookup the workspace-option overlay
/// uses to validate that a name is a *global* option of the expected kind. `None` for an
/// unknown option.
pub fn option_meta(name: &str) -> Option<(&'static str, OptKind, OptScope)> {
    OPTIONS
        .iter()
        .find(|o| o.spelled(name))
        .map(|o| (o.name, o.kind, o.scope))
}

/// Whether option `name` (its canonical spelling or its abbreviation) has a **global
/// value** — vim's `:setglobal` tier, the value a newly created buffer is born from and
/// a source-less window seeded with. The single source of truth for the question, shared
/// by the ex `:setglobal` path (which rejects a tier-less option loudly with `E5100`) and
/// the Lua surfaces (`vim.go` / `vim.opt_global`), which route by it rather than by a
/// hand-kept name list of their own.
///
/// A **global**-scope option is its own global value, and every **window** option carries
/// a tier. On the **buffer** side four slots are decided by the *read* (`fileencoding`,
/// `bomb`, `fileformat`, `endofline`), `modifiable` is a per-buffer marker the read-only
/// scratch listings set at creation, and `filetype` / `ts_highlight` are derived per
/// buffer — a global value for any of them would be a value nothing reads.
/// `false` for an unknown name.
pub fn has_global_tier(name: &str) -> bool {
    let Some((canon, _, scope)) = option_meta(name) else {
        return false;
    };
    match scope {
        OptScope::Global | OptScope::Window => true,
        OptScope::Buffer => !matches!(
            canon,
            "fileencoding"
                | "bomb"
                | "fileformat"
                | "endofline"
                | "modifiable"
                | "filetype"
                | "ts_highlight"
        ),
    }
}

/// The default `'errorformat'` — vim's compiled-in non-Windows `DFLT_EFM`
/// (`option_vars.h`), recognizing gcc/clang, the `make[N]: Entering directory`
/// stack, the `In file included from` chains, and the quickfix-window save form.
pub const DFLT_EFM: &str ="%*[^\"]\"%f\"%*\\D%l: %m,\"%f\"%*\\D%l: %m,%-Gg%\\?make[%*\\d]: *** [%f:%l:%m,%-Gg%\\?make: *** [%f:%l:%m,%-G%f:%l: (Each undeclared identifier is reported only once,%-G%f:%l: for each function it appears in.),%-GIn file included from %f:%l:%c:,%-GIn file included from %f:%l:%c\\,,%-GIn file included from %f:%l:%c,%-GIn file included from %f:%l,%-G%*[ ]from %f:%l:%c,%-G%*[ ]from %f:%l:,%-G%*[ ]from %f:%l\\,,%-G%*[ ]from %f:%l,%f:%l:%c:%m,%f(%l):%m,%f:%l:%m,\"%f\"\\, line %l%*\\D%c%*[^ ] %m,%D%*\\a[%*\\d]: Entering directory %*[`']%f',%X%*\\a[%*\\d]: Leaving directory %*[`']%f',%D%*\\a: Entering directory %*[`']%f',%X%*\\a: Leaving directory %*[`']%f',%DMaking %*\\a in %f,%f|%l| %m";

/// The default `'grepformat'` — neovim's compiled-in value, recognizing
/// `file:line:col:msg` (ripgrep / `grep -n` with column), `file:line:msg`, and the
/// bare `file line msg` forms.
pub const DFLT_GREPFORMAT: &str = "%f:%l:%c:%m,%f:%l:%m,%f:%l%m,%f %l%m";

impl Default for Options {
    fn default() -> Self {
        Options {
            // Search defaults match modern neovim: case-sensitive unless asked
            // otherwise, but wrapping, highlighting, and incremental preview on.
            ignorecase: false,
            smartcase: false,
            wrapscan: true,
            hlsearch: true,
            incsearch: true,
            // Show the tabline only when more than one tab is open (vim's default).
            showtabline: 1,
            // Every window carries its own status line (vim's default).
            laststatus: 2,
            // The command line keeps its own row (vim's default).
            cmdheight: 1,
            // Wide enough for any ordinary identifier plus its kind, narrow enough
            // that one outlier candidate can't stretch the popup across the window.
            pummaxwidth: 50,
            // Report a command's line-count change only past two lines, so the
            // everyday `dd` / `p` stay quiet (vim's default).
            report: 2,
            // Show the partly-typed command in the corner (vim's default).
            showcmd: true,
            // No custom statusline by default — the built-in look is used.
            statusline: String::new(),
            // No custom tabline by default — the built-in tab cells are used.
            tabline: String::new(),
            // No custom GUI font by default — the client uses its own.
            guifont: String::new(),
            guiglyphoverflow: String::new(),
            // The window opens as it was when the GUI last closed.
            guimaximize: "remember".to_string(),
            // Where, and as large as, it was when the GUI last closed.
            guiposition: "remember".to_string(),
            guisize: "remember".to_string(),
            // A solid background until a config asks for the backdrop to show through.
            guiopacity: 100,
            guihlopacity: 100,
            // Input methods stay on until a config turns them off (vim's default).
            imdisable: false,
            // Mouse defaults match neovim exactly. `mouse` is `"nvi"` (not `"a"`):
            // cmdline-mode mouse is off by default. `mousemodel` is `popup_setpos`,
            // so right-click pops a menu and `<S-LeftMouse>` is the extend gesture.
            mouse: "nvi".to_string(),
            mousemodel: "popup_setpos".to_string(),
            mousescroll: "ver:3,hor:6".to_string(),
            mousetime: 500,
            // Wait for a mapped sequence to finish (vim's default), for 1000ms —
            // `:set notimeout` holds an ambiguous prefix forever instead.
            timeout: true,
            timeoutlen: 1000,
            // Canonical/PCRE regex for `/` and `:s` out of the box; opt into vim's
            // magic dialect with `:set regexsyntax=vim`.
            regexsyntax: "pcre".to_string(),
            // BOM sniff first, then strict UTF-8, then latin1 (windows-1252) as
            // the always-succeeds fallback — a sane subset of neovim's
            // `ucs-bom,utf-8,default,latin1`.
            fileencodings: crate::encoding::DEFAULT_FILEENCODINGS.to_string(),
            // Reload externally-changed, unmodified buffers on `:checktime`
            // (neovim's default — vim's is off).
            autoread: true,
            // Let each file's own indentation decide how it indents. On by default:
            // matching the file you opened is right far more often than imposing a
            // global default on it, and `:set noindentdetect` opts back out.
            indentdetect: true,
            // Show image files as text, not pictures, until a config opts in.
            imagepreview: false,
            modeless: false,
            // Plugin HTTP mounts stay on loopback, and pick a free port, until the
            // user says otherwise. Both inert until a plugin actually mounts.
            httphost: "127.0.0.1".to_string(),
            httpport: 0,
            // Slide the viewport on scroll commands (neoscroll-style), capped at
            // 160ms — the per-scroll duration scales with distance up to this.
            scrollanim: true,
            scrollanimduration: 160,
            // Keep 10000 scrolled-off terminal lines, matching neovim's default.
            scrollback: 10_000,
            history: 10_000,
            persisthistory: "workspace,global".to_string(),
            background: "dark".to_string(),
            // The compiled-in gcc/make-aware errorformat.
            errorformat: DFLT_EFM.to_string(),
            // bemtvi default: a jump to a buffer already shown in another tab switches
            // to that tab (vim's default is empty — reuse the current window).
            switchbuf: "usetab".to_string(),
            // The compiled-in `:make` / `:grep` programs and grep parser.
            makeprg: "make".to_string(),
            grepprg: "grep -n $* /dev/null".to_string(),
            grepformat: DFLT_GREPFORMAT.to_string(),
            // The bemtvi way: quickfix / loclist displays open as bottom-dock tabs.
            qfdock: true,
            // The bemtvi way: `:bd` of a tab's last buffer closes the tab.
            bdclosetab: true,
            // A saved session scales splits with the terminal (proportional), but
            // keeps docks at their cell size unless asked otherwise.
            relative_splits: true,
            relative_docks: false,
            // vim's default: opening/closing a window keeps the layout balanced.
            equalalways: true,
            // Keep modified `[No Name]` buffers across a workspace session by default.
            workspace_persist_unnamed: true,
        }
    }
}

/// neovim's `'signcolumn'` policy: whether the sign column shows and how wide it
/// may grow. The width is counted in sign *columns* (each 2 display cells); see
/// [`SignColumn::floor_cells`] for the part core reserves and the server's
/// `sign_width_for` for the rendered width (which expands `Auto` to fit signs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignColumn {
    /// `no` — never show a sign column.
    No,
    /// `auto` / `auto:min-max` — show between `min` and `max` sign columns when a
    /// visible line has a sign, and collapse to nothing when none do.
    Auto { min: u16, max: u16 },
    /// `yes` / `yes:n` / `yes:min-max` — always reserve at least `min` columns,
    /// widening to `max` to fit the busiest visible line's signs.
    Yes { min: u16, max: u16 },
}

impl SignColumn {
    /// Parse a `'signcolumn'` value (`no`, `auto`, `auto:1-3`, `yes`, `yes:2`,
    /// `yes:1-3`). Returns `None` for `number` (deferred) and any malformed value,
    /// so `:set` / `vim.o` can report `E474` instead of silently accepting junk.
    pub fn parse(s: &str) -> Option<Self> {
        let range = |spec: &str| -> Option<(u16, u16)> {
            // `n` → n-n; `min-max` → that range. Both bounded to neovim's 1..=9.
            let (min, max) = match spec.split_once('-') {
                Some((a, b)) => (a.parse::<u16>().ok()?, b.parse::<u16>().ok()?),
                None => {
                    let n = spec.parse::<u16>().ok()?;
                    (n, n)
                }
            };
            ((1..=9).contains(&min) && min <= max && max <= 9).then_some((min, max))
        };
        match s {
            "no" => Some(SignColumn::No),
            "auto" => Some(SignColumn::Auto { min: 1, max: 1 }),
            "yes" => Some(SignColumn::Yes { min: 1, max: 1 }),
            _ => {
                if let Some(spec) = s.strip_prefix("auto:") {
                    let (min, max) = range(spec)?;
                    Some(SignColumn::Auto { min, max })
                } else if let Some(spec) = s.strip_prefix("yes:") {
                    let (min, max) = range(spec)?;
                    Some(SignColumn::Yes { min, max })
                } else {
                    None
                }
            }
        }
    }

    /// The number of display cells core must always reserve for this policy,
    /// regardless of how many signs exist (core is sign-agnostic). `Yes` reserves
    /// its minimum; `No`/`Auto` reserve nothing (an `Auto` column only appears when
    /// the server sees a sign, which core can't know — see the plan's seam note).
    pub fn floor_cells(self) -> usize {
        match self {
            SignColumn::Yes { min, .. } => min as usize * 2,
            SignColumn::No | SignColumn::Auto { .. } => 0,
        }
    }
}

impl std::fmt::Display for SignColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Round-trips through `parse`; `n-n` collapses to `n` like neovim echoes it.
        let span = |min: u16, max: u16| {
            if min == max {
                format!("{min}")
            } else {
                format!("{min}-{max}")
            }
        };
        match self {
            SignColumn::No => f.write_str("no"),
            SignColumn::Auto { min: 1, max: 1 } => f.write_str("auto"),
            SignColumn::Yes { min: 1, max: 1 } => f.write_str("yes"),
            SignColumn::Auto { min, max } => write!(f, "auto:{}", span(*min, *max)),
            SignColumn::Yes { min, max } => write!(f, "yes:{}", span(*min, *max)),
        }
    }
}

/// A per-side blank margin (in screen cells) left around a window's content box —
/// the gutter, text body, and status line all sit inside it, so the window reads
/// with breathing room from its rect edges. bemtvi's own option (vim has no
/// equivalent); see [`WindowOptions::padding`]. All-zero by default (no margin),
/// so a window with default padding renders exactly as before.
///
/// Sides follow CSS order where a `:set padding=` string is parsed (see
/// [`parse_padding`]): `top right bottom left`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Padding {
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
    pub left: usize,
}

impl Padding {
    /// A uniform margin of `n` cells on every side.
    pub fn uniform(n: usize) -> Self {
        Padding {
            top: n,
            right: n,
            bottom: n,
            left: n,
        }
    }

    /// Total cells consumed horizontally (left + right).
    pub fn horizontal(&self) -> usize {
        self.left + self.right
    }

    /// Total cells consumed vertically (top + bottom).
    pub fn vertical(&self) -> usize {
        self.top + self.bottom
    }

    /// Whether any side is non-zero (the common fast path skips the inset when not).
    pub fn is_zero(&self) -> bool {
        *self == Padding::default()
    }
}

impl std::fmt::Display for Padding {
    /// The canonical `:set padding?` form. Collapses to the shortest equivalent
    /// spec: `2` when uniform, `1 2` when vertical/horizontal pairs match,
    /// otherwise the full `top right bottom left`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.top == self.right && self.right == self.bottom && self.bottom == self.left {
            write!(f, "{}", self.top)
        } else if self.top == self.bottom && self.left == self.right {
            write!(f, "{} {}", self.top, self.right)
        } else {
            write!(
                f,
                "{} {} {} {}",
                self.top, self.right, self.bottom, self.left
            )
        }
    }
}

/// Parse a `'padding'` value into a [`Padding`], or `None` if any token is not a
/// non-negative integer or the token count is unsupported — the caller reports
/// `E474`. Accepts CSS-style shorthands, tokens separated by whitespace and/or
/// commas:
///
/// - `"2"` → all four sides `2`
/// - `"1 2"` → vertical (top/bottom) `1`, horizontal (left/right) `2`
/// - `"1 2 3 4"` → `top right bottom left` (CSS order)
///
/// An empty value parses to the all-zero default (no margin).
pub fn parse_padding(s: &str) -> Option<Padding> {
    let nums: Vec<usize> = s
        .split([' ', ',', '\t'])
        .filter(|t| !t.is_empty())
        .map(|t| t.parse::<usize>().ok())
        .collect::<Option<_>>()?;
    match nums.as_slice() {
        [] => Some(Padding::default()),
        &[a] => Some(Padding::uniform(a)),
        &[v, h] => Some(Padding {
            top: v,
            right: h,
            bottom: v,
            left: h,
        }),
        &[top, right, bottom, left] => Some(Padding {
            top,
            right,
            bottom,
            left,
        }),
        _ => None,
    }
}

/// Window-local options, the rust-native analogue of neovim's per-window scope.
/// Unlike [`Options`] (one global copy on the editor), a [`WindowOptions`] lives
/// on each window, so two windows onto the *same* buffer can show different
/// line-number gutters. A split inherits these from the window it splits off.
// Not `Copy`: `showbreak` is a `String`. `WindowOptions` is cloned (cheaply — one
// short string) where a window's options are snapshotted; it is mutated in place on
// the live window otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowOptions {
    /// Show the absolute line number in the number column.
    pub number: bool,
    /// Show line numbers relative to the cursor line. Combined with
    /// [`WindowOptions::number`] this gives vim's "hybrid" gutter: the absolute
    /// number on the cursor line, relative numbers elsewhere.
    pub relativenumber: bool,
    /// `'cursorline'`: highlight the screen line the cursor sits on, using the
    /// `CursorLine` highlight group. Off by default (vim's default). The
    /// highlight is a per-window decoration the clients paint behind the cursor
    /// row — core only carries the flag.
    pub cursorline: bool,
    /// Minimum width of the number gutter (vim's `numberwidth`). The gutter is at
    /// least this wide, growing to fit the largest line number plus a trailing
    /// space. Only consulted when `number`/`relativenumber` is on.
    pub numberwidth: usize,
    /// The sign-column policy (vim's `signcolumn`): whether the diagnostics sign
    /// column shows and how wide it may grow.
    pub signcolumn: SignColumn,
    /// Minimum number of columns to scroll horizontally when the cursor moves off
    /// a `nowrap` window's edge (vim's `sidescroll`). `0` recenters the cursor;
    /// `1` (the default) scrolls just enough to keep it at the edge.
    pub sidescroll: usize,
    /// Minimum number of columns to keep between the cursor and the left/right
    /// edge while horizontally scrolling (vim's `sidescrolloff`). `0` by default —
    /// the cursor may sit on the very edge.
    pub sidescrolloff: usize,
    /// Minimum number of screen lines to keep above and below the cursor (vim's
    /// `scrolloff`). `0` by default — the cursor may sit on the very top/bottom
    /// text row. A larger value scrolls the viewport early so the cursor stays in a
    /// band that many rows in from either edge (clamped to half the text height so
    /// it can't demand a margin the window can't give). The vertical analogue of
    /// [`sidescrolloff`](WindowOptions::sidescrolloff); honored by the viewport math
    /// in [`crate::Editor::ensure_visible`].
    pub scrolloff: usize,
    /// Soft-wrap long lines: a buffer line wider than the text area is laid out
    /// across several screen rows (continuation rows) rather than scrolled
    /// horizontally. `false` (bemtvi's historical `nowrap`) keeps one screen row per
    /// line and pans with `leftcol`. When on, `leftcol` is forced to 0.
    pub wrap: bool,
    /// `'linebreak'` (abbrev `lbr`): break a soft-wrapped line at a blank rather than
    /// at whatever grapheme happens to sit on the last cell, so a word is never cut in
    /// half across two rows. Only takes effect with [`wrap`] on; off by default (vim's
    /// default too). bemtvi breaks on **WORD** boundaries — spaces and tabs only —
    /// where vim consults its `'breakat'` set and also splits at `-`, `.`, `/`, `,` …
    /// inside a word; a word too long to fit a row on its own still breaks at the edge.
    pub linebreak: bool,
    /// `'displaymotion'` (abbrev `dmo`): move the cursor and the view by *display*
    /// row on a soft-wrapped line. `j`/`k` (and `<Down>`/`<Up>`) step its rows like
    /// `gj`/`gk` before crossing to the next buffer line (bemtvi's own: vim and neovim
    /// have no such option, the usual stand-in being a `j`→`gj` map). `<C-e>`/`<C-y>`,
    /// `<C-d>`/`<C-u>`/`<C-f>`/`<C-b>`, the mouse wheel and the view's own
    /// cursor-following scroll by screen row, so the window can open partway through a
    /// line, with `<<<` over its top row (vim's `'smoothscroll'`); `H`/`M`/`L` count
    /// those rows. A bare, plain `j`/`k` follows it: a count (`5j`, the line count
    /// `'relativenumber'` shows) and an operator (`dj`) still count buffer lines.
    /// Nothing to follow under `nowrap`; off by default.
    pub displaymotion: bool,
    /// `'breakindent'`: indent each soft-wrap continuation row to match the start of
    /// the wrapped line, so the wrapped text reads as a hanging block under the
    /// line's own indent rather than starting at the window's left edge. Only takes
    /// effect with [`wrap`] on. The indent (plus any [`showbreak`]) consumes leading
    /// cells of the continuation row, reducing the text width it wraps into.
    pub breakindent: bool,
    /// `'showbreak'`: a string drawn at the start of every soft-wrap continuation row
    /// (e.g. `"↪ "`), before any [`breakindent`] padding. Empty by default (no
    /// marker). Only takes effect with [`wrap`] on.
    pub showbreak: String,
    /// `'breakindentopt'`: comma-separated tweaks to [`breakindent`]. bemtvi honors the
    /// `sbr` flag (draw [`showbreak`] *within* the indent so the wrapped text still
    /// aligns under the line's indent, instead of vim's default additive prefix);
    /// other vim flags (`min:`, `shift:`, `list:`, `vcol`) are accepted but ignored.
    /// Empty by default.
    pub breakindentopt: String,
    /// `'fillchars'`: a comma-separated `key:char` list choosing the characters
    /// drawn in structural spots (vim's `fillchars`). bemtvi honors only the `eob`
    /// key today — the filler char drawn on screen rows past the end of the buffer
    /// (vim's `~`); the other keys (`vert`, `fold`, `diff`, …) are validated so a
    /// vim config's `fillchars` sets cleanly, but have no rendering effect yet.
    /// Empty by default, which means `eob:~` (see [`WindowOptions::fillchars_eob`]).
    pub fillchars: String,
    /// `'list'` (also spelled `showwhitespace`): draw normally-invisible whitespace (tabs, trailing blanks, non-breaking
    /// spaces, the end of the line) as the visible glyphs [`listchars`] names. Off by
    /// default (vim's default). Display-only: the buffer is untouched, and every
    /// substitution keeps the width of what it replaces, so cursor columns don't move.
    pub list: bool,
    /// `'listchars'` (abbrev `lcs`): the comma-separated `key:chars` list choosing the
    /// glyphs [`list`] draws. Defaults to [`DEFAULT_LISTCHARS`] (`tab:→ ,space:·,trail:•,nbsp:◦,eol:¬`). Always
    /// pre-validated by [`parse_listchars`] at set time; resolved with
    /// [`WindowOptions::listchars`] at projection.
    pub listchars: String,
    /// `'padding'` (bemtvi's own; no vim equivalent): a per-side blank margin in
    /// screen cells left around this window's content box — the number gutter, text
    /// body, and status line all inset by it, so the window reads with breathing
    /// room from its rect edges. All-zero by default (no margin). Set with
    /// `:set padding=…` (CSS-style shorthand, see [`parse_padding`]) or
    /// `vim.wo.padding`.
    pub padding: Padding,
    /// `'winhighlight'`: a per-window highlight-group remap (`"Normal:NormalSB,
    /// EndOfBuffer:Hidden"`) applied while rendering this window — every group on
    /// the left resolves to the group on its right here, leaving other windows
    /// untouched. Stored as the raw option string (parsed to a
    /// [`WinHl`](crate::WinHl) at projection time, like [`fillchars`] is parsed
    /// lazily); empty by default (no remap). A window in a dock with no window-local
    /// value of its own inherits the dock's [`DockOptions::winhighlight`].
    pub winhighlight: String,
    /// Per-window override of the global [`'scrollanim'`](Options::scrollanim): `None`
    /// inherits the global value (the common case), `Some(false)` forces this window's
    /// viewport scrolls to snap instead of slide (and `Some(true)` forces the slide
    /// even when the global is off). The side-by-side diff sets `Some(false)` on its
    /// panes so a synced scroll doesn't desync — only the focused pane can animate, so
    /// a mirrored pane jumping while the focused one slides reads as a glitch. Resolved
    /// where the gesture is built ([`crate::Editor::finalize_scroll_gesture`]).
    pub scrollanim: Option<bool>,
    /// `'foldenable'`: whether closed folds collapse on screen in this window. On
    /// by default (vim's default). A fold can be *created* and marked closed while
    /// this is off, but nothing collapses until it is on; `zn` clears it, `zN`/`zi`
    /// restore/toggle it. Read by the view projection (`crate::view`) to decide
    /// whether to fold lines away. Per-window, as in vim.
    pub foldenable: bool,
    /// `'foldcolumn'`: width (in cells) of the gutter column that shows fold
    /// markers (`-`/`│` for open folds, `+` for a closed one). `0` (the default)
    /// hides it. Per-window; the projection (`crate::view`) fills a per-row marker
    /// string this wide that the client paints to the left of the sign / number
    /// gutter.
    pub foldcolumn: usize,
    /// `'foldlevel'`: folds at a level **higher** than this display closed (when
    /// `'foldenable'`); folds at this level or shallower are open. `0` (vim's
    /// default) closes every fold of a computed source, `1` shows only the
    /// outermost level, and a large value opens all. Per-window. Drives the closed
    /// state of *computed* folds (`indent`/…); changing it re-derives which folds
    /// are open. Manual folds track their own `zo`/`zc` state and ignore it.
    pub foldlevel: usize,
    /// `'colorcolumn'` (abbrev `cc`): a comma-separated list of text columns to
    /// highlight with the `ColorColumn` group — a vertical ruler (or several) drawn
    /// down the text body, the column analogue of [`cursorline`](WindowOptions::cursorline).
    /// Stored as the raw option string (empty ⇒ no rulers, the default); the
    /// resolved 1-based columns are computed lazily by
    /// [`colorcolumns`](WindowOptions::colorcolumns) at projection time (like
    /// [`fillchars`](WindowOptions::fillchars)). bemtvi honors **absolute** column
    /// numbers (`"80,120"`); vim's `'textwidth'`-relative `+N`/`-N` entries are
    /// accepted but skipped, since bemtvi models no `'textwidth'`.
    pub colorcolumn: String,
}

impl WindowOptions {
    /// The resolved 1-based text columns from this window's
    /// [`'colorcolumn'`](WindowOptions::colorcolumn), sorted ascending and
    /// de-duplicated — the columns the client paints with the `ColorColumn` group.
    /// Only **absolute** entries are honored: a `'textwidth'`-relative `+N`/`-N`
    /// entry (vim's form) is skipped because bemtvi has no `'textwidth'` to anchor it
    /// to, and a non-numeric or `0` entry is ignored. An empty option yields no
    /// columns (no ruler).
    pub fn colorcolumns(&self) -> Vec<usize> {
        let mut cols: Vec<usize> = self
            .colorcolumn
            .split(',')
            .filter_map(|piece| {
                let p = piece.trim();
                // Only a plain absolute column counts. Reject `'textwidth'`-relative
                // `+N`/`-N` (bemtvi has no `'textwidth'` to anchor them) and any
                // non-digit junk — `usize::parse` would otherwise accept a leading
                // `+`, turning `+1` into column 1.
                if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                p.parse::<usize>().ok()
            })
            .filter(|&n| n >= 1)
            .collect();
        cols.sort_unstable();
        cols.dedup();
        cols
    }

    /// Whether `'breakindentopt'` contains the `sbr` flag — draw `'showbreak'` within
    /// the breakindent rather than added on top (see [`WindowOptions::breakindentopt`]).
    pub fn breakindent_sbr(&self) -> bool {
        self.breakindentopt.split(',').any(|f| f.trim() == "sbr")
    }

    /// The soft-wrap config bundled for the wrap helpers (borrows `showbreak`). One
    /// place builds it from the window-local options.
    pub fn wrap_opts(&self) -> crate::unicode::WrapOpts<'_> {
        crate::unicode::WrapOpts {
            linebreak: self.linebreak,
            breakindent: self.breakindent,
            showbreak: self.showbreak.as_str(),
            sbr: self.breakindent_sbr(),
            eol: self.listchars().is_some_and(|l| l.eol.is_some()),
        }
    }

    /// This window's resolved [`'listchars'`](WindowOptions::listchars) when
    /// [`'list'`](WindowOptions::list) is on, `None` when it is off (nothing to draw).
    /// The stored value was validated at set time, so a parse failure can't happen;
    /// it falls back to the default set rather than panicking if one ever did.
    pub fn listchars(&self) -> Option<ListChars> {
        if !self.list {
            return None;
        }
        Some(
            parse_listchars(&self.listchars)
                .unwrap_or_else(|| parse_listchars(DEFAULT_LISTCHARS).expect("valid default")),
        )
    }

    /// The `eob` filler char from this window's [`'fillchars'`](WindowOptions::fillchars):
    /// the character drawn on screen rows past the end of the buffer. Defaults to
    /// `~` (vim's default, and what an empty `fillchars` means). Setting `eob` to a
    /// space (`:set fillchars=eob:\ `) blanks the markers. The stored value is always
    /// pre-validated by [`parse_fillchars`] at set time, so this never sees junk.
    pub fn fillchars_eob(&self) -> char {
        parse_fillchars(&self.fillchars).unwrap_or(DEFAULT_EOB)
    }
}

/// The default `'fillchars'` `eob` character — vim's end-of-buffer filler `~`.
pub const DEFAULT_EOB: char = '~';

/// The recognized `'fillchars'` keys (vim's `fillchars` table). bemtvi honors only
/// `eob` today (see [`WindowOptions::fillchars`]); the rest are validated so a vim
/// config sets cleanly, but have no rendering effect yet.
const FILLCHARS_KEYS: &[&str] = &[
    "eob",
    "vert",
    "fold",
    "foldopen",
    "foldclose",
    "foldsep",
    "diff",
    "msgsep",
    "horiz",
    "horizup",
    "horizdown",
    "vertleft",
    "vertright",
    "verthoriz",
    "stl",
    "stlnc",
];

/// Parse a `'fillchars'` value, returning the `eob` filler char ([`DEFAULT_EOB`]
/// when the value omits an `eob:` entry), or `None` if any entry is malformed or
/// names an unknown key — the caller reports `E474`. Every entry must be
/// `key:char` where `key` is a [recognized key](FILLCHARS_KEYS) and `char` is
/// exactly one character; only `eob` changes the result, the rest are validated
/// and ignored. An empty value parses to [`DEFAULT_EOB`] (vim's default look).
pub fn parse_fillchars(s: &str) -> Option<char> {
    let mut eob = DEFAULT_EOB;
    // Entries are split on `,` only — never trimmed: a fill *value* is allowed to be
    // a space (`eob:\ ` blanks the markers), and trimming would eat it. (vim's
    // `:set` tokenizer already stripped the surrounding whitespace; spaces inside
    // the value reach here only when escaped, and are meaningful.)
    for entry in s.split(',').filter(|e| !e.is_empty()) {
        let (key, val) = entry.split_once(':')?;
        if !FILLCHARS_KEYS.contains(&key) {
            return None;
        }
        let mut chars = val.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            // A fillchars value is exactly one display char (vim's rule).
            return None;
        }
        if key == "eob" {
            eob = c;
        }
    }
    Some(eob)
}

/// bemtvi's default `'listchars'`: tabs as `→` then blanks, every space as `·`, trailing
/// blanks as `•`, non-breaking spaces as `◦`, each line's end as `¬`. Every glyph is in
/// the common monospace fonts (Noto Sans Mono has no `␣` or `↵`, so those would draw
/// as tofu there). Deliberately not neovim's
/// `tab:> ,trail:-,nbsp:+`, for two reasons: that default has no glyph for an ordinary
/// space, so on a file indented with spaces `:set list` changed nothing at all; and
/// `>` / `-` / `+` are characters real text is full of, so a drawn glyph could not be
/// told from typed text at a glance.
pub const DEFAULT_LISTCHARS: &str = "tab:→ ,space:·,trail:•,nbsp:◦,eol:¬";

/// A parsed [`'listchars'`](WindowOptions::listchars): the glyph for each kind of
/// invisible character, `None` where the value has no entry (that character is
/// drawn as it normally is).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListChars {
    /// `tab:xy[z]`: a tab is drawn as `x`, then `y` for the remaining cells, with
    /// `z` (when given) on the last cell.
    pub tab: Option<(char, char, Option<char>)>,
    /// `space:c`: every space not claimed by a more specific key.
    pub space: Option<char>,
    /// `multispace:c…`: a run of two or more spaces, the glyphs repeating across
    /// the run. Wins over `space`.
    pub multispace: Option<Vec<char>>,
    /// `lead:c`: the spaces of a line's leading run. Wins over `space` /
    /// `multispace`.
    pub lead: Option<char>,
    /// `leadmultispace:c…`: the leading run, when it is two or more spaces long.
    /// Wins over `lead`.
    pub leadmultispace: Option<Vec<char>>,
    /// `trail:c`: the spaces of a line's trailing run of blanks. Wins over every
    /// other space key.
    pub trail: Option<char>,
    /// `nbsp:c`: a non-breaking space (U+00A0, U+202F).
    pub nbsp: Option<char>,
    /// `eol:c`: one glyph drawn just past the end of each line.
    pub eol: Option<char>,
    /// `extends:c`: under `nowrap`, drawn on the last visible column when the line
    /// runs past the right edge.
    pub extends: Option<char>,
    /// `precedes:c`: under `nowrap`, drawn on the first visible column when
    /// `leftcol` hides text on the left.
    pub precedes: Option<char>,
}

/// The `'listchars'` keys. `conceal` is validated but not drawn: bemtvi renders no
/// syntax conceal for it to apply to.
const LISTCHARS_KEYS: &[&str] = &[
    "tab",
    "space",
    "multispace",
    "lead",
    "leadmultispace",
    "trail",
    "nbsp",
    "eol",
    "extends",
    "precedes",
    "conceal",
];

/// Parse a `'listchars'` value, or `None` when any entry is malformed — the
/// caller reports `E474`. Each entry is `key:chars` with a [known
/// key](LISTCHARS_KEYS); `tab` takes two or three chars, the `*multispace` keys one
/// or more, every other key exactly one. Every char must be a single-width,
/// printable character (vim's rule), which is what lets a substitution keep the
/// width of what it replaces. A repeated key keeps its last value; an empty value
/// parses to no glyphs at all.
pub fn parse_listchars(s: &str) -> Option<ListChars> {
    let mut lcs = ListChars::default();
    // Split on `,` only and never trim: a space is a legal glyph (`tab:> `).
    for entry in s.split(',').filter(|e| !e.is_empty()) {
        let (key, val) = entry.split_once(':')?;
        if !LISTCHARS_KEYS.contains(&key) {
            return None;
        }
        let chars: Vec<char> = val.chars().collect();
        if chars
            .iter()
            .any(|&c| c.is_control() || unicode_width::UnicodeWidthChar::width(c) != Some(1))
        {
            return None;
        }
        match key {
            "tab" => match chars[..] {
                [x, y] => lcs.tab = Some((x, y, None)),
                [x, y, z] => lcs.tab = Some((x, y, Some(z))),
                _ => return None,
            },
            "multispace" | "leadmultispace" => {
                if chars.is_empty() {
                    return None;
                }
                if key == "multispace" {
                    lcs.multispace = Some(chars);
                } else {
                    lcs.leadmultispace = Some(chars);
                }
            }
            _ => {
                let [c] = chars[..] else {
                    return None;
                };
                match key {
                    "space" => lcs.space = Some(c),
                    "lead" => lcs.lead = Some(c),
                    "trail" => lcs.trail = Some(c),
                    "nbsp" => lcs.nbsp = Some(c),
                    "eol" => lcs.eol = Some(c),
                    "extends" => lcs.extends = Some(c),
                    "precedes" => lcs.precedes = Some(c),
                    // `conceal`: validated; there is no syntax conceal to draw it on.
                    _ => {}
                }
            }
        }
    }
    Some(lcs)
}

impl Default for WindowOptions {
    fn default() -> Self {
        // bemtvi ships with the hybrid number column on: the cursor line shows its
        // document line number, every other line shows its distance from the
        // cursor.
        WindowOptions {
            number: true,
            relativenumber: true,
            // Off by default, matching vim — `:set cursorline` opts in.
            cursorline: false,
            // neovim's `numberwidth` default (4) and `signcolumn=auto`.
            numberwidth: 4,
            signcolumn: SignColumn::Auto { min: 1, max: 1 },
            // neovim's horizontal-scroll defaults: scroll a minimal step, no margin.
            sidescroll: 1,
            sidescrolloff: 0,
            // No vertical margin out of the box — the cursor may reach the top/bottom
            // text row, matching vim's `scrolloff=0` default.
            scrolloff: 0,
            // No column rulers by default (vim's empty `colorcolumn`).
            colorcolumn: String::new(),
            // bemtvi has historically been `nowrap`-only; wrap is opt-in (`:set wrap`)
            // so the existing horizontal-scroll behavior is the default.
            wrap: false,
            // Wrap polish, all off / empty by default (continuation rows break at the
            // last cell that fits and start at the left edge with no marker, matching
            // vim's out-of-the-box look).
            linebreak: false,
            displaymotion: false,
            breakindent: false,
            showbreak: String::new(),
            breakindentopt: String::new(),
            // Empty fillchars: the end-of-buffer filler is vim's default `~`.
            fillchars: String::new(),
            // `'list'` off; neovim's `'listchars'` ready for when it's turned on.
            list: false,
            listchars: DEFAULT_LISTCHARS.to_string(),
            // No margin out of the box — a default window renders flush as before.
            padding: Padding::default(),
            // No window-local highlight remap by default.
            winhighlight: String::new(),
            // Inherit the global `'scrollanim'` unless a window opts out (the diff does).
            scrollanim: None,
            // Folding is enabled out of the box (vim's default); a closed fold
            // collapses immediately. `zn` turns it off without losing the folds.
            foldenable: true,
            // No fold-marker gutter by default (vim's default `foldcolumn=0`).
            foldcolumn: 0,
            // vim's default: every fold of a computed source starts closed.
            foldlevel: 0,
        }
    }
}

/// Dock-local options — the **dock** scope, alongside the buffer, window, and
/// global scopes. One [`DockOptions`] per side lives on the editor (indexed by
/// `DockSide::idx`), so each permanent dock can override chrome that doesn't fit
/// the buffer or window scope. The dock's *size* is not here — it stays in the
/// load-bearing `dock_sizes` array — but the `btv.dock.opt` surface presents it
/// alongside these so a dock reads as one options bag.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DockOptions {
    /// Per-dock `'showtabline'` override: `None` follows the global
    /// [`Options::showtabline`]; `Some(n)` forces this dock's own tabline gate
    /// (`0` never, `1` only with >1 tab, `2` always). Lets, e.g., an explorer dock
    /// always show its tabline while other regions follow the global default.
    pub showtabline: Option<u8>,
    /// Per-dock `'laststatus'` override: `None` follows the global
    /// [`Options::laststatus`]; `Some(n)` forces this dock's per-window status row
    /// (`0`/`3` never, `1` only with >1 window in the dock, `2` always). Lets, e.g.,
    /// a terminal or explorer dock hide its statusline while other regions keep
    /// theirs.
    pub laststatus: Option<u8>,
    /// A fixed label shown at the start of this dock's tabline strip, independent
    /// of the buffer names (e.g. `EXPLORER`, `TERMINAL`). Empty ⇒ no title; a
    /// non-empty title also makes the strip appear even with a single tab (unless
    /// `showtabline` is `0`).
    pub title: String,
    /// VSCode-style **auto-hide**: when `true`, this dock collapses itself the moment
    /// focus crosses out of it (it becomes [hidden](crate::editor::Editor), its
    /// content preserved), and re-appears on the next `btv.dock.toggle`/`focus`/`show`.
    /// Default `false` (a dock stays put when focus leaves).
    pub auto_hide: bool,
    /// `'winhighlight'` for every window in this dock: a highlight-group remap
    /// (`"Normal:NormalSB,EndOfBuffer:Hidden"`) so a dock can paint itself like a
    /// VSCode sidebar without touching the global theme. Stored as the raw option
    /// string (parsed to a [`WinHl`](crate::WinHl) at projection time); empty by
    /// default. A window with its own [`WindowOptions::winhighlight`] overrides this.
    pub winhighlight: String,
}

/// A buffer-local `'regexsyntax'` value: an explicit dialect for this buffer, or
/// [`Inherit`](RegexSyntax::Inherit) to follow the global [`Options::regexsyntax`].
/// This is what makes `regexsyntax` a *global-local* option — a buffer can pin its
/// own dialect (`:setlocal regexsyntax=vim` / `vim.bo.regexsyntax`) while every
/// other buffer keeps following the global default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RegexSyntax {
    /// Follow the global `Options::regexsyntax`.
    #[default]
    Inherit,
    /// Canonical/PCRE regex for this buffer.
    Pcre,
    /// Vim's magic dialect for this buffer.
    Vim,
}

/// How a buffer's folds are defined (`'foldmethod'`). `manual` (the default) is
/// the only source that stores explicit ranges; the rest derive the fold
/// structure from buffer content. Phase 3 adds `indent` (folds from leading
/// indent); `expr`/`marker`/`syntax` are recognized names that error loud at
/// set-time until their phase lands (no silent no-op — see the folds plan).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FoldMethod {
    /// Folds created/edited by hand with `zf`/`:fold` and the `z` family.
    #[default]
    Manual,
    /// Folds derived from each line's leading indent (`indent / shiftwidth`).
    Indent,
    /// Folds defined by `'foldexpr'`. bemtvi evaluates the canonical tree-sitter
    /// foldexpr natively (the headline source); a generic Lua foldexpr is Phase 5.
    Expr,
    /// Folds bounded by the literal `'foldmarker'` strings in the text (default
    /// `{{{`/`}}}`). A start marker opens a fold at its line; the matching end
    /// marker's line is the fold's last line. Nests by counting markers, or an
    /// explicit level with a number after the marker (`{{{2`).
    Marker,
}

impl FoldMethod {
    /// Parse a `'foldmethod'` value. `manual`/`indent`/`expr`/`marker` are
    /// supported; the other vim names (`syntax`/`diff`) are valid spellings but not
    /// yet implemented, so they parse to an [`Unimplemented`](FoldMethodErr) error
    /// the caller surfaces as a loud "not supported yet" — never a silent no-op —
    /// kept distinct from an [`Unknown`](FoldMethodErr) value (E474).
    pub fn from_label(label: &str) -> Result<FoldMethod, FoldMethodErr> {
        match label {
            "manual" => Ok(FoldMethod::Manual),
            "indent" => Ok(FoldMethod::Indent),
            "expr" => Ok(FoldMethod::Expr),
            "marker" => Ok(FoldMethod::Marker),
            "syntax" | "diff" => Err(FoldMethodErr::Unimplemented),
            _ => Err(FoldMethodErr::Unknown),
        }
    }
}

impl std::fmt::Display for FoldMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FoldMethod::Manual => "manual",
            FoldMethod::Indent => "indent",
            FoldMethod::Expr => "expr",
            FoldMethod::Marker => "marker",
        })
    }
}

/// Why a `'foldmethod'` value didn't apply (see [`FoldMethod::from_label`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldMethodErr {
    /// A value vim doesn't define at all (E474).
    Unknown,
    /// A real vim foldmethod bemtvi hasn't implemented yet — fail loud naming it.
    Unimplemented,
}

/// The line-ending convention a buffer was read with and is written back with
/// (`'fileformat'`): `\n` (Unix), `\r\n` (Dos), or a lone `\r` (classic Mac). The rope
/// always stores `\n` internally (read normalizes to it; [`crate::Buffer::to_save_bytes`]
/// converts back on write), so this is the one place the on-disk line break is decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileFormat {
    /// `\n` line endings (the internal form; the default for a new buffer).
    #[default]
    Unix,
    /// `\r\n` line endings.
    Dos,
    /// Lone `\r` line endings (classic Mac).
    Mac,
}

impl FileFormat {
    /// Parse a `'fileformat'` value (`"unix"`/`"dos"`/`"mac"`); `None` for anything else.
    pub fn from_label(label: &str) -> Option<FileFormat> {
        match label {
            "unix" => Some(FileFormat::Unix),
            "dos" => Some(FileFormat::Dos),
            "mac" => Some(FileFormat::Mac),
            _ => None,
        }
    }
}

impl std::fmt::Display for FileFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FileFormat::Unix => "unix",
            FileFormat::Dos => "dos",
            FileFormat::Mac => "mac",
        })
    }
}

/// Buffer-local options, the rust-native analogue of neovim's per-buffer scope.
/// Unlike [`Options`] (one global copy on the editor), a [`BufferOptions`] lives
/// on each [`crate::Buffer`], so two buffers can indent differently. These are
/// the indentation options bemtvi honors today, plus the buffer-local
/// `regexsyntax` override; they grow alongside the features that read them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferOptions {
    /// Number of screen cells a `\t` occupies, and the grid the cursor snaps to
    /// over tabs (vim's `tabstop`). Drives how the buffer renders and how
    /// horizontal motion crosses a tab. bemtvi defaults to **4** (not vim's 8):
    /// it's the lone knob the other indent options follow.
    pub tabstop: usize,
    /// Indent width for shift commands and autoindent (vim's `shiftwidth`). `0`
    /// means "follow [`tabstop`]" (vim's documented sentinel), which is bemtvi's
    /// default — so indent width tracks `tabstop` until set. It drives the shift
    /// operators (`>>`/`<<`), feeds [`effective_softtabstop`], and sets the LSP
    /// indent width (`get_effective_tabstop`).
    ///
    /// [`tabstop`]: BufferOptions::tabstop
    /// [`effective_softtabstop`]: BufferOptions::effective_softtabstop
    pub shiftwidth: usize,
    /// Columns a `<Tab>` keypress moves while editing (vim's `softtabstop`),
    /// distinct from [`tabstop`] (the *display* width of a real tab). `0` turns
    /// the feature off (a Tab uses `tabstop`); `-1` means "follow
    /// [`shiftwidth`]", which is bemtvi's default — so it chains
    /// `softtabstop → shiftwidth → tabstop`. Resolve it with
    /// [`effective_softtabstop`].
    ///
    /// [`tabstop`]: BufferOptions::tabstop
    /// [`shiftwidth`]: BufferOptions::shiftwidth
    /// [`effective_softtabstop`]: BufferOptions::effective_softtabstop
    pub softtabstop: isize,
    /// Insert spaces instead of a `\t` when <Tab> is pressed in insert mode
    /// (vim's `expandtab`). The inserted run reaches the next tab boundary
    /// ([`effective_softtabstop`]).
    ///
    /// [`effective_softtabstop`]: BufferOptions::effective_softtabstop
    pub expandtab: bool,
    /// Copy the previous line's indent onto a freshly-opened line (vim's
    /// `autoindent`). The grammar-free base autoindent: it fires when there is no
    /// treesitter verdict for the new line. Off by default, matching vim/neovim.
    pub autoindent: bool,
    /// Bracket-aware autoindent (vim's `smartindent`): a line opened after one
    /// whose last non-blank char is `{`, `(`, or `[` gains one
    /// [`shiftwidth`](BufferOptions::shiftwidth), and typing a closing bracket as
    /// the first non-blank char of a line re-indents it to its opener's level.
    /// Builds on the [`autoindent`](BufferOptions::autoindent) copy-previous base
    /// and, like it, is the no-treesitter fallback. Off by default.
    pub smartindent: bool,
    /// Auto-pair the bracket and quote delimiters `(`, `[`, `{`, `'`, `"`
    /// (bemtvi's own, no vim equivalent): typing an opener inserts its closer and
    /// parks the cursor between them, typing the closer over an auto-inserted one
    /// steps past it, `<BS>` between an empty pair deletes both, and `<CR>`
    /// between an open/close pair lays the closer on its own dedented line. Off by
    /// default.
    pub autopairs: bool,
    /// Whether the `=` reindent operator lays indentation onto **blank** lines
    /// (bemtvi's own, no vim equivalent — VS Code's editor exposes the same
    /// toggle). Off by default, matching neovim: `op_reindent` forces a
    /// whitespace-only line to column 0 and never asks the indent source
    /// (treesitter / `smartindent` / `autoindent`) for its verdict, so `=`
    /// leaves — and actively clears — empty lines at column 0. Turn it on to
    /// keep the enclosing block's indent on blank lines instead (some
    /// formatters and coding styles prefer it). Only affects `=`; a freshly
    /// *opened* line via `o`/`<CR>` is still pre-indented regardless.
    pub indentemptylines: bool,
    /// This buffer's `'regexsyntax'` override for `/` search and `:substitute`, or
    /// [`Inherit`](RegexSyntax::Inherit) (the default) to follow the global
    /// [`Options::regexsyntax`]. Resolved by [`crate::Editor::search_engine`].
    pub regexsyntax: RegexSyntax,
    /// The charset the buffer's bytes are in *on disk* (`'fileencoding'`). The
    /// rope is always UTF-8; this names the form the read/write seam transcodes
    /// to/from. Default [`Encoding::UTF8`]. (The seam itself is wired in a later
    /// phase; this stores the per-buffer value `:set fenc=…` / `vim.bo.fileencoding`
    /// set.)
    pub fileencoding: Encoding,
    /// Whether to prepend a byte-order mark when writing (`'bomb'`). Set on read
    /// when a BOM was detected, and honored on write. Default `false`.
    pub bomb: bool,
    /// The line-ending convention (`'fileformat'`): set from the bytes on read and
    /// honored on write (the rope always holds `\n`). Default [`FileFormat::Unix`].
    pub fileformat: FileFormat,
    /// Whether the buffer's **document** ends with a line break (`'endofline'`,
    /// vim's `'eol'`). The rope always carries a trailing `\n` — that phantom is the
    /// implicit newline vim's line model puts after every line — so this is the one
    /// fact about the file the rope itself cannot express: whether that final
    /// newline is really *there*. Set from the bytes on read; consumed by
    /// [`crate::Buffer::document_text`] (and thus by every write and by the LSP
    /// document seam).
    ///
    /// Default `false`, because the default document is **empty** and an empty
    /// document does not end with a newline. Defining it this way — honestly, off
    /// the bytes — is what lets one flag distinguish a 0-byte file (document `""`,
    /// written as 0 bytes, vim's `ML_EMPTY`) from a file holding exactly one
    /// newline (document `"\n"`, written as 1 byte) without vim's second hidden
    /// bit. Vim instead reports `'eol'` on for a buffer with no file behind it, so
    /// `:enew` + `'nofixendofline'` + `:w` writes no trailing newline here and one
    /// in vim — invisible under the default [`fixendofline`], and the option's
    /// literal meaning either way.
    ///
    /// [`fixendofline`]: BufferOptions::fixendofline
    pub endofline: bool,
    /// Whether a write appends the missing final newline (`'fixendofline'`, vim's
    /// `'fixeol'`). Default `true`, as in vim: a file read without a trailing
    /// newline gains one when saved unless you opt out. Turn it off to round-trip
    /// such a file byte-for-byte. Never appends to an *empty* document (which would
    /// grow a 0-byte file to one byte).
    pub fixendofline: bool,
    /// How this buffer's folds are defined (`'foldmethod'`). Default
    /// [`FoldMethod::Manual`] (folds built by hand). [`FoldMethod::Indent`] derives
    /// the fold structure from leading indent; the editor recomputes it on edit and
    /// option change (see [`crate::editor::fold`]). Buffer-local, as in vim.
    pub foldmethod: FoldMethod,
    /// Deepest nesting a *computed* foldmethod produces (`'foldnestmax'`). A line's
    /// indent-derived level is capped at this so deeply-indented code doesn't fold
    /// into runaway nesting. Default 20 (vim's default). Ignored by `manual`.
    pub foldnestmax: usize,
    /// Minimum number of lines a fold must span to display *closed*
    /// (`'foldminlines'`). A computed fold of `≤ foldminlines` lines stays open even
    /// when its level says it should close. Default 1 (vim's default ⇒ a fold needs
    /// two or more lines to collapse). Ignored by `manual` (a hand-made `zf` over a
    /// single line is already rejected).
    pub foldminlines: usize,
    /// How many undo states the buffer's history keeps (`'undolevels'`). The oldest
    /// states past this are pruned, taking any branches forked below them with them —
    /// each state holds a full snapshot, so an unbounded history grows without limit
    /// over a long session. Default 1000 (vim's default). `0` keeps a single level;
    /// `-1` records no undo at all.
    pub undolevels: i64,
    /// Whether the buffer's text may be changed (`'modifiable'`). Default `true`.
    /// When `false`, edits are refused with `E21` at the same chokepoints as a
    /// read-only [`crate::BufferKind`] (via [`crate::Editor::modifiable`]) — vim's
    /// `nomodifiable`. bemtvi uses it for its built-in read-only **scratch listings**
    /// (`:messages`, `:registers`, `:LspInfo`, …): an ordinary buffer in a bottom
    /// window whose content is editor-generated, navigated like any buffer but not
    /// edited. Distinct from the `BufferKind` markers (which also gate read-only):
    /// those mark *what a buffer is*, this is a plain per-buffer toggle on an
    /// otherwise-ordinary buffer, settable with `:setlocal [no]modifiable`.
    pub modifiable: bool,
}

impl Default for BufferOptions {
    fn default() -> Self {
        // bemtvi's modern defaults: a 4-cell tab, with shiftwidth and softtabstop
        // following it via their sentinels (0 = follow tabstop, -1 = follow
        // shiftwidth), so the single `tabstop` knob sets the whole indent width.
        BufferOptions {
            tabstop: 4,
            shiftwidth: 0,
            softtabstop: -1,
            expandtab: false,
            // Indent/auto-pair conveniences are opt-in (vim/neovim default them
            // off); a config or filetype rule enables them.
            autoindent: false,
            smartindent: false,
            autopairs: false,
            // `=` clears blank lines to column 0 out of the box (neovim's
            // behavior); opt in to keep the block indent on them.
            indentemptylines: false,
            // No buffer-local override out of the box: follow the global option.
            regexsyntax: RegexSyntax::Inherit,
            // UTF-8 on disk by default; no BOM. Read detection overrides both
            // per buffer.
            fileencoding: Encoding::UTF8,
            bomb: false,
            // \n line endings by default; read detection overrides per buffer.
            fileformat: FileFormat::Unix,
            // A fresh buffer's document is empty, so it has no final newline; read
            // detection sets this from the bytes. `fixendofline` on (vim's default)
            // means a write still terminates the last line, so the flag only shows
            // when you opt out of it.
            endofline: false,
            fixendofline: true,
            // Folds are hand-made out of the box (vim's default); a config or
            // filetype rule opts a buffer into a computed source.
            foldmethod: FoldMethod::Manual,
            // vim's `foldnestmax`/`foldminlines` defaults.
            foldnestmax: 20,
            foldminlines: 1,
            // vim's `undolevels` default.
            undolevels: 1000,
            // An ordinary buffer is editable; the read-only scratch listings flip
            // this to false at creation.
            modifiable: true,
        }
    }
}

impl BufferOptions {
    /// Copy the **settable** buffer-local options from `from`, leaving the ones the read
    /// decides. Two callers, one classification:
    ///
    /// * **A new buffer** takes them from the *global values* (vim's `:setglobal` tier —
    ///   `Editor::buf_opts_global`), in `Editor::add_buffer`, the crate's sole
    ///   buffer-creation funnel. This is what makes a config's `:set tabstop=3` reach
    ///   every file opened afterwards and not just the buffer that happened to be current
    ///   while `init.lua` ran.
    /// * **A buffer reloaded in place** (`:e!`, the throwaway reuse, a deferred open's
    ///   bytes landing) takes them from *its own previous options*, because those paths
    ///   swap the whole `Buffer` and would otherwise silently reset every option the user
    ///   set on it — vim keeps a buffer's locals across a reload.
    ///
    /// Two classes of slot, and the split is the whole point:
    ///
    /// * **settable** — the indent / fold / behavior knobs a user sets. Copied.
    /// * **read-derived** — left as-is on `self`. `fileencoding`, `bomb`, `fileformat` and
    ///   `endofline` are *detected from the bytes*, so copying one would clobber a fact
    ///   about the file; `modifiable` is the per-buffer marker the read-only scratch
    ///   listings (`:messages`, `:registers`, …) set at creation.
    ///
    /// The source is **destructured field by field** rather than read through `self.x =
    /// from.x` lines, so adding a [`BufferOptions`] field fails to compile here until it
    /// is deliberately classified into one of the two lists.
    pub fn inherit_settable(&mut self, from: &BufferOptions) {
        let BufferOptions {
            // ---- settable: copied ----
            tabstop,
            shiftwidth,
            softtabstop,
            expandtab,
            autoindent,
            smartindent,
            autopairs,
            indentemptylines,
            regexsyntax,
            fixendofline,
            foldmethod,
            foldnestmax,
            foldminlines,
            undolevels,
            // ---- read-derived: `self` keeps its own ----
            fileencoding: _,
            bomb: _,
            fileformat: _,
            endofline: _,
            modifiable: _,
        } = *from;
        self.tabstop = tabstop;
        self.shiftwidth = shiftwidth;
        self.softtabstop = softtabstop;
        self.expandtab = expandtab;
        self.autoindent = autoindent;
        self.smartindent = smartindent;
        self.autopairs = autopairs;
        self.indentemptylines = indentemptylines;
        self.regexsyntax = regexsyntax;
        self.fixendofline = fixendofline;
        self.foldmethod = foldmethod;
        self.foldnestmax = foldnestmax;
        self.foldminlines = foldminlines;
        self.undolevels = undolevels;
    }

    /// `tabstop`, floored at 1 so a degenerate `0` never divides by zero.
    pub fn effective_tabstop(&self) -> usize {
        self.tabstop.max(1)
    }

    /// Resolve `shiftwidth`'s "follow tabstop" sentinel: `0` → [`effective_tabstop`].
    ///
    /// [`effective_tabstop`]: BufferOptions::effective_tabstop
    pub fn effective_shiftwidth(&self) -> usize {
        if self.shiftwidth == 0 {
            self.effective_tabstop()
        } else {
            self.shiftwidth
        }
    }

    /// The width a `<Tab>` keypress advances by, resolving the
    /// `softtabstop → shiftwidth → tabstop` chain: `softtabstop < 0` follows
    /// [`effective_shiftwidth`]; `softtabstop == 0` (feature off) uses
    /// [`effective_tabstop`]; a positive `softtabstop` is used as-is.
    ///
    /// [`effective_shiftwidth`]: BufferOptions::effective_shiftwidth
    /// [`effective_tabstop`]: BufferOptions::effective_tabstop
    pub fn effective_softtabstop(&self) -> usize {
        match self.softtabstop.cmp(&0) {
            std::cmp::Ordering::Less => self.effective_shiftwidth(),
            std::cmp::Ordering::Equal => self.effective_tabstop(),
            std::cmp::Ordering::Greater => self.softtabstop as usize,
        }
    }
}

/// Which tier of a **buffer-** or **window-local** option a `:set`-family command
/// writes — vim's global-local model. Such an option carries a per-instance *local*
/// value and a *global* value ([`Editor::buf_opts_global`] / [`Editor::win_opts_global`]);
/// the command word picks which of the two the write lands on.
///
/// Global-scope options have a single value and ignore this. For buffers the global value
/// is a **seed**: every newly created buffer is born from it. For windows it is not — a
/// split copies the window it came from, as in vim — so there it is what `:setglobal` /
/// `vim.go` read and write, and what seeds a window minted with no source to copy (a
/// dock, the quickfix tab). A handful of buffer options carry no tier at all; see
/// [`has_global_tier`].
///
/// [`Editor::buf_opts_global`]: crate::Editor
/// [`Editor::win_opts_global`]: crate::Editor
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetScope {
    /// `:set` — write the global value **and** the current buffer's local, as vim does.
    Both,
    /// `:setlocal` — write only the current buffer's local value.
    Local,
    /// `:setglobal` — write only the global value; the current buffer keeps its own.
    Global,
}

impl SetScope {
    /// Whether this write reaches the current buffer's own value.
    pub fn writes_local(self) -> bool {
        matches!(self, SetScope::Both | SetScope::Local)
    }

    /// Whether this write reaches the global value new buffers are born from.
    pub fn writes_global(self) -> bool {
        matches!(self, SetScope::Both | SetScope::Global)
    }

    /// The command word, for the error a scope-less option echoes.
    pub fn as_cmd(self) -> &'static str {
        match self {
            SetScope::Both => ":set",
            SetScope::Local => ":setlocal",
            SetScope::Global => ":setglobal",
        }
    }
}

/// What a `:set` token does to a boolean option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetOp {
    On,
    Off,
    Toggle,
    Query,
}

/// What a `:set` token does to a number-valued option (e.g. `tabstop=4`,
/// `tabstop?`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumOp {
    /// `name=value` — assign the parsed value. Signed so `softtabstop`'s `-1`
    /// "follow shiftwidth" sentinel parses; the editor validates per option.
    Set(i64),
    /// `name` / `name?` — echo the current value.
    Query,
}

/// What a `:set` token does to a string-valued option (e.g. `statusline=%f`,
/// `statusline?`, `statusline&`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrOp {
    /// `name=value` — assign the (already unescaped) value.
    Set(String),
    /// `name` / `name?` — echo the current value.
    Query,
    /// `name&` — reset to the option's default (empty for `statusline`).
    Reset,
}

/// A single resolved `:set` token: which canonical option, and the operation —
/// boolean toggles ([`SetOp`]), numeric assignments ([`NumOp`]), or string
/// assignments ([`StrOp`]) — depending on the option's kind. Not `Copy` since
/// [`SetCmd::Str`] owns its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetCmd {
    Bool { name: &'static str, op: SetOp },
    Num { name: &'static str, op: NumOp },
    Str { name: &'static str, op: StrOp },
}

/// Whether a canonical option carries a boolean, a number, or a string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptKind {
    Bool,
    Num,
    Str,
}

impl OptKind {
    /// A stable lowercase tag (`"bool"` / `"number"` / `"string"`) for the catalog
    /// API — what `:set` completion shows and what `btv._options_catalog()` exposes.
    pub fn as_str(self) -> &'static str {
        match self {
            OptKind::Bool => "bool",
            OptKind::Num => "number",
            OptKind::Str => "string",
        }
    }
}

/// Which scope an option lives in: a global editor setting, a window-local, or a
/// buffer-local. Shown alongside the option's help in `:set` completion so the
/// reader knows whether `:setlocal` matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptScope {
    Global,
    Window,
    Buffer,
}

impl OptScope {
    pub fn as_str(self) -> &'static str {
        match self {
            OptScope::Global => "global",
            OptScope::Window => "window",
            OptScope::Buffer => "buffer",
        }
    }
}

/// Static documentation for one settable option — the single source of truth for
/// "what options exist", their abbreviations, value kinds, scopes, and one-line
/// help. [`canonical`] resolves names/abbreviations against this table, and
/// [`options_catalog`] hands it to `:set` command-line completion (so the option
/// list and its docs can never drift from what `:set` actually accepts).
#[derive(Debug, Clone, Copy)]
pub struct OptionInfo {
    /// The canonical spelling (e.g. `"number"`).
    pub name: &'static str,
    /// The standard short form (e.g. `"nu"`), or `None` when there is none.
    pub abbrev: Option<&'static str>,
    /// Whether the value is a boolean, a number, or a string.
    pub kind: OptKind,
    /// Where the option lives (global / window-local / buffer-local).
    pub scope: OptScope,
    /// A one-line description shown in the `:set` completion docs pane.
    pub doc: &'static str,
}

/// The documented catalog of every settable option, grouped by scope. This is the
/// authoritative list — [`canonical`] and `:set` completion both read it.
static OPTIONS: &[OptionInfo] = {
    use OptKind::{Bool, Num, Str};
    use OptScope::{Buffer, Global, Window};
    &[
        // ---- Window-local --------------------------------------------------------
        OptionInfo {
            name: "number",
            abbrev: Some("nu"),
            kind: Bool,
            scope: Window,
            doc: "Show the absolute line number in front of each line.",
        },
        OptionInfo {
            name: "relativenumber",
            abbrev: Some("rnu"),
            kind: Bool,
            scope: Window,
            doc: "Show line numbers relative to the cursor line.",
        },
        OptionInfo {
            name: "cursorline",
            abbrev: Some("cul"),
            kind: Bool,
            scope: Window,
            doc: "Highlight the screen line the cursor is on.",
        },
        OptionInfo {
            name: "wrap",
            abbrev: None,
            kind: Bool,
            scope: Window,
            doc: "Wrap long lines to the window width instead of scrolling off-screen.",
        },
        OptionInfo {
            name: "foldenable",
            abbrev: Some("fen"),
            kind: Bool,
            scope: Window,
            doc: "Display closed folds collapsed; off shows every line.",
        },
        OptionInfo {
            name: "foldcolumn",
            abbrev: Some("fdc"),
            kind: Num,
            scope: Window,
            doc: "Width of the gutter column that shows fold markers.",
        },
        OptionInfo {
            name: "foldlevel",
            abbrev: Some("fdl"),
            kind: Num,
            scope: Window,
            doc: "Folds deeper than this display closed; 0 closes all.",
        },
        OptionInfo {
            name: "numberwidth",
            abbrev: Some("nuw"),
            kind: Num,
            scope: Window,
            doc: "Minimum number of columns reserved for the line-number column.",
        },
        OptionInfo {
            name: "signcolumn",
            abbrev: Some("scl"),
            kind: Str,
            scope: Window,
            doc: "When to draw the sign column: auto, yes, or no (with an optional width).",
        },
        OptionInfo {
            name: "linebreak",
            abbrev: Some("lbr"),
            kind: Bool,
            scope: Window,
            doc: "Wrap long lines at a blank instead of cutting a word in half.",
        },
        OptionInfo {
            name: "displaymotion",
            abbrev: Some("dmo"),
            kind: Bool,
            scope: Window,
            doc: "Move j/k and scroll by display row on wrapped lines (gj/gk, smoothscroll).",
        },
        OptionInfo {
            name: "breakindent",
            abbrev: Some("bri"),
            kind: Bool,
            scope: Window,
            doc: "Indent wrapped lines to line up with the start of the line.",
        },
        OptionInfo {
            name: "showbreak",
            abbrev: Some("sbr"),
            kind: Str,
            scope: Window,
            doc: "String shown at the start of each wrapped (continuation) line.",
        },
        OptionInfo {
            name: "breakindentopt",
            abbrev: Some("briopt"),
            kind: Str,
            scope: Window,
            doc: "Tuning for 'breakindent' (e.g. shift:n, min:n, sbr).",
        },
        OptionInfo {
            name: "fillchars",
            abbrev: Some("fcs"),
            kind: Str,
            scope: Window,
            doc: "Characters used to fill status lines and the end-of-buffer area.",
        },
        OptionInfo {
            name: "list",
            abbrev: None,
            kind: Bool,
            scope: Window,
            doc: "Draw tabs, trailing blanks and other invisible characters visibly.",
        },
        OptionInfo {
            name: "listchars",
            abbrev: Some("lcs"),
            kind: Str,
            scope: Window,
            doc: "Glyphs 'list' draws, as key:chars pairs (tab, space, trail, eol, …).",
        },
        OptionInfo {
            name: "padding",
            abbrev: Some("pad"),
            kind: Str,
            scope: Window,
            doc: "Per-window content margin, CSS shorthand (bemtvi extension).",
        },
        OptionInfo {
            name: "sidescroll",
            abbrev: Some("ss"),
            kind: Num,
            scope: Window,
            doc: "Minimum number of columns to scroll horizontally at a time.",
        },
        OptionInfo {
            name: "sidescrolloff",
            abbrev: Some("siso"),
            kind: Num,
            scope: Window,
            doc: "Minimum columns to keep to the left and right of the cursor.",
        },
        OptionInfo {
            name: "scrolloff",
            abbrev: Some("so"),
            kind: Num,
            scope: Window,
            doc: "Minimum screen lines to keep above and below the cursor.",
        },
        OptionInfo {
            name: "colorcolumn",
            abbrev: Some("cc"),
            kind: Str,
            scope: Window,
            doc: "Comma-separated text columns to highlight (a vertical ruler).",
        },
        OptionInfo {
            name: "winhighlight",
            abbrev: Some("winhl"),
            kind: Str,
            scope: Window,
            doc: "Per-window highlight-group remap, e.g. \"Normal:NormalSB\".",
        },
        // ---- Buffer-local --------------------------------------------------------
        OptionInfo {
            name: "tabstop",
            abbrev: Some("ts"),
            kind: Num,
            scope: Buffer,
            doc: "Number of spaces a <Tab> in the file is displayed as.",
        },
        OptionInfo {
            name: "shiftwidth",
            abbrev: Some("sw"),
            kind: Num,
            scope: Buffer,
            doc: "Number of spaces used for each step of (auto)indent.",
        },
        OptionInfo {
            name: "softtabstop",
            abbrev: Some("sts"),
            kind: Num,
            scope: Buffer,
            doc: "Spaces a <Tab> feels like while editing (-1 follows 'shiftwidth').",
        },
        OptionInfo {
            name: "expandtab",
            abbrev: Some("et"),
            kind: Bool,
            scope: Buffer,
            doc: "Insert spaces instead of a real <Tab> character.",
        },
        OptionInfo {
            name: "autoindent",
            abbrev: Some("ai"),
            kind: Bool,
            scope: Buffer,
            doc: "Copy the indent of the previous line onto a new line.",
        },
        OptionInfo {
            name: "smartindent",
            abbrev: Some("si"),
            kind: Bool,
            scope: Buffer,
            doc: "Bracket-aware autoindent: deeper after { ( [, dedent on closers.",
        },
        OptionInfo {
            name: "autopairs",
            abbrev: None,
            kind: Bool,
            scope: Buffer,
            doc: "Auto-close and pair-edit brackets and quotes: ( [ { ' \".",
        },
        OptionInfo {
            name: "indentemptylines",
            abbrev: Some("iel"),
            kind: Bool,
            scope: Buffer,
            doc: "Let = indent blank lines instead of clearing them to column 0.",
        },
        OptionInfo {
            name: "regexsyntax",
            abbrev: Some("rxs"),
            kind: Str,
            scope: Buffer,
            doc: "Regex dialect for search and substitute: pcre or vim.",
        },
        OptionInfo {
            name: "fileencoding",
            abbrev: Some("fenc"),
            kind: Str,
            scope: Buffer,
            doc: "Character encoding written when the buffer is saved.",
        },
        OptionInfo {
            name: "bomb",
            abbrev: None,
            kind: Bool,
            scope: Buffer,
            doc: "Write a byte-order mark (BOM) at the start of the file.",
        },
        OptionInfo {
            name: "fileformat",
            abbrev: Some("ff"),
            kind: Str,
            scope: Buffer,
            doc: "Line-ending style written when saved: unix, dos, or mac.",
        },
        OptionInfo {
            name: "endofline",
            abbrev: Some("eol"),
            kind: Bool,
            scope: Buffer,
            doc: "Whether the file's last line ends with a line break.",
        },
        OptionInfo {
            name: "fixendofline",
            abbrev: Some("fixeol"),
            kind: Bool,
            scope: Buffer,
            doc: "Add a missing line break to the last line when writing.",
        },
        OptionInfo {
            name: "modifiable",
            abbrev: Some("ma"),
            kind: Bool,
            scope: Buffer,
            doc: "Allow the buffer's contents to be changed.",
        },
        OptionInfo {
            name: "foldmethod",
            abbrev: Some("fdm"),
            kind: Str,
            scope: Buffer,
            doc: "How folds are defined: manual, indent, expr, or marker.",
        },
        OptionInfo {
            name: "foldexpr",
            abbrev: Some("fde"),
            kind: Str,
            scope: Buffer,
            doc: "Expression folds are computed by (foldmethod=expr).",
        },
        OptionInfo {
            name: "foldmarker",
            abbrev: Some("fmr"),
            kind: Str,
            scope: Buffer,
            doc: "The start,end marker pair for foldmethod=marker.",
        },
        OptionInfo {
            name: "foldnestmax",
            abbrev: Some("fdn"),
            kind: Num,
            scope: Buffer,
            doc: "Maximum nesting depth for computed (indent) folds.",
        },
        OptionInfo {
            name: "foldminlines",
            abbrev: Some("fml"),
            kind: Num,
            scope: Buffer,
            doc: "Minimum line span for a fold to display closed.",
        },
        OptionInfo {
            name: "undolevels",
            abbrev: Some("ul"),
            kind: Num,
            scope: Buffer,
            doc: "How many undo states the history keeps (-1 records none).",
        },
        OptionInfo {
            name: "filetype",
            abbrev: Some("ft"),
            kind: Str,
            scope: Buffer,
            doc: "The buffer's filetype; drives syntax, indent, and plugins.",
        },
        OptionInfo {
            name: "commentstring",
            abbrev: Some("cms"),
            kind: Str,
            scope: Buffer,
            doc: "Template for a line comment, where %s is the comment text.",
        },
        OptionInfo {
            name: "ts_highlight",
            abbrev: None,
            kind: Bool,
            scope: Buffer,
            doc: "Enable tree-sitter highlighting for this buffer.",
        },
        // ---- Global --------------------------------------------------------------
        OptionInfo {
            name: "ignorecase",
            abbrev: Some("ic"),
            kind: Bool,
            scope: Global,
            doc: "Ignore case when searching.",
        },
        OptionInfo {
            name: "smartcase",
            abbrev: Some("scs"),
            kind: Bool,
            scope: Global,
            doc: "Override 'ignorecase' when the search pattern has uppercase.",
        },
        OptionInfo {
            name: "wrapscan",
            abbrev: Some("ws"),
            kind: Bool,
            scope: Global,
            doc: "Searches wrap around the end of the file.",
        },
        OptionInfo {
            name: "hlsearch",
            abbrev: Some("hls"),
            kind: Bool,
            scope: Global,
            doc: "Highlight all matches of the last search pattern.",
        },
        OptionInfo {
            name: "incsearch",
            abbrev: Some("is"),
            kind: Bool,
            scope: Global,
            doc: "Show where the search pattern matches as you type it (also \
                  previews a `:s` / `:g` pattern on its command line).",
        },
        OptionInfo {
            name: "autoread",
            abbrev: Some("ar"),
            kind: Bool,
            scope: Global,
            doc: "Reread a file when it changes on disk and was not modified here.",
        },
        OptionInfo {
            name: "indentdetect",
            abbrev: Some("idt"),
            kind: Bool,
            scope: Global,
            doc: "Let an opened file's own indentation set 'expandtab' and 'shiftwidth'.",
        },
        OptionInfo {
            name: "imagepreview",
            abbrev: Some("imgp"),
            kind: Bool,
            scope: Global,
            doc: "Render image files as images instead of raw bytes.",
        },
        OptionInfo {
            name: "modeless",
            abbrev: Some("nm"),
            kind: Bool,
            scope: Global,
            doc: "Edit like a GUI editor: type to insert, no Normal mode (GUI and web only).",
        },
        OptionInfo {
            name: "httphost",
            abbrev: None,
            kind: Str,
            scope: Global,
            doc: "Interface btv.http plugin mounts listen on; 0.0.0.0 exposes them to the LAN.",
        },
        OptionInfo {
            name: "httpport",
            abbrev: None,
            kind: Num,
            scope: Global,
            doc: "Port btv.http plugin mounts listen on; 0 picks a free one.",
        },
        OptionInfo {
            name: "showtabline",
            abbrev: Some("stal"),
            kind: Num,
            scope: Global,
            doc: "When to show the tab line: 0 never, 1 when >1 tab, 2 always.",
        },
        OptionInfo {
            name: "laststatus",
            abbrev: Some("ls"),
            kind: Num,
            scope: Global,
            doc: "When to show the status line: 0 never, 1 when >1, 2 always, 3 global.",
        },
        OptionInfo {
            name: "cmdheight",
            abbrev: Some("ch"),
            kind: Num,
            scope: Global,
            doc: "Rows the command line keeps: 1, or 0 to show it only while in use.",
        },
        OptionInfo {
            name: "pummaxwidth",
            abbrev: Some("pmw"),
            kind: Num,
            scope: Global,
            doc: "Maximum width of the popup menu in columns; 0 is no maximum.",
        },
        OptionInfo {
            name: "report",
            abbrev: None,
            kind: Num,
            scope: Global,
            doc: "Report a message when a command changes more than this many lines.",
        },
        OptionInfo {
            name: "showcmd",
            abbrev: Some("sc"),
            kind: Bool,
            scope: Global,
            doc: "Show the partly-typed command (or the selection size) in the last line.",
        },
        OptionInfo {
            name: "statusline",
            abbrev: Some("stl"),
            kind: Str,
            scope: Global,
            doc: "Format string controlling the status line's contents.",
        },
        OptionInfo {
            name: "tabline",
            abbrev: Some("tal"),
            kind: Str,
            scope: Global,
            doc: "Format string controlling the tab line's contents.",
        },
        OptionInfo {
            name: "guifont",
            abbrev: Some("gfn"),
            kind: Str,
            scope: Global,
            doc: "Font and size used by GUI clients (e.g. \"Iosevka:h14\").",
        },
        OptionInfo {
            name: "guiglyphoverflow",
            abbrev: None,
            kind: Str,
            scope: Global,
            doc: "When a square one-cell glyph (a Nerd Font icon) may render at full \
                  size over the next cell: never, always, when-followed-by-space.",
        },
        OptionInfo {
            name: "guimaximize",
            abbrev: None,
            kind: Str,
            scope: Global,
            doc: "Whether the GUI's window opens maximized: remember (as it was when \
                  the GUI last closed), always, never.",
        },
        OptionInfo {
            name: "guiposition",
            abbrev: None,
            kind: Str,
            scope: Global,
            doc: "Where the GUI's window opens: remember (where it was when the GUI \
                  last closed), centered.",
        },
        OptionInfo {
            name: "guisize",
            abbrev: None,
            kind: Str,
            scope: Global,
            doc: "How large the GUI's window opens: remember (as it was when the GUI \
                  last closed), or a share of its screen, e.g. 60%x70%.",
        },
        OptionInfo {
            name: "guiopacity",
            abbrev: None,
            kind: Num,
            scope: Global,
            doc: "Opacity (0-100) of the GUI's Normal background; below 100 the                   window's backdrop (Mica, macOS vibrancy) shows through.",
        },
        OptionInfo {
            name: "guihlopacity",
            abbrev: None,
            kind: Num,
            scope: Global,
            doc: "Opacity (0-100) of the GUI's other backgrounds (selections, status                   lines, floats, ...); a float shows only the backdrop behind it.",
        },
        OptionInfo {
            name: "imdisable",
            abbrev: Some("imd"),
            kind: Bool,
            scope: Global,
            doc: "Keep the GUI's input method (IME) off.",
        },
        OptionInfo {
            name: "mouse",
            abbrev: None,
            kind: Str,
            scope: Global,
            doc: "Modes in which the mouse is enabled (e.g. a for all).",
        },
        OptionInfo {
            name: "mousemodel",
            abbrev: Some("mousem"),
            kind: Str,
            scope: Global,
            doc: "What the mouse buttons do: popup, popup_setpos, or extend.",
        },
        OptionInfo {
            name: "mousescroll",
            abbrev: None,
            kind: Str,
            scope: Global,
            doc: "Lines/columns scrolled per mouse-wheel step (ver:n,hor:n).",
        },
        OptionInfo {
            name: "mousetime",
            abbrev: Some("mouset"),
            kind: Num,
            scope: Global,
            doc: "Maximum time in ms between clicks for a multi-click.",
        },
        OptionInfo {
            name: "timeout",
            abbrev: Some("to"),
            kind: Bool,
            scope: Global,
            doc: "Wait timeoutlen for a mapped sequence to complete (off: forever).",
        },
        OptionInfo {
            name: "timeoutlen",
            abbrev: Some("tm"),
            kind: Num,
            scope: Global,
            doc: "Time in ms to wait for a mapped sequence to complete.",
        },
        OptionInfo {
            name: "fileencodings",
            abbrev: Some("fencs"),
            kind: Str,
            scope: Global,
            doc: "Encodings tried, in order, when reading a file.",
        },
        OptionInfo {
            name: "scrollanim",
            abbrev: Some("sca"),
            kind: Bool,
            scope: Global,
            doc: "Animate scrolling smoothly instead of jumping.",
        },
        OptionInfo {
            name: "scrollanimduration",
            abbrev: Some("scad"),
            kind: Num,
            scope: Global,
            doc: "Duration in ms of a smooth-scroll animation.",
        },
        OptionInfo {
            name: "scrollback",
            abbrev: Some("scbk"),
            kind: Num,
            scope: Global,
            doc: "Maximum number of lines kept in a terminal buffer's scrollback.",
        },
        OptionInfo {
            name: "history",
            abbrev: Some("hi"),
            kind: Num,
            scope: Global,
            doc: "Maximum number of entries kept in each command-line / search history ring.",
        },
        OptionInfo {
            name: "persisthistory",
            abbrev: Some("phisto"),
            kind: Str,
            scope: Global,
            doc: "Where command-line / search history persists: none, workspace, global (comma list).",
        },
        OptionInfo {
            name: "background",
            abbrev: Some("bg"),
            kind: Str,
            scope: Global,
            doc: "Whether the colorscheme uses its light or dark palette; changing it reloads the scheme.",
        },
        OptionInfo {
            name: "errorformat",
            abbrev: Some("efm"),
            kind: Str,
            scope: Global,
            doc: "Scanf-like patterns used to parse :make / quickfix output.",
        },
        OptionInfo {
            name: "switchbuf",
            abbrev: Some("swb"),
            kind: Str,
            scope: Global,
            doc: "How a jump picks its window (useopen, usetab, split, …).",
        },
        OptionInfo {
            name: "makeprg",
            abbrev: Some("mp"),
            kind: Str,
            scope: Global,
            doc: "Program run by :make.",
        },
        OptionInfo {
            name: "grepprg",
            abbrev: Some("gp"),
            kind: Str,
            scope: Global,
            doc: "Program run by :grep.",
        },
        OptionInfo {
            name: "grepformat",
            abbrev: Some("gfm"),
            kind: Str,
            scope: Global,
            doc: "Format of :grep output (like 'errorformat').",
        },
        OptionInfo {
            name: "qfdock",
            abbrev: Some("qfd"),
            kind: Bool,
            scope: Global,
            doc: "Open quickfix/loclist as bottom-dock tabs (bemtvi) vs a split (vim).",
        },
        OptionInfo {
            name: "bdclosetab",
            abbrev: Some("bdct"),
            kind: Bool,
            scope: Global,
            doc: "Closing a tab's last buffer with :bd closes the tab (bemtvi).",
        },
        OptionInfo {
            name: "relativesplits",
            abbrev: None,
            kind: Bool,
            scope: Global,
            doc: "Save session split sizes as proportional % (scale with the terminal).",
        },
        OptionInfo {
            name: "relativedocks",
            abbrev: None,
            kind: Bool,
            scope: Global,
            doc: "Save session dock sizes as % of the screen (vs absolute cells).",
        },
        OptionInfo {
            name: "equalalways",
            abbrev: Some("ea"),
            kind: Bool,
            scope: Global,
            doc: "Opening/closing a window re-equalizes all windows to even sizes.",
        },
        OptionInfo {
            name: "workspacepersistunnamed",
            abbrev: None,
            kind: Bool,
            scope: Global,
            doc: "Persist modified [No Name] buffers (with contents) in a workspace session.",
        },
    ]
};

/// bemtvi's own spellings for options whose vim name says little about what they do,
/// as `(alias, canonical)`. An alias is accepted everywhere the canonical name is
/// (`:set`, its `no`/`inv` forms, `btv.wo`/`vim.o`), and unlike a vim abbreviation it
/// is offered as a completion of its own, since it is a name worth discovering.
const ALIASES: &[(&str, &str)] = &[
    // vim's `list` comes from ed's `l` (list) command, which printed a line with its
    // tabs and end shown.
    ("showwhitespace", "list"),
    ("whitespacechars", "listchars"),
];

impl OptionInfo {
    /// bemtvi's own alias for this option (see [`ALIASES`]), if it has one.
    pub fn alias(&self) -> Option<&'static str> {
        ALIASES
            .iter()
            .find(|(_, canon)| *canon == self.name)
            .map(|(alias, _)| *alias)
    }

    /// Whether `name` spells this option: its name, abbreviation or alias.
    fn spelled(&self, name: &str) -> bool {
        self.name == name || self.abbrev == Some(name) || self.alias() == Some(name)
    }
}

/// The documented option catalog — the single source of truth for what `:set`
/// accepts. `:set` command-line completion reads this to offer option names with
/// their docs; [`canonical`] resolves against it.
pub fn options_catalog() -> &'static [OptionInfo] {
    OPTIONS
}

/// Split a `:set` argument string into tokens on **unescaped** whitespace,
/// unescaping `\<char>` to `<char>` as it goes — vim's rule, so a value with
/// spaces (`statusline=%f\ %l`) stays one token with the spaces intact, and a
/// literal backslash is written `\\`. For an argument with no backslashes this
/// is exactly `split_whitespace` (each run of spaces/tabs separates tokens, with
/// no empty tokens), so existing `:set number rnu ts=4` parsing is unchanged.
pub(crate) fn split_set_args(args: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut had_char = false; // distinguishes "" (no token) from a real empty token
    let mut chars = args.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                // A backslash escapes the next char (kept literally); a trailing
                // backslash is dropped, matching vim.
                if let Some(n) = chars.next() {
                    cur.push(n);
                    had_char = true;
                }
            }
            c if c.is_whitespace() => {
                if had_char {
                    tokens.push(std::mem::take(&mut cur));
                    had_char = false;
                }
            }
            c => {
                cur.push(c);
                had_char = true;
            }
        }
    }
    if had_char {
        tokens.push(cur);
    }
    tokens
}

/// Resolve a single `:set` token (e.g. `number`, `nonu`, `rnu!`, `invnumber`,
/// `number?`, `tabstop=4`, `ts?`) into the canonical option name and the
/// operation it requests. Returns `None` for an unknown option, a malformed
/// value, or a prefix/suffix used on the wrong kind (e.g. `notabstop`,
/// `noexpandtab=2`).
///
/// The canonical name is resolved *before* the `no`/`inv` prefixes are tried,
/// so a real option name that happens to start with `no` (none yet, but vim has
/// them) is never mis-parsed as a negation.
pub fn resolve_set(tok: &str) -> Option<SetCmd> {
    // `name=value`: valid for a number or string option.
    if let Some((name, value)) = tok.split_once('=') {
        let (name, kind) = canonical(name)?;
        return match kind {
            OptKind::Num => {
                let value = value.trim().parse().ok()?;
                Some(SetCmd::Num {
                    name,
                    op: NumOp::Set(value),
                })
            }
            // The value reaches here already unescaped by the tokenizer (`\ ` →
            // space), so a statusline's spaces are intact. Kept verbatim (not
            // trimmed): leading/trailing spaces in a statusline are meaningful.
            OptKind::Str => Some(SetCmd::Str {
                name,
                op: StrOp::Set(value.to_string()),
            }),
            OptKind::Bool => None,
        };
    }
    if let Some(name) = tok.strip_suffix('?') {
        let (name, kind) = canonical(name)?;
        return Some(match kind {
            OptKind::Bool => SetCmd::Bool {
                name,
                op: SetOp::Query,
            },
            OptKind::Num => SetCmd::Num {
                name,
                op: NumOp::Query,
            },
            OptKind::Str => SetCmd::Str {
                name,
                op: StrOp::Query,
            },
        });
    }
    // `name&`: reset to the option's default. Only string options support it
    // today (the bool/num reset paths aren't wired); others fall through to
    // `None` (E518), as before.
    if let Some(name) = tok.strip_suffix('&') {
        let (name, kind) = canonical(name)?;
        return (kind == OptKind::Str).then_some(SetCmd::Str {
            name,
            op: StrOp::Reset,
        });
    }
    if let Some(name) = tok.strip_suffix('!') {
        // `!` toggles, which only makes sense for a boolean.
        let (name, kind) = canonical(name)?;
        return (kind == OptKind::Bool).then_some(SetCmd::Bool {
            name,
            op: SetOp::Toggle,
        });
    }
    if let Some((name, kind)) = canonical(tok) {
        return Some(match kind {
            // A bare boolean turns on; a bare number or string queries (vim shows
            // its value).
            OptKind::Bool => SetCmd::Bool {
                name,
                op: SetOp::On,
            },
            OptKind::Num => SetCmd::Num {
                name,
                op: NumOp::Query,
            },
            OptKind::Str => SetCmd::Str {
                name,
                op: StrOp::Query,
            },
        });
    }
    if let Some(name) = tok.strip_prefix("no") {
        let (name, kind) = canonical(name)?;
        return (kind == OptKind::Bool).then_some(SetCmd::Bool {
            name,
            op: SetOp::Off,
        });
    }
    if let Some(name) = tok.strip_prefix("inv") {
        let (name, kind) = canonical(name)?;
        return (kind == OptKind::Bool).then_some(SetCmd::Bool {
            name,
            op: SetOp::Toggle,
        });
    }
    None
}

/// Map an option name, its standard abbreviation or its alias to its canonical spelling and
/// kind by scanning the documented [`OPTIONS`] catalog (the single source of truth,
/// so the names `:set` accepts can never drift from the names it completes). The
/// table has ~55 entries, so the linear scan is a microsecond per `:set` token.
fn canonical(name: &str) -> Option<(&'static str, OptKind)> {
    OPTIONS
        .iter()
        .find(|o| o.spelled(name))
        .map(|o| (o.name, o.kind))
}

/// Check a value for one of the global string options that take a fixed vocabulary
/// (`'mouse'`, `'mousemodel'`, `'mousescroll'`, `'switchbuf'`), as `E474`. Any other
/// option passes: this only refuses what bemtvi would otherwise store and ignore.
pub fn check_enumerated(name: &str, value: &str) -> Result<(), String> {
    let bad = || Err(format!("E474: Invalid argument: {name}={value}"));
    match name {
        // A set of mode flags; `a` is all of them.
        "mouse" => {
            if value.chars().all(|c| "nvicta".contains(c)) {
                Ok(())
            } else {
                bad()
            }
        }
        "mousemodel" => match value {
            "extend" | "popup" | "popup_setpos" => Ok(()),
            _ => bad(),
        },
        // `ver:{n}` and `hor:{n}`, comma-separated.
        "mousescroll" => {
            let ok = value.split(',').all(|item| {
                item.split_once(':').is_some_and(|(dir, n)| {
                    matches!(dir, "ver" | "hor") && n.parse::<u32>().is_ok()
                })
            });
            if ok {
                Ok(())
            } else {
                bad()
            }
        }
        // A comma list; empty is valid (land in the current window).
        "switchbuf" => {
            let ok = value.is_empty()
                || value
                    .split(',')
                    .all(|e| matches!(e, "useopen" | "usetab" | "split" | "vsplit"));
            if ok {
                Ok(())
            } else {
                bad()
            }
        }
        _ => Ok(()),
    }
}
