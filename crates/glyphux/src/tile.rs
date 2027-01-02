//! Distances for a tile of texels at once, [`LANES`] of them to each edge.
//!
//! What is chosen, and how, is what [`Evaluator::distance`] does for one point: see `eval.rs`. Here each step is a
//! loop over a row's texels without branches, which compilers turn into vector instructions, and `warpforge::wide!`
//! compiles for AVX2 too and picks at run time. An edge is left out of a row when none of its texels needs it.
//!
//! Twice as many `f32`s go in a vector as `f64`s. So that they're exact enough, everything is measured from the middle
//! of the tile: that leaves about a millionth of a texel, where the finest texture has steps of a hundredth. Edges that
//! share an end still give the very same distance to it, which the tie-break needs. Every level gives the same bits.

use crate::eval::{Dist, Evaluator, GeomData, NONE, PContour, PEdge, PreparedShape};
use crate::math::{Vec2, median};

/// Texels to a tile's row, and rows to a tile.
pub(crate) const SIDE: usize = 8;

/// The texels that go through a loop together: two rows. A loop over one row is so short that compilers write it out a
/// texel at a time, and then find little to put in vectors.
const LANES: usize = 2 * SIDE;

/// Whether this is faster than a texel at a time here: where there are vectors.
const USED: bool = cfg!(any(
    target_feature = "sse2",
    target_feature = "neon",
    target_feature = "simd128"
));

/// The most edges a tile may have near it for this to be faster. Every edge costs all of a tile's texels something,
/// and with short vectors and many edges that's more than each texel's own nearest few.
const MOST_EDGES: usize = if cfg!(target_feature = "sse2") { usize::MAX } else { 12 };

/// A number for each texel of a pair of rows.
type Row = [f32; LANES];

/// The distances of a tile's texels, row by row.
pub(crate) type Dists = [[Dist; SIDE]; SIDE];

/// How much farther than the nearest an edge may seem and still be looked at, squared: more than rounding adds.
const MARGIN: f32 = 1.0 + 1e-5;

/// A point, from the middle of the tile, or a direction.
#[derive(Clone, Copy)]
struct P {
    x: f32,
    y: f32,
}

impl P {
    #[inline(always)]
    fn of(v: Vec2) -> P {
        P {
            x: v.x as f32,
            y: v.y as f32,
        }
    }

    #[inline(always)]
    fn dot(self, o: P) -> f32 {
        self.x * o.x + self.y * o.y
    }

    #[inline(always)]
    fn cross(self, o: P) -> f32 {
        self.x * o.y - self.y * o.x
    }

    /// From `o` to here.
    #[inline(always)]
    fn from(self, o: P) -> P {
        P {
            x: self.x - o.x,
            y: self.y - o.y,
        }
    }

    /// `if which { a } else { b }`.
    #[inline(always)]
    fn either(which: bool, a: P, b: P) -> P {
        P {
            x: if which { a.x } else { b.x },
            y: if which { a.y } else { b.y },
        }
    }
}

/// An edge as a tile's texels need it.
struct Near {
    start: P,
    end: P,
    /// The box around it.
    least: P,
    most: P,
    /// The unit directions at its ends, and of the corners there.
    dir0: P,
    dir1: P,
    bis_a: P,
    bis_b: P,
    cos_a2: f32,
    cos_b2: f32,
    /// From its start to its control point, or to a line's end.
    ab: P,
    /// What a quadratic bends by: `b - a` to `c - b`.
    br: P,
    /// A line's length, and its square, as divisors.
    inv_len: f32,
    inv_len2: f32,
    /// A quadratic's, as in `edge::QuadData`.
    ca: f32,
    cb: f32,
    cc0: f32,
    slope_min: f32,
}

impl Near {
    #[inline(always)]
    fn new(e: &PEdge, middle: Vec2) -> Near {
        let at = |v: Vec2| P::of(v - middle);
        let zero = P { x: 0.0, y: 0.0 };
        let mut near = Near {
            start: at(e.start),
            end: at(e.end),
            least: at(e.bmin),
            most: at(e.bmax),
            dir0: P::of(e.dir0),
            dir1: P::of(e.dir1),
            bis_a: P::of(e.bis_a),
            bis_b: P::of(e.bis_b),
            cos_a2: e.cos_a2 as f32,
            cos_b2: e.cos_b2 as f32,
            ab: zero,
            br: zero,
            inv_len: 0.0,
            inv_len2: 0.0,
            ca: 0.0,
            cb: 0.0,
            cc0: 0.0,
            slope_min: 0.0,
        };
        match &e.geom {
            GeomData::Line(l) => {
                near.ab = P::of(l.ab);
                (near.inv_len, near.inv_len2) = (l.inv_len as f32, l.inv_len2 as f32);
            }
            GeomData::Quad(q) => {
                (near.ab, near.br) = (P::of(q.ab), P::of(q.br));
                (near.ca, near.cb, near.cc0) = (q.ca as f32, q.cb as f32, q.cc0 as f32);
                near.slope_min = q.slope_min as f32;
            }
            GeomData::Curve(_) => {}
        }
        near
    }
}

/// The nearest edge so far of each texel in a row, for one channel, as `eval::Chan`.
#[derive(Clone, Copy)]
struct Nearest {
    distance: Row,
    dot: Row,
    /// The pseudo-distance to the nearest edge: infinite if there is none.
    pseudo: Row,
    /// The nearest perpendiculars to corner extensions, on either side.
    neg: Row,
    pos: Row,
}

impl Nearest {
    const NONE: Nearest = Nearest {
        distance: [-f32::MAX; LANES],
        dot: [0.0; LANES],
        pseudo: [f32::INFINITY; LANES],
        neg: [-f32::MAX; LANES],
        pos: [f32::MAX; LANES],
    };
}

/// What a row knows of one group of edges: a channel each, and the nearest of any color last.
#[derive(Clone, Copy)]
struct State([Nearest; 4]);

/// Distances to one edge, and to it extended straight past its ends.
#[derive(Clone, Copy)]
struct Hits {
    distance: Row,
    dot: Row,
    pseudo: Row,
}

impl Hits {
    const NONE: Hits = Hits {
        distance: [-f32::MAX; LANES],
        dot: [0.0; LANES],
        pseudo: [f32::INFINITY; LANES],
    };
}

/// The working memory of a tile.
#[derive(Default)]
pub(crate) struct Tiles {
    /// Each group's rows.
    states: Vec<[State; SIDE / 2]>,
    /// The distances of one pair of rows to each contour by itself.
    alone: Vec<Apart>,
}

/// What a tile is worked out from.
struct Job<'a> {
    shape: &'a PreparedShape,
    cand: &'a [u32],
    ranges: &'a [(u32, u32)],
    /// Whether each group is a contour that others may overlap.
    overlap: bool,
    /// The edges nearest to the tile, of each group, which are looked at first.
    seeds: &'a [[u32; 4]],
    /// The tile's middle, and its texels from there.
    middle: Vec2,
    xs: &'a Row,
    ys: &'a [Row],
}

impl<const NC: usize, const TD: bool> Evaluator<'_, NC, TD> {
    /// Whether [`Self::tile`] is the faster way for the tile that's set.
    pub(crate) fn takes_tile(&self) -> bool {
        USED && self.cand.len() <= MOST_EDGES
    }

    /// [`Self::distance`] of the points at each of `xs` and `ys`, all inside the tile that's set.
    pub(crate) fn tile(&mut self, xs: &[f64; SIDE], ys: &[f64; SIDE], out: &mut Dists) {
        let middle = Vec2::new(f64::midpoint(xs[0], xs[SIDE - 1]), f64::midpoint(ys[0], ys[SIDE - 1]));
        let job = Job {
            shape: self.shape,
            cand: &self.cand,
            ranges: &self.cand_range,
            overlap: self.overlap,
            seeds: &self.seeds,
            middle,
            xs: &core::array::from_fn(|i| (xs[i % SIDE] - middle.x) as f32),
            ys: &core::array::from_fn::<Row, { SIDE / 2 }, _>(|k| {
                core::array::from_fn(|i| (ys[2 * k + i / SIDE] - middle.y) as f32)
            }),
        };
        let tiles = &mut self.tiles;
        tiles.states.clear();
        tiles.states.resize(job.ranges.len(), [State::NONE; SIDE / 2]);
        tiles.alone.resize(job.ranges.len(), [[0.0; LANES]; 4]);
        match (NC, TD) {
            (0, _) => nearest_true(&job, tiles, &mut self.hints, out),
            (1, _) => nearest_pseudo(&job, tiles, &mut self.hints, out),
            (_, false) => nearest_colors(&job, tiles, &mut self.hints, out),
            (_, true) => nearest_colors_and_true(&job, tiles, &mut self.hints, out),
        }
    }
}

warpforge::wide! {
fn nearest_true(job: &Job<'_>, tiles: &mut Tiles, hints: &mut [f64], out: &mut Dists) {
    scan::<0, true>(job, tiles, hints, out);
}

fn nearest_pseudo(job: &Job<'_>, tiles: &mut Tiles, hints: &mut [f64], out: &mut Dists) {
    scan::<1, false>(job, tiles, hints, out);
}

fn nearest_colors(job: &Job<'_>, tiles: &mut Tiles, hints: &mut [f64], out: &mut Dists) {
    scan::<3, false>(job, tiles, hints, out);
}

fn nearest_colors_and_true(job: &Job<'_>, tiles: &mut Tiles, hints: &mut [f64], out: &mut Dists) {
    scan::<3, true>(job, tiles, hints, out);
}
}

/// Looks at each group's edges for each row, and gives the first group's distances.
#[inline(always)]
fn scan<const NC: usize, const TD: bool>(job: &Job<'_>, tiles: &mut Tiles, hints: &mut [f64], out: &mut Dists) {
    for ((&(from, to), seeds), rows) in job.ranges.iter().zip(job.seeds).zip(&mut tiles.states) {
        let list = &job.cand[from as usize..to as usize];
        for (k, &i) in seeds.iter().enumerate() {
            if i != NONE && !seeds[..k].contains(&i) {
                visit::<NC, TD>(job, i as usize, rows, hints);
            }
        }
        for &i in list {
            if !seeds.contains(&i) {
                visit::<NC, TD>(job, i as usize, rows, hints);
            }
        }
    }
    for (band, out) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let d = if job.overlap {
            combine::<NC, TD>(&job.shape.contours, &tiles.states, band, &mut tiles.alone)
        } else {
            tiles.states[0][band].distances::<NC>()
        };
        for (x, out) in out.as_flattened_mut().iter_mut().enumerate() {
            *out = core::array::from_fn(|c| f64::from(d[c][x]));
        }
    }
}

/// Every channel's distances, as a [`Dist`] has them, but a channel after the other.
type Apart = [Row; 4];

/// A yes or no for each texel.
type Mask = [bool; LANES];

/// What distances are compared by, as `eval::scalar`.
#[inline(always)]
fn scalar<const NC: usize>(d: &Apart) -> Row {
    match NC {
        3 => core::array::from_fn(|x| median(d[0][x], d[1][x], d[2][x])),
        1 => d[0],
        _ => d[3],
    }
}

/// Puts `from` into `to` for the texels in `which`.
#[inline(always)]
fn put(to: &mut Apart, from: &Apart, which: &Mask) {
    for (to, from) in to.iter_mut().zip(from) {
        for x in 0..LANES {
            to[x] = if which[x] { from[x] } else { to[x] };
        }
    }
}

/// The distance to the outline around contours that overlap, as `eval::combine_overlapping`.
#[inline(always)]
fn combine<const NC: usize, const TD: bool>(
    contours: &[PContour],
    states: &[[State; SIDE / 2]],
    band: usize,
    alone: &mut [Apart],
) -> Apart {
    let (mut all, mut inner, mut outer) = (State::NONE, State::NONE, State::NONE);
    for ((contour, rows), alone) in contours.iter().zip(states).zip(alone.iter_mut()) {
        let state = &rows[band];
        *alone = state.distances::<NC>();
        all.merge::<NC, TD>(state, &[true; LANES]);
        let s = scalar::<NC>(alone);
        if contour.winding > 0 {
            inner.merge::<NC, TD>(state, &s.map(|s| s >= 0.0));
        } else if contour.winding < 0 {
            outer.merge::<NC, TD>(state, &s.map(|s| s <= 0.0));
        }
    }
    let (all, mut inner, mut outer) = (all.distances::<NC>(), inner.distances::<NC>(), outer.distances::<NC>());
    let (is, os) = (scalar::<NC>(&inner), scalar::<NC>(&outer));
    let (mut inside, mut outside): (Mask, Mask) = ([false; LANES], [false; LANES]);
    for x in 0..LANES {
        inside[x] = (is[x] >= 0.0) & (is[x].abs() <= os[x].abs());
        outside[x] = !inside[x] & (os[x] <= 0.0) & (os[x].abs() < is[x].abs());
    }
    // Of the contours on a texel's side, the one that it's deepest in, nearer than the other side.
    for (contour, alone) in contours.iter().zip(alone.iter()) {
        let s = scalar::<NC>(alone);
        if contour.winding > 0 {
            let d = scalar::<NC>(&inner);
            put(
                &mut inner,
                alone,
                &core::array::from_fn(|x| (s[x].abs() < os[x].abs()) & (s[x] > d[x])),
            );
        } else if contour.winding < 0 {
            let d = scalar::<NC>(&outer);
            put(
                &mut outer,
                alone,
                &core::array::from_fn(|x| (s[x].abs() < is[x].abs()) & (s[x] < d[x])),
            );
        }
    }
    let mut d = all;
    put(&mut d, &inner, &inside);
    put(&mut d, &outer, &outside);
    for (contour, alone) in contours.iter().zip(alone.iter()) {
        let (s, ds) = (scalar::<NC>(alone), scalar::<NC>(&d));
        let (from_inside, from_outside) = (contour.winding != 1, contour.winding != -1);
        put(
            &mut d,
            alone,
            &core::array::from_fn(|x| {
                let other = (inside[x] & from_inside) | (outside[x] & from_outside);
                other & (s[x] * ds[x] >= 0.0) & (s[x].abs() < ds[x].abs())
            }),
        );
    }
    let (s, ds) = (scalar::<NC>(&all), scalar::<NC>(&d));
    put(&mut d, &all, &core::array::from_fn(|x| s[x] == ds[x]));
    d
}

/// Takes edge `i` into each row that it may be nearest to.
#[inline(always)]
fn visit<const NC: usize, const TD: bool>(job: &Job<'_>, i: usize, rows: &mut [State; SIDE / 2], hints: &mut [f64]) {
    let edge = &job.shape.edges[i];
    let near = Near::new(edge, job.middle);
    let mask = match NC {
        3 => edge.color & 7,
        1 => 1,
        _ => 0,
    } | if TD { 8 } else { 0 };
    // Where the search for the nearest point starts: where the texel above found it.
    let mut from = [hints[i] as f32; LANES];
    for (row, y) in rows.iter_mut().zip(job.ys) {
        let (need, close, beside) = bounds::<NC>(&near, job.xs, y, row, mask);
        if close {
            let hits = match edge.geom {
                GeomData::Line(_) => to_line(&near, job.xs, y),
                GeomData::Quad(_) => to_quad(&near, job.xs, y, &mut from),
                GeomData::Curve(_) => one_by_one(edge, &near, job, y, need, &mut from),
            };
            for c in 0..4 {
                if mask & (1 << c) != 0 {
                    row.0[c].take(&hits);
                }
            }
        }
        if close || beside {
            corners::<NC>(&near, job.xs, y, mask, row);
        }
    }
    hints[i] = f64::from(from[0]);
}

/// Which texels of a row an edge may be nearest to, going by the box around it, whether there are any, and whether its
/// extension past a corner may be.
#[inline(always)]
fn bounds<const NC: usize>(edge: &Near, xs: &Row, y: &Row, row: &State, mask: u8) -> ([bool; LANES], bool, bool) {
    // The square of how far each texel's nearest edge is, the farthest of the channels.
    let mut reach = [0.0; LANES];
    for c in 0..4 {
        if mask & (1 << c) != 0 {
            let d = &row.0[c].distance;
            for x in 0..LANES {
                let d2 = d[x] * d[x] * MARGIN;
                reach[x] = if d2 > reach[x] { d2 } else { reach[x] };
            }
        }
    }
    let mut need = [false; LANES];
    let (mut close, mut beside) = (0u32, 0u32);
    for x in 0..LANES {
        let (left, right) = (edge.least.x - xs[x], xs[x] - edge.most.x);
        let out = if left > right { left } else { right };
        let out = if out > 0.0 { out } else { 0.0 };
        let (below, over) = (edge.least.y - y[x], y[x] - edge.most.y);
        let above = if below > over { below } else { over };
        let above = if above > 0.0 { above } else { 0.0 };
        need[x] = out * out + above * above <= reach[x];
        close |= u32::from(need[x]);
        if NC > 0 {
            let (ax, bx) = (xs[x] - edge.start.x, xs[x] - edge.end.x);
            let (ay, by) = (y[x] - edge.start.y, y[x] - edge.end.y);
            beside |= u32::from((ax * ax + ay * ay) * edge.cos_a2 < reach[x]);
            beside |= u32::from((bx * bx + by * by) * edge.cos_b2 < reach[x]);
        }
    }
    (need, close != 0, beside != 0)
}

impl Nearest {
    /// Takes the distances that are nearer, or as near and squarer to the edge.
    #[inline(always)]
    fn take(&mut self, hits: &Hits) {
        for x in 0..LANES {
            let (a, b) = (hits.distance[x].abs(), self.distance[x].abs());
            let take = (a < b) | ((a == b) & (hits.dot[x] < self.dot[x]));
            self.distance[x] = if take { hits.distance[x] } else { self.distance[x] };
            self.dot[x] = if take { hits.dot[x] } else { self.dot[x] };
            self.pseudo[x] = if take { hits.pseudo[x] } else { self.pseudo[x] };
        }
    }
}

impl State {
    const NONE: State = State([Nearest::NONE; 4]);

    /// The distances it comes to.
    #[inline(always)]
    fn distances<const NC: usize>(&self) -> Apart {
        let mut d = [[0.0; LANES]; 4];
        for (d, n) in d.iter_mut().zip(&self.0).take(NC) {
            for x in 0..LANES {
                let beside = if n.distance[x] < 0.0 { n.neg[x] } else { n.pos[x] };
                d[x] = if n.pseudo[x].abs() < beside.abs() {
                    n.pseudo[x]
                } else {
                    beside
                };
            }
        }
        d[3] = self.0[3].distance;
        d
    }

    /// Takes what's nearer in `o`, for the texels in `which`.
    #[inline(always)]
    fn merge<const NC: usize, const TD: bool>(&mut self, o: &State, which: &Mask) {
        for (c, (to, from)) in self.0.iter_mut().zip(&o.0).enumerate() {
            if c >= NC && !(TD && c == 3) {
                continue;
            }
            for x in 0..LANES {
                let (a, b) = (from.distance[x].abs(), to.distance[x].abs());
                let take = which[x] & ((a < b) | ((a == b) & (from.dot[x] < to.dot[x])));
                to.distance[x] = if take { from.distance[x] } else { to.distance[x] };
                to.dot[x] = if take { from.dot[x] } else { to.dot[x] };
                to.pseudo[x] = if take { from.pseudo[x] } else { to.pseudo[x] };
                to.neg[x] = if which[x] & (from.neg[x] > to.neg[x]) {
                    from.neg[x]
                } else {
                    to.neg[x]
                };
                to.pos[x] = if which[x] & (from.pos[x] < to.pos[x]) {
                    from.pos[x]
                } else {
                    to.pos[x]
                };
            }
        }
    }
}

/// -1 for what's not above zero, as [`crate::math::non_zero_sign`].
#[inline(always)]
fn sign(x: f32) -> f32 {
    if x > 0.0 { 1.0 } else { -1.0 }
}

/// `straight`, where a point is past the end and that's nearer than `far`, the edge itself (`eval::PEdge::to_pseudo`).
#[inline(always)]
fn extended(past: bool, straight: f32, far: f32) -> f32 {
    if past & (straight.abs() <= far.abs()) {
        straight
    } else {
        far
    }
}

/// `edge::LineData::signed_distance` for a row.
#[inline(always)]
fn to_line(edge: &Near, xs: &Row, y: &Row) -> Hits {
    let mut hits = Hits::NONE;
    for x in 0..LANES {
        let p = P { x: xs[x], y: y[x] };
        let (ap, bp) = (p.from(edge.start), p.from(edge.end));
        let along = ap.dot(edge.ab) * edge.inv_len2;
        let to = P::either(along > 0.5, bp, ap);
        let straight = ap.cross(edge.ab) * edge.inv_len;
        let end2 = to.dot(to);
        let inside = (along > 0.0) & (along < 1.0) & (straight * straight < end2);
        let far = end2.sqrt();
        let dot = (edge.dir0.dot(to) / far).abs();
        let dot = if inside | (far == 0.0) { 0.0 } else { dot };
        let distance = if inside { straight } else { sign(straight) * far };
        hits.distance[x] = distance;
        hits.dot[x] = dot;
        // From the end that it's past: both give the same line, but one a smaller error.
        let straight = to.cross(edge.dir0);
        hits.pseudo[x] = extended((along < 0.0) | (along > 1.0), straight, distance);
    }
    hits
}

/// `edge::QuadData::signed_distance_warm` for a row.
#[inline(always)]
fn to_quad(edge: &Near, xs: &Row, y: &Row, from: &mut Row) -> Hits {
    let (ca, cb) = (edge.ca, edge.cb);
    let (mut cc, mut cd) = ([0.0; LANES], [0.0; LANES]);
    let mut twice = 0u32;
    for x in 0..LANES {
        let qa = edge.start.from(P { x: xs[x], y: y[x] });
        cc[x] = edge.cc0 + qa.dot(edge.br);
        cd[x] = qa.dot(edge.ab);
        twice |= u32::from(edge.slope_min + cc[x] < 0.0);
    }
    let (mut low, mut first) = ([0.0; LANES], [0.0; LANES]);
    if twice != 0 {
        // Past the middle of the circle that the curve bends around there may be two nearest points: one before the
        // distance stops getting shorter along the curve, and one after it starts to again.
        let mut high = [0.0; LANES];
        let half = if cb > 0.0 { 1.0 } else { -1.0 };
        for x in 0..LANES {
            let turns = cb * cb - 3.0 * ca * cc[x];
            let some = (edge.slope_min + cc[x] < 0.0) & (turns > 0.0);
            let root = if some { turns } else { 1.0 }.sqrt();
            let q = -(cb + half * root);
            let (a, b) = (q / (3.0 * ca), cc[x] / q);
            let (a, b) = if a < b { (a, b) } else { (b, a) };
            let unit = |t: f32| {
                let t = if t > 0.0 { t } else { 0.0 };
                if t < 1.0 { t } else { 1.0 }
            };
            high[x] = if some { unit(a) } else { 0.0 };
            low[x] = if some { unit(b) } else { 0.0 };
        }
        first = root(ca, cb, &cc, &cd, from, &[0.0; LANES], &high);
    }
    let second = root(ca, cb, &cc, &cd, from, &low, &[1.0; LANES]);
    let mut hits = Hits::NONE;
    for x in 0..LANES {
        let p = P { x: xs[x], y: y[x] };
        let (pa, pb) = (p.from(edge.start), p.from(edge.end));
        let (d0, d1) = (pa.dot(pa), pb.dot(pb));
        let last = d1 < d0;
        let end2 = if last { d1 } else { d0 };
        // From the curve to the point, at a place between the ends.
        let at = |t: f32| P {
            x: pa.x - (2.0 * edge.ab.x + t * edge.br.x) * t,
            y: pa.y - (2.0 * edge.ab.y + t * edge.br.y) * t,
        };
        let (q1, q2) = (at(first[x]), at(second[x]));
        let one = (twice != 0) & (first[x] > 0.0) & ((second[x] <= 0.0) | (q1.dot(q1) < q2.dot(q2)));
        let t = if one { first[x] } else { second[x] };
        let q = P::either(one, q1, q2);
        let d = q.dot(q);
        let inside = (t > 0.0) & (t < 1.0) & (d <= end2);
        let dir = P {
            x: edge.ab.x + t * edge.br.x,
            y: edge.ab.y + t * edge.br.y,
        };
        let dir = P::either((dir.x == 0.0) & (dir.y == 0.0), edge.end.from(edge.start), dir);
        let (pe, unit) = (P::either(last, pb, pa), P::either(last, edge.dir1, edge.dir0));
        let far = (if inside { d } else { end2 }).sqrt();
        let along = unit.dot(pe);
        let dot = (along / far).abs();
        let straight = pe.cross(unit);
        let distance = sign(if inside { q.cross(dir) } else { straight }) * far;
        hits.distance[x] = distance;
        hits.dot[x] = if inside | (far == 0.0) { 0.0 } else { dot };
        let past = !inside & ((last & (along > 0.0)) | (!last & (along < 0.0)));
        hits.pseudo[x] = extended(past, straight, distance);
        from[x] = if inside { t } else { from[x] };
    }
    hits
}

/// Where `ca t^3 + cb t^2 + cc t + cd`, which only rises from `lo` to `hi`, is zero between them, or 0 where it isn't:
/// `edge::rtsafe`'s steps, for a row.
#[inline(always)]
fn root(ca: f32, cb: f32, cc: &Row, cd: &Row, from: &Row, lo: &Row, hi: &Row) -> Row {
    const ENOUGH: f32 = 1e-4;
    let (ca3, cb2) = (3.0 * ca, 2.0 * cb);
    let (mut t, mut lo, mut hi) = ([0.0; LANES], *lo, *hi);
    // The last step taken, and the one before: below `ENOUGH`, a texel is done.
    let (mut step, mut before) = ([0.0; LANES], [1.0; LANES]);
    let mut left = 0u32;
    for x in 0..LANES {
        let f = |t: f32| ((ca * t + cb) * t + cc[x]) * t + cd[x];
        let (start, end) = (f(lo[x]), f(hi[x]));
        let any = (start < 0.0) & (end > 0.0);
        let guess = lo[x] - start * (hi[x] - lo[x]) / (end - start);
        let guess = if (from[x] > lo[x]) & (from[x] < hi[x]) {
            from[x]
        } else {
            guess
        };
        t[x] = if any { guess } else { 0.0 };
        step[x] = if any { 1.0 } else { 0.0 };
        left |= u32::from(any);
    }
    // A halving gains one bit: after 40 there's nothing left between two `f32`s.
    for _ in 0..40 {
        if left == 0 {
            break;
        }
        left = 0;
        for x in 0..LANES {
            let at = t[x];
            let going = step[x] > ENOUGH;
            let f = ((ca * at + cb) * at + cc[x]) * at + cd[x];
            let d1 = (ca3 * at + cb2) * at + cc[x];
            let d2 = 2.0 * ca3 * at + cb2;
            let low = if f < 0.0 { at } else { lo[x] };
            let high = if f < 0.0 { hi[x] } else { at };
            let den = 2.0 * d1 * d1 - f * d2;
            let move_by = 2.0 * f * d1 / den;
            let next = at - move_by;
            let good = (d1 > 0.0) & (den > 0.0) & (next >= low) & (next <= high);
            let good = good & ((2.0 * f).abs() <= (before[x] * d1).abs());
            let half = 0.5 * (high - low);
            let to = if good { next } else { low + half };
            let moved = if good { move_by.abs() } else { half };
            t[x] = if going { to } else { at };
            lo[x] = if going { low } else { lo[x] };
            hi[x] = if going { high } else { hi[x] };
            before[x] = if going { step[x] } else { before[x] };
            step[x] = if going { moved } else { step[x] };
            left |= u32::from(step[x] > ENOUGH);
        }
    }
    t
}

/// A cubic's distances, each texel's by itself, and only where it may be the nearest.
#[inline(always)]
fn one_by_one(edge: &PEdge, near: &Near, job: &Job<'_>, y: &Row, need: [bool; LANES], from: &mut Row) -> Hits {
    let mut hits = Hits::NONE;
    for x in 0..LANES {
        if need[x] {
            let p = job.middle + Vec2::new(f64::from(job.xs[x]), f64::from(y[x]));
            let mut hint = f64::from(from[x]);
            let (mut sd, param) = edge.signed_distance_hint(p, &mut hint);
            let mut distance = sd.distance as f32;
            if param <= 0.0 || param >= 1.0 {
                // To an end, as the edge that starts there has it: the two have to be the same for a tie.
                let p = P { x: job.xs[x], y: y[x] };
                let to = p.from(if param <= 0.0 { near.start } else { near.end });
                distance = to.dot(to).sqrt().copysign(distance);
            }
            (hits.distance[x], hits.dot[x]) = (distance, sd.dot as f32);
            edge.to_pseudo(&mut sd, p, param);
            let pseudo = sd.distance as f32;
            hits.pseudo[x] = if pseudo.abs() < distance.abs() {
                pseudo
            } else {
                distance
            };
            from[x] = hint as f32;
        }
    }
    hits
}

/// The perpendiculars to an edge's extensions past its corners, as `eval::perpendiculars`. Ones longer than what's found
/// so far are looked at too, and change nothing.
#[inline(always)]
fn corners<const NC: usize>(edge: &Near, xs: &Row, y: &Row, mask: u8, row: &mut State) {
    if NC == 0 {
        return;
    }
    let (mut neg, mut pos) = ([-f32::MAX; LANES], [f32::MAX; LANES]);
    for x in 0..LANES {
        let p = P { x: xs[x], y: y[x] };
        let (ap, bp) = (p.from(edge.start), p.from(edge.end));
        let (pa, pb) = (ap.cross(edge.dir0), bp.cross(edge.dir1));
        let va = (ap.dot(edge.bis_a) > 0.0) & (ap.dot(edge.dir0) < 0.0);
        let vb = (bp.dot(edge.bis_b) < 0.0) & (bp.dot(edge.dir1) > 0.0);
        let low = if va & (pa <= 0.0) { pa } else { -f32::MAX };
        let high = if va & (pa >= 0.0) { pa } else { f32::MAX };
        neg[x] = if vb & (pb <= 0.0) & (pb > low) { pb } else { low };
        pos[x] = if vb & (pb >= 0.0) & (pb < high) { pb } else { high };
    }
    for (c, n) in row.0.iter_mut().enumerate().take(NC) {
        if mask & (1 << c) != 0 {
            for x in 0..LANES {
                n.neg[x] = if neg[x] > n.neg[x] { neg[x] } else { n.neg[x] };
                n.pos[x] = if pos[x] < n.pos[x] { pos[x] } else { n.pos[x] };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use warpforge::wide::{Level, limit};

    use super::*;
    use crate::{DEFAULT_ANGLE_THRESHOLD, FillRule, Shape, edge_coloring_simple};

    const SHAPES: [&str; 6] = [
        // A square with a hole.
        "{ 0,0; 0,1; 1,1; 1,0; # } { 0.3,0.3; 0.3,0.7; 0.7,0.7; 0.7,0.3; # }",
        // Sharp corners.
        "{ 0,1; 0.2,0.3; 0.9,0.3; 0.35,-0.1; 0.6,-0.8; 0,-0.35; -0.6,-0.8; -0.35,-0.1; -0.9,0.3; -0.2,0.3; # }",
        // Contours that overlap.
        "{ 0,0; 0,1; 1,1; 1,0; # } { 0.5,0.5; 0.5,1.5; 1.5,1.5; 1.5,0.5; # }",
        // Lines that meet cubics, as in an OTF font.
        "{ 0.67,0.5; 0.58,0.5; (0.55,0.59; 0.48,0.65); 0.38,0.65; (0.38,0.74; 0.65,0.64); # }",
        // Curves that bend so far that points inside have two nearest places.
        "{ 0,0; (0.5,-1.9); 1,0; (0.5,0.4); # } { 0.2,0.9; (0.21,1.4); 0.22,0.9; # }",
        // All three kinds.
        "{ 0,0; (0.5,-0.5); 1,0; (1.5,0.2; 1.3,0.9); 1,1; (0.5,1.4); 0,1; (-0.4,0.6; -0.3,0.2); # }",
    ];

    const OVERLAPPING: usize = 2;

    /// Calls `of` with each shape at each size, a tile at a time: where its texels are.
    fn each_tile(overlap: bool, mut of: impl FnMut(&PreparedShape, [f64; SIDE], [f64; SIDE])) {
        for (i, desc) in SHAPES.iter().enumerate() {
            // Without support for overlaps, a point in one contour and out of another has no right sign.
            if i == OVERLAPPING && !overlap {
                continue;
            }
            let mut shape = Shape::from_description(desc).unwrap();
            shape.normalize();
            shape.orient_contours(FillRule::NonZero);
            edge_coloring_simple(&mut shape, DEFAULT_ANGLE_THRESHOLD, 0);
            let shape = PreparedShape::new(&shape);
            for per_unit in [9.3, 23.0] {
                let tiles = (4.0 * per_unit / SIDE as f64) as usize;
                for tile in 0..tiles * tiles {
                    let at =
                        |from: usize| core::array::from_fn(|i| ((from * SIDE + i) as f64 + 0.5) / per_unit - 1.6013);
                    of(&shape, at(tile % tiles), at(tile / tiles));
                }
            }
        }
    }

    fn compare<const NC: usize, const TD: bool>(overlap: bool) {
        each_tile(overlap, |shape, xs, ys| {
            let corners = (Vec2::new(xs[0], ys[0]), Vec2::new(xs[SIDE - 1], ys[SIDE - 1]));
            let mut one = Evaluator::<NC, TD>::new(shape, overlap);
            let mut all = Evaluator::<NC, TD>::new(shape, overlap);
            one.set_tile(corners.0, corners.1);
            all.set_tile(corners.0, corners.1);
            let mut dists = Dists::default();
            let mut before = None;
            for level in Level::supported() {
                limit(level);
                all.hints.fill(0.5);
                all.tile(&xs, &ys, &mut dists);
                let bits = dists
                    .as_flattened()
                    .iter()
                    .map(|d| d.map(f64::to_bits))
                    .collect::<Vec<_>>();
                assert!(
                    before.replace(bits.clone()).is_none_or(|b| b == bits),
                    "{}",
                    level.name()
                );
            }
            for (y, row) in dists.iter().enumerate() {
                for (x, d) in row.iter().enumerate() {
                    let p = Vec2::new(xs[x], ys[y]);
                    let want = one.distance(p);
                    // A channel by itself may go either way between two edges that are just as near: what's drawn may not.
                    let drawn = |d: &Dist| match NC {
                        3 => median(d[0], d[1], d[2]),
                        1 => d[0],
                        _ => d[3],
                    };
                    assert!(
                        (drawn(d) - drawn(&want)).abs() < 2e-6,
                        "{NC} {TD} {p:?}: {d:?}, not {want:?}"
                    );
                    assert!(
                        !TD || (d[3] - want[3]).abs() < 2e-6,
                        "{NC} {p:?}: {} away, not {}",
                        d[3],
                        want[3]
                    );
                }
            }
        });
    }

    #[test]
    fn a_tile_has_the_distances_of_each_texel_by_itself_at_every_level() {
        for overlap in [false, true] {
            compare::<0, true>(overlap);
            compare::<1, false>(overlap);
            compare::<3, false>(overlap);
            compare::<3, true>(overlap);
        }
    }
}
