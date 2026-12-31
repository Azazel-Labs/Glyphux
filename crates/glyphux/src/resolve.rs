//! Removing overlaps: a shape's contours replaced by the outline of the region they fill.
//!
//! Variable fonts keep a glyph's strokes as separate contours that overlap (the two strokes
//! of an `x`), so parts of their edges lie inside the fill. The overlapping contour combiner
//! handles that well except next to the points where contours cross, where the distance it
//! picks comes from a buried edge: the field then has specks inside the shape. msdfgen
//! resolves the shape's geometry first for the same reason; [`Shape::resolve_overlaps`]
//! does that here.

use crate::edge::{Edge, EdgeColor, Segment};
use crate::math::Vec2;
use crate::shape::{Contour, FillRule, Shape};
use crate::sort::Sort as _;

/// Recursion limit of the intersection search (each level halves a curve).
const MAX_DEPTH: u32 = 48;

/// What [`Shape::merge_overlaps`] made of a shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlaps {
    /// There were none: the shape is unchanged, and already oriented (the fill on the right of
    /// every contour).
    None,
    /// The contours are now the outline of what they filled, oriented the same way.
    Merged,
    /// The shape is unchanged, and some of its contours may overlap: their pieces didn't link
    /// up. Generate its field with [`overlap_support`](crate::GeneratorConfig::overlap_support).
    Kept,
}

impl Overlaps {
    /// Whether contours may still overlap. If not, the shape needs neither
    /// [`Shape::orient_contours`] nor the generator's overlap support, which takes time.
    pub fn remain(self) -> bool {
        self == Self::Kept
    }
}

impl Shape {
    /// [`Shape::merge_overlaps`], returning whether the shape changed.
    pub fn resolve_overlaps(&mut self, fill_rule: FillRule) -> bool {
        self.merge_overlaps(fill_rule) == Overlaps::Merged
    }

    /// Replaces the contours with the outline of the region they fill under `fill_rule`:
    /// edges are split where contours cross, the pieces that don't separate filled from
    /// empty space are dropped, and the rest are linked into new contours, each with the
    /// fill on its right (this crate's orientation).
    ///
    /// Shapes whose contours neither cross nor cover each other are left as they are, and so
    /// is any shape whose pieces don't link up into closed contours. Edge colors are reset:
    /// color the edges afterwards.
    pub fn merge_overlaps(&mut self, fill_rule: FillRule) -> Overlaps {
        let bounds = self.bounds();
        if bounds.is_empty() {
            return Overlaps::None;
        }
        let scale = bounds.width().max(bounds.height()).max(1e-300);
        // How flat a curve must be to stand for its chord, and how close points must be to
        // count as the same.
        let flat = 1e-7 * scale;
        let same = 1e-6 * scale;

        let segments: Vec<(usize, Segment)> = self
            .contours
            .iter()
            .enumerate()
            .flat_map(|(c, contour)| contour.edges.iter().map(move |e| (c, e.segment)))
            .collect();
        let boxes: Vec<(Vec2, Vec2)> = segments.iter().map(|(_, s)| s.bounds()).collect();
        // Each cut: where on the segment, and the crossing point both pieces end at. The
        // point is worked out once for both segments: their own points at the crossing can
        // be farther apart than `same` where they cross at a shallow angle (the notch of a
        // font's `M`), and the pieces wouldn't link.
        let mut cuts: Vec<Vec<(f64, Vec2)>> = vec![Vec::new(); segments.len()];
        let mut hits = Vec::new();
        // Contours to look at edge by edge: those that are cut, or that meet another (or
        // themselves) at a corner, where the outline can go from one to the other. The parts of
        // a stroke in a variable font often share the corners where they join.
        let mut crossed = vec![false; self.contours.len()];
        let next: Vec<usize> = self
            .contours
            .iter()
            .scan(0, |first, contour| {
                let start = *first;
                *first += contour.edges.len();
                Some((start, contour.edges.len()))
            })
            .flat_map(|(start, n)| (0..n).map(move |k| start + (k + 1) % n))
            .collect();
        // From left to right, so each segment only meets those that start before it ends.
        let mut by_left: Vec<usize> = (0..segments.len()).collect();
        by_left.order_by(|&a, &b| boxes[a].0.x.total_cmp(&boxes[b].0.x));
        for (k, &one) in by_left.iter().enumerate() {
            let right = boxes[one].1.x + same;
            for &other in by_left[k + 1..].iter().take_while(|&&o| boxes[o].0.x <= right) {
                let (i, j) = (one.min(other), one.max(other));
                if !overlaps(boxes[i], boxes[j], same) {
                    continue;
                }
                // Consecutive edges always meet, at the corner between them.
                let consecutive = next[i] == j || next[j] == i;
                if only_share_an_end(&segments[i].1, &segments[j].1) {
                    if !consecutive {
                        (crossed[segments[i].0], crossed[segments[j].0]) = (true, true);
                    }
                    continue;
                }
                hits.clear();
                intersect(
                    &segments[i].1,
                    (0.0, 1.0),
                    &segments[j].1,
                    (0.0, 1.0),
                    flat,
                    0,
                    &mut hits,
                );
                for &hit in &hits {
                    let (a, b) = (&segments[i].1, &segments[j].1);
                    let (s, t) = polish(a, b, hit);
                    // A crossing at a segment's end needs no cut there (contours meet at
                    // their vertices, and consecutive edges at their shared one), and the
                    // other segment is cut at that vertex.
                    let (a_end, b_end) = (at_end(a, s, same), at_end(b, t, same));
                    let at = match (a_end, b_end) {
                        (true, _) => nearest_end(a, s),
                        (_, true) => nearest_end(b, t),
                        _ => (a.point(s) + b.point(t)) * 0.5,
                    };
                    if !a_end {
                        cuts[i].push((s, at));
                    }
                    if !b_end {
                        cuts[j].push((t, at));
                    }
                    if !(a_end && b_end && consecutive) {
                        (crossed[segments[i].0], crossed[segments[j].0]) = (true, true);
                    }
                }
            }
        }

        let mut crossings = Vec::new();
        // Whether a piece separates filled from empty space; `Some(true)` if the fill is on
        // its left (it must be turned around), `None` if it doesn't separate them.
        let mut classify = |s: &Segment| -> Option<bool> {
            let len = rough_length(s);
            let mut d = s.direction(0.5).normalize_or_zero();
            if d.is_zero() {
                d = (s.end() - s.start()).normalize_or_zero();
            }
            if d.is_zero() || len <= 0.0 {
                return None;
            }
            let p = s.point(0.5);
            let right = d.perpendicular(false);
            let eps = (1e-7 * scale).min(0.01 * len).max(1e-12 * scale);
            let filled_right = fill_rule.is_filled(winding_number(&segments, &boxes, p + right * eps, &mut crossings));
            let filled_left = fill_rule.is_filled(winding_number(&segments, &boxes, p - right * eps, &mut crossings));
            (filled_right != filled_left).then_some(filled_left)
        };

        let mut pieces: Vec<Segment> = Vec::new();
        let mut changed = false;
        let mut first = 0;
        for (c, contour) in self.contours.iter().enumerate() {
            let n = contour.edges.len();
            let range = first..first + n;
            first += n;
            if !crossed[c] {
                // Not crossing anything: the whole contour is on the outline or inside the
                // fill (covered by another contour). The midpoint of its longest edge says which.
                let longest = contour
                    .edges
                    .iter()
                    .max_by(|a, b| rough_length(&a.segment).total_cmp(&rough_length(&b.segment)));
                match longest.map(|e| classify(&e.segment)) {
                    Some(Some(flip)) => {
                        for e in &contour.edges {
                            let mut s = e.segment;
                            if flip {
                                s.reverse();
                            }
                            pieces.push(s);
                        }
                        changed |= flip;
                    }
                    _ => changed = true,
                }
                continue;
            }
            for k in range {
                let s = segments[k].1;
                let mut ts = std::mem::take(&mut cuts[k]);
                ts.order_by(|a, b| a.0.total_cmp(&b.0));
                ts.dedup_by(|a, b| (a.1 - b.1).length() <= same);
                let (mut from, mut from_at) = (0.0, s.start());
                for &(t, at) in ts.iter().chain(std::iter::once(&(1.0, s.end()))) {
                    let mut piece = sub_segment(&s, from, t);
                    // Before its ends move to the shared crossings: that can carry its middle
                    // farther from the shape's edge than `classify` looks to either side.
                    let side = classify(&piece);
                    let pts = piece.control_points_mut();
                    let n = pts.len();
                    (pts[0], pts[n - 1]) = (from_at, at);
                    (from, from_at) = (t, at);
                    match side {
                        Some(flip) => {
                            if flip {
                                piece.reverse();
                            }
                            pieces.push(piece);
                            changed |= flip;
                        }
                        None => changed = true,
                    }
                }
                changed |= !ts.is_empty();
            }
        }
        if !changed {
            return Overlaps::None;
        }
        dedup_pieces(&mut pieces, same);
        let Some(contours) = link(pieces, same) else {
            return Overlaps::Kept;
        };
        self.contours = contours;
        Overlaps::Merged
    }
}

fn overlaps(a: (Vec2, Vec2), b: (Vec2, Vec2), margin: f64) -> bool {
    a.0.x <= b.1.x + margin && b.0.x <= a.1.x + margin && a.0.y <= b.1.y + margin && b.0.y <= a.1.y + margin
}

/// The length of `s`, or less where it curves a lot.
fn rough_length(s: &Segment) -> f64 {
    let mid = s.point(0.5);
    (mid - s.start()).length() + (s.end() - mid).length()
}

/// The winding number around `p` of the contours that `segments` make up, `boxes` being the
/// segments' bounds.
fn winding_number(
    segments: &[(usize, Segment)],
    boxes: &[(Vec2, Vec2)],
    p: Vec2,
    crossings: &mut Vec<(f64, i32)>,
) -> i32 {
    crossings.clear();
    let mut sum = 0;
    for ((_, s), (lo, hi)) in segments.iter().zip(boxes) {
        if p.y < lo.y || p.y > hi.y || hi.x <= p.x {
            continue;
        }
        if lo.x > p.x {
            // All of it is on the right: however it winds, it ends up above or below `p`.
            sum += i32::from(s.end().y > p.y) - i32::from(s.start().y > p.y);
        } else {
            s.scanline_crossings(p.y, crossings);
        }
    }
    // Clockwise contours (filled) cross downward on the right of an interior point.
    -(sum + crossings.iter().filter(|(x, _)| *x > p.x).map(|(_, d)| *d).sum::<i32>())
}

/// Whether `a` and `b` share an end and certainly nothing else, as most edges do with the next
/// one of their contour: seen from there, the control points of one lie in other directions than
/// those of the other. Finding out by halving them takes long, down to the end they share.
fn only_share_an_end(a: &Segment, b: &Segment) -> bool {
    let at = match (
        a.start() == b.start() || a.start() == b.end(),
        a.end() == b.start() || a.end() == b.end(),
    ) {
        (true, false) => a.start(),
        (false, true) => a.end(),
        _ => return false,
    };
    // Whether `v` points between `lo` and `hi`, which are less than half a turn apart.
    let between = |(lo, hi): (Vec2, Vec2), v: Vec2| {
        lo.cross(v) >= 0.0 && v.cross(hi) >= 0.0 && (v.dot(lo) > 0.0 || v.dot(hi) > 0.0)
    };
    // The outermost directions of a segment's control points; `None` if they span half a turn.
    let directions = |s: &Segment| {
        let others = || s.control_points().iter().map(|&q| q - at).filter(|v| !v.is_zero());
        let first = others().next()?;
        let cone = others().fold((first, first), |(lo, hi), v| {
            if lo.cross(v) < 0.0 {
                (v, hi)
            } else if hi.cross(v) > 0.0 {
                (lo, v)
            } else {
                (lo, hi)
            }
        });
        others().all(|v| between(cone, v)).then_some(cone)
    };
    let (Some(ca), Some(cb)) = (directions(a), directions(b)) else {
        return false;
    };
    !between(ca, cb.0) && !between(ca, cb.1) && !between(cb, ca.0) && !between(cb, ca.1)
}

/// Whether `s` at `t` is within `same` of one of its ends.
fn at_end(s: &Segment, t: f64, same: f64) -> bool {
    let p = s.point(t);
    (p - s.start()).length() <= same || (p - s.end()).length() <= same
}

/// The end of `s` nearer to its point at `t`.
fn nearest_end(s: &Segment, t: f64) -> Vec2 {
    let p = s.point(t);
    if (p - s.start()).length() <= (p - s.end()).length() {
        s.start()
    } else {
        s.end()
    }
}

/// Whether the control points of `s` lie within `flat` of its chord.
fn is_flat(s: &Segment, flat: f64) -> bool {
    let pts = s.control_points();
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let chord = b - a;
    let len = chord.length();
    pts[1..pts.len() - 1].iter().all(|&q| {
        let off = if len > 0.0 {
            chord.cross(q - a).abs() / len
        } else {
            (q - a).length()
        };
        off <= flat
    })
}

/// The bounds of the control points of `s`, which hold it (its own, [`Segment::bounds`], take
/// longer to find).
fn hull(s: &Segment) -> (Vec2, Vec2) {
    let pts = s.control_points();
    pts[1..]
        .iter()
        .fold((pts[0], pts[0]), |(lo, hi), &q| (lo.min(q), hi.max(q)))
}

/// The crossings of `a` and `b` (whose parameters map to `ar` and `ba` of the whole
/// segments), as pairs of whole-segment parameters: both are halved until flat, then their
/// chords are intersected.
fn intersect(
    a: &Segment,
    ar: (f64, f64),
    b: &Segment,
    br: (f64, f64),
    flat: f64,
    depth: u32,
    out: &mut Vec<(f64, f64)>,
) {
    let (a_box, b_box) = (hull(a), hull(b));
    if !overlaps(a_box, b_box, flat) {
        return;
    }
    let (a_flat, b_flat) = (is_flat(a, flat), is_flat(b, flat));
    if (a_flat && b_flat) || depth >= MAX_DEPTH {
        if let Some((s, t)) = chords(a.start(), a.end(), b.start(), b.end()) {
            out.push((ar.0 + (ar.1 - ar.0) * s, br.0 + (br.1 - br.0) * t));
        }
        return;
    }
    let size = |(lo, hi): (Vec2, Vec2)| (hi - lo).length_squared();
    if !a_flat && (b_flat || size(a_box) >= size(b_box)) {
        let (a0, a1) = a.split(0.5);
        let mid = f64::midpoint(ar.0, ar.1);
        intersect(&a0, (ar.0, mid), b, br, flat, depth + 1, out);
        intersect(&a1, (mid, ar.1), b, br, flat, depth + 1, out);
    } else {
        let (b0, b1) = b.split(0.5);
        let mid = f64::midpoint(br.0, br.1);
        intersect(a, ar, &b0, (br.0, mid), flat, depth + 1, out);
        intersect(a, ar, &b1, (mid, br.1), flat, depth + 1, out);
    }
}

/// Where segments `a0 a1` and `b0 b1` cross: their parameters, both in 0 to 1 (ends
/// included). `None` if they don't, or are parallel.
fn chords(a0: Vec2, a1: Vec2, b0: Vec2, b1: Vec2) -> Option<(f64, f64)> {
    let (da, db) = (a1 - a0, b1 - b0);
    let den = da.cross(db);
    if den == 0.0 {
        return None;
    }
    let w = b0 - a0;
    let s = w.cross(db) / den;
    let t = w.cross(da) / den;
    const SLACK: f64 = 1e-9;
    ((-SLACK..=1.0 + SLACK).contains(&s) && (-SLACK..=1.0 + SLACK).contains(&t))
        .then(|| (s.clamp(0.0, 1.0), t.clamp(0.0, 1.0)))
}

/// The derivative of `s` by its parameter, at `t`.
fn velocity(s: &Segment, t: f64) -> Vec2 {
    let u = 1.0 - t;
    match s.control_points() {
        [a, b] => *b - *a,
        [a, b, c] => ((*b - *a) * u + (*c - *b) * t) * 2.0,
        [a, b, c, d] => ((*b - *a) * (u * u) + (*c - *b) * (2.0 * u * t) + (*d - *c) * (t * t)) * 3.0,
        _ => Vec2::ZERO,
    }
}

/// Newton's method on a crossing of `a` and `b` that [`intersect`] found. Their chords give
/// its place, but not quite its parameters: a flat curve whose control points aren't evenly
/// spaced doesn't move along its chord at an even speed.
fn polish(a: &Segment, b: &Segment, (mut s, mut t): (f64, f64)) -> (f64, f64) {
    let mut gap = b.point(t) - a.point(s);
    for _ in 0..16 {
        let (da, db) = (velocity(a, s), velocity(b, t));
        let den = da.cross(db);
        if den == 0.0 {
            break;
        }
        let next = (
            (s + gap.cross(db) / den).clamp(0.0, 1.0),
            (t + gap.cross(da) / den).clamp(0.0, 1.0),
        );
        let next_gap = b.point(next.1) - a.point(next.0);
        // Also false for NaN (curves that all but coincide).
        if !(next_gap.length() < gap.length()) {
            break;
        }
        ((s, t), gap) = (next, next_gap);
    }
    (s, t)
}

/// The part of `s` from `t0` to `t1`.
fn sub_segment(s: &Segment, t0: f64, t1: f64) -> Segment {
    let right = if t0 > 0.0 { s.split(t0).1 } else { *s };
    if t1 < 1.0 {
        right.split((t1 - t0) / (1.0 - t0)).0
    } else {
        right
    }
}

/// Pieces in the order of where they start from left to right, to find those that start at a point.
struct Starts(Vec<(f64, usize)>);

impl Starts {
    fn new(pieces: &[Segment]) -> Self {
        let mut v: Vec<(f64, usize)> = pieces.iter().enumerate().map(|(k, p)| (p.start().x, k)).collect();
        v.order_by(|a, b| a.0.total_cmp(&b.0));
        Starts(v)
    }

    /// The pieces that start no farther than `same` from `x` across.
    fn near(&self, x: f64, same: f64) -> impl Iterator<Item = usize> {
        let first = self.0.partition_point(|s| s.0 < x - same);
        self.0[first..].iter().take_while(move |s| s.0 <= x + same).map(|s| s.1)
    }
}

/// Drops pieces that repeat an earlier one (contours drawn twice, or sharing an edge with
/// the same direction).
fn dedup_pieces(pieces: &mut Vec<Segment>, same: f64) {
    let close = |a: Vec2, b: Vec2| (a - b).length_squared() <= same * same;
    let starts = Starts::new(pieces);
    let mut repeats = vec![false; pieces.len()];
    for (i, p) in pieces.iter().enumerate() {
        repeats[i] = starts.near(p.start().x, same).any(|j| {
            let k = &pieces[j];
            j < i
                && !repeats[j]
                && close(k.start(), p.start())
                && close(k.end(), p.end())
                && close(k.point(0.5), p.point(0.5))
        });
    }
    let mut repeats = repeats.into_iter();
    pieces.retain(|_| repeats.next() == Some(false));
}

/// Links pieces end to start into closed contours, snapping their ends together. `None` if
/// some piece can't be linked.
fn link(mut pieces: Vec<Segment>, same: f64) -> Option<Vec<Contour>> {
    let close = |a: Vec2, b: Vec2| (a - b).length_squared() <= same * same;
    let starts = Starts::new(&pieces);
    let mut used = vec![false; pieces.len()];
    let mut contours = Vec::new();
    for start in 0..pieces.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let begin = pieces[start].start();
        let mut chain = vec![pieces[start]];
        loop {
            let end = chain.last().expect("a piece").end();
            if close(end, begin) {
                break;
            }
            // Of the pieces starting here, the one that turns most to the right keeps a
            // contour that touches another one at a point from crossing into it.
            let incoming = chain.last().expect("a piece").direction(1.0).normalize_or_zero();
            let turn = |k: usize| -> f64 {
                let d = pieces[k].direction(0.0).normalize_or_zero();
                let (cross, dot) = (incoming.cross(d), incoming.dot(d));
                // Angle turned to the right: clockwise is a negative cross product.
                (-cross).atan2(dot)
            };
            let mut here = starts
                .near(end.x, same)
                .filter(|&k| !used[k] && close(pieces[k].start(), end));
            let mut next = here.next()?;
            for k in here {
                if turn(k).total_cmp(&turn(next)).then(k.cmp(&next)).is_gt() {
                    next = k;
                }
            }
            used[next] = true;
            let mut piece = pieces[next];
            piece.control_points_mut()[0] = end;
            pieces[next] = piece;
            chain.push(piece);
        }
        let last = chain.len() - 1;
        let n = chain[last].control_points().len();
        chain[last].control_points_mut()[n - 1] = begin;
        let mut contour = Contour::new();
        for segment in chain {
            contour.add_edge(Edge {
                segment,
                color: EdgeColor::WHITE,
            });
        }
        contours.push(contour);
    }
    Some(contours)
}
