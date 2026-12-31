//! Sorting that takes little code. The standard library's sorts are written out again for each type and each closure
//! they're called with, a few kilobytes at a time. Here only a short loop is, for the short lists that nearly all of them
//! are: a longer list has its positions sorted, by one copy of the standard library's sort for all of them, and then its
//! items put in those places.

use std::cmp::Ordering;

/// How long a list may be for the short loop to be the quickest: the standard library's own number.
const SHORT: usize = 20;

pub(crate) trait Sort<T> {
    /// `sort_by`: what's equal stays in the order it was in.
    fn order_by(&mut self, compare: impl FnMut(&T, &T) -> Ordering);

    /// `sort_by_key`: what's equal stays in the order it was in.
    fn order_by_key<K: Ord>(&mut self, key: impl FnMut(&T) -> K);
}

impl<T> Sort<T> for [T] {
    fn order_by(&mut self, mut compare: impl FnMut(&T, &T) -> Ordering) {
        if self.len() <= SHORT {
            for i in 1..self.len() {
                let mut at = i;
                while at > 0 && compare(&self[at], &self[at - 1]).is_lt() {
                    self.swap(at, at - 1);
                    at -= 1;
                }
            }
        } else if !self.is_sorted_by(|a, b| compare(a, b).is_le()) {
            let mut from = positions(self.len(), &mut |a, b| compare(&self[a as usize], &self[b as usize]));
            for at in 0..self.len() {
                // What belongs here may have made room for one of those before it, and gone to where that was.
                let mut place = from[at] as usize;
                while place < at {
                    place = from[place] as usize;
                }
                self.swap(at, place);
                from[at] = place as u32;
            }
        }
    }

    #[inline]
    fn order_by_key<K: Ord>(&mut self, mut key: impl FnMut(&T) -> K) {
        self.order_by(|a, b| key(a).cmp(&key(b)));
    }
}

/// The positions 0 to `len`, in the order that `compare` puts what's there.
#[inline(never)]
fn positions(len: usize, compare: &mut dyn FnMut(u32, u32) -> Ordering) -> Vec<u32> {
    let mut positions: Vec<u32> = (0..len as u32).collect();
    positions.sort_by(|a, b| compare(*a, *b));
    positions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_of_any_length_are_sorted_as_the_standard_library_sorts_them() {
        let mut random = 7_u32;
        for len in (0..64).chain([500, 3000]) {
            for kinds in [1, 3, 1000] {
                let list: Vec<(u32, usize)> = (0..len)
                    .map(|i| {
                        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        ((random >> 8) % kinds, i)
                    })
                    .collect();
                let (mut ours, mut theirs) = (list.clone(), list);
                ours.order_by_key(|x| x.0);
                theirs.sort_by_key(|x| x.0);
                assert_eq!(ours, theirs, "{len} items of {kinds} kinds");
                ours.order_by(|a, b| b.0.cmp(&a.0));
                theirs.sort_by_key(|x| std::cmp::Reverse(x.0));
                assert_eq!(ours, theirs, "{len} items of {kinds} kinds, the other way round");
            }
        }
    }
}
