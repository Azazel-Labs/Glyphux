//! Drawing a glyph's artwork to pixels.

use super::{ArtPaint, ArtStep, ColorImage, ColorPicture, ColorShapes, premultiply};
use crate::color::source_over;
use crate::io::MAX_PNG_SIDE;
use crate::sort::Sort as _;
use crate::{Segment, Shape, Vec2};

mod blend;

/// Whole pixels: left, top, right, bottom, y down.
type Frame = [i32; 4];

/// The pixels a box touches, or `None` when it is empty or too large.
fn frame(l: f64, t: f64, r: f64, b: f64) -> Option<Frame> {
    let f = [l.floor(), t.floor(), r.ceil(), b.ceil()];
    let side = 1.0..=f64::from(MAX_PNG_SIDE);
    (f.iter().all(|v| v.abs() < 1e6) && side.contains(&(f[2] - f[0])) && side.contains(&(f[3] - f[1])))
        .then(|| f.map(|v| v as i32))
}

/// What a clip lets through: how much of each pixel of `at`, a part of the image; none elsewhere.
struct Mask {
    at: Frame,
    cover: Vec<f32>,
}

struct Canvas {
    /// The image's place from the glyph's origin.
    frame: Frame,
    ppem: f64,
    skew: f64,
    width: usize,
    height: usize,
}

pub(super) fn shapes(art: &ColorShapes, ppem: f64, skew: f64) -> Option<ColorImage> {
    let b = art.bounds;
    // Leaning moves the top and the bottom each by its own height.
    let (low, high) = ((b.bottom * skew).min(b.top * skew), (b.bottom * skew).max(b.top * skew));
    let frame = frame(
        (b.left + low) * ppem,
        -b.top * ppem,
        (b.right + high) * ppem,
        -b.bottom * ppem,
    )?;
    let canvas = Canvas {
        frame,
        ppem,
        skew,
        width: (frame[2] - frame[0]) as usize,
        height: (frame[3] - frame[1]) as usize,
    };
    let clear = || vec![[0f32; 4]; canvas.width * canvas.height];
    // The clips in effect. Each group starts over with none, and those around it cut it whole.
    let mut clips: Vec<Option<Mask>> = vec![None];
    let mut layers = vec![clear()];
    let mut modes = Vec::new();
    for step in &art.steps {
        match step {
            ArtStep::PushClip(shape) => {
                let mask = canvas.mask(shape, clips.last()?.as_ref());
                clips.push(Some(mask));
            }
            ArtStep::PopClip => drop(clips.pop()),
            ArtStep::Fill(paint) => canvas.fill(paint, clips.last()?.as_ref(), layers.last_mut()?),
            ArtStep::PushGroup(mode) => {
                clips.push(None);
                layers.push(clear());
                modes.push(*mode);
            }
            ArtStep::PopGroup => {
                clips.pop();
                let (mode, top) = (modes.pop()?, layers.pop()?);
                let below = layers.last_mut()?;
                canvas.each(clips.last()?.as_ref(), |i, cover| {
                    let over = blend::blend(mode, top[i], below[i]);
                    below[i] = std::array::from_fn(|c| below[i][c] + (over[c] - below[i][c]) * cover);
                });
            }
        }
    }
    Some(ColorImage {
        x: frame[0],
        y: frame[1],
        width: canvas.width as u32,
        height: canvas.height as u32,
        rgba: layers.first()?.iter().flat_map(|c| bytes(*c)).collect(),
    })
}

impl Canvas {
    /// Calls `f` with the index of each pixel `mask` lets anything through to, and how much.
    fn each(&self, mask: Option<&Mask>, mut f: impl FnMut(usize, f32)) {
        let Some(m) = mask else {
            (0..self.width * self.height).for_each(|i| f(i, 1.0));
            return;
        };
        let wide = (m.at[2] - m.at[0]) as usize;
        for (row, cover) in m.cover.chunks_exact(wide.max(1)).enumerate() {
            let start = (m.at[1] as usize + row) * self.width + m.at[0] as usize;
            for (x, &c) in cover.iter().enumerate() {
                if c > 0.0 {
                    f(start + x, c);
                }
            }
        }
    }

    fn fill(&self, paint: &ArtPaint, clip: Option<&Mask>, layer: &mut [[f32; 4]]) {
        let solid = match paint {
            ArtPaint::Solid(c) => Some(premultiply(*c)),
            _ => None,
        };
        self.each(clip, |i, cover| {
            let color = solid.unwrap_or_else(|| {
                let x = f64::from(self.frame[0]) + (i % self.width) as f64 + 0.5;
                let y = -(f64::from(self.frame[1]) + (i / self.width) as f64 + 0.5);
                paint.evaluate(Vec2::new((x - self.skew * y) / self.ppem, y / self.ppem))
            });
            layer[i] = source_over(color.map(|c| c * cover), layer[i]);
        });
    }

    /// How much of each pixel is inside `shape`, times what `outer` lets through.
    fn mask(&self, shape: &Shape, outer: Option<&Mask>) -> Mask {
        let place = |p: Vec2| {
            [
                ((p.x + self.skew * p.y) * self.ppem - f64::from(self.frame[0])) as f32,
                (-p.y * self.ppem - f64::from(self.frame[1])) as f32,
            ]
        };
        let mut lines = Vec::new();
        for edge in shape.contours.iter().flat_map(|c| &c.edges) {
            flatten(&edge.segment, place, &mut lines);
        }
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in lines.iter().flatten() {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let full = outer.map_or([0, 0, self.width as i32, self.height as i32], |m| m.at);
        let at = [
            (lo[0].floor() as i32).clamp(full[0], full[2]),
            (lo[1].floor() as i32).clamp(full[1], full[3]),
            (hi[0].ceil() as i32).clamp(full[0], full[2]),
            (hi[1].ceil() as i32).clamp(full[1], full[3]),
        ];
        let (wide, high) = ((at[2] - at[0]).max(0) as usize, (at[3] - at[1]).max(0) as usize);
        // Each line adds what it covers of the pixels to its right, as a rise where it is: summed
        // along the row, that is a pixel's winding. Two more hold the rises past the row's end.
        let stride = wide + 2;
        let mut rises = vec![0f32; stride * high];
        for line in lines {
            let [a, b] = line.map(|p| [p[0] - at[0] as f32, p[1] - at[1] as f32]);
            accumulate(&mut rises, stride, high, a, b);
        }
        let mut cover = Vec::with_capacity(wide * high);
        for (y, row) in rises.chunks_exact(stride).enumerate() {
            let mut sum = 0.0;
            for (x, rise) in row[..wide].iter().enumerate() {
                sum += rise;
                let inside = sum.abs().min(1.0);
                let through = outer.map_or(1.0, |m| {
                    let (mx, my) = (x as i32 + at[0] - m.at[0], y as i32 + at[1] - m.at[1]);
                    m.cover[(my * (m.at[2] - m.at[0]) + mx) as usize]
                });
                // Rounding leaves traces where there is nothing.
                cover.push(if inside < 1e-3 { 0.0 } else { inside * through });
            }
        }
        Mask { at, cover }
    }
}

/// A premultiplied color in bytes, no part over its alpha.
fn bytes(c: [f32; 4]) -> [u8; 4] {
    let a = c[3].clamp(0.0, 1.0);
    [c[0].clamp(0.0, a), c[1].clamp(0.0, a), c[2].clamp(0.0, a), a].map(|v| (v * 255.0 + 0.5) as u8)
}

/// Adds a segment as lines that stay within a fortieth of a pixel of it.
fn flatten(segment: &Segment, place: impl Fn(Vec2) -> [f32; 2], out: &mut Vec<[[f32; 2]; 2]>) {
    let points: &[Vec2] = match segment {
        Segment::Linear(p) => p,
        Segment::Quadratic(p) => p,
        Segment::Cubic(p) => p,
    };
    let p: Vec<[f32; 2]> = points.iter().map(|&p| place(p)).collect();
    // How much the curve bends bounds how far a line strays from it.
    let bend = p
        .windows(3)
        .map(|w| (w[0][0] - 2.0 * w[1][0] + w[2][0]).hypot(w[0][1] - 2.0 * w[1][1] + w[2][1]))
        .fold(0.0, f32::max);
    let degree = (p.len() - 1) as f32;
    let n = (degree * (degree - 1.0) * bend / 0.2).sqrt().ceil().clamp(1.0, 200.0) as u32;
    let mut from = p[0];
    for i in 1..=n {
        let to = if i == n {
            p[p.len() - 1]
        } else {
            along(&p, i as f32 / n as f32)
        };
        out.push([from, to]);
        from = to;
    }
}

/// The point at `t` of a curve with up to four control points.
fn along(p: &[[f32; 2]], t: f32) -> [f32; 2] {
    let mut q = [[0f32; 2]; 4];
    q[..p.len()].copy_from_slice(p);
    for n in (1..p.len()).rev() {
        for i in 0..n {
            q[i] = [0, 1].map(|k| q[i][k] + (q[i + 1][k] - q[i][k]) * t);
        }
    }
    q[0]
}

/// Adds a line's rises to every row it crosses. What is left of the first pixel counts as at its
/// edge, and what is right of the last as past it.
fn accumulate(rises: &mut [f32], stride: usize, high: usize, a: [f32; 2], b: [f32; 2]) {
    if a[1] == b[1] {
        return;
    }
    let (sign, a, b) = if a[1] < b[1] { (1.0, a, b) } else { (-1.0, b, a) };
    let slope = (b[0] - a[0]) / (b[1] - a[1]);
    let end = (stride - 2) as f32;
    let at = |y: f32| (a[0] + slope * (y - a[1])).clamp(a[0].min(b[0]), a[0].max(b[0]));
    let last = (b[1].ceil().max(0.0) as usize).min(high);
    for y in a[1].max(0.0) as usize..last {
        let (from, to) = (a[1].max(y as f32), b[1].min(y as f32 + 1.0));
        // Cut where the line crosses either side, so each piece is all inside or all out.
        let mut cuts = [from, to, to, to];
        if slope != 0.0 {
            for (cut, side) in cuts[1..3].iter_mut().zip([0.0, end]) {
                *cut = (a[1] + (side - a[0]) / slope).clamp(from, to);
            }
            cuts[1..3].order_by(f32::total_cmp);
        }
        for c in cuts.windows(2).filter(|c| c[0] < c[1]) {
            let (x0, x1) = (at(c[0]).clamp(0.0, end), at(c[1]).clamp(0.0, end));
            rise(
                &mut rises[y * stride..][..stride],
                x0.min(x1),
                x0.max(x1),
                sign * (c[1] - c[0]),
            );
        }
    }
}

/// Adds a line from `x0` right to `x1` within one row, `height` high.
fn rise(row: &mut [f32], x0: f32, x1: f32, height: f32) {
    let (first, last) = (x0 as usize, x1.ceil() as usize);
    if last <= first + 1 {
        let middle = f32::midpoint(x0, x1) - first as f32;
        row[first] += height * (1.0 - middle);
        row[first + 1] += height * middle;
        return;
    }
    // Each pixel is covered by all of the line before it and part of its own piece; the rise is
    // how much more that is than the pixel before.
    let steep = height / (x1 - x0);
    let (mut passed, mut covered) = (0.0, 0.0);
    for x in first..last {
        let (l, r) = ((x as f32).max(x0), (x as f32 + 1.0).min(x1));
        let piece = steep * (r - l);
        let now = passed + piece * (x as f32 + 1.0 - f32::midpoint(l, r));
        row[x] += now - covered;
        covered = now;
        passed += piece;
    }
    row[last] += height - covered;
}

pub(super) fn picture(p: &ColorPicture, ppem: f64, skew: f64) -> Option<ColorImage> {
    let (w, h, pixels) = p.decode()?;
    let (w, h) = (w as usize, h as usize);
    // The size of the picture's pixels in the image, and where the picture's edges are there.
    let scale = ppem / p.ppem;
    let (left, bottom) = (p.origin[0] * ppem, p.origin[1] * ppem);
    let (right, top) = (left + w as f64 * scale, bottom + h as f64 * scale);
    let (low, high) = ((bottom * skew).min(top * skew), (bottom * skew).max(top * skew));
    let at = frame(left + low, -top, right + high, -bottom)?;
    let source: Vec<[f32; 4]> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| premultiply([c[0], c[1], c[2], c[3]].map(|v| f32::from(v) / 255.0)))
        .collect();
    let (width, height) = ((at[2] - at[0]) as u32, (at[3] - at[1]) as u32);
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    let mut row = vec![[0f32; 4]; w];
    for y in at[1]..at[3] {
        let y = f64::from(y) + 0.5;
        row.fill([0.0; 4]);
        for (i, weight) in weights((y + top) / scale, scale, h) {
            for (sum, c) in row.iter_mut().zip(&source[i * w..]) {
                *sum = std::array::from_fn(|k| sum[k] + c[k] * weight);
            }
        }
        let left = left - skew * y;
        for x in at[0]..at[2] {
            let mut sum = [0f32; 4];
            for (i, weight) in weights((f64::from(x) + 0.5 - left) / scale, scale, w) {
                sum = std::array::from_fn(|k| sum[k] + row[i][k] * weight);
            }
            rgba.extend_from_slice(&bytes(sum));
        }
    }
    Some(ColorImage {
        x: at[0],
        y: at[1],
        width,
        height,
        rgba,
    })
}

/// Which of a picture's `len` pixels show at `at`, and how much of each: the two nearest where it
/// is drawn larger, the part of each that an image pixel covers where smaller. Past its ends it is
/// clear.
fn weights(at: f64, scale: f64, len: usize) -> impl Iterator<Item = (usize, f32)> {
    // Either way, how much of each pixel falls in a span this wide around `at`.
    let reach = (0.5 / scale).max(0.5);
    let first = (at - reach).floor() as i64;
    let last = (at + reach).floor() as i64;
    let weight = move |i: i64| ((at + reach).min(i as f64 + 1.0) - (at - reach).max(i as f64)).max(0.0);
    let total: f64 = (first..=last).map(weight).sum();
    (first.max(0)..=last.min(len as i64 - 1)).map(move |i| (i as usize, (weight(i) / total) as f32))
}
