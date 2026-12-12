//! Absolute line heights and containing-block struts, independent of span order.
#![cfg(feature = "shaping")]

use std::sync::Arc;

use glyphux_gpu::paragraph::{Band, LineStrut, ParagraphStyle, Span, VerticalAlign, layout, layout_around_into};
use glyphux_gpu::{Shaper, ShapingFont};

fn font() -> ShapingFont {
    let bytes = include_bytes!("../../../examples/web-demo/assets/InterVariable-Latin.ttf");
    ShapingFont::new(0, Arc::new(bytes.to_vec()), 0).unwrap()
}

fn extents(font: &ShapingFont, size: f32, height: f32) -> LineStrut {
    let m = font.metrics();
    LineStrut::new(m.ascender as f32 * size, -m.descender as f32 * size, height)
}

fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.0001, "{actual} != {expected}");
}

#[test]
fn mixed_sizes_union_each_runs_half_leading() {
    let font = font();
    let small = extents(&font, 20.0, 30.0);
    let large = extents(&font, 30.0, 30.0);
    let above = small.above.max(large.above);
    let height = above + small.below.max(large.below);
    assert!(height > 30.0);
    for sizes in [[30.0, 20.0], [20.0, 30.0]] {
        let spans: Vec<_> = sizes
            .into_iter()
            .enumerate()
            .map(|(i, size)| Span {
                range: i..i + 1,
                size,
                line_height: Some(30.0),
                ..Default::default()
            })
            .collect();
        let p = layout(
            &mut Shaper::new(),
            "ab",
            &spans,
            &[&[&font]],
            &ParagraphStyle::default(),
            ShapingFont::has_glyph,
        );
        near(p.lines[0].baseline, above);
        near(p.height, height);
    }
}

#[test]
fn containing_block_strut_does_not_depend_on_first_span() {
    let font = font();
    let strut = extents(&font, 20.0, 50.0);
    let style = ParagraphStyle {
        strut: Some(strut),
        ..Default::default()
    };
    for text in ["small", "small\n\nsmall", "\n"] {
        let spans = [Span {
            range: 0..text.len(),
            size: 8.0,
            line_height: Some(10.0),
            ..Default::default()
        }];
        let p = layout(
            &mut Shaper::new(),
            text,
            &spans,
            &[&[&font]],
            &style,
            ShapingFont::has_glyph,
        );
        for line in &p.lines {
            near(line.height, 50.0);
            near(line.baseline - line.top, strut.above);
        }
        near(p.height, p.lines.len() as f32 * 50.0);
    }
}

#[test]
fn raised_and_top_aligned_text_use_their_own_line_height() {
    let font = font();
    let strut = extents(&font, 20.0, 30.0);
    for align in [VerticalAlign::Raise(15.0), VerticalAlign::Top, VerticalAlign::Bottom] {
        let span = Span {
            range: 0..1,
            size: 12.0,
            line_height: Some(60.0),
            vertical_align: align,
            ..Default::default()
        };
        let style = ParagraphStyle {
            strut: Some(strut),
            ..Default::default()
        };
        let p = layout(
            &mut Shaper::new(),
            "x",
            &[span],
            &[&[&font]],
            &style,
            ShapingFont::has_glyph,
        );
        let own = extents(&font, 12.0, 60.0);
        match align {
            VerticalAlign::Raise(r) => {
                near(
                    p.height,
                    strut.above.max(own.above + r) + strut.below.max(own.below - r),
                );
                near(p.glyphs[0].y, p.lines[0].baseline - r);
            }
            VerticalAlign::Top | VerticalAlign::Bottom => {
                near(p.height, 60.0);
                near(p.glyphs[0].y, own.above);
            }
        }
    }
}

#[test]
fn a_strut_intersects_bands_even_when_text_is_shorter() {
    let font = font();
    let text = "one two three four five";
    let spans = [Span {
        range: 0..text.len(),
        size: 12.0,
        line_height: Some(15.0),
        ..Default::default()
    }];
    let style = ParagraphStyle {
        width: Some(150.0),
        strut: Some(extents(&font, 20.0, 60.0)),
        ..Default::default()
    };
    let bands = [Band {
        top: 40.0,
        bottom: 80.0,
        left: 75.0,
        right: 0.0,
    }];
    let mut p = glyphux_gpu::paragraph::Paragraphs::default();
    layout_around_into(
        &mut Shaper::new(),
        text,
        &spans,
        &[&[&font]],
        &style,
        &bands,
        ShapingFont::has_glyph,
        &mut p,
    );
    assert!(p.lines.len() > 1);
    near(p.lines[0].height, 60.0);
    near(p.lines[0].inset[0], 75.0);
    assert!(p.lines[0].width <= 75.0);
}
