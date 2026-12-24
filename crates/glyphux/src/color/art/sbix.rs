//! Pictures in Apple's `sbix` table that the font parser does not read: those in Apple's own `emjc`
//! format, and those that are another's mirrored.

use super::ColorPicture;
use crate::io::font::ttf_parser::{Face, Tag};
use crate::io::png::encode_png;
use crate::io::{decode_png, emjc};

/// The glyph's largest picture; `None` if it has none, or a damaged one.
pub fn picture(face: &Face<'_>, id: u16) -> Option<ColorPicture> {
    let table = face.raw_face().table(Tag::from_bytes(b"sbix"))?;
    let strikes = number(table, 4)? as usize;
    let mut best = None;
    for i in 0..strikes {
        let strike = table.get(number(table, 8 + 4 * i)? as usize..)?;
        let ppem = short(strike, 0)?;
        if best.as_ref().is_none_or(|(p, _)| ppem > *p) {
            best = find(strike, id, face.number_of_glyphs()).map(|g| (ppem, g)).or(best);
        }
    }
    let (ppem, found) = best?;
    let data = &found.glyph[8..];
    let png = match found.kind {
        Kind::Png if !found.flipped => data.to_vec(),
        kind => {
            let decode = if kind == Kind::Png { decode_png } else { emjc::decode };
            let (width, height, mut rgba) = decode(data)?;
            if found.flipped {
                for row in rgba.chunks_exact_mut(4 * width as usize) {
                    for x in 0..width as usize / 2 {
                        let (left, right) = row.split_at_mut(4 * (width as usize - 1 - x));
                        left[4 * x..][..4].swap_with_slice(&mut right[..4]);
                    }
                }
            }
            encode_png(width, height, 4, &rgba)
        }
    };
    let ppem = f64::from(ppem);
    Some(ColorPicture {
        png,
        ppem,
        origin: found.origin.map(|v| f64::from(v as i16) / ppem),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Png,
    Emjc,
}

struct Found<'a> {
    glyph: &'a [u8],
    kind: Kind,
    /// Mirrored left to right: an emoji that faces the other way.
    flipped: bool,
    /// The place the glyph gives itself, whoever's picture it shows.
    origin: [u16; 2],
}

/// A glyph's picture in a strike, its own or that of the glyph it stands for.
fn find(strike: &[u8], mut id: u16, glyphs: u16) -> Option<Found<'_>> {
    let mut flipped = false;
    let mut origin = None;
    for _ in 0..8 {
        if id >= glyphs {
            return None;
        }
        let at = 4 + 4 * usize::from(id);
        let glyph = strike.get(number(strike, at)? as usize..number(strike, at + 4)? as usize)?;
        let own = [short(glyph, 0)?, short(glyph, 2)?];
        let origin = *origin.get_or_insert(own);
        let kind = match glyph.get(4..8)? {
            b"png " => Kind::Png,
            b"emjc" => Kind::Emjc,
            other => {
                match other {
                    b"dupe" => {}
                    b"flip" => flipped = !flipped,
                    _ => return None,
                }
                id = short(glyph, 8)?;
                continue;
            }
        };
        return Some(Found {
            glyph,
            kind,
            flipped,
            origin,
        });
    }
    None
}

fn number(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

fn short(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}
