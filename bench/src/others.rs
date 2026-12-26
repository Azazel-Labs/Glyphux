//! The other libraries behind the bench's interfaces.
use bymsdfgen_core as by;
use bymsdfgen_core::generator as by_gen;
use fdsm::bezier::{Point as FPoint, Segment as FSegment, scanline::FillRule};
use fdsm::color::Color;
use fdsm::correct_error::{ErrorCorrectionConfig, correct_error_msdf, correct_error_mtsdf};
use fdsm::generate::{generate_msdf, generate_mtsdf, generate_sdf};
use fdsm::render::correct_sign_msdf;
use fdsm::shape::{ColoredSegment, Shape as FShape, TContour};
use fdsm::transform::Transform;
use image::{ImageBuffer, Luma, Rgb, RgbImage, Rgba};
use ttf_parser::Face;

use crate::contest::{Field, FieldLib, FieldTask, Generate, Mode, OpenFont, Worker};
use crate::outline::{Grid, Outline, PADDING_PX, Point, RANGE_PX, Segment};

pub fn to_u8(data: &[f32]) -> Vec<u8> {
    data.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect()
}

fn face(data: &'static [u8]) -> Face<'static> {
    Face::parse(data, 0).unwrap()
}

/// A glyph's box from its font, in em.
fn glyph_box(face: &Face<'_>, id: ttf_parser::GlyphId) -> Option<[f64; 4]> {
    let b = face.glyph_bounding_box(id)?;
    let em = f64::from(face.units_per_em());
    Some([b.x_min, b.y_min, b.x_max, b.y_max].map(|v| f64::from(v) / em))
}

// fdsm

pub struct Fdsm;

impl FieldLib for Fdsm {
    fn name(&self) -> &'static str {
        "fdsm"
    }
    fn supports(&self, task: &FieldTask) -> bool {
        !task.overlap
    }
    fn load<'a>(&self, outlines: &[Outline], grids: &'a [Grid], task: &FieldTask) -> Generate<'a> {
        // fdsm wants its shapes in texels, so they are moved there up front, untimed.
        let shapes: Vec<_> = outlines
            .iter()
            .zip(grids)
            .map(|(o, g)| {
                let p = |p: Point| FPoint::new((p[0] - g.origin[0]) * g.scale, (p[1] - g.origin[1]) * g.scale);
                let segment = |s: &Segment| match *s {
                    Segment::Line(a, b) => FSegment::line(p(a), p(b)),
                    Segment::Quad(a, b, c) => FSegment::quad(p(a), p(b), p(c)),
                    Segment::Cubic(a, b, c, d) => FSegment::cubic(p(a), p(b), p(c), p(d)),
                };
                let mut plain = FShape::default();
                let mut colored = FShape::default();
                for c in &o.contours {
                    plain.contours.push(TContour {
                        segments: c.iter().map(|(s, _)| segment(s)).collect(),
                    });
                    colored.contours.push(TContour {
                        segments: c
                            .iter()
                            .map(|(s, color)| ColoredSegment {
                                segment: segment(s),
                                color: Color::new(*color),
                            })
                            .collect(),
                    });
                }
                (plain, colored)
            })
            .collect();
        let (mode, correct) = (task.mode, task.correct);
        Box::new(move |i| {
            let (plain, colored) = &shapes[i];
            let (w, h) = (grids[i].w as u32, grids[i].h as u32);
            let config = ErrorCorrectionConfig::default();
            match mode {
                Mode::Sdf => {
                    let mut out = ImageBuffer::<Luma<f32>, Vec<f32>>::new(w, h);
                    generate_sdf(&plain.prepare(), RANGE_PX, &mut out);
                    out.into_raw()
                }
                Mode::Msdf => {
                    let mut out = ImageBuffer::<Rgb<f32>, Vec<f32>>::new(w, h);
                    let prepared = colored.prepare();
                    generate_msdf(&prepared, RANGE_PX, &mut out);
                    if correct {
                        correct_error_msdf(&mut out, colored, &prepared, RANGE_PX, &config);
                    }
                    out.into_raw()
                }
                Mode::Mtsdf => {
                    let mut out = ImageBuffer::<Rgba<f32>, Vec<f32>>::new(w, h);
                    let prepared = colored.prepare();
                    generate_mtsdf(&prepared, RANGE_PX, &mut out);
                    if correct {
                        correct_error_mtsdf(&mut out, colored, &prepared, RANGE_PX, &config);
                    }
                    out.into_raw()
                }
            }
        })
    }
}

/// The steps of fdsm's README, with its error correction or (as the README has it) without.
pub struct FdsmFont {
    face: Face<'static>,
    correct: bool,
}

impl FdsmFont {
    pub fn open(data: &'static [u8], correct: bool) -> Box<dyn OpenFont> {
        Box::new(FdsmFont {
            face: face(data),
            correct,
        })
    }
}

impl OpenFont for FdsmFont {
    fn worker(&self) -> Worker<'_> {
        Box::new(|c, px| {
            let id = self.face.glyph_index(c)?;
            let mut shape = fdsm_ttf_parser::load_shape_from_face(&self.face, id)?;
            let grid = Grid::around(glyph_box(&self.face, id)?, px);
            let to_texels = nalgebra::Similarity2::new(
                nalgebra::Vector2::new(-grid.origin[0] * px, -grid.origin[1] * px),
                0.0,
                px / f64::from(self.face.units_per_em()),
            );
            shape.transform(&nalgebra::convert(to_texels));
            let colored = FShape::edge_coloring_simple(shape, 0.03, 69_441_337_420);
            let prepared = colored.prepare();
            let (w, h) = (grid.w as u32, grid.h as u32);
            let data = if self.correct {
                let mut out = ImageBuffer::<Rgb<f32>, Vec<f32>>::new(w, h);
                generate_msdf(&prepared, RANGE_PX, &mut out);
                let config = ErrorCorrectionConfig::default();
                correct_error_msdf(&mut out, &colored, &prepared, RANGE_PX, &config);
                correct_sign_msdf(&mut out, &prepared, FillRule::Nonzero);
                to_u8(out.as_raw())
            } else {
                let mut out = RgbImage::new(w, h);
                generate_msdf(&prepared, RANGE_PX, &mut out);
                correct_sign_msdf(&mut out, &prepared, FillRule::Nonzero);
                out.into_raw()
            };
            Some(Field::new(&grid, data, false))
        })
    }
}

// bymsdfgen

fn by_shape(outline: &Outline) -> by::Shape {
    let v = |p: Point| by::Vector2::new(p[0], p[1]);
    let mut shape = by::Shape::new();
    for contour in &outline.contours {
        let c = shape.add_contour_mut();
        for (s, color) in contour {
            let edge = match *s {
                Segment::Line(a, b) => by::EdgeSegment::line(v(a), v(b)),
                Segment::Quad(a, b, c) => by::EdgeSegment::quadratic(v(a), v(b), v(c)),
                Segment::Cubic(a, b, c, d) => by::EdgeSegment::cubic(v(a), v(b), v(c), v(d)),
            };
            c.add_edge_colored(edge, by::EdgeColor::from_bits(*color));
        }
    }
    shape
}

fn by_transform(g: &Grid) -> by_gen::SdfTransformation {
    by_gen::SdfTransformation::new(
        by_gen::Projection::new(
            by::Vector2::splat(g.scale),
            by::Vector2::new(-g.origin[0], -g.origin[1]),
        ),
        by_gen::DistanceMapping::from_range(by::Range::symmetric(g.range())),
    )
}

pub struct Bymsdfgen;

impl FieldLib for Bymsdfgen {
    fn name(&self) -> &'static str {
        "bymsdfgen"
    }
    fn supports(&self, _: &FieldTask) -> bool {
        true
    }
    fn load<'a>(&self, outlines: &[Outline], grids: &'a [Grid], task: &FieldTask) -> Generate<'a> {
        let shapes: Vec<_> = outlines.iter().map(by_shape).collect();
        let mut config = by_gen::MsdfGeneratorConfig {
            overlap_support: task.overlap,
            ..Default::default()
        };
        if !task.correct {
            config.error_correction.mode = by_gen::ErrorCorrectionMode::Disabled;
        }
        let mode = task.mode;
        Box::new(move |i| {
            let (g, shape, t) = (&grids[i], &shapes[i], by_transform(&grids[i]));
            match mode {
                Mode::Sdf => {
                    let mut out = by::Bitmap::<f32, 1>::new(g.w, g.h);
                    let config = by_gen::GeneratorConfig {
                        overlap_support: config.overlap_support,
                    };
                    by_gen::generate_sdf(&mut out, shape, &t, &config);
                    out.data().to_vec()
                }
                Mode::Msdf => {
                    let mut out = by::Bitmap::<f32, 3>::new(g.w, g.h);
                    by_gen::generate_msdf(&mut out, shape, &t, &config);
                    out.data().to_vec()
                }
                Mode::Mtsdf => {
                    let mut out = by::Bitmap::<f32, 4>::new(g.w, g.h);
                    by_gen::generate_mtsdf(&mut out, shape, &t, &config);
                    out.data().to_vec()
                }
            }
        })
    }
}

/// The steps of bymsdfgen's command line tool, which are those of msdfgen's: the scanline pass
/// fixes the signs, and error correction follows it.
pub struct BymsdfgenFont(Face<'static>);

impl BymsdfgenFont {
    pub fn open(data: &'static [u8]) -> Box<dyn OpenFont> {
        Box::new(BymsdfgenFont(face(data)))
    }
}

impl OpenFont for BymsdfgenFont {
    fn worker(&self) -> Worker<'_> {
        Box::new(|c, px| {
            let mut shape = by_shape(&Outline::load(&self.0, c)?);
            shape.normalize();
            by::coloring::edge_coloring_simple(&mut shape, 3.0, 0);
            let b = shape.get_bounds(0.0);
            let grid = Grid::around([b.l, b.b, b.r, b.t], px);
            let t = by_transform(&grid);
            let mut config = by_gen::MsdfGeneratorConfig::default();
            config.error_correction.mode = by_gen::ErrorCorrectionMode::Disabled;
            let mut out = by::Bitmap::<f32, 3>::new(grid.w, grid.h);
            by_gen::generate_msdf(&mut out, &shape, &t, &config);
            let rule = by::FillRule::NonZero;
            by::raster::distance_sign_correction_multi(&mut out, &shape, &t.projection, 0.5, rule);
            config = Default::default();
            config.error_correction.distance_check_mode = by_gen::DistanceCheckMode::DoNotCheckDistance;
            by::correction::msdf_error_correction(&mut out, &shape, &t, &config);
            Some(Field::new(&grid, to_u8(out.data()), false))
        })
    }
}

// fontdf

pub struct Fontdf(skrifa::FontRef<'static>);

impl Fontdf {
    pub fn open(data: &'static [u8]) -> Box<dyn OpenFont> {
        Box::new(Fontdf(skrifa::FontRef::new(data).unwrap()))
    }
}

impl OpenFont for Fontdf {
    fn worker(&self) -> Worker<'_> {
        let generator = fontdf::MsdfGenerator::new();
        Box::new(move |c, px| {
            let mut shape = fontdf::SkrifaShape::from_char(&self.0, c)?.into_shape_scaled(1.0);
            let b = shape.bounds();
            let grid = Grid::around([b.min.x, b.min.y, b.max.x, b.max.y].map(f64::from), px);
            let config = fontdf::MsdfConfig::new(grid.w as u32, grid.h as u32)
                // fontdf's range is what others call half the range.
                .with_range((RANGE_PX / 2.0) as f32)
                .with_scale(px as f32)
                .with_translate((-grid.origin[0] * px) as f32, (-grid.origin[1] * px) as f32);
            let out = generator.generate(&mut shape, &config);
            Some(Field::new(&grid, out.bitmap.into_data(), true))
        })
    }
}

// msdf_font

pub struct MsdfFont(Face<'static>);

impl MsdfFont {
    pub fn open(data: &'static [u8]) -> Box<dyn OpenFont> {
        Box::new(MsdfFont(face(data)))
    }
}

impl OpenFont for MsdfFont {
    fn worker(&self) -> Worker<'_> {
        Box::new(|c, px| {
            let mut glyph = msdf_font::GlyphBuilder::new(&self.0)
                .px_size(px as u32)
                .px_range(RANGE_PX as u32)
                .build(c)?;
            let out = glyph.msdf(3.0, true);
            let em = f64::from(self.0.units_per_em());
            let grid = Grid {
                w: out.width,
                h: out.height,
                origin: glyph.data.plane_bounds.min.map(|v| f64::from(v) / em),
                scale: px,
            };
            Some(Field::new(&grid, out.bytes().to_vec(), true))
        })
    }
}

// klyff_msdf

pub struct Klyff(klyff_msdf::skrifa::FontRef<'static>);

impl Klyff {
    pub fn open(data: &'static [u8]) -> Box<dyn OpenFont> {
        Box::new(Klyff(klyff_msdf::skrifa::FontRef::new(data).unwrap()))
    }
}

impl OpenFont for Klyff {
    fn worker(&self) -> Worker<'_> {
        use klyff_msdf::skrifa::MetadataProvider;
        let mut generator = klyff_msdf::MsdfGenerator::new();
        Box::new(move |c, px| {
            let id = self.0.charmap().map(c)?;
            let provider = klyff_msdf::SkrifaOutlineProvider::new(self.0.clone(), id);
            let mut glyph = generator.read_glyph(&provider).ok()?;
            let size = [glyph.width_em(), glyph.height_em()].map(f64::from);
            let min = [glyph.min_x_em(), glyph.min_y_em()].map(f64::from);
            let inner = size.map(|s| (s * px).ceil() as usize);
            let pad = PADDING_PX as usize;
            let region = klyff_msdf::AtlasRegionSize {
                inner_width: inner[0],
                inner_height: inner[1],
                padding_x: pad,
                padding_y: pad,
            };
            let data = glyph
                .generate_msdf(region, klyff_msdf::MsdfPixelFormat::PackedRgb8)
                .to_vec();
            // It stretches a glyph to whole texels.
            let scale = [0, 1].map(|i| inner[i] as f64 / size[i]);
            Some(Field {
                w: region.total_width(),
                h: region.total_height(),
                data,
                top_down: true,
                origin: [0, 1].map(|i| min[i] - PADDING_PX / scale[i]),
                scale,
            })
        })
    }
}
