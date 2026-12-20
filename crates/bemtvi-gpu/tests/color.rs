//! Tier 1: the sRGB→linear conversion the GUI quad pipeline uses for background
//! fills (statusline blocks, float chrome, the base bar). Black-box, no window, no
//! GPU. Guards the regression where `color_to_rgba` mis-ordered the bytes of a
//! `glyphon::Color` (`0xAARRGGBB`), swapping the red and blue channels — invisible
//! on desaturated chrome but glaring on a saturated bemtvi-line mode block (a blue
//! NORMAL fill rendered orange, while green/purple — with R == B — looked fine).

use bemtvi_gpu::{
    clear_color, color_to_rgba, is_block_art, seg_bg_paint, srgb_to_color, srgb_to_color_rgba,
};

/// The quad path (`color_to_rgba ∘ srgb_to_color`) and the direct path
/// (`srgb_to_color_rgba`) must agree: both take a packed `0xRRGGBB` and yield the
/// same linear RGBA. They diverge only when the channel order is wrong.
fn assert_paths_agree(c: u32) {
    let via_color = color_to_rgba(srgb_to_color(c));
    let direct = srgb_to_color_rgba(c, 1.0);
    assert_eq!(
        via_color, direct,
        "quad-path conversion of #{c:06x} disagrees with the direct path: \
         {via_color:?} vs {direct:?}"
    );
}

#[test]
fn quad_conversion_preserves_channel_order() {
    // The diagnostic case: R != B != G. With the channel swap this rendered as a
    // completely different hue (the bemtvi-line NORMAL block bug).
    assert_paths_agree(0x5f_af_ff); // bemtvi-line NORMAL blue
    assert_paths_agree(0x5f_af_5f); // INSERT green  (R == B — invariant under the swap)
    assert_paths_agree(0xd7_87_d7); // VISUAL purple (R == B — invariant under the swap)
    assert_paths_agree(0xff_af_00); // command amber
    assert_paths_agree(0x12_34_56); // an arbitrary asymmetric color
}

#[test]
fn red_and_blue_are_not_swapped() {
    // A pure-red fill must land in the red channel, not the blue one.
    let [r, g, b, _a] = color_to_rgba(srgb_to_color(0xff_00_00));
    assert!(r > 0.9, "red channel should be ~full, got {r}");
    assert_eq!(g, 0.0, "green channel should be empty");
    assert_eq!(b, 0.0, "blue channel should be empty, got {b}");
}

/// `'guiopacity'` at 100 clears with exactly the opaque `Normal` background the GUI
/// always painted: same linear colour as the quad path, alpha 1.
#[test]
fn full_opacity_clears_with_the_opaque_background() {
    for c in [0x1e_1e_24, 0x5f_af_ff, 0xff_ff_ff, 0x00_00_00] {
        let [r, g, b, a] = clear_color(c, 100);
        let [er, eg, eb, _] = srgb_to_color_rgba(c, 1.0);
        assert_eq!((r, g, b, a), (er, eg, eb, 1.0), "#{c:06x} at 100%");
    }
}

/// Below 100 the clear is premultiplied for the compositor, which reads the stored
/// (sRGB-encoded) surface: each encoded channel must come out as `srgb × alpha`, so
/// the backdrop shows through by `1 − alpha` without shifting the hue. Scaling the
/// *linear* value instead would store a much darker colour (sRGB encoding is not
/// linear), and the background would read near-black over the Mica.
#[test]
fn partial_opacity_premultiplies_in_the_stored_space() {
    let encode = |l: f32| {
        if l <= 0.003_130_8 {
            l * 12.92
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        }
    };
    let bg = 0x80_40_c0;
    for pct in [0u8, 25, 50, 85] {
        let [r, g, b, a] = clear_color(bg, pct);
        let alpha = pct as f32 / 100.0;
        assert!((a - alpha).abs() < 1e-6, "alpha at {pct}%");
        for (got, byte) in [(r, 0x80), (g, 0x40), (b, 0xc0)] {
            let want = byte as f32 / 255.0 * alpha;
            assert!(
                (encode(got) - want).abs() < 1e-4,
                "channel {byte:#x} at {pct}%: stored {} want {want}",
                encode(got)
            );
        }
    }
}

/// Fully transparent clears to nothing at all: no tint left over the backdrop.
#[test]
fn zero_opacity_clears_to_transparent() {
    assert_eq!(clear_color(0xff_ff_ff, 0), [0.0, 0.0, 0.0, 0.0]);
}

/// A span background that *is* the `Normal` background (the intro screen's box, the
/// transparent halves of its logo) paints as the surface: under `'guiopacity'` it
/// thins with the clear, and it replaces what's under it so it still hides a
/// `'colorcolumn'` ruler. Painting it as a highlight instead (`'guihlopacity'`, 100
/// by default) left a solid square over a transparent window.
#[test]
fn a_normal_coloured_span_background_follows_guiopacity() {
    let normal = 0x1e_1e_24;
    let (color, punch) = seg_bg_paint(normal, Some(normal), 0, 100, false);
    assert_eq!(color, [0.0, 0.0, 0.0, 0.0], "transparent at guiopacity=0");
    assert!(
        punch,
        "replaces what's under it (hides a colorcolumn ruler)"
    );
    let (color, punch) = seg_bg_paint(normal, Some(normal), 40, 100, false);
    assert_eq!((color, punch), (clear_color(normal, 40), true));
}

/// Any other background is a highlight: blended over the frame at `'guihlopacity'`.
#[test]
fn another_span_background_follows_guihlopacity() {
    let normal = 0x1e_1e_24;
    let code = 0x30_30_30;
    assert_eq!(
        seg_bg_paint(code, Some(normal), 0, 100, false),
        (srgb_to_color_rgba(code, 1.0), false)
    );
    assert_eq!(
        seg_bg_paint(code, Some(normal), 0, 50, false),
        (srgb_to_color_rgba(code, 0.5), false)
    );
    // No plain surface here (a window whose `'winhighlight'` repaints `Normal`): even
    // the global `Normal` colour is a highlight over the window's own fill.
    assert_eq!(
        seg_bg_paint(normal, None, 0, 100, false),
        (srgb_to_color_rgba(normal, 1.0), false)
    );
}

/// At full opacity both forms paint the same opaque colour, so an opaque window looks
/// exactly as before.
#[test]
fn at_full_opacity_the_surface_form_is_the_opaque_colour() {
    let normal = 0x1e_1e_24;
    let (color, _) = seg_bg_paint(normal, Some(normal), 100, 100, false);
    assert_eq!(color, srgb_to_color_rgba(normal, 1.0));
}

/// Behind a block element (`▀`, `▄`, `▌`, `░`…) the background is the rest of the
/// cell's picture — the intro logo's bottom pixel under a `▀` — so it stays as solid
/// as the glyph drawn over it. Painted at `'guihlopacity'`, half of every logo row
/// went see-through.
#[test]
fn a_block_element_background_is_solid_under_guihlopacity() {
    let normal = 0x1e_1e_24;
    let pixel = 0x5f_af_ff;
    assert_eq!(
        seg_bg_paint(pixel, Some(normal), 0, 30, true),
        (srgb_to_color_rgba(pixel, 1.0), false)
    );
    // A transparent half (the logo's `Normal`-coloured background) is still surface.
    assert_eq!(
        seg_bg_paint(normal, Some(normal), 0, 30, true),
        (clear_color(normal, 0), true)
    );
}

/// What counts as a picture: a run made only of block elements.
#[test]
fn only_block_element_runs_are_pictures() {
    assert!(is_block_art("▀▀▄█"));
    assert!(is_block_art("░▒▓▌"));
    assert!(!is_block_art("▀ ▀"));
    assert!(!is_block_art("code"));
    assert!(!is_block_art(""));
}
