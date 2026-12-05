//! Shaping printable ASCII without the shaper, when the font would only kern it.
//!
//! An OpenType lookup only does something at a glyph its (first) coverage table lists: a
//! substitution at the glyph it replaces, a pair adjustment at the first glyph of the pair, a
//! contextual lookup at the first glyph of its input sequence, a mark attachment at the mark.
//! A substitution that needs a sequence (a ligature, a contextual rule) only does something
//! where the sequence is there. So text whose glyphs no lookup the shaper applies covers, or
//! covers only with sequences that can't be made of printable ASCII, keeps the glyphs the
//! character map gives it, through every substitution.
//!
//! Positioning that keeps them simple is pair kerning that adjusts the first glyph of a pair
//! only, with no glyph of the text skipped as a mark: then each glyph's advance is its own plus
//! what the pair it starts adds, in every kerning lookup, the same in any text as in the pair
//! alone. [`Ascii`] measures a pair the first time it meets it, by shaping it, and remembers.
//! Numbers, labels and other short ASCII text in a typical UI font are that, and skip the
//! shaper's buffer and plan entirely.
//!
//! Which lookups apply depends on the features: every feature the font has is counted as
//! applied, but those the shaper leaves off unless asked (stylistic sets, figure styles, small
//! caps and so on, [`OFF_BY_DEFAULT`]) when the shaper's features don't ask for them. Fonts
//! with tables the shaper uses besides GSUB and GPOS (AAT, legacy `kern`, `trak`) aren't
//! analyzed: their text always goes through the shaper.

use harfrust::{Feature, Script, ShaperFont, Tag};
use read_fonts::tables::gpos::{PairPos, PositionSubtables, SinglePos};
use read_fonts::tables::gsub::{LigatureSubstFormat1, SingleSubst, SubstitutionSubtables};
use read_fonts::tables::layout::{
    ChainedSequenceContext, ClassDef, CoverageTable, FeatureList, FeatureVariations, SequenceContext,
};
use read_fonts::types::{BigEndian, GlyphId, GlyphId16};
use read_fonts::{FontData, ReadError, TableProvider};

use crate::shaping::ShapingFont;

/// The first and last printable ASCII characters.
const FIRST: u8 = b' ';
const LAST: u8 = b'~';
const COUNT: usize = (LAST - FIRST + 1) as usize;

/// Features the shaper applies only when asked, for left to right horizontal text in a script
/// without a complex shaper (Latin, or common characters). Everything else a font has counts
/// as applied.
const OFF_BY_DEFAULT: &[&[u8; 4]] = &[
    b"aalt", b"afrc", b"c2pc", b"c2sc", b"case", b"cpsp", b"cswh", b"dlig", b"dnom", b"expt", b"falt", b"frac",
    b"fwid", b"halt", b"hist", b"hkna", b"hlig", b"hojo", b"hwid", b"ital", b"jalt", b"jp04", b"jp78", b"jp83",
    b"jp90", b"lnum", b"mgrk", b"nalt", b"nlck", b"numr", b"onum", b"ordn", b"ornm", b"palt", b"pcap", b"pkna",
    b"pnum", b"pwid", b"qwid", b"rtla", b"rtlm", b"ruby", b"salt", b"sinf", b"smcp", b"smpl", b"subs", b"sups",
    b"swsh", b"titl", b"tnam", b"tnum", b"trad", b"twid", b"unic", b"valt", b"vert", b"vhal", b"vkna", b"vkrn",
    b"vpal", b"vrt2", b"vrtr", b"zero",
];

/// Whether the shaper leaves feature `tag` off, given the features it was asked for.
fn off(tag: Tag, features: &[Feature]) -> bool {
    let b = tag.to_be_bytes();
    let numbered = |p: &[u8; 2]| b[..2] == *p && b[2].is_ascii_digit() && b[3].is_ascii_digit();
    let default_off = OFF_BY_DEFAULT.contains(&&b) || numbered(b"ss") || numbered(b"cv");
    // Asked for anywhere, with any value but 0, it counts as applied everywhere.
    default_off && !features.iter().any(|f| f.tag == tag && f.value != 0)
}

/// A glyph that must go through the shaper.
const SHAPED: u32 = u32::MAX;
/// A pair not measured yet.
const UNKNOWN: i32 = i32::MIN;
/// A pair that didn't shape as two kerned glyphs.
const NOT_KERNING: i32 = i32::MIN + 1;

/// The scripts a piece of ASCII can be shaped in, each with its own kerning: the font's
/// lookups for Latin, for common characters, and for no script (text with no letters, whose
/// script the shaper leaves unset).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AsciiScript {
    Latin,
    Common,
    Unset,
}

impl AsciiScript {
    /// The script `text`, all printable ASCII, is shaped in when asked for `script`; `None`
    /// for a script with a shaper of its own.
    pub(crate) fn of(script: Option<Script>, text: &[u8]) -> Option<AsciiScript> {
        match script {
            Some(Script::LATIN) => Some(AsciiScript::Latin),
            Some(Script::COMMON) => Some(AsciiScript::Common),
            // The shaper takes the script of the first letter.
            None if text.iter().any(u8::is_ascii_alphabetic) => Some(AsciiScript::Latin),
            None => Some(AsciiScript::Unset),
            Some(_) => None,
        }
    }

    /// The script to shape a pair of this text in, alone, so it shapes as it does in the text.
    pub(crate) fn script(self) -> Option<Script> {
        match self {
            AsciiScript::Latin => Some(Script::LATIN),
            AsciiScript::Common => Some(Script::COMMON),
            AsciiScript::Unset => None,
        }
    }
}

/// How each printable ASCII character shapes in a font when nothing but kerning changes it.
pub(crate) struct Ascii {
    /// Its glyph, or [`SHAPED`] when a lookup may change it, the font lacks it, or the font
    /// isn't analyzed.
    glyphs: [u32; COUNT],
    /// Its advance, in font units.
    advances: [i32; COUNT],
    /// Whether a kerning lookup covers it, so the pairs it starts are measured.
    kerned: [bool; COUNT],
    /// What each pair adds to its first glyph's advance, by [`AsciiScript`], as measured:
    /// `COUNT * COUNT` each once one is measured.
    pairs: [Vec<i32>; 3],
}

impl Ascii {
    /// The analysis of `font` for a shaper with `features`.
    pub(crate) fn new(font: &ShapingFont, features: &[Feature]) -> Ascii {
        let mut ascii = Ascii {
            glyphs: [SHAPED; COUNT],
            advances: [0; COUNT],
            kerned: [false; COUNT],
            pairs: Default::default(),
        };
        let shaper_font = ShaperFont::new(font.instance());
        for (i, c) in (FIRST..=LAST).enumerate() {
            if let Some(g) = shaper_font.nominal_glyph(u32::from(c)) {
                ascii.glyphs[i] = g.to_u32();
                ascii.advances[i] = shaper_font.glyph_h_advance(g);
            }
        }
        if Analysis::new(&ascii.glyphs).run(&mut ascii, font, features).is_err() {
            ascii.glyphs = [SHAPED; COUNT];
        }
        ascii
    }

    /// Index of character `c`, if it's printable ASCII that shapes simply.
    fn simple(&self, c: u8) -> Option<usize> {
        let i = usize::from(c.checked_sub(FIRST)?);
        (c <= LAST && self.glyphs[i] != SHAPED).then_some(i)
    }

    /// Whether every character of `text` shapes simply, and the first pair in it not measured
    /// yet in `script`, as characters; `Err` when one doesn't shape simply.
    pub(crate) fn unmeasured(&self, text: &[u8], script: AsciiScript) -> Result<Option<[u8; 2]>, ()> {
        let pairs = &self.pairs[script as usize];
        for (k, &c) in text.iter().enumerate() {
            let i = self.simple(c).ok_or(())?;
            if let Some(&next) = text.get(k + 1)
                && self.kerned[i]
            {
                let j = self.simple(next).ok_or(())?;
                match pairs.get(i * COUNT + j).copied().unwrap_or(UNKNOWN) {
                    UNKNOWN => return Ok(Some([c, next])),
                    NOT_KERNING => return Err(()),
                    _ => {}
                }
            }
        }
        Ok(None)
    }

    /// Records how the pair `pair` shaped alone in `script`: `glyphs` as (glyph, x and y
    /// offsets, x and y advances) in font units.
    pub(crate) fn measured(&mut self, pair: [u8; 2], script: AsciiScript, glyphs: &[(u32, [i32; 4])]) {
        let (Some(i), Some(j)) = (self.simple(pair[0]), self.simple(pair[1])) else {
            return;
        };
        let kern = match glyphs {
            [(a, [0, 0, xa, 0]), (b, [0, 0, xb, 0])]
                if *a == self.glyphs[i] && *b == self.glyphs[j] && *xb == self.advances[j] =>
            {
                xa - self.advances[i]
            }
            _ => NOT_KERNING,
        };
        let pairs = &mut self.pairs[script as usize];
        if pairs.is_empty() {
            pairs.resize(COUNT * COUNT, UNKNOWN);
        }
        pairs[i * COUNT + j] = kern;
    }

    /// Records every pair of `text[range]` (each character shaping simply) from `glyphs`, how
    /// the whole of it shaped from pen position `pen` (em, font units scaled by `scale`): when
    /// each character came out as its own glyph, in order, with no offsets, and only the
    /// advances of the characters a kerning lookup covers changed (and not the last one's),
    /// each pair adds to its first glyph what it does alone. Records nothing and returns false
    /// when it didn't shape so.
    pub(crate) fn learned(
        &mut self,
        text: &str,
        range: std::ops::Range<usize>,
        script: AsciiScript,
        glyphs: &[crate::shaping::ShapedGlyph],
        scale: f32,
        mut pen: f32,
    ) -> bool {
        let bytes = &text.as_bytes()[range.clone()];
        if glyphs.len() != bytes.len() {
            return false;
        }
        for (k, (&c, g)) in bytes.iter().zip(glyphs).enumerate() {
            let Some(i) = self.simple(c) else { return false };
            let kern = (g.advance / scale).round() as i32 - self.advances[i];
            let plain = g.glyph == self.glyphs[i] && g.cluster == (range.start + k) as u32 && g.x == pen && g.y == 0.0;
            if !plain || (kern != 0 && (!self.kerned[i] || k + 1 == bytes.len())) {
                return false;
            }
            pen += g.advance;
        }
        let pairs = &mut self.pairs[script as usize];
        if pairs.is_empty() {
            pairs.resize(COUNT * COUNT, UNKNOWN);
        }
        for (k, w) in bytes.windows(2).enumerate() {
            let i = usize::from(w[0] - FIRST);
            if self.kerned[i] {
                let j = usize::from(w[1] - FIRST);
                pairs[i * COUNT + j] = (glyphs[k].advance / scale).round() as i32 - self.advances[i];
            }
        }
        true
    }

    /// Appends the glyphs of `text[range]`, all measured (see [`Ascii::unmeasured`]), to `out`
    /// from pen position `pen` (em), scaling font units by `scale`, and returns the pen position
    /// after them.
    pub(crate) fn shape(
        &self,
        text: &str,
        range: std::ops::Range<usize>,
        script: AsciiScript,
        scale: f32,
        mut pen: f32,
        out: &mut Vec<crate::shaping::ShapedGlyph>,
    ) -> f32 {
        let bytes = &text.as_bytes()[range.clone()];
        let pairs = &self.pairs[script as usize];
        out.reserve(bytes.len());
        for (k, &c) in bytes.iter().enumerate() {
            let i = usize::from(c - FIRST);
            let mut advance = self.advances[i];
            if self.kerned[i]
                && let Some(&next) = bytes.get(k + 1)
            {
                advance += pairs[i * COUNT + usize::from(next - FIRST)];
            }
            let advance = advance as f32 * scale;
            out.push(crate::shaping::ShapedGlyph {
                glyph: self.glyphs[i],
                cluster: (range.start + k) as u32,
                x: pen,
                y: 0.0,
                advance,
            });
            pen += advance;
        }
        pen
    }
}

/// Working state of [`Ascii::new`]: the glyphs printable ASCII maps to, which may appear in
/// a sequence a lookup needs.
struct Analysis {
    alphabet: Vec<u32>,
}

impl Analysis {
    fn new(glyphs: &[u32; COUNT]) -> Analysis {
        let mut alphabet: Vec<u32> = glyphs.iter().copied().filter(|&g| g != SHAPED).collect();
        alphabet.sort_unstable();
        alphabet.dedup();
        Analysis { alphabet }
    }

    fn has(&self, g: BigEndian<GlyphId16>) -> bool {
        self.alphabet.binary_search(&g.get().to_u32()).is_ok()
    }

    /// The classes of `class_def` the alphabet's glyphs are in.
    fn classes(&self, class_def: &ClassDef<'_>) -> Vec<u16> {
        let mut classes: Vec<u16> = self.alphabet.iter().map(|&g| class_def.get(GlyphId::new(g))).collect();
        classes.sort_unstable();
        classes.dedup();
        classes
    }

    /// Marks in `ascii` the glyphs that must go through the shaper. An error means the font
    /// has tables the shaper uses besides GSUB and GPOS, or ones that don't parse.
    fn run(&self, ascii: &mut Ascii, font: &ShapingFont, features: &[Feature]) -> Result<(), ReadError> {
        let tables = font.instance().tables();
        let missing = |r: Result<(), ReadError>| matches!(r, Err(ReadError::TableIsMissing(_)));
        let others = [
            tables.morx().map(drop),
            tables.mort().map(drop),
            tables.kerx().map(drop),
            tables.kern().map(drop),
            tables.trak().map(drop),
        ];
        if !others.into_iter().all(missing) {
            return Err(ReadError::ValidationError);
        }
        // A glyph a lookup could skip (a mark, a ligature or a component) breaks the pairs.
        match tables.gdef() {
            Ok(gdef) => {
                if let Some(classes) = gdef.glyph_class_def() {
                    let classes = classes?;
                    for g in &mut ascii.glyphs {
                        if *g != SHAPED && classes.get(GlyphId::new(*g)) > 1 {
                            *g = SHAPED;
                        }
                    }
                }
            }
            Err(ReadError::TableIsMissing(_)) => {}
            Err(e) => return Err(e),
        }
        match tables.gsub() {
            Ok(gsub) => {
                let lookups = gsub.lookup_list()?;
                for i in applied(&gsub.feature_list()?, gsub.feature_variations(), features)? {
                    self.gsub(ascii, lookups.lookups().get(i)?.subtables()?)?;
                }
            }
            Err(ReadError::TableIsMissing(_)) => {}
            Err(e) => return Err(e),
        }
        match tables.gpos() {
            Ok(gpos) => {
                let lookups = gpos.lookup_list()?;
                for i in applied(&gpos.feature_list()?, gpos.feature_variations(), features)? {
                    let lookup = lookups.lookups().get(i)?;
                    // Skipping base glyphs, a pair isn't two neighbors.
                    let skips_bases = lookup.lookup_flag().to_bits() & 0x2 != 0;
                    self.gpos(ascii, lookup.subtables()?, skips_bases)?;
                }
            }
            Err(ReadError::TableIsMissing(_)) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// Marks as shaped the glyphs `coverage` lists at whose coverage index `may` says the
    /// lookup may apply, with printable ASCII around.
    fn mark(
        ascii: &mut Ascii,
        coverage: Result<CoverageTable<'_>, ReadError>,
        mut may: impl FnMut(u16, GlyphId) -> Result<bool, ReadError>,
    ) -> Result<(), ReadError> {
        let coverage = coverage?;
        for g in &mut ascii.glyphs {
            if *g == SHAPED {
                continue;
            }
            if let Some(index) = coverage.get(GlyphId::new(*g))
                && may(index, GlyphId::new(*g))?
            {
                *g = SHAPED;
            }
        }
        Ok(())
    }

    /// Marks the glyphs `coverage` lists as shaped.
    fn mark_all(ascii: &mut Ascii, coverage: Result<CoverageTable<'_>, ReadError>) -> Result<(), ReadError> {
        Self::mark(ascii, coverage, |_, _| Ok(true))
    }

    fn ligatures(&self, ascii: &mut Ascii, t: &LigatureSubstFormat1<'_>) -> Result<(), ReadError> {
        let sets = t.ligature_sets();
        Self::mark(ascii, t.coverage(), |index, _| {
            for lig in sets.get(usize::from(index))?.ligatures().iter() {
                if lig?.component_glyph_ids().iter().all(|&g| self.has(g)) {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    /// A contextual lookup's rules may match where their input sequence can be made of the
    /// alphabet (what's before and after is counted as matching).
    fn context(&self, ascii: &mut Ascii, c: SequenceContext<'_>) -> Result<(), ReadError> {
        match c {
            SequenceContext::Format1(t) => {
                let sets = t.seq_rule_sets();
                Self::mark(ascii, t.coverage(), |index, _| {
                    let Some(set) = sets.get(usize::from(index)) else {
                        return Ok(false);
                    };
                    for rule in set?.seq_rules().iter() {
                        if rule?.input_sequence().iter().all(|&g| self.has(g)) {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                })
            }
            SequenceContext::Format2(t) => {
                let class_def = t.class_def()?;
                let present = self.classes(&class_def);
                let sets = t.class_seq_rule_sets();
                Self::mark(ascii, t.coverage(), |_, g| {
                    let Some(set) = sets.get(usize::from(class_def.get(g))) else {
                        return Ok(false);
                    };
                    for rule in set?.class_seq_rules().iter() {
                        if rule?.input_sequence().iter().all(|c| present.contains(&c.get())) {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                })
            }
            SequenceContext::Format3(t) => {
                let mut coverages = t.coverages().iter();
                let Some(first) = coverages.next() else {
                    return Ok(());
                };
                if self.all_meet(coverages)? {
                    Self::mark_all(ascii, first)?;
                }
                Ok(())
            }
        }
    }

    fn chain(&self, ascii: &mut Ascii, c: ChainedSequenceContext<'_>) -> Result<(), ReadError> {
        match c {
            ChainedSequenceContext::Format1(t) => {
                let sets = t.chained_seq_rule_sets();
                Self::mark(ascii, t.coverage(), |index, _| {
                    let Some(set) = sets.get(usize::from(index)) else {
                        return Ok(false);
                    };
                    for rule in set?.chained_seq_rules().iter() {
                        if rule?.input_sequence().iter().all(|&g| self.has(g)) {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                })
            }
            ChainedSequenceContext::Format2(t) => {
                let class_def = t.input_class_def()?;
                let present = self.classes(&class_def);
                let sets = t.chained_class_seq_rule_sets();
                Self::mark(ascii, t.coverage(), |_, g| {
                    let Some(set) = sets.get(usize::from(class_def.get(g))) else {
                        return Ok(false);
                    };
                    for rule in set?.chained_class_seq_rules().iter() {
                        if rule?.input_sequence().iter().all(|c| present.contains(&c.get())) {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                })
            }
            ChainedSequenceContext::Format3(t) => {
                let mut coverages = t.input_coverages().iter();
                let Some(first) = coverages.next() else {
                    return Ok(());
                };
                if self.all_meet(coverages)? {
                    Self::mark_all(ascii, first)?;
                }
                Ok(())
            }
        }
    }

    /// Whether every one of `coverages` lists a glyph of the alphabet.
    fn all_meet<'a>(
        &self,
        coverages: impl Iterator<Item = Result<CoverageTable<'a>, ReadError>>,
    ) -> Result<bool, ReadError> {
        for c in coverages {
            let c = c?;
            if !self.alphabet.iter().any(|&g| c.get(GlyphId::new(g)).is_some()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn gsub(&self, ascii: &mut Ascii, subtables: SubstitutionSubtables<'_>) -> Result<(), ReadError> {
        match subtables {
            SubstitutionSubtables::Single(s) => s.iter().try_for_each(|t| match t? {
                SingleSubst::Format1(t) => Self::mark_all(ascii, t.coverage()),
                SingleSubst::Format2(t) => Self::mark_all(ascii, t.coverage()),
            }),
            SubstitutionSubtables::Multiple(s) => s.iter().try_for_each(|t| Self::mark_all(ascii, t?.coverage())),
            SubstitutionSubtables::Alternate(s) => s.iter().try_for_each(|t| Self::mark_all(ascii, t?.coverage())),
            SubstitutionSubtables::Ligature(s) => s.iter().try_for_each(|t| self.ligatures(ascii, &t?)),
            SubstitutionSubtables::Contextual(s) => s.iter().try_for_each(|t| self.context(ascii, t?)),
            SubstitutionSubtables::ChainContextual(s) => s.iter().try_for_each(|t| self.chain(ascii, t?)),
            SubstitutionSubtables::Reverse(s) => s.iter().try_for_each(|t| Self::mark_all(ascii, t?.coverage())),
            SubstitutionSubtables::EmptyExtension => Ok(()),
        }
    }

    fn gpos(&self, ascii: &mut Ascii, subtables: PositionSubtables<'_>, skips_bases: bool) -> Result<(), ReadError> {
        match subtables {
            PositionSubtables::Single(s) => s.iter().try_for_each(|t| match t? {
                SinglePos::Format1(t) => Self::mark_all(ascii, t.coverage()),
                SinglePos::Format2(t) => Self::mark_all(ascii, t.coverage()),
            }),
            PositionSubtables::Pair(s) => s.iter().try_for_each(|t| {
                let (coverage, second) = match t? {
                    PairPos::Format1(t) => (t.coverage(), t.value_format2()),
                    PairPos::Format2(t) => (t.coverage(), t.value_format2()),
                };
                // Adjusting the second glyph too, the shaper skips it as the first of the next
                // pair: pairs then depend on what's before them.
                if !second.is_empty() || skips_bases {
                    return Self::mark_all(ascii, coverage);
                }
                let coverage = coverage?;
                for (i, g) in ascii.glyphs.iter().enumerate() {
                    if *g != SHAPED && coverage.get(GlyphId::new(*g)).is_some() {
                        ascii.kerned[i] = true;
                    }
                }
                Ok(())
            }),
            PositionSubtables::Cursive(s) => s.iter().try_for_each(|t| Self::mark_all(ascii, t?.coverage())),
            PositionSubtables::MarkToBase(s) => s.iter().try_for_each(|t| Self::mark_all(ascii, t?.mark_coverage())),
            PositionSubtables::MarkToLig(s) => s.iter().try_for_each(|t| Self::mark_all(ascii, t?.mark_coverage())),
            PositionSubtables::MarkToMark(s) => s.iter().try_for_each(|t| Self::mark_all(ascii, t?.mark1_coverage())),
            PositionSubtables::Contextual(s) => s.iter().try_for_each(|t| self.context(ascii, t?)),
            PositionSubtables::ChainContextual(s) => s.iter().try_for_each(|t| self.chain(ascii, t?)),
            PositionSubtables::EmptyExtension => Ok(()),
        }
    }
}

/// The indices of the lookups the features the shaper applies use, in any script and
/// language, and in any of the font's feature variations.
fn applied<'a>(
    list: &FeatureList<'a>,
    variations: Option<Result<FeatureVariations<'a>, ReadError>>,
    features: &[Feature],
) -> Result<Vec<usize>, ReadError> {
    let mut used = Vec::new();
    let records = list.feature_records();
    let data: FontData<'a> = list.offset_data();
    for r in records {
        if off(r.feature_tag(), features) {
            continue;
        }
        let f = r.feature(data)?;
        used.extend(f.lookup_list_indices().iter().map(|i| usize::from(i.get())));
    }
    if let Some(variations) = variations {
        let variations = variations?;
        let vdata = variations.offset_data();
        for v in variations.feature_variation_records() {
            let Some(subst) = v.feature_table_substitution(vdata) else {
                continue;
            };
            let subst = subst?;
            let sdata = subst.offset_data();
            for s in subst.substitutions() {
                let tag = records
                    .get(usize::from(s.feature_index()))
                    .map(read_fonts::tables::layout::FeatureRecord::feature_tag)
                    .ok_or(ReadError::OutOfBounds)?;
                if off(tag, features) {
                    continue;
                }
                let f = s.alternate_feature(sdata)?;
                used.extend(f.lookup_list_indices().iter().map(|i| usize::from(i.get())));
            }
        }
    }
    used.sort_unstable();
    used.dedup();
    Ok(used)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::shaping::Shaper;

    fn font(id: u32, file: &str) -> ShapingFont {
        let path = format!("{}/../../examples/web-demo/assets/{file}", env!("CARGO_MANIFEST_DIR"));
        ShapingFont::new(id, Arc::new(std::fs::read(path).unwrap()), 0).unwrap()
    }

    /// The shortcut shapes exactly as HarfRust does: every pair of printable characters, and
    /// every triple of digits, punctuation and a few letters, in fonts with kerning, ligatures
    /// and contextual alternates, a variable instance, in each script, and with features
    /// turned on and off. And it applies to many of them.
    #[test]
    fn ascii_shapes_as_harfrust_does() {
        let fonts = [
            font(0, "Inter-Regular.otf"),
            font(1, "InterVariable-Latin.ttf"),
            font(2, "InterVariable-Latin.ttf").with_variations(3, &[("wght", 800.0)]),
        ];
        let printable: Vec<char> = (FIRST..=LAST).map(char::from).collect();
        let few: Vec<char> = "0123456789.,:-+%$/ ()AVTfilx".chars().collect();
        let mut texts = Vec::new();
        for &a in &printable {
            for &b in &printable {
                texts.push(format!("{a}{b}"));
            }
        }
        for &a in &few {
            for &b in &few {
                for &c in &few {
                    texts.push(format!("{a}{b}{c}"));
                }
            }
        }
        texts.extend(
            [
                "12.34",
                "-0.5%",
                "$1,234.56",
                "Total: 99",
                "office AVATAR",
                "1/2",
                "Ta->b",
                "x",
                "",
            ]
            .map(String::from),
        );
        let feature_sets: [&[&str]; 4] = [&[], &["-kern", "-calt"], &["tnum"], &["ss01", "zero"]];
        let (mut fast, mut all) = (0, 0);
        for features in feature_sets {
            let mut shaper = Shaper::new();
            shaper.features = features.iter().map(|f| f.parse().unwrap()).collect();
            for f in &fonts {
                for script in [None, Some(Script::LATIN), Some(Script::COMMON)] {
                    for t in &texts {
                        let n = t.len();
                        let (mut got, mut want) = (Vec::new(), Vec::new());
                        let end = shaper.shape_piece(f, t, 0..n, 0..n, false, script, 0.5, &mut got);
                        let want_end = shaper.shape_harfrust(f, t, 0..n, 0..n, false, script, 0.5, &mut want);
                        assert_eq!(
                            (got, end),
                            (want, want_end),
                            "{t:?}, font {}, {script:?}, {features:?}",
                            f.id
                        );
                        let s = AsciiScript::of(script, t.as_bytes()).unwrap();
                        all += 1;
                        if shaper.ascii(f).unmeasured(t.as_bytes(), s) == Ok(None) {
                            fast += 1;
                        }
                    }
                }
            }
        }
        // In Inter, letters (but i and j), digits and most punctuation take the shortcut.
        assert!(fast * 3 > all, "the shortcut applied to {fast} of {all}");
    }

    /// The pairs learned from how whole texts shape are the pairs as they shape alone, in the
    /// texts' script.
    #[test]
    fn pairs_learned_from_texts_are_the_pairs_alone() {
        let fonts = [
            font(0, "Inter-Regular.otf"),
            font(1, "InterVariable-Latin.ttf").with_variations(2, &[("wght", 800.0)]),
        ];
        let texts = [
            "AVATAR Toyota WAVE Yo, To. Te Tr",
            "Total: $1,234.56 (12.5%) -> 99 / 100",
            "L12 Open Card 1499 AV To Ty Yo Wa LT",
        ];
        for features in [&[][..], &["tnum"][..]] {
            let features: Vec<Feature> = features.iter().map(|f| f.parse().unwrap()).collect();
            for f in &fonts {
                for script in [None, Some(Script::LATIN)] {
                    let mut shaper = Shaper::new();
                    shaper.features.clone_from(&features);
                    let mut learned = 0;
                    for t in texts {
                        let n = t.len();
                        shaper.shape_piece(f, t, 0..n, 0..n, false, script, 0.0, &mut Vec::new());
                        let s = AsciiScript::of(script, t.as_bytes()).unwrap();
                        let mut alone = Ascii::new(f, &features);
                        for w in t.as_bytes().windows(2) {
                            let glyphs = shaper.shape_pair(f, [w[0], w[1]], s.script());
                            alone.measured([w[0], w[1]], s, &glyphs);
                        }
                        let k = |w: &[u8]| usize::from(w[0] - FIRST) * COUNT + usize::from(w[1] - FIRST);
                        let whole = &shaper.ascii(f).pairs[s as usize];
                        for w in t.as_bytes().windows(2).filter(|w| whole[k(w)] != UNKNOWN) {
                            let pair = std::str::from_utf8(w).unwrap();
                            assert_eq!(
                                whole[k(w)],
                                alone.pairs[s as usize][k(w)],
                                "{pair:?} in {t:?}, font {}",
                                f.id
                            );
                            learned += 1;
                        }
                    }
                    assert!(learned > 5, "{learned} pairs learned, font {}, {script:?}", f.id);
                }
            }
        }
    }

    /// The glyphs remembered for ASCII are the character map's, in a variable instance too.
    #[test]
    fn ascii_glyphs_are_the_charmaps() {
        let fonts = [
            font(0, "Inter-Regular.otf"),
            font(1, "InterVariable-Latin.ttf").with_variations(2, &[("wght", 800.0)]),
        ];
        for f in &fonts {
            let charmap = f.instance().charmap();
            for c in (0..160).filter_map(char::from_u32) {
                let glyph = charmap.map_unicode(c).map(GlyphId::to_u32);
                assert_eq!(f.glyph(c), glyph, "{c:?}");
                assert_eq!(f.has_glyph(c), glyph.is_some(), "{c:?}");
            }
        }
    }
}
