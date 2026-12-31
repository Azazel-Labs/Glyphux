//! OpenType text shaping with [HarfRust](https://github.com/harfbuzz/harfrust) (HarfBuzz's
//! Rust port) and the Unicode bidirectional algorithm ([`unicode_bidi`]).
//!
//! A line is split into bidi runs in visual order, each run into script runs, and each piece
//! is shaped with its own direction and script (with the surrounding text as context, so
//! Arabic joins across pieces). The result is positioned glyph ids in em units, which
//! [`crate::text::layout_shaped`] turns into quads from the glyph atlas. Glyph outlines come
//! from the same font file through glyphux's font loader, so glyph ids always agree.

use glyphux::Shape;
use glyphux::io::font::{Font as OutlineFont, FontMetrics, FontScaling};
use harfrust::{Buffer, BufferFlags, Direction, Feature, ShapeOptions, ShapePlan, ShapePlanKey, ShaperFont};
use unicode_bidi::BidiInfo;

use read_fonts::tables::layout::{ScriptList, ScriptRecord};
use read_fonts::{ReadError, TableProvider};

use crate::ascii::AsciiScript;
use crate::features::{Ranged, global};
use crate::font_data::{FontData, WeakFontData};

pub use harfrust;

/// A font prepared for shaping (and for loading the outlines of the glyphs it shapes to).
pub struct ShapingFont {
    /// Id used in the atlas' [`crate::GlyphKey`]s and to find [`Shaper`]'s cached plans;
    /// unique per font *and* variation instance *and* scale.
    pub id: u32,
    data: FontData,
    index: u32,
    variations: Vec<([u8; 4], f32)>,
    instance: harfrust::Font,
    units_per_em: f32,
    /// See [`Self::scaled`].
    scale: f32,
    metrics: FontMetrics,
    /// The glyph each ASCII character maps to, [`NO_GLYPH`] for none: looked up for every
    /// character of most text, to choose its font.
    ascii: Box<[u32; 128]>,
    /// Whether it may shape text by its language ([`by_language`]).
    by_language: bool,
}

/// Whether `font` may shape text by its language: it has shapes or kerning for one, or Apple's tables, which may say
/// so in ways of their own.
fn by_language(font: &harfrust::Font) -> bool {
    let tables = font.tables();
    let any = |scripts: Result<ScriptList<'_>, ReadError>| match scripts {
        Ok(list) => {
            let data = list.offset_data();
            let has = |r: &ScriptRecord| r.script(data).map_or(true, |s| s.lang_sys_count() > 0);
            list.script_records().iter().any(has)
        }
        Err(ReadError::TableIsMissing(_)) => false,
        Err(_) => true,
    };
    any(tables.gsub().and_then(|t| t.script_list()))
        || any(tables.gpos().and_then(|t| t.script_list()))
        || tables.morx().is_ok()
        || tables.mort().is_ok()
}

/// In [`ShapingFont`]'s ASCII glyphs, a character the font doesn't map.
const NO_GLYPH: u32 = u32::MAX;

impl ShapingFont {
    /// Parses a font (index `index` of a collection). `None` if it is not a font. A font that's part of the program
    /// (`&'static [u8]`) is read where it is; any other is an `Arc<Vec<u8>>`.
    pub fn new(id: u32, data: impl Into<FontData>, index: u32) -> Option<Self> {
        Self::read(id, data.into(), index)
    }

    fn read(id: u32, data: FontData, index: u32) -> Option<Self> {
        let metrics = OutlineFont::from_bytes(&data, index, FontScaling::EmNormalized)
            .ok()?
            .metrics();
        let instance = harfrust::Font::new(harfrust::font::Blob::from(data.blob()), index)?;
        let units_per_em = instance.units_per_em().max(1) as f32;
        // Variations don't change the character map, so this holds for every instance.
        let charmap = instance.charmap();
        let ascii = Box::new(std::array::from_fn(|c| {
            char::from_u32(c as u32)
                .and_then(|c| charmap.map_unicode(c))
                .map_or(NO_GLYPH, harfrust::GlyphId::to_u32)
        }));
        let by_language = by_language(&instance);
        Some(ShapingFont {
            id,
            data,
            index,
            variations: Vec::new(),
            instance,
            units_per_em,
            scale: 1.0,
            metrics,
            ascii,
            by_language,
        })
    }

    /// The same font at a point of its design space (variable fonts), e.g.
    /// `[("wght", 700.0)]`. Give the instance its own `id`: its glyphs differ.
    pub fn with_variations(mut self, id: u32, variations: &[(&str, f32)]) -> Self {
        self.id = id;
        self.variations = variations
            .iter()
            .filter_map(|&(t, v)| Some((<[u8; 4]>::try_from(t.as_bytes()).ok()?, v)))
            .collect();
        self.instance = self
            .instance
            .instance_builder()
            .variations(variations.iter().map(|&(t, v)| (t, v)))
            .build();
        if let Some(f) = self.outlines() {
            self.metrics = f.metrics();
        }
        self
    }

    /// The same font drawn `by` times as big at every size, as CSS's `size-adjust` has it: its
    /// outlines, color artwork, advances and metrics. Give it its own `id`: its glyphs differ.
    #[must_use]
    pub fn scaled(mut self, id: u32, by: f32) -> Self {
        self.id = id;
        self.scale *= by;
        self.units_per_em /= by;
        if let Some(f) = self.outlines() {
            self.metrics = f.metrics();
        }
        self
    }

    /// The same font with `metrics` (in em) for its own, as CSS's `ascent-override` and its
    /// like have it: lines are as tall as they say. Its glyphs stay the same, so its `id` can.
    /// Do this last: [`Self::with_variations`] and [`Self::scaled`] read the file's again.
    #[must_use]
    pub fn with_metrics(mut self, metrics: FontMetrics) -> Self {
        self.metrics = metrics;
        self
    }

    /// The outline loader: parses the font's tables again (a few microseconds), which is
    /// fine for loading the outline of a glyph new to the atlas, not for per-character work.
    fn outlines(&self) -> Option<OutlineFont<'_>> {
        let mut f = OutlineFont::from_bytes(&self.data, self.index, FontScaling::EmNormalized).ok()?;
        for (tag, v) in &self.variations {
            f.set_variation(std::str::from_utf8(tag).ok()?, *v);
        }
        Some(f.scaled(f64::from(self.scale)))
    }

    /// How many of the font's units an em is, at its scale.
    pub fn units_per_em(&self) -> f32 {
        self.units_per_em
    }

    /// The shaper's font.
    pub(crate) fn instance(&self) -> &harfrust::Font {
        &self.instance
    }

    /// Outline of a glyph in em units (y up), or `None`.
    pub fn outline(&self, glyph: u32) -> Option<Shape> {
        let g = self.outlines()?.glyph_by_index(u16::try_from(glyph).ok()?).ok()?;
        Some(g.shape)
    }

    /// COLR artwork for a shaped glyph ID, including variation selectors and ligatures
    /// already resolved by the shaper. Bitmap-only and SVG glyphs return an error:
    /// see [`Self::color_art`].
    pub fn color_glyph(
        &self,
        glyph: u32,
        palette: u16,
        foreground: [u8; 4],
    ) -> Result<glyphux::color::ColorGlyph, glyphux::color::ColorError> {
        let font = self
            .outlines()
            .ok_or(glyphux::color::ColorError::Invalid("font face"))?;
        font.color_glyph_by_index(
            u16::try_from(glyph).map_err(|_| glyphux::color::ColorError::Invalid("glyph index"))?,
            palette,
            foreground,
        )
    }

    /// Whether the font draws glyphs in color: see [`OutlineFont::has_color`].
    pub fn has_color(&self) -> bool {
        self.outlines().is_some_and(|f| f.has_color())
    }

    /// The color artwork of a shaped glyph id, shapes or a picture, to draw a size at a time:
    /// see [`OutlineFont::color_art`].
    pub fn color_art(
        &self,
        glyph: u32,
        palette: u16,
        foreground: [u8; 4],
    ) -> Result<glyphux::color::ColorArt, glyphux::color::ColorError> {
        let font = self
            .outlines()
            .ok_or(glyphux::color::ColorError::Invalid("font face"))?;
        let glyph = u16::try_from(glyph).map_err(|_| glyphux::color::ColorError::Invalid("glyph index"))?;
        font.color_art(glyph, palette, foreground)
    }

    /// The font file it's of, for what this type doesn't have: its palettes, say.
    pub fn file(&self) -> Option<OutlineFont<'_>> {
        self.outlines()
    }

    /// The glyph `c` maps to, through the shaper's own (cached) character map.
    pub fn glyph(&self, c: char) -> Option<u32> {
        match self.ascii.get(c as usize) {
            Some(&g) => (g != NO_GLYPH).then_some(g),
            None => self.instance.charmap().map_unicode(c).map(harfrust::GlyphId::to_u32),
        }
    }

    /// Whether the font maps `c` to a glyph (for choosing a fallback font per line), through
    /// the shaper's own (cached) character map.
    pub fn has_glyph(&self, c: char) -> bool {
        match self.ascii.get(c as usize) {
            Some(&g) => g != NO_GLYPH,
            None => self.instance.charmap().map_unicode(c).is_some(),
        }
    }

    /// Ascender, descender, line height etc. in em units.
    pub fn metrics(&self) -> FontMetrics {
        self.metrics
    }
}

/// A positioned glyph of a shaped line (em units, relative to the line's origin, y up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    pub glyph: u32,
    /// Byte offset in the source text of the cluster the glyph belongs to.
    pub cluster: u32,
    /// Where the glyph's origin goes (pen position plus the shaper's offset).
    pub x: f32,
    pub y: f32,
    pub advance: f32,
}

/// A shaped line: glyphs in visual (left to right) order.
#[derive(Clone, Debug, Default)]
pub struct ShapedLine {
    pub glyphs: Vec<ShapedGlyph>,
    /// Total advance in em.
    pub width: f32,
    /// Whether the paragraph's base direction is right to left.
    pub rtl: bool,
}

/// Shape plans kept by a [`Shaper`]; a line typically needs one or two.
const PLAN_CACHE: usize = 32;

/// Splits `text` into runs by font for font fallback, as byte ranges with the index of the
/// font in `fonts` (tried in order; the first is the primary): letters and digits go to the
/// first font that has them, and whitespace to the primary if it does; anything else stays in
/// the current run's font if that has it, else goes to the first font that has it (the primary
/// if none does). What only says how its neighbors join stays with them, whichever fonts have
/// it: a font need not. Shape each run in its font ([`Shaper::shape_line`]) and place them one after another.
pub fn split_runs(fonts: &[&ShapingFont], text: &str) -> Vec<(usize, std::ops::Range<usize>)> {
    split_runs_with(fonts.len(), text, |f, c| fonts[f].has_glyph(c))
}

/// [`split_runs`] for `count` fonts, with `has(font, c)` saying whether a font can draw a
/// character (e.g. also checking that its color glyph is supported).
pub fn split_runs_with(
    count: usize,
    text: &str,
    has: impl FnMut(usize, char) -> bool,
) -> Vec<(usize, std::ops::Range<usize>)> {
    let mut runs = Vec::new();
    split_runs_into(count, text, has, &mut runs);
    runs
}

/// Whether `c` only says how the letters around it join: the joiner, the non-joiner and the
/// grapheme joiner. A run ending there would lose what they ask for, such as Hindi's half letters.
fn joins(c: char) -> bool {
    matches!(c, '\u{34f}' | '\u{200c}' | '\u{200d}')
}

/// [`split_runs_with`] into `runs`, replacing what it held.
pub(crate) fn split_runs_into(
    count: usize,
    text: &str,
    mut has: impl FnMut(usize, char) -> bool,
    runs: &mut Vec<(usize, std::ops::Range<usize>)>,
) {
    runs.clear();
    if count == 0 {
        return;
    }
    for (i, c) in text.char_indices() {
        let current = runs.last().map(|r| r.0);
        let f = if let Some(f) = current.filter(|_| joins(c)) {
            f
        } else if (c.is_alphanumeric() || c.is_whitespace()) && has(0, c) {
            0
        } else if c.is_alphanumeric() {
            (1..count).find(|&f| has(f, c)).unwrap_or(0)
        } else if let Some(f) = current.filter(|&f| has(f, c)) {
            f
        } else {
            (0..count).find(|&f| has(f, c)).unwrap_or(0)
        };
        match runs.last_mut() {
            Some(r) if r.0 == f => r.1.end = i + c.len_utf8(),
            _ => runs.push((f, i..i + c.len_utf8())),
        }
    }
}

/// Reusable shaping state (buffers, compiled shape plans), and the features to apply.
pub struct Shaper {
    buffer: Option<Buffer>,
    probe: Option<Buffer>,
    /// Compiled plans by font id, most recently used last. Building a plan (looking up and
    /// compiling the font's lookups for a script, direction and feature set) costs far more
    /// than shaping a short line with it.
    plans: Vec<(u32, ShapePlan)>,
    /// How printable ASCII shapes in each font with no shaping ([`crate::ascii`]), by font id and
    /// language, most recently added last, for the features in `ascii_features`.
    ascii: Vec<KeptAscii>,
    ascii_features: Vec<Feature>,
    /// OpenType features for every run, e.g. `"smcp".parse()`, `"-liga".parse()`,
    /// `"ss01=1".parse()`. Defaults (kerning, ligatures, marks, contextual forms…) apply
    /// without listing them. Ranges use UTF-8 byte offsets in the text that is laid
    /// out, including when it is split into lines, script or bidi runs.
    pub features: Vec<Feature>,
    /// Where the features are in the text being laid out in paragraphs, when some are over parts of it.
    pub(crate) ranged: Option<Ranged>,
    /// Where the paragraph being laid out starts in that text.
    pub(crate) origin: usize,
    /// The features of the piece being shaped, or while it is, all of them.
    touching: Vec<Feature>,
    /// Language for language-specific substitutions and positioning, e.g. `"tr".parse()`.
    /// `None` uses the font's default language system. [`crate::paragraph::Span::language`] says
    /// it for a part of a text.
    pub language: Option<harfrust::Language>,
    /// Paragraph direction: `None` detects it from the first strong character.
    pub base_rtl: Option<bool>,
    /// Paragraph layout's working memory.
    pub(crate) paragraph: crate::paragraph::Scratch,
}

impl Drop for Shaper {
    fn drop(&mut self) {
        self.publish_ascii();
    }
}

/// How printable ASCII shapes in a font, with the language it was measured in.
struct KeptAscii {
    font: u32,
    language: Option<harfrust::Language>,
    ascii: Box<crate::ascii::Ascii>,
    origin: AsciiOrigin,
}

/// Which font file, face and design-space point an ASCII analysis is of, whatever id a
/// shaper's caller gave the font.
struct AsciiOrigin {
    /// Held weakly, so the font's bytes go when nothing else holds them, and the address stays
    /// this font's while the analysis is kept.
    data: WeakFontData,
    index: u32,
    variations: Vec<([u8; 4], u32)>,
}

impl AsciiOrigin {
    fn of(font: &ShapingFont) -> AsciiOrigin {
        AsciiOrigin {
            data: font.data.downgrade(),
            index: font.index,
            variations: font.variations.iter().map(|&(t, v)| (t, v.to_bits())).collect(),
        }
    }

    /// Whether both are of the same font, face and point, while the font is still loaded.
    fn same(&self, other: &AsciiOrigin) -> bool {
        self.data.same(&other.data)
            && self.data.is_loaded()
            && self.index == other.index
            && self.variations == other.variations
    }
}

/// ASCII analyses shared by every shaper in the process: a new shaper (a new document, a
/// second window) starts from what earlier ones learned of each font, rather than analyzing it
/// and measuring its kerning pairs again. Shapers take a copy, so shaping takes no lock.
mod shared_ascii {
    use std::sync::Mutex;

    use harfrust::{Feature, Language};

    use super::AsciiOrigin;
    use crate::ascii::Ascii;

    /// How many analyses are kept; the oldest goes first.
    const KEPT: usize = 32;

    /// An analysis, with the features and language it was made with.
    struct Kept {
        origin: AsciiOrigin,
        features: Vec<Feature>,
        language: Option<Language>,
        ascii: Box<Ascii>,
    }

    impl Kept {
        fn is(&self, origin: &AsciiOrigin, features: &[Feature], language: Option<&Language>) -> bool {
            self.origin.same(origin) && self.features == features && self.language.as_ref() == language
        }
    }

    static SHARED: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

    fn shared() -> std::sync::MutexGuard<'static, Vec<Kept>> {
        SHARED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A copy of the shared analysis of `origin`'s font with `features` in `language`, if
    /// there is one.
    pub(super) fn take(origin: &AsciiOrigin, features: &[Feature], language: Option<&Language>) -> Option<Box<Ascii>> {
        let shared = shared();
        let kept = shared.iter().find(|k| k.is(origin, features, language))?;
        Some(kept.ascii.clone())
    }

    /// Adds what `ascii` learned to the shared analysis of `origin`'s font with `features` in
    /// `language`.
    pub(super) fn publish(origin: &AsciiOrigin, features: &[Feature], language: Option<&Language>, ascii: &Ascii) {
        if !origin.data.is_loaded() {
            return;
        }
        let mut shared = shared();
        shared.retain(|k| k.origin.data.is_loaded());
        if let Some(kept) = shared.iter_mut().find(|k| k.is(origin, features, language)) {
            kept.ascii.learn(ascii);
            return;
        }
        if shared.len() >= KEPT {
            shared.remove(0);
        }
        let origin = AsciiOrigin {
            data: origin.data.clone(),
            index: origin.index,
            variations: origin.variations.clone(),
        };
        shared.push(Kept {
            origin,
            features: features.to_vec(),
            language: language.cloned(),
            ascii: Box::new(ascii.clone()),
        });
    }
}

impl Default for Shaper {
    fn default() -> Self {
        Self::new()
    }
}

impl Shaper {
    pub fn new() -> Self {
        Shaper {
            buffer: Some(Buffer::new()),
            probe: Some(Buffer::new()),
            plans: Vec::new(),
            ascii: Vec::new(),
            ascii_features: Vec::new(),
            features: Vec::new(),
            ranged: None,
            origin: 0,
            touching: Vec::new(),
            language: None,
            base_rtl: None,
            paragraph: crate::paragraph::Scratch::default(),
        }
    }

    /// The language to shape in with `font`: `None` when that comes to the same, so that what's kept for it (plans,
    /// measured pairs) isn't made again for each language a page has.
    fn language_in(&self, font: &ShapingFont) -> Option<&harfrust::Language> {
        // A language may name a script of the font's in its private part, too.
        self.language
            .as_ref()
            .filter(|l| font.by_language || l.as_str().contains("-hbsc"))
    }

    /// Shapes in `language` from here on.
    pub(crate) fn speak(&mut self, language: Option<&harfrust::Language>) {
        if self.language.as_ref() != language {
            self.language = language.cloned();
        }
    }

    /// Script of a character as the shaper sees it (`None` for common / inherited ones such
    /// as spaces, digits, punctuation and combining marks, which join their neighbors' run).
    fn script_of(&mut self, c: char) -> Option<harfrust::Script> {
        if c.is_ascii() {
            return c.is_ascii_alphabetic().then_some(harfrust::Script::LATIN);
        }
        let mut b = self.probe.take().unwrap_or_default();
        b.clear();
        b.push(c as u32, 0);
        b.guess_segment_properties();
        let s = b.script();
        self.probe = Some(b);
        s
    }

    /// How printable ASCII shapes in `font` with the current features, analyzed on first use.
    #[cfg(test)]
    pub(crate) fn ascii(&mut self, font: &ShapingFont) -> &crate::ascii::Ascii {
        let i = self.ascii_index(font);
        &self.ascii[i].ascii
    }

    /// Index in `self.ascii` of how printable ASCII shapes in `font` with the current
    /// features and language, analyzed on first use.
    fn ascii_index(&mut self, font: &ShapingFont) -> usize {
        if self.ascii_features != self.features {
            self.publish_ascii();
            self.ascii.clear();
            self.ascii_features.clone_from(&self.features);
        }
        let language = self.language_in(font).cloned();
        let kept = |k: &KeptAscii| k.font == font.id && k.language == language;
        if let Some(i) = self.ascii.iter().position(kept) {
            return i;
        }
        if self.ascii.len() >= PLAN_CACHE {
            let k = self.ascii.remove(0);
            shared_ascii::publish(&k.origin, &self.ascii_features, k.language.as_ref(), &k.ascii);
        }
        let origin = AsciiOrigin::of(font);
        let ascii = shared_ascii::take(&origin, &self.ascii_features, language.as_ref())
            // Only the pairs go by the language: the rest is as another one has it.
            .or_else(|| {
                let other = self.ascii.iter().find(|k| k.font == font.id)?;
                Some(Box::new(other.ascii.unpaired()))
            })
            .unwrap_or_else(|| Box::new(crate::ascii::Ascii::new(font, &self.features)));
        self.ascii.push(KeptAscii {
            font: font.id,
            language,
            ascii,
            origin,
        });
        self.ascii.len() - 1
    }

    /// Hands what this shaper learned of how ASCII shapes in each font to the shapers made
    /// after it.
    fn publish_ascii(&self) {
        for k in &self.ascii {
            shared_ascii::publish(&k.origin, &self.ascii_features, k.language.as_ref(), &k.ascii);
        }
    }

    /// Shapes the two characters of `pair` alone, left to right in `script`: each glyph with
    /// its x and y offsets and advances, in font units.
    pub(crate) fn shape_pair(
        &mut self,
        font: &ShapingFont,
        pair: [u8; 2],
        script: Option<harfrust::Script>,
    ) -> Vec<(u32, [i32; 4])> {
        let shaper_font = ShaperFont::new(&font.instance);
        let mut buf = self.buffer.take().unwrap_or_default();
        buf.clear();
        buf.push(u32::from(pair[0]), 0);
        buf.push(u32::from(pair[1]), 1);
        buf.set_direction(Direction::LeftToRight);
        buf.set_script(script);
        buf.set_language(self.language_in(font).cloned());
        buf.set_flags(BufferFlags::BEGINNING_OF_TEXT | BufferFlags::END_OF_TEXT);
        buf.guess_segment_properties();
        let i = self.plan(font, &buf);
        let plan = &self.plans[i].1;
        let options = ShapeOptions::new().plan(Some(plan)).features(&self.features);
        let mut glyphs = Vec::new();
        if harfrust::shape(&shaper_font, &mut buf, options).is_ok() {
            for (info, pos) in buf.glyph_infos().iter().zip(buf.glyph_positions()) {
                glyphs.push((
                    info.glyph_id,
                    [pos.x_offset, pos.y_offset, pos.x_advance, pos.y_advance],
                ));
            }
        }
        self.buffer = Some(buf);
        glyphs
    }

    /// Index in `self.plans` of the plan for `font` and the buffer's properties, compiled on
    /// first use.
    fn plan(&mut self, font: &ShapingFont, buf: &Buffer) -> usize {
        let key = ShapePlanKey::new(&font.instance, buf.script(), buf.direction())
            .language(buf.language())
            .features(&self.features);
        let found = self.plans.iter().rposition(|(id, p)| *id == font.id && key.matches(p));
        let plan = if let Some(i) = found {
            self.plans.remove(i)
        } else {
            if self.plans.len() >= PLAN_CACHE {
                self.plans.remove(0);
            }
            let plan = ShapePlan::new(
                &font.instance,
                buf.direction(),
                buf.script(),
                buf.language(),
                &self.features,
            );
            (font.id, plan)
        };
        self.plans.push(plan);
        self.plans.len() - 1
    }

    /// Script runs of `text[range]`, in logical order (common characters join their
    /// neighbors' run).
    pub(crate) fn script_runs(
        &mut self,
        text: &str,
        range: std::ops::Range<usize>,
    ) -> Vec<(std::ops::Range<usize>, Option<harfrust::Script>)> {
        let mut pieces = Vec::new();
        self.script_runs_into(text, range, &mut pieces);
        pieces
    }

    /// [`Shaper::script_runs`] into `pieces`, replacing what it held.
    pub(crate) fn script_runs_into(
        &mut self,
        text: &str,
        range: std::ops::Range<usize>,
        pieces: &mut Vec<(std::ops::Range<usize>, Option<harfrust::Script>)>,
    ) {
        pieces.clear();
        let mut start = range.start;
        let mut script = None;
        for (i, c) in text[range.clone()].char_indices() {
            let i = i + range.start;
            let s = self.script_of(c);
            if let (Some(s), Some(cur)) = (s, script)
                && s != cur
            {
                pieces.push((start..i, script));
                start = i;
            }
            if script.is_none() {
                script = s;
            } else if let Some(s) = s {
                script = Some(s);
            }
        }
        pieces.push((start..range.end, script));
    }

    /// Shapes `text[range]` in one direction and script, with `text[context]` around it as
    /// context, and appends its glyphs to `out` starting at pen position `pen` (em). Returns
    /// the pen position after them. Clusters are byte offsets in `text`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn shape_piece(
        &mut self,
        font: &ShapingFont,
        text: &str,
        range: std::ops::Range<usize>,
        context: std::ops::Range<usize>,
        rtl: bool,
        script: Option<harfrust::Script>,
        pen: f32,
        out: &mut Vec<ShapedGlyph>,
    ) -> f32 {
        let Some(ranged) = &mut self.ranged else {
            return self.shape_with_features(font, text, range, context, rtl, script, pen, out);
        };
        // With the features over it alone: a text may have a great many.
        let piece = self.origin + range.start..self.origin + range.end;
        ranged.touching(&self.features, piece, self.origin, &mut self.touching);
        std::mem::swap(&mut self.features, &mut self.touching);
        let end = self.shape_with_features(font, text, range, context, rtl, script, pen, out);
        std::mem::swap(&mut self.features, &mut self.touching);
        end
    }

    /// [`Shaper::shape_piece`] with all of `features`, which start where `text` does.
    #[allow(clippy::too_many_arguments)]
    fn shape_with_features(
        &mut self,
        font: &ShapingFont,
        text: &str,
        range: std::ops::Range<usize>,
        context: std::ops::Range<usize>,
        rtl: bool,
        script: Option<harfrust::Script>,
        pen: f32,
        out: &mut Vec<ShapedGlyph>,
    ) -> f32 {
        let scale = 1.0 / font.units_per_em;
        // Printable ASCII the font only kerns comes out of the shaper as the character map,
        // advances and kerning pairs make it ([`crate::ascii`]). Right to left, characters
        // mirror; with features over part of the text, a pair shapes differently where it is.
        let bytes = &text.as_bytes()[range.clone()];
        if !rtl
            && self.features.iter().all(global)
            && let Some(s) = AsciiScript::of(script, bytes)
        {
            let i = self.ascii_index(font);
            let mut whole = true;
            loop {
                match self.ascii[i].ascii.unmeasured(bytes, s) {
                    Err(()) => break,
                    Ok(None) => return self.ascii[i].ascii.shape(text, range, s, scale, pen, out),
                    // Shaped whole, a text that shapes as pairs tells them all at once.
                    Ok(Some(_)) if whole => {
                        whole = false;
                        let first = out.len();
                        let end =
                            self.shape_harfrust(font, text, range.clone(), context.clone(), rtl, script, pen, out);
                        if self.ascii[i]
                            .ascii
                            .learned(text, range.clone(), s, &out[first..], scale, pen)
                        {
                            return end;
                        }
                        out.truncate(first);
                    }
                    Ok(Some(pair)) => {
                        let glyphs = self.shape_pair(font, pair, s.script());
                        self.ascii[i].ascii.measured(pair, s, &glyphs);
                    }
                }
            }
        }
        self.shape_harfrust(font, text, range, context, rtl, script, pen, out)
    }

    /// Shapes all of `text` left to right from pen position 0, as [`Shaper::shape_piece`] does in the script
    /// [`Shaper::script_runs`] gives it, when that's the [`crate::ascii`] shortcut with every pair it has already
    /// measured: printable ASCII only. Returns the pen position after it, or `None`, with `out` as it was, when it
    /// would take any other way.
    pub(crate) fn shape_ascii_measured(
        &mut self,
        font: &ShapingFont,
        text: &str,
        out: &mut Vec<ShapedGlyph>,
    ) -> Option<f32> {
        // ASCII is Latin from its first letter on, and has no script without one.
        let s = AsciiScript::of(None, text.as_bytes())?;
        self.shape_ascii_in(font, text.as_bytes(), s, out)
    }

    /// [`Shaper::shape_ascii_measured`] for `text` in `script`, which [`AsciiScript::of`] gave it.
    pub(crate) fn shape_ascii_in(
        &mut self,
        font: &ShapingFont,
        text: &[u8],
        script: AsciiScript,
        out: &mut Vec<ShapedGlyph>,
    ) -> Option<f32> {
        if !self.features.iter().all(global) {
            return None;
        }
        let i = self.ascii_index(font);
        self.ascii[i]
            .ascii
            .shape_measured(text, script, 1.0 / font.units_per_em, out)
    }

    /// [`Shaper::shape_ascii_in`], giving each glyph to `each` as [`crate::ascii::Ascii::shape_each`]
    /// does: `None`, part way, when the text doesn't shape that way.
    #[inline]
    pub(crate) fn shape_ascii_each(
        &mut self,
        font: &ShapingFont,
        text: &[u8],
        script: AsciiScript,
        each: impl FnMut(u32, u32, f32, f32),
    ) -> Option<f32> {
        if !self.features.iter().all(global) {
            return None;
        }
        let i = self.ascii_index(font);
        self.ascii[i]
            .ascii
            .shape_each(text, script, 1.0 / font.units_per_em, each)
    }

    /// Whether [`Shaper::shape_piece`] shapes `text`, printable ASCII, left to right in `script` through the
    /// [`crate::ascii`] shortcut with every pair it needs already measured.
    pub(crate) fn ascii_measured(&mut self, font: &ShapingFont, script: Option<harfrust::Script>, text: &[u8]) -> bool {
        if !self.features.iter().all(global) {
            return false;
        }
        let Some(s) = AsciiScript::of(script, text) else {
            return false;
        };
        let i = self.ascii_index(font);
        matches!(self.ascii[i].ascii.unmeasured(text, s), Ok(None))
    }

    /// [`Shaper::shape_piece`] through HarfRust, always.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn shape_harfrust(
        &mut self,
        font: &ShapingFont,
        text: &str,
        range: std::ops::Range<usize>,
        context: std::ops::Range<usize>,
        rtl: bool,
        script: Option<harfrust::Script>,
        mut pen: f32,
        out: &mut Vec<ShapedGlyph>,
    ) -> f32 {
        let (a, b) = (range.start, range.end);
        let scale = 1.0 / font.units_per_em;
        let shaper_font = ShaperFont::new(&font.instance);
        let mut buf = self.buffer.take().unwrap_or_default();
        buf.clear();
        for (offset, c) in text[a..b].char_indices() {
            buf.push(c as u32, (a + offset) as u32);
        }
        buf.set_pre_context(&text[context.start..a]);
        buf.set_post_context(&text[b..context.end]);
        buf.set_direction(if rtl {
            Direction::RightToLeft
        } else {
            Direction::LeftToRight
        });
        buf.set_script(script);
        buf.set_language(self.language_in(font).cloned());
        let mut flags = BufferFlags::empty();
        if a == context.start {
            flags |= BufferFlags::BEGINNING_OF_TEXT;
        }
        if b == context.end {
            flags |= BufferFlags::END_OF_TEXT;
        }
        buf.set_flags(flags);
        buf.guess_segment_properties();
        let i = self.plan(font, &buf);
        let plan = &self.plans[i].1;
        let options = ShapeOptions::new().plan(Some(plan)).features(&self.features);
        if harfrust::shape(&shaper_font, &mut buf, options).is_ok() {
            for (info, pos) in buf.glyph_infos().iter().zip(buf.glyph_positions()) {
                out.push(ShapedGlyph {
                    glyph: info.glyph_id,
                    cluster: info.cluster,
                    x: pen + pos.x_offset as f32 * scale,
                    y: pos.y_offset as f32 * scale,
                    advance: pos.x_advance as f32 * scale,
                });
                pen += pos.x_advance as f32 * scale;
            }
        }
        self.buffer = Some(buf);
        pen
    }

    /// Shapes one line of text (no line breaks; a `\n` ends the line).
    pub fn shape_line(&mut self, font: &ShapingFont, text: &str) -> ShapedLine {
        let text = text.split('\n').next().unwrap_or("");
        let mut out = ShapedLine::default();
        self.ranged = None;
        if text.is_empty() {
            return out;
        }
        let base = self.base_rtl.map(|r| {
            if r {
                unicode_bidi::Level::rtl()
            } else {
                unicode_bidi::Level::ltr()
            }
        });
        let bidi = BidiInfo::new(text, base);
        let Some(para) = bidi.paragraphs.first() else {
            return out;
        };
        out.rtl = para.level.is_rtl();
        let (levels, runs) = bidi.visual_runs(para, para.range.clone());
        let mut pen = 0.0f32;
        for run in runs {
            let rtl = levels[run.start].is_rtl();
            let mut pieces = self.script_runs(text, run);
            if rtl {
                pieces.reverse();
            }
            for (range, script) in pieces {
                pen = self.shape_piece(font, text, range, 0..text.len(), rtl, script, pen, &mut out.glyphs);
            }
        }
        out.width = pen;
        out
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn font(id: u32, file: &str) -> ShapingFont {
        let path = format!("{}/../../examples/web-demo/assets/{file}", env!("CARGO_MANIFEST_DIR"));
        ShapingFont::new(id, Arc::new(std::fs::read(path).unwrap()), 0).unwrap()
    }

    /// A font in the program is read where it is, shapes as a loaded one does, and shares what's learned of it.
    #[test]
    fn a_font_in_the_program_is_read_in_place() {
        const BYTES: &[u8] = include_bytes!("../../../examples/web-demo/assets/InterVariable-Latin.ttf");
        let built_in = |id| ShapingFont::new(id, BYTES, 0).unwrap();
        assert!(
            std::ptr::eq(built_in(0).data.as_ptr(), BYTES.as_ptr()),
            "the font was copied"
        );
        let mut shaper = Shaper::new();
        let loaded = shaper.shape_line(&font(1, "InterVariable-Latin.ttf"), "Watery office, AV 12");
        assert_eq!(
            shaper.shape_line(&built_in(2), "Watery office, AV 12").glyphs.len(),
            loaded.glyphs.len()
        );
        let (a, b) = (AsciiOrigin::of(&built_in(3)), AsciiOrigin::of(&built_in(4)));
        assert!(a.same(&b), "the program's font isn't the same as itself");
        assert!(
            !a.same(&AsciiOrigin::of(&font(5, "InterVariable-Latin.ttf"))),
            "a loaded copy isn't the program's font"
        );
    }

    /// Text in a language a font has nothing for comes out as with that language asked for, and what's kept to shape
    /// it isn't made again for each.
    #[test]
    fn languages_a_font_has_nothing_for_shape_as_one() {
        let languages = ["en", "tr", "mr", "ne", "ur", "ro-MD", "qaa", "en-x-hbscdev2"].map(harfrust::Language::new);
        let fonts = [
            ("InterVariable-Latin.ttf", false),
            ("NotoSansArabic-Subset.ttf", false),
            ("NotoSansDevanagari-Subset.ttf", true),
        ];
        for (file, by_language) in fonts {
            let plain = font(1, file);
            assert_eq!(plain.by_language, by_language, "{file}");
            let mut asked = font(2, file);
            asked.by_language = true;
            let (mut a, mut b) = (Shaper::new(), Shaper::new());
            for language in &languages {
                a.language.clone_from(language);
                b.language.clone_from(language);
                for text in ["AVATAR To 12", "كتاب ۴۵۶", "क्ष श्री झ ल १२५", "fi\u{301}"]
                {
                    let shaped = a.shape_line(&plain, text).glyphs;
                    assert_eq!(
                        shaped,
                        b.shape_line(&asked, text).glyphs,
                        "{text:?}, {language:?}, {file}"
                    );
                }
            }
            let of = |s: &Shaper| (s.ascii.len(), s.plans.len());
            if by_language {
                assert_eq!(of(&a), of(&b));
            } else {
                assert_eq!(a.ascii.len(), 2, "all of them, and the one that names a script: {file}");
                assert!(
                    b.ascii.len() == languages.len() && a.plans.len() < b.plans.len(),
                    "{file}"
                );
            }
        }
    }

    /// Another language starts from what a font's analysis has for all of them, with no pairs measured.
    #[test]
    fn another_language_measures_its_own_pairs() {
        let font = font(1, "NotoSansDevanagari-Subset.ttf");
        let mut shaper = Shaper::new();
        shaper.shape_line(&font, "AVATAR To");
        shaper.language = harfrust::Language::new("mr");
        let glyphs = shaper.shape_line(&font, "AVATAR To").glyphs;
        assert_eq!(shaper.ascii.len(), 2);
        let mut fresh = Shaper::new();
        fresh.language = harfrust::Language::new("mr");
        assert_eq!(glyphs, fresh.shape_line(&font, "AVATAR To").glyphs);
    }
}
