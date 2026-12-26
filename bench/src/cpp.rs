//! msdfgen itself, through `cpp/shim.cpp`.
use ttf_parser::Face;

use crate::contest::{Field, FieldLib, FieldTask, Generate, OpenFont, Worker};
use crate::outline::{Grid, Outline, Segment};

#[repr(C)]
struct Edge {
    contour: i32,
    order: i32,
    color: i32,
    pad: i32,
    p: [f64; 8],
}

#[repr(C)]
struct Opaque([u8; 0]);

unsafe extern "C" {
    fn bench_shape_new(edges: *const Edge, count: usize) -> *mut Opaque;
    fn bench_shape_free(shape: *mut Opaque);
    fn bench_shape_prepare(shape: *mut Opaque, bounds: *mut f64);
    fn bench_generate(
        shape: *const Opaque,
        channels: i32,
        w: i32,
        h: i32,
        scale: f64,
        tx: f64,
        ty: f64,
        range: f64,
        overlap: i32,
        correct: i32,
        out: *mut f32,
    );
    fn bench_generate_like_cli(
        shape: *const Opaque,
        w: i32,
        h: i32,
        scale: f64,
        tx: f64,
        ty: f64,
        range: f64,
        scratch: *mut f32,
        out: *mut u8,
    );
}

struct Shape(*mut Opaque);

// Generating only reads the shape.
unsafe impl Send for Shape {}
unsafe impl Sync for Shape {}

impl Drop for Shape {
    fn drop(&mut self) {
        unsafe { bench_shape_free(self.0) }
    }
}

impl Shape {
    fn new(outline: &Outline) -> Self {
        let mut edges = Vec::new();
        for (contour, c) in outline.contours.iter().enumerate() {
            for (s, color) in c {
                let (order, p) = match *s {
                    Segment::Line(a, b) => (1, [a, b, b, b]),
                    Segment::Quad(a, b, c) => (2, [a, b, c, c]),
                    Segment::Cubic(a, b, c, d) => (3, [a, b, c, d]),
                };
                edges.push(Edge {
                    contour: contour as i32,
                    order,
                    color: i32::from(*color),
                    pad: 0,
                    p: std::array::from_fn(|i| p[i / 2][i % 2]),
                });
            }
        }
        Shape(unsafe { bench_shape_new(edges.as_ptr(), edges.len()) })
    }
}

pub struct Msdfgen;

impl FieldLib for Msdfgen {
    fn name(&self) -> &'static str {
        crate::MSDFGEN
    }
    fn supports(&self, _: &FieldTask) -> bool {
        true
    }
    fn load<'a>(&self, outlines: &[Outline], grids: &'a [Grid], task: &FieldTask) -> Generate<'a> {
        let shapes: Vec<Shape> = outlines.iter().map(Shape::new).collect();
        let (channels, overlap, correct) = (task.mode.channels(), task.overlap, task.correct);
        Box::new(move |i| {
            let g = &grids[i];
            let mut out = vec![0.0; g.w * g.h * channels];
            unsafe {
                bench_generate(
                    shapes[i].0,
                    channels as i32,
                    g.w as i32,
                    g.h as i32,
                    g.scale,
                    -g.origin[0],
                    -g.origin[1],
                    g.range(),
                    i32::from(overlap),
                    i32::from(correct),
                    out.as_mut_ptr(),
                );
            }
            out
        })
    }
}

/// The steps of msdfgen's command line tool, on an outline read with ttf-parser (not FreeType).
pub struct MsdfgenFont(Face<'static>);

impl MsdfgenFont {
    pub fn open(data: &'static [u8]) -> Box<dyn OpenFont> {
        Box::new(MsdfgenFont(Face::parse(data, 0).unwrap()))
    }
}

impl OpenFont for MsdfgenFont {
    fn worker(&self) -> Worker<'_> {
        Box::new(|c, px| {
            let shape = Shape::new(&Outline::load(&self.0, c)?);
            let mut bounds = [0.0; 4];
            unsafe { bench_shape_prepare(shape.0, bounds.as_mut_ptr()) };
            let g = Grid::around(bounds, px);
            let mut scratch = vec![0.0; g.w * g.h * 3];
            let mut out = vec![0; g.w * g.h * 3];
            unsafe {
                bench_generate_like_cli(
                    shape.0,
                    g.w as i32,
                    g.h as i32,
                    g.scale,
                    -g.origin[0],
                    -g.origin[1],
                    g.range(),
                    scratch.as_mut_ptr(),
                    out.as_mut_ptr(),
                );
            }
            Some(Field::new(&g, out, false))
        })
    }
}
