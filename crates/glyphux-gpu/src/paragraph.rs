//! Paragraph layout: text in styled spans (each with its fonts and size), wrapped to a width
//! and in visual order, ready for placing glyphs from the atlas. What a label or a rich text
//! box needs between its text and its quads.
//!
//! * Hard breaks (`\n`) end paragraphs; each paragraph gets the Unicode bidi algorithm.
//! * Each span's text goes to the first of its fonts that can draw each character (font
//!   fallback, [`crate::shaping::split_runs_with`]), and is shaped in script runs.
//! * Lines break at the opportunities of UAX #14 (`unicode-linebreak`) where they would grow
//!   past the width; a word wider than the line breaks between its clusters. Trailing spaces
//!   hang past the line's end.
//! * Each line is shaped again on its own (shaping never joins across a break) and put in
//!   visual order (bidi rules L1 and L2), then aligned. A paragraph that stays on one line
//!   keeps the glyphs it was measured with, and text without right-to-left characters skips
//!   the bidi algorithm, whose result it knows.
//!
//! Working memory lives in the [`Shaper`], so laying out with the same shaper again
//! allocates little more than the result (and nothing more with [`layout_into`]).

use std::ops::Range;

use unicode_bidi::{BidiClass, BidiInfo};
use unicode_linebreak::{BreakOpportunity, linebreaks};

use crate::shaping::{ShapedGlyph, Shaper, ShapingFont};
use crate::text::Align;

/// A box that sits in a line as a glyph does (CSS's `inline-block`, an image in text): as wide as `width`, reaching
/// `ascent` above the baseline and `descent` below it. Lines break around it and grow to hold it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InlineBox {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
}

/// Where a span sits up and down in its line (CSS's `vertical-align`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VerticalAlign {
    /// Its baseline this many pixels above the line's (below it if negative). `Raise(0.0)`, the default, sits on
    /// the baseline; CSS's `middle`, `sub`, `super`, `text-top`, `text-bottom`, lengths and percentages are all a
    /// raise the caller works out from its fonts.
    Raise(f32),
    /// Its top at the top of the line (CSS's `top`): a text span's line height, a box's ascent and descent. The
    /// line grows to hold it if it's taller than the rest of the line.
    Top,
    /// Its bottom at the bottom of the line (CSS's `bottom`).
    Bottom,
}

impl Default for VerticalAlign {
    fn default() -> Self {
        Self::Raise(0.0)
    }
}

/// The glyph id of an [`InlineBox`]'s place in [`Paragraphs::glyphs`]: nothing to draw, the box's left edge at its
/// `x`, the baseline at its `y`, its width its `advance`, and its span's start its `cluster`.
pub const INLINE_BOX: u32 = u32::MAX;

/// A styled range of the text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    /// Byte range in the text. Spans should cover the text; uncovered bytes use the first.
    pub range: Range<usize>,
    /// Index of the font list (primary font, then fallbacks) in [`layout`]'s `fonts`.
    pub fonts: usize,
    /// Pixels per em.
    pub size: f32,
    /// Carried to the span's glyphs: the caller's style (colors, effects, links...).
    pub style: u32,
    /// Pixels added after each cluster (CSS `letter-spacing`), in its glyphs' advance; may be negative.
    pub letter_spacing: f32,
    /// A box in place of the span's text, which isn't shaped: usually one U+FFFC (object replacement character),
    /// which lines break before and after. It's laid out as one glyph, [`INLINE_BOX`].
    pub inline_box: Option<InlineBox>,
    /// Where the span sits up and down in its line: its glyphs (or box) raised, or at the line's top or bottom.
    /// Lines grow to hold it.
    pub vertical_align: VerticalAlign,
    /// Pixels before the span's first byte and after its last (CSS's inline padding, borders and margins), in
    /// logical order: a gap on the line it starts on and the line it ends on, swapped in right-to-left text.
    /// Lines break as if they were glyphs.
    pub edges: [f32; 2],
}

/// The spacing after glyph `i` of a piece's `glyphs`: `spacing` when it ends its cluster, else none.
fn spacing_after(glyphs: &[ShapedGlyph], i: usize, spacing: f32) -> f32 {
    if spacing != 0.0 && glyphs.get(i + 1).is_none_or(|n| n.cluster != glyphs[i].cluster) {
        spacing
    } else {
        0.0
    }
}

/// The gaps (pixels) [`Span::edges`] puts left and right of `piece` (bytes in the text) of `span`: its start
/// edge where the piece starts the span, its end edge where it ends it, swapped when the piece runs right to left.
fn edge_gaps(span: &Span, piece: Range<usize>, rtl: bool) -> (f32, f32) {
    let start = if piece.start == span.range.start {
        span.edges[0]
    } else {
        0.0
    };
    let end = if piece.end == span.range.end {
        span.edges[1]
    } else {
        0.0
    };
    if rtl { (end, start) } else { (start, end) }
}

/// How the paragraphs are set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParagraphStyle {
    /// Width of the box (pixels) the lines are aligned in and, with `wrap`, wrapped at;
    /// `None`: the widest line's.
    pub width: Option<f32>,
    /// Whether lines wrap at `width`.
    pub wrap: bool,
    /// Alignment within `width` (or the widest line without one).
    pub align: Align,
    /// Distance between lines in multiples of their fonts' line height. As CSS's `line-height` does, it may make
    /// a line shorter than its glyphs reach: they're centered on it and reach past its top and bottom.
    pub line_spacing: f32,
    /// Paragraph direction: `None` detects it from each paragraph's first strong character.
    pub base_rtl: Option<bool>,
    /// Where lines may break inside a word, as CSS's `overflow-wrap` and `word-break` say.
    pub break_words: BreakWords,
}

/// Where a wrapping paragraph's lines may break besides its break opportunities (spaces, hyphens, and the like).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum BreakWords {
    /// A word wider than the line breaks between its clusters (CSS `overflow-wrap: break-word`).
    #[default]
    Overflowing,
    /// Never inside a word: one wider than the line overflows it (CSS `overflow-wrap: normal`).
    Never,
    /// Between any two clusters, wherever the line runs out (CSS `word-break: break-all`, `overflow-wrap:
    /// anywhere`).
    Anywhere,
}

impl Default for ParagraphStyle {
    fn default() -> Self {
        ParagraphStyle {
            width: None,
            wrap: true,
            align: Align::Start,
            line_spacing: 1.0,
            base_rtl: None,
            break_words: BreakWords::Overflowing,
        }
    }
}

/// A glyph of the laid out text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaidGlyph {
    /// The font: index of the font list and of the font in it.
    pub fonts: usize,
    pub font: usize,
    pub glyph: u32,
    /// Where its origin goes (pixels, y down, from the top-left of the text box): the
    /// baseline of its line.
    pub x: f32,
    pub y: f32,
    /// Advance (pixels) and size (pixels per em).
    pub advance: f32,
    pub size: f32,
    /// Its span's style.
    pub style: u32,
    /// Byte offset in the text of its cluster.
    pub cluster: usize,
}

/// A laid out line.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidLine {
    /// Byte range of the text.
    pub range: Range<usize>,
    /// Its glyphs in [`Paragraphs::glyphs`], in visual order.
    pub glyphs: Range<usize>,
    /// Left edge and width (pixels) of its ink advance, without trailing spaces.
    pub x: f32,
    pub width: f32,
    /// Top of the line box and its baseline (pixels, y down).
    pub top: f32,
    pub baseline: f32,
    /// Height of the line box.
    pub height: f32,
    pub rtl: bool,
    /// How far in from the box's left and right edges (pixels) the space the line is set in starts: 0 unless a
    /// [`Band`] beside it narrows it.
    pub inset: [f32; 2],
}

/// A stretch of the box, from `top` to `bottom` (pixels, y down from the top of the first line), where lines
/// are set narrower: `left` and `right` in from its edges (pixels), as CSS sets lines beside floats. Where bands
/// overlap, a line keeps clear of all of them. A line too narrow for its first word there moves down past them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

/// Laid out text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paragraphs {
    pub glyphs: Vec<LaidGlyph>,
    pub lines: Vec<LaidLine>,
    /// Size of the box around the lines: the wrap width (or the widest line) by the lines'
    /// total height.
    pub width: f32,
    pub height: f32,
}

/// A piece of a line to shape: one span, one font, one direction, one script.
struct Item {
    range: Range<usize>,
    span: usize,
    font: usize,
}

/// [`layout`]'s working memory, kept in the [`Shaper`] between layouts.
#[derive(Default)]
pub(crate) struct Scratch {
    items: Vec<Item>,
    runs: Vec<(usize, Range<usize>)>,
    advance: Vec<f32>,
    glyphs: Vec<ShapedGlyph>,
    /// The measuring pass's glyphs, and which of them each item's script runs made, in order.
    measured: Vec<ShapedGlyph>,
    /// Measured glyphs per shaped piece, in logical order, with its bytes in the text and its item.
    segments: Vec<(Range<usize>, Range<usize>, usize)>,
    lines: Vec<Range<usize>>,
    scripts: Vec<(Range<usize>, Option<harfrust::Script>)>,
    pieces: Vec<(Range<usize>, usize)>,
    /// Lines broken again from a line's start, at the room [`Band`]s leave it.
    rest: Vec<Range<usize>>,
    /// A line's glyphs at its top or bottom, with how far each piece reaches above and below its baseline.
    aligned: Vec<Aligned>,
}

/// Glyphs of a line placed by its top or bottom, not its baseline: see [`VerticalAlign::Top`].
struct Aligned {
    glyphs: Range<usize>,
    top: bool,
    above: f32,
    below: f32,
}

/// How tall a line is, as its pieces are placed.
#[derive(Default)]
struct LineFit {
    /// The tallest ascent, descent and line height of its text on the baseline.
    ascent: f32,
    descent: f32,
    height: f32,
    /// How far its boxes and raised text reach above and below the baseline, if it has any.
    boxes: Option<(f32, f32)>,
}

impl LineFit {
    fn reach(&mut self, above: f32, below: f32) {
        let (a, b) = self.boxes.get_or_insert((0.0, 0.0));
        *a = a.max(above);
        *b = b.max(below);
    }

    /// Fits text placed as `glyphs`, with its font's ascent, descent and line height, aligned by `align`.
    fn text(
        &mut self,
        (a, d, h): (f32, f32, f32),
        align: VerticalAlign,
        glyphs: Range<usize>,
        aligned: &mut Vec<Aligned>,
    ) {
        match align {
            VerticalAlign::Raise(0.0) => {
                self.ascent = self.ascent.max(a);
                self.descent = self.descent.max(d);
                self.height = self.height.max(h);
            }
            VerticalAlign::Raise(r) => {
                // Its line box, half the leading above and half below, raised.
                let above = 0.5 * (h - a - d) + a;
                self.reach(above + r, h - above - r);
            }
            VerticalAlign::Top | VerticalAlign::Bottom => {
                let above = 0.5 * (h - a - d) + a;
                aligned.push(Aligned {
                    glyphs,
                    top: align == VerticalAlign::Top,
                    above,
                    below: h - above,
                });
            }
        }
    }
}

/// Whether a character can make text right to left, or embed or isolate it: what the bidi
/// algorithm needs to see. Text without one is a single left-to-right run at level 0.
fn bidi_relevant(c: char) -> bool {
    c >= '\u{590}'
        && matches!(
            unicode_bidi::bidi_class(c),
            BidiClass::R
                | BidiClass::AL
                | BidiClass::AN
                | BidiClass::RLE
                | BidiClass::RLO
                | BidiClass::RLI
                | BidiClass::LRE
                | BidiClass::LRO
                | BidiClass::LRI
                | BidiClass::FSI
                | BidiClass::PDF
                | BidiClass::PDI
        )
}

/// Lays out `text` in `spans`. `fonts` are font lists (primary, then fallbacks) that spans
/// refer to; `can_draw(font, c)` says whether a font can draw a character (e.g. also
/// whether its color glyph is supported), for fallback.
pub fn layout(
    shaper: &mut Shaper,
    text: &str,
    spans: &[Span],
    fonts: &[&[&ShapingFont]],
    style: &ParagraphStyle,
    can_draw: impl FnMut(&ShapingFont, char) -> bool,
) -> Paragraphs {
    let mut out = Paragraphs::default();
    layout_into(shaper, text, spans, fonts, style, can_draw, &mut out);
    out
}

/// [`layout`] into `out`, replacing what it held and reusing its memory.
pub fn layout_into(
    shaper: &mut Shaper,
    text: &str,
    spans: &[Span],
    fonts: &[&[&ShapingFont]],
    style: &ParagraphStyle,
    can_draw: impl FnMut(&ShapingFont, char) -> bool,
    out: &mut Paragraphs,
) {
    let input = Input {
        text,
        spans,
        fonts,
        style,
        bands: &[],
        shortcuts: true,
    };
    lay_out(shaper, &input, can_draw, out);
}

/// [`layout_into`] with lines set beside `bands`: each wrapping line in the room they leave where it sits, and
/// aligned in that room. Without a width or wrapping, bands change nothing.
#[allow(clippy::too_many_arguments)]
pub fn layout_around_into(
    shaper: &mut Shaper,
    text: &str,
    spans: &[Span],
    fonts: &[&[&ShapingFont]],
    style: &ParagraphStyle,
    bands: &[Band],
    can_draw: impl FnMut(&ShapingFont, char) -> bool,
    out: &mut Paragraphs,
) {
    let wraps = style.wrap && style.width.is_some();
    let input = Input {
        text,
        spans,
        fonts,
        style,
        bands: if wraps { bands } else { &[] },
        shortcuts: true,
    };
    lay_out(shaper, &input, can_draw, out);
}

/// What [`layout`] was given, and whether to take its shortcuts (reusing a line's measured
/// glyphs, skipping the bidi algorithm for left-to-right text): tests turn them off to check
/// that they change nothing.
struct Input<'a> {
    text: &'a str,
    spans: &'a [Span],
    fonts: &'a [&'a [&'a ShapingFont]],
    style: &'a ParagraphStyle,
    /// Where lines are set narrower: empty without a width and wrapping.
    bands: &'a [Band],
    shortcuts: bool,
}

fn lay_out(
    shaper: &mut Shaper,
    input: &Input<'_>,
    mut can_draw: impl FnMut(&ShapingFont, char) -> bool,
    out: &mut Paragraphs,
) {
    let (text, style) = (input.text, input.style);
    out.glyphs.clear();
    out.lines.clear();
    out.width = 0.0;
    out.height = 0.0;
    if input.spans.is_empty() || input.fonts.is_empty() {
        return;
    }
    let mut scratch = std::mem::take(&mut shaper.paragraph);
    let top = simple_ascii(shaper, &mut scratch, input, &mut can_draw, out).unwrap_or_else(|| {
        let mut top = 0.0f32;
        let mut start = 0;
        for para in text.split('\n') {
            let range = start..start + para.len();
            start = range.end + 1;
            top = layout_paragraph(shaper, &mut scratch, input, range, &mut can_draw, top, out);
        }
        top
    });
    shaper.paragraph = scratch;
    out.height = top;
    let widest = out.lines.iter().map(|l| l.width).fold(0.0, f32::max);
    out.width = style.width.unwrap_or(widest);
    // Alignment once the box is known.
    for line in &mut out.lines {
        let [left, right] = line.inset;
        let room = out.width - left - right;
        let shift =
            left + match (style.align, line.rtl) {
                (Align::Start, false) | (Align::End, true) => 0.0,
                (Align::Start, true) | (Align::End, false) => room - line.width,
                (Align::Center, _) => 0.5 * (room - line.width),
            } - line.x;
        if shift != 0.0 {
            for g in &mut out.glyphs[line.glyphs.clone()] {
                g.x += shift;
            }
            line.x += shift;
        }
    }
}

/// The usual label or number, laid out as [`layout_paragraph`] would but without its runs, items and line
/// breaking: one span, printable ASCII its first font draws, on one line, shaped by the [`crate::ascii`]
/// shortcut with every pair already measured. Returns the bottom of the line, or `None`, with nothing laid out,
/// when the text isn't that.
fn simple_ascii(
    shaper: &mut Shaper,
    sc: &mut Scratch,
    input: &Input<'_>,
    can_draw: &mut impl FnMut(&ShapingFont, char) -> bool,
    out: &mut Paragraphs,
) -> Option<f32> {
    let Input {
        text,
        spans,
        fonts,
        style,
        bands,
        shortcuts,
    } = *input;
    let [span] = spans else { return None };
    if !shortcuts
        || !bands.is_empty()
        || span.inline_box.is_some()
        || span.vertical_align != VerticalAlign::default()
        || span.edges != [0.0; 2]
        || text.is_empty()
        || style.base_rtl == Some(true)
        || span.range.start > 0
        || span.range.end < text.len()
        || !text.bytes().all(|b| (b' '..=b'~').contains(&b))
    {
        return None;
    }
    let font = *fonts[span.fonts.min(fonts.len() - 1)].first()?;
    // Every character in the first font is one run of it (see `split_runs_into`), and with no character that
    // could be right to left, one left-to-right run at level 0.
    if !text.chars().all(|c| can_draw(font, c)) {
        return None;
    }
    sc.measured.clear();
    shaper.shape_ascii_measured(font, text, &mut sc.measured)?;
    // One glyph per byte, each its own cluster, so these are the per-byte advances the general path adds up.
    let (size, spacing) = (span.size, span.letter_spacing);
    let width = style.width.filter(|_| style.wrap).unwrap_or(f32::INFINITY);
    let fits = width == f32::INFINITY
        || sc
            .measured
            .iter()
            .map(|g| g.advance * size + spacing)
            .filter(|&a| a > 0.0)
            .sum::<f32>()
            <= width;
    let item = Item {
        range: 0..text.len(),
        span: 0,
        font: 0,
    };
    if !fits {
        return wrap_ascii(shaper, sc, input, &item, font, width, out);
    }
    let pen = place(out, &sc.measured, &item, span, fonts.len(), 0.0, 0);
    let (a, d, h) = line_metrics(font, size, style.line_spacing);
    let (ascent, descent) = (0.0f32.max(a), 0.0f32.max(d));
    let hang = sc.measured[text.trim_end_matches(char::is_whitespace).len()..]
        .iter()
        .map(|g| g.advance * size + spacing)
        .sum::<f32>();
    let top = 0.0f32;
    let height = 0.0f32.max(h);
    let baseline = top + 0.5 * (height - ascent - descent) + ascent;
    for g in &mut out.glyphs {
        g.y += baseline;
    }
    out.lines.push(LaidLine {
        range: 0..text.len(),
        glyphs: 0..out.glyphs.len(),
        x: 0.0,
        width: (pen - hang).max(0.0),
        top,
        baseline,
        height,
        rtl: false,
        inset: [0.0; 2],
    });
    Some(top + height)
}

/// One line of the usual label or number, as [`ascii_line`] lays it out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AsciiLine {
    /// The width of its glyphs, not counting whitespace at its end (pixels), as [`LaidLine::width`].
    pub width: f32,
    /// Its baseline, from its top (pixels).
    pub baseline: f32,
    /// Its height, and the paragraph's (pixels).
    pub height: f32,
}

/// [`layout_into`] for the usual label or number laid out unwrapped, in one pass with nothing in between: `text`
/// all in one span of `font` at `size` with `letter_spacing`, set at `line_spacing`, no width, aligned to the
/// start, when it's printable ASCII the font draws and every pair in it is already measured (as
/// [`layout_into`] measures them). Each glyph goes to `glyph` as its glyph id, x, y, advance (pixels) and the
/// byte offset of its cluster, exactly as [`layout_into`] would lay it out with `font` the first of its first
/// font list. Returns `None`, having given no glyph, when the text takes another way: lay it out with
/// [`layout_into`], which measures its pairs for next time.
#[allow(clippy::too_many_arguments)]
pub fn ascii_line(
    shaper: &mut Shaper,
    text: &str,
    font: &ShapingFont,
    size: f32,
    letter_spacing: f32,
    line_spacing: f32,
    mut glyph: impl FnMut(u32, f32, f32, f32, u32),
) -> Option<AsciiLine> {
    // Checked, and its script found (Latin from its first letter on, none without one, as
    // `AsciiScript::of` has it), in one pass.
    let mut letters = false;
    for b in text.bytes() {
        if !(b' '..=b'~').contains(&b) || !font.has_glyph(char::from(b)) {
            return None;
        }
        letters |= b.is_ascii_alphabetic();
    }
    if text.is_empty() {
        return None;
    }
    let script = if letters {
        crate::ascii::AsciiScript::Latin
    } else {
        crate::ascii::AsciiScript::Unset
    };
    let mut sc = std::mem::take(&mut shaper.paragraph);
    sc.measured.clear();
    let line = shaper
        .shape_ascii_in(font, text.as_bytes(), script, &mut sc.measured)
        .map(|_| {
            // As `simple_ascii`, `place` and `lay_out` have it: one glyph per byte, each its own cluster, so the
            // spacing goes after every glyph.
            let (a, d, h) = line_metrics(font, size, line_spacing);
            let (ascent, descent) = (0.0f32.max(a), 0.0f32.max(d));
            let height = 0.0f32.max(h);
            let baseline = 0.0 + 0.5 * (height - ascent - descent) + ascent;
            let spacing = letter_spacing;
            let (mut advance, mut spaced) = (0.0f32, 0.0f32);
            for g in &sc.measured {
                glyph(
                    g.glyph,
                    0.0 + g.x * size + spaced,
                    -g.y * size + baseline,
                    g.advance * size + spacing,
                    g.cluster,
                );
                advance += g.advance;
                spaced += spacing;
            }
            let pen = 0.0 + advance * size + spaced;
            // Only a space hangs: the only whitespace in printable ASCII.
            let hang = if text.ends_with(' ') {
                sc.measured[text.trim_end_matches(char::is_whitespace).len()..]
                    .iter()
                    .map(|g| g.advance * size + spacing)
                    .sum::<f32>()
            } else {
                0.0
            };
            AsciiLine {
                width: (pen - hang).max(0.0),
                baseline,
                height: 0.0 + height,
            }
        });
    shaper.paragraph = sc;
    line
}

/// [`ascii_line`] straight into `out`, in one pass: each glyph is made by `make` from its glyph id, x, y, advance
/// (pixels) and the byte offset of its cluster, and pushed. Returns `None`, with `out` as it was, when the text
/// takes another way.
#[allow(clippy::too_many_arguments)]
pub fn ascii_line_into<T>(
    shaper: &mut Shaper,
    text: &str,
    font: &ShapingFont,
    size: f32,
    letter_spacing: f32,
    line_spacing: f32,
    out: &mut Vec<T>,
    mut make: impl FnMut(u32, f32, f32, f32, u32) -> T,
) -> Option<AsciiLine> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    // Whether each character is printable and in the font, the shortcut finds as it goes: it shapes simply only
    // a character the font has.
    let script = if bytes.iter().any(u8::is_ascii_alphabetic) {
        crate::ascii::AsciiScript::Latin
    } else {
        crate::ascii::AsciiScript::Unset
    };
    // As `ascii_line` has it, which is as `simple_ascii`, `place` and `lay_out` have it.
    let (a, d, h) = line_metrics(font, size, line_spacing);
    let (ascent, descent) = (0.0f32.max(a), 0.0f32.max(d));
    let height = 0.0f32.max(h);
    let baseline = 0.0 + 0.5 * (height - ascent - descent) + ascent;
    let spacing = letter_spacing;
    let start = out.len();
    out.reserve(bytes.len());
    // Only a space hangs: the only whitespace in printable ASCII. One glyph a character, so the glyphs from the
    // first of the trailing spaces hang.
    let trailing = text.trim_end_matches(' ').len() as u32;
    let (mut spaced, mut hang) = (0.0f32, 0.0f32);
    let pen = shaper.shape_ascii_each(font, bytes, script, |glyph, cluster, x, advance| {
        let advance = advance * size + spacing;
        out.push(make(
            glyph,
            0.0 + x * size + spaced,
            -0.0 * size + baseline,
            advance,
            cluster,
        ));
        spaced += spacing;
        if cluster >= trailing {
            hang += advance;
        }
    });
    let Some(pen) = pen else {
        out.truncate(start);
        return None;
    };
    let pen = 0.0 + pen * size + spaced;
    Some(AsciiLine {
        width: (pen - hang).max(0.0),
        baseline,
        height: 0.0 + height,
    })
}

/// Breaks paragraph `t` into lines greedily at `width`, from each byte's advance (pixels), into `lines`:
/// at its break opportunities, and between clusters as `words` lets. `unbroken` says it fits on one line
/// with no mandatory break, so its opportunities aren't looked for.
fn break_lines(t: &str, advance: &[f32], width: f32, words: BreakWords, unbroken: bool, lines: &mut Vec<Range<usize>>) {
    lines.clear();
    let mut line_start = 0;
    let mut line_width = 0.0f32;
    let mut prev = 0;
    let seg_width = |r: Range<usize>| -> f32 { advance[r].iter().sum() };
    let trailing_space = |r: Range<usize>| -> f32 {
        let s = &t[r.clone()];
        let trimmed = s.trim_end_matches(char::is_whitespace);
        seg_width(r.start + trimmed.len()..r.end)
    };
    let breaks = (!unbroken).then(|| linebreaks(t)).into_iter().flatten();
    for (bo, kind) in breaks {
        let seg = prev..bo;
        let w = seg_width(seg.clone());
        let visible = w - trailing_space(seg.clone());
        if words == BreakWords::Anywhere && line_width + visible > width {
            // Fill the line, breaking between clusters where it runs out; spaces at its end hang.
            let mut x = line_width;
            for (o, c) in t[seg.clone()].char_indices() {
                let o = seg.start + o;
                if x + advance[o] > width && x > 0.0 && advance[o] > 0.0 && !c.is_whitespace() {
                    lines.push(line_start..o);
                    line_start = o;
                    x = 0.0;
                }
                x += advance[o];
            }
            line_width = x;
            prev = bo;
            if kind == BreakOpportunity::Mandatory && bo < t.len() {
                lines.push(line_start..bo);
                line_start = bo;
                line_width = 0.0;
            }
            continue;
        }
        if line_width + visible > width && line_width > 0.0 {
            lines.push(line_start..prev);
            line_start = prev;
            line_width = 0.0;
        }
        if visible > width && line_width == 0.0 && words != BreakWords::Never {
            // A word wider than the line: break between its clusters.
            let mut x = 0.0;
            let mut cut = seg.start;
            for (o, _) in t[seg.clone()].char_indices() {
                let o = seg.start + o;
                if x + advance[o] > width && o > cut {
                    lines.push(line_start..o);
                    line_start = o;
                    cut = o;
                    x = 0.0;
                }
                x += advance[o];
            }
            line_width = x;
        } else {
            line_width += w;
        }
        prev = bo;
        if kind == BreakOpportunity::Mandatory && bo < t.len() {
            lines.push(line_start..bo);
            line_start = bo;
            line_width = 0.0;
        }
    }
    if line_start < t.len() || lines.is_empty() {
        lines.push(line_start..t.len());
    }
}

/// [`simple_ascii`] for text wider than its line: its lines broken and shaped as [`layout_paragraph`]
/// breaks and shapes them, from the advances [`simple_ascii`] measured, without its items, runs and bidi
/// analysis. Returns `None`, with `out` empty, when a line shapes any other way.
fn wrap_ascii(
    shaper: &mut Shaper,
    sc: &mut Scratch,
    input: &Input<'_>,
    item: &Item,
    font: &ShapingFont,
    width: f32,
    out: &mut Paragraphs,
) -> Option<f32> {
    let Input {
        text: t,
        spans,
        fonts,
        style,
        ..
    } = *input;
    let span = &spans[0];
    let size = span.size;
    sc.advance.clear();
    sc.advance
        .extend(sc.measured.iter().map(|g| g.advance * size + span.letter_spacing));
    sc.advance.push(0.0);
    break_lines(t, &sc.advance, width, style.break_words, false, &mut sc.lines);
    let (a, d, h) = line_metrics(font, size, style.line_spacing);
    let (ascent, descent) = (0.0f32.max(a), 0.0f32.max(d));
    let height = 0.0f32.max(h);
    let leading = 0.5 * (height - ascent - descent);
    let mut top = 0.0f32;
    for line in sc.lines.iter().cloned() {
        let first = out.glyphs.len();
        let mut pen = 0.0f32;
        if line == (0..t.len()) {
            // On one line, it's shaped as it was measured.
            pen = place(out, &sc.measured, item, span, fonts.len(), 0.0, 0);
        } else {
            shaper.script_runs_into(t, line.clone(), &mut sc.scripts);
            for (r, script) in sc.scripts.iter().cloned() {
                let bytes = &t.as_bytes()[r.clone()];
                // Only the ASCII shaper's measured pairs: what would shape another way goes the general way.
                if !shaper.ascii_measured(font, script, bytes) {
                    out.glyphs.clear();
                    out.lines.clear();
                    return None;
                }
                sc.glyphs.clear();
                shaper.shape_piece(font, t, r, line.clone(), false, script, 0.0, &mut sc.glyphs);
                pen = place(out, &sc.glyphs, item, span, fonts.len(), pen, 0);
            }
        }
        let trimmed = t[line.clone()].trim_end_matches(char::is_whitespace);
        let hang = sc.advance[line.start + trimmed.len()..line.end].iter().sum::<f32>();
        let baseline = top + leading + ascent;
        let n = out.glyphs.len();
        for g in &mut out.glyphs[first..n] {
            g.y += baseline;
        }
        out.lines.push(LaidLine {
            range: line,
            glyphs: first..n,
            x: 0.0,
            width: (pen - hang).max(0.0),
            top,
            baseline,
            height,
            rtl: false,
            inset: [0.0; 2],
        });
        top += height;
    }
    Some(top)
}

/// The span that styles byte `i`.
fn span_at(spans: &[Span], i: usize) -> usize {
    spans.iter().position(|s| s.range.contains(&i)).unwrap_or(0)
}

fn layout_paragraph(
    shaper: &mut Shaper,
    sc: &mut Scratch,
    input: &Input<'_>,
    para: Range<usize>,
    can_draw: &mut impl FnMut(&ShapingFont, char) -> bool,
    mut top: f32,
    out: &mut Paragraphs,
) -> f32 {
    let Input {
        text,
        spans,
        fonts,
        style,
        bands,
        shortcuts,
    } = *input;
    let t = &text[para.clone()];
    if t.is_empty() {
        // An empty paragraph still takes a line, in its span's size.
        let span = &spans[span_at(spans, para.start.min(text.len().saturating_sub(1)))];
        let font = fonts[span.fonts.min(fonts.len() - 1)][0];
        let (ascent, height) = metrics(font, span.size, style.line_spacing);
        let n = out.glyphs.len();
        out.lines.push(LaidLine {
            range: para.clone(),
            glyphs: n..n,
            x: 0.0,
            width: 0.0,
            top,
            baseline: top + ascent,
            height,
            rtl: false,
            inset: [0.0; 2],
        });
        return top + height;
    }
    // Items in logical order: span, then font fallback within it.
    sc.items.clear();
    let mut i = para.start;
    while i < para.end {
        let s = span_at(spans, i);
        let end = if spans[s].range.contains(&i) {
            spans[s].range.end.min(para.end)
        } else {
            // Uncovered bytes: up to the next span.
            spans
                .iter()
                .map(|sp| sp.range.start)
                .filter(|&b| b > i)
                .min()
                .unwrap_or(para.end)
                .min(para.end)
        };
        // A box is one item, however its text would shape.
        if spans[s].inline_box.is_some() && spans[s].range.contains(&i) {
            sc.items.push(Item {
                range: i..end,
                span: s,
                font: 0,
            });
            i = end;
            continue;
        }
        let list = fonts[spans[s].fonts.min(fonts.len() - 1)];
        crate::shaping::split_runs_into(list.len(), &text[i..end], |f, c| can_draw(list[f], c), &mut sc.runs);
        for (f, r) in &sc.runs {
            sc.items.push(Item {
                range: i + r.start..i + r.end,
                span: s,
                font: *f,
            });
        }
        i = end;
    }
    // Left-to-right text at level 0 needs no bidi analysis: one run per line, all left to right.
    let ltr = shortcuts && style.base_rtl != Some(true) && !t.chars().any(bidi_relevant);
    let bidi = if ltr {
        None
    } else {
        let base = style.base_rtl.map(|r| {
            if r {
                unicode_bidi::Level::rtl()
            } else {
                unicode_bidi::Level::ltr()
            }
        });
        let bidi = BidiInfo::new(t, base);
        if bidi.paragraphs.is_empty() {
            return top;
        }
        Some(bidi)
    };
    let bpara = bidi.as_ref().map(|b| b.paragraphs[0].clone());
    let rtl = bpara.as_ref().is_some_and(|p| p.level.is_rtl());
    let level_rtl = |i: usize| bidi.as_ref().is_some_and(|b| b.levels[i].is_rtl());
    // Advance (pixels) per byte offset, measured on the whole paragraph shaped item by item.
    sc.advance.clear();
    sc.advance.resize(t.len() + 1, 0.0);
    sc.measured.clear();
    sc.segments.clear();
    for (k, item) in sc.items.iter().enumerate() {
        let local = item.range.start - para.start..item.range.end - para.start;
        let span = &spans[item.span];
        let (start, end) = edge_gaps(span, item.range.clone(), false);
        if let Some(b) = span.inline_box {
            sc.advance[local.start] += start + b.width + end;
            let at = sc.measured.len();
            sc.segments.push((at..at, item.range.clone(), k));
            continue;
        }
        // The edges count with its first and last characters.
        sc.advance[local.start] += start;
        let last = t[..local.end]
            .char_indices()
            .next_back()
            .map_or(local.start, |(i, _)| i);
        sc.advance[last] += end;
        let font = fonts[span.fonts.min(fonts.len() - 1)][item.font];
        let (size, spacing) = (span.size, span.letter_spacing);
        shaper.script_runs_into(t, local, &mut sc.scripts);
        for (piece, script) in sc.scripts.iter().cloned() {
            let first = sc.measured.len();
            let rtl = level_rtl(piece.start);
            let bytes = para.start + piece.start..para.start + piece.end;
            shaper.shape_piece(font, t, piece, 0..t.len(), rtl, script, 0.0, &mut sc.measured);
            let piece = &sc.measured[first..];
            for (i, g) in piece.iter().enumerate() {
                sc.advance[g.cluster as usize] += g.advance * size + spacing_after(piece, i, spacing);
            }
            sc.segments.push((first..sc.measured.len(), bytes, k));
        }
    }
    // Greedy line breaking.
    let width = style.width.filter(|_| style.wrap).unwrap_or(f32::INFINITY);
    // Without a mandatory break, a paragraph that fits is one line: unbounded, or bounded by more than its
    // positive advances add up to (no line's width can be more, however it's broken). Then its break
    // opportunities aren't looked for at all.
    let unbroken = shortcuts
        && !t.contains(MANDATORY)
        && (width == f32::INFINITY || sc.advance.iter().filter(|&&a| a > 0.0).sum::<f32>() <= width);
    break_lines(t, &sc.advance, width, style.break_words, unbroken, &mut sc.lines);
    // A left-to-right paragraph on one line is shaped exactly as it was measured: the same
    // pieces with the same context.
    let reuse = ltr && bands.is_empty() && sc.lines.len() == 1 && sc.lines[0] == (0..t.len());
    // Beside bands, the lines from each one on are broken again at the room it has where it sits, found with the
    // paragraph's first span's line height (as CSS's strut).
    let strut = (!bands.is_empty()).then(|| {
        let span = &spans[span_at(spans, para.start)];
        metrics(fonts[span.fonts.min(fonts.len() - 1)][0], span.size, style.line_spacing).1
    });
    let mut broken_at = width;
    let mut next = 0;
    // Shape and order each line.
    while next < sc.lines.len() {
        let mut inset = [0.0f32; 2];
        if let Some(strut) = strut {
            let start = sc.lines[next].start;
            loop {
                inset = room(bands, top, strut);
                let space = width - inset[0] - inset[1];
                if space != broken_at {
                    break_lines(
                        &t[start..],
                        &sc.advance[start..],
                        space,
                        style.break_words,
                        false,
                        &mut sc.rest,
                    );
                    sc.lines.truncate(next);
                    sc.lines.extend(sc.rest.iter().map(|r| start + r.start..start + r.end));
                    broken_at = space;
                }
                // Too narrow for its first word, it moves down past the bands beside it.
                if inset == [0.0; 2] || first_word(t, &sc.advance, start, style.break_words) <= space {
                    break;
                }
                top = bands
                    .iter()
                    .filter(|b| b.top < top + strut && b.bottom > top)
                    .map(|b| b.bottom)
                    .fold(f32::INFINITY, f32::min);
            }
        }
        let line = sc.lines[next].clone();
        next += 1;
        let first = out.glyphs.len();
        let mut pen = 0.0f32;
        let mut fit = LineFit::default();
        sc.aligned.clear();
        // Left-to-right text is one run per line.
        let (levels, runs) = match (&bidi, &bpara) {
            (Some(b), Some(p)) => b.visual_runs(p, line.clone()),
            _ => (Vec::new(), Vec::new()),
        };
        if reuse {
            // Its measured pieces in order, each in its item's font and size.
            let (mut last, mut m) = (usize::MAX, (0.0, 0.0, 0.0));
            for (glyphs, bytes, k) in sc.segments.iter().cloned() {
                let item = &sc.items[k];
                let span = &spans[item.span];
                let (before, after) = edge_gaps(span, bytes, false);
                pen += before;
                if let Some(b) = span.inline_box {
                    pen = place_box(out, &b, item, span, fonts.len(), pen, &mut fit, &mut sc.aligned) + after;
                    continue;
                }
                if k != last {
                    last = k;
                    let font = fonts[span.fonts.min(fonts.len() - 1)][item.font];
                    m = line_metrics(font, span.size, style.line_spacing);
                }
                let (glyphs, from) = (&sc.measured[glyphs], out.glyphs.len());
                pen = place(out, glyphs, item, span, fonts.len(), pen, para.start) + after;
                fit.text(
                    m,
                    span.vertical_align,
                    raise(out, from, span.vertical_align),
                    &mut sc.aligned,
                );
            }
        }
        let whole = [line.clone()];
        let runs = match (reuse, &bidi) {
            (true, _) => &[][..],
            (false, Some(_)) => &runs[..],
            (false, None) => &whole[..],
        };
        for run in runs.iter().cloned() {
            let run_rtl = levels.get(run.start).is_some_and(unicode_bidi::Level::is_rtl);
            sc.pieces.clear();
            sc.pieces.extend(sc.items.iter().enumerate().filter_map(|(k, item)| {
                let a = (item.range.start - para.start).max(run.start);
                let b = (item.range.end - para.start).min(run.end);
                (a < b).then_some((a..b, k))
            }));
            if run_rtl {
                sc.pieces.reverse();
            }
            for (piece, k) in sc.pieces.iter().cloned() {
                let item = &sc.items[k];
                let span = &spans[item.span];
                let (before, after) = edge_gaps(span, para.start + piece.start..para.start + piece.end, run_rtl);
                pen += before;
                if let Some(b) = span.inline_box {
                    pen = place_box(out, &b, item, span, fonts.len(), pen, &mut fit, &mut sc.aligned) + after;
                    continue;
                }
                let font = fonts[span.fonts.min(fonts.len() - 1)][item.font];
                let m = line_metrics(font, span.size, style.line_spacing);
                let from = out.glyphs.len();
                shaper.script_runs_into(t, piece, &mut sc.scripts);
                if run_rtl {
                    sc.scripts.reverse();
                }
                for (r, script) in sc.scripts.iter().cloned() {
                    sc.glyphs.clear();
                    shaper.shape_piece(font, t, r, line.clone(), run_rtl, script, 0.0, &mut sc.glyphs);
                    pen = place(out, &sc.glyphs, item, span, fonts.len(), pen, para.start);
                }
                pen += after;
                fit.text(
                    m,
                    span.vertical_align,
                    raise(out, from, span.vertical_align),
                    &mut sc.aligned,
                );
            }
        }
        // Trailing spaces hang: they sit at the logical end (visually right of a
        // left-to-right line, left of a right-to-left one).
        let hang = {
            let s = &t[line.clone()];
            let trimmed = s.trim_end_matches(char::is_whitespace);
            sc.advance[line.start + trimmed.len()..line.end].iter().sum::<f32>()
        };
        let line_rtl = rtl;
        let (x, w) = if line_rtl {
            (hang, pen - hang)
        } else {
            (0.0, pen - hang)
        };
        let LineFit {
            ascent,
            descent,
            mut height,
            boxes,
        } = fit;
        // As CSS has it, a line may be shorter than its font's extents: the half-leading goes below zero, and
        // glyphs reach past the line's top and bottom.
        let mut above = 0.5 * (height - ascent - descent) + ascent;
        if boxes.is_some() || !sc.aligned.is_empty() {
            let (box_above, box_below) = boxes.unwrap_or_default();
            // The paragraph's first span sets the line's least height, as CSS's strut does, then its text and
            // boxes all sit by the baseline: the line reaches as far above and below it as any of them.
            let span = &spans[span_at(spans, para.start)];
            let (strut_above, strut_height) =
                metrics(fonts[span.fonts.min(fonts.len() - 1)][0], span.size, style.line_spacing);
            let below = (height - above).max(strut_height - strut_above).max(box_below);
            above = above.max(strut_above).max(box_above);
            height = above + below;
        }
        // Pieces at its top or bottom: a taller one makes it taller, down from its top or up from its bottom.
        let tallest = |top| {
            sc.aligned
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
        let baseline = top + above;
        let n = out.glyphs.len();
        for g in &mut out.glyphs[first..n] {
            g.x += inset[0];
            g.y += baseline;
        }
        for a in &sc.aligned {
            let own = if a.top { top + a.above } else { top + height - a.below };
            for g in &mut out.glyphs[a.glyphs.clone()] {
                g.y += own - baseline;
            }
        }
        out.lines.push(LaidLine {
            range: para.start + line.start..para.start + line.end,
            glyphs: first..n,
            x: x + inset[0],
            width: w.max(0.0),
            top,
            baseline,
            height,
            rtl: line_rtl,
            inset,
        });
        top += height;
    }
    top
}

/// How far in from the box's left and right edges `bands` set a line from `top` to `top + height`.
fn room(bands: &[Band], top: f32, height: f32) -> [f32; 2] {
    bands
        .iter()
        .filter(|b| b.top < top + height && b.bottom > top)
        .fold([0.0; 2], |[l, r], b| [l.max(b.left), r.max(b.right)])
}

/// The width (pixels) of what paragraph `t` must keep on a line starting at byte `start`, from each byte's
/// `advance`: up to its first break opportunity, trailing spaces hanging, or its first cluster where `words`
/// lets lines break anywhere.
fn first_word(t: &str, advance: &[f32], start: usize, words: BreakWords) -> f32 {
    let rest = &t[start..];
    let end = if words == BreakWords::Anywhere {
        rest.char_indices().nth(1).map_or(rest.len(), |(i, _)| i)
    } else {
        linebreaks(rest).next().map_or(rest.len(), |(bo, _)| bo)
    };
    let kept = rest[..end].trim_end_matches(char::is_whitespace).len();
    advance[start..start + kept].iter().sum()
}

/// Characters that end a line wherever they are (UAX #14 classes BK, CR, LF and NL).
const MANDATORY: [char; 7] = ['\n', '\r', '\u{B}', '\u{C}', '\u{85}', '\u{2028}', '\u{2029}'];

/// Appends a piece's shaped glyphs (em) to `out` at `pen` (pixels), in `item`'s span, with its letter spacing
/// after each cluster, and returns the pen after them.
fn place(
    out: &mut Paragraphs,
    glyphs: &[ShapedGlyph],
    item: &Item,
    span: &Span,
    font_lists: usize,
    pen: f32,
    para_start: usize,
) -> f32 {
    let (mut advance, mut spaced) = (0.0, 0.0);
    for (i, g) in glyphs.iter().enumerate() {
        let spacing = spacing_after(glyphs, i, span.letter_spacing);
        out.glyphs.push(LaidGlyph {
            fonts: span.fonts.min(font_lists - 1),
            font: item.font,
            glyph: g.glyph,
            x: pen + g.x * span.size + spaced,
            y: -g.y * span.size,
            advance: g.advance * span.size + spacing,
            size: span.size,
            style: span.style,
            cluster: para_start + g.cluster as usize,
        });
        advance += g.advance;
        spaced += spacing;
    }
    pen + advance * span.size + spaced
}

/// Raises the glyphs `out` has from `from` on by `align`'s raise, and returns their range.
fn raise(out: &mut Paragraphs, from: usize, align: VerticalAlign) -> Range<usize> {
    let n = out.glyphs.len();
    if let VerticalAlign::Raise(r) = align
        && r != 0.0
    {
        for g in &mut out.glyphs[from..n] {
            g.y -= r;
        }
    }
    from..n
}

/// Appends `b`'s glyph (see [`INLINE_BOX`]) to `out` at `pen` and returns the pen after it, fitting the line to it.
#[allow(clippy::too_many_arguments)]
fn place_box(
    out: &mut Paragraphs,
    b: &InlineBox,
    item: &Item,
    span: &Span,
    font_lists: usize,
    pen: f32,
    fit: &mut LineFit,
    aligned: &mut Vec<Aligned>,
) -> f32 {
    let at = out.glyphs.len();
    out.glyphs.push(LaidGlyph {
        fonts: span.fonts.min(font_lists - 1),
        font: item.font,
        glyph: INLINE_BOX,
        x: pen,
        y: 0.0,
        advance: b.width,
        size: span.size,
        style: span.style,
        cluster: item.range.start,
    });
    match span.vertical_align {
        VerticalAlign::Raise(r) => {
            out.glyphs[at].y = -r;
            fit.reach(b.ascent + r, b.descent - r);
        }
        align => aligned.push(Aligned {
            glyphs: at..at + 1,
            top: align == VerticalAlign::Top,
            above: b.ascent,
            below: b.descent,
        }),
    }
    pen + b.width
}

/// Ascent, descent (positive, below the baseline) and line box height of a font at `size`.
fn line_metrics(font: &ShapingFont, size: f32, spacing: f32) -> (f32, f32, f32) {
    let m = font.metrics();
    (
        m.ascender as f32 * size,
        -m.descender as f32 * size,
        m.line_height as f32 * size * spacing,
    )
}

fn metrics(font: &ShapingFont, size: f32, spacing: f32) -> (f32, f32) {
    let (a, d, h) = line_metrics(font, size, spacing);
    (0.5 * (h - a - d) + a, h)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn font(id: u32, name: &str) -> ShapingFont {
        let path = format!("{}/../../examples/web-demo/assets/{name}", env!("CARGO_MANIFEST_DIR"));
        ShapingFont::new(id, Arc::new(std::fs::read(path).unwrap()), 0).unwrap()
    }

    /// A one-span ASCII label takes [`simple_ascii`] once its pairs are measured, wrapped or
    /// not, and text it can't take (a line break, a second span) goes the general way.
    #[test]
    fn ascii_labels_skip_the_general_path() {
        let latin = font(0, "InterVariable-Latin.ttf");
        let list: &[&ShapingFont] = &[&latin];
        let fonts: &[&[&ShapingFont]] = &[list];
        let mut shaper = Shaper::new();
        let mut out = Paragraphs::default();
        let mut sc = Scratch::default();
        let style = ParagraphStyle::default();
        let span = |range: Range<usize>| Span {
            range,
            fonts: 0,
            size: 13.0,
            style: 0,
            letter_spacing: 0.0,
            inline_box: None,
            vertical_align: VerticalAlign::default(),
            edges: [0.0; 2],
        };
        let mut simple = |text: &str, spans: &[Span], style: &ParagraphStyle| {
            let input = Input {
                text,
                spans,
                fonts,
                style,
                bands: &[],
                shortcuts: true,
            };
            lay_out(&mut shaper, &input, ShapingFont::has_glyph, &mut out);
            out.glyphs.clear();
            out.lines.clear();
            simple_ascii(&mut shaper, &mut sc, &input, &mut ShapingFont::has_glyph, &mut out).is_some()
        };
        assert!(simple("1234.56", &[span(0..7)], &style));
        assert!(simple("AVATAR To.", &[span(0..10)], &style));
        assert!(!simple("two\nlines", &[span(0..9)], &style));
        assert!(!simple("caf\u{e9}", &[span(0..5)], &style));
        assert!(!simple("split", &[span(0..2), span(2..5)], &style));
        let narrow = ParagraphStyle {
            width: Some(10.0),
            ..Default::default()
        };
        assert!(simple("too wide to fit", &[span(0..15)], &narrow));
    }

    /// [`ascii_line`] gives every glyph and the line exactly as [`layout_into`] lays them out, once the
    /// pairs are measured, and nothing before.
    #[test]
    fn ascii_line_matches_layout() {
        let latin = font(0, "InterVariable-Latin.ttf");
        let list: &[&ShapingFont] = &[&latin];
        let fonts: &[&[&ShapingFont]] = &[list];
        let mut shaper = Shaper::new();
        let texts = ["1234.56", "AVATAR To.", "  lead and trail  ", "Wa Ty 99.5%", "x", " "];
        for text in texts {
            for (size, letter_spacing, line_spacing) in [(13.0, 0.0, 1.0), (18.5, 1.25, 1.4), (11.0, -0.5, 0.8)] {
                let spans = [Span {
                    range: 0..text.len(),
                    fonts: 0,
                    size,
                    style: 3,
                    letter_spacing,
                    inline_box: None,
                    vertical_align: VerticalAlign::default(),
                    edges: [0.0; 2],
                }];
                let style = ParagraphStyle {
                    line_spacing,
                    ..Default::default()
                };
                let mut want = Paragraphs::default();
                let mut got = Vec::new();
                let line = |shaper: &mut Shaper, got: &mut Vec<LaidGlyph>| {
                    got.clear();
                    ascii_line(
                        shaper,
                        text,
                        &latin,
                        size,
                        letter_spacing,
                        line_spacing,
                        |glyph, x, y, advance, c| {
                            got.push(LaidGlyph {
                                fonts: 0,
                                font: 0,
                                glyph,
                                x,
                                y,
                                advance,
                                size,
                                style: 3,
                                cluster: c as usize,
                            });
                        },
                    )
                };
                if line(&mut shaper, &mut got).is_none() {
                    assert!(got.is_empty(), "{text:?}: glyphs given before giving up");
                }
                layout_into(
                    &mut shaper,
                    text,
                    &spans,
                    fonts,
                    &style,
                    ShapingFont::has_glyph,
                    &mut want,
                );
                let l = line(&mut shaper, &mut got).expect("measured");
                assert_eq!(got, want.glyphs, "{text:?} at {size}");
                // Straight into a list that has glyphs already, the same, after them.
                let mut into = vec![got[0]];
                let make = |glyph, x, y, advance, c: u32| LaidGlyph {
                    fonts: 0,
                    font: 0,
                    glyph,
                    x,
                    y,
                    advance,
                    size,
                    style: 3,
                    cluster: c as usize,
                };
                let li = ascii_line_into(
                    &mut shaper,
                    text,
                    &latin,
                    size,
                    letter_spacing,
                    line_spacing,
                    &mut into,
                    make,
                );
                assert_eq!(li, Some(l), "{text:?}");
                assert_eq!(&into[1..], &want.glyphs[..], "{text:?} at {size}");
                let [w] = &want.lines[..] else { panic!("one line") };
                assert_eq!(
                    (l.width, l.baseline, l.height),
                    (w.width, w.baseline, w.height),
                    "{text:?}"
                );
                assert_eq!(l.height, want.height);
            }
        }
        // Not printable ASCII, or a character the font lacks.
        assert!(ascii_line(&mut shaper, "caf\u{e9}", &latin, 13.0, 0.0, 1.0, |_, _, _, _, _| {}).is_none());
        assert!(ascii_line(&mut shaper, "a\tb", &latin, 13.0, 0.0, 1.0, |_, _, _, _, _| {}).is_none());
        assert!(ascii_line(&mut shaper, "", &latin, 13.0, 0.0, 1.0, |_, _, _, _, _| {}).is_none());
        // Given up on, before or part way through, the list is as it was.
        for text in ["caf\u{e9}", "", "never measured: {}|~ AV"] {
            let mut into = vec![7u32];
            let line = ascii_line_into(&mut shaper, text, &latin, 13.0, 0.0, 1.0, &mut into, |g, _, _, _, _| g);
            if line.is_none() {
                assert_eq!(into, [7], "{text:?}");
            }
        }
    }

    /// Wrapped one-span ASCII takes [`wrap_ascii`] and breaks and shapes as the general path
    /// does at every width: kerned pairs across a break, lines of digits alone (shaped in no
    /// script), hyphens and words wider than the line.
    #[test]
    fn wrapped_ascii_matches_the_general_path() {
        let latin = font(0, "InterVariable-Latin.ttf");
        let list: &[&ShapingFont] = &[&latin];
        let fonts: &[&[&ShapingFont]] = &[list];
        let mut shaper = Shaper::new();
        let mut sc = Scratch::default();
        let texts = [
            "Row 12345",
            "AV To AV To. Wa Ty",
            "12 34 56 78.9 0",
            "x-y-z AV-AV/To (ok) [a] {b}",
            "averyveryverylongword short",
            "a  b   c    ",
            "Wave 7: 99.5% done, 100% ok?",
            "  lead and trail  ",
        ];
        let mut wrapped = 0;
        for (text, letter_spacing) in texts.into_iter().flat_map(|t| [(t, 0.0), (t, 1.5), (t, -0.75)]) {
            let spans = [Span {
                range: 0..text.len(),
                fonts: 0,
                size: 15.0,
                style: 0,
                letter_spacing,
                inline_box: None,
                vertical_align: VerticalAlign::default(),
                edges: [0.0; 2],
            }];
            for w in (2..240).step_by(3) {
                let style = ParagraphStyle {
                    width: Some(w as f32),
                    ..Default::default()
                };
                let input = |shortcuts| Input {
                    text,
                    spans: &spans,
                    fonts,
                    style: &style,
                    bands: &[],
                    shortcuts,
                };
                let (mut slow, mut fast) = (Paragraphs::default(), Paragraphs::default());
                lay_out(&mut shaper, &input(false), ShapingFont::has_glyph, &mut slow);
                lay_out(&mut shaper, &input(true), ShapingFont::has_glyph, &mut fast);
                assert_eq!(fast, slow, "{text:?} at {w}, spaced {letter_spacing}");
                fast.glyphs.clear();
                fast.lines.clear();
                let taken = simple_ascii(
                    &mut shaper,
                    &mut sc,
                    &input(true),
                    &mut ShapingFont::has_glyph,
                    &mut fast,
                );
                if taken.is_some() && slow.lines.len() > 1 {
                    wrapped += 1;
                }
            }
        }
        assert!(wrapped > 300, "{wrapped}");
    }

    /// Letter spacing goes after each cluster, once for a ligature or a letter with its marks, and moves
    /// every glyph after it; trailing spaces hang with their spacing.
    #[test]
    fn letter_spacing_goes_after_each_cluster() {
        let latin = font(0, "InterVariable-Latin.ttf");
        let devanagari = font(1, "NotoSansDevanagari-Subset.ttf");
        let list: &[&ShapingFont] = &[&latin, &devanagari];
        let fonts: &[&[&ShapingFont]] = &[list];
        let mut shaper = Shaper::new();
        for text in [
            "Hello",
            "office affine",
            "hi  ",
            "\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940}",
            "1234.5",
        ] {
            let lay = |shaper: &mut Shaper, letter_spacing| {
                let spans = [Span {
                    range: 0..text.len(),
                    fonts: 0,
                    size: 16.0,
                    style: 0,
                    letter_spacing,
                    inline_box: None,
                    vertical_align: VerticalAlign::default(),
                    edges: [0.0; 2],
                }];
                layout(
                    shaper,
                    text,
                    &spans,
                    fonts,
                    &ParagraphStyle::default(),
                    ShapingFont::has_glyph,
                )
            };
            let (plain, spaced) = (lay(&mut shaper, 0.0), lay(&mut shaper, 3.0));
            assert_eq!(plain.glyphs.len(), spaced.glyphs.len(), "{text:?}");
            let mut clusters = 0;
            for (i, (p, s)) in plain.glyphs.iter().zip(&spaced.glyphs).enumerate() {
                assert!((s.x - p.x - 3.0 * clusters as f32).abs() < 1e-3, "{text:?} glyph {i}");
                let ends = plain.glyphs.get(i + 1).is_none_or(|n| n.cluster != p.cluster);
                let added = s.advance - p.advance;
                assert!(
                    (added - if ends { 3.0 } else { 0.0 }).abs() < 1e-3,
                    "{text:?} glyph {i}: {added}"
                );
                clusters += ends as usize;
            }
            let trailing = text.len() - text.trim_end().len();
            let grown = spaced.lines[0].width - plain.lines[0].width;
            assert!(
                (grown - 3.0 * (clusters - trailing) as f32).abs() < 1e-3,
                "{text:?}: {grown}"
            );
            if !text.is_ascii() {
                assert!(
                    clusters < text.chars().count(),
                    "a letter with its marks is one cluster"
                );
            }
        }
    }

    /// The shortcuts (glyphs reused from measuring, no bidi analysis for left-to-right text)
    /// lay out exactly what the general path does, with one shaper reused throughout.
    #[test]
    fn shortcuts_change_nothing() {
        let latin = font(0, "InterVariable-Latin.ttf");
        let arabic = font(1, "NotoSansArabic-Subset.ttf");
        let devanagari = font(2, "NotoSansDevanagari-Subset.ttf");
        let list: &[&ShapingFont] = &[&latin, &arabic, &devanagari];
        let fonts: &[&[&ShapingFont]] = &[list, list];
        let texts = [
            "Hello",
            "1234.5",
            "A paragraph long enough to wrap onto more than one line at a narrow width.",
            "office affine fi fl ffi: ligatures and kerning AV To",
            "trailing spaces   ",
            "1234.56",
            "AVATAR To. x-y",
            "   ",
            "Wave 7: 99.5% ",
            "  leading spaces",
            "two\nparagraphs\n\nwith an empty one",
            "abc تكبير def",
            "تكبير النص",
            "mixed हिन्दी and Latin",
            "embedded \u{202B}right to left\u{202C} text",
            "isolated \u{2067}abc\u{2069} text",
            "averyveryverylongwordthatcannotbreakanywhereatall",
            "carriage\rreturn, line\u{2028}separator, next\u{85}line, form\u{C}feed",
            "",
        ];
        let styles = [
            ParagraphStyle::default(),
            ParagraphStyle {
                width: Some(120.0),
                ..Default::default()
            },
            ParagraphStyle {
                width: Some(300.0),
                align: Align::Center,
                ..Default::default()
            },
            ParagraphStyle {
                width: Some(200.0),
                wrap: false,
                align: Align::End,
                ..Default::default()
            },
            ParagraphStyle {
                base_rtl: Some(true),
                ..Default::default()
            },
            ParagraphStyle {
                base_rtl: Some(false),
                width: Some(90.0),
                ..Default::default()
            },
        ];
        let mut shaper = Shaper::new();
        let mut fast = Paragraphs::default();
        for text in texts {
            // One span, and two with different sizes and fonts lists splitting the text.
            let half = (0..=text.len() / 2)
                .rev()
                .find(|&i| text.is_char_boundary(i))
                .unwrap_or(0);
            let span = |range: Range<usize>, fonts, size, style, letter_spacing| Span {
                range,
                fonts,
                size,
                style,
                letter_spacing,
                inline_box: None,
                vertical_align: VerticalAlign::default(),
                edges: [0.0; 2],
            };
            let spans_sets = [
                vec![span(0..text.len(), 0, 16.0, 0, 0.0)],
                vec![span(0..half, 0, 14.0, 1, 0.0), span(half..text.len(), 1, 22.0, 2, 0.0)],
                vec![span(0..text.len(), 0, 16.0, 0, 2.0)],
                vec![
                    span(0..half, 0, 14.0, 1, 1.25),
                    span(half..text.len(), 1, 22.0, 2, -0.5),
                ],
            ];
            for spans in &spans_sets {
                for style in &styles {
                    let input = |shortcuts| Input {
                        text,
                        spans,
                        fonts,
                        style,
                        bands: &[],
                        shortcuts,
                    };
                    let mut slow = Paragraphs::default();
                    lay_out(&mut shaper, &input(false), ShapingFont::has_glyph, &mut slow);
                    lay_out(&mut shaper, &input(true), ShapingFont::has_glyph, &mut fast);
                    assert_eq!(fast, slow, "{text:?} {spans:?} {style:?}");
                    assert_eq!(
                        layout(&mut shaper, text, spans, fonts, style, ShapingFont::has_glyph),
                        slow
                    );
                }
            }
        }
    }

    /// Lines beside bands are set in the room they leave, aligned in it, and moved down past them when their
    /// first word doesn't fit; below them, lines are as wide as the box.
    #[test]
    fn lines_wrap_around_bands() {
        let latin = font(0, "InterVariable-Latin.ttf");
        let list: &[&ShapingFont] = &[&latin];
        let fonts: &[&[&ShapingFont]] = &[list];
        let mut shaper = Shaper::new();
        let text = "Lines set beside a float run in the room it leaves them, then take the whole width below it once                     they're past its bottom, as a page of text set around a picture does.";
        let spans = [Span {
            range: 0..text.len(),
            fonts: 0,
            size: 16.0,
            style: 0,
            letter_spacing: 0.0,
            inline_box: None,
            vertical_align: VerticalAlign::default(),
            edges: [0.0; 2],
        }];
        let lay = |shaper: &mut Shaper, align, bands: &[Band]| {
            let style = ParagraphStyle {
                width: Some(300.0),
                align,
                ..Default::default()
            };
            let mut out = Paragraphs::default();
            layout_around_into(
                shaper,
                text,
                &spans,
                fonts,
                &style,
                bands,
                ShapingFont::has_glyph,
                &mut out,
            );
            out
        };
        let plain = lay(&mut shaper, Align::Start, &[]);
        let mut usual = Paragraphs::default();
        let style = ParagraphStyle {
            width: Some(300.0),
            ..Default::default()
        };
        layout_into(
            &mut shaper,
            text,
            &spans,
            fonts,
            &style,
            ShapingFont::has_glyph,
            &mut usual,
        );
        assert_eq!(plain, usual);

        let band = Band {
            top: 0.0,
            bottom: 50.0,
            left: 120.0,
            right: 0.0,
        };
        let around = lay(&mut shaper, Align::Start, &[band]);
        assert!(around.lines.len() > plain.lines.len());
        for line in &around.lines {
            let beside = line.top < band.bottom;
            assert_eq!(line.inset, if beside { [120.0, 0.0] } else { [0.0; 2] });
            assert!(line.x >= line.inset[0] - 1e-3 && line.x + line.width <= 300.0 + 1e-3);
            for g in &around.glyphs[line.glyphs.clone()] {
                assert!(g.x >= line.inset[0] - 1e-3, "{line:?}");
            }
        }
        // Each line keeps the words it would have at its own width: the first is as the text broken at 180.
        let narrow = {
            let style = ParagraphStyle {
                width: Some(180.0),
                ..Default::default()
            };
            let mut out = Paragraphs::default();
            layout_into(
                &mut shaper,
                text,
                &spans,
                fonts,
                &style,
                ShapingFont::has_glyph,
                &mut out,
            );
            out
        };
        assert_eq!(around.lines[0].range, narrow.lines[0].range);
        assert_eq!(around.lines[0].width, narrow.lines[0].width);

        // Aligned to the end, lines beside a right band end at its edge.
        let right = Band {
            left: 0.0,
            right: 100.0,
            ..band
        };
        let end = lay(&mut shaper, Align::End, &[right]);
        let first = &end.lines[0];
        assert!((first.x + first.width - 200.0).abs() < 1e-3, "{first:?}");
        let last = end.lines.last().unwrap();
        assert!((last.x + last.width - 300.0).abs() < 1e-3, "{last:?}");

        // Too narrow for a word, a line moves down past the band.
        let wide = Band { left: 290.0, ..band };
        let below = lay(&mut shaper, Align::Start, &[wide]);
        assert_eq!(below.lines[0].top, 50.0);
        assert_eq!(below.lines[0].inset, [0.0; 2]);
        assert_eq!(below.lines[0].range, plain.lines[0].range);
        assert!((below.height - plain.height - 50.0).abs() < 1e-3);
    }
}
