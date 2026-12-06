use crate::support::*;

// ----- highlight registry (Phase 3): nvim_set_hl, links, captures, colorscheme

/// Resolve a highlight group via `nvim_get_hl(0, { name = group })`, returning
/// its concrete-style map (empty when the group is unstyled/absent).
async fn get_hl(rpc: &Rpc, group: &str) -> Vec<(Value, Value)> {
    get_hl_ns(rpc, 0, group).await
}

/// Resolve a highlight group in a specific namespace via
/// `nvim_get_hl(ns, { name = group })` (empty when absent in that namespace).
async fn get_hl_ns(rpc: &Rpc, ns: u64, group: &str) -> Vec<(Value, Value)> {
    let opts = Value::Map(vec![(Value::from("name"), Value::from(group))]);
    let result = rpc
        .request("nvim_get_hl", vec![Value::from(ns), opts])
        .await
        .expect("get_hl");
    match result {
        Value::Map(map) => map,
        _ => Vec::new(),
    }
}

/// Resolve a treesitter capture name through the `@`-group fallback chain;
/// `None` when nothing in the registry matches.
async fn resolve_capture(rpc: &Rpc, capture: &str) -> Option<Vec<(Value, Value)>> {
    let result = rpc
        .request("bemtvi_resolve_capture", vec![Value::from(capture)])
        .await
        .expect("resolve_capture");
    match result {
        Value::Map(map) => Some(map),
        _ => None,
    }
}

/// Whether a boolean attribute (`bold`, `italic`, …) is set in a style map.
fn hl_flag(map: &[(Value, Value)], key: &str) -> bool {
    map.iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .and_then(|(_, v)| v.as_bool())
        .unwrap_or(false)
}

/// WCAG relative luminance (0.0–1.0) of an `0xRRGGBB` color.
fn luminance(rgb: u64) -> f64 {
    let chan = |c: u64| {
        let s = (c & 0xff) as f64 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * chan(rgb >> 16) + 0.7152 * chan(rgb >> 8) + 0.0722 * chan(rgb)
}

/// WCAG contrast ratio (1.0–21.0) between two `0xRRGGBB` colors.
fn contrast(a: u64, b: u64) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = (la.max(lb), la.min(lb));
    (hi + 0.05) / (lo + 0.05)
}

#[tokio::test]
async fn bundled_schemes_completion_match_is_visible_on_the_selected_row() {
    // Regression: in every bundled scheme the fuzzy-match accent must stay
    // readable on a *selected* completion/picker row. The clients paint the
    // selected row with `PmenuSel`'s bg and overdraw the matched characters with
    // the match accent (the `CmpItemAbbrMatch` → `Special` chain, resolving to
    // `Special` here). If those two colors have near-identical luminance the
    // matched letters vanish into the selection background.
    for scheme in ["bemtvi", "neutral"] {
        let dir = temp_dir(&format!("{scheme}_scheme_match"));
        let init = format!("vim.cmd.colorscheme('{scheme}')\n");
        let (rpc, _incoming) = start_with_config(&dir, &init).await;

        let sel_bg = hl_color(&get_hl(&rpc, "PmenuSel").await, "bg").expect("PmenuSel bg");
        // The completion popup's match accent: `CmpItemAbbrMatch`, else `Special`.
        let mut accent = get_hl(&rpc, "CmpItemAbbrMatch").await;
        if accent.is_empty() {
            accent = get_hl(&rpc, "Special").await;
        }
        let match_fg = hl_color(&accent, "fg").expect("match accent fg");

        let ratio = contrast(match_fg, sel_bg);
        assert!(
            ratio >= 2.0,
            "{scheme}: matched chars (fg {match_fg:06x}) must stand out from the \
             selected-row bg ({sel_bg:06x}); WCAG contrast was only {ratio:.2}"
        );
    }
}

#[tokio::test]
async fn nvim_set_hl_stores_resolved_colors_and_attrs() {
    // catppuccin-mocha-ish: Normal carries fg+bg, Comment fg+italic. The
    // registry stores them and nvim_get_hl reads them back as RGB ints + flags.
    let dir = temp_dir("hlset");
    let (rpc, _incoming) = start_with_config(
        &dir,
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4', bg = '#1e1e2e' })\n\
         vim.api.nvim_set_hl(0, 'Comment', { fg = '#6c7086', italic = true })\n",
    )
    .await;
    let normal = get_hl(&rpc, "Normal").await;
    assert_eq!(hl_color(&normal, "fg"), Some(hex("cdd6f4")));
    assert_eq!(hl_color(&normal, "bg"), Some(hex("1e1e2e")));
    let comment = get_hl(&rpc, "Comment").await;
    assert_eq!(hl_color(&comment, "fg"), Some(hex("6c7086")));
    assert!(hl_flag(&comment, "italic"), "Comment should be italic");
}

#[tokio::test]
async fn nonzero_namespace_set_hl_does_not_clobber_global() {
    // `nvim_set_hl(ns, name, opts)` with `ns != 0` defines the group *in that
    // namespace* — it must not fold into / overwrite the global (ns 0) table.
    // A plugin that sets `Normal` in its own namespace must leave the
    // colorscheme's global `Normal` intact, and the namespaced definition must
    // be readable back via `nvim_get_hl(ns, ...)`.
    let dir = temp_dir("hlns");
    let (rpc, _incoming) = start_with_config(
        &dir,
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4', bg = '#1e1e2e' })\n\
         vim.api.nvim_set_hl(0, 'Comment', { fg = '#6c7086' })\n\
         vim.api.nvim_set_hl(5, 'Normal', { fg = '#f38ba8', bg = '#11111b' })\n",
    )
    .await;
    // The global Normal is untouched by the ns-5 write.
    let global = get_hl_ns(&rpc, 0, "Normal").await;
    assert_eq!(hl_color(&global, "fg"), Some(hex("cdd6f4")));
    assert_eq!(hl_color(&global, "bg"), Some(hex("1e1e2e")));
    // Namespace 5 carries its own Normal.
    let ns5 = get_hl_ns(&rpc, 5, "Normal").await;
    assert_eq!(hl_color(&ns5, "fg"), Some(hex("f38ba8")));
    assert_eq!(hl_color(&ns5, "bg"), Some(hex("11111b")));
    // A group defined only in the global table is *not* visible from ns 5: a
    // namespace read returns that namespace's own table (neovim's render-time
    // fallback to the global table is a separate mechanism).
    assert!(
        get_hl_ns(&rpc, 5, "Comment").await.is_empty(),
        "an undefined group in ns 5 reads empty, not the global def"
    );
}

#[tokio::test]
async fn nonzero_namespace_visible_to_lua_get_hl() {
    // The Lua-side `vim.api.nvim_get_hl(ns, ...)` (backed by the Rust→Lua
    // mirror) must also be namespace-aware: reading ns 0 sees the global
    // `Normal`, reading ns 5 sees the namespaced one, with no cross-contamination.
    let dir = temp_dir("hlnslua");
    let (rpc, _incoming) = start_with_config(
        &dir,
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4' })\n\
         vim.api.nvim_set_hl(5, 'Normal', { fg = '#f38ba8' })\n",
    )
    .await;
    assert_eq!(
        exec_lua(
            &rpc,
            "return vim.api.nvim_get_hl(0, { name = 'Normal' }).fg"
        )
        .await
        .as_u64(),
        Some(hex("cdd6f4")),
        "Lua nvim_get_hl(0, ...) reads the global Normal"
    );
    assert_eq!(
        exec_lua(
            &rpc,
            "return vim.api.nvim_get_hl(5, { name = 'Normal' }).fg"
        )
        .await
        .as_u64(),
        Some(hex("f38ba8")),
        "Lua nvim_get_hl(5, ...) reads the namespaced Normal"
    );
}

#[tokio::test]
async fn nvim_get_hl_follows_links_to_the_target_color() {
    // `@keyword` is a pure link to `Keyword`; resolving it must yield Keyword's
    // concrete color and attributes, not an empty alias.
    let dir = temp_dir("hllink");
    let (rpc, _incoming) = start_with_config(
        &dir,
        "vim.api.nvim_set_hl(0, 'Keyword', { fg = '#cba6f7', bold = true })\n\
         vim.api.nvim_set_hl(0, '@keyword', { link = 'Keyword' })\n",
    )
    .await;
    let kw = get_hl(&rpc, "@keyword").await;
    assert_eq!(hl_color(&kw, "fg"), Some(hex("cba6f7")));
    assert!(
        hl_flag(&kw, "bold"),
        "linked group inherits the target's bold"
    );
}

#[tokio::test]
async fn capture_resolves_through_the_group_fallback_chain() {
    // Only the broad groups are themed; specific captures must fall through to
    // them. `string` -> String (green); `function.call` -> @function.call ->
    // @function -> Function (blue); an unknown capture resolves to nothing.
    let dir = temp_dir("capfb");
    let (rpc, _incoming) = start_with_config(
        &dir,
        "vim.api.nvim_set_hl(0, 'String', { fg = '#a6e3a1' })\n\
         vim.api.nvim_set_hl(0, 'Function', { fg = '#89b4fa' })\n",
    )
    .await;
    let string = resolve_capture(&rpc, "string")
        .await
        .expect("string resolves");
    assert_eq!(hl_color(&string, "fg"), Some(hex("a6e3a1")));
    let call = resolve_capture(&rpc, "function.call")
        .await
        .expect("function.call resolves via fallback");
    assert_eq!(hl_color(&call, "fg"), Some(hex("89b4fa")));
    assert!(
        resolve_capture(&rpc, "frobnicate").await.is_none(),
        "an unknown capture has no resolved style"
    );
}

#[tokio::test]
async fn colorscheme_sources_the_file_and_fires_the_autocmd() {
    // `:colorscheme cat` must source colors/cat.lua (populating the registry)
    // and fire the ColorScheme autocmd registered in init.lua.
    let dir = temp_dir("colo");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4', bg = '#1e1e2e' })\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(
        &dir,
        "vim.api.nvim_create_autocmd('ColorScheme', \
           { pattern = 'cat', callback = function(o) print('themed:' .. o.match) end })\n",
    )
    .await;
    let map = redraw_after(&rpc, &mut incoming, ":colorscheme cat<CR>").await;
    assert_eq!(
        field(&map, "message").and_then(Value::as_str),
        Some("themed:cat"),
        "the ColorScheme autocmd should fire with the scheme name"
    );
    let normal = get_hl(&rpc, "Normal").await;
    assert_eq!(hl_color(&normal, "fg"), Some(hex("cdd6f4")));
    assert_eq!(hl_color(&normal, "bg"), Some(hex("1e1e2e")));
}

#[tokio::test]
async fn a_colorscheme_keeps_the_name_it_gave_itself() {
    // `g:colors_name` belongs to the colorscheme, not to the `:colorscheme`
    // argument. A theme with flavours writes the flavour it actually loaded
    // (catppuccin: `:colorscheme catppuccin` -> `catppuccin-mocha`), and plugins
    // key off that name — bemtvi-line looks up `lualine/themes/<colors_name>.lua`,
    // so overwriting it with the typed name silently costs the theme its own
    // statusline palette. Neovim never assigns it; the scheme's own script does.
    let dir = temp_dir("colo_name");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4' })\n\
         vim.g.colors_name = 'cat-mocha'\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "").await;
    feed(&rpc, ":colorscheme cat<CR>");
    assert_eq!(
        exec_lua(&rpc, "return vim.g.colors_name").await.as_str(),
        Some("cat-mocha"),
        "the flavour the scheme recorded must survive the load"
    );
    // …and the query form reports that, not what was typed.
    let map = redraw_after(&rpc, &mut incoming, ":colorscheme<CR>").await;
    assert_eq!(
        field(&map, "message").and_then(Value::as_str),
        Some("cat-mocha")
    );
}

#[tokio::test]
async fn a_colorscheme_that_names_nothing_takes_the_typed_name() {
    // A scheme that never writes `g:colors_name` (every bundled one, and any
    // minimal file) still has to be reportable and re-loadable, so the requested
    // name stands in. Without it `:colorscheme` would answer `default` right
    // after a successful load, and the attach-time default-scheme guard
    // (`dispatch.rs`, which skips when a scheme is already recorded) would
    // re-theme over the user's choice.
    let dir = temp_dir("colo_unnamed");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("plain.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4' })\n",
    )
    .expect("write colorscheme");
    let (rpc, _incoming) = start_with_config(&dir, "").await;
    feed(&rpc, ":colorscheme plain<CR>");
    assert_eq!(
        exec_lua(&rpc, "return vim.g.colors_name").await.as_str(),
        Some("plain"),
    );
}

#[tokio::test]
async fn reloading_a_flavoured_colorscheme_keeps_the_flavour() {
    // Loading the same scheme twice must not drift: the second load starts with
    // the flavour already recorded, and the scheme writes the same value again —
    // a "did the value change?" test would read that as "the scheme named
    // nothing" and fall back to the typed name.
    let dir = temp_dir("colo_reload");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.g.colors_name = 'cat-mocha'\n",
    )
    .expect("write colorscheme");
    let (rpc, _incoming) = start_with_config(&dir, "").await;
    feed(&rpc, ":colorscheme cat<CR>");
    feed(&rpc, ":colorscheme cat<CR>");
    assert_eq!(
        exec_lua(&rpc, "return vim.g.colors_name").await.as_str(),
        Some("cat-mocha"),
    );
}

#[tokio::test]
async fn init_lua_colorscheme_themes_the_first_frame() {
    // A colorscheme loaded from init.lua must be in effect before the first
    // frame is served — so the startup redraw already carries resolved chrome,
    // not bare defaults. (The real-plugin version of this is the Tier-3 PTY
    // test `catppuccin_repaints_the_editor_in_truecolor`.)
    let dir = temp_dir("startup_theme");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4', bg = '#1e1e2e' })\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "vim.cmd.colorscheme('cat')\n").await;

    // The startup frame's `chrome.normal` indexes a `styles` entry carrying
    // catppuccin's base background — i.e. the theme painted the very first frame.
    let map = redraw_after(&rpc, &mut incoming, "").await;
    let normal_id = field(&map, "chrome")
        .and_then(|c| chrome_id(c, "normal"))
        .expect("Normal resolved in the startup frame's chrome");
    let styles = field(&map, "styles")
        .and_then(Value::as_array)
        .expect("styles palette");
    let normal = match &styles[normal_id] {
        Value::Map(m) => m.as_slice(),
        _ => panic!("style entry is not a map"),
    };
    assert_eq!(hl_color(normal, "bg"), Some(hex("1e1e2e")));
    assert_eq!(hl_color(normal, "fg"), Some(hex("cdd6f4")));
}

#[tokio::test]
async fn float_chrome_groups_resolve_into_the_frame_chrome() {
    // The float highlight groups (FloatBorder / NormalFloat / FloatTitle) a
    // colorscheme defines must reach the client as resolved chrome styles, the
    // same way Normal does — otherwise clients fall back to a bare default and
    // float borders stay uncolored regardless of the theme.
    let dir = temp_dir("float_chrome");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.api.nvim_set_hl(0, 'FloatBorder', { fg = '#89b4fa', bg = '#181825' })\n\
         vim.api.nvim_set_hl(0, 'NormalFloat', { fg = '#cdd6f4', bg = '#181825' })\n\
         vim.api.nvim_set_hl(0, 'FloatTitle',  { fg = '#cba6f7', bg = '#181825' })\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "vim.cmd.colorscheme('cat')\n").await;

    let map = redraw_after(&rpc, &mut incoming, "").await;
    let chrome = field(&map, "chrome").expect("chrome map");
    let styles = field(&map, "styles")
        .and_then(Value::as_array)
        .expect("styles palette");
    let style_of = |key: &str| -> &[(Value, Value)] {
        let id = chrome_id(chrome, key).unwrap_or_else(|| panic!("{key} resolved in chrome"));
        match &styles[id] {
            Value::Map(m) => m.as_slice(),
            _ => panic!("style entry is not a map"),
        }
    };
    assert_eq!(
        hl_color(style_of("float_border"), "fg"),
        Some(hex("89b4fa"))
    );
    assert_eq!(
        hl_color(style_of("normal_float"), "bg"),
        Some(hex("181825"))
    );
    assert_eq!(hl_color(style_of("float_title"), "fg"), Some(hex("cba6f7")));
}

#[tokio::test]
async fn tabline_chrome_groups_resolve_into_the_frame_chrome() {
    // The tabline highlight groups (TabLine / TabLineSel / TabLineFill) a
    // colorscheme defines must reach the client as resolved chrome styles, the
    // same way StatusLine does — otherwise the built-in tabline falls back to the
    // status-line colors (or a bare default) and stays unthemed regardless of the
    // theme.
    let dir = temp_dir("tabline_chrome");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.api.nvim_set_hl(0, 'TabLine',     { fg = '#a6adc8', bg = '#181825' })\n\
         vim.api.nvim_set_hl(0, 'TabLineSel',  { fg = '#1e1e2e', bg = '#cba6f7' })\n\
         vim.api.nvim_set_hl(0, 'TabLineFill', { fg = '#6c7086', bg = '#11111b' })\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "vim.cmd.colorscheme('cat')\n").await;

    let map = redraw_after(&rpc, &mut incoming, "").await;
    let chrome = field(&map, "chrome").expect("chrome map");
    let styles = field(&map, "styles")
        .and_then(Value::as_array)
        .expect("styles palette");
    let style_of = |key: &str| -> &[(Value, Value)] {
        let id = chrome_id(chrome, key).unwrap_or_else(|| panic!("{key} resolved in chrome"));
        match &styles[id] {
            Value::Map(m) => m.as_slice(),
            _ => panic!("style entry is not a map"),
        }
    };
    assert_eq!(hl_color(style_of("tabline"), "bg"), Some(hex("181825")));
    assert_eq!(hl_color(style_of("tabline_sel"), "bg"), Some(hex("cba6f7")));
    assert_eq!(
        hl_color(style_of("tabline_fill"), "bg"),
        Some(hex("11111b"))
    );
}

#[tokio::test]
async fn msg_area_chrome_group_resolves_into_the_frame_chrome() {
    // The command-line / message row used to carry no dedicated chrome group, so a
    // colorscheme (e.g. catppuccin) could not theme it — the row stayed the
    // terminal default. `MsgArea` now bridges to the client as `chrome.msg_area`
    // so the cmdline picks up the theme (issue: "the cmd line is not being themed").
    let dir = temp_dir("msgarea_chrome");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.api.nvim_set_hl(0, 'Normal',  { fg = '#cdd6f4', bg = '#1e1e2e' })\n\
         vim.api.nvim_set_hl(0, 'MsgArea', { fg = '#cdd6f4', bg = '#181825' })\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "vim.cmd.colorscheme('cat')\n").await;

    let map = redraw_after(&rpc, &mut incoming, "").await;
    let chrome = field(&map, "chrome").expect("chrome map");
    let styles = field(&map, "styles")
        .and_then(Value::as_array)
        .expect("styles palette");
    let id = chrome_id(chrome, "msg_area").expect("MsgArea resolved as chrome.msg_area");
    let style = match &styles[id] {
        Value::Map(m) => m.as_slice(),
        _ => panic!("style entry is not a map"),
    };
    assert_eq!(hl_color(style, "fg"), Some(hex("cdd6f4")));
    assert_eq!(hl_color(style, "bg"), Some(hex("181825")));
}

#[tokio::test]
async fn win_separator_chrome_group_resolves_into_the_frame_chrome() {
    // Split / dock separators used to reuse the (often bright) StatusLine look.
    // `WinSeparator` now bridges to the client as `chrome.win_separator`, so a
    // theme's dim separator colour (e.g. catppuccin's near-background `crust`)
    // reaches the renderer (issue: "the tui split/dock separators are too bright").
    let dir = temp_dir("winsep_chrome");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.api.nvim_set_hl(0, 'StatusLine',   { fg = '#cdd6f4', bg = '#181825' })\n\
         vim.api.nvim_set_hl(0, 'WinSeparator', { fg = '#11111b' })\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "vim.cmd.colorscheme('cat')\n").await;

    let map = redraw_after(&rpc, &mut incoming, "").await;
    let chrome = field(&map, "chrome").expect("chrome map");
    let styles = field(&map, "styles")
        .and_then(Value::as_array)
        .expect("styles palette");
    let id =
        chrome_id(chrome, "win_separator").expect("WinSeparator resolved as chrome.win_separator");
    let style = match &styles[id] {
        Value::Map(m) => m.as_slice(),
        _ => panic!("style entry is not a map"),
    };
    assert_eq!(
        hl_color(style, "fg"),
        Some(hex("11111b")),
        "the separator carries WinSeparator's dim foreground, not the status-line bg"
    );
}

/// Resolve `chrome[key]`'s `fg` through the redraw's `styles` palette (`None` when
/// the group is undefined for this frame).
fn chrome_fg(map: &[(Value, Value)], key: &str) -> Option<u64> {
    let chrome = field(map, "chrome")?;
    let id = chrome_id(chrome, key)?;
    let styles = field(map, "styles").and_then(Value::as_array)?;
    match styles.get(id)? {
        Value::Map(style) => hl_color(style, "fg"),
        _ => None,
    }
}

#[tokio::test]
async fn colorscheme_switch_repaints_win_separator_after_a_split() {
    // Repro: open under a dark theme, split so a separator exists, then switch to a
    // light theme. The redraw after the switch must carry the NEW WinSeparator, not
    // the stale dark one — else the split/dock separators keep the old theme's
    // colour (a dark line on a light background).
    let dir = temp_dir("winsep_switch");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("dark.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4', bg = '#1e1e2e' })\n\
         vim.api.nvim_set_hl(0, 'WinSeparator', { fg = '#11111b' })\n",
    )
    .expect("write dark");
    std::fs::write(
        dir.join("colors").join("light.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#4c4f69', bg = '#eff1f5' })\n\
         vim.api.nvim_set_hl(0, 'WinSeparator', { fg = '#dce0e8' })\n",
    )
    .expect("write light");
    let (rpc, mut incoming) = start_with_config(&dir, "vim.cmd.colorscheme('dark')\n").await;

    // A vertical split so the layout carries a separator.
    let map = redraw_after(&rpc, &mut incoming, ":vsplit<CR>").await;
    assert!(
        field(&map, "separators")
            .and_then(Value::as_array)
            .map(|a| !a.is_empty())
            .unwrap_or(false),
        "the vsplit produced at least one separator"
    );
    assert_eq!(
        chrome_fg(&map, "win_separator"),
        Some(hex("11111b")),
        "under the dark theme the separator is dark crust"
    );

    // Switch to the light theme; the next frame's win_separator must update.
    let map2 = redraw_after(&rpc, &mut incoming, ":colorscheme light<CR>").await;
    assert_eq!(
        chrome_fg(&map2, "win_separator"),
        Some(hex("dce0e8")),
        "after switching themes the separator repaints to the light theme's WinSeparator"
    );
    // …and the frame must STILL carry the separators — a redraw that drops them
    // makes a client paint none, leaving the stale (dark) cells from the prior frame.
    assert!(
        field(&map2, "separators")
            .and_then(Value::as_array)
            .map(|a| !a.is_empty())
            .unwrap_or(false),
        "the colorscheme-switch frame still carries the split separators"
    );
}

/// The `style_id` a redraw's `chrome` map assigns to region `key`, if resolved.
fn chrome_id(chrome: &Value, key: &str) -> Option<usize> {
    match chrome {
        Value::Map(entries) => entries
            .iter()
            .find(|(k, _)| k.as_str() == Some(key))
            .and_then(|(_, v)| v.as_u64())
            .map(|n| n as usize),
        _ => None,
    }
}

#[tokio::test]
async fn colorscheme_missing_file_reports_e185() {
    let dir = temp_dir("colomiss");
    let (rpc, mut incoming) = start_with_config(&dir, "").await;
    let map = redraw_after(&rpc, &mut incoming, ":colorscheme nope<CR>").await;
    assert_eq!(
        field(&map, "message").and_then(Value::as_str),
        Some("E185: Cannot find color scheme 'nope'"),
        "a colorscheme with no file on the runtimepath is an error"
    );
}

#[tokio::test]
async fn hi_clear_then_set_hl_in_one_chunk_keeps_the_new_groups() {
    // A colorscheme opens with `hi clear` and defines its groups right after, in the
    // same chunk. The clear must land before the definitions, not after them: the
    // groups the chunk defines are what stays.
    let dir = temp_dir("hi_clear_then_set");
    let (rpc, _incoming) = start_with_config(&dir, "").await;
    exec_lua(
        &rpc,
        "vim.api.nvim_set_hl(0, 'Comment', { fg = '#abcdef' })\n\
         return 1",
    )
    .await;
    exec_lua(
        &rpc,
        "vim.cmd('hi clear')\n\
         vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4', bg = '#123456' })\n\
         return 1",
    )
    .await;
    let normal = get_hl(&rpc, "Normal").await;
    assert_eq!(
        hl_color(&normal, "bg"),
        Some(hex("123456")),
        "a group defined after `hi clear` in the same chunk survives the clear"
    );
    assert!(
        get_hl(&rpc, "Comment").await.is_empty(),
        "the clear still drops what was defined before it"
    );
}

#[tokio::test]
async fn builtin_neutral_colorscheme_loads_with_no_runtime_file() {
    // `:colorscheme neutral` must work with an empty config dir — the scheme is
    // bundled in the binary, not sourced off the runtimepath. It populates the
    // registry (One Dark palette) and fires the ColorScheme autocmd like any
    // file-backed scheme.
    let dir = temp_dir("builtin_neutral");
    let (rpc, mut incoming) = start_with_config(
        &dir,
        "vim.api.nvim_create_autocmd('ColorScheme', \
           { pattern = 'neutral', callback = function(o) print('themed:' .. o.match) end })\n",
    )
    .await;
    let map = redraw_after(&rpc, &mut incoming, ":colorscheme neutral<CR>").await;
    assert_eq!(
        field(&map, "message").and_then(Value::as_str),
        Some("themed:neutral"),
        "the bundled scheme should fire the ColorScheme autocmd"
    );
    // Editor chrome (One Dark base) and a couple of syntax groups resolve.
    let normal = get_hl(&rpc, "Normal").await;
    assert_eq!(hl_color(&normal, "fg"), Some(hex("abb2bf")));
    assert_eq!(hl_color(&normal, "bg"), Some(hex("282c34")));
    let comment = get_hl(&rpc, "Comment").await;
    assert_eq!(hl_color(&comment, "fg"), Some(hex("5c6370")));
    assert!(hl_flag(&comment, "italic"), "Comment is italic in One Dark");
    assert_eq!(
        hl_color(&get_hl(&rpc, "Keyword").await, "fg"),
        Some(hex("c678dd"))
    );
    assert_eq!(
        hl_color(&get_hl(&rpc, "String").await, "fg"),
        Some(hex("98c379"))
    );
    // The treesitter capture chain resolves through the bundled legacy groups.
    let func = resolve_capture(&rpc, "function.call")
        .await
        .expect("@function.call resolves under the bundled scheme");
    assert_eq!(hl_color(&func, "fg"), Some(hex("61afef")));
}

#[tokio::test]
async fn builtin_bemtvi_colorscheme_loads_with_no_runtime_file() {
    // `:colorscheme bemtvi`, the scheme drawn from the app icon, must work with an
    // empty config dir: it is bundled in the binary, not sourced off the runtimepath,
    // and fires the ColorScheme autocmd like any file-backed scheme.
    let dir = temp_dir("builtin_bemtvi");
    let (rpc, mut incoming) = start_with_config(
        &dir,
        "vim.api.nvim_create_autocmd('ColorScheme', \
           { pattern = 'bemtvi', callback = function(o) print('themed:' .. o.match) end })\n",
    )
    .await;
    let map = redraw_after(&rpc, &mut incoming, ":colorscheme bemtvi<CR>").await;
    assert_eq!(
        field(&map, "message").and_then(Value::as_str),
        Some("themed:bemtvi"),
        "the bundled scheme should fire the ColorScheme autocmd"
    );
    // The cap's charcoal shadow is the background; the lemon belly marks the mode badge.
    let normal = get_hl(&rpc, "Normal").await;
    assert_eq!(hl_color(&normal, "bg"), Some(hex("1e1e24")));
    assert_eq!(hl_color(&normal, "fg"), Some(hex("e2e8e8")));
    let mode = get_hl(&rpc, "StatusLineMode").await;
    assert_eq!(hl_color(&mode, "bg"), Some(hex("f9e931")));
    // A link resolves through to its target.
    let float = resolve_capture(&rpc, "number.float")
        .await
        .expect("@number.float resolves under bemtvi");
    assert_eq!(hl_color(&float, "fg"), Some(hex("f0b35c")));
    // Every `btv.hl.palette()` slot reads the scheme's own hue, so plugins deriving
    // their colours from the theme follow it.
    for (slot, want) in [
        ("bg", "#1e1e24"),
        ("bg_alt", "#18181d"),
        ("bg_cursorline", "#28282f"),
        ("bg_sel", "#473229"),
        ("fg", "#e2e8e8"),
        ("muted", "#8d929d"),
        ("red", "#f08a7e"),
        // `green` is the "added" hue: the scheme's green, though its strings are blue.
        ("green", "#b6d98b"),
        ("yellow", "#f4e472"),
        // `blue` is the function hue, which this scheme draws in orange.
        ("blue", "#fb8c3c"),
        // `purple` is the keyword hue, which this scheme draws in forest green.
        ("purple", "#5fa86c"),
        ("cyan", "#8ed3e3"),
        ("orange", "#f0b35c"),
    ] {
        assert_eq!(
            palette_slot(&rpc, slot).await,
            want,
            "palette slot `{slot}` under :colorscheme bemtvi"
        );
    }
}

#[tokio::test]
async fn builtin_neutral_colorscheme_shows_eob_tildes() {
    // The `~` end-of-buffer fillers must stay visible under the bundled scheme:
    // `EndOfBuffer` is highlighted like `NonText` (vim's default), so its fg is
    // the gutter colour, *not* the Normal background (which would hide them).
    let dir = temp_dir("eob_neutral");
    let (rpc, mut incoming) = start_with_config(&dir, "").await;
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme neutral<CR>").await;
    let eob = get_hl(&rpc, "EndOfBuffer").await;
    assert_eq!(
        hl_color(&eob, "fg"),
        Some(hex("4b5263")),
        "EndOfBuffer should be the gutter colour (like NonText), so `~` fillers are visible"
    );
    assert_ne!(
        hl_color(&eob, "fg"),
        Some(hex("282c34")),
        "EndOfBuffer fg must not equal the Normal background, or the `~` fillers vanish"
    );
}

#[tokio::test]
async fn builtin_neutral_colorscheme_themes_the_tabline() {
    // The bundled scheme themed `StatusLine` but not the tabline groups, so the
    // tabline row fell back to the terminal default with a reverse-video active
    // cell — visibly unthemed against the rest of the frame in the TUI. The bar
    // now carries its own One Dark look: the active tab reads as the editor
    // background (a real "front" tab), inactive tabs and the fill sit on the
    // darker chrome background the status line uses.
    let dir = temp_dir("tabline_neutral");
    let (rpc, mut incoming) = start_with_config(&dir, "").await;
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme neutral<CR>").await;

    let tabline = get_hl(&rpc, "TabLine").await;
    assert_eq!(hl_color(&tabline, "fg"), Some(hex("5c6370")));
    assert_eq!(hl_color(&tabline, "bg"), Some(hex("21252b")));
    let sel = get_hl(&rpc, "TabLineSel").await;
    assert_eq!(hl_color(&sel, "fg"), Some(hex("abb2bf")));
    assert_eq!(
        hl_color(&sel, "bg"),
        Some(hex("282c34")),
        "the active tab sits on the Normal background, so it reads as the front tab"
    );
    let fill = get_hl(&rpc, "TabLineFill").await;
    assert_eq!(hl_color(&fill, "bg"), Some(hex("21252b")));
    assert_ne!(
        hl_color(&sel, "bg"),
        hl_color(&tabline, "bg"),
        "the active cell must be distinguishable from the inactive ones"
    );
}

#[tokio::test]
async fn truecolor_attach_defaults_in_the_bemtvi_colorscheme() {
    // A client that declares truecolor support (`truecolor = true` in the attach
    // capabilities) with no config-chosen scheme lands on the bundled `bemtvi`
    // palette automatically — a rich terminal reaches real colors with zero config.
    // Nothing was typed; the default is applied at attach.
    let dir = temp_dir("truecolor_default");
    std::fs::write(dir.join("init.lua"), "").expect("write init.lua");
    let (rpc, _incoming) = spawn(ServerInit {
        config_dir: Some(dir.clone()),
        runtimepath: vec![dir.clone()],
        ..Default::default()
    });
    attach_truecolor(&rpc, 80, 25).await;
    let normal = get_hl(&rpc, "Normal").await;
    assert_eq!(
        hl_color(&normal, "fg"),
        Some(hex("e2e8e8")),
        "a truecolor attach defaults in the bemtvi scheme's Normal fg"
    );
    assert_eq!(hl_color(&normal, "bg"), Some(hex("1e1e24")));
    // `g:colors_name` records the auto-loaded scheme, so a re-attach won't reapply
    // and tooling (statusline, etc.) sees the active theme.
    assert_eq!(
        exec_lua(&rpc, "return vim.g.colors_name").await.as_str(),
        Some("bemtvi")
    );
}

#[tokio::test]
async fn non_truecolor_attach_leaves_the_registry_empty() {
    // A legacy / 256-color terminal (no `truecolor` capability) keeps its own tuned
    // palette — the registry stays empty and no scheme is defaulted in. This is the
    // plain `attach` the default harness setup uses.
    let dir = temp_dir("no_truecolor_default");
    let (rpc, _incoming) = start_with_config(&dir, "").await;
    assert!(
        get_hl(&rpc, "Normal").await.is_empty(),
        "no colorscheme is defaulted in on a non-truecolor attach"
    );
    assert_eq!(
        exec_lua(&rpc, "return vim.g.colors_name").await,
        Value::Nil,
        "g:colors_name stays unset with no scheme loaded"
    );
}

#[tokio::test]
async fn truecolor_attach_respects_a_config_chosen_colorscheme() {
    // If the user's config picked a scheme, the truecolor default must not clobber
    // it: `init.lua` runs before attach, so `g:colors_name` is already set and the
    // auto-default is skipped. The user's `cat` wins, not the bundled `bemtvi`.
    let dir = temp_dir("truecolor_respects_config");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4', bg = '#1e1e2e' })\n",
    )
    .expect("write colorscheme");
    std::fs::write(dir.join("init.lua"), "vim.cmd.colorscheme('cat')\n").expect("write init.lua");
    let (rpc, _incoming) = spawn(ServerInit {
        config_dir: Some(dir.clone()),
        runtimepath: vec![dir.clone()],
        ..Default::default()
    });
    attach_truecolor(&rpc, 80, 25).await;
    let normal = get_hl(&rpc, "Normal").await;
    assert_eq!(
        hl_color(&normal, "bg"),
        Some(hex("1e1e2e")),
        "the config-chosen scheme wins over the truecolor default"
    );
    assert_eq!(
        exec_lua(&rpc, "return vim.g.colors_name").await.as_str(),
        Some("cat")
    );
}

#[tokio::test]
async fn user_colors_file_overrides_the_builtin_scheme() {
    // A `colors/bemtvi.lua` on the runtimepath shadows the bundled scheme — the
    // runtimepath is searched first, the built-in is only the fallback.
    let dir = temp_dir("override_bemtvi");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("bemtvi.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#ffffff', bg = '#000000' })\n",
    )
    .expect("write override colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "").await;
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme bemtvi<CR>").await;
    let normal = get_hl(&rpc, "Normal").await;
    assert_eq!(
        hl_color(&normal, "bg"),
        Some(hex("000000")),
        "a user colors/bemtvi.lua must win over the bundled scheme"
    );
}

#[tokio::test]
async fn hi_clear_empties_the_registry() {
    let dir = temp_dir("hiclear");
    let (rpc, mut incoming) = start_with_config(
        &dir,
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4' })\n",
    )
    .await;
    assert_eq!(
        hl_color(&get_hl(&rpc, "Normal").await, "fg"),
        Some(hex("cdd6f4"))
    );
    let _ = redraw_after(&rpc, &mut incoming, ":hi clear<CR>").await;
    assert!(
        get_hl(&rpc, "Normal").await.is_empty(),
        ":hi clear should empty the registry back to defaults"
    );
}

// ----- compile step (Phase 4): bytecode round-trip + on-disk cache -----------

/// Install a colorscheme fixture that exercises catppuccin's real compile
/// mechanics under `dir`: its `load()` serializes a highlight table to Lua
/// source, `loadstring`s it, `string.dump(fn, true)`s the result to bytecode,
/// writes that to `<compile_path>/<flavour>` via `io.open(..., "wb")`, then on
/// load `loadfile`s the cached bytecode and runs it (firing `nvim_set_hl`). A
/// `vim.g._compiles` counter makes cache reuse observable. This mirrors the real
/// plugin's `lib/compiler.lua` + `init.lua` load path; the actual catppuccin
/// checkout is wired up in Phase 6. `compile_path` is a subdir of `dir` so the
/// test can assert the cache file without touching `~/.cache`.
fn write_compiler_fixture(dir: &std::path::Path) {
    let module = dir.join("lua").join("compilescheme");
    std::fs::create_dir_all(&module).expect("create module dir");
    let compile_path = dir.join("cache");
    // The compile step writes bytecode into this dir with `io.open(..., "wb")`,
    // which won't create parents; the real plugin would `btv.fs.mkdir` it (async,
    // off-tick) but the synchronous compile-on-load path can't await, so the
    // harness creates the cache dir up front (it isn't what this test exercises).
    std::fs::create_dir_all(&compile_path).expect("create cache dir");
    std::fs::write(
        module.join("init.lua"),
        format!(
            "local M = {{ options = {{ compile_path = {path:?}, flavour = 'mocha' }} }}\n\
             local sep = package.config:sub(1, 1)\n\
             local function inspect(t)\n\
               local list = {{}}\n\
               for k, v in pairs(t) do\n\
                 if type(v) == 'string' then\n\
                   list[#list + 1] = string.format('%s = \"%s\"', k, v)\n\
                 else\n\
                   list[#list + 1] = string.format('%s = %s', k, tostring(v))\n\
                 end\n\
               end\n\
               return '{{ ' .. table.concat(list, ', ') .. ' }}'\n\
             end\n\
             local function compile(flavour)\n\
               vim.g._compiles = (vim.g._compiles or 0) + 1\n\
               local theme = {{\n\
                 Normal = {{ fg = '#cdd6f4', bg = '#1e1e2e' }},\n\
                 Comment = {{ fg = '#6c7086', italic = true }},\n\
                 Keyword = {{ fg = '#cba6f7' }},\n\
                 ['@keyword'] = {{ link = 'Keyword' }},\n\
               }}\n\
               local lines = {{\n\
                 'return string.dump(function(flavour)\\n'\n\
                 .. 'vim.o.termguicolors = true\\n'\n\
                 .. 'vim.g.colors_name = \"compilescheme-' .. flavour .. '\"\\n'\n\
                 .. 'local h = vim.api.nvim_set_hl',\n\
               }}\n\
               for group, color in pairs(theme) do\n\
                 lines[#lines + 1] = string.format('h(0, \"%s\", %s)', group, inspect(color))\n\
               end\n\
               lines[#lines + 1] = 'end, true)'\n\
               local f = assert(loadstring(table.concat(lines, '\\n')), 'compile failed')\n\
               local file = assert(io.open(M.options.compile_path .. sep .. flavour, 'wb'))\n\
               file:write(f())\n\
               file:close()\n\
             end\n\
             function M.setup(conf) M.options = vim.tbl_deep_extend('force', M.options, conf or {{}}) end\n\
             function M.load(flavour)\n\
               flavour = flavour or M.options.flavour\n\
               local compiled = M.options.compile_path .. sep .. flavour\n\
               local f = loadfile(compiled)\n\
               if not f then\n\
                 compile(flavour)\n\
                 f = assert(loadfile(compiled), 'could not load cache')\n\
               end\n\
               f(flavour)\n\
               print('compiles=' .. tostring(vim.g._compiles or 0))\n\
             end\n\
             return M\n",
            path = compile_path.to_string_lossy(),
        ),
    )
    .expect("write module");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("compilescheme.lua"),
        "require('compilescheme').load()\n",
    )
    .expect("write colors file");
}

#[tokio::test]
async fn colorscheme_compiles_to_bytecode_then_reuses_the_cache() {
    // Strategy A end-to-end: the first `:colorscheme` compiles (serialize ->
    // loadstring -> string.dump -> io.write), loads the cached bytecode via
    // loadfile, and runs it to populate the registry. The second reuses the
    // on-disk cache without recompiling (the compile counter stays at 1).
    let dir = temp_dir("compile");
    write_compiler_fixture(&dir);
    let (rpc, mut incoming) = start_with(ServerInit {
        config_dir: Some(dir.clone()),
        runtimepath: vec![dir.clone()],
        ..Default::default()
    })
    .await;

    // First load: no cache yet, so it compiles exactly once.
    let first = redraw_after(&rpc, &mut incoming, ":colorscheme compilescheme<CR>").await;
    assert_eq!(
        field(&first, "message").and_then(Value::as_str),
        Some("compiles=1"),
        "first colorscheme load should compile once"
    );

    // The bytecode cache file was written to disk.
    assert!(
        dir.join("cache").join("mocha").is_file(),
        "the compiled flavour should be cached on disk"
    );

    // The registry is populated through the real bytecode load path.
    let normal = get_hl(&rpc, "Normal").await;
    assert_eq!(hl_color(&normal, "fg"), Some(hex("cdd6f4")));
    assert_eq!(hl_color(&normal, "bg"), Some(hex("1e1e2e")));
    assert!(hl_flag(&get_hl(&rpc, "Comment").await, "italic"));
    assert_eq!(
        hl_color(&get_hl(&rpc, "@keyword").await, "fg"),
        Some(hex("cba6f7")),
        "the linked @keyword resolves through the compiled table"
    );

    // Second load: the cache exists, so loadfile succeeds and no recompile
    // happens — the counter is still 1.
    let second = redraw_after(&rpc, &mut incoming, ":colorscheme compilescheme<CR>").await;
    assert_eq!(
        field(&second, "message").and_then(Value::as_str),
        Some("compiles=1"),
        "second load should reuse the cached bytecode, not recompile"
    );
}

#[tokio::test]
async fn a_new_colorscheme_drops_the_previous_scheme_groups() {
    // Loading a colorscheme must leave the *selected* scheme's palette on screen,
    // not a blend with whatever was loaded before. Without this, the schemes stack:
    // the bundled scheme that a truecolor attach defaults in survives
    // *underneath* the scheme the user's config picks, and every group the new
    // scheme leaves undefined keeps the default's value — muted browns bleeding
    // through the theme that was actually chosen. (The reported symptom: catppuccin
    // "looks browner" whenever the attach wins the race against the config's
    // `:colorscheme`, which startup timing — inside tmux vs not — decides.)
    let dir = temp_dir("colorscheme_replaces");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    // A deliberately partial scheme: it styles `Normal` and says nothing about
    // `Comment`, exactly as a real theme says nothing about the groups it doesn't
    // model.
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4', bg = '#1e1e2e' })\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "").await;

    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme bemtvi<CR>").await;
    assert_eq!(
        hl_color(&get_hl(&rpc, "Comment").await, "fg"),
        Some(hex("8d929d")),
        "precondition: the built-in scheme defines Comment"
    );
    // A group a *plugin* owns, defined outside any colorscheme.
    exec_lua(
        &rpc,
        "btv.hl.define(0, 'MyPluginGroup', { fg = '#ff00ff' }) return 1",
    )
    .await;

    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme cat<CR>").await;
    assert_eq!(
        hl_color(&get_hl(&rpc, "Normal").await, "bg"),
        Some(hex("1e1e2e")),
        "the new scheme's own groups are in force"
    );
    assert!(
        get_hl(&rpc, "Comment").await.is_empty(),
        "a group the previous scheme defined and the new one doesn't must be dropped, \
         not left showing the old palette"
    );
    // Only the *previous scheme's* groups go: a plugin's own group is not collateral.
    assert_eq!(
        hl_color(&get_hl(&rpc, "MyPluginGroup").await, "fg"),
        Some(hex("ff00ff")),
        "a plugin-defined group survives a colorscheme switch"
    );
}

/// `btv.hl.palette()` -> the named slot, as the `"#rrggbb"` string the API returns.
async fn palette_slot(rpc: &Rpc, slot: &str) -> String {
    let code = format!("return btv.hl.palette()[{slot:?}]");
    exec_lua(rpc, &code)
        .await
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn hl_palette_derives_the_builtin_scheme_hues() {
    // `btv.hl.palette()` is how a plugin picks default colors without hardcoding one
    // theme's hex values. Under `:colorscheme neutral` every accent slot must resolve
    // to its One Dark palette, read off the canonical groups the scheme
    // defines (String -> green, Type -> yellow, Function -> blue, …).
    let dir = temp_dir("hl_palette_builtin");
    let (rpc, mut incoming) = start_with_config(&dir, "").await;
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme neutral<CR>").await;
    for (slot, want) in [
        ("bg", "#282c34"),
        ("bg_alt", "#21252b"),
        ("bg_cursorline", "#2c313a"),
        ("bg_sel", "#3e4451"),
        ("fg", "#abb2bf"),
        ("muted", "#5c6370"),
        ("red", "#e06c75"),
        ("green", "#98c379"),
        ("yellow", "#e5c07b"),
        ("blue", "#61afef"),
        ("purple", "#c678dd"),
        ("cyan", "#56b6c2"),
        ("orange", "#d19a66"),
    ] {
        assert_eq!(
            palette_slot(&rpc, slot).await,
            want,
            "palette slot `{slot}` under :colorscheme neutral"
        );
    }
}

#[tokio::test]
async fn hl_palette_follows_the_active_scheme_and_its_links() {
    // The point of the palette is that it tracks whatever theme is loaded — including
    // a group defined as a LINK, which must resolve to the concrete definition. A slot
    // whose whole chain the theme leaves undefined falls back to the built-in `bemtvi`
    // value, so a partial theme never strands a plugin on a missing colour.
    let dir = temp_dir("hl_palette_active");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("mytheme.lua"),
        "vim.api.nvim_set_hl(0, 'Normal',   { fg = '#cdd6f4', bg = '#1e1e2e' })\n\
         vim.api.nvim_set_hl(0, 'MyGreen',  { fg = '#a6e3a1' })\n\
         vim.api.nvim_set_hl(0, 'String',   { link = 'MyGreen' })\n\
         vim.api.nvim_set_hl(0, 'Function', { fg = '#89b4fa' })\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "").await;
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme mytheme<CR>").await;

    assert_eq!(palette_slot(&rpc, "bg").await, "#1e1e2e");
    assert_eq!(palette_slot(&rpc, "fg").await, "#cdd6f4");
    assert_eq!(palette_slot(&rpc, "blue").await, "#89b4fa");
    assert_eq!(
        palette_slot(&rpc, "green").await,
        "#a6e3a1",
        "a linked String resolves through to its concrete definition"
    );
    // `NormalFloat`/`StatusLine` are unstyled by this theme, so `bg_alt` falls back.
    assert_eq!(
        palette_slot(&rpc, "bg_alt").await,
        "#18181d",
        "an unmodelled slot falls back to the built-in bemtvi value"
    );

    // Switching schemes re-derives: the same call now reports One Dark.
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme neutral<CR>").await;
    assert_eq!(palette_slot(&rpc, "bg").await, "#282c34");
    assert_eq!(palette_slot(&rpc, "green").await, "#98c379");
}

#[tokio::test]
async fn hl_palette_green_is_the_added_colour_before_the_string_colour() {
    // A plugin asks for `green` to mark something added (a new file, an insert). A
    // theme that colours its strings some other hue still has an "added" green, so
    // the slot reads `Added` first and falls back to `String` only without one.
    let dir = temp_dir("hl_palette_green_added");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("bluestrings.lua"),
        "vim.api.nvim_set_hl(0, 'String', { fg = '#6aa6e6' })\n\
         vim.api.nvim_set_hl(0, 'Added',  { fg = '#a6e3a1' })\n",
    )
    .expect("write colorscheme");
    std::fs::write(
        dir.join("colors").join("noadded.lua"),
        "vim.api.nvim_set_hl(0, 'String', { fg = '#6aa6e6' })\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "").await;
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme bluestrings<CR>").await;
    assert_eq!(
        palette_slot(&rpc, "green").await,
        "#a6e3a1",
        "the added colour wins over a non-green string colour"
    );
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme noadded<CR>").await;
    assert_eq!(
        palette_slot(&rpc, "green").await,
        "#6aa6e6",
        "with no `Added`, the slot falls back to the string colour"
    );
}

#[tokio::test]
async fn hl_palette_with_no_scheme_is_the_bemtvi_palette() {
    // `bemtvi` is the default and the fallback: a session with no colorscheme loaded
    // must report exactly the palette that scheme gives, slot for slot, so a plugin
    // deriving its colours before any theme loads lands on the editor's own look.
    let dir = temp_dir("hl_palette_no_scheme");
    let (rpc, mut incoming) = start_with_config(&dir, "").await;
    let slots = [
        "bg",
        "bg_alt",
        "bg_cursorline",
        "bg_sel",
        "fg",
        "muted",
        "red",
        "green",
        "yellow",
        "blue",
        "purple",
        "cyan",
        "orange",
    ];
    assert!(
        get_hl(&rpc, "Normal").await.is_empty(),
        "precondition: no scheme is loaded"
    );
    let mut fallback = Vec::new();
    for slot in slots {
        fallback.push(palette_slot(&rpc, slot).await);
    }
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme bemtvi<CR>").await;
    for (slot, unthemed) in slots.iter().zip(&fallback) {
        assert_eq!(
            &palette_slot(&rpc, slot).await,
            unthemed,
            "palette slot `{slot}` with no scheme must be the bemtvi value"
        );
    }
}

#[tokio::test]
async fn hl_fallback_yields_to_a_theme_but_replaces_its_own_stale_default() {
    // `btv.hl.fallback` is how a plugin ships default groups. The half a plain
    // `if not btv.hl.exists(name)` guard gets wrong is the RE-apply: `:colorscheme`
    // drops only the outgoing scheme's own groups, so a group the incoming theme
    // doesn't model still holds the default derived from the previous one — `exists`
    // says true and the guard skips it, stranding (say) a dark hex on a light theme.
    let dir = temp_dir("hl_fallback");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    // `dark` styles the plugin's group; `light` says nothing about it (as a real
    // theme says nothing about the groups it doesn't model).
    std::fs::write(
        dir.join("colors").join("dark.lua"),
        "vim.api.nvim_set_hl(0, 'Normal',  { fg = '#cdd6f4', bg = '#1e1e2e' })\n\
         vim.api.nvim_set_hl(0, 'Comment', { fg = '#6c7086' })\n\
         vim.api.nvim_set_hl(0, 'PlugDim', { fg = '#45475a' })\n",
    )
    .expect("write dark");
    std::fs::write(
        dir.join("colors").join("light.lua"),
        "vim.api.nvim_set_hl(0, 'Normal',  { fg = '#4c4f69', bg = '#eff1f5' })\n\
         vim.api.nvim_set_hl(0, 'Comment', { fg = '#9ca0b0' })\n",
    )
    .expect("write light");
    // The plugin: paint the group from the active palette, re-painting on ColorScheme.
    let (rpc, mut incoming) = start_with_config(
        &dir,
        "local function paint()\n\
           btv.hl.fallback('PlugDim', { fg = btv.hl.palette().muted })\n\
         end\n\
         paint()\n\
         btv.on('ColorScheme', {}, paint)\n",
    )
    .await;

    // With no theme, the default derives from the built-in `bemtvi` palette.
    assert_eq!(
        hl_color(&get_hl(&rpc, "PlugDim").await, "fg"),
        Some(hex("8d929d")),
        "the plugin default derives from the built-in palette"
    );

    // `dark` styles PlugDim itself — the theme wins over the plugin's default.
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme dark<CR>").await;
    assert_eq!(
        hl_color(&get_hl(&rpc, "PlugDim").await, "fg"),
        Some(hex("45475a")),
        "a theme that styles the group beats the plugin's fallback"
    );

    // `light` doesn't model PlugDim. The plugin must re-derive it from the LIGHT
    // palette — not leave the dark theme's `Comment` grey standing.
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme light<CR>").await;
    assert_eq!(
        hl_color(&get_hl(&rpc, "PlugDim").await, "fg"),
        Some(hex("9ca0b0")),
        "a group the new theme doesn't model is re-derived, not left stale"
    );
}

#[tokio::test]
async fn hl_fallback_never_clobbers_an_explicit_definition() {
    // A user override is not a stale default: once someone else claims the group,
    // every later fallback for that name is a no-op and reports it.
    let dir = temp_dir("hl_fallback_user");
    let (rpc, _incoming) = start_with_config(&dir, "").await;
    assert_eq!(
        exec_lua(
            &rpc,
            "return btv.hl.fallback('PlugKey', { fg = '#111111' })"
        )
        .await,
        Value::Boolean(true),
        "the first fallback installs"
    );
    exec_lua(
        &rpc,
        "btv.hl.define(0, 'PlugKey', { fg = '#ff00ff' }) return 1",
    )
    .await;
    assert_eq!(
        exec_lua(
            &rpc,
            "return btv.hl.fallback('PlugKey', { fg = '#222222' })"
        )
        .await,
        Value::Boolean(false),
        "an explicitly defined group is left alone"
    );
    assert_eq!(
        hl_color(&get_hl(&rpc, "PlugKey").await, "fg"),
        Some(hex("ff00ff"))
    );
}

#[tokio::test]
async fn a_colorscheme_handler_sees_the_dropped_groups_as_gone() {
    // `ColorScheme` is where every plugin restyles, so what it reads from the Lua
    // highlight mirror has to match the registry. Loading a scheme drops the outgoing
    // scheme's own groups straight into the core registry, while the full mirror push
    // is gated on the registry generation and only lands between turns — so without an
    // explicit erase the handler still sees those groups defined, carrying the OLD
    // theme's colours, and a plugin re-deriving its defaults skips them as "styled".
    let dir = temp_dir("colorscheme_handler_mirror");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("dark.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#cdd6f4', bg = '#1e1e2e' })\n\
         vim.api.nvim_set_hl(0, 'OnlyDark', { fg = '#45475a' })\n",
    )
    .expect("write dark");
    std::fs::write(
        dir.join("colors").join("light.lua"),
        "vim.api.nvim_set_hl(0, 'Normal', { fg = '#4c4f69', bg = '#eff1f5' })\n",
    )
    .expect("write light");
    let (rpc, mut incoming) = start_with_config(
        &dir,
        "_G.seen = {}\n\
         btv.on('ColorScheme', {}, function(o)\n\
           local d = btv.hl.get(0, { name = 'OnlyDark', link = false })\n\
           _G.seen[o.match] = { exists = btv.hl.exists('OnlyDark'), fg = d.fg }\n\
         end)\n",
    )
    .await;

    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme dark<CR>").await;
    assert_eq!(
        exec_lua(&rpc, "return _G.seen.dark.exists").await,
        Value::Boolean(true),
        "precondition: the handler sees the group the loading scheme just defined"
    );

    // `light` doesn't define OnlyDark, so by the time its handler runs the group is
    // gone from the registry — and must read as gone from Lua too.
    let _ = redraw_after(&rpc, &mut incoming, ":colorscheme light<CR>").await;
    assert_eq!(
        exec_lua(&rpc, "return _G.seen.light.exists").await,
        Value::Boolean(false),
        "a ColorScheme handler must not see the outgoing scheme's dropped group"
    );
    // The handler must also see the INCOMING scheme's own definitions (the
    // write-through side), so the two halves stay consistent.
    assert_eq!(
        exec_lua(
            &rpc,
            "local d = btv.hl.get(0, { name = 'Normal', link = false }) return d.bg"
        )
        .await
        .as_u64(),
        Some(0x00ef_f1f5),
    );
}

#[tokio::test]
async fn status_line_nc_chrome_group_resolves_into_the_frame_chrome() {
    // The UNFOCUSED window's status bar rides `StatusLineNC`, vim's own group for
    // it. Without bridging it the client painted every bar with `StatusLine`, so a
    // split gave no visual cue which window had focus.
    let dir = temp_dir("statuslinenc_chrome");
    std::fs::create_dir_all(dir.join("colors")).expect("create colors dir");
    std::fs::write(
        dir.join("colors").join("cat.lua"),
        "vim.api.nvim_set_hl(0, 'StatusLine',   { fg = '#cdd6f4', bg = '#181825' })\n\
         vim.api.nvim_set_hl(0, 'StatusLineNC', { fg = '#45475a', bg = '#11111b' })\n",
    )
    .expect("write colorscheme");
    let (rpc, mut incoming) = start_with_config(&dir, "vim.cmd.colorscheme('cat')\n").await;

    let map = redraw_after(&rpc, &mut incoming, "").await;
    assert_eq!(
        chrome_fg(&map, "status_line_nc"),
        Some(hex("45475a")),
        "StatusLineNC bridges to the client as chrome.status_line_nc"
    );
    assert_eq!(
        chrome_fg(&map, "status_line"),
        Some(hex("cdd6f4")),
        "the focused bar still carries StatusLine"
    );
}

/// `btv.hl.blend(a, b, ratio)` mixes two colours, `ratio` of `a` into `b`: how a
/// plugin derives a background tint (a diff line, a picked row) from the active
/// palette instead of hardcoding one theme's hex.
#[tokio::test]
async fn hl_blend_mixes_ratio_of_the_first_colour_into_the_second() {
    let dir = temp_dir("hl_blend");
    let (rpc, _incoming) = start_with_config(&dir, "").await;
    let blend = |a: &str, b: &str, r: &str| format!("return btv.hl.blend({a}, {b}, {r})");
    let got = |v: Value| v.as_str().map(str::to_string);
    // Each channel is `ratio * a + (1 - ratio) * b`, rounded.
    assert_eq!(
        got(exec_lua(&rpc, &blend("'#ff0000'", "'#0000ff'", "0.25")).await).as_deref(),
        Some("#4000bf")
    );
    assert_eq!(
        got(exec_lua(&rpc, &blend("'#ffffff'", "'#000000'", "0.5")).await).as_deref(),
        Some("#808080")
    );
    // The ends of the ratio are the two colours themselves.
    assert_eq!(
        got(exec_lua(&rpc, &blend("'#123456'", "'#abcdef'", "1")).await).as_deref(),
        Some("#123456")
    );
    assert_eq!(
        got(exec_lua(&rpc, &blend("'#123456'", "'#abcdef'", "0")).await).as_deref(),
        Some("#abcdef")
    );
    // A colour number (what `btv.hl.get` returns) is taken too, and case is ignored.
    assert_eq!(
        got(exec_lua(&rpc, &blend("0xff0000", "'#0000FF'", "0.25")).await).as_deref(),
        Some("#4000bf")
    );
    // A palette slot blends straight into the background: the intended use.
    let tint = exec_lua(
        &rpc,
        "local p = btv.hl.palette() return btv.hl.blend(p.green, p.bg, 0.2)",
    )
    .await;
    assert!(
        tint.as_str()
            .is_some_and(|s| s.len() == 7 && s.starts_with('#')),
        "{tint:?}"
    );
    // Bad input is an error naming the argument, never a silent black.
    for (args, needle) in [
        ("'red', '#000000', 0.5", "`a`"),
        ("'#000000', '#12345', 0.5", "`b`"),
        ("'#000000', '#ffffff', 1.5", "`ratio`"),
        ("'#000000', '#ffffff', nil", "`ratio`"),
    ] {
        let err = exec_lua(
            &rpc,
            &format!("local ok, e = pcall(btv.hl.blend, {args}) return ok and 'OK' or tostring(e)"),
        )
        .await;
        let err = err.as_str().unwrap_or_default().to_string();
        assert!(err != "OK" && err.contains(needle), "{args}: {err}");
    }
}

// ----- the `:highlight` command -----------------------------------------------

#[tokio::test]
async fn highlight_command_defines_a_group() {
    let (rpc, _i) = start(None).await;
    feed(
        &rpc,
        ":hi MyGroup guifg=#ff0000 guibg=#000080 gui=bold,italic<CR>",
    );
    let map = get_hl(&rpc, "MyGroup").await;
    assert_eq!(hl_color(&map, "fg"), Some(hex("ff0000")));
    assert_eq!(hl_color(&map, "bg"), Some(hex("000080")));
    assert!(hl_flag(&map, "bold") && hl_flag(&map, "italic"));
    // A second `:hi` merges: the background stays, the foreground changes.
    feed(&rpc, ":hi MyGroup guifg=#00ff00<CR>");
    let map = get_hl(&rpc, "MyGroup").await;
    assert_eq!(hl_color(&map, "fg"), Some(hex("00ff00")));
    assert_eq!(hl_color(&map, "bg"), Some(hex("000080")));
}

#[tokio::test]
async fn highlight_link_and_clear() {
    let (rpc, _i) = start(None).await;
    feed(&rpc, ":hi Base guifg=#123456<CR>:hi link Alias Base<CR>");
    assert_eq!(
        hl_color(&get_hl(&rpc, "Alias").await, "fg"),
        Some(hex("123456"))
    );
    // `default` doesn't replace a group that is already defined.
    feed(
        &rpc,
        ":hi Other guifg=#abcdef<CR>:hi default link Alias Other<CR>",
    );
    assert_eq!(
        hl_color(&get_hl(&rpc, "Alias").await, "fg"),
        Some(hex("123456"))
    );
    feed(&rpc, ":hi clear Base<CR>");
    assert!(
        get_hl(&rpc, "Base").await.is_empty(),
        ":hi clear {{group}} clears it"
    );
}

#[tokio::test]
async fn highlight_command_errors_are_loud() {
    let (rpc, mut incoming) = start(None).await;
    let map = redraw_after(&rpc, &mut incoming, ":hi G frob=1<CR>").await;
    assert!(message(&map).contains("E423"), "got {:?}", message(&map));
    let map = redraw_after(&rpc, &mut incoming, ":hi G guifg<CR>").await;
    assert!(message(&map).contains("E416"), "got {:?}", message(&map));
    let map = redraw_after(&rpc, &mut incoming, ":hi G gui=blinky<CR>").await;
    assert!(message(&map).contains("E418"), "got {:?}", message(&map));
    let map = redraw_after(&rpc, &mut incoming, ":hi G guifg=nocolor<CR>").await;
    assert!(message(&map).contains("E254"), "got {:?}", message(&map));
    let map = redraw_after(&rpc, &mut incoming, ":hi Nope<CR>").await;
    assert!(message(&map).contains("E411"), "got {:?}", message(&map));
}

#[tokio::test]
async fn highlight_shows_one_group() {
    let (rpc, mut incoming) = start(None).await;
    feed(&rpc, ":hi Shown guifg=#ff0000 gui=bold<CR>");
    let map = redraw_after(&rpc, &mut incoming, ":hi Shown<CR>").await;
    let msg = message(&map);
    assert!(
        msg.contains("Shown") && msg.contains("guifg=#ff0000") && msg.contains("gui=bold"),
        "got {msg:?}"
    );
}

#[tokio::test]
async fn bare_highlight_lists_the_groups() {
    let (rpc, _i) = start(None).await;
    feed(
        &rpc,
        ":hi ListedA guifg=#ff0000<CR>:hi link ListedB ListedA<CR>",
    );
    feed_sync(&rpc, ":hi<CR>").await;
    let shown = lines(&rpc).await;
    assert!(
        shown.iter().any(|l| l == "ListedA xxx guifg=#ff0000")
            && shown.iter().any(|l| l == "ListedB xxx links to ListedA"),
        "listing was: {shown:?}"
    );
}
