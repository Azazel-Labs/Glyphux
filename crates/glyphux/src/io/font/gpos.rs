//! Pair kerning from GPOS: the pair adjustment lookups of the `kern` feature, applied to two
//! glyphs in a row as a shaper applies them. In each lookup the first subtable that holds the
//! pair sets its value, even a zero one; the lookups add up. The value is the first glyph's
//! horizontal advance adjustment, plus its variation delta at the face's instance.
//!
//! ttf-parser parses the subtables (extension lookups included) and the class pairs of format 2.
//! Format 1 pair sets are read from the table here ([`PairSet`]): ttf-parser can't list their
//! second glyphs, and 0.25 resolves their device offsets from the wrong place, which loses the
//! variation deltas.

use std::collections::{BTreeMap, HashMap, HashSet};

use ttf_parser::gdef::GlyphClass;
use ttf_parser::gpos::{Device, PairAdjustment, PositioningSubtable, ValueRecord};
use ttf_parser::opentype_layout::{ClassDefinition, Coverage, Lookup};
use ttf_parser::{Face, GlyphId, Tag};

/// The lookups the `kern` feature applies to Latin text, in the order a shaper applies them:
/// the default language system of the `latn` script, else of `DFLT` or `dflt`, with the
/// feature the face's instance swaps in through feature variations. Empty when the font has no
/// such feature, and then the legacy `kern` table applies instead.
pub(super) fn kern_lookups(face: &Face<'_>) -> Vec<u16> {
    let Some(gpos) = face.tables().gpos else {
        return Vec::new();
    };
    let Some(script) = [b"latn", b"DFLT", b"dflt"]
        .into_iter()
        .find_map(|t| gpos.scripts.find(Tag::from_bytes(t)))
    else {
        return Vec::new();
    };
    let Some(language) = script
        .default_language
        .or_else(|| script.languages.find(Tag::from_bytes(b"dflt")))
    else {
        return Vec::new();
    };
    let kern = Tag::from_bytes(b"kern");
    let variation = gpos
        .variations
        .and_then(|v| Some((v, v.find_index(face.variation_coordinates())?)));
    let mut lookups: Vec<u16> = language
        .feature_indices
        .into_iter()
        .filter_map(|i| {
            let f = gpos.features.get(i)?;
            Some(variation.and_then(|(v, at)| v.find_substitute(i, at)).unwrap_or(f))
        })
        .filter(|f| f.tag == kern)
        .flat_map(|f| f.lookup_indices)
        .collect();
    lookups.sort_unstable();
    lookups.dedup();
    lookups
}

/// The kerning between `left` and `right` from `lookups`, in font units.
pub(super) fn kerning(face: &Face<'_>, lookups: &[u16], left: u16, right: u16) -> f64 {
    let Some(gpos) = face.tables().gpos else {
        return 0.0;
    };
    let raw = gpos_data(face);
    let (l, r) = (GlyphId(left), GlyphId(right));
    let mut total = 0.0;
    for &i in lookups {
        let Some(lookup) = gpos.lookups.get(i) else {
            continue;
        };
        if skips(face, &lookup, l) || skips(face, &lookup, r) {
            continue;
        }
        let first = lookup
            .subtables
            .into_iter::<PositioningSubtable<'_>>()
            .enumerate()
            .find_map(|(j, s)| {
                let PositioningSubtable::Pair(pair) = s else {
                    return None;
                };
                let index = pair.coverage().get(l)?;
                match pair {
                    PairAdjustment::Format1 { .. } => {
                        let set = PairSet::new(raw, i, j, usize::from(index))?;
                        Some(set.advance(face, set.find(right)?))
                    }
                    PairAdjustment::Format2 {
                        classes: (first, second),
                        matrix,
                        ..
                    } => {
                        let (v, _) = matrix.get((first.get(l), second.get(r)))?;
                        Some(advance(face, &v))
                    }
                }
            });
        total += first.unwrap_or(0.0);
    }
    total
}

/// Every pair `lookups` kern by a nonzero amount, in font units, ordered by glyph ids.
pub(super) fn pairs(face: &Face<'_>, lookups: &[u16]) -> BTreeMap<(u16, u16), f64> {
    let mut total = BTreeMap::new();
    let Some(gpos) = face.tables().gpos else {
        return total;
    };
    let raw = gpos_data(face);
    let glyphs = face.number_of_glyphs();
    for &i in lookups {
        let Some(lookup) = gpos.lookups.get(i) else {
            continue;
        };
        let skip = |g: u16| skips(face, &lookup, GlyphId(g));
        // The pairs an earlier subtable of this lookup holds, zero or not: later ones can't
        // change them. A class subtable holds every pair whose first glyph it covers, unless
        // the second glyph's class is past its matrix.
        let mut held: HashSet<(u16, u16)> = HashSet::new();
        let mut rows: HashMap<u16, Vec<usize>> = HashMap::new();
        let mut class_tables: Vec<(ClassDefinition<'_>, u16)> = Vec::new();
        let is_held = |held: &HashSet<(u16, u16)>,
                       rows: &HashMap<u16, Vec<usize>>,
                       class_tables: &[(ClassDefinition<'_>, u16)],
                       l: u16,
                       r: u16| {
            held.contains(&(l, r))
                || rows.get(&l).is_some_and(|t| {
                    t.iter().any(|&k| {
                        let (def, count) = &class_tables[k];
                        def.get(GlyphId(r)) < *count
                    })
                })
        };
        for (j, subtable) in lookup.subtables.into_iter::<PositioningSubtable<'_>>().enumerate() {
            let PositioningSubtable::Pair(pair) = subtable else {
                continue;
            };
            let firsts = coverage_glyphs(pair.coverage());
            match pair {
                PairAdjustment::Format1 { .. } => {
                    for (k, &l) in firsts.iter().enumerate() {
                        let Some(set) = PairSet::new(raw, i, j, k) else {
                            continue;
                        };
                        for p in 0..set.len() {
                            let Some(r) = set.second(p) else {
                                break;
                            };
                            if is_held(&held, &rows, &class_tables, l, r) {
                                continue;
                            }
                            held.insert((l, r));
                            if !skip(l) && !skip(r) {
                                add(&mut total, (l, r), set.advance(face, p));
                            }
                        }
                    }
                }
                PairAdjustment::Format2 {
                    classes: (first_classes, second_classes),
                    matrix,
                    ..
                } => {
                    let count = (0..=u16::MAX)
                        .find(|&c| matrix.get((0, c)).is_none())
                        .unwrap_or(u16::MAX);
                    // The second glyphs of each class, made only for classes that kern.
                    let mut by_class: HashMap<u16, Vec<u16>> = HashMap::new();
                    let mut kerning_classes: HashMap<u16, Vec<u16>> = HashMap::new();
                    let index = class_tables.len();
                    class_tables.push((second_classes, count));
                    for &l in &firsts {
                        let c1 = first_classes.get(GlyphId(l));
                        let nonzero = kerning_classes.entry(c1).or_insert_with(|| {
                            (0..count)
                                .filter(|&c2| {
                                    matrix
                                        .get((c1, c2))
                                        .is_some_and(|(v, _)| v.x_advance != 0 || v.x_advance_device.is_some())
                                })
                                .collect()
                        });
                        if !skip(l) {
                            for &c2 in nonzero.iter() {
                                let Some((v, _)) = matrix.get((c1, c2)) else {
                                    continue;
                                };
                                let value = advance(face, &v);
                                let members = by_class
                                    .entry(c2)
                                    .or_insert_with(|| class_members(&second_classes, c2, glyphs));
                                for &r in members.iter() {
                                    if is_held(&held, &rows, &class_tables[..index], l, r) || skip(r) {
                                        continue;
                                    }
                                    add(&mut total, (l, r), value);
                                }
                            }
                        }
                        rows.entry(l).or_default().push(index);
                    }
                }
            }
        }
    }
    total.retain(|_, v| *v != 0.0);
    total
}

fn add(total: &mut BTreeMap<(u16, u16), f64>, pair: (u16, u16), value: f64) {
    *total.entry(pair).or_insert(0.0) += value;
}

/// The horizontal advance adjustment, with its variation delta rounded to a font unit as
/// HarfBuzz rounds it. Hinting device tables, for one pixel size, are left out.
fn advance(face: &Face<'_>, v: &ValueRecord<'_>) -> f64 {
    let delta = match v.x_advance_device {
        Some(Device::Variation(d)) => variation_delta(face, d.outer_index, d.inner_index),
        _ => 0.0,
    };
    f64::from(v.x_advance) + delta
}

/// A variation device's delta at the face's instance, from GDEF's item variation store.
fn variation_delta(face: &Face<'_>, outer: u16, inner: u16) -> f64 {
    face.tables()
        .gdef
        .and_then(|gdef| gdef.glyph_variation_delta(outer, inner, face.variation_coordinates()))
        .map_or(0.0, |d| f64::from(d.round()))
}

fn gpos_data<'a>(face: &Face<'a>) -> &'a [u8] {
    face.raw_face().table(Tag::from_bytes(b"GPOS")).unwrap_or(&[])
}

/// Whether the lookup's flags pass over `glyph`, by its GDEF class.
fn skips(face: &Face<'_>, lookup: &Lookup<'_>, glyph: GlyphId) -> bool {
    let Some(gdef) = face.tables().gdef else {
        return false;
    };
    let f = lookup.flags;
    match gdef.glyph_class(glyph) {
        Some(GlyphClass::Base) => f.ignore_base_glyphs(),
        Some(GlyphClass::Ligature) => f.ignore_ligatures(),
        Some(GlyphClass::Mark) => {
            f.ignore_marks()
                || (f.use_mark_filtering_set() && !gdef.is_mark_glyph(glyph, lookup.mark_filtering_set))
                || (f.mark_attachment_type() != 0
                    && gdef.glyph_mark_attachment_class(glyph) != u16::from(f.mark_attachment_type()))
        }
        _ => false,
    }
}

/// The covered glyphs, in coverage index order.
fn coverage_glyphs(coverage: Coverage<'_>) -> Vec<u16> {
    match coverage {
        Coverage::Format1 { glyphs } => glyphs.into_iter().map(|g| g.0).collect(),
        Coverage::Format2 { records } => {
            let mut out = Vec::new();
            for r in records {
                let at = usize::from(r.value);
                let range = r.start.0..=r.end.0;
                if out.len() < at + range.len() {
                    out.resize(at + range.len(), 0);
                }
                for (k, g) in range.enumerate() {
                    out[at + k] = g;
                }
            }
            out
        }
    }
}

/// The glyphs of class `class`; class 0 is every glyph the definition leaves out.
fn class_members(def: &ClassDefinition<'_>, class: u16, glyphs: u16) -> Vec<u16> {
    match def {
        ClassDefinition::Format1 { start, classes } if class != 0 => classes
            .into_iter()
            .enumerate()
            .filter(|&(_, c)| c == class)
            .filter_map(|(k, _)| u16::try_from(usize::from(start.0) + k).ok())
            .collect(),
        ClassDefinition::Format2 { records } if class != 0 => records
            .into_iter()
            .filter(|r| r.value == class)
            .flat_map(|r| r.start.0..=r.end.0)
            .collect(),
        ClassDefinition::Empty if class != 0 => Vec::new(),
        _ => (0..glyphs).filter(|&g| def.get(GlyphId(g)) == class).collect(),
    }
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

/// A format 1 pair set, read from the GPOS table: pair value records sorted by second glyph.
struct PairSet<'a> {
    /// From the pair set's start, which its device offsets count from, to the table's end.
    data: &'a [u8],
    len: usize,
    /// The first value record's format.
    format: u16,
    /// Bytes per pair value record.
    record: usize,
}

impl<'a> PairSet<'a> {
    /// Pair set `set` of format 1 subtable `subtable` of lookup `lookup`, through an extension
    /// subtable if there is one. `None` for a set that is missing, as ttf-parser reads it.
    fn new(gpos: &'a [u8], lookup: u16, subtable: usize, set: usize) -> Option<Self> {
        let lookups = gpos.get(usize::from(u16_at(gpos, 8)?)..)?;
        let lookup = lookups.get(usize::from(u16_at(lookups, 2 + 2 * usize::from(lookup))?)..)?;
        let kind = u16_at(lookup, 0)?;
        let mut table = lookup.get(usize::from(u16_at(lookup, 6 + 2 * subtable)?)..)?;
        if kind == 9 {
            if u16_at(table, 2)? != 2 {
                return None;
            }
            let offset = u32::from_be_bytes(table.get(4..8)?.try_into().ok()?);
            table = table.get(usize::try_from(offset).ok()?..)?;
        } else if kind != 2 {
            return None;
        }
        if u16_at(table, 0)? != 1 || set >= usize::from(u16_at(table, 8)?) {
            return None;
        }
        let size = |format: u16| 2 * (format & 0xff).count_ones() as usize;
        let format = u16_at(table, 4)?;
        let record = 2 + size(format) + size(u16_at(table, 6)?);
        let offset = usize::from(u16_at(table, 10 + 2 * set)?);
        if offset == 0 {
            return None;
        }
        let data = table.get(offset..)?;
        let len = usize::from(u16_at(data, 0)?);
        data.get(..2 + len * record)?;
        Some(PairSet {
            data,
            len,
            format,
            record,
        })
    }

    fn len(&self) -> usize {
        self.len
    }

    fn second(&self, p: usize) -> Option<u16> {
        u16_at(self.data, 2 + p * self.record)
    }

    /// The record of the pair with `right` as second glyph.
    fn find(&self, right: u16) -> Option<usize> {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.second(mid)?.cmp(&right) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    /// Record `p`'s first glyph advance adjustment, with its variation delta.
    fn advance(&self, face: &Face<'_>, p: usize) -> f64 {
        let at = 2 + p * self.record + 2;
        let field = |bit: u16| at + 2 * (self.format & (bit - 1) & 0xff).count_ones() as usize;
        let mut value = 0.0;
        if self.format & 0x04 != 0 {
            value += f64::from(u16_at(self.data, field(0x04)).unwrap_or(0) as i16);
        }
        if self.format & 0x40 != 0 {
            value += self
                .device(field(0x40))
                .map_or(0.0, |(outer, inner)| variation_delta(face, outer, inner));
        }
        value
    }

    /// The variation device the offset at `at` points to, as its outer and inner indices.
    fn device(&self, at: usize) -> Option<(u16, u16)> {
        let offset = u16_at(self.data, at).filter(|&o| o != 0)?;
        let device = self.data.get(usize::from(offset)..)?;
        (u16_at(device, 4)? == 0x8000).then_some(())?;
        Some((u16_at(device, 0)?, u16_at(device, 2)?))
    }
}
