//! Font glyph loading via the pure-Rust `ttf-parser` crate (TrueType, OpenType/CFF, CFF2,
//! variable fonts).

use std::sync::OnceLock;

use super::outline::Builder;
use crate::shape::Shape;

mod gpos;
mod kerning;
mod parts;
mod steps;

/// The font parser, for what this module doesn't wrap (names, tables…) through
/// [`Font::face`]. Its types are part of this crate's API: a new major version of
/// `ttf-parser` is a breaking change here too.
pub use ttf_parser;

pub use super::outline::FontScaling;

/// Error while loading a font or glyph.
#[derive(Clone, Debug, PartialEq)]
pub enum FontError {
    /// The data is not a font (or not face `index` of a collection).
    Parse(String),
    MissingGlyph,
    /// A variation axis the font doesn't have.
    UnknownAxis(String),
}

impl core::fmt::Display for FontError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            FontError::Parse(e) => write!(f, "failed to parse font: {e}"),
            FontError::MissingGlyph => write!(f, "glyph not found in font"),
            FontError::UnknownAxis(axis) => write!(f, "font has no variation axis '{axis}'"),
        }
    }
}

impl std::error::Error for FontError {}

/// Font-wide metrics in the selected scaling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub em_size: f64,
    pub ascender: f64,
    pub descender: f64,
    pub line_height: f64,
    /// Center of the underline.
    pub underline_y: f64,
    pub underline_thickness: f64,
}

/// A glyph outline plus its advance width.
#[derive(Clone, Debug)]
pub struct Glyph {
    pub shape: Shape,
    pub advance: f64,
    pub glyph_id: u16,
}

/// A parsed font face.
pub struct Font<'a> {
    face: ttf_parser::Face<'a>,
    scale: f64,
    /// How much bigger than the file has it: see [`Font::scaled`].
    enlarged: f64,
    /// The GPOS `kern` feature's lookups; empty when kerning comes from the `kern` table. Found the first time a
    /// pair is asked about: loading a glyph needs none.
    kern_lookups: OnceLock<Vec<u16>>,
}

impl<'a> Font<'a> {
    /// Parses face `index` of a font file.
    pub fn from_bytes(data: &'a [u8], index: u32, scaling: FontScaling) -> Result<Self, FontError> {
        let face = ttf_parser::Face::parse(data, index).map_err(|e| FontError::Parse(e.to_string()))?;
        let scale = scaling.factor(f64::from(face.units_per_em()));
        Ok(Font {
            face,
            scale,
            enlarged: 1.0,
            kern_lookups: OnceLock::new(),
        })
    }

    /// Sets a variation axis (e.g. `"wght"`, 700.0) for variable fonts.
    pub fn set_variation(&mut self, axis: &str, value: f32) -> bool {
        let b = axis.as_bytes();
        if b.len() != 4 {
            return false;
        }
        let set = self
            .face
            .set_variation(ttf_parser::Tag::from_bytes(&[b[0], b[1], b[2], b[3]]), value)
            .is_some();
        // Feature variations can swap the `kern` feature for another at this instance.
        self.kern_lookups = OnceLock::new();
        set
    }

    /// The font drawn `by` times as big at every size: its outlines, color artwork, advances,
    /// kerning and metrics. CSS's `size-adjust` and `font-size-adjust` are this.
    #[must_use]
    pub fn scaled(mut self, by: f64) -> Self {
        self.scale *= by;
        self.enlarged *= by;
        self
    }

    /// How much bigger [`Self::scaled`] made it: 1 for a font as its file has it.
    pub(crate) fn enlarged(&self) -> f64 {
        self.enlarged
    }

    /// The underlying `ttf-parser` face.
    pub fn face(&self) -> &ttf_parser::Face<'a> {
        &self.face
    }

    /// Number of glyphs in the font (glyph ids are `0..glyph_count()`).
    pub fn glyph_count(&self) -> u16 {
        self.face.number_of_glyphs()
    }

    pub fn metrics(&self) -> FontMetrics {
        let f = &self.face;
        let s = self.scale;
        let (uy, ut) = f
            .underline_metrics()
            // The `post` table stores the top of the underline; report its center (as FreeType does).
            .map_or((0.0, 0.0), |m| {
                let thickness = m.thickness as f64;
                (m.position as f64 - 0.5 * thickness, thickness)
            });
        FontMetrics {
            em_size: f.units_per_em() as f64 * s,
            ascender: f.ascender() as f64 * s,
            descender: f.descender() as f64 * s,
            line_height: (f.ascender() as f64 - f.descender() as f64 + f.line_gap() as f64) * s,
            underline_y: uy * s,
            underline_thickness: ut * s,
        }
    }

    pub fn glyph_index(&self, c: char) -> Option<u16> {
        self.face.glyph_index(c).map(|g| g.0)
    }

    /// Loads the glyph for a Unicode character.
    pub fn glyph(&self, c: char) -> Result<Glyph, FontError> {
        let id = self.face.glyph_index(c).ok_or(FontError::MissingGlyph)?;
        self.glyph_by_index(id.0)
    }

    /// Horizontal advance of a glyph (without loading its outline).
    pub fn advance(&self, id: u16) -> f64 {
        self.face.glyph_hor_advance(ttf_parser::GlyphId(id)).unwrap_or(0) as f64 * self.scale
    }

    /// Loads a glyph by index. Glyphs without an outline (e.g. space) yield an empty shape, and so do those made of
    /// other glyphs with more points together than a font can say its glyphs have (65,535), or of as much in CFF fonts.
    pub fn glyph_by_index(&self, id: u16) -> Result<Glyph, FontError> {
        Ok(self.glyph_and_work(id)?.0)
    }

    /// The glyph, and what the parts of the font it's made of come to, besides its edges.
    pub(crate) fn glyph_and_work(&self, id: u16) -> Result<(Glyph, u32), FontError> {
        if id >= self.face.number_of_glyphs() {
            return Err(FontError::MissingGlyph);
        }
        let gid = ttf_parser::GlyphId(id);
        let mut b = Builder::new(self.scale);
        let work = if self.face.tables().glyf.is_some() {
            parts::work(&self.face, id)
        } else {
            steps::work(&self.face, id)
        };
        if work.is_some() {
            self.face.outline_glyph(gid, &mut b);
        }
        let advance = self.face.glyph_hor_advance(gid).unwrap_or(0) as f64 * self.scale;
        let glyph = Glyph {
            shape: b.into_shape(),
            advance,
            glyph_id: id,
        };
        Ok((glyph, work.unwrap_or(0)))
    }

    fn kern_lookups(&self) -> &[u16] {
        self.kern_lookups.get_or_init(|| gpos::kern_lookups(&self.face))
    }

    /// Every pair with nonzero kerning as `(left, right, adjustment)`, ordered by glyph ids.
    ///
    /// From the GPOS `kern` feature when the font has one (see [`Self::kerning`]): the list is
    /// then complete and the flag is `false`. Otherwise from the legacy `kern` table's format-0
    /// subtables, and the flag tells that class-based subtables exist too: query
    /// [`Self::kerning`] per pair to include those.
    pub fn kerning_pairs(&self) -> (Vec<(u16, u16, f64)>, bool) {
        let lookups = self.kern_lookups();
        if !lookups.is_empty() {
            let pairs = gpos::pairs(&self.face, lookups)
                .into_iter()
                .map(|((l, r), v)| (l, r, v * self.scale))
                .collect();
            return (pairs, false);
        }
        let mut pairs = std::collections::BTreeMap::new();
        let mut other = false;
        for (format, replace) in kerning::subtables(self.kern_data()) {
            match format {
                ttf_parser::kern::Format::Format0(f0) => {
                    for p in f0.pairs {
                        let value = pairs.entry((p.left().0, p.right().0)).or_insert(0.0);
                        *value = if replace { 0.0 } else { *value } + f64::from(p.value);
                    }
                }
                _ => other = true,
            }
        }
        let out = pairs
            .into_iter()
            .filter_map(|((l, r), v)| (v != 0.0).then_some((l, r, v * self.scale)))
            .collect();
        (out, other)
    }

    /// Horizontal advance adjustment between two glyphs in a row, in the selected scaling.
    ///
    /// When the font has a GPOS `kern` feature, this is what a shaper gives Latin text: its pair
    /// adjustment lookups for the `latn` script (else `DFLT`), first matching subtable per lookup,
    /// glyphs the lookup's flags pass over left alone, with variation deltas at the instance
    /// [`Self::set_variation`] picked. Contextual lookups, marks, adjustments to the second glyph
    /// and the rest of shaping need a text shaper.
    ///
    /// Otherwise it comes from the legacy `kern` table: additive and override subtables combined
    /// in order, without cross-stream, minimum-distance, variable or contextual kerning.
    pub fn kerning(&self, left: u16, right: u16) -> f64 {
        let lookups = self.kern_lookups();
        if !lookups.is_empty() {
            return gpos::kerning(&self.face, lookups, left, right) * self.scale;
        }
        let mut value = 0.0;
        for (format, replace) in kerning::subtables(self.kern_data()) {
            let l = ttf_parser::GlyphId(left);
            let r = ttf_parser::GlyphId(right);
            // Format1 has different fields when another dependency enables apple-layout.
            #[allow(clippy::match_wildcard_for_single_variants)]
            let adjustment = match format {
                ttf_parser::kern::Format::Format0(st) => st.glyphs_kerning(l, r),
                ttf_parser::kern::Format::Format2(st) => st.glyphs_kerning(l, r),
                ttf_parser::kern::Format::Format3(st) => st.glyphs_kerning(l, r),
                _ => None,
            };
            if let Some(v) = adjustment {
                value = if replace { 0.0 } else { value } + f64::from(v);
            }
        }
        value * self.scale
    }

    fn kern_data(&self) -> &[u8] {
        self.face
            .raw_face()
            .table(ttf_parser::Tag::from_bytes(b"kern"))
            .unwrap_or(&[])
    }
}

impl ttf_parser::OutlineBuilder for Builder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start_contour(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.line(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.quadratic(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.cubic(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.end_contour();
    }
}
