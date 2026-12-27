#![cfg(feature = "font")]
//! Glyphs made of other glyphs, and of steps that call others.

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

/// A list of things in a CFF font, whose count is 4 bytes in the second format.
fn list(items: &[Vec<u8>], second: bool) -> Vec<u8> {
    let mut out = if second { vec![0; 2] } else { vec![] };
    out.extend(words(&[items.len() as i32]));
    if items.is_empty() {
        return out;
    }
    out.push(4);
    let mut offset = 1u32;
    out.extend(offset.to_be_bytes());
    for item in items {
        offset += item.len() as u32;
        out.extend(offset.to_be_bytes());
    }
    out.extend(items.concat());
    out
}

/// A CFF font of the first or second format with these glyphs, and steps they can call.
fn cff(second: bool, glyphs: &[Vec<u8>], calls: &[Vec<u8>]) -> Vec<u8> {
    let setting = |at: usize, name: u8| [&[29][..], &(at as u32).to_be_bytes(), &[name]].concat();
    let (tag, table) = if second {
        let calls = list(calls, true);
        // One list of regions, which is empty, 26 bytes long with its length.
        let store = 5 + 12 + calls.len();
        let mut out = vec![2, 0, 5, 0, 12];
        out.extend([setting(store + 26, 17), setting(store, 24), calls].concat());
        out.extend(words(&[24, 1, 0, 12, 1, 0, 16, 0, 0, 0, 0, 0, 0]));
        (b"CFF2", out)
    } else {
        let calls = list(calls, false);
        // The header, no name, the settings and no strings are before the calls.
        let at = 4 + 2 + (2 + 1 + 8 + 6) + 2 + calls.len();
        let settings = list(&[setting(at, 17)], false);
        (
            b"CFF ",
            [vec![1, 0, 4, 4], vec![0; 2], settings, vec![0; 2], calls].concat(),
        )
    };
    let mut head = vec![0; 54];
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    sfnt(&[
        (tag, [table, list(glyphs, second)].concat()),
        (b"head", head),
        (b"hhea", vec![0; 36]),
        (b"maxp", [vec![0, 0, 0x50, 0], words(&[glyphs.len() as i32])].concat()),
    ])
}

/// A square, 100 wide.
const SQUARE: [u8; 9] = [139, 139, 21, 239, 6, 239, 7, 39, 6];

/// A font whose glyph calls steps that call the next `copies` times, `deep` times over, with a square in the last.
fn calling(second: bool, deep: u8, copies: usize) -> Vec<u8> {
    // The first format's steps say where they end.
    let end = |steps: Vec<u8>, step: u8| if second { steps } else { [steps, vec![step]].concat() };
    // A call's number is 107 less than where it is in the list, and as a byte 139 more than it is.
    let call = |i: u8| vec![32 + i, 29];
    let mut calls: Vec<_> = (1..deep).map(|i| end(call(i).repeat(copies), 11)).collect();
    calls.push(end(SQUARE.to_vec(), 11));
    cff(second, &[end(call(0), 14)], &calls)
}

#[test]
fn steps_that_call_others_draw_all_of_them() {
    for second in [false, true] {
        assert_eq!(contours(&cff(second, &[SQUARE.to_vec()], &[]), 0), 1);
        for (deep, copies, squares) in [(1, 1, 1), (3, 2, 4), (4, 20, 8000)] {
            assert_eq!(contours(&calling(second, deep, copies), 0), squares, "second: {second}");
        }
    }
}

#[test]
fn glyphs_of_too_many_steps_are_empty() {
    for second in [false, true] {
        // 200 to the 8th squares, which nobody could wait for.
        assert_eq!(contours(&calling(second, 9, 200), 0), 0, "second: {second}");
    }
}

#[test]
fn accented_letters_are_two_others() {
    // In the standard encoding, 32 and 33 are glyphs 1 and 2.
    let accented = |base: u8, accent: u8| vec![139, 139, 139 + base, 139 + accent, 14];
    let square = [&SQUARE[..], &[14]].concat();
    let data = cff(false, &[accented(32, 33), square.clone(), square], &[]);
    assert_eq!(contours(&data, 0), 2);
    // Each of two others, ten deep.
    let mut glyphs: Vec<_> = (0..10).map(|i| accented(32 + i, 32 + i)).collect();
    glyphs.push([&SQUARE[..], &[14]].concat());
    assert_eq!(contours(&cff(false, &glyphs, &[]), 0), 1024);
}

#[test]
fn blending_no_numbers_draws_nothing() {
    assert_eq!(contours(&cff(true, &[vec![16]], &[]), 0), 0);
}
