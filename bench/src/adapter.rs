// Glyphux behind the bench's interfaces. Included twice: once for this commit, and once more
// (as `base`) when the workflow benches an older commit alongside it. `lib` is the crate.
use crate::contest::{Field, FieldLib, FieldTask, Generate, Mode, OpenFont, Worker};
use crate::outline::{self, Grid, Outline};
use lib::io::font::{Font, FontScaling};
use lib::{
    Bitmap, ColoringStrategy, Contour, DEFAULT_ANGLE_THRESHOLD, Edge, EdgeColor, ErrorCorrectionConfig, FillRule,
    GeneratorConfig, Projection, Range, Segment, Shape, Transform, Vec2,
};

pub fn shape(outline: &Outline) -> Shape {
    let v = |p: outline::Point| Vec2::new(p[0], p[1]);
    let mut shape = Shape::new();
    for contour in &outline.contours {
        let mut c = Contour::new();
        for (s, color) in contour {
            let segment = match *s {
                outline::Segment::Line(a, b) => Segment::Linear([v(a), v(b)]),
                outline::Segment::Quad(a, b, c) => Segment::Quadratic([v(a), v(b), v(c)]),
                outline::Segment::Cubic(a, b, c, d) => Segment::Cubic([v(a), v(b), v(c), v(d)]),
            };
            c.add_edge(Edge {
                segment,
                color: EdgeColor(*color),
            });
        }
        shape.add_contour(c);
    }
    shape
}

fn transform(grid: &Grid) -> Transform {
    Transform::new(
        Projection::uniform(grid.scale, Vec2::new(-grid.origin[0], -grid.origin[1])),
        Range::symmetric(grid.range()),
    )
}

pub struct Lib;

impl FieldLib for Lib {
    fn name(&self) -> &'static str {
        NAME
    }
    fn supports(&self, _: &FieldTask) -> bool {
        true
    }
    fn top_down(&self) -> bool {
        true
    }
    fn load<'a>(&self, outlines: &[Outline], grids: &'a [Grid], task: &FieldTask) -> Generate<'a> {
        let shapes: Vec<Shape> = outlines.iter().map(shape).collect();
        let mut config = GeneratorConfig::default()
            .with_threads(1)
            .with_overlap_support(task.overlap);
        if !task.correct {
            config = config.with_error_correction(ErrorCorrectionConfig::DISABLED);
        }
        let mode = task.mode;
        Box::new(move |i| {
            let (grid, shape) = (&grids[i], &shapes[i]);
            let (w, h, t) = (grid.w as u32, grid.h as u32, transform(grid));
            match mode {
                Mode::Sdf => {
                    let mut out = Bitmap::<1>::new(w, h);
                    lib::generate_sdf(&mut out, shape, &t, &config);
                    out.into_data()
                }
                Mode::Msdf => {
                    let mut out = Bitmap::<3>::new(w, h);
                    lib::generate_msdf(&mut out, shape, &t, &config);
                    out.into_data()
                }
                Mode::Mtsdf => {
                    let mut out = Bitmap::<4>::new(w, h);
                    lib::generate_mtsdf(&mut out, shape, &t, &config);
                    out.into_data()
                }
            }
        })
    }
}

/// Font to field with the steps and defaults of the `glyphux` command line tool, scanline sign
/// correction included, as in msdfgen's job.
pub struct FontJob(Font<'static>);

impl FontJob {
    pub fn open(data: &'static [u8]) -> Box<dyn OpenFont> {
        Box::new(FontJob(Font::from_bytes(data, 0, FontScaling::EmNormalized).unwrap()))
    }
}

impl OpenFont for FontJob {
    fn worker(&self) -> Worker<'_> {
        Box::new(|c, px| {
            let mut shape = self.0.glyph(c).ok()?.shape;
            shape.normalize();
            if shape.resolve_overlaps(FillRule::NonZero) {
                shape.normalize();
            }
            shape.orient_contours(FillRule::NonZero);
            lib::edge_coloring(&mut shape, ColoringStrategy::InkTrap, DEFAULT_ANGLE_THRESHOLD, 0);
            let b = shape.bounds();
            let grid = Grid::around([b.left, b.bottom, b.right, b.top], px);
            let mut out = Bitmap::<3>::new(grid.w as u32, grid.h as u32);
            let config = GeneratorConfig::default()
                .with_threads(1)
                .with_sign_correction(Some(FillRule::NonZero));
            lib::generate_msdf(&mut out, &shape, &transform(&grid), &config);
            Some(Field::new(&grid, out.to_u8(), true))
        })
    }
}
