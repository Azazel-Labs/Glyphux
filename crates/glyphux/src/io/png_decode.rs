//! Minimal dependency-free PNG decoder, for the pictures color fonts hold: every color type and
//! bit depth, to 8-bit RGBA. Interlaced files are not supported, and color profiles are ignored.

use crate::sort::Sort as _;

/// The largest width and height [`decode_png`] accepts: far past any font's pictures, and small
/// enough that a damaged header cannot ask for much memory.
pub const MAX_PNG_SIDE: u32 = 4096;

/// Decodes a PNG into its width, height and 8-bit RGBA pixels (straight alpha, rows from top to
/// bottom). `None` for a damaged file, an interlaced one, or one over [`MAX_PNG_SIDE`] a side.
/// Checksums are not verified.
pub fn decode_png(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut rest = data.strip_prefix(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])?;
    let mut header = None;
    let mut palette: &[u8] = &[];
    let mut clear: &[u8] = &[];
    let mut packed = Vec::new();
    while let Some((len, after)) = rest.split_first_chunk::<4>() {
        let (kind, after) = after.split_first_chunk::<4>()?;
        let body = after.get(..u32::from_be_bytes(*len) as usize)?;
        match kind {
            b"IHDR" => header = Some(Header::parse(body)?),
            b"PLTE" => palette = body,
            b"tRNS" => clear = body,
            b"IDAT" => packed.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        // Past the body and its checksum.
        rest = after.get(body.len() + 4..)?;
    }
    let h = header?;
    let bits = h.channels() * h.depth as usize;
    let stride = (h.width as usize * bits).div_ceil(8);
    let mut raw = inflate(packed.get(2..)?, (stride + 1) * h.height as usize)?;
    unfilter(&mut raw, stride, bits.div_ceil(8))?;
    let mut out = Vec::with_capacity(h.width as usize * h.height as usize * 4);
    for row in raw.chunks_exact(stride + 1) {
        h.expand(&row[1..], palette, clear, &mut out)?;
    }
    Some((h.width, h.height, out))
}

struct Header {
    width: u32,
    height: u32,
    depth: u8,
    color: u8,
}

impl Header {
    fn parse(b: &[u8]) -> Option<Header> {
        let b: &[u8; 13] = b.try_into().ok()?;
        let h = Header {
            width: u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            height: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
            depth: b[8],
            color: b[9],
        };
        let side = 1..=MAX_PNG_SIDE;
        let depth = match h.color {
            0 => matches!(h.depth, 1 | 2 | 4 | 8 | 16),
            3 => matches!(h.depth, 1 | 2 | 4 | 8),
            2 | 4 | 6 => matches!(h.depth, 8 | 16),
            _ => false,
        };
        (side.contains(&h.width) && side.contains(&h.height) && depth && b[10..] == [0; 3]).then_some(h)
    }

    fn channels(&self) -> usize {
        match self.color {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }

    /// Adds a row's pixels to `out` as RGBA.
    fn expand(&self, row: &[u8], palette: &[u8], clear: &[u8], out: &mut Vec<u8>) -> Option<()> {
        let depth = self.depth as usize;
        // A sample as stored, and as 8 bits.
        let sample = |i: usize| match depth {
            16 => u16::from_be_bytes([row[2 * i], row[2 * i + 1]]),
            8 => u16::from(row[i]),
            _ => u16::from(row[i * depth / 8] >> (8 - depth - i * depth % 8)) & ((1 << depth) - 1),
        };
        let byte = |v: u16| match depth {
            16 => (v >> 8) as u8,
            _ => (v * 255 / ((1 << depth) - 1)) as u8,
        };
        // The one color a gray or RGB file may say is transparent.
        let key = |k: usize| clear.get(2 * k..2 * k + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
        for x in 0..self.width as usize {
            out.extend_from_slice(&match self.color {
                0 => {
                    let v = sample(x);
                    let a = if key(0) == Some(v) { 0 } else { 255 };
                    [byte(v), byte(v), byte(v), a]
                }
                2 => {
                    let c = [0, 1, 2].map(|k| sample(3 * x + k));
                    let a = if [0, 1, 2].map(key) == c.map(Some) { 0 } else { 255 };
                    [byte(c[0]), byte(c[1]), byte(c[2]), a]
                }
                3 => {
                    let i = sample(x) as usize;
                    let c = palette.get(3 * i..3 * i + 3)?;
                    [c[0], c[1], c[2], clear.get(i).copied().unwrap_or(255)]
                }
                4 => {
                    let v = byte(sample(2 * x));
                    [v, v, v, byte(sample(2 * x + 1))]
                }
                _ => [0, 1, 2, 3].map(|k| byte(sample(4 * x + k))),
            });
        }
        Some(())
    }
}

/// Undoes each row's filter in place; `bpp` is how many bytes back the pixel to the left is.
fn unfilter(raw: &mut [u8], stride: usize, bpp: usize) -> Option<()> {
    let mut above = vec![0u8; stride];
    for row in raw.chunks_exact_mut(stride + 1) {
        let (kind, row) = row.split_first_mut()?;
        for i in 0..stride {
            let (left, up_left) = if i >= bpp {
                (row[i - bpp], above[i - bpp])
            } else {
                (0, 0)
            };
            let up = above[i];
            row[i] = row[i].wrapping_add(match kind {
                0 => 0,
                1 => left,
                2 => up,
                3 => u8::midpoint(left, up),
                4 => super::png::paeth(left, up, up_left),
                _ => return None,
            });
        }
        above.copy_from_slice(row);
    }
    Some(())
}

/// Bits of a deflate stream, lowest first.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
}

impl Bits<'_> {
    /// Holds at least 32 bits, zeros past the end.
    #[inline]
    fn fill(&mut self) {
        while self.count <= 32 {
            self.held |= u64::from(self.data.get(self.at).copied().unwrap_or(0)) << self.count;
            self.at += 1;
            self.count += 8;
        }
    }

    /// Takes `n` bits (at most 16).
    #[inline]
    fn take(&mut self, n: u32) -> usize {
        self.fill();
        let v = self.held & ((1 << n) - 1);
        self.held >>= n;
        self.count -= n;
        v as usize
    }

    /// Whether more was taken than there was.
    fn over(&self) -> bool {
        self.at - self.count as usize / 8 > self.data.len()
    }
}

/// A Huffman code: how many codes there are of each length, and their symbols in order.
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Huffman {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        let mut symbols: Vec<u16> = (0..lengths.len() as u16).filter(|&s| lengths[s as usize] > 0).collect();
        symbols.order_by_key(|&s| lengths[s as usize]);
        Huffman { counts, symbols }
    }

    #[inline]
    fn read(&self, b: &mut Bits<'_>) -> Option<usize> {
        b.fill();
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= (b.held >> (len - 1) & 1) as i32;
            let count = i32::from(self.counts[len]);
            if code - first < count {
                b.held >>= len;
                b.count -= len as u32;
                return self.symbols.get((index + code - first) as usize).map(|&s| s as usize);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258,
];
const LEN_BITS: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];

/// Decompresses a raw deflate stream of exactly `size` bytes; what comes after them is left.
pub(crate) fn inflate(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(size);
    let mut b = Bits {
        data,
        at: 0,
        held: 0,
        count: 0,
    };
    loop {
        let last = b.take(1) == 1;
        let (lits, dists) = match b.take(2) {
            0 => {
                // Stored: from the next whole byte, its length twice, then its bytes.
                b.take(b.count % 8);
                let len = b.take(16);
                b.take(16);
                for _ in 0..len {
                    out.push(b.take(8) as u8);
                }
                if b.over() {
                    return None;
                }
                (None, None)
            }
            1 => {
                let mut l = [8u8; 288];
                l[144..256].fill(9);
                l[256..280].fill(7);
                (Some(Huffman::new(&l)), Some(Huffman::new(&[5; 30])))
            }
            2 => {
                let (n, d, c) = (b.take(5) + 257, b.take(5) + 1, b.take(4) + 4);
                let mut order = [0u8; 19];
                for &i in &[16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15][..c] {
                    order[i] = b.take(3) as u8;
                }
                let codes = Huffman::new(&order);
                let mut lengths = Vec::with_capacity(n + d);
                while lengths.len() < n + d {
                    let (value, times) = match codes.read(&mut b)? {
                        16 => (*lengths.last()?, 3 + b.take(2)),
                        17 => (0, 3 + b.take(3)),
                        18 => (0, 11 + b.take(7)),
                        l => (l as u8, 1),
                    };
                    lengths.resize(lengths.len() + times, value);
                }
                (
                    Some(Huffman::new(&lengths[..n])),
                    Some(Huffman::new(&lengths[n..n + d])),
                )
            }
            _ => return None,
        };
        if let (Some(lits), Some(dists)) = (lits, dists) {
            loop {
                match lits.read(&mut b)? {
                    s @ 0..256 => out.push(s as u8),
                    256 => break,
                    s => {
                        let k = s - 257;
                        let len = *LEN_BASE.get(k)? as usize + b.take(u32::from(LEN_BITS[k]));
                        let k = dists.read(&mut b)?;
                        let extra = (k as u32 / 2).saturating_sub(1);
                        let dist = *DIST_BASE.get(k)? as usize + b.take(extra);
                        let from = out.len().checked_sub(dist)?;
                        for i in from..from + len {
                            out.push(out[i]);
                        }
                    }
                }
                if out.len() > size || b.over() {
                    break;
                }
            }
        }
        if last || out.len() >= size || b.over() {
            break;
        }
    }
    out.truncate(size);
    (out.len() == size).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::png::encode_png;

    #[test]
    fn decodes_what_the_encoder_writes() {
        for (w, h) in [(1, 1), (7, 5), (300, 200)] {
            for channels in 1..=4 {
                let n = w as usize * h as usize * channels;
                let pixels: Vec<u8> = (0..n).map(|i| (i * i / 7 + i / 300) as u8).collect();
                let (dw, dh, rgba) = decode_png(&encode_png(w, h, channels, &pixels)).unwrap();
                assert_eq!((dw, dh), (w, h));
                for (p, d) in pixels.chunks(channels).zip(rgba.chunks(4)) {
                    let want = match channels {
                        1 => [p[0], p[0], p[0], 255],
                        2 => [p[0], p[0], p[0], p[1]],
                        3 => [p[0], p[1], p[2], 255],
                        _ => [p[0], p[1], p[2], p[3]],
                    };
                    assert_eq!(d, want);
                }
            }
        }
    }

    /// A file of `rows` (each with its filter byte), stored without compressing.
    fn stored(w: u32, h: u32, depth: u8, color: u8, extra: &[(&[u8; 4], &[u8])], rows: &[u8]) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut chunk = |kind: &[u8; 4], body: &[u8]| {
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            out.extend_from_slice(&[0; 4]);
        };
        let size = [w.to_be_bytes(), h.to_be_bytes()].concat();
        chunk(b"IHDR", &[&size[..], &[depth, color, 0, 0, 0]].concat());
        for (kind, body) in extra {
            chunk(kind, body);
        }
        let len = rows.len() as u16;
        chunk(
            b"IDAT",
            &[&[0x78, 1, 1][..], &len.to_le_bytes(), &(!len).to_le_bytes(), rows].concat(),
        );
        chunk(b"IEND", &[]);
        out
    }

    #[test]
    fn decodes_palettes_and_small_depths() {
        // Two bits a pixel into a palette whose second color is half clear.
        let palette: &[u8] = &[255, 0, 0, 0, 255, 0, 0, 0, 255];
        let png = stored(
            3,
            1,
            2,
            3,
            &[(b"PLTE", palette), (b"tRNS", &[255, 128])],
            &[0, 0b0001_1000],
        );
        let (_, _, px) = decode_png(&png).unwrap();
        assert_eq!(px, [255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 255]);
        // An index past the palette.
        let png = stored(1, 1, 2, 3, &[(b"PLTE", palette)], &[0, 0b1100_0000]);
        assert!(decode_png(&png).is_none());
        // One bit gray, black its clear color.
        let png = stored(2, 1, 1, 0, &[(b"tRNS", &[0, 0])], &[0, 0b0100_0000]);
        assert_eq!(decode_png(&png).unwrap().2, [0, 0, 0, 0, 255, 255, 255, 255]);
        // 16 bits a channel.
        let png = stored(1, 1, 16, 4, &[], &[0, 0x80, 0xff, 0x40, 0]);
        assert_eq!(decode_png(&png).unwrap().2, [0x80, 0x80, 0x80, 0x40]);
    }

    #[test]
    fn damaged_files_are_none() {
        let png = encode_png(20, 20, 4, &vec![90; 1600]);
        for end in 0..png.len() - 12 {
            // Cut in the pixels or before: never a panic, and never pixels.
            assert!(decode_png(&png[..end]).is_none(), "cut at {end}");
        }
        for i in 8..png.len() {
            let mut bad = png.clone();
            bad[i] ^= 0x55;
            decode_png(&bad);
        }
        assert!(decode_png(b"not a picture").is_none());
    }
}
