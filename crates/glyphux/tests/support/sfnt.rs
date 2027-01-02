/// A font file holding `tables`, which are in order by tag.
pub fn sfnt(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0; 12 + 16 * tables.len()];
    out[..4].copy_from_slice(&0x00010000u32.to_be_bytes());
    out[4..6].copy_from_slice(&(tables.len() as u16).to_be_bytes());
    for (i, (tag, bytes)) in tables.iter().enumerate() {
        let offset = out.len() as u32;
        let entry = 12 + 16 * i;
        out[entry..entry + 4].copy_from_slice(*tag);
        out[entry + 8..entry + 12].copy_from_slice(&offset.to_be_bytes());
        out[entry + 12..entry + 16].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
        out.extend(bytes);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }
    out
}

/// Big-endian 16-bit numbers.
pub fn words(words: &[i32]) -> Vec<u8> {
    words.iter().flat_map(|&w| (w as u16).to_be_bytes()).collect()
}
