//! Turns a font library's drawing commands into a [`Shape`]: what the font readers share.

use crate::edge::Edge;
use crate::math::Vec2;
use crate::shape::{Contour, Shape};

/// How glyph coordinates are scaled.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum FontScaling {
    /// Raw font units.
    None,
    /// 1 unit = 1 em.
    #[default]
    EmNormalized,
    /// Font units / 64 (msdfgen's legacy default, for command line compatibility).
    Legacy,
}

impl FontScaling {
    /// What to multiply font units with, for a font of `units_per_em`.
    pub(crate) fn factor(self, units_per_em: f64) -> f64 {
        match self {
            FontScaling::None => 1.0,
            FontScaling::EmNormalized => 1.0 / units_per_em,
            FontScaling::Legacy => 1.0 / 64.0,
        }
    }
}

/// Collects contours. Closes open ones, and leaves out edges without a length.
#[derive(Clone, Debug)]
pub(crate) struct Builder {
    shape: Shape,
    cur: Contour,
    start: Vec2,
    pos: Vec2,
    scale: f64,
}

impl Builder {
    pub fn new(scale: f64) -> Self {
        Builder {
            shape: Shape::new(),
            cur: Contour::new(),
            start: Vec2::ZERO,
            pos: Vec2::ZERO,
            scale,
        }
    }

    pub fn into_shape(mut self) -> Shape {
        self.end_contour();
        self.shape
    }

    fn p(&self, x: f32, y: f32) -> Vec2 {
        Vec2::new(x as f64 * self.scale, y as f64 * self.scale)
    }

    pub fn end_contour(&mut self) {
        if !self.cur.edges.is_empty() {
            if self.pos != self.start {
                self.cur.add_edge(Edge::line(self.pos, self.start));
            }
            // As big as it is: the room it grew in is the next contour's.
            let edges = self.cur.edges.clone();
            self.cur.edges.clear();
            self.shape.add_contour(Contour { edges });
        }
        self.pos = self.start;
    }

    pub fn start_contour(&mut self, x: f32, y: f32) {
        self.end_contour();
        self.start = self.p(x, y);
        self.pos = self.start;
    }

    pub fn line(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        if p != self.pos {
            self.cur.add_edge(Edge::line(self.pos, p));
            self.pos = p;
        }
    }

    pub fn quadratic(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let c = self.p(x1, y1);
        let p = self.p(x, y);
        if c == self.pos || c == p {
            self.line(x, y);
            return;
        }
        self.cur.add_edge(Edge::quadratic(self.pos, c, p));
        self.pos = p;
    }

    pub fn cubic(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let c1 = self.p(x1, y1);
        let c2 = self.p(x2, y2);
        let p = self.p(x, y);
        if p == self.pos && c1 == p && c2 == p {
            return;
        }
        self.cur.add_edge(Edge::cubic(self.pos, c1, c2, p));
        self.pos = p;
    }
}
