//! A color font's palettes: the sets of colors its glyphs can be drawn in (`CPAL`), and ones made by an app.

use crate::io::font::{Font, ttf_parser};

/// The colors a font's glyphs are drawn in, each by its number: one of a font's own sets
/// ([`Font::palette`]), or any other ([`FontPalette::new`]), as CSS's `@font-palette-values`
/// makes them. [`Font::color_art_in`] draws with it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontPalette {
    /// A `CPAL` table with this palette alone, which is how the font parser takes one.
    table: Vec<u8>,
}

/// The backgrounds a font says a palette of its own is for: either, both or neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PaletteUse {
    /// Close to white.
    pub light: bool,
    /// Close to black.
    pub dark: bool,
}

/// Where the colors start in [`FontPalette`]'s table.
const COLORS: usize = 14;

impl FontPalette {
    /// The palette of `colors`: sRGB RGBA8 with straight alpha. Past 65535 they're left out.
    pub fn new(colors: &[[u8; 4]]) -> Self {
        let colors = &colors[..colors.len().min(usize::from(u16::MAX))];
        let count = (colors.len() as u16).to_be_bytes();
        let mut table = Vec::with_capacity(COLORS + 4 * colors.len());
        // Version 0; colors in a palette; one palette; colors in all; where they are; the palette's first.
        for part in [[0, 0], count, [0, 1], count, [0, 0], [0, COLORS as u8], [0, 0]] {
            table.extend(part);
        }
        table.extend(colors.iter().flat_map(|&[r, g, b, a]| [b, g, r, a]));
        Self { table }
    }

    /// Its colors: sRGB RGBA8 with straight alpha.
    pub fn colors(&self) -> impl ExactSizeIterator<Item = [u8; 4]> + '_ {
        self.table[COLORS..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| [c[2], c[1], c[0], c[3]])
    }

    pub(super) fn table(&self) -> &[u8] {
        &self.table
    }
}

impl Font<'_> {
    /// How many palettes the font has: none for one without colors by number.
    pub fn palette_count(&self) -> u16 {
        self.cpal().and_then(|t| short(t, 4)).unwrap_or(0)
    }

    /// The font's palette `index`, `None` if it has no such one.
    pub fn palette(&self, index: u16) -> Option<FontPalette> {
        let table = self.cpal()?;
        if index >= self.palette_count() {
            return None;
        }
        let entries = usize::from(short(table, 2)?);
        let records = long(table, 8)?;
        let first = usize::from(short(table, 12 + 2 * usize::from(index))?);
        let colors = table.get(records.checked_add(4 * first)?..)?.get(..4 * entries)?;
        let colors: Vec<_> = colors
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| [c[2], c[1], c[0], c[3]])
            .collect();
        Some(FontPalette::new(&colors))
    }

    /// The backgrounds the font says its palette `index` is for. Most fonts don't.
    pub fn palette_use(&self, index: u16) -> PaletteUse {
        let flags = || {
            let table = self.cpal()?;
            if short(table, 0)? == 0 || index >= self.palette_count() {
                return None;
            }
            // Version 1 adds this after the palettes' firsts.
            let types = long(table, 12 + 2 * usize::from(self.palette_count()))?;
            if types == 0 {
                return None;
            }
            long(table, types.checked_add(4 * usize::from(index))?)
        };
        let flags = flags().unwrap_or(0);
        PaletteUse {
            light: flags & 1 != 0,
            dark: flags & 2 != 0,
        }
    }

    fn cpal(&self) -> Option<&[u8]> {
        self.face().raw_face().table(ttf_parser::Tag::from_bytes(b"CPAL"))
    }
}

fn short(table: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*table.get(at..)?.first_chunk()?))
}

fn long(table: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(*table.get(at..)?.first_chunk()?) as usize)
}
