//! Minimal dependency-free LZFSE decompressor, for the pictures in Apple's emoji fonts: the blocks
//! Apple's encoder writes (LZFSE, LZVN for short data, and stored).

/// Decompresses an LZFSE stream of exactly `size` bytes; `None` if it is damaged or of another size.
pub fn decompress(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut rest = data;
    let mut out = Vec::with_capacity(size);
    loop {
        let (kind, after) = rest.split_first_chunk::<4>()?;
        if kind == b"bvx$" {
            break;
        }
        let end = out.len().checked_add(number(after, 0)?)?;
        if end > size {
            return None;
        }
        rest = match kind {
            b"bvx2" => entropy_block(rest, &mut out, end)?,
            b"bvxn" => {
                let (ops, rest) = after.get(8..)?.split_at_checked(number(after, 4)?)?;
                opcodes(ops, &mut out, end)?;
                rest
            }
            b"bvx-" => {
                let (stored, rest) = after.get(4..)?.split_at_checked(end - out.len())?;
                out.extend_from_slice(stored);
                rest
            }
            _ => return None,
        };
        if out.len() != end {
            return None;
        }
    }
    (out.len() == size).then_some(out)
}

/// The little-endian 32-bit number at `at`.
fn number(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..)?.first_chunk::<4>()?;
    Some(u32::from_le_bytes(*bytes) as usize)
}

/// Copies `len` bytes from `distance` back, which may run into the copy itself.
fn repeat(out: &mut Vec<u8>, distance: usize, len: usize, end: usize) -> Option<()> {
    let from = out.len().checked_sub(distance)?;
    if len > end - out.len() || (distance == 0 && len > 0) {
        return None;
    }
    for i in from..from + len {
        out.push(out[i]);
    }
    Some(())
}

fn literals(out: &mut Vec<u8>, from: &mut &[u8], len: usize, end: usize) -> Option<()> {
    let (bytes, rest) = from.split_at_checked(len)?;
    if len > end - out.len() {
        return None;
    }
    out.extend_from_slice(bytes);
    *from = rest;
    Some(())
}

/// An LZVN block: opcodes of one to three bytes, each followed by its literals.
fn opcodes(mut ops: &[u8], out: &mut Vec<u8>, end: usize) -> Option<()> {
    let mut distance = 0;
    loop {
        let op = *ops.first()? as usize;
        let byte = |i: usize| ops.get(i).map(|&b| b as usize);
        // The usual layout: two bits of literal length, three of match length, three to say how
        // the distance is given.
        let (lits, short) = (op >> 6, (op >> 3 & 7) + 3);
        let (used, lits, len) = match op {
            0x06 => return Some(()),
            0x0E | 0x16 => (1, 0, 0),
            0xE0 => (2, byte(1)? + 16, 0),
            0xE1..=0xEF => (1, op & 15, 0),
            0xF0 => (2, 0, byte(1)? + 16),
            0xF1..=0xFF => (1, 0, op & 15),
            0x70..=0x7F | 0xD0..=0xDF => return None,
            0xA0..=0xBF => {
                let more = byte(1)? | byte(2)? << 8;
                distance = more >> 2;
                (3, op >> 3 & 3, ((op & 7) << 2 | more & 3) + 3)
            }
            _ => match op & 7 {
                // The distance before.
                6 if lits > 0 => (1, lits, short),
                6 => return None,
                7 => {
                    distance = byte(1)? | byte(2)? << 8;
                    (3, lits, short)
                }
                high => {
                    distance = high << 8 | byte(1)?;
                    (2, lits, short)
                }
            },
        };
        ops = &ops[used..];
        literals(out, &mut ops, lits, end)?;
        repeat(out, distance, len, end)?;
    }
}

/// What a code's extra bits are added to, and how many there are.
const LITERAL_LENGTHS: [(u32, u8); 20] = values([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 3, 5, 8]);
const MATCH_LENGTHS: [(u32, u8); 20] = values([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 5, 8, 11]);
const DISTANCES: [(u32, u8); 64] = {
    let mut bits = [0; 64];
    let mut i = 0;
    while i < 64 {
        bits[i] = i as u8 / 4;
        i += 1;
    }
    values(bits)
};

/// Codes cover the numbers from 0 up, each as many as its bits can tell apart.
const fn values<const N: usize>(bits: [u8; N]) -> [(u32, u8); N] {
    let mut out = [(0, 0); N];
    let (mut i, mut base) = (0, 0);
    while i < N {
        out[i] = (base, bits[i]);
        base += 1 << bits[i];
        i += 1;
    }
    out
}

/// An LZFSE block: literals, then lengths and distances, both entropy coded (tANS). Returns what
/// follows it.
fn entropy_block<'a>(block: &'a [u8], out: &mut Vec<u8>, end: usize) -> Option<&'a [u8]> {
    let field = |i: usize| -> Option<u64> { Some(u64::from_le_bytes(*block.get(8 + 8 * i..)?.first_chunk()?)) };
    let [a, b, c] = [field(0)?, field(1)?, field(2)?];
    let part = |v: u64, at: u32, bits: u32| (v >> at) as usize & ((1 << bits) - 1);
    let (literal_count, literal_bytes, steps) = (part(a, 0, 20), part(a, 20, 20), part(a, 40, 20));
    let step_bytes = part(b, 40, 20);
    if literal_count > 40_000 || literal_count % 4 != 0 || steps > 10_000 {
        return None;
    }
    let (header, rest) = block.split_at_checked(part(c, 0, 32))?;
    let (packed_literals, rest) = rest.split_at_checked(literal_bytes)?;
    let (packed_steps, rest) = rest.split_at_checked(step_bytes)?;

    let weights = weights(header.get(32..)?)?;
    let plain: [(u32, u8); 256] = std::array::from_fn(|i| (i as u32, 0));
    let codes = Table::new(&weights[104..], &plain, 1024)?;
    let mut bits = Bits::new(packed_literals, part(a, 60, 3))?;
    let mut states = [0, 10, 20, 30].map(|at| part(b, at, 10));
    let mut bytes = Vec::with_capacity(literal_count);
    for i in 0..literal_count {
        bytes.push(codes.read(&mut states[i % 4], &mut bits)? as u8);
    }

    let tables = [
        Table::new(&weights[..20], &LITERAL_LENGTHS, 64)?,
        Table::new(&weights[20..40], &MATCH_LENGTHS, 64)?,
        Table::new(&weights[40..104], &DISTANCES, 256)?,
    ];
    let mut bits = Bits::new(packed_steps, part(b, 60, 3))?;
    let mut states = [32, 42, 52].map(|at| part(c, at, 10));
    let (mut left, mut distance) = (&bytes[..], 0);
    for _ in 0..steps {
        let mut next = |i: usize| tables[i].read(&mut states[i], &mut bits);
        let (lits, len, far) = (next(0)?, next(1)?, next(2)?);
        // Zero stands for the distance before.
        if far != 0 {
            distance = far;
        }
        literals(out, &mut left, lits, end)?;
        repeat(out, distance, len, end)?;
    }
    Some(rest)
}

/// How often each code comes up, for the four tables one after another, in a prefix code.
fn weights(packed: &[u8]) -> Option<[u16; 360]> {
    let mut out = [0; 360];
    let mut at = 0;
    for w in &mut out {
        let held = window(packed, at);
        let (value, bits) = match held & 31 {
            v if v & 1 == 0 => (v >> 1 & 1, 2),
            v if v & 2 == 0 => (2 + (v >> 2 & 1), 3),
            v if v & 4 == 0 => (4 + (v >> 3), 5),
            v if v & 8 == 0 => (8 + (held >> 4 & 15), 8),
            _ => (24 + (held >> 4 & 1023), 14),
        };
        *w = value as u16;
        at += bits;
    }
    (at <= packed.len() * 8).then_some(out)
}

/// At least 25 bits from bit `at` on, with zeros past the end.
fn window(data: &[u8], at: usize) -> u32 {
    let byte = |i: usize| data.get(at / 8 + i).copied().unwrap_or(0);
    u32::from_le_bytes([byte(0), byte(1), byte(2), byte(3)]) >> (at % 8)
}

/// Bits read from the end of their data to its start.
struct Bits<'a> {
    data: &'a [u8],
    left: usize,
}

impl<'a> Bits<'a> {
    /// `used` is how many bits of the last byte count, less one.
    fn new(data: &'a [u8], used: usize) -> Option<Bits<'a>> {
        Some(Bits {
            data,
            left: (data.len() * 8 + used).checked_sub(7)?,
        })
    }

    fn take(&mut self, n: u8) -> Option<usize> {
        self.left = self.left.checked_sub(usize::from(n))?;
        Some((window(self.data, self.left) & ((1 << n) - 1)) as usize)
    }
}

/// A state: the value it stands for, and the one after it.
#[derive(Clone, Copy)]
struct Entry {
    base: u32,
    extra: u8,
    next: u16,
    bits: u8,
}

struct Table(Vec<Entry>);

impl Table {
    fn new(weights: &[u16], values: &[(u32, u8)], states: usize) -> Option<Table> {
        let mut out = Vec::with_capacity(states);
        for (&w, &(base, extra)) in weights.iter().zip(values) {
            let w = usize::from(w);
            if w == 0 {
                continue;
            }
            if out.len() + w > states {
                return None;
            }
            // Of a code's states, the first go on by `bits` bits and the others by one less.
            let bits = states.ilog2() - w.ilog2();
            let long = ((2 * states) >> bits) - w;
            out.extend((0..w).map(|j| {
                let (next, bits) = if j < long {
                    (((w + j) << bits) - states, bits)
                } else {
                    ((j - long) << (bits - 1), bits - 1)
                };
                Entry {
                    base,
                    extra,
                    next: next as u16,
                    bits: bits as u8,
                }
            }));
        }
        Some(Table(out))
    }

    fn read(&self, state: &mut usize, bits: &mut Bits<'_>) -> Option<usize> {
        let e = self.0.get(*state)?;
        *state = usize::from(e.next) + bits.take(e.bits)?;
        Some(e.base as usize + bits.take(e.extra)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text, noise, runs and gradients, by length.
    fn samples() -> Vec<Vec<u8>> {
        let mut seed = 1u32;
        let mut random = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        };
        let mut out = Vec::new();
        for len in [0, 1, 7, 20, 300, 4000, 5000, 70_000, 300_000] {
            out.push((0..len).map(|_| random()).collect());
            out.push((0..len).map(|_| random() % 5).collect());
            out.push((0..len).map(|i| (i / 900) as u8).collect());
            out.push((0..len).map(|i| if i % 97 < 40 { random() } else { i as u8 }).collect());
        }
        out
    }

    fn compress(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        lzfse_rust::encode_bytes(data, &mut out).unwrap();
        out
    }

    #[test]
    fn reads_what_an_encoder_writes() {
        let mut kinds = std::collections::BTreeSet::new();
        for data in samples() {
            let packed = compress(&data);
            kinds.insert(packed[..4].to_vec());
            assert!(
                decompress(&packed, data.len()).as_ref() == Some(&data),
                "{} bytes",
                data.len()
            );
            assert_eq!(decompress(&packed, data.len() + 1), None);
            if let Some(less) = data.len().checked_sub(1) {
                assert_eq!(decompress(&packed, less), None);
            }
        }
        for kind in [b"bvx2", b"bvxn", b"bvx-"] {
            assert!(kinds.contains(&kind[..]), "no {kind:?} block among the samples");
        }
    }

    #[test]
    fn damaged_streams_fail_quietly() {
        for data in samples().iter().filter(|d| (1..6000).contains(&d.len())) {
            let packed = compress(data);
            for cut in 0..packed.len().min(900) {
                assert_eq!(decompress(&packed[..cut], data.len()), None);
            }
            for at in 0..packed.len().min(900) {
                for flip in [1, 0x80, 0xFF] {
                    let mut bad = packed.clone();
                    bad[at] ^= flip;
                    // Any answer will do, but no panic.
                    let _ = decompress(&bad, data.len());
                }
            }
        }
    }
}
