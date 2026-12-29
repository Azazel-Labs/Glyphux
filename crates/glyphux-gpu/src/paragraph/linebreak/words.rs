//! Where words end in Thai, Lao, Khmer and Burmese, which write no spaces between them.
//!
//! Unicode's rules leave these scripts (its class SA) to something that knows their words. This is what ICU4X has for
//! that, Unicode's own library: for each script, a small neural network (an LSTM that reads the letters from both ends)
//! that learned from text with its words marked. It knows no list of words, so it's right about most of them, new ones and
//! names among them, and wrong about a few. words.bin has the four, written by scripts/word-models.py from ICU4X's data,
//! whose license is in this crate's LICENSE-UNICODE.
//!
//! A network is made ready when the first text of its script is broken, and the words found are kept, as text is broken
//! again at each width. It only adds, multiplies and divides, in an order that's fixed, so that lines end at the same
//! letters on every computer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

static DATA: &[u8] = include_bytes!("words.bin");

/// How many numbers a letter is to a network, ...
const EMBEDDING: usize = 40;
/// ... how many it remembers of the letters so far, ...
const UNITS: usize = 27;
/// ... and what it works out for each letter: how much of a new memory to take in, how much of the old one to keep, the new
/// one, and how much of it to say.
const GATES: usize = 4 * UNITS;
/// Bytes of a network in words.bin, but for its letters: see [`Network::read`].
const FIXED: usize = 2 * (GATES * (EMBEDDING + 4 + UNITS + 4) + 4 * GATES) + 2 * 4 * (UNITS + 4) + 4 * 4;

/// The letters each network knows, in its order.
static LETTERS: [&[(char, char)]; 4] = [
    // Thai
    &[('\u{e01}', '\u{e3a}'), ('\u{e40}', '\u{e4e}')],
    // Lao
    &[
        ('\u{e81}', '\u{e82}'),
        ('\u{e84}', '\u{e84}'),
        ('\u{e86}', '\u{e8a}'),
        ('\u{e8c}', '\u{ea3}'),
        ('\u{ea5}', '\u{ea5}'),
        ('\u{ea7}', '\u{ebd}'),
        ('\u{ec0}', '\u{ec4}'),
        ('\u{ec6}', '\u{ec6}'),
        ('\u{ec8}', '\u{ecd}'),
        ('\u{edc}', '\u{edf}'),
    ],
    // Khmer
    &[
        ('\u{1780}', '\u{17d3}'),
        ('\u{17d7}', '\u{17d7}'),
        ('\u{17dc}', '\u{17dd}'),
    ],
    // Burmese
    &[
        ('\u{1000}', '\u{103f}'),
        ('\u{1050}', '\u{108f}'),
        ('\u{109a}', '\u{109f}'),
        ('\u{a9e0}', '\u{a9ef}'),
        ('\u{a9fa}', '\u{a9fe}'),
        ('\u{aa60}', '\u{aa7f}'),
    ],
];

/// The network that knows `c`, and which of its letters it is.
fn letter(c: char) -> Option<(usize, usize)> {
    let script = match c {
        '\u{e01}'..='\u{e4e}' => 0,
        '\u{e81}'..='\u{edf}' => 1,
        '\u{1780}'..='\u{17dd}' => 2,
        '\u{1000}'..='\u{109f}' | '\u{a9e0}'..='\u{a9fe}' | '\u{aa60}'..='\u{aa7f}' => 3,
        _ => return None,
    };
    let mut before = 0;
    for &(first, last) in LETTERS[script] {
        if c < first {
            return None;
        }
        if c <= last {
            return Some((script, before + (c as usize - first as usize)));
        }
        before += last as usize - first as usize + 1;
    }
    None
}

/// Whether `c` is a letter whose words are found here.
pub(super) fn is_letter(c: char) -> bool {
    c >= '\u{e01}' && letter(c).is_some()
}

/// Whether a word never ends between `a` and `b`, with `after` next, whatever a network says: inside a syllable. The marks
/// that join the letter before them ([`super::CM`]) aren't among these.
fn in_syllable(a: char, b: char, after: Option<char>) -> bool {
    // Vowels written before their consonant, and what stacks the next consonant under this one.
    matches!(a, '\u{e40}'..='\u{e44}' | '\u{ec0}'..='\u{ec4}' | '\u{1039}' | '\u{17d2}')
        // Vowels after their consonant, and the signs for a word said twice or cut short.
        || matches!(
            b,
            '\u{e2f}' | '\u{e30}' | '\u{e32}' | '\u{e33}' | '\u{e45}' | '\u{e46}'
                | '\u{eaf}' | '\u{eb0}' | '\u{eb2}' | '\u{eb3}' | '\u{ebd}' | '\u{ec6}'
                | '\u{17d7}'
        )
        // A Burmese consonant with no vowel ends the syllable before it, and one with another under it too.
        || matches!(after, Some('\u{1039}' | '\u{103a}'))
}

/// One direction of a network.
struct Reader {
    /// What each letter adds to the gates.
    letters: Vec<[f32; GATES]>,
    /// What each unit of the last letter's memory adds to them.
    units: Vec<[f32; GATES]>,
}

struct Network {
    forward: Reader,
    backward: Reader,
    /// What each unit of the two readers says for a letter being the first of its word, inside it, its last, or all of it.
    says: [[f32; 4]; 2 * UNITS],
    bias: [f32; 4],
}

/// The networks of [`LETTERS`], each read when it's first asked for.
static NETWORKS: [LazyLock<Network>; 4] = [
    LazyLock::new(|| Network::read(0)),
    LazyLock::new(|| Network::read(1)),
    LazyLock::new(|| Network::read(2)),
    LazyLock::new(|| Network::read(3)),
];

fn known(script: usize) -> usize {
    LETTERS[script].iter().map(|&(a, b)| b as usize - a as usize + 1).sum()
}

/// Takes `N` numbers of 32 bits off the front of `data`.
fn floats<const N: usize>(data: &mut &[u8]) -> [f32; N] {
    let (these, rest) = data.split_at(4 * N);
    *data = rest;
    let mut of = [0.0; N];
    for (to, four) in of.iter_mut().zip(these.as_chunks().0) {
        *to = f32::from_le_bytes(*four);
    }
    of
}

/// Takes a row of `N` numbers off the front of `data`: what to scale them by, and a byte for each.
fn row<const N: usize>(data: &mut &[u8]) -> [f32; N] {
    let [scale] = floats(data);
    let (these, rest) = data.split_at(N);
    *data = rest;
    std::array::from_fn(|i| f32::from(these[i].cast_signed()) * scale)
}

/// Takes a row of `N` numbers for each gate, and gives what each of the `N` adds to all the gates: that's quicker to add.
fn turned<const N: usize>(data: &mut &[u8]) -> Vec<[f32; GATES]> {
    let mut of = vec![[0.0; GATES]; N];
    for gate in 0..GATES {
        for (to, value) in of.iter_mut().zip(row::<N>(data)) {
            to[gate] = value;
        }
    }
    of
}

impl Reader {
    fn read(data: &mut &[u8], embedding: &[[f32; EMBEDDING]]) -> Self {
        let inputs = turned::<EMBEDDING>(data);
        let units = turned::<UNITS>(data);
        let bias = floats::<GATES>(data);
        // A letter always adds the same, so it's worked out once.
        let letters = embedding.iter().map(|numbers| {
            let mut gates = bias;
            for (&by, input) in numbers.iter().zip(&inputs) {
                add(&mut gates, by, input);
            }
            gates
        });
        Self {
            letters: letters.collect(),
            units,
        }
    }

    /// Reads `letters` in `order`, and gives `each` what it says at each of them.
    fn read_out(
        &self,
        letters: &[usize],
        order: impl Iterator<Item = usize>,
        mut each: impl FnMut(usize, &[f32; UNITS]),
    ) {
        let (mut said, mut memory) = ([0.0f32; UNITS], [0.0f32; UNITS]);
        for at in order {
            let mut gates = self.letters[letters[at]];
            for (&by, unit) in said.iter().zip(&self.units) {
                add(&mut gates, by, unit);
            }
            let (take, rest) = gates.split_at(UNITS);
            let (keep, rest) = rest.split_at(UNITS);
            let (new, say) = rest.split_at(UNITS);
            for i in 0..UNITS {
                memory[i] = share(take[i]) * tanh(new[i]) + memory[i] * share(keep[i]);
                said[i] = share(say[i]) * tanh(memory[i]);
            }
            each(at, &said);
        }
    }
}

/// Adds `of`, `by` times, to `to`.
fn add<const N: usize>(to: &mut [f32; N], by: f32, of: &[f32; N]) {
    for (to, of) in to.iter_mut().zip(of) {
        *to += by * of;
    }
}

/// `e` to the power of `x`, to within a millionth: the standard library's isn't the same on every computer.
fn exp(x: f32) -> f32 {
    /// Adding this rounds to a whole number, in the low bits.
    const ROUND: f32 = 12_582_912.0;
    let twos = x.clamp(-60.0, 60.0) * std::f32::consts::LOG2_E;
    let whole = twos + ROUND;
    let part = (twos - (whole - ROUND)) * std::f32::consts::LN_2;
    let power = f32::from_bits((whole.to_bits() << 23).wrapping_add(1.0f32.to_bits()));
    let of = 1.0 / 120.0 + part / 720.0;
    let of = 1.0 / 6.0 + part * (1.0 / 24.0 + part * of);
    power * (1.0 + part * (1.0 + part * (0.5 + part * of)))
}

/// The logistic function: from 0 to 1.
fn share(x: f32) -> f32 {
    1.0 / (1.0 + exp(-x))
}

fn tanh(x: f32) -> f32 {
    1.0 - 2.0 / (exp(2.0 * x) + 1.0)
}

impl Network {
    fn read(script: usize) -> Self {
        let before: usize = (0..script).map(|s| FIXED + known(s) * (EMBEDDING + 4)).sum();
        let mut data = &DATA[before..];
        let embedding: Vec<_> = (0..known(script)).map(|_| row::<EMBEDDING>(&mut data)).collect();
        let forward = Reader::read(&mut data, &embedding);
        let backward = Reader::read(&mut data, &embedding);
        let mut says = [[0.0; 4]; 2 * UNITS];
        for reader in says.as_chunks_mut::<UNITS>().0 {
            for what in 0..4 {
                for (unit, value) in reader.iter_mut().zip(row::<UNITS>(&mut data)) {
                    unit[what] = value;
                }
            }
        }
        Self {
            forward,
            backward,
            says,
            bias: floats(&mut data),
        }
    }

    /// Whether each of `letters` is the last of a word. One that's all of a word isn't, as in ICU4X.
    fn ends(&self, letters: &[usize]) -> Vec<bool> {
        let mut says = vec![self.bias; letters.len()];
        let (forward, backward) = self.says.split_at(UNITS);
        let mut hear = |at: usize, said: &[f32; UNITS], says_of: &[[f32; 4]]| {
            for (&by, unit) in said.iter().zip(says_of) {
                add(&mut says[at], by, unit);
            }
        };
        self.forward
            .read_out(letters, 0..letters.len(), |at, said| hear(at, said, forward));
        self.backward
            .read_out(letters, (0..letters.len()).rev(), |at, said| hear(at, said, backward));
        says.iter()
            .map(|&[first, inside, last, whole]| last > first && last > inside && last > whole)
            .collect()
    }
}

/// Bytes of text a network reads at once. A longer run without a space is read in parts.
const RUN: usize = 3000;
/// Bytes of text whose words are kept.
const KEPT: usize = 200_000;

/// The words found, by the run of letters they're in.
#[derive(Default)]
struct Found {
    runs: HashMap<Box<str>, Arc<[u32]>>,
    bytes: usize,
}

thread_local! {
    static FOUND: RefCell<Found> = RefCell::default();
}

/// Where lines may end inside `run`, letters of `script`: each the byte the next word starts at, in order.
fn words(run: &str, script: usize) -> Arc<[u32]> {
    FOUND.with_borrow_mut(|found| {
        if let Some(words) = found.runs.get(run) {
            return words.clone();
        }
        let words = find(run, script);
        if found.bytes + run.len() > KEPT {
            *found = Found::default();
        }
        found.bytes += run.len();
        found.runs.insert(run.into(), words.clone());
        words
    })
}

/// [`words`], not kept.
fn find(run: &str, script: usize) -> Arc<[u32]> {
    let places: Vec<usize> = run.chars().filter_map(|c| Some(letter(c)?.1)).collect();
    let ends = NETWORKS[script].ends(&places);
    let mut chars = run.char_indices().peekable();
    let mut words = Vec::new();
    for end in ends {
        let Some((_, a)) = chars.next() else { break };
        let Some(&(at, b)) = chars.peek() else { break };
        let after = run[at..].chars().nth(1);
        if end && !in_syllable(a, b, after) {
            words.push(at as u32);
        }
    }
    words.into()
}

/// The words of a text, found as its letters are come to.
#[derive(Clone, Default)]
pub(super) struct Words {
    /// The words of the run of letters come to last, and how many of them are behind.
    starts: Arc<[u32]>,
    next: usize,
    /// Where the run is in the text, the letters before the text it began with, and whether it ends at a word of a longer
    /// run, not at another character.
    start: usize,
    before: usize,
    end: usize,
    cut: bool,
}

impl Words {
    /// Whether a word starts at byte `at` of the text, a [letter](is_letter), in the run of letters it's in. `rest` is the
    /// text from there on, and `before` what comes before all of the text, whose last word may go on into it.
    pub(super) fn start(&mut self, at: usize, rest: &str, before: &str) -> bool {
        let mut starts_here = false;
        if at >= self.end {
            starts_here = self.cut && at == self.end;
            self.run(at, rest, if at == 0 { before } else { "" });
        }
        let here = at - self.start + self.before;
        while self.starts.get(self.next).is_some_and(|&w| (w as usize) < here) {
            self.next += 1;
        }
        starts_here || self.starts.get(self.next).is_some_and(|&w| w as usize == here)
    }

    /// Goes on to the run of letters that `rest` begins with, at byte `at`.
    fn run(&mut self, at: usize, rest: &str, before: &str) {
        let Some((script, _)) = rest.chars().next().and_then(letter) else {
            return;
        };
        let own = |c: char| letter(c).is_some_and(|(of, _)| of == script);
        let ends = |(i, c): (usize, char)| (!own(c) || i >= RUN).then_some(i);
        let len = rest.char_indices().find_map(ends).unwrap_or(rest.len());
        let back = |(i, c): (usize, char)| (!own(c) || before.len() - i > RUN).then_some(i + c.len_utf8());
        let from = before.char_indices().rev().find_map(back).unwrap_or(0);
        let before = &before[from..];
        self.starts = if before.is_empty() {
            words(&rest[..len], script)
        } else {
            words(&[before, &rest[..len]].concat(), script)
        };
        self.next = 0;
        self.start = at;
        self.before = before.len();
        self.end = at + len;
        // The rest of a run that's too long is read from its last word on.
        self.cut = false;
        if rest[len..].starts_with(own)
            && let Some(last) = self.starts.last().and_then(|&w| (w as usize).checked_sub(self.before))
            && last > len / 2
        {
            self.end = at + last;
            self.cut = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_holds_the_networks_and_nothing_else() {
        let bytes: usize = (0..4).map(|s| FIXED + known(s) * (EMBEDDING + 4)).sum();
        assert_eq!(bytes, DATA.len());
        // Each letter is found where its network has it.
        for (script, runs) in LETTERS.iter().enumerate() {
            let letters = runs.iter().flat_map(|&(a, b)| a..=b);
            assert!(letters.enumerate().all(|(i, c)| letter(c) == Some((script, i))));
        }
        for c in [
            'a', '\u{e00}', '\u{e3b}', '\u{e4f}', '\u{ea4}', '\u{17d8}', '\u{1040}', '中',
        ] {
            assert_eq!(letter(c), None);
        }
    }

    #[test]
    fn the_curves_are_as_the_standard_library_has_them() {
        for i in -4000..=4000 {
            let x = i as f32 * 0.01;
            assert!((exp(x) / x.exp() - 1.0).abs() < 1e-5, "{x}");
            assert!((tanh(x) - x.tanh()).abs() < 1e-6, "{x}");
            assert!((share(x) - 1.0 / (1.0 + (-x).exp())).abs() < 1e-6, "{x}");
        }
        assert_eq!((share(1e9), share(-1e9).max(1e-20)), (1.0, 1e-20));
        assert_eq!((tanh(1e9), tanh(-1e9)), (1.0, -1.0));
    }
}
