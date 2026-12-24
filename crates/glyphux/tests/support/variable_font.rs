/// Synthetic SFNT fixture: glyph 0 is a 100-unit square in a 1000-unit em, with a `wght` axis from 100 to 900 (default
/// 400). `tuples` variations each move it right by one unit at the heaviest.
pub fn font(tuples: u16) -> Vec<u8> {
    let words = |words: &[i32]| -> Vec<u8> { words.iter().flat_map(|&w| (w as u16).to_be_bytes()).collect() };
    let mut head = vec![0; 54];
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());

    // One contour, no instructions, four points on the curve, then their steps across and up.
    let mut glyf = words(&[1, 0, 0, 100, 100, 3, 0]);
    glyf.extend([1; 4]);
    glyf.extend(words(&[0, 100, 0, -100, 0, 0, 100, 0]));
    let loca = words(&[0, glyf.len() as i32 / 2]);

    let mut fvar = words(&[1, 0, 16, 2, 1, 20, 0, 8]);
    fvar.extend(b"wght");
    fvar.extend(words(&[100, 0, 400, 0, 900, 0, 0, 256]));

    // Each variation has its own peak, at the axis's end, and its own points: all of them. The four points and the
    // four phantom ones all move one across and none up.
    let deltas = [0, 7, 1, 1, 1, 1, 1, 1, 1, 1, 0x87];
    let mut data = words(&[i32::from(tuples), 4 + 6 * i32::from(tuples)]);
    for _ in 0..tuples {
        data.extend(words(&[deltas.len() as i32, 0xa000, 0x4000]));
    }
    for _ in 0..tuples {
        data.extend(deltas);
    }
    // No shared peaks, one glyph, long offsets, and where its data starts.
    let mut gvar = words(&[1, 0, 1, 0, 0, 28, 1, 1, 0, 28, 0, 0, 0, data.len() as i32]);
    gvar.extend(data);

    let tables = [
        (*b"fvar", fvar),
        (*b"glyf", glyf),
        (*b"gvar", gvar),
        (*b"head", head),
        (*b"hhea", vec![0; 36]),
        (*b"loca", loca),
        (*b"maxp", vec![0, 0, 0x50, 0, 0, 1]),
    ];
    let mut out = vec![0; 12 + 16 * tables.len()];
    out[..4].copy_from_slice(&0x00010000u32.to_be_bytes());
    out[4..6].copy_from_slice(&(tables.len() as u16).to_be_bytes());
    for (i, (tag, bytes)) in tables.into_iter().enumerate() {
        let offset = out.len() as u32;
        let entry = 12 + 16 * i;
        out[entry..entry + 4].copy_from_slice(&tag);
        out[entry + 8..entry + 12].copy_from_slice(&offset.to_be_bytes());
        out[entry + 12..entry + 16].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
        out.extend(bytes);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    out
}
