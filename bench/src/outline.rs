//! Outlines that belong to no contender: read with ttf-parser, 1 em = 1 unit, y up.
use ttf_parser::{Face, OutlineBuilder};

pub type Point = [f64; 2];

/// Distance covered by the 0 to 1 range of every field, in texels.
pub const RANGE_PX: f64 = 4.0;
/// Texels around the glyph's box.
pub const PADDING_PX: f64 = 4.0;

#[derive(Clone, Copy)]
pub enum Segment {
    Line(Point, Point),
    Quad(Point, Point, Point),
    Cubic(Point, Point, Point, Point),
}

impl Segment {
    pub fn at(&self, t: f64) -> Point {
        let mix = |w: &[f64], p: &[Point]| [0, 1].map(|i| w.iter().zip(p).map(|(w, p)| w * p[i]).sum::<f64>());
        let s = 1.0 - t;
        match *self {
            Segment::Line(a, b) => mix(&[s, t], &[a, b]),
            Segment::Quad(a, b, c) => mix(&[s * s, 2.0 * s * t, t * t], &[a, b, c]),
            Segment::Cubic(a, b, c, d) => mix(&[s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t], &[a, b, c, d]),
        }
    }
}

/// A contour's edges, each with the color channels it draws in (1 = red, 2 = green, 4 = blue).
pub type Contour = Vec<(Segment, u8)>;

pub struct Outline {
    pub contours: Vec<Contour>,
}

impl Outline {
    pub fn load(face: &Face<'_>, c: char) -> Option<Self> {
        let mut b = Builder {
            contours: Vec::new(),
            start: [0.0; 2],
            last: [0.0; 2],
            unit: 1.0 / f64::from(face.units_per_em()),
        };
        face.outline_glyph(face.glyph_index(c)?, &mut b)?;
        b.contours.retain(|c| !c.is_empty());
        (!b.contours.is_empty()).then_some(Outline { contours: b.contours })
    }

    /// The outline as fine polygons, for the referee.
    pub fn polygons(&self) -> Vec<Vec<Point>> {
        const STEPS: usize = 48;
        self.contours
            .iter()
            .map(|contour| {
                contour
                    .iter()
                    .flat_map(|(s, _)| {
                        let steps = if matches!(s, Segment::Line(..)) { 1 } else { STEPS };
                        (0..steps).map(move |i| s.at(i as f64 / steps as f64))
                    })
                    .collect()
            })
            .collect()
    }

    /// The same edges, colored and oriented once by Glyphux (as msdfgen would: the bench checks
    /// that the fields agree), so that every contender starts from identical input.
    pub fn colored(&self) -> Self {
        let mut shape = crate::current::shape(self);
        shape.normalize();
        shape.orient_contours(glyphux::FillRule::NonZero);
        glyphux::edge_coloring_simple(&mut shape, glyphux::DEFAULT_ANGLE_THRESHOLD, 0);
        let p = |v: glyphux::Vec2| [v.x, v.y];
        let contours = shape.contours.iter().map(|c| {
            c.edges
                .iter()
                .map(|e| {
                    let s = match e.segment {
                        glyphux::Segment::Linear([a, b]) => Segment::Line(p(a), p(b)),
                        glyphux::Segment::Quadratic([a, b, c]) => Segment::Quad(p(a), p(b), p(c)),
                        glyphux::Segment::Cubic([a, b, c, d]) => Segment::Cubic(p(a), p(b), p(c), p(d)),
                    };
                    (s, e.color.0)
                })
                .collect()
        });
        Outline {
            contours: contours.collect(),
        }
    }
}

struct Builder {
    contours: Vec<Contour>,
    start: Point,
    last: Point,
    unit: f64,
}

impl Builder {
    fn point(&self, x: f32, y: f32) -> Point {
        [f64::from(x) * self.unit, f64::from(y) * self.unit]
    }
    fn push(&mut self, s: Segment, end: Point) {
        self.contours.last_mut().unwrap().push((s, 7));
        self.last = end;
    }
}

impl OutlineBuilder for Builder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.point(x, y);
        self.last = self.start;
        self.contours.push(Vec::new());
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.point(x, y);
        if p != self.last {
            self.push(Segment::Line(self.last, p), p);
        }
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, p) = (self.point(x1, y1), self.point(x, y));
        self.push(Segment::Quad(self.last, a, p), p);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, p) = (self.point(x1, y1), self.point(x2, y2), self.point(x, y));
        self.push(Segment::Cubic(self.last, a, b, p), p);
    }
    fn close(&mut self) {
        if self.last != self.start {
            self.push(Segment::Line(self.last, self.start), self.start);
        }
    }
}

/// Where a field's texels lie: texel (u, v), v up, covers `origin + [u, v] / scale`.
#[derive(Clone, Copy)]
pub struct Grid {
    pub w: usize,
    pub h: usize,
    pub origin: Point,
    /// Texels per em.
    pub scale: f64,
}

impl Grid {
    /// The grid for a glyph with this box (left, bottom, right, top, in em).
    pub fn around([l, b, r, t]: [f64; 4], scale: f64) -> Self {
        let side = |d: f64| (d * scale + 2.0 * PADDING_PX).ceil() as usize;
        Grid {
            w: side(r - l),
            h: side(t - b),
            origin: [l - PADDING_PX / scale, b - PADDING_PX / scale],
            scale,
        }
    }
    /// The range in em.
    pub fn range(&self) -> f64 {
        RANGE_PX / self.scale
    }
}
