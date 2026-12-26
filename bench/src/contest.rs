//! What a contender has to do, and the stopwatch.
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::outline::{Grid, Outline, Point};

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Sdf,
    Msdf,
    Mtsdf,
}

impl Mode {
    pub fn channels(self) -> usize {
        match self {
            Mode::Sdf => 1,
            Mode::Msdf => 3,
            Mode::Mtsdf => 4,
        }
    }
}

/// One row of the first contest: the same colored outlines to fields of `f32`.
pub struct FieldTask {
    pub name: &'static str,
    pub mode: Mode,
    /// Texels per em.
    pub px: f64,
    pub correct: bool,
    pub overlap: bool,
}

/// Makes the field of glyph `i`, from the prepared step on.
pub type Generate<'a> = Box<dyn Fn(usize) -> Vec<f32> + Sync + 'a>;

/// A library that takes an outline with its edges already colored.
pub trait FieldLib {
    fn name(&self) -> &'static str;
    fn supports(&self, task: &FieldTask) -> bool;
    /// Whether row 0 of the fields is the top.
    fn top_down(&self) -> bool {
        false
    }
    /// Converts the outlines to the library's own types (not timed).
    fn load<'a>(&self, outlines: &[Outline], grids: &'a [Grid], task: &FieldTask) -> Generate<'a>;
}

/// An 8-bit MSDF and where it lies.
pub struct Field {
    pub w: usize,
    pub h: usize,
    /// 3 bytes per texel.
    pub data: Vec<u8>,
    pub top_down: bool,
    pub origin: Point,
    /// Texels per em, on each axis.
    pub scale: Point,
}

impl Field {
    pub fn new(grid: &Grid, data: Vec<u8>, top_down: bool) -> Self {
        assert_eq!(data.len(), grid.w * grid.h * 3);
        Field {
            w: grid.w,
            h: grid.h,
            data,
            top_down,
            origin: grid.origin,
            scale: [grid.scale; 2],
        }
    }
}

/// Makes the MSDF of a character at a size in texels per em, from the font up.
pub type Worker<'a> = Box<dyn FnMut(char, f64) -> Option<Field> + 'a>;

/// A font a library has already opened. Every thread asks for its own worker.
pub trait OpenFont: Sync {
    fn worker(&self) -> Worker<'_>;
}

/// Seconds for one pass over all glyphs.
#[derive(Clone, Copy)]
pub struct Timing {
    pub best: f64,
    pub median: f64,
}

/// Lets the runners take turns, each round starting with another one, until the budget is spent.
pub fn race(names: &[&str], runners: &mut [Box<dyn FnMut() + '_>], budget: Duration) -> Vec<Timing> {
    let n = runners.len();
    for (name, r) in names.iter().zip(runners.iter_mut()) {
        eprint!("  {name}");
        let t = Instant::now();
        r();
        eprint!(" {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    }
    eprintln!();
    let mut times = vec![Vec::new(); n];
    let start = Instant::now();
    let mut round = 0;
    while round < 5 || start.elapsed() < budget {
        for i in 0..n {
            let i = (i + round) % n;
            let t = Instant::now();
            runners[i]();
            times[i].push(t.elapsed().as_secs_f64());
        }
        round += 1;
    }
    times
        .into_iter()
        .map(|mut t| {
            t.sort_by(f64::total_cmp);
            Timing {
                best: t[0],
                median: t[t.len() / 2],
            }
        })
        .collect()
}

/// One pass over the characters of a font, with the glyphs dealt out to `threads` threads.
pub fn font_pass(font: &dyn OpenFont, chars: &[char], px: f64, threads: usize) {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut make = font.worker();
        while let Some(&c) = chars.get(next.fetch_add(1, Ordering::Relaxed)) {
            black_box(make(c, px));
        }
    };
    if threads == 1 {
        work();
    } else {
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(work);
            }
        });
    }
}
