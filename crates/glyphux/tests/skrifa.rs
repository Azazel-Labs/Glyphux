//! Glyphs loaded through skrifa are the ones ttf-parser gives.

use glyphux::io::font::Font;
use glyphux::io::skrifa::{self, FontScaling, ShapePen};
use glyphux::{Segment, Shape};

use ::skrifa::instance::{LocationRef, Size};
use ::skrifa::outline::{DrawError, DrawSettings};
use ::skrifa::{FontRef, GlyphId, MetadataProvider};

fn read(file: &str) -> Vec<u8> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/web-demo/assets/");
    std::fs::read(format!("{dir}{file}")).unwrap()
}

/// How far apart two outlines' points are at most, or `None` if their edges are of other kinds.
fn difference(a: &Shape, b: &Shape) -> Option<f64> {
    let mut most: f64 = 0.0;
    if a.contours.len() != b.contours.len() {
        return None;
    }
    for (a, b) in a.contours.iter().zip(&b.contours) {
        if a.edges.len() != b.edges.len() {
            return None;
        }
        for (a, b) in a.edges.iter().zip(&b.edges) {
            let points = match (&a.segment, &b.segment) {
                (Segment::Linear(a), Segment::Linear(b)) => a.iter().zip(b.iter()),
                (Segment::Quadratic(a), Segment::Quadratic(b)) => a.iter().zip(b.iter()),
                (Segment::Cubic(a), Segment::Cubic(b)) => a.iter().zip(b.iter()),
                _ => return None,
            };
            for (&a, &b) in points {
                most = most.max((a - b).length());
            }
        }
    }
    Some(most)
}

/// Every glyph of TrueType, CFF and variable fonts.
#[test]
fn skrifa_and_ttf_parser_load_the_same_glyphs() {
    for (file, weights) in [
        ("Inter-Regular.otf", &[None][..]),
        (
            "InterVariable-Latin.ttf",
            &[None, Some(100.0), Some(555.0), Some(900.0)],
        ),
        ("NotoSansJP-Subset.ttf", &[None]),
        ("NotoSansArabic-Subset.ttf", &[None]),
    ] {
        let data = read(file);
        let font = FontRef::new(&data).unwrap();
        for &weight in weights {
            let mut other = Font::from_bytes(&data, 0, FontScaling::None).unwrap();
            let location = font.axes().location(weight.map(|w| ("wght", w)));
            if let Some(w) = weight {
                assert!(other.set_variation("wght", w));
            }
            let mut outlines = 0;
            for id in 0..other.glyph_count() {
                let a = skrifa::glyph(&font, GlyphId::from(id), &location, FontScaling::None).unwrap();
                let b = other.glyph_by_index(id).unwrap();
                let far = difference(&a.shape, &b.shape);
                assert!(
                    far.is_some_and(|d| d < 0.02),
                    "{file} at {weight:?}, glyph {id}: {far:?}"
                );
                assert!(
                    (a.advance - b.advance).abs() <= 1.0,
                    "{file} at {weight:?}, glyph {id}: {} and {} wide",
                    a.advance,
                    b.advance
                );
                outlines += usize::from(!a.shape.contours.is_empty());
            }
            assert!(outlines > 20, "{file}: only {outlines} outlines");
        }
    }
}

#[test]
fn scaling_and_missing_glyphs() {
    let data = read("Inter-Regular.otf");
    let font = FontRef::new(&data).unwrap();
    let id = font.charmap().map('A').unwrap();
    let at = LocationRef::default();
    let em = f64::from(font.metrics(Size::unscaled(), at).units_per_em);
    let raw = skrifa::glyph(&font, id, at, FontScaling::None).unwrap();
    let ems = skrifa::glyph(&font, id, at, FontScaling::EmNormalized).unwrap();
    assert!((raw.advance / em - ems.advance).abs() < 1e-12);
    assert!((raw.shape.bounds().right / em - ems.shape.bounds().right).abs() < 1e-12);

    let space = font.charmap().map(' ').unwrap();
    let space = skrifa::glyph(&font, space, at, FontScaling::EmNormalized).unwrap();
    assert!(space.shape.contours.is_empty() && space.advance > 0.0);

    let missing = GlyphId::new(60_000);
    assert!(matches!(
        skrifa::glyph(&font, missing, at, FontScaling::None),
        Err(DrawError::GlyphNotFound(id)) if id == missing
    ));
}

/// The pen by itself, at a size skrifa scales to.
#[test]
fn the_pen_draws_at_a_size() {
    let data = read("Inter-Regular.otf");
    let font = FontRef::new(&data).unwrap();
    let id = font.charmap().map('A').unwrap();
    let at = LocationRef::default();
    let mut pen = ShapePen::default();
    let outline = font.outline_glyphs().get(id).unwrap();
    outline
        .draw(DrawSettings::unhinted(Size::new(32.0), at), &mut pen)
        .unwrap();
    let ems = skrifa::glyph(&font, id, at, FontScaling::EmNormalized).unwrap().shape;
    assert!((pen.into_shape().bounds().right / 32.0 - ems.bounds().right).abs() < 0.001);
}
