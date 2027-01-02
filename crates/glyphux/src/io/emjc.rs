//! Decoder for the pictures in the emoji font of iPhones and iPads: Apple's own format, `emjc`.
//! Apple does not document it; this follows the description at
//! <https://github.com/PoomSmart/EmojiFonts/blob/main/EMJC.md>.

use super::{MAX_PNG_SIDE, lzfse};

/// Decodes a picture into its width, height and 8-bit RGBA pixels (straight alpha, rows from top to
/// bottom). `None` for a damaged one, or one over [`MAX_PNG_SIDE`] a side.
pub fn decode(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (header, packed) = data.split_first_chunk::<16>()?;
    if !header.starts_with(b"emj1") {
        return None;
    }
    let field = |i: usize| usize::from(u16::from_le_bytes([header[i], header[i + 1]]));
    let (width, height, extra) = (field(8), field(10), field(12));
    let side = 1..=MAX_PNG_SIDE as usize;
    if !side.contains(&width) || !side.contains(&height) {
        return None;
    }
    let pixels = width * height;
    let raw = lzfse::decompress(packed, 4 * pixels + height + extra)?;
    let (alpha, rest) = raw.split_at(pixels);
    let (filters, rest) = rest.split_at(height);
    let (small, large) = rest.split_at(3 * pixels);

    // Differences too large for a byte have the rest here: how many to skip, and how many 128s.
    let mut more = vec![0; small.len()];
    let mut at = 0;
    for b in large {
        at += usize::from(b >> 2);
        let Some(m) = more.get_mut(at) else { break };
        *m = i32::from(b & 3) * 128;
        at += 1;
    }

    let mut out = Vec::with_capacity(4 * pixels);
    let mut above: Vec<[i32; 3]> = vec![[0; 3]; width];
    for (y, filter) in filters.iter().enumerate() {
        let mut left = [0; 3];
        let mut corner = [0; 3];
        for (x, up) in above.iter_mut().enumerate() {
            let guess = match filter {
                1 | 4 if y == 0 => left,
                1 | 4 if x == 0 => *up,
                1 if (left[0] - corner[0]).abs() < (up[0] - corner[0]).abs() => *up,
                1 | 2 => left,
                3 => *up,
                4 => [0, 1, 2].map(|c| (left[c] + up[c] + 1) / 2),
                _ => [0; 3],
            };
            let i = y * width + x;
            let color = [0, 1, 2].map(|c| {
                let (d, m) = (i32::from(small[3 * i + c]), more[3 * i + c]);
                let size = (d >> 1) + m;
                guess[c] + if d & 1 == 0 { size } else { -size }
            });
            corner = *up;
            *up = color;
            left = color;
            let [r, g, b] = rgb(color).map(|v| v.clamp(0, 255) as u8);
            out.extend_from_slice(&[r, g, b, alpha[i]]);
        }
    }
    Some((width as u32, height as u32, out))
}

/// From a middle value, red less blue, and green less the middle of those two.
fn rgb([base, p, q]: [i32; 3]) -> [i32; 3] {
    // The two shares of a difference, the larger first.
    let split = |v: i32| (v - v / 2, v / 2);
    let ((red, blue), (green, middle)) = (split(p), split(q));
    [base - middle + red, base + green, base - middle - blue]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A picture from RGBA pixels, its rows by each of `filters` in turn.
    pub fn encode(width: usize, rgba: &[u8], filters: &[u8]) -> Vec<u8> {
        let height = rgba.len() / 4 / width;
        let color = |x: usize, y: usize| {
            let [r, g, b] = [0, 1, 2].map(|c| i32::from(rgba[4 * (y * width + x) + c]));
            let p = r - b;
            // The middle of red and blue, then of that and green, as `rgb` splits them.
            let middle = r - (p - p / 2);
            let q = g - middle;
            [g - (q - q / 2), p, q]
        };
        let mut raw: Vec<u8> = rgba.as_chunks::<4>().0.iter().map(|c| c[3]).collect();
        let rows: Vec<u8> = (0..height).map(|y| filters[y % filters.len()]).collect();
        raw.extend(&rows);
        let (mut extra, mut skip) = (Vec::new(), 0);
        for (y, filter) in rows.iter().enumerate() {
            for x in 0..width {
                let left = if x > 0 { color(x - 1, y) } else { [0; 3] };
                let up = if y > 0 { color(x, y - 1) } else { [0; 3] };
                let guess = match filter {
                    0 => [0; 3],
                    2 => left,
                    3 => up,
                    _ if y == 0 => left,
                    _ if x == 0 => up,
                    4 => [0, 1, 2].map(|c| (left[c] + up[c] + 1) / 2),
                    _ => {
                        let corner = color(x - 1, y - 1)[0];
                        let near = (left[0] - corner).abs() < (up[0] - corner).abs();
                        if near { up } else { left }
                    }
                };
                for (v, g) in color(x, y).into_iter().zip(guess) {
                    let d = v - g;
                    let over = d.abs() / 128;
                    raw.push((2 * (d.abs() % 128) + i32::from(d < 0)) as u8);
                    if over > 0 || skip == 63 {
                        extra.push((skip << 2 | over) as u8);
                        skip = 0;
                    } else {
                        skip += 1;
                    }
                }
            }
        }
        let mut out = b"emj1\0\0\x01\xA1".to_vec();
        for v in [width, height, extra.len(), 0] {
            out.extend((v as u16).to_le_bytes());
        }
        raw.extend(extra);
        out.extend(b"bvx-");
        out.extend((raw.len() as u32).to_le_bytes());
        out.extend(raw);
        out.extend(b"bvx$");
        out
    }

    #[test]
    fn every_filter() {
        // Soft colors, then hard ones whose differences need more than a byte.
        let (w, h) = (37, 25);
        let at = |i: usize| (i % w, i / w);
        let soft = (0..w * h).flat_map(|i| {
            let (x, y) = at(i);
            [x * 6, y * 9, 200 - x * 3 - y, 255 - x].map(|v| v as u8)
        });
        let hard = (0..w * h).flat_map(|i| [i * 97, i * i * 31, i * 151 + i / 7, i * 13].map(|v| v as u8));
        for rgba in [soft.collect::<Vec<u8>>(), hard.collect()] {
            for filters in [&[0][..], &[1], &[2], &[3], &[4], &[4, 1, 3, 0, 2]] {
                let data = encode(w, &rgba, filters);
                assert!(
                    decode(&data) == Some((w as u32, h as u32, rgba.clone())),
                    "filters {filters:?}"
                );
                for cut in [0, 15, 16, 30, data.len() - 5] {
                    assert_eq!(decode(&data[..cut]), None);
                }
            }
        }
    }
}
