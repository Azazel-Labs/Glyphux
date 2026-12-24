//! COLR's blend modes, which are CSS's and Porter and Duff's.

use super::super::CompositeMode;
use crate::color::source_over;

/// `s` over `d` by a blend mode, all premultiplied.
#[rustfmt::skip]
pub(super) fn blend(mode: CompositeMode, s: [f32; 4], d: [f32; 4]) -> [f32; 4] {
    use CompositeMode as M;
    let (sa, da) = (s[3], d[3]);
    // For the modes that only keep some of each.
    let mix = |fs: f32, fd: f32| std::array::from_fn(|c| (s[c] * fs + d[c] * fd).min(1.0));
    // For those that make a new color where both are.
    let each = |f: fn(f32, f32) -> f32| both(s, d, |s, d| std::array::from_fn(|c| f(s[c], d[c])));
    match mode {
        M::Clear => [0.0; 4],
        M::Source => s,
        M::Destination => d,
        M::SourceOver => source_over(s, d),
        M::DestinationOver => source_over(d, s),
        M::SourceIn => mix(da, 0.0),
        M::DestinationIn => mix(0.0, sa),
        M::SourceOut => mix(1.0 - da, 0.0),
        M::DestinationOut => mix(0.0, 1.0 - sa),
        M::SourceAtop => mix(da, 1.0 - sa),
        M::DestinationAtop => mix(1.0 - da, sa),
        M::Xor => mix(1.0 - da, 1.0 - sa),
        M::Plus => mix(1.0, 1.0),
        M::Screen => each(|s, d| s + d - s * d),
        M::Overlay => each(|s, d| hard_light(d, s)),
        M::Darken => each(f32::min),
        M::Lighten => each(f32::max),
        M::ColorDodge => each(|s, d| if d == 0.0 { 0.0 } else if s >= 1.0 { 1.0 } else { (d / (1.0 - s)).min(1.0) }),
        M::ColorBurn => each(|s, d| if d >= 1.0 { 1.0 } else if s <= 0.0 { 0.0 } else { 1.0 - ((1.0 - d) / s).min(1.0) }),
        M::HardLight => each(hard_light),
        M::SoftLight => each(|s, d| {
            if s <= 0.5 {
                return d - (1.0 - 2.0 * s) * d * (1.0 - d);
            }
            let g = if d <= 0.25 { ((16.0 * d - 12.0) * d + 4.0) * d } else { d.sqrt() };
            d + (2.0 * s - 1.0) * (g - d)
        }),
        M::Difference => each(|s, d| (s - d).abs()),
        M::Exclusion => each(|s, d| s + d - 2.0 * s * d),
        M::Multiply => each(|s, d| s * d),
        M::Hue => both(s, d, |s, d| with_luma(with_range(s, range(d)), luma(d))),
        M::Saturation => both(s, d, |s, d| with_luma(with_range(d, range(s)), luma(d))),
        M::Color => both(s, d, |s, d| with_luma(s, luma(d))),
        M::Luminosity => both(s, d, |s, d| with_luma(d, luma(s))),
    }
}

/// `f` of the two straight colors where both are, and each alone elsewhere.
fn both(s: [f32; 4], d: [f32; 4], f: impl Fn([f32; 3], [f32; 3]) -> [f32; 3]) -> [f32; 4] {
    let straight = |c: [f32; 4]| [0, 1, 2].map(|k| if c[3] > 0.0 { (c[k] / c[3]).min(1.0) } else { 0.0 });
    let [r, g, b] = f(straight(s), straight(d));
    let mixed = [r, g, b, 1.0];
    std::array::from_fn(|c| s[c] * (1.0 - d[3]) + d[c] * (1.0 - s[3]) + s[3] * d[3] * mixed[c])
}

fn hard_light(s: f32, d: f32) -> f32 {
    if s <= 0.5 {
        2.0 * s * d
    } else {
        1.0 - 2.0 * (1.0 - s) * (1.0 - d)
    }
}

fn luma(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn ends(c: [f32; 3]) -> (f32, f32) {
    (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]))
}

fn range(c: [f32; 3]) -> f32 {
    let (low, high) = ends(c);
    high - low
}

fn with_range(c: [f32; 3], to: f32) -> [f32; 3] {
    let ((low, _), have) = (ends(c), range(c));
    c.map(|v| if have > 0.0 { (v - low) * to / have } else { 0.0 })
}

/// `c` made as light as `to`, pulled toward gray where a part would leave 0 to 1.
fn with_luma(c: [f32; 3], to: f32) -> [f32; 3] {
    let from = luma(c);
    let c = c.map(|v| v + to - from);
    let (low, high) = ends(c);
    c.map(|v| {
        if low < 0.0 {
            to + (v - to) * to / (to - low)
        } else if high > 1.0 {
            to + (v - to) * (1.0 - to) / (high - to)
        } else {
            v
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use CompositeMode as M;

    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const HALF_BLUE: [f32; 4] = [0.0, 0.0, 0.5, 0.5];

    fn check(mode: CompositeMode, s: [f32; 4], d: [f32; 4], want: [f32; 4]) {
        let got = blend(mode, s, d);
        assert!(
            got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-3),
            "{mode:?}: {got:?}, not {want:?}"
        );
    }

    #[test]
    fn modes_that_keep_some_of_each() {
        check(M::SourceIn, RED, HALF_BLUE, [0.5, 0.0, 0.0, 0.5]);
        check(M::SourceOut, RED, HALF_BLUE, [0.5, 0.0, 0.0, 0.5]);
        check(M::DestinationIn, HALF_BLUE, RED, [0.5, 0.0, 0.0, 0.5]);
        check(M::SourceAtop, HALF_BLUE, RED, [0.5, 0.0, 0.5, 1.0]);
        check(M::DestinationOver, RED, HALF_BLUE, [0.5, 0.0, 0.5, 1.0]);
        check(M::Xor, RED, RED, [0.0; 4]);
        check(M::Plus, HALF_BLUE, HALF_BLUE, [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn modes_that_make_a_color() {
        let gray = [0.5, 0.5, 0.5, 1.0];
        check(M::Multiply, gray, RED, [0.5, 0.0, 0.0, 1.0]);
        check(M::Screen, gray, RED, [1.0, 0.5, 0.5, 1.0]);
        check(M::Difference, RED, RED, [0.0, 0.0, 0.0, 1.0]);
        // Only where both are: half of a clear pixel stays the source's own color.
        check(M::Multiply, RED, HALF_BLUE, [0.5, 0.0, 0.0, 1.0]);
        // A gray has no hue or saturation to give; its lightness is red's.
        check(M::Luminosity, RED, gray, [0.3, 0.3, 0.3, 1.0]);
        check(M::Saturation, gray, RED, [0.3, 0.3, 0.3, 1.0]);
        check(M::Color, RED, [0.3, 0.3, 0.3, 1.0], RED);
        for mode in [
            M::ColorDodge,
            M::ColorBurn,
            M::SoftLight,
            M::HardLight,
            M::Overlay,
            M::Hue,
        ] {
            for s in [[0.0; 4], [0.0, 0.0, 0.0, 1.0], [1.0; 4], RED, HALF_BLUE] {
                for d in [[0.0; 4], [0.0, 0.0, 0.0, 1.0], [1.0; 4], RED, HALF_BLUE] {
                    let c = blend(mode, s, d);
                    assert!(
                        c.iter().all(|v| (-1e-4..=1.0001).contains(v)),
                        "{mode:?} {s:?} {d:?}: {c:?}"
                    );
                }
            }
        }
    }
}
