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
                        ordered: shortcuts && ordered(&spans),
                    };
                    lay_out(&mut shaper, &input(false), ShapingFont::has_glyph, &mut expected);
                    lay_out(&mut shaper, &input(true), ShapingFont::has_glyph, &mut actual);
                    assert_eq!(actual, expected, "{text:?}, height {height}, {style:?}");
                }
            }
        }
    }
}

#[test]
fn later_tall_runs_and_objects_respect_every_intersected_band() {
    let bytes = include_bytes!("../../../../examples/web-demo/assets/InterVariable-Latin.ttf");
    let font = ShapingFont::new(0, Arc::new(bytes.to_vec()), 0).unwrap();
    let mut shaper = Shaper::new();
    for align in [
        VerticalAlign::Raise(0.0),
        VerticalAlign::Raise(30.0),
        VerticalAlign::Top,
        VerticalAlign::Bottom,
    ] {
        for object in [false, true] {
            let text = "AA BB CC DD EE FF GG HH";
            let spans = [
                Span {
                    range: 0..3,
                    size: 20.0,
                    line_height: Some(20.0),
                    ..Default::default()
                },
                Span {
                    range: 3..5,
                    size: 60.0,
                    line_height: Some(60.0),
                    vertical_align: align,
                    inline_box: object.then_some(InlineBox {
                        width: 90.0,
                        ascent: 48.0,
                        descent: 12.0,
                    }),
                    ..Default::default()
                },
                Span {
                    range: 5..text.len(),
                    size: 20.0,
                    line_height: Some(20.0),
                    ..Default::default()
                },
            ];
            let bands = [
                Band {
                    top: 0.0,
                    bottom: 20.0,
                    left: 60.0,
                    right: 0.0,
                },
                Band {
                    top: 20.0,
                    bottom: 80.0,
                    left: 150.0,
                    right: 0.0,
                },
            ];
            let style = ParagraphStyle {
                width: Some(300.0),
                strut: Some(LineStrut::new(16.0, 4.0, 20.0)),
                ..Default::default()
            };
            let mut out = Paragraphs::default();
            layout_around_into(
                &mut shaper,
                text,
                &spans,
                &[&[&font]],
                &style,
                &bands,
                ShapingFont::has_glyph,
                &mut out,
            );
            assert!(out.lines.len() > 1);
            for line in &out.lines {
                let inset = room(&bands, line.top, line.height);
                assert!(
                    line.x >= inset[0] && line.x + line.width <= 300.01 - inset[1],
                    "{align:?}, object={object}: {line:?}"
                );
            }
        }
    }
}

/// A span with a line box of its own: a set line height is all it takes up, whichever font draws it, and with
/// none each font it's drawn in counts by its natural height too.
#[test]
fn a_spans_line_box_holds_whichever_fonts_draw_it() {
    let latin = include_bytes!("../../../../examples/web-demo/assets/InterVariable-Latin.ttf");
    let thai = include_bytes!("../../../../examples/web-demo/assets/NotoSansThai-Subset.ttf");
    let latin = ShapingFont::new(0, Arc::new(latin.to_vec()), 0).unwrap();
    let thai = ShapingFont::new(1, Arc::new(thai.to_vec()), 0).unwrap();
    let mut shaper = Shaper::new();
    let mut lay = |text: &str, line_height, line_box, vertical_align| {
        let spans = [Span {
            range: 0..text.len(),
            size: 20.0,
            line_height,
            line_box,
            vertical_align,
            ..Default::default()
        }];
        let style = ParagraphStyle::default();
        let fonts: &[&[&ShapingFont]] = &[&[&latin, &thai]];
        let p = layout(&mut shaper, text, &spans, fonts, &style, ShapingFont::has_glyph);
        assert_eq!(p.lines.len(), 1);
        assert_eq!(p.glyphs.iter().any(|g| g.font == 1), text.contains('\u{e17}'));
        (p.lines[0].baseline, p.lines[0].height)
    };
    let natural = |f: &ShapingFont| {
        let (a, d, h) = line_metrics(f, 20.0, 1.0);
        LineStrut::new(a, d, h)
    };
    let (a, d, _) = line_metrics(&latin, 20.0, 1.0);
    let (mixed, only) = ("ab \u{e17}\u{e19}", "\u{e17}\u{e19}");
    for align in [VerticalAlign::default(), VerticalAlign::Top, VerticalAlign::Bottom] {
        for height in [10.0, 24.0, 60.0] {
            let own = LineStrut::new(a, d, height);
            let plain = lay("ab", Some(height), Some(own), align);
            assert_eq!(plain, lay("ab", Some(height), None, align));
            assert_eq!(lay(mixed, Some(height), Some(own), align), plain, "{height}, {align:?}");
            assert_eq!(lay(only, Some(height), Some(own), align), plain, "{height}, {align:?}");
        }
    }
    let both = natural(&latin).union(natural(&thai));
    assert!(both != natural(&latin), "fonts of different heights");
    for text in [mixed, only] {
        let line = lay(text, None, Some(natural(&latin)), VerticalAlign::default());
        assert_eq!(line, (both.above, both.above + both.below));
    }
    // Without a line box, a set height is centered on each font, as it was.
    assert!(lay(mixed, Some(24.0), None, VerticalAlign::default()).1 > 24.0);
}
