//! Strokes as shapes to fill: pieces that all wind the same way, side by side or over each other.

use super::style::{Cap, Join, Style};
use crate::{Contour, Edge, Shape, Vec2};

/// A straight piece of a line, with the directions across it at its ends.
#[derive(Clone, Copy)]
struct Piece {
    ends: [Vec2; 2],
    across: [Vec2; 2],
}

/// The outline of `lines` drawn as `style` says, in their own units. Curves stay within
/// `tolerance` of true.
pub fn outline(lines: &[(Contour, bool)], style: &Style, tolerance: f64) -> Shape {
    let mut out = Pen {
        half: style.width / 2.0,
        cap: style.cap,
        join: style.join,
        miter: style.miter,
        tolerance,
        shape: Shape::new(),
    };
    for (line, closed) in lines {
        let pieces = flatten(line, out.half, tolerance);
        if pieces.is_empty() {
            // Of a line without length, only its caps show.
            if let Some(e) = line.edges.first() {
                let across = Vec2::new(0.0, 1.0);
                out.end(e.point(0.0), across);
                out.end(e.point(0.0), -across);
            }
        } else if style.dashes.is_empty() {
            out.line(&pieces, *closed);
        } else {
            for dash in dashes(&pieces, style) {
                out.line(&dash, false);
            }
        }
    }
    out.shape
}

fn flatten(line: &Contour, half: f64, tolerance: f64) -> Vec<Piece> {
    // The far side of the stroke turns as much as the line does, on a larger circle.
    let most = (8.0 * tolerance / half).sqrt().min(1.0);
    let mut out: Vec<Piece> = Vec::new();
    for edge in &line.edges {
        let points = edge.segment.control_points();
        let bend = points
            .windows(3)
            .map(|w| (w[0] - w[1] * 2.0 + w[2]).length())
            .fold(0.0, f64::max);
        let degree = (points.len() - 1) as f64;
        let n = (degree * (degree - 1.0) * bend / (8.0 * tolerance)).sqrt().ceil();
        let n = if bend > 0.0 { n.clamp(4.0, 200.0) } else { 1.0 };
        let at = |t: f64| (t, edge.point(t), edge.direction(t).normalize_or_zero());
        let mut from = at(0.0);
        // What is still to come of the edge, the nearest last.
        let mut ahead: Vec<_> = (1..=n as u32).rev().map(|i| at(f64::from(i) / n)).collect();
        while let Some(&to) = ahead.last() {
            let turn = from.2.cross(to.2).atan2(from.2.dot(to.2)).abs();
            if bend > 0.0 && turn > most && to.0 - from.0 > 1e-4 {
                ahead.push(at(f64::midpoint(from.0, to.0)));
                continue;
            }
            ahead.pop();
            let straight = (to.1 - from.1).normalize_or_zero();
            if !straight.is_zero() {
                // A curve may stop at its end, and then has no direction there.
                let ways = [from.2, to.2].map(|d| if d.is_zero() || bend == 0.0 { straight } else { d });
                out.push(Piece {
                    ends: [from.1, to.1],
                    across: ways.map(|d| d.perpendicular(true)),
                });
            }
            from = to;
        }
    }
    out
}

/// The parts of a line its dashes cover.
fn dashes(pieces: &[Piece], style: &Style) -> Vec<Vec<Piece>> {
    let total: f64 = style.dashes.iter().sum();
    let count = style.dashes.len();
    let length: f64 = pieces.iter().map(|p| (p.ends[1] - p.ends[0]).length()).sum();
    // An odd number of dashes goes on with the gaps and dashes swapped. Too many to see are none.
    if length / total * count as f64 > 10_000.0 {
        return vec![pieces.to_vec()];
    }
    let (mut i, mut left) = (
        0,
        style
            .dash_offset
            .rem_euclid(total * if count % 2 == 1 { 2.0 } else { 1.0 }),
    );
    // A dash of no length is there where it starts.
    while left >= style.dashes[i % count] && left > 0.0 {
        left -= style.dashes[i % count];
        i += 1;
    }
    let mut left = style.dashes[i % count] - left;
    let mut out = Vec::new();
    let mut dash = Vec::new();
    if i % 2 == 0 && left == 0.0 {
        let p = pieces[0];
        out.push(vec![Piece {
            ends: [p.ends[0]; 2],
            across: [p.across[0]; 2],
        }]);
    }
    for p in pieces {
        let length = (p.ends[1] - p.ends[0]).length();
        let mix = |v: [Vec2; 2], at: f64| v[0] + (v[1] - v[0]) * (at / length);
        let part = |from: f64, to: f64| Piece {
            ends: [mix(p.ends, from), mix(p.ends, to)],
            across: [from, to].map(|at| mix(p.across, at).normalize_or_zero()),
        };
        let mut from = 0.0;
        while from < length {
            let to = (from + left).min(length);
            if i % 2 == 0 && to > from {
                dash.push(part(from, to));
            }
            left -= to - from;
            from = to;
            while left <= 1e-9 * total {
                i += 1;
                left += style.dashes[i % count];
                if !dash.is_empty() {
                    out.push(std::mem::take(&mut dash));
                }
                if i % 2 == 0 && style.dashes[i % count] == 0.0 {
                    // Only its caps show.
                    out.push(vec![part(from, from)]);
                }
            }
        }
    }
    if !dash.is_empty() {
        out.push(dash);
    }
    out
}

struct Pen {
    half: f64,
    cap: Cap,
    join: Join,
    miter: f64,
    tolerance: f64,
    shape: Shape,
}

impl Pen {
    fn line(&mut self, pieces: &[Piece], closed: bool) {
        for p in pieces {
            let [a, b] = p.ends;
            let [u, v] = p.across.map(|d| d * self.half);
            let corners = [a + u, b + v, b - v, a - u];
            let area = |i: usize, j: usize, k: usize| (corners[j] - corners[i]).cross(corners[k] - corners[i]);
            if area(0, 1, 2) * area(0, 2, 3) >= 0.0 {
                self.add(&corners);
            } else {
                // Around a curve tighter than the stroke is wide, the inner side runs backward.
                self.add(&corners[..3]);
                self.add(&[corners[0], corners[2], corners[3]]);
            }
        }
        for w in pieces.windows(2) {
            self.corner(w[0], w[1]);
        }
        let (first, last) = (pieces[0], pieces[pieces.len() - 1]);
        if closed {
            self.corner(last, first);
        } else {
            self.end(first.ends[0], first.across[0]);
            self.end(last.ends[1], -last.across[1]);
        }
    }

    /// Fills the outside of the corner between two pieces.
    fn corner(&mut self, from: Piece, to: Piece) {
        let (at, mut u, mut v) = (to.ends[0], from.across[1], to.across[0]);
        let turn = u.cross(v);
        if turn > 0.0 {
            (u, v) = (-u, -v);
        }
        let cos = u.dot(v);
        if turn.abs() < 1e-9 && cos > 0.0 {
            return;
        }
        let (a, b) = (at + u * self.half, at + v * self.half);
        match self.join {
            // Straight back: the outside is ahead, whichever way rounding says it turned.
            Join::Round if cos < -0.9999 => self.half_circle(at, -from.across[1]),
            Join::Round => self.fan(at, u, v),
            // The point is at 1 / cos of half the turn.
            Join::Miter if (1.0 + cos) * self.miter * self.miter >= 2.0 && cos > -0.9999 => {
                let tip = at + (u + v) * (self.half / (1.0 + cos));
                self.add(&[at, a, tip, b]);
            }
            _ => self.add(&[at, a, b]),
        }
    }

    /// A cap at an end of a line that goes on to the right of `across`.
    fn end(&mut self, at: Vec2, across: Vec2) {
        let u = across * self.half;
        let out = across.perpendicular(true);
        match self.cap {
            Cap::Butt => {}
            Cap::Square => {
                let out = out * self.half;
                self.add(&[at + u, at + u + out, at - u + out, at - u]);
            }
            Cap::Round => self.half_circle(at, across),
        }
    }

    fn half_circle(&mut self, at: Vec2, across: Vec2) {
        let out = across.perpendicular(true);
        self.fan(at, across, out);
        self.fan(at, out, -across);
    }

    /// The part of a circle around `at` from one direction to another, the short way.
    fn fan(&mut self, at: Vec2, u: Vec2, v: Vec2) {
        let angle = u.cross(v).atan2(u.dot(v));
        let step = (8.0 * self.tolerance / self.half).sqrt().min(1.0);
        let n = (angle.abs() / step).ceil().clamp(1.0, 200.0);
        let mut points = vec![at];
        for i in 0..=n as u32 {
            let (s, c) = (angle * f64::from(i) / n).sin_cos();
            points.push(at + Vec2::new(u.x * c - u.y * s, u.x * s + u.y * c) * self.half);
        }
        self.add(&points);
    }

    fn add(&mut self, points: &[Vec2]) {
        let mut contour = Contour::new();
        for (i, &p) in points.iter().enumerate() {
            contour.add_edge(Edge::line(p, points[(i + 1) % points.len()]));
        }
        match contour.winding() {
            0 => {}
            w => {
                if w < 0 {
                    contour.reverse();
                }
                self.shape.add_contour(contour);
            }
        }
    }
}
