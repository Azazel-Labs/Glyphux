//! Pictures in Apple's `sbix` table that the font parser does not read: its own `emjc` format.

use super::ColorPicture;
use crate::io::emjc;
use crate::io::font::ttf_parser::{Face, Tag};
use crate::io::png::encode_png;

/// The glyph's largest `emjc` picture; `None` if it has none, or a damaged one.
pub fn picture(face: &Face<'_>, id: u16) -> Option<ColorPicture> {
    let table = face.raw_face().table(Tag::from_bytes(b"sbix"))?;
    let strikes = number(table, 4)? as usize;
    let mut best = None;
    for i in 0..strikes {
        let strike = table.get(number(table, 8 + 4 * i)? as usize..)?;
        let ppem = short(strike, 0)?;
        if best.is_none_or(|(p, _)| ppem > p) {
            best = find(strike, id, face.number_of_glyphs()).map(|g| (ppem, g)).or(best);
        }
    }
    let (ppem, glyph) = best?;
    let (width, height, rgba) = emjc::decode(&glyph[8..])?;
    let ppem = f64::from(ppem);
    Some(ColorPicture {
        png: encode_png(width, height, 4, &rgba),
        ppem,
        origin: [short(glyph, 0)?, short(glyph, 2)?].map(|v| f64::from(v as i16) / ppem),
    })
}

/// A glyph's data in a strike, if it is an `emjc` picture or stands for a glyph with one.
fn find(strike: &[u8], mut id: u16, glyphs: u16) -> Option<&[u8]> {
    for _ in 0..8 {
        if id >= glyphs {
            return None;
        }
        let at = 4 + 4 * usize::from(id);
        let glyph = strike.get(number(strike, at)? as usize..number(strike, at + 4)? as usize)?;
        match glyph.get(4..8)? {
            b"emjc" => return Some(glyph),
            b"dupe" => id = short(glyph, 8)?,
            _ => return None,
        }
    }
    None
}

fn number(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

fn short(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}
