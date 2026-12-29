//! Per-span whitespace and allocation-free merging of Unicode and preserved-space breaks.

use super::linebreak::{Break, Breaks, LineBreaking};
use super::{BreakWords, Span, ordered, span_at};
use std::ops::Range;

/// Treatment of spaces already preserved by the caller. This does not collapse text,
/// expand tabs, or disable wrapping; use `ParagraphStyle::wrap` for the latter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpaceHandling {
    /// Trailing Unicode whitespace hangs outside the line width (the original behavior). No-break spaces don't.
    #[default]
    Hang,
    /// Trailing whitespace hangs as in [`Hang`](Self::Hang) where a line wraps, but at a forced break and at the
    /// end of the text it's in the line's width as far as it fits, and only the rest hangs (CSS `pre-wrap`).
    HangAtWraps,
    /// Keep trailing whitespace in the line width, with normal Unicode break opportunities.
    Preserve,
    /// Keep whitespace widths and add a break after each space, tab and other Unicode Zs
    /// separator except U+00A0. Matches CSS `break-spaces` for already processed text.
    BreakSpaces,
}

#[derive(Clone, Copy)]
pub(super) struct SpacePolicy<'a> {
    spans: &'a [Span],
    offset: usize,
    /// Whether the spans are [`ordered`].
    ordered: bool,
    /// What's before the text in its paragraph.
    before: &'a str,
}

impl<'a> SpacePolicy<'a> {
    pub(super) fn new(spans: &'a [Span], offset: usize) -> Self {
        Self {
            spans,
            offset,
            ordered: ordered(spans),
            before: "",
        }
    }
    /// For the text after `before`.
    pub(super) fn after(self, before: &'a str) -> Self {
        Self {
            offset: self.offset + before.len(),
            before,
            ..self
        }
    }
    pub(super) fn at(self, byte: usize) -> SpaceHandling {
        self.spans[span_at(self.spans, self.ordered, self.offset + byte)].spaces
    }
    pub(super) fn trailing_start(self, text: &str, range: Range<usize>) -> usize {
        let mut end = range.end;
        for (i, c) in text[range.clone()].char_indices().rev() {
            let i = range.start + i;
            if !hangs(c) || !self.at(i).lets_hang() {
                break;
            }
            end = i;
        }
        end
    }
    pub(super) fn hanging(self, text: &str, advance: &[f32], range: Range<usize>) -> f32 {
        advance[self.trailing_start(text, range.clone())..range.end]
            .iter()
            .sum()
    }
    /// How much of line `range`, `pen` wide with everything on it, hangs past its end in a line of `room`. `forced`
    /// says that a line break or the end of the text ends it.
    pub(super) fn hanging_from(
        self,
        text: &str,
        advance: &[f32],
        range: Range<usize>,
        pen: f32,
        room: f32,
        forced: bool,
    ) -> f32 {
        let from = self.trailing_start(text, range.clone());
        let tail = text[from..range.end].char_indices().rev().map(|(i, _)| from + i);
        let (mut always, mut past) = (0.0f32, 0.0f32);
        // Only the spaces right before the break: not those before others that hang.
        let mut last = forced;
        for i in tail {
            last &= self.at(i) == SpaceHandling::HangAtWraps || advance[i] == 0.0;
            let to = if last { &mut past } else { &mut always };
            *to += advance[i];
        }
        always + past.min((pen - always - room).max(0.0))
    }
    /// Whether a line may break before byte `o`: not in a [`Span::nowrap`], nor between two. After a space it's up to
    /// the space's own span.
    fn wraps_before(self, text: &str, o: usize) -> bool {
        let Some(before) = text[..o].chars().next_back() else {
            return true;
        };
        let nowrap = |byte: usize| self.spans[span_at(self.spans, self.ordered, self.offset + byte)].nowrap;
        !nowrap(o - before.len_utf8()) || (!separator(before) && o < text.len() && !nowrap(o))
    }
    fn breaks<'b>(self, text: &'b str) -> impl Iterator<Item = (usize, Break)> + 'b
    where
        'a: 'b,
    {
        let ruled = self.spans.iter().any(|s| s.breaking != LineBreaking::default());
        let rules = ruled
            .then_some(move |byte: usize| self.spans[span_at(self.spans, self.ordered, self.offset + byte)].breaking);
        let mut unicode = Breaks::new(text, rules).after(self.before).peekable();
        let extra = self.spans.iter().any(|s| s.spaces == SpaceHandling::BreakSpaces);
        let mut spaces = extra
            .then(|| text.char_indices())
            .into_iter()
            .flatten()
            .filter_map(move |(i, c)| {
                (separator(c) && self.at(i) == SpaceHandling::BreakSpaces).then_some(i + c.len_utf8())
            })
            .peekable();
        let nowrap = self.spans.iter().any(|s| s.nowrap);
        let merged = std::iter::from_fn(move || match (unicode.peek().copied(), spaces.peek().copied()) {
            (Some((u, kind)), Some(s)) if u <= s => {
                unicode.next();
                if u == s {
                    spaces.next();
                }
                Some((u, kind))
            }
            (_, Some(s)) => {
                spaces.next();
                Some((s, Break::May))
            }
            (Some(_), None) => unicode.next(),
            (None, None) => None,
        });
        merged.filter(move |&(o, kind)| !nowrap || kind == Break::Must || o == text.len() || self.wraps_before(text, o))
    }
}

impl BreakWords {
    /// Whether a line may break in a word before it runs out of others.
    fn anywhere(self) -> bool {
        self == Self::Anywhere
    }
}

impl SpaceHandling {
    /// Whether spaces at the end of a line that wraps hang.
    fn lets_hang(self) -> bool {
        matches!(self, Self::Hang | Self::HangAtWraps)
    }
}

/// Whether `c` is white space that may hang: not a no-break space, which is there to be seen.
pub(super) fn hangs(c: char) -> bool {
    c.is_whitespace() && c != '\u{a0}'
}

// CSS Text 3: document spaces/tabs and other Zs separators, excluding no-break space.
fn separator(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

/// Breaks paragraph `t` into lines greedily at `width`, from each byte's advance (pixels), into `lines`:
/// at its break opportunities, and between clusters as `words` lets. `unbroken` says it fits on one line
/// with no mandatory break, so its opportunities aren't looked for.
pub(super) fn break_lines(
    t: &str,
    advance: &[f32],
    width: f32,
    words: BreakWords,
    unbroken: bool,
    spaces: SpacePolicy<'_>,
    lines: &mut Vec<Range<usize>>,
) {
    lines.clear();
    let mut line_start = 0;
    let mut line_width = 0.0f32;
    let mut prev = 0;
    let nowrap = spaces.spans.iter().any(|s| s.nowrap);
    let seg_width = |r: Range<usize>| -> f32 { advance[r].iter().sum() };
    let breaks = (!unbroken).then(|| spaces.breaks(t)).into_iter().flatten();
    for (bo, kind) in breaks {
        if kind == Break::Letters && advance[bo] == 0.0 {
            continue; // Inside a cluster.
        }
        let seg = prev..bo;
        let w = seg_width(seg.clone());
        let visible = w - spaces.hanging(t, advance, seg.clone());
        if words.anywhere() && line_width + visible > width {
            // Fill the line, breaking between clusters where it runs out; spaces at its end hang.
            let mut x = line_width;
            for (o, c) in t[seg.clone()].char_indices() {
                let o = seg.start + o;
                if x + advance[o] > width
                    && x > 0.0
                    && advance[o] > 0.0
                    && !(hangs(c) && spaces.at(o).lets_hang())
                    && (!nowrap || spaces.wraps_before(t, o))
                {
                    lines.push(line_start..o);
                    line_start = o;
                    x = 0.0;
                }
                x += advance[o];
            }
            line_width = x;
            prev = bo;
            if kind == Break::Must && bo < t.len() {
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
            for (o, c) in t[seg.clone()].char_indices() {
                let o = seg.start + o;
                if x + advance[o] > width
                    && o > cut
                    && !(hangs(c) && spaces.at(o).lets_hang())
                    && (!nowrap || spaces.wraps_before(t, o))
                {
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
        if kind == Break::Must && bo < t.len() {
            lines.push(line_start..bo);
            line_start = bo;
            line_width = 0.0;
        }
    }
    if line_start < t.len() || lines.is_empty() {
        lines.push(line_start..t.len());
    }
}

/// Width up to the first allowed break, used to find room beside exclusion bands.
pub(super) fn first_word<'a>(
    t: &'a str,
    advance: &[f32],
    start: usize,
    words: BreakWords,
    spaces: SpacePolicy<'a>,
) -> f32 {
    let rest = &t[start..];
    let nowrap = spaces.spans.iter().any(|s| s.nowrap);
    let end = if words.anywhere() && !nowrap {
        rest.char_indices().nth(1).map_or(rest.len(), |(i, _)| i)
    } else {
        spaces
            .after(&t[..start])
            .breaks(rest)
            .find(|&(bo, kind)| kind != Break::Letters || advance[start + bo] > 0.0)
            .map_or(rest.len(), |(bo, _)| bo)
    };
    advance[start..start + end].iter().sum::<f32>() - spaces.hanging(t, advance, start..start + end)
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::super::linebreak::WordBreaking;
    use super::*;

    fn spans(text: &str, spaces: SpaceHandling) -> [Span; 1] {
        [Span {
            range: 0..text.len(),
            spaces,
            ..Span::default()
        }]
    }
    fn advances(text: &str) -> Vec<f32> {
        let mut a = vec![0.0; text.len() + 1];
        for (i, _) in text.char_indices() {
            a[i] = 1.0;
        }
        a
    }
    fn lines(text: &str, width: f32, words: BreakWords, spaces: SpaceHandling) -> Vec<Range<usize>> {
        let spans = spans(text, spaces);
        let mut lines = Vec::new();
        break_lines(
            text,
            &advances(text),
            width,
            words,
            false,
            SpacePolicy::new(&spans, 0),
            &mut lines,
        );
        lines
    }

    #[test]
    fn preserved_spaces_wrap_individually_and_do_not_hang() {
        assert_eq!(
            lines("a   b", 2.0, BreakWords::Never, SpaceHandling::BreakSpaces),
            [0..2, 2..4, 4..5]
        );
        assert_eq!(
            lines("    ", 2.0, BreakWords::Never, SpaceHandling::BreakSpaces),
            [0..2, 2..4]
        );
        assert_eq!(lines("a   ", 2.0, BreakWords::Never, SpaceHandling::Hang), [0..4]);
        assert_eq!(lines("a   ", 2.0, BreakWords::Never, SpaceHandling::Preserve), [0..4]);
    }

    #[test]
    fn only_anywhere_breaks_before_the_first_preserved_space() {
        assert_eq!(
            lines("a  b", 1.0, BreakWords::Never, SpaceHandling::BreakSpaces),
            [0..2, 2..3, 3..4]
        );
        assert_eq!(
            lines("a  b", 1.0, BreakWords::Anywhere, SpaceHandling::BreakSpaces),
            [0..1, 1..2, 2..3, 3..4]
        );
    }

    #[test]
    fn separator_breaks_keep_utf8_offsets_and_exclude_nbsp() {
        let text = "a\u{202f}\u{2007}\u{00a0}b";
        let spans = spans(text, SpaceHandling::BreakSpaces);
        let breaks: Vec<_> = SpacePolicy::new(&spans, 0).breaks(text).map(|(i, _)| i).collect();
        assert_eq!(breaks, [4, 7, text.len()]);
        assert_eq!(
            lines("a\t\t", 2.0, BreakWords::Never, SpaceHandling::BreakSpaces),
            [0..2, 2..3]
        );
    }

    #[test]
    fn mixed_spans_and_shifted_float_lines_keep_their_own_policy() {
        let text = "a     ";
        let spans = [
            Span {
                range: 0..4,
                spaces: SpaceHandling::BreakSpaces,
                ..Span::default()
            },
            Span {
                range: 4..6,
                spaces: SpaceHandling::Hang,
                line_height: None,
                ..Span::default()
            },
        ];
        let policy = SpacePolicy::new(&spans, 0);
        assert_eq!(policy.hanging(text, &advances(text), 0..text.len()), 2.0);
        assert_eq!(
            policy
                .after(&text[..2])
                .hanging(&text[2..], &advances(&text[2..]), 0..4),
            2.0
        );
        assert_eq!(first_word(text, &advances(text), 2, BreakWords::Never, policy), 1.0);
        let mut ranges = Vec::new();
        break_lines(
            &text[2..],
            &advances(&text[2..]),
            1.0,
            BreakWords::Never,
            false,
            policy.after(&text[..2]),
            &mut ranges,
        );
        assert_eq!(ranges, [0..1, 1..4]);
    }

    #[test]
    fn spaces_hang_past_a_forced_break_only_as_far_as_they_stick_out() {
        let text = "a   ";
        let hang = |spaces, room, forced| {
            let spans = spans(text, spaces);
            SpacePolicy::new(&spans, 0).hanging_from(text, &advances(text), 0..4, 4.0, room, forced)
        };
        assert_eq!(hang(SpaceHandling::Hang, 10.0, true), 3.0);
        assert_eq!(hang(SpaceHandling::HangAtWraps, 10.0, true), 0.0);
        assert_eq!(hang(SpaceHandling::HangAtWraps, 2.0, true), 2.0);
        assert_eq!(hang(SpaceHandling::HangAtWraps, 0.0, true), 3.0);
        assert_eq!(hang(SpaceHandling::HangAtWraps, 10.0, false), 3.0);
        // A no-break space is part of the line.
        assert_eq!(
            SpacePolicy::new(&spans("a\u{a0}", SpaceHandling::Hang), 0).trailing_start("a\u{a0}", 0..3),
            3
        );
    }

    #[test]
    fn a_long_word_keeps_the_spaces_after_it() {
        for spaces in [SpaceHandling::Hang, SpaceHandling::HangAtWraps] {
            assert_eq!(
                lines("abc   d", 2.0, BreakWords::Overflowing, spaces),
                [0..2, 2..6, 6..7]
            );
            assert_eq!(lines("ab   c", 2.0, BreakWords::Anywhere, spaces), [0..5, 5..6]);
        }
    }

    #[test]
    fn words_that_break_between_letters_do_so_between_clusters() {
        let lines = |text: &str, advance: &[f32], width, words, spaces| {
            let spans = [Span {
                range: 0..text.len(),
                spaces,
                breaking: LineBreaking {
                    words: WordBreaking::BreakAll,
                    ..LineBreaking::default()
                },
                ..Span::default()
            }];
            let mut lines = Vec::new();
            let policy = SpacePolicy::new(&spans, 0);
            break_lines(text, advance, width, words, false, policy, &mut lines);
            (lines, first_word(text, advance, 0, words, policy))
        };
        // A space that has to be seen isn't put first on a line. Breaking anywhere, it is.
        let (text, spaces) = ("abcd ef", SpaceHandling::BreakSpaces);
        let advance = advances(text);
        assert_eq!(lines(text, &advance, 4.0, BreakWords::Never, spaces).0, [0..3, 3..7]);
        assert_eq!(lines(text, &advance, 4.0, BreakWords::Anywhere, spaces).0, [0..4, 4..7]);
        // A ligature of "fi" stays whole.
        let advance = [2.0, 0.0, 1.0, 0.0];
        assert_eq!(
            lines("fix", &advance, 1.0, BreakWords::Never, SpaceHandling::Hang),
            (vec![0..2, 2..3], 2.0)
        );
    }

    #[test]
    fn a_nowrap_span_stays_on_a_line() {
        let text = "a b c d";
        let span = |range, nowrap| Span {
            range,
            nowrap,
            ..Span::default()
        };
        let lines = |spans: &[Span], width, words| {
            let mut lines = Vec::new();
            let policy = SpacePolicy::new(spans, 0);
            break_lines(text, &advances(text), width, words, false, policy, &mut lines);
            lines
        };
        // "b c" together, and the space after it wraps or doesn't as its own span says.
        let spans = [span(0..2, false), span(2..5, true), span(5..7, false)];
        for words in [BreakWords::Never, BreakWords::Overflowing, BreakWords::Anywhere] {
            assert_eq!(lines(&spans, 2.0, words), [0..2, 2..6, 6..7], "{words:?}");
        }
        let spans = [span(0..2, false), span(2..6, true), span(6..7, false)];
        assert_eq!(lines(&spans, 2.0, BreakWords::Never), [0..2, 2..7]);
        assert_eq!(lines(&[span(0..7, true)], 1.0, BreakWords::Overflowing), [0..7]);
    }

    #[test]
    fn mandatory_breaks_and_empty_text_are_retained() {
        assert_eq!(
            lines("a\u{2028}b", 10.0, BreakWords::Never, SpaceHandling::BreakSpaces),
            [0..4, 4..5]
        );
        assert_eq!(lines("", 0.0, BreakWords::Never, SpaceHandling::BreakSpaces), [0..0]);
        assert_eq!(
            lines("  ", 0.0, BreakWords::Never, SpaceHandling::BreakSpaces),
            [0..1, 1..2]
        );
    }

    #[cfg(feature = "words")]
    #[test]
    fn thai_lines_broken_again_beside_a_band_end_at_the_same_words() {
        let text = "ภาษาไทยภาษาไทย";
        let spans = spans(text, SpaceHandling::Hang);
        let policy = SpacePolicy::new(&spans, 0);
        let mut lines = Vec::new();
        break_lines(text, &advances(text), 8.0, BreakWords::Never, false, policy, &mut lines);
        let words: Vec<_> = lines.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(words, ["ภาษาไทย", "ภาษาไทย"]);
        let from = "ภาษา".len();
        assert_eq!(first_word(text, &advances(text), from, BreakWords::Never, policy), 3.0);
        let (rest, before) = (&text[from..], policy.after(&text[..from]));
        break_lines(rest, &advances(rest), 7.0, BreakWords::Never, false, before, &mut lines);
        let words: Vec<_> = lines.iter().map(|r| &rest[r.clone()]).collect();
        assert_eq!(words, ["ไทยภาษา", "ไทย"]);
    }
}
