//! What the glyph atlas' texel formats cost: the time to fill an atlas on the CPU (from the font
//! to texels ready for upload) and the memory its glyphs take, for the default RGBA8 MTSDF
//! atlas and for one channel R8 atlases of plain distances.
//!
//! Prints Markdown tables. Times are the best of many rounds, in which the atlases take turns.
//! Run it on one core (`taskset -c 0`) to compare the work, and on all to see it on the
//! atlas' own worker threads.
//!
//! cargo run --release --manifest-path bench/Cargo.toml --example atlas_formats [ROUNDS]
use std::hint::black_box;
use std::time::{Duration, Instant};

use glyphux_gpu::glyphux::io::font::{Font, FontScaling};
use glyphux_gpu::{AtlasConfig, Generator, GlyphAtlas, GlyphKey};

/// Fills an empty atlas with `chars` displayed at `px` with effects reaching `reach` pixels.
/// With detail probes, until they have all reported and every glyph is at its final level.
/// Returns the time and the bytes of the glyphs' rectangles.
fn fill(config: &AtlasConfig, font: &Font<'_>, chars: &[char], px: f64, reach: f64) -> (Duration, u64) {
    let mut atlas = GlyphAtlas::new(config.clone()).expect("a valid configuration");
    let start = Instant::now();
    loop {
        atlas.begin_frame();
        for (i, &c) in chars.iter().enumerate() {
            let key = GlyphKey {
                font: 0,
                glyph: i as u32,
            };
            let placed = atlas.get_with_reach(key, px, reach, || font.glyph(c).ok().map(|g| g.shape));
            assert!(placed.is_some(), "the atlas is large enough");
        }
        let fields = black_box(atlas.take_fields());
        if fields.is_empty() && atlas.probes_pending() == 0 && atlas.take_upgrades().is_empty() {
            break;
        }
        if fields.is_empty() {
            std::thread::sleep(Duration::from_micros(100));
        }
    }
    let time = start.elapsed();
    let bytes = atlas.stats().generated_texels * u64::from(config.format.texel_size());
    (time, bytes)
}

fn main() {
    let rounds = std::env::args()
        .nth(1)
        .map_or(30, |n| n.parse::<usize>().expect("rounds"));
    let base = AtlasConfig {
        size: 2048,
        layers: 64,
        generator: Generator::Cpu,
        detail_probe: false,
        ..AtlasConfig::default()
    };
    let one_channel = AtlasConfig {
        size: base.size,
        layers: base.layers,
        generator: base.generator,
        detail_probe: false,
        ..AtlasConfig::single_channel()
    };
    let atlases = [
        ("RGBA8 MTSDF, the default", base.clone()),
        (
            "RGBA8 MTSDF, the default with its detail probes",
            AtlasConfig {
                detail_probe: true,
                ..base.clone()
            },
        ),
        ("R8 SDF, as many texels", one_channel.clone()),
        (
            "R8 SDF, as many texels, with detail probes",
            AtlasConfig {
                detail_probe: true,
                ..one_channel.clone()
            },
        ),
        (
            "R8 SDF, twice the texels per em",
            AtlasConfig {
                min_level: 64,
                max_level: 256,
                magnification: 1.0,
                ..one_channel
            },
        ),
    ];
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
        println!("### {file}, {} glyphs\n", chars.len());
        println!("| shown at | atlas | µs per glyph | time | bytes per glyph | memory |");
        println!("|---|---|---:|---:|---:|---:|");
        for (px, reach, shown) in [
            (64.0, 0.0, "up to 64 px"),
            (128.0, 0.0, "128 px"),
            (64.0, 8.0, "64 px with an 8 px glow"),
        ] {
            let mut best = [(Duration::MAX, 0u64); 5];
            for _ in 0..rounds {
                for (b, (_, config)) in best.iter_mut().zip(&atlases) {
                    let (time, bytes) = fill(config, &font, &chars, px, reach);
                    *b = (b.0.min(time), bytes);
                }
            }
            let n = chars.len() as f64;
            for ((time, bytes), (name, _)) in best.iter().zip(&atlases) {
                println!(
                    "| {shown} | {name} | {:.1} | {:.2}x | {:.0} | {:.2}x |",
                    time.as_secs_f64() * 1e6 / n,
                    time.as_secs_f64() / best[0].0.as_secs_f64(),
                    *bytes as f64 / n,
                    *bytes as f64 / best[0].1 as f64,
                );
            }
        }
        println!();
    }
}
