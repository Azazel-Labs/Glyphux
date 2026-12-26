//! Where Glyphux's time goes in the font contest: microseconds per glyph for each step, on one
//! thread (the best of many passes).
//!
//! cargo run --release --manifest-path bench/Cargo.toml --example stages [PASSES]
use std::hint::black_box;
use std::time::Instant;

use glyphux::io::font::{Font, FontScaling};
use glyphux::*;

const STEPS: [&str; 9] = [
    "outline",
    "normalize",
    "merge",
    "coloring",
    "prepare",
    "distances",
    "signs",
    "correction",
    "to 8 bits",
];

fn main() {
    let passes = std::env::args().nth(1).map_or(40, |n| n.parse::<usize>().expect("passes"));
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/web-demo/assets/");
    for (file, chars) in [
        ("Inter-Regular.otf", '!'..='~'),
        ("InterVariable-Latin.ttf", '!'..='~'),
        ("NotoSansJP-Subset.ttf", '\u{4e00}'..='\u{9fff}'),
    ] {
        let data = std::fs::read(format!("{dir}{file}")).unwrap();
        let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
        let chars: Vec<char> = chars
            .filter(|&c| font.glyph(c).is_ok_and(|g| !g.shape.contours.is_empty()))
            .collect();
        for px in [32.0, 64.0] {
            let mut best = [f64::MAX; STEPS.len()];
            for _ in 0..passes {
                let mut sum = [0.0; STEPS.len()];
                for &c in &chars {
                    let mut step = 0;
                    let mut last = Instant::now();
                    let mut lap = || {
                        let now = Instant::now();
                        sum[step] += (now - last).as_secs_f64();
                        step += 1;
                        last = now;
                    };
                    let mut shape = font.glyph(c).unwrap().shape;
                    lap();
                    shape.normalize();
                    lap();
                    let overlaps = shape.merge_overlaps(FillRule::NonZero);
                    if overlaps == Overlaps::Merged {
                        shape.normalize();
                    }
                    lap();
                    edge_coloring(&mut shape, ColoringStrategy::InkTrap, DEFAULT_ANGLE_THRESHOLD, 0);
                    lap();
                    let b = shape.bounds();
                    let prepared = PreparedShape::new(&shape);
                    lap();
                    let pad = 4.0 / px;
                    let size = |lo: f64, hi: f64| ((hi - lo + 2.0 * pad) * px).ceil() as u32;
                    let mut out = Bitmap::<3>::new(size(b.left, b.right), size(b.bottom, b.top));
                    let transform = Transform::new(
                        Projection::uniform(px, Vec2::new(pad - b.left, pad - b.bottom)),
                        Range::symmetric(4.0 / px),
                    );
                    let config = GeneratorConfig::default()
                        .with_threads(1)
                        .with_overlap_support(overlaps.remain())
                        .with_error_correction(ErrorCorrectionConfig::DISABLED);
                    generate_msdf_prepared(&mut out, &prepared, &transform, &config);
                    lap();
                    let changed = distance_sign_correction(&mut out, &shape, &transform, FillRule::NonZero);
                    lap();
                    let mut correction = ErrorCorrectionConfig::default();
                    if changed > 0 {
                        correction.distance_check = DistanceCheckMode::DoNotCheck;
                    }
                    msdf_error_correction(&mut out, &shape, &transform, &config.with_error_correction(correction));
                    lap();
                    black_box(out.to_u8());
                    lap();
                }
                for (b, s) in best.iter_mut().zip(sum) {
                    *b = b.min(s * 1e6 / chars.len() as f64);
                }
            }
            let total: f64 = best.iter().sum();
            println!("{file}, {px} px: {total:.1} us per glyph");
            for (name, t) in STEPS.iter().zip(best) {
                println!("  {name:<11} {t:>7.2}  {:>3.0}%", t * 100.0 / total);
            }
        }
    }
}
