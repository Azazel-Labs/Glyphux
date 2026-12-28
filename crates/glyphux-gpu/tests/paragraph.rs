//! Paragraph layout: breaking, wrapping, mixed sizes, fallback with bidi, alignment.
#![cfg(feature = "shaping")]
use std::sync::Arc;

use glyphux_gpu::paragraph::{
    BreakWords, INLINE_BOX, InlineBox, LaidGlyph, LineBreaking, ParagraphStyle, Paragraphs, Span, VerticalAlign, layout,
};
use glyphux_gpu::text::Align;
use glyphux_gpu::{Shaper, ShapingFont};

fn font(id: u32, name: &str) -> ShapingFont {
    let path = format!("{}/../../examples/web-demo/assets/{name}", env!("CARGO_MANIFEST_DIR"));
    ShapingFont::new(id, Arc::new(std::fs::read(path).unwrap()), 0).unwrap()
}

fn lay(text: &str, spans: &[Span], style: ParagraphStyle) -> Paragraphs {
    let latin = font(0, "InterVariable-Latin.ttf");
    let arabic = font(1, "NotoSansArabic-Subset.ttf");
    let list: &[&ShapingFont] = &[&latin, &arabic];
    layout(&mut Shaper::new(), text, spans, &[list], &style, ShapingFont::has_glyph)
}

fn one(text: &str, size: f32) -> Vec<Span> {
    vec![Span {
        range: 0..text.len(),
        fonts: 0,
        size,
        style: 0,
        language: None,
        letter_spacing: 0.0,
        inline_box: None,
        vertical_align: VerticalAlign::default(),
        edges: [0.0; 2],
        spaces: glyphux_gpu::paragraph::SpaceHandling::Hang,
        nowrap: false,
        breaking: LineBreaking::default(),
        line_height: None,
        line_box: None,
    }]
}

/// `before`, a box `b` (as U+FFFC), then `after`, all at `size`: the text and its spans.
fn with_box(before: &str, b: InlineBox, after: &str, size: f32) -> (String, Vec<Span>) {
    let text = format!("{before}\u{fffc}{after}");
    let at = before.len();
    let end = at + '\u{fffc}'.len_utf8();
    let span = |range, inline_box| Span {
        range,
        fonts: 0,
        size,
        style: 0,
        language: None,
        letter_spacing: 0.0,
        inline_box,
        vertical_align: VerticalAlign::default(),
        edges: [0.0; 2],
        spaces: glyphux_gpu::paragraph::SpaceHandling::Hang,
        nowrap: false,
        breaking: LineBreaking::default(),
        line_height: None,
        line_box: None,
    };
    let spans = vec![span(0..at, None), span(at..end, Some(b)), span(end..text.len(), None)];
    (text, spans)
}

#[test]
fn an_inline_box_sits_in_its_line_as_wide_as_it_is() {
    let b = InlineBox {
        width: 40.0,
        ascent: 10.0,
        descent: 0.0,
    };
    let (text, spans) = with_box("ab", b, "cd", 20.0);
    let p = lay(&text, &spans, ParagraphStyle::default());
    assert_eq!(p.lines.len(), 1);
    let boxes: Vec<_> = p.glyphs.iter().filter(|g| g.glyph == INLINE_BOX).collect();
    assert_eq!(boxes.len(), 1, "one place for the box");
    let at = boxes[0];
    assert_eq!(at.advance, 40.0);
    assert_eq!(at.cluster, 2);
    assert_eq!(at.y, p.lines[0].baseline, "the box's place is on the baseline");
    let c = p.glyphs.iter().find(|g| g.cluster == text.find('c').unwrap()).unwrap();
    assert!(
        (c.x - (at.x + 40.0)).abs() < 1e-3,
        "text after the box starts at its right edge"
    );
    let plain = lay("abcd", &one("abcd", 20.0), ParagraphStyle::default());
    assert!((p.lines[0].width - (plain.lines[0].width + 40.0)).abs() < 0.5);
    // A short box leaves the line as tall as its text.
    assert!((p.lines[0].height - plain.lines[0].height).abs() < 1e-3);
}

#[test]
fn a_tall_inline_box_makes_its_line_tall() {
    let b = InlineBox {
        width: 20.0,
        ascent: 80.0,
        descent: 10.0,
    };
    let (text, spans) = with_box("ab", b, "cd", 20.0);
    let p = lay(&text, &spans, ParagraphStyle::default());
    let plain = lay("abcd", &one("abcd", 20.0), ParagraphStyle::default());
    let l = &p.lines[0];
    assert!(l.height >= 90.0 - 1e-3, "{} tall", l.height);
    assert!(l.baseline - l.top >= 80.0 - 1e-3, "room above the baseline for the box");
    assert!(l.baseline > plain.lines[0].baseline);
}

#[test]
fn lines_break_around_inline_boxes() {
    let b = InlineBox {
        width: 60.0,
        ascent: 30.0,
        descent: 0.0,
    };
    let (text, spans) = with_box("abc ", b, " def", 20.0);
    let style = ParagraphStyle {
        width: Some(70.0),
        ..ParagraphStyle::default()
    };
    let p = lay(&text, &spans, style);
    assert_eq!(
        p.lines.len(),
        3,
        "{:?}",
        p.lines.iter().map(|l| &text[l.range.clone()]).collect::<Vec<_>>()
    );
    let middle = &p.lines[1];
    assert_eq!(text[middle.range.clone()].trim_end(), "\u{fffc}");
    assert!((middle.width - 60.0).abs() < 1e-3, "{} wide", middle.width);
    assert!(middle.height >= p.lines[0].height);
    let at = p.glyphs.iter().find(|g| g.glyph == INLINE_BOX).unwrap();
    assert_eq!(at.y, middle.baseline);
}

/// `with_box`, its box aligned by `align`.
fn with_aligned_box(b: InlineBox, align: VerticalAlign) -> (String, Vec<Span>) {
    let (text, mut spans) = with_box("ab", b, "cd", 20.0);
    spans[1].vertical_align = align;
    (text, spans)
}

fn box_of(p: &Paragraphs) -> &LaidGlyph {
    p.glyphs.iter().find(|g| g.glyph == INLINE_BOX).unwrap()
}

#[test]
fn raised_text_sits_above_the_baseline_and_makes_its_line_taller() {
    let mut spans = one("abcd", 20.0);
    spans[0].range = 0..2;
    spans.push(Span {
        range: 2..4,
        vertical_align: VerticalAlign::Raise(5.0),
        ..spans[0].clone()
    });
    let p = lay("abcd", &spans, ParagraphStyle::default());
    let plain = lay("abcd", &one("abcd", 20.0), ParagraphStyle::default());
    let (l, flat) = (&p.lines[0], &plain.lines[0]);
    let a = &p.glyphs[0];
    let c = p.glyphs.iter().find(|g| g.cluster == 2).unwrap();
    assert_eq!(a.y, l.baseline);
    assert!((c.y - (l.baseline - 5.0)).abs() < 1e-3, "{} vs {}", c.y, l.baseline);
    assert!(
        (l.height - (flat.height + 5.0)).abs() < 1e-3,
        "{} vs {}",
        l.height,
        flat.height
    );
    assert!((l.baseline - l.top - (flat.baseline - flat.top + 5.0)).abs() < 1e-3);
    // Lowered, it reaches below instead: the baseline stays put.
    spans[1].vertical_align = VerticalAlign::Raise(-5.0);
    let p = lay("abcd", &spans, ParagraphStyle::default());
    let l = &p.lines[0];
    assert!((l.baseline - l.top - (flat.baseline - flat.top)).abs() < 1e-3);
    assert!((l.height - (flat.height + 5.0)).abs() < 1e-3);
}

#[test]
fn a_raised_box_moves_its_place() {
    let b = InlineBox {
        width: 10.0,
        ascent: 10.0,
        descent: 0.0,
    };
    let (text, spans) = with_aligned_box(b, VerticalAlign::Raise(-4.0));
    let p = lay(&text, &spans, ParagraphStyle::default());
    assert!((box_of(&p).y - (p.lines[0].baseline + 4.0)).abs() < 1e-3);
}

#[test]
fn boxes_at_the_top_or_bottom_of_their_line() {
    let plain = lay("abcd", &one("abcd", 20.0), ParagraphStyle::default());
    let flat = &plain.lines[0];
    let above = flat.baseline - flat.top;
    // A short box at the top: its top on the line's, the line as it was.
    let short = InlineBox {
        width: 10.0,
        ascent: 5.0,
        descent: 0.0,
    };
    let (text, spans) = with_aligned_box(short, VerticalAlign::Top);
    let p = lay(&text, &spans, ParagraphStyle::default());
    let l = &p.lines[0];
    assert!((box_of(&p).y - (l.top + 5.0)).abs() < 1e-3);
    assert!((l.height - flat.height).abs() < 1e-3);
    // At the bottom: its bottom on the line's.
    let (text, spans) = with_aligned_box(short, VerticalAlign::Bottom);
    let p = lay(&text, &spans, ParagraphStyle::default());
    let l = &p.lines[0];
    assert!((box_of(&p).y - (l.top + l.height)).abs() < 1e-3);
    // A tall one at the top grows the line down, the text's baseline where it was.
    let tall = InlineBox {
        width: 10.0,
        ascent: 50.0,
        descent: 10.0,
    };
    let (text, spans) = with_aligned_box(tall, VerticalAlign::Top);
    let p = lay(&text, &spans, ParagraphStyle::default());
    let l = &p.lines[0];
    assert!((l.height - 60.0).abs() < 1e-3, "{} tall", l.height);
    assert!((l.baseline - l.top - above).abs() < 1e-3);
    assert!((box_of(&p).y - (l.top + 50.0)).abs() < 1e-3);
    // At the bottom, it grows the line up: the text's baseline moves down with the line's bottom.
    let (text, spans) = with_aligned_box(tall, VerticalAlign::Bottom);
    let p = lay(&text, &spans, ParagraphStyle::default());
    let l = &p.lines[0];
    assert!((l.height - 60.0).abs() < 1e-3);
    assert!((l.top + l.height - l.baseline - (flat.height - above)).abs() < 1e-3);
    assert!((box_of(&p).y - (l.top + 50.0)).abs() < 1e-3);
}

#[test]
fn an_inline_box_takes_its_place_in_right_to_left_text() {
    let b = InlineBox {
        width: 30.0,
        ascent: 10.0,
        descent: 0.0,
    };
    let (text, spans) = with_box("تكبير ", b, " تكبير", 20.0);
    let p = lay(&text, &spans, ParagraphStyle::default());
    assert!(p.lines[0].rtl);
    let at = p.glyphs.iter().find(|g| g.glyph == INLINE_BOX).unwrap();
    assert_eq!(at.advance, 30.0);
    let end = at.cluster + '\u{fffc}'.len_utf8();
    let (before, after): (Vec<&LaidGlyph>, Vec<&LaidGlyph>) = p
        .glyphs
        .iter()
        .filter(|g| g.glyph != INLINE_BOX && g.font == 1)
        .partition(|g| g.cluster < at.cluster);
    assert!(
        before.iter().all(|g| g.x >= at.x + 30.0 - 1e-3),
        "text before the box is to its right"
    );
    assert!(
        after.iter().all(|g| g.cluster >= end && g.x <= at.x + 1e-3),
        "text after the box is to its left"
    );
}

#[test]
fn hard_breaks_make_lines() {
    let text = "first\n\nthird";
    let p = lay(text, &one(text, 20.0), ParagraphStyle::default());
    assert_eq!(p.lines.len(), 3);
    assert_eq!(p.lines[1].glyphs.len(), 0, "the empty line has no glyphs");
    assert!(p.lines[2].baseline > p.lines[1].baseline && p.lines[1].baseline > p.lines[0].baseline);
}

#[test]
fn wraps_at_spaces_within_the_width() {
    let text = "Sphinx of black quartz, judge my vow.";
    let style = ParagraphStyle {
        width: Some(120.0),
        ..ParagraphStyle::default()
    };
    let p = lay(text, &one(text, 20.0), style);
    assert!(p.lines.len() > 2, "{} lines", p.lines.len());
    let mut joined = String::new();
    for line in &p.lines {
        assert!(line.width <= 120.0 + 1e-3, "{} wide", line.width);
        let s = &text[line.range.clone()];
        assert!(!s.starts_with(' '), "line starts with a space: {s:?}");
        joined.push_str(s);
    }
    assert_eq!(joined, text, "lines cover the text");
}

#[test]
fn breaks_long_words_between_clusters() {
    let text = "Supercalifragilisticexpialidocious";
    let style = ParagraphStyle {
        width: Some(60.0),
        ..ParagraphStyle::default()
    };
    let p = lay(text, &one(text, 20.0), style);
    assert!(p.lines.len() > 3);
    assert!(p.lines.iter().all(|l| l.width <= 60.0 + 1e-3));
}

#[test]
fn words_that_never_break_overflow_their_line() {
    let text = "a Supercalifragilisticexpialidocious b";
    let style = ParagraphStyle {
        width: Some(60.0),
        break_words: BreakWords::Never,
        ..ParagraphStyle::default()
    };
    let p = lay(text, &one(text, 20.0), style);
    let lines: Vec<&str> = p.lines.iter().map(|l| text[l.range.clone()].trim_end()).collect();
    assert_eq!(lines, ["a", "Supercalifragilisticexpialidocious", "b"]);
    assert!(p.lines[1].width > 60.0);
}

#[test]
fn breaking_anywhere_fills_each_line() {
    let text = "ab Supercalifragilisticexpialidocious and more words";
    let style = |break_words| ParagraphStyle {
        width: Some(90.0),
        break_words,
        ..ParagraphStyle::default()
    };
    let anywhere = lay(text, &one(text, 20.0), style(BreakWords::Anywhere));
    let overflowing = lay(text, &one(text, 20.0), style(BreakWords::Overflowing));
    // The long word starts on the first line, after "ab ", rather than on a line of its own.
    assert!(text[anywhere.lines[0].range.clone()].starts_with("ab S"));
    assert_eq!(text[overflowing.lines[0].range.clone()].trim_end(), "ab");
    assert!(anywhere.lines.len() <= overflowing.lines.len());
    let mut joined = String::new();
    for line in &anywhere.lines {
        assert!(line.width <= 90.0 + 1e-3, "{} wide", line.width);
        joined.push_str(&text[line.range.clone()]);
    }
    assert_eq!(joined, text, "lines cover the text");
}

#[test]
fn mixed_sizes_share_a_line() {
    let text = "small BIG";
    let spans = [
        Span {
            range: 0..6,
            fonts: 0,
            size: 10.0,
            style: 1,
            language: None,
            letter_spacing: 0.0,
            inline_box: None,
            vertical_align: VerticalAlign::default(),
            edges: [0.0; 2],
            spaces: glyphux_gpu::paragraph::SpaceHandling::Hang,
            nowrap: false,
            breaking: LineBreaking::default(),
            line_height: None,
            line_box: None,
        },
        Span {
            range: 6..9,
            fonts: 0,
            size: 40.0,
            style: 2,
            language: None,
            letter_spacing: 0.0,
            inline_box: None,
            vertical_align: VerticalAlign::default(),
            edges: [0.0; 2],
            spaces: glyphux_gpu::paragraph::SpaceHandling::Hang,
            nowrap: false,
            breaking: LineBreaking::default(),
            line_height: None,
            line_box: None,
        },
    ];
    let p = lay(text, &spans, ParagraphStyle::default());
    assert_eq!(p.lines.len(), 1);
    let big = p.glyphs.iter().filter(|g| g.style == 2).count();
    assert_eq!(big, 3);
    assert!(
        p.glyphs
            .iter()
            .all(|g| g.size == if g.style == 2 { 40.0 } else { 10.0 })
    );
    // The line is as tall as its biggest text needs.
    assert!(p.lines[0].height >= 40.0);
    // Glyphs advance left to right.
    assert!(p.glyphs.windows(2).all(|w| w[1].x >= w[0].x));
}

#[test]
fn fallback_and_bidi_order() {
    let text = "abc تكبير def";
    let p = lay(text, &one(text, 20.0), ParagraphStyle::default());
    assert!(!p.lines[0].rtl);
    let arabic: Vec<_> = p.glyphs.iter().filter(|g| g.font == 1).collect();
    assert!(!arabic.is_empty(), "Arabic falls back to the second font");
    let latin_x = |c: usize| p.glyphs.iter().find(|g| g.cluster == c).unwrap().x;
    let (abc, def) = (latin_x(0), latin_x(text.find("def").unwrap()));
    assert!(
        arabic.iter().all(|g| g.x > abc && g.x < def),
        "Arabic between abc and def"
    );
    // Right to left inside: later clusters further left.
    assert!(arabic.windows(2).all(|w| w[0].cluster >= w[1].cluster));
}

#[test]
fn centers_lines() {
    let text = "centered";
    let style = ParagraphStyle {
        width: Some(300.0),
        align: Align::Center,
        ..ParagraphStyle::default()
    };
    let p = lay(text, &one(text, 20.0), style);
    let l = &p.lines[0];
    assert!((l.x - 0.5 * (300.0 - l.width)).abs() < 1e-3);
    assert_eq!(p.width, 300.0);
}

#[test]
fn aligns_without_wrapping() {
    let text = "Sphinx of black quartz, judge my vow.";
    let style = ParagraphStyle {
        width: Some(100.0),
        wrap: false,
        align: Align::End,
        ..ParagraphStyle::default()
    };
    let p = lay(text, &one(text, 20.0), style);
    assert_eq!(p.lines.len(), 1);
    let l = &p.lines[0];
    assert!(
        (l.x + l.width - 100.0).abs() < 1e-3,
        "right-aligned past the box's left edge"
    );
}

/// `text` in one span at 20 px, but bytes `edged` in a second with `edges`.
fn edged(text: &str, edged: std::ops::Range<usize>, edges: [f32; 2]) -> Vec<Span> {
    let base = one(text, 20.0).remove(0);
    let mut spans = Vec::new();
    if edged.start > 0 {
        spans.push(Span {
            range: 0..edged.start,
            ..base.clone()
        });
    }
    spans.push(Span {
        range: edged.clone(),
        edges,
        ..base.clone()
    });
    if edged.end < text.len() {
        spans.push(Span {
            range: edged.end..text.len(),
            ..base
        });
    }
    spans
}

fn x_of(p: &Paragraphs, cluster: usize) -> f32 {
    p.glyphs.iter().find(|g| g.cluster == cluster).unwrap().x
}

#[test]
fn span_edges_move_the_text_after_them() {
    let plain = lay("abcdef", &one("abcdef", 20.0), ParagraphStyle::default());
    let p = lay(
        "abcdef",
        &edged("abcdef", 2..4, [10.0, 20.0]),
        ParagraphStyle::default(),
    );
    assert_eq!(p.lines.len(), 1);
    assert!(
        (x_of(&p, 1) - x_of(&plain, 1)).abs() < 1e-3,
        "before the span, as it was"
    );
    assert!(
        (x_of(&p, 2) - (x_of(&plain, 2) + 10.0)).abs() < 1e-3,
        "its start edge before it"
    );
    assert!((x_of(&p, 3) - (x_of(&plain, 3) + 10.0)).abs() < 1e-3);
    assert!(
        (x_of(&p, 4) - (x_of(&plain, 4) + 30.0)).abs() < 1e-3,
        "and its end edge after it"
    );
    assert!((p.lines[0].width - (plain.lines[0].width + 30.0)).abs() < 1e-3);
}

#[test]
fn span_edges_take_room_in_the_line_and_go_where_the_span_starts_and_ends() {
    let text = "aaaa bbbb";
    let plain = lay(text, &one(text, 20.0), ParagraphStyle::default());
    let fits = ParagraphStyle {
        width: Some(plain.lines[0].width + 5.0),
        wrap: true,
        ..ParagraphStyle::default()
    };
    assert_eq!(lay(text, &one(text, 20.0), fits).lines.len(), 1);
    // An end edge wider than the room left wraps the last word.
    let p = lay(text, &edged(text, 5..9, [0.0, 10.0]), fits);
    assert_eq!(p.lines.len(), 2);
    // A span broken over two lines: its start edge on the first, its end edge on the second.
    let narrow = ParagraphStyle {
        width: Some(x_of(&plain, 5) + 25.0),
        wrap: true,
        ..ParagraphStyle::default()
    };
    let p = lay(text, &edged(text, 0..9, [10.0, 20.0]), narrow);
    assert_eq!(p.lines.len(), 2);
    assert!((x_of(&p, 0) - 10.0).abs() < 1e-3);
    assert!(x_of(&p, 5).abs() < 1e-3, "the second line starts with no gap");
    let second = &p.lines[1];
    let last = &p.glyphs[second.glyphs.end - 1];
    assert!((second.width - (last.x + last.advance + 20.0)).abs() < 1e-3);
}

#[test]
fn span_edges_swap_in_right_to_left_text() {
    let text = "\u{645}\u{631}\u{62d}\u{628}\u{627}";
    let plain = lay(text, &one(text, 20.0), ParagraphStyle::default());
    assert!(plain.lines[0].rtl);
    // Its start edge is right of it: the glyphs stay put and the line is wider.
    let p = lay(
        text,
        &edged(text, 0..text.len(), [10.0, 0.0]),
        ParagraphStyle::default(),
    );
    for (g, h) in p.glyphs.iter().zip(&plain.glyphs) {
        assert!((g.x - h.x).abs() < 1e-3);
    }
    assert!((p.lines[0].width - (plain.lines[0].width + 10.0)).abs() < 1e-3);
    // Its end edge is left of it: the glyphs move right.
    let p = lay(
        text,
        &edged(text, 0..text.len(), [0.0, 10.0]),
        ParagraphStyle::default(),
    );
    for (g, h) in p.glyphs.iter().zip(&plain.glyphs) {
        assert!((g.x - (h.x + 10.0)).abs() < 1e-3);
    }
}

#[test]
fn lines_may_be_shorter_than_their_glyphs_reach() {
    // As CSS's `line-height` has it: a line is as tall as its spacing says, even below the font's extents, its
    // glyphs centered on it. Both the ASCII shortcuts and the general path, one line and wrapped.
    let m = font(0, "InterVariable-Latin.ttf").metrics();
    let size = 20.0;
    let reach = (m.ascender - m.descender) as f32 * size;
    let spacing = 0.8;
    let h = m.line_height as f32 * size * spacing;
    assert!(h < reach);
    let style = ParagraphStyle {
        line_spacing: spacing,
        ..ParagraphStyle::default()
    };
    for text in [
        "Hello",
        "Héllo",
        "Hello world again and again",
        "Héllo wörld again and again",
    ] {
        let wrapped = ParagraphStyle {
            width: Some(90.0),
            wrap: true,
            ..style
        };
        for style in [&style, &wrapped] {
            let p = lay(text, &one(text, size), *style);
            for (i, l) in p.lines.iter().enumerate() {
                assert!((l.height - h).abs() < 1e-3, "{text:?}: {} vs {h}", l.height);
                assert!((l.top - i as f32 * h).abs() < 1e-3, "{text:?} line {i} at {}", l.top);
                let above = l.baseline - l.top;
                assert!((above - (0.5 * (h - reach) + m.ascender as f32 * size)).abs() < 1e-3);
            }
            assert!((p.height - p.lines.len() as f32 * h).abs() < 1e-3);
        }
    }
}

#[test]
fn preserved_spaces_contribute_to_width_and_alignment_in_both_directions() {
    use glyphux_gpu::paragraph::SpaceHandling;
    for text in ["abc   ", "ابج   ", "   "] {
        for rtl in [false, true] {
            for handling in [SpaceHandling::Preserve, SpaceHandling::BreakSpaces] {
                let mut spans = one(text, 20.0);
                spans[0].spaces = handling;
                let p = lay(
                    text,
                    &spans,
                    ParagraphStyle {
                        width: Some(300.0),
                        wrap: false,
                        base_rtl: Some(rtl),
                        align: Align::End,
                        ..ParagraphStyle::default()
                    },
                );
                assert_eq!(p.lines.len(), 1);
                let line = &p.lines[0];
                let advance: f32 = p.glyphs.iter().map(|g| g.advance).sum();
                assert!((line.width - advance).abs() < 0.001, "{text:?} {rtl} {handling:?}");
                assert!((line.x - if rtl { 0.0 } else { 300.0 - advance }).abs() < 0.001);
                assert!(p.glyphs.iter().all(|g| text.is_char_boundary(g.cluster)));
            }
        }
    }
}

#[test]
fn break_spaces_wraps_real_glyphs_without_losing_clusters() {
    use glyphux_gpu::paragraph::SpaceHandling;
    let text = "a       b";
    let mut spans = one(text, 20.0);
    spans[0].spaces = SpaceHandling::BreakSpaces;
    let full = lay(text, &spans, ParagraphStyle::default());
    let width: f32 = full.glyphs[..3].iter().map(|g| g.advance).sum::<f32>() + 0.01;
    for rtl in [false, true] {
        let p = lay(
            text,
            &spans,
            ParagraphStyle {
                width: Some(width),
                break_words: BreakWords::Never,
                base_rtl: Some(rtl),
                ..ParagraphStyle::default()
            },
        );
        assert_eq!(p.lines[0].range, 0..3);
        assert!(p.lines.len() >= 3);
        assert!(p.lines.iter().all(|line| line.width <= width + 0.001));
        let mut clusters: Vec<_> = p.glyphs.iter().map(|g| g.cluster).collect();
        clusters.sort_unstable();
        assert_eq!(clusters, (0..text.len()).collect::<Vec<_>>());
        for line in &p.lines {
            let advance: f32 = p.glyphs[line.glyphs.clone()].iter().map(|g| g.advance).sum();
            assert!((advance - line.width).abs() < 0.001);
        }
    }
}

#[test]
fn mixed_preserved_and_hanging_spans_keep_inline_edges() {
    use glyphux_gpu::paragraph::SpaceHandling;
    let text = "a    ";
    let mut spans = one(text, 20.0);
    spans[0].range = 0..3;
    spans[0].spaces = SpaceHandling::Preserve;
    spans[0].edges = [3.0, 5.0];
    let mut tail = spans[0].clone();
    tail.range = 3..5;
    tail.spaces = SpaceHandling::Hang;
    tail.edges = [0.0; 2];
    spans.push(tail);
    let p = lay(text, &spans, ParagraphStyle::default());
    let kept: f32 = p.glyphs.iter().filter(|g| g.cluster < 3).map(|g| g.advance).sum();
    assert!((p.lines[0].width - kept - 8.0).abs() < 0.001);
}

#[test]
fn preserved_spaces_rebreak_at_the_room_beside_bands() {
    use glyphux_gpu::paragraph::{Band, SpaceHandling, layout_around_into};
    let font = font(0, "InterVariable-Latin.ttf");
    let text = "                ";
    let mut spans = one(text, 20.0);
    spans[0].spaces = SpaceHandling::BreakSpaces;
    let full = lay(text, &spans, ParagraphStyle::default());
    let space = full.glyphs[0].advance;
    let style = ParagraphStyle {
        width: Some(space * 4.0 + 0.01),
        break_words: BreakWords::Never,
        ..ParagraphStyle::default()
    };
    let band = Band {
        top: 0.0,
        bottom: full.lines[0].height * 2.0,
        left: space * 2.0,
        right: 0.0,
    };
    let mut p = Paragraphs::default();
    layout_around_into(
        &mut Shaper::new(),
        text,
        &spans,
        &[&[&font]],
        &style,
        &[band],
        ShapingFont::has_glyph,
        &mut p,
    );
    assert_eq!(p.lines[0].range, 0..2);
    assert_eq!(p.lines[1].range, 2..4);
    assert_eq!(p.lines[2].range, 4..8);
    assert_eq!(p.lines[0].top, 0.0);
    assert!(
        p.lines
            .iter()
            .all(|l| l.width + l.inset[0] <= style.width.unwrap() + 0.001)
    );
}

/// How wide each of `text`'s glyphs is with `ranges` in tabular figures.
fn tabular(text: &str, ranges: &[std::ops::Range<usize>]) -> Vec<(usize, f32)> {
    let inter = font(0, "InterVariable-Latin.ttf");
    let mut shaper = Shaper::new();
    shaper.features = ranges
        .iter()
        .map(|r| format!("tnum[{}:{}]=1", r.start, r.end).parse().unwrap())
        .collect();
    let p = layout(
        &mut shaper,
        text,
        &one(text, 20.0),
        &[&[&inter]],
        &ParagraphStyle::default(),
        |_, _| true,
    );
    let mut widths: Vec<_> = p.glyphs.iter().map(|g| (g.cluster, g.advance)).collect();
    widths.sort_by_key(|w| w.0);
    widths
}

/// A feature's range is of the whole text, whichever line of it that's on.
#[test]
fn features_after_a_line_break_are_where_they_say() {
    let text = "11 of 11\nand 11 of 11";
    let whole = 0..text.len();
    let (plain, all) = (tabular(text, &[]), tabular(text, std::slice::from_ref(&whole)));
    let last = text.len() - 2..text.len();
    let some = tabular(text, std::slice::from_ref(&last));
    assert_eq!(some.len(), all.len());
    for (i, w) in some.iter().enumerate() {
        let want = if last.contains(&w.0) { all[i] } else { plain[i] };
        assert_eq!(*w, want, "{:?}", &text[w.0..]);
    }
    assert_ne!(plain.last(), all.last());
}

/// Many features, each over a few letters, come out as each does alone.
#[test]
fn many_features_each_over_a_part() {
    let text = "11 on 1, 21 ".repeat(40);
    let whole = 0..text.len();
    let (plain, all) = (tabular(&text, &[]), tabular(&text, std::slice::from_ref(&whole)));
    let ranges: Vec<_> = (0..40).map(|i| i * 12..i * 12 + 2).collect();
    for (i, w) in tabular(&text, &ranges).iter().enumerate() {
        let on = w.0 % 12 < 2;
        assert_eq!(*w, if on { all[i] } else { plain[i] }, "{i}");
    }
}
