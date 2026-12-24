#![cfg(feature = "font")]

#[path = "support/variable_font.rs"]
mod fixture;
#[path = "support/sfnt.rs"]
mod sfnt;

use glyphux::io::font::{Font, FontScaling};

/// A glyph with more variations than ttf-parser keeps on the stack (32) still has its outline, at the default instance
/// and moved by every one of them. San Francisco's letters have 54.
#[test]
fn glyphs_with_many_variations_have_outlines() {
    for tuples in [1, 32, 33, 54, 200] {
        let data = fixture::font(tuples);
        let mut font = Font::from_bytes(&data, 0, FontScaling::None).unwrap();
        for (wght, part) in [(400.0, 0.0), (900.0, 1.0), (650.0, 0.5)] {
            assert!(font.set_variation("wght", wght));
            let shape = font.glyph_by_index(0).unwrap().shape;
            assert_eq!(shape.contours.len(), 1, "{tuples} variations at {wght}");
            let (bounds, moved) = (shape.bounds(), f64::from(tuples) * part);
            assert!(
                (bounds.left - moved).abs() < 0.01 && (bounds.right - moved - 100.0).abs() < 0.01,
                "{tuples} variations at {wght}: {bounds:?}"
            );
        }
    }
}
