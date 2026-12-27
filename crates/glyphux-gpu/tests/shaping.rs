//! Shaping with the committed demo fonts (no GPU needed).
use std::sync::Arc;

use glyphux_gpu::{ShapedLine, Shaper, ShapingFont};

fn font(id: u32, file: &str) -> ShapingFont {
    let path = format!("{}/../../examples/web-demo/assets/{file}", env!("CARGO_MANIFEST_DIR"));
    ShapingFont::new(id, Arc::new(std::fs::read(path).unwrap()), 0).unwrap()
}

fn glyphs(line: &ShapedLine) -> Vec<(u32, u32, i32, i32)> {
    let q = |v: f32| (v * 1e4).round() as i32;
    line.glyphs
        .iter()
        .map(|g| (g.glyph, g.cluster, q(g.x), q(g.y)))
        .collect()
}

/// A shaper reusing its compiled plans across fonts, scripts and feature changes shapes
/// exactly like a fresh one.
#[test]
fn reused_plans_shape_like_fresh_ones() {
    let latin = font(0, "Inter-Regular.otf");
    let arabic = font(1, "NotoSansArabic-Subset.ttf");
    let bold = font(2, "InterVariable-Latin.ttf").with_variations(3, &[("wght", 800.0)]);
    let lines: [(&ShapingFont, &str); 5] = [
        (&latin, "Ta->b office AVATAR"),
        (&arabic, "تكبير وانزلاق"),
        (&latin, "Mixed 123 text"),
        (&bold, "Ta->b office AVATAR"),
        (&latin, "Ta->b office AVATAR"),
    ];
    let mut warm = Shaper::new();
    for features in [&[][..], &["-calt".parse().unwrap(), "-kern".parse().unwrap()][..]] {
        warm.features = features.to_vec();
        for round in 0..2 {
            for (f, text) in lines {
                let mut fresh = Shaper::new();
                fresh.features = features.to_vec();
                let expected = glyphs(&fresh.shape_line(f, text));
                assert_eq!(glyphs(&warm.shape_line(f, text)), expected, "{text:?}, round {round}");
            }
        }
    }
    // The features matter (so a stale plan would show): "->" is one glyph only with calt.
    warm.features.clear();
    let with = warm.shape_line(&latin, "->").glyphs.len();
    warm.features = vec!["-calt".parse().unwrap()];
    assert_eq!((with, warm.shape_line(&latin, "->").glyphs.len()), (1, 2));
}

#[test]
fn has_glyph_and_metrics() {
    let latin = font(0, "Inter-Regular.otf");
    let arabic = font(1, "NotoSansArabic-Subset.ttf");
    assert!(latin.has_glyph('A') && latin.has_glyph('é') && !latin.has_glyph('ت'));
    assert!(arabic.has_glyph('ت') && !arabic.has_glyph('永'));
    let m = latin.metrics();
    assert!(m.line_height > 1.0 && m.line_height < 1.5, "{m:?}");
}

#[test]
fn true_type_gpos_kerning_is_enabled_and_can_be_disabled() {
    let latin = font(0, "InterVariable-Latin.ttf");
    let mut shaper = Shaper::new();
    let kerned = shaper.shape_line(&latin, "AVATAR To");
    shaper.features = vec!["-kern".parse().unwrap()];
    let unkerned = shaper.shape_line(&latin, "AVATAR To");
    assert!(kerned.width < unkerned.width);
    assert_eq!(kerned.glyphs.len(), unkerned.glyphs.len());
    shaper.features.clear();
    assert_eq!(glyphs(&shaper.shape_line(&latin, "AVATAR To")), glyphs(&kerned));
}

#[test]
fn feature_ranges_use_original_byte_offsets_across_runs() {
    let latin = font(0, "Inter-Regular.otf");
    // Hebrew forces a bidi run and uses multiple bytes per character. Even missing
    // glyphs must not shift the feature range for the following Latin run.
    let text = "א A->b";
    let start = text.find('-').unwrap();
    let mut shaper = Shaper::new();
    let default = shaper.shape_line(&latin, text);
    shaper.features = vec![format!("calt[{start}:{}]=0", text.len()).parse().unwrap()];
    let ranged = shaper.shape_line(&latin, text);
    shaper.features = vec!["-calt".parse().unwrap()];
    assert_eq!(glyphs(&ranged), glyphs(&shaper.shape_line(&latin, text)));
    assert_eq!(ranged.glyphs.len(), default.glyphs.len() + 1);
    assert!(ranged.glyphs.iter().all(|g| text.is_char_boundary(g.cluster as usize)));
}

#[test]
fn language_changes_reuse_only_compatible_plans() {
    let latin = font(0, "Inter-Regular.otf");
    let mut warm = Shaper::new();
    for language in [Some("tr"), Some("en"), None, Some("tr")] {
        warm.language = language.map(|s| s.parse().unwrap());
        let mut fresh = Shaper::new();
        fresh.language.clone_from(&warm.language);
        assert_eq!(
            glyphs(&warm.shape_line(&latin, "fi i")),
            glyphs(&fresh.shape_line(&latin, "fi i"))
        );
    }
}

/// Fallback runs: text stays in the primary font, other characters go to the first font that
/// has them, and punctuation stays in the current run's font.
#[test]
fn split_runs_fall_back_per_character() {
    let load = |name: &str| {
        std::fs::read(format!(
            "{}/../../examples/web-demo/assets/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    };
    let latin = ShapingFont::new(0, Arc::new(load("InterVariable-Latin.ttf")), 0).unwrap();
    let arabic = ShapingFont::new(1, Arc::new(load("NotoSansArabic-Subset.ttf")), 0).unwrap();
    let text = "Hi تكبير.";
    let runs = glyphux_gpu::split_runs(&[&latin, &arabic], text);
    let fonts: Vec<(usize, &str)> = runs.iter().map(|(f, r)| (*f, &text[r.clone()])).collect();
    assert_eq!(fonts, [(0, "Hi "), (1, "تكبير."),]);
}

/// Letters and digits go to the first font that has them, whichever the one before them is in;
/// punctuation stays where it is.
#[test]
fn letters_take_the_first_font_that_has_them() {
    let has = |f: usize, c: char| match f {
        0 => c.is_ascii_uppercase(),
        1 => c.is_ascii_lowercase(),
        _ => true,
    };
    let text = "A1b?C-d";
    let runs = glyphux_gpu::split_runs_with(3, text, has);
    let fonts: Vec<(usize, &str)> = runs.iter().map(|(f, r)| (*f, &text[r.clone()])).collect();
    assert_eq!(
        fonts,
        [(0, "A"), (2, "1"), (1, "b"), (2, "?"), (0, "C"), (2, "-"), (1, "d")]
    );
}

/// A font scaled up shapes, measures and draws as it would at that size, whether text takes the
/// ASCII shortcut or not, and at a point of its design space too.
#[test]
fn a_scaled_font_is_as_big_at_every_size() {
    let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
    let wght = [("wght", 800.0)];
    let own = font(0, "InterVariable-Latin.ttf").with_variations(1, &wght);
    let big = font(0, "InterVariable-Latin.ttf")
        .with_variations(1, &wght)
        .scaled(2, 1.5);
    let mut shaper = Shaper::new();
    for text in ["AVATAR", "Ta->b caf\u{e9}"] {
        let (a, b) = (shaper.shape_line(&own, text), shaper.shape_line(&big, text));
        assert!(near(a.width * 1.5, b.width), "{text}: {} {}", a.width, b.width);
        for (a, b) in a.glyphs.iter().zip(&b.glyphs) {
            assert_eq!(a.glyph, b.glyph);
            assert!(near(a.x * 1.5, b.x) && near(a.advance * 1.5, b.advance));
        }
    }
    let (a, b) = (own.metrics(), big.metrics());
    assert!((a.ascender * 1.5 - b.ascender).abs() < 1e-6 && (a.line_height * 1.5 - b.line_height).abs() < 1e-6);
    let glyph = own.glyph('A').unwrap();
    let (a, b) = (
        own.outline(glyph).unwrap().bounds(),
        big.outline(glyph).unwrap().bounds(),
    );
    assert!((a.top * 1.5 - b.top).abs() < 1e-6 && (a.right * 1.5 - b.right).abs() < 1e-6);
    // Metrics of its own leave its glyphs alone.
    let mut metrics = big.metrics();
    metrics.ascender = 2.0;
    let tall = font(0, "InterVariable-Latin.ttf")
        .with_variations(1, &wght)
        .scaled(2, 1.5)
        .with_metrics(metrics);
    assert_eq!(tall.metrics().ascender, 2.0);
    assert_eq!(tall.outline(glyph).unwrap().bounds(), b);
}
