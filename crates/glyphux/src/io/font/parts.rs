//! How much a TrueType glyph made of other glyphs comes to: the parser draws each part, and theirs in turn, however many
//! times a font names them.

use ttf_parser::{Face, Tag};

/// The most points a glyph's parts may have together: as many as a font can say its glyphs have (`maxp`).
const MOST: u32 = 0xffff;
/// What a part counts as besides its points, so that parts without any end too.
const PART: u32 = 16;
/// How deep the parser follows parts.
const DEEPEST: u8 = 32;

/// What glyph `id`'s parts come to: `None` when it's so much that no font means it.
pub(super) fn work(face: &Face<'_>, id: u16) -> Option<u32> {
    let table = |tag| face.raw_face().table(Tag::from_bytes(tag));
    let (Some(glyf), Some(loca), Some(head)) = (table(b"glyf"), table(b"loca"), table(b"head")) else {
        return Some(0);
    };
    let parts = Parts {
        glyf,
        loca,
        long: u16_at(head, 50) == Some(1),
    };
    let mut left = MOST;
    parts.count(id, 0, &mut left)?;
    Some(MOST - left)
}

struct Parts<'a> {
    glyf: &'a [u8],
    loca: &'a [u8],
    /// Whether `loca` has 4 bytes a glyph.
    long: bool,
}

impl Parts<'_> {
    /// Takes what glyph `id` comes to from `left`: `None` when that isn't enough.
    fn count(&self, id: u16, depth: u8, left: &mut u32) -> Option<()> {
        let Some((contours, data)) = self.glyph(id).filter(|_| depth < DEEPEST) else {
            return Some(());
        };
        if contours >= 0 {
            // The number of its last point, which is after its contours' other ends.
            let last = usize::from(contours.unsigned_abs()).checked_sub(1);
            let points = last.and_then(|n| u16_at(data, 2 * n)).map_or(0, |p| u32::from(p) + 1);
            // The first glyph has the points it has.
            if depth > 0 {
                *left = left.checked_sub(points)?;
            }
            return Some(());
        }
        let mut at = 0;
        while let (Some(flags), Some(part)) = (u16_at(data, at), u16_at(data, at + 2)) {
            *left = left.checked_sub(PART)?;
            self.count(part, depth + 1, left)?;
            // As the parser reads them: where a part goes by points and not by distances, it takes them for none.
            let offsets = match flags {
                f if f & 2 == 0 => 0,
                f if f & 1 != 0 => 4,
                _ => 2,
            };
            let scales = match flags {
                f if f & 0x80 != 0 => 8,
                f if f & 0x40 != 0 => 4,
                f if f & 0x08 != 0 => 2,
                _ => 0,
            };
            at += 4 + offsets + scales;
            if flags & 0x20 == 0 {
                break;
            }
        }
        Some(())
    }

    /// How many contours glyph `id` has, negative when it's made of others, and what follows its bounds.
    fn glyph(&self, id: u16) -> Option<(i16, &[u8])> {
        let offset = |i: usize| {
            if self.long {
                let (high, low) = (u16_at(self.loca, 4 * i)?, u16_at(self.loca, 4 * i + 2)?);
                return Some(usize::from(high) << 16 | usize::from(low));
            }
            Some(2 * usize::from(u16_at(self.loca, 2 * i)?))
        };
        let data = self.glyf.get(offset(usize::from(id))?..offset(usize::from(id) + 1)?)?;
        Some((u16_at(data, 0)? as i16, data.get(10..)?))
    }
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}
