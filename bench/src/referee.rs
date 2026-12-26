//! Judges a field by what a text shader draws from it, against the outline itself.
//!
//! Every texel of the glyph's grid is split into 8 x 8 points. A point is inside if the outline
//! winds around it (non-zero rule); the field says so if the median of its three channels,
//! sampled bilinearly from the 8-bit texels as a GPU does, is above one half.
use crate::contest::Field;
use crate::outline::{Grid, Point};

const SPLIT: usize = 8;

/// The answer for one glyph.
pub struct Truth {
    grid: Grid,
    polygons: Vec<Vec<Point>>,
    /// Whether each point is inside, rows from the bottom.
    inside: Vec<bool>,
}

/// How far a field is off.
#[derive(Clone, Copy, Default)]
pub struct Verdict {
    /// Area drawn wrong, in texels.
    pub area: f64,
    /// Distance from the outline to the farthest point drawn wrong, in texels.
    pub depth: f64,
}

impl Truth {
    pub fn new(polygons: Vec<Vec<Point>>, scale: f64) -> Self {
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for p in polygons.iter().flatten() {
            b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
        }
        let grid = Grid::around(b, scale);
        let mut inside = Vec::with_capacity(grid.w * grid.h * SPLIT * SPLIT);
        let mut crossings: Vec<(f64, i32)> = Vec::new();
        for row in 0..grid.h * SPLIT {
            let y = at(&grid, 1, row);
            crossings.clear();
            for poly in &polygons {
                for (i, a) in poly.iter().enumerate() {
                    let b = poly[(i + 1) % poly.len()];
                    if (a[1] <= y) != (b[1] <= y) {
                        let x = a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                        crossings.push((x, if b[1] > a[1] { 1 } else { -1 }));
                    }
                }
            }
            crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut next, mut winding) = (0, 0);
            for col in 0..grid.w * SPLIT {
                let x = at(&grid, 0, col);
                while next < crossings.len() && crossings[next].0 < x {
                    winding += crossings[next].1;
                    next += 1;
                }
                inside.push(winding != 0);
            }
        }
        Truth { grid, polygons, inside }
    }

    /// The glyph's own area, in texels.
    pub fn area(&self) -> f64 {
        self.inside.iter().filter(|&&i| i).count() as f64 / (SPLIT * SPLIT) as f64
    }

    pub fn judge(&self, field: &Field) -> Verdict {
        let mut wrong = Vec::new();
        let mut points = self.inside.iter();
        for row in 0..self.grid.h * SPLIT {
            let y = at(&self.grid, 1, row);
            for col in 0..self.grid.w * SPLIT {
                let x = at(&self.grid, 0, col);
                if *points.next().unwrap() != drawn(field, [x, y]) {
                    wrong.push([x, y]);
                }
            }
        }
        // Where thousands of points are wrong, a sample of them tells how deep the damage is.
        let every = 1 + wrong.len() / 4000;
        let depth = wrong
            .iter()
            .step_by(every)
            .map(|p| self.distance(*p))
            .fold(0.0, f64::max);
        Verdict {
            area: wrong.len() as f64 / (SPLIT * SPLIT) as f64,
            depth: depth * self.grid.scale,
        }
    }

    fn distance(&self, p: Point) -> f64 {
        let mut best = f64::MAX;
        for poly in &self.polygons {
            for (i, a) in poly.iter().enumerate() {
                let b = poly[(i + 1) % poly.len()];
                let (d, q) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
                let len = d[0] * d[0] + d[1] * d[1];
                let t = if len == 0.0 {
                    0.0
                } else {
                    ((q[0] * d[0] + q[1] * d[1]) / len).clamp(0.0, 1.0)
                };
                let e = [q[0] - t * d[0], q[1] - t * d[1]];
                best = best.min(e[0] * e[0] + e[1] * e[1]);
            }
        }
        best.sqrt()
    }
}

/// The em coordinate of the middle of point `i` along an axis.
fn at(grid: &Grid, axis: usize, i: usize) -> f64 {
    grid.origin[axis] + (i as f64 + 0.5) / SPLIT as f64 / grid.scale
}

fn drawn(f: &Field, p: Point) -> bool {
    let u = [0, 1].map(|i| (p[i] - f.origin[i]) * f.scale[i] - 0.5);
    let axis = |u: f64, n: usize| {
        let i = u.floor();
        let clamp = |i: f64| i.clamp(0.0, n as f64 - 1.0) as usize;
        (clamp(i), clamp(i + 1.0), u - i)
    };
    let (x0, x1, fx) = axis(u[0], f.w);
    let (y0, y1, fy) = axis(u[1], f.h);
    let texel = |x: usize, y: usize, c: usize| {
        let y = if f.top_down { f.h - 1 - y } else { y };
        f64::from(f.data[(y * f.w + x) * 3 + c])
    };
    let mut v = [0, 1, 2].map(|c| {
        let low = texel(x0, y0, c) * (1.0 - fx) + texel(x1, y0, c) * fx;
        let high = texel(x0, y1, c) * (1.0 - fx) + texel(x1, y1, c) * fx;
        low * (1.0 - fy) + high * fy
    });
    v.sort_by(f64::total_cmp);
    v[1] > 127.5
}
