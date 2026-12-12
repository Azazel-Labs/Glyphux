//! Candidate and emitted lines use the same baseline extent calculation.
use super::{Aligned, Input, Item, LineFit, VerticalAlign, span_at, span_extents, span_metrics};
use std::ops::Range;

pub(super) fn line_extents(
    input: &Input<'_>,
    items: &[Item],
    start: usize,
    line: Range<usize>,
    aligned: &mut Vec<Aligned>,
) -> (f32, f32) {
    let mut fit = LineFit::default();
    aligned.clear();
    let first = items.partition_point(|i| i.range.end <= start + line.start);
    for item in items[first..].iter().take_while(|i| i.range.start < start + line.end) {
        let span = &input.spans[item.span];
        if let Some(b) = &span.inline_box {
            match span.vertical_align {
                VerticalAlign::Raise(r) => fit.reach_box(b.ascent + r, b.descent - r),
                align => aligned.push(Aligned {
                    glyphs: 0..0,
                    top: align == VerticalAlign::Top,
                    above: b.ascent,
                    below: b.descent,
                }),
            }
        } else {
            let font = input.fonts[span.fonts.min(input.fonts.len() - 1)][item.font];
            fit.text(
                span_metrics(font, span, input.style),
                span.vertical_align,
                0..0,
                aligned,
            );
        }
    }
    fit.finish(aligned, input, start)
}

impl LineFit {
    pub(super) fn finish(mut self, aligned: &[Aligned], input: &Input<'_>, start: usize) -> (f32, f32) {
        let Input {
            style, spans, fonts, ..
        } = *input;
        if let Some(strut) = style.strut {
            self.reach(strut.above, strut.below);
        } else if self.needs_strut || !aligned.is_empty() {
            // Legacy callers use the paragraph's first span as their implicit strut.
            let span = &spans[span_at(spans, start)];
            let (above, height) = span_extents(fonts[span.fonts.min(fonts.len() - 1)][0], span, style);
            self.reach(above, height - above);
        }
        // Union each run's half-leading extents, rather than combining unrelated maxima for ascent,
        // descent and line height. Runs of different sizes can extend opposite sides of the baseline.
        let (mut above, below) = self.extents.unwrap_or_default();
        let mut height = above + below;
        // Pieces at its top or bottom: a taller one makes it taller, down from its top or up from its bottom.
        let tallest = |top| {
            aligned
                .iter()
                .filter(|a| a.top == top)
                .map(|a| a.above + a.below)
                .fold(0.0, f32::max)
        };
        let bottoms = tallest(false);
        if bottoms > height {
            above += bottoms - height;
            height = bottoms;
        }
        height = height.max(tallest(true));
        (above, height)
    }
}
