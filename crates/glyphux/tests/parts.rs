#![cfg(feature = "font")]
//! Glyphs made of other glyphs.

#[path = "support/sfnt.rs"]
mod sfnt;

use glyphux::io::font::{Font, FontScaling};
use sfnt::{sfnt, words};

/// A font whose glyph 0 is a square, and each after it `copies` of the one before, a unit further right each.
fn nested(glyphs: u16, copies: i32) -> Vec<u8> {
    let mut head = vec![0; 54];
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    let mut glyf = words(&[1, 0, 0, 100, 100, 3, 0]);
    glyf.extend([1; 4]);
    glyf.extend(words(&[0, 100, 0, -100, 0, 0, 100, 0]));
    let mut loca = vec![0, glyf.len() as i32 / 2];
    for glyph in 1..i32::from(glyphs) {
        glyf.extend(words(&[-1, 0, 0, 100, 100]));
        for i in 0..copies {
            // Offsets in words, which are distances, and whether more parts follow.
            let more = if i + 1 < copies { 0x20 } else { 0 };
            glyf.extend(words(&[3 | more, glyph - 1, i, 0]));
        }
        loca.push(glyf.len() as i32 / 2);
    }
    let mut maxp = vec![0, 0, 0x50, 0];
    maxp.extend(glyphs.to_be_bytes());
    sfnt(&[
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", vec![0; 36]),
        (b"loca", words(&loca)),
        (b"maxp", maxp),
    ])
}

fn contours(data: &[u8], glyph: u16) -> usize {
    let font = Font::from_bytes(data, 0, FontScaling::None).unwrap();
    font.glyph_by_index(glyph).unwrap().shape.contours.len()
}

#[test]
fn glyphs_made_of_others_have_all_their_parts() {
    let data = nested(12, 2);
    for (glyph, parts) in [(0, 1), (1, 2), (3, 8), (10, 1024)] {
        assert_eq!(contours(&data, glyph), parts, "glyph {glyph}");
    }
    assert_eq!(contours(&nested(3, 40), 2), 1600);
}

#[test]
fn glyphs_with_more_parts_than_a_font_can_have_are_empty() {
    // 2 to the 29th squares, which nobody could wait for, and a hundred to the third.
    assert_eq!(contours(&nested(30, 2), 29), 0);
    assert_eq!(contours(&nested(4, 100), 3), 0);
}
