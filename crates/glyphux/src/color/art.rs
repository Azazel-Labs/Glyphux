//! A font's own artwork for a glyph, emoji most of all: COLR shapes with every paint, clip and
//! blend mode the format has, or the picture a font holds for it (Apple's `sbix`, Google's older
//! `CBDT`). [`ColorArt::render`] draws either to pixels.
//!
//! [`super::ColorField`] draws at any size from one texture, but only some artwork fits it. This
//! takes all of it, a size at a time.

use super::{Affine, ColorError, ColorLine, ColorStop, Extend, FontPalette, paints, premultiply};
use crate::io::decode_png;
use crate::io::font::{Font, ttf_parser};
use crate::io::png::encode_png;
use crate::sort::Sort as _;
use crate::{Bounds, Contour, Edge, Segment, Shape, Vec2};
use ttf_parser::colr::{self, CompositeMode, Painter};
use ttf_parser::cpal;

mod render;
mod sbix;
mod svg;

/// A glyph's artwork, in em with the origin on the baseline and y up.
#[derive(Clone, Debug)]
pub enum ColorArt {
    Shapes(ColorShapes),
    Picture(ColorPicture),
}

/// COLR artwork, as steps to draw in order.
#[derive(Clone, Debug)]
pub struct ColorShapes {
    pub steps: Vec<ArtStep>,
    /// Holds everything the steps draw.
    pub bounds: Bounds,
    /// Whether any color in it is the text's own, given as `foreground`.
    pub uses_foreground: bool,
}

/// A picture of a glyph, as its font holds it.
#[derive(Clone, Debug)]
pub struct ColorPicture {
    pub png: Vec<u8>,
    /// Pixels in an em.
    pub ppem: f64,
    /// The picture's bottom left corner, in em right of and above the glyph's origin.
    pub origin: [f64; 2],
}

#[derive(Clone, Debug)]
pub enum ArtStep {
    /// Keeps what follows inside a shape (nonzero winding), and inside the clips before it.
    PushClip(Shape),
    PopClip,
    /// Paints all the clips let through.
    Fill(ArtPaint),
    /// Collects what follows on a clear layer, blended over what is below at its `PopGroup`.
    PushGroup(CompositeMode),
    PopGroup,
}

/// What fills a shape. Colors are sRGB with straight alpha; `inverse` takes a point of the glyph
/// to the paint's own space.
#[derive(Clone, Debug, PartialEq)]
pub enum ArtPaint {
    Solid([f32; 4]),
    /// Along `direction` from `origin`, where a length of `1 / |direction|` is the whole line.
    Linear {
        inverse: Affine,
        origin: Vec2,
        direction: Vec2,
        line: ColorLine,
    },
    /// Between two circles.
    Radial {
        inverse: Affine,
        center: [Vec2; 2],
        radius: [f64; 2],
        line: ColorLine,
    },
    /// Around `center`, by the angle in degrees, counterclockwise from the right.
    Sweep {
        inverse: Affine,
        center: Vec2,
        angle: [f64; 2],
        line: ColorLine,
    },
}

/// A glyph drawn to pixels: premultiplied sRGB RGBA8, rows from top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorImage {
    /// The top left pixel's place from the glyph's origin, y down.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl ColorArt {
    /// Whether any color in it is the text's own.
    pub fn uses_foreground(&self) -> bool {
        matches!(self, Self::Shapes(s) if s.uses_foreground)
    }

    /// Draws it at `ppem` pixels per em, leaning right by `skew` (a pixel for each pixel up).
    /// Gradients and blending run in sRGB, as in browsers. `None` for a glyph that draws
    /// nothing, a damaged picture, or an image over 4096 pixels a side.
    pub fn render(&self, ppem: f64, skew: f64) -> Option<ColorImage> {
        match self {
            Self::Shapes(s) => render::shapes(s, ppem, skew),
            Self::Picture(p) => render::picture(p, ppem, skew),
        }
    }

    /// The artwork as a picture of `ppem` pixels per em, to keep or send without its font; a picture
    /// stays as it is. `None` where [`Self::render`] is.
    pub fn to_picture(&self, ppem: f64) -> Option<ColorPicture> {
        if let Self::Picture(p) = self {
            return Some(p.clone());
        }
        let image = self.render(ppem, 0.0)?;
        // PNG holds straight alpha.
        let straight: Vec<u8> = image
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|c| {
                let a = u32::from(c[3]);
                let part = |v: u8| ((u32::from(v) * 255 + a / 2) / a.max(1)).min(255) as u8;
                [part(c[0]), part(c[1]), part(c[2]), c[3]]
            })
            .collect();
        let bottom = f64::from(-image.y) - f64::from(image.height);
        Some(ColorPicture {
            png: encode_png(image.width, image.height, 4, &straight),
            ppem,
            origin: [f64::from(image.x) / ppem, bottom / ppem],
        })
    }
}

impl ColorPicture {
    /// The picture's width, height and straight-alpha sRGB RGBA8 pixels; `None` if it is damaged.
    pub fn decode(&self) -> Option<(u32, u32, Vec<u8>)> {
        decode_png(&self.png)
    }
}

impl Font<'_> {
    /// Whether the font draws glyphs in color, by shapes or pictures. (It may not for every glyph.)
    pub fn has_color(&self) -> bool {
        let t = self.face().tables();
        t.colr.is_some() || t.svg.is_some() || t.sbix.is_some() || t.cbdt.is_some()
    }

    /// A glyph's color artwork by shaped glyph id: its COLR or SVG shapes, else its largest picture.
    /// `palette` picks among the font's color sets (0 when it says nothing) and `foreground` is
    /// the text's sRGB color, for the few glyphs that use it. A glyph without color artwork is a
    /// [`ColorError::Unsupported`]: draw its outline.
    pub fn color_art(&self, id: u16, palette: u16, foreground: [u8; 4]) -> Result<ColorArt, ColorError> {
        self.art(id, Colors::Own(palette), foreground)
    }

    /// [`Self::color_art`] in colors that needn't be the font's. Make it of as many
    /// colors as the font's have ([`Self::palette`]): a glyph that asks for one past the last is
    /// drawn without it, or is an error. Pictures have colors of their own whatever it is.
    pub fn color_art_in(&self, id: u16, palette: &FontPalette, foreground: [u8; 4]) -> Result<ColorArt, ColorError> {
        self.art(id, Colors::Given(palette), foreground)
    }

    fn art(&self, id: u16, palette: Colors<'_>, foreground: [u8; 4]) -> Result<ColorArt, ColorError> {
        let face = self.face();
        let glyph = ttf_parser::GlyphId(id);
        if face.is_color_glyph(glyph) {
            let mut shapes = self.color_shapes(id, palette, foreground)?;
            // Only the parser sees which colors are the text's: they are the ones that change.
            let [r, g, b, a] = foreground;
            let other = self.color_shapes(id, palette, [!r, !g, !b, a])?;
            shapes.uses_foreground = !shapes.fills().eq(other.fills());
            return Ok(ColorArt::Shapes(shapes));
        }
        if let Some(art) = svg::art(self, id, palette, foreground) {
            return Ok(art);
        }
        // Bitmaps that are not PNG are black and white, for small sizes: not artwork.
        let image = face
            .glyph_raster_image(glyph, u16::MAX)
            .filter(|i| i.format == ttf_parser::RasterImageFormat::PNG && i.pixels_per_em > 0);
        let Some(image) = image else {
            return sbix::picture(face, id)
                .map(|p| ColorArt::Picture(p.scaled(self.enlarged())))
                .ok_or(ColorError::Unsupported("glyph has no color artwork"));
        };
        let ppem = f64::from(image.pixels_per_em);
        let picture = ColorPicture {
            png: image.data.to_vec(),
            ppem,
            origin: [image.x, image.y].map(|v| f64::from(v) / ppem),
        };
        Ok(ColorArt::Picture(picture.scaled(self.enlarged())))
    }

    fn color_shapes(&self, id: u16, colors: Colors<'_>, foreground: [u8; 4]) -> Result<ColorShapes, ColorError> {
        let face = self.face();
        let (table, palette) = match colors {
            Colors::Own(palette) => {
                if face.color_palettes().is_none_or(|n| palette >= n.get()) {
                    return Err(ColorError::Invalid("palette index"));
                }
                (face.tables().colr, palette)
            }
            Colors::Given(palette) => {
                let shapes = face.raw_face().table(ttf_parser::Tag::from_bytes(b"COLR"));
                let colors = cpal::Table::parse(palette.table());
                (colors.zip(shapes).and_then(|(c, s)| colr::Table::parse(c, s)), 0)
            }
        };
        let table = table.ok_or(ColorError::Invalid("COLR table"))?;
        let em = self.enlarged() / f64::from(face.units_per_em());
        let mut reader = Reader {
            font: self,
            palette,
            transform: Affine([em, 0.0, 0.0, 0.0, em, 0.0]),
            transforms: Vec::new(),
            pending: None,
            work: 0,
            drawn: Drawn::default(),
            error: None,
        };
        let [r, g, b, a] = foreground;
        let foreground = ttf_parser::RgbaColor::new(r, g, b, a);
        let coords = face.variation_coordinates();
        if paints::too_many(face, id) {
            return Err(ColorError::Invalid("too many paints"));
        }
        let done = table.paint(ttf_parser::GlyphId(id), palette, &mut reader, coords, foreground);
        if let Some(error) = reader.error {
            return Err(error);
        }
        done.ok_or(ColorError::Invalid("malformed COLR paint graph"))?;
        Ok(reader.drawn.shapes(false))
    }
}

impl ColorPicture {
    /// The picture drawn `by` times as big.
    fn scaled(self, by: f64) -> ColorPicture {
        ColorPicture {
            ppem: self.ppem / by,
            origin: self.origin.map(|v| v * by),
            ..self
        }
    }
}

impl ColorShapes {
    fn fills(&self) -> impl Iterator<Item = &ArtPaint> {
        self.steps.iter().filter_map(|s| match s {
            ArtStep::Fill(p) => Some(p),
            _ => None,
        })
    }
}

/// Where the colors a glyph has by number come from.
#[derive(Clone, Copy)]
enum Colors<'p> {
    /// The font's palette of this index.
    Own(u16),
    Given(&'p FontPalette),
}

/// Left, bottom, right, top.
type Rect = [f64; 4];

struct Reader<'f, 'a> {
    font: &'f Font<'a>,
    palette: u16,
    /// Font units, through the transforms around the current paint, to em.
    transform: Affine,
    transforms: Vec<Affine>,
    /// An outline waiting to be a clip.
    pending: Option<Shape>,
    /// What the outlines came to so far.
    work: usize,
    drawn: Drawn,
    error: Option<ColorError>,
}

/// Steps so far, and the box they draw in.
#[derive(Default)]
struct Drawn {
    steps: Vec<ArtStep>,
    /// What each clip and those around it let through at most, innermost last.
    clips: Vec<Rect>,
    bounds: Option<Rect>,
}

impl Drawn {
    fn clip(&mut self, shape: Shape) {
        let b = shape.bounds();
        // An empty shape's bounds are inside out, so nothing shows through it.
        let o = self.clips.last().unwrap_or(&[f64::MIN, f64::MIN, f64::MAX, f64::MAX]);
        let rect = [b.left.max(o[0]), b.bottom.max(o[1]), b.right.min(o[2]), b.top.min(o[3])];
        self.clips.push(rect);
        self.steps.push(ArtStep::PushClip(shape));
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
        self.steps.push(ArtStep::PopClip);
    }

    /// Paints what the clips let through, of which there must be one.
    fn fill(&mut self, paint: ArtPaint) -> Result<(), ColorError> {
        let r = self
            .clips
            .last()
            .ok_or(ColorError::Invalid("paint without an outline"))?;
        if r[0] < r[2] && r[1] < r[3] {
            let b = self.bounds.unwrap_or(*r);
            self.bounds = Some([b[0].min(r[0]), b[1].min(r[1]), b[2].max(r[2]), b[3].max(r[3])]);
            self.steps.push(ArtStep::Fill(paint));
        }
        Ok(())
    }

    fn shapes(self, uses_foreground: bool) -> ColorShapes {
        let [left, bottom, right, top] = self.bounds.unwrap_or_default();
        ColorShapes {
            steps: self.steps,
            bounds: Bounds {
                left,
                bottom,
                right,
                top,
            },
            uses_foreground,
        }
    }
}

fn color(c: ttf_parser::RgbaColor) -> [f32; 4] {
    [c.red, c.green, c.blue, c.alpha].map(|v| f32::from(v) / 255.0)
}

fn point(x: f32, y: f32) -> Vec2 {
    Vec2::new(f64::from(x), f64::from(y))
}

/// `None` for a line that draws nothing.
fn line(stops: impl Iterator<Item = colr::ColorStop>, extend: colr::GradientExtend) -> Option<ColorLine> {
    let mut stops: Vec<_> = stops
        .map(|s| ColorStop {
            offset: f64::from(s.stop_offset),
            color: color(s.color),
        })
        .collect();
    stops.order_by(|a, b| a.offset.total_cmp(&b.offset));
    let extend = match extend {
        colr::GradientExtend::Pad => Extend::Pad,
        colr::GradientExtend::Repeat => Extend::Repeat,
        colr::GradientExtend::Reflect => Extend::Reflect,
    };
    let span = stops.last()?.offset - stops[0].offset;
    (extend == Extend::Pad || span > 0.0).then_some(ColorLine { stops, extend })
}

impl Reader<'_, '_> {
    /// The paint in em, or `None` for one that draws nothing.
    fn read(&self, paint: colr::Paint<'_>) -> Option<ArtPaint> {
        let coords = self.font.face().variation_coordinates();
        let inverse = self.transform.inverse().ok();
        Some(match paint {
            colr::Paint::Solid(c) => ArtPaint::Solid(color(c)),
            colr::Paint::LinearGradient(g) => {
                // Each color runs along the line from p0 to p2, so it may lean.
                let origin = point(g.x0, g.y0);
                let (a, b) = (point(g.x1, g.y1) - origin, point(g.x2, g.y2) - origin);
                let across = Vec2::new(b.y, -b.x);
                let direction = across / across.dot(a);
                if !super::finite_point(direction) {
                    return None;
                }
                ArtPaint::Linear {
                    inverse: inverse?,
                    origin,
                    direction,
                    line: line(g.stops(self.palette, coords), g.extend)?,
                }
            }
            colr::Paint::RadialGradient(g) => ArtPaint::Radial {
                inverse: inverse?,
                center: [point(g.x0, g.y0), point(g.x1, g.y1)],
                radius: [f64::from(g.r0), f64::from(g.r1)],
                line: line(g.stops(self.palette, coords), g.extend)?,
            },
            colr::Paint::SweepGradient(g) => ArtPaint::Sweep {
                inverse: inverse?,
                center: point(g.center_x, g.center_y),
                // Stored in half turns, less one.
                angle: [g.start_angle, g.end_angle].map(|a| (f64::from(a) + 1.0) * 180.0),
                line: line(g.stops(self.palette, coords), g.extend)?,
            },
        })
    }
}

impl<'a> Painter<'a> for Reader<'_, '_> {
    fn outline_glyph(&mut self, glyph: ttf_parser::GlyphId) {
        if self.error.is_some() {
            return;
        }
        let Ok((mut glyph, work)) = self.font.glyph_and_work(glyph.0) else {
            self.error = Some(ColorError::Invalid("outline glyph index"));
            return;
        };
        self.work += glyph.shape.contours.iter().map(|c| c.edges.len()).sum::<usize>() + work as usize;
        if self.work > paints::MOST_WORK {
            self.error = Some(ColorError::Invalid("outlines of too many parts"));
            return;
        }
        let scale = self.font.metrics().em_size / f64::from(self.font.face().units_per_em());
        for edge in glyph.shape.contours.iter_mut().flat_map(|c| &mut c.edges) {
            let points: &mut [Vec2] = match &mut edge.segment {
                Segment::Linear(p) => p,
                Segment::Quadratic(p) => p,
                Segment::Cubic(p) => p,
            };
            for p in points {
                *p = self.transform.apply(*p / scale);
            }
        }
        self.pending = Some(glyph.shape);
    }

    fn paint(&mut self, paint: colr::Paint<'a>) {
        // COLRv0 paints an outline without making it a clip first.
        let own = self.pending.take();
        let clipped = own.is_some();
        if let Some(shape) = own {
            self.drawn.clip(shape);
        }
        if let Some(paint) = self.read(paint)
            && let Err(e) = self.drawn.fill(paint)
        {
            self.error = Some(e);
        }
        if clipped {
            self.pop_clip();
        }
    }

    fn push_clip(&mut self) {
        match self.pending.take() {
            Some(shape) => self.drawn.clip(shape),
            None => self.error = Some(ColorError::Invalid("clip without outline")),
        }
    }

    fn push_clip_box(&mut self, b: colr::ClipBox) {
        let corners = [
            (b.x_min, b.y_min),
            (b.x_max, b.y_min),
            (b.x_max, b.y_max),
            (b.x_min, b.y_max),
        ]
        .map(|(x, y)| self.transform.apply(point(x, y)));
        let mut contour = Contour::new();
        for i in 0..4 {
            contour.add_edge(Edge::line(corners[i], corners[(i + 1) % 4]));
        }
        let mut shape = Shape::new();
        shape.add_contour(contour);
        self.drawn.clip(shape);
    }

    fn pop_clip(&mut self) {
        self.drawn.pop_clip();
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        self.drawn.steps.push(ArtStep::PushGroup(mode));
    }

    fn pop_layer(&mut self) {
        self.drawn.steps.push(ArtStep::PopGroup);
    }

    fn push_transform(&mut self, t: ttf_parser::Transform) {
        self.transforms.push(self.transform);
        self.transform = self
            .transform
            .compose(Affine([t.a, t.c, t.e, t.b, t.d, t.f].map(f64::from)));
    }

    fn pop_transform(&mut self) {
        if let Some(t) = self.transforms.pop() {
            self.transform = t;
        }
    }
}

impl ArtPaint {
    /// The color at a point of the glyph: premultiplied sRGB.
    pub fn evaluate(&self, p: Vec2) -> [f32; 4] {
        const CLEAR: [f32; 4] = [0.0; 4];
        match self {
            Self::Solid(c) => premultiply(*c),
            Self::Linear {
                inverse,
                origin,
                direction,
                line,
            } => line.evaluate((inverse.apply(p) - *origin).dot(*direction)),
            Self::Radial {
                inverse,
                center: [c0, c1],
                radius: [r0, r1],
                line,
            } => {
                // The largest t whose circle, between the two or past them, goes through the point.
                let (p, c, dr) = (inverse.apply(p) - *c0, *c1 - *c0, r1 - r0);
                let (qa, qb, qc) = (c.dot(c) - dr * dr, p.dot(c) + r0 * dr, p.dot(p) - r0 * r0);
                let roots = if qa.abs() <= 1e-9 * (c.dot(c) + dr * dr) {
                    [qc / (2.0 * qb); 2]
                } else {
                    let d = (qb * qb - qa * qc).sqrt();
                    let (s, t) = ((qb + d) / qa, (qb - d) / qa);
                    [s.max(t), s.min(t)]
                };
                // Outside every circle there is no root, which comes out as not a number.
                match roots.into_iter().find(|t| t.is_finite() && r0 + t * dr >= 0.0) {
                    Some(t) => line.evaluate(t),
                    None => CLEAR,
                }
            }
            Self::Sweep {
                inverse,
                center,
                angle: [start, end],
                line,
            } => {
                let p = inverse.apply(p) - *center;
                let angle = p.y.atan2(p.x).to_degrees().rem_euclid(360.0);
                if start != end {
                    line.evaluate((angle - start) / (end - start))
                } else if line.extend == Extend::Pad {
                    line.evaluate(if angle < *start {
                        f64::NEG_INFINITY
                    } else {
                        f64::INFINITY
                    })
                } else {
                    CLEAR
                }
            }
        }
    }
}
