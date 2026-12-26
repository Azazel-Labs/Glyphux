//! Font glyph loading via the [`skrifa`] crate, for programs that already use it
//! (feature `skrifa`).
//!
//! ```no_run
//! use glyphux::io::skrifa::{self, FontScaling};
//! use ::skrifa::{FontRef, MetadataProvider};
//!
//! let data = std::fs::read("MyFont.ttf")?;
//! let font = FontRef::new(&data)?;
//! let bold = font.axes().location([("wght", 700.0)]);
//! let id = font.charmap().map('A').unwrap_or_default();
//! let glyph = skrifa::glyph(&font, id, &bold, FontScaling::EmNormalized)?;
//! println!("{} contours, {} em wide", glyph.shape.contours.len(), glyph.advance);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use ::skrifa::instance::{LocationRef, Size};
use ::skrifa::outline::pen::PathStyle;
use ::skrifa::outline::{DrawError, DrawSettings, OutlinePen};
use ::skrifa::{FontRef, GlyphId, MetadataProvider};

use super::outline::Builder;
use crate::shape::Shape;

pub use super::outline::FontScaling;
/// The version of skrifa whose types this module takes. A new breaking version of `skrifa`
/// is a breaking change here too.
pub use ::skrifa;

/// A glyph outline plus its advance width, both in the scaling asked for.
#[derive(Clone, Debug)]
pub struct Glyph {
    pub shape: Shape,
    pub advance: f64,
}

/// Loads a glyph of `font` at a variation `location` (`LocationRef::default()` for the
/// default instance). Glyphs without an outline (e.g. space) yield an empty shape.
pub fn glyph<'a>(
    font: &FontRef<'_>,
    id: GlyphId,
    location: impl Into<LocationRef<'a>>,
    scaling: FontScaling,
) -> Result<Glyph, DrawError> {
    let location = location.into();
    let metrics = font.metrics(Size::unscaled(), location);
    if id.to_u32() >= metrics.glyph_count {
        return Err(DrawError::GlyphNotFound(id));
    }
    let units_per_em = f32::from(metrics.units_per_em);
    // One pixel per font unit.
    let size = Size::new(units_per_em);
    let scale = scaling.factor(f64::from(units_per_em));
    let outline = font.outline_glyphs().get(id).ok_or(DrawError::GlyphNotFound(id))?;
    let mut pen = ShapePen::new(scale);
    // In FreeType's style, the default, a variable font's composite glyphs get their parts at
    // whole units, and `Size::unscaled()` rounds every point. HarfBuzz's keeps the fractions.
    let settings = DrawSettings::unhinted(size, location).with_path_style(PathStyle::HarfBuzz);
    outline.draw(settings, &mut pen)?;
    let advance = font.glyph_metrics(size, location).advance_width(id).unwrap_or(0.0);
    Ok(Glyph {
        shape: pen.into_shape(),
        advance: f64::from(advance) * scale,
    })
}

/// A pen that collects what skrifa draws as a [`Shape`]: for hinted outlines, or to draw many
/// glyphs from one [`OutlineGlyphCollection`](::skrifa::outline::OutlineGlyphCollection).
///
/// ```no_run
/// use glyphux::io::skrifa::ShapePen;
/// use skrifa::{FontRef, MetadataProvider, instance::{LocationRef, Size}, outline::DrawSettings};
///
/// # let data = std::fs::read("MyFont.ttf")?;
/// let font = FontRef::new(&data)?;
/// for (id, outline) in font.outline_glyphs().iter() {
///     let mut pen = ShapePen::new(1.0);
///     outline.draw(DrawSettings::unhinted(Size::new(32.0), LocationRef::default()), &mut pen)?;
///     println!("{id}: {} contours", pen.into_shape().contours.len());
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub struct ShapePen(Builder);

impl ShapePen {
    /// Multiplies every coordinate with `scale`.
    pub fn new(scale: f64) -> Self {
        ShapePen(Builder::new(scale))
    }

    pub fn into_shape(self) -> Shape {
        self.0.into_shape()
    }
}

impl Default for ShapePen {
    fn default() -> Self {
        Self::new(1.0)
    }
}

impl OutlinePen for ShapePen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.start_contour(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quadratic(cx0, cy0, x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic(cx0, cy0, cx1, cy1, x, y);
    }
    fn close(&mut self) {
        self.0.end_contour();
    }
}
