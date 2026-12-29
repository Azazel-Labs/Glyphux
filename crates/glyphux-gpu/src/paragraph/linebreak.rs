//! Where lines may break: Unicode's line breaking algorithm (UAX #14, whose rules the comments name: LB4 and so on),
//! with what CSS's `line-break` and `word-break` change about it, and between the words of Thai, Lao, Khmer and Burmese,
//! which have no spaces to say where they end (with the feature `words`).
//!
//! One pass over the text, looking ahead a character or two for the few rules that ask. Most pairs of characters are
//! settled by a table of which classes stay together, worked out when this is compiled; the rest go through the rules
//! that depend on what's around the pair.

mod table;
#[cfg(test)]
mod tests;
#[cfg(feature = "words")]
mod words;
#[cfg(not(feature = "words"))]
#[path = "linebreak/no_words.rs"]
mod words;

use std::str::Chars;

#[allow(clippy::wildcard_imports)] // The names of the classes.
use table::*;
use words::{Words, is_letter};

/// How a [`Span`](super::Span)'s text breaks into lines: CSS's `line-break` and `word-break`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LineBreaking {
    /// How strict the rules for Chinese and Japanese text are.
    pub strictness: Strictness,
    /// Whether words, and runs of ideographs, break inside.
    pub words: WordBreaking,
    /// Whether the text is Chinese or Japanese, where [`Strictness::Normal`] and [`Strictness::Loose`] let more
    /// characters start a line.
    pub chinese_or_japanese: bool,
}

/// CSS's `line-break`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Strictness {
    /// The rules as Unicode has them (CSS's `strict`, and what this uses for `auto`).
    #[default]
    Strict,
    /// As strict, but a line of Chinese or Japanese may start with a wave dash or a double hyphen.
    Normal,
    /// For short lines, as in newspapers: one may start with a small kana, an iteration mark, an ellipsis or a hyphen
    /// after an ideograph, and in Chinese or Japanese with a middle dot, `！`, `？`, `：`, `；` or `％`, or end with `￥`.
    Loose,
}

/// CSS's `word-break`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WordBreaking {
    /// Ideographs, kana and Hangul syllables part anywhere, other letters don't.
    #[default]
    Normal,
    /// No letters part, whatever they are: Korean breaks at its spaces (CSS `keep-all`). The words of Thai, Lao, Khmer and
    /// Burmese still do, as CSS says.
    KeepAll,
    /// All letters and digits part as ideographs do, between clusters. Punctuation keeps to its letter (CSS
    /// `break-all`).
    BreakAll,
}

/// What a line may do at a place in the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Break {
    /// It ends there: after a line break, and at the end of the text.
    Must,
    /// It may end there.
    May,
    /// It may end there if a cluster of the shaped text does: it's between letters [`WordBreaking::BreakAll`] parts.
    Letters,
}

/// Where a line may end in `text`, all of which breaks as `breaking` says, when it's laid out in spans with
/// [`Span::breaking`](super::Span::breaking): each the byte the next line starts at, in order, and last the text's
/// end. With each, whether a line ends there only if a cluster of the shaped text does: so it is between the letters
/// [`WordBreaking::BreakAll`] parts.
pub fn line_breaks(text: &str, breaking: LineBreaking) -> impl Iterator<Item = (usize, bool)> + '_ {
    let rules = (breaking != LineBreaking::default()).then_some(move |_| breaking);
    Breaks::new(text, rules).map(|(at, kind)| (at, kind == Break::Letters))
}

/// Before the text's first character, as a class.
const START: u8 = CLASSES as u8;
/// [`IN`] and the hyphens (U+2010 and U+2013) of loose text, as what comes second in a pair.
const LOOSE_IN: u8 = START + 1;
const LOOSE_HYPHEN: u8 = START + 2;
const ALL: usize = CLASSES + 3;
/// The class in a value of the table; what's set beside it is above.
const CLASS: u8 = 0x3f;

/// A set of classes.
const fn set(classes: &[u8]) -> u64 {
    let (mut of, mut i) = (0, 0);
    while i < classes.len() {
        of |= 1 << classes[i];
        i += 1;
    }
    of
}

const fn has(set: u64, class: u8) -> bool {
    set >> class & 1 != 0
}

/// A line ends after these.
const HARD: u64 = set(&[BK, CR, LF, NL]);
/// No line starts with these, spaces before them or not (LB6, LB7).
const ENDS: u64 = HARD | set(&[SP, ZW]);
/// What a combining mark can't join (LB9).
const NO_MARKS: u64 = ENDS | set(&[START]);
const ALPHABETIC: u64 = set(&[AL, HL, DC, AE]);
const HANGUL: u64 = set(&[H2, H3, JL, JV, JT]);
const IDEOGRAPHS: u64 = set(&[ID, EP, EB, EM]);
/// LB28a's letters of Brahmic scripts.
const AKSARAS: u64 = set(&[AK, AS, DC]);
/// What `word-break` calls letters.
const LETTERS: u64 = ALPHABETIC | HANGUL | IDEOGRAPHS | AKSARAS | set(&[NU, CJ, IT, AP]);
/// Those that `word-break: break-all` makes ideographs. Hangul breaks as they do already, and Brahmic scripts between
/// their syllables.
const PARTED: u64 = ALPHABETIC | set(&[NU, CJ, IT]);
const HYPHENS: u64 = set(&[HY, HH]);
const AFFIXES: u64 = set(&[PR, PO]);
const NON_STARTERS: u64 = set(&[NS, IT, CJ]);
const CLOSING: u64 = set(&[CL, CP]);
/// Before a quotation mark, these say it opens (LB15a) ...
const OPENS_QUOTE: u64 = ENDS | set(&[START, OP, QU, PI, PF, GL]);
/// ... and these after one that it closes (LB15b).
const CLOSES_QUOTE: u64 = ENDS | set(&[START, GL, WJ, CL, QU, PI, PF, CP, EX, IS, SY]);
/// Before a hyphen, these say it starts a word (LB20a).
const STARTS_WORD: u64 = ENDS | set(&[START, CB, GL]);
/// Between two of these, and spaces, the table is all there is to ask: most of most texts.
const EASY: u64 = HANGUL | set(&[AL, HL, ID, CJ, IT, NS]);
/// With one of these first, a pair the table doesn't keep together may be by what's around it ...
const ASKS_FIRST: u64 = HYPHENS | AFFIXES | CLOSING | AKSARAS | ALPHABETIC | set(&[PF, SY, IS, VI, RI, NU]);
/// ... or with one of these second.
const ASKS_SECOND: u64 = set(&[PI]);

/// Whether a line never breaks between `a` and `b`, with nothing between them, whatever is around them. Where it doesn't
/// say so, [`Breaks::joins`] has the rest of the rules.
const fn together(a: u8, b: u8) -> bool {
    if a == START {
        return true; // LB2
    }
    if has(HARD, a) {
        return a == CR && b == LF; // LB4, LB5
    }
    if has(ENDS, b) {
        return true; // LB6, LB7
    }
    if a == ZW || a == SP {
        return false; // LB8, LB18
    }
    if a == WJ || b == WJ || a == GL || (b == GL && !has(HYPHENS, a)) {
        return true; // LB11 to LB12a
    }
    if b == LOOSE_IN {
        // Of loose text, in place of LB22.
        return !has(IDEOGRAPHS | HANGUL | NON_STARTERS | set(&[IN]), a) && a != CB;
    }
    if b == LOOSE_HYPHEN {
        // Of loose text, in place of LB21.
        return !has(IDEOGRAPHS, a) && a != CB;
    }
    if has(CLOSING | set(&[EX, SY, IS]), b) || a == OP {
        return true; // LB13, LB14, LB15d
    }
    if has(CLOSING, a) && has(NON_STARTERS, b) || a == B2 && b == B2 {
        return true; // LB16, LB17
    }
    if b == QU || b == PF || a == QU || a == PI {
        return true; // LB19
    }
    if a == CB || b == CB {
        return false; // LB20
    }
    if has(HYPHENS | NON_STARTERS | set(&[BA]), b) || a == BB || a == SY && b == HL || b == IN {
        return true; // LB21, LB21b, LB22
    }
    if has(ALPHABETIC, a) && has(ALPHABETIC | AFFIXES | set(&[NU]), b)
        || has(ALPHABETIC, b) && has(AFFIXES | set(&[NU, IS]), a)
    {
        return true; // LB23, LB24, LB28, LB29
    }
    if a == PR && has(IDEOGRAPHS | HANGUL, b) || has(IDEOGRAPHS | HANGUL, a) && b == PO {
        return true; // LB23a, LB27
    }
    if has(AFFIXES | set(&[NU, HY, IS]), a) && b == NU || a == NU && has(AFFIXES, b) {
        return true; // LB25
    }
    if a == JL && has(set(&[JL, JV, H2, H3]), b)
        || has(set(&[JV, H2]), a) && has(set(&[JV, JT]), b)
        || has(set(&[JT, H3]), a) && b == JT
    {
        return true; // LB26
    }
    // LB28a, LB30b
    a == AP && has(AKSARAS, b) || has(AKSARAS, a) && has(set(&[VF, VI]), b) || has(set(&[EB, EP, AE]), a) && b == EM
}

/// For each class, those it stays on the line of ([`together`]).
static TOGETHER: [u64; ALL] = {
    let mut of = [0; ALL];
    let mut b = 0;
    while b < ALL {
        let mut a = 0;
        while a < ALL {
            if together(a as u8, b as u8) {
                of[b] |= 1 << a;
            }
            a += 1;
        }
        b += 1;
    }
    of
};

/// A character's class, and what the table sets beside it.
fn class(c: char) -> u8 {
    let c = c as usize;
    let Some(&group) = INDEX.get(c >> (BITS + GROUP_BITS)) else {
        return match c {
            0x2_0000..=0x2_fffd | 0x3_0000..=0x3_fffd => ID | EAST_ASIAN,
            0xe_0001 | 0xe_0020..=0xe_007f | 0xe_0100..=0xe_01ef => CM,
            _ => AL,
        };
    };
    let block = (c >> BITS) & ((1 << GROUP_BITS) - 1);
    let block = GROUPS[(usize::from(group) << GROUP_BITS) + block];
    BLOCKS[(usize::from(block) << BITS) + (c & ((1 << BITS) - 1))]
}

/// A character as the rules see it.
#[derive(Clone, Copy)]
struct Seen {
    /// Its class as the first of a pair, with what the table sets beside it.
    first: u8,
    /// Its class as the second of a pair.
    second: u8,
    /// Whether it's a letter of [`WordBreaking::KeepAll`] text.
    kept: bool,
    /// Whether it's a letter [`WordBreaking::BreakAll`] parts.
    parted: bool,
}

impl Seen {
    fn new(c: char, rules: LineBreaking) -> Self {
        let mut of = class(c);
        let is = of & CLASS;
        let beside = of & EAST_ASIAN;
        let loose = rules.strictness == Strictness::Loose;
        let parted = rules.words == WordBreaking::BreakAll && has(PARTED, is);
        let free = match c {
            '\u{301c}' | '\u{30a0}' => rules.strictness != Strictness::Strict && rules.chinese_or_japanese,
            '\u{30fb}'
            | '\u{ff1a}'
            | '\u{ff1b}'
            | '\u{ff65}'
            | '\u{203c}'
            | '\u{2047}'..='\u{2049}'
            | '\u{ff01}'
            | '\u{ff1f}' => loose && rules.chinese_or_japanese,
            _ => loose && (has(set(&[CJ, IT]), is) || rules.chinese_or_japanese && of & WIDE_AFFIX != 0),
        };
        if parted || free {
            of = ID | beside;
        }
        let second = match c {
            '\u{2010}' | '\u{2013}' if loose => LOOSE_HYPHEN,
            _ if loose && is == IN => LOOSE_IN,
            _ => of & CLASS,
        };
        Self {
            first: of,
            second,
            kept: rules.words == WordBreaking::KeepAll && has(LETTERS, is),
            parted,
        }
    }

    /// What a line may do before it, if it may do anything.
    fn breaks(self) -> Break {
        if self.parted { Break::Letters } else { Break::May }
    }

    /// With nothing changed about Unicode's rules.
    fn plain(c: char) -> Self {
        let first = class(c);
        Self {
            first,
            second: first & CLASS,
            kept: false,
            parted: false,
        }
    }
}

/// How far a number has come (LB25).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Number {
    No,
    /// Its digits, and the points and slashes in it.
    In,
    /// The bracket after it.
    Closed,
}

/// The places in a text where a line may or must end, in order: each the byte the next line starts at.
#[derive(Clone)]
pub(super) struct Breaks<'t, R> {
    chars: Chars<'t>,
    end: usize,
    /// How the text at a byte breaks, if not all of it is as Unicode says.
    rules: Option<R>,
    /// The last character, and its combining marks (LB9).
    last: Seen,
    /// The class of the one before it.
    before: u8,
    /// The class of the last character that isn't a space.
    unspaced: u8,
    /// Whether the last thing was a zero width joiner.
    joiner: bool,
    /// Whether the last character that isn't a space is an opening quotation mark (LB15a).
    quote: bool,
    number: Number,
    /// Whether the last character is a flag's first regional indicator.
    half_flag: bool,
    /// Whether the last character is one of [`EASY`], or spaces after one, with nothing to remember.
    easy: bool,
    done: bool,
    /// The words of scripts that have no spaces between them, and the text before this, which their first may be part of.
    words: Words,
    before_text: &'t str,
}

impl<'t, R: Fn(usize) -> LineBreaking> Breaks<'t, R> {
    pub(super) fn new(text: &'t str, rules: Option<R>) -> Self {
        let start = Seen {
            first: START,
            second: START,
            kept: false,
            parted: false,
        };
        Self {
            chars: text.chars(),
            end: text.len(),
            rules,
            last: start,
            before: START,
            unspaced: START,
            joiner: false,
            quote: false,
            number: Number::No,
            half_flag: false,
            easy: false,
            done: text.is_empty(),
            words: Words::default(),
            before_text: "",
        }
    }

    /// The same, of text that has `before` before it.
    pub(super) fn after(self, before: &'t str) -> Self {
        Self {
            before_text: before,
            ..self
        }
    }

    /// The byte the next character is at.
    fn at(&self) -> usize {
        self.end - self.chars.as_str().len()
    }

    fn see(&self, at: usize, c: char) -> Seen {
        match &self.rules {
            None => Seen::plain(c),
            Some(rules) => Seen::new(c, rules(at)),
        }
    }

    /// The class of the `n`th character after the one being looked at, past its marks. [`START`] past the end.
    fn ahead(&self, n: usize) -> u8 {
        let mut marked = true;
        let rest = self.chars.clone();
        let at = self.at();
        let classes = rest.as_str().char_indices().map(|(i, c)| self.see(at + i, c).first);
        let mut unmarked = classes.filter(|&of| {
            let mark = has(set(&[CM, ZWJ]), of & CLASS);
            let keeps = !(mark && marked);
            if keeps {
                marked = !has(ENDS, of & CLASS);
            }
            keeps
        });
        unmarked.nth(n).unwrap_or(START)
    }

    /// Whether what's around `last` and `next` keeps them on a line where [`together`] doesn't say, with no space
    /// between them.
    fn joins(&self, next: Seen) -> bool {
        let (a, b) = (self.last.first & CLASS, next.second);
        let asian = |class: u8| class & EAST_ASIAN != 0;
        let before = self.before & CLASS;
        // LB19a: a quotation mark parts from what it's beside only with East Asian characters on both sides.
        if b == PI && !(asian(self.last.first) && asian(self.ahead(0))) {
            return true;
        }
        if a == PF && !(asian(next.first) && asian(self.before)) {
            return true;
        }
        if a == CB || b == CB {
            return false;
        }
        if has(HYPHENS, a) {
            // LB20a, LB21a
            return has(STARTS_WORD, before) && has(ALPHABETIC, b) || before == HL && b != HL;
        }
        // LB25
        if b == NU && self.number == Number::In || has(AFFIXES, b) && self.number != Number::No {
            return true;
        }
        if has(AFFIXES, a) && b == OP {
            let first = self.ahead(0) & CLASS;
            return first == NU || first == IS && self.ahead(1) & CLASS == NU;
        }
        // LB28a
        if a == VI && has(set(&[AK, DC]), b) && has(AKSARAS, before)
            || has(AKSARAS, a) && has(AKSARAS, b) && self.ahead(0) & CLASS == VF
        {
            return true;
        }
        // LB30, which in `keep-all` text goes for every letter.
        let word = ALPHABETIC | set(&[NU]);
        if b == OP && !asian(next.first) && (has(word, a) || self.last.kept)
            || a == CP && !asian(self.last.first) && (has(word, b) || next.kept)
        {
            return true;
        }
        a == RI && b == RI && self.half_flag // LB30a
    }

    /// Whether no line ends between a space and `next`.
    fn joins_spaced(&self, next: Seen) -> bool {
        let (a, b) = (self.unspaced & CLASS, next.second);
        if a == ZW {
            return false; // LB8
        }
        has(set(&[WJ, CL, CP, EX, SY]), b) // LB11, LB13
            || a == OP // LB14
            || self.quote // LB15a
            || b == PF && has(CLOSES_QUOTE, self.ahead(0) & CLASS) // LB15b
            || b == IS && self.ahead(0) & CLASS != NU // LB15c, LB15d
            || has(CLOSING, a) && has(NON_STARTERS, b) // LB16
            || a == B2 && b == B2 // LB17
    }

    /// What a line may do between the last character and `next`.
    fn between(&self, next: Seen) -> Option<Break> {
        let (a, b) = (self.last.first & CLASS, next.second);
        if has(TOGETHER[usize::from(b)], a) {
            return None;
        }
        if has(HARD, a) {
            return Some(Break::Must);
        }
        let joined = match a {
            ZW => false,
            SP => self.joins_spaced(next),
            _ => {
                // LB8a, LB15a
                self.joiner
                    || self.quote
                    || self.last.kept && next.kept
                    || (has(ASKS_FIRST, a) || has(ASKS_SECOND, b) || self.last.kept || next.kept) && self.joins(next)
            }
        };
        (!joined).then(|| next.breaks())
    }

    /// Goes on over [`EASY`] characters, spaces and marks, as far as the first place a line may end between them, which
    /// it gives, or the first character that's none of them. What the rest comes to for these, in plain text.
    fn run(&mut self) -> Option<usize> {
        let mut chars = self.chars.clone();
        let (mut before, mut last, mut unspaced) = (self.before, self.last.first, self.unspaced);
        let mut found = None;
        loop {
            let mut ahead = chars.clone();
            let Some(c) = ahead.next() else { break };
            let a = last & CLASS;
            if a == AL && c.is_ascii_alphabetic() {
                // Most of most texts, and nothing ends among them.
                let left = ahead.as_str();
                let letters = left.bytes().take_while(u8::is_ascii_alphabetic).count();
                chars = left[letters..].chars();
                before = AL;
                last = AL;
                unspaced = AL;
                continue;
            }
            let next = class(c);
            let b = next & CLASS;
            if b == CM && a != SP {
                chars = ahead;
                continue;
            }
            if !has(const { EASY | set(&[SP]) }, b) || b == AL && is_letter(c) {
                break;
            }
            let at = self.end - chars.as_str().len();
            chars = ahead;
            before = last;
            last = next;
            if b != SP {
                unspaced = next;
            }
            if !has(TOGETHER[usize::from(b)], a) {
                found = Some(at);
                break;
            }
        }
        self.chars = chars;
        self.before = before;
        self.unspaced = unspaced;
        self.last = Seen {
            first: last,
            second: last & CLASS,
            kept: false,
            parted: false,
        };
        found
    }

    /// Makes `next` the last character.
    fn follow(&mut self, next: Seen) {
        let of = next.first & CLASS;
        let last = self.last.first & CLASS;
        self.number = match of {
            NU => Number::In,
            SY | IS if self.number == Number::In => Number::In,
            CL | CP if self.number == Number::In => Number::Closed,
            _ => Number::No,
        };
        self.half_flag = of == RI && !(last == RI && self.half_flag);
        if of != SP {
            self.quote = of == PI && has(OPENS_QUOTE, last);
            self.unspaced = next.first;
        }
        self.easy = has(EASY, self.unspaced & CLASS) && !self.quote && !self.joiner;
        self.before = self.last.first;
        self.last = next;
    }
}

impl<R: Fn(usize) -> LineBreaking> Iterator for Breaks<'_, R> {
    type Item = (usize, Break);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.easy
                && self.rules.is_none()
                && let Some(at) = self.run()
            {
                return Some((at, Break::May));
            }
            let at = self.at();
            let rest = self.chars.as_str();
            let Some(c) = self.chars.next() else { break };
            let mut next = self.see(at, c);
            let of = next.first & CLASS;
            if has(const { set(&[CM, ZWJ]) }, of) {
                if !has(NO_MARKS, self.last.first & CLASS) {
                    self.joiner = of == ZWJ;
                    self.easy &= !self.joiner;
                    continue;
                }
                // LB10
                next.first = AL;
                next.second = AL;
            }
            // Between words of a script without spaces. Text of `break-all` parts in them too.
            let word = of == AL && is_letter(c) && self.words.start(at, rest, self.before_text);
            let found = if word && at > 0 {
                Some(Break::May)
            } else {
                self.between(next)
            };
            self.joiner = of == ZWJ;
            self.follow(next);
            if let Some(found) = found {
                return Some((at, found));
            }
        }
        // LB3
        (!std::mem::replace(&mut self.done, true)).then_some((self.end, Break::Must))
    }
}
