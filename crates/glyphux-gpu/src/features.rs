//! Which of a text's features touch a part of it, so that each part is shaped with those alone: a text whose features
//! are many, each over a few letters, would otherwise match all of them against each of its parts.

use harfrust::Feature;
use std::ops::Range;

/// How many bytes of text share a list of the features over them.
const PART: usize = 32;
/// A feature over more parts than this is looked at for every piece of text, rather than being in each part's list.
const WIDE: usize = 16;

/// A text's features, found by where they are in it.
pub(crate) struct Ranged {
    /// Where each part's features start in `lists`, and where the last one's end.
    starts: Vec<u32>,
    /// Indices of features, part by part.
    lists: Vec<u32>,
    /// Those of the features over many parts.
    wide: Vec<u32>,
    /// Those found last.
    found: Vec<u32>,
}

/// Whether `f` is on over the whole text, whatever its length.
pub(crate) fn global(f: &Feature) -> bool {
    f.start == Feature::GLOBAL_START && f.end == Feature::GLOBAL_END
}

impl Ranged {
    /// Finds `features` over a text of `len` bytes; `None` when they're all over the whole of it.
    pub(crate) fn new(features: &[Feature], len: usize) -> Option<Ranged> {
        if features.iter().all(global) {
            return None;
        }
        let parts = len / PART + 1;
        // The parts a feature is over, unless it's over none or many.
        let over = |f: &Feature| {
            let (start, end) = (f.start as usize, (f.end as usize).min(len));
            (start < end).then(|| start / PART..(end - 1) / PART + 1)
        };
        let mut starts = vec![0u32; parts + 1];
        let mut wide = Vec::new();
        for (i, f) in features.iter().enumerate() {
            match over(f) {
                Some(p) if p.len() > WIDE => wide.push(i as u32),
                Some(p) => p.for_each(|p| starts[p + 1] += 1),
                None => {}
            }
        }
        for p in 0..parts {
            starts[p + 1] += starts[p];
        }
        let mut lists = vec![0u32; starts[parts] as usize];
        let mut next = starts.clone();
        for (i, f) in features.iter().enumerate() {
            for p in over(f).filter(|p| p.len() <= WIDE).into_iter().flatten() {
                lists[next[p] as usize] = i as u32;
                next[p] += 1;
            }
        }
        Some(Ranged {
            starts,
            lists,
            wide,
            found: Vec::new(),
        })
    }

    /// Puts those of `features` that are over any of `piece` in `out`, in their order, with offsets from `origin`.
    pub(crate) fn touching(
        &mut self,
        features: &[Feature],
        piece: Range<usize>,
        origin: usize,
        out: &mut Vec<Feature>,
    ) {
        out.clear();
        let touches = |i: &u32| {
            let f = &features[*i as usize];
            (f.start as usize) < piece.end && (f.end as usize) > piece.start
        };
        self.found.clear();
        self.found.extend(self.wide.iter().copied().filter(touches));
        let parts = self.starts.len() - 1;
        for p in piece.start / PART..(piece.end.div_ceil(PART)).min(parts) {
            let list = self.starts[p] as usize..self.starts[p + 1] as usize;
            self.found.extend(self.lists[list].iter().copied().filter(touches));
        }
        self.found.sort_unstable();
        self.found.dedup();
        out.extend(self.found.iter().map(|&i| {
            let f = features[i as usize];
            let from = |at: u32| at.saturating_sub(origin as u32);
            Feature {
                start: from(f.start),
                end: if f.end == Feature::GLOBAL_END {
                    f.end
                } else {
                    from(f.end)
                },
                ..f
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(tag: [u8; 4], start: u32, end: u32) -> Feature {
        Feature {
            tag: harfrust::Tag::new(&tag),
            value: 1,
            start,
            end,
        }
    }

    /// Each piece is given what a look through every feature finds, in the same order.
    #[test]
    fn a_piece_gets_the_features_over_it() {
        let mut features = vec![
            over(*b"liga", 0, u32::MAX),
            over(*b"smcp", 100, 900),
            over(*b"none", 7, 7),
        ];
        features.extend((0..200).map(|i| over(*b"vert", i * 5, i * 5 + 3)));
        features.extend([
            over(*b"kern", 990, 5000),
            over(*b"past", 1000, 1010),
            over(*b"ss01", 31, 33),
        ]);
        let mut ranged = Ranged::new(&features, 1000).unwrap();
        let mut out = Vec::new();
        for (start, end) in [
            (0, 1000),
            (0, 1),
            (31, 32),
            (32, 33),
            (64, 96),
            (3, 5),
            (500, 777),
            (999, 1000),
        ] {
            ranged.touching(&features, start..end, 0, &mut out);
            let want: Vec<Feature> = features
                .iter()
                .filter(|f| f.start < f.end && (f.start as usize) < end && (f.end as usize) > start)
                .copied()
                .collect();
            assert_eq!(out, want, "{start}..{end}");
        }
        ranged.touching(&features, 500..502, 500, &mut out);
        let ranges: Vec<_> = out.iter().map(|f| (f.start, f.end)).collect();
        assert_eq!(ranges, [(0, u32::MAX), (0, 400), (0, 3)]);
    }

    #[test]
    fn features_over_the_whole_text_are_not_looked_for() {
        assert!(Ranged::new(&["smcp".parse().unwrap(), "-liga".parse().unwrap()], 40).is_none());
    }
}
