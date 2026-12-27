//! Text by its language and script: a font's shapes for a language, and letters that join.
#![cfg(feature = "shaping")]
use std::sync::Arc;

use glyphux_gpu::paragraph::{LaidGlyph, LineBreaking, ParagraphStyle, SpaceHandling, Span, VerticalAlign, layout};
use glyphux_gpu::{Shaper, ShapingFont, split_runs};

fn font(id: u32, name: &str) -> ShapingFont {
    let path = format!("{}/../../examples/web-demo/assets/{name}", env!("CARGO_MANIFEST_DIR"));
    ShapingFont::new(id, Arc::new(std::fs::read(path).unwrap()), 0).unwrap()
}

fn span(range: std::ops::Range<usize>) -> Span {
    Span {
        range,
        fonts: 0,
        size: 20.0,
        style: 0,
        language: None,
        letter_spacing: 0.0,
        inline_box: None,
        vertical_align: VerticalAlign::default(),
        edges: [0.0; 2],
        spaces: SpaceHandling::Hang,
        nowrap: false,
        breaking: LineBreaking::default(),
        line_height: None,
        line_box: None,
    }
}

fn lay(shaper: &mut Shaper, text: &str, spans: &[Span], width: Option<f32>) -> Vec<LaidGlyph> {
    let (latin, arabic) = (font(0, "InterVariable-Latin.ttf"), font(1, "NotoSansArabic-Subset.ttf"));
    let list: &[&ShapingFont] = &[&latin, &arabic];
    let style = ParagraphStyle {
        width,
        ..Default::default()
    };
    layout(shaper, text, spans, &[list], &style, ShapingFont::has_glyph).glyphs
}

/// The glyphs by the letter each is of, whichever line it's on.
fn shapes(glyphs: &[LaidGlyph]) -> Vec<(usize, u32)> {
    let mut all: Vec<_> = glyphs.iter().map(|g| (g.cluster, g.glyph)).collect();
    all.sort_unstable();
    all
}

#[test]
fn letters_that_join_take_no_spacing() {
    let mut shaper = Shaper::new();
    let text = "كتاب";
    let plain = lay(&mut shaper, text, &[span(0..text.len())], None);
    let mut spaced = span(0..text.len());
    spaced.letter_spacing = 7.0;
    assert_eq!(plain, lay(&mut shaper, text, &[spaced.clone()], None));
    spaced.range = 0..4;
    let latin = lay(&mut shaper, "abcd", &[spaced], None);
    let close = lay(&mut shaper, "abcd", &[span(0..4)], None);
    assert!((latin[3].x - close[3].x - 21.0).abs() < 1e-3);
}

#[test]
fn a_word_broken_inside_keeps_its_joined_shapes() {
    let mut shaper = Shaper::new();
    let text = "ببببببب";
    let whole = lay(&mut shaper, text, &[span(0..text.len())], None);
    let broken = lay(&mut shaper, text, &[span(0..text.len())], Some(20.0));
    assert!(broken.iter().any(|g| g.y != broken[0].y), "more than one line");
    assert_eq!(shapes(&whole), shapes(&broken));
}

#[test]
fn letters_join_across_spans_but_not_across_an_edge() {
    let mut shaper = Shaper::new();
    let text = "ببب";
    let whole = shapes(&lay(&mut shaper, text, &[span(0..6)], None));
    let mut parts = [span(0..2), span(2..6)];
    parts[1].style = 1;
    assert_eq!(whole, shapes(&lay(&mut shaper, text, &parts, None)));
    parts[1].edges[0] = 5.0;
    assert_ne!(whole, shapes(&lay(&mut shaper, text, &parts, None)));
}

#[test]
fn a_span_language_leaves_the_shapers_as_it_was() {
    let mut shaper = Shaper::new();
    shaper.language = harfrust::Language::new("tr");
    let mut spans = [span(0..3), span(3..6)];
    spans[1].language = harfrust::Language::new("ur");
    lay(&mut shaper, "abcdef", &spans, None);
    assert_eq!(shaper.language, harfrust::Language::new("tr"));
}

#[test]
fn a_joiner_stays_with_its_letters() {
    let (latin, arabic) = (font(0, "InterVariable-Latin.ttf"), font(1, "NotoSansArabic-Subset.ttf"));
    for joiner in ['\u{200c}', '\u{200d}', '\u{34f}'] {
        let text = format!("ب{joiner}ب");
        assert_eq!(
            split_runs(&[&latin, &arabic], &text),
            [(1, 0..text.len())],
            "{joiner:?}"
        );
    }
}
