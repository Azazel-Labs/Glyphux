//! Glyphux against the other MSDF generators for Rust, and against msdfgen itself.
//!
//! usage: glyphux-bench [--budget SECONDS] [--fonts DIR] [--markdown FILE] [--json FILE]
//!
//! Two contests, on three fonts:
//! 1. Fields: everybody gets the same outlines with the same edge colors and makes the same
//!    `f32` fields. Measures the generators alone; the fields are compared with msdfgen's.
//! 2. Fonts: everybody makes 8-bit MSDFs from the font up, with its own steps and defaults.
//!    A referee that belongs to no library counts what a text shader would draw wrong.
//!
//! In both, all fields have 4 texels of padding and a range of 4 texels, on the same grid
//! (klyff_msdf's range is always 1 em, and it stretches glyphs to whole texels).
//!
//! Left out, because their time would say nothing: oxitext-sdf 0.2.3, which gets the sign wrong
//! around corners and on TrueType outlines, and glyphcull-atlas 0.1.0, whose range is always 1
//! texel. The crates msdfgen and msdf wrap an older msdfgen, which is here in person.
use std::fmt::Write as _;
use std::hint::black_box;
use std::path::Path;
use std::time::Duration;

use contest::{FieldLib, FieldTask, Mode, OpenFont, Timing, font_pass, race};
use outline::{Grid, Outline, RANGE_PX};
use referee::{Truth, Verdict};

mod contest;
#[cfg(has_msdfgen)]
mod cpp;
mod others;
mod outline;
mod referee;

/// `merge_overlaps` for the adapter: merges and orients a shape's contours, and returns whether
/// its field needs overlap support.
macro_rules! merge_overlaps {
    () => {
        fn merge_overlaps(shape: &mut Shape) -> bool {
            let overlaps = shape.merge_overlaps(FillRule::NonZero);
            if overlaps == lib::Overlaps::Merged {
                shape.normalize();
            }
            if overlaps.remain() {
                shape.orient_contours(FillRule::NonZero);
            }
            overlaps.remain()
        }
    };
    // Before 0.19.0, Glyphux couldn't tell.
    (older) => {
        fn merge_overlaps(shape: &mut Shape) -> bool {
            if shape.resolve_overlaps(FillRule::NonZero) {
                shape.normalize();
            }
            shape.orient_contours(FillRule::NonZero);
            true
        }
    };
}

mod current {
    use glyphux as lib;
    const NAME: &str = "**Glyphux**";
    include!("adapter.rs");
    merge_overlaps!();
}

#[cfg(feature = "baseline")]
#[allow(dead_code)]
mod base {
    use glyphux_base as lib;
    const NAME: &str = "Glyphux @ base";
    include!("adapter.rs");
    #[cfg(feature = "baseline-merges")]
    merge_overlaps!();
    #[cfg(not(feature = "baseline-merges"))]
    merge_overlaps!(older);
}

const MSDFGEN: &str = "msdfgen 1.13.1 (C++)";

type Open = Box<dyn Fn(&'static [u8]) -> Box<dyn OpenFont>>;

struct FontFile {
    name: &'static str,
    data: &'static [u8],
    chars: Vec<char>,
    outlines: Vec<Outline>,
}

struct Args {
    budget: Duration,
    fonts: String,
    markdown: Option<String>,
    json: Option<String>,
}

fn args() -> Args {
    let mut a = Args {
        budget: Duration::from_secs(2),
        fonts: concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/web-demo/assets").into(),
        markdown: None,
        json: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let value = it.next().unwrap_or_else(|| panic!("{flag} needs a value"));
        match flag.as_str() {
            "--budget" => a.budget = Duration::from_secs_f64(value.parse().expect("seconds")),
            "--fonts" => a.fonts = value,
            "--markdown" => a.markdown = Some(value),
            "--json" => a.json = Some(value),
            _ => panic!("unknown option {flag}"),
        }
    }
    a
}

fn open_font(dir: &str, file: &str, name: &'static str, chars: impl Iterator<Item = char>) -> FontFile {
    let path = Path::new(dir).join(file);
    let data: &'static [u8] = std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .leak();
    let face = ttf_parser::Face::parse(data, 0).unwrap();
    let (chars, outlines) = chars.filter_map(|c| Some((c, Outline::load(&face, c)?))).unzip();
    FontFile {
        name,
        data,
        chars,
        outlines,
    }
}

/// One measurement, for the tables and the JSON.
struct Entry {
    contest: &'static str,
    task: String,
    library: &'static str,
    font: &'static str,
    glyphs: usize,
    timing: Timing,
    /// Contest 1: largest difference from msdfgen, in texels, and the share of values off by more
    /// than one step of 8 bits.
    off: Option<(f64, f64)>,
    /// Contest 2: the referee's sum over the glyphs, deepest error, and glyphs missing.
    verdict: Option<(Verdict, usize)>,
    /// The character with the largest difference or the deepest error.
    worst: Option<char>,
}

impl Entry {
    fn micros(&self) -> f64 {
        self.timing.best * 1e6 / self.glyphs as f64
    }
}

fn field_contest(font: &FontFile, libs: &[&dyn FieldLib], budget: Duration, entries: &mut Vec<Entry>) {
    let task = |name, mode, px, correct, overlap| FieldTask {
        name,
        mode,
        px,
        correct,
        overlap,
    };
    let tasks = [
        task("SDF, 32 px", Mode::Sdf, 32.0, false, false),
        task("MSDF, 32 px, no error correction", Mode::Msdf, 32.0, false, false),
        task("MSDF, 32 px, error correction", Mode::Msdf, 32.0, true, false),
        task("MSDF, 64 px, error correction", Mode::Msdf, 64.0, true, false),
        task("MTSDF, 32 px, error correction", Mode::Mtsdf, 32.0, true, false),
        task(
            "MSDF, 32 px, error correction, overlap support",
            Mode::Msdf,
            32.0,
            true,
            true,
        ),
    ];
    let colored: Vec<Outline> = font.outlines.iter().map(Outline::colored).collect();
    for task in &tasks {
        let grids: Vec<Grid> = font
            .outlines
            .iter()
            .map(|o| {
                let b = current::shape(o).bounds();
                Grid::around([b.left, b.bottom, b.right, b.top], task.px)
            })
            .collect();
        let able: Vec<&&dyn FieldLib> = libs.iter().filter(|l| l.supports(task)).collect();
        let loaded: Vec<_> = able.iter().map(|l| l.load(&colored, &grids, task)).collect();
        let mut runners: Vec<Box<dyn FnMut()>> = loaded
            .iter()
            .map(|make| {
                Box::new(|| {
                    for i in 0..grids.len() {
                        black_box(make(i));
                    }
                }) as Box<dyn FnMut()>
            })
            .collect();
        let names: Vec<&str> = able.iter().map(|l| l.name()).collect();
        let timings = race(&names, &mut runners, budget);
        let reference = able.iter().position(|l| l.name() == MSDFGEN);
        for (k, lib) in able.iter().enumerate() {
            let mut worst_glyph = None;
            let off = reference.filter(|&r| r != k).map(|r| {
                let (mut worst, mut many, mut all) = (0.0f64, 0usize, 0usize);
                for (i, g) in grids.iter().enumerate() {
                    let row = g.w * task.mode.channels();
                    let (ours, theirs) = (loaded[k](i), loaded[r](i));
                    let flip = lib.top_down() != able[r].top_down();
                    for (y, ours) in ours.chunks(row).enumerate() {
                        let y = if flip { g.h - 1 - y } else { y };
                        for (a, b) in ours.iter().zip(&theirs[y * row..]) {
                            let d = f64::from((a.clamp(0.0, 1.0) - b.clamp(0.0, 1.0)).abs());
                            if d * RANGE_PX > worst {
                                worst = d * RANGE_PX;
                                worst_glyph = Some(font.chars[i]);
                            }
                            many += usize::from(d > 1.0 / 255.0);
                            all += 1;
                        }
                    }
                }
                (worst, many as f64 / all as f64)
            });
            entries.push(Entry {
                contest: "fields",
                task: task.name.into(),
                library: lib.name(),
                font: font.name,
                glyphs: grids.len(),
                timing: timings[k],
                off,
                verdict: None,
                worst: worst_glyph,
            });
        }
    }
}

fn font_contest(
    font: &FontFile,
    libs: &[(&'static str, Open)],
    budget: Duration,
    cores: usize,
    entries: &mut Vec<Entry>,
) {
    let fonts: Vec<Box<dyn OpenFont>> = libs.iter().map(|(_, open)| open(font.data)).collect();
    for (px, threads) in [(32.0, 1), (64.0, 1), (32.0, cores)] {
        let mut runners: Vec<Box<dyn FnMut()>> = fonts
            .iter()
            .map(|f| Box::new(|| font_pass(&**f, &font.chars, px, threads)) as Box<dyn FnMut()>)
            .collect();
        let names: Vec<&str> = libs.iter().map(|(name, _)| *name).collect();
        let timings = race(&names, &mut runners, budget);
        let truths: Vec<Truth> = if threads == 1 {
            font.outlines.iter().map(|o| Truth::new(o.polygons(), px)).collect()
        } else {
            Vec::new()
        };
        for (k, (name, _)) in libs.iter().enumerate() {
            let mut worst = None;
            let verdict = (threads == 1).then(|| {
                let mut make = fonts[k].worker();
                let (mut sum, mut missing) = (Verdict::default(), 0);
                for (&c, truth) in font.chars.iter().zip(&truths) {
                    let v = if let Some(field) = make(c, px) {
                        truth.judge(&field)
                    } else {
                        missing += 1;
                        Verdict {
                            area: truth.area(),
                            depth: 0.0,
                        }
                    };
                    sum.area += v.area;
                    if v.depth > sum.depth {
                        sum.depth = v.depth;
                        worst = Some(c);
                    }
                }
                (sum, missing)
            });
            entries.push(Entry {
                contest: "fonts",
                task: if threads == 1 {
                    format!("{px} px, one thread")
                } else {
                    format!("{px} px, all {threads} cores")
                },
                library: name,
                font: font.name,
                glyphs: font.chars.len(),
                timing: timings[k],
                off: None,
                verdict,
                worst,
            });
        }
    }
}

/// A table per task: a row per library, a column per font.
fn tables(entries: &[Entry], contest: &str, fonts: &[FontFile], md: &mut String) {
    let mut tasks: Vec<&str> = Vec::new();
    for e in entries.iter().filter(|e| e.contest == contest) {
        if !tasks.contains(&e.task.as_str()) {
            tasks.push(&e.task);
        }
    }
    for task in tasks {
        let of = |font: &str| {
            let mut v: Vec<&Entry> = entries
                .iter()
                .filter(|e| e.contest == contest && e.task == task && e.font == font)
                .collect();
            v.sort_by(|a, b| a.timing.best.total_cmp(&b.timing.best));
            v
        };
        let ours: Vec<f64> = fonts
            .iter()
            .map(|f| {
                let glyphux = of(f.name).into_iter().find(|e| e.library == "**Glyphux**");
                glyphux.unwrap().micros()
            })
            .collect();
        let _ = write!(md, "\n**{task}**\n\n| Microseconds per glyph |");
        for f in fonts {
            let _ = write!(md, " {} |", f.name);
        }
        let judged = of(fonts[0].name).iter().any(|e| e.verdict.is_some());
        let compared = of(fonts[0].name).iter().any(|e| e.off.is_some());
        if judged {
            for f in fonts {
                let _ = write!(md, " Wrong, {} |", f.name);
            }
        }
        if compared {
            md.push_str(" Off from msdfgen, at most |");
        }
        let columns = fonts.len() * (1 + usize::from(judged)) + usize::from(compared);
        let _ = writeln!(md, "\n|---|{}", "---:|".repeat(columns));
        for first in of(fonts[0].name) {
            let row: Vec<&Entry> = fonts
                .iter()
                .filter_map(|f| of(f.name).into_iter().find(|e| e.library == first.library))
                .collect();
            let _ = write!(md, "| {} |", first.library);
            for (e, ours) in row.iter().zip(&ours) {
                let _ = write!(md, " {:.1} ({:.2}x) |", e.micros(), e.micros() / ours);
            }
            if judged {
                for e in &row {
                    let (v, missing) = e.verdict.unwrap();
                    let _ = write!(md, " {:.2}, {:.2} deep", v.area / e.glyphs as f64, v.depth);
                    if missing > 0 {
                        let _ = write!(md, ", {missing} missing");
                    }
                    md.push_str(" |");
                }
            }
            if compared {
                match row
                    .iter()
                    .filter_map(|e| e.off)
                    .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
                {
                    Some((worst, share)) => {
                        let _ = write!(md, " {worst:.3} texels ({:.2}% of values) |", share * 100.0);
                    }
                    None => md.push_str(" |"),
                }
            }
            md.push('\n');
        }
    }
}

fn json(entries: &[Entry]) -> String {
    let mut s = String::from("[\n");
    for (i, e) in entries.iter().enumerate() {
        let _ = write!(
            s,
            "  {{\"contest\": \"{}\", \"task\": \"{}\", \"library\": \"{}\", \"font\": \"{}\", \"glyphs\": {}, \
             \"best_us\": {:.3}, \"median_us\": {:.3}",
            e.contest,
            e.task,
            e.library.trim_matches('*'),
            e.font,
            e.glyphs,
            e.micros(),
            e.timing.median * 1e6 / e.glyphs as f64,
        );
        if let Some((worst, share)) = e.off {
            let _ = write!(s, ", \"off_texels\": {worst:.6}, \"off_share\": {share:.6}");
        }
        if let Some((v, missing)) = e.verdict {
            let _ = write!(
                s,
                ", \"wrong_area\": {:.4}, \"wrong_depth\": {:.4}, \"missing\": {missing}",
                v.area / e.glyphs as f64,
                v.depth
            );
        }
        if let Some(c) = e.worst {
            let _ = write!(s, ", \"worst_glyph\": \"U+{:04X}\"", c as u32);
        }
        s.push_str(if i + 1 < entries.len() { "},\n" } else { "}\n" });
    }
    s + "]\n"
}

fn main() {
    let args = args();
    let open = |file, name, chars| open_font(&args.fonts, file, name, chars);
    let ascii = || Box::new('!'..='~') as Box<dyn Iterator<Item = char>>;
    let fonts = [
        open("Inter-Regular.otf", "Inter (cubic)", ascii()),
        open("InterVariable-Latin.ttf", "Inter Variable (overlaps)", ascii()),
        open(
            "NotoSansJP-Subset.ttf",
            "Noto Sans JP (kanji)",
            Box::new('\u{4e00}'..='\u{9fff}'),
        ),
    ];

    let field_libs: Vec<&dyn FieldLib> = vec![
        &current::Lib,
        #[cfg(feature = "baseline")]
        &base::Lib,
        &others::Fdsm,
        &others::Bymsdfgen,
        #[cfg(has_msdfgen)]
        &cpp::Msdfgen,
    ];
    let font_libs: Vec<(&'static str, Open)> = vec![
        ("**Glyphux**", Box::new(current::FontJob::open)),
        #[cfg(feature = "baseline")]
        ("Glyphux @ base", Box::new(base::FontJob::open)),
        ("fdsm", Box::new(|d| others::FdsmFont::open(d, false))),
        ("fdsm, error correction", Box::new(|d| others::FdsmFont::open(d, true))),
        ("bymsdfgen", Box::new(others::BymsdfgenFont::open)),
        ("fontdf", Box::new(others::Fontdf::open)),
        ("msdf_font", Box::new(others::MsdfFont::open)),
        ("klyff_msdf", Box::new(others::Klyff::open)),
        #[cfg(has_msdfgen)]
        (MSDFGEN, Box::new(cpp::MsdfgenFont::open)),
    ];

    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let mut entries = Vec::new();
    for font in &fonts {
        eprintln!("{}: {} glyphs", font.name, font.chars.len());
        field_contest(font, &field_libs, args.budget, &mut entries);
        font_contest(font, &font_libs, args.budget, cores, &mut entries);
    }

    let mut md = String::from(
        "Best round of each library, in brackets how many times Glyphux's time that is (above 1: \
         Glyphux is faster).\n\n### 1. The same outlines and edge colors to the same fields\n",
    );
    tables(&entries, "fields", &fonts, &mut md);
    md.push_str(
        "\n### 2. From the font to a finished 8-bit MSDF, everybody's own way\n\n\
         \"Wrong\" is what a text shader draws wrong, compared with the outline itself: the area per \
         glyph in texels, and how deep the worst error reaches from the outline, also in texels.\n",
    );
    tables(&entries, "fonts", &fonts, &mut md);
    println!("{md}");
    if let Some(path) = args.markdown {
        std::fs::write(path, &md).unwrap();
    }
    if let Some(path) = args.json {
        std::fs::write(path, json(&entries)).unwrap();
    }
}
