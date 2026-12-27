//! How many paints a color glyph comes to: the parser goes through each that another names, however many times a font
//! names it.

use crate::io::font::ttf_parser::{Face, Tag};
use std::cmp::Ordering;

/// The most paints a glyph may come to: many times what the busiest emoji do.
const MOST: u32 = 1 << 14;
/// How many paints deep the parser goes.
const DEEPEST: usize = 64;
/// The most that the outlines of a glyph's paints may come to: their edges, and the parts they're made of.
pub(super) const MOST_WORK: usize = 1 << 20;

/// Whether color glyph `id` comes to so many paints that no font means it.
pub(super) fn too_many(face: &Face<'_>, id: u16) -> bool {
    let Some(data) = face.raw_face().table(Tag::from_bytes(b"COLR")) else {
        return false;
    };
    let mut paints = Paints {
        data,
        graphs: Records::default(),
        layers: Records::default(),
        left: MOST,
        around: Vec::new(),
    };
    paints.all(id).is_none()
}

/// Where a list of records is, and how many there are.
#[derive(Clone, Copy, Default)]
struct Records {
    at: usize,
    count: usize,
}

struct Paints<'a> {
    data: &'a [u8],
    /// Glyphs made of paints in paints, and those of plain layers.
    graphs: Records,
    layers: Records,
    left: u32,
    /// Where the paints around the current one are.
    around: Vec<usize>,
}

impl Paints<'_> {
    /// Finds the lists, and counts the paints of color glyph `id`: `None` when there are too many.
    fn all(&mut self, id: u16) -> Option<()> {
        if let (Some(count), Some(at)) = (self.u16(2), self.u32(4)) {
            self.layers = self.records(at, count)?;
        }
        if let Some(list) = self.u32(14).filter(|_| self.u16(0) != Some(0)) {
            if let Some(count) = self.u32(list) {
                self.graphs = self.records(list + 4, count)?;
            }
        }
        self.glyph(id)
    }

    /// Counts the paints of color glyph `id`: `None` when there are too many.
    fn glyph(&mut self, id: u16) -> Option<()> {
        if let Some(record) = self.find(self.graphs, id) {
            let offset = self
                .u32(record + 2)
                .and_then(|offset| self.graphs.at.checked_add(offset));
            // The list starts with how many there are.
            return offset.map_or(Some(()), |at| self.paint(at - 4));
        }
        if let Some(record) = self.find(self.layers, id) {
            self.left = self.left.checked_sub(self.u16(record + 4).unwrap_or(0) as u32)?;
        }
        Some(())
    }

    /// `count` records of 6 bytes at `at`, which start with a glyph. `None` when the glyphs aren't in order, as they have
    /// to be: which record the parser would find isn't known.
    fn records(&self, at: usize, count: usize) -> Option<Records> {
        let mut last = None;
        let there = self.data.len().saturating_sub(at) / 6;
        let records = Records {
            at,
            count: count.min(there),
        };
        for i in 0..records.count {
            let glyph = self.u16(at + 6 * i);
            if last >= glyph {
                return None;
            }
            last = glyph;
        }
        Some(records)
    }

    /// Where glyph `id`'s record is.
    fn find(&self, records: Records, id: u16) -> Option<usize> {
        let (mut low, mut high) = (0, records.count);
        while low < high {
            let middle = usize::midpoint(low, high);
            let at = records.at + 6 * middle;
            match self.u16(at)?.cmp(&usize::from(id)) {
                Ordering::Equal => return Some(at),
                Ordering::Less => low = middle + 1,
                Ordering::Greater => high = middle,
            }
        }
        None
    }

    /// Counts the paint at `at` and those it's made of.
    fn paint(&mut self, at: usize) -> Option<()> {
        let Some(&format) = self.data.get(at) else {
            return Some(());
        };
        if self.around.len() >= DEEPEST || self.around.contains(&at) {
            return Some(());
        }
        self.left = self.left.checked_sub(1)?;
        self.around.push(at);
        match format {
            // Layers, whose paints are in a list.
            1 => {
                let layers = self.data.get(at + 1).map_or(0, |&n| usize::from(n));
                let (first, list) = (self.u32(at + 2).unwrap_or(0), self.u32(18).unwrap_or(0));
                let count = self.u32(list).unwrap_or(0);
                for i in (first..count).take(layers) {
                    let layer = i
                        .checked_mul(4)
                        .and_then(|i| self.u32(list.checked_add(4)?.checked_add(i)?));
                    if let Some(at) = layer.and_then(|offset| list.checked_add(offset)) {
                        self.paint(at)?;
                    }
                }
            }
            // Gradients, whose stops are somewhere else.
            4..=9 => {
                let stops = self.u24(at + 1).and_then(|offset| self.u16(at + offset + 1));
                self.left = self.left.checked_sub(stops.unwrap_or(0) as u32 / 16)?;
            }
            11 => {
                if let Some(glyph) = self.u16(at + 1) {
                    self.glyph(glyph as u16)?;
                }
            }
            // An outline or a transform around one paint, and two that are put together.
            10 | 12..=32 => {
                for offset in [1, 5].into_iter().take(if format == 32 { 2 } else { 1 }) {
                    if let Some(offset) = self.u24(at + offset) {
                        self.paint(at + offset)?;
                    }
                }
            }
            _ => {}
        }
        self.around.pop();
        Some(())
    }

    fn u16(&self, at: usize) -> Option<usize> {
        let b = self.data.get(at..at.checked_add(2)?)?;
        Some(usize::from(u16::from_be_bytes([b[0], b[1]])))
    }

    fn u24(&self, at: usize) -> Option<usize> {
        Some(self.u16(at)? << 8 | usize::from(*self.data.get(at + 2)?))
    }

    fn u32(&self, at: usize) -> Option<usize> {
        Some(self.u16(at)? << 16 | self.u16(at.checked_add(2)?)?)
    }
}
