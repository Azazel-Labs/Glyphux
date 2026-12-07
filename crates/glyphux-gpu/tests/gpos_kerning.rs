//! `Font::kerning` and `Font::kerning_pairs` read GPOS kerning as HarfRust applies it.
#![cfg(feature = "shaping")]
use std::sync::Arc;

use glyphux_gpu::glyphux::io::font::{Font, FontScaling};
use glyphux_gpu::{Shaper, ShapingFont};

fn data(file: &str) -> Arc<Vec<u8>> {
    let path = format!("{}/../../examples/web-demo/assets/{file}", env!("CARGO_MANIFEST_DIR"));
    Arc::new(std::fs::read(path).unwrap())
}

/// Every pair of printable ASCII characters, in Inter, its variable version and a bold
/// instance of it: where HarfRust keeps the characters' own glyphs, the first glyph's advance
/// grows by exactly `Font::kerning`, in font units, from its advance alone. The pair list holds the same values, and
/// the pairs that kern a lot are there.
#[test]
fn kerning_matches_harfrust() {
    let fonts = [
        ("Inter-Regular.otf", None),
        ("InterVariable-Latin.ttf", None),
        ("InterVariable-Latin.ttf", Some(800.0)),
    ];
    for (id, (file, weight)) in fonts.into_iter().enumerate() {
        let bytes = data(file);
        let mut shaping = ShapingFont::new(id as u32, bytes.clone(), 0).unwrap();
        let mut font = Font::from_bytes(&bytes, 0, FontScaling::None).unwrap();
        if let Some(w) = weight {
            shaping = shaping.with_variations(id as u32, &[("wght", w)]);
            assert!(font.set_variation("wght", w));
        }
        let upem = f64::from(shaping.units_per_em());
        let (pairs, incomplete) = font.kerning_pairs();
        assert!(!incomplete);
        let listed: std::collections::HashMap<(u16, u16), f64> = pairs.iter().map(|&(l, r, v)| ((l, r), v)).collect();
        let mut shaper = Shaper::new();
        let (mut compared, mut kerned) = (0, 0);
        for a in ' '..='~' {
            for b in ' '..='~' {
                let (Some(l), Some(r)) = (font.glyph_index(a), font.glyph_index(b)) else {
                    continue;
                };
                let want = font.kerning(l, r);
                assert_eq!(listed.get(&(l, r)).copied().unwrap_or(0.0), want, "{a}{b} in {file}");
                let line = shaper.shape_line(&shaping, &format!("{a}{b}"));
                let glyphs: Vec<u32> = line.glyphs.iter().map(|g| g.glyph).collect();
                if glyphs != [u32::from(l), u32::from(r)] {
                    continue;
                }
                // HarfRust's own advance for the glyph alone: ttf-parser varies advances only
                // through HVAR, which the subset variable font lacks.
                let alone = f64::from(shaper.shape_line(&shaping, &a.to_string()).glyphs[0].advance);
                let got = ((f64::from(line.glyphs[0].advance) - alone) * upem).round();
                assert_eq!(got, want, "{a}{b} in {file}, wght {weight:?}");
                compared += 1;
                kerned += usize::from(want != 0.0);
            }
        }
        assert!(compared > 7000, "compared {compared} pairs in {file}");
        assert!(kerned > 500, "{kerned} pairs kern in {file}");
        let (av, va) = (font.glyph_index('A').unwrap(), font.glyph_index('V').unwrap());
        assert!(font.kerning(av, va) < -10.0 && listed.contains_key(&(av, va)));
    }
}

/// Across whole fonts, the pair list and per-pair queries agree: every listed pair kerns by its
/// listed amount, and a spread of pairs left out of the list doesn't kern.
#[test]
fn pair_list_matches_queries() {
    for (file, weight) in [
        ("Inter-Regular.otf", None),
        ("InterVariable-Latin.ttf", None),
        ("InterVariable-Latin.ttf", Some(800.0)),
    ] {
        let bytes = data(file);
        let mut font = Font::from_bytes(&bytes, 0, FontScaling::None).unwrap();
        if let Some(w) = weight {
            font.set_variation("wght", w);
        }
        let (pairs, _) = font.kerning_pairs();
        for &(l, r, v) in &pairs {
            assert_eq!(font.kerning(l, r), v, "{l} {r} in {file}");
        }
        let listed: std::collections::HashSet<(u16, u16)> = pairs.iter().map(|&(l, r, _)| (l, r)).collect();
        let n = font.glyph_count();
        for l in (0..n).step_by(5) {
            for r in (0..n).step_by(3) {
                if !listed.contains(&(l, r)) {
                    assert_eq!(font.kerning(l, r), 0.0, "{l} {r} in {file}");
                }
            }
        }
    }
}
