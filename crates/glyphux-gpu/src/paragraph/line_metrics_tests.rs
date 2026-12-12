use super::*;
use std::sync::Arc;

#[test]
fn direct_ascii_uses_final_metrics_while_emitting_glyphs() {
    let bytes = include_bytes!("../../../../examples/web-demo/assets/InterVariable-Latin.ttf");
    let font = ShapingFont::new(0, Arc::new(bytes.to_vec()), 0).unwrap();
    let mut shaper = Shaper::new();
    for text in ["AVATAR To.", "x  ", "   "] {
        for height in [0.0, 10.0, 30.0] {
            let span = Span {
                range: 0..text.len(),
                size: 20.0,
                line_height: Some(height),
                ..Default::default()
            };
            let style = ParagraphStyle {
                strut: Some(LineStrut::new(16.0, 4.0, 40.0)),
                ..Default::default()
            };
            let expected = layout(
                &mut shaper,
                text,
                std::slice::from_ref(&span),
                &[&[&font]],
                &style,
                ShapingFont::has_glyph,
            );
            let (above, height) = span_extents(&font, &span, &style);
            let mut glyphs = Vec::new();
            let line = ascii_line_into_with_metrics(
                &mut shaper,
                text,
                &font,
                span.size,
                0.0,
                LineStrut {
                    above,
                    below: height - above,
                },
                &mut glyphs,
                |glyph, x, y, advance, cluster| (glyph, x, y, advance, cluster),
            )
            .unwrap();
            let wanted: Vec<_> = expected
                .glyphs
                .iter()
                .map(|g| (g.glyph, g.x, g.y, g.advance, g.cluster as u32))
                .collect();
            assert_eq!(glyphs, wanted);
            assert_eq!(
                (line.baseline, line.height, line.width),
                (expected.lines[0].baseline, expected.height, expected.lines[0].width)
            );
        }
    }
}

#[test]
fn explicit_line_metrics_agree_with_and_without_shortcuts() {
    let bytes = include_bytes!("../../../../examples/web-demo/assets/InterVariable-Latin.ttf");
    let font = ShapingFont::new(0, Arc::new(bytes.to_vec()), 0).unwrap();
    let fonts: &[&[&ShapingFont]] = &[&[&font]];
    let mut shaper = Shaper::new();
    for text in ["one two three four", "leading and trailing  ", "x\n\nx", ""] {
        for height in [0.0, 10.0, 30.0] {
            for strut in [None, Some(LineStrut::new(16.0, 4.0, 40.0))] {
                for width in [None, Some(50.0)] {
                    let spans = [Span {
                        range: 0..text.len(),
                        size: 20.0,
                        line_height: Some(height),
                        ..Default::default()
                    }];
                    let style = ParagraphStyle {
                        width,
                        strut,
                        ..Default::default()
                    };
                    let mut expected = Paragraphs::default();
                    let mut actual = Paragraphs::default();
                    let input = |shortcuts| Input {
                        text,
                        spans: &spans,
                        fonts,
                        style: &style,
                        bands: &[],
                        shortcuts,
                    };
                    lay_out(&mut shaper, &input(false), ShapingFont::has_glyph, &mut expected);
                    lay_out(&mut shaper, &input(true), ShapingFont::has_glyph, &mut actual);
                    assert_eq!(actual, expected, "{text:?}, height {height}, {style:?}");
                }
            }
        }
    }
}
